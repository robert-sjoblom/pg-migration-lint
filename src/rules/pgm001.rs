#![doc = include_str!("docs/pgm001.md")]

use crate::parser::ir::{IrNode, Located};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "Missing CONCURRENTLY on CREATE INDEX";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm001.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Critical;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let mut findings = Vec::new();

    for stmt in statements {
        if let IrNode::CreateIndex(ref ci) = stmt.node {
            if ci.concurrent {
                continue;
            }

            let table_key = ci.table_name.relation();

            // Only flag if table exists in catalog_before (pre-existing)
            // AND was not created in the current set of changed files.
            if ctx.is_existing_table(table_key) {
                let is_partitioned = ctx
                    .catalog_before
                    .get_table(table_key)
                    .map(|t| t.is_partitioned)
                    .unwrap_or(false);

                // On a partitioned parent, ON ONLY creates an invalid index on
                // the parent alone: the first step of the partition index
                // pattern. On any other table ONLY changes nothing
                // (`verify/tests/partitions/pgm001_index_only_plain_table.sql`).
                if ci.only && is_partitioned {
                    continue;
                }

                if is_partitioned {
                    findings.push(rule.make_finding(
                        format!(
                            "CREATE INDEX on partitioned table '{}' will lock all partitions. \
                             Use CREATE INDEX ON ONLY, then CREATE INDEX CONCURRENTLY on each \
                             partition, then ALTER INDEX ... ATTACH PARTITION.",
                            ci.table_name.display_name()
                        ),
                        ctx.file,
                        &stmt.span,
                    ));
                } else {
                    findings.push(rule.make_finding(
                        format!(
                            "CREATE INDEX on existing table '{}' should use CONCURRENTLY \
                                 to avoid holding a SHARE lock that blocks writes.",
                            ci.table_name.display_name()
                        ),
                        ctx.file,
                        &stmt.span,
                    ));
                }
            }
        }
    }

    findings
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

    #[test]
    fn test_existing_table_no_concurrent_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::CreateIndex(
            CreateIndex::test(
                Some("idx_orders_status".to_string()),
                QualifiedName::unqualified("orders"),
            )
            .with_columns(vec![IndexColumn::Column("status".to_string())]),
        ))];

        let findings = RuleId::Pgm001.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_existing_table_with_concurrent_no_finding() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::CreateIndex(
            CreateIndex::test(
                Some("idx_orders_status".to_string()),
                QualifiedName::unqualified("orders"),
            )
            .with_columns(vec![IndexColumn::Column("status".to_string())])
            .with_concurrent(true),
        ))];

        let findings = RuleId::Pgm001.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_partitioned_table_emits_partition_finding() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .pk(&["id"])
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::CreateIndex(
            CreateIndex::test(
                Some("idx_orders_status".to_string()),
                QualifiedName::unqualified("orders"),
            )
            .with_columns(vec![IndexColumn::Column("status".to_string())]),
        ))];

        let findings = RuleId::Pgm001.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_partitioned_table_only_suppresses() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .pk(&["id"])
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::CreateIndex(
            CreateIndex::test(
                Some("idx_orders_status".to_string()),
                QualifiedName::unqualified("orders"),
            )
            .with_columns(vec![IndexColumn::Column("status".to_string())])
            .with_only(true),
        ))];

        let findings = RuleId::Pgm001.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_partitioned_table_with_concurrent_no_finding() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .pk(&["id"])
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::CreateIndex(
            CreateIndex::test(
                Some("idx_orders_status".to_string()),
                QualifiedName::unqualified("orders"),
            )
            .with_columns(vec![IndexColumn::Column("status".to_string())])
            .with_concurrent(true),
        ))];

        let findings = RuleId::Pgm001.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn on_only_on_a_plain_table_is_reported_like_a_plain_create_index() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql(
            "CREATE INDEX idx_orders_status ON ONLY orders (status);",
        ));

        let findings = RuleId::Pgm001.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(
            findings[0].message,
            "CREATE INDEX on existing table 'orders' should use CONCURRENTLY \
             to avoid holding a SHARE lock that blocks writes."
        );
    }

    #[test]
    fn on_only_on_a_partition_is_reported_like_a_plain_create_index() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .table("orders_2024", |t| {
                t.column("id", "integer", false).partition_of("orders");
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql(
            "CREATE INDEX idx_orders_2024_id ON ONLY orders_2024 (id);",
        ));

        let findings = RuleId::Pgm001.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
    }

    #[test]
    fn test_partition_child_suggests_concurrently() {
        // A partition child is a real data-holding table — CREATE INDEX
        // without CONCURRENTLY should suggest CONCURRENTLY, same as any
        // non-partitioned table.
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .pk(&["id"])
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .table("orders_2024", |t| {
                t.column("id", "integer", false)
                    .pk(&["id"])
                    .partition_of("orders");
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = vec![located(IrNode::CreateIndex(
            CreateIndex::test(
                Some("idx_orders_2024_status".to_string()),
                QualifiedName::unqualified("orders_2024"),
            )
            .with_columns(vec![IndexColumn::Column("status".to_string())]),
        ))];

        let findings = RuleId::Pgm001.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "Partition child should suggest CONCURRENTLY"
        );
        assert!(
            findings[0].message.contains("CONCURRENTLY"),
            "Should suggest CONCURRENTLY, not the partitioned-table message"
        );
        assert!(
            !findings[0].message.contains("lock all partitions"),
            "Should NOT mention locking partitions — this is a leaf child"
        );
    }

    #[test]
    fn test_sub_partitioned_table_emits_partition_finding() {
        // A table that is both partitioned AND a partition child
        // (sub-partitioning). The `is_partitioned` check takes priority,
        // so it should emit the partition-specific finding.
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("region", "text", false)
                    .pk(&["id", "region"])
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .table("orders_2024", |t| {
                t.column("id", "integer", false)
                    .column("region", "text", false)
                    .pk(&["id", "region"])
                    .partition_of("orders")
                    .partitioned_by(crate::parser::ir::PartitionStrategy::List, &["region"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = vec![located(IrNode::CreateIndex(
            CreateIndex::test(
                Some("idx_orders_2024_status".to_string()),
                QualifiedName::unqualified("orders_2024"),
            )
            .with_columns(vec![IndexColumn::Column("status".to_string())]),
        ))];

        let findings = RuleId::Pgm001.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "Sub-partitioned table should emit partition finding"
        );
        assert!(
            findings[0].message.contains("lock all partitions"),
            "Should emit the partition-specific message for sub-partitioned tables"
        );
    }

    #[test]
    fn test_new_table_in_change_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["orders"]);

        let stmts = vec![located(IrNode::CreateIndex(
            CreateIndex::test(
                Some("idx_orders_status".to_string()),
                QualifiedName::unqualified("orders"),
            )
            .with_columns(vec![IndexColumn::Column("status".to_string())]),
        ))];

        let findings = RuleId::Pgm001.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }
}
