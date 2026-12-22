use std::{collections::HashSet, path::PathBuf};

use pg_migration_lint::input::sql::SqlLoader;
use rstest::rstest;

use crate::common::{every_rule, format_findings, lint_fixture, lint_fixture_rules};

mod common;

#[test]
fn test_gomigrate_parses_all_migrations() {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/repos/go-migrate/migrations");
    let loader = SqlLoader::default();
    let history = loader
        .load(&[base])
        .expect("Failed to load go-migrate fixture");
    assert_eq!(
        history.units.len(),
        14,
        "the 14 up files are loaded and the 3 down files are not"
    );
    assert!(
        history
            .units
            .iter()
            .all(|unit| unit.id.ends_with(".up.sql")),
        "Got: {:?}",
        history.units.iter().map(|u| &u.id).collect::<Vec<_>>()
    );
}

#[test]
fn test_gomigrate_lint_all_finds_violations() {
    // When all files are changed, tables_created_in_change includes everything,
    // so only rules that don't check tables_created_in_change will fire.
    let findings = lint_fixture::<&str>("go-migrate", &[], &every_rule());
    let rule_ids: HashSet<&str> = findings.iter().map(|f| f.rule_id.as_str()).collect();

    // PGM501 should fire (FK without covering index on orders.assigned_user_id)
    assert!(
        rule_ids.contains("PGM501"),
        "Expected PGM501 (FK without index). Got:\n  {}",
        format_findings(&findings)
    );

    // PGM502 should fire (audit_log has no PK when first created in 000007)
    assert!(
        rule_ids.contains("PGM502"),
        "Expected PGM502 (table without PK). Got:\n  {}",
        format_findings(&findings)
    );
}

#[rstest]
#[case::without_statements("000001_create_users.down.sql")]
#[case::drops_a_primary_key_column("000012_add_primary_key_no_unique.down.sql")]
#[case::creates_an_index_without_concurrently_and_has_no_up(
    "000015_drop_index_no_concurrently.down.sql"
)]
fn a_changed_down_yields_no_findings(#[case] down: &str) {
    let findings = lint_fixture("go-migrate", &[down], &every_rule());

    assert!(
        findings.is_empty(),
        "Got:\n  {}",
        format_findings(&findings)
    );
}

#[test]
fn test_gomigrate_index_on_a_table_created_in_the_same_file_needs_no_concurrently() {
    let findings = lint_fixture_rules(
        "go-migrate",
        &[
            "000001_create_users.up.sql",
            "000002_create_accounts.up.sql",
            "000003_create_orders.up.sql",
            "000004_create_order_items.up.sql",
            "000005_create_settings.up.sql",
        ],
        &["PGM001"],
    );

    assert!(
        findings.is_empty(),
        "every CREATE INDEX in 000001 to 000005 is on a table its own file creates, \
         so PGM001 should not fire. Got:\n  {}",
        format_findings(&findings)
    );
}

/// Table-driven test for single-file, single-rule lint assertions.
///
/// Each case lints one changed file against one rule and verifies the expected
/// finding count and (optionally) that a message substring appears in at least
/// one finding.
#[rstest]
#[case::pgm001(
    "000006_add_indexes_no_concurrently.up.sql",
    &["PGM001"],
    2,
    "",
)]
#[case::pgm501(
    "000008_add_fk_without_index.up.sql",
    &["PGM501"],
    1,
    "assigned_user_id",
)]
#[case::pgm502(
    "000007_create_audit_log.up.sql",
    &["PGM502"],
    1,
    "audit_log",
)]
#[case::pgm006(
    "000009_add_volatile_defaults.up.sql",
    &["PGM006"],
    2,
    "",
)]
#[case::pgm008(
    "000010_add_not_null_no_default.up.sql",
    &["PGM008"],
    1,
    "role",
)]
#[case::pgm016(
    "000012_add_primary_key_no_unique.up.sql",
    &["PGM016"],
    1,
    "audit_log",
)]
fn test_gomigrate_single_rule_fires(
    #[case] file: &str,
    #[case] rules: &[&str],
    #[case] expected_count: usize,
    #[case] message_substring: &str,
) {
    let findings = lint_fixture_rules("go-migrate", &[file], rules);

    assert_eq!(
        findings.len(),
        expected_count,
        "Expected {expected_count} finding(s) for {rules:?} in {file}. Got:\n  {}",
        format_findings(&findings)
    );

    if !message_substring.is_empty() {
        assert!(
            findings
                .iter()
                .any(|f| f.message.as_str().contains(message_substring)),
            "Expected at least one finding to mention '{message_substring}'. Got:\n  {}",
            format_findings(&findings)
        );
    }
}

#[test]
fn test_gomigrate_clean_files_no_violations() {
    // Lint only 000013 and 000014 (clean migrations) with rules that
    // should NOT fire on well-written migrations.
    let findings = lint_fixture_rules(
        "go-migrate",
        &[
            "000013_add_concurrently_index.up.sql",
            "000014_add_order_notes.up.sql",
        ],
        &["PGM001", "PGM501", "PGM502", "PGM006", "PGM008"],
    );

    assert!(
        findings.is_empty(),
        "Clean migrations should have no findings for PGM001/501/502/006/008. Got:\n  {}",
        format_findings(&findings)
    );
}

#[test]
fn test_gomigrate_multi_file_changed_set() {
    // Lint 000006-000010 as changed (000001-000005 as history).
    let findings = lint_fixture_rules(
        "go-migrate",
        &[
            "000006_add_indexes_no_concurrently.up.sql",
            "000007_create_audit_log.up.sql",
            "000008_add_fk_without_index.up.sql",
            "000009_add_volatile_defaults.up.sql",
            "000010_add_not_null_no_default.up.sql",
        ],
        &["PGM001", "PGM501", "PGM502", "PGM006", "PGM008"],
    );
    let rule_ids: HashSet<&str> = findings.iter().map(|f| f.rule_id.as_str()).collect();

    // PGM001 fires for 000006 (indexes on pre-existing tables)
    assert!(
        rule_ids.contains("PGM001"),
        "Expected PGM001. Got:\n  {}",
        format_findings(&findings)
    );

    // PGM501 fires for 000008 (FK without index)
    assert!(
        rule_ids.contains("PGM501"),
        "Expected PGM501. Got:\n  {}",
        format_findings(&findings)
    );

    // PGM502 fires for 000007 (audit_log without PK)
    assert!(
        rule_ids.contains("PGM502"),
        "Expected PGM502. Got:\n  {}",
        format_findings(&findings)
    );

    // PGM006 fires for 000009 (volatile defaults)
    assert!(
        rule_ids.contains("PGM006"),
        "Expected PGM006. Got:\n  {}",
        format_findings(&findings)
    );

    // PGM008 fires for 000010 (NOT NULL no default)
    assert!(
        rule_ids.contains("PGM008"),
        "Expected PGM008. Got:\n  {}",
        format_findings(&findings)
    );
}
