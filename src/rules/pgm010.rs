#![doc = include_str!("docs/pgm010.md")]

use crate::catalog::types::ConstraintState;
use crate::message::finding_message;
use crate::parser::ir::{AlterTableAction, IndexColumn, IrNode, Located};
use crate::rules::listing::listed_columns;
use crate::rules::{Finding, LintContext, Rule, Severity, drop_column_check};

pub(super) const DESCRIPTION: &str = "DROP COLUMN silently removes unique constraint";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm010.md");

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
            let dropped_by_statement: Vec<&str> = at
                .actions
                .iter()
                .filter_map(|action| match action {
                    AlterTableAction::DropColumn { name } => Some(name.as_str()),
                    _ => None,
                })
                .collect();
            let remaining_of = |columns: &[&str]| -> Vec<String> {
                let mut remaining: Vec<String> = Vec::new();
                for column in columns {
                    if !dropped_by_statement.contains(column)
                        && !remaining.iter().any(|seen| seen == column)
                    {
                        remaining.push((*column).to_string());
                    }
                }
                remaining
            };
            let finding = |kind: &str, removed: &str, key: &[&str], remaining: &[String]| {
                rule.make_finding(
                    finding_message!(
                        "Dropping column '{name}' from table '{table}' silently removes \
                         unique {kind} '{removed}' on ({key}). The remaining column(s) \
                         [{remaining}] lose that uniqueness guarantee. Add a unique \
                         constraint or index on them if it is still needed.",
                        name,
                        table = at.name.display_name(),
                        kind,
                        removed,
                        key = listed_columns(key),
                        remaining = listed_columns(remaining)
                    ),
                    ctx.file,
                    &stmt.span,
                )
            };

            let mut findings = Vec::new();
            for constraint in table.constraints_involving_column(name) {
                if let ConstraintState::Unique {
                    name: constraint_name,
                    columns,
                } = constraint
                {
                    let key: Vec<&str> = columns.iter().map(String::as_str).collect();
                    let remaining = remaining_of(&key);
                    if !remaining.is_empty() {
                        findings.push(finding("constraint", constraint_name, &key, &remaining));
                    }
                }
            }

            // PostgreSQL drops a constraint and its backing index, which has the
            // constraint's name, as one object: a UNIQUE constraint's is judged above
            // and a PRIMARY KEY's is PGM011's to report.
            for idx in table.indexes_involving_column(name) {
                if !idx.unique || table.constraint_backed_by(&idx.name).is_some() {
                    continue;
                }
                let key: Vec<&str> = idx.entries.iter().map(index_key_text).collect();
                let referenced: Vec<&str> = idx.entries.iter().flat_map(key_columns).collect();
                let remaining = remaining_of(&referenced);
                if !remaining.is_empty() {
                    findings.push(finding("index", &idx.name, &key, &remaining));
                }
            }

            findings
        },
    )
}

/// An index key as written: the column name, or the expression's SQL text.
fn index_key_text(entry: &IndexColumn) -> &str {
    match entry {
        IndexColumn::Column(column) => column,
        IndexColumn::Expression { text, .. } => text,
    }
}

/// The columns an index key reads: the column itself, or those its expression references.
fn key_columns(entry: &IndexColumn) -> Vec<&str> {
    match entry {
        IndexColumn::Column(column) => vec![column.as_str()],
        IndexColumn::Expression {
            referenced_columns, ..
        } => referenced_columns.iter().map(String::as_str).collect(),
    }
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

    #[test]
    fn test_drop_column_with_unique_constraint_fires() {
        let before = CatalogBuilder::new()
            .table("users", |t| {
                t.column("id", "integer", false)
                    .column("email", "text", false)
                    .column("tenant", "bigint", false)
                    .pk(&["id"])
                    .unique("uq_users_tenant_email", &["tenant", "email"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("users"),
            actions: vec![AlterTableAction::DropColumn {
                name: "email".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm010.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_drop_column_with_unique_index_fires() {
        let before = CatalogBuilder::new()
            .table("products", |t| {
                t.column("id", "integer", false)
                    .column("code", "text", false)
                    .column("vendor", "text", false)
                    .pk(&["id"])
                    .index("idx_products_vendor_code_unique", &["vendor", "code"], true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("products"),
            actions: vec![AlterTableAction::DropColumn {
                name: "code".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm010.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_drop_column_not_in_unique_no_finding() {
        let before = CatalogBuilder::new()
            .table("users", |t| {
                t.column("id", "integer", false)
                    .column("email", "text", false)
                    .column("name", "text", true)
                    .pk(&["id"])
                    .unique("uq_users_email", &["email"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("users"),
            actions: vec![AlterTableAction::DropColumn {
                name: "name".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm010.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_drop_column_nonexistent_table_no_finding() {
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

        let findings = RuleId::Pgm010.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_drop_pk_column_does_not_fire_pgm010() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false).pk(&["id"]);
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

        let findings = RuleId::Pgm010.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_fires_even_when_table_in_created_set() {
        let before = CatalogBuilder::new()
            .table("users", |t| {
                t.column("id", "integer", false)
                    .column("email", "text", false)
                    .column("tenant", "bigint", false)
                    .pk(&["id"])
                    .unique("uq_users_tenant_email", &["tenant", "email"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", created: ["users"]);

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("users"),
            actions: vec![AlterTableAction::DropColumn {
                name: "email".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm010.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule_id, RuleId::Pgm010);
    }

    #[test]
    fn test_multi_column_unique_drop_one_fires() {
        let before = CatalogBuilder::new()
            .table("subscriptions", |t| {
                t.column("id", "integer", false)
                    .column("a", "text", false)
                    .column("b", "text", false)
                    .pk(&["id"])
                    .unique("uq_subscriptions_a_b", &["a", "b"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("subscriptions"),
            actions: vec![AlterTableAction::DropColumn {
                name: "a".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm010.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_drop_column_with_plain_unique_constraint_fires_once() {
        use crate::catalog::replay::apply;
        use crate::input::MigrationUnit;
        use std::path::PathBuf;

        let mut catalog = CatalogBuilder::new()
            .table("users", |t| {
                t.column("id", "integer", false)
                    .column("email", "text", false)
                    .column("tenant", "bigint", false)
                    .pk(&["id"]);
            })
            .build();

        let unit = MigrationUnit {
            id: "add_unique".to_string(),
            statements: vec![Located {
                node: IrNode::AlterTable(AlterTable {
                    only: false,
                    name: QualifiedName::unqualified("users").resolve("public"),
                    actions: vec![AlterTableAction::add_constraint(TableConstraint::Unique {
                        name: Some("uq_users_tenant_email".to_string()),
                        columns: vec!["tenant".to_string(), "email".to_string()],
                        include_columns: vec![],
                        using_index: None,
                    })],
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
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("users"),
            actions: vec![AlterTableAction::DropColumn {
                name: "email".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm010.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "constraint and its own backing index are one event, not two"
        );
    }

    #[test]
    fn test_drop_unique_column_created_via_using_index_fires() {
        use crate::catalog::replay::apply;
        use crate::input::MigrationUnit;
        use std::path::PathBuf;

        let mut catalog = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("email", "text", false)
                    .column("tenant", "bigint", false)
                    .pk(&["id"])
                    .index("idx_orders_tenant_email", &["tenant", "email"], true);
            })
            .build();

        let unit = MigrationUnit {
            id: "add_unique".to_string(),
            statements: vec![Located {
                node: IrNode::AlterTable(AlterTable {
                    only: false,
                    name: QualifiedName::unqualified("orders").resolve("public"),
                    actions: vec![AlterTableAction::add_constraint(TableConstraint::Unique {
                        name: Some("uq_orders_tenant_email".to_string()),
                        columns: vec![],
                        using_index: Some("idx_orders_tenant_email".to_string()),
                        include_columns: vec![],
                    })],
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
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::DropColumn {
                name: "email".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm010.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "Should detect unique constraint removal even when created via USING INDEX"
        );
    }

    #[test]
    fn test_drop_multi_column_unique_partial_drop_fires() {
        let before = CatalogBuilder::new()
            .table("products", |t| {
                t.column("id", "integer", false)
                    .column("category", "text", false)
                    .column("code", "text", false)
                    .pk(&["id"])
                    .unique("uq_products_cat_code", &["category", "code"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("products"),
            actions: vec![AlterTableAction::DropColumn {
                name: "code".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm010.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
    }

    #[test]
    fn test_drop_column_after_unique_already_dropped_no_finding() {
        let before = CatalogBuilder::new()
            .table("users", |t| {
                t.column("id", "integer", false)
                    .column("email", "text", false)
                    .pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("users"),
            actions: vec![AlterTableAction::DropColumn {
                name: "email".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm010.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "Should not fire when UNIQUE was already explicitly dropped"
        );
    }

    #[test]
    fn test_drop_pkey_index_column_not_pgm010() {
        let before = CatalogBuilder::new()
            .table("users", |t| {
                t.column("id", "integer", false)
                    .column("email", "text", false)
                    .pk(&["id"])
                    .index("users_pkey", &["id"], true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("users"),
            actions: vec![AlterTableAction::DropColumn {
                name: "id".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm010.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "the PK's backing index belongs to PGM011, got {findings:?}"
        );
    }

    #[test]
    fn test_drop_named_pk_column_not_pgm010() {
        let before = catalog_from_sql(
            "CREATE TABLE users (id int, email text, CONSTRAINT pk_users PRIMARY KEY (id));",
        );
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql("ALTER TABLE users DROP COLUMN id;"));

        let findings = RuleId::Pgm010.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "named PK's backing index should not trigger PGM010, got {findings:?}"
        );
    }

    #[test]
    fn test_drop_unnamed_unique_column_of_schema_qualified_table_reported_once() {
        let before = catalog_from_sql(
            "CREATE TABLE analytics.users (id int, tenant int, email text, UNIQUE (tenant, email));",
        );
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql("ALTER TABLE analytics.users DROP COLUMN email;"));

        let findings = RuleId::Pgm010.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
    }

    #[test]
    fn test_drop_unnamed_unique_column_names_the_generated_constraint() {
        let before = catalog_from_sql(
            "CREATE TABLE users (id int, tenant int, email text, UNIQUE (tenant, email));",
        );
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql("ALTER TABLE users DROP COLUMN email;"));

        let findings = RuleId::Pgm010.check(&stmts, &ctx);
        let messages: Vec<&str> = findings.iter().map(|f| f.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "Dropping column 'email' from table 'users' silently removes unique constraint 'users_tenant_email_key' on (tenant, email). The remaining column(s) [tenant] lose that uniqueness guarantee. Add a unique constraint or index on them if it is still needed."
            ]
        );
    }

    #[test]
    fn test_drop_column_of_pk_added_using_index_not_pgm010() {
        let before = catalog_from_sql(
            "CREATE TABLE users (id int NOT NULL);
             CREATE UNIQUE INDEX users_id_idx ON users (id);
             ALTER TABLE users ADD PRIMARY KEY USING INDEX users_id_idx;",
        );
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql("ALTER TABLE users DROP COLUMN id;"));

        let findings = RuleId::Pgm010.check(&stmts, &ctx);
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn test_drop_pk_column_after_table_rename_not_pgm010() {
        let before = catalog_from_sql(
            "CREATE TABLE orders (id int, PRIMARY KEY (id));
             ALTER TABLE orders RENAME TO purchases;",
        );
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql("ALTER TABLE purchases DROP COLUMN id;"));

        let findings = RuleId::Pgm010.check(&stmts, &ctx);
        assert!(findings.is_empty(), "got {findings:?}");
    }

    const USERS_WITH_UNIQUE_EMAIL: &str = "CREATE TABLE users (id bigint PRIMARY KEY, email text, tenant bigint, CONSTRAINT users_email_key UNIQUE (email, tenant)); CREATE UNIQUE INDEX users_tenant_idx ON users (tenant, id);";

    #[test]
    fn unique_constraint_dropped_by_an_earlier_statement_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            USERS_WITH_UNIQUE_EMAIL,
            "ALTER TABLE users DROP CONSTRAINT users_email_key; ALTER TABLE users DROP COLUMN email;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn unique_constraint_dropped_in_the_same_alter_table_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            USERS_WITH_UNIQUE_EMAIL,
            "ALTER TABLE users DROP CONSTRAINT users_email_key, DROP COLUMN email;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn unique_constraint_dropped_in_the_same_alter_table_after_the_column_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            USERS_WITH_UNIQUE_EMAIL,
            "ALTER TABLE users DROP COLUMN email, DROP CONSTRAINT users_email_key;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn unique_index_dropped_by_an_earlier_statement_leaves_only_the_constraint_reported() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            USERS_WITH_UNIQUE_EMAIL,
            "DROP INDEX users_tenant_idx; ALTER TABLE users DROP COLUMN tenant;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'tenant' from table 'users' silently removes unique constraint 'users_email_key' on (email, tenant). The remaining column(s) [email] lose that uniqueness guarantee. Add a unique constraint or index on them if it is still needed."
            ]
        );
    }

    #[test]
    fn unique_constraint_added_earlier_in_the_migration_is_reported() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            USERS_WITH_UNIQUE_EMAIL,
            "ALTER TABLE users ADD COLUMN phone text; ALTER TABLE users ADD CONSTRAINT users_phone_key UNIQUE (id, phone); ALTER TABLE users DROP COLUMN phone;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'phone' from table 'users' silently removes unique constraint 'users_phone_key' on (id, phone). The remaining column(s) [id] lose that uniqueness guarantee. Add a unique constraint or index on them if it is still needed."
            ]
        );
    }

    #[test]
    fn unique_constraint_of_a_table_renamed_earlier_in_the_migration_is_reported() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            USERS_WITH_UNIQUE_EMAIL,
            "ALTER TABLE users RENAME TO accounts; ALTER TABLE accounts DROP COLUMN email;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'email' from table 'accounts' silently removes unique constraint 'users_email_key' on (email, tenant). The remaining column(s) [tenant] lose that uniqueness guarantee. Add a unique constraint or index on them if it is still needed."
            ]
        );
    }

    #[test]
    fn single_column_unique_constraint_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            "CREATE TABLE users (id bigint PRIMARY KEY, email text UNIQUE);",
            "ALTER TABLE users DROP COLUMN email;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn single_column_unique_index_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            "CREATE TABLE users (id bigint PRIMARY KEY, email text); CREATE UNIQUE INDEX users_email_idx ON users (email);",
            "ALTER TABLE users DROP COLUMN email;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn unique_index_on_an_expression_of_one_column_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            "CREATE TABLE users (id bigint PRIMARY KEY, email text); CREATE UNIQUE INDEX users_email_idx ON users (lower(email));",
            "ALTER TABLE users DROP COLUMN email;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn unique_index_with_only_include_columns_remaining_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            "CREATE TABLE users (id bigint PRIMARY KEY, email text, name text); CREATE UNIQUE INDEX users_email_idx ON users (email) INCLUDE (name);",
            "ALTER TABLE users DROP COLUMN email;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn unique_index_with_an_expression_key_names_the_columns_that_remain() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            "CREATE TABLE users (id bigint PRIMARY KEY, email text, tenant bigint); CREATE UNIQUE INDEX users_tenant_email_idx ON users (tenant, lower(email));",
            "ALTER TABLE users DROP COLUMN tenant;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'tenant' from table 'users' silently removes unique index 'users_tenant_email_idx' on (tenant, lower(email)). The remaining column(s) [email] lose that uniqueness guarantee. Add a unique constraint or index on them if it is still needed."
            ]
        );
    }

    #[test]
    fn unique_constraint_with_every_column_dropped_in_one_alter_table_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            USERS_WITH_UNIQUE_EMAIL,
            "DROP INDEX users_tenant_idx; ALTER TABLE users DROP COLUMN email, DROP COLUMN tenant;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn unique_constraint_with_two_of_three_columns_dropped_in_one_alter_table_is_reported_once() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            "CREATE TABLE users (id bigint PRIMARY KEY, email text, tenant bigint, region text, CONSTRAINT users_key UNIQUE (region, tenant, email));",
            "ALTER TABLE users DROP COLUMN email, DROP COLUMN tenant;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'email' from table 'users' silently removes unique constraint 'users_key' on (region, tenant, email). The remaining column(s) [region] lose that uniqueness guarantee. Add a unique constraint or index on them if it is still needed."
            ]
        );
    }

    #[test]
    fn columns_dropped_by_separate_statements_are_reported_at_the_first() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            USERS_WITH_UNIQUE_EMAIL,
            "DROP INDEX users_tenant_idx; ALTER TABLE users DROP COLUMN email; ALTER TABLE users DROP COLUMN tenant;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'email' from table 'users' silently removes unique constraint 'users_email_key' on (email, tenant). The remaining column(s) [tenant] lose that uniqueness guarantee. Add a unique constraint or index on them if it is still needed."
            ]
        );
    }

    #[test]
    fn column_in_two_unique_constraints_gives_two_findings() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            "CREATE TABLE users (id bigint PRIMARY KEY, email text, tenant bigint, region text, CONSTRAINT users_tenant_email_key UNIQUE (tenant, email), CONSTRAINT users_region_email_key UNIQUE (region, email));",
            "ALTER TABLE users DROP COLUMN email;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'email' from table 'users' silently removes unique constraint 'users_tenant_email_key' on (tenant, email). The remaining column(s) [tenant] lose that uniqueness guarantee. Add a unique constraint or index on them if it is still needed.",
                "Dropping column 'email' from table 'users' silently removes unique constraint 'users_region_email_key' on (region, email). The remaining column(s) [region] lose that uniqueness guarantee. Add a unique constraint or index on them if it is still needed."
            ]
        );
    }

    #[test]
    fn unique_constraint_and_independent_unique_index_on_the_dropped_column_are_both_reported() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            USERS_WITH_UNIQUE_EMAIL,
            "ALTER TABLE users DROP COLUMN tenant;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'tenant' from table 'users' silently removes unique constraint 'users_email_key' on (email, tenant). The remaining column(s) [email] lose that uniqueness guarantee. Add a unique constraint or index on them if it is still needed.",
                "Dropping column 'tenant' from table 'users' silently removes unique index 'users_tenant_idx' on (tenant, id). The remaining column(s) [id] lose that uniqueness guarantee. Add a unique constraint or index on them if it is still needed."
            ]
        );
    }

    #[test]
    fn remaining_column_that_is_a_plain_key_and_inside_an_expression_key_is_listed_once() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            "CREATE TABLE users (id bigint PRIMARY KEY, email text, region text); CREATE UNIQUE INDEX users_region_email_idx ON users (region, lower(region || email));",
            "ALTER TABLE users DROP COLUMN email;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'email' from table 'users' silently removes unique index 'users_region_email_idx' on (region, lower(region || email)). The remaining column(s) [region] lose that uniqueness guarantee. Add a unique constraint or index on them if it is still needed."
            ]
        );
    }

    #[test]
    fn unique_index_on_a_column_and_an_expression_of_the_same_column_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            "CREATE TABLE users (id bigint PRIMARY KEY, email text); CREATE UNIQUE INDEX users_email_idx ON users (email, lower(email));",
            "ALTER TABLE users DROP COLUMN email;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn multi_column_partial_unique_index_with_a_key_column_dropped_is_reported() {
        let messages = messages_for_change(
            RuleId::Pgm010,
            "CREATE TABLE users (id bigint PRIMARY KEY, email text, tenant bigint, deleted_at timestamptz); CREATE UNIQUE INDEX users_tenant_email_idx ON users (tenant, email) WHERE deleted_at IS NULL;",
            "ALTER TABLE users DROP COLUMN email;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'email' from table 'users' silently removes unique index 'users_tenant_email_idx' on (tenant, email). The remaining column(s) [tenant] lose that uniqueness guarantee. Add a unique constraint or index on them if it is still needed."
            ]
        );
    }

    #[test]
    fn key_and_remaining_columns_beyond_the_thirty_second_are_counted_and_not_written() {
        let columns: Vec<String> = (1..=35).map(|n| format!("c{n}")).collect();
        let history = format!(
            "CREATE TABLE wide ({}, CONSTRAINT wide_key UNIQUE ({}));",
            columns
                .iter()
                .map(|column| format!("{column} int"))
                .collect::<Vec<_>>()
                .join(", "),
            columns.join(", ")
        );
        let messages = crate::rules::test_helpers::messages_for_change(
            RuleId::Pgm010,
            &history,
            "ALTER TABLE wide DROP COLUMN c35;",
        );
        insta::assert_yaml_snapshot!(messages);
    }
}
