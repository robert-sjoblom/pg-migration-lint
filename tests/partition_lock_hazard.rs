mod common;

/// Reproduces live observation: a real 5-parent,
/// 20-quarterly-child-to-5-yearly-child repartition inside one BEGIN/COMMIT
/// used to produce 62 findings (PGM201 x20, PGM401 x20, PGM402 x14, PGM501
/// x4, PGM502 x2, PGM508 x2) and not one mentioned locks, the parent, or
/// blocking.
#[test]
fn test_repartition_reports_each_parent_once_in_one_grouped_pgm024_finding() {
    let findings = common::lint_fixture_rules(
        "partition-lock-hazard",
        &["V002__repartition.sql"],
        &["PGM024"],
    );

    assert_eq!(
        findings.len(),
        1,
        "the default group_threshold of 5 merges the five findings, one per parent, into one. Got:\n  {}",
        common::format_findings(&findings)
    );
    let group = &findings[0];
    assert_eq!(
        group.severity,
        pg_migration_lint::Severity::Critical,
        "a transaction that locks five parents is Critical, which keeps the default fail_on=\"critical\" gate red. Got:\n  {}",
        common::format_findings(&findings)
    );

    let holds_all_five_parents = "The same transaction takes ACCESS EXCLUSIVE on 5 partitioned \
         parents ('preliminary_postings', 'transaction_references', 'booking_information', \
         'preliminary_vouchers', 'transactions') and holds each lock until it ends: each parent \
         stays locked while the transaction waits for the next, and if a lock times out, the \
         work on every parent rolls back. If these locks are acceptable, change one parent per \
         transaction, for example one migration per parent.";
    let locations: Vec<_> = group.locations().collect();
    assert_eq!(
        locations
            .iter()
            .map(|location| several_parents_sentence(location.message.as_str()))
            .collect::<Vec<_>>(),
        [Some(holds_all_five_parents); 5],
        "20 DROP TABLEs + 5 CREATE TABLE ... PARTITION OF statements across 5 distinct parents should dedup to exactly 5 locations, one per parent"
    );
}

#[test]
fn test_repartition_reports_one_pgm024_finding_per_parent_with_grouping_off() {
    let mut config = common::only_rules(&["PGM024"]);
    config.output.group_threshold = 0;

    let findings =
        common::lint_fixture("partition-lock-hazard", &["V002__repartition.sql"], &config);

    assert_eq!(
        findings
            .iter()
            .map(|finding| finding.severity)
            .collect::<Vec<_>>(),
        [pg_migration_lint::Severity::Critical; 5],
        "Got:\n  {}",
        common::format_findings(&findings)
    );
}

fn several_parents_sentences(finding: &pg_migration_lint::Finding) -> Option<&str> {
    several_parents_sentence(finding.message.as_str())
}

fn several_parents_sentence(message: &str) -> Option<&str> {
    message
        .find("The same transaction")
        .map(|start| &message[start..])
}

#[test]
fn test_parents_locked_alone_then_together_keep_the_critical_findings_of_the_shared_transaction() {
    let findings = common::lint_fixture_rules(
        "partition-lock-hazard",
        &["V005__parents_locked_alone_then_together.sql"],
        &["PGM024"],
    );

    let holds_both_parents = "The same transaction takes ACCESS EXCLUSIVE on 2 partitioned \
         parents ('transaction_references', 'booking_information') and holds each lock until it \
         ends: each parent stays locked while the transaction waits for the next, and if a lock \
         times out, the work on every parent rolls back. If these locks are acceptable, change \
         one parent per transaction, for example one migration per parent.";
    assert_eq!(
        findings
            .iter()
            .map(|finding| (
                finding.start_line,
                finding.severity,
                several_parents_sentences(finding)
            ))
            .collect::<Vec<_>>(),
        [
            (
                9,
                pg_migration_lint::Severity::Critical,
                Some(holds_both_parents)
            ),
            (
                11,
                pg_migration_lint::Severity::Critical,
                Some(holds_both_parents)
            )
        ]
    );
}

/// End-to-end regression test for the same-unit DETACH-then-DROP guard,
/// run through the real parser and `normalize::resolve_units` rather than
/// hand-built IR, so it can catch a regression in name resolution's handling
/// of `AlterTableAction::DetachPartition`'s `child` field.
#[test]
fn test_safe_detach_then_drop_no_finding() {
    let findings = common::lint_fixture_rules(
        "partition-lock-hazard",
        &["V003__safe_detach_then_drop.sql"],
        &["PGM024"],
    );

    assert!(
        findings.is_empty(),
        "DETACH PARTITION CONCURRENTLY then DROP TABLE in the same file is the safe pattern \
         PGM004 recommends — PGM024 must not fire on it. Got:\n  {}",
        common::format_findings(&findings)
    );
}

#[test]
fn test_dropping_whole_hierarchies_partitions_first_reports_only_the_drops() {
    let findings = common::lint_fixture_rules(
        "partition-lock-hazard",
        &["V004__drop_whole_hierarchies.sql"],
        &["PGM024", "PGM201"],
    );

    let reported: Vec<(String, usize)> = findings
        .iter()
        .map(|finding| (finding.rule_id.to_string(), finding.start_line))
        .collect();
    let each_drop_table = [1, 2, 3, 4].map(|line| ("PGM201".to_string(), line));
    assert_eq!(
        reported,
        each_drop_table,
        "the file drops both parents, so no partition statement locks a parent that outlives \
         it, while PGM201 still reports each DROP TABLE. Got:\n  {}",
        common::format_findings(&findings)
    );
}
