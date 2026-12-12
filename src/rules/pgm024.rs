#![doc = include_str!("docs/pgm024.md")]

use crate::parser::ir::{IrNode, Located};
use crate::rules::partition_parent_lock::{ParentLockingStatement, ParentLocks};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str =
    "DROP TABLE or CREATE TABLE PARTITION OF locks the parent partitioned table";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm024.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Critical;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let parent_locks = ParentLocks::of_unit(statements);
    statements
        .iter()
        .filter_map(|stmt| {
            let lock = parent_locks.taken_by(&stmt.node, ctx)?;
            let child = lock.child.display_name();
            let parent = &lock.parent.display_name;
            let message = match lock.statement {
                ParentLockingStatement::DropPartition => format!(
                    "DROP TABLE '{child}' is a partition of '{parent}': this acquires ACCESS \
                     EXCLUSIVE on '{parent}' for the duration, blocking all reads and writes \
                     routed through it until commit — and the data is permanently lost. \
                     DETACH PARTITION '{child}' CONCURRENTLY first, then drop the \
                     now-standalone table.",
                ),
                ParentLockingStatement::CreatePartitionOf => format!(
                    "CREATE TABLE '{child}' PARTITION OF '{parent}' acquires ACCESS EXCLUSIVE on \
                     '{parent}' for the duration, blocking all reads and writes routed \
                     through it until commit. Create '{child}' as a standalone table and \
                     ATTACH PARTITION it instead — ATTACH only takes SHARE UPDATE \
                     EXCLUSIVE on the parent.",
                ),
                // PGM004 reports a plain DETACH PARTITION.
                ParentLockingStatement::PlainDetachPartition => return None,
            };
            Some(
                rule.make_finding(message, ctx.file, &stmt.span)
                    .with_dedup_key(lock.parent.key),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::catalog::builder::{CatalogBuilder, rel};
    use crate::parser::ir::*;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{catalog_from_sql, lint_ctx, located, normalized};
    use rstest::rstest;

    fn rule_id() -> RuleId {
        RuleId::Pgm024
    }

    fn drop_stmt(name: &str) -> Located<IrNode> {
        located(IrNode::DropTable(
            DropTable::test(QualifiedName::unqualified(name)).with_if_exists(false),
        ))
    }

    fn detach_stmt(parent: &str, child: &str, concurrent: bool) -> Located<IrNode> {
        located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified(parent),
            actions: vec![AlterTableAction::DetachPartition {
                child: QualifiedName::unqualified(child),
                concurrent,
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
    fn test_no_finding_when_same_unit_detaches_first(#[values(true, false)] concurrent: bool) {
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
            detach_stmt("measurements", "measurements_2023", concurrent),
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

    fn finding_lines(sql: &str, run_in_transaction: bool) -> Vec<usize> {
        let before = measurements_and_readings_partitioned();
        lint_ctx!(ctx, &before, &before, "migrations/010.sql", txn: run_in_transaction);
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
        #[values(true, false)] run_in_transaction: bool,
    ) {
        assert_eq!(finding_lines(sql, run_in_transaction), Vec::<usize>::new());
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
        #[values(true, false)] run_in_transaction: bool,
    ) {
        assert_eq!(
            finding_lines(sql, run_in_transaction),
            expected_finding_lines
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
}
