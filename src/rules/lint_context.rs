use std::{cell::OnceCell, collections::HashSet, path::Path};

use crate::Catalog;
use crate::catalog::replay;
use crate::input::{MigrationUnit, TransactionMode};
use crate::names::{RelationName, ResolvedName};
use crate::parser::ir::{IrNode, Located};
use crate::rules::{Finding, TableScope, TransactionWindows};

/// Context available to rules during linting.
pub struct LintContext<'a> {
    /// The catalog state BEFORE the current unit was applied.
    /// Clone taken just before apply(). Most rules read it, directly or
    /// through `is_existing_table` and the shared helpers, to tell a
    /// pre-existing table from one created in this change and to look up the
    /// schema the unit's statements run against. It holds nothing for an
    /// unseen table (`is_unseen_table`), which is a pre-existing table too.
    pub catalog_before: &'a Catalog,

    /// The catalog state AFTER the current unit was applied.
    /// Used for post-file checks (PGM501, PGM502, PGM503, PGM508).
    pub catalog_after: &'a Catalog,

    /// Set of table names created in the current set of changed files.
    /// Built incrementally during the single-pass replay: when a changed
    /// file contains a CreateTable, add it to this set before linting
    /// subsequent changed files.
    pub tables_created_in_change: &'a HashSet<RelationName>,

    /// The permanent relations that unqualified names of the unit resolve
    /// to while the unit creates a temporary table of the same name in
    /// another statement: `public.tmp_ids` for `DROP TABLE IF EXISTS
    /// tmp_ids; CREATE TEMPORARY TABLE tmp_ids (...)`. Such a statement is
    /// written for the temporary table, so the name is not an unseen
    /// table's ([`is_unseen_table`](Self::is_unseen_table)). A table of
    /// that name in `catalog_before` is still the one the statement is on.
    pub named_like_temporary_tables_of_unit: HashSet<RelationName>,

    /// How this migration unit's statements reach PostgreSQL.
    pub transaction_mode: TransactionMode,

    /// The source file being linted.
    pub file: &'a Path,

    /// The rest of the unit's migration file
    /// ([`MigrationUnit::migration_file`]: the changelog, for a unit whose SQL
    /// a changelog reads from a file of its own). `None` when the unit is the
    /// last of its file, as every plain SQL file's only unit is.
    pub rest_of_file: Option<RestOfFile<'a>>,
}

/// What follows a unit in its migration file: the units after it in the
/// history, up to the last one from the same file, and the place the catalog
/// at the end of the file is kept once a rule has asked for it
/// ([`LintContext::catalog_at_end_of_file`]).
pub struct RestOfFile<'a> {
    units: &'a [MigrationUnit],
    catalog_at_end: &'a OnceCell<Catalog>,
}

impl<'a> RestOfFile<'a> {
    /// `units` follow the context's unit, the last of them from its source
    /// file. `catalog_at_end` is empty, or holds the catalog after them that
    /// an earlier unit of the same file built.
    pub fn new(units: &'a [MigrationUnit], catalog_at_end: &'a OnceCell<Catalog>) -> Self {
        Self {
            units,
            catalog_at_end,
        }
    }
}

impl<'a> LintContext<'a> {
    /// True for a table created in the current set of changed files: a new
    /// table, which the existing-table rules leave alone.
    pub fn is_created_in_change(&self, table_key: &RelationName) -> bool {
        self.tables_created_in_change.contains(table_key)
    }

    /// True for a table the linter has not seen created: no migration of the
    /// replayed history and no changed file creates a relation of this name,
    /// and none has dropped or renamed one away
    /// ([`Catalog::has_seen_relation`]). Such a table was there before the
    /// history starts, so it counts as existing
    /// ([`is_existing_table`](Self::is_existing_table)), and the catalogs
    /// hold nothing about it: no columns, indexes, constraints or partitions.
    ///
    /// Never true for a temporary name ([`RelationName::is_temporary`]): a
    /// temporary table lives in one session, so none was there before the
    /// history starts.
    ///
    /// Never true either for an unqualified name under which the unit
    /// creates a temporary table in another statement
    /// (`named_like_temporary_tables_of_unit`): `DROP TABLE IF EXISTS
    /// tmp_ids` before `CREATE TEMPORARY TABLE tmp_ids` clears the way for
    /// the temporary table. The same name written with its schema
    /// (`public.tmp_ids`) is a permanent table's and can be unseen, unless
    /// the unit also writes it unqualified: the answer is per name and unit.
    ///
    /// One answer for the whole unit: a name the unit gives to a table by
    /// renaming it is not unseen, also in the statements before the rename.
    /// [`is_unseen_table_before`](Self::is_unseen_table_before) judges one
    /// statement.
    pub fn is_unseen_table(&self, table_key: &RelationName) -> bool {
        self.is_unseen_table_before(self.catalog_before, table_key)
            && !self.catalog_after.has_seen_relation(table_key)
    }

    /// [`is_unseen_table`](Self::is_unseen_table) for one statement of the
    /// unit: `state_before` is the catalog just before it
    /// ([`map_with_state_before`](crate::catalog::replay::map_with_state_before)).
    /// A name a later statement of the unit renames a table to is still the
    /// unseen table's here.
    pub fn is_unseen_table_before(&self, state_before: &Catalog, table_key: &RelationName) -> bool {
        !table_key.is_temporary()
            && !self.named_like_temporary_tables_of_unit.contains(table_key)
            && !self.is_created_in_change(table_key)
            && !state_before.has_seen_relation(table_key)
    }

    /// Check if a table existed before this change: it was not created in the
    /// current set of changed files, and either the replayed history has it
    /// (`catalog_before`) or the linter has not seen it created at all
    /// ([`is_unseen_table`](Self::is_unseen_table)). Every rule that asks
    /// whether a table is an existing one asks here.
    ///
    /// A finding on an unseen table says so:
    /// [`with_unseen_table_note`](Self::with_unseen_table_note).
    pub fn is_existing_table(&self, table_key: &RelationName) -> bool {
        !self.is_created_in_change(table_key)
            && (self.catalog_before.has_table(table_key) || self.is_unseen_table(table_key))
    }

    /// `finding`, with the unseen-table note
    /// ([`Finding::with_unseen_table_note`]) when `table` is an unseen table
    /// ([`is_unseen_table`](Self::is_unseen_table)). Every rule that reports
    /// a statement because its table is an existing one passes its finding
    /// through here, so the note has one wording.
    pub fn with_unseen_table_note(&self, table: &ResolvedName, finding: Finding) -> Finding {
        self.with_unseen_relation_note(table.relation(), &table.display_name(), finding)
    }

    /// [`with_unseen_table_note`](Self::with_unseen_table_note) for a table
    /// known by its catalog key and its name for messages.
    pub fn with_unseen_relation_note(
        &self,
        table_key: &RelationName,
        display_name: &str,
        finding: Finding,
    ) -> Finding {
        if self.is_unseen_table(table_key) {
            finding.with_unseen_table_note(display_name)
        } else {
            finding
        }
    }

    /// Check whether a partition child should be exempt from PGM503 because
    /// its parent has a PK or the parent is not in the catalog. PGM502 does
    /// not use this: it reports no partition at all.
    ///
    /// Checks two sources:
    /// 1. The IR's `partition_of` field (`CREATE TABLE child PARTITION OF parent`).
    /// 2. The catalog's `parent_table` field (set by `ALTER TABLE parent ATTACH PARTITION child`).
    ///
    /// Returns `true` (suppress) when:
    /// - Parent has a PK in `catalog_after` — PK is inherited by the child.
    /// - Parent is not in `catalog_after` — trust that production parents have a PK
    ///   (common in incremental CI where only new migrations are analyzed).
    ///
    /// Returns `false` (fire normally) when:
    /// - The table is not a partition child.
    /// - The parent exists but lacks a PK.
    pub fn partition_child_inherits_pk(
        &self,
        ir_partition_of: Option<&ResolvedName>,
        table_key: &RelationName,
    ) -> bool {
        // Primary: from IR (CREATE TABLE ... PARTITION OF parent)
        if let Some(parent_name) = ir_partition_of {
            return match self.catalog_after.get_table(parent_name.relation()) {
                Some(parent) if parent.has_primary_key => true,
                Some(_) => false,
                None => true,
            };
        }

        // Fallback: from catalog (ALTER TABLE parent ATTACH PARTITION child)
        if let Some(table) = self.catalog_after.get_table(table_key)
            && let Some(ref parent_key) = table.parent_table
        {
            return match self.catalog_after.get_table(parent_key) {
                Some(parent) if parent.has_primary_key => true,
                Some(_) => false,
                None => true,
            };
        }

        false
    }

    /// Resolves the display name of `table_key`'s parent partition table from
    /// `catalog_before`. Returns `None` when `table_key` is not a partition
    /// child (no `parent_table` recorded). Falls back to the parent's bare
    /// name when the parent itself is not tracked in the catalog, so a
    /// default schema never shows up in a message.
    pub fn parent_display_name(&self, table_key: &RelationName) -> Option<String> {
        let parent_key = self
            .catalog_before
            .get_table(table_key)?
            .parent_table
            .as_ref()?;
        Some(
            self.catalog_before
                .get_table(parent_key)
                .map_or_else(|| parent_key.name.clone(), |p| p.display_name.clone()),
        )
    }

    /// The units that follow the current one in the history, up to the last
    /// one from the same source file. Empty when the current unit is the
    /// last of its file.
    pub fn units_in_rest_of_file(&self) -> &'a [MigrationUnit] {
        self.rest_of_file.as_ref().map_or(&[], |rest| rest.units)
    }

    /// The catalog once the current unit's source file is done: `catalog_after`
    /// with [`units_in_rest_of_file`](Self::units_in_rest_of_file) replayed on
    /// top. `None` when the unit is the last of its file, where
    /// `catalog_after` is that state.
    ///
    /// The rest of the file is replayed on the first call, unless an earlier
    /// unit of the file already did ([`RestOfFile`]), so a unit whose rules
    /// never ask replays nothing. The replay prints no warnings: the
    /// pipeline's own replay of those units does.
    pub fn catalog_at_end_of_file(&self) -> Option<&Catalog> {
        let rest = self.rest_of_file.as_ref()?;
        Some(
            rest.catalog_at_end
                .get_or_init(|| replay::catalog_after_units(self.catalog_after, rest.units)),
        )
    }

    /// Check if a table matches the given scope filter.
    pub fn table_matches_scope(&self, table_key: &RelationName, scope: TableScope) -> bool {
        match scope {
            TableScope::ExcludeCreatedInChange => self.is_existing_table(table_key),
            TableScope::AnyPreExisting => self.catalog_before.has_table(table_key),
        }
    }

    /// The transaction windows of `statements`, the statements of the unit
    /// this context lints, under the unit's `transaction_mode`. See
    /// [`TransactionWindows`] for how statements are windowed.
    ///
    /// Built on each call, in one pass over `statements`, so a rule that does
    /// not ask builds none. Nothing is cached on the context: it does not hold
    /// the statements, and a cache could not tell a different list from the
    /// one it was built from.
    pub fn transaction_windows(&self, statements: &[Located<IrNode>]) -> TransactionWindows {
        TransactionWindows::new(statements, self.transaction_mode)
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::catalog::builder::{CatalogBuilder, rel, rel_in};
    use crate::parser::SourceSpan;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::test_helpers::{catalog_from_sql, lint_ctx, normalized};
    use crate::rules::{RuleId, Severity};

    #[test]
    fn test_parent_display_name_resolves_tracked_parent() {
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false)
                    .display_name("Measurements")
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["id"]);
            })
            .table("measurements_2024", |t| {
                t.column("id", "bigint", false).partition_of("measurements");
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/test.sql");

        assert_eq!(
            ctx.parent_display_name(&rel("measurements_2024")),
            Some("Measurements".to_string())
        );
    }

    #[test]
    fn test_parent_display_name_falls_back_to_key_when_parent_untracked() {
        let before = CatalogBuilder::new()
            .table("measurements_2024", |t| {
                t.column("id", "bigint", false).partition_of("ghost_parent");
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/test.sql");

        assert_eq!(
            ctx.parent_display_name(&rel("measurements_2024")),
            Some("ghost_parent".to_string())
        );
    }

    #[test]
    fn test_parent_display_name_none_for_standalone_table() {
        let before = CatalogBuilder::new()
            .table("measurements", |t| {
                t.column("id", "bigint", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/test.sql");

        assert_eq!(ctx.parent_display_name(&rel("measurements")), None);
    }

    #[test]
    fn test_parent_display_name_none_when_table_missing() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/test.sql");

        assert_eq!(ctx.parent_display_name(&rel("nonexistent")), None);
    }

    #[test]
    fn a_table_in_the_history_is_existing_and_not_unseen() {
        let before = catalog_from_sql("CREATE TABLE orders (id bigint);");
        lint_ctx!(ctx, &before, &before, "migrations/test.sql");

        assert!(ctx.is_existing_table(&rel("orders")));
        assert!(!ctx.is_unseen_table(&rel("orders")));
    }

    #[test]
    fn a_table_the_history_never_creates_is_existing_and_unseen() {
        let before = catalog_from_sql("CREATE TABLE orders (id bigint);");
        lint_ctx!(ctx, &before, &before, "migrations/test.sql");

        assert!(ctx.is_existing_table(&rel("customers")));
        assert!(ctx.is_unseen_table(&rel("customers")));
    }

    #[test]
    fn a_table_created_in_the_change_is_neither_existing_nor_unseen() {
        let before = Catalog::new();
        let after = catalog_from_sql("CREATE TABLE orders (id bigint);");
        lint_ctx!(ctx, &before, &after, "migrations/test.sql", created: ["orders"]);

        assert!(!ctx.is_existing_table(&rel("orders")));
        assert!(!ctx.is_unseen_table(&rel("orders")));
    }

    #[rstest]
    #[case::dropped("CREATE TABLE orders (id bigint); DROP TABLE orders;")]
    #[case::renamed_away(
        "CREATE TABLE orders (id bigint); ALTER TABLE orders RENAME TO purchases;"
    )]
    #[case::dropped_with_its_schema(
        "CREATE TABLE public.orders (id bigint); DROP SCHEMA public CASCADE;"
    )]
    #[case::created_from_a_query("CREATE TABLE orders AS SELECT 1 AS id;")]
    #[case::selected_into("SELECT 1 AS id INTO orders;")]
    #[case::materialized_view("CREATE MATERIALIZED VIEW orders AS SELECT 1 AS id;")]
    #[case::view("CREATE VIEW orders AS SELECT 1 AS id;")]
    #[case::sequence("CREATE SEQUENCE orders;")]
    #[case::foreign_table("CREATE FOREIGN TABLE orders (id bigint) SERVER remote;")]
    #[case::composite_type("CREATE TYPE orders AS (id bigint, note text);")]
    #[case::index("CREATE TABLE purchases (id bigint); CREATE INDEX orders ON purchases (id);")]
    #[case::renamed_relation_made_from_a_query(
        "CREATE TABLE purchases AS SELECT 1 AS id; ALTER TABLE purchases RENAME TO orders;"
    )]
    #[case::renamed_view(
        "CREATE VIEW purchases AS SELECT 1 AS id; ALTER TABLE purchases RENAME TO orders;"
    )]
    fn a_name_the_history_used_and_holds_no_table_for_is_neither_existing_nor_unseen(
        #[case] history: &str,
    ) {
        let before = catalog_from_sql(history);
        lint_ctx!(ctx, &before, &before, "migrations/test.sql");

        assert!(!ctx.is_existing_table(&rel("orders")));
        assert!(!ctx.is_unseen_table(&rel("orders")));
    }

    #[test]
    fn a_table_the_unit_renames_an_existing_table_to_is_not_unseen() {
        let before = catalog_from_sql("CREATE TABLE orders (id bigint);");
        let after = catalog_from_sql(
            "CREATE TABLE orders (id bigint); ALTER TABLE orders RENAME TO purchases;",
        );
        lint_ctx!(ctx, &before, &after, "migrations/test.sql");

        assert!(!ctx.is_unseen_table(&rel("purchases")));
        assert!(!ctx.is_existing_table(&rel("purchases")));
    }

    fn finding(ctx: &LintContext<'_>) -> Finding {
        Finding::new(
            RuleId::Pgm203,
            Severity::Minor,
            "Finding.".to_string(),
            ctx.file,
            &SourceSpan::at(1, 1),
        )
    }

    #[test]
    fn the_unseen_table_note_names_the_table_as_the_sql_wrote_it() {
        let catalog = Catalog::new();
        lint_ctx!(ctx, &catalog, &catalog, "migrations/test.sql");
        let statements = normalized(parse_sql(
            "TRUNCATE orders;
             TRUNCATE audit.orders;",
        ));
        let tables: Vec<&ResolvedName> = statements
            .iter()
            .filter_map(|statement| match &statement.node {
                IrNode::TruncateTable(truncate) => Some(&truncate.name),
                _ => None,
            })
            .collect();

        let noted: Vec<(String, bool)> = tables
            .into_iter()
            .map(|table| ctx.with_unseen_table_note(table, finding(&ctx)))
            .map(|finding| (finding.message, finding.has_unseen_table_note))
            .collect();

        assert_eq!(
            noted,
            [
                (
                    "Finding. The linter has not seen 'orders' created in the migration \
                     history: it assumes the table exists and knows nothing else about it."
                        .to_string(),
                    true
                ),
                (
                    "Finding. The linter has not seen 'audit.orders' created in the migration \
                     history: it assumes the table exists and knows nothing else about it."
                        .to_string(),
                    true
                ),
            ]
        );
    }

    #[test]
    fn a_finding_about_a_table_in_the_history_gets_no_note() {
        let before = catalog_from_sql("CREATE TABLE orders (id bigint);");
        lint_ctx!(ctx, &before, &before, "migrations/test.sql");

        let finding = ctx.with_unseen_relation_note(&rel("orders"), "orders", finding(&ctx));

        assert_eq!(
            (finding.message.as_str(), finding.has_unseen_table_note),
            ("Finding.", false)
        );
    }

    #[test]
    fn a_temporary_name_the_catalog_does_not_hold_is_neither_existing_nor_unseen() {
        let catalog = Catalog::new();
        lint_ctx!(ctx, &catalog, &catalog, "migrations/test.sql");

        assert!(!ctx.is_unseen_table(&rel_in("pg_temp", "staging")));
        assert!(!ctx.is_existing_table(&rel_in("pg_temp", "staging")));
    }

    #[test]
    fn a_name_a_later_statement_renames_a_table_to_is_unseen_before_that_statement_only() {
        let before = Catalog::new();
        let created = catalog_from_sql("CREATE TABLE orders_new (id bigint);");
        let after = catalog_from_sql(
            "CREATE TABLE orders_new (id bigint); ALTER TABLE orders_new RENAME TO orders;",
        );
        lint_ctx!(ctx, &before, &after, "migrations/test.sql", created: ["orders_new"]);

        assert!(ctx.is_unseen_table_before(&created, &rel("orders")));
        assert!(!ctx.is_unseen_table_before(&after, &rel("orders")));
        assert!(!ctx.is_unseen_table(&rel("orders")));
    }

    #[rstest]
    fn transaction_windows_are_those_of_the_contexts_transaction_mode(
        #[values(
            TransactionMode::OneQueryPerFile,
            TransactionMode::OneStatementAtATime,
            TransactionMode::OneTransactionPerFile
        )]
        mode: TransactionMode,
    ) {
        let catalog = Catalog::new();
        lint_ctx!(ctx, &catalog, &catalog, "migrations/test.sql", mode: mode);
        let statements = normalized(parse_sql(
            "DROP TABLE a;
             BEGIN;
             DROP TABLE b;
             COMMIT;",
        ));

        assert_eq!(
            ctx.transaction_windows(&statements),
            TransactionWindows::new(&statements, mode)
        );
    }
}
