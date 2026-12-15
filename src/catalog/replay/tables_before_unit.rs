//! Which table each name of a unit means before each of its statements, for
//! the names a table rename of the unit takes or gives.
//!
//! `catalog_before` holds a table under the name it had before the unit. A
//! statement after `ALTER TABLE orders RENAME TO purchases` writes
//! `purchases`, which `catalog_before` does not have. [`TablesBeforeUnit`]
//! says that `purchases` is the table `catalog_before` holds as `orders`
//! from that statement on.
//!
//! It is written by watching the replay of the unit
//! ([`apply_statements_tracing`](super::apply_statements_tracing)): the
//! catalog is compared before and after each statement that can give a name
//! to a table or take it away. Whether a rename is accepted is never judged
//! here. A rename replay rejects changes no table's name and so leaves no
//! entry.

use std::collections::{HashMap, HashSet};

use crate::catalog::Catalog;
use crate::names::RelationName;
use crate::parser::ir::IrNode;

/// What a name means before each statement of one unit, for the names a
/// table rename of the unit takes or gives
/// ([`table_before`](Self::table_before)). Empty for a unit in which replay
/// renames no table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TablesBeforeUnit {
    names: HashMap<RelationName, Vec<MeaningFrom>>,
}

/// `table` is what the name means for the statements from index
/// `first_statement` on, until the name's next entry.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MeaningFrom {
    first_statement: usize,
    table: NamedTable,
}

/// What a name means just before one statement of a unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NamedTable {
    /// A table the catalog held before the unit, under `name_before_unit`.
    FromBeforeUnit {
        /// The table's key in `catalog_before`.
        name_before_unit: RelationName,
        /// True when an earlier changed unit created the table.
        created_in_change: bool,
    },
    /// A table an earlier statement of the unit created.
    CreatedByUnit,
    /// A relation an earlier statement of the unit made from a query
    /// (`IrNode::CreateTableAs`). The catalog holds no table for it.
    CreatedByUnitWithoutState,
    /// No table: the name's table was renamed away or dropped earlier in
    /// the unit, or the name has not been given to a table yet.
    NoTable,
}

#[cfg(test)]
impl NamedTable {
    fn has_state(&self) -> bool {
        matches!(
            self,
            NamedTable::FromBeforeUnit { .. } | NamedTable::CreatedByUnit
        )
    }
}

impl TablesBeforeUnit {
    /// For a unit in which no table is renamed: every name means the same
    /// table before every statement, so nothing is recorded.
    pub fn unchanged() -> Self {
        Self::default()
    }

    /// True when nothing is recorded: replay renamed no table in the unit.
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// What `name` means just before the statement at `statement_index`.
    /// `None` for a name no table rename of the unit takes or gives: such a
    /// name is not followed here.
    pub(crate) fn table_before(
        &self,
        statement_index: usize,
        name: &RelationName,
    ) -> Option<&NamedTable> {
        self.names
            .get(name)?
            .iter()
            .rev()
            .find(|meaning| meaning.first_statement <= statement_index)
            .map(|meaning| &meaning.table)
    }

    /// The names followed, in no order.
    #[cfg(test)]
    pub(crate) fn names(&self) -> impl Iterator<Item = &RelationName> {
        self.names.keys()
    }

    /// Panics unless, for every followed name and every statement, the name
    /// means a table with state exactly when the catalog just before that
    /// statement has a table of that name. `statements` are the unit's and
    /// `catalog_before` the catalog it was replayed on.
    #[cfg(test)]
    pub(crate) fn assert_agrees_with_replay(
        &self,
        catalog_before: &Catalog,
        statements: &[crate::parser::ir::Located<IrNode>],
    ) {
        if self.is_empty() {
            return;
        }
        super::for_each_with_state_before(catalog_before, statements, |state, index, _| {
            for name in self.names() {
                let named = self.table_before(index, name);
                assert_eq!(
                    named.is_some_and(NamedTable::has_state),
                    state.has_table(name),
                    "before statement {index}, {name:?} means {named:?}, and the replayed \
                     catalog disagrees on whether a table has that name"
                );
            }
        });
    }
}

/// Writes a [`TablesBeforeUnit`] while a unit is replayed. For each
/// statement: [`names_statement_can_change`], then
/// [`note_state_before`](Self::note_state_before), then the replay of the
/// statement, then [`record_statement`](Self::record_statement).
pub(super) struct TableNameJournal<'a> {
    created_before_unit: &'a HashSet<RelationName>,
    names: HashMap<RelationName, Vec<MeaningFrom>>,
    taken_or_given_by_a_rename: HashSet<RelationName>,
}

/// A name a statement can change the meaning of, and whether the catalog
/// had a table of that name just before the statement.
pub(super) struct NameBeforeStatement {
    name: RelationName,
    had_table: bool,
}

/// The names `node` can give to a table or take from one, each with whether
/// `catalog`, the state just before the node, has a table of that name.
/// Empty for a node that changes no table's name.
pub(super) fn names_statement_can_change(
    catalog: &Catalog,
    node: &IrNode,
) -> Vec<NameBeforeStatement> {
    let names: Vec<RelationName> = match node {
        IrNode::CreateTable(create_table) => vec![create_table.name.relation().clone()],
        IrNode::CreateTableAs { name, .. } => vec![name.relation().clone()],
        IrNode::RenameTable { name, new_name } => vec![
            name.relation().clone(),
            name.relation().in_same_schema(new_name),
        ],
        IrNode::DropTable(drop_table) => {
            let dropped = drop_table.name.relation();
            let mut names = vec![dropped.clone()];
            if catalog.has_table(dropped) {
                names.extend(super::collect_partition_subtree(catalog, dropped));
            }
            names
        }
        IrNode::DropSchema(drop_schema) => catalog
            .tables()
            .filter(|table| table.name.schema == drop_schema.schema_name)
            .map(|table| table.name.clone())
            .collect(),
        _ => Vec::new(),
    };
    names
        .into_iter()
        .map(|name| NameBeforeStatement {
            had_table: catalog.has_table(&name),
            name,
        })
        .collect()
}

impl<'a> TableNameJournal<'a> {
    /// `created_before_unit` holds the tables the changed units before this
    /// one created.
    pub(super) fn new(created_before_unit: &'a HashSet<RelationName>) -> Self {
        Self {
            created_before_unit,
            names: HashMap::new(),
            taken_or_given_by_a_rename: HashSet::new(),
        }
    }

    /// Give each of `names` its meaning before the unit, unless an earlier
    /// statement already touched it. Only the statements
    /// [`names_statement_can_change`] knows change which names have a
    /// table, so a name none of them touched has the table it had before
    /// the unit, or none.
    pub(super) fn note_state_before(&mut self, names: &[NameBeforeStatement]) {
        for before in names {
            if self.names.contains_key(&before.name) {
                continue;
            }
            let table = if before.had_table {
                NamedTable::FromBeforeUnit {
                    name_before_unit: before.name.clone(),
                    created_in_change: self.created_before_unit.contains(&before.name),
                }
            } else {
                NamedTable::NoTable
            };
            self.names.insert(
                before.name.clone(),
                vec![MeaningFrom {
                    first_statement: 0,
                    table,
                }],
            );
        }
    }

    /// Record what the statement at `statement_index` did to `names`, the
    /// names it could change: `catalog` is the state just after it.
    pub(super) fn record_statement(
        &mut self,
        catalog: &Catalog,
        statement_index: usize,
        node: &IrNode,
        names: &[NameBeforeStatement],
    ) {
        match (node, names) {
            (IrNode::RenameTable { .. }, [old, new]) => {
                let moved = old.had_table
                    && !new.had_table
                    && !catalog.has_table(&old.name)
                    && catalog.has_table(&new.name);
                if moved && let Some(table) = self.meaning(&old.name).cloned() {
                    self.set(statement_index, &new.name, table);
                    self.set(statement_index, &old.name, NamedTable::NoTable);
                    self.taken_or_given_by_a_rename
                        .extend([old.name.clone(), new.name.clone()]);
                }
            }
            (IrNode::CreateTable(create_table), [created]) => {
                let skipped = create_table.if_not_exists && created.had_table;
                if !skipped && catalog.has_table(&created.name) {
                    self.set(statement_index, &created.name, NamedTable::CreatedByUnit);
                }
            }
            (IrNode::CreateTableAs { .. }, [created]) => {
                if !catalog.has_table(&created.name) {
                    self.set(
                        statement_index,
                        &created.name,
                        NamedTable::CreatedByUnitWithoutState,
                    );
                }
            }
            _ => {
                for dropped in names {
                    if dropped.had_table && !catalog.has_table(&dropped.name) {
                        self.set(statement_index, &dropped.name, NamedTable::NoTable);
                    }
                }
            }
        }
    }

    fn meaning(&self, name: &RelationName) -> Option<&NamedTable> {
        self.names
            .get(name)
            .and_then(|meanings| meanings.last())
            .map(|meaning| &meaning.table)
    }

    fn set(&mut self, after_statement: usize, name: &RelationName, table: NamedTable) {
        self.names
            .entry(name.clone())
            .or_default()
            .push(MeaningFrom {
                first_statement: after_statement + 1,
                table,
            });
    }

    /// What was recorded, for the names a table rename took or gave. The
    /// other names are dropped: no rename touched them, so they are judged
    /// as in a unit without a rename.
    pub(super) fn finish(mut self) -> TablesBeforeUnit {
        let renamed = &self.taken_or_given_by_a_rename;
        self.names.retain(|name, _| renamed.contains(name));
        TablesBeforeUnit { names: self.names }
    }
}
