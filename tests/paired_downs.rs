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
fn the_loader_puts_each_go_migrate_down_right_after_its_up() {
    let history = SqlLoader::default()
        .load(&[migrations_dir()])
        .expect("Failed to load paired-downs fixture");

    let ids: Vec<&str> = history.units.iter().map(|unit| unit.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "000001_create_users.up.sql",
            DROP_USERS_DOWN,
            INDEX_USERS_EMAIL_UP,
            DROP_INDEX_DOWN,
            FORWARD_MIGRATION_NAMED_LIKE_A_DOWN,
        ]
    );
}

#[test]
fn the_loader_reports_only_the_down_without_an_up_as_unpaired() {
    let history = SqlLoader::default()
        .load(&[migrations_dir()])
        .expect("Failed to load paired-downs fixture");

    let unpaired: Vec<PathBuf> = history.unpaired_downs.into_iter().collect();
    assert_eq!(
        unpaired,
        [migrations_dir().join(FORWARD_MIGRATION_NAMED_LIKE_A_DOWN)]
    );
}

#[test]
fn a_changed_down_is_linted_against_the_schema_after_its_up() {
    let findings = common::lint_fixture_rules("paired-downs", &[DROP_INDEX_DOWN], &["PGM002"]);

    assert_eq!(
        rules_and_severities_in(&findings, DROP_INDEX_DOWN),
        [(RuleId::Pgm002, Severity::Info)],
        "idx_users_email exists once 000002's up has run, so dropping it needs CONCURRENTLY, \
         capped to INFO by PGM901. Got:\n  {}",
        common::format_findings(&findings)
    );
}

#[test]
fn a_down_changed_alone_gets_the_findings_it_gets_when_changed_with_its_up() {
    let down_alone = common::lint_fixture("paired-downs", &[DROP_INDEX_DOWN]);
    let with_its_up =
        common::lint_fixture("paired-downs", &[INDEX_USERS_EMAIL_UP, DROP_INDEX_DOWN]);

    assert!(
        rules_and_severities_in(&down_alone, DROP_INDEX_DOWN)
            .contains(&(RuleId::Pgm002, Severity::Info)),
        "idx_users_email exists once 000002's up has been replayed. Got:\n  {}",
        common::format_findings(&down_alone)
    );
    assert_eq!(
        rules_and_severities_in(&down_alone, DROP_INDEX_DOWN),
        rules_and_severities_in(&with_its_up, DROP_INDEX_DOWN),
    );
}

#[test]
fn a_down_that_drops_the_table_does_not_change_the_findings_of_the_next_up() {
    let up_alone = common::lint_fixture("paired-downs", &[INDEX_USERS_EMAIL_UP]);
    let with_the_downs = common::lint_fixture(
        "paired-downs",
        &[DROP_USERS_DOWN, INDEX_USERS_EMAIL_UP, DROP_INDEX_DOWN],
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
}

#[test]
fn an_unpaired_down_is_capped_to_info_and_linted_at_its_sort_position() {
    let findings = common::lint_fixture_rules(
        "paired-downs",
        &[FORWARD_MIGRATION_NAMED_LIKE_A_DOWN],
        &["PGM008"],
    );

    assert_eq!(
        rules_and_severities_in(&findings, FORWARD_MIGRATION_NAMED_LIKE_A_DOWN),
        [(RuleId::Pgm008, Severity::Info)],
        "ADD COLUMN NOT NULL without a default on users, which 000001's up created. Got:\n  {}",
        common::format_findings(&findings)
    );
}
