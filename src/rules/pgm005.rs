#![doc = include_str!("docs/pgm005.md")]

use crate::catalog::types::ConstraintState;
use crate::message::finding_message;
use crate::parser::ir::{AlterTableAction, IrNode, Located};
use crate::rules::{Finding, LintContext, Rule, Severity, TableBeforeUnit};

pub(super) const DESCRIPTION: &str =
    "ATTACH PARTITION of existing table without pre-validated CHECK";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm005.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Major;

/// A child passes when it has a validated CHECK that references every
/// partition key column of the parent. The CHECK's expression is never
/// compared with the partition bound. When the catalog has no partition key
/// for the parent, any validated CHECK on the child passes.
pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    statements
        .iter()
        .enumerate()
        .flat_map(|(index, stmt)| {
            let IrNode::AlterTable(at) = &stmt.node else {
                return Vec::new();
            };
            let parent = ctx.table_before_unit(index, at.name.relation());
            if !parent.is_existing() {
                return Vec::new();
            }
            at.actions
                .iter()
                .filter_map(|action| match action {
                    AlterTableAction::AttachPartition { child } => Some(child),
                    _ => None,
                })
                .filter(|child| {
                    attach_scans_the_child(parent, ctx.table_before_unit(index, child.relation()))
                })
                .map(|child| {
                    let finding = rule.make_finding(
                        finding_message!(
                            "ATTACH PARTITION of existing table '{child}' to '{parent}' will \
                             scan the entire child table under ACCESS EXCLUSIVE lock \
                             to verify the partition bound. Add a CHECK constraint \
                             mirroring the partition bound, validate it separately, \
                             then attach.",
                            child = child.display_name(),
                            parent = at.name.display_name()
                        ),
                        ctx.file,
                        &stmt.span,
                    );
                    let finding = ctx.with_unseen_table_note(child, finding);
                    ctx.with_unseen_table_note(&at.name, finding)
                })
                .collect()
        })
        .collect()
}

fn attach_scans_the_child(parent: TableBeforeUnit<'_>, child: TableBeforeUnit<'_>) -> bool {
    let child = match child {
        TableBeforeUnit::InHistory(child) => child,
        TableBeforeUnit::Unseen => return true,
        TableBeforeUnit::CreatedInChange | TableBeforeUnit::NoTable => return false,
    };
    let partition_columns = match parent {
        TableBeforeUnit::InHistory(parent) => parent.partition_by.as_ref().map(|pb| &pb.columns),
        _ => None,
    };
    match partition_columns {
        Some(columns) => !child.has_check_referencing_columns(columns),
        // Without a partition key for the parent (an unseen parent, or one
        // the catalog does not hold as partitioned) the CHECK cannot be
        // matched to it, so any validated CHECK on the child passes.
        None => !child.constraints.iter().any(|c| {
            matches!(
                c,
                ConstraintState::Check {
                    not_valid: false,
                    ..
                }
            )
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::catalog::builder::CatalogBuilder;
    use crate::parser::ir::*;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{catalog_from_sql, lint_ctx, located};
    use rstest::rstest;

    /// Helper to build an ALTER TABLE ... ATTACH PARTITION statement.
    fn attach_stmt(parent: &str, child: &str) -> Located<IrNode> {
        located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified(parent),
            actions: vec![AlterTableAction::AttachPartition {
                child: QualifiedName::unqualified(child),
            }],
        }))
    }

    fn rule_id() -> RuleId {
        RuleId::Pgm005
    }

    #[test]
    fn test_fires_on_existing_child_without_check() {
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .partitioned_by(PartitionStrategy::Range, &["ts"]);
            })
            .table("measurements_2024", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![attach_stmt("measurements", "measurements_2024")];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_no_finding_when_child_has_relevant_check() {
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .partitioned_by(PartitionStrategy::Range, &["ts"]);
            })
            .table("measurements_2024", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .check_constraint(
                        Some("measurements_2024_bound"),
                        "(ts >= '2024-01-01' AND ts < '2025-01-01')",
                        false,
                    );
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![attach_stmt("measurements", "measurements_2024")];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_fires_when_child_has_unrelated_check() {
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .column("value", "double precision", true)
                    .partitioned_by(PartitionStrategy::Range, &["ts"]);
            })
            .table("measurements_2024", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .column("value", "double precision", true)
                    .check_constraint(Some("chk_value"), "(value > 0)", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![attach_stmt("measurements", "measurements_2024")];

        let findings = rule_id().check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "Unrelated CHECK should not suppress PGM005"
        );
    }

    #[test]
    fn test_multi_column_partition_key_all_must_match() {
        let before = CatalogBuilder::new()
            .table("events", |t| {
                t.column("year", "integer", false)
                    .column("month", "integer", false)
                    .partitioned_by(PartitionStrategy::Range, &["year", "month"]);
            })
            .table("events_2024_q1", |t| {
                t.column("year", "integer", false)
                    .column("month", "integer", false)
                    .check_constraint(Some("chk_year_only"), "(year = 2024)", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![attach_stmt("events", "events_2024_q1")];

        let findings = rule_id().check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "CHECK referencing only 'year' should not suppress when partition key is (year, month)"
        );
    }

    #[test]
    fn test_multi_column_partition_key_both_match() {
        let before = CatalogBuilder::new()
            .table("events", |t| {
                t.column("year", "integer", false)
                    .column("month", "integer", false)
                    .partitioned_by(PartitionStrategy::Range, &["year", "month"]);
            })
            .table("events_2024_q1", |t| {
                t.column("year", "integer", false)
                    .column("month", "integer", false)
                    .check_constraint(
                        Some("chk_bound"),
                        "(year = 2024 AND month >= 1 AND month <= 3)",
                        false,
                    );
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![attach_stmt("events", "events_2024_q1")];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "CHECK referencing both partition key columns should suppress"
        );
    }

    #[test]
    fn test_fallback_any_check_when_parent_not_in_catalog() {
        // Parent not in catalog — incremental CI case. Fall back to "any CHECK".
        let before = CatalogBuilder::new()
            .table("measurements_2024", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .check_constraint(Some("chk_whatever"), "(id > 0)", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![attach_stmt("measurements", "measurements_2024")];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "When parent is not in catalog, any CHECK should suppress (conservative)"
        );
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
            .table("measurements_2024", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["measurements"]);

        let stmts = vec![attach_stmt("measurements", "measurements_2024")];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_no_finding_on_new_child() {
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .partitioned_by(PartitionStrategy::Range, &["ts"]);
            })
            .build();
        let after = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .partitioned_by(PartitionStrategy::Range, &["ts"]);
            })
            .table("measurements_2024", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", created: ["measurements_2024"]);

        let stmts = vec![attach_stmt("measurements", "measurements_2024")];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_fires_when_the_history_never_creates_the_child() {
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .partitioned_by(PartitionStrategy::Range, &["ts"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![attach_stmt("measurements", "measurements_2024")];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_fallback_any_check_when_parent_exists_but_is_not_partitioned() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("created_at", "timestamptz", false);
            })
            .table("orders_2024", |t| {
                t.column("id", "bigint", false)
                    .column("created_at", "timestamptz", false)
                    .check_constraint(Some("chk_id"), "(id > 0)", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![attach_stmt("orders", "orders_2024")];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "When parent exists but lacks partition info, the fallback 'any CHECK' \
             logic should suppress the finding (conservative behavior)"
        );
    }

    #[test]
    fn test_fires_when_child_has_not_valid_check() {
        // NOT VALID CHECKs don't let PostgreSQL skip the partition scan.
        // The constraint must be validated before ATTACH PARTITION can
        // skip the full table verification.
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .partitioned_by(PartitionStrategy::Range, &["ts"]);
            })
            .table("measurements_2024", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .check_constraint(
                        Some("measurements_2024_bound"),
                        "(ts >= '2024-01-01' AND ts < '2025-01-01')",
                        true, // NOT VALID
                    );
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![attach_stmt("measurements", "measurements_2024")];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_relevant_check_among_irrelevant_suppresses() {
        // Child has two CHECKs: one unrelated, one referencing the partition
        // key. The relevant one should be enough to suppress.
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .column("value", "double precision", true)
                    .partitioned_by(PartitionStrategy::Range, &["ts"]);
            })
            .table("measurements_2024", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .column("value", "double precision", true)
                    .check_constraint(Some("chk_value"), "(value > 0)", false)
                    .check_constraint(
                        Some("measurements_2024_bound"),
                        "(ts >= '2024-01-01' AND ts < '2025-01-01')",
                        false,
                    );
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![attach_stmt("measurements", "measurements_2024")];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "One relevant CHECK among irrelevant ones should suppress"
        );
    }

    #[test]
    fn test_expression_partition_key_resolved_to_base_columns() {
        // Expression-based partition key like PARTITION BY RANGE (date_trunc('month', ts))
        // is resolved to its base column references at parse time. The CHECK on
        // the underlying column `ts` is sufficient to suppress the finding.
        let before = CatalogBuilder::new()
            .table("events", |t| {
                t.column("ts", "timestamptz", false)
                    .partitioned_by(PartitionStrategy::Range, &["ts"]);
            })
            .table("events_2024", |t| {
                t.column("ts", "timestamptz", false).check_constraint(
                    Some("chk_bound"),
                    "(ts >= '2024-01-01' AND ts < '2025-01-01')",
                    false,
                );
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![attach_stmt("events", "events_2024")];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "CHECK on base column should suppress even for expression-based partition keys"
        );
    }

    #[test]
    fn test_expression_partition_key_fires_without_check_on_base_column() {
        // Expression-based partition key resolved to column `ts`, but the CHECK
        // references an unrelated column — should still fire.
        let before = CatalogBuilder::new()
            .table("events", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .partitioned_by(PartitionStrategy::Range, &["ts"]);
            })
            .table("events_2024", |t| {
                t.column("id", "bigint", false)
                    .column("ts", "timestamptz", false)
                    .check_constraint(Some("chk_id"), "(id > 0)", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![attach_stmt("events", "events_2024")];

        let findings = rule_id().check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "CHECK on unrelated column should not suppress for expression-based partition keys"
        );
    }

    #[rstest]
    #[case::collated_function_call("((lower(region) COLLATE \"C\"))")]
    #[case::subscript("((regions[1]))")]
    fn test_partition_key_expression_matches_a_check_on_its_column(#[case] key: &str) {
        let before = catalog_from_sql(&format!(
            "CREATE TABLE events (region text, regions text[]) PARTITION BY LIST {key};
             CREATE TABLE events_eu (region text, regions text[],
                 CONSTRAINT chk_region CHECK (lower(region) = 'eu' AND regions[1] = 'eu'));"
        ));
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let findings = rule_id().check(&[attach_stmt("events", "events_eu")], &ctx);

        assert!(findings.is_empty(), "{key}: {findings:?}");
    }
}
