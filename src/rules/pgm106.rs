#![doc = include_str!("docs/pgm106.md")]

use crate::message::finding_message;
use crate::parser::ir::{IrNode, Located};
use crate::rules::column_type_check;
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "Column uses json type instead of jsonb";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm106.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Minor;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    column_type_check::check_column_types(
        statements,
        ctx,
        rule,
        |tn| tn.name.eq_ignore_ascii_case("json"),
        |col, table, _tn| {
            finding_message!(
                "Column '{column}' on '{table}' uses 'json'. Use 'jsonb' instead \u{2014} \
                     it's faster, smaller, indexable, and supports containment \
                     operators. Only use 'json' if you need to preserve exact \
                     text representation or key order.",
                column = col,
                table = table.display_name()
            )
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::parser::ir::*;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{lint_ctx, located};

    #[test]
    fn test_create_table_json_fires() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("events"))
                .with_columns(vec![ColumnDef::test("payload", "json")]),
        ))];

        let findings = RuleId::Pgm106.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_jsonb_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("events"))
                .with_columns(vec![ColumnDef::test("payload", "jsonb")]),
        ))];

        let findings = RuleId::Pgm106.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_add_column_json_fires() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("events"),
            actions: vec![AlterTableAction::AddColumn(ColumnDef::test(
                "metadata", "json",
            ))],
        }))];

        let findings = RuleId::Pgm106.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }
}
