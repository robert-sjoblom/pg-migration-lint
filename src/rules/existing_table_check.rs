//! Shared helper for rules that flag statements targeting pre-existing tables.
//!
//! Used by PGM201, PGM203, PGM301, PGM302, PGM303, and PGM505, which all follow the same
//! pattern: iterate statements, extract a table name from a specific IR variant, check
//! `is_existing_table`, and emit a finding.

use crate::names::ResolvedName;
use crate::parser::ir::{IrNode, Located};
use crate::rules::{Finding, LintContext, Rule};

/// Iterate statements, calling `extract` on each `IrNode`. When the closure returns
/// `Some((table_name, message))` and the table is pre-existing, a finding is emitted.
/// The findings carry the table as their dedup key, so a unit keeps one per table:
/// for rules whose message is about the table, not about the statement.
///
/// The closure should pattern-match the specific `IrNode` variant it cares about and
/// return `None` for all other variants.
pub fn check_existing_table(
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
    rule: impl Rule,
    extract: impl FnMut(&IrNode) -> Option<(&ResolvedName, String)>,
) -> Vec<Finding> {
    existing_table_statements(statements, ctx, extract)
        .map(|(stmt, table_name, message)| {
            rule.make_finding(message, ctx.file, &stmt.span)
                .with_dedup_key(table_name.relation().clone())
        })
        .collect()
}

/// Like [`check_existing_table`], but every matching statement keeps its finding:
/// for rules whose message names what the one statement changes.
pub fn check_each_statement_on_existing_table(
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
    rule: impl Rule,
    extract: impl FnMut(&IrNode) -> Option<(&ResolvedName, String)>,
) -> Vec<Finding> {
    existing_table_statements(statements, ctx, extract)
        .map(|(stmt, _, message)| rule.make_finding(message, ctx.file, &stmt.span))
        .collect()
}

fn existing_table_statements<'s>(
    statements: &'s [Located<IrNode>],
    ctx: &LintContext<'_>,
    mut extract: impl FnMut(&'s IrNode) -> Option<(&'s ResolvedName, String)>,
) -> impl Iterator<Item = (&'s Located<IrNode>, &'s ResolvedName, String)> {
    statements.iter().filter_map(move |stmt| {
        let (table_name, message) = extract(&stmt.node)?;
        ctx.is_existing_table(table_name.relation())
            .then_some((stmt, table_name, message))
    })
}
