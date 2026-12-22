#![doc = include_str!("docs/pgm014.md")]

use crate::message::finding_message;
use crate::parser::ir::{AlterTableAction, IrNode, Located, TableConstraint};
use crate::rules::{Finding, LintContext, Rule, Severity, TableScope, alter_table_check};

pub(super) const DESCRIPTION: &str = "ADD FOREIGN KEY on existing table without NOT VALID";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm014.md");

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
            if let AlterTableAction::AddConstraint {
                constraint:
                    TableConstraint::ForeignKey {
                        not_valid: false, ..
                    },
                ..
            } = action
            {
                vec![rule.make_finding(
                    finding_message!(
                        "Adding FOREIGN KEY constraint on existing table '{table}' \
                         without NOT VALID will scan the entire table while \
                         holding a SHARE ROW EXCLUSIVE lock on both the \
                         referencing and referenced tables. Use ADD CONSTRAINT \
                         ... NOT VALID, then VALIDATE CONSTRAINT in a separate \
                         migration.",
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
    use crate::rules::test_helpers::{lint_ctx, located, normalized, replayed};
    use rstest::rstest;

    #[rstest]
    #[case::column_enforced(
        "ALTER TABLE orders ADD COLUMN customer_id bigint REFERENCES customers;",
        1
    )]
    #[case::column_not_enforced(
        "ALTER TABLE orders ADD COLUMN customer_id bigint REFERENCES customers NOT ENFORCED;",
        0
    )]
    #[case::column_not_enforced_after_another_attribute(
        "ALTER TABLE orders ADD COLUMN customer_id bigint \
         REFERENCES customers DEFERRABLE NOT ENFORCED;",
        0
    )]
    #[case::table_not_enforced(
        "ALTER TABLE orders ADD FOREIGN KEY (id) REFERENCES customers NOT ENFORCED;",
        0
    )]
    fn not_enforced_foreign_key_is_not_reported(#[case] sql: &str, #[case] expected: usize) {
        let before = CatalogBuilder::new()
            .table("customers", |t| {
                t.column("id", "bigint", false).pk(&["id"]);
            })
            .table("orders", |t| {
                t.column("id", "bigint", false).pk(&["id"]);
            })
            .build();
        let stmts = normalized(parse_sql(sql));
        let after = replayed(&before, &stmts);
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        assert_eq!(RuleId::Pgm014.check(&stmts, &ctx).len(), expected);
    }

    /// Helper to build an ALTER TABLE ... ADD CONSTRAINT ... FOREIGN KEY statement.
    fn add_fk_stmt(table: &str, not_valid: bool) -> Located<IrNode> {
        located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified(table),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_customer".to_string()),
                    columns: vec!["customer_id".to_string()],
                    ref_table: QualifiedName::unqualified("customers"),
                    ref_columns: vec!["id".to_string()],
                    not_valid,
                },
            )],
        }))
    }

    #[test]
    fn test_fires_on_existing_table_without_not_valid() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("customer_id", "bigint", true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_fk_stmt("orders", false)];

        let findings = RuleId::Pgm014.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_no_finding_when_not_valid_is_true() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("customer_id", "bigint", true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_fk_stmt("orders", true)];

        let findings = RuleId::Pgm014.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_no_finding_on_new_table() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("customer_id", "bigint", true);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["orders"]);

        let stmts = vec![add_fk_stmt("orders", false)];

        let findings = RuleId::Pgm014.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_no_finding_when_fk_in_create_table() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("customer_id", "bigint", true);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        // FK inside a CreateTable, not an AlterTable
        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("orders"))
                .with_columns(vec![
                    ColumnDef::test("id", "bigint")
                        .with_nullable(false)
                        .with_inline_pk(),
                    ColumnDef::test("customer_id", "bigint"),
                ])
                .with_constraints(vec![TableConstraint::ForeignKey {
                    name: Some("fk_customer".to_string()),
                    columns: vec!["customer_id".to_string()],
                    ref_table: QualifiedName::unqualified("customers"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                }]),
        ))];

        let findings = RuleId::Pgm014.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }
}
