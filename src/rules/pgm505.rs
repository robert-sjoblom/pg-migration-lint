#![doc = include_str!("docs/pgm505.md")]

use crate::parser::ir::{IrNode, Located};
use crate::rules::{Finding, LintContext, Rule, Severity, existing_table_check};

pub(super) const DESCRIPTION: &str = "RENAME COLUMN on existing table";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm505.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Major;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    existing_table_check::check_each_statement_on_existing_table(statements, ctx, rule, |node| {
        if let IrNode::RenameColumn {
            table,
            old_name,
            new_name,
        } = node
        {
            Some((
                table,
                format!(
                    "Renaming column '{old_name}' to '{new_name}' on existing table \
                     '{table}' will break queries referencing the old column name.",
                    old_name = old_name,
                    new_name = new_name,
                    table = table.display_name(),
                ),
            ))
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::catalog::builder::CatalogBuilder;
    use crate::parser::ir::*;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{lint_ctx, located};

    #[test]
    fn test_rename_column_on_existing_table_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("status", "text", true)
                    .pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::RenameColumn {
            table: QualifiedName::unqualified("orders"),
            old_name: "status".to_string(),
            new_name: "order_status".to_string(),
        })];

        let findings = RuleId::Pgm505.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_rename_column_on_new_table_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("order_status", "text", true)
                    .pk(&["id"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["orders"]);

        let stmts = vec![located(IrNode::RenameColumn {
            table: QualifiedName::unqualified("orders"),
            old_name: "status".to_string(),
            new_name: "order_status".to_string(),
        })];

        let findings = RuleId::Pgm505.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_each_rename_on_one_table_keeps_its_finding_through_dedup() {
        let mut findings = crate::rules::test_helpers::findings_for_change(
            RuleId::Pgm505,
            "CREATE TABLE orders (id bigint PRIMARY KEY, status text, note text);",
            "ALTER TABLE orders RENAME COLUMN status TO state;
             ALTER TABLE orders RENAME COLUMN note TO remark;",
        );
        crate::rules::dedup_findings(&mut findings);

        let messages: Vec<&str> = findings.iter().map(|f| f.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "Renaming column 'status' to 'state' on existing table 'orders' will break queries referencing the old column name.",
                "Renaming column 'note' to 'remark' on existing table 'orders' will break queries referencing the old column name.",
            ]
        );
    }

    #[test]
    fn test_suppressing_one_rename_leaves_every_other_rename_of_the_table_reported() {
        let change = "-- pgm-lint:suppress PGM505
ALTER TABLE orders RENAME COLUMN status TO state;
ALTER TABLE orders RENAME COLUMN note TO remark;
ALTER TABLE orders RENAME COLUMN total TO amount;";
        let mut findings = crate::rules::test_helpers::findings_for_change(
            RuleId::Pgm505,
            "CREATE TABLE orders (id bigint PRIMARY KEY, status text, note text, total numeric);",
            change,
        );
        let suppressions = crate::suppress::parse_suppressions(change);
        findings.retain(|f| !suppressions.is_suppressed(f.rule_id, f.start_line));
        crate::rules::dedup_findings(&mut findings);

        let reported: Vec<(usize, &str)> = findings
            .iter()
            .map(|f| (f.start_line, f.message.as_str()))
            .collect();
        assert_eq!(
            reported,
            [
                (
                    3,
                    "Renaming column 'note' to 'remark' on existing table 'orders' will break queries referencing the old column name."
                ),
                (
                    4,
                    "Renaming column 'total' to 'amount' on existing table 'orders' will break queries referencing the old column name."
                ),
            ]
        );
    }
}
