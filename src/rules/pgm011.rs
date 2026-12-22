#![doc = include_str!("docs/pgm011.md")]

use crate::message::finding_message;
use std::cell::OnceCell;
use std::collections::HashSet;

use crate::catalog::Catalog;
use crate::catalog::replay::for_each_with_state_before;
use crate::catalog::types::ConstraintState;
use crate::names::{RelationName, ResolvedName};
use crate::parser::ir::{IrNode, Located};
use crate::rules::lint_context::same_table_after;
use crate::rules::{Finding, LintContext, Rule, Severity, drop_column_check};

pub(super) const DESCRIPTION: &str = "DROP COLUMN silently removes primary key";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm011.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Major;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let rejected_table_renames = OnceCell::new();
    drop_column_check::check_drop_column_constraints(
        statements,
        ctx,
        |name, at, table, stmt, ctx| {
            let mut findings = Vec::new();

            for constraint in table.constraints_involving_column(name) {
                if let ConstraintState::PrimaryKey { .. } = constraint {
                    let rejected_table_renames = rejected_table_renames.get_or_init(|| {
                        indices_of_rejected_table_renames(ctx.catalog_before, statements)
                    });
                    let table_after_migration =
                        name_after_migration(statements, rejected_table_renames, stmt, &at.name);
                    let outcome = if table_after_migration
                        .is_some_and(|table| has_primary_key_after(ctx, &table))
                    {
                        "The table gets a new primary key later, so check that nothing needs \
                         the key in between."
                    } else {
                        "The table will have no row identity. Add a new primary key or \
                         reconsider the column drop."
                    };
                    findings.push(rule.make_finding(
                        finding_message!(
                            "Dropping column '{col}' from table '{table}' \
                             silently removes the primary key. {outcome}",
                            col = name,
                            table = at.name.display_name(),
                            outcome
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

fn has_primary_key_after(ctx: &LintContext<'_>, table_after_migration: &RelationName) -> bool {
    let keyed_by_this_migration = ctx
        .catalog_after
        .get_table(table_after_migration)
        .is_some_and(|after| after.has_primary_key);
    keyed_by_this_migration || ctx.has_primary_key_at_end_of_file(table_after_migration)
}

// PostgreSQL rejects a rename to a name that is taken when the rename runs, and
// replay changes nothing. Only that needs the schema at each statement, so a
// migration that renames no table is not replayed, and one that does is
// replayed once for all its column drops, up to its last rename.
fn indices_of_rejected_table_renames(
    catalog_before: &Catalog,
    statements: &[Located<IrNode>],
) -> HashSet<usize> {
    let mut rejected = HashSet::new();
    let last_table_rename = statements
        .iter()
        .rposition(|stmt| matches!(stmt.node, IrNode::RenameTable { .. }));
    let up_to_last_table_rename = last_table_rename
        .and_then(|last| statements.get(..=last))
        .unwrap_or_default();
    for_each_with_state_before(
        catalog_before,
        up_to_last_table_rename,
        |state_before, index, stmt| {
            if let IrNode::RenameTable { name, new_name, .. } = &stmt.node
                && state_before
                    .table_rename_clash(name.relation(), new_name)
                    .is_some()
            {
                rejected.insert(index);
            }
        },
    );
    rejected
}

fn name_after_migration(
    statements: &[Located<IrNode>],
    rejected_table_renames: &HashSet<usize>,
    column_drop: &Located<IrNode>,
    table: &ResolvedName,
) -> Option<RelationName> {
    let column_drop_index = statements
        .iter()
        .position(|stmt| std::ptr::eq(stmt, column_drop))?;
    statements
        .iter()
        .enumerate()
        .skip(column_drop_index + 1)
        .try_fold(table.relation().clone(), |table, (index, stmt)| {
            if rejected_table_renames.contains(&index) {
                Some(table)
            } else {
                same_table_after(&stmt.node, table)
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::builder::CatalogBuilder;
    use crate::input::TransactionMode;
    use crate::parser::ir::*;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{
        catalog_from_sql, lint_ctx, located, messages_for_change, messages_per_unit, normalized,
    };
    use rstest::rstest;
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
            transaction_opt_out: crate::input::TransactionOptOut::ConfigSetting,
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
        assert!(findings[0].message.as_str().contains("subscribers"));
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
            "Dropping column '{column}' from table '{table}' silently removes the primary key. The table gets a new primary key later, so check that nothing needs the key in between."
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

    const ITEM_WITH_PK_AND_ITEM_NEW_WITH_PK: &str = "CREATE TABLE item (id int PRIMARY KEY, name text); CREATE TABLE item_new (id int PRIMARY KEY);";

    #[rstest]
    #[case::renamed_and_then_keyed(
        "ALTER TABLE item DROP COLUMN id; ALTER TABLE item RENAME TO product; ALTER TABLE product ADD COLUMN uid uuid PRIMARY KEY;"
    )]
    #[case::keyed_and_then_renamed(
        "ALTER TABLE item DROP COLUMN id; ALTER TABLE item ADD COLUMN id int; ALTER TABLE item ADD PRIMARY KEY (id); ALTER TABLE item RENAME TO product;"
    )]
    #[case::renamed_twice_in_a_row_and_then_keyed(
        "ALTER TABLE item DROP COLUMN id; ALTER TABLE item RENAME TO product; ALTER TABLE product RENAME TO article; ALTER TABLE article ADD COLUMN uid uuid PRIMARY KEY;"
    )]
    #[case::keyed_between_two_renames(
        "ALTER TABLE item DROP COLUMN id; ALTER TABLE item RENAME TO product; ALTER TABLE product ADD COLUMN uid uuid PRIMARY KEY; ALTER TABLE product RENAME TO article;"
    )]
    #[case::renamed_away_and_back_and_then_keyed(
        "ALTER TABLE item DROP COLUMN id; ALTER TABLE item RENAME TO product; ALTER TABLE product RENAME TO item; ALTER TABLE item ADD COLUMN uid uuid PRIMARY KEY;"
    )]
    #[case::keyed_under_its_own_name_after_a_rename_to_a_taken_name(
        "ALTER TABLE item DROP COLUMN id; ALTER TABLE item RENAME TO item_new; ALTER TABLE item ADD COLUMN uid uuid PRIMARY KEY;"
    )]
    fn table_renamed_after_the_drop_and_keyed_under_its_last_name_gets_the_new_key_message(
        #[case] change: &str,
    ) {
        let messages =
            messages_for_change(RuleId::Pgm011, ITEM_WITH_PK_AND_ITEM_NEW_WITH_PK, change);
        assert_eq!(messages, [new_key_later("id", "item")]);
    }

    #[rstest]
    #[case::no_key_is_added("ALTER TABLE item DROP COLUMN id; ALTER TABLE item RENAME TO product;")]
    #[case::it_is_keyed_and_then_dropped_under_its_new_name(
        "ALTER TABLE item DROP COLUMN id; ALTER TABLE item RENAME TO product; ALTER TABLE product ADD COLUMN uid uuid PRIMARY KEY; DROP TABLE product;"
    )]
    #[case::a_new_table_with_a_key_is_created_under_its_old_name(
        "ALTER TABLE item DROP COLUMN id; ALTER TABLE item RENAME TO product; CREATE TABLE item (uid uuid PRIMARY KEY);"
    )]
    #[case::a_new_table_with_a_key_is_created_under_a_name_it_had_in_between(
        "ALTER TABLE item DROP COLUMN id; ALTER TABLE item RENAME TO product; ALTER TABLE product RENAME TO article; CREATE TABLE product (uid uuid PRIMARY KEY);"
    )]
    #[case::the_new_name_is_taken_by_a_table_with_a_key(
        "ALTER TABLE item DROP COLUMN id; ALTER TABLE item RENAME TO item_new;"
    )]
    #[case::the_key_it_got_under_its_new_name_is_dropped_again(
        "ALTER TABLE item DROP COLUMN id; ALTER TABLE item RENAME TO product; ALTER TABLE product ADD COLUMN uid uuid NOT NULL; ALTER TABLE product ADD CONSTRAINT pk_product PRIMARY KEY (uid); ALTER TABLE product DROP CONSTRAINT pk_product;"
    )]
    fn table_renamed_after_the_drop_keeps_the_no_row_identity_message_when(#[case] change: &str) {
        let messages =
            messages_for_change(RuleId::Pgm011, ITEM_WITH_PK_AND_ITEM_NEW_WITH_PK, change);
        assert_eq!(messages, [no_row_identity("id", "item")]);
    }

    const ITEM_WITH_PK_AND_UID_AND_TAG: &str = "CREATE TABLE item (id int PRIMARY KEY, uid uuid NOT NULL); CREATE TABLE tag (id int PRIMARY KEY);";

    #[rstest]
    #[case::the_first_statement_drops_a_table_of_the_name_it_is_renamed_to(
        "DROP TABLE IF EXISTS product; ALTER TABLE item RENAME TO product; ALTER TABLE product DROP COLUMN id; ALTER TABLE product ADD PRIMARY KEY (uid);"
    )]
    #[case::the_second_statement_drops_a_table_of_the_name_it_is_renamed_to(
        "CREATE TABLE note (body text); DROP TABLE IF EXISTS product; ALTER TABLE item RENAME TO product; ALTER TABLE product DROP COLUMN id; ALTER TABLE product ADD PRIMARY KEY (uid);"
    )]
    #[case::another_table_is_altered_and_a_table_of_the_name_it_is_renamed_to_is_dropped(
        "ALTER TABLE tag ADD COLUMN z int; DROP TABLE IF EXISTS product; ALTER TABLE item RENAME TO product; ALTER TABLE product DROP COLUMN id; ALTER TABLE product ADD PRIMARY KEY (uid);"
    )]
    fn table_keyed_after_the_drop_gets_the_new_key_message_when_before_the_drop(
        #[case] change: &str,
    ) {
        let messages = messages_for_change(RuleId::Pgm011, ITEM_WITH_PK_AND_UID_AND_TAG, change);
        assert_eq!(messages, [new_key_later("id", "product")]);
    }

    #[test]
    fn table_keyed_under_its_own_name_gets_the_new_key_message_when_its_rejected_rename_follows_the_rename_of_another_table()
     {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ITEM_WITH_PK_AND_UID_AND_TAG,
            "ALTER TABLE item DROP COLUMN id; CREATE TABLE note (body text); ALTER TABLE tag RENAME TO label2; ALTER TABLE item RENAME TO note; ALTER TABLE item ADD PRIMARY KEY (uid);",
        );
        assert_eq!(messages, [new_key_later("id", "item")]);
    }

    #[test]
    fn table_renamed_after_the_drop_to_a_name_freed_earlier_in_the_migration_and_keyed_there_gets_the_new_key_message()
     {
        let messages = messages_for_change(
            RuleId::Pgm011,
            "CREATE TABLE item (id int PRIMARY KEY, uid uuid NOT NULL); CREATE TABLE item_new (id int PRIMARY KEY);",
            "ALTER TABLE item DROP COLUMN id; DROP TABLE item_new; ALTER TABLE item RENAME TO item_new; ALTER TABLE item_new ADD PRIMARY KEY (uid);",
        );
        assert_eq!(messages, [new_key_later("id", "item")]);
    }

    #[test]
    fn table_renamed_after_the_drop_to_a_name_taken_earlier_in_the_migration_keeps_the_no_row_identity_message()
     {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ITEM_WITH_PK,
            "ALTER TABLE item DROP COLUMN id; CREATE TABLE product (uid uuid PRIMARY KEY); ALTER TABLE item RENAME TO product;",
        );
        assert_eq!(messages, [no_row_identity("id", "item")]);
    }

    #[test]
    fn each_of_two_tables_is_followed_through_its_own_rename_when_the_rename_of_one_is_rejected() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            "CREATE TABLE item (id int PRIMARY KEY, name text); CREATE TABLE tag (id int PRIMARY KEY, name text); CREATE TABLE label (id int);",
            "ALTER TABLE item DROP COLUMN id; ALTER TABLE tag DROP COLUMN id; ALTER TABLE tag RENAME TO label; ALTER TABLE item RENAME TO product; ALTER TABLE product ADD COLUMN uid uuid PRIMARY KEY; ALTER TABLE tag ADD COLUMN uid uuid PRIMARY KEY;",
        );
        assert_eq!(
            messages,
            [new_key_later("id", "item"), new_key_later("id", "tag")]
        );
    }

    const SHOP_ITEM_AND_ITEM_NEW_WITH_PK: &str = "CREATE SCHEMA shop; CREATE TABLE shop.item (id int PRIMARY KEY, name text); CREATE TABLE shop.item_new (id int PRIMARY KEY);";

    #[rstest]
    #[case::it_is_dropped_and_create_table_if_not_exists_makes_a_new_one_with_a_key(
        "ALTER TABLE shop.item DROP COLUMN id; DROP TABLE shop.item; CREATE TABLE IF NOT EXISTS shop.item (uid uuid PRIMARY KEY);"
    )]
    #[case::it_is_dropped_and_a_table_with_a_key_is_renamed_to_its_name(
        "ALTER TABLE shop.item DROP COLUMN id; DROP TABLE shop.item; ALTER TABLE shop.item_new RENAME TO item;"
    )]
    #[case::it_is_dropped_under_its_new_name_and_create_table_if_not_exists_makes_a_new_one_with_a_key(
        "ALTER TABLE shop.item DROP COLUMN id; ALTER TABLE shop.item RENAME TO product; DROP TABLE shop.product; CREATE TABLE IF NOT EXISTS shop.product (uid uuid PRIMARY KEY);"
    )]
    #[case::its_schema_is_dropped_and_create_table_if_not_exists_makes_a_new_one_with_a_key(
        "ALTER TABLE shop.item DROP COLUMN id; DROP SCHEMA shop CASCADE; CREATE SCHEMA shop; CREATE TABLE IF NOT EXISTS shop.item (uid uuid PRIMARY KEY);"
    )]
    #[case::its_schema_is_dropped_after_its_rename_and_create_table_if_not_exists_makes_a_new_one_with_a_key(
        "ALTER TABLE shop.item DROP COLUMN id; ALTER TABLE shop.item RENAME TO product; DROP SCHEMA shop CASCADE; CREATE SCHEMA shop; CREATE TABLE IF NOT EXISTS shop.product (uid uuid PRIMARY KEY);"
    )]
    fn table_replaced_after_the_drop_by_another_with_a_key_keeps_the_no_row_identity_message_when(
        #[case] change: &str,
    ) {
        let messages = messages_for_change(RuleId::Pgm011, SHOP_ITEM_AND_ITEM_NEW_WITH_PK, change);
        assert_eq!(messages, [no_row_identity("id", "shop.item")]);
    }

    #[rstest]
    #[case::the_table_is_moved_to_another_schema_and_keyed_there(
        "ALTER TABLE shop.item DROP COLUMN id; ALTER TABLE shop.item SET SCHEMA public; ALTER TABLE public.item ADD COLUMN uid uuid PRIMARY KEY;",
        no_row_identity("id", "shop.item")
    )]
    #[case::the_new_key_is_rolled_back(
        "ALTER TABLE shop.item DROP COLUMN id; BEGIN; ALTER TABLE shop.item ADD COLUMN uid uuid PRIMARY KEY; ROLLBACK;",
        new_key_later("id", "shop.item")
    )]
    #[case::the_new_key_is_rolled_back_to_a_savepoint(
        "BEGIN; ALTER TABLE shop.item DROP COLUMN id; SAVEPOINT before_key; ALTER TABLE shop.item ADD COLUMN uid uuid PRIMARY KEY; ROLLBACK TO before_key; COMMIT;",
        new_key_later("id", "shop.item")
    )]
    #[case::a_do_block_drops_the_new_key(
        "ALTER TABLE shop.item DROP COLUMN id; ALTER TABLE shop.item ADD COLUMN uid uuid PRIMARY KEY; DO $$ BEGIN EXECUTE 'ALTER TABLE shop.item DROP CONSTRAINT item_pkey'; END $$;",
        new_key_later("id", "shop.item")
    )]
    fn known_limit_of_following_the_table_in_one_migration(
        #[case] change: &str,
        #[case] message: String,
    ) {
        let messages = messages_for_change(RuleId::Pgm011, SHOP_ITEM_AND_ITEM_NEW_WITH_PK, change);
        assert_eq!(messages, [message]);
    }

    #[test]
    fn table_renamed_before_the_drop_and_back_after_it_and_then_keyed_gets_the_new_key_message() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            ITEM_WITH_PK,
            "ALTER TABLE item RENAME TO product; ALTER TABLE product DROP COLUMN id; ALTER TABLE product RENAME TO item; ALTER TABLE item ADD COLUMN uid uuid PRIMARY KEY;",
        );
        assert_eq!(messages, [new_key_later("id", "product")]);
    }

    const SHOP_ITEM_WITH_PK: &str =
        "CREATE SCHEMA shop; CREATE TABLE shop.item (id int PRIMARY KEY, name text);";

    #[test]
    fn table_in_another_schema_renamed_after_the_drop_and_then_keyed_gets_the_new_key_message() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            SHOP_ITEM_WITH_PK,
            "ALTER TABLE shop.item DROP COLUMN id; ALTER TABLE shop.item RENAME TO product; ALTER TABLE shop.product ADD COLUMN uid uuid PRIMARY KEY;",
        );
        assert_eq!(messages, [new_key_later("id", "shop.item")]);
    }

    #[test]
    fn table_renamed_and_keyed_after_the_drop_keeps_the_no_row_identity_message_when_its_schema_is_dropped()
     {
        let messages = messages_for_change(
            RuleId::Pgm011,
            SHOP_ITEM_WITH_PK,
            "ALTER TABLE shop.item DROP COLUMN id; ALTER TABLE shop.item RENAME TO product; ALTER TABLE shop.product ADD COLUMN uid uuid PRIMARY KEY; DROP SCHEMA shop CASCADE;",
        );
        assert_eq!(messages, [no_row_identity("id", "shop.item")]);
    }

    #[test]
    fn drop_schema_without_cascade_after_the_new_primary_key_keeps_the_new_key_message() {
        let messages = messages_for_change(
            RuleId::Pgm011,
            SHOP_ITEM_WITH_PK,
            "ALTER TABLE shop.item DROP COLUMN id; ALTER TABLE shop.item ADD COLUMN uid uuid PRIMARY KEY; DROP SCHEMA shop;",
        );
        assert_eq!(messages, [new_key_later("id", "shop.item")]);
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

    fn messages_per_unit_after(history: &str, units: &[(&str, &str)]) -> Vec<Vec<String>> {
        let history_then_units: Vec<(&str, &str)> = std::iter::once(("history.sql", history))
            .chain(units.iter().copied())
            .collect();
        messages_per_unit(RuleId::Pgm011, &history_then_units)
            .into_iter()
            .skip(1)
            .collect()
    }

    fn messages_per_changeset_after(history: &str, changesets: &[&str]) -> Vec<Vec<String>> {
        let in_one_changelog: Vec<(&str, &str)> = changesets
            .iter()
            .map(|sql| ("changelog.xml", *sql))
            .collect();
        messages_per_unit_after(history, &in_one_changelog)
    }

    fn message_of_the_first_changeset(history: &str, changesets: &[&str]) -> Vec<String> {
        messages_per_changeset_after(history, changesets)
            .into_iter()
            .next()
            .unwrap_or_default()
    }

    const DROP_ITEM_ID: &str = "ALTER TABLE item DROP COLUMN id;";

    #[rstest]
    #[case::the_next_changeset(&[
        DROP_ITEM_ID,
        "ALTER TABLE item ADD COLUMN uid uuid NOT NULL; ALTER TABLE item ADD PRIMARY KEY (uid);",
    ])]
    #[case::two_changesets_further_on(&[
        DROP_ITEM_ID,
        "ALTER TABLE item ADD COLUMN uid uuid NOT NULL;",
        "ALTER TABLE item ADD CONSTRAINT pk_item PRIMARY KEY (uid);",
    ])]
    #[case::after_a_changeset_renamed_the_table(&[
        DROP_ITEM_ID,
        "ALTER TABLE item RENAME TO product;",
        "ALTER TABLE product ADD COLUMN uid uuid NOT NULL;",
        "ALTER TABLE product ADD PRIMARY KEY (uid);",
    ])]
    #[case::before_a_changeset_renames_the_table(&[
        DROP_ITEM_ID,
        "ALTER TABLE item ADD COLUMN uid uuid PRIMARY KEY;",
        "ALTER TABLE item RENAME TO product;",
    ])]
    #[case::after_create_table_if_not_exists_of_the_same_table(&[
        DROP_ITEM_ID,
        "CREATE TABLE IF NOT EXISTS item (uid uuid);",
        "ALTER TABLE item ADD COLUMN uid uuid PRIMARY KEY;",
    ])]
    #[case::after_another_schema_is_dropped(&[
        DROP_ITEM_ID,
        "DROP SCHEMA audit CASCADE;",
        "ALTER TABLE item ADD COLUMN uid uuid PRIMARY KEY;",
    ])]
    #[case::after_a_do_block_that_names_another_table(&[
        DROP_ITEM_ID,
        "DO $$ BEGIN DELETE FROM audit.log; END $$;",
        "ALTER TABLE item ADD COLUMN uid uuid PRIMARY KEY;",
    ])]
    fn primary_key_added_by_a_later_changeset_of_the_same_file_gets_the_new_key_message(
        #[case] changesets: &[&str],
    ) {
        let messages = messages_per_changeset_after(
            "CREATE TABLE item (id int PRIMARY KEY, name text); CREATE SCHEMA audit; CREATE TABLE audit.log (id int);",
            changesets,
        );

        assert_eq!(messages[0], [new_key_later("id", "item")]);
        assert!(messages[1..].iter().all(Vec::is_empty), "got {messages:?}");
    }

    #[rstest]
    #[case::no_later_changeset_adds_a_key(&[
        DROP_ITEM_ID,
        "ALTER TABLE item ADD COLUMN uid uuid NOT NULL;",
    ])]
    #[case::a_later_changeset_drops_the_table(&[
        DROP_ITEM_ID,
        "ALTER TABLE item ADD COLUMN uid uuid PRIMARY KEY;",
        "DROP TABLE item;",
    ])]
    #[case::a_later_changeset_drops_the_table_and_creates_another_with_a_key(&[
        DROP_ITEM_ID,
        "DROP TABLE item;",
        "CREATE TABLE item (uid uuid PRIMARY KEY);",
    ])]
    #[case::a_later_changeset_drops_the_schema_and_creates_the_table_again_with_a_key(&[
        DROP_ITEM_ID,
        "DROP SCHEMA public CASCADE;",
        "CREATE SCHEMA public; CREATE TABLE item (uid uuid PRIMARY KEY);",
    ])]
    #[case::later_changesets_swap_the_table_for_another_with_a_key(&[
        DROP_ITEM_ID,
        "ALTER TABLE item RENAME TO item_old;",
        "ALTER TABLE item_new RENAME TO item;",
    ])]
    #[case::a_later_changeset_adds_a_key_and_another_drops_it_again(&[
        DROP_ITEM_ID,
        "ALTER TABLE item ADD COLUMN uid uuid NOT NULL; ALTER TABLE item ADD CONSTRAINT pk_item PRIMARY KEY (uid);",
        "ALTER TABLE item DROP CONSTRAINT pk_item;",
    ])]
    #[case::a_later_changeset_creates_the_table_again_with_a_key(&[
        DROP_ITEM_ID,
        "CREATE TABLE item (uid uuid PRIMARY KEY);",
    ])]
    #[case::a_later_changeset_adds_a_key_and_rolls_it_back(&[
        DROP_ITEM_ID,
        "BEGIN; ALTER TABLE item ADD COLUMN uid uuid PRIMARY KEY; ROLLBACK;",
    ])]
    #[case::a_later_changeset_adds_a_key_and_another_rolls_something_back(&[
        DROP_ITEM_ID,
        "ALTER TABLE item ADD COLUMN uid uuid PRIMARY KEY;",
        "BEGIN; ALTER TABLE item_new ADD COLUMN note text; ROLLBACK;",
    ])]
    #[case::a_later_changeset_adds_a_key_and_a_do_block_names_the_table(&[
        DROP_ITEM_ID,
        "ALTER TABLE item ADD COLUMN uid uuid PRIMARY KEY;",
        "DO $$ BEGIN EXECUTE 'ALTER TABLE item DROP CONSTRAINT item_pkey'; END $$;",
    ])]
    #[case::a_later_changeset_adds_a_key_and_a_statement_that_fails_to_parse_names_the_table(&[
        DROP_ITEM_ID,
        "ALTER TABLE item ADD COLUMN uid uuid PRIMARY KEY;",
        "ALTER TABLE item DROP CONSTRAINT ${key_name};",
    ])]
    fn primary_key_column_drop_keeps_the_no_row_identity_message_when(#[case] changesets: &[&str]) {
        let message = message_of_the_first_changeset(
            "CREATE TABLE item (id int PRIMARY KEY, name text); CREATE TABLE item_new (id int PRIMARY KEY);",
            changesets,
        );

        assert_eq!(message, [no_row_identity("id", "item")]);
    }

    const DROP_ITEM_ID_AND_ADD_A_KEY: &str = "ALTER TABLE item DROP COLUMN id; ALTER TABLE item ADD COLUMN uid uuid NOT NULL; ALTER TABLE item ADD CONSTRAINT pk_item PRIMARY KEY (uid);";

    #[rstest]
    #[case::a_later_changeset_rolls_something_unrelated_back(&[
        DROP_ITEM_ID_AND_ADD_A_KEY,
        "BEGIN; UPDATE item_new SET id = 1; ROLLBACK;",
    ])]
    #[case::a_later_do_block_names_the_table(&[
        DROP_ITEM_ID_AND_ADD_A_KEY,
        "DO $$ BEGIN UPDATE item SET name = upper(name); END $$;",
    ])]
    #[case::a_later_statement_that_fails_to_parse_names_the_table(&[
        DROP_ITEM_ID_AND_ADD_A_KEY,
        "ALTER TABLE item ADD COLUMN ${column_name} text;",
    ])]
    #[case::a_later_changeset_drops_the_key_by_name(&[
        DROP_ITEM_ID_AND_ADD_A_KEY,
        "ALTER TABLE item DROP CONSTRAINT pk_item;",
    ])]
    #[case::a_later_do_block_drops_the_key_without_naming_it(&[
        DROP_ITEM_ID_AND_ADD_A_KEY,
        "DO $$ DECLARE key_name text; BEGIN SELECT conname INTO key_name FROM pg_constraint WHERE conrelid = 'item'::regclass AND contype = 'p'; EXECUTE 'ALTER TABLE item DROP CONSTRAINT ' || key_name; END $$;",
    ])]
    #[case::a_later_changeset_drops_the_table(&[
        DROP_ITEM_ID_AND_ADD_A_KEY,
        "DROP TABLE item;",
    ])]
    fn primary_key_added_by_the_changeset_that_drops_the_column_gets_the_new_key_message_whatever_later_changesets_do(
        #[case] changesets: &[&str],
    ) {
        let message = message_of_the_first_changeset(
            "CREATE TABLE item (id int PRIMARY KEY, name text); CREATE TABLE item_new (id int PRIMARY KEY);",
            changesets,
        );

        assert_eq!(message, [new_key_later("id", "item")]);
    }

    const DROP_ITEM_ID_AND_RENAME_TO_PRODUCT: &str =
        "ALTER TABLE item DROP COLUMN id; ALTER TABLE item RENAME TO product;";
    const ADD_A_KEY_TO_PRODUCT: &str = "ALTER TABLE product ADD COLUMN uid uuid PRIMARY KEY;";

    #[rstest]
    #[case::the_next_changeset_keys_the_new_name(&[
        DROP_ITEM_ID_AND_RENAME_TO_PRODUCT,
        ADD_A_KEY_TO_PRODUCT,
    ])]
    #[case::the_changeset_itself_keys_the_new_name(&[
        "ALTER TABLE item DROP COLUMN id; ALTER TABLE item RENAME TO product; ALTER TABLE product ADD COLUMN uid uuid PRIMARY KEY;",
    ])]
    #[case::the_changeset_itself_keys_the_new_name_and_a_later_one_drops_the_table(&[
        "ALTER TABLE item DROP COLUMN id; ALTER TABLE item RENAME TO product; ALTER TABLE product ADD COLUMN uid uuid PRIMARY KEY;",
        "DROP TABLE product;",
    ])]
    #[case::the_changeset_renames_it_twice_and_the_next_keys_the_last_name(&[
        "ALTER TABLE item DROP COLUMN id; ALTER TABLE item RENAME TO product; ALTER TABLE product RENAME TO article;",
        "ALTER TABLE article ADD COLUMN uid uuid PRIMARY KEY;",
    ])]
    #[case::a_later_changeset_renames_it_again_and_another_keys_the_last_name(&[
        DROP_ITEM_ID_AND_RENAME_TO_PRODUCT,
        "ALTER TABLE product RENAME TO article;",
        "ALTER TABLE article ADD COLUMN uid uuid PRIMARY KEY;",
    ])]
    #[case::a_later_changeset_renames_it_back_and_keys_it(&[
        DROP_ITEM_ID_AND_RENAME_TO_PRODUCT,
        "ALTER TABLE product RENAME TO item; ALTER TABLE item ADD COLUMN uid uuid PRIMARY KEY;",
    ])]
    #[case::a_later_statement_that_fails_to_parse_names_only_its_old_name(&[
        DROP_ITEM_ID_AND_RENAME_TO_PRODUCT,
        ADD_A_KEY_TO_PRODUCT,
        "ALTER TABLE item ADD COLUMN ${column_name} text;",
    ])]
    #[case::a_later_do_block_names_only_its_old_name(&[
        DROP_ITEM_ID_AND_RENAME_TO_PRODUCT,
        ADD_A_KEY_TO_PRODUCT,
        "DO $$ BEGIN UPDATE item SET name = upper(name); END $$;",
    ])]
    #[case::a_later_statement_that_fails_to_parse_names_only_a_name_it_no_longer_has_by_then(&[
        DROP_ITEM_ID_AND_RENAME_TO_PRODUCT,
        "ALTER TABLE product RENAME TO article;",
        "ALTER TABLE article ADD COLUMN uid uuid PRIMARY KEY;",
        "ALTER TABLE product ADD COLUMN ${column_name} text;",
    ])]
    fn table_renamed_by_the_changeset_that_drops_the_column_and_keyed_under_its_last_name_gets_the_new_key_message(
        #[case] changesets: &[&str],
    ) {
        let message = message_of_the_first_changeset(ITEM_WITH_PK, changesets);

        assert_eq!(message, [new_key_later("id", "item")]);
    }

    #[rstest]
    #[case::no_later_changeset_adds_a_key(&[
        DROP_ITEM_ID_AND_RENAME_TO_PRODUCT,
        "ALTER TABLE product ADD COLUMN uid uuid NOT NULL;",
    ])]
    #[case::a_later_changeset_creates_a_table_with_a_key_under_its_old_name(&[
        DROP_ITEM_ID_AND_RENAME_TO_PRODUCT,
        "CREATE TABLE item (uid uuid PRIMARY KEY);",
    ])]
    #[case::a_later_changeset_keys_it_and_another_drops_it_under_its_new_name(&[
        DROP_ITEM_ID_AND_RENAME_TO_PRODUCT,
        ADD_A_KEY_TO_PRODUCT,
        "DROP TABLE product;",
    ])]
    #[case::a_later_changeset_drops_it_and_creates_a_table_with_a_key_under_its_new_name(&[
        DROP_ITEM_ID_AND_RENAME_TO_PRODUCT,
        "DROP TABLE product;",
        "CREATE TABLE product (uid uuid PRIMARY KEY);",
    ])]
    #[case::a_later_changeset_keys_it_and_a_statement_that_fails_to_parse_names_its_new_name(&[
        DROP_ITEM_ID_AND_RENAME_TO_PRODUCT,
        ADD_A_KEY_TO_PRODUCT,
        "ALTER TABLE product DROP CONSTRAINT ${key_name};",
    ])]
    #[case::a_later_changeset_keys_it_and_a_do_block_names_its_new_name(&[
        DROP_ITEM_ID_AND_RENAME_TO_PRODUCT,
        ADD_A_KEY_TO_PRODUCT,
        "DO $$ BEGIN EXECUTE 'ALTER TABLE product DROP CONSTRAINT product_pkey'; END $$;",
    ])]
    #[case::a_later_changeset_renames_and_keys_it_and_a_statement_that_fails_to_parse_names_its_last_name(&[
        DROP_ITEM_ID_AND_RENAME_TO_PRODUCT,
        "ALTER TABLE product RENAME TO article; ALTER TABLE article ADD COLUMN uid uuid PRIMARY KEY;",
        "ALTER TABLE article DROP CONSTRAINT ${key_name};",
    ])]
    #[case::a_later_changeset_keys_it_and_another_rolls_something_back(&[
        DROP_ITEM_ID_AND_RENAME_TO_PRODUCT,
        ADD_A_KEY_TO_PRODUCT,
        "BEGIN; ALTER TABLE product ADD COLUMN note text; ROLLBACK;",
    ])]
    fn table_renamed_by_the_changeset_that_drops_the_column_keeps_the_no_row_identity_message_when(
        #[case] changesets: &[&str],
    ) {
        let message = message_of_the_first_changeset(ITEM_WITH_PK, changesets);

        assert_eq!(message, [no_row_identity("id", "item")]);
    }

    #[rstest]
    #[case::renamed_away_and_created_again(&[
        "ALTER TABLE item DROP COLUMN id; ALTER TABLE item RENAME TO item_old; CREATE TABLE item (uid uuid NOT NULL);",
        "ALTER TABLE item ADD PRIMARY KEY (uid);",
    ])]
    #[case::dropped_and_created_again(&[
        "ALTER TABLE item DROP COLUMN id; DROP TABLE item; CREATE TABLE item (uid uuid NOT NULL);",
        "ALTER TABLE item ADD PRIMARY KEY (uid);",
    ])]
    fn table_replaced_by_the_changeset_that_drops_the_column_and_keyed_by_the_next_keeps_the_no_row_identity_message(
        #[case] changesets: &[&str],
    ) {
        let message = message_of_the_first_changeset(ITEM_WITH_PK, changesets);

        assert_eq!(message, [no_row_identity("id", "item")]);
    }

    #[test]
    fn primary_key_added_in_a_later_file_keeps_the_no_row_identity_message() {
        let messages = messages_per_unit_after(
            ITEM_WITH_PK,
            &[
                ("changelog.xml", DROP_ITEM_ID),
                (
                    "later.xml",
                    "ALTER TABLE item ADD COLUMN uid uuid PRIMARY KEY;",
                ),
            ],
        );

        assert_eq!(messages, [vec![no_row_identity("id", "item")], Vec::new()]);
    }

    #[test]
    fn primary_key_added_by_another_file_before_the_last_changeset_of_the_file_gets_the_new_key_message()
     {
        let messages = messages_per_unit_after(
            ITEM_WITH_PK,
            &[
                ("changelog.xml", DROP_ITEM_ID),
                (
                    "included.xml",
                    "ALTER TABLE item ADD COLUMN uid uuid PRIMARY KEY;",
                ),
                ("changelog.xml", "ALTER TABLE item ADD COLUMN note text;"),
            ],
        );

        assert_eq!(messages[0], [new_key_later("id", "item")]);
    }

    #[test]
    fn each_changeset_that_drops_a_key_column_gets_the_new_key_message_when_the_file_ends_with_a_key()
     {
        let messages = messages_per_changeset_after(
            ITEM_WITH_PK,
            &[
                "ALTER TABLE item DROP COLUMN id; ALTER TABLE item ADD COLUMN uid uuid PRIMARY KEY;",
                "ALTER TABLE item DROP COLUMN uid;",
                "ALTER TABLE item ADD COLUMN code int PRIMARY KEY;",
            ],
        );

        assert_eq!(
            messages,
            [
                vec![new_key_later("id", "item")],
                vec![new_key_later("uid", "item")],
                Vec::new()
            ]
        );
    }
}
