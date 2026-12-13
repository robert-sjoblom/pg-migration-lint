#![doc = include_str!("docs/pgm508.md")]

use crate::catalog::replay::created_index_names;
use crate::catalog::types::IndexState;
use crate::parser::ir::{IrNode, Located};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str =
    "Duplicate or redundant index detected (prefix of another index)";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm508.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Minor;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let mut findings = Vec::new();

    let created_names = created_index_names(ctx.catalog_before, statements);
    for (stmt, index_name) in statements.iter().zip(created_names) {
        let (IrNode::CreateIndex(ci), Some(index_name)) = (&stmt.node, index_name) else {
            continue;
        };

        let table = match ctx.catalog_after.get_table(ci.table_name.relation()) {
            Some(t) => t,
            None => continue,
        };

        // The name was free just before the statement, so two indexes on
        // the table share it only when a later statement of the unit adds a
        // constraint of that name, which Postgres rejects and replay still
        // applies. Which of the two this statement created is then unknown,
        // so skip rather than report on the wrong index.
        let mut same_named = table.indexes.iter().filter(|idx| idx.name == index_name);
        let (Some(new_idx), None) = (same_named.next(), same_named.next()) else {
            continue;
        };

        // Skip if new index has expressions or is partial — these are specialized
        if new_idx.has_expressions() || new_idx.is_partial() {
            continue;
        }

        let new_cols: Vec<&str> = new_idx.column_names().collect();

        for other_idx in &table.indexes {
            if other_idx.name == new_idx.name {
                continue;
            }

            // Skip if other index has expressions or is partial
            if other_idx.has_expressions() || other_idx.is_partial() {
                continue;
            }

            // Skip if different access methods
            if new_idx.access_method != other_idx.access_method {
                continue;
            }

            let other_cols: Vec<&str> = other_idx.column_names().collect();

            if new_cols == other_cols {
                if !same_key_options(new_idx, other_idx, new_cols.len()) {
                    continue;
                }
                let message = if same_include_columns(new_idx, other_idx) {
                    format!(
                        "Index '{}' on '{}' ({}) is an exact duplicate of index '{}'.",
                        index_name,
                        table.display_name,
                        new_cols.join(", "),
                        other_idx.name,
                    )
                } else if is_covered_by(new_idx, other_idx) {
                    format!(
                        "Index '{}' on '{}' {} is redundant — \
                         index '{}' {} covers the same columns.",
                        index_name,
                        table.display_name,
                        columns_with_include(new_idx),
                        other_idx.name,
                        columns_with_include(other_idx),
                    )
                } else if is_covered_by(other_idx, new_idx) {
                    format!(
                        "Index '{}' on '{}' {} makes existing index '{}' {} redundant — \
                         the new index covers the same columns.",
                        index_name,
                        table.display_name,
                        columns_with_include(new_idx),
                        other_idx.name,
                        columns_with_include(other_idx),
                    )
                } else {
                    continue;
                };
                findings.push(rule.make_finding(message, ctx.file, &stmt.span));
            } else if is_prefix(&new_cols, &other_cols) && is_covered_by(new_idx, other_idx) {
                findings.push(rule.make_finding(
                    format!(
                        "Index '{}' on '{}' ({}) is redundant — \
                         index '{}' ({}) covers the same prefix.",
                        index_name,
                        table.display_name,
                        new_cols.join(", "),
                        other_idx.name,
                        other_cols.join(", "),
                    ),
                    ctx.file,
                    &stmt.span,
                ));
            } else if is_prefix(&other_cols, &new_cols) && is_covered_by(other_idx, new_idx) {
                findings.push(rule.make_finding(
                    format!(
                        "Index '{}' on '{}' ({}) makes existing index '{}' ({}) redundant — \
                         the new index covers the same prefix.",
                        index_name,
                        table.display_name,
                        new_cols.join(", "),
                        other_idx.name,
                        other_cols.join(", "),
                    ),
                    ctx.file,
                    &stmt.span,
                ));
            }
        }
    }

    findings
}

/// True when `shorter`, whose key columns are `longer`'s or a prefix of them,
/// serves no query that `longer` does not: it enforces no uniqueness, its keys
/// have the sort order, operator class and collation of the keys they are
/// compared with, and `longer` holds every column it has in `INCLUDE`.
fn is_covered_by(shorter: &IndexState, longer: &IndexState) -> bool {
    !shorter.unique
        && same_key_options(shorter, longer, shorter.entries.len())
        && shorter.include_columns.iter().all(|included| {
            longer.include_columns.contains(included)
                || longer.column_names().any(|key| key == included)
        })
}

/// True when the first `key_count` keys of `a` and `b` are written with the
/// same sort order, operator class and collation, position by position.
fn same_key_options(a: &IndexState, b: &IndexState, key_count: usize) -> bool {
    (0..key_count).all(|position| a.key_options_at(position) == b.key_options_at(position))
}

/// True when `a` and `b` have the same `INCLUDE` columns, in any order.
fn same_include_columns(a: &IndexState, b: &IndexState) -> bool {
    let includes_all_of = |x: &IndexState, y: &IndexState| {
        y.include_columns
            .iter()
            .all(|included| x.include_columns.contains(included))
    };
    includes_all_of(a, b) && includes_all_of(b, a)
}

/// The key columns of `index` in parentheses, followed by its `INCLUDE`
/// clause when it has one.
fn columns_with_include(index: &IndexState) -> String {
    let keys = index.column_names().collect::<Vec<_>>().join(", ");
    if index.include_columns.is_empty() {
        format!("({keys})")
    } else {
        format!("({keys}) INCLUDE ({})", index.include_columns.join(", "))
    }
}

/// Returns true if `shorter` is a non-empty strict prefix of `longer`.
fn is_prefix(shorter: &[&str], longer: &[&str]) -> bool {
    shorter.len() < longer.len() && shorter.iter().zip(longer.iter()).all(|(a, b)| a == b)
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

    fn messages_for_change(history: &str, change: &str) -> Vec<String> {
        let before = catalog_from_sql(history);
        let after = catalog_from_sql(&format!("{history}\n{change}"));
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");
        let stmts = normalized(parse_sql(change));
        RuleId::Pgm508
            .check(&stmts, &ctx)
            .into_iter()
            .map(|finding| finding.message)
            .collect()
    }

    fn create_index_stmt(name: &str, table: &str, columns: &[&str]) -> Located<IrNode> {
        located(IrNode::CreateIndex(CreateIndex {
            index_name: Some(name.to_string()),
            table_name: QualifiedName::unqualified(table),
            columns: columns
                .iter()
                .map(|c| IndexColumn::Column(c.to_string()))
                .collect(),
            include_columns: vec![],
            key_options: vec![],
            unique: false,
            concurrent: false,
            if_not_exists: false,
            where_clause: None,
            only: false,
            access_method: "btree".to_string(),
        }))
    }

    #[test]
    fn test_exact_duplicate_fires() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("email", "text", false)
                    .index("idx_a", &["email"], false)
                    .index("idx_b", &["email"], false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![create_index_stmt("idx_b", "orders", &["email"])];
        let findings = RuleId::Pgm508.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_prefix_new_is_shorter_fires() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("a", "integer", false)
                    .column("b", "integer", false)
                    .index("idx_a", &["a"], false)
                    .index("idx_ab", &["a", "b"], false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![create_index_stmt("idx_a", "orders", &["a"])];
        let findings = RuleId::Pgm508.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_prefix_new_makes_existing_redundant_fires() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("a", "integer", false)
                    .column("b", "integer", false)
                    .index("idx_a", &["a"], false)
                    .index("idx_ab", &["a", "b"], false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![create_index_stmt("idx_ab", "orders", &["a", "b"])];
        let findings = RuleId::Pgm508.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_different_access_methods_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("data", "jsonb", false)
                    .index("idx_btree", &["data"], false)
                    .index_with_method("idx_gin", &["data"], false, "gin");
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![create_index_stmt("idx_btree", "orders", &["data"])];
        let findings = RuleId::Pgm508.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_shorter_is_unique_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("a", "integer", false)
                    .column("b", "integer", false)
                    .index("idx_a_unique", &["a"], true) // UNIQUE
                    .index("idx_ab", &["a", "b"], false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        // The unique index on (a) is the one being created — it's unique, so
        // even though (a) is a prefix of (a, b), it shouldn't fire.
        let stmts = vec![{
            let mut s = create_index_stmt("idx_a_unique", "orders", &["a"]);
            if let IrNode::CreateIndex(ref mut ci) = s.node {
                ci.unique = true;
            }
            s
        }];
        let findings = RuleId::Pgm508.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_partial_index_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("a", "integer", false)
                    .index("idx_a", &["a"], false)
                    .partial_index("idx_a_active", &["a"], false, "active = true");
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![create_index_stmt("idx_a", "orders", &["a"])];
        let findings = RuleId::Pgm508.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_expression_index_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("email", "text", false)
                    .index("idx_email", &["email"], false)
                    .expression_index("idx_email_lower", &["expr:lower(email)"], false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![create_index_stmt("idx_email", "orders", &["email"])];
        let findings = RuleId::Pgm508.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_different_column_order_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("a", "integer", false)
                    .column("b", "integer", false)
                    .index("idx_ab", &["a", "b"], false)
                    .index("idx_ba", &["b", "a"], false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![create_index_stmt("idx_ab", "orders", &["a", "b"])];
        let findings = RuleId::Pgm508.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_new_plain_index_prefix_of_unique_backed_index_fires() {
        // A UNIQUE constraint's backing index is unique but that must not stop
        // it from being the *covering* side — only from being flagged redundant.
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("a", "integer", false)
                    .column("b", "integer", false)
                    .index("uq_orders_a_b", &["a", "b"], true) // UNIQUE-backed
                    .index("idx_a", &["a"], false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![create_index_stmt("idx_a", "orders", &["a"])];
        let findings = RuleId::Pgm508.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_new_plain_index_exact_duplicate_of_unique_backed_index_fires() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("email", "text", false)
                    .index("uq_orders_email", &["email"], true) // UNIQUE-backed
                    .index("idx_email", &["email"], false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![create_index_stmt("idx_email", "orders", &["email"])];
        let findings = RuleId::Pgm508.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_no_overlap_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("a", "integer", false)
                    .column("b", "integer", false)
                    .index("idx_a", &["a"], false)
                    .index("idx_b", &["b"], false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![create_index_stmt("idx_a", "orders", &["a"])];
        let findings = RuleId::Pgm508.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn parenthesized_column_index_duplicating_a_plain_column_index_fires() {
        let messages = messages_for_change(
            "CREATE TABLE orders (id int, customer_id int);
             CREATE INDEX idx_orders_customer ON orders (customer_id);",
            "CREATE INDEX idx_orders_customer_paren ON orders (((customer_id)));",
        );
        assert_eq!(
            messages,
            [
                "Index 'idx_orders_customer_paren' on 'orders' (customer_id) is an exact \
                 duplicate of index 'idx_orders_customer'."
            ]
        );
    }

    #[test]
    fn index_on_a_parenthesized_expression_of_an_indexed_column_is_silent() {
        let messages = messages_for_change(
            "CREATE TABLE orders (id int, customer_id int);
             CREATE INDEX idx_orders_customer ON orders (customer_id);",
            "CREATE INDEX idx_orders_customer_plus ON orders ((customer_id + 0));",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn unnamed_index_duplicating_a_named_index_fires_under_its_generated_name() {
        let messages = messages_for_change(
            "CREATE TABLE orders (id int, customer_id int);
             CREATE INDEX idx_orders_customer ON orders (customer_id);",
            "CREATE INDEX ON orders (customer_id);",
        );
        assert_eq!(
            messages,
            [
                "Index 'orders_customer_id_idx' on 'orders' (customer_id) is an exact duplicate \
                 of index 'idx_orders_customer'."
            ]
        );
    }

    #[test]
    fn named_index_redundant_with_an_unnamed_index_fires() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int, b int);
             CREATE INDEX ON orders (a, b);",
            "CREATE INDEX idx_orders_a ON orders (a);",
        );
        assert_eq!(
            messages,
            [
                "Index 'idx_orders_a' on 'orders' (a) is redundant — index 'orders_a_b_idx' \
                 (a, b) covers the same prefix."
            ]
        );
    }

    #[test]
    fn index_duplicating_an_inline_primary_key_is_reported_once() {
        let messages = messages_for_change(
            "CREATE TABLE t (id int PRIMARY KEY);",
            "CREATE INDEX ON t (id);",
        );
        assert_eq!(
            messages,
            ["Index 't_id_idx' on 't' (id) is an exact duplicate of index 't_pkey'."]
        );
    }

    #[test]
    fn index_duplicating_a_named_inline_primary_key_is_reported_once_against_that_name() {
        let messages = messages_for_change(
            "CREATE TABLE t (id int CONSTRAINT foo PRIMARY KEY);",
            "CREATE INDEX ON t (id);",
        );
        assert_eq!(
            messages,
            ["Index 't_id_idx' on 't' (id) is an exact duplicate of index 'foo'."]
        );
    }

    #[test]
    fn unnamed_index_on_schema_qualified_table_is_named_after_the_bare_table() {
        let messages = messages_for_change(
            "CREATE TABLE sales.orders (a int, b int);
             CREATE INDEX idx_orders_a_b ON sales.orders (a, b);",
            "CREATE INDEX ON sales.orders (a);",
        );
        assert_eq!(
            messages,
            [
                "Index 'orders_a_idx' on 'sales.orders' (a) is redundant — index \
                 'idx_orders_a_b' (a, b) covers the same prefix."
            ]
        );
    }

    #[test]
    fn unnamed_index_on_a_non_leading_column_is_silent() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int, b int);
             CREATE INDEX idx_orders_a_b ON orders (a, b);",
            "CREATE INDEX ON orders (b);",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn second_unnamed_index_on_the_same_column_is_an_exact_duplicate_under_its_suffixed_name() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int);
             CREATE INDEX ON orders (a);",
            "CREATE INDEX ON orders (a);",
        );
        assert_eq!(
            messages,
            [
                "Index 'orders_a_idx1' on 'orders' (a) is an exact duplicate of index 'orders_a_idx'."
            ]
        );
    }

    #[test]
    fn two_unnamed_indexes_on_the_same_column_in_one_change_each_name_the_other() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int);",
            "CREATE INDEX ON orders (a);
             CREATE INDEX ON orders (a);",
        );
        assert_eq!(
            messages,
            [
                "Index 'orders_a_idx' on 'orders' (a) is an exact duplicate of index 'orders_a_idx1'.",
                "Index 'orders_a_idx1' on 'orders' (a) is an exact duplicate of index 'orders_a_idx'.",
            ]
        );
    }

    #[test]
    fn explicit_name_repeating_an_index_of_the_same_table_is_skipped() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int, b int);
             CREATE INDEX idx_orders ON orders (a, b);",
            "CREATE INDEX idx_orders ON orders (a);",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn index_whose_name_a_later_constraint_of_the_unit_repeats_is_skipped() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int, b int);
             CREATE INDEX idx_orders_a_b ON orders (a, b);",
            "CREATE INDEX idx_a ON orders (a);
             ALTER TABLE orders ADD CONSTRAINT idx_a UNIQUE (b);",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn index_after_a_create_index_onto_a_taken_name_is_judged_without_it() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int, b int);
             CREATE TABLE archive (id int);",
            "CREATE INDEX archive ON orders (a, b);
             CREATE INDEX idx_orders_a ON orders (a);",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn second_unnamed_index_on_a_column_is_judged_by_its_own_access_method() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int, b int);
             CREATE INDEX ON orders (a);
             CREATE INDEX idx_orders_a_b ON orders (a, b);",
            "CREATE INDEX ON orders USING hash (a);",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn unnamed_index_is_not_confused_with_an_explicit_index_holding_its_generated_name() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int, b int);
             CREATE INDEX orders_a_idx ON orders (b);
             CREATE INDEX idx_orders_b_a ON orders (b, a);",
            "CREATE INDEX ON orders (a);",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn unnamed_index_duplicating_another_while_an_explicit_index_holds_its_generated_name_fires() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int, b int);
             CREATE INDEX orders_a_idx ON orders (b);
             CREATE INDEX idx_orders_a ON orders (a);",
            "CREATE INDEX ON orders (a);",
        );
        assert_eq!(
            messages,
            [
                "Index 'orders_a_idx1' on 'orders' (a) is an exact duplicate of index 'idx_orders_a'."
            ]
        );
    }

    #[test]
    fn unnamed_index_takes_a_suffix_when_another_tables_index_holds_its_generated_name() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int, b int);
             CREATE TABLE refunds (a int);
             CREATE INDEX orders_a_idx ON refunds (a);
             CREATE INDEX idx_orders_a_b ON orders (a, b);",
            "CREATE INDEX ON orders (a);",
        );
        assert_eq!(
            messages,
            [
                "Index 'orders_a_idx1' on 'orders' (a) is redundant — index 'idx_orders_a_b' \
                 (a, b) covers the same prefix."
            ]
        );
    }

    #[test]
    fn if_not_exists_on_an_existing_index_name_with_another_definition_is_silent() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int, b int);
             CREATE INDEX idx_orders_a ON orders (a);
             CREATE INDEX idx_orders_a_b ON orders (a, b);",
            "CREATE INDEX IF NOT EXISTS idx_orders_a ON orders (b);",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn if_not_exists_on_a_fresh_name_fires() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int, b int);
             CREATE INDEX idx_orders_a_b ON orders (a, b);",
            "CREATE INDEX IF NOT EXISTS idx_orders_a ON orders (a);",
        );
        assert_eq!(
            messages,
            [
                "Index 'idx_orders_a' on 'orders' (a) is redundant — index 'idx_orders_a_b' \
                 (a, b) covers the same prefix."
            ]
        );
    }

    #[test]
    fn if_not_exists_on_a_name_a_table_holds_is_silent() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int, b int);
             CREATE TABLE idx_orders_a (id int);
             CREATE INDEX idx_orders_a_b ON orders (a, b);",
            "CREATE INDEX IF NOT EXISTS idx_orders_a ON orders (a);",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn if_not_exists_on_a_name_a_table_in_another_schema_holds_fires() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int, b int);
             CREATE TABLE archive.idx_orders_a (id int);
             CREATE INDEX idx_orders_a_b ON orders (a, b);",
            "CREATE INDEX IF NOT EXISTS idx_orders_a ON orders (a);",
        );
        assert_eq!(
            messages,
            [
                "Index 'idx_orders_a' on 'orders' (a) is redundant — index 'idx_orders_a_b' \
                 (a, b) covers the same prefix."
            ]
        );
    }

    #[test]
    fn if_not_exists_repeating_a_name_created_earlier_in_the_unit_is_reported_once() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int, b int);
             CREATE INDEX idx_orders_a_b ON orders (a, b);",
            "CREATE INDEX idx_orders_a ON orders (a);
             CREATE INDEX IF NOT EXISTS idx_orders_a ON orders (b);",
        );
        assert_eq!(
            messages,
            [
                "Index 'idx_orders_a' on 'orders' (a) is redundant — index 'idx_orders_a_b' \
                 (a, b) covers the same prefix."
            ]
        );
    }

    #[test]
    fn if_not_exists_on_a_name_dropped_earlier_in_the_unit_fires() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int, b int);
             CREATE INDEX idx_orders_a ON orders (b);
             CREATE INDEX idx_orders_a_b ON orders (a, b);",
            "DROP INDEX idx_orders_a;
             CREATE INDEX IF NOT EXISTS idx_orders_a ON orders (a);",
        );
        assert_eq!(
            messages,
            [
                "Index 'idx_orders_a' on 'orders' (a) is redundant — index 'idx_orders_a_b' \
                 (a, b) covers the same prefix."
            ]
        );
    }

    #[test]
    fn unnamed_index_in_another_schema_keeps_its_unsuffixed_name() {
        let messages = messages_for_change(
            "CREATE TABLE orders (a int, b int);
             CREATE TABLE archive.refunds (a int);
             CREATE INDEX orders_a_idx ON archive.refunds (a);
             CREATE INDEX idx_orders_a_b ON orders (a, b);",
            "CREATE INDEX ON orders (a);",
        );
        assert_eq!(
            messages,
            [
                "Index 'orders_a_idx' on 'orders' (a) is redundant — index 'idx_orders_a_b' \
                 (a, b) covers the same prefix."
            ]
        );
    }

    const ORDERS: &str = "CREATE TABLE orders (id bigint PRIMARY KEY, state text, created_at timestamptz, email text);";

    #[rstest::rstest]
    #[case::descending_nulls_last("(created_at)", "(created_at DESC NULLS LAST)")]
    #[case::descending("(created_at)", "(created_at DESC)")]
    #[case::nulls_first("(created_at)", "(created_at NULLS FIRST)")]
    #[case::operator_class("(email)", "(email text_pattern_ops)")]
    #[case::collation("(email)", "(email COLLATE \"C\")")]
    #[case::collation_in_parentheses("(email)", "((email COLLATE \"C\"))")]
    #[case::other_include_columns("(email) INCLUDE (state)", "(email) INCLUDE (created_at)")]
    #[case::another_sort_order_on_a_later_key("(created_at, email)", "(created_at, email DESC)")]
    #[case::prefix_with_another_sort_order("(created_at DESC NULLS LAST)", "(created_at, email)")]
    #[case::prefix_of_keys_with_another_sort_order(
        "(created_at)",
        "(created_at DESC NULLS LAST, email)"
    )]
    #[case::prefix_with_another_operator_class("(email text_pattern_ops)", "(email, created_at)")]
    #[case::prefix_with_include_columns_the_longer_lacks(
        "(email) INCLUDE (state)",
        "(email, created_at)"
    )]
    fn test_indexes_that_serve_different_queries_are_not_redundant(
        #[case] existing: &str,
        #[case] new: &str,
    ) {
        for (first, second) in [(existing, new), (new, existing)] {
            let messages = messages_for_change(
                &format!("{ORDERS} CREATE INDEX first_idx ON orders {first};"),
                &format!("CREATE INDEX second_idx ON orders {second};"),
            );
            assert!(messages.is_empty(), "{first} then {second}: {messages:?}");
        }
    }

    #[rstest::rstest]
    #[case::same_sort_order(
        "(created_at DESC NULLS LAST)",
        "(created_at DESC NULLS LAST)",
        "Index 'second_idx' on 'orders' (created_at) is an exact duplicate of index 'first_idx'."
    )]
    #[case::default_sort_order_written_out(
        "(created_at)",
        "(created_at ASC NULLS LAST)",
        "Index 'second_idx' on 'orders' (created_at) is an exact duplicate of index 'first_idx'."
    )]
    #[case::descending_with_its_default_nulls_order_written_out(
        "(created_at DESC)",
        "(created_at DESC NULLS FIRST)",
        "Index 'second_idx' on 'orders' (created_at) is an exact duplicate of index 'first_idx'."
    )]
    #[case::same_operator_class_and_collation(
        "(email COLLATE \"C\" text_pattern_ops)",
        "(email COLLATE \"C\" text_pattern_ops)",
        "Index 'second_idx' on 'orders' (email) is an exact duplicate of index 'first_idx'."
    )]
    #[case::same_include_columns_in_another_order(
        "(email) INCLUDE (state, created_at)",
        "(email) INCLUDE (created_at, state)",
        "Index 'second_idx' on 'orders' (email) is an exact duplicate of index 'first_idx'."
    )]
    #[case::prefix_with_the_same_sort_order(
        "(created_at DESC, email)",
        "(created_at DESC)",
        "Index 'second_idx' on 'orders' (created_at) is redundant \u{2014} index 'first_idx' (created_at, email) covers the same prefix."
    )]
    #[case::prefix_whose_include_column_is_a_key_of_the_longer(
        "(email, state)",
        "(email) INCLUDE (state)",
        "Index 'second_idx' on 'orders' (email) is redundant \u{2014} index 'first_idx' (email, state) covers the same prefix."
    )]
    #[case::prefix_whose_include_column_the_longer_includes_too(
        "(email, created_at) INCLUDE (state)",
        "(email) INCLUDE (state)",
        "Index 'second_idx' on 'orders' (email) is redundant \u{2014} index 'first_idx' (email, created_at) covers the same prefix."
    )]
    #[case::longer_with_include_columns_the_prefix_lacks(
        "(email)",
        "(email, created_at) INCLUDE (state)",
        "Index 'second_idx' on 'orders' (email, created_at) makes existing index 'first_idx' (email) redundant \u{2014} the new index covers the same prefix."
    )]
    #[case::prefix_of_an_index_whose_later_key_has_another_sort_order(
        "(created_at)",
        "(created_at, email DESC)",
        "Index 'second_idx' on 'orders' (created_at, email) makes existing index 'first_idx' (created_at) redundant \u{2014} the new index covers the same prefix."
    )]
    #[case::same_keys_without_the_include_columns_of_the_existing_index(
        "(email) INCLUDE (state)",
        "(email)",
        "Index 'second_idx' on 'orders' (email) is redundant \u{2014} index 'first_idx' (email) INCLUDE (state) covers the same columns."
    )]
    #[case::same_keys_with_include_columns_the_existing_index_lacks(
        "(email)",
        "(email) INCLUDE (state)",
        "Index 'second_idx' on 'orders' (email) INCLUDE (state) makes existing index 'first_idx' (email) redundant \u{2014} the new index covers the same columns."
    )]
    #[case::same_keys_with_fewer_include_columns_than_the_existing_index(
        "(email) INCLUDE (state, created_at)",
        "(email) INCLUDE (state)",
        "Index 'second_idx' on 'orders' (email) INCLUDE (state) is redundant \u{2014} index 'first_idx' (email) INCLUDE (state, created_at) covers the same columns."
    )]
    #[case::same_keys_with_more_include_columns_than_the_existing_index(
        "(email) INCLUDE (state)",
        "(email) INCLUDE (state, created_at)",
        "Index 'second_idx' on 'orders' (email) INCLUDE (state, created_at) makes existing index 'first_idx' (email) INCLUDE (state) redundant \u{2014} the new index covers the same columns."
    )]
    fn test_indexes_with_matching_key_options_are_still_redundant(
        #[case] existing: &str,
        #[case] new: &str,
        #[case] expected: &str,
    ) {
        let messages = messages_for_change(
            &format!("{ORDERS} CREATE INDEX first_idx ON orders {existing};"),
            &format!("CREATE INDEX second_idx ON orders {new};"),
        );
        assert_eq!(messages, [expected]);
    }

    #[test]
    fn test_unique_index_without_the_include_columns_of_another_on_the_same_keys_is_not_redundant()
    {
        for (first, second) in [
            (
                "UNIQUE INDEX first_idx ON orders (email)",
                "INDEX second_idx ON orders (email) INCLUDE (state)",
            ),
            (
                "INDEX first_idx ON orders (email) INCLUDE (state)",
                "UNIQUE INDEX second_idx ON orders (email)",
            ),
        ] {
            let messages = messages_for_change(
                &format!("{ORDERS} CREATE {first};"),
                &format!("CREATE {second};"),
            );
            assert!(messages.is_empty(), "{first} then {second}: {messages:?}");
        }
    }

    #[test]
    fn test_plain_index_on_the_keys_of_a_unique_index_with_include_columns_is_redundant() {
        let messages = messages_for_change(
            &format!("{ORDERS} CREATE UNIQUE INDEX first_idx ON orders (email) INCLUDE (state);"),
            "CREATE INDEX second_idx ON orders (email);",
        );
        assert_eq!(
            messages,
            [
                "Index 'second_idx' on 'orders' (email) is redundant \u{2014} index 'first_idx' \
                 (email) INCLUDE (state) covers the same columns."
            ]
        );
    }

    #[test]
    fn test_include_columns_follow_a_column_rename() {
        let messages = messages_for_change(
            &format!(
                "{ORDERS} CREATE INDEX first_idx ON orders (email) INCLUDE (state);
                 ALTER TABLE orders RENAME COLUMN state TO status;"
            ),
            "CREATE INDEX second_idx ON orders (email) INCLUDE (status);",
        );
        assert_eq!(
            messages,
            ["Index 'second_idx' on 'orders' (email) is an exact duplicate of index 'first_idx'."]
        );
    }
}
