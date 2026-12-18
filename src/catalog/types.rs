//! Table catalog types
//!
//! The catalog represents the database schema state at a point in migration history.
//! It's built by replaying migrations in order.

use crate::catalog::generated_names::{TakenNames, first_number_not_taken};
use crate::catalog::name_index::SchemaNameIndex;
use crate::names::RelationName;
use crate::parser::ir::{DefaultExpr, IndexColumn, IndexKeyOptions, PartitionStrategy, TypeName};
use std::collections::{HashMap, HashSet};
use std::ops::Deref;
use std::sync::Arc;

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    /// Each table is shared with the copies of the catalog until one of them
    /// changes it ([`update_table`](Self::update_table)), so a copy costs
    /// its names and not the columns, indexes and constraints of every
    /// table.
    tables: HashMap<RelationName, Arc<TableState>>,
    /// Reverse lookup: index → owning table. An index lives in its table's
    /// schema, so every key has the same schema as the table it maps to.
    /// Every table it maps to is one `tables` holds:
    /// [`register_index`](Self::register_index) takes no other, and
    /// [`remove_table`](Self::remove_table) takes every entry of the table
    /// it removes.
    index_to_table: HashMap<RelationName, RelationName>,
    /// Names the replayed history has used for a relation that `tables` does
    /// not hold: a permanent table it dropped or renamed away, and a relation
    /// made by a statement replay does not model
    /// ([`record_relation_without_state`](Self::record_relation_without_state)).
    /// A name leaves the set when a table of that name enters `tables`.
    seen_without_state: HashSet<RelationName>,
    /// The names in `seen_without_state` whose relation a query made
    /// ([`record_relation_made_from_a_query`](Self::record_relation_made_from_a_query))
    /// and no replayed statement has dropped or renamed away since. A
    /// statement replay does not model can still have dropped one
    /// (`DROP MATERIALIZED VIEW`).
    made_from_a_query: HashSet<RelationName>,
    /// For each schema, the names its constraints and relations have taken,
    /// indexed so that choosing a generated name scans no table
    /// ([`SchemaNameIndex`]). It holds nothing `tables` and `index_to_table`
    /// do not: [`insert_table`](Self::insert_table),
    /// [`remove_table`](Self::remove_table),
    /// [`update_table`](Self::update_table),
    /// [`register_index`](Self::register_index) and
    /// [`unregister_index`](Self::unregister_index), the only methods that
    /// change either, keep it in step, and
    /// [`name_index_drift`](Self::name_index_drift) checks that they do.
    /// A schema without names has no entry.
    name_index: HashMap<String, SchemaNameIndex>,
}

impl Catalog {
    pub fn new() -> Self {
        Self::default()
    }

    /// Look up a table by its schema-qualified name.
    pub fn get_table(&self, name: &RelationName) -> Option<&TableState> {
        self.tables.get(name).map(Arc::as_ref)
    }

    /// Change the table `name` with `update` and return what it returns, or
    /// `None` when there is no such table. The only way to change a table
    /// the catalog holds: the constraint names `update` adds, removes or
    /// renames reach the name index here. When `update` puts another list
    /// in place of the table's constraints, or another table in place of
    /// the table, there are no notes to go by and the whole name index is
    /// built anew from the tables, which costs the size of the catalog.
    /// A constraint list must not leave the update it was taken in: put
    /// back by a later update it carries no notes of what it lost meanwhile,
    /// and reads as a list with no changes.
    /// `update` must leave the table's own name alone; a rename is
    /// [`remove_table`](Self::remove_table) and
    /// [`insert_table`](Self::insert_table).
    pub(crate) fn update_table<R>(
        &mut self,
        name: &RelationName,
        update: impl FnOnce(&mut TableState) -> R,
    ) -> Option<R> {
        let table = Arc::make_mut(self.tables.get_mut(name)?);
        table.constraints.start_noting_for_the_catalog();
        let result = update(table);
        debug_assert!(table.name == *name, "update_table must not rename a table");
        match table.constraints.names_changed_since_noting_started() {
            Some(name_changes) => {
                for change in name_changes {
                    match change {
                        ConstraintNameChange::Added {
                            name: constraint,
                            index_backed,
                        } => self.index_constraint_name(&name.schema, &constraint, index_backed),
                        ConstraintNameChange::Removed {
                            name: constraint,
                            index_backed,
                        } => self.unindex_constraint_name(&name.schema, &constraint, index_backed),
                    }
                }
            }
            None => self.name_index = self.name_index_built_from_the_tables(),
        }
        Some(result)
    }

    fn index_constraint_name(&mut self, schema: &str, constraint: &str, index_backed: bool) {
        self.change_names_of_schema(schema, |names| {
            names.add_constraint(constraint, index_backed);
        });
        if index_backed {
            self.index_whether_relation_exists(schema, constraint);
        }
    }

    fn unindex_constraint_name(&mut self, schema: &str, constraint: &str, index_backed: bool) {
        self.change_names_of_schema(schema, |names| {
            names.remove_constraint(constraint, index_backed);
        });
        if index_backed {
            self.index_whether_relation_exists(schema, constraint);
        }
    }

    /// Bring the name index up to date on whether `schema` has a relation
    /// called `name` ([`has_relation_named`](Self::has_relation_named)),
    /// after a change to the tables, the index registry or the index-backed
    /// constraints that may have given or taken the name. It reads the
    /// answer from them, so calling it when nothing changed is harmless.
    fn index_whether_relation_exists(&mut self, schema: &str, name: &str) {
        let exists = self.has_relation_named(&RelationName::new(schema, name));
        self.change_names_of_schema(schema, |names| names.set_relation(name, exists));
    }

    /// Apply `change` to the names of `schema`, which gets an entry in the
    /// name index for it and loses the entry when no name is left.
    fn change_names_of_schema(&mut self, schema: &str, change: impl FnOnce(&mut SchemaNameIndex)) {
        if !self.name_index.contains_key(schema) {
            self.name_index
                .insert(schema.to_string(), SchemaNameIndex::default());
        }
        if let Some(names) = self.name_index.get_mut(schema) {
            change(names);
            if names.is_empty() {
                self.name_index.remove(schema);
            }
        }
    }

    /// True if a table with this schema-qualified name exists.
    pub fn has_table(&self, name: &RelationName) -> bool {
        self.tables.contains_key(name)
    }

    /// True if the replayed history has had a relation of this name: a
    /// table or index the catalog holds (`Catalog::has_relation_named`), a
    /// permanent table it held and then dropped or renamed away, or a
    /// relation made by a statement replay does not model
    /// (`CREATE TABLE ... AS`,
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

    /// The names of the relations made from a query
    /// ([`is_made_from_a_query`](Self::is_made_from_a_query)), in no order.
    #[cfg(test)]
    pub(crate) fn names_made_from_a_query(&self) -> impl Iterator<Item = &RelationName> {
        self.made_from_a_query.iter()
    }

    /// Record that the history creates a relation called `name` whose
    /// columns, indexes and constraints the catalog does not model. It gets
    /// no [`TableState`]; [`has_seen_relation`](Self::has_seen_relation)
    /// is true for it from here on.
    pub(crate) fn record_relation_without_state(&mut self, name: &RelationName) {
        self.made_from_a_query.remove(name);
        if !self.tables.contains_key(name) {
            self.seen_without_state.insert(name.clone());
        }
    }

    /// [`record_relation_without_state`](Self::record_relation_without_state)
    /// for a relation that holds rows of its own: one made by
    /// `CREATE TABLE ... AS`, `SELECT ... INTO` or
    /// `CREATE MATERIALIZED VIEW`.
    /// [`is_made_from_a_query`](Self::is_made_from_a_query) is true for it
    /// until it is dropped or renamed away. One written into `pg_temp` is
    /// not kept: its name means nothing once its session has ended.
    pub(crate) fn record_relation_made_from_a_query(&mut self, name: &RelationName) {
        self.record_relation_without_state(name);
        if !self.tables.contains_key(name) && !name.is_temporary() {
            self.made_from_a_query.insert(name.clone());
        }
    }

    /// True while `name` is a relation the history made from a query, as
    /// far as replay follows it: a `DROP TABLE` or `ALTER TABLE ... RENAME
    /// TO` of the name ends it, a `DROP MATERIALIZED VIEW` does not.
    pub(crate) fn is_made_from_a_query(&self, name: &RelationName) -> bool {
        self.made_from_a_query.contains(name)
    }

    /// Note that the relation `name` is gone, for a name the catalog holds
    /// no table under. The name stays one the history has seen.
    pub(crate) fn forget_relation_made_from_a_query(&mut self, name: &RelationName) {
        self.made_from_a_query.remove(name);
    }

    /// [`forget_relation_made_from_a_query`](Self::forget_relation_made_from_a_query)
    /// for every such relation in `schema`.
    pub(crate) fn forget_relations_made_from_a_query_in(&mut self, schema: &str) {
        self.made_from_a_query.retain(|name| name.schema != schema);
    }

    /// Add `table` with its indexes and constraints, in place of a table of
    /// its name the catalog already holds.
    pub(crate) fn insert_table(&mut self, table: TableState) {
        let name = table.name.clone();
        let table = Arc::new(table);
        self.seen_without_state.remove(&name);
        self.made_from_a_query.remove(&name);
        if let Some(replaced) = self.tables.insert(name.clone(), Arc::clone(&table)) {
            for constraint in &replaced.constraints {
                self.unindex_constraint_name(
                    &name.schema,
                    constraint.name(),
                    constraint.is_index_backed(),
                );
            }
        }
        self.index_whether_relation_exists(&name.schema, &name.name);
        for idx in &table.indexes {
            self.register_index(&name.in_same_schema(&idx.name), &name);
        }
        for constraint in &table.constraints {
            self.index_constraint_name(
                &name.schema,
                constraint.name(),
                constraint.is_index_backed(),
            );
        }
    }

    /// Remove a table, and every reverse-lookup entry that points at it: its
    /// indexes', and any entry left under a name none of its indexes has
    /// any more (an index created and renamed by one `ALTER TABLE` keeps
    /// its first name registered while the table is there). An entry
    /// another table re-registered under the name of one of its indexes
    /// stays. The name of a permanent table stays one the history has seen
    /// ([`has_seen_relation`](Self::has_seen_relation)); a temporary
    /// table's does not, as its name means nothing once its session has
    /// ended.
    pub(crate) fn remove_table(&mut self, name: &RelationName) -> Option<TableState> {
        let table = Arc::unwrap_or_clone(self.tables.remove(name)?);
        let registered_for_the_table: Vec<RelationName> = self
            .index_to_table
            .iter()
            .filter(|(_, owner)| *owner == name)
            .map(|(index, _)| index.clone())
            .collect();
        for index in &registered_for_the_table {
            self.unregister_index(index, name);
        }
        if !table.name.is_temporary() {
            self.seen_without_state.insert(table.name.clone());
        }
        self.index_whether_relation_exists(&name.schema, &name.name);
        for constraint in &table.constraints {
            self.unindex_constraint_name(
                &name.schema,
                constraint.name(),
                constraint.is_index_backed(),
            );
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
    /// table's schema, and the catalog must hold the table: an index of a
    /// table it does not hold is not registered, so no entry outlives its
    /// table.
    pub(crate) fn register_index(&mut self, index: &RelationName, table: &RelationName) {
        debug_assert_eq!(
            index.schema, table.schema,
            "an index lives in its table's schema"
        );
        if !self.tables.contains_key(table) {
            debug_assert!(
                false,
                "an index is registered for a table the catalog holds"
            );
            return;
        }
        self.index_to_table.insert(index.clone(), table.clone());
        self.index_whether_relation_exists(&index.schema, &index.name);
    }

    /// Remove `index` from the reverse lookup if it belongs to `table`. An
    /// entry another table registered under the same key stays: removing
    /// `table`'s index must not unregister someone else's.
    pub(crate) fn unregister_index(&mut self, index: &RelationName, table: &RelationName) {
        if self.index_to_table.get(index) == Some(table) {
            self.index_to_table.remove(index);
            self.index_whether_relation_exists(&index.schema, &index.name);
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
    /// name (the catalog registers none for EXCLUDE). The one definition of
    /// a taken relation name: the name index is kept to it and checked
    /// against it.
    pub(crate) fn has_relation_named(&self, relation: &RelationName) -> bool {
        self.tables.contains_key(relation)
            || self.index_to_table.contains_key(relation)
            || self
                .name_index
                .get(&relation.schema)
                .is_some_and(|names| names.has_index_backed_constraint(&relation.name))
    }

    /// The name index the tables and the index registry give when it is
    /// built from nothing, by the definitions the kept one is held to: a
    /// constraint name per constraint of each table, and a relation name
    /// per [`has_relation_named`](Self::has_relation_named).
    fn name_index_built_from_the_tables(&self) -> HashMap<String, SchemaNameIndex> {
        let mut built: HashMap<String, SchemaNameIndex> = HashMap::new();
        for table in self.tables.values() {
            let names = built.entry(table.name.schema.clone()).or_default();
            names.set_relation(&table.name.name, true);
            for constraint in &table.constraints {
                names.add_constraint(constraint.name(), constraint.is_index_backed());
                if constraint.is_index_backed() {
                    names.set_relation(constraint.name(), true);
                }
            }
        }
        for index in self.index_to_table.keys() {
            built
                .entry(index.schema.clone())
                .or_default()
                .set_relation(&index.name, true);
        }
        built.retain(|_, names| !names.is_empty());
        built
    }

    /// What is wrong with the names the catalog keeps beside its tables, or
    /// `None` when nothing is, which is always: the name index equals one
    /// built anew from the tables and the index registry, and every
    /// registered index belongs to a table the catalog holds. Tests check
    /// it after every replayed statement, debug builds after every unit of
    /// a small history, and every build once the history is replayed
    /// ([`LintPipeline::name_index_drift`](crate::LintPipeline::name_index_drift)).
    pub(crate) fn name_index_drift(&self) -> Option<String> {
        if let Some((index, table)) = self
            .index_to_table
            .iter()
            .find(|(_, table)| !self.tables.contains_key(*table))
        {
            return Some(format!(
                "the index {}.{} is registered for the table {}.{}, which the catalog does not \
                 hold",
                index.schema, index.name, table.schema, table.name
            ));
        }
        let built = self.name_index_built_from_the_tables();
        (built != self.name_index).then(|| {
            format!(
                "the name index differs from the tables\nbuilt from the tables:\n{built:#?}\n\
                 kept:\n{:#?}",
                self.name_index
            )
        })
    }

    /// Panic if the name index has drifted from the tables
    /// ([`name_index_drift`](Self::name_index_drift)). Does nothing in a
    /// release build.
    #[track_caller]
    pub(crate) fn debug_assert_name_index_matches_tables(&self) {
        if cfg!(any(test, debug_assertions))
            && let Some(drift) = self.name_index_drift()
        {
            panic!("{drift}");
        }
    }

    /// Make the name index hold a constraint name no table has, for tests
    /// of what is said about a drifted index.
    #[cfg(test)]
    pub(crate) fn drift_the_name_index(&mut self) {
        self.change_names_of_schema("public", |names| {
            names.add_constraint("a_name_no_table_has", false);
        });
    }

    /// True while the name index holds a name of `schema`.
    #[cfg(test)]
    pub(crate) fn has_names_in_schema(&self, schema: &str) -> bool {
        self.name_index.contains_key(schema)
    }

    /// How many tables the catalog holds.
    pub(crate) fn table_count(&self) -> usize {
        self.tables.len()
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

    /// Every table below `parent` in its partition hierarchy: its partitions,
    /// their partitions and so on, sorted by name. `parent` itself is not
    /// one of them. Empty for a table without partitions and for one the
    /// catalog does not have.
    pub(crate) fn partition_descendants(&self, parent: &RelationName) -> Vec<&TableState> {
        let mut descendants: Vec<&TableState> = Vec::new();
        let mut parents = vec![parent];
        while let Some(current) = parents.pop() {
            for table in self.tables.values() {
                let is_new_child = table.parent_table.as_ref() == Some(current)
                    && !descendants.iter().any(|seen| seen.name == table.name);
                if is_new_child {
                    descendants.push(table);
                    parents.push(&table.name);
                }
            }
        }
        descendants.sort_by(|a, b| a.name.cmp(&b.name));
        descendants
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
    fn name_index(&self) -> Option<&SchemaNameIndex> {
        self.catalog.name_index.get(self.schema)
    }
}

impl TakenNames for SchemaNames<'_> {
    fn constraint_taken(&self, name: &str) -> bool {
        self.name_index()
            .is_some_and(|names| names.has_constraint(name))
    }

    /// Tables and registered indexes, plus the index behind every
    /// index-backed constraint: Postgres always gives it the constraint's
    /// name, and the catalog registers none for EXCLUDE.
    fn relation_taken(&self, name: &str) -> bool {
        self.catalog
            .has_relation_named(&RelationName::new(self.schema, name))
    }

    fn first_number_no_constraint_has(&self, stem: &str, from: u32) -> u32 {
        let number = self.name_index().map_or(from, |names| {
            names.first_number_no_constraint_has(stem, from)
        });
        debug_assert_eq!(
            number,
            first_number_not_taken(stem, from, |name| self.constraint_taken(name)),
            "the name index disagrees with the constraints about {stem}"
        );
        number
    }

    fn first_number_no_relation_has(&self, stem: &str, from: u32) -> u32 {
        let number = self
            .name_index()
            .map_or(from, |names| names.first_number_no_relation_has(stem, from));
        debug_assert_eq!(
            number,
            first_number_not_taken(stem, from, |name| self.relation_taken(name)),
            "the name index disagrees with the relations about {stem}"
        );
        number
    }
}

/// A constraint name a [`Constraints`] list gained or lost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConstraintNameChange {
    Added { name: String, index_backed: bool },
    Removed { name: String, index_backed: bool },
}

impl ConstraintNameChange {
    fn added(constraint: &ConstraintState) -> Self {
        Self::Added {
            name: constraint.name().to_string(),
            index_backed: constraint.is_index_backed(),
        }
    }

    fn removed(constraint: &ConstraintState) -> Self {
        Self::Removed {
            name: constraint.name().to_string(),
            index_backed: constraint.is_index_backed(),
        }
    }
}

/// The constraints of one table, in the order they were added.
///
/// It reads as a slice. `push`, `retain` and `rename_at` note the names the
/// list gains and loses while `Catalog::update_table` is changing its
/// table, and the catalog brings them to its name index. A list that was
/// not there when the update started (a new one, a copy, one moved in from
/// another table) carries no such notes, and the catalog then builds the
/// index anew, so no way of changing the constraints of a table the catalog
/// holds leaves the index behind.
///
/// There is no public way to build a list with constraints in it: outside
/// this crate a table gets its constraints from replay or from
/// [`CatalogBuilder`](crate::catalog::builder::CatalogBuilder).
#[derive(Default)]
pub struct Constraints {
    constraints: Vec<ConstraintState>,
    /// `Some` only while [`Catalog::update_table`] is changing the table of
    /// this very list: the names it gained and lost since the update
    /// started, oldest first.
    names_changed_for_the_catalog: Option<Vec<ConstraintNameChange>>,
}

/// A copy is a list of its own, which no catalog is noting the changes of.
impl Clone for Constraints {
    fn clone(&self) -> Self {
        Self {
            constraints: self.constraints.clone(),
            names_changed_for_the_catalog: None,
        }
    }
}

impl Constraints {
    pub(crate) fn push(&mut self, constraint: ConstraintState) {
        if let Some(name_changes) = &mut self.names_changed_for_the_catalog {
            name_changes.push(ConstraintNameChange::added(&constraint));
        }
        self.constraints.push(constraint);
    }

    /// Keep the constraints `keep` holds for and drop the others.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&ConstraintState) -> bool) {
        let name_changes = &mut self.names_changed_for_the_catalog;
        self.constraints.retain(|constraint| {
            let kept = keep(constraint);
            if !kept && let Some(name_changes) = name_changes {
                name_changes.push(ConstraintNameChange::removed(constraint));
            }
            kept
        });
    }

    /// Give the constraint at `position` the name `new_name`.
    pub(crate) fn rename_at(&mut self, position: usize, new_name: &str) {
        let Some(constraint) = self.constraints.get_mut(position) else {
            return;
        };
        let removed = ConstraintNameChange::removed(constraint);
        constraint.rename(new_name);
        if let Some(name_changes) = &mut self.names_changed_for_the_catalog {
            name_changes.push(removed);
            name_changes.push(ConstraintNameChange::added(constraint));
        }
    }

    /// Call `update` on each constraint, to change anything about it.
    /// It is meant for what the name index does not follow (columns, an
    /// expression, validity); [`rename_at`](Self::rename_at) renames. An
    /// `update` that does change a name or a kind is not noted name by
    /// name: the catalog builds its name index anew.
    pub(crate) fn update_each(&mut self, mut update: impl FnMut(&mut ConstraintState)) {
        let mut names_are_as_before = true;
        for constraint in &mut self.constraints {
            let before = name_and_kind_digest(constraint);
            update(constraint);
            names_are_as_before &= before == name_and_kind_digest(constraint);
        }
        if !names_are_as_before {
            self.names_changed_for_the_catalog = None;
        }
    }

    fn start_noting_for_the_catalog(&mut self) {
        self.names_changed_for_the_catalog = Some(Vec::new());
    }

    /// The names the list gained and lost since
    /// [`start_noting_for_the_catalog`](Self::start_noting_for_the_catalog),
    /// oldest first, and the end of the noting. `None` when this is not the
    /// list the noting started on, or a change was made that is not noted
    /// name by name.
    fn names_changed_since_noting_started(&mut self) -> Option<Vec<ConstraintNameChange>> {
        self.names_changed_for_the_catalog.take()
    }
}

/// A digest of what the name index holds of `constraint`: its name and
/// whether an index backs it.
fn name_and_kind_digest(constraint: &ConstraintState) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    constraint.name().hash(&mut hasher);
    constraint.is_index_backed().hash(&mut hasher);
    hasher.finish()
}

impl Deref for Constraints {
    type Target = [ConstraintState];

    fn deref(&self) -> &[ConstraintState] {
        &self.constraints
    }
}

impl<'a> IntoIterator for &'a Constraints {
    type Item = &'a ConstraintState;
    type IntoIter = std::slice::Iter<'a, ConstraintState>;

    fn into_iter(self) -> Self::IntoIter {
        self.constraints.iter()
    }
}

impl std::fmt::Debug for Constraints {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(&self.constraints).finish()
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
    pub constraints: Constraints,
    pub has_primary_key: bool,
    /// True if this table uses `PARTITION BY` (is a partitioned parent table).
    pub is_partitioned: bool,
    /// Partition strategy and columns, if this table is partitioned.
    pub partition_by: Option<PartitionByInfo>,
    /// The parent table, if this table is a partition child.
    pub parent_table: Option<RelationName>,
    /// True for a TimescaleDB hypertable: a table created
    /// `WITH (tsdb.hypertable)`, or one a `create_hypertable` call named
    /// since it was created.
    pub is_hypertable: bool,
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

    /// The names of the indexes that have the column in their key or `WHERE`
    /// clause ([`IndexState::has_column_in_key_or_predicate`]), in catalog
    /// order, then those of the EXCLUDE constraints with the column in an
    /// element. The catalog keeps no index for an EXCLUDE constraint, and
    /// PostgreSQL gives that index the constraint's name. The `WHERE` of an
    /// EXCLUDE constraint is not recorded, so a column named only there is
    /// missed.
    pub fn names_of_indexes_with_column_in_key_or_predicate(&self, col: &str) -> Vec<&str> {
        let indexes = self
            .indexes
            .iter()
            .filter(|idx| idx.has_column_in_key_or_predicate(col))
            .map(|idx| idx.name.as_str());
        let exclusion_indexes = self.constraints.iter().filter_map(|c| match c {
            ConstraintState::Exclude { name, elements }
                if elements.iter().any(|e| e.references_column(col)) =>
            {
                Some(name.as_str())
            }
            _ => None,
        });
        indexes.chain(exclusion_indexes).collect()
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
    /// PostgreSQL then skips the table scan `SET NOT NULL` otherwise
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
    /// of a partial index (`predicate_references_column`). PostgreSQL
    /// records a dependency on the column for each of these. The `INCLUDE`
    /// columns of a constraint's index are not recorded (#360), so such a
    /// column is missed.
    pub fn depends_on_column(&self, col: &str) -> bool {
        self.has_column_in_key_or_predicate(col)
            || self.include_columns.iter().any(|included| included == col)
    }

    /// True if the column is a key column of the index, is in a key
    /// expression, or is named in the `WHERE` clause of a partial index
    /// (`predicate_references_column`). An `INCLUDE` column does not
    /// count. These are the indexes PostgreSQL rebuilds when the column's
    /// type changes without a table rewrite
    /// (`verify/tests/rewrites/pgm007_timestamp_to_timestamptz_indexes.sql`).
    pub fn has_column_in_key_or_predicate(&self, col: &str) -> bool {
        self.references_column(col)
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

    fn orders_with_a_primary_key() -> Catalog {
        CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false).pk(&["id"]);
            })
            .build()
    }

    #[test]
    fn a_catalog_changed_through_its_own_methods_has_no_name_index_drift() {
        assert_eq!(orders_with_a_primary_key().name_index_drift(), None);
    }

    #[test]
    fn a_name_index_that_lacks_a_name_of_the_tables_is_drift() {
        let mut catalog = orders_with_a_primary_key();

        catalog.name_index.clear();

        let drift = catalog.name_index_drift().unwrap_or_default();
        assert_eq!(
            drift.lines().next(),
            Some("the name index differs from the tables")
        );
    }

    #[test]
    fn a_name_index_that_holds_a_name_no_table_has_is_drift() {
        let mut catalog = orders_with_a_primary_key();

        catalog.change_names_of_schema("public", |names| names.add_constraint("gone", false));

        assert!(catalog.name_index_drift().is_some());
    }

    #[test]
    fn an_index_registered_for_a_table_the_catalog_does_not_hold_is_drift() {
        let mut catalog = orders_with_a_primary_key();

        catalog
            .index_to_table
            .insert(rel("customers_pkey"), rel("customers"));

        assert_eq!(
            catalog.name_index_drift().as_deref(),
            Some(
                "the index public.customers_pkey is registered for the table public.customers, \
                 which the catalog does not hold"
            )
        );
    }

    #[test]
    #[cfg_attr(
        debug_assertions,
        should_panic(expected = "an index is registered for a table the catalog holds")
    )]
    fn an_index_of_a_table_the_catalog_does_not_hold_is_not_registered() {
        let mut catalog = orders_with_a_primary_key();

        catalog.register_index(&rel("customers_pkey"), &rel("customers"));

        catalog.assert_index_unregistered("customers_pkey");
    }

    #[test]
    fn removing_a_table_unregisters_every_index_registered_for_it_and_no_other() {
        let mut catalog = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .index("orders_id_idx", &["id"], false);
            })
            .table("customers", |t| {
                t.column("id", "bigint", false)
                    .index("customers_id_idx", &["id"], false);
            })
            .build();
        catalog.register_index(&rel("a_name_no_index_of_orders_has"), &rel("orders"));

        catalog.remove_table(&rel("orders"));

        catalog.assert_index_unregistered("a_name_no_index_of_orders_has");
        catalog.assert_index_unregistered("orders_id_idx");
        catalog.assert_index_owner("customers_id_idx", "customers");
        assert!(!catalog.has_relation_named(&rel("a_name_no_index_of_orders_has")));
    }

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
            .update_table(&rel("orders"), |orders| {
                orders.columns.retain(|column| column.name != "status");
            })
            .expect("orders is in the catalog");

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

    #[test]
    fn test_partition_descendants_are_the_partitions_at_every_level_sorted_by_name() {
        let catalog = CatalogBuilder::new()
            .table("events", |t| {
                t.column("id", "integer", false)
                    .partitioned_by(PartitionStrategy::Range, &["id"]);
            })
            .table("events_2025", |t| {
                t.column("id", "integer", false)
                    .partition_of("events")
                    .partitioned_by(PartitionStrategy::Range, &["id"]);
            })
            .table("events_2025_q2", |t| {
                t.column("id", "integer", false).partition_of("events_2025");
            })
            .table("events_2025_q1", |t| {
                t.column("id", "integer", false).partition_of("events_2025");
            })
            .table("events_2024", |t| {
                t.column("id", "integer", false).partition_of("events");
            })
            .table("visits", |t| {
                t.column("id", "integer", false)
                    .partitioned_by(PartitionStrategy::Range, &["id"]);
            })
            .table("visits_2025", |t| {
                t.column("id", "integer", false).partition_of("visits");
            })
            .build();

        let names_below = |parent: &str| -> Vec<String> {
            catalog
                .partition_descendants(&rel(parent))
                .iter()
                .map(|table| table.name.name.clone())
                .collect()
        };

        assert_eq!(
            names_below("events"),
            [
                "events_2024",
                "events_2025",
                "events_2025_q1",
                "events_2025_q2"
            ]
        );
        assert_eq!(
            names_below("events_2025"),
            ["events_2025_q1", "events_2025_q2"]
        );
        assert!(names_below("events_2024").is_empty());
        assert!(names_below("nonexistent").is_empty());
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

    #[rstest]
    #[case::key_column(index_on_total(&[], None), "total", true)]
    #[case::partial_index_predicate(index_on_total(&[], Some("doubled > 0")), "doubled", true)]
    #[case::include_column(index_on_total(&["doubled"], None), "doubled", false)]
    #[case::longer_identifier_in_predicate(index_on_total(&[], Some("doubled_at > 0")), "doubled", false)]
    #[case::unrelated(index_on_total(&["id"], Some("total > 0")), "doubled", false)]
    fn test_index_has_column_in_key_or_predicate_but_not_in_include(
        #[case] index: IndexState,
        #[case] column: &str,
        #[case] expected: bool,
    ) {
        assert_eq!(index.has_column_in_key_or_predicate(column), expected);
    }

    #[test]
    fn test_table_names_indexes_with_column_in_key_expression_or_predicate_then_exclusion_indexes()
    {
        let catalog = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("total", "int", true)
                    .column("doubled", "int", true)
                    .partial_index("where_doubled", &["total"], false, "doubled > 0")
                    .index("by_total", &["total"], false)
                    .expression_index("by_doubled_plus_one", &["expr:doubled + 1"], false)
                    .index("by_total_and_doubled", &["total", "doubled"], false)
                    .exclude_constraint(Some("no_equal_total"), &["total"])
                    .exclude_constraint(Some("no_equal_doubled"), &["doubled"]);
            })
            .build();

        let names = catalog
            .table("orders")
            .names_of_indexes_with_column_in_key_or_predicate("doubled");

        assert_eq!(
            names,
            [
                "where_doubled",
                "by_doubled_plus_one",
                "by_total_and_doubled",
                "no_equal_doubled"
            ]
        );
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
