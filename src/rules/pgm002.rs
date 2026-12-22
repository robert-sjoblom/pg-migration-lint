#![doc = include_str!("docs/pgm002.md")]

use crate::catalog::Catalog;
use crate::catalog::replay::map_with_index_and_state_before_if_needed;
use crate::message::finding_message;
use crate::parser::ir::{IrNode, Located};
use crate::rules::names_given_by_renames::NamesGivenByRenames;
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "Missing CONCURRENTLY on DROP INDEX";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm002.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Major;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    // Only a table whose name a rename takes or gives is followed, and an
    // index gets a name only from a statement that creates or renames an
    // index or a constraint.
    let unit_can_give_an_index_name_to_another_table = !ctx.tables_before_unit.is_empty()
        && statements.iter().any(|stmt| {
            matches!(
                stmt.node,
                IrNode::CreateIndex(_)
                    | IrNode::CreateTable(_)
                    | IrNode::AlterTable(_)
                    | IrNode::RenameIndex { .. }
            )
        })
        && statements.iter().any(|stmt| {
            matches!(&stmt.node, IrNode::DropIndex(di) if ctx
                .catalog_before
                .table_for_index(di.index_name.relation())
                .is_some_and(|table| ctx.follows_from_statement_to_statement(table)))
        });
    let names_given_by_renames = NamesGivenByRenames::of_unit(statements, ctx);
    map_with_index_and_state_before_if_needed(
        ctx.catalog_before,
        statements,
        |node| unit_can_give_an_index_name_to_another_table && matches!(node, IrNode::DropIndex(_)),
        |state_before_statement, index, stmt| {
            drop_index_finding(
                &rule,
                unit_can_give_an_index_name_to_another_table.then_some(state_before_statement),
                &names_given_by_renames,
                index,
                stmt,
                ctx,
            )
        },
    )
    .into_iter()
    .flatten()
    .collect()
}

fn drop_index_finding(
    rule: &impl Rule,
    replayed_state_before_statement: Option<&Catalog>,
    names_given_by_renames: &NamesGivenByRenames,
    statement_index: usize,
    stmt: &Located<IrNode>,
    ctx: &LintContext<'_>,
) -> Option<Finding> {
    let IrNode::DropIndex(ref di) = stmt.node else {
        return None;
    };
    if di.concurrent {
        return None;
    }

    let index_key = di.index_name.relation();
    let table_name_before_unit = ctx.catalog_before.table_for_index(index_key)?;

    // Any table whose name no rename takes or gives is judged as in a unit
    // without a rename, where the index is the one `catalog_before` has.
    let another_table_has_the_name_at_the_statement = replayed_state_before_statement
        .filter(|_| ctx.follows_from_statement_to_statement(table_name_before_unit))
        .and_then(|state| {
            let table_at_statement = state.table_for_index(index_key)?;
            (ctx.name_before_unit(statement_index, table_at_statement)
                != Some(table_name_before_unit))
            .then_some((state, table_at_statement))
        });
    let (table, display_name, idx_is_only) = match another_table_has_the_name_at_the_statement {
        Some((state, table_at_statement)) => (
            ctx.table_before_unit(statement_index, table_at_statement),
            state.get_table(table_at_statement).map_or_else(
                || table_at_statement.name.clone(),
                |table| table.display_name.clone(),
            ),
            state.get_index(index_key).is_some_and(|idx| idx.only),
        ),
        None => {
            const FIRST_STATEMENT: usize = 0;
            (
                ctx.table_before_unit(FIRST_STATEMENT, table_name_before_unit),
                names_given_by_renames.display_name_just_before(
                    statement_index,
                    table_name_before_unit,
                    ctx,
                ),
                ctx.catalog_before
                    .get_index(index_key)
                    .is_some_and(|idx| idx.only),
            )
        }
    };
    if !table.is_existing() {
        return None;
    }
    let is_partitioned = table.is_partitioned();

    if is_partitioned && idx_is_only {
        // Dropping an ON ONLY index touches only the parent's invalid stub,
        // so it is safe without CONCURRENTLY.
        return None;
    }

    let message = if is_partitioned {
        // PG does not support DROP INDEX CONCURRENTLY on a partitioned
        // parent's index, so the usual advice would not work here.
        finding_message!(
            "DROP INDEX '{index}' on partitioned table '{table}' will lock all \
             partitions. CONCURRENTLY is not supported for partitioned \
             parent indexes.",
            index = di.index_name.display_name(),
            table = display_name
        )
    } else {
        finding_message!(
            "DROP INDEX '{index}' on existing table '{table}' should use CONCURRENTLY \
             to avoid holding an exclusive lock.",
            index = di.index_name.display_name(),
            table = display_name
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
    fn test_drop_index_naming_a_constraint_index_and_a_plain_index_fires_for_each() {
        let history = "CREATE TABLE orders (id bigint PRIMARY KEY, status text);
                       CREATE INDEX orders_status_idx ON orders (status);";
        let change = "DROP INDEX orders_status_idx, orders_pkey;";
        let before = catalog_from_sql(history);
        let after = catalog_from_sql(&format!("{history}\n{change}"));
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let messages: Vec<String> = RuleId::Pgm002
            .check(&normalized(parse_sql(change)), &ctx)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect();
        assert_eq!(
            messages,
            [
                "DROP INDEX 'orders_status_idx' on existing table 'orders' should use \
                 CONCURRENTLY to avoid holding an exclusive lock.",
                "DROP INDEX 'orders_pkey' on existing table 'orders' should use \
                 CONCURRENTLY to avoid holding an exclusive lock.",
            ]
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
            findings[0].message.as_str().contains("CONCURRENTLY"),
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
            findings[0].message.as_str().contains("partitioned table"),
            "After ATTACH, should get partition-specific message"
        );
        assert!(
            findings[0]
                .message
                .as_str()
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
