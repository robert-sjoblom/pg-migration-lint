#![doc = include_str!("docs/pgm024.md")]

use crate::message::{Message, finding_message};
use crate::parser::ir::{IrNode, Located};
use crate::rules::listing::listed_quoted;
use crate::rules::partition_parent_lock::{
    LockedParent, ParentLock, ParentLockingStatement, ParentLocks,
};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str =
    "DROP TABLE or CREATE TABLE PARTITION OF locks the parent partitioned table";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm024.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Major;

const SEVERAL_PARENTS_SEVERITY: Severity = Severity::Critical;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let parent_locks = ParentLocks::of_unit(statements, ctx);
    ctx.transaction_windows(statements)
        .iter()
        .flat_map(|window| {
            let reported: Vec<_> = window
                .statement_range()
                .filter_map(|index| {
                    let lock = parent_locks.taken_by(index, ctx)?;
                    let message = locked_parent_message(&lock);
                    Some((&statements[index], lock.parent, message))
                })
                .collect();
            let held_together =
                several_parents_held_together(reported.iter().map(|(_, parent, _)| parent));
            reported
                .into_iter()
                .map(|(stmt, parent, message)| {
                    let finding = match &held_together {
                        Some(held_together) => Finding::new(
                            rule.id(),
                            SEVERAL_PARENTS_SEVERITY,
                            finding_message!(
                                "{message} {held_together}",
                                message,
                                held_together = held_together.clone()
                            ),
                            ctx.file,
                            &stmt.span,
                        ),
                        None => rule.make_finding(message, ctx.file, &stmt.span),
                    };
                    ctx.with_unseen_relation_note(&parent.key, &parent.display_name, finding)
                        .with_dedup_key(parent.key)
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn locked_parent_message(lock: &ParentLock<'_>) -> Message {
    let child = lock.child.display_name();
    let parent = &lock.parent.display_name;
    match lock.statement {
        ParentLockingStatement::DropPartition => finding_message!(
            "DROP TABLE '{child}' is a partition of '{parent}': this acquires ACCESS \
             EXCLUSIVE on '{parent}' for the duration, blocking all reads and writes \
             routed through it until commit — and the data is permanently lost. \
             DETACH PARTITION '{child}' CONCURRENTLY first, then drop the \
             now-standalone table.",
            child,
            parent
        ),
        ParentLockingStatement::CreatePartitionOf => finding_message!(
            "CREATE TABLE '{child}' PARTITION OF '{parent}' acquires ACCESS EXCLUSIVE on \
             '{parent}' for the duration, blocking all reads and writes routed \
             through it until commit. Create '{child}' as a standalone table and \
             ATTACH PARTITION it instead — ATTACH only takes SHARE UPDATE \
             EXCLUSIVE on the parent.",
            child,
            parent
        ),
    }
}

/// The sentences added to each finding of a transaction whose reported
/// statements lock two or more distinct parents. Names each parent once, in
/// the order the transaction first locks it.
fn several_parents_held_together<'p>(
    parents: impl Iterator<Item = &'p LockedParent>,
) -> Option<Message> {
    let mut distinct: Vec<&LockedParent> = Vec::new();
    for parent in parents {
        if !distinct.iter().any(|seen| seen.key == parent.key) {
            distinct.push(parent);
        }
    }
    if distinct.len() < 2 {
        return None;
    }
    let names = listed_quoted(distinct.iter().map(|parent| &parent.display_name));
    Some(finding_message!(
        "The same transaction takes ACCESS EXCLUSIVE on {count} partitioned parents \
         ({names}) and holds each lock until it ends: each parent stays locked while the \
         transaction waits for the next, and if a lock times out, the work on every parent \
         rolls back. If these locks are acceptable, change one parent per transaction, for \
         example one migration per parent.",
        count = distinct.len(),
        names
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::catalog::builder::{CatalogBuilder, rel};
    use crate::input::TransactionMode;
    use crate::parser::ir::*;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{catalog_from_sql, lint_ctx, located, normalized, replayed};
    use rstest::rstest;

    fn rule_id() -> RuleId {
        RuleId::Pgm024
    }

    fn drop_stmt(name: &str) -> Located<IrNode> {
        located(IrNode::DropTable(
            DropTable::test(QualifiedName::unqualified(name)).with_if_exists(false),
        ))
    }

    fn detach_stmt(parent: &str, child: &str, mode: DetachPartitionMode) -> Located<IrNode> {
        located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified(parent),
            actions: vec![AlterTableAction::DetachPartition {
                child: QualifiedName::unqualified(child),
                mode,
            }],
        }))
    }

    fn create_partition_of_stmt(child: &str, parent: &str) -> Located<IrNode> {
        located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified(child))
                .with_columns(vec![ColumnDef::test("id", "bigint").with_nullable(false)])
                .with_partition_of(QualifiedName::unqualified(parent)),
        ))
    }

    #[test]
    fn test_fires_on_drop_of_live_partition_child() {
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .partitioned_by(PartitionStrategy::Range, &["id"]);
            })
            .table("measurements_2023", |t| {
                t.column("id", "bigint", false).partition_of("measurements");
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![drop_stmt("measurements_2023")];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[rstest]
    fn test_no_finding_when_same_unit_detaches_first(
        #[values(
            DetachPartitionMode::Plain,
            DetachPartitionMode::Concurrently,
            DetachPartitionMode::Finalize
        )]
        mode: DetachPartitionMode,
    ) {
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .partitioned_by(PartitionStrategy::Range, &["id"]);
            })
            .table("measurements_2023", |t| {
                t.column("id", "bigint", false).partition_of("measurements");
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            detach_stmt("measurements", "measurements_2023", mode),
            drop_stmt("measurements_2023"),
        ];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "the DROP of a detached child locks no parent, and PGM004 reports a plain DETACH, got: {findings:?}"
        );
    }

    #[test]
    fn test_no_finding_when_parent_created_in_change() {
        // The parent genuinely exists in `catalog_before` (it was already
        // replayed from an earlier file in this same changeset) — the only
        // reason this is suppressed is that `measurements` is still marked
        // as created in this change, which must win over `has_table`.
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .partitioned_by(PartitionStrategy::Range, &["id"]);
            })
            .table("measurements_2023", |t| {
                t.column("id", "bigint", false).partition_of("measurements");
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["measurements"]);

        let stmts = vec![drop_stmt("measurements_2023")];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_no_finding_on_standalone_table_drop() {
        let before = CatalogBuilder::new()
            .table("customers", |t| {
                t.column("id", "bigint", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![drop_stmt("customers")];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_no_finding_when_table_not_in_catalog_before() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![drop_stmt("measurements_2023")];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_fires_on_create_table_partition_of_existing_parent() {
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .partitioned_by(PartitionStrategy::Range, &["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![create_partition_of_stmt(
            "measurements_2025",
            "measurements",
        )];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_no_finding_when_partition_parent_created_in_change() {
        // The parent genuinely exists in `catalog_before` (it was already
        // replayed from an earlier file in this same changeset) — the only
        // reason this is suppressed is that `measurements` is still marked
        // as created in this change, which must win over `has_table`.
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .partitioned_by(PartitionStrategy::Range, &["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["measurements"]);

        let stmts = vec![create_partition_of_stmt(
            "measurements_2025",
            "measurements",
        )];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_no_finding_on_plain_create_table() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("customers"))
                .with_columns(vec![ColumnDef::test("id", "bigint").with_nullable(false)]),
        ))];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_dedup_key_collapses_findings_under_one_parent() {
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .partitioned_by(PartitionStrategy::Range, &["id"]);
            })
            .table("measurements_2023", |t| {
                t.column("id", "bigint", false).partition_of("measurements");
            })
            .table("measurements_2024", |t| {
                t.column("id", "bigint", false).partition_of("measurements");
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            drop_stmt("measurements_2023"),
            drop_stmt("measurements_2024"),
            create_partition_of_stmt("measurements_2025", "measurements"),
        ];

        let findings = rule_id().check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            3,
            "check() itself does not dedup — that's a post-processing step"
        );
        assert!(
            findings
                .iter()
                .all(|f| f.dedup_key == Some(rel("measurements"))),
            "all three findings must share the parent's key so the pipeline's dedup_findings collapses them to one, got: {findings:?}"
        );
    }

    fn measurements_and_readings_partitioned() -> Catalog {
        catalog_from_sql(
            "CREATE TABLE measurements (id bigint NOT NULL) PARTITION BY RANGE (id);
             CREATE TABLE measurements_2023 PARTITION OF measurements
                 FOR VALUES FROM (0) TO (10);
             CREATE TABLE measurements_2024 PARTITION OF measurements
                 FOR VALUES FROM (10) TO (20);
             CREATE TABLE readings (id bigint NOT NULL) PARTITION BY RANGE (id);
             CREATE TABLE readings_2023 PARTITION OF readings FOR VALUES FROM (0) TO (10);
             CREATE SCHEMA audit;
             CREATE TABLE audit.events (id bigint NOT NULL) PARTITION BY RANGE (id);
             CREATE TABLE audit.events_2023 PARTITION OF audit.events
                 FOR VALUES FROM (0) TO (10);
             CREATE TABLE events_2024 PARTITION OF audit.events FOR VALUES FROM (10) TO (20);",
        )
    }

    fn finding_lines(sql: &str, in_tool_transaction: bool) -> Vec<usize> {
        let before = measurements_and_readings_partitioned();
        lint_ctx!(ctx, &before, &before, "migrations/010.sql", txn: in_tool_transaction);
        rule_id()
            .check(&normalized(parse_sql(sql)), &ctx)
            .iter()
            .map(|finding| finding.start_line)
            .collect()
    }

    #[rstest]
    #[case::parent_dropped_after_its_partitions(
        "DROP TABLE measurements_2023;\n\
         DROP TABLE measurements_2024;\n\
         DROP TABLE measurements;"
    )]
    #[case::parent_dropped_in_the_same_statement("DROP TABLE measurements_2023, measurements;")]
    #[case::parent_dropped_before_its_partition(
        "DROP TABLE measurements;\n\
         DROP TABLE IF EXISTS measurements_2023;"
    )]
    #[case::parent_dropped_in_a_later_begin_block(
        "BEGIN;\n\
         DROP TABLE measurements_2023;\n\
         COMMIT;\n\
         BEGIN;\n\
         DROP TABLE measurements;\n\
         COMMIT;"
    )]
    #[case::partition_created_then_parent_dropped(
        "CREATE TABLE measurements_2025 PARTITION OF measurements\n\
             FOR VALUES FROM (20) TO (30);\n\
         DROP TABLE measurements;"
    )]
    #[case::parent_dropped_with_its_schema(
        "DROP TABLE audit.events_2023;\n\
         DROP TABLE events_2024;\n\
         DROP SCHEMA audit CASCADE;"
    )]
    fn no_finding_when_the_unit_drops_the_parent(
        #[case] sql: &str,
        #[values(true, false)] in_tool_transaction: bool,
    ) {
        assert_eq!(finding_lines(sql, in_tool_transaction), Vec::<usize>::new());
    }

    #[rstest]
    #[case::another_parent_is_dropped(
        "DROP TABLE measurements_2023;\n\
         DROP TABLE measurements;\n\
         DROP TABLE readings_2023;",
        &[3]
    )]
    #[case::schema_dropped_without_cascade(
        "DROP TABLE audit.events_2023;\n\
         DROP SCHEMA audit;",
        &[1]
    )]
    #[case::another_schema_dropped(
        "DROP TABLE measurements_2023;\n\
         DROP SCHEMA audit CASCADE;",
        &[1]
    )]
    #[case::parent_renamed_away(
        "DROP TABLE measurements_2023;\n\
         ALTER TABLE measurements RENAME TO measurements_old;",
        &[1]
    )]
    fn fires_when_the_parent_outlives_the_unit(
        #[case] sql: &str,
        #[case] expected_finding_lines: &[usize],
        #[values(true, false)] in_tool_transaction: bool,
    ) {
        assert_eq!(
            finding_lines(sql, in_tool_transaction),
            expected_finding_lines
        );
    }

    fn findings_for(sql: &str, in_tool_transaction: bool) -> Vec<Finding> {
        let before = measurements_and_readings_partitioned();
        lint_ctx!(ctx, &before, &before, "migrations/010.sql", txn: in_tool_transaction);
        rule_id().check(&normalized(parse_sql(sql)), &ctx)
    }

    fn several_parents_sentences(finding: &Finding) -> Option<&str> {
        finding
            .message
            .as_str()
            .find("The same transaction")
            .map(|start| &finding.message.as_str()[start..])
    }

    const HOLDS_MEASUREMENTS_THEN_READINGS: &str = "The same transaction takes ACCESS EXCLUSIVE \
         on 2 partitioned parents ('measurements', 'readings') and holds each lock until it \
         ends: each parent stays locked while the transaction waits for the next, and if a \
         lock times out, the work on every parent rolls back. If these locks are acceptable, \
         change one parent per transaction, for example one migration per parent.";

    fn lines_and_severities(findings: &[Finding]) -> Vec<(usize, Severity)> {
        findings
            .iter()
            .map(|finding| (finding.start_line, finding.severity))
            .collect()
    }

    #[test]
    fn every_finding_of_a_transaction_locking_two_parents_is_critical() {
        let findings = findings_for(
            "DROP TABLE measurements_2023;\n\
             DROP TABLE readings_2023;\n\
             DROP TABLE measurements_2024;",
            true,
        );

        assert_eq!(
            lines_and_severities(&findings),
            [
                (1, Severity::Critical),
                (2, Severity::Critical),
                (3, Severity::Critical)
            ]
        );
    }

    #[test]
    fn every_finding_of_a_transaction_locking_one_parent_is_major() {
        let findings = findings_for(
            "DROP TABLE measurements_2023;\n\
             DROP TABLE measurements_2024;\n\
             CREATE TABLE measurements_2025 PARTITION OF measurements\n\
                 FOR VALUES FROM (20) TO (30);",
            true,
        );

        assert_eq!(
            lines_and_severities(&findings),
            [
                (1, Severity::Major),
                (2, Severity::Major),
                (3, Severity::Major)
            ]
        );
    }

    #[test]
    fn two_parents_locked_in_separate_transactions_are_each_major() {
        let findings = findings_for(
            "DROP TABLE measurements_2023;\n\
             DROP TABLE readings_2023;",
            false,
        );

        assert_eq!(
            lines_and_severities(&findings),
            [(1, Severity::Major), (2, Severity::Major)]
        );
    }

    #[test]
    fn only_the_transaction_that_locks_two_parents_is_critical() {
        let findings = findings_for(
            "DROP TABLE measurements_2023;\n\
             COMMIT;\n\
             DROP TABLE measurements_2024;\n\
             DROP TABLE readings_2023;",
            true,
        );

        assert_eq!(
            lines_and_severities(&findings),
            [
                (1, Severity::Major),
                (3, Severity::Critical),
                (4, Severity::Critical)
            ]
        );
    }

    #[rstest]
    fn one_drop_table_of_partitions_of_two_parents_is_critical(
        #[values(true, false)] run_in_transaction: bool,
    ) {
        let findings = findings_for(
            "DROP TABLE measurements_2023, readings_2023;",
            run_in_transaction,
        );

        assert_eq!(
            findings
                .iter()
                .map(|finding| (finding.dedup_key.clone(), finding.severity))
                .collect::<Vec<_>>(),
            [
                (Some(rel("measurements")), Severity::Critical),
                (Some(rel("readings")), Severity::Critical)
            ]
        );
    }

    #[rstest]
    fn drop_of_a_partition_whose_detach_the_unit_finalizes_first_is_not_reported(
        #[values(true, false)] in_tool_transaction: bool,
    ) {
        let findings = findings_for(
            "ALTER TABLE measurements DETACH PARTITION measurements_2023 FINALIZE;\n\
             DROP TABLE measurements_2023;",
            in_tool_transaction,
        );

        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn drop_of_a_partition_whose_detach_an_earlier_migration_finalized_is_not_reported() {
        let before = replayed(
            &measurements_and_readings_partitioned(),
            &normalized(parse_sql(
                "ALTER TABLE measurements DETACH PARTITION measurements_2023 FINALIZE;",
            )),
        );
        lint_ctx!(ctx, &before, &before, "migrations/011.sql");

        let findings = rule_id().check(
            &normalized(parse_sql("DROP TABLE measurements_2023;")),
            &ctx,
        );

        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn a_parent_locked_only_by_a_plain_detach_leaves_the_other_parent_major() {
        let findings = findings_for(
            "DROP TABLE measurements_2023;\n\
             ALTER TABLE readings DETACH PARTITION readings_2023;",
            true,
        );

        assert_eq!(lines_and_severities(&findings), [(1, Severity::Major)]);
    }

    #[test]
    fn each_finding_of_a_begin_block_locking_two_parents_names_both() {
        let findings = findings_for(
            "BEGIN;\n\
             DROP TABLE measurements_2023;\n\
             CREATE TABLE readings_2025 PARTITION OF readings FOR VALUES FROM (20) TO (30);\n\
             COMMIT;",
            false,
        );

        insta::assert_yaml_snapshot!(findings);
    }

    #[rstest]
    #[case::one_transaction_per_file(
        "DROP TABLE measurements_2023;\n\
         DROP TABLE readings_2023;",
        true
    )]
    #[case::one_drop_table_outside_a_transaction_block(
        "DROP TABLE measurements_2023, readings_2023;",
        false
    )]
    #[case::begin_block_under_one_transaction_per_file(
        "BEGIN;\n\
         DROP TABLE measurements_2023;\n\
         DROP TABLE readings_2023;\n\
         COMMIT;",
        true
    )]
    fn each_finding_names_both_parents_locked_in_one_transaction(
        #[case] sql: &str,
        #[case] in_tool_transaction: bool,
    ) {
        let findings = findings_for(sql, in_tool_transaction);

        assert_eq!(
            findings
                .iter()
                .map(several_parents_sentences)
                .collect::<Vec<_>>(),
            [
                Some(HOLDS_MEASUREMENTS_THEN_READINGS),
                Some(HOLDS_MEASUREMENTS_THEN_READINGS)
            ]
        );
    }

    #[test]
    fn two_unseen_parents_locked_in_one_transaction_are_critical_with_the_unseen_table_note_last() {
        let no_history = Catalog::new();
        lint_ctx!(ctx, &no_history, &no_history, "migrations/010.sql", txn: true);
        let findings = rule_id().check(
            &normalized(parse_sql(
                "CREATE TABLE events_2025 PARTITION OF events FOR VALUES FROM (1) TO (2);\n\
                 CREATE TABLE audits_2025 PARTITION OF audits FOR VALUES FROM (1) TO (2);",
            )),
            &ctx,
        );

        let several_parents = "The same transaction takes ACCESS EXCLUSIVE on 2 partitioned \
             parents ('events', 'audits') and holds each lock until it ends: each parent stays \
             locked while the transaction waits for the next, and if a lock times out, the work \
             on every parent rolls back. If these locks are acceptable, change one parent per \
             transaction, for example one migration per parent.";
        let note_for = |parent: &str| {
            format!(
                "{several_parents} The linter has not seen '{parent}' created in the migration \
                 history: it assumes the table exists and knows nothing else about it."
            )
        };
        assert_eq!(
            lines_and_severities(&findings),
            [(1, Severity::Critical), (2, Severity::Critical)]
        );
        assert_eq!(
            findings
                .iter()
                .map(several_parents_sentences)
                .collect::<Vec<_>>(),
            [
                Some(note_for("events").as_str()),
                Some(note_for("audits").as_str())
            ]
        );
    }

    fn findings_for_sql_sent_as_one_query(sql: &str) -> Vec<Finding> {
        let before = measurements_and_readings_partitioned();
        lint_ctx!(ctx, &before, &before, "migrations/010.sql", mode: TransactionMode::OneQueryPerFile);
        rule_id().check(&normalized(parse_sql(sql)), &ctx)
    }

    #[rstest]
    #[case::one_statement_per_parent(
        "DROP TABLE measurements_2023;\n\
         DROP TABLE readings_2023;"
    )]
    #[case::one_drop_table_alone_in_the_query("DROP TABLE measurements_2023, readings_2023;")]
    #[case::one_begin_block_per_parent_without_a_commit_between(
        "BEGIN;\n\
         DROP TABLE measurements_2023;\n\
         BEGIN;\n\
         DROP TABLE readings_2023;\n\
         COMMIT;"
    )]
    fn each_finding_names_both_parents_locked_in_one_query(#[case] sql: &str) {
        let findings = findings_for_sql_sent_as_one_query(sql);

        assert_eq!(
            findings
                .iter()
                .map(several_parents_sentences)
                .collect::<Vec<_>>(),
            [
                Some(HOLDS_MEASUREMENTS_THEN_READINGS),
                Some(HOLDS_MEASUREMENTS_THEN_READINGS)
            ]
        );
    }

    #[test]
    fn two_parents_locked_by_separate_statements_of_one_query_are_each_critical() {
        let findings = findings_for_sql_sent_as_one_query(
            "DROP TABLE measurements_2023;\n\
             DROP TABLE readings_2023;",
        );

        assert_eq!(
            lines_and_severities(&findings),
            [(1, Severity::Critical), (2, Severity::Critical)]
        );
    }

    #[test]
    fn commit_between_two_parents_in_one_query_keeps_the_single_parent_message() {
        let findings = findings_for_sql_sent_as_one_query(
            "DROP TABLE measurements_2023;\n\
             COMMIT;\n\
             DROP TABLE readings_2023;",
        );

        assert_eq!(
            findings
                .iter()
                .map(several_parents_sentences)
                .collect::<Vec<_>>(),
            [None, None]
        );
    }

    #[rstest]
    #[case::one_autocommit_statement_per_parent(
        "DROP TABLE measurements_2023;\n\
         DROP TABLE readings_2023;",
        false
    )]
    #[case::one_begin_block_per_parent(
        "BEGIN;\n\
         DROP TABLE measurements_2023;\n\
         COMMIT;\n\
         BEGIN;\n\
         DROP TABLE readings_2023;\n\
         COMMIT;",
        false
    )]
    #[case::commit_between_the_parents_under_one_transaction_per_file(
        "DROP TABLE measurements_2023;\n\
         COMMIT;\n\
         DROP TABLE readings_2023;",
        true
    )]
    fn two_parents_locked_in_separate_transactions_keep_the_single_parent_message(
        #[case] sql: &str,
        #[case] in_tool_transaction: bool,
    ) {
        let findings = findings_for(sql, in_tool_transaction);

        assert_eq!(
            findings
                .iter()
                .map(several_parents_sentences)
                .collect::<Vec<_>>(),
            [None, None]
        );
    }

    #[test]
    fn one_parent_locked_by_several_statements_of_one_transaction_keeps_the_single_parent_message()
    {
        let findings = findings_for(
            "DROP TABLE measurements_2023;\n\
             DROP TABLE measurements_2024;\n\
             CREATE TABLE measurements_2025 PARTITION OF measurements\n\
                 FOR VALUES FROM (20) TO (30);",
            true,
        );

        assert_eq!(
            findings
                .iter()
                .map(several_parents_sentences)
                .collect::<Vec<_>>(),
            [None, None, None]
        );
    }

    #[test]
    fn names_each_parent_once_in_the_order_the_transaction_first_locks_it() {
        let findings = findings_for(
            "DROP TABLE readings_2023;\n\
             DROP TABLE measurements_2023;\n\
             CREATE TABLE readings_2025 PARTITION OF readings FOR VALUES FROM (20) TO (30);\n\
             DROP TABLE measurements_2024;",
            true,
        );

        let holds_readings_then_measurements = HOLDS_MEASUREMENTS_THEN_READINGS.replace(
            "('measurements', 'readings')",
            "('readings', 'measurements')",
        );
        assert_eq!(
            findings
                .iter()
                .map(several_parents_sentences)
                .collect::<Vec<_>>(),
            [Some(holds_readings_then_measurements.as_str()); 4]
        );
    }

    #[test]
    fn parents_with_the_same_bare_name_in_two_schemas_are_both_named() {
        let before = catalog_from_sql(
            "CREATE TABLE readings (id bigint NOT NULL) PARTITION BY RANGE (id);
             CREATE SCHEMA audit;
             CREATE TABLE audit.readings (id bigint NOT NULL) PARTITION BY RANGE (id);",
        );
        lint_ctx!(ctx, &before, &before, "migrations/010.sql", txn: true);

        let findings = rule_id().check(
            &normalized(parse_sql(
                "CREATE TABLE readings_2025 PARTITION OF readings FOR VALUES FROM (20) TO (30);\n\
                 CREATE TABLE audit.readings_2025 PARTITION OF audit.readings\n\
                     FOR VALUES FROM (20) TO (30);",
            )),
            &ctx,
        );

        let holds_both_readings = HOLDS_MEASUREMENTS_THEN_READINGS.replace(
            "('measurements', 'readings')",
            "('readings', 'audit.readings')",
        );
        assert_eq!(
            findings
                .iter()
                .map(several_parents_sentences)
                .collect::<Vec<_>>(),
            [Some(holds_both_readings.as_str()); 2]
        );
    }

    #[test]
    fn a_parent_locked_only_by_a_plain_detach_is_not_counted_with_the_others() {
        let findings = findings_for(
            "DROP TABLE measurements_2023;\n\
             ALTER TABLE readings DETACH PARTITION readings_2023;",
            true,
        );

        assert_eq!(
            findings
                .iter()
                .map(|finding| (finding.start_line, several_parents_sentences(finding)))
                .collect::<Vec<_>>(),
            [(1, None)]
        );
    }

    #[test]
    fn a_parent_the_unit_drops_is_not_counted_with_the_others() {
        let findings = findings_for(
            "DROP TABLE measurements_2023;\n\
             DROP TABLE readings_2023;\n\
             DROP TABLE readings;",
            true,
        );

        assert_eq!(
            findings
                .iter()
                .map(|finding| (finding.start_line, several_parents_sentences(finding)))
                .collect::<Vec<_>>(),
            [(1, None)]
        );
    }

    #[test]
    fn a_transaction_locking_two_parents_does_not_change_the_message_in_the_units_other_transactions()
     {
        let findings = findings_for(
            "DROP TABLE measurements_2023;\n\
             COMMIT;\n\
             DROP TABLE measurements_2024;\n\
             DROP TABLE readings_2023;",
            true,
        );

        assert_eq!(
            findings
                .iter()
                .map(|finding| (finding.start_line, several_parents_sentences(finding)))
                .collect::<Vec<_>>(),
            [
                (1, None),
                (3, Some(HOLDS_MEASUREMENTS_THEN_READINGS)),
                (4, Some(HOLDS_MEASUREMENTS_THEN_READINGS))
            ]
        );
    }

    fn two_level_partitioning() -> Catalog {
        catalog_from_sql(
            "CREATE TABLE metrics (id bigint NOT NULL, region int NOT NULL)
                 PARTITION BY RANGE (id);
             CREATE TABLE metrics_2023 PARTITION OF metrics FOR VALUES FROM (0) TO (10)
                 PARTITION BY LIST (region);
             CREATE TABLE metrics_2023_eu PARTITION OF metrics_2023 FOR VALUES IN (1);",
        )
    }

    #[test]
    fn no_finding_when_the_unit_drops_an_ancestor_of_the_parent() {
        let before = two_level_partitioning();
        lint_ctx!(ctx, &before, &before, "migrations/010.sql");

        let stmts = normalized(parse_sql(
            "DROP TABLE metrics_2023_eu;\n\
             DROP TABLE metrics;",
        ));

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn fires_on_the_drop_of_a_partitioned_partition_whose_own_parent_outlives_the_unit() {
        let before = two_level_partitioning();
        lint_ctx!(ctx, &before, &before, "migrations/010.sql");

        let stmts = normalized(parse_sql(
            "DROP TABLE metrics_2023_eu;\n\
             DROP TABLE metrics_2023;",
        ));

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn parents_beyond_the_tenth_are_counted_and_not_named() {
        let history: String = (1..=12)
            .map(|n| format!("CREATE TABLE parent_{n} (id bigint) PARTITION BY RANGE (id);\n"))
            .collect();
        let change: String = (1..=12)
            .map(|n| {
                format!(
                    "CREATE TABLE parent_{n}_low PARTITION OF parent_{n} \
                     FOR VALUES FROM (0) TO (10);\n"
                )
            })
            .collect();
        let messages =
            crate::rules::test_helpers::messages_for_change(RuleId::Pgm024, &history, &change);
        assert_eq!(messages.len(), 12);
        insta::assert_yaml_snapshot!(messages.first());
    }
}
