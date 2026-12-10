#![doc = include_str!("docs/pgm002.md")]

use crate::catalog::Catalog;
use crate::catalog::replay::map_with_state_before_if_needed;
use crate::parser::ir::{IrNode, Located};
use crate::rules::rejected_statements::RejectedStatements;
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "Missing CONCURRENTLY on DROP INDEX";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm002.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Critical;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let rejected = RejectedStatements::new(ctx, statements);

    map_with_state_before_if_needed(
        ctx.catalog_before,
        statements,
        |node| matches!(node, IrNode::DropIndex(_)),
        |state, stmt| statement_finding(&rule, state, stmt, ctx, &rejected),
    )
    .into_iter()
    .flatten()
    .collect()
}

/// The finding for `stmt`, where `state` is the catalog just before it, so
/// the index is found under a name the unit's earlier statements gave it and
/// not found once they dropped it.
fn statement_finding(
    rule: &impl Rule,
    state: &Catalog,
    stmt: &Located<IrNode>,
    ctx: &LintContext<'_>,
    rejected: &RejectedStatements<'_>,
) -> Option<Finding> {
    let IrNode::DropIndex(di) = &stmt.node else {
        return None;
    };
    if di.concurrent {
        return None;
    }

    let index_key = di.index_name.relation();
    let table_name = state.table_for_index(index_key)?;
    if ctx.tables_created_in_change.contains(table_name) {
        return None;
    }

    let table = state.get_table(table_name);
    let display_name = table
        .map(|t| t.display_name.as_str())
        .unwrap_or(table_name.name.as_str());
    let is_partitioned = table.map(|t| t.is_partitioned).unwrap_or(false);
    let is_parent_only_stub = state.get_index(index_key).is_some_and(|idx| idx.only);

    // Dropping the invalid ON ONLY stub of a partitioned parent touches no
    // partition.
    if is_partitioned && is_parent_only_stub {
        return None;
    }

    // Postgres rejects a DROP INDEX naming a constraint's index and
    // drops nothing; while PGM027 is enabled, it reports the failure.
    if rejected.contains(&stmt.span) {
        return None;
    }

    let message = if is_partitioned {
        // PostgreSQL does not support DROP INDEX CONCURRENTLY on the index
        // of a partitioned parent.
        format!(
            "DROP INDEX '{}' on partitioned table '{}' will lock all \
             partitions. CONCURRENTLY is not supported for partitioned \
             parent indexes.",
            di.index_name.display_name(),
            display_name,
        )
    } else {
        format!(
            "DROP INDEX '{}' on existing table '{}' should use CONCURRENTLY \
             to avoid holding an exclusive lock.",
            di.index_name.display_name(),
            display_name,
        )
    };
    Some(rule.make_finding(message, ctx.file, &stmt.span))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::builder::CatalogBuilder;
    use crate::parser::ir::*;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{catalog_from_sql, lint_ctx, located, normalized};

    fn orders_and_events_with_idx_customer_in_two_schemas() -> crate::catalog::Catalog {
        catalog_from_sql(
            "CREATE TABLE analytics.orders (id int, customer_id int);
             CREATE TABLE data.events (id int, customer_id int);
             CREATE INDEX idx_customer ON analytics.orders (customer_id);
             CREATE INDEX idx_customer ON data.events (customer_id);",
        )
    }

    #[test]
    fn test_drop_index_names_the_table_that_owns_it_in_its_schema() {
        let before = orders_and_events_with_idx_customer_in_two_schemas();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = normalized(parse_sql("DROP INDEX analytics.idx_customer;"));

        let findings = RuleId::Pgm002.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(
            findings[0].message,
            "DROP INDEX 'analytics.idx_customer' on existing table 'analytics.orders' \
             should use CONCURRENTLY to avoid holding an exclusive lock."
        );
    }

    fn orders_with_idx_orders_status() -> crate::catalog::Catalog {
        catalog_from_sql(
            "CREATE TABLE orders (id int, status text);
             CREATE INDEX idx_orders_status ON orders (status);",
        )
    }

    fn pgm002_lines(before: &crate::catalog::Catalog, sql: &str) -> Vec<usize> {
        let after = before.clone();
        lint_ctx!(ctx, before, &after, "migrations/003.sql");
        RuleId::Pgm002
            .check(&normalized(parse_sql(sql)), &ctx)
            .iter()
            .map(|finding| finding.start_line)
            .collect()
    }

    #[test]
    fn drop_of_an_index_renamed_earlier_in_the_unit_is_reported() {
        let before = orders_with_idx_orders_status();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = normalized(parse_sql(
            "ALTER INDEX idx_orders_status RENAME TO idx_orders_status_old;
             DROP INDEX idx_orders_status_old;",
        ));

        let findings = RuleId::Pgm002.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].start_line, 2);
        assert_eq!(
            findings[0].message,
            "DROP INDEX 'idx_orders_status_old' on existing table 'orders' \
             should use CONCURRENTLY to avoid holding an exclusive lock."
        );
    }

    #[test]
    fn drop_under_the_name_the_unit_renamed_away_is_not_reported() {
        let lines = pgm002_lines(
            &orders_with_idx_orders_status(),
            "ALTER INDEX idx_orders_status RENAME TO idx_orders_status_old;
             DROP INDEX IF EXISTS idx_orders_status;",
        );
        assert!(lines.is_empty(), "got {lines:?}");
    }

    #[test]
    fn second_drop_of_the_same_index_is_not_reported() {
        let lines = pgm002_lines(
            &orders_with_idx_orders_status(),
            "DROP INDEX idx_orders_status;
             DROP INDEX IF EXISTS idx_orders_status;",
        );
        assert_eq!(lines, [1]);
    }

    #[test]
    fn drop_of_an_index_the_unit_created_on_an_existing_table_is_reported() {
        let lines = pgm002_lines(
            &orders_with_idx_orders_status(),
            "CREATE INDEX CONCURRENTLY idx_orders_id ON orders (id);
             DROP INDEX idx_orders_id;",
        );
        assert_eq!(lines, [2]);
    }

    #[test]
    fn drop_of_an_index_on_a_table_renamed_earlier_in_the_unit_names_the_new_table() {
        let before = orders_with_idx_orders_status();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = normalized(parse_sql(
            "ALTER TABLE orders RENAME TO purchases;
             DROP INDEX idx_orders_status;",
        ));

        let findings = RuleId::Pgm002.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(
            findings[0].message,
            "DROP INDEX 'idx_orders_status' on existing table 'purchases' \
             should use CONCURRENTLY to avoid holding an exclusive lock."
        );
    }

    #[test]
    fn test_drop_index_unqualified_ignores_same_named_indexes_outside_the_default_schema() {
        let before = orders_and_events_with_idx_customer_in_two_schemas();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = normalized(parse_sql("DROP INDEX idx_customer;"));

        let findings = RuleId::Pgm002.check(&stmts, &ctx);
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn test_drop_index_qualified_by_user_reports_schema_in_message() {
        let before = CatalogBuilder::new()
            .table("myschema.orders", |t| {
                t.column("id", "integer", false).pk(&["id"]).index(
                    "idx_orders_status",
                    &["status"],
                    false,
                );
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = normalized(vec![located(IrNode::DropIndex(
            DropIndex::test(QualifiedName::qualified("myschema", "idx_orders_status"))
                .with_if_exists(false),
        ))]);

        let findings = RuleId::Pgm002.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert_eq!(
            findings[0].message,
            "DROP INDEX 'myschema.idx_orders_status' on existing table 'myschema.orders' \
             should use CONCURRENTLY to avoid holding an exclusive lock."
        );
    }

    #[test]
    fn test_drop_index_on_partitioned_table_qualified_by_user_reports_schema_in_message() {
        let before = CatalogBuilder::new()
            .table("myschema.orders", |t| {
                t.column("id", "integer", false)
                    .column("status", "text", false)
                    .index("idx_orders_status", &["status"], false)
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = normalized(vec![located(IrNode::DropIndex(
            DropIndex::test(QualifiedName::qualified("myschema", "idx_orders_status"))
                .with_if_exists(false),
        ))]);

        let findings = RuleId::Pgm002.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert_eq!(
            findings[0].message,
            "DROP INDEX 'myschema.idx_orders_status' on partitioned table 'myschema.orders' \
             will lock all partitions. CONCURRENTLY is not supported for partitioned parent \
             indexes."
        );
    }

    #[test]
    fn test_drop_index_unqualified_reports_bare_name_after_default_schema_applied() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false).pk(&["id"]).index(
                    "idx_orders_status",
                    &["status"],
                    false,
                );
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = normalized(vec![located(IrNode::DropIndex(
            DropIndex::test(QualifiedName::unqualified("idx_orders_status")).with_if_exists(false),
        ))]);

        let findings = RuleId::Pgm002.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert_eq!(
            findings[0].message,
            "DROP INDEX 'idx_orders_status' on existing table 'orders' should use \
             CONCURRENTLY to avoid holding an exclusive lock."
        );
    }

    #[test]
    fn test_drop_index_no_concurrent_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false).pk(&["id"]).index(
                    "idx_orders_status",
                    &["status"],
                    false,
                );
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = vec![located(IrNode::DropIndex(
            DropIndex::test(QualifiedName::unqualified("idx_orders_status")).with_if_exists(false),
        ))];

        let findings = RuleId::Pgm002.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_drop_index_on_partitioned_table_partition_message() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("status", "text", false)
                    .index("idx_orders_status", &["status"], false)
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = vec![located(IrNode::DropIndex(
            DropIndex::test(QualifiedName::unqualified("idx_orders_status")).with_if_exists(false),
        ))];

        let findings = RuleId::Pgm002.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_drop_only_index_on_partitioned_table_suppressed() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("status", "text", false)
                    .only_index("idx_orders_status", &["status"], false)
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = vec![located(IrNode::DropIndex(
            DropIndex::test(QualifiedName::unqualified("idx_orders_status")).with_if_exists(false),
        ))];

        let findings = RuleId::Pgm002.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "ON ONLY index on partitioned table should be safe to drop"
        );
    }

    #[test]
    fn test_drop_only_index_on_non_partitioned_table_fires() {
        // ON ONLY on a non-partitioned table is unusual but should still fire
        // the standard CONCURRENTLY message.
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("status", "text", false)
                    .only_index("idx_orders_status", &["status"], false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = vec![located(IrNode::DropIndex(
            DropIndex::test(QualifiedName::unqualified("idx_orders_status")).with_if_exists(false),
        ))];

        let findings = RuleId::Pgm002.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert!(
            findings[0].message.contains("CONCURRENTLY"),
            "Non-partitioned table should get standard CONCURRENTLY message"
        );
    }

    #[test]
    fn test_drop_index_after_attach_fires() {
        // ON ONLY index was created, then ALTER INDEX ATTACH flipped only to false.
        // Now dropping should fire the partition-specific message.
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("status", "text", false)
                    .index("idx_orders_status", &["status"], false) // only=false after attach
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/005.sql");

        let stmts = vec![located(IrNode::DropIndex(
            DropIndex::test(QualifiedName::unqualified("idx_orders_status")).with_if_exists(false),
        ))];

        let findings = RuleId::Pgm002.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert!(
            findings[0].message.contains("partitioned table"),
            "After ATTACH, should get partition-specific message"
        );
        assert!(
            findings[0]
                .message
                .contains("CONCURRENTLY is not supported"),
            "Should explain CONCURRENTLY not supported for partitioned indexes"
        );
    }

    #[test]
    fn test_drop_index_with_concurrent_no_finding() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false).pk(&["id"]).index(
                    "idx_orders_status",
                    &["status"],
                    false,
                );
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = vec![located(IrNode::DropIndex(
            DropIndex::test(QualifiedName::unqualified("idx_orders_status"))
                .with_concurrent(true)
                .with_if_exists(false),
        ))];

        let findings = RuleId::Pgm002.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }
}
