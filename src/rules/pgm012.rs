#![doc = include_str!("docs/pgm012.md")]

use crate::catalog::types::ConstraintState;
use crate::parser::ir::{IrNode, Located};
use crate::rules::{Finding, LintContext, Rule, Severity, drop_column_check};

pub(super) const DESCRIPTION: &str = "DROP COLUMN silently removes foreign key";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm012.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Minor;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    drop_column_check::check_drop_column_constraints(
        statements,
        ctx,
        |name, at, table, stmt, ctx| {
            let mut findings = Vec::new();

            // Check ForeignKey constraints that include this column.
            for constraint in table.constraints_involving_column(name) {
                if let ConstraintState::ForeignKey {
                    name: constraint_name,
                    ref_table_display,
                    ..
                } = constraint
                {
                    findings.push(rule.make_finding(
                        format!(
                            "Dropping column '{col}' from table '{table}' silently \
                             removes foreign key '{constraint_name}' referencing \
                             '{ref_table_display}'. Verify that the referential \
                             integrity guarantee is no longer needed.",
                            col = name,
                            table = at.name.display_name(),
                        ),
                        ctx.file,
                        &stmt.span,
                    ));
                }
            }

            findings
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
    use crate::rules::test_helpers::{
        catalog_from_sql, lint_ctx, located, messages_for_change, normalized,
    };

    #[test]
    fn test_drop_fk_column_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("customer_id", "integer", false)
                    .pk(&["id"])
                    .fk("fk_orders_customer", &["customer_id"], "customers", &["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::DropColumn {
                name: "customer_id".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm012.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_fires_even_when_table_in_created_set() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("customer_id", "integer", false)
                    .pk(&["id"])
                    .fk("fk_orders_customer", &["customer_id"], "customers", &["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/025.sql", created: ["orders"]); // table was created in an earlier changed file

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::DropColumn {
                name: "customer_id".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm012.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule_id, RuleId::Pgm012);
    }

    #[test]
    fn test_drop_column_from_multi_column_fk_fires() {
        let before = CatalogBuilder::new()
            .table("order_items", |t| {
                t.column("id", "integer", false)
                    .column("order_id", "integer", false)
                    .column("product_id", "integer", false)
                    .pk(&["id"])
                    .fk(
                        "fk_order_product",
                        &["order_id", "product_id"],
                        "order_products",
                        &["order_id", "product_id"],
                    );
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("order_items"),
            actions: vec![AlterTableAction::DropColumn {
                name: "order_id".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm012.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_drop_non_fk_column_no_finding() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("customer_id", "integer", false)
                    .column("notes", "text", true)
                    .pk(&["id"])
                    .fk("fk_orders_customer", &["customer_id"], "customers", &["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::DropColumn {
                name: "notes".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm012.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_table_not_in_catalog_before_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("nonexistent"),
            actions: vec![AlterTableAction::DropColumn {
                name: "col".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm012.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_drop_column_after_fk_already_dropped_no_finding() {
        // FK was explicitly removed via DROP CONSTRAINT in an earlier migration.
        // catalog_before reflects no FK, so DROP COLUMN should NOT warn about
        // silently removing it.
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("customer_id", "integer", false)
                    .pk(&["id"]);
                // No FK — it was dropped by a prior migration
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::DropColumn {
                name: "customer_id".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm012.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "Should not fire when FK was already explicitly dropped"
        );
    }

    #[test]
    fn test_unnamed_fk_shows_generated_name() {
        let before = catalog_from_sql(
            "CREATE TABLE customers (id int PRIMARY KEY);
             CREATE TABLE orders (id int PRIMARY KEY, customer_id int REFERENCES customers);",
        );
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql("ALTER TABLE orders DROP COLUMN customer_id;"));

        let findings = RuleId::Pgm012.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    const ORDERS_REFERENCING_CUSTOMERS: &str = "CREATE TABLE customers (id bigint, region bigint, PRIMARY KEY (id, region)); CREATE TABLE orders (id bigint PRIMARY KEY, customer_id bigint, region bigint, note_id bigint, CONSTRAINT orders_customer_fk FOREIGN KEY (customer_id, region) REFERENCES customers (id, region));";

    #[test]
    fn foreign_key_dropped_by_an_earlier_statement_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm012,
            ORDERS_REFERENCING_CUSTOMERS,
            "ALTER TABLE orders DROP CONSTRAINT orders_customer_fk; ALTER TABLE orders DROP COLUMN customer_id;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn foreign_key_dropped_in_the_same_alter_table_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm012,
            ORDERS_REFERENCING_CUSTOMERS,
            "ALTER TABLE orders DROP CONSTRAINT orders_customer_fk, DROP COLUMN customer_id;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn foreign_key_of_a_column_renamed_earlier_in_the_migration_is_reported() {
        let messages = messages_for_change(
            RuleId::Pgm012,
            ORDERS_REFERENCING_CUSTOMERS,
            "ALTER TABLE orders RENAME COLUMN customer_id TO buyer_id; ALTER TABLE orders DROP COLUMN buyer_id;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'buyer_id' from table 'orders' silently removes foreign key 'orders_customer_fk' referencing 'customers'. Verify that the referential integrity guarantee is no longer needed."
            ]
        );
    }

    #[test]
    fn foreign_key_added_earlier_in_the_migration_is_reported() {
        let messages = messages_for_change(
            RuleId::Pgm012,
            ORDERS_REFERENCING_CUSTOMERS,
            "ALTER TABLE orders ADD CONSTRAINT orders_note_fk FOREIGN KEY (note_id) REFERENCES orders (id) NOT VALID; ALTER TABLE orders DROP COLUMN note_id;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'note_id' from table 'orders' silently removes foreign key 'orders_note_fk' referencing 'orders'. Verify that the referential integrity guarantee is no longer needed."
            ]
        );
    }

    #[test]
    fn foreign_key_spanning_two_columns_dropped_in_one_alter_table_is_reported_once() {
        let messages = messages_for_change(
            RuleId::Pgm012,
            ORDERS_REFERENCING_CUSTOMERS,
            "ALTER TABLE orders DROP COLUMN customer_id, DROP COLUMN region;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'customer_id' from table 'orders' silently removes foreign key 'orders_customer_fk' referencing 'customers'. Verify that the referential integrity guarantee is no longer needed."
            ]
        );
    }
}
