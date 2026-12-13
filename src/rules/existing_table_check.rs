//! Shared helper for rules that flag statements targeting pre-existing tables.
//!
//! Used by PGM201 and PGM203, which follow the same
//! pattern: iterate statements, extract a table name from a specific IR variant, check
//! `is_existing_table`, and emit a finding.

use crate::names::ResolvedName;
use crate::parser::ir::{IrNode, Located};
use crate::rules::{Finding, LintContext, Rule};

/// Iterate statements, calling `extract` on each `IrNode`. When the closure returns
/// `Some((table_name, message))` and the table is pre-existing, a finding is emitted.
/// The message of a finding on an unseen table ends with the unseen-table note
/// ([`LintContext::with_unseen_table_note`]).
/// The findings carry the table as their dedup key, so a unit keeps one per table:
/// for rules whose message is about the table, not about the statement.
///
/// The closure should pattern-match the specific `IrNode` variant it cares about and
/// return `None` for all other variants.
pub fn check_existing_table(
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
    rule: impl Rule,
    mut extract: impl FnMut(&IrNode) -> Option<(&ResolvedName, String)>,
) -> Vec<Finding> {
    statements
        .iter()
        .filter_map(|stmt| {
            let (table_name, message) = extract(&stmt.node)?;
            ctx.is_existing_table(table_name.relation()).then(|| {
                let finding = rule.make_finding(message, ctx.file, &stmt.span);
                ctx.with_unseen_table_note(table_name, finding)
                    .with_dedup_key(table_name.relation().clone())
            })
        })
        .collect()
}
