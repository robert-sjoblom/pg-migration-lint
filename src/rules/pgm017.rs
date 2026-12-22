#![doc = include_str!("docs/pgm017.md")]

use crate::catalog::Catalog;
use crate::catalog::replay::map_with_index_and_state_before_if_needed;
use crate::message::{Message, finding_message};
use crate::parser::ir::{
    AlterTable, AlterTableAction, ConstraintOrigin, IrNode, Located, TableConstraint,
};
use crate::rules::listing::listed_columns;
use crate::rules::using_index::{UsingIndex, has_using_index};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "ADD UNIQUE on existing table without USING INDEX";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm017.md");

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
                TableConstraint::Unique {
                    columns,
                    using_index,
                    ..
                },
            origin,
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
                None => Some(index_build_message(at, columns, *origin)),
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

fn index_build_message(at: &AlterTable, columns: &[String], origin: ConstraintOrigin) -> Message {
    let table = at.name.display_name();
    let columns = listed_columns(columns);
    match origin {
        // The column does not exist before the statement, so no index can be
        // built on it first: the column has to be added on its own.
        ConstraintOrigin::AddColumn => finding_message!(
            "`ADD COLUMN ... UNIQUE` on existing table '{table}' builds a unique index on \
             column(s) [{columns}] while the table is locked. Add the column without `UNIQUE`, \
             create a unique index `CONCURRENTLY`, then use `ADD CONSTRAINT ... UNIQUE USING \
             INDEX`.",
            table,
            columns
        ),
        ConstraintOrigin::AddConstraint => finding_message!(
            "`ADD UNIQUE` on existing table '{table}' without `USING INDEX` on column(s) \
             [{columns}]. Create a unique index `CONCURRENTLY` first, then use `ADD CONSTRAINT ... \
             UNIQUE USING INDEX`.",
            table,
            columns
        ),
    }
}

/// The message for `ADD UNIQUE` on the partitioned table `at` alters, where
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
            "Use `ALTER TABLE ONLY ... ADD CONSTRAINT ... UNIQUE` on the parent, which builds \
             nothing. Then on each partition `CREATE UNIQUE INDEX CONCURRENTLY` and `ADD \
             CONSTRAINT ... UNIQUE USING INDEX`, and `ALTER INDEX ... ATTACH PARTITION` the \
             partition's index to the parent's."
        )
    };
    let table = at.name.display_name();
    match using_index {
        Some(idx_name) => Some(finding_message!(
            "`ADD UNIQUE USING INDEX` '{idx_name}' on partitioned table '{table}': PostgreSQL does \
             not support `ADD CONSTRAINT ... USING INDEX` on a partitioned table. {online_path}",
            idx_name,
            table,
            online_path = online_path()
        )),
        None if at.only => None,
        None => Some(finding_message!(
            "`ADD UNIQUE` on partitioned table '{table}' on column(s) [{columns}] holds ACCESS \
             EXCLUSIVE on the table and blocks writes to every partition while it builds an index \
             on each, and `USING INDEX` is not supported on a partitioned table. {online_path}",
            table,
            columns = listed_columns(columns),
            online_path = online_path()
        )),
    }
}

/// The message for `ALTER TABLE at ADD UNIQUE USING INDEX idx_name`, where
/// `target` is what `idx_name` refers to just before the statement. `None`
/// when there is nothing to report: attaching the index takes no long lock.
fn using_index_message(at: &AlterTable, idx_name: &str, target: UsingIndex<'_>) -> Option<Message> {
    let table = at.name.display_name();
    match target {
        UsingIndex::Missing => Some(finding_message!(
            "`ADD UNIQUE USING INDEX` '{idx_name}' on table '{table}': referenced index does not \
             exist.",
            idx_name,
            table
        )),
        UsingIndex::OfTable { index, .. } if !index.unique => Some(finding_message!(
            "`ADD UNIQUE USING INDEX` '{idx_name}' on table '{table}': referenced index is not \
             `UNIQUE`.",
            idx_name,
            table
        )),
        UsingIndex::OfTable { index, .. } if !index.is_btree() => Some(finding_message!(
            "`ADD UNIQUE USING INDEX` '{idx_name}' on table '{table}': referenced index uses \
             access method '{access_method}', but only btree indexes can back a `UNIQUE` \
             constraint.",
            idx_name,
            table,
            access_method = &index.access_method
        )),
        UsingIndex::OfTable { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::catalog::builder::{CatalogAssertions, CatalogBuilder};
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
        RuleId::Pgm017
            .check(&normalized(parse_sql(change)), &ctx)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect()
    }

    #[test]
    fn on_a_partitioned_table_the_advice_is_the_per_partition_path() {
        let messages = messages_on_partitioned_events(
            "ALTER TABLE events ADD CONSTRAINT events_key UNIQUE (id, at);",
        );
        insta::assert_yaml_snapshot!(messages);
    }

    #[test]
    fn on_only_a_partitioned_table_without_using_index_nothing_is_reported() {
        let messages = messages_on_partitioned_events(
            "ALTER TABLE ONLY events ADD CONSTRAINT events_key UNIQUE (id, at);",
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
            "{alter_table} ADD CONSTRAINT events_key UNIQUE USING INDEX events_uq;"
        )));

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert!(
            findings[0].message.as_str().starts_with(
                "ADD UNIQUE USING INDEX 'events_uq' on partitioned table 'events': \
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
            "ALTER TABLE events ADD CONSTRAINT events_key UNIQUE USING INDEX customers_uq;",
        ));

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert!(
            findings[0].message.as_str().starts_with(
                "ADD UNIQUE USING INDEX 'customers_uq' on partitioned table 'events': \
                 PostgreSQL does not support ADD CONSTRAINT ... USING INDEX on a partitioned table."
            ),
            "got {}",
            findings[0].message.as_str()
        );
    }

    #[rstest]
    #[case::without_using_index(
        "UNIQUE (id, at)",
        "ADD UNIQUE on partitioned table 'audit.events' on column(s) [id, at]"
    )]
    #[case::with_using_index(
        "UNIQUE USING INDEX events_uq",
        "ADD UNIQUE USING INDEX 'events_uq' on partitioned table 'audit.events':"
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

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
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
                 ADD CONSTRAINT events_plain_key UNIQUE (id, at),
                 ADD CONSTRAINT events_index_key UNIQUE USING INDEX events_uq;",
        ));

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert!(
            findings[0]
                .message
                .as_str()
                .starts_with("ADD UNIQUE USING INDEX 'events_uq' on partitioned table 'events':"),
            "got {}",
            findings[0].message.as_str()
        );
    }

    #[test]
    fn the_per_partition_path_is_not_reported() {
        let before = catalog_from_sql(PARTITIONED_EVENTS);
        let stmts = normalized(parse_sql(
            "ALTER TABLE ONLY events ADD CONSTRAINT events_key UNIQUE (id, at);
             CREATE UNIQUE INDEX CONCURRENTLY events_2025_key_idx ON events_2025 (id, at);
             ALTER TABLE events_2025 ADD CONSTRAINT events_2025_key
                 UNIQUE USING INDEX events_2025_key_idx;
             ALTER INDEX events_key ATTACH PARTITION events_2025_key;",
        ));
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn only_on_a_table_that_is_not_partitioned_is_reported_as_without_only() {
        let before = catalog_from_sql("CREATE TABLE orders (id bigint NOT NULL);");
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql(
            "ALTER TABLE ONLY orders ADD CONSTRAINT orders_key UNIQUE (id);",
        ));

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert!(
            findings[0]
                .message
                .as_str()
                .starts_with("ADD UNIQUE on existing table 'orders' without USING INDEX"),
            "got {}",
            findings[0].message.as_str()
        );
    }

    #[test]
    fn test_add_unique_using_index_looks_up_the_index_in_the_tables_schema() {
        let before = catalog_from_sql(
            "CREATE TABLE analytics.orders (id int, email text NOT NULL);
             CREATE UNIQUE INDEX idx_email ON analytics.orders (email);",
        );
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql(
            "ALTER TABLE analytics.orders ADD CONSTRAINT con_email UNIQUE USING INDEX idx_email;",
        ));

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[rstest]
    #[case::index_in_catalog_before(
        "CREATE TABLE customers (email text);
         CREATE INDEX idx_customers_email ON customers (email);
         CREATE TABLE orders (email text);",
        ""
    )]
    #[case::index_created_in_the_same_unit(
        "CREATE TABLE customers (email text);
         CREATE TABLE orders (email text);",
        "CREATE INDEX idx_customers_email ON customers (email);"
    )]
    #[case::index_name_moved_to_another_table_earlier_in_the_unit(
        "CREATE TABLE customers (email text);
         CREATE TABLE orders (email text);
         CREATE UNIQUE INDEX idx_customers_email ON orders (email);",
        "DROP INDEX idx_customers_email;
         CREATE INDEX idx_customers_email ON customers (email);"
    )]
    fn test_add_unique_using_index_of_another_tables_index_is_judged_as_the_altered_tables_own(
        #[case] history: &str,
        #[case] earlier_in_unit: &str,
    ) {
        let change = format!(
            "{earlier_in_unit}\nALTER TABLE orders ADD CONSTRAINT uq_email UNIQUE USING INDEX idx_customers_email;"
        );
        let before = catalog_from_sql(history);
        let after = catalog_from_sql(&format!("{history}\n{change}"));
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let messages: Vec<String> = RuleId::Pgm017
            .check(&normalized(parse_sql(&change)), &ctx)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect();
        assert_eq!(
            messages,
            [
                "ADD UNIQUE USING INDEX 'idx_customers_email' on table 'orders': \
              referenced index is not UNIQUE."
            ]
        );
    }

    #[test]
    fn test_add_unique_using_index_of_a_same_named_index_in_another_schema_fires() {
        let before = catalog_from_sql(
            "CREATE TABLE analytics.orders (id int, email text NOT NULL);
             CREATE UNIQUE INDEX idx_email ON analytics.orders (email);
             CREATE TABLE data.orders (id int, email text NOT NULL);",
        );
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = normalized(parse_sql(
            "ALTER TABLE data.orders ADD CONSTRAINT con_email UNIQUE USING INDEX idx_email;",
        ));

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(
            findings[0].message,
            "ADD UNIQUE USING INDEX 'idx_email' on table 'data.orders': \
             referenced index does not exist."
        );
    }

    fn add_unique_stmt(table: &str, columns: &[&str]) -> Located<IrNode> {
        located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified(table),
            actions: vec![AlterTableAction::add_constraint(TableConstraint::Unique {
                name: Some(format!("uq_{}", columns.join("_"))),
                columns: columns.iter().map(|s| s.to_string()).collect(),
                include_columns: vec![],
                using_index: None,
            })],
        }))
    }

    fn add_unique_using_index_stmt(table: &str, idx_name: &str) -> Located<IrNode> {
        located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified(table),
            actions: vec![AlterTableAction::add_constraint(TableConstraint::Unique {
                name: Some(format!("uq_{}", idx_name)),
                columns: vec![], // empty with USING INDEX
                using_index: Some(idx_name.to_string()),
                include_columns: vec![],
            })],
        }))
    }

    #[test]
    fn test_add_unique_no_existing_index_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("email", "text", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_unique_stmt("orders", &["email"])];

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_add_unique_with_existing_unique_index_still_fires() {
        // Even with a pre-existing unique index, without USING INDEX PostgreSQL
        // builds a NEW index under ACCESS EXCLUSIVE lock.
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("email", "text", false)
                    .index("idx_orders_email", &["email"], true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_unique_stmt("orders", &["email"])];

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
    }

    #[test]
    fn test_add_unique_on_new_table_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("email", "text", false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["orders"]);

        let stmts = vec![add_unique_stmt("orders", &["email"])];

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_fires_when_the_history_never_creates_the_table() {
        let before = Catalog::new();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_unique_stmt("nonexistent", &["email"])];

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_non_unique_index_still_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("email", "text", false)
                    .index("idx_orders_email", &["email"], false); // NOT unique
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_unique_stmt("orders", &["email"])];

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_add_unique_with_existing_unique_constraint_still_fires() {
        // Even with a pre-existing UNIQUE constraint, without USING INDEX
        // PostgreSQL builds a NEW index.
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("email", "text", false)
                    .unique("uq_orders_email", &["email"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_unique_stmt("orders", &["email"])];

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
    }

    #[test]
    fn test_add_unique_using_index_with_backing_unique_index_no_finding() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("email", "text", false)
                    .index("idx_orders_email", &["email"], true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_unique_using_index_stmt("orders", "idx_orders_email")];

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_add_unique_using_index_non_unique_index_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("email", "text", false)
                    .index("idx_orders_email", &["email"], false); // NOT unique
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_unique_using_index_stmt("orders", "idx_orders_email")];

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_add_unique_using_index_no_backing_index_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("email", "text", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_unique_using_index_stmt("orders", "idx_nonexistent")];

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_add_unique_using_index_non_btree_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("email", "text", false)
                    .index_with_method("idx_orders_email", &["email"], true, "hash");
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_unique_using_index_stmt("orders", "idx_orders_email")];

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert!(findings[0].message.as_str().contains("hash"));
        assert!(findings[0].message.as_str().contains("btree"));
    }

    const ORDERS: &str = "CREATE TABLE orders (id bigint NOT NULL, email text NOT NULL);";

    fn findings_for_change(history: &str, change: &str, in_tool_transaction: bool) -> Vec<Finding> {
        let before = catalog_from_sql(history);
        let after = catalog_from_sql(&format!("{history}\n{change}"));
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", txn: in_tool_transaction);
        RuleId::Pgm017.check(&normalized(parse_sql(change)), &ctx)
    }

    #[rstest]
    #[case::unnamed_index(true, "CREATE UNIQUE INDEX ON orders (email);")]
    #[case::unnamed_index_built_concurrently(
        false,
        "CREATE UNIQUE INDEX CONCURRENTLY ON orders (email);"
    )]
    fn test_add_unique_using_an_index_created_earlier_in_the_unit_no_finding(
        #[case] in_tool_transaction: bool,
        #[case] create_index: &str,
    ) {
        let change = format!(
            "{create_index}\n\
             ALTER TABLE orders ADD CONSTRAINT uq_email UNIQUE USING INDEX orders_email_idx;"
        );
        let after = catalog_from_sql(&format!("{ORDERS}\n{change}"));
        after.assert_index_unregistered("orders_email_idx");
        after.assert_index_owner("uq_email", "orders");

        let findings = findings_for_change(ORDERS, &change, in_tool_transaction);
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn test_add_unique_using_an_index_from_an_earlier_unit_no_finding() {
        let history = format!("{ORDERS}\nCREATE UNIQUE INDEX orders_email_idx ON orders (email);");

        let findings = findings_for_change(
            &history,
            "ALTER TABLE orders ADD CONSTRAINT uq_email UNIQUE USING INDEX orders_email_idx;",
            true,
        );
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[rstest]
    #[case::dropped_earlier_in_the_unit(
        "CREATE UNIQUE INDEX orders_email_idx ON orders (email);",
        "DROP INDEX orders_email_idx;"
    )]
    #[case::created_and_dropped_earlier_in_the_unit(
        "",
        "CREATE UNIQUE INDEX orders_email_idx ON orders (email);\nDROP INDEX orders_email_idx;"
    )]
    #[case::never_created("", "")]
    fn test_add_unique_using_an_index_missing_at_that_point_fires(
        #[case] earlier_units: &str,
        #[case] earlier_in_unit: &str,
    ) {
        let history = format!("{ORDERS}\n{earlier_units}");
        let change = format!(
            "{earlier_in_unit}\n\
             ALTER TABLE orders ADD CONSTRAINT uq_email UNIQUE USING INDEX orders_email_idx;"
        );

        let messages: Vec<String> = findings_for_change(&history, &change, true)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect();
        assert_eq!(
            messages,
            [
                "ADD UNIQUE USING INDEX 'orders_email_idx' on table 'orders': \
              referenced index does not exist."
            ]
        );
    }

    #[test]
    fn test_add_unique_using_a_non_unique_index_created_earlier_in_the_unit_fires() {
        let messages: Vec<String> = findings_for_change(
            ORDERS,
            "CREATE INDEX orders_email_idx ON orders (email);
             ALTER TABLE orders ADD CONSTRAINT uq_email UNIQUE USING INDEX orders_email_idx;",
            true,
        )
        .into_iter()
        .map(|finding| finding.message.as_str().to_string())
        .collect();
        assert_eq!(
            messages,
            [
                "ADD UNIQUE USING INDEX 'orders_email_idx' on table 'orders': \
              referenced index is not UNIQUE."
            ]
        );
    }

    #[test]
    fn test_each_using_index_sees_the_index_as_the_earlier_statements_of_the_unit_leave_it() {
        let findings = findings_for_change(
            ORDERS,
            "CREATE UNIQUE INDEX orders_email_idx ON orders (email);\n\
             ALTER TABLE orders ADD CONSTRAINT uq_email UNIQUE USING INDEX orders_email_idx;\n\
             ALTER TABLE orders ADD CONSTRAINT uq_email_again UNIQUE USING INDEX orders_email_idx;",
            true,
        );
        let lines: Vec<usize> = findings.iter().map(|finding| finding.start_line).collect();
        assert_eq!(lines, [3], "got {findings:?}");
        assert!(
            findings[0]
                .message
                .as_str()
                .contains("referenced index does not exist")
        );
    }

    #[test]
    fn test_add_unique_using_index_multi_column_no_finding() {
        // Multi-column unique index, can still use USING INDEX
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("email", "text", false)
                    .column("domain", "text", false)
                    .index("idx_orders_email_domain", &["email", "domain"], true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![add_unique_using_index_stmt(
            "orders",
            "idx_orders_email_domain",
        )];

        let findings = RuleId::Pgm017.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    const INLINE_UNIQUE_ON_ORDERS: &str = "ADD COLUMN ... UNIQUE on existing table 'orders' builds a unique index \
         on column(s) [external_ref] while the table is locked. Add the column without UNIQUE, \
         create a unique index CONCURRENTLY, then use ADD CONSTRAINT ... UNIQUE USING INDEX.";

    fn messages_on_orders(change: &str) -> Vec<String> {
        crate::rules::test_helpers::messages_for_change(RuleId::Pgm017, ORDERS, change)
    }

    #[rstest]
    #[case::column_only("ALTER TABLE orders ADD COLUMN external_ref varchar UNIQUE;")]
    #[case::column_with_a_default(
        "ALTER TABLE orders ADD COLUMN external_ref varchar DEFAULT 'none' UNIQUE;"
    )]
    #[case::column_keyword_left_out("ALTER TABLE orders ADD external_ref varchar UNIQUE;")]
    fn unique_written_inline_in_add_column_is_reported_as_that_statement(#[case] change: &str) {
        assert_eq!(messages_on_orders(change), [INLINE_UNIQUE_ON_ORDERS]);
    }

    #[test]
    fn unique_written_inline_in_add_column_is_reported_on_the_statement_at_the_rules_severity() {
        let findings = crate::rules::test_helpers::findings_for_change(
            RuleId::Pgm017,
            ORDERS,
            "ALTER TABLE orders ADD COLUMN note text;\n\
             ALTER TABLE orders\n    ADD COLUMN external_ref varchar UNIQUE;",
        );
        let reported: Vec<(usize, usize, Severity)> = findings
            .iter()
            .map(|finding| (finding.start_line, finding.end_line, finding.severity))
            .collect();
        assert_eq!(reported, [(2, 3, Severity::Critical)], "got {findings:?}");
    }

    #[test]
    fn unique_written_inline_in_add_column_on_a_table_created_in_the_same_change_is_not_reported() {
        let messages = messages_on_orders(
            "CREATE TABLE invoices (id bigint NOT NULL);
             ALTER TABLE invoices ADD COLUMN external_ref varchar UNIQUE;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn inline_unique_and_add_constraint_unique_in_one_alter_table_each_get_their_own_message() {
        let messages = messages_on_orders(
            "ALTER TABLE orders
                 ADD COLUMN external_ref varchar UNIQUE,
                 ADD CONSTRAINT orders_email_key UNIQUE (email);",
        );
        assert_eq!(
            messages,
            [
                INLINE_UNIQUE_ON_ORDERS,
                "ADD UNIQUE on existing table 'orders' without USING INDEX on column(s) [email]. \
                 Create a unique index CONCURRENTLY first, then use ADD CONSTRAINT ... UNIQUE \
                 USING INDEX."
            ]
        );
    }

    #[test]
    fn unique_written_inline_in_add_column_on_a_table_the_history_never_creates_gets_the_unseen_table_note()
     {
        let messages = messages_on_orders(
            "ALTER TABLE audit.shipments ADD COLUMN external_ref varchar UNIQUE;",
        );
        assert_eq!(
            messages,
            [
                "ADD COLUMN ... UNIQUE on existing table 'audit.shipments' builds a unique index \
                 on column(s) [external_ref] while the table is locked. Add the column without \
                 UNIQUE, create a unique index CONCURRENTLY, then use ADD CONSTRAINT ... UNIQUE \
                 USING INDEX. The linter has not seen 'audit.shipments' created in the migration \
                 history: it assumes the table exists and knows nothing else about it."
            ]
        );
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
        let messages = crate::rules::test_helpers::messages_for_change(
            RuleId::Pgm017,
            &format!(
                "CREATE TABLE wide ({column_definitions});
                 CREATE TABLE wide_parts ({column_definitions}) PARTITION BY RANGE (c1);"
            ),
            &format!(
                "ALTER TABLE wide ADD CONSTRAINT wide_key UNIQUE ({key});
                 ALTER TABLE wide_parts ADD CONSTRAINT wide_parts_key UNIQUE ({key});"
            ),
        );
        insta::assert_yaml_snapshot!(messages);
    }
}
