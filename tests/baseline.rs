mod common;

use pg_migration_lint::rules::{RuleId, Severity};
use std::collections::HashSet;

#[test]
fn test_clean_repo_no_findings() {
    let findings = common::lint_fixture::<&str>("clean", &[], &common::every_rule());
    assert!(
        findings.is_empty(),
        "Clean repo should have 0 findings but got {}: {:?}",
        findings.len(),
        findings
            .iter()
            .map(|f| format!("{}: {}", f.rule_id, f.message.as_str()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn test_all_rules_trigger() {
    // All migration files except V001 (baseline) are changed.
    // V001 is just replayed so its tables appear in catalog_before.
    // Every registered rule must fire at least once.
    let changed = common::changed_files_for("all-rules");
    let findings = common::lint_fixture("all-rules", &changed, &common::every_rule());
    let rule_ids: HashSet<&str> = findings.iter().map(|f| f.rule_id.as_str()).collect();

    // Every registered rule must fire at least once.
    for id in RuleId::lint_rules() {
        assert!(
            rule_ids.contains(id.as_str()),
            "Rule {} is registered but did not fire. Add a violation to the all-rules fixture. Got:\n  {}",
            id,
            common::format_findings(&findings)
        );
    }
}

#[test]
fn truncate_is_minor_without_cascade_and_major_with_it_on_the_same_table_and_drop_table_cascade_is_major()
 {
    let findings = common::lint_fixture_rules(
        "all-rules",
        &["V007__drop_cascade.sql"],
        &["PGM201", "PGM203"],
    );

    let rule_severity_and_line: Vec<(RuleId, Severity, usize)> = findings
        .iter()
        .map(|f| (f.rule_id, f.severity, f.start_line))
        .collect();
    assert_eq!(
        rule_severity_and_line,
        [
            (RuleId::Pgm201, Severity::Major, 8),
            (RuleId::Pgm203, Severity::Minor, 2),
            (RuleId::Pgm203, Severity::Major, 5),
        ],
        "{}",
        common::format_findings(&findings)
    );
}

fn copy_of_migrations_with_no_suppression_directive(fixture_name: &str) -> tempfile::TempDir {
    let migrations = common::fixture_repos()
        .join(fixture_name)
        .join("migrations");
    let copy = tempfile::tempdir().expect("tempdir");
    for entry in std::fs::read_dir(&migrations).expect("fixture migrations") {
        let file = entry.expect("fixture file").path();
        let sql = std::fs::read_to_string(&file).expect("fixture SQL");
        let name = file.file_name().expect("file name");
        std::fs::write(
            copy.path().join(name),
            sql.replace("pgm-lint:suppress", "not-a-directive:suppress"),
        )
        .expect("copy of the fixture file");
    }
    copy
}

#[test]
fn test_suppressed_repo_no_findings() {
    let changed = common::changed_files_for("suppressed");

    // First: verify every rule fires before suppression.
    // This ensures the suppressed fixture stays in sync with new rules.
    let without_directives = copy_of_migrations_with_no_suppression_directive("suppressed");
    let raw_findings =
        common::lint_migrations(without_directives.path(), &changed, &common::every_rule())
            .findings;
    let raw_rule_ids: HashSet<&str> = raw_findings.iter().map(|f| f.rule_id.as_str()).collect();

    let mut missing_rules: Vec<&str> = RuleId::lint_rules()
        .filter(|id| !raw_rule_ids.contains(id.as_str()))
        .map(|id| id.as_str())
        .collect();
    if !missing_rules.is_empty() {
        missing_rules.sort_unstable();
        let mut fired: Vec<&str> = raw_rule_ids.iter().copied().collect();
        fired.sort_unstable();
        panic!(
            "Rules registered but did not fire in suppressed fixture (pre-suppression).\n\
             Add a suppressed violation for each missing rule.\n\
             Missing ({}):\n  {}\n\
             Fired ({}):\n  {}",
            missing_rules.len(),
            missing_rules.join(", "),
            fired.len(),
            fired.join(", "),
        );
    }

    // Second: verify all findings are suppressed.
    let findings = common::lint_fixture("suppressed", &changed, &common::every_rule());
    assert!(
        findings.is_empty(),
        "Suppressed repo should have 0 findings but got {}: {:?}",
        findings.len(),
        findings
            .iter()
            .map(|f| format!("{}: {}", f.rule_id, f.message.as_str()))
            .collect::<Vec<_>>()
    );
}

#[test]
fn index_on_a_table_created_by_an_earlier_changed_file_needs_no_concurrently() {
    let findings = common::lint_fixture(
        "clean",
        &[
            "V001__create_users.sql",
            "V002__create_orders.sql",
            "V003__index_users_name.sql",
        ],
        &common::every_rule(),
    );
    assert!(
        findings.is_empty(),
        "Fresh repo with all files changed should have 0 findings but got {}: {}",
        findings.len(),
        common::format_findings(&findings)
    );
}

#[test]
fn test_bridge_table_shared_composite_index_no_finding() {
    // Bridge table xy has PK (x_id, y_id) and FKs to both x and y.
    // The composite PK index covers x_id as a leading column, and contains
    // y_id too (just not in leading position). PGM501's predicate only
    // requires that a usable index contain at least one of the FK columns,
    // in any position. So neither FK fires here, though the one on y_id is
    // an accepted false negative: PostgreSQL does not use this index to
    // avoid a sequential scan of xy when a row of y is deleted, except
    // through a skip scan from PostgreSQL 18 when x_id has few distinct
    // values (verify/tests/fk/pgm501_fk_nonleading_index_column.sql).
    // All tables are new.
    let findings =
        common::lint_fixture_rules("bridge-table", &["V001__bridge_table.sql"], &["PGM501"]);
    assert!(
        findings.is_empty(),
        "PGM501 counts PK index (x_id, y_id) as covering both FKs, x_id as a leading \
         column and y_id at a non-leading position, so it should not fire. Got:\n  {}",
        common::format_findings(&findings)
    );
}

#[test]
fn test_only_changed_files_linted() {
    // Only V001 is "changed" -- it creates new tables, so pre-existing-table
    // rules (PGM001, PGM007, PGM008, PGM009) should NOT fire. However,
    // PGM502 fires for the 'events' table which has no primary key.
    let findings =
        common::lint_fixture_rules("all-rules", &["V001__baseline.sql"], &["PGM001", "PGM502"]);
    let rule_ids: HashSet<&str> = findings.iter().map(|f| f.rule_id.as_str()).collect();
    assert!(
        !rule_ids.contains("PGM001"),
        "PGM001 should not fire for baseline-only. Got:\n  {}",
        common::format_findings(&findings)
    );
    assert!(
        rule_ids.contains("PGM502"),
        "PGM502 should fire for events table (no PK). Got:\n  {}",
        common::format_findings(&findings)
    );
}

#[test]
fn test_changed_file_sees_catalog_from_history() {
    // Only V002 is "changed" -- V001 was replayed but not linted.
    // V002 should still see the tables from V001 as pre-existing.
    let findings = common::lint_fixture(
        "all-rules",
        &["V002__violations.sql"],
        &common::every_rule(),
    );
    let rule_ids: HashSet<&str> = findings.iter().map(|f| f.rule_id.as_str()).collect();
    assert!(
        rule_ids.contains("PGM001"),
        "PGM001 should fire for V002 against pre-existing tables. Got:\n  {}",
        common::format_findings(&findings)
    );
}
