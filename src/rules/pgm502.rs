#![doc = include_str!("docs/pgm502.md")]

use crate::catalog::Catalog;
use crate::input::MigrationUnit;
use crate::message::finding_message;
use crate::names::RelationName;
use crate::parser::ir::{AlterTableAction, CreateTable, IrNode, Located, TablePersistence};
use crate::rules::lint_context::same_table_after;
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
        if ctx.has_primary_key_at_end_of_file(ct.name.relation()) {
            continue;
        }
        // A primary key on a hypertable has to include the partitioning
        // column, so most hypertables have none on purpose.
        if table_state.is_some_and(|table| {
            table.is_hypertable || is_made_a_hypertable_by(ctx.units_in_rest_of_file(), &table.name)
        }) {
            continue;
        }

        let table = ct.name.display_name();
        let message = if ct.partition_by.is_some() {
            finding_message!(
                "Partitioned table '{table}' has no primary key. \
                 Its partitions are not reported separately.",
                table
            )
        } else {
            finding_message!("Table '{table}' has no primary key.", table)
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

// A Liquibase changelog creates the table in one changeset and calls
// `create_hypertable` in a later one (#960). The table is followed by name
// through the rest of its file: a table that takes the name after a drop or
// in place of it is another table.
fn is_made_a_hypertable_by(units_in_rest_of_file: &[MigrationUnit], table: &RelationName) -> bool {
    let mut table = table.clone();
    for stmt in units_in_rest_of_file
        .iter()
        .flat_map(|unit| &unit.statements)
    {
        if let IrNode::CreateHypertable { tables } = &stmt.node
            && tables.iter().any(|named| *named.relation() == table)
        {
            return true;
        }
        let Some(same_table) = same_table_after(&stmt.node, table) else {
            return false;
        };
        table = same_table;
    }
    false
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
    use crate::input::TransactionMode;
    use crate::parser::ir::*;
    use crate::parser::pg_query::parse_sql;
    use crate::pipeline::LintPipeline;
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
            .map(|finding| finding.message.as_str().to_string())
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
            .map(|finding| finding.message.as_str().to_string())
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
            .map(|finding| finding.message.as_str().to_string())
            .collect()
    }

    const KEYLESS_METRICS: &str = "CREATE TABLE metrics (at timestamptz NOT NULL, device_id bigint NOT NULL, reading numeric);";

    #[rstest]
    #[case::time_column_name("SELECT create_hypertable('metrics', 'at');")]
    #[case::dimension_and_options(
        "SELECT create_hypertable('metrics', by_range('at', INTERVAL '1 day'), \
         if_not_exists => TRUE, migrate_data => true);"
    )]
    #[case::function_in_a_schema("SELECT public.create_hypertable('metrics', 'at');")]
    #[case::named_and_cast(
        "SELECT create_hypertable(relation => 'public.metrics'::regclass, \
         dimension => by_range('at'));"
    )]
    #[case::in_from("SELECT * FROM create_hypertable('metrics', 'at');")]
    #[case::distributed("SELECT create_distributed_hypertable('metrics', 'at', 'device_id');")]
    fn keyless_table_made_a_hypertable_later_in_the_file_is_not_reported(#[case] call: &str) {
        let messages = messages_for(&Catalog::new(), &format!("{KEYLESS_METRICS}\n{call}"));

        assert_eq!(messages, Vec::<String>::new());
    }

    #[test]
    fn keyless_table_made_a_hypertable_by_a_call_the_file_rolls_back_is_not_reported() {
        let messages = messages_for(
            &Catalog::new(),
            &format!(
                "{KEYLESS_METRICS}\nBEGIN;\nSELECT create_hypertable('metrics', 'at');\nROLLBACK;"
            ),
        );

        assert_eq!(messages, Vec::<String>::new());
    }

    #[rstest]
    #[case::in_a_case("SELECT CASE WHEN true THEN create_hypertable('metrics', 'at') END;")]
    #[case::in_a_cast("SELECT create_hypertable('metrics', 'at')::text;")]
    #[case::group_by("SELECT create_hypertable('metrics', 'at') GROUP BY 1;")]
    #[case::limit("SELECT create_hypertable('metrics', 'at') LIMIT 0;")]
    #[case::union("SELECT create_hypertable('metrics', 'at') UNION SELECT NULL;")]
    #[case::another_table_in_from("SELECT * FROM create_hypertable('metrics', 'at'), devices;")]
    fn keyless_table_is_reported_when_the_call_is_not_the_whole_query(#[case] statement: &str) {
        let messages = messages_for(&Catalog::new(), &format!("{KEYLESS_METRICS}\n{statement}"));

        assert_eq!(messages, ["Table 'metrics' has no primary key."]);
    }

    #[test]
    fn keyless_table_created_with_the_hypertable_option_is_not_reported() {
        let messages = messages_for(
            &Catalog::new(),
            "CREATE TABLE metrics (at timestamptz NOT NULL, reading numeric)
                 WITH (tsdb.hypertable, tsdb.partition_column = 'at');",
        );

        assert_eq!(messages, Vec::<String>::new());
    }

    #[test]
    fn keyless_table_created_with_the_hypertable_option_switched_off_is_reported() {
        let messages = messages_for(
            &Catalog::new(),
            "CREATE TABLE metrics (at timestamptz NOT NULL, reading numeric)
                 WITH (tsdb.hypertable = false);",
        );

        assert_eq!(messages, ["Table 'metrics' has no primary key."]);
    }

    #[test]
    fn quoted_mixed_case_table_in_a_schema_made_a_hypertable_is_not_reported() {
        let messages = messages_for(
            &Catalog::new(),
            "CREATE TABLE audit.\"Metrics\" (at timestamptz NOT NULL, reading numeric);
             SELECT create_hypertable('audit.\"Metrics\"', 'at');",
        );

        assert_eq!(messages, Vec::<String>::new());
    }

    #[test]
    fn several_calls_in_one_select_cover_each_table_they_name() {
        let messages = messages_for(
            &Catalog::new(),
            "CREATE TABLE metrics (at timestamptz NOT NULL);
             CREATE TABLE events (at timestamptz NOT NULL);
             CREATE TABLE devices (name text);
             SELECT create_hypertable('metrics', 'at'), create_hypertable('events', 'at');",
        );

        assert_eq!(messages, ["Table 'devices' has no primary key."]);
    }

    #[rstest]
    #[case::another_table("SELECT create_hypertable('events', 'at');")]
    #[case::same_name_in_another_schema("SELECT create_hypertable('audit.metrics', 'at');")]
    #[case::quoted_name_in_another_case("SELECT create_hypertable('\"Metrics\"', 'at');")]
    #[case::table_from_a_variable("SELECT create_hypertable(table_name, 'at') FROM to_convert;")]
    #[case::call_filtered_away("SELECT create_hypertable('metrics', 'at') WHERE false;")]
    #[case::drop_chunks("SELECT drop_chunks('metrics', INTERVAL '3 months');")]
    #[case::add_dimension("SELECT add_dimension('metrics', by_hash('device_id', 4));")]
    #[case::add_retention_policy("SELECT add_retention_policy('metrics', INTERVAL '1 year');")]
    #[case::add_compression_policy(
        "SELECT add_compression_policy('metrics', compress_after => INTERVAL '14 days');"
    )]
    fn keyless_table_that_no_statement_makes_a_hypertable_is_reported(#[case] statement: &str) {
        let messages = messages_for(&Catalog::new(), &format!("{KEYLESS_METRICS}\n{statement}"));

        assert_eq!(messages, ["Table 'metrics' has no primary key."]);
    }

    #[test]
    fn create_hypertable_before_the_table_is_created_does_not_cover_it() {
        let messages = messages_for(
            &Catalog::new(),
            &format!("SELECT create_hypertable('metrics', 'at');\n{KEYLESS_METRICS}"),
        );

        assert_eq!(messages, ["Table 'metrics' has no primary key."]);
    }

    #[test]
    fn keyless_table_created_again_after_the_hypertable_was_dropped_is_reported() {
        let messages = messages_for_change(
            RuleId::Pgm502,
            &format!("{KEYLESS_METRICS}\nSELECT create_hypertable('metrics', 'at');"),
            &format!("DROP TABLE metrics;\n{KEYLESS_METRICS}"),
        );

        assert_eq!(messages, ["Table 'metrics' has no primary key."]);
    }

    #[test]
    fn create_table_if_not_exists_of_a_hypertable_from_an_earlier_migration_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm502,
            &format!("{KEYLESS_METRICS}\nSELECT create_hypertable('metrics', 'at');"),
            "CREATE TABLE IF NOT EXISTS metrics (at timestamptz NOT NULL);",
        );

        assert_eq!(messages, Vec::<String>::new());
    }

    #[test]
    fn keyless_table_is_reported_when_only_a_later_migration_makes_it_a_hypertable() {
        let changed = |sql| ChangedMigration {
            sql,
            transaction_mode: TransactionMode::OneQueryPerFile,
        };
        let findings = findings_per_changed_migration(
            &[RuleId::Pgm502],
            &[],
            &[
                changed(KEYLESS_METRICS),
                changed("SELECT create_hypertable('metrics', 'at');"),
            ],
        );

        let messages: Vec<Vec<String>> = findings
            .into_iter()
            .map(|of_one_file| {
                of_one_file
                    .into_iter()
                    .map(|f| f.message.as_str().to_string())
                    .collect()
            })
            .collect();
        assert_eq!(
            messages,
            [
                vec!["Table 'metrics' has no primary key.".to_string()],
                vec![]
            ]
        );
    }

    fn messages_per_changeset(changesets: &[&str]) -> Vec<Vec<String>> {
        crate::rules::test_helpers::messages_per_changeset(RuleId::Pgm502, changesets)
    }

    const NO_MESSAGES: Vec<String> = Vec::new();

    fn metrics_has_no_primary_key() -> Vec<String> {
        vec!["Table 'metrics' has no primary key.".to_string()]
    }

    #[rstest]
    #[case::the_next_changeset(&[KEYLESS_METRICS, "SELECT create_hypertable('metrics', 'at');"])]
    #[case::a_changeset_further_on(&[
        KEYLESS_METRICS,
        "CREATE INDEX metrics_device_id_idx ON metrics (device_id);",
        "SELECT create_hypertable('metrics', by_range('at'));",
    ])]
    #[case::after_the_table_was_renamed(&[
        KEYLESS_METRICS,
        "ALTER TABLE metrics RENAME TO readings;",
        "SELECT create_hypertable('readings', 'at');",
    ])]
    #[case::after_create_table_if_not_exists_of_the_same_table(&[
        KEYLESS_METRICS,
        "CREATE TABLE IF NOT EXISTS metrics (at timestamptz NOT NULL);",
        "SELECT create_hypertable('metrics', 'at');",
    ])]
    #[case::after_drop_schema_without_cascade_of_its_schema(&[
        KEYLESS_METRICS,
        "DROP SCHEMA public;",
        "SELECT create_hypertable('metrics', 'at');",
    ])]
    #[case::after_drop_schema_cascade_of_another_schema(&[
        KEYLESS_METRICS,
        "DROP SCHEMA audit CASCADE;",
        "SELECT create_hypertable('metrics', 'at');",
    ])]
    #[case::after_the_rename_of_another_keyless_table_in_its_schema(&[
        KEYLESS_METRICS,
        "CREATE TABLE events (id bigint NOT NULL UNIQUE);",
        "ALTER TABLE events RENAME TO occurrences;",
        "SELECT create_hypertable('metrics', 'at');",
    ])]
    #[case::after_drop_table_of_its_name_in_another_schema(&[
        KEYLESS_METRICS,
        "DROP TABLE audit.metrics;",
        "SELECT create_hypertable('metrics', 'at');",
    ])]
    fn keyless_table_made_a_hypertable_by_a_later_changeset_of_the_same_file_is_not_reported(
        #[case] changesets: &[&str],
    ) {
        let messages = messages_per_changeset(changesets);

        assert_eq!(messages, vec![NO_MESSAGES; changesets.len()]);
    }

    #[rstest]
    #[case::no_call(&[KEYLESS_METRICS, "SELECT add_retention_policy('metrics', INTERVAL '1 year');"])]
    #[case::call_names_another_table(&[
        KEYLESS_METRICS,
        "CREATE TABLE events (id bigint PRIMARY KEY);",
        "SELECT create_hypertable('events', 'id');",
    ])]
    #[case::call_uses_the_name_the_table_was_renamed_from(&[
        KEYLESS_METRICS,
        "ALTER TABLE metrics RENAME TO readings;",
        "SELECT create_hypertable('metrics', 'at');",
    ])]
    #[case::table_dropped_before_the_call(&[
        KEYLESS_METRICS,
        "DROP TABLE metrics;",
        "SELECT create_hypertable('metrics', 'at');",
    ])]
    #[case::schema_dropped_before_the_call(&[
        KEYLESS_METRICS,
        "DROP SCHEMA public CASCADE;",
        "SELECT create_hypertable('metrics', 'at');",
    ])]
    fn keyless_table_that_no_later_changeset_makes_a_hypertable_is_reported(
        #[case] changesets: &[&str],
    ) {
        let messages = messages_per_changeset(changesets);

        assert_eq!(messages.first(), Some(&metrics_has_no_primary_key()));
    }

    #[rstest]
    #[case::after_a_drop(&[
        KEYLESS_METRICS,
        "DROP TABLE metrics;",
        "CREATE TABLE metrics (at timestamptz NOT NULL, id bigint, PRIMARY KEY (id, at));",
        "SELECT create_hypertable('metrics', 'at');",
    ])]
    #[case::in_place_of_it(&[
        KEYLESS_METRICS,
        "CREATE TABLE metrics (at timestamptz NOT NULL, id bigint, PRIMARY KEY (id, at));",
        "SELECT create_hypertable('metrics', 'at');",
    ])]
    #[case::after_a_rename(&[
        KEYLESS_METRICS,
        "ALTER TABLE metrics RENAME TO metrics_old;",
        "CREATE TABLE metrics (at timestamptz NOT NULL, id bigint, PRIMARY KEY (id, at));",
        "SELECT create_hypertable('metrics', 'at');",
    ])]
    fn keyless_table_is_reported_when_another_table_of_its_name_is_made_a_hypertable_later_in_the_file(
        #[case] changesets: &[&str],
    ) {
        let messages = messages_per_changeset(changesets);

        assert_eq!(
            messages,
            [
                vec![metrics_has_no_primary_key()],
                vec![NO_MESSAGES; changesets.len() - 1]
            ]
            .concat()
        );
    }

    #[test]
    fn temporary_table_of_the_same_name_made_a_hypertable_later_in_the_file_does_not_cover_the_table()
     {
        let messages = messages_per_changeset(&[
            KEYLESS_METRICS,
            "CREATE TEMPORARY TABLE metrics (at timestamptz NOT NULL);
             SELECT create_hypertable('metrics', 'at');",
        ]);

        assert_eq!(messages, [metrics_has_no_primary_key(), NO_MESSAGES]);
    }

    #[test]
    fn hypertable_with_a_primary_key_is_not_reported() {
        let messages = messages_for(
            &Catalog::new(),
            "CREATE TABLE metrics (
                 at timestamptz NOT NULL,
                 device_id bigint NOT NULL,
                 PRIMARY KEY (device_id, at)
             );
             SELECT create_hypertable('metrics', 'at');",
        );

        assert_eq!(messages, Vec::<String>::new());
    }

    const KEYLESS_ORDERS: &str = "CREATE TABLE orders (id bigint NOT NULL, placed_at timestamptz);";

    fn orders_has_no_primary_key() -> Vec<String> {
        vec!["Table 'orders' has no primary key.".to_string()]
    }

    #[rstest]
    #[case::the_next_changeset(&[KEYLESS_ORDERS, "ALTER TABLE orders ADD PRIMARY KEY (id);"])]
    #[case::a_changeset_further_on(&[
        KEYLESS_ORDERS,
        "CREATE INDEX orders_placed_at_idx ON orders (placed_at);",
        "ALTER TABLE orders ADD CONSTRAINT pk_orders PRIMARY KEY (id);",
    ])]
    #[case::using_a_unique_index_the_changeset_creates(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders ALTER COLUMN placed_at SET NOT NULL;",
        "CREATE UNIQUE INDEX orders_id_idx ON orders (id, placed_at);
         ALTER TABLE orders ADD CONSTRAINT pk_orders PRIMARY KEY USING INDEX orders_id_idx;",
    ])]
    #[case::after_the_table_was_renamed(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders RENAME TO purchases;",
        "ALTER TABLE purchases ADD PRIMARY KEY (id);",
    ])]
    #[case::before_the_table_is_renamed(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders ADD PRIMARY KEY (id);
         ALTER TABLE orders RENAME TO purchases;",
    ])]
    #[case::after_create_table_if_not_exists_of_the_same_table(&[
        KEYLESS_ORDERS,
        "CREATE TABLE IF NOT EXISTS orders (id bigint NOT NULL);",
        "ALTER TABLE orders ADD PRIMARY KEY (id);",
    ])]
    #[case::dropped_and_added_again(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders ADD CONSTRAINT pk_orders PRIMARY KEY (id);",
        "ALTER TABLE orders DROP CONSTRAINT pk_orders;",
        "ALTER TABLE orders ADD CONSTRAINT pk_orders PRIMARY KEY (id, placed_at);",
    ])]
    #[case::do_block_that_names_no_table_follows(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders ADD PRIMARY KEY (id);",
        "DO $$ BEGIN IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'reporting') THEN
             CREATE ROLE reporting; END IF; END $$;",
    ])]
    #[case::do_block_that_names_a_table_whose_name_starts_with_its_name_follows(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders ADD PRIMARY KEY (id);",
        "DO $$ BEGIN EXECUTE 'ALTER TABLE orders_archive DROP CONSTRAINT pk_orders_archive'; END $$;",
    ])]
    #[case::do_block_that_names_a_table_whose_name_ends_with_its_name_follows(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders ADD PRIMARY KEY (id);",
        "DO $$ BEGIN EXECUTE 'DROP TABLE IF EXISTS old_orders'; END $$;",
    ])]
    #[case::do_block_that_names_the_name_it_was_renamed_from_follows(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders RENAME TO purchases;",
        "ALTER TABLE purchases ADD PRIMARY KEY (id);",
        "DO $$ BEGIN EXECUTE 'DROP TABLE IF EXISTS orders'; END $$;",
    ])]
    #[case::statement_on_another_table_that_fails_to_parse_follows(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders ADD PRIMARY KEY (id);",
        "ALTER TABLE customers DROP CONSTRAINT ${pk_name};",
    ])]
    #[case::alter_table_action_replay_does_not_model_follows(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders ADD PRIMARY KEY (id);",
        "ALTER TABLE orders OWNER TO app; ALTER TABLE orders ENABLE ROW LEVEL SECURITY;",
    ])]
    fn keyless_table_given_a_primary_key_by_a_later_changeset_of_the_same_file_is_not_reported(
        #[case] changesets: &[&str],
    ) {
        let messages = messages_per_changeset(changesets);

        assert_eq!(messages, vec![NO_MESSAGES; changesets.len()]);
    }

    #[rstest]
    #[case::only_an_index(&[KEYLESS_ORDERS, "CREATE INDEX orders_id_idx ON orders (id);"])]
    #[case::key_of_another_table(&[
        KEYLESS_ORDERS,
        "CREATE TABLE customers (id bigint NOT NULL);
         ALTER TABLE customers ADD PRIMARY KEY (id);",
    ])]
    #[case::key_of_its_name_in_another_schema(&[
        KEYLESS_ORDERS,
        "CREATE TABLE audit.orders (id bigint PRIMARY KEY);",
    ])]
    #[case::key_dropped_again(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders ADD CONSTRAINT pk_orders PRIMARY KEY (id);",
        "ALTER TABLE orders DROP CONSTRAINT pk_orders;",
    ])]
    #[case::key_column_dropped_again(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders ADD PRIMARY KEY (id);",
        "ALTER TABLE orders DROP COLUMN id;",
    ])]
    #[case::table_dropped_after_it_got_the_key(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders ADD PRIMARY KEY (id);",
        "DROP TABLE orders;",
    ])]
    #[case::schema_dropped_after_it_got_the_key(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders ADD PRIMARY KEY (id);",
        "DROP SCHEMA public CASCADE;",
    ])]
    #[case::key_added_under_the_name_the_table_was_renamed_from(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders RENAME TO purchases;",
        "ALTER TABLE orders ADD PRIMARY KEY (id);",
    ])]
    #[case::temporary_table_of_its_name_has_the_key(&[
        KEYLESS_ORDERS,
        "CREATE TEMPORARY TABLE orders (id bigint PRIMARY KEY);",
    ])]
    #[case::another_table_with_a_key_is_renamed(&[
        KEYLESS_ORDERS,
        "CREATE TABLE customers (id bigint PRIMARY KEY);",
        "ALTER TABLE customers RENAME TO clients;",
    ])]
    #[case::key_added_in_a_transaction_that_is_rolled_back(&[
        KEYLESS_ORDERS,
        "BEGIN; ALTER TABLE orders ADD PRIMARY KEY (id); ROLLBACK;",
    ])]
    #[case::key_added_after_a_savepoint_that_is_rolled_back_to(&[
        KEYLESS_ORDERS,
        "BEGIN; SAVEPOINT before_key; ALTER TABLE orders ADD PRIMARY KEY (id);
         ROLLBACK TO before_key; COMMIT;",
    ])]
    #[case::rollback_in_a_changeset_after_the_one_that_adds_the_key(&[
        KEYLESS_ORDERS,
        "BEGIN; ALTER TABLE orders ADD PRIMARY KEY (id);",
        "ROLLBACK;",
    ])]
    #[case::key_dropped_by_a_do_block_that_names_the_table(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders ADD CONSTRAINT pk_orders PRIMARY KEY (id);",
        "DO $$ BEGIN EXECUTE 'alter table public.orders drop constraint pk_orders'; END $$;",
    ])]
    #[case::do_block_that_names_the_table_in_another_case_before_the_key(&[
        KEYLESS_ORDERS,
        "DO $$ BEGIN PERFORM 1 FROM information_schema.tables WHERE table_name = 'ORDERS'; END $$;",
        "ALTER TABLE orders ADD PRIMARY KEY (id);",
    ])]
    #[case::key_dropped_by_a_statement_that_fails_to_parse(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders ADD PRIMARY KEY (id);",
        "ALTER TABLE orders DROP CONSTRAINT ${pk_name};",
    ])]
    #[case::do_block_that_names_the_table_by_the_name_it_was_renamed_to(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders RENAME TO purchases;",
        "ALTER TABLE purchases ADD CONSTRAINT pk_purchases PRIMARY KEY (id);",
        "DO $$ BEGIN EXECUTE 'ALTER TABLE purchases DROP CONSTRAINT pk_purchases'; END $$;",
    ])]
    fn keyless_table_without_a_primary_key_at_the_end_of_its_file_is_reported(
        #[case] changesets: &[&str],
    ) {
        let messages = messages_per_changeset(changesets);

        assert_eq!(messages.first(), Some(&orders_has_no_primary_key()));
    }

    #[rstest]
    #[case::after_a_drop(&[
        KEYLESS_ORDERS,
        "DROP TABLE orders;",
        "CREATE TABLE orders (id bigint PRIMARY KEY);",
    ])]
    #[case::in_place_of_it(&[KEYLESS_ORDERS, "CREATE TABLE orders (id bigint PRIMARY KEY);"])]
    #[case::after_a_rename(&[
        KEYLESS_ORDERS,
        "ALTER TABLE orders RENAME TO orders_old;",
        "CREATE TABLE orders (id bigint PRIMARY KEY);",
    ])]
    #[case::after_a_drop_and_keyed_in_a_changeset_of_its_own(&[
        KEYLESS_ORDERS,
        "DROP TABLE orders;",
        "CREATE TABLE orders (id bigint NOT NULL);
         ALTER TABLE orders ADD PRIMARY KEY (id);",
    ])]
    #[case::created_if_not_exists_after_a_drop(&[
        KEYLESS_ORDERS,
        "DROP TABLE orders; CREATE TABLE IF NOT EXISTS orders (id bigint PRIMARY KEY);",
    ])]
    #[case::swapped_in_by_a_rename_after_a_drop(&[
        KEYLESS_ORDERS,
        "CREATE TABLE orders_new (id bigint PRIMARY KEY);",
        "DROP TABLE orders; ALTER TABLE orders_new RENAME TO orders;",
    ])]
    fn keyless_table_is_reported_when_another_table_of_its_name_has_a_primary_key_at_the_end_of_the_file(
        #[case] changesets: &[&str],
    ) {
        let messages = messages_per_changeset(changesets);

        assert_eq!(
            messages,
            [
                vec![orders_has_no_primary_key()],
                vec![NO_MESSAGES; changesets.len() - 1]
            ]
            .concat()
        );
    }

    #[rstest]
    #[case::created_if_not_exists(
        "DROP SCHEMA audit CASCADE; CREATE SCHEMA audit;
         CREATE TABLE IF NOT EXISTS audit.orders (id bigint PRIMARY KEY);"
    )]
    #[case::created_if_not_exists_and_keyed_afterwards(
        "DROP SCHEMA audit CASCADE; CREATE SCHEMA audit;
         CREATE TABLE IF NOT EXISTS audit.orders (id bigint NOT NULL);
         ALTER TABLE audit.orders ADD PRIMARY KEY (id);"
    )]
    fn keyless_table_is_reported_when_its_schema_is_dropped_and_another_table_of_its_name_gets_a_primary_key(
        #[case] later_changeset: &str,
    ) {
        let messages = messages_per_changeset(&[
            "CREATE TABLE audit.orders (id bigint NOT NULL);",
            later_changeset,
        ]);

        assert_eq!(
            messages.first(),
            Some(&vec![
                "Table 'audit.orders' has no primary key.".to_string()
            ])
        );
    }

    #[test]
    fn keyless_table_renamed_by_its_own_changeset_is_reported_when_a_later_one_gives_its_first_name_a_key()
     {
        let messages = messages_per_changeset(&[
            "CREATE TABLE orders (id bigint NOT NULL);
             ALTER TABLE orders RENAME TO purchases;",
            "CREATE TABLE IF NOT EXISTS orders (id bigint PRIMARY KEY);",
        ]);

        assert_eq!(messages, [orders_has_no_primary_key(), NO_MESSAGES]);
    }

    #[test]
    fn keyless_table_is_reported_when_only_a_later_file_gives_it_a_primary_key() {
        let messages = messages_per_unit(
            RuleId::Pgm502,
            &[
                ("001-create-orders.xml", KEYLESS_ORDERS),
                (
                    "002-key-orders.xml",
                    "ALTER TABLE orders ADD PRIMARY KEY (id);",
                ),
            ],
        );

        assert_eq!(messages, [orders_has_no_primary_key(), NO_MESSAGES]);
    }

    #[test]
    fn primary_key_from_a_later_changeset_counts_when_a_changeset_of_another_file_runs_in_between()
    {
        let messages = messages_per_unit(
            RuleId::Pgm502,
            &[
                ("orders.xml", KEYLESS_ORDERS),
                (
                    "customers.xml",
                    "CREATE TABLE customers (id bigint PRIMARY KEY);",
                ),
                ("orders.xml", "ALTER TABLE orders ADD PRIMARY KEY (id);"),
            ],
        );

        assert_eq!(messages, vec![NO_MESSAGES; 3]);
    }

    #[test]
    fn primary_key_from_a_later_changeset_that_is_not_linted_itself_counts() {
        let units = units_of(&[
            ("changelog.xml", KEYLESS_ORDERS),
            ("changelog.xml", "ALTER TABLE orders ADD PRIMARY KEY (id);"),
        ]);
        let mut pipeline = LintPipeline::new();

        let findings = pipeline.lint(&units[0], &units[1..], &[RuleId::Pgm502]);

        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn keyless_partitioned_table_given_a_primary_key_by_a_later_changeset_is_not_reported() {
        let messages = messages_per_changeset(&[
            "CREATE TABLE events (id bigint NOT NULL, at timestamptz NOT NULL)
                 PARTITION BY RANGE (at);",
            "ALTER TABLE events ADD PRIMARY KEY (id, at);",
        ]);

        assert_eq!(messages, [NO_MESSAGES, NO_MESSAGES]);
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
