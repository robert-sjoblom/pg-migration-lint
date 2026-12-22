#![doc = include_str!("docs/pgm302.md")]

use crate::message::{Message, finding_message};
use crate::names::ResolvedName;
use crate::parser::ir::{IrNode, Located};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "UPDATE or DELETE on existing table in migration";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm302.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Minor;

const WITHOUT_WHERE_SEVERITY: Severity = Severity::Major;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    statements
        .iter()
        .enumerate()
        .filter_map(|(index, stmt)| {
            let change = RowChange::of(&stmt.node)?;
            let table = ctx.table_before_unit(index, change.table.relation());
            if !table.is_existing() {
                return None;
            }
            let table_name_before_unit = table.key_before_unit().unwrap_or(change.table.relation());
            let finding = if change.has_where_clause {
                rule.make_finding(change.filtered_message(), ctx.file, &stmt.span)
                    .with_dedup_key(table_name_before_unit.clone())
            } else {
                Finding::new(
                    rule.id(),
                    WITHOUT_WHERE_SEVERITY,
                    change.unfiltered_message(),
                    ctx.file,
                    &stmt.span,
                )
            };
            Some(ctx.with_unseen_table_note(change.table, finding))
        })
        .collect()
}

#[derive(Clone, Copy)]
enum RowChangeKind {
    Update,
    Delete,
}

struct RowChange<'a> {
    kind: RowChangeKind,
    table: &'a ResolvedName,
    has_where_clause: bool,
}

impl<'a> RowChange<'a> {
    fn of(node: &'a IrNode) -> Option<Self> {
        match node {
            IrNode::UpdateTable(update) => Some(Self {
                kind: RowChangeKind::Update,
                table: &update.table_name,
                has_where_clause: update.has_where_clause,
            }),
            IrNode::DeleteFrom(delete) => Some(Self {
                kind: RowChangeKind::Delete,
                table: &delete.table_name,
                has_where_clause: delete.has_where_clause,
            }),
            _ => None,
        }
    }

    fn filtered_message(&self) -> Message {
        let table = self.table.display_name();
        match self.kind {
            RowChangeKind::Update => finding_message!(
                "`UPDATE` on existing table '{table}' in a migration. Unbatched updates hold row \
                 locks until the transaction ends. Verify row volume and consider batched \
                 execution.",
                table
            ),
            RowChangeKind::Delete => finding_message!(
                "`DELETE FROM` existing table '{table}' in a migration. Unbatched deletes hold row \
                 locks and generate significant WAL. Verify row volume and consider batched \
                 execution.",
                table
            ),
        }
    }

    fn unfiltered_message(&self) -> Message {
        let table = self.table.display_name();
        match self.kind {
            RowChangeKind::Update => finding_message!(
                "`UPDATE` without a `WHERE` clause on existing table '{table}' in a migration. It \
                 updates every row of the table in one statement, holding the row locks until the \
                 transaction ends and writing a new version of every row. Add a `WHERE` clause, or \
                 update in batches if every row must change.",
                table
            ),
            RowChangeKind::Delete => finding_message!(
                "`DELETE FROM` without a `WHERE` clause on existing table '{table}' in a \
                 migration. It deletes every row of the table in one statement, holding the row \
                 locks until the transaction ends and generating WAL for every row. Add a `WHERE` \
                 clause, or delete in batches if every row must go.",
                table
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::catalog::builder::{CatalogBuilder, rel};
    use crate::parser::ir::*;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{findings_for_change, lint_ctx, located};

    fn rule_id() -> RuleId {
        RuleId::Pgm302
    }

    fn catalog_with_orders() -> Catalog {
        CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("status", "text", true)
                    .pk(&["id"]);
            })
            .build()
    }

    fn update_orders() -> UpdateTable<QualifiedName> {
        UpdateTable::test(QualifiedName::unqualified("orders"))
    }

    fn delete_from_orders() -> DeleteFrom<QualifiedName> {
        DeleteFrom::test(QualifiedName::unqualified("orders"))
    }

    #[test]
    fn test_update_existing_table_fires() {
        let before = catalog_with_orders();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/005.sql");

        let stmts = vec![located(update_orders().into())];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn delete_with_where_on_existing_table_is_minor() {
        let before = catalog_with_orders();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/005.sql");

        let stmts = vec![located(delete_from_orders().into())];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn update_without_where_on_existing_table_is_major() {
        let before = catalog_with_orders();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/005.sql");

        let stmts = vec![located(update_orders().without_where_clause().into())];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn delete_without_where_on_existing_table_is_major() {
        let before = catalog_with_orders();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/005.sql");

        let stmts = vec![located(delete_from_orders().without_where_clause().into())];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn message_without_where_names_a_schema_qualified_table_with_its_schema() {
        let before = CatalogBuilder::new()
            .table("audit.orders", |t| {
                t.column("id", "bigint", false).pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/005.sql");

        let audit_orders = || QualifiedName::qualified("audit", "orders");
        let stmts = vec![
            located(
                UpdateTable::test(audit_orders())
                    .without_where_clause()
                    .into(),
            ),
            located(
                DeleteFrom::test(audit_orders())
                    .without_where_clause()
                    .into(),
            ),
        ];

        let findings = rule_id().check(&stmts, &ctx);
        let messages: Vec<&str> = findings.iter().map(|f| f.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "UPDATE without a WHERE clause on existing table 'audit.orders' in a migration. \
                 It updates every row of the table in one statement, holding the row locks \
                 until the transaction ends and writing a new version of every row. \
                 Add a WHERE clause, or update in batches if every row must change.",
                "DELETE FROM without a WHERE clause on existing table 'audit.orders' in a \
                 migration. It deletes every row of the table in one statement, holding \
                 the row locks until the transaction ends and generating WAL for every row. \
                 Add a WHERE clause, or delete in batches if every row must go.",
            ]
        );
    }

    #[test]
    fn delete_in_a_data_modifying_cte_is_not_reported() {
        let findings = findings_for_change(
            rule_id(),
            "CREATE TABLE orders (id bigint PRIMARY KEY);
             CREATE TABLE orders_archive (id bigint PRIMARY KEY);",
            "WITH d AS (DELETE FROM orders RETURNING id)
             INSERT INTO orders_archive SELECT id FROM d;",
        );

        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn statements_on_a_table_created_in_the_change_are_not_reported() {
        let before = Catalog::new();
        let after = catalog_with_orders();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["orders"]);

        let stmts = vec![
            located(update_orders().into()),
            located(delete_from_orders().into()),
            located(update_orders().without_where_clause().into()),
            located(delete_from_orders().without_where_clause().into()),
        ];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn statements_on_a_table_the_history_never_creates_are_reported() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located(update_orders().without_where_clause().into()),
            located(delete_from_orders().without_where_clause().into()),
        ];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn filtered_update_and_delete_of_one_table_share_a_dedup_key() {
        let before = catalog_with_orders();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/005.sql");

        let stmts = vec![
            located(update_orders().into()),
            located(delete_from_orders().into()),
            located(update_orders().into()),
        ];

        let findings = rule_id().check(&stmts, &ctx);
        let dedup_keys: Vec<_> = findings.iter().map(|f| f.dedup_key.clone()).collect();
        assert_eq!(dedup_keys, vec![Some(rel("orders")); 3]);
    }

    #[test]
    fn statements_without_where_survive_dedup_after_a_filtered_one() {
        let before = catalog_with_orders();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/005.sql");

        let stmts = vec![
            located(update_orders().into()),
            located(delete_from_orders().into()),
            located(update_orders().without_where_clause().into()),
            located(delete_from_orders().without_where_clause().into()),
        ];

        let mut findings = rule_id().check(&stmts, &ctx);
        crate::rules::dedup_findings(&mut findings);
        let severities: Vec<_> = findings.iter().map(|f| f.severity).collect();
        assert_eq!(
            severities,
            vec![Severity::Minor, Severity::Major, Severity::Major]
        );
    }
}
