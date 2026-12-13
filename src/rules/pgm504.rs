#![doc = include_str!("docs/pgm504.md")]

use std::collections::HashSet;

use crate::catalog::replay::map_with_state_before_if_needed;
use crate::names::RelationName;
use crate::parser::ir::{IrNode, Located};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "RENAME TABLE on existing table";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm504.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Major;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    // Pass 1: collect all CREATE TABLE catalog keys in this unit.
    // These represent "replacement" tables that re-create a renamed-away name.
    let created_in_unit: HashSet<&RelationName> = statements
        .iter()
        .filter_map(|stmt| match &stmt.node {
            IrNode::CreateTable(ct) => Some(ct.name.relation()),
            _ => None,
        })
        .collect();

    // Pass 2: find RenameTable on existing tables. Whether the table is an
    // unseen one is judged just before the statement: in a swap, a later
    // statement gives the old table's name to its replacement.
    map_with_state_before_if_needed(
        ctx.catalog_before,
        statements,
        |node| matches!(node, IrNode::RenameTable { .. }),
        |state, stmt| {
            let IrNode::RenameTable { name, new_name } = &stmt.node else {
                return None;
            };
            let table_key = name.relation();
            let is_unseen = ctx.is_unseen_table_before(state, table_key);

            if !(is_unseen || ctx.is_existing_table(table_key)) {
                return None;
            }

            // Replacement detection: if a CREATE TABLE in this unit re-creates
            // the old name, the rename is part of a safe swap pattern.
            if created_in_unit.contains(table_key) {
                return None;
            }

            let finding = rule.make_finding(
                format!(
                    "Renaming existing table '{}' to '{}' will break all \
                     queries, views, and functions referencing the old name.",
                    name.display_name(),
                    new_name,
                ),
                ctx.file,
                &stmt.span,
            );
            Some(if is_unseen {
                finding.with_unseen_table_note(&name.display_name())
            } else {
                finding
            })
        },
    )
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::catalog::builder::CatalogBuilder;
    use crate::parser::ir::*;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{catalog_from_sql, lint_ctx, located, normalized};
    use rstest::rstest;

    #[test]
    fn test_rename_existing_table_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("status", "text", true)
                    .pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::RenameTable {
            name: QualifiedName::unqualified("orders"),
            new_name: "orders_archive".to_string(),
        })];

        let findings = RuleId::Pgm504.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_rename_fires_when_the_history_never_creates_the_table() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::RenameTable {
            name: QualifiedName::unqualified("temp_table"),
            new_name: "real_table".to_string(),
        })];

        let findings = RuleId::Pgm504.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_rename_with_replacement_table_no_finding() {
        // Pattern: rename orders -> orders_old, then CREATE TABLE orders.
        // The old name is re-created, so existing queries still work.
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located(IrNode::RenameTable {
                name: QualifiedName::unqualified("orders"),
                new_name: "orders_old".to_string(),
            }),
            located(IrNode::CreateTable(
                CreateTable::test(QualifiedName::unqualified("orders")).with_columns(vec![
                    ColumnDef::test("id", "integer")
                        .with_nullable(false)
                        .with_inline_pk(),
                ]),
            )),
        ];

        let findings = RuleId::Pgm504.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "Expected no findings for replacement pattern, got: {:?}",
            findings.iter().map(|f| &f.message).collect::<Vec<_>>(),
        );
    }

    #[rstest]
    #[case::create_table("CREATE TABLE orders (id bigint PRIMARY KEY);")]
    #[case::create_table_as("CREATE TABLE orders AS SELECT * FROM orders_old;")]
    #[case::create_materialized_view(
        "CREATE MATERIALIZED VIEW orders AS SELECT * FROM orders_old;"
    )]
    fn test_rename_with_a_replacement_the_change_creates_no_finding(#[case] replacement: &str) {
        let messages = crate::rules::test_helpers::messages_for_change(
            RuleId::Pgm504,
            "CREATE TABLE orders (id bigint PRIMARY KEY);",
            &format!("ALTER TABLE orders RENAME TO orders_old;\n{replacement}"),
        );
        assert_eq!(messages, [] as [String; 0]);
    }

    fn messages_for_change(history: &str, change: &str) -> Vec<String> {
        let before = catalog_from_sql(history);
        let after = catalog_from_sql(&format!("{history}\n{change}"));
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");
        RuleId::Pgm504
            .check(&normalized(parse_sql(change)), &ctx)
            .into_iter()
            .map(|finding| finding.message)
            .collect()
    }

    #[rstest]
    #[case::onto_a_table("purchases")]
    #[case::onto_an_index("purchases_pkey")]
    #[case::onto_its_own_name("orders")]
    fn test_rename_onto_a_taken_name_fires(#[case] new_name: &str) {
        let messages = messages_for_change(
            "CREATE TABLE orders (id int PRIMARY KEY);
             CREATE TABLE purchases (id int PRIMARY KEY);",
            &format!("ALTER TABLE orders RENAME TO {new_name};"),
        );
        assert_eq!(
            messages,
            [format!(
                "Renaming existing table 'orders' to '{new_name}' will break all \
                 queries, views, and functions referencing the old name."
            )]
        );
    }

    #[test]
    fn test_rename_onto_a_name_freed_earlier_in_the_unit_fires() {
        let messages = messages_for_change(
            "CREATE TABLE orders (id int PRIMARY KEY);
             CREATE TABLE purchases (id int PRIMARY KEY);",
            "DROP TABLE purchases;
             ALTER TABLE orders RENAME TO purchases;",
        );
        assert_eq!(messages.len(), 1, "got {messages:?}");
    }

    #[test]
    fn test_rename_onto_a_name_taken_earlier_in_the_unit_fires() {
        let messages = messages_for_change(
            "CREATE TABLE orders (id int PRIMARY KEY);",
            "CREATE TABLE purchases (id int PRIMARY KEY);
             ALTER TABLE orders RENAME TO purchases;",
        );
        assert_eq!(
            messages,
            [
                "Renaming existing table 'orders' to 'purchases' will break all \
              queries, views, and functions referencing the old name."
            ]
        );
    }
}
