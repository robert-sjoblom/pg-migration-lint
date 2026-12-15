//! Shared helper for rules that inspect ALTER TABLE actions on existing tables.
//!
//! The rules that use it all follow the same pattern: iterate statements,
//! filter to `AlterTable` on pre-existing tables, then check each action.

use crate::catalog::Catalog;
use crate::catalog::replay::for_each_with_state_before;
use crate::parser::ir::{AlterTable, AlterTableAction, IrNode, Located};
use crate::rules::{Finding, LintContext, TableScope};

/// Iterate ALTER TABLE statements targeting pre-existing tables and call `check_action`
/// for each action. Returns all findings collected from the callback.
///
/// Whether the altered table is a pre-existing one is asked for the table
/// its name means when the statement runs
/// ([`LintContext::table_before_unit`]), so a table renamed earlier in the
/// unit is found under its new name.
///
/// The callback receives:
/// - `at`: the AlterTable node (for accessing table name, etc.)
/// - `action`: a single action within the ALTER TABLE
/// - `stmt`: the Located wrapper (for source span)
/// - `ctx`: the lint context
///
/// Return a `Vec<Finding>` to emit findings, or an empty vec to skip. When the
/// altered table is an unseen one, each finding's message gets the
/// unseen-table note ([`Finding::with_unseen_table_note`]).
pub fn check_alter_actions<F>(
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
    scope: TableScope,
    mut check_action: F,
) -> Vec<Finding>
where
    F: FnMut(&AlterTable, &AlterTableAction, &Located<IrNode>, &LintContext<'_>) -> Vec<Finding>,
{
    check_alter_actions_with_state_before(
        statements,
        ctx,
        scope,
        |_| false,
        |_, at, action, stmt, ctx| check_action(at, action, stmt, ctx),
    )
}

/// [`check_alter_actions`] that takes the altered table to be the one its
/// name means in `catalog_before`, whatever the unit's earlier statements
/// renamed ([`LintContext::table_matches_scope`]). For PGM005, which looks
/// the parent and the child up in `catalog_before` by the names written and
/// so cannot use an answer about another table.
pub fn check_alter_actions_by_name_before_unit<F>(
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
    scope: TableScope,
    mut check_action: F,
) -> Vec<Finding>
where
    F: FnMut(&AlterTable, &AlterTableAction, &Located<IrNode>, &LintContext<'_>) -> Vec<Finding>,
{
    statements
        .iter()
        .flat_map(|stmt| {
            let IrNode::AlterTable(ref at) = stmt.node else {
                return Vec::new();
            };
            if !ctx.table_matches_scope(at.name.relation(), scope) {
                return Vec::new();
            }
            at.actions
                .iter()
                .flat_map(|action| check_action(at, action, stmt, ctx))
                .map(|finding| ctx.with_unseen_table_note(&at.name, finding))
                .collect()
        })
        .collect()
}

/// [`check_alter_actions`] for a rule that judges some actions by the schema
/// as it stands when their statement runs. `check_action` also gets the
/// catalog just before the statement: `catalog_before` with the unit's
/// earlier statements replayed on top
/// ([`for_each_with_state_before`]). A unit with no action that
/// `needs_state` holds for is not replayed, and `check_action` then gets
/// `catalog_before` itself.
pub fn check_alter_actions_with_state_before<F>(
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
    scope: TableScope,
    needs_state: impl Fn(&AlterTableAction) -> bool,
    mut check_action: F,
) -> Vec<Finding>
where
    F: FnMut(
        &Catalog,
        &AlterTable,
        &AlterTableAction,
        &Located<IrNode>,
        &LintContext<'_>,
    ) -> Vec<Finding>,
{
    let mut findings = Vec::new();
    let mut check_statement = |state: &Catalog, index: usize, stmt: &Located<IrNode>| {
        let IrNode::AlterTable(ref at) = stmt.node else {
            return;
        };
        let table = at.name.relation();
        if !ctx.table_before_unit_matches_scope(index, table, scope) {
            return;
        }
        let is_unseen = ctx.table_before_unit(index, table).is_unseen();
        for action in &at.actions {
            for finding in check_action(state, at, action, stmt, ctx) {
                findings.push(if is_unseen {
                    finding.with_unseen_table_note(&at.name.display_name())
                } else {
                    finding
                });
            }
        }
    };
    let unit_needs_state = statements.iter().any(
        |stmt| matches!(&stmt.node, IrNode::AlterTable(at) if at.actions.iter().any(&needs_state)),
    );
    if unit_needs_state {
        for_each_with_state_before(ctx.catalog_before, statements, check_statement);
    } else {
        for (index, stmt) in statements.iter().enumerate() {
            check_statement(ctx.catalog_before, index, stmt);
        }
    }
    findings
}
