use std::{cell::OnceCell, collections::HashSet, path::Path};

use crate::catalog::replay::{self, NamedTable};
use crate::catalog::{Catalog, TableState, TablesBeforeUnit};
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

    /// Which table a name means before each statement of the unit, for the
    /// names a table rename of the unit takes or gives. The pipeline's
    /// replay of the unit writes it. Rules ask through
    /// [`table_before_unit`](Self::table_before_unit).
    pub tables_before_unit: TablesBeforeUnit,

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

/// The table a name means just before one statement of the unit, as it was
/// before the unit ([`LintContext::table_before_unit`]).
#[derive(Debug, Clone, Copy)]
pub enum TableBeforeUnit<'a> {
    /// A table of the replayed history that no changed file created: an
    /// existing table. The state is the one `catalog_before` holds, under
    /// the name the table had before the unit.
    InHistory(&'a TableState),
    /// A table the linter has not seen created
    /// ([`LintContext::is_unseen_table`]): an existing table the catalogs
    /// hold nothing about.
    Unseen,
    /// A table the changed files created, in this unit or an earlier one.
    CreatedInChange,
    /// No table has the name there.
    NoTable,
}

impl TableBeforeUnit<'_> {
    /// True for a table that was there before the change: one in the
    /// history or an unseen one.
    pub fn is_existing(&self) -> bool {
        matches!(self, Self::InHistory(_) | Self::Unseen)
    }

    /// True for a table the linter has not seen created.
    pub fn is_unseen(&self) -> bool {
        matches!(self, Self::Unseen)
    }
}

impl<'a> TableBeforeUnit<'a> {
    /// The key `catalog_before` holds the table under: the name it had
    /// before the unit. `None` unless the table is one in the history.
    pub fn key_before_unit(&self) -> Option<&'a RelationName> {
        match self {
            Self::InHistory(table) => Some(&table.name),
            Self::Unseen | Self::CreatedInChange | Self::NoTable => None,
        }
    }
}

impl<'a> LintContext<'a> {
    /// The table `name` means just before the statement at `stmt_index` of
    /// the unit's statements.
    ///
    /// After `ALTER TABLE orders RENAME TO purchases`, `purchases` is the
    /// table `catalog_before` holds as `orders`, and `orders` is no table.
    /// Only a name that a table rename of the unit takes or gives is
    /// followed from statement to statement
    /// ([`LintContext::tables_before_unit`]). Any other name gets one
    /// answer for the whole unit, the one
    /// [`is_existing_table`](Self::is_existing_table) and
    /// [`is_created_in_change`](Self::is_created_in_change) give.
    ///
    /// Whether a name is an unseen table's is one answer for the whole unit
    /// ([`is_unseen_table`](Self::is_unseen_table)). A followed name is
    /// never unseen: it has a table at some point of the unit, so
    /// `catalog_after` has seen it.
    pub fn table_before_unit(&self, stmt_index: usize, name: &RelationName) -> TableBeforeUnit<'a> {
        match self.tables_before_unit.table_before(stmt_index, name) {
            None => self.table_before_unit_by_name_alone(name),
            Some(NamedTable::FromBeforeUnit {
                name_before_unit,
                created_in_change: false,
            }) => self
                .catalog_before
                .get_table(name_before_unit)
                .map_or(TableBeforeUnit::NoTable, TableBeforeUnit::InHistory),
            Some(
                NamedTable::FromBeforeUnit {
                    created_in_change: true,
                    ..
                }
                | NamedTable::CreatedByUnit
                | NamedTable::CreatedByUnitWithoutState,
            ) => TableBeforeUnit::CreatedInChange,
            Some(NamedTable::NoTable) => TableBeforeUnit::NoTable,
        }
    }

    fn table_before_unit_by_name_alone(&self, name: &RelationName) -> TableBeforeUnit<'a> {
        if self.is_existing_table(name) {
            self.catalog_before
                .get_table(name)
                .map_or(TableBeforeUnit::Unseen, TableBeforeUnit::InHistory)
        } else if self.is_created_in_change(name) {
            TableBeforeUnit::CreatedInChange
        } else {
            TableBeforeUnit::NoTable
        }
    }

    /// [`table_matches_scope`](Self::table_matches_scope) for the table
    /// `name` means just before the statement at `stmt_index`
    /// ([`table_before_unit`](Self::table_before_unit)). The same answer as
    /// `table_matches_scope` for a name no table rename of the unit takes
    /// or gives.
    pub fn table_before_unit_matches_scope(
        &self,
        stmt_index: usize,
        name: &RelationName,
        scope: TableScope,
    ) -> bool {
        match (
            scope,
            self.tables_before_unit.table_before(stmt_index, name),
        ) {
            (_, None) => self.table_matches_scope(name, scope),
            (TableScope::ExcludeCreatedInChange, Some(_)) => {
                self.table_before_unit(stmt_index, name).is_existing()
            }
            (TableScope::AnyPreExisting, Some(named)) => {
                matches!(named, NamedTable::FromBeforeUnit { .. })
            }
        }
    }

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
    use crate::catalog::builder::{CatalogBuilder, rel, rel_in, test_relation};
    use crate::parser::SourceSpan;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::test_helpers::{catalog_from_sql, lint_ctx, make_ctx, normalized};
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

    /// What `name` is before each statement of `change`, a unit linted on
    /// top of `history` with `created` made by earlier changed units, and
    /// after its last statement: `"history:x"` for the table
    /// `catalog_before` holds as `x`, `"unseen"`, `"created"` or `"-"`.
    fn tables_before_unit(
        history: &str,
        created: &[&str],
        change: &str,
        name: &str,
    ) -> Vec<String> {
        let before = catalog_from_sql(history);
        let mut created: HashSet<RelationName> =
            created.iter().map(|table| test_relation(table)).collect();
        let unit = MigrationUnit {
            id: "change".to_string(),
            statements: normalized(parse_sql(change)),
            source_file: std::path::PathBuf::from("migrations/test.sql"),
            source_line_offset: 1,
            changelog_file: None,
            transaction_mode: TransactionMode::OneTransactionPerFile,
        };
        let mut after = before.clone();
        let traced = replay::apply_statements_tracing(&mut after, &unit, &created);
        created.extend(unit.statements.iter().filter_map(|stmt| match &stmt.node {
            IrNode::CreateTable(create_table) => Some(create_table.name.relation().clone()),
            _ => None,
        }));
        let ctx = LintContext {
            tables_before_unit: traced,
            ..make_ctx(&before, &after, &unit.source_file, &created)
        };

        (0..=unit.statements.len())
            .map(
                |index| match ctx.table_before_unit(index, &test_relation(name)) {
                    TableBeforeUnit::InHistory(table) => format!("history:{}", table.name.name),
                    TableBeforeUnit::Unseen => "unseen".to_string(),
                    TableBeforeUnit::CreatedInChange => "created".to_string(),
                    TableBeforeUnit::NoTable => "-".to_string(),
                },
            )
            .collect()
    }

    const ORDERS_AND_T: &str = "CREATE TABLE orders (id bigint); CREATE TABLE t (id bigint);";

    #[test]
    fn a_renamed_table_is_the_history_table_under_its_new_name_from_the_rename_on() {
        let change = "ALTER TABLE orders RENAME TO purchases;";

        assert_eq!(
            tables_before_unit(ORDERS_AND_T, &[], change, "purchases"),
            ["-", "history:orders"]
        );
        assert_eq!(
            tables_before_unit(ORDERS_AND_T, &[], change, "orders"),
            ["history:orders", "-"]
        );
    }

    #[test]
    fn a_swapped_in_table_is_created_in_the_change_under_the_old_tables_name() {
        let change = "CREATE TABLE t_new (id bigint);
                      ALTER TABLE t RENAME TO t_old;
                      ALTER TABLE t_new RENAME TO t;";

        assert_eq!(
            tables_before_unit(ORDERS_AND_T, &[], change, "t"),
            ["history:t", "history:t", "-", "created"]
        );
        assert_eq!(
            tables_before_unit(ORDERS_AND_T, &[], change, "t_old"),
            ["-", "-", "history:t", "history:t"]
        );
        assert_eq!(
            tables_before_unit(ORDERS_AND_T, &[], change, "t_new"),
            ["-", "created", "created", "-"]
        );
    }

    #[test]
    fn a_history_name_is_the_history_table_until_it_is_renamed_away_though_the_unit_creates_it_again()
     {
        let change = "ALTER TABLE t RENAME TO t_old;
                      CREATE TABLE t (id bigint);";

        assert_eq!(
            tables_before_unit(ORDERS_AND_T, &[], change, "t"),
            ["history:t", "-", "created"]
        );
    }

    #[test]
    fn a_table_of_an_earlier_changed_unit_stays_created_in_the_change_when_renamed() {
        let change = "ALTER TABLE orders RENAME TO purchases;";

        assert_eq!(
            tables_before_unit(ORDERS_AND_T, &["orders"], change, "purchases"),
            ["-", "created"]
        );
        assert_eq!(
            tables_before_unit(ORDERS_AND_T, &["orders"], change, "orders"),
            ["created", "-"]
        );
    }

    #[rstest]
    #[case::history_table_dropped_and_created_again("t", ["created", "created", "created", "created"])]
    #[case::history_table("orders", ["history:orders", "history:orders", "history:orders", "history:orders"])]
    #[case::unseen_table("legacy", ["unseen", "unseen", "unseen", "unseen"])]
    #[case::table_created_later_in_the_unit("fresh", ["created", "created", "created", "created"])]
    fn a_name_no_rename_touches_has_one_answer_for_the_whole_unit_with_and_without_a_rename(
        #[case] name: &str,
        #[case] expected: [&str; 4],
        #[values(
            "ALTER TABLE renamed RENAME TO other;",
            "ALTER TABLE renamed ADD COLUMN c int;"
        )]
        first_statement: &str,
    ) {
        let history = "CREATE TABLE orders (id bigint); CREATE TABLE t (id bigint); \
                       CREATE TABLE renamed (id bigint);";
        let change = format!(
            "{first_statement}
             DROP TABLE t;
             CREATE TABLE t (id bigint); CREATE TABLE fresh (id bigint);"
        );

        assert_eq!(
            tables_before_unit(history, &[], &change, name)[..4],
            expected
        );
    }

    #[test]
    fn a_name_no_rename_touches_matches_a_scope_as_it_does_by_name_alone() {
        let before = catalog_from_sql(ORDERS_AND_T);
        lint_ctx!(ctx, &before, &before, "migrations/test.sql", created: ["t"]);

        for (name, scope) in [
            ("orders", TableScope::ExcludeCreatedInChange),
            ("orders", TableScope::AnyPreExisting),
            ("t", TableScope::ExcludeCreatedInChange),
            ("t", TableScope::AnyPreExisting),
            ("legacy", TableScope::ExcludeCreatedInChange),
            ("legacy", TableScope::AnyPreExisting),
        ] {
            assert_eq!(
                ctx.table_before_unit_matches_scope(0, &rel(name), scope),
                ctx.table_matches_scope(&rel(name), scope),
                "{name} {scope:?}"
            );
        }
        assert!(ctx.table_before_unit_matches_scope(0, &rel("t"), TableScope::AnyPreExisting));
        assert!(!ctx.table_before_unit_matches_scope(
            0,
            &rel("t"),
            TableScope::ExcludeCreatedInChange
        ));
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
