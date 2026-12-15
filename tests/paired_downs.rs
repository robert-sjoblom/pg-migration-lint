mod common;

use std::path::PathBuf;

use pg_migration_lint::input::sql::SqlLoader;
use pg_migration_lint::{Finding, RuleId, Severity};

const DROP_USERS_DOWN: &str = "000001_create_users.down.sql";
const INDEX_USERS_EMAIL_UP: &str = "000002_index_users_email.up.sql";
const DROP_INDEX_DOWN: &str = "000002_index_users_email.down.sql";
const FORWARD_MIGRATION_NAMED_LIKE_A_DOWN: &str = "000003_scale_down.sql";

fn migrations_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/repos/paired-downs/migrations")
}

fn rules_and_severities_in(findings: &[Finding], file_name: &str) -> Vec<(RuleId, Severity)> {
    let mut reported: Vec<(RuleId, Severity)> = findings
        .iter()
        .filter(|finding| finding.file.ends_with(file_name))
        .map(|finding| (finding.rule_id, finding.severity))
        .collect();
    reported.sort();
    reported
}

#[test]
fn the_loader_loads_the_up_migrations_and_the_forward_migration_named_like_a_down() {
    let history = SqlLoader::default()
        .load(&[migrations_dir()])
        .expect("Failed to load paired-downs fixture");

    let ids: Vec<&str> = history.units.iter().map(|unit| unit.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "000001_create_users.up.sql",
            INDEX_USERS_EMAIL_UP,
            FORWARD_MIGRATION_NAMED_LIKE_A_DOWN,
        ]
    );
}

#[test]
fn a_changed_down_yields_no_findings() {
    let findings = common::lint_fixture(
        "paired-downs",
        &[DROP_USERS_DOWN, DROP_INDEX_DOWN],
        &common::every_rule(),
    );

    assert!(
        findings.is_empty(),
        "DROP TABLE and DROP INDEX in down files are not linted. Got:\n  {}",
        common::format_findings(&findings)
    );
}

#[test]
fn linting_every_file_reports_nothing_in_a_down_file() {
    let findings = common::lint_fixture::<&str>("paired-downs", &[], &common::every_rule());

    let in_a_down: Vec<&Finding> = findings
        .iter()
        .filter(|finding| finding.file.to_string_lossy().ends_with(".down.sql"))
        .collect();
    assert!(!findings.is_empty());
    assert!(in_a_down.is_empty(), "Got: {in_a_down:?}");
}

#[test]
fn a_changed_down_that_drops_the_table_does_not_change_the_findings_of_the_next_up() {
    let up_alone = common::lint_fixture(
        "paired-downs",
        &[INDEX_USERS_EMAIL_UP],
        &common::every_rule(),
    );
    let with_the_downs = common::lint_fixture(
        "paired-downs",
        &[DROP_USERS_DOWN, INDEX_USERS_EMAIL_UP, DROP_INDEX_DOWN],
        &common::every_rule(),
    );

    assert!(
        rules_and_severities_in(&up_alone, INDEX_USERS_EMAIL_UP)
            .contains(&(RuleId::Pgm001, Severity::Critical)),
        "users exists when 000002's up runs, so its CREATE INDEX needs CONCURRENTLY. Got:\n  {}",
        common::format_findings(&up_alone)
    );
    assert_eq!(
        rules_and_severities_in(&up_alone, INDEX_USERS_EMAIL_UP),
        rules_and_severities_in(&with_the_downs, INDEX_USERS_EMAIL_UP),
    );
    assert_eq!(up_alone.len(), with_the_downs.len());
}

#[test]
fn a_changed_forward_migration_named_like_a_down_is_linted_at_full_severity() {
    let findings = common::lint_fixture_rules(
        "paired-downs",
        &[FORWARD_MIGRATION_NAMED_LIKE_A_DOWN],
        &["PGM008"],
    );

    assert_eq!(
        rules_and_severities_in(&findings, FORWARD_MIGRATION_NAMED_LIKE_A_DOWN),
        [(RuleId::Pgm008, Severity::Critical)],
        "ADD COLUMN NOT NULL without a default on users, which 000001's up created. Got:\n  {}",
        common::format_findings(&findings)
    );
}
