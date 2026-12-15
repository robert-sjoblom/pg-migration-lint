//! Shared helper for rules that inspect ALTER TABLE actions on existing tables.
//!
//! The rules that use it all follow the same pattern: iterate statements,
//! filter to `AlterTable` on pre-existing tables, then check each action.

use crate::catalog::Catalog;
use crate::catalog::replay::map_with_state_before_if_needed;
use crate::parser::ir::{AlterTable, AlterTableAction, IrNode, Located};
use crate::rules::{Finding, LintContext, TableScope};

/// Iterate ALTER TABLE statements targeting pre-existing tables and call `check_action`
/// for each action. Returns all findings collected from the callback.
///
/// The callback receives:
/// - `at`: the AlterTable node (for accessing table name, etc.)
/// - `action`: a single action within the ALTER TABLE
/// - `stmt`: the Located wrapper (for source span)
/// - `ctx`: the lint context
///
/// Return a `Vec<Finding>` to emit findings, or an empty vec to skip. When the
/// altered table is an unseen one, each finding's message gets the
/// unseen-table note ([`LintContext::with_unseen_table_note`]).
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

/// [`check_alter_actions`] for a rule that judges some actions by the schema
/// as it stands when their statement runs. `check_action` also gets the
/// catalog just before the statement: `catalog_before` with the unit's
/// earlier statements replayed on top
/// ([`map_with_state_before_if_needed`]). A unit with no action that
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
    let unit_needs_state = |node: &IrNode| matches!(node, IrNode::AlterTable(at) if at.actions.iter().any(&needs_state));
    let findings_of = |state: &Catalog, stmt: &Located<IrNode>| {
        let IrNode::AlterTable(ref at) = stmt.node else {
            return Vec::new();
        };
        if !ctx.table_matches_scope(at.name.relation(), scope) {
            return Vec::new();
        }
        at.actions
            .iter()
            .flat_map(|action| check_action(state, at, action, stmt, ctx))
            .map(|finding| ctx.with_unseen_table_note(&at.name, finding))
            .collect()
    };
    map_with_state_before_if_needed(
        ctx.catalog_before,
        statements,
        unit_needs_state,
        findings_of,
    )
    .into_iter()
    .flatten()
    .collect()
}
