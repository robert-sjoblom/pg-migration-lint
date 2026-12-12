//! Shared helper for rules that inspect `DROP COLUMN` effects on constraints/indexes.
//!
//! Used by PGM010, PGM011, PGM012, and PGM025, which all follow the same pattern: filter to
//! `ALTER TABLE ... DROP COLUMN` on pre-existing tables, then inspect the constraints
//! involving the dropped column.
//!
//! PostgreSQL drops what the table has when the statement runs, so each statement is
//! judged against `catalog_before` with the unit's earlier statements replayed on top
//! ([`map_with_state_before`]): a constraint the unit dropped, added or renamed earlier, or
//! a column or table it renamed, counts as the earlier statements leave it. A constraint
//! the statement itself drops by name is not one a `DROP COLUMN` removes silently, so the
//! table the rules see has those removed ([`without_constraints_dropped_by`]), wherever in
//! the statement the `DROP CONSTRAINT` is written.

use crate::catalog::Catalog;
use crate::catalog::replay::{map_with_state_before, without_constraints_dropped_by};
use crate::catalog::types::TableState;
use crate::names::RelationName;
use crate::parser::ir::{AlterTable, AlterTableAction, IrNode, Located};
use crate::rules::{Finding, LintContext};
use std::collections::HashSet;

/// Iterate `ALTER TABLE ... DROP COLUMN` actions on pre-existing tables. For each one,
/// call `check` with the column name, ALTER TABLE node, table state, statement wrapper,
/// and lint context.
///
/// The table state is the table just before the action: `catalog_before` with the unit's
/// earlier statements replayed, minus the constraints the statement's own `DROP
/// CONSTRAINT` subcommands name and the columns its earlier `DROP COLUMN` subcommands
/// drop. A constraint spanning two columns one statement drops is therefore seen once,
/// with the first of them.
///
/// A table is pre-existing when the unit did not create it: it is in `catalog_before`,
/// under its own name or the one a `RENAME TO` of the unit took it from, and the unit has
/// not dropped and recreated it.
///
/// A unit without a `DROP COLUMN` is not replayed, nor is one whose only `DROP COLUMN`
/// is in its first statement. Otherwise the replay stops at the last statement with one.
///
/// Returns all findings collected from the callback.
pub fn check_drop_column_constraints<F>(
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
    mut check: F,
) -> Vec<Finding>
where
    F: FnMut(&str, &AlterTable, &TableState, &Located<IrNode>, &LintContext<'_>) -> Vec<Finding>,
{
    let Some(last_column_drop) = statements
        .iter()
        .rposition(|stmt| column_drops(&stmt.node).is_some())
    else {
        return Vec::new();
    };
    let Some(up_to_last_column_drop) = statements.get(..=last_column_drop) else {
        return Vec::new();
    };

    let mut created_by_unit = TablesCreatedByUnit::default();
    let mut findings_of = |state: &Catalog, stmt: &Located<IrNode>| {
        let findings = match column_drops(&stmt.node) {
            Some(at) if !created_by_unit.contains(at.name.relation()) => {
                findings_for_column_drops(state, at, stmt, ctx, &mut check)
            }
            _ => Vec::new(),
        };
        created_by_unit.record(state, &stmt.node);
        findings
    };

    match up_to_last_column_drop {
        [only] => findings_of(ctx.catalog_before, only),
        several => map_with_state_before(ctx.catalog_before, several, findings_of)
            .into_iter()
            .flatten()
            .collect(),
    }
}

/// The `ALTER TABLE` of `node` when it has a `DROP COLUMN` subcommand.
fn column_drops(node: &IrNode) -> Option<&AlterTable> {
    match node {
        IrNode::AlterTable(at)
            if at
                .actions
                .iter()
                .any(|action| matches!(action, AlterTableAction::DropColumn { .. })) =>
        {
            Some(at)
        }
        _ => None,
    }
}

/// Call `check` for each `DROP COLUMN` of `at`, with the table of `state` as the
/// statement's `DROP CONSTRAINT` subcommands and its earlier `DROP COLUMN` subcommands
/// leave it.
fn findings_for_column_drops<F>(
    state: &Catalog,
    at: &AlterTable,
    stmt: &Located<IrNode>,
    ctx: &LintContext<'_>,
    check: &mut F,
) -> Vec<Finding>
where
    F: FnMut(&str, &AlterTable, &TableState, &Located<IrNode>, &LintContext<'_>) -> Vec<Finding>,
{
    let Some(table) = state.get_table(at.name.relation()) else {
        return Vec::new();
    };
    let mut remaining = without_constraints_dropped_by(table, at);
    let mut findings = Vec::new();
    for action in &at.actions {
        if let AlterTableAction::DropColumn { name } = action {
            findings.extend(check(name, at, &remaining, stmt, ctx));
            remaining.remove_column(name);
        }
    }
    findings
}

/// The tables the unit has created so far, under the names they have now. A table created
/// by the unit and then renamed is still one the unit created, and a pre-existing table
/// renamed onto a name the unit created and dropped again is not.
#[derive(Default)]
struct TablesCreatedByUnit(HashSet<RelationName>);

impl TablesCreatedByUnit {
    fn contains(&self, table: &RelationName) -> bool {
        self.0.contains(table)
    }

    /// Record what `node` does, given the catalog just before it. `CREATE TABLE IF NOT
    /// EXISTS` on a table the catalog has creates nothing, nor does `CREATE TABLE ... AS`
    /// or `SELECT ... INTO` onto one, and a rename PostgreSQL rejects
    /// ([`Catalog::table_rename_clash`]) moves nothing, as in replay.
    fn record(&mut self, state_before: &Catalog, node: &IrNode) {
        match node {
            IrNode::CreateTable(ct) => {
                let table = ct.name.relation();
                if !(ct.if_not_exists && state_before.has_table(table)) {
                    self.0.insert(table.clone());
                }
            }
            IrNode::CreateTableAs(ctas) => {
                let table = ctas.name.relation();
                if !state_before.has_table(table) {
                    self.0.insert(table.clone());
                }
            }
            IrNode::RenameTable { name, new_name } => {
                let old = name.relation();
                if !state_before.has_table(old)
                    || state_before.table_rename_clash(old, new_name).is_some()
                {
                    return;
                }
                let new = old.in_same_schema(new_name);
                let created_by_unit = self.0.remove(old);
                self.0.remove(&new);
                if created_by_unit {
                    self.0.insert(new);
                }
            }
            _ => {}
        }
    }
}
