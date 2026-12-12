mod common;

use pg_migration_lint::{RuleId, Severity};

const INDEX_ORDERS: &str = "V10__index_orders.sql";

#[test]
fn an_index_in_v10_on_a_table_from_v2_needs_concurrently() {
    let findings = common::lint_fixture("unpadded-versions", &[INDEX_ORDERS]);

    let pgm001_severities: Vec<Severity> = findings
        .iter()
        .filter(|finding| finding.file.ends_with(INDEX_ORDERS))
        .filter(|finding| finding.rule_id == RuleId::Pgm001)
        .map(|finding| finding.severity)
        .collect();

    assert_eq!(
        pgm001_severities,
        [Severity::Critical],
        "V2 creates orders before V10 runs, so its CREATE INDEX needs CONCURRENTLY. Got:\n  {}",
        common::format_findings(&findings)
    );
}
