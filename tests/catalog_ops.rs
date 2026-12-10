mod common;

#[test]
fn dropping_a_foreign_key_and_its_covering_index_together_reports_no_lost_coverage() {
    let findings =
        common::lint_fixture_rules("catalog-ops", &["V002__catalog_ops.sql"], &["PGM501"]);
    assert!(
        findings.is_empty(),
        "DROP CONSTRAINT removed fk_customer, so DROP INDEX idx_orders_customer_id leaves \
         no foreign key uncovered. Got:\n  {}",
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
            15,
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
