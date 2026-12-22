#![doc = include_str!("docs/pgm504.md")]

use crate::message::finding_message;
use std::collections::HashMap;

use crate::catalog::Catalog;
use crate::catalog::replay::map_with_index_and_state_before_if_needed;
use crate::names::RelationName;
use crate::parser::ir::{AlterTableAction, IrNode, Located, TransactionControl};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "RENAME TABLE on existing table";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm504.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Major;

struct ReportedRename<'s> {
    old_name: &'s RelationName,
    statement_index: usize,
    finding: Finding,
}

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let renames_a_table = statements
        .iter()
        .any(|stmt| matches!(stmt.node, IrNode::RenameTable { .. }));
    if !renames_a_table {
        return Vec::new();
    }
    // Replay does not undo what a ROLLBACK undoes (#371), so in such a unit
    // it cannot show that the old name has a relation again at the end.
    let replay_shows_the_names_held = !statements.iter().any(|stmt| {
        matches!(
            stmt.node,
            IrNode::TransactionControl(TransactionControl::Rollback)
        )
    });
    let mut names_given = NamesGivenByTheUnit::default();

    // Whether the table is an unseen one is judged just before the
    // statement: in a swap, a later statement gives the old table's name to
    // its replacement.
    let reported_renames = map_with_index_and_state_before_if_needed(
        ctx.catalog_before,
        statements,
        |node| matches!(node, IrNode::RenameTable { .. }),
        |state, index, stmt| {
            let reported = reported_rename(&rule, state, index, stmt, ctx);
            names_given.follow(&stmt.node, index, reported.is_some(), state, ctx);
            reported
        },
    );

    // Whatever reads the old name finds the relation a later statement
    // gives it to: the swap pattern.
    reported_renames
        .into_iter()
        .flatten()
        .filter(|rename| {
            !(replay_shows_the_names_held
                && names_given.holds_since_after(rename.old_name, rename.statement_index))
        })
        .map(|rename| rename.finding)
        .collect()
}

fn reported_rename<'s>(
    rule: &impl Rule,
    state_before: &Catalog,
    statement_index: usize,
    stmt: &'s Located<IrNode>,
    ctx: &LintContext<'_>,
) -> Option<ReportedRename<'s>> {
    let IrNode::RenameTable { name, new_name, .. } = &stmt.node else {
        return None;
    };
    let table_key = name.relation();
    let is_unseen = ctx.is_unseen_table_before(state_before, table_key);

    if !(is_unseen
        || ctx
            .table_before_unit(statement_index, table_key)
            .is_existing())
    {
        return None;
    }

    let finding = rule.make_finding(
        finding_message!(
            "Renaming existing table '{table}' to '{new_name}' will break all \
             queries, views, and functions referencing the old name.",
            table = name.display_name(),
            new_name
        ),
        ctx.file,
        &stmt.span,
    );
    Some(ReportedRename {
        old_name: table_key,
        statement_index,
        finding: if is_unseen {
            finding.with_unseen_table_note(&name.display_name())
        } else {
            finding
        },
    })
}

#[derive(Default)]
struct NamesGivenByTheUnit {
    given_at_statement: HashMap<RelationName, usize>,
    a_given_name_can_be_a_partition: bool,
}

impl NamesGivenByTheUnit {
    fn holds_since_after(&self, name: &RelationName, statement_index: usize) -> bool {
        self.given_at_statement
            .get(name)
            .is_some_and(|given_at| *given_at > statement_index)
    }

    fn follow(
        &mut self,
        node: &IrNode,
        statement_index: usize,
        is_a_reported_rename: bool,
        state_before: &Catalog,
        ctx: &LintContext<'_>,
    ) {
        match node {
            // Not judged against the catalog: after the rename away the
            // name is free, so `IF NOT EXISTS` creates the table too.
            IrNode::CreateTable(ct) => {
                if ct.partition_of.is_some() {
                    self.a_given_name_can_be_a_partition = true;
                }
                self.give(ct.name.relation().clone(), statement_index)
            }
            IrNode::CreateTableAs {
                name,
                temporary: false,
                ..
            } => self.give(name.relation().clone(), statement_index),
            IrNode::RenameTable {
                name,
                new_name,
                if_exists,
            } => {
                let renamed = name.relation();
                // A reported rename is this rule's finding for the name
                // that goes away with it. A drop gets none from this rule,
                // and PGM201 can be off, so only a drop ends the exemption
                // of the rename that first freed the name.
                if !is_a_reported_rename {
                    self.given_at_statement.remove(renamed);
                }
                let given = renamed.in_same_schema(new_name);
                let postgres_renames_a_table = !state_before.has_relation_named(&given)
                    && is_a_table(renamed, *if_exists, state_before, ctx);
                if postgres_renames_a_table {
                    if state_before
                        .get_table(renamed)
                        .is_some_and(|table| table.parent_table.is_some())
                    {
                        self.a_given_name_can_be_a_partition = true;
                    }
                    self.give(given, statement_index);
                }
            }
            IrNode::AlterTable(alter_table) => {
                if alter_table
                    .actions
                    .iter()
                    .any(|action| matches!(action, AlterTableAction::AttachPartition { .. }))
                {
                    self.a_given_name_can_be_a_partition = true;
                }
            }
            IrNode::DropTable(drop_table) => {
                let dropped = drop_table.name.relation();
                self.given_at_statement.remove(dropped);
                // Kept off the path of a file with thousands of drops: the
                // walk visits every given name.
                if self.a_given_name_can_be_a_partition {
                    self.given_at_statement
                        .retain(|name, _| !is_partition_under(name, dropped, state_before));
                }
            }
            // Without CASCADE PostgreSQL drops only an empty schema, so no
            // given name is in it.
            IrNode::DropSchema(drop_schema) if drop_schema.cascade => self
                .given_at_statement
                .retain(|name, _| name.schema != drop_schema.schema_name),
            _ => {}
        }
    }

    fn give(&mut self, name: RelationName, statement_index: usize) {
        self.given_at_statement.insert(name, statement_index);
    }
}

fn is_a_table(
    name: &RelationName,
    if_exists: bool,
    state: &Catalog,
    ctx: &LintContext<'_>,
) -> bool {
    if state.has_table(name) {
        return true;
    }
    // Replay holds no table for either of these, so it cannot show that the
    // relation is still there. Without `IF EXISTS` PostgreSQL rejects the
    // rename of a relation that is gone, and with it the migration.
    !if_exists && (ctx.is_unseen_table_before(state, name) || state.is_made_from_a_query(name))
}

fn is_partition_under(name: &RelationName, ancestor: &RelationName, state: &Catalog) -> bool {
    let mut parent = state.get_table(name).and_then(|t| t.parent_table.as_ref());
    while let Some(table) = parent {
        if table == ancestor {
            return true;
        }
        parent = state.get_table(table).and_then(|t| t.parent_table.as_ref());
    }
    false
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
        ChangedMigration, catalog_from_sql, findings_per_changed_migration, lint_ctx, located,
        messages_for_change as messages_for_change_through_the_pipeline, normalized,
    };
    use rstest::rstest;

    #[test]
    fn test_rename_existing_table_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("status", "text", true)
                    .pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::RenameTable {
            name: QualifiedName::unqualified("orders"),
            new_name: "orders_archive".to_string(),
            if_exists: false,
        })];

        let findings = RuleId::Pgm504.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_rename_fires_when_the_history_never_creates_the_table() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::RenameTable {
            name: QualifiedName::unqualified("temp_table"),
            new_name: "real_table".to_string(),
            if_exists: false,
        })];

        let findings = RuleId::Pgm504.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_rename_with_replacement_table_no_finding() {
        // Pattern: rename orders -> orders_old, then CREATE TABLE orders.
        // The old name is re-created, so existing queries still work.
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located(IrNode::RenameTable {
                name: QualifiedName::unqualified("orders"),
                new_name: "orders_old".to_string(),
                if_exists: false,
            }),
            located(IrNode::CreateTable(
                CreateTable::test(QualifiedName::unqualified("orders")).with_columns(vec![
                    ColumnDef::test("id", "integer")
                        .with_nullable(false)
                        .with_inline_pk(),
                ]),
            )),
        ];

        let findings = RuleId::Pgm504.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "Expected no findings for replacement pattern, got: {:?}",
            findings.iter().map(|f| &f.message).collect::<Vec<_>>(),
        );
    }

    #[rstest]
    #[case::create_table("CREATE TABLE orders (id bigint PRIMARY KEY);")]
    #[case::create_table_as("CREATE TABLE orders AS SELECT * FROM orders_old;")]
    #[case::create_materialized_view(
        "CREATE MATERIALIZED VIEW orders AS SELECT * FROM orders_old;"
    )]
    fn test_rename_with_a_replacement_the_change_creates_no_finding(#[case] replacement: &str) {
        let messages = messages_for_change_through_the_pipeline(
            RuleId::Pgm504,
            "CREATE TABLE orders (id bigint PRIMARY KEY);",
            &format!("ALTER TABLE orders RENAME TO orders_old;\n{replacement}"),
        );
        assert_eq!(messages, [] as [String; 0]);
    }

    fn messages_for_change(history: &str, change: &str) -> Vec<String> {
        let before = catalog_from_sql(history);
        let after = catalog_from_sql(&format!("{history}\n{change}"));
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");
        RuleId::Pgm504
            .check(&normalized(parse_sql(change)), &ctx)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect()
    }

    #[rstest]
    #[case::onto_a_table("purchases")]
    #[case::onto_an_index("purchases_pkey")]
    #[case::onto_its_own_name("orders")]
    fn test_rename_onto_a_taken_name_fires(#[case] new_name: &str) {
        let messages = messages_for_change(
            "CREATE TABLE orders (id int PRIMARY KEY);
             CREATE TABLE purchases (id int PRIMARY KEY);",
            &format!("ALTER TABLE orders RENAME TO {new_name};"),
        );
        assert_eq!(
            messages,
            [format!(
                "Renaming existing table 'orders' to '{new_name}' will break all \
                 queries, views, and functions referencing the old name."
            )]
        );
    }

    #[test]
    fn test_rename_onto_a_name_freed_earlier_in_the_unit_fires() {
        let messages = messages_for_change(
            "CREATE TABLE orders (id int PRIMARY KEY);
             CREATE TABLE purchases (id int PRIMARY KEY);",
            "DROP TABLE purchases;
             ALTER TABLE orders RENAME TO purchases;",
        );
        assert_eq!(messages.len(), 1, "got {messages:?}");
    }

    #[test]
    fn test_rename_onto_a_name_taken_earlier_in_the_unit_fires() {
        let messages = messages_for_change(
            "CREATE TABLE orders (id int PRIMARY KEY);",
            "CREATE TABLE purchases (id int PRIMARY KEY);
             ALTER TABLE orders RENAME TO purchases;",
        );
        assert_eq!(
            messages,
            [
                "Renaming existing table 'orders' to 'purchases' will break all \
              queries, views, and functions referencing the old name."
            ]
        );
    }

    #[test]
    fn test_rename_away_before_a_rename_of_a_new_table_onto_the_old_name_no_finding() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .table("orders_new", |t| {
                t.column("id", "bigint", false).pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql", created: ["orders_new"]);

        let stmts = vec![
            located(IrNode::RenameTable {
                name: QualifiedName::unqualified("orders"),
                new_name: "orders_old".to_string(),
                if_exists: false,
            }),
            located(IrNode::RenameTable {
                name: QualifiedName::unqualified("orders_new"),
                new_name: "orders".to_string(),
                if_exists: false,
            }),
        ];

        let findings = RuleId::Pgm504.check(&stmts, &ctx);
        assert!(findings.is_empty(), "{findings:?}");
    }

    const ORDERS: &str = "CREATE TABLE orders (id bigint PRIMARY KEY);";
    const ORDERS_NEW: &str = "CREATE TABLE orders_new (id bigint PRIMARY KEY);";
    const AUDIT_ORDERS_NEW: &str =
        "CREATE SCHEMA audit; CREATE TABLE audit.orders_new (id bigint);";

    fn renames_reported_in_mode(
        history: &[&str],
        changes: &[&str],
        transaction_mode: TransactionMode,
    ) -> Vec<(usize, String)> {
        let changes: Vec<ChangedMigration<'_>> = changes
            .iter()
            .map(|sql| ChangedMigration {
                sql,
                transaction_mode,
            })
            .collect();
        findings_per_changed_migration(&[RuleId::Pgm504], history, &changes)
            .into_iter()
            .flatten()
            .map(|finding| {
                let renamed = finding
                    .message
                    .as_str()
                    .split('\'')
                    .nth(1)
                    .unwrap_or_default();
                (finding.start_line, renamed.to_string())
            })
            .collect()
    }

    fn renames_reported(history: &[&str], changes: &[&str]) -> Vec<(usize, String)> {
        renames_reported_in_mode(history, changes, TransactionMode::OneTransactionPerFile)
    }

    fn renamed(line: usize, table: &str) -> (usize, String) {
        (line, table.to_string())
    }

    fn all_renamed(lines_and_tables: &[(usize, &str)]) -> Vec<(usize, String)> {
        lines_and_tables
            .iter()
            .map(|(line, table)| renamed(*line, table))
            .collect()
    }

    #[test]
    fn test_swap_by_two_renames_with_a_replacement_the_file_creates_no_finding() {
        assert_eq!(
            renames_reported(
                &[ORDERS],
                &["CREATE TABLE orders_new (id bigint PRIMARY KEY);
                   ALTER TABLE orders RENAME TO orders_old;
                   ALTER TABLE orders_new RENAME TO orders;"]
            ),
            []
        );
    }

    #[test]
    fn test_swap_by_two_renames_with_a_replacement_an_earlier_changed_file_created_no_finding() {
        assert_eq!(
            renames_reported(
                &[ORDERS],
                &[
                    ORDERS_NEW,
                    "ALTER TABLE orders RENAME TO orders_old;
                     ALTER TABLE orders_new RENAME TO orders;"
                ]
            ),
            []
        );
    }

    #[test]
    fn test_swap_by_two_renames_with_an_existing_replacement_fires_on_the_replacements_rename_only()
    {
        let messages = messages_for_change_through_the_pipeline(
            RuleId::Pgm504,
            &format!("{ORDERS}\n{ORDERS_NEW}"),
            "ALTER TABLE orders RENAME TO orders_old;
             ALTER TABLE orders_new RENAME TO orders;",
        );
        assert_eq!(
            messages,
            [
                "Renaming existing table 'orders_new' to 'orders' will break all \
              queries, views, and functions referencing the old name."
            ]
        );
    }

    #[test]
    fn test_swap_by_two_renames_of_unseen_tables_fires_on_the_replacements_rename_only() {
        let messages = messages_for_change_through_the_pipeline(
            RuleId::Pgm504,
            "CREATE TABLE unrelated (id bigint);",
            "ALTER TABLE legacy RENAME TO legacy_old;
             ALTER TABLE legacy_new RENAME TO legacy;",
        );
        assert_eq!(
            messages,
            [
                "Renaming existing table 'legacy_new' to 'legacy' will break all \
              queries, views, and functions referencing the old name. \
              The linter has not seen 'legacy_new' created in the migration history: \
              it assumes the table exists and knows nothing else about it."
            ]
        );
    }

    #[test]
    fn test_swap_by_two_renames_with_a_replacement_made_from_a_query_no_finding() {
        assert_eq!(
            renames_reported(
                &[ORDERS],
                &["CREATE TABLE orders_new AS SELECT * FROM orders;
                   ALTER TABLE orders RENAME TO orders_old;
                   ALTER TABLE orders_new RENAME TO orders;"]
            ),
            []
        );
    }

    #[rstest]
    #[case::onto_the_old_name_while_the_renamed_table_still_has_it(
        "CREATE TABLE purchases (id bigint);
         ALTER TABLE orders RENAME TO purchases;
         ALTER TABLE orders_new RENAME TO orders;",
        &[(2, "orders"), (3, "orders_new")]
    )]
    #[case::written_before_the_rename_away(
        "ALTER TABLE orders_new RENAME TO orders;
         ALTER TABLE orders RENAME TO orders_old;",
        &[(1, "orders_new"), (2, "orders")]
    )]
    #[case::of_a_table_dropped_earlier_in_the_file(
        "DROP TABLE orders_new;
         ALTER TABLE orders RENAME TO orders_old;
         ALTER TABLE orders_new RENAME TO orders;",
        &[(2, "orders"), (3, "orders_new")]
    )]
    #[case::of_a_table_renamed_away_earlier_in_the_file(
        "ALTER TABLE orders_new RENAME TO staging;
         ALTER TABLE orders RENAME TO orders_old;
         ALTER TABLE orders_new RENAME TO orders;",
        &[(1, "orders_new"), (2, "orders")]
    )]
    #[case::of_a_table_in_another_schema(
        "ALTER TABLE orders RENAME TO orders_old;
         ALTER TABLE audit.orders_new RENAME TO orders;",
        &[(1, "orders"), (2, "audit.orders_new")]
    )]
    #[case::onto_another_name(
        "ALTER TABLE orders RENAME TO orders_old;
         ALTER TABLE orders_new RENAME TO orders_v2;",
        &[(1, "orders"), (2, "orders_new")]
    )]
    fn test_rename_away_fires_when_the_later_rename_does_not_give_its_old_name_to_a_table(
        #[case] change: &str,
        #[case] reported: &[(usize, &str)],
    ) {
        assert_eq!(
            renames_reported(&[ORDERS, ORDERS_NEW, AUDIT_ORDERS_NEW], &[change]),
            all_renamed(reported)
        );
    }

    #[rstest]
    #[case::created_under_it_and_renamed_away(
        "ALTER TABLE orders RENAME TO orders_old;
         CREATE TABLE orders (id bigint);
         ALTER TABLE orders RENAME TO orders_v3;",
        &[(1, "orders")]
    )]
    #[case::created_under_it_and_dropped(
        "ALTER TABLE orders RENAME TO orders_old;
         CREATE TABLE orders (id bigint);
         DROP TABLE orders;",
        &[(1, "orders")]
    )]
    #[case::made_from_a_query_under_it_and_dropped(
        "ALTER TABLE orders RENAME TO orders_old;
         CREATE TABLE orders AS SELECT 1 AS id;
         DROP TABLE orders;",
        &[(1, "orders")]
    )]
    #[case::renamed_onto_it_and_renamed_away(
        "CREATE TABLE fresh (id bigint);
         ALTER TABLE orders RENAME TO orders_old;
         ALTER TABLE fresh RENAME TO orders;
         ALTER TABLE orders RENAME TO orders_v3;",
        &[(2, "orders")]
    )]
    #[case::renamed_onto_it_and_dropped(
        "CREATE TABLE fresh (id bigint);
         ALTER TABLE orders RENAME TO orders_old;
         ALTER TABLE fresh RENAME TO orders;
         DROP TABLE orders;",
        &[(2, "orders")]
    )]
    #[case::created_under_it_as_a_partition_and_dropped_with_its_parent(
        "ALTER TABLE orders RENAME TO orders_old;
         CREATE TABLE by_id (id bigint) PARTITION BY RANGE (id);
         CREATE TABLE orders PARTITION OF by_id FOR VALUES FROM (0) TO (10);
         DROP TABLE by_id;",
        &[(1, "orders")]
    )]
    #[case::created_under_it_and_dropped_with_its_schema(
        "ALTER TABLE audit.orders_new RENAME TO orders_old;
         CREATE TABLE audit.orders_new (id bigint);
         DROP SCHEMA audit CASCADE;",
        &[(1, "audit.orders_new")]
    )]
    #[case::created_under_it_as_a_partition_and_dropped_with_its_parents_parent(
        "ALTER TABLE orders RENAME TO orders_old;
         CREATE TABLE by_id (id bigint, at date) PARTITION BY RANGE (id);
         CREATE TABLE low_ids PARTITION OF by_id FOR VALUES FROM (0) TO (10)
             PARTITION BY RANGE (at);
         CREATE TABLE orders PARTITION OF low_ids FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
         DROP TABLE by_id;",
        &[(1, "orders")]
    )]
    #[case::attached_as_a_partition_and_dropped_with_its_parent(
        "ALTER TABLE orders RENAME TO orders_old;
         CREATE TABLE by_id (id bigint) PARTITION BY RANGE (id);
         CREATE TABLE orders (id bigint);
         ALTER TABLE by_id ATTACH PARTITION orders FOR VALUES FROM (0) TO (10);
         DROP TABLE by_id;",
        &[(1, "orders")]
    )]
    #[case::a_partition_renamed_onto_it_and_dropped_with_its_parent(
        "CREATE TABLE by_id (id bigint) PARTITION BY RANGE (id);
         CREATE TABLE low_ids PARTITION OF by_id FOR VALUES FROM (0) TO (10);
         ALTER TABLE orders RENAME TO orders_old;
         ALTER TABLE low_ids RENAME TO orders;
         DROP TABLE by_id;",
        &[(3, "orders")]
    )]
    #[case::created_under_it_before_a_drop_of_its_schema_without_cascade(
        "ALTER TABLE audit.orders_new RENAME TO orders_old;
         CREATE TABLE audit.orders_new (id bigint);
         DROP SCHEMA audit;",
        &[]
    )]
    #[case::created_under_it_before_another_table_is_dropped(
        "ALTER TABLE orders RENAME TO orders_old;
         CREATE TABLE orders (id bigint);
         DROP TABLE orders_old;",
        &[]
    )]
    #[case::created_under_it_dropped_and_created_again(
        "ALTER TABLE orders RENAME TO orders_old;
         CREATE TABLE orders (id bigint);
         DROP TABLE orders;
         CREATE TABLE orders (id bigint PRIMARY KEY);",
        &[]
    )]
    fn test_rename_away_fires_unless_a_relation_still_has_its_old_name_after_the_file(
        #[case] change: &str,
        #[case] reported: &[(usize, &str)],
    ) {
        assert_eq!(
            renames_reported(&[ORDERS, AUDIT_ORDERS_NEW], &[change]),
            all_renamed(reported)
        );
    }

    #[test]
    fn test_rename_away_fires_when_a_partition_of_an_earlier_migration_takes_its_old_name_and_is_dropped_with_its_parent()
     {
        assert_eq!(
            renames_reported(
                &[
                    ORDERS,
                    "CREATE TABLE by_id (id bigint) PARTITION BY RANGE (id);
                     CREATE TABLE low_ids PARTITION OF by_id FOR VALUES FROM (0) TO (10);"
                ],
                &["ALTER TABLE orders RENAME TO orders_old;
                   ALTER TABLE low_ids RENAME TO orders;
                   DROP TABLE by_id;"]
            ),
            [renamed(1, "orders"), renamed(2, "low_ids")]
        );
    }

    #[test]
    fn test_existing_replacement_renamed_away_again_fires_on_its_two_renames_and_not_on_the_rename_away()
     {
        assert_eq!(
            renames_reported(
                &[ORDERS, ORDERS_NEW],
                &["ALTER TABLE orders RENAME TO orders_old;
                   ALTER TABLE orders_new RENAME TO orders;
                   ALTER TABLE orders RENAME TO orders_v3;"]
            ),
            [renamed(2, "orders_new"), renamed(3, "orders")]
        );
    }

    #[test]
    fn test_existing_replacement_dropped_again_fires_on_the_rename_away_too() {
        assert_eq!(
            renames_reported(
                &[ORDERS, ORDERS_NEW],
                &["ALTER TABLE orders RENAME TO orders_old;
                   ALTER TABLE orders_new RENAME TO orders;
                   DROP TABLE orders;"]
            ),
            [renamed(1, "orders"), renamed(2, "orders_new")]
        );
    }

    #[rstest]
    #[case::dropped_by_an_earlier_migration(
        &[ORDERS, ORDERS_NEW, "DROP TABLE orders_new;"],
        "ALTER TABLE orders RENAME TO orders_old;
         ALTER TABLE IF EXISTS orders_new RENAME TO orders;",
        &[(1, "orders")]
    )]
    #[case::renamed_away_by_an_earlier_migration(
        &[ORDERS, ORDERS_NEW, "ALTER TABLE orders_new RENAME TO staging;"],
        "ALTER TABLE orders RENAME TO orders_old;
         ALTER TABLE IF EXISTS orders_new RENAME TO orders;",
        &[(1, "orders")]
    )]
    #[case::made_from_a_query_by_an_earlier_migration(
        &[ORDERS, "CREATE TABLE orders_new AS SELECT 1 AS id;"],
        "ALTER TABLE orders RENAME TO orders_old;
         ALTER TABLE IF EXISTS orders_new RENAME TO orders;",
        &[(1, "orders")]
    )]
    #[case::unseen(
        &[ORDERS],
        "ALTER TABLE orders RENAME TO orders_old;
         ALTER TABLE IF EXISTS orders_new RENAME TO orders;",
        &[(1, "orders"), (2, "orders_new")]
    )]
    fn test_rename_away_fires_when_the_later_rename_has_if_exists_and_replay_holds_no_table_for_its_source(
        #[case] history: &[&str],
        #[case] change: &str,
        #[case] reported: &[(usize, &str)],
    ) {
        assert_eq!(renames_reported(history, &[change]), all_renamed(reported));
    }

    #[test]
    fn test_swap_by_a_later_rename_with_if_exists_of_a_table_replay_holds_no_finding() {
        assert_eq!(
            renames_reported(
                &[ORDERS],
                &["CREATE TABLE orders_new (id bigint PRIMARY KEY);
                   ALTER TABLE IF EXISTS orders RENAME TO orders_old;
                   ALTER TABLE IF EXISTS orders_new RENAME TO orders;"]
            ),
            []
        );
    }

    #[test]
    fn test_swap_with_a_replacement_an_earlier_migration_made_from_a_query_no_finding() {
        assert_eq!(
            renames_reported(
                &[ORDERS, "CREATE TABLE orders_new AS SELECT 1 AS id;"],
                &["ALTER TABLE orders RENAME TO orders_old;
                   ALTER TABLE orders_new RENAME TO orders;"]
            ),
            []
        );
    }

    #[test]
    fn test_swap_with_a_replacement_made_from_a_query_and_renamed_once_before_no_finding() {
        assert_eq!(
            renames_reported(
                &[ORDERS],
                &["CREATE TABLE staging AS SELECT 1 AS id;
                   ALTER TABLE staging RENAME TO orders_new;
                   ALTER TABLE orders RENAME TO orders_old;
                   ALTER TABLE orders_new RENAME TO orders;"]
            ),
            []
        );
    }

    #[rstest]
    #[case::a_table_the_file_created_and_dropped(
        "CREATE TABLE fresh (id bigint);
         DROP TABLE fresh;",
        "fresh"
    )]
    #[case::a_table_the_file_created_and_renamed_away(
        "CREATE TABLE fresh (id bigint);
         ALTER TABLE fresh RENAME TO fresher;",
        "fresh"
    )]
    #[case::a_relation_the_file_made_from_a_query_and_dropped(
        "CREATE TABLE fresh AS SELECT 1 AS id;
         DROP TABLE fresh;",
        "fresh"
    )]
    #[case::a_relation_the_file_made_from_a_query_and_renamed_away(
        "CREATE TABLE fresh AS SELECT 1 AS id;
         ALTER TABLE fresh RENAME TO fresher;",
        "fresh"
    )]
    #[case::a_temporary_table("CREATE TEMPORARY TABLE fresh (id bigint);", "fresh")]
    #[case::a_temporary_table_made_from_a_query(
        "CREATE TEMPORARY TABLE fresh AS SELECT 1 AS id;",
        "fresh"
    )]
    #[case::a_temporary_table_selected_into("SELECT 1 AS id INTO TEMPORARY fresh;", "fresh")]
    #[case::a_view_of_an_earlier_migration("", "orders_view")]
    #[case::a_sequence_of_an_earlier_migration("", "orders_seq")]
    #[case::an_index("", "orders_new_pkey")]
    fn test_rename_away_fires_when_the_later_rename_onto_its_old_name_is_of(
        #[case] statements_before_the_swap: &str,
        #[case] renamed_onto_the_old_name: &str,
    ) {
        let tables_reported: Vec<String> = renames_reported(
            &[
                ORDERS,
                ORDERS_NEW,
                "CREATE VIEW orders_view AS SELECT 1 AS id;",
                "CREATE SEQUENCE orders_seq;",
            ],
            &[&format!(
                "{statements_before_the_swap}
                 ALTER TABLE orders RENAME TO orders_old;
                 ALTER TABLE {renamed_onto_the_old_name} RENAME TO orders;"
            )],
        )
        .into_iter()
        .map(|(_, table)| table)
        .collect();
        assert_eq!(tables_reported, ["orders"]);
    }

    #[rstest]
    #[case::create_temporary_table_as("CREATE TEMPORARY TABLE orders AS SELECT 1 AS id;")]
    #[case::select_into_temporary("SELECT 1 AS id INTO TEMPORARY orders;")]
    #[case::create_temporary_table("CREATE TEMPORARY TABLE orders (id bigint);")]
    fn test_rename_away_fires_when_only_a_temporary_table_takes_its_old_name(
        #[case] temporary_table: &str,
    ) {
        assert_eq!(
            renames_reported(
                &[ORDERS],
                &[&format!(
                    "ALTER TABLE orders RENAME TO orders_old;
                     {temporary_table}"
                )]
            ),
            [renamed(1, "orders")]
        );
    }

    #[test]
    fn test_rotation_of_two_existing_tables_through_a_third_name_fires_on_the_last_rename_only() {
        assert_eq!(
            renames_reported(
                &[ORDERS, ORDERS_NEW],
                &["ALTER TABLE orders RENAME TO orders_tmp;
                   ALTER TABLE orders_new RENAME TO orders;
                   ALTER TABLE orders_tmp RENAME TO orders_new;"]
            ),
            [renamed(3, "orders_tmp")]
        );
    }

    #[test]
    fn test_rename_and_rename_back_fires_on_the_rename_back_only() {
        assert_eq!(
            renames_reported(
                &[ORDERS],
                &["ALTER TABLE orders RENAME TO orders_tmp;
                   ALTER TABLE orders_tmp RENAME TO orders;"]
            ),
            [renamed(2, "orders_tmp")]
        );
    }

    #[rstest]
    fn test_swap_split_over_two_transactions_no_finding_as_in_one_transaction(
        #[values(
            "ALTER TABLE orders_new RENAME TO orders;",
            "CREATE TABLE orders (id bigint PRIMARY KEY);"
        )]
        replacement: &str,
        #[values(
            TransactionMode::OneTransactionPerFile,
            TransactionMode::OneQueryPerFile,
            TransactionMode::OneStatementAtATime
        )]
        transaction_mode: TransactionMode,
    ) {
        assert_eq!(
            renames_reported_in_mode(
                &[ORDERS],
                &[
                    ORDERS_NEW,
                    &format!(
                        "BEGIN;
                         ALTER TABLE orders RENAME TO orders_old;
                         COMMIT;
                         BEGIN;
                         {replacement}
                         COMMIT;"
                    )
                ],
                transaction_mode
            ),
            []
        );
    }

    #[rstest]
    #[case::the_swap(
        "BEGIN;
         ALTER TABLE orders RENAME TO orders_old;
         ALTER TABLE orders_new RENAME TO orders;
         ROLLBACK;"
    )]
    #[case::only_the_rename_onto_the_old_name(
        "BEGIN;
         ALTER TABLE orders RENAME TO orders_old;
         COMMIT;
         BEGIN;
         ALTER TABLE orders_new RENAME TO orders;
         ROLLBACK;"
    )]
    fn test_rename_away_fires_in_a_file_that_rolls_back(#[case] change: &str) {
        assert_eq!(
            renames_reported(&[ORDERS], &[ORDERS_NEW, change]),
            [renamed(2, "orders")]
        );
    }
}
