mod common;

use pg_migration_lint::rules::Finding;

fn rule_line_message(findings: &[Finding]) -> Vec<(&str, usize, &str)> {
    findings
        .iter()
        .map(|f| (f.rule_id.as_str(), f.start_line, f.message.as_str()))
        .collect()
}

fn rule_and_line(findings: &[Finding]) -> Vec<(&str, usize)> {
    findings
        .iter()
        .map(|f| (f.rule_id.as_str(), f.start_line))
        .collect()
}

#[test]
fn dropping_a_foreign_key_and_then_its_covering_index_reports_the_index_drop_but_no_lost_coverage()
{
    let findings = common::lint_fixture_rules(
        "catalog-ops",
        &["V002__catalog_ops.sql"],
        &["PGM002", "PGM501"],
    );
    assert_eq!(
        rule_line_message(&findings),
        [(
            "PGM002",
            10,
            "DROP INDEX 'idx_orders_customer_id' on existing table 'orders' should use \
             CONCURRENTLY to avoid holding an exclusive lock."
        )]
    );
}

#[test]
fn all_rules_over_validate_drop_constraint_and_drop_not_null_report_exactly_these_lines() {
    let findings = common::lint_fixture(
        "catalog-ops",
        &["V002__catalog_ops.sql"],
        &common::every_rule(),
    );
    assert_eq!(
        rule_and_line(&findings),
        [
            ("PGM002", 10),
            ("PGM401", 10),
            ("PGM402", 20),
            ("PGM502", 20),
        ],
        "Got:\n  {}",
        common::format_findings(&findings)
    );
}

#[test]
fn all_rules_over_set_default_drop_default_and_a_hash_index_report_exactly_these_lines() {
    let findings = common::lint_fixture(
        "catalog-ops",
        &["V003__defaults_and_hash.sql"],
        &common::every_rule(),
    );
    assert_eq!(
        rule_and_line(&findings),
        [("PGM001", 16), ("PGM109", 8), ("PGM402", 16),],
        "Got:\n  {}",
        common::format_findings(&findings)
    );
}

#[test]
fn unique_column_made_nullable_by_drop_not_null_does_not_stand_in_for_a_primary_key() {
    let findings = common::lint_fixture_rules(
        "catalog-ops",
        &["V002__catalog_ops.sql"],
        &["PGM502", "PGM503"],
    );
    let reported: Vec<(&str, &str)> = findings
        .iter()
        .map(|f| (f.rule_id.as_str(), f.message.as_str()))
        .collect();
    assert_eq!(
        reported,
        [("PGM502", "Table 'feature_flags' has no primary key.")]
    );
}

#[test]
fn hash_index_built_without_concurrently_on_an_existing_table_is_reported_by_pgm001() {
    let findings =
        common::lint_fixture_rules("catalog-ops", &["V003__defaults_and_hash.sql"], &["PGM001"]);
    let reported: Vec<(usize, &str)> = findings
        .iter()
        .map(|f| (f.start_line, f.message.as_str()))
        .collect();
    assert_eq!(
        reported,
        [(
            16,
            "CREATE INDEX on existing table 'orders' should use CONCURRENTLY to avoid \
             holding a SHARE lock that blocks writes."
        )]
    );
}

#[test]
fn test_catalog_ops_hash_index_suppresses_pgm501() {
    // Isolated PGM501 check: V003 adds FK + hash index. The hash index supports
    // equality lookups, so it counts as a covering index and PGM501 must not fire.
    let findings =
        common::lint_fixture_rules("catalog-ops", &["V003__defaults_and_hash.sql"], &["PGM501"]);
    assert!(
        findings.is_empty(),
        "PGM501 should not fire: FK is covered by a hash index. Got: {:?}",
        findings.iter().map(|f| &f.message).collect::<Vec<_>>()
    );
}

#[test]
fn test_catalog_ops_set_default_volatile_fires_pgm006() {
    // V004 does ALTER TABLE orders ALTER COLUMN score SET DEFAULT random().
    // PGM006 should fire at INFO level for volatile SET DEFAULT.
    let findings = common::lint_fixture_rules(
        "catalog-ops",
        &["V004__set_default_volatile.sql"],
        &["PGM006"],
    );
    assert_eq!(
        findings.len(),
        1,
        "PGM006 should fire for SET DEFAULT random(). Got: {:?}",
        findings.iter().map(|f| &f.message).collect::<Vec<_>>()
    );
    assert_eq!(
        findings[0].severity.to_string(),
        "INFO",
        "SET DEFAULT volatile should be INFO, not WARNING"
    );
    assert!(
        findings[0].message.as_str().contains("NOT backfilled"),
        "Message should mention existing rows are NOT backfilled"
    );
}

#[test]
fn add_primary_key_using_another_tables_index_leaves_the_table_without_one() {
    let findings = common::lint_fixture_rules(
        "catalog-ops",
        &["V005__using_index_of_another_table.sql"],
        &["PGM502"],
    );
    let reported: Vec<(&str, &str)> = findings
        .iter()
        .map(|f| (f.rule_id.as_str(), f.message.as_str()))
        .collect();
    assert_eq!(
        reported,
        [("PGM502", "Table 'shipments' has no primary key.")]
    );
}

#[test]
fn create_index_onto_another_tables_index_name_builds_nothing() {
    let findings = common::lint_fixture_rules(
        "catalog-ops",
        &["V006__create_index_onto_taken_name.sql"],
        &["PGM502", "PGM503"],
    );
    let reported: Vec<(&str, &str)> = findings
        .iter()
        .map(|f| (f.rule_id.as_str(), f.message.as_str()))
        .collect();
    assert_eq!(
        reported,
        [("PGM502", "Table 'invoices' has no primary key.")]
    );
}

#[test]
fn earlier_migration_creates_the_temporary_tables_and_indexes_whose_names_the_next_one_reuses() {
    let findings = common::lint_fixture_rules(
        "catalog-ops",
        &["V008__temporary_staging_table.sql"],
        &["PGM402"],
    );
    let reported: Vec<&str> = findings.iter().map(|f| f.message.as_str()).collect();
    assert_eq!(
        reported,
        [
            "CREATE TABLE 'staged_orders' without IF NOT EXISTS will fail if the table \
             already exists.",
            "CREATE INDEX 'staged_orders_idx' without IF NOT EXISTS will fail if the index \
             already exists.",
            "CREATE TABLE 'staged_customers' without IF NOT EXISTS will fail if the table \
             already exists.",
            "CREATE INDEX 'staged_lookup_idx' without IF NOT EXISTS will fail if the index \
             already exists.",
        ]
    );
}

#[test]
fn not_null_table_constraint_makes_its_column_not_null_unless_not_valid() {
    let findings = common::lint_fixture_rules(
        "catalog-ops",
        &["V007__not_null_table_constraint.sql"],
        &["PGM013", "PGM502", "PGM503"],
    );
    let reported: Vec<(&str, &str)> = findings
        .iter()
        .map(|f| (f.rule_id.as_str(), f.message.as_str()))
        .collect();
    assert_eq!(
        reported,
        [
            (
                "PGM013",
                "SET NOT NULL on column 'status' of existing table 'orders' requires an \
                 ACCESS EXCLUSIVE lock and full table scan. Use a CHECK constraint with \
                 NOT VALID, validate it, then set NOT NULL."
            ),
            (
                "PGM503",
                "Table 'ledger' uses UNIQUE NOT NULL instead of PRIMARY KEY. Functionally \
                 equivalent but PRIMARY KEY is conventional and more explicit."
            ),
        ]
    );
}

#[test]
fn unique_identity_and_serial_columns_are_a_unique_not_null_key_until_not_null_is_dropped() {
    let findings = common::lint_fixture_rules(
        "catalog-ops",
        &["V010__identity_and_serial_keys.sql"],
        &["PGM502", "PGM503"],
    );
    let reported: Vec<(&str, &str)> = findings
        .iter()
        .map(|f| (f.rule_id.as_str(), f.message.as_str()))
        .collect();
    assert_eq!(
        reported,
        [
            ("PGM502", "Table 'import_rows' has no primary key."),
            (
                "PGM503",
                "Table 'audit_entries' uses UNIQUE NOT NULL instead of PRIMARY KEY. \
                 Functionally equivalent but PRIMARY KEY is conventional and more explicit."
            ),
            (
                "PGM503",
                "Table 'import_batches' uses UNIQUE NOT NULL instead of PRIMARY KEY. \
                 Functionally equivalent but PRIMARY KEY is conventional and more explicit."
            ),
            (
                "PGM503",
                "Table 'sync_cursors' uses UNIQUE NOT NULL instead of PRIMARY KEY. \
                 Functionally equivalent but PRIMARY KEY is conventional and more explicit."
            ),
        ]
    );
}

#[test]
fn primary_key_using_a_unique_index_on_an_identity_column_sets_no_not_null() {
    let findings = common::lint_fixture_rules(
        "catalog-ops",
        &["V011__identity_key_to_primary_key.sql"],
        &["PGM016"],
    );
    assert_eq!(rule_line_message(&findings), []);
}

#[test]
fn unique_on_the_columns_of_a_dropped_table_level_primary_key_is_a_unique_not_null_key() {
    let findings = common::lint_fixture_rules(
        "catalog-ops",
        &["V012__table_level_and_added_keys.sql"],
        &["PGM502", "PGM503"],
    );
    let reported: Vec<(&str, &str)> = findings
        .iter()
        .map(|f| (f.rule_id.as_str(), f.message.as_str()))
        .collect();
    assert_eq!(
        reported,
        [(
            "PGM503",
            "Table 'price_points' uses UNIQUE NOT NULL instead of PRIMARY KEY. \
             Functionally equivalent but PRIMARY KEY is conventional and more explicit."
        )]
    );
}

#[test]
fn rebuilding_the_index_of_a_table_level_or_added_primary_key_sets_no_not_null() {
    let findings = common::lint_fixture_rules(
        "catalog-ops",
        &["V013__rebuild_primary_key_indexes.sql"],
        &["PGM016"],
    );
    assert_eq!(rule_line_message(&findings), []);
}

#[test]
fn set_not_null_is_reported_only_on_the_columns_that_are_nullable_just_before_it() {
    let findings = common::lint_fixture_rules(
        "catalog-ops",
        &["V014__set_not_null_on_not_null_columns.sql"],
        &["PGM013"],
    );
    let reported: Vec<(usize, &str)> = findings
        .iter()
        .map(|f| (f.start_line, f.message.as_str()))
        .collect();
    assert_eq!(
        reported,
        [
            (
                10,
                "SET NOT NULL on column 'id' of existing table 'import_rows' requires an \
                 ACCESS EXCLUSIVE lock and full table scan. Use a CHECK constraint with \
                 NOT VALID, validate it, then set NOT NULL."
            ),
            (
                12,
                "SET NOT NULL on column 'key' of existing table 'settings' requires an \
                 ACCESS EXCLUSIVE lock and full table scan. Use a CHECK constraint with \
                 NOT VALID, validate it, then set NOT NULL."
            ),
            (
                13,
                "SET NOT NULL on column 'sku' of existing table 'order_lines' requires an \
                 ACCESS EXCLUSIVE lock and full table scan. Use a CHECK constraint with \
                 NOT VALID, validate it, then set NOT NULL."
            ),
        ]
    );
}
