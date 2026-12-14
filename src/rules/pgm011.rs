#![doc = include_str!("docs/pgm011.md")]

use crate::catalog::types::ConstraintState;
use crate::parser::ir::{IrNode, Located};
use crate::rules::{Finding, LintContext, Rule, Severity, drop_column_check};

pub(super) const DESCRIPTION: &str = "DROP COLUMN silently removes primary key";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm011.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Major;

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

            // Check PrimaryKey constraints that include this column.
            for constraint in table.constraints_involving_column(name) {
                if let ConstraintState::PrimaryKey { .. } = constraint {
                    findings.push(rule.make_finding(
                        format!(
                            "Dropping column '{col}' from table '{table}' \
                             silently removes the primary key. The table will \
                             have no row identity. Add a new primary key or \
                             reconsider the column drop.",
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
    use crate::input::TransactionMode;
    use crate::parser::ir::*;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{
        catalog_from_sql, lint_ctx, located, messages_for_change, normalized,
    };
    use std::path::PathBuf;

    #[test]
    fn test_drop_pk_column_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("status", "text", true)
                    .pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::DropColumn {
                name: "id".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm011.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn dropping_an_inline_primary_key_column_is_reported_once() {
        let history = "CREATE TABLE orders (id int PRIMARY KEY, status text);";
        let change = "ALTER TABLE orders DROP COLUMN id;";
        let before = catalog_from_sql(history);
        let after = catalog_from_sql(&format!("{history}\n{change}"));
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let findings = RuleId::Pgm011.check(&normalized(parse_sql(change)), &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
    }

    #[test]
    fn test_fires_even_when_table_in_created_set() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("status", "text", true)
                    .pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/025.sql", created: ["orders"]); // table was created in an earlier changed file

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::DropColumn {
                name: "id".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm011.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule_id, RuleId::Pgm011);
    }

    #[test]
    fn test_drop_column_from_multi_column_pk_fires() {
        let before = CatalogBuilder::new()
            .table("order_items", |t| {
                t.column("a", "integer", false)
                    .column("b", "integer", false)
                    .column("value", "text", true)
                    .pk(&["a", "b"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("order_items"),
            actions: vec![AlterTableAction::DropColumn {
                name: "a".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm011.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_drop_non_pk_column_no_finding() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("name", "text", true)
                    .pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::DropColumn {
                name: "name".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm011.check(&stmts, &ctx);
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

        let findings = RuleId::Pgm011.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_table_without_pk_drop_column_no_finding() {
        let before = CatalogBuilder::new()
            .table("events", |t| {
                t.column("id", "integer", false)
                    .column("payload", "text", true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("events"),
            actions: vec![AlterTableAction::DropColumn {
                name: "id".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm011.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_drop_column_after_pk_already_dropped_no_finding() {
        // PK was explicitly removed via DROP CONSTRAINT in an earlier migration.
        // catalog_before reflects no PK, so DROP COLUMN should NOT warn about
        // silently removing it.
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("status", "text", true);
                // No PK — it was dropped by a prior migration
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::DropColumn {
                name: "id".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm011.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "Should not fire when PK was already explicitly dropped"
        );
    }

    #[test]
    fn test_drop_pk_column_created_via_using_index_fires() {
        // PK was created via ADD PRIMARY KEY USING INDEX — replay resolves
        // the index columns into the constraint so DROP COLUMN detects it.
        use crate::catalog::replay::apply;
        use crate::input::MigrationUnit;

        // Step 1: build a table with an index (no PK yet).
        let mut catalog = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("status", "text", true)
                    .index("idx_orders_pk", &["id"], true);
            })
            .build();

        // Step 2: replay ADD PRIMARY KEY USING INDEX to get resolved columns.
        let unit = MigrationUnit {
            id: "add_pk".to_string(),
            statements: vec![Located {
                node: IrNode::AlterTable(AlterTable {
                    only: false,
                    name: QualifiedName::unqualified("orders").resolve("public"),
                    actions: vec![AlterTableAction::add_constraint(
                        TableConstraint::PrimaryKey {
                            name: None,
                            columns: vec![], // empty with USING INDEX
                            using_index: Some("idx_orders_pk".to_string()),
                            include_columns: vec![],
                        },
                    )],
                }),
                span: SourceSpan {
                    start_line: 1,
                    end_line: 1,
                    start_offset: 0,
                    end_offset: 0,
                },
            }],
            source_file: PathBuf::from("migrations/001.sql"),
            source_line_offset: 1,
            changelog_file: None,
            transaction_mode: TransactionMode::OneTransactionPerFile,
        };
        apply(&mut catalog, &unit);

        let before = catalog;
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::DropColumn {
                name: "id".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm011.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "Should detect PK removal even when PK was created via USING INDEX"
        );
    }

    #[test]
    fn test_drop_column_from_composite_pk_second_column_fires() {
        let before = CatalogBuilder::new()
            .table("subscribers", |t| {
                t.column("user_id", "integer", false)
                    .column("list_id", "integer", false)
                    .column("subscribed_at", "timestamp", true)
                    .pk(&["user_id", "list_id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("subscribers"),
            actions: vec![AlterTableAction::DropColumn {
                name: "list_id".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm011.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert!(findings[0].message.contains("subscribers"));
    }

    const ORDERS_WITH_COMPOSITE_PK: &str = "CREATE TABLE orders (id bigint, tenant bigint, status text, CONSTRAINT orders_pkey PRIMARY KEY (id, tenant));";

    #[test]
    fn primary_key_dropped_by_an_earlier_statement_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ORDERS_WITH_COMPOSITE_PK,
            "ALTER TABLE orders DROP CONSTRAINT orders_pkey; ALTER TABLE orders DROP COLUMN id;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn primary_key_dropped_in_the_same_alter_table_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ORDERS_WITH_COMPOSITE_PK,
            "ALTER TABLE orders DROP CONSTRAINT orders_pkey, DROP COLUMN id;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn primary_key_moved_to_another_column_before_the_drop_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ORDERS_WITH_COMPOSITE_PK,
            "ALTER TABLE orders DROP CONSTRAINT orders_pkey; ALTER TABLE orders ADD COLUMN uid uuid NOT NULL; ALTER TABLE orders ADD PRIMARY KEY (uid); ALTER TABLE orders DROP COLUMN id;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn primary_key_of_a_table_renamed_earlier_in_the_migration_is_reported() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ORDERS_WITH_COMPOSITE_PK,
            "ALTER TABLE orders RENAME TO purchases; ALTER TABLE purchases DROP COLUMN id;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'id' from table 'purchases' silently removes the primary key. The table will have no row identity. Add a new primary key or reconsider the column drop."
            ]
        );
    }

    #[test]
    fn primary_key_added_earlier_in_the_migration_is_reported() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            "CREATE TABLE orders (id bigint NOT NULL, status text);",
            "ALTER TABLE orders ADD PRIMARY KEY (id); ALTER TABLE orders DROP COLUMN id;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'id' from table 'orders' silently removes the primary key. The table will have no row identity. Add a new primary key or reconsider the column drop."
            ]
        );
    }

    #[test]
    fn primary_key_spanning_two_columns_dropped_in_one_alter_table_is_reported_once() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ORDERS_WITH_COMPOSITE_PK,
            "ALTER TABLE orders DROP COLUMN id, DROP COLUMN tenant;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'id' from table 'orders' silently removes the primary key. The table will have no row identity. Add a new primary key or reconsider the column drop."
            ]
        );
    }
}
