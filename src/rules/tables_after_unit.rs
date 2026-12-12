//! Where the table a statement names is once the whole unit has run.
//!
//! Rules that judge a table against `catalog_after` (PGM501, PGM502, PGM503)
//! look it up by name. A unit can rename the table after the statement, as a
//! table swap does: `CREATE TABLE orders_new`, `ALTER TABLE orders RENAME TO
//! orders_old`, `ALTER TABLE orders_new RENAME TO orders`. `catalog_after`
//! then has the table under its last name, and may have another table under
//! the name the statement wrote.

use crate::catalog::replay::{applied_table_rename, map_with_state_before};
use crate::names::RelationName;
use crate::parser::ir::{IrNode, Located};
use crate::rules::LintContext;

/// What the unit's later statements do to its tables' names, as replay
/// applies them.
pub(crate) struct TablesAfterUnit {
    name_changes: Vec<NameChange>,
}

struct NameChange {
    statement_index: usize,
    table: RelationName,
    /// The table's name after the statement, or `None` when it drops the
    /// table.
    renamed_to: Option<RelationName>,
}

impl TablesAfterUnit {
    /// Collect the renames and drops of `statements`. A unit without a
    /// `RENAME TO` is not replayed: every table then keeps its name, and a
    /// lookup by that name finds what it found before this type existed.
    pub(crate) fn new(ctx: &LintContext<'_>, statements: &[Located<IrNode>]) -> Self {
        let renames_a_table = statements
            .iter()
            .any(|stmt| matches!(stmt.node, IrNode::RenameTable { .. }));
        if !renames_a_table {
            return Self {
                name_changes: Vec::new(),
            };
        }

        let name_changes = map_with_state_before(ctx.catalog_before, statements, |state, stmt| {
            match &stmt.node {
                IrNode::RenameTable { .. } => {
                    applied_table_rename(state, &stmt.node).map(|(old, new)| (old, Some(new)))
                }
                IrNode::DropTable(drop) if state.has_table(drop.name.relation()) => {
                    Some((drop.name.relation().clone(), None))
                }
                _ => None,
            }
        })
        .into_iter()
        .enumerate()
        .filter_map(|(statement_index, change)| {
            let (table, renamed_to) = change?;
            Some(NameChange {
                statement_index,
                table,
                renamed_to,
            })
        })
        .collect();
        Self { name_changes }
    }

    /// The name, once the unit has run, of the table that statement
    /// `statement_index` leaves under the name `table`. `None` when a later
    /// statement of a unit that renames tables drops it.
    pub(crate) fn name_after_unit(
        &self,
        statement_index: usize,
        table: &RelationName,
    ) -> Option<RelationName> {
        let mut current = table.clone();
        for change in &self.name_changes {
            if change.statement_index > statement_index && change.table == current {
                current = change.renamed_to.clone()?;
            }
        }
        Some(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::builder::rel;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::test_helpers::*;
    use rstest::rstest;

    const HISTORY: &str = "CREATE TABLE orders (id int PRIMARY KEY);
         CREATE TABLE taken (id int);";

    fn name_after_unit(unit: &str, statement_index: usize, table: &str) -> Option<RelationName> {
        let before = catalog_from_sql(HISTORY);
        let statements = normalized(parse_sql(unit));
        let after = replayed(&before, &statements);
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        TablesAfterUnit::new(&ctx, &statements).name_after_unit(statement_index, &rel(table))
    }

    const SWAP: &str = "CREATE TABLE orders_new (id int);
         ALTER TABLE orders RENAME TO orders_old;
         ALTER TABLE orders_new RENAME TO orders;";

    #[rstest]
    #[case::the_new_table_takes_the_old_name(0, "orders_new", "orders")]
    #[case::the_old_table_is_renamed_away(0, "orders", "orders_old")]
    #[case::a_name_written_after_the_renames_stays(2, "orders", "orders")]
    #[case::a_table_the_unit_does_not_rename_stays(0, "taken", "taken")]
    fn table_swap(#[case] statement_index: usize, #[case] table: &str, #[case] expected: &str) {
        assert_eq!(
            name_after_unit(SWAP, statement_index, table),
            Some(rel(expected))
        );
    }

    #[test]
    fn a_table_renamed_twice_ends_under_its_last_name() {
        let unit = "CREATE TABLE a (id int);
             ALTER TABLE a RENAME TO b;
             ALTER TABLE b RENAME TO c;";

        assert_eq!(name_after_unit(unit, 0, "a"), Some(rel("c")));
    }

    #[test]
    fn a_rename_postgres_rejects_moves_nothing() {
        let unit = "CREATE TABLE a (id int);
             ALTER TABLE a RENAME TO taken;";

        assert_eq!(name_after_unit(unit, 0, "a"), Some(rel("a")));
    }

    #[test]
    fn a_renamed_table_dropped_later_has_no_name() {
        let unit = "CREATE TABLE a (id int);
             ALTER TABLE a RENAME TO b;
             DROP TABLE b;
             ALTER TABLE orders RENAME TO b;";

        assert_eq!(name_after_unit(unit, 0, "a"), None);
    }

    #[test]
    fn a_unit_without_a_rename_keeps_every_name() {
        let unit = "CREATE TABLE a (id int);
             DROP TABLE a;";

        assert_eq!(name_after_unit(unit, 0, "a"), Some(rel("a")));
    }
}
