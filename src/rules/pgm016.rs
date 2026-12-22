#![doc = include_str!("docs/pgm016.md")]

use crate::catalog::Catalog;
use crate::catalog::replay::map_with_index_and_state_before_if_needed;
use crate::message::{Message, finding_message};
use crate::parser::ir::{AlterTable, AlterTableAction, IrNode, Located, TableConstraint};
use crate::rules::listing::listed_columns;
use crate::rules::using_index::{UsingIndex, has_using_index};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "ADD PRIMARY KEY on existing table without USING INDEX";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm016.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Critical;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    map_with_index_and_state_before_if_needed(
        ctx.catalog_before,
        statements,
        has_using_index,
        |state, index, stmt| statement_findings(&rule, state, index, stmt, ctx),
    )
    .into_iter()
    .flatten()
    .collect()
}

fn statement_findings(
    rule: &impl Rule,
    state_before_statement: &Catalog,
    statement_index: usize,
    stmt: &Located<IrNode>,
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    let IrNode::AlterTable(at) = &stmt.node else {
        return findings;
    };
    let table = ctx.table_before_unit(statement_index, at.name.relation());
    if !table.is_existing() {
        return findings;
    }
    let is_partitioned = table.is_partitioned();
    let is_unseen = table.is_unseen();
    for action in &at.actions {
        let AlterTableAction::AddConstraint {
            constraint:
                TableConstraint::PrimaryKey {
                    columns,
                    using_index,
                    ..
                },
            ..
        } = action
        else {
            continue;
        };

        let message = if is_partitioned {
            partitioned_table_message(at, columns, using_index.as_deref())
        } else {
            match using_index.as_deref() {
                // The index of an unseen table is unseen too: nothing says
                // whether it exists, is unique or is a btree.
                Some(_) if is_unseen => None,
                Some(idx_name) => using_index_message(
                    at,
                    idx_name,
                    UsingIndex::in_catalog(state_before_statement, at.name.relation(), idx_name),
                ),
                None => Some(finding_message!(
                    "`ADD PRIMARY KEY` on existing table '{table}' without `USING INDEX` on \
                     column(s) [{columns}]. Create a `UNIQUE` index `CONCURRENTLY` first, then use \
                     `ADD PRIMARY KEY USING INDEX`.",
                    table = at.name.display_name(),
                    columns = listed_columns(columns)
                )),
            }
        };
        if let Some(message) = message {
            findings.push(ctx.with_unseen_table_note(
                &at.name,
                rule.make_finding(message, ctx.file, &stmt.span),
            ));
        }
    }
    findings
}

/// The message for `ADD PRIMARY KEY` on the partitioned table `at` alters, where
/// the plain-table advice does not work: PostgreSQL rejects `ADD CONSTRAINT
/// ... USING INDEX` and `CREATE INDEX CONCURRENTLY` on a partitioned table.
/// `None` for `ALTER TABLE ONLY` without `USING INDEX`, the first step of
/// the path that does work: it creates the constraint on the parent alone,
/// with an invalid index, and builds nothing
/// (`verify/tests/partitions/pgm016_pgm017_partitioned_table.sql`).
fn partitioned_table_message(
    at: &AlterTable,
    columns: &[String],
    using_index: Option<&str>,
) -> Option<Message> {
    let online_path = || {
        finding_message!(
            "Use `ALTER TABLE ONLY ... ADD PRIMARY KEY` on the parent, which builds nothing; the \
             key columns must already be `NOT NULL` on the parent and on every partition. Then on \
             each partition `CREATE UNIQUE INDEX CONCURRENTLY` and `ADD PRIMARY KEY USING INDEX`, \
             and `ALTER INDEX ... ATTACH PARTITION` the partition's index to the parent's."
        )
    };
    let table = at.name.display_name();
    match using_index {
        Some(idx_name) => Some(finding_message!(
            "`ADD PRIMARY KEY USING INDEX` '{idx_name}' on partitioned table '{table}': PostgreSQL \
             does not support `ADD CONSTRAINT ... USING INDEX` on a partitioned table. \
             {online_path}",
            idx_name,
            table,
            online_path = online_path()
        )),
        None if at.only => None,
        None => Some(finding_message!(
            "`ADD PRIMARY KEY` on partitioned table '{table}' on column(s) [{columns}] holds \
             ACCESS EXCLUSIVE on the table and blocks writes to every partition while it builds an \
             index on each, and `USING INDEX` is not supported on a partitioned table. \
             {online_path}",
            table,
            columns = listed_columns(columns),
            online_path = online_path()
        )),
    }
}

/// The message for `ALTER TABLE at ADD PRIMARY KEY USING INDEX idx_name`,
/// where `target` is what `idx_name` refers to just before the statement.
/// `None` when there is nothing to report: attaching the index takes no long
/// lock.
fn using_index_message(at: &AlterTable, idx_name: &str, target: UsingIndex<'_>) -> Option<Message> {
    let table = at.name.display_name();
    match target {
        UsingIndex::Missing => Some(finding_message!(
            "`ADD PRIMARY KEY USING INDEX` '{idx_name}' on table '{table}': referenced index does \
             not exist.",
            idx_name,
            table
        )),
        UsingIndex::OfTable { index, .. } if !index.unique => Some(finding_message!(
            "`ADD PRIMARY KEY USING INDEX` '{idx_name}' on table '{table}': referenced index is \
             not `UNIQUE`.",
            idx_name,
            table
        )),
        UsingIndex::OfTable { index, .. } if !index.is_btree() => Some(finding_message!(
            "`ADD PRIMARY KEY USING INDEX` '{idx_name}' on table '{table}': referenced index uses \
             access method '{access_method}', but only btree indexes can back a `PRIMARY KEY` \
             constraint.",
            idx_name,
            table,
            access_method = &index.access_method
        )),
        UsingIndex::OfTable {
            index,
            table: table_state,
        } => {
            // The constraint's columns are empty with USING INDEX: the key
            // columns are the index's.
            let nullable_cols: Vec<&str> = index
                .column_names()
                .filter(|c| table_state.get_column(c).is_some_and(|col| col.nullable))
                .collect();
            (!nullable_cols.is_empty()).then(|| {
                finding_message!(
                    "`ADD PRIMARY KEY USING INDEX` '{idx_name}' on table '{table}': column(s) \
                     [{cols}] are nullable. PostgreSQL will implicitly `SET NOT NULL` under ACCESS \
                     EXCLUSIVE lock. Run `ALTER COLUMN ... SET NOT NULL` with a `CHECK` constraint \
                     first.",
                    idx_name,
                    table,
                    cols = listed_columns(nullable_cols)
                )
            })
        }
    }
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
    use rstest::rstest;

    const PARTITIONED_EVENTS: &str = "
        CREATE TABLE events (id bigint NOT NULL, at date NOT NULL) PARTITION BY RANGE (at);
        CREATE TABLE events_2025 PARTITION OF events
            FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');";

    fn messages_on_partitioned_events(change: &str) -> Vec<String> {
        let before = catalog_from_sql(PARTITIONED_EVENTS);
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");
        RuleId::Pgm016
            .check(&normalized(parse_sql(change)), &ctx)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect()
    }

    #[test]
    fn on_a_partitioned_table_the_advice_is_the_per_partition_path() {
        let messages = messages_on_partitioned_events(
            "ALTER TABLE events ADD CONSTRAINT events_key PRIMARY KEY (id, at);",
        );
        insta::assert_yaml_snapshot!(messages);
    }

    #[test]
    fn on_only_a_partitioned_table_without_using_index_nothing_is_reported() {
        let messages = messages_on_partitioned_events(
            "ALTER TABLE ONLY events ADD CONSTRAINT events_key PRIMARY KEY (id, at);",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[rstest]
    #[case::whole_hierarchy("ALTER TABLE events")]
    #[case::only_the_parent("ALTER TABLE ONLY events")]
    fn using_index_on_a_partitioned_table_is_reported_as_unsupported(#[case] alter_table: &str) {
        let before = catalog_from_sql(&format!(
            "{PARTITIONED_EVENTS} CREATE UNIQUE INDEX events_uq ON events (id, at);"
        ));
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql(&format!(
            "{alter_table} ADD CONSTRAINT events_key PRIMARY KEY USING INDEX events_uq;"
        )));

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert!(
            findings[0].message.as_str().starts_with(
                "ADD PRIMARY KEY USING INDEX 'events_uq' on partitioned table 'events': \
                 PostgreSQL does not support ADD CONSTRAINT ... USING INDEX on a partitioned table."
            ),
            "got {}",
            findings[0].message.as_str()
        );
    }

    #[test]
    fn using_another_tables_index_on_a_partitioned_table_is_reported_as_unsupported() {
        let before = catalog_from_sql(&format!(
            "{PARTITIONED_EVENTS}
             CREATE TABLE customers (id bigint NOT NULL, at date NOT NULL);
             CREATE UNIQUE INDEX customers_uq ON customers (id, at);"
        ));
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql(
            "ALTER TABLE events ADD CONSTRAINT events_key PRIMARY KEY USING INDEX customers_uq;",
        ));

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert!(
            findings[0].message.as_str().starts_with(
                "ADD PRIMARY KEY USING INDEX 'customers_uq' on partitioned table 'events': \
                 PostgreSQL does not support ADD CONSTRAINT ... USING INDEX on a partitioned table."
            ),
            "got {}",
            findings[0].message.as_str()
        );
    }

    #[rstest]
    #[case::without_using_index(
        "PRIMARY KEY (id, at)",
        "ADD PRIMARY KEY on partitioned table 'audit.events' on column(s) [id, at]"
    )]
    #[case::with_using_index(
        "PRIMARY KEY USING INDEX events_uq",
        "ADD PRIMARY KEY USING INDEX 'events_uq' on partitioned table 'audit.events':"
    )]
    fn a_schema_qualified_partitioned_table_is_named_with_its_schema(
        #[case] constraint: &str,
        #[case] message_start: &str,
    ) {
        let before = catalog_from_sql(
            "CREATE TABLE audit.events (id bigint NOT NULL, at date NOT NULL)
                 PARTITION BY RANGE (at);
             CREATE UNIQUE INDEX events_uq ON audit.events (id, at);",
        );
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql(&format!(
            "ALTER TABLE audit.events ADD CONSTRAINT events_key {constraint};"
        )));

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert!(
            findings[0].message.as_str().starts_with(message_start),
            "got {}",
            findings[0].message.as_str()
        );
    }

    #[test]
    fn only_on_a_partitioned_table_reports_the_using_index_constraint_but_not_the_plain_one() {
        let before = catalog_from_sql(&format!(
            "{PARTITIONED_EVENTS} CREATE UNIQUE INDEX events_uq ON events (id, at);"
        ));
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql(
            "ALTER TABLE ONLY events
                 ADD CONSTRAINT events_plain_key PRIMARY KEY (id, at),
                 ADD CONSTRAINT events_index_key PRIMARY KEY USING INDEX events_uq;",
        ));

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert!(
            findings[0].message.as_str().starts_with(
                "ADD PRIMARY KEY USING INDEX 'events_uq' on partitioned table 'events':"
            ),
            "got {}",
            findings[0].message.as_str()
        );
    }

    #[test]
    fn the_per_partition_path_is_not_reported() {
        let before = catalog_from_sql(PARTITIONED_EVENTS);
        let stmts = normalized(parse_sql(
            "ALTER TABLE ONLY events ADD CONSTRAINT events_key PRIMARY KEY (id, at);
             CREATE UNIQUE INDEX CONCURRENTLY events_2025_key_idx ON events_2025 (id, at);
             ALTER TABLE events_2025 ADD CONSTRAINT events_2025_key
                 PRIMARY KEY USING INDEX events_2025_key_idx;
             ALTER INDEX events_key ATTACH PARTITION events_2025_key;",
        ));
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn only_on_a_table_that_is_not_partitioned_is_reported_as_without_only() {
        let before = catalog_from_sql("CREATE TABLE orders (id bigint NOT NULL);");
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql(
            "ALTER TABLE ONLY orders ADD CONSTRAINT orders_key PRIMARY KEY (id);",
        ));

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert!(
            findings[0]
                .message
                .as_str()
                .starts_with("ADD PRIMARY KEY on existing table 'orders' without USING INDEX"),
            "got {}",
            findings[0].message.as_str()
        );
    }

    #[test]
    fn test_add_pk_using_index_looks_up_the_index_in_the_tables_schema() {
        let before = catalog_from_sql(
            "CREATE TABLE analytics.orders (id int, email text NOT NULL);
             CREATE UNIQUE INDEX idx_email ON analytics.orders (email);",
        );
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql(
            "ALTER TABLE analytics.orders ADD CONSTRAINT con_email PRIMARY KEY USING INDEX idx_email;",
        ));

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[rstest]
    #[case::index_in_catalog_before(
        "CREATE TABLE customers (id int NOT NULL);
         CREATE UNIQUE INDEX idx_customers_id ON customers (id);
         CREATE TABLE orders (id int);",
        ""
    )]
    #[case::index_created_in_the_same_unit(
        "CREATE TABLE customers (id int NOT NULL);
         CREATE TABLE orders (id int);",
        "CREATE UNIQUE INDEX idx_customers_id ON customers (id);"
    )]
    #[case::index_name_moved_to_another_table_earlier_in_the_unit(
        "CREATE TABLE customers (id int NOT NULL);
         CREATE TABLE orders (id int);
         CREATE INDEX idx_customers_id ON orders (id);",
        "DROP INDEX idx_customers_id;
         CREATE UNIQUE INDEX idx_customers_id ON customers (id);"
    )]
    fn test_add_pk_using_index_of_another_tables_index_is_judged_as_the_altered_tables_own(
        #[case] history: &str,
        #[case] earlier_in_unit: &str,
    ) {
        let change = format!(
            "{earlier_in_unit}\nALTER TABLE orders ADD PRIMARY KEY USING INDEX idx_customers_id;"
        );
        let before = catalog_from_sql(history);
        let after = catalog_from_sql(&format!("{history}\n{change}"));
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let messages: Vec<String> = RuleId::Pgm016
            .check(&normalized(parse_sql(&change)), &ctx)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect();
        assert_eq!(
            messages,
            [
                "ADD PRIMARY KEY USING INDEX 'idx_customers_id' on table 'orders': \
              column(s) [id] are nullable. PostgreSQL will implicitly SET NOT NULL under \
              ACCESS EXCLUSIVE lock. Run ALTER COLUMN ... SET NOT NULL with a CHECK \
              constraint first."
            ]
        );
    }

    #[rstest]
    #[case::bigserial("id bigserial")]
    #[case::serial8("id serial8")]
    #[case::identity("id bigint GENERATED ALWAYS AS IDENTITY")]
    fn test_add_pk_using_index_on_a_serial_or_identity_column_is_not_reported(
        #[case] column: &str,
    ) {
        let messages = messages_for_change(
            &format!(
                "CREATE TABLE orders ({column}, status text);
                 CREATE UNIQUE INDEX orders_id_idx ON orders (id);"
            ),
            "ALTER TABLE orders ADD CONSTRAINT orders_pkey PRIMARY KEY USING INDEX orders_id_idx;",
        );
        assert_eq!(messages, [] as [&str; 0]);
    }

    const ADD_PARTITION_KEY_USING_INDEX: &str =
        "ALTER TABLE pc ADD CONSTRAINT pc_pkey PRIMARY KEY USING INDEX pc_v_idx;";

    #[test]
    fn add_pk_using_index_on_a_partition_whose_partitioned_parent_set_the_column_not_null_is_not_reported()
     {
        let messages = messages_for_change(
            "CREATE TABLE p (k int NOT NULL, v int) PARTITION BY RANGE (k);
             CREATE TABLE pc PARTITION OF p FOR VALUES FROM (0) TO (10);
             ALTER TABLE p ALTER COLUMN v SET NOT NULL;
             CREATE UNIQUE INDEX pc_v_idx ON pc (v);",
            ADD_PARTITION_KEY_USING_INDEX,
        );
        assert_eq!(messages, [] as [&str; 0]);
    }

    #[test]
    fn add_pk_using_index_on_a_partition_whose_partitioned_parent_dropped_not_null_reports_the_column()
     {
        let messages = messages_for_change(
            "CREATE TABLE p (k int NOT NULL, v int NOT NULL) PARTITION BY RANGE (k);
             CREATE TABLE pc PARTITION OF p FOR VALUES FROM (0) TO (10);
             ALTER TABLE p ALTER COLUMN v DROP NOT NULL;
             CREATE UNIQUE INDEX pc_v_idx ON pc (v);",
            ADD_PARTITION_KEY_USING_INDEX,
        );
        assert_eq!(
            messages,
            ["ADD PRIMARY KEY USING INDEX 'pc_v_idx' on table 'pc': \
                 column(s) [v] are nullable. PostgreSQL will implicitly SET NOT NULL under \
                 ACCESS EXCLUSIVE lock. Run ALTER COLUMN ... SET NOT NULL with a CHECK \
                 constraint first."]
        );
    }

    #[rstest]
    #[case::table_level_key("CREATE TABLE pair (a bigint, b bigint, PRIMARY KEY (a, b));")]
    #[case::added_key(
        "CREATE TABLE pair (a bigint, b bigint);
         ALTER TABLE pair ADD CONSTRAINT pair_pkey PRIMARY KEY (a, b);"
    )]
    #[case::key_added_using_index(
        "CREATE TABLE pair (a bigint, b bigint);
         CREATE UNIQUE INDEX pair_a_b_idx ON pair (a, b);
         ALTER TABLE pair ADD CONSTRAINT pair_pkey PRIMARY KEY USING INDEX pair_a_b_idx;"
    )]
    fn test_swapping_the_primary_key_onto_a_new_index_is_not_reported(#[case] history: &str) {
        let findings = findings_for_change(
            history,
            "CREATE UNIQUE INDEX CONCURRENTLY pair_pkey_new ON pair (a, b);
             ALTER TABLE pair DROP CONSTRAINT pair_pkey,
                 ADD CONSTRAINT pair_pkey PRIMARY KEY USING INDEX pair_pkey_new;",
            false,
        );

        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn test_add_pk_using_index_on_the_columns_of_a_dropped_primary_key_is_not_reported() {
        let messages = messages_for_change(
            "CREATE TABLE pair (a bigint, b bigint, PRIMARY KEY (a, b));
             ALTER TABLE pair DROP CONSTRAINT pair_pkey;
             CREATE UNIQUE INDEX pair_b_a_idx ON pair (b, a);",
            "ALTER TABLE pair ADD CONSTRAINT pair_pkey PRIMARY KEY USING INDEX pair_b_a_idx;",
        );
        assert_eq!(messages, [] as [&str; 0]);
    }

    #[test]
    fn test_add_pk_using_index_after_drop_not_null_on_a_dropped_keys_column_fires() {
        let messages = messages_for_change(
            "CREATE TABLE pair (a bigint, b bigint, PRIMARY KEY (a, b));
             ALTER TABLE pair DROP CONSTRAINT pair_pkey;
             ALTER TABLE pair ALTER COLUMN b DROP NOT NULL;
             CREATE UNIQUE INDEX pair_a_b_idx ON pair (a, b);",
            "ALTER TABLE pair ADD CONSTRAINT pair_pkey PRIMARY KEY USING INDEX pair_a_b_idx;",
        );
        assert_eq!(
            messages,
            [
                "ADD PRIMARY KEY USING INDEX 'pair_a_b_idx' on table 'pair': \
                 column(s) [b] are nullable. PostgreSQL will implicitly SET NOT NULL under \
                 ACCESS EXCLUSIVE lock. Run ALTER COLUMN ... SET NOT NULL with a CHECK \
                 constraint first."
            ]
        );
    }

    #[test]
    fn test_add_pk_using_index_on_a_serial_column_after_drop_not_null_fires() {
        let messages = messages_for_change(
            "CREATE TABLE orders (id bigserial, status text);
             ALTER TABLE orders ALTER COLUMN id DROP NOT NULL;
             CREATE UNIQUE INDEX orders_id_idx ON orders (id);",
            "ALTER TABLE orders ADD CONSTRAINT orders_pkey PRIMARY KEY USING INDEX orders_id_idx;",
        );
        assert_eq!(
            messages,
            [
                "ADD PRIMARY KEY USING INDEX 'orders_id_idx' on table 'orders': \
                 column(s) [id] are nullable. PostgreSQL will implicitly SET NOT NULL under \
                 ACCESS EXCLUSIVE lock. Run ALTER COLUMN ... SET NOT NULL with a CHECK \
                 constraint first."
            ]
        );
    }

    #[test]
    fn test_add_pk_using_index_of_a_same_named_index_in_another_schema_fires() {
        let before = catalog_from_sql(
            "CREATE TABLE analytics.orders (id int, email text NOT NULL);
             CREATE UNIQUE INDEX idx_email ON analytics.orders (email);
             CREATE TABLE data.orders (id int, email text NOT NULL);",
        );
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql(
            "ALTER TABLE data.orders ADD CONSTRAINT con_email PRIMARY KEY USING INDEX idx_email;",
        ));

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(
            findings[0].message,
            "ADD PRIMARY KEY USING INDEX 'idx_email' on table 'data.orders': \
             referenced index does not exist."
        );
    }

    fn add_pk_stmt(table: &str, columns: &[&str]) -> Located<IrNode> {
        located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified(table),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::PrimaryKey {
                    name: None,
                    columns: columns.iter().map(|s| s.to_string()).collect(),
                    include_columns: vec![],
                    using_index: None,
                },
            )],
        }))
    }

    fn add_pk_using_index_stmt(table: &str, idx_name: &str) -> Located<IrNode> {
        located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified(table),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::PrimaryKey {
                    name: None,
                    columns: vec![], // empty with USING INDEX
                    using_index: Some(idx_name.to_string()),
                    include_columns: vec![],
                },
            )],
        }))
    }

    #[test]
    fn test_add_pk_no_unique_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_pk_stmt("orders", &["id"])];

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_add_pk_with_unique_constraint_still_fires() {
        // Even with a pre-existing UNIQUE constraint, without USING INDEX
        // PostgreSQL builds a NEW index under ACCESS EXCLUSIVE lock.
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .unique("uq_orders_id", &["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_pk_stmt("orders", &["id"])];

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
    }

    #[test]
    fn test_add_pk_with_unique_index_still_fires() {
        // Even with a pre-existing unique index, without USING INDEX
        // PostgreSQL builds a NEW index.
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .index("idx_orders_id", &["id"], true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_pk_stmt("orders", &["id"])];

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
    }

    #[test]
    fn test_new_table_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["orders"]);

        let stmts = vec![add_pk_stmt("orders", &["id"])];

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_fires_when_the_history_never_creates_the_table() {
        let before = Catalog::new();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_pk_stmt("nonexistent", &["id"])];

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_non_unique_index_still_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .index("idx_orders_id", &["id"], false); // NOT unique
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_pk_stmt("orders", &["id"])];

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_add_pk_using_index_with_backing_unique_index_not_null_no_finding() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .index("idx_orders_pk", &["id"], true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_pk_using_index_stmt("orders", "idx_orders_pk")];

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_add_pk_using_index_non_unique_index_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .index("idx_orders_pk", &["id"], false); // NOT unique
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_pk_using_index_stmt("orders", "idx_orders_pk")];

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_add_pk_using_index_no_backing_index_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_pk_using_index_stmt("orders", "idx_nonexistent")];

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_add_pk_using_index_nullable_columns_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", true) // nullable!
                    .index("idx_orders_pk", &["id"], true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_pk_using_index_stmt("orders", "idx_orders_pk")];

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    const ORDERS: &str = "CREATE TABLE orders (id bigint NOT NULL);";

    fn findings_for_change(history: &str, change: &str, in_tool_transaction: bool) -> Vec<Finding> {
        let before = catalog_from_sql(history);
        let after = catalog_from_sql(&format!("{history}\n{change}"));
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", txn: in_tool_transaction);
        RuleId::Pgm016.check(&normalized(parse_sql(change)), &ctx)
    }

    fn messages_for_change(history: &str, change: &str) -> Vec<String> {
        findings_for_change(history, change, true)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect()
    }

    #[rstest]
    #[case::named_index(true, "CREATE UNIQUE INDEX orders_id_idx ON orders (id);")]
    #[case::unnamed_index_built_concurrently(
        false,
        "CREATE UNIQUE INDEX CONCURRENTLY ON orders (id);"
    )]
    fn test_add_pk_using_an_index_created_earlier_in_the_unit_no_finding(
        #[case] in_tool_transaction: bool,
        #[case] create_index: &str,
    ) {
        let change = format!(
            "{create_index}\n\
             ALTER TABLE orders ADD CONSTRAINT orders_pkey PRIMARY KEY USING INDEX orders_id_idx;"
        );

        let findings = findings_for_change(ORDERS, &change, in_tool_transaction);
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn test_add_pk_using_an_index_from_an_earlier_unit_no_finding() {
        let history = format!("{ORDERS}\nCREATE UNIQUE INDEX orders_id_idx ON orders (id);");

        let messages = messages_for_change(
            &history,
            "ALTER TABLE orders ADD CONSTRAINT orders_pkey PRIMARY KEY USING INDEX orders_id_idx;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[rstest]
    #[case::dropped_earlier_in_the_unit(
        "CREATE UNIQUE INDEX orders_id_idx ON orders (id);",
        "DROP INDEX orders_id_idx;"
    )]
    #[case::never_created("", "")]
    fn test_add_pk_using_an_index_missing_at_that_point_fires(
        #[case] earlier_units: &str,
        #[case] earlier_in_unit: &str,
    ) {
        let history = format!("{ORDERS}\n{earlier_units}");
        let change = format!(
            "{earlier_in_unit}\n\
             ALTER TABLE orders ADD CONSTRAINT orders_pkey PRIMARY KEY USING INDEX orders_id_idx;"
        );

        assert_eq!(
            messages_for_change(&history, &change),
            [
                "ADD PRIMARY KEY USING INDEX 'orders_id_idx' on table 'orders': \
              referenced index does not exist."
            ]
        );
    }

    #[test]
    fn test_add_pk_using_index_after_set_not_null_earlier_in_the_unit_no_finding() {
        let messages = messages_for_change(
            "CREATE TABLE orders (id bigint);
             CREATE UNIQUE INDEX orders_id_idx ON orders (id);",
            "ALTER TABLE orders ALTER COLUMN id SET NOT NULL;
             ALTER TABLE orders ADD CONSTRAINT orders_pkey PRIMARY KEY USING INDEX orders_id_idx;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn test_add_pk_using_index_after_drop_not_null_earlier_in_the_unit_fires() {
        let history = format!("{ORDERS}\nCREATE UNIQUE INDEX orders_id_idx ON orders (id);");

        let messages = messages_for_change(
            &history,
            "ALTER TABLE orders ALTER COLUMN id DROP NOT NULL;
             ALTER TABLE orders ADD CONSTRAINT orders_pkey PRIMARY KEY USING INDEX orders_id_idx;",
        );
        assert_eq!(messages.len(), 1, "got {messages:?}");
        assert!(
            messages[0].contains("column(s) [id] are nullable"),
            "got {messages:?}"
        );
    }

    #[test]
    fn test_add_pk_using_index_multiple_columns_not_null_no_finding() {
        // Multi-column PK with all NOT NULL columns
        let before = CatalogBuilder::new()
            .table("order_items", |t| {
                t.column("order_id", "bigint", false)
                    .column("item_id", "bigint", false)
                    .index("idx_order_items_pk", &["order_id", "item_id"], true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_pk_using_index_stmt("order_items", "idx_order_items_pk")];

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_add_pk_using_index_column_made_nullable_by_drop_not_null_fires() {
        // Column was NOT NULL originally but became nullable via DROP NOT NULL
        // in an earlier migration. catalog_before reflects nullable column,
        // so ADD PK USING INDEX should warn about implicit SET NOT NULL.
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", true) // nullable after DROP NOT NULL
                    .index("idx_orders_pk", &["id"], true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = vec![add_pk_using_index_stmt("orders", "idx_orders_pk")];

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "Should fire when column became nullable via DROP NOT NULL"
        );
        assert!(findings[0].message.as_str().contains("nullable"));
    }

    #[test]
    fn test_add_pk_using_index_non_btree_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false).index_with_method(
                    "idx_orders_pk",
                    &["id"],
                    true,
                    "hash",
                );
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_pk_using_index_stmt("orders", "idx_orders_pk")];

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert!(findings[0].message.as_str().contains("hash"));
        assert!(findings[0].message.as_str().contains("btree"));
    }

    #[test]
    fn test_add_pk_using_index_one_nullable_one_not_fires() {
        // Multi-column index where one column is nullable
        let before = CatalogBuilder::new()
            .table("order_items", |t| {
                t.column("order_id", "bigint", false)
                    .column("item_id", "bigint", true) // nullable
                    .index("idx_order_items_pk", &["order_id", "item_id"], true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_pk_using_index_stmt("order_items", "idx_order_items_pk")];

        let findings = RuleId::Pgm016.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert!(findings[0].message.as_str().contains("nullable"));
    }

    #[test]
    fn columns_beyond_the_thirty_second_are_counted_and_not_written_in_each_message_that_lists_columns()
     {
        let columns: Vec<String> = (1..=34).map(|n| format!("c{n}")).collect();
        let column_definitions = columns
            .iter()
            .map(|column| format!("{column} int"))
            .collect::<Vec<_>>()
            .join(", ");
        let key = columns.join(", ");
        let history = format!(
            "CREATE TABLE wide ({column_definitions});
             CREATE TABLE wide_indexed ({column_definitions});
             CREATE UNIQUE INDEX wide_indexed_key ON wide_indexed ({key});
             CREATE TABLE wide_parts ({column_definitions}) PARTITION BY RANGE (c1);"
        );
        let messages = messages_for_change(
            &history,
            &format!(
                "ALTER TABLE wide ADD PRIMARY KEY ({key});
                 ALTER TABLE wide_indexed ADD PRIMARY KEY USING INDEX wide_indexed_key;
                 ALTER TABLE wide_parts ADD PRIMARY KEY ({key});"
            ),
        );
        insta::assert_yaml_snapshot!(messages);
    }
}
