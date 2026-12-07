mod common;

use rstest::rstest;

/// V002 drops NOT NULL from `key` and drops the FK `fk_customer`.
/// After replay, PGM503 should not fire (key is nullable) and
/// PGM501 should not fire (no FK added in V002).
#[rstest]
#[case::pgm503_not_triggered_after_drop_not_null(
    "PGM503",
    "PGM503 should NOT fire for settings: key is now nullable after DROP NOT NULL"
)]
#[case::drop_constraint_removes_fk(
    "PGM501",
    "PGM501 should NOT fire: V002 adds no FK, and the baseline FK was dropped"
)]
fn test_catalog_ops_v002_no_finding(#[case] rule: &str, #[case] reason: &str) {
    let findings = common::lint_fixture_rules("catalog-ops", &["V002__catalog_ops.sql"], &[rule]);
    assert!(
        findings.is_empty(),
        "{reason}. Got {} finding(s): {:?}",
        findings.len(),
        findings.iter().map(|f| &f.message).collect::<Vec<_>>()
    );
}

#[test]
fn test_catalog_ops_pipeline_runs_cleanly() {
    // Verify the full pipeline doesn't panic on DROP CONSTRAINT,
    // VALIDATE CONSTRAINT, and DROP NOT NULL.
    let findings = common::lint_fixture("catalog-ops", &["V002__catalog_ops.sql"]);
    // We don't assert exact findings — just that the pipeline completes.
    // No PGM503 for settings (key is now nullable), no PGM501 (no FK added in V002).
    let rule_ids: Vec<&str> = findings.iter().map(|f| f.rule_id.as_str()).collect();
    assert!(
        !rule_ids.contains(&"PGM503"),
        "PGM503 should not fire for settings after DROP NOT NULL"
    );
}

#[test]
fn test_catalog_ops_set_drop_default_and_hash_index() {
    // V003 exercises SET DEFAULT, DROP DEFAULT, re-adds an FK, and creates a hash index.
    // Expected findings:
    //   - PGM001: CREATE INDEX without CONCURRENTLY on existing table
    //   - PGM501: does NOT fire (hash index supports equality lookups, so it covers the FK)
    let findings = common::lint_fixture("catalog-ops", &["V003__defaults_and_hash.sql"]);
    let rule_ids: Vec<&str> = findings.iter().map(|f| f.rule_id.as_str()).collect();
    assert!(
        rule_ids.contains(&"PGM001"),
        "PGM001 should fire for CREATE INDEX without CONCURRENTLY on existing table"
    );
    assert!(
        !rule_ids.contains(&"PGM501"),
        "PGM501 should NOT fire: hash index satisfies FK coverage. Got: {:?}",
        rule_ids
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
        findings[0].message.contains("NOT backfilled"),
        "Message should mention existing rows are NOT backfilled"
    );
}

#[test]
fn add_primary_key_using_another_tables_index_is_rejected_and_leaves_the_table_without_one() {
    let findings = common::lint_fixture_rules(
        "catalog-ops",
        &["V005__using_index_of_another_table.sql"],
        &["PGM027", "PGM502"],
    );
    let reported: Vec<(&str, &str)> = findings
        .iter()
        .map(|f| (f.rule_id.as_str(), f.message.as_str()))
        .collect();
    assert_eq!(
        reported,
        [
            (
                "PGM027",
                "ADD PRIMARY KEY USING INDEX 'customers_id_idx' on table 'shipments' fails: \
                 the index belongs to table 'customers'."
            ),
            ("PGM502", "Table 'shipments' has no primary key."),
        ]
    );
}

#[test]
fn create_index_onto_another_tables_index_name_is_rejected_and_builds_nothing() {
    let findings = common::lint_fixture_rules(
        "catalog-ops",
        &["V006__create_index_onto_taken_name.sql"],
        &["PGM027", "PGM502", "PGM503"],
    );
    let reported: Vec<(&str, &str)> = findings
        .iter()
        .map(|f| (f.rule_id.as_str(), f.message.as_str()))
        .collect();
    assert_eq!(
        reported,
        [
            (
                "PGM027",
                "CREATE INDEX 'customers_id_idx' on table 'invoices' fails: \
                 index 'customers_id_idx' on table 'customers' already has that name."
            ),
            ("PGM502", "Table 'invoices' has no primary key."),
        ]
    );
}

#[test]
fn temporary_relations_take_no_name_from_permanent_ones_or_from_an_earlier_migration() {
    let findings = common::lint_fixture_rules(
        "catalog-ops",
        &["V009__temporary_names_reused.sql"],
        &["PGM027"],
    );
    let reported: Vec<(usize, &str)> = findings
        .iter()
        .map(|f| (f.start_line, f.message.as_str()))
        .collect();
    assert_eq!(
        reported,
        [(
            12,
            "Renaming table 'invoices' to 'customers' fails: \
             table 'customers' already has that name."
        )]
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
