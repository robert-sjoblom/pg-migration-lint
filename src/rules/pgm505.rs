#![doc = include_str!("docs/pgm505.md")]

use crate::message::finding_message;
use std::collections::HashSet;

use crate::catalog::Catalog;
use crate::catalog::replay::map_with_index_and_state_before_if_needed;
use crate::names::RelationName;
use crate::parser::ir::{AlterTable, AlterTableAction, IrNode, Located};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "RENAME COLUMN on existing table";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm505.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Major;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let mut added_in_unit = ColumnsAddedInUnit::default();
    map_with_index_and_state_before_if_needed(
        ctx.catalog_before,
        statements,
        |node| matches!(node, IrNode::RenameColumn { .. }),
        |state_before, index, stmt| match &stmt.node {
            IrNode::AlterTable(alter_table) => {
                if let Some(table_name_before_unit) =
                    ctx.name_before_unit(index, alter_table.name.relation())
                {
                    added_in_unit.record(state_before, alter_table, table_name_before_unit);
                }
                None
            }
            IrNode::RenameColumn {
                table,
                old_name,
                new_name,
            } => {
                let renames_added_column = ctx
                    .name_before_unit(index, table.relation())
                    .is_some_and(|table_name_before_unit| {
                        added_in_unit.follow_rename(table_name_before_unit, old_name, new_name)
                    });
                if renames_added_column
                    || !ctx.table_before_unit(index, table.relation()).is_existing()
                {
                    return None;
                }
                let finding = rule.make_finding(
                    finding_message!(
                        "Renaming column '{old_name}' to '{new_name}' on existing table \
                         '{table}' will break queries referencing the old column name.",
                        old_name,
                        new_name,
                        table = table.display_name()
                    ),
                    ctx.file,
                    &stmt.span,
                );
                Some(ctx.with_unseen_table_note(table, finding))
            }
            _ => None,
        },
    )
    .into_iter()
    .flatten()
    .collect()
}

// No deployed code reads a column the unit added, so renaming it breaks
// nothing.
#[derive(Default)]
struct ColumnsAddedInUnit {
    by_table_name_before_unit: HashSet<(RelationName, String)>,
}

impl ColumnsAddedInUnit {
    // `ADD COLUMN IF NOT EXISTS` of a column the table has adds nothing, so
    // only a column absent from `state_before` counts as added.
    fn record(
        &mut self,
        state_before: &Catalog,
        alter_table: &AlterTable,
        table_name_before_unit: &RelationName,
    ) {
        for action in &alter_table.actions {
            match action {
                AlterTableAction::AddColumn(column) => {
                    let already_exists = state_before
                        .get_table(alter_table.name.relation())
                        .is_some_and(|state| state.get_column(&column.name).is_some());
                    if !already_exists {
                        self.by_table_name_before_unit
                            .insert((table_name_before_unit.clone(), column.name.clone()));
                    }
                }
                AlterTableAction::DropColumn { name } => {
                    self.by_table_name_before_unit
                        .remove(&(table_name_before_unit.clone(), name.clone()));
                }
                _ => {}
            }
        }
    }

    fn follow_rename(
        &mut self,
        table_name_before_unit: &RelationName,
        old_name: &str,
        new_name: &str,
    ) -> bool {
        let renames_added_column = self
            .by_table_name_before_unit
            .remove(&(table_name_before_unit.clone(), old_name.to_string()));
        if renames_added_column {
            self.by_table_name_before_unit
                .insert((table_name_before_unit.clone(), new_name.to_string()));
        }
        renames_added_column
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::builder::CatalogBuilder;
    use crate::parser::ir::*;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{lint_ctx, located};

    #[test]
    fn test_rename_column_on_existing_table_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("status", "text", true)
                    .pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::RenameColumn {
            table: QualifiedName::unqualified("orders"),
            old_name: "status".to_string(),
            new_name: "order_status".to_string(),
        })];

        let findings = RuleId::Pgm505.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_rename_column_on_new_table_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("order_status", "text", true)
                    .pk(&["id"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["orders"]);

        let stmts = vec![located(IrNode::RenameColumn {
            table: QualifiedName::unqualified("orders"),
            old_name: "status".to_string(),
            new_name: "order_status".to_string(),
        })];

        let findings = RuleId::Pgm505.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_each_rename_on_one_table_keeps_its_finding_through_dedup() {
        let mut findings = crate::rules::test_helpers::findings_for_change(
            RuleId::Pgm505,
            "CREATE TABLE orders (id bigint PRIMARY KEY, status text, note text);",
            "ALTER TABLE orders RENAME COLUMN status TO state;
             ALTER TABLE orders RENAME COLUMN note TO remark;",
        );
        crate::rules::dedup_findings(&mut findings);

        let messages: Vec<&str> = findings.iter().map(|f| f.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "Renaming column 'status' to 'state' on existing table 'orders' will break queries referencing the old column name.",
                "Renaming column 'note' to 'remark' on existing table 'orders' will break queries referencing the old column name.",
            ]
        );
    }

    #[test]
    fn test_suppressing_one_rename_leaves_every_other_rename_of_the_table_reported() {
        let change = "-- pgm-lint:suppress PGM505
ALTER TABLE orders RENAME COLUMN status TO state;
ALTER TABLE orders RENAME COLUMN note TO remark;
ALTER TABLE orders RENAME COLUMN total TO amount;";
        let mut findings = crate::rules::test_helpers::findings_for_change(
            RuleId::Pgm505,
            "CREATE TABLE orders (id bigint PRIMARY KEY, status text, note text, total numeric);",
            change,
        );
        let suppressions = crate::suppress::parse_suppressions(change);
        findings.retain(|f| !suppressions.is_suppressed(f.rule_id, f.start_line));
        crate::rules::dedup_findings(&mut findings);

        let reported: Vec<(usize, &str)> = findings
            .iter()
            .map(|f| (f.start_line, f.message.as_str()))
            .collect();
        assert_eq!(
            reported,
            [
                (
                    3,
                    "Renaming column 'note' to 'remark' on existing table 'orders' will break queries referencing the old column name."
                ),
                (
                    4,
                    "Renaming column 'total' to 'amount' on existing table 'orders' will break queries referencing the old column name."
                ),
            ]
        );
    }

    const ORDERS: &str = "CREATE TABLE orders (id bigint PRIMARY KEY, status text, amount integer);
         CREATE TABLE invoices (id bigint PRIMARY KEY, note text);";

    fn messages(change: &str) -> Vec<String> {
        crate::rules::test_helpers::messages_for_change(RuleId::Pgm505, ORDERS, change)
    }

    fn renaming(old_name: &str, new_name: &str, table: &str) -> String {
        format!(
            "Renaming column '{old_name}' to '{new_name}' on existing table '{table}' \
             will break queries referencing the old column name."
        )
    }

    #[test]
    fn test_rename_of_column_added_earlier_in_the_same_migration_no_finding() {
        let reported = messages(
            "ALTER TABLE orders ADD COLUMN note text;
             ALTER TABLE orders RENAME COLUMN note TO remark;",
        );
        assert_eq!(reported, [] as [String; 0]);
    }

    #[test]
    fn test_rename_of_column_added_earlier_in_the_same_migration_to_an_unseen_table_no_finding() {
        let reported = messages(
            "ALTER TABLE legacy ADD COLUMN note text;
             ALTER TABLE legacy RENAME COLUMN note TO remark;",
        );
        assert_eq!(reported, [] as [String; 0]);
    }

    #[test]
    fn test_rename_of_a_column_of_an_unseen_table_fires_with_the_unseen_table_note() {
        let reported = messages(
            "ALTER TABLE legacy ADD COLUMN note text;
             ALTER TABLE legacy RENAME COLUMN status TO state;",
        );
        assert_eq!(
            reported,
            [format!(
                "{} The linter has not seen 'legacy' created in the migration history: \
                 it assumes the table exists and knows nothing else about it.",
                renaming("status", "state", "legacy")
            )]
        );
    }

    #[test]
    fn test_rename_of_column_added_through_the_schema_qualified_table_name_no_finding() {
        let reported = messages(
            "ALTER TABLE public.orders ADD COLUMN note text;
             ALTER TABLE orders RENAME COLUMN note TO remark;",
        );
        assert_eq!(reported, [] as [String; 0]);
    }

    #[test]
    fn test_swap_of_a_new_column_into_the_dropped_columns_name_no_finding() {
        let reported = messages(
            "ALTER TABLE orders ADD COLUMN amount_new bigint;
             UPDATE orders SET amount_new = amount;
             ALTER TABLE orders DROP COLUMN amount;
             ALTER TABLE orders RENAME COLUMN amount_new TO amount;",
        );
        assert_eq!(reported, [] as [String; 0]);
    }

    #[test]
    fn test_second_rename_of_column_added_in_the_same_migration_no_finding() {
        let reported = messages(
            "ALTER TABLE orders ADD COLUMN note text;
             ALTER TABLE orders RENAME COLUMN note TO remark;
             ALTER TABLE orders RENAME COLUMN remark TO comment;",
        );
        assert_eq!(reported, [] as [String; 0]);
    }

    #[test]
    fn test_rename_of_column_added_in_an_earlier_migration_fires() {
        let reported = crate::rules::test_helpers::messages_for_change(
            RuleId::Pgm505,
            "CREATE TABLE orders (id bigint PRIMARY KEY);
             ALTER TABLE orders ADD COLUMN note text;",
            "ALTER TABLE orders RENAME COLUMN note TO remark;",
        );
        assert_eq!(reported, [renaming("note", "remark", "orders")]);
    }

    #[test]
    fn test_rename_of_column_added_by_an_earlier_changed_migration_fires() {
        use crate::input::TransactionMode;
        use crate::rules::test_helpers::{ChangedMigration, findings_per_changed_migration};

        let changed = |sql| ChangedMigration {
            sql,
            transaction_mode: TransactionMode::OneTransactionPerFile,
        };
        let findings = findings_per_changed_migration(
            &[RuleId::Pgm505],
            &[ORDERS],
            &[
                changed("ALTER TABLE orders ADD COLUMN note text;"),
                changed("ALTER TABLE orders RENAME COLUMN note TO remark;"),
            ],
        );

        let reported: Vec<Vec<&str>> = findings
            .iter()
            .map(|unit| unit.iter().map(|f| f.message.as_str()).collect())
            .collect();
        assert_eq!(
            reported,
            [vec![], vec![renaming("note", "remark", "orders").as_str()]]
        );
    }

    #[test]
    fn test_rename_before_a_column_of_the_old_name_is_added_fires() {
        let reported = messages(
            "ALTER TABLE orders RENAME COLUMN status TO state;
             ALTER TABLE orders ADD COLUMN status text;",
        );
        assert_eq!(reported, [renaming("status", "state", "orders")]);
    }

    #[test]
    fn test_rename_of_the_column_re_added_under_a_renamed_columns_old_name_no_second_finding() {
        let reported = messages(
            "ALTER TABLE orders RENAME COLUMN status TO state;
             ALTER TABLE orders ADD COLUMN status text;
             ALTER TABLE orders RENAME COLUMN status TO phase;",
        );
        assert_eq!(reported, [renaming("status", "state", "orders")]);
    }

    #[test]
    fn test_rename_of_column_whose_name_was_added_to_another_table_fires() {
        let reported = messages(
            "ALTER TABLE orders ADD COLUMN note text;
             ALTER TABLE invoices RENAME COLUMN note TO remark;",
        );
        assert_eq!(reported, [renaming("note", "remark", "invoices")]);
    }

    #[test]
    fn test_second_rename_of_a_pre_existing_column_fires() {
        let reported = messages(
            "ALTER TABLE orders RENAME COLUMN status TO state;
             ALTER TABLE orders RENAME COLUMN state TO phase;",
        );
        assert_eq!(
            reported,
            [
                renaming("status", "state", "orders"),
                renaming("state", "phase", "orders"),
            ]
        );
    }

    #[test]
    fn test_rename_after_add_column_if_not_exists_of_a_pre_existing_column_fires() {
        let reported = messages(
            "ALTER TABLE orders ADD COLUMN IF NOT EXISTS status text;
             ALTER TABLE orders RENAME COLUMN status TO state;",
        );
        assert_eq!(reported, [renaming("status", "state", "orders")]);
    }

    #[test]
    fn test_rename_of_a_column_renamed_onto_a_name_the_migration_added_and_dropped_fires() {
        let reported = messages(
            "ALTER TABLE orders ADD COLUMN note text;
             ALTER TABLE orders DROP COLUMN note;
             ALTER TABLE orders RENAME COLUMN status TO note;
             ALTER TABLE orders RENAME COLUMN note TO remark;",
        );
        assert_eq!(
            reported,
            [
                renaming("status", "note", "orders"),
                renaming("note", "remark", "orders"),
            ]
        );
    }

    #[test]
    fn test_rename_of_column_whose_name_was_added_to_the_same_table_name_in_another_schema_fires() {
        let reported = crate::rules::test_helpers::messages_for_change(
            RuleId::Pgm505,
            "CREATE TABLE orders (id bigint PRIMARY KEY);
             CREATE SCHEMA audit;
             CREATE TABLE audit.orders (id bigint PRIMARY KEY, note text);",
            "ALTER TABLE orders ADD COLUMN note text;
             ALTER TABLE audit.orders RENAME COLUMN note TO remark;",
        );
        assert_eq!(reported, [renaming("note", "remark", "audit.orders")]);
    }

    #[test]
    fn test_rename_of_column_added_dropped_and_added_again_in_the_same_migration_no_finding() {
        let reported = messages(
            "ALTER TABLE orders ADD COLUMN note text;
             ALTER TABLE orders DROP COLUMN note;
             ALTER TABLE orders ADD COLUMN note varchar;
             ALTER TABLE orders RENAME COLUMN note TO remark;",
        );
        assert_eq!(reported, [] as [String; 0]);
    }

    #[test]
    fn test_rename_of_each_column_added_by_one_alter_table_no_finding() {
        let reported = messages(
            "ALTER TABLE orders ADD COLUMN note text, ADD COLUMN memo text;
             ALTER TABLE orders RENAME COLUMN note TO remark;
             ALTER TABLE orders RENAME COLUMN memo TO comment;",
        );
        assert_eq!(reported, [] as [String; 0]);
    }

    #[test]
    fn test_rename_of_column_dropped_and_added_again_by_one_alter_table_fires() {
        let reported = messages(
            "ALTER TABLE orders DROP COLUMN amount, ADD COLUMN amount bigint;
             ALTER TABLE orders RENAME COLUMN amount TO total;",
        );
        assert_eq!(reported, [renaming("amount", "total", "orders")]);
    }
}
