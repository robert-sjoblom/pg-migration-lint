#![doc = include_str!("docs/pgm205.md")]

use crate::message::finding_message;
use crate::parser::ir::{IrNode, Located};
use crate::rules::listing::listed;
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "DROP SCHEMA CASCADE";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm205.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Critical;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let mut findings = Vec::new();

    for stmt in statements {
        if let IrNode::DropSchema(ref ds) = stmt.node {
            if !ds.cascade {
                continue;
            }

            // Find known affected tables from catalog_before
            let mut affected_tables: Vec<String> = ctx
                .catalog_before
                .tables()
                .filter(|t| t.name.schema == ds.schema_name)
                .map(|t| t.display_name.clone())
                .collect();
            affected_tables.sort();

            let message = if affected_tables.is_empty() {
                finding_message!(
                    "DROP SCHEMA '{schema}' CASCADE drops every object in the schema \
                     — tables, views, sequences, functions, and types. \
                     This is irreversible.",
                    schema = &ds.schema_name
                )
            } else {
                finding_message!(
                    "DROP SCHEMA '{schema}' CASCADE drops every object in the schema \
                     — tables, views, sequences, functions, and types. \
                     This is irreversible. Known affected tables: {tables}.",
                    schema = &ds.schema_name,
                    tables = listed(affected_tables)
                )
            };

            findings.push(rule.make_finding(message, ctx.file, &stmt.span));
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
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{lint_ctx, located};

    fn rule_id() -> RuleId {
        RuleId::Pgm205
    }

    #[test]
    fn test_drop_schema_cascade_fires() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/016.sql");

        let stmts = vec![located(
            DropSchema::test("myschema").with_cascade(true).into(),
        )];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_drop_schema_cascade_with_known_tables_lists_them() {
        let before = CatalogBuilder::new()
            .table("myschema.orders", |t| {
                t.column("id", "bigint", false).pk(&["id"]);
            })
            .table("myschema.customers", |t| {
                t.column("id", "bigint", false).pk(&["id"]);
            })
            .build();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/016.sql");

        let stmts = vec![located(
            DropSchema::test("myschema").with_cascade(true).into(),
        )];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_drop_schema_cascade_empty_catalog_still_fires() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/016.sql");

        let stmts = vec![located(
            DropSchema::test("emptyschema").with_cascade(true).into(),
        )];

        let findings = rule_id().check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "Should fire even with empty catalog");
        assert!(findings[0].message.as_str().contains("emptyschema"));
    }

    #[test]
    fn test_drop_schema_cascade_prefix_no_false_match() {
        let before = CatalogBuilder::new()
            .table("myschema.orders", |t| {
                t.column("id", "bigint", false).pk(&["id"]);
            })
            .table("myschema_extra.users", |t| {
                t.column("id", "bigint", false).pk(&["id"]);
            })
            .build();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/016.sql");

        let stmts = vec![located(
            DropSchema::test("myschema").with_cascade(true).into(),
        )];

        let findings = rule_id().check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert!(
            findings[0].message.as_str().contains("myschema.orders"),
            "Should list myschema.orders"
        );
        assert!(
            !findings[0].message.as_str().contains("myschema_extra"),
            "Should NOT match myschema_extra prefix"
        );
    }

    #[test]
    fn test_drop_schema_cascade_multiple_findings() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/016.sql");

        let stmts = vec![
            located(DropSchema::test("schema_a").with_cascade(true).into()),
            located(DropSchema::test("schema_b").with_cascade(true).into()),
        ];

        let findings = rule_id().check(&stmts, &ctx);
        assert_eq!(findings.len(), 2);
        assert!(findings[0].message.as_str().contains("schema_a"));
        assert!(findings[1].message.as_str().contains("schema_b"));
    }

    #[test]
    fn test_drop_schema_no_cascade_no_finding() {
        let before = CatalogBuilder::new()
            .table("myschema.orders", |t| {
                t.column("id", "bigint", false).pk(&["id"]);
            })
            .build();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/016.sql");

        let stmts = vec![located(DropSchema::test("myschema").into())];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "DROP SCHEMA without CASCADE should not fire"
        );
    }

    #[test]
    fn tables_of_the_schema_beyond_the_tenth_are_counted_and_not_named() {
        let history: String = ["CREATE SCHEMA audit;\n".to_string()]
            .into_iter()
            .chain((1..=12).map(|n| format!("CREATE TABLE audit.events_{n} (id bigint);\n")))
            .collect();
        let messages = crate::rules::test_helpers::messages_for_change(
            rule_id(),
            &history,
            "DROP SCHEMA audit CASCADE;",
        );
        insta::assert_yaml_snapshot!(messages);
    }
}
