#![doc = include_str!("docs/pgm011.md")]

use crate::catalog::types::ConstraintState;
use crate::names::RelationName;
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

            for constraint in table.constraints_involving_column(name) {
                if let ConstraintState::PrimaryKey { .. } = constraint {
                    let outcome = if has_primary_key_after(statements, ctx, at.name.relation()) {
                        "This migration adds a new one later, so check that nothing needs the \
                         key in between."
                    } else {
                        "The table will have no row identity. Add a new primary key or \
                         reconsider the column drop."
                    };
                    findings.push(rule.make_finding(
                        format!(
                            "Dropping column '{col}' from table '{table}' \
                             silently removes the primary key. {outcome}",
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

fn has_primary_key_after(
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
    table: &RelationName,
) -> bool {
    // The table of that name after the migration is another table when the migration
    // drops or renames this one, wherever in the migration that is.
    let dropped_or_renamed = statements.iter().any(|stmt| match &stmt.node {
        IrNode::DropTable(drop_table) => drop_table.name.relation() == table,
        IrNode::RenameTable { name, .. } => name.relation() == table,
        IrNode::DropSchema(drop_schema) => drop_schema.schema_name == table.schema,
        _ => false,
    });
    !dropped_or_renamed
        && ctx
            .catalog_after
            .get_table(table)
            .is_some_and(|after| after.has_primary_key)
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
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("status", "text", true);
            })
            .build();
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
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("status", "text", true);
            })
            .build();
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
        let after = CatalogBuilder::new()
            .table("order_items", |t| {
                t.column("b", "integer", false)
                    .column("value", "text", true);
            })
            .build();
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
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("status", "text", true);
            })
            .build();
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
        let after = CatalogBuilder::new()
            .table("subscribers", |t| {
                t.column("user_id", "integer", false)
                    .column("subscribed_at", "timestamp", true);
            })
            .build();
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
        assert_eq!(messages, [no_row_identity("id", "purchases")]);
    }

    #[test]
    fn primary_key_added_earlier_in_the_migration_is_reported() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            "CREATE TABLE orders (id bigint NOT NULL, status text);",
            "ALTER TABLE orders ADD PRIMARY KEY (id); ALTER TABLE orders DROP COLUMN id;",
        );
        assert_eq!(messages, [no_row_identity("id", "orders")]);
    }

    #[test]
    fn primary_key_spanning_two_columns_dropped_in_one_alter_table_is_reported_once() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ORDERS_WITH_COMPOSITE_PK,
            "ALTER TABLE orders DROP COLUMN id, DROP COLUMN tenant;",
        );
        assert_eq!(messages, [no_row_identity("id", "orders")]);
    }

    const ITEM_WITH_PK: &str = "CREATE TABLE item (id int PRIMARY KEY, name text);";

    fn no_row_identity(column: &str, table: &str) -> String {
        format!(
            "Dropping column '{column}' from table '{table}' silently removes the primary key. The table will have no row identity. Add a new primary key or reconsider the column drop."
        )
    }

    fn new_key_later(column: &str, table: &str) -> String {
        format!(
            "Dropping column '{column}' from table '{table}' silently removes the primary key. This migration adds a new one later, so check that nothing needs the key in between."
        )
    }

    #[test]
    fn primary_key_added_again_later_in_the_migration_gets_the_new_key_message() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ITEM_WITH_PK,
            "ALTER TABLE item DROP COLUMN id; ALTER TABLE item ADD COLUMN id int; ALTER TABLE item ADD PRIMARY KEY (id);",
        );
        assert_eq!(messages, [new_key_later("id", "item")]);
    }

    #[test]
    fn primary_key_added_again_using_an_index_gets_the_new_key_message() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ITEM_WITH_PK,
            "ALTER TABLE item DROP COLUMN id; ALTER TABLE item ADD COLUMN id int NOT NULL; CREATE UNIQUE INDEX item_id_idx ON item (id); ALTER TABLE item ADD CONSTRAINT item_pkey PRIMARY KEY USING INDEX item_id_idx;",
        );
        assert_eq!(messages, [new_key_later("id", "item")]);
    }

    #[test]
    fn primary_key_added_again_in_the_same_alter_table_gets_the_new_key_message() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ITEM_WITH_PK,
            "ALTER TABLE item DROP COLUMN id, ADD COLUMN uid uuid PRIMARY KEY;",
        );
        assert_eq!(messages, [new_key_later("id", "item")]);
    }

    #[test]
    fn primary_key_added_to_another_table_keeps_the_no_row_identity_message() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            "CREATE TABLE item (id int PRIMARY KEY, name text); CREATE TABLE tag (id int NOT NULL);",
            "ALTER TABLE item DROP COLUMN id; ALTER TABLE tag ADD PRIMARY KEY (id);",
        );
        assert_eq!(messages, [no_row_identity("id", "item")]);
    }

    #[test]
    fn composite_primary_key_dropped_in_one_alter_table_and_added_again_gets_the_new_key_message_once()
     {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ORDERS_WITH_COMPOSITE_PK,
            "ALTER TABLE orders DROP COLUMN id, DROP COLUMN tenant; ALTER TABLE orders ADD COLUMN uid uuid NOT NULL; ALTER TABLE orders ADD PRIMARY KEY (uid);",
        );
        assert_eq!(messages, [new_key_later("id", "orders")]);
    }

    #[test]
    fn each_of_two_drops_gets_the_no_row_identity_message_when_the_key_added_between_them_is_the_last()
     {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ITEM_WITH_PK,
            "ALTER TABLE item DROP COLUMN id; ALTER TABLE item ADD COLUMN uid int NOT NULL; ALTER TABLE item ADD PRIMARY KEY (uid); ALTER TABLE item DROP COLUMN uid;",
        );
        assert_eq!(
            messages,
            [
                no_row_identity("id", "item"),
                no_row_identity("uid", "item")
            ]
        );
    }

    #[test]
    fn each_of_two_drops_gets_the_new_key_message_when_a_key_is_added_after_the_second() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ITEM_WITH_PK,
            "ALTER TABLE item DROP COLUMN id; ALTER TABLE item ADD COLUMN uid int NOT NULL; ALTER TABLE item ADD PRIMARY KEY (uid); ALTER TABLE item DROP COLUMN uid; ALTER TABLE item ADD COLUMN code int NOT NULL; ALTER TABLE item ADD PRIMARY KEY (code);",
        );
        assert_eq!(
            messages,
            [new_key_later("id", "item"), new_key_later("uid", "item")]
        );
    }

    #[test]
    fn table_renamed_after_the_new_primary_key_keeps_the_no_row_identity_message() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ITEM_WITH_PK,
            "ALTER TABLE item DROP COLUMN id; ALTER TABLE item ADD COLUMN id int; ALTER TABLE item ADD PRIMARY KEY (id); ALTER TABLE item RENAME TO product;",
        );
        assert_eq!(messages, [no_row_identity("id", "item")]);
    }

    #[test]
    fn table_renamed_before_the_drop_and_given_a_new_primary_key_gets_the_new_key_message() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ITEM_WITH_PK,
            "ALTER TABLE item RENAME TO product; ALTER TABLE product DROP COLUMN id; ALTER TABLE product ADD COLUMN id int; ALTER TABLE product ADD PRIMARY KEY (id);",
        );
        assert_eq!(messages, [new_key_later("id", "product")]);
    }

    #[test]
    fn table_dropped_later_in_the_migration_keeps_the_no_row_identity_message() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ITEM_WITH_PK,
            "ALTER TABLE item DROP COLUMN id; DROP TABLE item;",
        );
        assert_eq!(messages, [no_row_identity("id", "item")]);
    }

    #[test]
    fn dropping_another_table_keeps_the_new_key_message() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            "CREATE TABLE item (id int PRIMARY KEY, name text); CREATE TABLE item_backup (id int);",
            "ALTER TABLE item DROP COLUMN id; ALTER TABLE item ADD COLUMN id bigserial PRIMARY KEY; DROP TABLE item_backup;",
        );
        assert_eq!(messages, [new_key_later("id", "item")]);
    }

    #[test]
    fn dropping_another_schema_keeps_the_new_key_message() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            "CREATE TABLE item (id int PRIMARY KEY, name text); CREATE SCHEMA audit; CREATE TABLE audit.log (id int);",
            "ALTER TABLE item DROP COLUMN id; ALTER TABLE item ADD COLUMN id bigserial PRIMARY KEY; DROP SCHEMA audit CASCADE;",
        );
        assert_eq!(messages, [new_key_later("id", "item")]);
    }

    #[test]
    fn table_dropped_and_created_again_with_a_primary_key_keeps_the_no_row_identity_message() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ITEM_WITH_PK,
            "ALTER TABLE item DROP COLUMN id; DROP TABLE item; CREATE TABLE item (id int PRIMARY KEY);",
        );
        assert_eq!(messages, [no_row_identity("id", "item")]);
    }

    #[test]
    fn table_swapped_for_another_with_a_primary_key_keeps_the_no_row_identity_message() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            "CREATE TABLE item (id int PRIMARY KEY, name text); CREATE TABLE item_new (id int PRIMARY KEY);",
            "ALTER TABLE item DROP COLUMN id; ALTER TABLE item RENAME TO item_old; ALTER TABLE item_new RENAME TO item;",
        );
        assert_eq!(messages, [no_row_identity("id", "item")]);
    }

    #[test]
    fn schema_dropped_and_table_created_again_with_a_primary_key_keeps_the_no_row_identity_message()
    {
        let messages = messages_for_change(
            RuleId::Pgm011,
            "CREATE SCHEMA shop; CREATE TABLE shop.item (id int PRIMARY KEY, name text);",
            "ALTER TABLE shop.item DROP COLUMN id; DROP SCHEMA shop CASCADE; CREATE SCHEMA shop; CREATE TABLE shop.item (id int PRIMARY KEY);",
        );
        assert_eq!(messages, [no_row_identity("id", "shop.item")]);
    }
}
