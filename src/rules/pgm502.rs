#![doc = include_str!("docs/pgm502.md")]

use crate::catalog::Catalog;
use crate::names::RelationName;
use crate::parser::ir::{AlterTableAction, CreateTable, IrNode, Located, TablePersistence};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "Table without primary key";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm502.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Major;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let mut findings = Vec::new();

    for (index, stmt) in statements.iter().enumerate() {
        let IrNode::CreateTable(ref ct) = stmt.node else {
            continue;
        };
        if ct.persistence == TablePersistence::Temporary {
            continue;
        }

        let table_state = ctx.catalog_after.get_table(ct.name.relation());
        if table_state.is_some_and(|table| table.parent_table.is_some())
            || was_created_with_a_key_from_its_parent(ct, ctx.catalog_after)
            || ends_attached_to_a_parent_missing_from_the_catalog(
                ct.name.relation(),
                &statements[index + 1..],
                ctx.catalog_after,
            )
        {
            continue;
        }
        // PGM503 reports a table whose key is a UNIQUE NOT NULL instead.
        if table_state.is_some_and(|table| table.has_primary_key || table.has_unique_not_null()) {
            continue;
        }

        let table = ct.name.display_name();
        let message = if ct.partition_by.is_some() {
            format!(
                "Partitioned table '{table}' has no primary key. \
                 Its partitions are not reported separately."
            )
        } else {
            format!("Table '{table}' has no primary key.")
        };
        findings.push(rule.make_finding(message, ctx.file, &stmt.span));
    }

    findings
}

/// A table created with `PARTITION OF` gets a copy of its parent's primary
/// key and keeps it when detached. The catalog does not record that copy, so
/// a table that is no longer a partition is judged by its parent: one with a
/// key, or one the history never creates, whose key state is unknown.
fn was_created_with_a_key_from_its_parent(ct: &CreateTable, catalog_after: &Catalog) -> bool {
    ct.partition_of.as_ref().is_some_and(|parent| {
        catalog_after
            .get_table(parent.relation())
            .is_none_or(|parent| parent.has_primary_key)
    })
}

/// Replay records no `ATTACH PARTITION` to a parent the catalog does not
/// have, so the table's `parent_table` stays unset and the statements have
/// to tell: the last attach or detach that names the table decides.
fn ends_attached_to_a_parent_missing_from_the_catalog(
    table: &RelationName,
    later_statements: &[Located<IrNode>],
    catalog_after: &Catalog,
) -> bool {
    later_statements
        .iter()
        .filter_map(|stmt| match &stmt.node {
            IrNode::AlterTable(alter_table) => Some(alter_table),
            _ => None,
        })
        .flat_map(|alter_table| {
            alter_table
                .actions
                .iter()
                .map(move |action| (alter_table.name.relation(), action))
        })
        .filter_map(|(parent, action)| match action {
            AlterTableAction::AttachPartition { child } if child.relation() == table => {
                Some(!catalog_after.has_table(parent))
            }
            AlterTableAction::DetachPartition { child, .. } if child.relation() == table => {
                Some(false)
            }
            _ => None,
        })
        .next_back()
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::builder::CatalogBuilder;
    use crate::parser::ir::*;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::*;
    use rstest::rstest;

    #[rstest]
    #[case::index_of_another_table("customers_id_idx", &["Table 'orders' has no primary key."])]
    #[case::index_missing_from_the_catalog("made_outside_migrations_idx", &[])]
    fn add_primary_key_using_index_after_create_table_counts_unless_postgres_rejects_it(
        #[case] index: &str,
        #[case] expected: &[&str],
    ) {
        let before = CatalogBuilder::new()
            .table("customers", |t| {
                t.column("id", "bigint", false)
                    .index("customers_id_idx", &["id"], true);
            })
            .build();
        let stmts = normalized(parse_sql(&format!(
            "CREATE TABLE orders (id bigint NOT NULL);
             ALTER TABLE orders ADD PRIMARY KEY USING INDEX {index};"
        )));
        let after = replayed(&before, &stmts);
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", created: ["orders"]);

        let messages: Vec<String> = RuleId::Pgm502
            .check(&stmts, &ctx)
            .into_iter()
            .map(|finding| finding.message)
            .collect();
        assert_eq!(messages, expected);
    }

    #[rstest]
    #[case::name_another_table_has("customers_pkey", &["Table 'orders' has no primary key."])]
    #[case::free_name("orders_id_idx", &[])]
    fn unique_index_after_create_table_counts_unless_postgres_rejects_it(
        #[case] index: &str,
        #[case] expected: &[&str],
    ) {
        let before = CatalogBuilder::new()
            .table("customers", |t| {
                t.column("id", "bigint", false)
                    .named_pk("customers_pkey", &["id"])
                    .index("customers_pkey", &["id"], true);
            })
            .build();
        let stmts = normalized(parse_sql(&format!(
            "CREATE TABLE orders (id bigint NOT NULL);
             CREATE UNIQUE INDEX {index} ON orders (id);"
        )));
        let after = replayed(&before, &stmts);
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", created: ["orders"]);

        let messages: Vec<String> = RuleId::Pgm502
            .check(&stmts, &ctx)
            .into_iter()
            .map(|finding| finding.message)
            .collect();
        assert_eq!(messages, expected);
    }

    #[test]
    fn test_no_pk_fires() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("events", |t| {
                t.column("event_type", "text", true)
                    .column("payload", "jsonb", true);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("events")).with_columns(vec![
                ColumnDef::test("event_type", "text"),
                ColumnDef::test("payload", "jsonb"),
            ]),
        ))];

        let findings = RuleId::Pgm502.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_with_pk_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("events", |t| {
                t.column("id", "bigint", false)
                    .pk(&["id"])
                    .column("event_type", "text", true);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("events"))
                .with_columns(vec![
                    ColumnDef::test("id", "bigint")
                        .with_nullable(false)
                        .with_inline_pk(),
                    ColumnDef::test("event_type", "text"),
                ])
                .with_constraints(vec![TableConstraint::PrimaryKey {
                    name: None,
                    columns: vec!["id".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }]),
        ))];

        let findings = RuleId::Pgm502.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_pk_added_later_in_file_no_finding() {
        let before = Catalog::new();
        // catalog_after has PK because replay already processed the ALTER TABLE
        let after = CatalogBuilder::new()
            .table("events", |t| {
                t.column("id", "integer", false)
                    .column("name", "text", true)
                    .pk(&["id"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("events")).with_columns(vec![
                ColumnDef::test("id", "integer").with_nullable(false),
                ColumnDef::test("name", "text"),
            ]),
        ))];

        let findings = RuleId::Pgm502.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_temp_table_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("tmp_data"))
                .with_columns(vec![ColumnDef::test("val", "text")])
                .with_persistence(TablePersistence::Temporary),
        ))];

        let findings = RuleId::Pgm502.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_unique_index_not_null_suppresses_pgm502() {
        let before = Catalog::new();
        // Table has unique index on NOT NULL column but no PK — PGM503 fires, PGM502 should not.
        let after = CatalogBuilder::new()
            .table("events", |t| {
                t.column("email", "text", false)
                    .index("idx_email_unique", &["email"], true);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("events"))
                .with_columns(vec![ColumnDef::test("email", "text").with_nullable(false)]),
        ))];

        let findings = RuleId::Pgm502.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_unique_not_null_suppresses_pgm004() {
        let before = Catalog::new();
        // Table has UNIQUE NOT NULL but no PK — PGM503 fires, PGM502 should not.
        let after = CatalogBuilder::new()
            .table("events", |t| {
                t.column("email", "text", false)
                    .unique("uk_email", &["email"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("events"))
                .with_columns(vec![ColumnDef::test("email", "text").with_nullable(false)])
                .with_constraints(vec![TableConstraint::Unique {
                    name: Some("uk_email".to_string()),
                    columns: vec!["email".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }]),
        ))];

        let findings = RuleId::Pgm502.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_non_btree_unique_index_not_null_does_not_suppress_pgm502() {
        // A non-btree (hash) unique index on NOT NULL column should NOT suppress PGM502.
        // has_unique_not_null() filters non-btree, so PGM502 should fire.
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("events", |t| {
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
            CreateTable::test(QualifiedName::unqualified("events"))
                .with_columns(vec![ColumnDef::test("email", "text").with_nullable(false)]),
        ))];

        let findings = RuleId::Pgm502.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "Non-btree unique index should NOT suppress PGM502"
        );
    }

    fn messages_for(before: &Catalog, sql: &str) -> Vec<String> {
        let stmts = normalized(parse_sql(sql));
        let after = replayed(before, &stmts);
        lint_ctx!(ctx, before, &after, "migrations/002.sql");
        RuleId::Pgm502
            .check(&stmts, &ctx)
            .into_iter()
            .map(|finding| finding.message)
            .collect()
    }

    const KEYLESS_PARENT_MESSAGE: &str = "Partitioned table 'events' has no primary key. Its partitions are not reported separately.";

    #[test]
    fn keyless_partitioned_parent_is_reported_once_and_its_partitions_are_not() {
        let messages = messages_for(
            &Catalog::new(),
            "CREATE TABLE events (at timestamptz NOT NULL, payload jsonb) PARTITION BY RANGE (at);
             CREATE TABLE events_2026 PARTITION OF events
                 FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
             CREATE TABLE events_2027 PARTITION OF events
                 FOR VALUES FROM ('2027-01-01') TO ('2028-01-01');",
        );
        assert_eq!(messages, [KEYLESS_PARENT_MESSAGE]);
    }

    fn keyless_partitioned_events() -> Catalog {
        catalog_from_sql(
            "CREATE TABLE events (at timestamptz NOT NULL, payload jsonb) PARTITION BY RANGE (at);",
        )
    }

    #[rstest]
    #[case::partition_of(
        "CREATE TABLE events_2026 PARTITION OF events
             FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');"
    )]
    #[case::created_plain_then_attached(
        "CREATE TABLE events_2026 (at timestamptz NOT NULL, payload jsonb);
         ALTER TABLE events ATTACH PARTITION events_2026
             FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');"
    )]
    #[case::partition_that_is_itself_partitioned(
        "CREATE TABLE events_2026 PARTITION OF events
             FOR VALUES FROM ('2026-01-01') TO ('2027-01-01') PARTITION BY HASH (at);
         CREATE TABLE events_2026_0 PARTITION OF events_2026
             FOR VALUES WITH (MODULUS 2, REMAINDER 0);"
    )]
    fn partition_of_a_keyless_parent_from_an_earlier_migration_is_not_reported(#[case] sql: &str) {
        assert_eq!(
            messages_for(&keyless_partitioned_events(), sql),
            Vec::<String>::new()
        );
    }

    #[test]
    fn attaching_a_keyless_table_from_an_earlier_migration_reports_nothing() {
        let before = catalog_from_sql(
            "CREATE TABLE events (at timestamptz NOT NULL, payload jsonb) PARTITION BY RANGE (at);
             CREATE TABLE events_2026 (at timestamptz NOT NULL, payload jsonb);",
        );
        let messages = messages_for(
            &before,
            "ALTER TABLE events ATTACH PARTITION events_2026
                 FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');",
        );
        assert_eq!(messages, Vec::<String>::new());
    }

    #[rstest]
    #[case::created_as_partition(
        "CREATE TABLE events_2026 PARTITION OF events
             FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
         ALTER TABLE events DETACH PARTITION events_2026;"
    )]
    #[case::attached(
        "CREATE TABLE events_2026 (at timestamptz NOT NULL, payload jsonb);
         ALTER TABLE events ATTACH PARTITION events_2026
             FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
         ALTER TABLE events DETACH PARTITION events_2026;"
    )]
    #[case::created_as_partition_and_detached_with_finalize(
        "CREATE TABLE events_2026 PARTITION OF events
             FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
         ALTER TABLE events DETACH PARTITION events_2026 FINALIZE;"
    )]
    #[case::created_as_partition_and_detached_concurrently(
        "CREATE TABLE events_2026 PARTITION OF events
             FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
         ALTER TABLE events DETACH PARTITION events_2026 CONCURRENTLY;"
    )]
    fn partition_of_a_keyless_parent_detached_in_the_same_file_is_reported(#[case] sql: &str) {
        assert_eq!(
            messages_for(&keyless_partitioned_events(), sql),
            ["Table 'events_2026' has no primary key."]
        );
    }

    fn keyed_partitioned_events() -> Catalog {
        catalog_from_sql(
            "CREATE TABLE events (id bigint NOT NULL, at timestamptz NOT NULL, PRIMARY KEY (id, at))
                 PARTITION BY RANGE (at);",
        )
    }

    #[rstest]
    #[case::partition_of(
        "CREATE TABLE events_2026 PARTITION OF events
             FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');"
    )]
    #[case::created_plain_then_attached(
        "CREATE TABLE events_2026 (id bigint NOT NULL, at timestamptz NOT NULL);
         ALTER TABLE events ATTACH PARTITION events_2026
             FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');"
    )]
    #[case::partition_of_then_detached_keeps_its_copy_of_the_key(
        "CREATE TABLE events_2026 PARTITION OF events
             FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
         ALTER TABLE events DETACH PARTITION events_2026;"
    )]
    #[case::partition_of_then_detached_with_finalize_keeps_its_copy_of_the_key(
        "CREATE TABLE events_2026 PARTITION OF events
             FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
         ALTER TABLE events DETACH PARTITION events_2026 FINALIZE;"
    )]
    fn partition_of_a_parent_with_a_primary_key_is_not_reported(#[case] sql: &str) {
        assert_eq!(
            messages_for(&keyed_partitioned_events(), sql),
            Vec::<String>::new()
        );
    }

    #[rstest]
    #[case::partition_of(
        "CREATE TABLE events_2026 PARTITION OF events
             FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');"
    )]
    #[case::partition_of_then_detached(
        "CREATE TABLE events_2026 PARTITION OF events
             FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
         ALTER TABLE events DETACH PARTITION events_2026;"
    )]
    #[case::schema_qualified("CREATE TABLE audit.events_2026 PARTITION OF audit.events DEFAULT;")]
    #[case::created_plain_then_attached(
        "CREATE TABLE events_2027 (at timestamptz NOT NULL);
         ALTER TABLE events ATTACH PARTITION events_2027
             FOR VALUES FROM ('2027-01-01') TO ('2028-01-01');"
    )]
    #[case::created_plain_then_attached_detached_and_attached_again(
        "CREATE TABLE events_2027 (at timestamptz NOT NULL);
         ALTER TABLE events ATTACH PARTITION events_2027 DEFAULT;
         ALTER TABLE events DETACH PARTITION events_2027;
         ALTER TABLE events ATTACH PARTITION events_2027
             FOR VALUES FROM ('2027-01-01') TO ('2028-01-01');"
    )]
    fn partition_of_a_parent_the_history_never_creates_is_not_reported(#[case] sql: &str) {
        assert_eq!(messages_for(&Catalog::new(), sql), Vec::<String>::new());
    }

    #[rstest]
    #[case::detached_again(
        "CREATE TABLE events_2027 (at timestamptz NOT NULL);
         ALTER TABLE events ATTACH PARTITION events_2027
             FOR VALUES FROM ('2027-01-01') TO ('2028-01-01');
         ALTER TABLE events DETACH PARTITION events_2027;"
    )]
    #[case::detached_again_with_finalize(
        "CREATE TABLE events_2027 (at timestamptz NOT NULL);
         ALTER TABLE events ATTACH PARTITION events_2027
             FOR VALUES FROM ('2027-01-01') TO ('2028-01-01');
         ALTER TABLE events DETACH PARTITION events_2027 FINALIZE;"
    )]
    #[case::another_table_is_attached(
        "CREATE TABLE events_2027 (at timestamptz NOT NULL);
         ALTER TABLE events ATTACH PARTITION events_2028
             FOR VALUES FROM ('2028-01-01') TO ('2029-01-01');"
    )]
    #[case::attach_precedes_the_create(
        "ALTER TABLE events ATTACH PARTITION events_2027
             FOR VALUES FROM ('2027-01-01') TO ('2028-01-01');
         CREATE TABLE events_2027 (at timestamptz NOT NULL);"
    )]
    fn plain_table_not_left_attached_to_a_parent_the_history_never_creates_is_reported(
        #[case] sql: &str,
    ) {
        assert_eq!(
            messages_for(&Catalog::new(), sql),
            ["Table 'events_2027' has no primary key."]
        );
    }

    #[test]
    fn partition_of_a_schema_qualified_parent_with_a_primary_key_is_not_reported() {
        let before = catalog_from_sql(
            "CREATE TABLE audit.events (id bigint, at timestamptz, PRIMARY KEY (id, at))
                 PARTITION BY RANGE (at);",
        );
        let messages = messages_for(
            &before,
            "CREATE TABLE audit.events_2026 PARTITION OF audit.events
                 FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');",
        );
        assert_eq!(messages, Vec::<String>::new());
    }

    #[rstest]
    #[case::default_schema_is_not_shown("events", "events")]
    #[case::default_schema_as_written("public.events", "public.events")]
    #[case::other_schema("audit.events", "audit.events")]
    fn partitioned_table_message_names_the_table_as_the_statement_wrote_it(
        #[case] written: &str,
        #[case] shown: &str,
    ) {
        let messages = messages_for(
            &Catalog::new(),
            &format!("CREATE TABLE {written} (at timestamptz NOT NULL) PARTITION BY RANGE (at);"),
        );
        assert_eq!(
            messages,
            [format!(
                "Partitioned table '{shown}' has no primary key. \
                 Its partitions are not reported separately."
            )]
        );
    }

    #[test]
    fn keyless_partitioned_table_dropped_in_the_same_file_gets_the_partitioned_message() {
        let messages = messages_for(
            &Catalog::new(),
            "CREATE TABLE events (at timestamptz NOT NULL, payload jsonb) PARTITION BY RANGE (at);
             DROP TABLE events;",
        );
        assert_eq!(messages, [KEYLESS_PARENT_MESSAGE]);
    }

    #[test]
    fn detached_partition_that_is_itself_partitioned_is_reported_as_a_partitioned_table() {
        let messages = messages_for(
            &keyless_partitioned_events(),
            "CREATE TABLE events_2026 PARTITION OF events
                 FOR VALUES FROM ('2026-01-01') TO ('2027-01-01') PARTITION BY HASH (at);
             CREATE TABLE events_2026_0 PARTITION OF events_2026
                 FOR VALUES WITH (MODULUS 2, REMAINDER 0);
             ALTER TABLE events DETACH PARTITION events_2026;",
        );
        assert_eq!(
            messages,
            ["Partitioned table 'events_2026' has no primary key. \
              Its partitions are not reported separately."]
        );
    }

    #[test]
    fn partition_of_a_parent_with_unique_not_null_and_no_primary_key_is_not_reported() {
        let messages = messages_for(
            &Catalog::new(),
            "CREATE TABLE events (at timestamptz NOT NULL, UNIQUE (at)) PARTITION BY RANGE (at);
             CREATE TABLE events_2026 PARTITION OF events
                 FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');",
        );
        assert_eq!(messages, Vec::<String>::new());
    }

    #[test]
    fn test_pk_removed_by_drop_constraint_fires() {
        // CREATE TABLE defines a PK in IR, but a subsequent DROP CONSTRAINT
        // in the same file removed it. catalog_after reflects no PK.
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("status", "text", true);
                // No PK — it was dropped by ALTER TABLE DROP CONSTRAINT
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("orders"))
                .with_columns(vec![
                    ColumnDef::test("id", "bigint")
                        .with_nullable(false)
                        .with_inline_pk(),
                    ColumnDef::test("status", "text"),
                ])
                .with_constraints(vec![TableConstraint::PrimaryKey {
                    name: None,
                    columns: vec!["id".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }]),
        ))];

        let findings = RuleId::Pgm502.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "PGM502 should fire when PK was removed by DROP CONSTRAINT"
        );
    }

    #[test]
    fn test_partial_unique_index_does_not_suppress_pgm502() {
        let before = Catalog::new();
        // Table has a partial unique index on NOT NULL column — should NOT suppress PGM502
        // because partial indexes don't count as PK substitutes.
        let after = CatalogBuilder::new()
            .table("events", |t| {
                t.column("email", "text", false).partial_index(
                    "idx_email_unique",
                    &["email"],
                    true,
                    "deleted_at IS NULL",
                );
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("events"))
                .with_columns(vec![ColumnDef::test("email", "text").with_nullable(false)]),
        ))];

        let findings = RuleId::Pgm502.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "Partial unique index should NOT suppress PGM502"
        );
    }
}
