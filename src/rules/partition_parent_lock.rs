//! The pre-existing partitioned parent a `DROP TABLE` or
//! `CREATE TABLE ... PARTITION OF` takes ACCESS EXCLUSIVE on. PGM024 reports
//! each such statement and names the parents one transaction locks together.
//! A parent the unit itself drops is not one of them. A plain
//! `DETACH PARTITION` locks its parent too, but PGM004 reports that.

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
    /// The parent's catalog key.
    pub(super) key: RelationName,
    /// The parent's name for messages.
    pub(super) display_name: String,
}

/// Finds the parent locks of one unit's statements.
pub(super) struct ParentLocks<'s> {
    /// Children the unit detaches. A unit can only detach a child before
    /// dropping it (a `DETACH` after the `DROP` fails), so the child is no
    /// partition when it is dropped and the drop locks no parent. Detaching
    /// it `CONCURRENTLY` first is the safe pattern PGM004 recommends, and
    /// `FINALIZE` completes such a detach; a plain `DETACH` takes ACCESS
    /// EXCLUSIVE on the parent itself, which PGM004 reports.
    detached_in_unit: HashSet<&'s RelationName>,
    /// Tables the unit drops by name, in any of its transactions and at any
    /// position. A partitioned table among them takes its partitions with it.
    tables_dropped_in_unit: HashSet<&'s RelationName>,
    /// Schemas the unit drops with `CASCADE`, which drops their tables.
    schemas_dropped_in_unit: HashSet<&'s str>,
}

impl<'s> ParentLocks<'s> {
    /// Prepare to find parent locks among `statements`, the statements of
    /// one unit.
    pub(super) fn of_unit(statements: &'s [Located<IrNode>]) -> Self {
        let detached_in_unit = statements
            .iter()
            .filter_map(|stmt| match &stmt.node {
                IrNode::AlterTable(at) => Some(&at.actions),
                _ => None,
            })
            .flatten()
            .filter_map(|action| match action {
                AlterTableAction::DetachPartition { child, .. } => Some(child.relation()),
                _ => None,
            })
            .collect();
        let tables_dropped_in_unit = statements
            .iter()
            .filter_map(|stmt| match &stmt.node {
                IrNode::DropTable(dt) => Some(dt.name.relation()),
                _ => None,
            })
            .collect();
        let schemas_dropped_in_unit = statements
            .iter()
            .filter_map(|stmt| match &stmt.node {
                IrNode::DropSchema(ds) if ds.cascade => Some(ds.schema_name.as_str()),
                _ => None,
            })
            .collect();
        Self {
            detached_in_unit,
            tables_dropped_in_unit,
            schemas_dropped_in_unit,
        }
    }

    /// Whether the unit drops `parent`: by name, with its schema, or with a
    /// partitioned table it is a partition of, however many levels up.
    ///
    /// A lock on such a parent blocks nothing worth protecting. Once the unit
    /// has run the parent is gone, so reads and writes routed through it fail
    /// whether or not a partition statement locked it first, and detaching a
    /// partition `CONCURRENTLY` beforehand would save none of them. That
    /// holds in whichever of the unit's transactions the parent is dropped,
    /// so the whole unit is searched and not just the statement's
    /// transaction window.
    fn unit_drops(&self, parent: &RelationName, ctx: &LintContext<'_>) -> bool {
        let mut visited = HashSet::new();
        let mut ancestor = Some(parent);
        while let Some(table) = ancestor {
            if self.tables_dropped_in_unit.contains(table)
                || self.schemas_dropped_in_unit.contains(table.schema.as_str())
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

    /// The pre-existing parent `node` takes ACCESS EXCLUSIVE on, if any. A
    /// parent counts when it is an existing table
    /// ([`LintContext::is_existing_table`]) and not dropped by the unit. An
    /// unseen parent is one, when `CREATE TABLE ... PARTITION OF` names it
    /// or a partition in `catalog_before` records it. An unseen table is
    /// not known to be a partition, so its `DROP TABLE` locks no parent the
    /// catalog knows of.
    pub(super) fn taken_by(
        &self,
        node: &'s IrNode,
        ctx: &LintContext<'_>,
    ) -> Option<ParentLock<'s>> {
        self.taken_on_existing_parent_by(node, ctx)
            .filter(|lock| !self.unit_drops(&lock.parent.key, ctx))
    }

    fn taken_on_existing_parent_by(
        &self,
        node: &'s IrNode,
        ctx: &LintContext<'_>,
    ) -> Option<ParentLock<'s>> {
        match node {
            IrNode::DropTable(dt) => {
                let child_key = dt.name.relation();
                if self.detached_in_unit.contains(child_key) {
                    return None;
                }
                let parent_key = ctx
                    .catalog_before
                    .get_table(child_key)?
                    .parent_table
                    .clone()?;
                if !ctx.is_existing_table(&parent_key) {
                    return None;
                }
                let display_name = ctx.parent_display_name(child_key)?;
                Some(ParentLock {
                    statement: ParentLockingStatement::DropPartition,
                    child: &dt.name,
                    parent: LockedParent {
                        key: parent_key,
                        display_name,
                    },
                })
            }
            IrNode::CreateTable(ct) => {
                let parent_name = ct.partition_of.as_ref()?;
                if !ctx.is_existing_table(parent_name.relation()) {
                    return None;
                }
                Some(ParentLock {
                    statement: ParentLockingStatement::CreatePartitionOf,
                    child: &ct.name,
                    parent: LockedParent {
                        key: parent_name.relation().clone(),
                        display_name: parent_name.display_name(),
                    },
                })
            }
            _ => None,
        }
    }
}
