#![doc = include_str!("docs/pgm004.md")]

use crate::message::finding_message;
use crate::parser::ir::{AlterTableAction, DetachPartitionMode, IrNode, Located};
use crate::rules::{Finding, LintContext, Rule, Severity, TableScope, alter_table_check};

pub(super) const DESCRIPTION: &str = "DETACH PARTITION on existing table without CONCURRENTLY";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm004.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Critical;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    alter_table_check::check_alter_actions(
        statements,
        ctx,
        TableScope::ExcludeCreatedInChange,
        |at, action, stmt, ctx| {
            if let AlterTableAction::DetachPartition {
                mode: DetachPartitionMode::Plain,
                ..
            } = action
            {
                vec![rule.make_finding(
                    finding_message!(
                        "DETACH PARTITION on existing partitioned table '{table}' \
                         without CONCURRENTLY acquires ACCESS EXCLUSIVE on the \
                         entire table, blocking all reads and writes. Use \
                         DETACH PARTITION ... CONCURRENTLY.",
                        table = at.name.display_name()
                    ),
                    ctx.file,
                    &stmt.span,
                )]
            } else {
                vec![]
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::catalog::builder::CatalogBuilder;
    use crate::parser::ir::*;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{lint_ctx, located, normalized};

    /// Helper to build an ALTER TABLE ... DETACH PARTITION statement.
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

    fn rule_id() -> RuleId {
        RuleId::Pgm004
    }

    #[test]
    fn test_fires_on_existing_parent() {
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .partitioned_by(PartitionStrategy::Range, &["ts"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![detach_stmt(
            "measurements",
            "measurements_2023",
            DetachPartitionMode::Plain,
        )];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_no_finding_with_concurrently() {
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .partitioned_by(PartitionStrategy::Range, &["ts"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![detach_stmt(
            "measurements",
            "measurements_2023",
            DetachPartitionMode::Concurrently,
        )];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn finalize_of_an_interrupted_concurrent_detach_is_not_reported() {
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .partitioned_by(PartitionStrategy::Range, &["ts"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql(
            "ALTER TABLE measurements DETACH PARTITION measurements_2023 FINALIZE;",
        ));

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn test_no_finding_on_new_parent() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .partitioned_by(PartitionStrategy::Range, &["ts"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["measurements"]);

        let stmts = vec![detach_stmt(
            "measurements",
            "measurements_2023",
            DetachPartitionMode::Plain,
        )];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_fires_when_the_history_never_creates_the_parent() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![detach_stmt(
            "measurements",
            "measurements_2023",
            DetachPartitionMode::Plain,
        )];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }
}
