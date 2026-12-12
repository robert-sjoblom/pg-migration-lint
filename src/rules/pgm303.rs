#![doc = include_str!("docs/pgm303.md")]

use crate::parser::ir::{IrNode, Located};
use crate::rules::{Finding, LintContext, Rule, Severity, existing_table_check};

pub(super) const DESCRIPTION: &str = "DELETE FROM existing table in migration";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm303.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Minor;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    existing_table_check::check_existing_table(statements, ctx, rule, |node| {
        let IrNode::DeleteFrom(df) = node else {
            return None;
        };
        let statement = if df.in_merge {
            "MERGE with a DELETE action on"
        } else {
            "DELETE FROM"
        };
        Some((
            &df.table_name,
            format!(
                "{statement} existing table '{}' in a migration. Unbatched deletes \
                 hold row locks and generate significant WAL. Verify row volume \
                 and consider batched execution.",
                df.table_name.display_name()
            ),
        ))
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

    fn rule_id() -> RuleId {
        RuleId::Pgm303
    }

    #[test]
    fn test_delete_existing_table_fires() {
        let before = CatalogBuilder::new()
            .table("audit_log", |t| {
                t.column("id", "bigint", false)
                    .column("created_at", "timestamptz", false)
                    .pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/005.sql");

        let stmts = vec![located(
            DeleteFrom::test(QualifiedName::unqualified("audit_log")).into(),
        )];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_delete_new_table_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("audit_log", |t| {
                t.column("id", "bigint", false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["audit_log"]);

        let stmts = vec![located(
            DeleteFrom::test(QualifiedName::unqualified("audit_log")).into(),
        )];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_delete_nonexistent_table_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(
            DeleteFrom::test(QualifiedName::unqualified("audit_log")).into(),
        )];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[rstest::rstest]
    #[case::merge_delete_action(
        "MERGE INTO orders o USING staged s ON o.id = s.id WHEN MATCHED THEN DELETE;",
        &["MERGE with a DELETE action on existing table 'orders' in a migration. Unbatched deletes hold row locks and generate significant WAL. Verify row volume and consider batched execution."]
    )]
    #[case::merge_without_delete_action(
        "MERGE INTO orders o USING staged s ON o.id = s.id WHEN MATCHED THEN UPDATE SET status = s.status;",
        &[]
    )]
    #[case::delete_in_with_of_insert(
        "WITH gone AS (DELETE FROM orders RETURNING id) INSERT INTO staged SELECT id FROM gone;",
        &["DELETE FROM existing table 'orders' in a migration. Unbatched deletes hold row locks and generate significant WAL. Verify row volume and consider batched execution."]
    )]
    fn test_other_statements_that_delete_rows(#[case] change: &str, #[case] expected: &[&str]) {
        let messages = crate::rules::test_helpers::messages_for_change(
            RuleId::Pgm303,
            "CREATE TABLE orders (id bigint PRIMARY KEY, status text);
             CREATE TABLE staged (id bigint PRIMARY KEY, status text);",
            change,
        );
        assert_eq!(messages, expected);
    }
}
