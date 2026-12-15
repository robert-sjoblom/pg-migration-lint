//! The pre-existing partitioned parent a `DROP TABLE` or
//! `CREATE TABLE ... PARTITION OF` takes ACCESS EXCLUSIVE on. PGM024 reports
//! each such statement and names the parents one transaction locks together.
//! A parent the unit itself drops is not one of them, whether it is dropped
//! by name, with its schema, or with a partitioned table it is a partition
//! of. A plain
//! `DETACH PARTITION` locks its parent too, but PGM004 reports that.
//!
//! Tables are told apart by the name they had before the unit
//! ([`LintContext::name_before_unit`]), so a parent or partition renamed
//! earlier in the unit is the table `catalog_before` holds under its old
//! name, and a table that took that old name is another table.

use std::collections::HashSet;

use crate::names::{RelationName, ResolvedName};
use crate::parser::ir::{AlterTableAction, IrNode, Located};
use crate::rules::LintContext;

/// A statement that takes ACCESS EXCLUSIVE on a partitioned parent which
/// existed before the change.
pub(super) struct ParentLock<'s> {
    /// What the statement does to the partition.
    pub(super) statement: ParentLockingStatement,
    /// The partition the statement drops or creates.
    pub(super) child: &'s ResolvedName,
    /// The parent the statement locks.
    pub(super) parent: LockedParent,
}

/// The statements that lock a partition's parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ParentLockingStatement {
    /// `DROP TABLE child`, where `child` is a partition.
    DropPartition,
    /// `CREATE TABLE child PARTITION OF parent`.
    CreatePartitionOf,
}

/// A partitioned parent a statement locks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LockedParent {
    /// The parent's key in `catalog_before`: its name before the unit. The
    /// name as written for an unseen parent.
    pub(super) key: RelationName,
    /// The parent's name for messages: the name it has when the statement
    /// runs.
    pub(super) display_name: String,
}

/// Finds the parent locks of one unit's statements.
pub(super) struct ParentLocks<'s> {
    statements: &'s [Located<IrNode>],
    // A unit can only detach a child before dropping it (a `DETACH` after
    // the `DROP` fails), so the child is no partition when it is dropped and
    // the drop locks no parent. Detaching it `CONCURRENTLY` first is the
    // safe pattern PGM004 recommends, and `FINALIZE` completes such a
    // detach; a plain `DETACH` takes ACCESS EXCLUSIVE on the parent itself,
    // which PGM004 reports.
    names_before_unit_of_detached_partitions: HashSet<&'s RelationName>,
    names_before_unit_of_dropped_tables: HashSet<&'s RelationName>,
    // A rename keeps a table in its schema, so a schema name is the same
    // before the unit and at any statement.
    schemas_dropped_with_cascade: HashSet<&'s str>,
}

impl<'s> ParentLocks<'s> {
    /// Prepare to find parent locks among `statements`, the statements of
    /// the unit `ctx` lints.
    pub(super) fn of_unit(statements: &'s [Located<IrNode>], ctx: &'s LintContext<'_>) -> Self {
        let names_before_unit_of_detached_partitions = statements
            .iter()
            .enumerate()
            .flat_map(|(index, stmt)| {
                let actions = match &stmt.node {
                    IrNode::AlterTable(at) => at.actions.as_slice(),
                    _ => &[],
                };
                actions.iter().filter_map(move |action| match action {
                    AlterTableAction::DetachPartition { child, .. } => {
                        ctx.name_before_unit(index, child.relation())
                    }
                    _ => None,
                })
            })
            .collect();
        let names_before_unit_of_dropped_tables = statements
            .iter()
            .enumerate()
            .filter_map(|(index, stmt)| match &stmt.node {
                IrNode::DropTable(dt) => ctx.name_before_unit(index, dt.name.relation()),
                _ => None,
            })
            .collect();
        let schemas_dropped_with_cascade = statements
            .iter()
            .filter_map(|stmt| match &stmt.node {
                IrNode::DropSchema(ds) if ds.cascade => Some(ds.schema_name.as_str()),
                _ => None,
            })
            .collect();
        Self {
            statements,
            names_before_unit_of_detached_partitions,
            names_before_unit_of_dropped_tables,
            schemas_dropped_with_cascade,
        }
    }

    fn unit_drops_table_or_an_ancestor(
        &self,
        name_before_unit: &RelationName,
        ctx: &LintContext<'_>,
    ) -> bool {
        // A lock on a parent the unit drops blocks nothing worth protecting.
        // Once the unit has run the parent is gone, so reads and writes
        // routed through it fail whether or not a partition statement locked
        // it first, and detaching a partition `CONCURRENTLY` beforehand would
        // save none of them. That holds in whichever of the unit's
        // transactions the parent is dropped, and when it goes with its
        // schema or with a partitioned table above it, so the whole unit is
        // searched and not just the statement's transaction window.
        let mut visited = HashSet::new();
        let mut ancestor = Some(name_before_unit);
        while let Some(table) = ancestor {
            if self.names_before_unit_of_dropped_tables.contains(table)
                || self
                    .schemas_dropped_with_cascade
                    .contains(table.schema.as_str())
            {
                return true;
            }
            if !visited.insert(table) {
                return false;
            }
            ancestor = ctx
                .catalog_before
                .get_table(table)
                .and_then(|state| state.parent_table.as_ref());
        }
        false
    }

    /// The pre-existing parent that the statement at `statement_index` of
    /// the unit takes ACCESS EXCLUSIVE on, if any. A parent counts when it
    /// was an existing table before the unit
    /// ([`LintContext::table_before_unit`]) and the unit does not drop it.
    /// An unseen parent is one, when `CREATE TABLE ... PARTITION OF` names
    /// it or a partition in `catalog_before` records it. An unseen table is
    /// not known to be a partition, so its `DROP TABLE` locks no parent the
    /// catalog knows of.
    ///
    /// Which table is a partition of which is read from `catalog_before`.
    pub(super) fn taken_by(
        &self,
        statement_index: usize,
        ctx: &LintContext<'_>,
    ) -> Option<ParentLock<'s>> {
        self.taken_on_existing_parent_by(statement_index, ctx)
            .filter(|lock| !self.unit_drops_table_or_an_ancestor(&lock.parent.key, ctx))
    }

    fn taken_on_existing_parent_by(
        &self,
        statement_index: usize,
        ctx: &LintContext<'_>,
    ) -> Option<ParentLock<'s>> {
        match &self.statements.get(statement_index)?.node {
            IrNode::DropTable(dt) => {
                let child_key = ctx.name_before_unit(statement_index, dt.name.relation())?;
                if self
                    .names_before_unit_of_detached_partitions
                    .contains(child_key)
                {
                    return None;
                }
                let parent_key = ctx
                    .catalog_before
                    .get_table(child_key)?
                    .parent_table
                    .as_ref()?;
                if !existed_before_unit(parent_key, ctx) {
                    return None;
                }
                Some(ParentLock {
                    statement: ParentLockingStatement::DropPartition,
                    child: &dt.name,
                    parent: LockedParent {
                        key: parent_key.clone(),
                        display_name: self.display_name_just_before(
                            statement_index,
                            parent_key,
                            ctx,
                        ),
                    },
                })
            }
            IrNode::CreateTable(ct) => {
                let parent_name = ct.partition_of.as_ref()?;
                let parent = ctx.table_before_unit(statement_index, parent_name.relation());
                if !parent.is_existing() {
                    return None;
                }
                Some(ParentLock {
                    statement: ParentLockingStatement::CreatePartitionOf,
                    child: &ct.name,
                    parent: LockedParent {
                        key: parent
                            .key_before_unit()
                            .unwrap_or(parent_name.relation())
                            .clone(),
                        display_name: parent_name.display_name(),
                    },
                })
            }
            _ => None,
        }
    }

    fn display_name_just_before(
        &self,
        statement_index: usize,
        key_before_unit: &RelationName,
        ctx: &LintContext<'_>,
    ) -> String {
        let name_a_rename_of_the_unit_gave =
            self.statements[..statement_index].iter().find_map(|stmt| {
                let IrNode::RenameTable { name, new_name } = &stmt.node else {
                    return None;
                };
                let renamed_to = name.relation().in_same_schema(new_name);
                let is_this_table = renamed_to != *key_before_unit
                    && ctx.name_before_unit(statement_index, &renamed_to) == Some(key_before_unit);
                // Replay gives a renamed table its bare new name as display
                // name, so a message after the rename says the same.
                is_this_table.then(|| new_name.clone())
            });
        // A parent `catalog_before` does not hold gets its bare name, so a
        // default schema never shows up in a message.
        name_a_rename_of_the_unit_gave.unwrap_or_else(|| {
            ctx.catalog_before
                .get_table(key_before_unit)
                .map_or_else(|| key_before_unit.name.clone(), |t| t.display_name.clone())
        })
    }
}

fn existed_before_unit(key_before_unit: &RelationName, ctx: &LintContext<'_>) -> bool {
    const FIRST_STATEMENT: usize = 0;
    ctx.table_before_unit(FIRST_STATEMENT, key_before_unit)
        .is_existing()
}
