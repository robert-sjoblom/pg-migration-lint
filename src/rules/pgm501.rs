#![doc = include_str!("docs/pgm501.md")]

use crate::catalog::replay::for_each_with_state_before;
use crate::catalog::{Catalog, IndexState, TableState};
use crate::input::MigrationUnit;
use crate::message::{Message, finding_message};
use crate::names::RelationName;
use crate::parser::ir::{AlterTableAction, IrNode, Located, SourceSpan, TableConstraint};
use crate::rules::listing::{listed_columns, listed_quoted};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "Foreign key without covering index on referencing columns";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm501.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Major;

/// The closing sentence of every finding: what an uncovered foreign key costs.
fn sequential_scan_cost() -> Message {
    finding_message!(
        "Queries joining or filtering on these columns, and referential integrity checks, \
         cause sequential scans on the referencing table."
    )
}

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let added_fks = fks_added_in(statements);
    let mut findings = added_fks_without_coverage(&rule, &added_fks, ctx);
    findings.extend(fks_left_without_coverage_by_drops(
        &rule, statements, &added_fks, ctx,
    ));
    findings
}

/// Every foreign key `statements` add, in `CREATE TABLE` or
/// `ALTER TABLE ... ADD CONSTRAINT`. The parser promotes a column's inline
/// `REFERENCES` to a table constraint, so those are included.
fn fks_added_in(statements: &[Located<IrNode>]) -> Vec<FkInfo> {
    let mut fks = Vec::new();
    for stmt in statements {
        match &stmt.node {
            IrNode::CreateTable(ct) => {
                for constraint in &ct.constraints {
                    if let TableConstraint::ForeignKey { name, columns, .. } = constraint {
                        fks.push(FkInfo {
                            table_name: ct.name.relation().clone(),
                            display_name: ct.name.display_name(),
                            constraint_name: name.clone(),
                            columns: columns.clone(),
                            span: stmt.span.clone(),
                        });
                    }
                }
            }
            IrNode::AlterTable(at) => {
                for action in &at.actions {
                    if let AlterTableAction::AddConstraint {
                        constraint: TableConstraint::ForeignKey { name, columns, .. },
                        ..
                    } = action
                    {
                        fks.push(FkInfo {
                            table_name: at.name.relation().clone(),
                            display_name: at.name.display_name(),
                            constraint_name: name.clone(),
                            columns: columns.clone(),
                            span: stmt.span.clone(),
                        });
                    }
                }
            }
            _ => {}
        }
    }
    fks
}

/// A finding for each foreign key in `added_fks` that has no covering index
/// once the whole unit is applied, and still needs one once the rest of its
/// source file is ([`needs_no_index_at_end_of_file`]), so an index created
/// later in the same file still counts, in this unit or in a later changeset.
/// The rest of the file is looked at only for a key the unit leaves
/// uncovered.
fn added_fks_without_coverage(
    rule: &impl Rule,
    added_fks: &[FkInfo],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for fk in added_fks {
        let has_index = match ctx.catalog_after.get_table(&fk.table_name) {
            Some(table) => match fk_coverage(ctx.catalog_after, table, &fk.columns) {
                Some(covered) => covered,
                None => continue,
            },
            None => false,
        };

        if !has_index && !needs_no_index_at_end_of_file(fk, ctx) {
            // The indexes of an unseen table are unseen too, so the finding
            // claims no more than that the linter knows of none.
            let no_covering_index = if ctx.is_unseen_table(&fk.table_name) {
                "has no covering index that the linter knows of"
            } else {
                "has no covering index"
            };
            findings.push(ctx.with_unseen_relation_note(
                &fk.table_name,
                &fk.display_name,
                rule.make_finding(
                    finding_message!(
                        "Foreign key on '{table}({cols})' {no_covering_index}. \
                         {sequential_scan_cost}",
                        table = &fk.display_name,
                        cols = listed_columns(&fk.columns),
                        no_covering_index,
                        sequential_scan_cost = sequential_scan_cost()
                    ),
                    ctx.file,
                    &fk.span,
                ),
            ));
        }
    }
    findings
}

/// Whether `fk`, which its unit leaves uncovered, needs no index once the
/// unit's source file is done ([`LintContext::catalog_at_end_of_file`]):
/// a usable index covers it there, or the key or its table is gone. False
/// for the last unit of a file, which has no later state to judge.
///
/// The key itself is judged ([`FkAfterUnit::needs_no_index_after`]) when
/// `catalog_after` holds it on the table it was added to.
///
/// A key that is not in `catalog_after` on the table it was added to cannot
/// be followed, and is judged by the table and columns it was added with: one
/// the unit itself renames away after adding it, and one on an unseen table,
/// which no catalog holds, so that key stays reported. For such a key a
/// usable index on columns of those names, on the table of that name at the
/// end of the file, does stand in, whichever table and columns they are by
/// then.
///
/// A key on a temporary table is judged by its own unit alone. The table is
/// gone when the unit ends, in the last unit of a file like in any other.
fn needs_no_index_at_end_of_file(fk: &FkInfo, ctx: &LintContext<'_>) -> bool {
    if fk.table_name.is_temporary() {
        return false;
    }
    let Some(end_of_file) = ctx.catalog_at_end_of_file() else {
        return false;
    };
    match FkAfterUnit::of(fk, ctx.catalog_after) {
        Some(key) => key.needs_no_index_after(ctx.units_in_rest_of_file(), end_of_file),
        None => end_of_file
            .get_table(&fk.table_name)
            .is_some_and(|table| fk_coverage(end_of_file, table, &fk.columns) != Some(false)),
    }
}

/// A foreign key a unit leaves without a covering index, by the table and
/// constraint name the catalog holds it under: first after the unit, then
/// after each later statement it is followed through.
struct FkAfterUnit {
    table: RelationName,
    constraint: String,
}

impl FkAfterUnit {
    /// `fk` as `catalog_after` holds it on the table it was added to: the
    /// key of the name it was written with, or, written without one, a key
    /// over its columns, under the name replay generated. Two keys over the
    /// same columns are covered alike. `None` when `catalog_after` has no
    /// such table or key, as when the unit renames or drops either.
    fn of(fk: &FkInfo, catalog_after: &Catalog) -> Option<Self> {
        let table = catalog_after.get_table(&fk.table_name)?;
        let constraint = table.foreign_keys().find_map(|(name, columns)| {
            let is_the_key = match &fk.constraint_name {
                Some(written) => name == written,
                None => columns == fk.columns,
            };
            is_the_key.then(|| name.to_string())
        })?;
        Some(Self {
            table: fk.table_name.clone(),
            constraint,
        })
    }

    /// Whether the key needs no index once `units`, the rest of its unit's
    /// source file, are replayed, which leaves `end_of_file`: a usable index
    /// covers it there, or the key or its table is gone.
    ///
    /// The key is followed through the renames of its table and of its
    /// constraint in `units` ([`followed_through`](Self::followed_through)),
    /// and tested on the columns it has at the end, which replay renames
    /// with the table's. A table or column that only shares the name the key
    /// had after its unit does not stand in for it. A key one of `units`
    /// drops by name is gone, also when the same name is given to a new key
    /// afterwards. A key whose coverage `end_of_file` cannot tell
    /// ([`fk_coverage`]) is left alone, as it is in `catalog_after`.
    fn needs_no_index_after(self, units: &[MigrationUnit], end_of_file: &Catalog) -> bool {
        let Some(key) = self.followed_through(units) else {
            return true;
        };
        let Some(table) = end_of_file.get_table(&key.table) else {
            return true;
        };
        table
            .foreign_keys()
            .find_map(|(name, columns)| (name == key.constraint).then_some(columns))
            .is_none_or(|columns| fk_coverage(end_of_file, table, columns) != Some(false))
    }

    /// The key after `units`: under the names their `ALTER TABLE ... RENAME
    /// TO` and `RENAME CONSTRAINT` statements give its table and constraint.
    /// A rename PostgreSQL would reject is followed like any other. `None`
    /// when one of them drops the key with `DROP CONSTRAINT`: a constraint
    /// of that name on the table afterwards is another key.
    fn followed_through(mut self, units: &[MigrationUnit]) -> Option<Self> {
        for stmt in units.iter().flat_map(|unit| &unit.statements) {
            match &stmt.node {
                IrNode::RenameTable { name, new_name, .. } if *name.relation() == self.table => {
                    self.table = self.table.in_same_schema(new_name.as_str());
                }
                IrNode::RenameConstraint {
                    table,
                    old_name,
                    new_name,
                } if *table.relation() == self.table && *old_name == self.constraint => {
                    self.constraint = new_name.clone();
                }
                IrNode::AlterTable(at)
                    if *at.name.relation() == self.table
                        && at.actions.iter().any(|action| {
                            matches!(
                                action,
                                AlterTableAction::DropConstraint { constraint_name }
                                    if *constraint_name == self.constraint
                            )
                        }) =>
                {
                    return None;
                }
                _ => {}
            }
        }
        Some(self)
    }
}

/// A finding for each foreign key the unit leaves without a covering index by
/// dropping the indexes that covered it, while the key itself stays and
/// still needs an index once the unit's source file is done
/// ([`fks_losing_coverage`]). The finding goes to the statement that ends the
/// key's coverage for the last time in the unit: the key is covered just
/// before the statement and not just after it. Each statement is judged
/// against `catalog_before` with the unit's earlier statements replayed on
/// top, so an index renamed or created earlier in the unit is found under the
/// name the statement drops it by. There is no finding when that statement
/// drops no covering index, as with `DETACH PARTITION`, which PGM501 does not
/// judge. A unit without a statement that can drop an index, or that loses no
/// key's coverage, is not replayed.
///
/// Each key is followed through the unit one statement at a time
/// ([`CoverageThroughUnit`]), so what is kept is a bounded amount per key,
/// whatever the number of statements and of indexes they drop.
fn fks_left_without_coverage_by_drops(
    rule: &impl Rule,
    statements: &[Located<IrNode>],
    added_fks: &[FkInfo],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    if !statements.iter().any(|stmt| may_drop_an_index(&stmt.node)) {
        return Vec::new();
    }
    let losing_coverage = fks_losing_coverage(added_fks, ctx);
    if losing_coverage.is_empty() {
        return Vec::new();
    }
    let mut coverage_of_each_fk: Vec<CoverageThroughUnit> = losing_coverage
        .iter()
        .map(|_| CoverageThroughUnit::default())
        .collect();
    for_each_with_state_before(ctx.catalog_before, statements, |state, stmt_index, stmt| {
        let drops = index_drops(state, stmt);
        for (fk, coverage) in losing_coverage.iter().zip(&mut coverage_of_each_fk) {
            coverage.reach(stmt_index, fk.before_statement(state, &drops));
        }
    });

    let mut findings: Vec<(usize, Finding)> = Vec::new();
    for (fk, coverage) in losing_coverage.iter().zip(coverage_of_each_fk) {
        let Some((stmt_index, dropping)) = coverage.last_drop_ending_coverage() else {
            continue;
        };
        let Some(stmt) = statements.get(stmt_index) else {
            continue;
        };
        let finding = rule.make_finding(
            finding_message!(
                "{dropping} leaves foreign key '{fk_name}' on '{table}({cols})' without a \
                 covering index. {sequential_scan_cost}",
                dropping,
                fk_name = fk.name,
                table = &fk.table.display_name,
                cols = listed_columns(fk.columns),
                sequential_scan_cost = sequential_scan_cost()
            ),
            ctx.file,
            &stmt.span,
        );
        findings.push((stmt_index, finding));
    }
    findings.sort_by_key(|(stmt_index, _)| *stmt_index);
    findings.into_iter().map(|(_, finding)| finding).collect()
}

/// The foreign keys whose coverage the unit loses: a key on a table of the
/// same name, with the same constraint name, in `catalog_before` and
/// `catalog_after`, that a usable index covers before the unit and none
/// after it ([`fk_coverage`]). A key the unit adds on the same table and
/// columns is left to [`added_fks_without_coverage`]. Coverage the unit adds
/// and takes away again, such as a temporary index for a backfill on a key
/// that had none, is not lost. Neither is coverage the rest of the unit's
/// source file gives back
/// ([`FkLosingCoverage::needs_no_index_at_end_of_file`]), which is looked at
/// only for a key the unit leaves uncovered. Ordered by table, then as the
/// table lists its keys.
fn fks_losing_coverage<'a>(
    added_fks: &[FkInfo],
    ctx: &LintContext<'a>,
) -> Vec<FkLosingCoverage<'a>> {
    let mut losing_coverage: Vec<FkLosingCoverage<'a>> = ctx
        .catalog_after
        .tables()
        .flat_map(|table| {
            table
                .foreign_keys()
                .map(move |(name, columns)| FkLosingCoverage {
                    table,
                    name,
                    columns,
                })
        })
        .filter(|fk| {
            !added_fks
                .iter()
                .any(|added| added.table_name == fk.table.name && added.columns == fk.columns)
        })
        .filter(|fk| fk_coverage(ctx.catalog_after, fk.table, fk.columns) == Some(false))
        .filter(|fk| {
            fk.in_catalog(ctx.catalog_before)
                .is_some_and(|(table, columns)| {
                    fk_coverage(ctx.catalog_before, table, columns) == Some(true)
                })
        })
        .filter(|fk| !fk.needs_no_index_at_end_of_file(ctx))
        .collect();
    losing_coverage.sort_by(|a, b| a.table.name.cmp(&b.table.name));
    losing_coverage
}

/// One foreign key losing coverage, followed through the statements of its
/// unit in order. It keeps the key as it was just before the latest statement
/// and the latest statement to end its coverage, and nothing of the
/// statements before those.
#[derive(Default)]
struct CoverageThroughUnit {
    before_latest_statement: Option<(usize, FkBeforeStatement)>,
    last_statement_ending_coverage: Option<(usize, Option<Message>)>,
}

impl CoverageThroughUnit {
    /// Take the key as it is just before the statement at `stmt_index`,
    /// which is also the key just after the statement before it.
    fn reach(&mut self, stmt_index: usize, fk: FkBeforeStatement) {
        self.leave_latest_statement(fk.covered);
        self.before_latest_statement = Some((stmt_index, fk));
    }

    /// Record the latest statement as one that ends the key's coverage when
    /// the key was covered just before it and is not just after it
    /// (`covered_after`).
    fn leave_latest_statement(&mut self, covered_after: Option<bool>) {
        let Some((stmt_index, before)) = self.before_latest_statement.take() else {
            return;
        };
        if before.covered == Some(true) && covered_after == Some(false) {
            self.last_statement_ending_coverage = Some((stmt_index, before.dropping));
        }
    }

    /// The statement that ends the key's coverage for the last time in the
    /// unit, by its index, with its drop of the covering indexes as a
    /// finding describes it ([`DropCause::describe`]). After the last
    /// statement the key is as `catalog_after` holds it: not covered, as
    /// [`fks_losing_coverage`] requires. `None` when no statement ends the
    /// key's coverage, or the last that does drops no index covering it.
    fn last_drop_ending_coverage(mut self) -> Option<(usize, Message)> {
        self.leave_latest_statement(Some(false));
        let (stmt_index, dropping) = self.last_statement_ending_coverage?;
        Some((stmt_index, dropping?))
    }
}

/// True for a statement [`index_drops`] can find a drop in. In a unit
/// without one, no statement can end a key's coverage by dropping its index.
fn may_drop_an_index(node: &IrNode) -> bool {
    match node {
        IrNode::DropIndex(_) => true,
        IrNode::AlterTable(at) => at.actions.iter().any(|action| {
            matches!(
                action,
                AlterTableAction::DropConstraint { .. } | AlterTableAction::DropColumn { .. }
            )
        }),
        _ => false,
    }
}

/// Whether an index on `index_table` counts as coverage for a foreign key on
/// `fk_table`, as [`fk_coverage`] counts it: an index on the key's own table,
/// or on its parent when the table is a partition that is not partitioned
/// itself.
fn index_table_counts_for(index_table: &RelationName, fk_table: &TableState) -> bool {
    *index_table == fk_table.name
        || (!fk_table.is_partitioned && fk_table.parent_table.as_ref() == Some(index_table))
}

/// Whether a foreign key over `fk_columns` on `table` has a covering index in
/// `catalog`, as [`TableState::has_indexed_fk_column`] judges one. A
/// partitioned table counts only its own recursive indexes. A partition child
/// without one of its own is covered by its parent's; `None` when that parent
/// is not in the catalog, so coverage is unknown.
fn fk_coverage(catalog: &Catalog, table: &TableState, fk_columns: &[String]) -> Option<bool> {
    if table.has_indexed_fk_column(fk_columns) {
        return Some(true);
    }
    match &table.parent_table {
        Some(parent) if !table.is_partitioned => catalog
            .get_table(parent)
            .map(|parent| parent.has_indexed_fk_column(fk_columns)),
        _ => Some(false),
    }
}

/// The statement that drops a set of indexes, as a finding describes it.
#[expect(clippy::enum_variant_names, reason = "we're okay with this")]
#[derive(Clone, Copy)]
enum DropCause<'s> {
    /// `DROP INDEX`.
    DropIndex,
    /// `ALTER TABLE ... DROP CONSTRAINT` of a PRIMARY KEY, UNIQUE or EXCLUDE
    /// constraint, which drops the index of the same name.
    DropConstraint(&'s str),
    /// `ALTER TABLE ... DROP COLUMN`, which drops every index on the column.
    DropColumn(&'s str),
}

impl DropCause<'_> {
    /// The start of a finding's message: the statement, and which of the
    /// indexes it drops, `index_names`, covered the foreign key.
    fn describe(&self, index_names: &[&str]) -> Message {
        let quoted = listed_quoted(index_names);
        let noun = if index_names.len() == 1 {
            "index"
        } else {
            "indexes"
        };
        match self {
            DropCause::DropIndex => finding_message!("Dropping {noun} {quoted}", noun, quoted),
            DropCause::DropConstraint(constraint) => {
                finding_message!(
                    "Dropping constraint '{constraint}' drops its index, which",
                    constraint
                )
            }
            DropCause::DropColumn(column) => {
                finding_message!(
                    "Dropping column '{column}' drops {noun} {quoted}, which",
                    column,
                    noun,
                    quoted
                )
            }
        }
    }
}

/// Indexes one statement drops from one table, as the catalog just before
/// the statement records them.
struct IndexDrop<'c, 's> {
    cause: DropCause<'s>,
    table: &'c RelationName,
    indexes: Vec<&'c IndexState>,
}

impl IndexDrop<'_, '_> {
    /// This drop as a finding describes it ([`DropCause::describe`]), with
    /// the indexes of it that cover a foreign key over `fk_columns` on
    /// `fk_table`, as the same catalog holds the key. `None` when none does,
    /// or the dropped indexes' table does not count for the key
    /// ([`index_table_counts_for`]). The description holds a bounded number
    /// of index names, and no name outlives the call.
    fn described_if_covering(
        &self,
        fk_table: &TableState,
        fk_columns: &[String],
    ) -> Option<Message> {
        if !index_table_counts_for(self.table, fk_table) {
            return None;
        }
        let index_names: Vec<&str> = self
            .indexes
            .iter()
            .filter(|idx| idx.covers_fk_column(fk_columns))
            .map(|idx| idx.name.as_str())
            .collect();
        (!index_names.is_empty()).then(|| self.cause.describe(&index_names))
    }
}

/// Every set of indexes `stmt` drops, looked up in `catalog`, the catalog
/// just before it: `DROP INDEX`, `DROP CONSTRAINT` of an index-backed
/// constraint, and `DROP COLUMN`, one per action of an `ALTER TABLE`, in
/// order. An index renamed or created earlier in the unit is in `catalog`
/// under the name the statement uses. `DROP INDEX` of a constraint's index
/// drops nothing here, as PostgreSQL rejects it (`cannot drop index ...
/// because constraint ... requires it`), and replay keeps the index.
fn index_drops<'c, 's>(catalog: &'c Catalog, stmt: &'s Located<IrNode>) -> Vec<IndexDrop<'c, 's>> {
    match &stmt.node {
        IrNode::DropIndex(di) => {
            let index = di.index_name.relation();
            let Some(table) = catalog
                .table_for_index(index)
                .and_then(|table| catalog.get_table(table))
            else {
                return Vec::new();
            };
            if table.constraint_backed_by(&index.name).is_some() {
                return Vec::new();
            }
            vec![IndexDrop {
                cause: DropCause::DropIndex,
                table: &table.name,
                indexes: table
                    .indexes
                    .iter()
                    .filter(|idx| idx.name == index.name)
                    .collect(),
            }]
        }
        IrNode::AlterTable(at) => {
            let Some(table) = catalog.get_table(at.name.relation()) else {
                return Vec::new();
            };
            at.actions
                .iter()
                .filter_map(|action| {
                    let (cause, indexes) = match action {
                        AlterTableAction::DropConstraint { constraint_name } => {
                            let backs_an_index = table
                                .constraints
                                .iter()
                                .any(|c| c.is_index_backed() && c.name() == constraint_name);
                            if !backs_an_index {
                                return None;
                            }
                            (
                                DropCause::DropConstraint(constraint_name.as_str()),
                                table
                                    .indexes
                                    .iter()
                                    .filter(|idx| idx.name == *constraint_name)
                                    .collect(),
                            )
                        }
                        AlterTableAction::DropColumn { name } => (
                            DropCause::DropColumn(name.as_str()),
                            table.indexes_involving_column(name),
                        ),
                        _ => return None,
                    };
                    Some(IndexDrop {
                        cause,
                        table: &table.name,
                        indexes,
                    })
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// A foreign key whose coverage the unit loses ([`fks_losing_coverage`]),
/// as `catalog_after` holds it.
struct FkLosingCoverage<'a> {
    table: &'a TableState,
    name: &'a str,
    columns: &'a [String],
}

impl FkLosingCoverage<'_> {
    /// The key's table and columns in `catalog`: the table of the same name,
    /// and its foreign key of the same name. `None` when `catalog` has no
    /// such table, or no such key on it.
    fn in_catalog<'c>(&self, catalog: &'c Catalog) -> Option<(&'c TableState, &'c [String])> {
        let table = catalog.get_table(&self.table.name)?;
        let columns = table
            .foreign_keys()
            .find_map(|(name, columns)| (name == self.name).then_some(columns))?;
        Some((table, columns))
    }

    /// Whether the key needs no index once the unit's source file is done:
    /// the judgement [`needs_no_index_at_end_of_file`] makes of a key the
    /// unit adds, on the same end-of-file catalog
    /// ([`FkAfterUnit::needs_no_index_after`]). False for the last unit of a
    /// file. The key is never on a temporary table: it is in
    /// `catalog_before`, which holds none.
    fn needs_no_index_at_end_of_file(&self, ctx: &LintContext<'_>) -> bool {
        let Some(end_of_file) = ctx.catalog_at_end_of_file() else {
            return false;
        };
        FkAfterUnit {
            table: self.table.name.clone(),
            constraint: self.name.to_string(),
        }
        .needs_no_index_after(ctx.units_in_rest_of_file(), end_of_file)
    }

    /// The key as `state`, the catalog just before a statement, holds it,
    /// with the last of the statement's `drops` that takes indexes covering
    /// it. The drop is looked for only while the key is covered, as no
    /// statement ends the coverage of a key that has none.
    fn before_statement(&self, state: &Catalog, drops: &[IndexDrop<'_, '_>]) -> FkBeforeStatement {
        let Some((table, columns)) = self.in_catalog(state) else {
            return FkBeforeStatement {
                covered: None,
                dropping: None,
            };
        };
        let covered = fk_coverage(state, table, columns);
        let dropping = if covered == Some(true) {
            drops
                .iter()
                .rev()
                .find_map(|drop| drop.described_if_covering(table, columns))
        } else {
            None
        };
        FkBeforeStatement { covered, dropping }
    }
}

/// A foreign key losing coverage, as the catalog holds it just before one
/// statement of the unit.
struct FkBeforeStatement {
    /// Whether a usable index covers the key ([`fk_coverage`]). `None` when
    /// the catalog has no such key just then, or cannot tell.
    covered: Option<bool>,
    /// The last drop of the statement that takes indexes covering the key,
    /// as a finding describes it ([`IndexDrop::described_if_covering`]).
    /// `None` also for a key that is not covered.
    dropping: Option<Message>,
}

/// A foreign key added in the current migration unit, with enough context
/// to report a finding.
struct FkInfo {
    table_name: RelationName,
    display_name: String,
    /// The name the constraint was written with, if any.
    constraint_name: Option<String>,
    columns: Vec<String>,
    span: SourceSpan,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::builder::CatalogBuilder;
    use crate::input::TransactionMode;
    use crate::parser::ir::*;
    use crate::parser::pg_query::parse_sql;
    use crate::pipeline::LintPipeline;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::*;
    use rstest::rstest;
    use std::path::PathBuf;

    /// The findings for linting `change` on top of `history`, each replayed
    /// as the pipeline replays one file, with `public` as the default schema.
    fn findings_for_change(history: &str, change: &str) -> Vec<Finding> {
        let before = catalog_from_sql(history);
        let after = catalog_from_sql(&format!("{history}\n{change}"));
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");
        RuleId::Pgm501.check(&normalized(parse_sql(change)), &ctx)
    }

    fn messages_for_change(history: &str, change: &str) -> Vec<String> {
        findings_for_change(history, change)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect()
    }

    fn lines_and_messages_for_change(history: &str, change: &str) -> Vec<(usize, String)> {
        findings_for_change(history, change)
            .into_iter()
            .map(|finding| (finding.start_line, finding.message.as_str().to_string()))
            .collect()
    }

    const ORDERS_WITH_COVERED_FK: &str = "
        CREATE TABLE customers (id int PRIMARY KEY);
        CREATE TABLE orders (
            id int PRIMARY KEY,
            customer_id int,
            CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id)
        );
        CREATE INDEX idx_orders_customer_id ON orders (customer_id);";

    const SCAN_COST: &str = "Queries joining or filtering on these columns, and referential \
                             integrity checks, cause sequential scans on the referencing table.";

    const ORDERS_WITH_FK_COVERED_BY_A_UNIQUE_CONSTRAINT: &str = "
        CREATE TABLE customers (id int PRIMARY KEY);
        CREATE TABLE orders (
            id int PRIMARY KEY,
            customer_id int,
            CONSTRAINT uq_orders_customer UNIQUE (customer_id),
            CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id)
        );";

    const ORDERS_WITH_FK_COVERED_BY_THE_PRIMARY_KEY: &str = "
        CREATE TABLE customers (id int PRIMARY KEY);
        CREATE TABLE orders (
            id int,
            customer_id int,
            CONSTRAINT orders_pkey PRIMARY KEY (customer_id, id),
            CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id)
        );";

    const ORDERS_WITH_FK_COVERED_BY_A_TWO_COLUMN_INDEX: &str = "
        CREATE TABLE customers (id int PRIMARY KEY);
        CREATE TABLE orders (
            id int PRIMARY KEY,
            customer_id int,
            legacy_code text,
            CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id)
        );
        CREATE INDEX idx_orders_customer_legacy ON orders (customer_id, legacy_code);";

    #[rstest]
    #[case::name_another_table_has(
        "customers_pkey",
        &["Foreign key on 'orders(customer_id)' has no covering index."]
    )]
    #[case::free_name("orders_customer_id_idx", &[])]
    fn foreign_key_counts_an_index_created_after_it_unless_postgres_rejects_it(
        #[case] index: &str,
        #[case] expected_without_scan_cost: &[&str],
    ) {
        let messages = messages_for_change(
            "CREATE TABLE customers (id int PRIMARY KEY);
             CREATE TABLE orders (id int PRIMARY KEY, customer_id int);",
            &format!(
                "ALTER TABLE orders ADD CONSTRAINT fk_orders_customer
                     FOREIGN KEY (customer_id) REFERENCES customers (id);
                 CREATE INDEX {index} ON orders (customer_id);"
            ),
        );
        let expected: Vec<String> = expected_without_scan_cost
            .iter()
            .map(|message| format!("{message} {SCAN_COST}"))
            .collect();
        assert_eq!(messages, expected);
    }

    #[test]
    fn test_fk_no_index_fires() {
        let before = CatalogBuilder::new()
            .table("parent", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .table("child", |t| {
                t.column("id", "integer", false)
                    .column("pid", "integer", false)
                    .pk(&["id"]);
            })
            .build();
        // After: child has FK but no index
        let after = CatalogBuilder::new()
            .table("parent", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .table("child", |t| {
                t.column("id", "integer", false)
                    .column("pid", "integer", false)
                    .pk(&["id"])
                    .fk("fk_parent", &["pid"], "parent", &["id"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("child"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_parent".to_string()),
                    columns: vec!["pid".to_string()],
                    ref_table: QualifiedName::unqualified("parent"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                },
            )],
        }))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_fk_no_index_message_leads_with_query_cost_and_narrows_update_clause() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("child", |t| {
                t.column("pid", "integer", false)
                    .fk("fk_parent", &["pid"], "parent", &["id"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("child"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_parent".to_string()),
                    columns: vec!["pid".to_string()],
                    ref_table: QualifiedName::unqualified("parent"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                },
            )],
        }))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        let message = &findings[0].message;
        assert!(
            message.as_str().contains("joining or filtering"),
            "message should name query joins/filters as a seq-scan cause, \
             the more frequent one, not just constraint enforcement: {message:?}"
        );
        assert!(
            !message
                .as_str()
                .contains("deletes/updates on the referenced table"),
            "message must not imply any UPDATE on the referenced table triggers \
             the check — only deletes or updates to the referenced key do: {message:?}"
        );
    }

    #[test]
    fn test_fk_with_index_no_finding() {
        let before = CatalogBuilder::new()
            .table("parent", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .table("child", |t| {
                t.column("id", "integer", false)
                    .column("pid", "integer", false)
                    .pk(&["id"]);
            })
            .build();
        // After: child has FK AND index
        let after = CatalogBuilder::new()
            .table("parent", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .table("child", |t| {
                t.column("id", "integer", false)
                    .column("pid", "integer", false)
                    .pk(&["id"])
                    .fk("fk_parent", &["pid"], "parent", &["id"])
                    .index("idx_child_pid", &["pid"], false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("child"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_parent".to_string()),
                    columns: vec!["pid".to_string()],
                    ref_table: QualifiedName::unqualified("parent"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                },
            )],
        }))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_fk_reversed_index_order_no_finding() {
        let before = Catalog::new();
        // After: child has composite FK (a, b) but index is (b, a)
        let after = CatalogBuilder::new()
            .table("child", |t| {
                t.column("a", "integer", false)
                    .column("b", "integer", false)
                    .fk("fk_composite", &["a", "b"], "parent", &["x", "y"])
                    .index("idx_wrong_order", &["b", "a"], false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("child"))
                .with_columns(vec![
                    ColumnDef::test("a", "integer").with_nullable(false),
                    ColumnDef::test("b", "integer").with_nullable(false),
                ])
                .with_constraints(vec![TableConstraint::ForeignKey {
                    name: Some("fk_composite".to_string()),
                    columns: vec!["a".to_string(), "b".to_string()],
                    ref_table: QualifiedName::unqualified("parent"),
                    ref_columns: vec!["x".to_string(), "y".to_string()],
                    not_valid: false,
                }]),
        ))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "Reversed-order index (b, a) still fully covers FK (a, b) — column order doesn't matter for an equality-only lookup"
        );
    }

    #[test]
    fn test_fk_prefix_match_no_finding() {
        let before = Catalog::new();
        // After: FK (a, b) with index (a, b, c) — prefix covers it
        let after = CatalogBuilder::new()
            .table("child", |t| {
                t.column("a", "integer", false)
                    .column("b", "integer", false)
                    .column("c", "integer", false)
                    .fk("fk_composite", &["a", "b"], "parent", &["x", "y"])
                    .index("idx_abc", &["a", "b", "c"], false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("child"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_composite".to_string()),
                    columns: vec!["a".to_string(), "b".to_string()],
                    ref_table: QualifiedName::unqualified("parent"),
                    ref_columns: vec!["x".to_string(), "y".to_string()],
                    not_valid: false,
                },
            )],
        }))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_fk_on_partitioned_table_no_index_fires() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("parent_ref", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("ref_id", "integer", false)
                    .fk("fk_ref", &["ref_id"], "parent_ref", &["id"])
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_ref".to_string()),
                    columns: vec!["ref_id".to_string()],
                    ref_table: QualifiedName::unqualified("parent_ref"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                },
            )],
        }))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "FK on partitioned table without covering index should fire"
        );
    }

    #[test]
    fn test_fk_on_partition_child_suppressed() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("parent_ref", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("ref_id", "integer", false)
                    .fk("fk_ref", &["ref_id"], "parent_ref", &["id"])
                    .partition_of("orders_parent");
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_ref".to_string()),
                    columns: vec!["ref_id".to_string()],
                    ref_table: QualifiedName::unqualified("parent_ref"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                },
            )],
        }))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_fk_on_partitioned_table_via_create_table_fires() {
        // FK defined inline in CREATE TABLE on a partitioned table, no index.
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("ref_table", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("ref_id", "integer", false)
                    .fk("fk_ref", &["ref_id"], "ref_table", &["id"])
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("orders"))
                .with_columns(vec![
                    ColumnDef::test("id", "integer").with_nullable(false),
                    ColumnDef::test("ref_id", "integer").with_nullable(false),
                ])
                .with_constraints(vec![TableConstraint::ForeignKey {
                    name: Some("fk_ref".to_string()),
                    columns: vec!["ref_id".to_string()],
                    ref_table: QualifiedName::unqualified("ref_table"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                }])
                .with_partition_by(
                    crate::parser::ir::PartitionStrategy::Range,
                    vec!["id".to_string()],
                ),
        ))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "FK via CREATE TABLE on partitioned table without index should fire"
        );
    }

    #[test]
    fn test_fk_with_partial_index_fires() {
        let before = Catalog::new();
        // After: child has FK and a partial index covering the FK columns,
        // but partial indexes don't count for FK coverage.
        let after = CatalogBuilder::new()
            .table("child", |t| {
                t.column("pid", "integer", false)
                    .fk("fk_parent", &["pid"], "parent", &["id"])
                    .partial_index("idx_pid_active", &["pid"], false, "active = true");
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("child"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_parent".to_string()),
                    columns: vec!["pid".to_string()],
                    ref_table: QualifiedName::unqualified("parent"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                },
            )],
        }))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "Partial index should not satisfy FK coverage"
        );
    }

    #[test]
    fn test_fk_with_expression_index_fires() {
        let before = Catalog::new();
        // After: child has FK on (pid) but index is on (lower(pid::text)) — expression
        let after = CatalogBuilder::new()
            .table("child", |t| {
                t.column("pid", "integer", false)
                    .fk("fk_parent", &["pid"], "parent", &["id"])
                    .expression_index("idx_pid_expr", &["expr:lower(pid::text)"], false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("child"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_parent".to_string()),
                    columns: vec!["pid".to_string()],
                    ref_table: QualifiedName::unqualified("parent"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                },
            )],
        }))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "Expression index should not satisfy FK coverage"
        );
    }

    #[test]
    fn test_fk_on_partitioned_table_with_regular_index_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("parent_ref", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("ref_id", "integer", false)
                    .fk("fk_ref", &["ref_id"], "parent_ref", &["id"])
                    .index("idx_orders_ref_id", &["ref_id"], false)
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_ref".to_string()),
                    columns: vec!["ref_id".to_string()],
                    ref_table: QualifiedName::unqualified("parent_ref"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                },
            )],
        }))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "Recursive index on partitioned table should satisfy FK coverage"
        );
    }

    #[test]
    fn test_fk_partial_coverage_on_partitioned_table_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("ref_table", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .table("postings", |t| {
                t.column("transaction_id", "integer", false)
                    .column("partition_key", "integer", false)
                    .fk(
                        "fk_txn",
                        &["transaction_id", "partition_key"],
                        "ref_table",
                        &["id"],
                    )
                    .index("idx_txn", &["transaction_id"], false)
                    .partitioned_by(
                        crate::parser::ir::PartitionStrategy::Range,
                        &["partition_key"],
                    );
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("postings"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_txn".to_string()),
                    columns: vec!["transaction_id".to_string(), "partition_key".to_string()],
                    ref_table: QualifiedName::unqualified("ref_table"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                },
            )],
        }))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "Index on only one FK column still avoids a seq scan (Index Scan + Filter), \
             so PGM501 should not fire — this is the real production false positive"
        );
    }

    #[test]
    fn test_fk_on_partitioned_table_with_only_index_fires() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("parent_ref", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("ref_id", "integer", false)
                    .fk("fk_ref", &["ref_id"], "parent_ref", &["id"])
                    .only_index("idx_orders_ref_id", &["ref_id"], false)
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_ref".to_string()),
                    columns: vec!["ref_id".to_string()],
                    ref_table: QualifiedName::unqualified("parent_ref"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                },
            )],
        }))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "ON ONLY index should NOT satisfy FK coverage"
        );
    }

    #[test]
    fn test_fk_on_partitioned_table_after_attach_no_finding() {
        // ON ONLY index was created, then ALTER INDEX ATTACH flipped only to false.
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("parent_ref", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("ref_id", "integer", false)
                    .fk("fk_ref", &["ref_id"], "parent_ref", &["id"])
                    .index("idx_orders_ref_id", &["ref_id"], false) // only=false after attach
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_ref".to_string()),
                    columns: vec!["ref_id".to_string()],
                    ref_table: QualifiedName::unqualified("parent_ref"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                },
            )],
        }))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "After ATTACH, index should satisfy FK coverage"
        );
    }

    #[test]
    fn test_fk_on_partition_child_with_own_index_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("parent_ref", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("ref_id", "integer", false)
                    .fk("fk_ref", &["ref_id"], "parent_ref", &["id"])
                    .index("idx_child_ref_id", &["ref_id"], false)
                    .partition_of("orders_parent");
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_ref".to_string()),
                    columns: vec!["ref_id".to_string()],
                    ref_table: QualifiedName::unqualified("parent_ref"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                },
            )],
        }))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        assert!(findings.is_empty(), "Child with own index should not fire");
    }

    #[test]
    fn test_fk_with_gin_index_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("customer_id", "integer", false)
                    .pk(&["id"]);
            })
            .table("customers", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .build();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("customer_id", "integer", false)
                    .pk(&["id"])
                    .fk("fk_cust", &["customer_id"], "customers", &["id"])
                    .index_with_method("idx_gin_cust", &["customer_id"], false, "gin");
            })
            .table("customers", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_cust".to_string()),
                    columns: vec!["customer_id".to_string()],
                    ref_table: QualifiedName::unqualified("customers"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                },
            )],
        }))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "GIN index should NOT satisfy FK coverage — only btree indexes can"
        );
    }

    #[test]
    fn test_fk_with_gist_index_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("customer_id", "integer", false)
                    .pk(&["id"]);
            })
            .table("customers", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .build();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("customer_id", "integer", false)
                    .pk(&["id"])
                    .fk("fk_cust", &["customer_id"], "customers", &["id"])
                    .index_with_method("idx_gist_cust", &["customer_id"], false, "gist");
            })
            .table("customers", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_cust".to_string()),
                    columns: vec!["customer_id".to_string()],
                    ref_table: QualifiedName::unqualified("customers"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                },
            )],
        }))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "GiST index should NOT satisfy FK coverage — only btree indexes can"
        );
    }

    #[test]
    fn test_fk_on_partition_child_delegates_to_parent() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("parent_ref", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .table("orders_parent", |t| {
                t.column("id", "integer", false)
                    .column("ref_id", "integer", false)
                    .index("idx_parent_ref_id", &["ref_id"], false)
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .table("orders_child", |t| {
                t.column("id", "integer", false)
                    .column("ref_id", "integer", false)
                    .fk("fk_ref", &["ref_id"], "parent_ref", &["id"])
                    .partition_of("orders_parent");
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders_child"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_ref".to_string()),
                    columns: vec!["ref_id".to_string()],
                    ref_table: QualifiedName::unqualified("parent_ref"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                },
            )],
        }))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "Child should delegate to parent's recursive index"
        );
    }

    #[test]
    fn test_fk_on_partition_child_parent_only_index_fires() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("parent_ref", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .table("orders_parent", |t| {
                t.column("id", "integer", false)
                    .column("ref_id", "integer", false)
                    .only_index("idx_parent_ref_id", &["ref_id"], false)
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .table("orders_child", |t| {
                t.column("id", "integer", false)
                    .column("ref_id", "integer", false)
                    .fk("fk_ref", &["ref_id"], "parent_ref", &["id"])
                    .partition_of("orders_parent");
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders_child"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::ForeignKey {
                    name: Some("fk_ref".to_string()),
                    columns: vec!["ref_id".to_string()],
                    ref_table: QualifiedName::unqualified("parent_ref"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                },
            )],
        }))];

        let findings = RuleId::Pgm501.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "Parent's ON ONLY index should NOT satisfy child FK coverage"
        );
    }

    #[rstest]
    #[case::plain("DROP INDEX idx_orders_customer_id;")]
    #[case::concurrently("DROP INDEX CONCURRENTLY idx_orders_customer_id;")]
    #[case::if_exists("DROP INDEX IF EXISTS idx_orders_customer_id;")]
    fn dropping_the_only_covering_index_fires(#[case] change: &str) {
        let messages = messages_for_change(ORDERS_WITH_COVERED_FK, change);
        assert_eq!(
            messages,
            [format!(
                "Dropping index 'idx_orders_customer_id' leaves foreign key \
                 'fk_orders_customer' on 'orders(customer_id)' without a covering index. \
                 {SCAN_COST}"
            )]
        );
    }

    #[test]
    fn dropping_the_only_covering_index_snapshot() {
        let findings =
            findings_for_change(ORDERS_WITH_COVERED_FK, "DROP INDEX idx_orders_customer_id;");
        insta::assert_yaml_snapshot!(findings);
    }

    #[rstest]
    #[case::schema_a("schema_a", "schema_a.children")]
    #[case::schema_b("schema_b", "schema_b.children")]
    fn dropping_a_schemas_idx_fk_fires_for_that_schema_only(
        #[case] schema: &str,
        #[case] table: &str,
    ) {
        let history = "
            CREATE TABLE schema_a.parents (id int PRIMARY KEY);
            CREATE TABLE schema_a.children (
                id int PRIMARY KEY,
                parent_id int CONSTRAINT fk_parent REFERENCES schema_a.parents (id)
            );
            CREATE INDEX idx_fk ON schema_a.children (parent_id);
            CREATE TABLE schema_b.parents (id int PRIMARY KEY);
            CREATE TABLE schema_b.children (
                id int PRIMARY KEY,
                parent_id int CONSTRAINT fk_parent REFERENCES schema_b.parents (id)
            );
            CREATE INDEX idx_fk ON schema_b.children (parent_id);";

        let messages = messages_for_change(history, &format!("DROP INDEX {schema}.idx_fk;"));
        assert_eq!(
            messages,
            [format!(
                "Dropping index 'idx_fk' leaves foreign key 'fk_parent' on \
                 '{table}(parent_id)' without a covering index. {SCAN_COST}"
            )]
        );
    }

    #[test]
    fn unqualified_drop_index_fires_for_the_default_schema_only() {
        let history = "
            CREATE TABLE parents (id int PRIMARY KEY);
            CREATE TABLE children (
                id int PRIMARY KEY,
                parent_id int CONSTRAINT fk_parent REFERENCES parents (id)
            );
            CREATE INDEX idx_fk ON children (parent_id);
            CREATE TABLE schema_b.children (
                id int PRIMARY KEY,
                parent_id int CONSTRAINT fk_parent REFERENCES parents (id)
            );
            CREATE INDEX idx_fk ON schema_b.children (parent_id);";

        let messages = messages_for_change(history, "DROP INDEX idx_fk;");
        assert_eq!(
            messages,
            [format!(
                "Dropping index 'idx_fk' leaves foreign key 'fk_parent' on \
                 'children(parent_id)' without a covering index. {SCAN_COST}"
            )]
        );
    }

    #[rstest]
    #[case::unique(ORDERS_WITH_FK_COVERED_BY_A_UNIQUE_CONSTRAINT, "uq_orders_customer")]
    #[case::primary_key(ORDERS_WITH_FK_COVERED_BY_THE_PRIMARY_KEY, "orders_pkey")]
    fn dropping_a_constraint_whose_index_covered_the_fk_fires(
        #[case] history: &str,
        #[case] constraint_name: &str,
    ) {
        let messages = messages_for_change(
            history,
            &format!("ALTER TABLE orders DROP CONSTRAINT {constraint_name};"),
        );
        assert_eq!(
            messages,
            [format!(
                "Dropping constraint '{constraint_name}' drops its index, which leaves foreign \
                 key 'fk_orders_customer' on 'orders(customer_id)' without a covering index. \
                 {SCAN_COST}"
            )]
        );
    }

    #[test]
    fn dropping_a_column_of_the_only_covering_index_fires() {
        let messages = messages_for_change(
            ORDERS_WITH_FK_COVERED_BY_A_TWO_COLUMN_INDEX,
            "ALTER TABLE orders DROP COLUMN legacy_code;",
        );
        assert_eq!(
            messages,
            [format!(
                "Dropping column 'legacy_code' drops index 'idx_orders_customer_legacy', which \
                 leaves foreign key 'fk_orders_customer' on 'orders(customer_id)' without a \
                 covering index. {SCAN_COST}"
            )]
        );
    }

    #[test]
    fn dropping_a_column_that_takes_two_covering_indexes_names_both() {
        let history = format!(
            "{ORDERS_WITH_FK_COVERED_BY_A_TWO_COLUMN_INDEX}
             CREATE INDEX idx_orders_legacy_customer ON orders (legacy_code, customer_id);"
        );

        let messages = messages_for_change(&history, "ALTER TABLE orders DROP COLUMN legacy_code;");
        assert_eq!(
            messages,
            [format!(
                "Dropping column 'legacy_code' drops indexes 'idx_orders_customer_legacy', \
                 'idx_orders_legacy_customer', which leaves foreign key 'fk_orders_customer' on \
                 'orders(customer_id)' without a covering index. {SCAN_COST}"
            )]
        );
    }

    #[rstest]
    #[case::second_index_on_the_fk_column(
        "CREATE INDEX idx_orders_customer_created ON orders (customer_id, id);"
    )]
    #[case::index_containing_the_fk_column_anywhere(
        "CREATE INDEX idx_orders_id_customer ON orders (id, customer_id);"
    )]
    #[case::hash_index("CREATE INDEX idx_orders_customer_hash ON orders USING hash (customer_id);")]
    #[case::parenthesized_column(
        "CREATE INDEX idx_orders_customer_paren ON orders ((customer_id));"
    )]
    fn another_index_still_covering_the_fk_is_silent(#[case] second_index: &str) {
        let history = format!("{ORDERS_WITH_COVERED_FK}\n{second_index}");
        let messages = messages_for_change(&history, "DROP INDEX idx_orders_customer_id;");
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[rstest]
    #[case::partial_index(
        "CREATE INDEX idx_orders_customer_open ON orders (customer_id) WHERE id > 0;"
    )]
    #[case::gin_index("CREATE INDEX idx_orders_customer_gin ON orders USING gin (customer_id);")]
    #[case::parenthesized_expression(
        "CREATE INDEX idx_orders_customer_plus ON orders ((customer_id + 0));"
    )]
    fn an_index_that_does_not_count_as_coverage_does_not_keep_it(#[case] second_index: &str) {
        let history = format!("{ORDERS_WITH_COVERED_FK}\n{second_index}");
        let messages = messages_for_change(&history, "DROP INDEX idx_orders_customer_id;");
        assert_eq!(messages.len(), 1, "got {messages:?}");
    }

    #[rstest]
    #[case::drop_constraint_first(
        "ALTER TABLE orders DROP CONSTRAINT fk_orders_customer;
         DROP INDEX idx_orders_customer_id;"
    )]
    #[case::drop_constraint_after(
        "DROP INDEX idx_orders_customer_id;
         ALTER TABLE orders DROP CONSTRAINT fk_orders_customer;"
    )]
    #[case::drop_the_fk_column("ALTER TABLE orders DROP COLUMN customer_id;")]
    #[case::drop_the_table(
        "DROP INDEX idx_orders_customer_id;
         DROP TABLE orders;"
    )]
    fn fk_dropped_in_the_same_unit_is_silent(#[case] change: &str) {
        let messages = messages_for_change(ORDERS_WITH_COVERED_FK, change);
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[rstest]
    #[case::new_fk_on_the_same_column(
        "ALTER TABLE orders ADD CONSTRAINT fk_orders_customer_again
             FOREIGN KEY (customer_id) REFERENCES customers (id);
         DROP INDEX idx_orders_customer_id;"
    )]
    #[case::fk_dropped_and_added_back_under_its_name(
        "ALTER TABLE orders DROP CONSTRAINT fk_orders_customer;
         ALTER TABLE orders ADD CONSTRAINT fk_orders_customer
             FOREIGN KEY (customer_id) REFERENCES customers (id);
         DROP INDEX idx_orders_customer_id;"
    )]
    fn fk_added_in_the_same_unit_is_reported_once_by_the_add_check(#[case] change: &str) {
        let messages = messages_for_change(ORDERS_WITH_COVERED_FK, change);
        assert_eq!(
            messages,
            [format!(
                "Foreign key on 'orders(customer_id)' has no covering index. {SCAN_COST}"
            )]
        );
    }

    #[test]
    fn composite_fk_keeps_coverage_from_an_index_on_one_of_its_columns() {
        let history = "
            CREATE TABLE parents (a int, b int, PRIMARY KEY (a, b));
            CREATE TABLE children (
                id int PRIMARY KEY,
                a int,
                b int,
                CONSTRAINT fk_parent FOREIGN KEY (a, b) REFERENCES parents (a, b)
            );
            CREATE INDEX idx_children_a_b ON children (a, b);
            CREATE INDEX idx_children_b ON children (b);";

        let messages = messages_for_change(history, "DROP INDEX idx_children_a_b;");
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn composite_fk_losing_its_only_covering_index_fires_with_all_its_columns() {
        let history = "
            CREATE TABLE parents (a int, b int, PRIMARY KEY (a, b));
            CREATE TABLE children (
                id int PRIMARY KEY,
                a int,
                b int,
                CONSTRAINT fk_parent FOREIGN KEY (a, b) REFERENCES parents (a, b)
            );
            CREATE INDEX idx_children_b_id ON children (b, id);";

        let messages = messages_for_change(history, "DROP INDEX idx_children_b_id;");
        assert_eq!(
            messages,
            [format!(
                "Dropping index 'idx_children_b_id' leaves foreign key 'fk_parent' on \
                 'children(a, b)' without a covering index. {SCAN_COST}"
            )]
        );
    }

    #[test]
    fn dropping_two_covering_indexes_reports_once_on_the_last_drop() {
        let history = format!(
            "{ORDERS_WITH_COVERED_FK}
             CREATE INDEX idx_orders_customer_id_id ON orders (customer_id, id);"
        );

        let reported = lines_and_messages_for_change(
            &history,
            "DROP INDEX idx_orders_customer_id;\nDROP INDEX idx_orders_customer_id_id;",
        );
        assert_eq!(
            reported,
            [(
                2,
                format!(
                    "Dropping index 'idx_orders_customer_id_id' leaves foreign key \
                     'fk_orders_customer' on 'orders(customer_id)' without a covering index. \
                     {SCAN_COST}"
                )
            )]
        );
    }

    #[test]
    fn drop_index_of_a_constraints_index_is_silent_as_postgres_rejects_it() {
        let messages = messages_for_change(
            ORDERS_WITH_FK_COVERED_BY_A_UNIQUE_CONSTRAINT,
            "DROP INDEX uq_orders_customer;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[rstest]
    #[case::index_on_another_column("CREATE INDEX idx_orders_id ON orders (id);", "idx_orders_id")]
    #[case::fk_never_covered(
        "CREATE INDEX idx_customers_id ON customers (id);",
        "idx_customers_id"
    )]
    fn dropping_an_index_that_never_covered_the_fk_is_silent(
        #[case] unrelated_index: &str,
        #[case] index_name: &str,
    ) {
        let history = format!(
            "CREATE TABLE customers (id int PRIMARY KEY);
             CREATE TABLE orders (
                 id int PRIMARY KEY,
                 customer_id int,
                 CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id)
             );
             {unrelated_index}"
        );
        let messages = messages_for_change(&history, &format!("DROP INDEX {index_name};"));
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn dropping_a_partitioned_parents_index_fires_for_a_child_fk_it_covered() {
        let history = "
            CREATE TABLE refs (id int PRIMARY KEY);
            CREATE TABLE orders (id int, ref_id int) PARTITION BY RANGE (id);
            CREATE INDEX idx_orders_ref_id ON orders (ref_id);
            CREATE TABLE orders_2024 PARTITION OF orders FOR VALUES FROM (0) TO (100);
            ALTER TABLE orders_2024 ADD CONSTRAINT fk_ref FOREIGN KEY (ref_id) REFERENCES refs (id);";

        let messages = messages_for_change(history, "DROP INDEX idx_orders_ref_id;");
        assert_eq!(
            messages,
            [format!(
                "Dropping index 'idx_orders_ref_id' leaves foreign key 'fk_ref' on \
                 'orders_2024(ref_id)' without a covering index. {SCAN_COST}"
            )]
        );
    }

    #[test]
    fn dropping_a_partition_childs_own_index_is_silent_while_the_parent_covers_it() {
        let history = "
            CREATE TABLE refs (id int PRIMARY KEY);
            CREATE TABLE orders (id int, ref_id int) PARTITION BY RANGE (id);
            CREATE INDEX idx_orders_ref_id ON orders (ref_id);
            CREATE TABLE orders_2024 PARTITION OF orders FOR VALUES FROM (0) TO (100);
            CREATE INDEX idx_orders_2024_ref_id ON orders_2024 (ref_id);
            ALTER TABLE orders_2024 ADD CONSTRAINT fk_ref FOREIGN KEY (ref_id) REFERENCES refs (id);";

        let messages = messages_for_change(history, "DROP INDEX idx_orders_2024_ref_id;");
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn index_renamed_then_dropped_fires_on_the_drop_under_its_new_name() {
        let reported = lines_and_messages_for_change(
            ORDERS_WITH_COVERED_FK,
            "ALTER INDEX idx_orders_customer_id RENAME TO idx_orders_customer_id_old;
             DROP INDEX idx_orders_customer_id_old;",
        );
        assert_eq!(
            reported,
            [(
                2,
                format!(
                    "Dropping index 'idx_orders_customer_id_old' leaves foreign key \
                     'fk_orders_customer' on 'orders(customer_id)' without a covering index. \
                     {SCAN_COST}"
                )
            )]
        );
    }

    #[rstest]
    #[case::unique_renamed_by_rename_constraint(
        ORDERS_WITH_FK_COVERED_BY_A_UNIQUE_CONSTRAINT,
        "ALTER TABLE orders RENAME CONSTRAINT uq_orders_customer TO uq_orders_customer_old;",
        "uq_orders_customer_old"
    )]
    #[case::unique_renamed_by_alter_index(
        ORDERS_WITH_FK_COVERED_BY_A_UNIQUE_CONSTRAINT,
        "ALTER INDEX uq_orders_customer RENAME TO uq_orders_customer_old;",
        "uq_orders_customer_old"
    )]
    #[case::primary_key_renamed_by_rename_constraint(
        ORDERS_WITH_FK_COVERED_BY_THE_PRIMARY_KEY,
        "ALTER TABLE orders RENAME CONSTRAINT orders_pkey TO orders_pkey_old;",
        "orders_pkey_old"
    )]
    #[case::primary_key_renamed_by_alter_index(
        ORDERS_WITH_FK_COVERED_BY_THE_PRIMARY_KEY,
        "ALTER INDEX orders_pkey RENAME TO orders_pkey_old;",
        "orders_pkey_old"
    )]
    fn index_backed_constraint_renamed_then_dropped_fires_on_the_drop_under_its_new_name(
        #[case] history: &str,
        #[case] rename: &str,
        #[case] new_name: &str,
    ) {
        let reported = lines_and_messages_for_change(
            history,
            &format!(
                "{rename}
                 ALTER TABLE orders DROP CONSTRAINT {new_name};"
            ),
        );
        assert_eq!(
            reported,
            [(
                2,
                format!(
                    "Dropping constraint '{new_name}' drops its index, which leaves foreign key \
                     'fk_orders_customer' on 'orders(customer_id)' without a covering index. \
                     {SCAN_COST}"
                )
            )]
        );
    }

    #[test]
    fn index_created_renamed_and_dropped_in_the_unit_takes_the_finding_when_it_covered_last() {
        let reported = lines_and_messages_for_change(
            ORDERS_WITH_COVERED_FK,
            "CREATE INDEX idx_orders_customer_tmp ON orders (customer_id);
             DROP INDEX idx_orders_customer_id;
             ALTER INDEX idx_orders_customer_tmp RENAME TO idx_orders_customer_v2;
             DROP INDEX idx_orders_customer_v2;",
        );
        assert_eq!(
            reported,
            [(
                4,
                format!(
                    "Dropping index 'idx_orders_customer_v2' leaves foreign key \
                     'fk_orders_customer' on 'orders(customer_id)' without a covering index. \
                     {SCAN_COST}"
                )
            )]
        );
    }

    #[test]
    fn index_dropped_recreated_and_dropped_again_reports_the_second_drop() {
        let reported = lines_and_messages_for_change(
            ORDERS_WITH_COVERED_FK,
            "DROP INDEX idx_orders_customer_id;
             CREATE INDEX idx_orders_customer_id ON orders (customer_id);
             DROP INDEX idx_orders_customer_id;",
        );
        assert_eq!(
            reported,
            [(
                3,
                format!(
                    "Dropping index 'idx_orders_customer_id' leaves foreign key \
                     'fk_orders_customer' on 'orders(customer_id)' without a covering index. \
                     {SCAN_COST}"
                )
            )]
        );
    }

    #[rstest]
    #[case::rename_then_drop_with_another_index_covering(
        "CREATE INDEX idx_orders_customer_created ON orders (customer_id, id);",
        "ALTER INDEX idx_orders_customer_id RENAME TO idx_orders_customer_id_old;
         DROP INDEX idx_orders_customer_id_old;"
    )]
    #[case::rename_drop_then_create_a_replacement(
        "",
        "ALTER INDEX idx_orders_customer_id RENAME TO idx_orders_customer_id_old;
         DROP INDEX idx_orders_customer_id_old;
         CREATE INDEX idx_orders_customer_id ON orders (customer_id);"
    )]
    #[case::rename_create_a_replacement_then_drop(
        "",
        "ALTER INDEX idx_orders_customer_id RENAME TO idx_orders_customer_id_old;
         CREATE INDEX idx_orders_customer_id ON orders (customer_id);
         DROP INDEX idx_orders_customer_id_old;"
    )]
    #[case::drop_then_recreate(
        "",
        "DROP INDEX idx_orders_customer_id;
         CREATE INDEX idx_orders_customer_id ON orders (customer_id);"
    )]
    #[case::rename_of_the_covering_index_alone(
        "",
        "ALTER INDEX idx_orders_customer_id RENAME TO idx_orders_customer;"
    )]
    #[case::unrelated_index_renamed_then_dropped(
        "CREATE INDEX idx_orders_id ON orders (id);",
        "ALTER INDEX idx_orders_id RENAME TO idx_orders_id_old;
         DROP INDEX idx_orders_id_old;"
    )]
    fn fk_still_covered_at_the_end_of_the_unit_is_silent(
        #[case] more_history: &str,
        #[case] change: &str,
    ) {
        let history = format!("{ORDERS_WITH_COVERED_FK}\n{more_history}");
        let messages = messages_for_change(&history, change);
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn index_created_and_dropped_in_the_unit_is_silent_when_the_fk_had_no_coverage_before() {
        let history = "
            CREATE TABLE customers (id int PRIMARY KEY);
            CREATE TABLE orders (
                id int PRIMARY KEY,
                customer_id int,
                CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id)
            );";

        let messages = messages_for_change(
            history,
            "CREATE INDEX idx_orders_customer_backfill ON orders (customer_id);
             UPDATE orders SET customer_id = customer_id WHERE customer_id IS NULL;
             DROP INDEX idx_orders_customer_backfill;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn partitioned_parents_index_renamed_then_dropped_fires_for_a_child_fk_it_covered() {
        let history = "
            CREATE TABLE refs (id int PRIMARY KEY);
            CREATE TABLE orders (id int, ref_id int) PARTITION BY RANGE (id);
            CREATE INDEX idx_orders_ref_id ON orders (ref_id);
            CREATE TABLE orders_2024 PARTITION OF orders FOR VALUES FROM (0) TO (100);
            ALTER TABLE orders_2024 ADD CONSTRAINT fk_ref FOREIGN KEY (ref_id) REFERENCES refs (id);";

        let messages = messages_for_change(
            history,
            "ALTER INDEX idx_orders_ref_id RENAME TO idx_orders_ref_id_old;
             DROP INDEX idx_orders_ref_id_old;",
        );
        assert_eq!(
            messages,
            [format!(
                "Dropping index 'idx_orders_ref_id_old' leaves foreign key 'fk_ref' on \
                 'orders_2024(ref_id)' without a covering index. {SCAN_COST}"
            )]
        );
    }

    #[test]
    fn drop_that_leaves_the_parents_coverage_is_silent_though_a_later_detach_ends_it() {
        let history = "
            CREATE TABLE refs (id int PRIMARY KEY);
            CREATE TABLE orders (id int, ref_id int) PARTITION BY RANGE (id);
            CREATE INDEX idx_orders_ref_id ON orders (ref_id);
            CREATE TABLE orders_2024 PARTITION OF orders FOR VALUES FROM (0) TO (100);
            CREATE INDEX idx_orders_2024_ref_id ON orders_2024 (ref_id);
            ALTER TABLE orders_2024 ADD CONSTRAINT fk_ref FOREIGN KEY (ref_id) REFERENCES refs (id);";

        let messages = messages_for_change(
            history,
            "DROP INDEX idx_orders_2024_ref_id;
             ALTER TABLE orders DETACH PARTITION orders_2024;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn index_renamed_then_dropped_with_its_column_is_named_by_its_new_name() {
        let reported = lines_and_messages_for_change(
            ORDERS_WITH_FK_COVERED_BY_A_TWO_COLUMN_INDEX,
            "ALTER INDEX idx_orders_customer_legacy RENAME TO idx_orders_customer_legacy_old;
             ALTER TABLE orders DROP COLUMN legacy_code;",
        );
        assert_eq!(
            reported,
            [(
                2,
                format!(
                    "Dropping column 'legacy_code' drops index 'idx_orders_customer_legacy_old', \
                     which leaves foreign key 'fk_orders_customer' on 'orders(customer_id)' \
                     without a covering index. {SCAN_COST}"
                )
            )]
        );
    }

    #[test]
    fn constraint_added_using_the_covering_index_then_dropped_fires_on_the_drop() {
        let history = "
            CREATE TABLE customers (id int PRIMARY KEY);
            CREATE TABLE orders (
                id int PRIMARY KEY,
                customer_id int,
                CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id)
            );
            CREATE UNIQUE INDEX idx_orders_customer_id ON orders (customer_id);";

        let reported = lines_and_messages_for_change(
            history,
            "ALTER TABLE orders ADD CONSTRAINT uq_orders_customer
                 UNIQUE USING INDEX idx_orders_customer_id;
             ALTER TABLE orders DROP CONSTRAINT uq_orders_customer;",
        );
        assert_eq!(
            reported,
            [(
                3,
                format!(
                    "Dropping constraint 'uq_orders_customer' drops its index, which leaves \
                     foreign key 'fk_orders_customer' on 'orders(customer_id)' without a \
                     covering index. {SCAN_COST}"
                )
            )]
        );
    }

    #[test]
    fn drop_index_of_the_last_covering_index_fires_also_when_it_names_a_constraint_index_too() {
        let history = "
            CREATE TABLE customers (id int PRIMARY KEY);
            CREATE TABLE orders (
                id int PRIMARY KEY,
                customer_id int,
                code text CONSTRAINT uq_orders_code UNIQUE,
                CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id)
            );
            CREATE INDEX idx_orders_customer_id ON orders (customer_id);
            CREATE INDEX idx_orders_customer_id_id ON orders (customer_id, id);";
        let earlier_drop = "DROP INDEX idx_orders_customer_id;";

        let lost_coverage_on_line_2 = [(
            2,
            format!(
                "Dropping index 'idx_orders_customer_id_id' leaves foreign key \
                 'fk_orders_customer' on 'orders(customer_id)' without a covering index. \
                 {SCAN_COST}"
            ),
        )];

        let with_a_constraint_index = lines_and_messages_for_change(
            history,
            &format!("{earlier_drop}\nDROP INDEX idx_orders_customer_id_id, uq_orders_code;"),
        );
        assert_eq!(with_a_constraint_index, lost_coverage_on_line_2);

        let alone = lines_and_messages_for_change(
            history,
            &format!("{earlier_drop}\nDROP INDEX idx_orders_customer_id_id;"),
        );
        assert_eq!(alone, lost_coverage_on_line_2);
    }

    const CUSTOMERS_ORDERS_AND_INVOICES: &str = "
        CREATE TABLE customers (id int PRIMARY KEY);
        CREATE TABLE orders (id int PRIMARY KEY, customer_id int);
        CREATE TABLE invoices (id int PRIMARY KEY, customer_id int);";

    const ADD_ORDERS_CUSTOMER_FK: &str = "ALTER TABLE orders ADD CONSTRAINT fk_orders_customer
        FOREIGN KEY (customer_id) REFERENCES customers (id);";

    const INDEX_ORDERS_CUSTOMER_ID: &str =
        "CREATE INDEX idx_orders_customer_id ON orders (customer_id);";

    fn orders_customer_fk_has_no_covering_index() -> String {
        format!("Foreign key on 'orders(customer_id)' has no covering index. {SCAN_COST}")
    }

    /// PGM501's messages for each of `changed_units`, given as `(source
    /// file, SQL)` in history order and linted by one pipeline on top of
    /// `history`, each with the units after it as its later units.
    fn messages_per_changed_unit(
        history: &str,
        changed_units: &[(&str, &str)],
    ) -> Vec<Vec<String>> {
        let unit = |source_file: &str, sql: &str| MigrationUnit {
            id: source_file.to_string(),
            statements: normalized(parse_sql(sql)),
            source_file: PathBuf::from(source_file),
            source_line_offset: 1,
            changelog_file: None,
            transaction_mode: TransactionMode::OneTransactionPerFile,
            transaction_opt_out: crate::input::TransactionOptOut::ConfigSetting,
        };
        let mut pipeline = LintPipeline::new();
        pipeline.replay(&unit("history.sql", history));
        let units: Vec<MigrationUnit> = changed_units
            .iter()
            .map(|(source_file, sql)| unit(source_file, sql))
            .collect();
        units
            .iter()
            .enumerate()
            .map(|(index, unit)| {
                pipeline
                    .lint(unit, &units[index + 1..], &[RuleId::Pgm501])
                    .into_iter()
                    .map(|finding| finding.message.as_str().to_string())
                    .collect()
            })
            .collect()
    }

    /// [`messages_per_changed_unit`] for the changesets of one changelog file.
    fn messages_per_changeset(history: &str, changesets: &[&str]) -> Vec<Vec<String>> {
        let changed_units: Vec<(&str, &str)> = changesets
            .iter()
            .map(|sql| ("changelog.xml", *sql))
            .collect();
        messages_per_changed_unit(history, &changed_units)
    }

    const NO_MESSAGES: Vec<String> = Vec::new();

    #[rstest]
    #[case::create_index(INDEX_ORDERS_CUSTOMER_ID)]
    #[case::unique_constraint(
        "ALTER TABLE orders ADD CONSTRAINT uq_orders_customer UNIQUE (customer_id);"
    )]
    #[case::index_that_leads_with_another_column(
        "CREATE INDEX idx_orders_id_customer_id ON orders (id, customer_id);"
    )]
    fn foreign_key_is_not_reported_when_a_later_changeset_of_the_same_file_covers_it(
        #[case] covering_changeset: &str,
    ) {
        let messages = messages_per_changeset(
            CUSTOMERS_ORDERS_AND_INVOICES,
            &[ADD_ORDERS_CUSTOMER_FK, covering_changeset],
        );

        assert_eq!(messages, [NO_MESSAGES, NO_MESSAGES]);
    }

    #[test]
    fn foreign_key_of_a_new_table_is_not_reported_when_a_later_changeset_of_the_same_file_covers_it()
     {
        let messages = messages_per_changeset(
            "CREATE TABLE customers (id int PRIMARY KEY);",
            &[
                "CREATE TABLE orders (
                     id int PRIMARY KEY,
                     customer_id int REFERENCES customers (id),
                     billed_to int,
                     CONSTRAINT fk_orders_billed_to FOREIGN KEY (billed_to) REFERENCES customers (id)
                 );",
                "CREATE INDEX idx_orders_customer_id ON orders (customer_id);",
                "CREATE INDEX idx_orders_billed_to ON orders (billed_to);",
            ],
        );

        assert_eq!(messages, [NO_MESSAGES, NO_MESSAGES, NO_MESSAGES]);
    }

    #[test]
    fn foreign_key_is_not_reported_when_an_earlier_changeset_of_the_same_file_covers_it() {
        let messages = messages_per_changeset(
            CUSTOMERS_ORDERS_AND_INVOICES,
            &[INDEX_ORDERS_CUSTOMER_ID, ADD_ORDERS_CUSTOMER_FK],
        );

        assert_eq!(messages, [NO_MESSAGES, NO_MESSAGES]);
    }

    #[rstest]
    #[case::index_on_another_table(
        "CREATE INDEX idx_invoices_customer_id ON invoices (customer_id);"
    )]
    #[case::index_on_another_column("CREATE INDEX idx_orders_id ON orders (id);")]
    #[case::partial_index(
        "CREATE INDEX idx_orders_customer_id ON orders (customer_id) WHERE customer_id > 0;"
    )]
    #[case::gin_index("CREATE INDEX idx_orders_customer_id ON orders USING gin (customer_id);")]
    fn foreign_key_is_reported_when_no_later_changeset_of_the_same_file_covers_it(
        #[case] later_changeset: &str,
    ) {
        let messages = messages_per_changeset(
            CUSTOMERS_ORDERS_AND_INVOICES,
            &[ADD_ORDERS_CUSTOMER_FK, later_changeset],
        );

        assert_eq!(
            messages,
            [
                vec![orders_customer_fk_has_no_covering_index()],
                NO_MESSAGES
            ]
        );
    }

    #[test]
    fn foreign_key_is_reported_when_only_a_later_file_covers_it() {
        let messages = messages_per_changed_unit(
            CUSTOMERS_ORDERS_AND_INVOICES,
            &[
                ("002_add_fk.sql", ADD_ORDERS_CUSTOMER_FK),
                ("003_index.sql", INDEX_ORDERS_CUSTOMER_ID),
            ],
        );

        assert_eq!(
            messages,
            [
                vec![orders_customer_fk_has_no_covering_index()],
                NO_MESSAGES
            ]
        );
    }

    #[test]
    fn foreign_key_is_not_reported_when_its_file_covers_it_after_a_unit_of_another_file() {
        let messages = messages_per_changed_unit(
            CUSTOMERS_ORDERS_AND_INVOICES,
            &[
                ("orders.xml", ADD_ORDERS_CUSTOMER_FK),
                ("invoices.xml", "ALTER TABLE invoices ADD COLUMN note text;"),
                ("orders.xml", INDEX_ORDERS_CUSTOMER_ID),
            ],
        );

        assert_eq!(messages, [NO_MESSAGES, NO_MESSAGES, NO_MESSAGES]);
    }

    #[test]
    fn foreign_key_and_the_drop_are_both_reported_when_the_same_file_covers_the_key_and_drops_the_index_again()
     {
        let messages = messages_per_changeset(
            CUSTOMERS_ORDERS_AND_INVOICES,
            &[
                ADD_ORDERS_CUSTOMER_FK,
                INDEX_ORDERS_CUSTOMER_ID,
                "DROP INDEX idx_orders_customer_id;",
            ],
        );

        assert_eq!(
            messages,
            [
                vec![orders_customer_fk_has_no_covering_index()],
                NO_MESSAGES,
                vec![format!(
                    "Dropping index 'idx_orders_customer_id' leaves foreign key \
                     'fk_orders_customer' on 'orders(customer_id)' without a covering index. \
                     {SCAN_COST}"
                )],
            ]
        );
    }

    #[rstest]
    #[case::table_renamed(
        "ALTER TABLE orders RENAME TO purchases;
         CREATE INDEX idx_purchases_customer_id ON purchases (customer_id);"
    )]
    #[case::column_renamed(
        "ALTER TABLE orders RENAME COLUMN customer_id TO buyer_id;
         CREATE INDEX idx_orders_buyer_id ON orders (buyer_id);"
    )]
    #[case::table_and_constraint_renamed(
        "ALTER TABLE orders RENAME TO purchases;
         ALTER TABLE purchases RENAME CONSTRAINT fk_orders_customer TO fk_purchases_customer;
         ALTER TABLE purchases RENAME TO sales;
         CREATE INDEX idx_sales_customer_id ON sales (customer_id);"
    )]
    fn foreign_key_is_not_reported_when_a_later_changeset_renames_and_then_covers_it(
        #[case] renaming_and_covering_changeset: &str,
    ) {
        let messages = messages_per_changeset(
            CUSTOMERS_ORDERS_AND_INVOICES,
            &[ADD_ORDERS_CUSTOMER_FK, renaming_and_covering_changeset],
        );

        assert_eq!(messages, [NO_MESSAGES, NO_MESSAGES]);
    }

    #[test]
    fn unnamed_foreign_key_is_not_reported_when_a_later_changeset_renames_its_column_and_then_covers_it()
     {
        let messages = messages_per_changeset(
            CUSTOMERS_ORDERS_AND_INVOICES,
            &[
                "ALTER TABLE orders ADD FOREIGN KEY (customer_id) REFERENCES customers (id);",
                "ALTER TABLE orders RENAME COLUMN customer_id TO buyer_id;",
                "CREATE INDEX idx_orders_buyer_id ON orders (buyer_id);",
            ],
        );

        assert_eq!(messages, [NO_MESSAGES, NO_MESSAGES, NO_MESSAGES]);
    }

    #[test]
    fn foreign_key_is_reported_when_its_table_is_renamed_away_and_a_new_table_of_that_name_is_indexed()
     {
        let messages = messages_per_changeset(
            CUSTOMERS_ORDERS_AND_INVOICES,
            &[
                ADD_ORDERS_CUSTOMER_FK,
                "ALTER TABLE orders RENAME TO orders_old;
                 CREATE TABLE orders (id int PRIMARY KEY, customer_id int);
                 CREATE INDEX idx_orders_customer_id ON orders (customer_id);",
            ],
        );

        assert_eq!(
            messages,
            [
                vec![orders_customer_fk_has_no_covering_index()],
                NO_MESSAGES
            ]
        );
    }

    #[test]
    fn foreign_key_is_reported_when_its_column_is_renamed_and_a_new_column_of_that_name_is_indexed()
    {
        let messages = messages_per_changeset(
            CUSTOMERS_ORDERS_AND_INVOICES,
            &[
                ADD_ORDERS_CUSTOMER_FK,
                "ALTER TABLE orders RENAME COLUMN customer_id TO buyer_id;",
                "ALTER TABLE orders ADD COLUMN customer_id text;
                 CREATE INDEX idx_orders_customer_id ON orders (customer_id);",
            ],
        );

        assert_eq!(
            messages,
            [
                vec![orders_customer_fk_has_no_covering_index()],
                NO_MESSAGES,
                NO_MESSAGES
            ]
        );
    }

    #[rstest]
    #[case::after_an_index(&[INDEX_ORDERS_CUSTOMER_ID, "DROP TABLE orders;"])]
    #[case::without_an_index(&["DROP TABLE orders;"])]
    #[case::after_a_rename(&["ALTER TABLE orders RENAME TO purchases;", "DROP TABLE purchases;"])]
    fn foreign_key_is_not_reported_when_a_later_changeset_of_the_same_file_drops_its_table(
        #[case] later_changesets: &[&str],
    ) {
        let changesets = [&[ADD_ORDERS_CUSTOMER_FK], later_changesets].concat();

        let messages = messages_per_changeset(CUSTOMERS_ORDERS_AND_INVOICES, &changesets);

        assert_eq!(messages, vec![NO_MESSAGES; changesets.len()]);
    }

    #[rstest]
    #[case::drop_constraint("ALTER TABLE orders DROP CONSTRAINT fk_orders_customer;")]
    #[case::drop_column("ALTER TABLE orders DROP COLUMN customer_id;")]
    fn foreign_key_is_not_reported_when_a_later_changeset_of_the_same_file_drops_it(
        #[case] dropping_changeset: &str,
    ) {
        let messages = messages_per_changeset(
            CUSTOMERS_ORDERS_AND_INVOICES,
            &[ADD_ORDERS_CUSTOMER_FK, dropping_changeset],
        );

        assert_eq!(messages, [NO_MESSAGES, NO_MESSAGES]);
    }

    #[test]
    fn foreign_key_dropped_and_added_again_under_its_name_on_another_column_is_reported_once_by_the_later_changeset()
     {
        let messages = messages_per_changeset(
            "CREATE TABLE customers (id int PRIMARY KEY);
             CREATE TABLE orders (id int PRIMARY KEY, customer_id int, billed_to int);",
            &[
                ADD_ORDERS_CUSTOMER_FK,
                "ALTER TABLE orders
                     DROP CONSTRAINT fk_orders_customer,
                     ADD CONSTRAINT fk_orders_customer
                         FOREIGN KEY (billed_to) REFERENCES customers (id);",
                "CREATE TABLE notes (id int PRIMARY KEY);",
            ],
        );

        assert_eq!(
            messages,
            [
                NO_MESSAGES,
                vec![format!(
                    "Foreign key on 'orders(billed_to)' has no covering index. {SCAN_COST}"
                )],
                NO_MESSAGES,
            ]
        );
    }

    #[test]
    fn foreign_key_its_changeset_renames_away_is_judged_by_the_names_it_was_added_with() {
        let adding_then_renaming = format!(
            "{ADD_ORDERS_CUSTOMER_FK}
             ALTER TABLE orders RENAME CONSTRAINT fk_orders_customer TO fk_orders_buyer;"
        );

        let left_uncovered = messages_per_changeset(
            CUSTOMERS_ORDERS_AND_INVOICES,
            &[
                &adding_then_renaming,
                "ALTER TABLE orders DROP CONSTRAINT fk_orders_buyer;",
            ],
        );
        let columns_indexed = messages_per_changeset(
            CUSTOMERS_ORDERS_AND_INVOICES,
            &[&adding_then_renaming, INDEX_ORDERS_CUSTOMER_ID],
        );

        assert_eq!(
            left_uncovered,
            [
                vec![orders_customer_fk_has_no_covering_index()],
                NO_MESSAGES
            ]
        );
        assert_eq!(columns_indexed, [NO_MESSAGES, NO_MESSAGES]);
    }

    #[rstest]
    #[case::not_the_last_changeset_of_its_file(&["CREATE TABLE notes (id int PRIMARY KEY);"])]
    #[case::the_last_changeset_of_its_file(&[])]
    fn foreign_key_on_a_temporary_table_is_reported_wherever_its_changeset_is_in_the_file(
        #[case] later_changesets: &[&str],
    ) {
        let changesets = [
            &["CREATE TEMPORARY TABLE scratch (customer_id int REFERENCES customers (id));"],
            later_changesets,
        ]
        .concat();

        let messages = messages_per_changeset(CUSTOMERS_ORDERS_AND_INVOICES, &changesets);

        assert_eq!(
            messages.first(),
            Some(&vec![format!(
                "Foreign key on 'scratch(customer_id)' has no covering index. {SCAN_COST}"
            )])
        );
    }

    #[test]
    fn foreign_key_is_not_reported_when_its_table_ends_the_file_as_a_partition_of_a_parent_the_catalog_lacks()
     {
        let messages = messages_per_changeset(
            &format!(
                "{CUSTOMERS_ORDERS_AND_INVOICES}
                 CREATE SCHEMA archive;
                 CREATE TABLE archive.all_orders (id int, customer_id int) PARTITION BY RANGE (id);"
            ),
            &[
                ADD_ORDERS_CUSTOMER_FK,
                "ALTER TABLE archive.all_orders ATTACH PARTITION orders
                     FOR VALUES FROM (1) TO (100);",
                "DROP SCHEMA archive CASCADE;",
            ],
        );

        assert_eq!(messages, [NO_MESSAGES, NO_MESSAGES, NO_MESSAGES]);
    }

    #[test]
    fn foreign_key_on_an_unseen_table_is_reported_though_a_later_changeset_of_the_same_file_indexes_it()
     {
        let messages = messages_per_changeset(
            "CREATE TABLE customers (id int PRIMARY KEY);",
            &[
                "ALTER TABLE legacy_orders ADD CONSTRAINT fk_legacy_orders_customer
                     FOREIGN KEY (customer_id) REFERENCES customers (id);",
                "CREATE INDEX idx_legacy_orders_customer_id ON legacy_orders (customer_id);",
            ],
        );

        assert_eq!(
            messages,
            [
                vec![format!(
                    "Foreign key on 'legacy_orders(customer_id)' has no covering index that the \
                     linter knows of. {SCAN_COST} The linter has not seen 'legacy_orders' \
                     created in the migration history: it assumes the table exists and knows \
                     nothing else about it."
                )],
                NO_MESSAGES
            ]
        );
    }

    #[test]
    fn two_foreign_keys_added_by_one_changeset_report_only_the_one_no_later_changeset_covers() {
        let messages = messages_per_changeset(
            "CREATE TABLE customers (id int PRIMARY KEY);
             CREATE TABLE orders (id int PRIMARY KEY, customer_id int, billed_to int);",
            &[
                "ALTER TABLE orders
                     ADD CONSTRAINT fk_orders_customer
                         FOREIGN KEY (customer_id) REFERENCES customers (id),
                     ADD CONSTRAINT fk_orders_billed_to
                         FOREIGN KEY (billed_to) REFERENCES customers (id);",
                INDEX_ORDERS_CUSTOMER_ID,
            ],
        );

        assert_eq!(
            messages,
            [
                vec![format!(
                    "Foreign key on 'orders(billed_to)' has no covering index. {SCAN_COST}"
                )],
                NO_MESSAGES
            ]
        );
    }

    #[test]
    fn foreign_key_on_a_partitioned_table_is_reported_when_a_later_changeset_indexes_it_on_only() {
        let messages = messages_per_changeset(
            "CREATE TABLE customers (id int PRIMARY KEY);
             CREATE TABLE orders (id int, customer_id int) PARTITION BY RANGE (id);",
            &[
                ADD_ORDERS_CUSTOMER_FK,
                "CREATE INDEX idx_orders_customer_id ON ONLY orders (customer_id);",
            ],
        );

        assert_eq!(
            messages,
            [
                vec![orders_customer_fk_has_no_covering_index()],
                NO_MESSAGES
            ]
        );
    }

    #[test]
    fn two_changesets_of_one_file_each_leaving_a_key_uncovered_are_judged_at_the_same_end_of_file()
    {
        let messages = messages_per_changed_unit(
            "CREATE TABLE customers (id int PRIMARY KEY);
             CREATE TABLE orders (id int PRIMARY KEY, customer_id int, billed_to int);
             CREATE TABLE invoices (id int PRIMARY KEY, customer_id int);",
            &[
                ("orders.xml", ADD_ORDERS_CUSTOMER_FK),
                (
                    "invoices.xml",
                    "ALTER TABLE invoices ADD CONSTRAINT fk_invoices_customer
                         FOREIGN KEY (customer_id) REFERENCES customers (id);",
                ),
                (
                    "orders.xml",
                    "ALTER TABLE orders ADD CONSTRAINT fk_orders_billed_to
                         FOREIGN KEY (billed_to) REFERENCES customers (id);",
                ),
                (
                    "invoices.xml",
                    "CREATE INDEX idx_invoices_customer_id ON invoices (customer_id);",
                ),
                ("orders.xml", INDEX_ORDERS_CUSTOMER_ID),
                (
                    "later.xml",
                    "CREATE INDEX idx_orders_billed_to ON orders (billed_to);",
                ),
            ],
        );

        assert_eq!(
            messages,
            [
                NO_MESSAGES,
                NO_MESSAGES,
                vec![format!(
                    "Foreign key on 'orders(billed_to)' has no covering index. {SCAN_COST}"
                )],
                NO_MESSAGES,
                NO_MESSAGES,
                NO_MESSAGES,
            ]
        );
    }

    const DROP_ORDERS_CUSTOMER_ID_INDEX: &str = "DROP INDEX idx_orders_customer_id;";

    fn dropping_index_leaves_orders_customer_fk_uncovered(index: &str) -> String {
        format!(
            "Dropping index '{index}' leaves foreign key 'fk_orders_customer' on \
             'orders(customer_id)' without a covering index. {SCAN_COST}"
        )
    }

    #[rstest]
    #[case::create_index_under_another_name(
        "CREATE INDEX idx_orders_customer ON orders (customer_id);"
    )]
    #[case::create_index_under_the_same_name(INDEX_ORDERS_CUSTOMER_ID)]
    #[case::unique_constraint(
        "ALTER TABLE orders ADD CONSTRAINT uq_orders_customer UNIQUE (customer_id);"
    )]
    #[case::index_after_renaming_the_table(
        "ALTER TABLE orders RENAME TO purchases;
         CREATE INDEX idx_purchases_customer_id ON purchases (customer_id);"
    )]
    #[case::index_after_renaming_the_column_and_the_constraint(
        "ALTER TABLE orders RENAME COLUMN customer_id TO buyer_id;
         ALTER TABLE orders RENAME CONSTRAINT fk_orders_customer TO fk_orders_buyer;
         CREATE INDEX idx_orders_buyer_id ON orders (buyer_id);"
    )]
    fn dropped_covering_index_is_not_reported_when_a_later_changeset_of_the_same_file_covers_the_key_again(
        #[case] covering_changeset: &str,
    ) {
        let messages = messages_per_changeset(
            ORDERS_WITH_COVERED_FK,
            &[DROP_ORDERS_CUSTOMER_ID_INDEX, covering_changeset],
        );

        assert_eq!(messages, [NO_MESSAGES, NO_MESSAGES]);
    }

    #[test]
    fn dropped_covering_index_is_not_reported_when_the_last_changeset_of_the_file_covers_the_key_again()
     {
        let messages = messages_per_changeset(
            ORDERS_WITH_COVERED_FK,
            &[
                DROP_ORDERS_CUSTOMER_ID_INDEX,
                "ALTER TABLE orders ADD COLUMN note text;",
                "CREATE INDEX idx_orders_customer ON orders (customer_id);",
            ],
        );

        assert_eq!(messages, [NO_MESSAGES, NO_MESSAGES, NO_MESSAGES]);
    }

    #[test]
    fn dropped_covering_index_is_not_reported_when_its_own_changeset_creates_the_replacement() {
        let messages = messages_per_changeset(
            ORDERS_WITH_COVERED_FK,
            &[
                "DROP INDEX idx_orders_customer_id;
                 CREATE INDEX idx_orders_customer ON orders (customer_id);",
                "ALTER TABLE orders ADD COLUMN note text;",
            ],
        );

        assert_eq!(messages, [NO_MESSAGES, NO_MESSAGES]);
    }

    #[rstest]
    #[case::no_later_changeset(&[])]
    #[case::unrelated_changeset(&["ALTER TABLE orders ADD COLUMN note text;"])]
    #[case::index_on_another_column(&["CREATE INDEX idx_orders_id ON orders (id);"])]
    #[case::index_on_another_table(
        &["CREATE INDEX idx_customers_id ON customers (id);"]
    )]
    #[case::partial_index(
        &["CREATE INDEX idx_orders_customer ON orders (customer_id) WHERE customer_id > 0;"]
    )]
    #[case::gin_index(&["CREATE INDEX idx_orders_customer ON orders USING gin (customer_id);"])]
    #[case::replacement_dropped_again_by_its_own_changeset(
        &["CREATE INDEX idx_orders_customer ON orders (customer_id);
           DROP INDEX idx_orders_customer;"]
    )]
    fn dropped_covering_index_is_reported_when_no_later_changeset_of_the_same_file_covers_the_key(
        #[case] later_changesets: &[&str],
    ) {
        let changesets = [&[DROP_ORDERS_CUSTOMER_ID_INDEX], later_changesets].concat();

        let messages = messages_per_changeset(ORDERS_WITH_COVERED_FK, &changesets);

        let mut expected = vec![NO_MESSAGES; changesets.len()];
        expected[0] = vec![dropping_index_leaves_orders_customer_fk_uncovered(
            "idx_orders_customer_id",
        )];
        assert_eq!(messages, expected);
    }

    #[test]
    fn dropped_covering_index_is_reported_when_a_later_changeset_indexes_a_partitioned_table_on_only()
     {
        let messages = messages_per_changeset(
            "CREATE TABLE customers (id int PRIMARY KEY);
             CREATE TABLE orders (
                 id int,
                 customer_id int,
                 CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id)
             ) PARTITION BY RANGE (id);
             CREATE INDEX idx_orders_customer_id ON orders (customer_id);",
            &[
                DROP_ORDERS_CUSTOMER_ID_INDEX,
                "CREATE INDEX idx_orders_customer ON ONLY orders (customer_id);",
            ],
        );

        assert_eq!(
            messages,
            [
                vec![dropping_index_leaves_orders_customer_fk_uncovered(
                    "idx_orders_customer_id"
                )],
                NO_MESSAGES
            ]
        );
    }

    #[rstest]
    #[case::drop_constraint(&["ALTER TABLE orders DROP CONSTRAINT fk_orders_customer;"])]
    #[case::drop_column(&["ALTER TABLE orders DROP COLUMN customer_id;"])]
    #[case::drop_table(&["DROP TABLE orders;"])]
    #[case::drop_table_after_a_rename(
        &["ALTER TABLE orders RENAME TO purchases;", "DROP TABLE purchases;"]
    )]
    fn dropped_covering_index_is_not_reported_when_a_later_changeset_of_the_same_file_drops_the_key(
        #[case] later_changesets: &[&str],
    ) {
        let changesets = [&[DROP_ORDERS_CUSTOMER_ID_INDEX], later_changesets].concat();

        let messages = messages_per_changeset(ORDERS_WITH_COVERED_FK, &changesets);

        assert_eq!(messages, vec![NO_MESSAGES; changesets.len()]);
    }

    #[test]
    fn dropped_covering_index_is_reported_when_a_later_changeset_drops_the_key_and_adds_one_under_its_name()
     {
        let messages = messages_per_changeset(
            ORDERS_WITH_COVERED_FK,
            &[
                DROP_ORDERS_CUSTOMER_ID_INDEX,
                "ALTER TABLE orders DROP CONSTRAINT fk_orders_customer;
                 ALTER TABLE orders ADD CONSTRAINT fk_orders_customer
                     FOREIGN KEY (customer_id) REFERENCES customers (id);",
            ],
        );

        assert_eq!(
            messages,
            [
                NO_MESSAGES,
                vec![orders_customer_fk_has_no_covering_index()]
            ]
        );
    }

    #[rstest]
    #[case::drop_constraint_of_a_unique_constraint(
        ORDERS_WITH_FK_COVERED_BY_A_UNIQUE_CONSTRAINT,
        "ALTER TABLE orders DROP CONSTRAINT uq_orders_customer;",
        "Dropping constraint 'uq_orders_customer' drops its index, which"
    )]
    #[case::drop_constraint_of_the_primary_key(
        ORDERS_WITH_FK_COVERED_BY_THE_PRIMARY_KEY,
        "ALTER TABLE orders DROP CONSTRAINT orders_pkey;",
        "Dropping constraint 'orders_pkey' drops its index, which"
    )]
    #[case::drop_column(
        ORDERS_WITH_FK_COVERED_BY_A_TWO_COLUMN_INDEX,
        "ALTER TABLE orders DROP COLUMN legacy_code;",
        "Dropping column 'legacy_code' drops index 'idx_orders_customer_legacy', which"
    )]
    fn index_dropped_with_its_constraint_or_column_is_reported_unless_a_later_changeset_of_the_same_file_covers_the_key_again(
        #[case] history: &str,
        #[case] dropping_changeset: &str,
        #[case] dropping: &str,
    ) {
        let left_uncovered = messages_per_changeset(
            history,
            &[
                dropping_changeset,
                "CREATE INDEX idx_orders_id ON orders (id);",
            ],
        );
        assert_eq!(
            left_uncovered,
            [
                vec![format!(
                    "{dropping} leaves foreign key 'fk_orders_customer' on \
                     'orders(customer_id)' without a covering index. {SCAN_COST}"
                )],
                NO_MESSAGES
            ]
        );

        let covered_again = messages_per_changeset(
            history,
            &[
                dropping_changeset,
                "CREATE INDEX idx_orders_customer ON orders (customer_id);",
            ],
        );
        assert_eq!(covered_again, [NO_MESSAGES, NO_MESSAGES]);
    }

    #[test]
    fn two_foreign_keys_losing_coverage_report_only_the_one_no_later_changeset_covers_again() {
        let messages = messages_per_changeset(
            "CREATE TABLE customers (id int PRIMARY KEY);
             CREATE TABLE orders (
                 id int PRIMARY KEY,
                 customer_id int,
                 billed_to int,
                 CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id),
                 CONSTRAINT fk_orders_billed_to FOREIGN KEY (billed_to) REFERENCES customers (id)
             );
             CREATE INDEX idx_orders_customer_id ON orders (customer_id);
             CREATE INDEX idx_orders_billed_to ON orders (billed_to);",
            &[
                "DROP INDEX idx_orders_customer_id;
                 DROP INDEX idx_orders_billed_to;",
                "CREATE INDEX idx_orders_customer ON orders (customer_id);",
            ],
        );

        assert_eq!(
            messages,
            [
                vec![format!(
                    "Dropping index 'idx_orders_billed_to' leaves foreign key \
                     'fk_orders_billed_to' on 'orders(billed_to)' without a covering index. \
                     {SCAN_COST}"
                )],
                NO_MESSAGES
            ]
        );
    }

    #[test]
    fn one_index_covering_two_foreign_keys_is_reported_for_the_key_no_later_changeset_covers_again()
    {
        let messages = messages_per_changeset(
            "CREATE TABLE customers (id int PRIMARY KEY);
             CREATE TABLE orders (
                 id int PRIMARY KEY,
                 customer_id int,
                 billed_to int,
                 CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id),
                 CONSTRAINT fk_orders_billed_to FOREIGN KEY (billed_to) REFERENCES customers (id)
             );
             CREATE INDEX idx_orders_customers ON orders (customer_id, billed_to);",
            &[
                "DROP INDEX idx_orders_customers;",
                "CREATE INDEX idx_orders_billed_to ON orders (billed_to);",
            ],
        );

        assert_eq!(
            messages,
            [
                vec![dropping_index_leaves_orders_customer_fk_uncovered(
                    "idx_orders_customers"
                )],
                NO_MESSAGES
            ]
        );
    }

    #[test]
    fn dropped_covering_index_is_reported_when_only_a_later_file_covers_the_key_again() {
        let messages = messages_per_changed_unit(
            ORDERS_WITH_COVERED_FK,
            &[
                ("002_drop_index.sql", DROP_ORDERS_CUSTOMER_ID_INDEX),
                (
                    "003_index.sql",
                    "CREATE INDEX idx_orders_customer ON orders (customer_id);",
                ),
            ],
        );

        assert_eq!(
            messages,
            [
                vec![dropping_index_leaves_orders_customer_fk_uncovered(
                    "idx_orders_customer_id"
                )],
                NO_MESSAGES
            ]
        );
    }

    #[test]
    fn dropped_covering_index_is_reported_when_a_later_changeset_of_another_file_covers_the_key_after_its_file_ends()
     {
        let messages = messages_per_changed_unit(
            ORDERS_WITH_COVERED_FK,
            &[
                ("orders.xml", DROP_ORDERS_CUSTOMER_ID_INDEX),
                (
                    "customers.xml",
                    "ALTER TABLE customers ADD COLUMN note text;",
                ),
                ("orders.xml", "ALTER TABLE orders ADD COLUMN note text;"),
                (
                    "customers.xml",
                    "CREATE INDEX idx_orders_customer ON orders (customer_id);",
                ),
            ],
        );

        assert_eq!(
            messages,
            [
                vec![dropping_index_leaves_orders_customer_fk_uncovered(
                    "idx_orders_customer_id"
                )],
                NO_MESSAGES,
                NO_MESSAGES,
                NO_MESSAGES
            ]
        );
    }

    #[test]
    fn dropped_covering_index_is_not_reported_when_a_unit_of_another_file_covers_the_key_before_its_file_ends()
     {
        let messages = messages_per_changed_unit(
            ORDERS_WITH_COVERED_FK,
            &[
                ("orders.xml", DROP_ORDERS_CUSTOMER_ID_INDEX),
                (
                    "customers.xml",
                    "CREATE INDEX idx_orders_customer ON orders (customer_id);",
                ),
                ("orders.xml", "ALTER TABLE orders ADD COLUMN note text;"),
            ],
        );

        assert_eq!(messages, [NO_MESSAGES, NO_MESSAGES, NO_MESSAGES]);
    }

    #[test]
    fn each_changeset_that_drops_the_covering_index_is_reported_when_the_file_ends_with_the_key_uncovered()
     {
        let messages = messages_per_changeset(
            ORDERS_WITH_COVERED_FK,
            &[
                DROP_ORDERS_CUSTOMER_ID_INDEX,
                "CREATE INDEX idx_orders_customer ON orders (customer_id);",
                "DROP INDEX idx_orders_customer;",
            ],
        );

        assert_eq!(
            messages,
            [
                vec![dropping_index_leaves_orders_customer_fk_uncovered(
                    "idx_orders_customer_id"
                )],
                NO_MESSAGES,
                vec![dropping_index_leaves_orders_customer_fk_uncovered(
                    "idx_orders_customer"
                )],
            ]
        );
    }

    #[test]
    fn dropped_parent_index_is_not_reported_for_a_partitions_key_when_a_later_changeset_indexes_the_parent_again()
     {
        let messages = messages_per_changeset(
            "CREATE TABLE customers (id int PRIMARY KEY);
             CREATE TABLE orders (id int, customer_id int) PARTITION BY RANGE (id);
             CREATE TABLE orders_2026 PARTITION OF orders FOR VALUES FROM (0) TO (1000);
             ALTER TABLE orders_2026 ADD CONSTRAINT fk_orders_2026_customer
                 FOREIGN KEY (customer_id) REFERENCES customers (id);
             CREATE INDEX idx_orders_customer_id ON orders (customer_id);",
            &[
                DROP_ORDERS_CUSTOMER_ID_INDEX,
                "CREATE INDEX idx_orders_customer ON orders (customer_id);",
            ],
        );

        assert_eq!(messages, [NO_MESSAGES, NO_MESSAGES]);
    }

    #[test]
    fn dropped_covering_index_and_the_new_key_are_both_reported_when_a_later_changeset_recreates_the_table_with_the_key_uncovered()
     {
        let messages = messages_per_changeset(
            ORDERS_WITH_COVERED_FK,
            &[
                DROP_ORDERS_CUSTOMER_ID_INDEX,
                "DROP TABLE orders;
                 CREATE TABLE orders (
                     id int PRIMARY KEY,
                     customer_id int,
                     CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id)
                 );",
            ],
        );

        assert_eq!(
            messages,
            [
                vec![dropping_index_leaves_orders_customer_fk_uncovered(
                    "idx_orders_customer_id"
                )],
                vec![orders_customer_fk_has_no_covering_index()],
            ]
        );
    }

    #[test]
    fn dropped_covering_index_is_not_reported_when_a_later_changeset_renames_the_table_onto_a_taken_name()
     {
        let messages = messages_per_changeset(
            ORDERS_WITH_COVERED_FK,
            &[
                DROP_ORDERS_CUSTOMER_ID_INDEX,
                "ALTER TABLE orders RENAME TO customers;",
            ],
        );

        assert_eq!(messages, [NO_MESSAGES, NO_MESSAGES]);
    }

    fn numbered_columns(count: usize) -> Vec<String> {
        (1..=count).map(|n| format!("c{n}")).collect()
    }

    fn int_columns(columns: &[String]) -> String {
        columns
            .iter()
            .map(|column| format!("{column} int"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    #[test]
    fn foreign_key_columns_beyond_the_thirty_second_are_counted_and_not_written() {
        let columns = numbered_columns(34);
        let key = columns.join(", ");
        let messages = messages_for_change(
            &format!(
                "CREATE TABLE wide_parent ({}, UNIQUE ({key}));",
                int_columns(&columns)
            ),
            &format!(
                "CREATE TABLE wide_child ({}, CONSTRAINT wide_fk FOREIGN KEY ({key}) \
                 REFERENCES wide_parent ({key}));",
                int_columns(&columns)
            ),
        );
        insta::assert_yaml_snapshot!(messages);
    }

    fn wide_child_with_a_fk_covered_by_twelve_indexes(fk_column_count: usize) -> String {
        let columns = numbered_columns(fk_column_count);
        let key = columns.join(", ");
        let indexes: String = (1..=12)
            .map(|n| format!("CREATE INDEX idx_{n} ON wide_child (note, c1);\n"))
            .collect();
        format!(
            "CREATE TABLE wide_parent ({parent_columns}, UNIQUE ({key}));
             CREATE TABLE wide_child ({child_columns}, note text, CONSTRAINT wide_fk \
             FOREIGN KEY ({key}) REFERENCES wide_parent ({key}));
             {indexes}",
            parent_columns = int_columns(&columns),
            child_columns = int_columns(&columns),
        )
    }

    #[test]
    fn key_columns_beyond_the_thirty_second_are_counted_and_not_written_where_a_drop_index_ends_the_coverage()
     {
        let messages = messages_for_change(
            &wide_child_with_a_fk_covered_by_twelve_indexes(34),
            "DROP INDEX idx_1, idx_2, idx_3, idx_4, idx_5, idx_6, idx_7, idx_8, idx_9, idx_10, \
             idx_11, idx_12;",
        );
        insta::assert_yaml_snapshot!(messages);
    }

    #[test]
    fn indexes_a_dropped_column_takes_beyond_the_tenth_are_counted_and_not_named() {
        let messages = messages_for_change(
            &wide_child_with_a_fk_covered_by_twelve_indexes(2),
            "ALTER TABLE wide_child DROP COLUMN note;",
        );
        insta::assert_yaml_snapshot!(messages);
    }

    #[test]
    fn eleven_indexes_a_dropped_column_takes_are_all_named() {
        let indexes: String = (1..=11)
            .map(|n| format!("CREATE INDEX idx_{n} ON orders (legacy_code, customer_id);\n"))
            .collect();
        let history = format!(
            "CREATE TABLE customers (id int PRIMARY KEY);
             CREATE TABLE orders (
                 id int PRIMARY KEY,
                 customer_id int,
                 legacy_code int,
                 CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id)
             );
             {indexes}"
        );

        let messages = messages_for_change(&history, "ALTER TABLE orders DROP COLUMN legacy_code;");
        assert_eq!(
            messages,
            [format!(
                "Dropping column 'legacy_code' drops indexes 'idx_1', 'idx_2', 'idx_3', 'idx_4', \
                 'idx_5', 'idx_6', 'idx_7', 'idx_8', 'idx_9', 'idx_10', 'idx_11', which leaves \
                 foreign key 'fk_orders_customer' on 'orders(customer_id)' without a covering \
                 index. {SCAN_COST}"
            )]
        );
    }

    const ORDERS_WITH_TWO_COVERED_FKS: &str = "
        CREATE TABLE customers (id int PRIMARY KEY);
        CREATE TABLE warehouses (id int PRIMARY KEY);
        CREATE TABLE orders (
            id int PRIMARY KEY,
            customer_id int,
            warehouse_id int,
            legacy_code int,
            batch_code int,
            CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id),
            CONSTRAINT fk_orders_warehouse FOREIGN KEY (warehouse_id) REFERENCES warehouses (id)
        );
        CREATE INDEX idx_orders_customer_id ON orders (customer_id);
        CREATE INDEX idx_orders_warehouse_id ON orders (warehouse_id);";

    #[test]
    fn two_foreign_keys_losing_coverage_at_different_statements_are_each_reported_on_their_own_drop()
     {
        let reported = lines_and_messages_for_change(
            ORDERS_WITH_TWO_COVERED_FKS,
            "DROP INDEX idx_orders_warehouse_id;
             ALTER TABLE orders ADD COLUMN note text;
             DROP INDEX idx_orders_customer_id;",
        );
        assert_eq!(
            reported,
            [
                (
                    1,
                    format!(
                        "Dropping index 'idx_orders_warehouse_id' leaves foreign key \
                         'fk_orders_warehouse' on 'orders(warehouse_id)' without a covering \
                         index. {SCAN_COST}"
                    )
                ),
                (
                    3,
                    format!(
                        "Dropping index 'idx_orders_customer_id' leaves foreign key \
                         'fk_orders_customer' on 'orders(customer_id)' without a covering \
                         index. {SCAN_COST}"
                    )
                ),
            ]
        );
    }

    #[test]
    fn one_statement_dropping_two_columns_names_the_indexes_the_last_of_them_takes() {
        let history = "
            CREATE TABLE customers (id int PRIMARY KEY);
            CREATE TABLE orders (
                id int PRIMARY KEY,
                customer_id int,
                legacy_code int,
                batch_code int,
                CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id)
            );
            CREATE INDEX idx_orders_legacy_customer ON orders (legacy_code, customer_id);
            CREATE INDEX idx_orders_batch_customer ON orders (batch_code, customer_id);";

        let messages = messages_for_change(
            history,
            "ALTER TABLE orders DROP COLUMN legacy_code, DROP COLUMN batch_code;",
        );
        assert_eq!(
            messages,
            [format!(
                "Dropping column 'batch_code' drops index 'idx_orders_batch_customer', which \
                 leaves foreign key 'fk_orders_customer' on 'orders(customer_id)' without a \
                 covering index. {SCAN_COST}"
            )]
        );
    }

    #[test]
    fn coverage_dropped_while_the_key_is_already_uncovered_is_reported_on_the_earlier_drop() {
        let reported = lines_and_messages_for_change(
            ORDERS_WITH_COVERED_FK,
            "DROP INDEX idx_orders_customer_id;
             DROP INDEX IF EXISTS idx_orders_customer_id;",
        );
        assert_eq!(
            reported,
            [(
                1,
                format!(
                    "Dropping index 'idx_orders_customer_id' leaves foreign key \
                     'fk_orders_customer' on 'orders(customer_id)' without a covering index. \
                     {SCAN_COST}"
                )
            )]
        );
    }

    #[test]
    fn dropped_column_names_only_the_index_that_covered_the_key_among_the_indexes_it_takes() {
        let history = "
            CREATE TABLE customers (id int PRIMARY KEY);
            CREATE TABLE orders (
                id int PRIMARY KEY,
                customer_id int,
                legacy int,
                CONSTRAINT fk_c FOREIGN KEY (customer_id) REFERENCES customers (id)
            );
            CREATE INDEX idx_cover ON orders (legacy, customer_id);
            CREATE INDEX idx_other ON orders (legacy);";

        let messages = messages_for_change(history, "ALTER TABLE orders DROP COLUMN legacy;");
        assert_eq!(
            messages,
            [format!(
                "Dropping column 'legacy' drops index 'idx_cover', which leaves foreign key \
                 'fk_c' on 'orders(customer_id)' without a covering index. {SCAN_COST}"
            )]
        );
    }

    #[test]
    fn coverage_lost_again_while_the_table_is_renamed_away_is_reported_on_the_earlier_drop() {
        let reported = lines_and_messages_for_change(
            ORDERS_WITH_COVERED_FK,
            "DROP INDEX idx_orders_customer_id;
             CREATE INDEX idx_orders_customer_backfill ON orders (customer_id);
             ALTER TABLE orders RENAME TO orders_moving;
             DROP INDEX idx_orders_customer_backfill;
             ALTER TABLE orders_moving RENAME TO orders;",
        );
        assert_eq!(
            reported,
            [(
                1,
                format!(
                    "Dropping index 'idx_orders_customer_id' leaves foreign key \
                     'fk_orders_customer' on 'orders(customer_id)' without a covering index. \
                     {SCAN_COST}"
                )
            )]
        );
    }

    #[test]
    fn dropped_covering_index_is_reported_when_the_table_is_then_renamed_away_and_back() {
        let reported = lines_and_messages_for_change(
            ORDERS_WITH_COVERED_FK,
            "DROP INDEX idx_orders_customer_id;
             ALTER TABLE orders RENAME TO orders_moving;
             ALTER TABLE orders_moving RENAME TO orders;",
        );
        assert_eq!(
            reported,
            [(
                1,
                format!(
                    "Dropping index 'idx_orders_customer_id' leaves foreign key \
                     'fk_orders_customer' on 'orders(customer_id)' without a covering index. \
                     {SCAN_COST}"
                )
            )]
        );
    }
}
