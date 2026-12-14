//! Table catalog types
//!
//! The catalog represents the database schema state at a point in migration history.
//! It's built by replaying migrations in order.

use crate::catalog::generated_names::TakenNames;
use crate::names::RelationName;
use crate::parser::ir::{DefaultExpr, IndexColumn, IndexKeyOptions, PartitionStrategy, TypeName};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    /// Each table is shared with the copies of the catalog until one of them
    /// changes it ([`get_table_mut`](Self::get_table_mut)), so a copy costs
    /// its names and not the columns, indexes and constraints of every
    /// table.
    tables: HashMap<RelationName, Arc<TableState>>,
    /// Reverse lookup: index → owning table. An index lives in its table's
    /// schema, so every key has the same schema as the table it maps to.
    index_to_table: HashMap<RelationName, RelationName>,
    /// Names the replayed history has used for a relation that `tables` does
    /// not hold: a permanent table it dropped or renamed away, and a relation
    /// made by a statement replay does not model
    /// ([`record_relation_without_state`](Self::record_relation_without_state)).
    /// A name leaves the set when a table of that name enters `tables`.
    seen_without_state: HashSet<RelationName>,
}

impl Catalog {
    pub fn new() -> Self {
        Self::default()
    }

    /// Look up a table by its schema-qualified name.
    pub fn get_table(&self, name: &RelationName) -> Option<&TableState> {
        self.tables.get(name).map(Arc::as_ref)
    }

    pub(crate) fn get_table_mut(&mut self, name: &RelationName) -> Option<&mut TableState> {
        self.tables.get_mut(name).map(Arc::make_mut)
    }

    /// True if a table with this schema-qualified name exists.
    pub fn has_table(&self, name: &RelationName) -> bool {
        self.tables.contains_key(name)
    }

    /// True if the replayed history has had a relation of this name: a
    /// table or index the catalog holds
    /// ([`has_relation_named`](Self::has_relation_named)), a permanent table
    /// it held and then dropped or renamed away, or a relation made by a
    /// statement replay does not model (`CREATE TABLE ... AS`,
    /// `SELECT ... INTO`, `CREATE MATERIALIZED VIEW`, `CREATE VIEW`,
    /// `CREATE SEQUENCE`, `CREATE FOREIGN TABLE`, `CREATE TYPE ... AS`).
    /// False for a table that was there before the history starts, which no
    /// replayed statement creates.
    pub fn has_seen_relation(&self, name: &RelationName) -> bool {
        self.seen_without_state.contains(name) || self.has_relation_named(name)
    }

    /// True if `name` is one the history has used for a relation the
    /// catalog holds no table for (see `seen_without_state`).
    pub(crate) fn is_seen_without_state(&self, name: &RelationName) -> bool {
        self.seen_without_state.contains(name)
    }

    /// The names the history has used for a relation the catalog holds no
    /// table for, in no order.
    #[cfg(test)]
    pub(crate) fn names_seen_without_state(&self) -> impl Iterator<Item = &RelationName> {
        self.seen_without_state.iter()
    }

    /// Record that the history creates a relation called `name` whose
    /// columns, indexes and constraints the catalog does not model. It gets
    /// no [`TableState`]; [`has_seen_relation`](Self::has_seen_relation)
    /// is true for it from here on.
    pub(crate) fn record_relation_without_state(&mut self, name: &RelationName) {
        if !self.tables.contains_key(name) {
            self.seen_without_state.insert(name.clone());
        }
    }

    pub(crate) fn insert_table(&mut self, table: TableState) {
        for idx in &table.indexes {
            self.index_to_table
                .insert(table.name.in_same_schema(&idx.name), table.name.clone());
        }
        self.seen_without_state.remove(&table.name);
        self.tables.insert(table.name.clone(), Arc::new(table));
    }

    /// Remove a table, and the reverse-lookup entries of its indexes that
    /// still point at it. An entry another table re-registered under the
    /// same key stays. The name of a permanent table stays one the history
    /// has seen ([`has_seen_relation`](Self::has_seen_relation)); a
    /// temporary table's does not, as its name means nothing once its
    /// session has ended.
    pub(crate) fn remove_table(&mut self, name: &RelationName) -> Option<TableState> {
        let table = Arc::unwrap_or_clone(self.tables.remove(name)?);
        for idx in &table.indexes {
            self.unregister_index(&table.name.in_same_schema(&idx.name), &table.name);
        }
        if !table.name.is_temporary() {
            self.seen_without_state.insert(table.name.clone());
        }
        Some(table)
    }

    /// Remove every temporary table ([`RelationName::is_temporary`]), with
    /// its indexes.
    pub(crate) fn remove_temporary_tables(&mut self) {
        let temporary: Vec<RelationName> = self
            .tables
            .keys()
            .filter(|table| table.is_temporary())
            .cloned()
            .collect();
        for table in &temporary {
            self.remove_table(table);
        }
    }

    /// Register `index` as belonging to `table`. The index must be in the
    /// table's schema.
    pub(crate) fn register_index(&mut self, index: &RelationName, table: &RelationName) {
        debug_assert_eq!(
            index.schema, table.schema,
            "an index lives in its table's schema"
        );
        self.index_to_table.insert(index.clone(), table.clone());
    }

    /// Remove `index` from the reverse lookup if it belongs to `table`. An
    /// entry another table registered under the same key stays: removing
    /// `table`'s index must not unregister someone else's.
    pub(crate) fn unregister_index(&mut self, index: &RelationName, table: &RelationName) {
        if self.index_to_table.get(index) == Some(table) {
            self.index_to_table.remove(index);
        }
    }

    /// The table that owns `index`, looked up in `index`'s schema only. O(1).
    pub(crate) fn table_for_index(&self, index: &RelationName) -> Option<&RelationName> {
        self.index_to_table.get(index)
    }

    /// Every registered index with the table that owns it, in no order.
    #[cfg(test)]
    pub(crate) fn registered_indexes(
        &self,
    ) -> impl Iterator<Item = (&RelationName, &RelationName)> {
        self.index_to_table.iter()
    }

    /// The state of `index`, looked up in `index`'s schema only.
    pub(crate) fn get_index(&self, index: &RelationName) -> Option<&IndexState> {
        let table = self.index_to_table.get(index)?;
        let table = self.get_table(table)?;
        table.indexes.iter().find(|idx| idx.name == index.name)
    }

    pub fn tables(&self) -> impl Iterator<Item = &TableState> {
        self.tables.values().map(Arc::as_ref)
    }

    /// The names `schema` already uses, for choosing a generated name in it.
    pub(crate) fn names_in_schema<'a>(&'a self, schema: &'a str) -> SchemaNames<'a> {
        SchemaNames {
            catalog: self,
            schema,
        }
    }

    /// Why `ALTER TABLE table RENAME TO new_name` fails, if it does: a
    /// relation in the table's schema already has `new_name`, the table
    /// itself included. Constraint names are free. `None` when the catalog
    /// has no such table. A type of that name also makes Postgres fail the
    /// rename, but the catalog does not record types.
    pub fn table_rename_clash(&self, table: &RelationName, new_name: &str) -> Option<RenameClash> {
        if !self.has_table(table) {
            return None;
        }
        self.names_in_schema(&table.schema)
            .relation_taken(new_name)
            .then_some(RenameClash::Relation)
    }

    /// Why `ALTER INDEX index RENAME TO new_name` fails, if it does: a
    /// relation in the index's schema already has `new_name`, the index
    /// itself included. An index backing a PRIMARY KEY, UNIQUE or EXCLUDE
    /// constraint renames the constraint too, so it also fails when another
    /// constraint of its table has `new_name`. `None` when the catalog has
    /// no such index.
    pub fn index_rename_clash(&self, index: &RelationName, new_name: &str) -> Option<RenameClash> {
        let table = self.get_table(self.table_for_index(index)?)?;
        if self.names_in_schema(&index.schema).relation_taken(new_name) {
            return Some(RenameClash::Relation);
        }
        let backs_a_constraint = table.constraint_backed_by(&index.name).is_some();
        (backs_a_constraint && table.get_constraint(new_name).is_some())
            .then_some(RenameClash::Constraint)
    }

    /// True when `relation` names a relation, as far as the catalog records
    /// relations: a table, a registered index, or the index behind an
    /// index-backed constraint, which Postgres always gives the constraint's
    /// name (the catalog registers none for EXCLUDE).
    pub(crate) fn has_relation_named(&self, relation: &RelationName) -> bool {
        if self.tables.contains_key(relation) {
            return true;
        }
        if self
            .index_to_table
            .get(relation)
            .is_some_and(|table| self.tables.contains_key(table))
        {
            return true;
        }
        self.tables
            .values()
            .filter(|table| table.name.schema == relation.schema)
            .any(|table| table.constraint_backed_by(&relation.name).is_some())
    }

    /// Why `ALTER TABLE table RENAME CONSTRAINT constraint TO new_name`
    /// fails, if it does: another constraint of the same table already has
    /// `new_name`, the constraint itself included. Other tables' constraint
    /// names are free. A PRIMARY KEY, UNIQUE or EXCLUDE constraint renames
    /// its index too, so it fails first when a relation in the table's
    /// schema has `new_name`. `None` when the catalog has no such table or
    /// constraint.
    pub fn constraint_rename_clash(
        &self,
        table: &RelationName,
        constraint: &str,
        new_name: &str,
    ) -> Option<RenameClash> {
        let table_state = self.get_table(table)?;
        let renamed = table_state.get_constraint(constraint)?;
        if renamed.is_index_backed() && self.names_in_schema(&table.schema).relation_taken(new_name)
        {
            return Some(RenameClash::Relation);
        }
        table_state
            .get_constraint(new_name)
            .is_some()
            .then_some(RenameClash::Constraint)
    }

    /// The table that owns the index `index_name` in `table`'s schema, when
    /// that is another table than `table`. `ALTER TABLE table ADD PRIMARY
    /// KEY` or `ADD UNIQUE ... USING INDEX index_name` then fails with 55000
    /// and changes nothing: PostgreSQL looks the index up in the altered
    /// table's schema and requires it to be one of that table's
    /// (`verify/tests/other/using_index_of_another_table.sql`).
    /// `None` when the catalog has no index of that name there, or it is
    /// `table`'s. `table` itself need not be in the catalog.
    pub(crate) fn other_table_owning_index(
        &self,
        table: &RelationName,
        index_name: &str,
    ) -> Option<&TableState> {
        let owner = self.table_for_index(&table.in_same_schema(index_name))?;
        if owner == table {
            return None;
        }
        self.get_table(owner)
    }

    /// Returns the names of all partition children of the given parent.
    ///
    /// Computed on demand by scanning tables with matching `parent_table`.
    /// Partition queries are rare (only a few rules check them), so the O(n)
    /// scan is negligible compared to maintaining a bidirectional map.
    pub(crate) fn get_partition_children(&self, parent: &RelationName) -> Vec<RelationName> {
        self.tables
            .values()
            .filter(|t| t.parent_table.as_ref() == Some(parent))
            .map(|t| t.name.clone())
            .collect()
    }

    /// Returns `true` if the given table is a partition child (has a `parent_table`).
    #[cfg(test)]
    pub(crate) fn is_partition_child(&self, table: &RelationName) -> bool {
        self.tables
            .get(table)
            .and_then(|t| t.parent_table.as_ref())
            .is_some()
    }
}

/// Why Postgres rejects a rename: the new name is already in use where the
/// renamed object needs it free (`verify/tests/naming/rename_taken.sql`).
/// The statement fails and changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameClash {
    /// A relation in the schema has the name:
    /// `42P07 relation "..." already exists`.
    Relation,
    /// Another constraint of the same table has the name:
    /// `42710 constraint "..." for relation "..." already exists`.
    Constraint,
}

/// The constraint and relation names one schema uses, as far as the catalog
/// records them. Sequences, views and composite types are `pg_class`
/// relations too, but the catalog does not record them.
pub(crate) struct SchemaNames<'a> {
    catalog: &'a Catalog,
    schema: &'a str,
}

impl SchemaNames<'_> {
    fn constraints(&self) -> impl Iterator<Item = &ConstraintState> {
        self.catalog
            .tables
            .values()
            .filter(|table| table.name.schema == self.schema)
            .flat_map(|table| &table.constraints)
    }
}

impl TakenNames for SchemaNames<'_> {
    fn constraint_taken(&self, name: &str) -> bool {
        self.constraints().any(|c| c.name() == name)
    }

    /// Tables and registered indexes, plus the index behind every
    /// index-backed constraint: Postgres always gives it the constraint's
    /// name, and the catalog registers none for EXCLUDE.
    fn relation_taken(&self, name: &str) -> bool {
        self.catalog
            .has_relation_named(&RelationName::new(self.schema, name))
    }
}

/// Partition key specification stored in the catalog.
#[derive(Debug, Clone)]
pub struct PartitionByInfo {
    pub strategy: PartitionStrategy,
    pub columns: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct TableState {
    pub name: RelationName,
    /// User-facing name (omits synthetic schema prefix).
    pub display_name: String,
    pub columns: Vec<ColumnState>,
    pub indexes: Vec<IndexState>,
    pub constraints: Vec<ConstraintState>,
    pub has_primary_key: bool,
    /// True if this table uses `PARTITION BY` (is a partitioned parent table).
    pub is_partitioned: bool,
    /// Partition strategy and columns, if this table is partitioned.
    pub partition_by: Option<PartitionByInfo>,
    /// The parent table, if this table is a partition child.
    pub parent_table: Option<RelationName>,
}

impl TableState {
    pub fn get_column(&self, name: &str) -> Option<&ColumnState> {
        self.columns.iter().find(|c| c.name == name)
    }

    pub(crate) fn get_column_mut(&mut self, name: &str) -> Option<&mut ColumnState> {
        self.columns.iter_mut().find(|c| c.name == name)
    }

    /// True if `column` is a key column of this table's primary key.
    /// PostgreSQL keeps such a column NOT NULL: `DROP NOT NULL` on it fails
    /// (`verify/tests/other/implicit_not_null.sql`).
    pub fn primary_key_has_column(&self, column: &str) -> bool {
        self.constraints.iter().any(|constraint| {
            matches!(
                constraint,
                ConstraintState::PrimaryKey { columns, .. } if columns.iter().any(|c| c == column)
            )
        })
    }

    /// The constraint named `name` on this table, of any kind.
    pub fn get_constraint(&self, name: &str) -> Option<&ConstraintState> {
        self.constraints.iter().find(|c| c.name() == name)
    }

    /// The PRIMARY KEY, UNIQUE or EXCLUDE constraint backed by this table's
    /// index `index_name`: the one of the same name, which Postgres always
    /// gives the index. `DROP INDEX` of that index fails with 2BP01
    /// (`verify/tests/other/drop_constraint_index.sql`).
    pub fn constraint_backed_by(&self, index_name: &str) -> Option<&ConstraintState> {
        self.constraints
            .iter()
            .find(|c| c.is_index_backed() && c.name() == index_name)
    }

    /// Drop column `name` together with every index and constraint that
    /// references it, as `ALTER TABLE ... DROP COLUMN` does.
    ///
    /// Two cases differ from PostgreSQL (both measured in
    /// `verify/tests/other/drop_column_expression_index.sql`):
    /// - An EXCLUDE constraint is removed when any element references the
    ///   column. PostgreSQL does that for a plain-column element, but rejects
    ///   DROP COLUMN without CASCADE (2BP01) when an expression element
    ///   references the column (#318).
    /// - A partial index whose WHERE clause references the column is kept,
    ///   though PostgreSQL drops it (#319).
    pub(crate) fn remove_column(&mut self, name: &str) {
        self.columns.retain(|c| c.name != name);
        // Remove indexes that reference this column — either as a plain column entry
        // or inside an expression (e.g. `lower(email)` references `email`).
        self.indexes.retain(|idx| !idx.references_column(name));

        // Remove constraints referencing the dropped column.
        // PostgreSQL drops the entire constraint, not just the column from it.
        self.constraints.retain(|c| match c {
            ConstraintState::PrimaryKey { columns, .. }
            | ConstraintState::ForeignKey { columns, .. }
            | ConstraintState::Unique { columns, .. } => !columns.iter().any(|c| c == name),
            ConstraintState::Check { expression, .. } => {
                !expression_mentions_column(expression, name)
            }
            ConstraintState::Exclude { elements, .. } => {
                !elements.iter().any(|e| e.references_column(name))
            }
        });

        // Recalculate has_primary_key in case the PK was removed.
        self.has_primary_key = self
            .constraints
            .iter()
            .any(|c| matches!(c, ConstraintState::PrimaryKey { .. }));
    }

    /// Check if any usable index on this table indexes at least one of the
    /// given FK columns, in any position. An index that leads with an FK
    /// column lets PostgreSQL avoid a sequential scan even when it holds
    /// only some of the FK columns (Index Scan with a Filter on the others,
    /// or Bitmap Heap Scan with a Recheck), though an index on all of them
    /// performs better. Column order and position are not looked at here --
    /// contrast with PGM508's `Overlap::between`, which does care about order.
    ///
    /// Accepted false negative: an index holding the FK columns only after
    /// another column, such as a bridge table's `PRIMARY KEY (x_id, y_id)`
    /// for the FK on `y_id`, counts too, though PostgreSQL 14 to 17 still
    /// scan the table sequentially, and so do 18 and 19 unless the leading
    /// column has few distinct values (skip scan). Measured in
    /// `verify/tests/fk/pgm501_fk_nonleading_index_column.sql`.
    ///
    /// Skipped indexes:
    /// - Partial indexes — they only index a subset of rows.
    /// - ON ONLY indexes — they don't cover partition children.
    /// - GIN, GiST, and BRIN indexes — they don't provide the direct equality
    ///   point lookups FK enforcement needs (BRIN is a lossy range summary;
    ///   GIN/GiST serve other operator classes). B-tree and hash indexes both
    ///   support equality lookups and so both count as coverage; PostgreSQL
    ///   hash indexes are inherently single-column, which lines up with the
    ///   single-FK-column-subset case this function already treats as coverage.
    ///
    /// Expression entries never match, since an expression cannot equal a
    /// plain FK column name.
    pub fn has_indexed_fk_column(&self, fk_columns: &[String]) -> bool {
        self.indexes
            .iter()
            .any(|idx| idx.covers_fk_column(fk_columns))
    }

    /// The foreign keys on this table, as `(name, columns)`.
    pub fn foreign_keys(&self) -> impl Iterator<Item = (&str, &[String])> {
        self.constraints.iter().filter_map(|c| match c {
            ConstraintState::ForeignKey { name, columns, .. } => {
                Some((name.as_str(), columns.as_slice()))
            }
            _ => None,
        })
    }

    /// Check if this table has a UNIQUE constraint or unique index where all
    /// columns are NOT NULL. PGM503 fires on such a table (UNIQUE NOT NULL
    /// substitute for PK), and PGM502 stays silent on it so the two rules do
    /// not both report one table.
    ///
    /// Only btree indexes count; partial and expression indexes are excluded,
    /// as they cannot serve as a PK substitute.
    pub fn has_unique_not_null(&self) -> bool {
        let constraint_match = self.constraints.iter().any(|c| {
            if let ConstraintState::Unique { columns, .. } = c {
                columns.iter().all(|col_name| {
                    self.get_column(col_name)
                        .map(|col| !col.nullable)
                        .unwrap_or(false)
                })
            } else {
                false
            }
        });
        if constraint_match {
            return true;
        }
        self.indexes.iter().any(|idx| {
            idx.unique
                && idx.is_btree()
                && !idx.is_partial()
                && !idx.has_expressions()
                && idx.column_names().all(|col_name| {
                    self.get_column(col_name)
                        .map(|col| !col.nullable)
                        .unwrap_or(false)
                })
        })
    }

    /// Returns all constraints that involve the given column.
    pub fn constraints_involving_column(&self, col: &str) -> Vec<&ConstraintState> {
        self.constraints
            .iter()
            .filter(|c| c.involves_column(col))
            .collect()
    }

    /// Returns all indexes that reference the given column — either as a plain
    /// column entry or inside an expression (e.g. `lower(col)` references `col`).
    pub fn indexes_involving_column(&self, col: &str) -> Vec<&IndexState> {
        self.indexes
            .iter()
            .filter(|idx| idx.references_column(col))
            .collect()
    }

    /// The indexes that depend on the column in any part of their
    /// definition ([`IndexState::depends_on_column`]).
    pub fn indexes_depending_on_column(&self, col: &str) -> Vec<&IndexState> {
        self.indexes
            .iter()
            .filter(|idx| idx.depends_on_column(col))
            .collect()
    }

    /// Returns true if any CHECK constraint on this table references all of
    /// the given column names. Used by PGM005 to verify that a CHECK is
    /// relevant to the partition bound rather than an unrelated constraint.
    pub fn has_check_referencing_columns(&self, columns: &[String]) -> bool {
        self.constraints.iter().any(|c| {
            if let ConstraintState::Check {
                expression,
                not_valid,
                ..
            } = c
            {
                // NOT VALID CHECKs don't skip the partition scan — PostgreSQL
                // requires the constraint to be validated before ATTACH PARTITION
                // can skip the full table verification.
                if *not_valid {
                    return false;
                }
                columns
                    .iter()
                    .all(|col| expression_mentions_column(expression, col))
            } else {
                false
            }
        })
    }

    /// The names of the valid CHECK constraints on this table that are
    /// exactly `column IS NOT NULL`, which proves the column holds no NULLs.
    /// PostgreSQL 12+ then skips the table scan `SET NOT NULL` otherwise
    /// makes (PGM013). A NOT VALID CHECK is left out, and so is a CHECK that
    /// combines the test with anything else, though PostgreSQL may use it.
    pub fn valid_checks_proving_not_null<'a>(
        &'a self,
        column: &'a str,
    ) -> impl Iterator<Item = &'a str> {
        self.constraints.iter().filter_map(move |c| match c {
            ConstraintState::Check {
                name,
                expression,
                not_valid: false,
            } if is_not_null_test_of(expression, column) => Some(name.as_str()),
            _ => None,
        })
    }
}

/// Check if an expression text contains a column name as an identifier.
///
/// Splits on non-identifier characters and checks for an exact token match.
/// This avoids false positives like `ts` matching `timestamp`.
fn expression_mentions_column(expression: &str, column: &str) -> bool {
    expression
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|token| token == column)
}

/// One piece of an index `WHERE` clause as the parser deparses it: the text
/// as written and, when the piece is an identifier, the name it stands for.
struct PredicatePiece<'p> {
    written: &'p str,
    identifier: Option<String>,
}

/// Split `predicate` into its identifiers and the text between them.
///
/// The clause is text, so its identifiers are read, not resolved. An
/// identifier is a bare one (letters, digits, `_`, `$`) or a double-quoted
/// one (`""` for a quote inside). Everything else is no identifier: the
/// contents of a single-quoted string literal (`''` for a quote inside) and
/// a bare word directly before one, which is the literal's prefix, as in
/// `b'0001'`, `x'1F'` or `E'a\\b'`. The deparser writes no other literal
/// form: dollar-quoted, `E'...\''` and `U&'...'` literals all come out as
/// these (`test_index_predicate_is_deparsed_with_quotes_doubled_and_no_dollar_quoting`).
fn predicate_pieces(predicate: &str) -> Vec<PredicatePiece<'_>> {
    let is_bare_identifier_char = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut pieces = Vec::new();
    let mut chars = predicate.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        let mut identifier = None;
        if is_bare_identifier_char(c) {
            while chars
                .next_if(|(_, next)| is_bare_identifier_char(*next))
                .is_some()
            {}
            let end = chars.peek().map_or(predicate.len(), |(index, _)| *index);
            let prefixes_a_literal = chars.peek().is_some_and(|(_, next)| *next == '\'');
            if !prefixes_a_literal {
                identifier = Some(predicate[start..end].to_string());
            }
        } else if c == '\'' || c == '"' {
            let mut quoted = String::new();
            while let Some((_, inner)) = chars.next() {
                if inner != c {
                    quoted.push(inner);
                } else if chars.next_if(|(_, next)| *next == c).is_some() {
                    quoted.push(c);
                } else {
                    break;
                }
            }
            if c == '"' {
                identifier = Some(quoted);
            }
        }
        let end = chars.peek().map_or(predicate.len(), |(index, _)| *index);
        pieces.push(PredicatePiece {
            written: &predicate[start..end],
            identifier,
        });
    }
    pieces
}

/// True if `predicate`, an index `WHERE` clause as the parser deparses it,
/// names `column`: one of its identifiers ([`predicate_pieces`]) equals
/// `column` exactly, wherever it stands. A function, type or other name
/// spelled like the column therefore counts too.
fn predicate_references_column(predicate: &str, column: &str) -> bool {
    predicate_pieces(predicate)
        .iter()
        .any(|piece| piece.identifier.as_deref() == Some(column))
}

/// `predicate` with every identifier that equals `old` ([`predicate_pieces`])
/// written as `new`, so that [`predicate_references_column`] follows a
/// column rename. Like that function it cannot tell a column from another
/// name spelled the same.
pub(crate) fn rename_column_in_predicate(predicate: &str, old: &str, new: &str) -> String {
    let needs_quotes = new.is_empty()
        || !new
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    let written_new = if needs_quotes {
        format!("\"{}\"", new.replace('"', "\"\""))
    } else {
        new.to_string()
    };
    predicate_pieces(predicate)
        .iter()
        .map(|piece| {
            if piece.identifier.as_deref() == Some(old) {
                written_new.as_str()
            } else {
                piece.written
            }
        })
        .collect()
}

/// True if `expression`, a CHECK expression as the parser deparses it, is
/// `column IS NOT NULL` and nothing more. A table-qualified column does not
/// count.
fn is_not_null_test_of(expression: &str, column: &str) -> bool {
    expression
        .strip_suffix(" IS NOT NULL")
        .and_then(written_identifier)
        .is_some_and(|operand| operand == column)
}

/// The identifier `text` is, written bare or in double quotes with each `"`
/// inside doubled, as the deparser writes one. `None` when `text` is
/// anything else, such as several identifiers or an expression.
fn written_identifier(text: &str) -> Option<String> {
    if let Some(quoted) = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        let has_undoubled_quote = quoted.replace("\"\"", "").contains('"');
        return (!has_undoubled_quote).then(|| quoted.replace("\"\"", "\""));
    }
    let bare = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$');
    bare.then(|| text.to_string())
}

#[derive(Debug, Clone)]
pub struct ColumnState {
    pub name: String,
    pub type_name: TypeName, // Reuses the IR type
    /// False for a column that is NOT NULL: declared so, made so by `SET NOT
    /// NULL`, or created as a `serial` or identity column, which PostgreSQL
    /// makes NOT NULL. `DROP NOT NULL` makes it true for any column, although
    /// PostgreSQL rejects that on an identity column. A column a table-level
    /// `PRIMARY KEY` names is not made NOT NULL here.
    pub nullable: bool,
    pub has_default: bool,
    pub default_expr: Option<DefaultExpr>, // Reuses the IR type
    /// True for a column declared `GENERATED { ALWAYS | BY DEFAULT } AS
    /// IDENTITY` when it was created. `ALTER COLUMN ... ADD GENERATED ... AS
    /// IDENTITY` and `DROP IDENTITY` are not modelled and leave it as it was.
    pub is_identity: bool,
    /// True for a column declared `GENERATED ALWAYS AS (expr) VIRTUAL`, or
    /// with neither `STORED` nor `VIRTUAL`, when it was created: its value
    /// is computed when read and is not in the table's rows. PostgreSQL has
    /// no statement that makes an existing column virtual or a virtual
    /// column anything else.
    pub is_virtual_generated: bool,
}

#[derive(Debug, Clone)]
pub struct IndexState {
    pub name: String,
    /// Index entries in definition order. Order matters for prefix matching.
    pub entries: Vec<IndexColumn>,
    /// The options of each key in `entries`, by position
    /// ([`IndexKeyOptions::at`]). Empty when every key has the defaults.
    pub key_options: Vec<IndexKeyOptions>,
    /// Non-key columns from `INCLUDE (...)` of a `CREATE INDEX`, in written
    /// order. The index behind a constraint has none recorded (#360).
    pub include_columns: Vec<String>,
    pub unique: bool,
    /// Deparsed WHERE clause for partial indexes (e.g. `"active = true"`).
    pub where_clause: Option<String>,
    /// `CREATE INDEX ON ONLY parent_table` — index exists only on the parent,
    /// not propagated to partitions. Flipped to `false` by `ALTER INDEX ATTACH PARTITION`.
    pub only: bool,
    /// Index access method: `"btree"` (default), `"gin"`, `"gist"`, `"hash"`, `"brin"`.
    pub access_method: String,
}

impl IndexState {
    /// Default index access method in PostgreSQL.
    pub const DEFAULT_ACCESS_METHOD: &str = "btree";

    /// The options of the key at `position` in `entries`.
    pub fn key_options_at(&self, position: usize) -> &IndexKeyOptions {
        IndexKeyOptions::at(&self.key_options, position)
    }

    /// Iterator over plain column names, skipping expression entries.
    pub fn column_names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().filter_map(|e| e.column_name())
    }

    /// True if any entry is an expression (not a plain column).
    pub fn has_expressions(&self) -> bool {
        self.entries
            .iter()
            .any(|e| matches!(e, IndexColumn::Expression { .. }))
    }

    /// True if any entry (plain column or expression) references the given column.
    pub fn references_column(&self, col: &str) -> bool {
        self.entries.iter().any(|e| e.references_column(col))
    }

    /// True if any part of the index definition names the column: a key
    /// column or key expression, an `INCLUDE` column, or the `WHERE` clause
    /// of a partial index ([`predicate_references_column`]). PostgreSQL
    /// records a dependency on the column for each of these. The `INCLUDE`
    /// columns of a constraint's index are not recorded (#360), so such a
    /// column is missed.
    pub fn depends_on_column(&self, col: &str) -> bool {
        self.references_column(col)
            || self.include_columns.iter().any(|included| included == col)
            || self
                .where_clause
                .as_deref()
                .is_some_and(|predicate| predicate_references_column(predicate, col))
    }

    /// True if this is a partial index (has a WHERE clause).
    pub fn is_partial(&self) -> bool {
        self.where_clause.is_some()
    }

    /// True if this index uses the B-tree access method.
    pub fn is_btree(&self) -> bool {
        self.access_method == Self::DEFAULT_ACCESS_METHOD
    }

    /// True if this index's access method supports direct equality point
    /// lookups (B-tree or hash) rather than only specialized operator classes
    /// (GIN, GiST) or lossy range summaries (BRIN).
    pub fn supports_equality_lookup(&self) -> bool {
        self.is_btree() || self.access_method == "hash"
    }

    /// True if this index counts as coverage for a foreign key over
    /// `fk_columns`: it is usable for the lookups and contains at least one
    /// of the columns, in any position. See
    /// [`TableState::has_indexed_fk_column`] for which indexes are usable.
    pub fn covers_fk_column(&self, fk_columns: &[String]) -> bool {
        !self.is_partial()
            && !self.only
            && self.supports_equality_lookup()
            && self
                .column_names()
                .any(|name| fk_columns.iter().any(|fc| fc == name))
    }
}

/// A constraint on a table. Every constraint has a name, as in `pg_constraint`:
/// the one written in the DDL, or the one Postgres generated for it (see
/// `catalog::generated_names`). PRIMARY KEY and UNIQUE constraints share
/// their name with their backing index.
#[derive(Debug, Clone)]
pub enum ConstraintState {
    PrimaryKey {
        name: String,
        columns: Vec<String>,
    },
    ForeignKey {
        name: String,
        columns: Vec<String>,
        ref_table: RelationName,
        /// User-facing referenced table name (omits synthetic schema prefix).
        ref_table_display: String,
        ref_columns: Vec<String>,
        not_valid: bool,
    },
    Unique {
        name: String,
        columns: Vec<String>,
    },
    Check {
        name: String,
        expression: String,
        not_valid: bool,
    },
    Exclude {
        name: String,
        elements: Vec<IndexColumn>,
    },
}

impl ConstraintState {
    /// The constraint's name, given or generated.
    pub fn name(&self) -> &str {
        match self {
            ConstraintState::PrimaryKey { name, .. }
            | ConstraintState::ForeignKey { name, .. }
            | ConstraintState::Unique { name, .. }
            | ConstraintState::Check { name, .. }
            | ConstraintState::Exclude { name, .. } => name,
        }
    }

    /// Give the constraint a new name.
    pub(crate) fn rename(&mut self, new_name: &str) {
        match self {
            ConstraintState::PrimaryKey { name, .. }
            | ConstraintState::ForeignKey { name, .. }
            | ConstraintState::Unique { name, .. }
            | ConstraintState::Check { name, .. }
            | ConstraintState::Exclude { name, .. } => *name = new_name.to_string(),
        }
    }

    /// True for PRIMARY KEY, UNIQUE and EXCLUDE: Postgres enforces them with
    /// an index of the same name, which dropping the constraint drops too.
    pub fn is_index_backed(&self) -> bool {
        matches!(
            self,
            ConstraintState::PrimaryKey { .. }
                | ConstraintState::Unique { .. }
                | ConstraintState::Exclude { .. }
        )
    }

    /// Returns true if this constraint involves the given column name.
    pub fn involves_column(&self, col: &str) -> bool {
        match self {
            ConstraintState::PrimaryKey { columns, .. }
            | ConstraintState::ForeignKey { columns, .. }
            | ConstraintState::Unique { columns, .. } => columns.iter().any(|c| c == col),
            ConstraintState::Check { expression, .. } => {
                expression_mentions_column(expression, col)
            }
            ConstraintState::Exclude { elements, .. } => {
                elements.iter().any(|e| e.references_column(col))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::builder::{CatalogAssertions, CatalogBuilder, rel, rel_in};
    use crate::parser::ir::PartitionStrategy;
    use rstest::rstest;

    #[test]
    fn a_table_the_catalog_holds_is_a_seen_relation() {
        let catalog = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false);
            })
            .build();

        assert!(catalog.has_seen_relation(&rel("orders")));
        assert!(!catalog.has_seen_relation(&rel("customers")));
    }

    #[test]
    fn a_removed_table_stays_a_seen_relation_until_a_table_of_its_name_returns() {
        let mut catalog = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false);
            })
            .build();

        let removed = catalog.remove_table(&rel("orders"));
        assert!(!catalog.has_table(&rel("orders")));
        assert!(catalog.has_seen_relation(&rel("orders")));

        if let Some(table) = removed {
            catalog.insert_table(table);
        }
        assert!(catalog.has_table(&rel("orders")));
        assert!(catalog.has_seen_relation(&rel("orders")));
    }

    #[test]
    fn removing_a_table_the_catalog_never_held_leaves_its_name_unseen() {
        let mut catalog = Catalog::new();

        catalog.remove_table(&rel("orders"));

        assert!(!catalog.has_seen_relation(&rel("orders")));
    }

    #[test]
    fn a_removed_temporary_table_is_not_a_seen_relation() {
        let mut catalog = CatalogBuilder::new()
            .table("pg_temp.batch", |t| {
                t.column("id", "bigint", false);
            })
            .build();

        catalog.remove_temporary_tables();

        assert!(!catalog.has_seen_relation(&rel_in("pg_temp", "batch")));
    }

    #[test]
    fn a_relation_recorded_without_state_is_seen_and_gets_no_table() {
        let mut catalog = Catalog::new();

        catalog.record_relation_without_state(&rel("orders_archive"));

        assert!(catalog.has_seen_relation(&rel("orders_archive")));
        catalog.assert_no_table("orders_archive");
    }

    #[test]
    fn an_index_or_the_index_of_a_constraint_is_a_seen_relation() {
        let catalog = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("note", "text", true)
                    .index("orders_note_idx", &["note"], false)
                    .pk(&["id"]);
            })
            .build();

        assert!(catalog.has_seen_relation(&rel("orders_note_idx")));
        assert!(catalog.has_seen_relation(&rel("orders_pkey")));
        assert!(!catalog.has_seen_relation(&rel_in("audit", "orders_note_idx")));
    }

    #[test]
    fn test_is_partition_child() {
        let catalog = CatalogBuilder::new()
            .table("parent", |t| {
                t.column("id", "integer", false)
                    .partitioned_by(PartitionStrategy::Range, &["id"]);
            })
            .table("child", |t| {
                t.column("id", "integer", false).partition_of("parent");
            })
            .table("standalone", |t| {
                t.column("id", "integer", false);
            })
            .build();

        assert!(catalog.is_partition_child(&rel("child")));
        assert!(!catalog.is_partition_child(&rel("parent")));
        assert!(!catalog.is_partition_child(&rel("standalone")));
        assert!(!catalog.is_partition_child(&rel("nonexistent")));
    }

    #[test]
    fn changing_a_table_leaves_it_as_it_was_in_a_copy_made_before() {
        let mut catalog = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("status", "text", true);
            })
            .build();
        let copy_made_before = catalog.clone();

        catalog
            .get_table_mut(&rel("orders"))
            .expect("orders is in the catalog")
            .columns
            .retain(|column| column.name != "status");

        assert!(catalog.table("orders").get_column("status").is_none());
        assert!(
            copy_made_before
                .table("orders")
                .get_column("status")
                .is_some()
        );
    }

    #[test]
    fn removing_a_table_leaves_it_in_a_copy_made_before() {
        let mut catalog = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false);
            })
            .build();
        let copy_made_before = catalog.clone();

        let removed = catalog.remove_table(&rel("orders"));

        assert!(removed.is_some_and(|table| table.get_column("id").is_some()));
        catalog.assert_no_table("orders");
        assert!(copy_made_before.table("orders").get_column("id").is_some());
    }

    #[test]
    fn test_remove_table_returns_none_for_nonexistent() {
        let mut catalog = CatalogBuilder::new()
            .table("parent", |t| {
                t.column("id", "integer", false);
            })
            .build();

        assert!(catalog.remove_table(&rel("nonexistent")).is_none());
    }

    #[test]
    fn test_get_partition_children_computed_on_demand() {
        let catalog = CatalogBuilder::new()
            .table("parent", |t| {
                t.column("id", "integer", false)
                    .partitioned_by(PartitionStrategy::Range, &["id"]);
            })
            .table("child", |t| {
                t.column("id", "integer", false).partition_of("parent");
            })
            .build();

        let children = catalog.get_partition_children(&rel("parent"));
        assert_eq!(children, vec![rel("child")]);
        assert!(
            catalog
                .get_partition_children(&rel("nonexistent"))
                .is_empty()
        );
    }

    #[rstest]
    #[case::simple("(ts >= '2024-01-01')", "ts", true)]
    #[case::cast("ts::date >= '2024-01-01'", "ts", true)]
    #[case::no_match("(amount > 0)", "ts", false)]
    #[case::substring_no_false_positive("(id_type = 'foo')", "id", false)]
    #[case::empty_expression("", "ts", false)]
    #[case::function_call("date_trunc('month', ts)", "ts", true)]
    fn test_expression_mentions_column(
        #[case] expr: &str,
        #[case] col: &str,
        #[case] expected: bool,
    ) {
        assert_eq!(expression_mentions_column(expr, col), expected);
    }

    #[rstest]
    #[case::bare_column("doubled > 0", "doubled", true)]
    #[case::qualified_column("events.doubled > 0", "doubled", true)]
    #[case::inside_a_function_call("abs(doubled) > 0", "doubled", true)]
    #[case::cast_column("doubled::bigint > 0", "doubled", true)]
    #[case::quoted_column("\"Doubled Total\" > 0", "Doubled Total", true)]
    #[case::quoted_column_with_a_doubled_quote("\"say \"\"hi\"\"\" > 0", "say \"hi\"", true)]
    #[case::other_column("total > 0", "doubled", false)]
    #[case::longer_identifier("doubled_total > 0", "doubled", false)]
    #[case::identifier_with_a_dollar_sign("doubled$1 > 0", "doubled", false)]
    #[case::string_literal("status = 'doubled'", "doubled", false)]
    #[case::string_literal_with_a_doubled_quote(
        "status = 'it''s doubled' AND total > 0",
        "doubled",
        false
    )]
    #[case::column_after_a_string_literal("status = 'it''s' AND doubled > 0", "doubled", true)]
    #[case::column_is_the_last_token("total > 0 AND doubled", "doubled", true)]
    #[case::column_is_the_whole_predicate("doubled", "doubled", true)]
    #[case::bit_string_prefix("flags = b'0001'", "b", false)]
    #[case::hex_string_prefix("flags = x'1F'", "x", false)]
    #[case::escape_string_prefix(r"note = E'x\\'", "E", false)]
    #[case::column_after_an_escape_string(r"note = E'x\\''y' AND doubled > 0", "doubled", true)]
    #[case::name_inside_an_escape_string(r"note = E'x\\'' doubled '", "doubled", false)]
    #[case::typed_literal("note = char 'n'", "char", true)]
    #[case::bare_word_of_a_quoted_identifier("\"doubled total\" > 0", "doubled", false)]
    #[case::quoted_identifier_in_another_case("\"Doubled\" > 0", "doubled", false)]
    fn test_predicate_references_column(
        #[case] predicate: &str,
        #[case] column: &str,
        #[case] expected: bool,
    ) {
        assert_eq!(predicate_references_column(predicate, column), expected);
    }

    #[rstest]
    #[case::bare("old_total > 0", "doubled", "doubled > 0")]
    #[case::every_occurrence(
        "old_total > 0 AND abs(old_total) < 9",
        "doubled",
        "doubled > 0 AND abs(doubled) < 9"
    )]
    #[case::last_token("total > 0 AND old_total", "doubled", "total > 0 AND doubled")]
    #[case::not_a_longer_identifier("old_total_note > 0", "doubled", "old_total_note > 0")]
    #[case::not_a_string_literal("note <> 'old_total'", "doubled", "note <> 'old_total'")]
    #[case::new_name_that_needs_quotes("old_total > 0", "Doubled Total", "\"Doubled Total\" > 0")]
    #[case::mixed_case_new_name("old_total > 0", "Doubled", "\"Doubled\" > 0")]
    #[case::new_name_with_a_quote("old_total > 0", "say \"hi\"", "\"say \"\"hi\"\"\" > 0")]
    fn test_rename_column_in_predicate(
        #[case] predicate: &str,
        #[case] new_name: &str,
        #[case] expected: &str,
    ) {
        let renamed = rename_column_in_predicate(predicate, "old_total", new_name);

        assert_eq!(renamed, expected);
        assert!(predicate_references_column(&renamed, new_name) || renamed == predicate);
    }

    #[test]
    fn test_rename_column_in_predicate_renames_a_quoted_identifier() {
        let renamed = rename_column_in_predicate("\"Old Total\" > 0", "Old Total", "doubled");

        assert_eq!(renamed, "doubled > 0");
    }

    fn index_on_total(include_columns: &[&str], where_clause: Option<&str>) -> IndexState {
        IndexState {
            name: "i".to_string(),
            entries: vec![IndexColumn::Column("total".to_string())],
            key_options: vec![],
            include_columns: include_columns.iter().map(|c| c.to_string()).collect(),
            unique: false,
            where_clause: where_clause.map(str::to_string),
            only: false,
            access_method: IndexState::DEFAULT_ACCESS_METHOD.to_string(),
        }
    }

    #[rstest]
    #[case::key_column(index_on_total(&[], None), "total", true)]
    #[case::include_column(index_on_total(&["doubled"], None), "doubled", true)]
    #[case::partial_index_predicate(index_on_total(&[], Some("doubled > 0")), "doubled", true)]
    #[case::unrelated(index_on_total(&["id"], Some("total > 0")), "doubled", false)]
    fn test_index_depends_on_column_in_keys_include_and_predicate(
        #[case] index: IndexState,
        #[case] column: &str,
        #[case] expected: bool,
    ) {
        assert_eq!(index.depends_on_column(column), expected);
    }

    #[test]
    fn test_key_only_lookup_ignores_include_and_predicate() {
        let index = index_on_total(&["doubled"], Some("doubled > 0"));

        assert!(!index.references_column("doubled"));
    }

    #[rstest]
    #[case::bare("status IS NOT NULL", "status", true)]
    #[case::quoted("\"Status\" IS NOT NULL", "Status", true)]
    #[case::quoted_with_a_doubled_quote("\"say \"\"hi\"\"\" IS NOT NULL", "say \"hi\"", true)]
    #[case::bare_after_a_rename_to_a_mixed_case_name("Status IS NOT NULL", "Status", true)]
    #[case::quoted_in_another_case("\"Status\" IS NOT NULL", "status", false)]
    #[case::other_column("region IS NOT NULL", "status", false)]
    #[case::is_null("status IS NULL", "status", false)]
    #[case::negated_is_null("NOT status IS NULL", "status", false)]
    #[case::table_qualified("orders.status IS NOT NULL", "status", false)]
    #[case::two_quoted_identifiers("\"a\" OR \"b\" IS NOT NULL", "a\" OR \"b", false)]
    #[case::further_conditions_after("status IS NOT NULL AND region IS NOT NULL", "status", false)]
    #[case::further_conditions_before("region IS NOT NULL AND status IS NOT NULL", "status", false)]
    #[case::empty_operand(" IS NOT NULL", "", false)]
    fn test_is_not_null_test_of(
        #[case] expression: &str,
        #[case] column: &str,
        #[case] expected: bool,
    ) {
        assert_eq!(is_not_null_test_of(expression, column), expected);
    }

    #[rstest]
    #[case::validated(false, &["orders_status_nn"])]
    #[case::not_valid(true, &[])]
    fn test_valid_checks_proving_not_null(#[case] not_valid: bool, #[case] expected: &[&str]) {
        let catalog = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("status", "text", true)
                    .column("region", "text", true)
                    .check_constraint(Some("orders_status_nn"), "status IS NOT NULL", not_valid)
                    .check_constraint(Some("orders_region_nonempty"), "region <> ''", false);
            })
            .build();

        let orders = catalog.table("orders");

        assert_eq!(
            orders
                .valid_checks_proving_not_null("status")
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(orders.valid_checks_proving_not_null("region").count(), 0);
    }

    #[rstest]
    #[case::matches("amount", true)]
    #[case::no_match("id", false)]
    fn test_involves_column_check_constraint(#[case] col: &str, #[case] expected: bool) {
        let constraint = ConstraintState::Check {
            name: "chk_positive".to_string(),
            expression: "(amount > 0)".to_string(),
            not_valid: false,
        };
        assert_eq!(
            constraint.involves_column(col),
            expected,
            "CHECK constraint with expression '(amount > 0)' involves_column(\"{col}\") should be {expected}"
        );
    }

    #[rstest]
    #[case::matches("room", true)]
    #[case::no_match("id", false)]
    fn test_involves_column_exclude_constraint(#[case] col: &str, #[case] expected: bool) {
        let constraint = ConstraintState::Exclude {
            name: "excl_rooms".to_string(),
            elements: vec![
                IndexColumn::Column("room".to_string()),
                IndexColumn::Column("period".to_string()),
            ],
        };
        assert_eq!(
            constraint.involves_column(col),
            expected,
            "EXCLUDE constraint over (room, period) involves_column(\"{col}\") should be {expected}"
        );
    }

    #[test]
    fn test_remove_column_drops_exclude_referencing_column() {
        let catalog = CatalogBuilder::new()
            .table("rooms", |t| {
                t.column("id", "integer", false)
                    .column("room", "int4range", false)
                    .column("period", "tsrange", false)
                    .exclude_constraint(Some("excl_rooms"), &["room", "period"]);
            })
            .build();

        let mut table = catalog.get_table(&rel("rooms")).unwrap().clone();
        assert_eq!(
            table.constraints.len(),
            1,
            "should start with one EXCLUDE constraint"
        );

        table.remove_column("room");

        assert!(
            table.constraints.is_empty(),
            "EXCLUDE constraint referencing 'room' should be removed after dropping 'room'"
        );
    }

    #[test]
    fn test_remove_column_keeps_unrelated_exclude() {
        let catalog = CatalogBuilder::new()
            .table("rooms", |t| {
                t.column("id", "integer", false)
                    .column("room", "int4range", false)
                    .column("period", "tsrange", false)
                    .column("extra", "text", true)
                    .exclude_constraint(Some("excl_rooms"), &["room", "period"]);
            })
            .build();

        let mut table = catalog.get_table(&rel("rooms")).unwrap().clone();

        table.remove_column("extra");

        assert_eq!(
            table.constraints.len(),
            1,
            "EXCLUDE constraint should be preserved after dropping unrelated 'extra'"
        );
    }

    #[test]
    fn test_remove_column_drops_check_referencing_column() {
        let catalog = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("amount", "integer", false)
                    .check_constraint(Some("chk_positive"), "(amount > 0)", false);
            })
            .build();

        let mut table = catalog.get_table(&rel("orders")).unwrap().clone();
        assert_eq!(
            table.constraints.len(),
            1,
            "should start with one CHECK constraint"
        );

        table.remove_column("amount");

        assert!(
            table.constraints.is_empty(),
            "CHECK constraint referencing 'amount' should be removed after dropping 'amount'"
        );
    }

    #[test]
    fn test_remove_column_keeps_unrelated_check() {
        let catalog = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("amount", "integer", false)
                    .column("extra", "text", true)
                    .check_constraint(Some("chk_positive"), "(amount > 0)", false);
            })
            .build();

        let mut table = catalog.get_table(&rel("orders")).unwrap().clone();
        assert_eq!(
            table.constraints.len(),
            1,
            "should start with one CHECK constraint"
        );

        table.remove_column("extra");

        assert_eq!(
            table.constraints.len(),
            1,
            "CHECK constraint referencing 'amount' should be preserved after dropping unrelated 'extra'"
        );
        assert!(
            table.constraints.iter().any(
                |c| matches!(c, ConstraintState::Check { name, .. } if name == "chk_positive")
            ),
            "chk_positive should still exist"
        );
    }
}
