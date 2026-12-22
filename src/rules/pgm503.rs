#![doc = include_str!("docs/pgm503.md")]

use crate::message::finding_message;
use crate::parser::ir::{IrNode, Located, TablePersistence};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "UNIQUE NOT NULL used instead of PRIMARY KEY";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm503.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Info;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let mut findings = Vec::new();

    for stmt in statements {
        if let IrNode::CreateTable(ref ct) = stmt.node {
            // Skip temporary tables.
            if ct.persistence == TablePersistence::Temporary {
                continue;
            }

            let table_key = ct.name.relation();

            // Partition children inherit PK from their parent.
            if ctx.partition_child_inherits_pk(ct.partition_of.as_ref(), table_key) {
                continue;
            }
            let table_state = ctx.catalog_after.get_table(table_key);

            let has_pk = table_state.map(|t| t.has_primary_key).unwrap_or(false);

            if !has_pk && !ctx.has_primary_key_at_end_of_file(table_key) {
                let has_unique_not_null = table_state
                    .map(|t| t.has_unique_not_null())
                    .unwrap_or(false);

                if has_unique_not_null {
                    findings.push(rule.make_finding(
                        finding_message!(
                            "Table '{table}' uses UNIQUE NOT NULL instead of PRIMARY KEY. \
                                 Functionally equivalent but PRIMARY KEY is conventional \
                                 and more explicit.",
                            table = ct.name.display_name()
                        ),
                        ctx.file,
                        &stmt.span,
                    ));
                }
            }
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
    use crate::parser::pg_query::parse_sql;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::*;
    use rstest::rstest;

    const USERS_WITH_UNIQUE_EMAIL: &str =
        "CREATE TABLE users (id bigint NOT NULL, email text NOT NULL UNIQUE);";

    fn users_uses_unique_not_null() -> Vec<String> {
        vec![
            "Table 'users' uses UNIQUE NOT NULL instead of PRIMARY KEY. Functionally equivalent \
             but PRIMARY KEY is conventional and more explicit."
                .to_string(),
        ]
    }

    #[rstest]
    #[case::the_next_changeset(&[USERS_WITH_UNIQUE_EMAIL, "ALTER TABLE users ADD PRIMARY KEY (id);"])]
    #[case::after_the_table_was_renamed(&[
        USERS_WITH_UNIQUE_EMAIL,
        "ALTER TABLE users RENAME TO members;",
        "ALTER TABLE members ADD CONSTRAINT pk_members PRIMARY KEY (id);",
    ])]
    fn unique_not_null_table_given_a_primary_key_by_a_later_changeset_of_the_same_file_is_not_reported(
        #[case] changesets: &[&str],
    ) {
        let messages = messages_per_changeset(RuleId::Pgm503, changesets);

        assert_eq!(messages, vec![Vec::<String>::new(); changesets.len()]);
    }

    #[rstest]
    #[case::only_an_index(&[USERS_WITH_UNIQUE_EMAIL, "CREATE INDEX users_id_idx ON users (id);"])]
    #[case::key_dropped_again(&[
        USERS_WITH_UNIQUE_EMAIL,
        "ALTER TABLE users ADD CONSTRAINT pk_users PRIMARY KEY (id);",
        "ALTER TABLE users DROP CONSTRAINT pk_users;",
    ])]
    #[case::table_dropped_after_it_got_the_key(&[
        USERS_WITH_UNIQUE_EMAIL,
        "ALTER TABLE users ADD PRIMARY KEY (id);",
        "DROP TABLE users;",
    ])]
    #[case::another_table_of_its_name_has_the_key(&[
        USERS_WITH_UNIQUE_EMAIL,
        "DROP TABLE users;",
        "CREATE TABLE users (id bigint PRIMARY KEY);",
    ])]
    #[case::key_added_in_a_transaction_that_is_rolled_back(&[
        USERS_WITH_UNIQUE_EMAIL,
        "BEGIN; ALTER TABLE users ADD PRIMARY KEY (id); ROLLBACK;",
    ])]
    #[case::key_dropped_by_a_do_block_that_names_the_table(&[
        USERS_WITH_UNIQUE_EMAIL,
        "ALTER TABLE users ADD CONSTRAINT pk_users PRIMARY KEY (id);",
        "DO $$ BEGIN EXECUTE 'alter table users drop constraint pk_users'; END $$;",
    ])]
    fn unique_not_null_table_without_a_primary_key_at_the_end_of_its_file_is_reported(
        #[case] changesets: &[&str],
    ) {
        let messages = messages_per_changeset(RuleId::Pgm503, changesets);

        assert_eq!(messages.first(), Some(&users_uses_unique_not_null()));
    }

    #[test]
    fn unique_not_null_table_is_reported_when_only_a_later_file_gives_it_a_primary_key() {
        let messages = messages_per_unit(
            RuleId::Pgm503,
            &[
                ("001-create-users.xml", USERS_WITH_UNIQUE_EMAIL),
                (
                    "002-key-users.xml",
                    "ALTER TABLE users ADD PRIMARY KEY (id);",
                ),
            ],
        );

        assert_eq!(messages, [users_uses_unique_not_null(), vec![]]);
    }

    #[rstest]
    #[case::table_level_not_null(
        "CREATE TABLE users (email text, UNIQUE (email), NOT NULL email);",
        &["Table 'users' uses UNIQUE NOT NULL instead of PRIMARY KEY. Functionally equivalent \
           but PRIMARY KEY is conventional and more explicit."]
    )]
    #[case::nullable("CREATE TABLE users (email text, UNIQUE (email));", &[])]
    fn table_level_not_null_counts_as_not_null(#[case] sql: &str, #[case] expected: &[&str]) {
        let before = Catalog::new();
        let stmts = normalized(parse_sql(sql));
        let after = replayed(&before, &stmts);
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["users"]);

        let messages: Vec<String> = RuleId::Pgm503
            .check(&stmts, &ctx)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect();
        assert_eq!(messages, expected);
    }

    #[rstest]
    #[case::bigserial_unique("CREATE TABLE users (id bigserial UNIQUE, name text);")]
    #[case::identity_always_unique(
        "CREATE TABLE users (id bigint GENERATED ALWAYS AS IDENTITY UNIQUE, name text);"
    )]
    #[case::identity_by_default_with_table_level_unique(
        "CREATE TABLE users (id int GENERATED BY DEFAULT AS IDENTITY, name text, UNIQUE (id));"
    )]
    #[case::serial_with_unique_index(
        "CREATE TABLE users (id serial, name text);
         CREATE UNIQUE INDEX users_id_idx ON users (id);"
    )]
    #[case::identity_with_not_null_column_in_composite_unique(
        "CREATE TABLE users (
             id bigint GENERATED ALWAYS AS IDENTITY,
             tenant int NOT NULL,
             UNIQUE (tenant, id)
         );"
    )]
    fn unique_on_a_serial_or_identity_column_is_unique_not_null(#[case] sql: &str) {
        let before = Catalog::new();
        let stmts = normalized(parse_sql(sql));
        let after = replayed(&before, &stmts);
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["users"]);

        let messages: Vec<String> = RuleId::Pgm503
            .check(&stmts, &ctx)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect();
        assert_eq!(
            messages,
            [
                "Table 'users' uses UNIQUE NOT NULL instead of PRIMARY KEY. Functionally \
                 equivalent but PRIMARY KEY is conventional and more explicit."
            ]
        );
        assert!(RuleId::Pgm502.check(&stmts, &ctx).is_empty());
    }

    #[rstest]
    #[case::table_level_key(
        "CREATE TABLE users (tenant int, id int, PRIMARY KEY (tenant, id), UNIQUE (id, tenant));
         ALTER TABLE users DROP CONSTRAINT users_pkey;"
    )]
    #[case::added_key(
        "CREATE TABLE users (tenant int, id int, UNIQUE (id, tenant));
         ALTER TABLE users ADD PRIMARY KEY (tenant, id);
         ALTER TABLE users DROP CONSTRAINT users_pkey;"
    )]
    #[case::key_added_using_index(
        "CREATE TABLE users (tenant int, id int, UNIQUE (id, tenant));
         CREATE UNIQUE INDEX users_tenant_id_idx ON users (tenant, id);
         ALTER TABLE users ADD CONSTRAINT users_pkey PRIMARY KEY USING INDEX users_tenant_id_idx;
         ALTER TABLE users DROP CONSTRAINT users_pkey;"
    )]
    fn unique_on_the_columns_of_a_dropped_primary_key_is_unique_not_null(#[case] sql: &str) {
        let before = Catalog::new();
        let stmts = normalized(parse_sql(sql));
        let after = replayed(&before, &stmts);
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["users"]);

        let messages: Vec<String> = RuleId::Pgm503
            .check(&stmts, &ctx)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect();
        assert_eq!(
            messages,
            [
                "Table 'users' uses UNIQUE NOT NULL instead of PRIMARY KEY. Functionally \
                 equivalent but PRIMARY KEY is conventional and more explicit."
            ]
        );
        assert!(RuleId::Pgm502.check(&stmts, &ctx).is_empty());
    }

    #[rstest]
    #[case::not_null_dropped_from_the_serial_column(
        "CREATE TABLE users (id bigserial UNIQUE, name text);
         ALTER TABLE users ALTER COLUMN id DROP NOT NULL;"
    )]
    #[case::composite_unique_with_a_nullable_column(
        "CREATE TABLE users (id bigserial, tenant int, UNIQUE (tenant, id));"
    )]
    fn unique_with_a_nullable_column_is_left_to_pgm502(#[case] sql: &str) {
        let before = Catalog::new();
        let stmts = normalized(parse_sql(sql));
        let after = replayed(&before, &stmts);
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["users"]);

        assert!(RuleId::Pgm503.check(&stmts, &ctx).is_empty());
        let messages: Vec<String> = RuleId::Pgm502
            .check(&stmts, &ctx)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect();
        assert_eq!(messages, ["Table 'users' has no primary key."]);
    }

    #[test]
    fn test_unique_not_null_no_pk_fires() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("users", |t| {
                t.column("email", "text", false)
                    .column("name", "text", true)
                    .unique("uk_email", &["email"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("users"))
                .with_columns(vec![
                    ColumnDef::test("email", "text").with_nullable(false),
                    ColumnDef::test("name", "text"),
                ])
                .with_constraints(vec![TableConstraint::Unique {
                    name: Some("uk_email".to_string()),
                    columns: vec!["email".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }]),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_unique_index_not_null_no_pk_fires() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("users", |t| {
                t.column("email", "text", false)
                    .column("name", "text", true)
                    .index("idx_email_unique", &["email"], true);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("users")).with_columns(vec![
                ColumnDef::test("email", "text").with_nullable(false),
                ColumnDef::test("name", "text"),
            ]),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_with_pk_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("users", |t| {
                t.column("id", "integer", false)
                    .column("email", "text", false)
                    .pk(&["id"])
                    .unique("uk_email", &["email"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("users"))
                .with_columns(vec![
                    ColumnDef::test("id", "integer")
                        .with_nullable(false)
                        .with_inline_pk(),
                    ColumnDef::test("email", "text").with_nullable(false),
                ])
                .with_constraints(vec![
                    TableConstraint::PrimaryKey {
                        name: None,
                        columns: vec!["id".to_string()],
                        include_columns: vec![],
                        using_index: None,
                    },
                    TableConstraint::Unique {
                        name: Some("uk_email".to_string()),
                        columns: vec!["email".to_string()],
                        include_columns: vec![],
                        using_index: None,
                    },
                ]),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_partition_child_parent_has_pk_suppressed() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("parent", |t| {
                t.column("email", "text", false)
                    .pk(&["email"])
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["email"]);
            })
            .table("child", |t| {
                t.column("email", "text", false)
                    .unique("uk_email", &["email"])
                    .partition_of("parent");
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("child"))
                .with_columns(vec![ColumnDef::test("email", "text").with_nullable(false)])
                .with_constraints(vec![TableConstraint::Unique {
                    name: Some("uk_email".to_string()),
                    columns: vec!["email".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }])
                .with_partition_of(QualifiedName::unqualified("parent")),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_partition_child_parent_no_pk_fires() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("parent", |t| {
                t.column("email", "text", false)
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["email"]);
            })
            .table("child", |t| {
                t.column("email", "text", false)
                    .unique("uk_email", &["email"])
                    .partition_of("parent");
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("child"))
                .with_columns(vec![ColumnDef::test("email", "text").with_nullable(false)])
                .with_constraints(vec![TableConstraint::Unique {
                    name: Some("uk_email".to_string()),
                    columns: vec!["email".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }])
                .with_partition_of(QualifiedName::unqualified("parent")),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "Should fire when parent lacks PK");
    }

    #[test]
    fn test_partition_child_parent_not_in_catalog_suppressed() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("child", |t| {
                t.column("email", "text", false)
                    .unique("uk_email", &["email"])
                    .partition_of("unknown_parent");
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("child"))
                .with_columns(vec![ColumnDef::test("email", "text").with_nullable(false)])
                .with_constraints(vec![TableConstraint::Unique {
                    name: Some("uk_email".to_string()),
                    columns: vec!["email".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }])
                .with_partition_of(QualifiedName::unqualified("unknown_parent")),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_attach_partition_parent_has_pk_suppressed() {
        // Table created without PARTITION OF, but ATTACHed as partition.
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("parent", |t| {
                t.column("email", "text", false)
                    .pk(&["email"])
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["email"]);
            })
            .table("child", |t| {
                t.column("email", "text", false)
                    .unique("uk_email", &["email"])
                    .partition_of("parent");
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        // IR has no partition_of — the table was ATTACHed, not created with PARTITION OF.
        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("child"))
                .with_columns(vec![ColumnDef::test("email", "text").with_nullable(false)])
                .with_constraints(vec![TableConstraint::Unique {
                    name: Some("uk_email".to_string()),
                    columns: vec!["email".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }]),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "ATTACH PARTITION child with parent PK should be suppressed"
        );
    }

    #[test]
    fn test_partitioned_parent_unique_not_null_no_pk_fires() {
        // Partitioned parent with UNIQUE NOT NULL but no PK — PGM503 fires.
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("parent", |t| {
                t.column("email", "text", false)
                    .unique("uk_email", &["email"])
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["email"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("parent"))
                .with_columns(vec![ColumnDef::test("email", "text").with_nullable(false)])
                .with_constraints(vec![TableConstraint::Unique {
                    name: Some("uk_email".to_string()),
                    columns: vec!["email".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }])
                .with_partition_by(
                    crate::parser::ir::PartitionStrategy::Range,
                    vec!["email".to_string()],
                ),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "Partitioned parent with UNIQUE NOT NULL but no PK should fire PGM503"
        );
    }

    #[test]
    fn test_drop_not_null_disqualifies_unique_not_null() {
        // CREATE TABLE has UNIQUE NOT NULL in IR, but a subsequent DROP NOT NULL
        // made the column nullable. catalog_after reflects nullable column,
        // so has_unique_not_null() returns false and PGM503 should NOT fire.
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("settings", |t| {
                t.column("key", "text", true) // nullable after DROP NOT NULL
                    .column("value", "text", true)
                    .unique("uq_key", &["key"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("settings"))
                .with_columns(vec![
                    ColumnDef::test("key", "text").with_nullable(false),
                    ColumnDef::test("value", "text"),
                ])
                .with_constraints(vec![TableConstraint::Unique {
                    name: Some("uq_key".to_string()),
                    columns: vec!["key".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }]),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "PGM503 should NOT fire after DROP NOT NULL made the UNIQUE column nullable"
        );
    }

    #[test]
    fn test_partial_unique_not_null_does_not_trigger_pgm503() {
        let before = Catalog::new();
        // Table has partial unique index on NOT NULL column — should NOT trigger PGM503
        // because partial indexes don't count as PK substitutes.
        let after = CatalogBuilder::new()
            .table("users", |t| {
                t.column("email", "text", false)
                    .column("name", "text", true)
                    .partial_index("idx_email_unique", &["email"], true, "deleted_at IS NULL");
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("users")).with_columns(vec![
                ColumnDef::test("email", "text").with_nullable(false),
                ColumnDef::test("name", "text"),
            ]),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "Partial unique index should NOT trigger PGM503"
        );
    }

    #[test]
    fn test_non_btree_unique_index_not_null_no_finding() {
        // A non-btree (hash) unique index on a NOT NULL column should NOT
        // trigger PGM503, because only btree unique indexes count as PK substitutes.
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("users", |t| {
                t.column("email", "text", false).index_with_method(
                    "idx_email_hash",
                    &["email"],
                    true,
                    "hash",
                );
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("users"))
                .with_columns(vec![ColumnDef::test("email", "text").with_nullable(false)]),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "Non-btree unique index should NOT trigger PGM503"
        );
    }
}
