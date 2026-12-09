mod common;

/// Reproduces live observation: a real 5-parent,
/// 20-quarterly-child-to-5-yearly-child repartition inside one BEGIN/COMMIT
/// used to produce 62 findings (PGM201 x20, PGM401 x20, PGM402 x14, PGM501
/// x4, PGM502 x2, PGM508 x2) and not one mentioned locks, the parent, or
/// blocking.
#[test]
fn test_repartition_reports_one_pgm024_finding_per_parent() {
    let findings = common::lint_fixture_rules(
        "partition-lock-hazard",
        &["V002__repartition.sql"],
        &["PGM024"],
    );

    assert_eq!(
        findings.len(),
        5,
        "20 DROP TABLEs + 5 CREATE TABLE ... PARTITION OF statements across 5 distinct parents should dedup to exactly 5 findings, one per parent. Got:\n  {}",
        common::format_findings(&findings)
    );

    for finding in &findings {
        assert_eq!(
            finding.severity,
            pg_migration_lint::Severity::Critical,
            "PGM024 must stay Critical to keep the default fail_on=\"critical\" gate red. Got:\n  {}",
            common::format_findings(&findings)
        );
    }
}

#[test]
fn test_repartition_reports_one_pgm026_finding_naming_all_five_parents() {
    let findings = common::lint_fixture_rules(
        "partition-lock-hazard",
        &["V002__repartition.sql"],
        &["PGM026"],
    );

    let [finding] = findings.as_slice() else {
        panic!(
            "one BEGIN/COMMIT block locking 5 parents is one transaction, so exactly one \
             PGM026 finding. Got:\n  {}",
            common::format_findings(&findings)
        );
    };
    assert_eq!(
        finding.start_line, 5,
        "PGM026 belongs on the first DROP TABLE, not on BEGIN"
    );
    assert_eq!(finding.severity, pg_migration_lint::Severity::Critical);
    assert!(
        finding.message.contains(
            "on 5 partitioned parents ('preliminary_postings', 'transaction_references', \
             'booking_information', 'preliminary_vouchers', 'transactions')"
        ),
        "the message names each parent once, in the order the transaction first locks it. \
         Got:\n  {}",
        finding.message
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
        &["PGM024", "PGM026", "PGM201"],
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

/// The recovery from an interrupted `DETACH ... CONCURRENTLY`: `FINALIZE`
/// makes the child standalone, so the following DROP locks no parent. Replay
/// must clear the child's `parent_table` for PGM024 to stay silent. Before
/// `FINALIZE` parsed as a detach, the child stayed attached and PGM024 fired.
#[test]
fn test_finalize_then_drop_no_finding() {
    let findings = common::lint_fixture_rules(
        "partition-lock-hazard",
        &["V005__finalize_then_drop.sql"],
        &["PGM024"],
    );

    assert!(
        findings.is_empty(),
        "DETACH PARTITION ... FINALIZE then DROP TABLE completes the safe detach, so the \
         DROP locks no parent and PGM024 must not fire. Got:\n  {}",
        common::format_findings(&findings)
    );
}
