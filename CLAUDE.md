# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

`pg-migration-lint` is a Rust CLI tool that statically analyzes PostgreSQL migration files for safety and correctness issues. It builds an internal table catalog by replaying migration history, then lints only new/changed files. Prints findings as text on stdout by default; writes SARIF (GitHub Code Scanning) when `--format` or `[output] formats` asks for it. The `github-review` subcommand always writes SARIF, whatever `[output] formats` says.

## Key Commands

### Build and Test
```bash
cargo build                    # Build debug binary
cargo clippy                   # Run linter
cargo check                    # Fast compilation check
cargo fmt                      # Format code
make doc-check                 # Doc links of the library, the binary and verify/lock-tests, as CI checks them
make test                      # cargo test, clippy, then doc-check
cargo test --features docgen   # Run all tests including docgen snapshot tests
```


## Architecture Overview

### Core Pipeline

```
Input Files → Parser → IR → Normalize → Replay Engine → Rule Engine → Reporter
                                            ↓
                                      Table Catalog
```

1. **Input Layer** (`src/input/`): Loads raw SQL, goose SQL and Liquibase migrations
2. **Parser** (`src/parser/`): Converts SQL to Intermediate Representation (IR) using `pg_query` bindings. A source that does not parse as a whole is parsed statement by statement (`parse_statement_by_statement`), so only the statements that fail become `Unparseable`
3. **Normalize** (`src/normalize.rs`): `resolve_units` resolves every parsed `QualifiedName` against `default_schema` into a `ResolvedName`, so replay and rules only see schema-qualified names. An unqualified temporary table resolves into `pg_temp` (`names::TEMPORARY_SCHEMA`), and so do the unqualified names that mean it later in the same unit (`SessionNames`)
4. **Catalog** (`src/catalog/`): Replays all migrations to build table state
5. **Rules** (`src/rules/`): Lints changed files against rules (PGM001-PGM024, PGM101-PGM109, PGM201-PGM205, PGM302, PGM401-PGM403, PGM501-PGM509, PGM902)
6. **Output** (`src/output/`): Text on stdout (the default, no file written) or a SARIF file, whose path the run prints on stderr. `[output] formats` applies to the plain lint run only: `github-review` (`write_sarif_report` in `src/github.rs`) writes the SARIF file on every run

`lint_history` (`src/pipeline/lint_history.rs`, in the library: the binary and the fixture tests under `tests/` call the same function) lints a unit when a changed file names the file it was loaded from (`ChangedFiles` in `src/changed_files.rs`): an absolute entry names itself, a relative entry of the command line is resolved against the working directory and the repository root, a pull request's entry against the repository root, and the resolved paths are compared whole, never by suffix (`docs/configuration.md`, "Changed files"). `RunDirectories` (`src/paths.rs`) holds the two directories and is passed to `lint_history`: `from_env` finds the root by the nearest `.git` no higher than `$GITHUB_WORKSPACE`, and `from_env_for_pull_request`, which `github-review` calls once it has the pull request's files, returns `PullRequestDirectories`: the root is the nearest `.git` directory that holds every one of them (a submodule the files name is passed over; a directory without `.git` is never chosen when one has it), or with no `.git` the highest directory up to `$GITHUB_WORKSPACE` that holds any of them if it holds them all (only the working directory is looked at when the workspace does not hold it), else the `from_env` root with a warning. A pull request entry names no file when no root is known. `github::filter::PathNormalizer::of` is built from it. An entry that matched nothing gets its warning from `changed_files::unmatched_changed_file` or, when no file is at its path and it ends like a loaded migration's path, from `ChangedFiles::entry_that_ends_like_a_migration`.

`lint_history` hands each of its warnings to the `warn` callback it is given, in the order they arise: `lint_history_reporting_on_stderr` in `src/main.rs` writes them to stderr, followed by `LintedFiles::summary`, and `tests/common.rs` collects them (`lint_fixture_run`). Replay and the suppression parser still write their own warnings to stderr directly. A fixture test passes the `Config` it means (`common::every_rule()`, `only_rules`, `every_rule_except`, or `Config::default()`).

Between rules and output, `lint_history` applies suppression comments and `dedup_findings` per unit (one finding per rule and dedup key: the first at the key's highest severity), then `group_repeated_findings` (`src/rules/finding.rs`) merges one rule's findings at one severity in one file into one `Finding` with `additional_locations` once there are `output.group_threshold` (default 5) of them. Every reporter renders those locations. Before the reports are written, `normalize_report_paths` (`src/main.rs`, `paths::report_path`) makes every finding's path relative to the working directory, without `./`, and applies `output.strip_prefix`; the SARIF reporter percent-encodes it into `artifactLocation.uri`. A next-statement suppression covers one statement in a SQL file and the whole changeset in a Liquibase XML changelog; in a formatted SQL or YAML changelog it covers the statement or change it stands above, or the whole changeset when it stands above the `--changeset` or `- changeSet:` line; a YAML `#` directive covers every line of the YAML node below it (`SuppressionScope` in `src/suppress.rs`; `parse_suppressions_of_file` reads `#` comments in YAML files). For those formats and JSON the bridge lays a changeset's `sql` out so that line N is line `xml_line + N - 1` of the changelog file (`LineAlignedSql`, `StatementFinder`, `ChangelogFile` in `bridge/`).

### Intermediate Representation (IR)

The tool converts SQL AST into a simplified IR layer to decouple rules from parser internals.

Key IR nodes (`src/parser/ir.rs`):
```rust
pub enum IrNode<N = ResolvedName> {
    CreateTable(CreateTable<N>),
    AlterTable(AlterTable<N>),
    CreateIndex(CreateIndex<N>),
    DropIndex(DropIndex<N>),
    DropTable(DropTable<N>),
    DropSchema(DropSchema),
    TruncateTable(TruncateTable<N>),
    InsertInto(InsertInto<N>),
    UpdateTable(UpdateTable<N>),
    DeleteFrom(DeleteFrom<N>),
    Cluster(Cluster<N>),
    VacuumFull(VacuumFull<N>),
    Reindex(Reindex<N>),
    AlterIndexAttachPartition { parent_index_name, child_index_name },
    RenameTable { name, new_name, if_exists },
    RenameColumn { table, old_name, new_name },
    RenameIndex { index, new_name },
    RenameConstraint { table, old_name, new_name },
    TransactionControl(TransactionControl),  // Begin | Commit | Rollback
    CreateTableAs { name, if_not_exists, temporary },  // CREATE TABLE ... AS, SELECT ... INTO, CREATE MATERIALIZED VIEW
    CreateOtherRelation { name },       // CREATE VIEW, CREATE SEQUENCE, CREATE FOREIGN TABLE, CREATE TYPE ... AS (...)
    Ignored { raw_sql: String },        // Parsed but not relevant (GRANT, COMMENT ON)
    Unparseable { raw_sql: String, parse_error: Option<ParseFailure> },  // failed to parse (parse_error set), or a DO block
}
```

`parse_sql` (`src/parser/pg_query.rs`) parses the whole source first. Only when that fails does it split the source at the semicolons `pg_query::scan` reports and parse each statement on its own, with the spans the whole parse would give (first token to semicolon); a test parses every fixture file both ways and compares. A statement that fails is `Unparseable` with a `ParseFailure { error, extent }` in `parse_error`, which PGM902 reports; its message names an unresolved `${...}` or `{{...}}` placeholder when the statement's text holds one. A statement that fails with `syntax error at end of input` is retried together with the pieces after it, up to `MAX_PIECES_OF_ONE_STATEMENT` (256), which keeps `CREATE RULE ... DO (a; b)` and `BEGIN ATOMIC` bodies whole. A source the scanner rejects (unterminated string, comment or dollar quote) is one `Unparseable` node with `ParseFailureExtent::UnsplitSource` and the scanner's message, from its first line that is neither blank nor a comment (so a next-statement suppression at the top of the file reaches it) to its last. `pg_query::split_with_scanner` is not used: it drops a statement that holds no keyword. `tests/pg_query_spike.rs` documents all of this.

The IR is generic over its relation-name type `N`, and so are `CreateTable`, `AlterTable`, `AlterTableAction`, `TableConstraint`, `CreateIndex`, `DropIndex` and the other name-bearing types. The parser emits `IrNode<QualifiedName>`; normalization produces the default `IrNode<ResolvedName>`, which is what replay and the rules see. Bare names (`RENAME TO` targets, index names in `CREATE INDEX`, constraint and column names) stay `String`.

`TransactionControl` is `Begin` (`BEGIN`, `START TRANSACTION`), `Commit` (`COMMIT`, `END`) or `Rollback` (`ROLLBACK`, `ABORT`). `... AND CHAIN` becomes two nodes, the end then `Begin`. Savepoints, `ROLLBACK TO` and two-phase commit stay `Ignored`. Replay treats it as a no-op.

`AlterTable { name, only, actions }` keeps `ALTER TABLE ONLY` in `only`. PGM016 and PGM017 read it: on a partitioned table, `ONLY` without `USING INDEX` is the first step of the per-partition path and is not reported.

`CreateTable` uses a `TablePersistence` enum (`Permanent`, `Unlogged`, `Temporary`) instead of a boolean `temporary` field.

`CreateIndex.key_options` and `IndexState.key_options` hold the sort order, operator class and collation of each key (`IndexKeyOptions`), by position; empty means every key has the defaults. Read them with `IndexState::key_options_at(position)`.

Supporting types:
- `QualifiedName { schema: Option<String>, name }` - a relation name as written in the SQL (parser output); `resolve(default_schema)` turns it into a `ResolvedName`
- `ResolvedName` (`src/names.rs`) - a resolved name: `relation()` is its catalog key, `name()` the bare name, `display_name()` the name for messages (bare when the schema came from `default_schema`, `schema.name` when the SQL wrote one)
- `RelationName { schema, name }` (`src/names.rs`) - the catalog key; the schema is never optional, and there is no `Display` impl, so a key can't leak `public.` into messages
- `ColumnDef { name, type_name, nullable, default_expr, is_inline_pk, is_serial, generated }` - `generated` is `Some(GeneratedColumn::Identity)`, `Some(GeneratedColumn::StoredExpression)` (`STORED`) or `Some(GeneratedColumn::VirtualExpression)` (`VIRTUAL` or neither keyword) for a `GENERATED` column
- `TypeName { name, modifiers, is_array, written }` - e.g., `varchar(100)` has modifiers `[100]`; `varchar(100)[]` is the same with `is_array` set, and prints with `[]`. `written` (`WrittenType`) is the qualified name and every modifier as the SQL wrote them (`s2.label`, `"Text"`, `geometry(Point,4326)`); `==` leaves it out, and PGM007 compares array types by it
- `DefaultExpr` - enum: `Literal`, `FunctionCall { name, args, calls_in_args }` (the whole default is one call), `Other { sql, calls }`. `called_functions()` gives every function called at any depth, which is what PGM006 looks up
- `TableConstraint` - enum: `PrimaryKey`, `ForeignKey`, `Unique`, `Check`, `Exclude`
- `AlterTableAction` - enum: `AddColumn`, `DropColumn`, `AddConstraint { constraint, origin }`, `AlterColumnType`, `SetNotNull`, `DropNotNull`, `SetDefault`, `DropDefault`, `SetExpression`, `DropConstraint`, `ValidateConstraint`, `AttachPartition`, `DetachPartition { child, mode }`, `DisableTrigger`, `Other`
- `DetachPartitionMode` - enum: `Plain`, `Concurrently`, `Finalize` (`DETACH PARTITION child [CONCURRENTLY | FINALIZE]`). PGM004 reports only `Plain`, PGM003 only `Concurrently`; replay clears `parent_table` for all three
- `ConstraintOrigin` - enum: `AddColumn` (written inline in an `ADD COLUMN`; directly follows that `AddColumn`), `AddConstraint` (an `ADD CONSTRAINT` subcommand). Rules ignore it; replay uses it to name constraints in Postgres's creation order. Build with `AlterTableAction::add_constraint` / `add_column_constraint`

Each statement is wrapped in `Located<IrNode>` with `SourceSpan` for line number tracking.

### Table Catalog

Built by replaying migrations in order. Represents schema state at each migration point (`src/catalog/types.rs`):

```rust
pub struct Catalog {
    tables: HashMap<RelationName, Arc<TableState>>,  // shared with copies of the catalog; update_table copies on write
    index_to_table: HashMap<RelationName, RelationName>,  // index → owning table, both in the table's schema
    seen_without_state: HashSet<RelationName>,  // names the history used that `tables` no longer or never holds
    name_index: HashMap<String, SchemaNameIndex>,  // per schema: the constraint and relation names taken
}

pub struct TableState {
    pub name: RelationName,
    pub display_name: String,
    pub columns: Vec<ColumnState>,
    pub indexes: Vec<IndexState>,
    pub constraints: Constraints,  // reads as a slice of ConstraintState; changed only through its methods
    pub has_primary_key: bool,
    pub is_partitioned: bool,
    pub partition_by: Option<PartitionByInfo>,
    pub parent_table: Option<RelationName>,
}
```

`name_index` (`src/catalog/name_index.rs`) is what replay asks when it chooses the name PostgreSQL would generate for an unnamed constraint or index, in place of a scan of every table: per schema, how many constraints have each name (and how many of them are index-backed, which makes the name a relation's too), and for the names that end in a number (`orders_a_check2`, `t7`) the runs of numbers each stem has taken, among the constraints and among the relations. A relation is what `Catalog::has_relation_named` says: a table, a registered index, or the index of an index-backed constraint; the name index is kept to that one definition. `GeneratedName::choose` gets the first free number after a stem from it (`TakenNames::first_number_no_constraint_has` / `first_number_no_relation_has`) and tries no number in turn.

The index holds nothing the tables and `index_to_table` do not hold, and only five `Catalog` methods change either: `insert_table`, `remove_table`, `register_index`, `unregister_index` and `update_table(name, |table| ..)`, the only way to change a table the catalog holds (there is no `get_table_mut`). `remove_table` unregisters every index registered for the table, also one under a name none of its indexes has any more, and `register_index` registers nothing for a table the catalog does not hold, so no registration outlives its table. While `update_table` runs, the table's `Constraints` notes every name it gains or loses (`push`, `retain`, `rename_at`), and `update_table` brings those notes to the index. A change it cannot note name by name (another list or another table put in place of the one being updated, or an `update_each` that changes a constraint's name or kind) makes `update_table` build the whole index anew from the tables, which costs the size of the catalog; replay does none of these. A change to how tables, indexes or constraints are named, added or removed needs no index code as long as it goes through those methods.

`Catalog::name_index_drift` builds the index anew from the tables and the registry and compares. Tests assert it after every replayed statement and `CatalogAssertions` before every lookup. A debug build asserts it after every unit while the catalog holds at most 256 tables (`LintPipeline`), and compares each first free number with trying the numbers in turn. Every build, release included, asks once when the history is replayed and prints `Warning: internal error: ...` on stderr if the index has drifted (`name_index_drift_warning` in `src/pipeline/lint_history.rs`); a release build never returns a generated name that the name index holds as taken, as `choose` falls back to trying the numbers in turn when the index hands it one.

A copy of the catalog (`clone`) copies the names and shares the tables: one `RelationName` and an `Arc` per table, two `RelationName`s per registered index, one `String` per seen name, and in the name index one `String` per schema, one `Arc<str>` (shared, not copied) with two counts per distinct constraint name, and per stem with numbers one `Arc<str>` (shared) and a copied `BTreeMap` of its runs of numbers (one entry per run, so one entry for `1..n`).

Key methods on `TableState`:
- `get_column(&self, name: &str) -> Option<&ColumnState>`
- `has_indexed_fk_column(&self, fk_columns: &[String]) -> bool` - true if any usable index contains at least one FK column, in any position (btree and hash count; skips other access methods, partial and ON ONLY indexes); used by PGM501
- `has_unique_not_null(&self) -> bool` - PGM503 fires on such a table and PGM502 skips it (btree-only, skips partial/expression indexes)
- `constraint_backed_by(&self, index_name: &str) -> Option<&ConstraintState>` - the PRIMARY KEY, UNIQUE or EXCLUDE constraint the index backs (they share a name); replay keeps such an index on `DROP INDEX`, as PostgreSQL rejects it

The catalog tracks:
- Table creation/deletion
- Column additions/modifications/deletions (including type changes)
- Index creation/deletion (with column order preserved), with each key's sort order, operator class and collation, and the `INCLUDE` columns of a `CREATE INDEX`. A `CREATE INDEX` whose name a relation in the table's schema already has creates nothing, as PostgreSQL rejects it, or skips it with `IF NOT EXISTS`; replay prints a `CREATE INDEX ... skipped` warning on stderr for it (`apply_create_index`)
- Constraints: additions, drops (`DROP CONSTRAINT`, or dropping a column they involve), renames, and `VALIDATE CONSTRAINT` clearing NOT VALID. An unnamed constraint gets the name PostgreSQL would generate. A PRIMARY KEY or UNIQUE constraint shares its name with its backing index, and replay drops and renames the two together
- Primary key existence
- Column nullability: `SET NOT NULL` / `DROP NOT NULL`; a primary key makes its key columns NOT NULL however it is written (on the column, at table level, `ADD PRIMARY KEY`, `USING INDEX`). They stay NOT NULL when the key is dropped, and `DROP NOT NULL` on a primary key column changes nothing, as PostgreSQL rejects it
- Partitions: `PARTITION BY` sets `is_partitioned` and `partition_by`. `PARTITION OF` (which copies the parent's columns) and `ATTACH PARTITION` set the child's `parent_table`, and `DETACH PARTITION` clears it, in every form (plain, `CONCURRENTLY`, `FINALIZE`). `ALTER INDEX ... ATTACH PARTITION` sets the parent index's `only` (ON ONLY) flag to false. Dropping a partitioned parent drops its partitions too
- Table, column and index renames. A renamed table stays in its schema and its partitions' `parent_table` follows it. A renamed column is renamed in its table's indexes, constraints and partition key. A table or index rename PostgreSQL rejects because the new name is taken changes nothing
- Temporary tables: a `CREATE TEMPORARY TABLE` and its indexes are keyed in the schema `pg_temp` (`RelationName::is_temporary`), so they share no names with permanent relations, and `replay::end_session` removes them when their unit ends. `catalog_after` of a linted unit still has them. `CREATE TEMPORARY TABLE ... AS` is not a `CreateTable` node and is not tracked
- Seen relations: `has_seen_relation(name)` is true for a table or index the catalog holds, a permanent table it held and then dropped or renamed away, a relation made by `IrNode::CreateTableAs` or `IrNode::CreateOtherRelation`, which gets no `TableState` (#437), and the name `ALTER TABLE ... RENAME TO` gives such a relation. A name it is false for belongs to a table from before the history, an unseen table
- `DROP SCHEMA ... CASCADE`, which drops every table in the schema. Without CASCADE it changes nothing

**Single-pass replay strategy**: The pipeline iterates through migration history once. For each unit:
- If in changed files: apply unit, lint with both before/after catalogs. The before catalog is a second catalog the pipeline keeps one unit behind, not a copy made per unit
- Otherwise: just apply unit to catalog
- Down migration files (name ends in `.down.sql`, in any letter case) never become units: `SqlLoader::load` (`src/input/sql.rs`) leaves them out, so they are never replayed or linted, and one named in the changed files matches nothing. Every other `.sql` file is a forward migration, including `X_down.sql` and `x.down.up.sql`
- With `[migrations] strategy = "goose"`, `GooseLoader` (`src/input/goose.rs`) makes one unit per goose file from the statements between `-- +goose Up` and `-- +goose Down`; the down section never becomes a unit either. Lines outside the up section are blanked, not cut, so spans are the file's. The unit's `transaction_mode` is the file's own: `OneTransactionPerFile`, or `OneStatementAtATime` with `-- +goose NO TRANSACTION`. `src/input/goose/annotations.rs` reads the annotations as goose v3.30.2 does when it migrates up; a file goose rejects becomes one `Unparseable` node (`ParseFailureExtent::FileRejectedByItsTool`) at the line goose fails on, so PGM902 or the stderr warning reports it, and the line goose drops after an empty `StatementBegin` block is blanked too. The unit's `transaction_opt_out` is `FileAnnotation` with goose's name and `-- +goose NO TRANSACTION`, which is all PGM003 knows. `GooseLoader::load_listing_skipped_files` also returns the `.sql` files without a version, which `main.rs` warns about (the goose CLI fails on them); a `.go` file's name counts for the duplicate-version error, its content is never read. Nothing after the loader knows about goose
- No separate "replay_until" phase

### Rule System

`RuleId` implements the `Rule` trait (`src/rules/mod.rs`); the `dispatch_rules!` macro in `src/rules/rule_id.rs` forwards each variant to its rule module:

```rust
pub trait Rule: Send + Sync {
    fn id(&self) -> RuleId;
    fn default_severity(&self) -> Severity;
    fn description(&self) -> &'static str;
    fn explain(&self) -> &'static str;  // For --explain output
    fn check(&self, statements: &[Located<IrNode>], ctx: &LintContext<'_>) -> Vec<Finding>;

    // Provided: a Finding with this rule's ID and default severity
    fn make_finding(&self, message: impl Into<Message>, file: &std::path::Path, span: &SourceSpan) -> Finding {
        Finding::new(self.id(), self.default_severity(), message, file, span)
    }
}
```

`LintContext` provides:
```rust
pub struct LintContext<'a> {
    pub catalog_before: &'a Catalog,  // State BEFORE applying current unit
    pub catalog_after: &'a Catalog,   // State AFTER applying current unit
    pub tables_created_in_change: &'a HashSet<RelationName>,  // For "new table" detection
    pub tables_before_unit: TablesBeforeUnit,  // Which table a name means before each statement, for names a table rename of the unit takes or gives
    pub named_like_temporary_tables_of_unit: HashSet<RelationName>,  // unqualified names the unit also creates a temporary table under: never unseen
    pub transaction_mode: TransactionMode,  // From MigrationUnit metadata
    pub transaction_opt_out: TransactionOptOut,  // From MigrationUnit: how the author gets the unit run outside a transaction
                                                 // (ChangesetAttribute, ConfigSetting, FileAnnotation { tool, annotation }); PGM003 words its advice by it
    pub file: &'a Path,
    pub rest_of_file: Option<RestOfFile<'a>>,  // Later units up to the last one from the same source file, and the
                                               // pipeline's cell for the catalog after them; None for a file's last unit
}
```

A rule asks `ctx.table_before_unit(stmt_index, name)` which table a statement's name means and whether it is an existing one or one created in the change (next paragraph). It reads `catalog_before` for the schema the statements run against. `catalog_after` is for post-file checks (PGM501, PGM502, PGM503, PGM508). It is the state after the unit, which for a Liquibase changelog file is one changeset, not the file; `ctx.catalog_at_end_of_file()` replays the rest of the file (`ctx.units_in_rest_of_file()`) on a copy of it without printing replay warnings (`replay::catalog_after_units`), and PGM501 calls it for a foreign key the unit leaves uncovered, by adding it or by dropping its covering index. That catalog is the same for every unit of one source file, so it is built on the first call into a cell `LintPipeline` owns, one per source file (`end_of_file_catalogs`), and the file's later units read it. That is correct only because the drivers give the pipeline every unit in order. The pipeline finds a file's last unit by a count it takes once from `later_units` (`units_after_last_of_file`), so a plain SQL file costs one lookup. The two-catalog approach enables single-pass replay without needing separate replay runs.

"Existing table" is decided in one place, `LintContext::table_before_unit(stmt_index, name)`, which takes the index of the statement in the unit and answers `TableBeforeUnit::{InHistory(&TableState), Unseen, CreatedInChange, NoTable}`; `is_existing()` holds for `InHistory` and `Unseen`. The helpers that answered for a name without a statement index are gone (#361). The fields they read, `catalog_before` and `tables_created_in_change`, are still public, and a rule does not read them to decide this. An existing table is one not created in the change (`tables_created_in_change`) that is either in `catalog_before` or unseen (`is_unseen_table`: not a `pg_temp` name, not an unqualified name the unit creates a temporary table under in another statement (`named_like_temporary_tables_of_unit`, which `LintPipeline::lint` fills with `names_shared_with_temporary_tables_of`, from `IrNode::table_names`, so `DROP TABLE IF EXISTS tmp_ids; CREATE TEMPORARY TABLE tmp_ids (...)` is silent), and neither catalog has seen a relation of that name, so the table was there before the history starts). The catalogs hold nothing about an unseen table. A rule that reports a statement because its table is existing passes its finding through `ctx.with_unseen_table_note(..)`, which appends the one sentence saying the linter has not seen the table created and sets `Finding::has_unseen_table_note`; `alter_table_check` does it for the rules built on it. `group_repeated_findings` never merges a finding that has the note with one that does not. A rule that reports what the catalog shows (constraints a `DROP COLUMN` removes, a redundant index, a `USING INDEX` target) stays silent on an unseen table. Both answers are per unit, not per statement, with one exception: a name that a table rename of the unit takes or gives. `ctx.table_before_unit(stmt_index, name)` answers for the table the name means just before that statement (`InHistory` carries the state from `catalog_before` under the name the table had there), so after `ALTER TABLE orders RENAME TO purchases` a statement on `purchases` is on the existing table. It reads `ctx.tables_before_unit` (`src/catalog/replay/tables_before_unit.rs`), which `replay::apply_statements_tracing` writes during the pipeline's own replay of the unit by comparing the catalog before and after each `CreateTable`, `CreateTableAs`, `RenameTable`, `DropTable` and `DropSchema`. A rename replay rejects leaves nothing, and a unit without an accepted table rename, or with a `ROLLBACK`, `ROLLBACK TO` or `ROLLBACK PREPARED` (`replay::rolls_something_back`, #371), records nothing. For any other name `table_before_unit` gives the one answer of the unit (`table_before_unit_by_name_alone`). Unseen stays one answer per unit there too. `alter_table_check::check_alter_actions*` ask it (PGM004, 007, 008, 009, 014, 015, 019), and so do PGM201 and PGM203, which look the `CASCADE` dependents up under `TableBeforeUnit::key_before_unit` because replay never rewrites a foreign key's `ref_table` on a rename (#435). PGM005 asks it for the parent and the table to attach. PGM024 (`partition_parent_lock.rs`) reads the partition tree from `catalog_before` and compares the dropped partition, the unit's dropped tables and its detached partitions by `ctx.name_before_unit(stmt_index, name)`, the name the table had before the unit (the name itself when no rename of the unit takes or gives it, `None` for a table the unit created or no table); its message names the parent by the name it has when the statement runs (`verify/lock-tests/tests/partition_parent_lock_after_rename.rs` pins that PG locks the same relations after a rename). PGM001, 006, 013, 016, 017, 018, 020, 021, 302, 403, 504 and 505 ask it for the table their statement names; the ones that also need the state before the statement get both from `replay::map_with_index_and_state_before_if_needed`. PGM006 keeps reporting a name the catalogs hold no table for, unless a rename of the unit takes or gives that name. PGM403 asks `table_before_unit_matches_scope(.., TableScope::AnyPreExisting)`. PGM505 keys the columns the unit added by `name_before_unit`. PGM002 finds the table through the dropped index in `catalog_before` and asks `table_before_unit(0, ..)` for it. When a rename takes or gives that table's name (`follows_from_statement_to_statement`) and the unit has a statement that can give an index a name (`CreateIndex`, `CreateTable`, `AlterTable`, `RenameIndex`), it also reads the catalog just before the statement. An index of that name on another table there is the one the statement drops: the rule asks `table_before_unit(stmt_index, ..)` for that table, reports the drop under that table's name when it is existing, and stays silent when the change created it (the new table of a swap). PGM002 names the table, and PGM024 its parent, through `names_given_by_renames::NamesGivenByRenames`, built once per unit. It gives the name from before the unit once the unit has dropped the table. PGM504's swap exemption is by name: the rename is not reported when a later statement of the unit gives the old name to a table (`CreateTable`, a non-temporary `CreateTableAs`, or a `RenameTable` of a table onto it) and the name still has that table at the end of the unit. A later `DropTable` of it or of a partitioned ancestor, a `DropSchema` with CASCADE or an unreported rename away ends the exemption, and in a unit with a `Rollback` nothing is exempt this way. `src/rules/renamed_table_tests.rs` covers the rules together, and `tests/rename_in_file.rs` runs them on the `rename-in-file` fixture repo. PGM504 alone judges an unseen table by the state just before its statement (`is_unseen_table_before`), so the rename-away in a table swap is reported; the pipeline adds a name a unit renames a created table to to `tables_created_in_change` after that unit's rules have run. The parser builds `AlterTable` and `RenameColumn` only for statements written for a table (`ALTER VIEW`, `ALTER FOREIGN TABLE`, `ALTER SEQUENCE`, `ALTER TYPE` and `ALTER MATERIALIZED VIEW` are `Ignored`). `docs/rules.md.j2`, "Tables the migration history never creates", says what users see, and `design/replay.md` lists what replay does not follow. `src/rules/unseen_table_tests.rs` covers the rules together.

A rule that needs the schema as it stands just before one statement, rather than before or after the whole unit, gets it from `replay::map_with_state_before`, which replays the unit's earlier statements on a copy of `catalog_before` (no copy for a unit of one statement, which gets `catalog_before` itself, nor for no statements). `src/rules/using_index.rs` uses it to resolve the index of `ADD PRIMARY KEY` / `ADD UNIQUE ... USING INDEX` (PGM016, PGM017, PGM107), `src/rules/drop_column_check.rs` to read the constraints a `DROP COLUMN` removes as the unit's earlier statements leave them (PGM010, PGM011; a constraint the statement itself drops by name is not reported), PGM501 to find the index a `DROP INDEX`, `DROP CONSTRAINT` or `DROP COLUMN` drops (renamed or created earlier in the unit) and the statement that ends a foreign key's coverage, and PGM505 to tell an `ADD COLUMN` that adds a column, whose later rename in the unit it does not report, from an `ADD COLUMN IF NOT EXISTS` of a column the table has. No rule skips a statement because PostgreSQL rejects it: replay leaves such a statement out where the catalog shows the rejection (a rename or `CREATE INDEX` onto a taken name, `DROP INDEX` of a constraint's index, `USING INDEX` of another table's index), and each rule reports it as it would a statement PostgreSQL accepts. `UsingIndex::in_catalog` takes an index of another table for the altered table's own.

A rule that needs to know which statements run in the same transaction (locks held together until it ends) or inside a transaction block (where `CONCURRENTLY` fails) calls `ctx.transaction_windows(statements)` (`src/rules/transaction_window.rs`). It splits the unit into `TransactionWindow`s, each a contiguous `statement_range()` of statement indices with a `kind()`: `Autocommit` (one SQL statement on its own; the nodes of `DROP TABLE a, b` share it), `BeginBlock` (`BEGIN` through `COMMIT`/`ROLLBACK`, or to the end of the unit when nothing ends it), `ToolTransaction` (a transaction the migration tool opens: from the first statement, or from the statement after a `COMMIT`/`ROLLBACK` in the file, to the next `COMMIT`/`ROLLBACK` or the end of the unit) or `ImplicitTransaction` (the same ranges, for the implicit transaction block PostgreSQL runs a query of several statements in). The unit's `TransactionMode` (`src/input/mod.rs`) decides which. `OneStatementAtATime` (`[migrations] transaction_mode = "one_statement_at_a_time"`, or a Liquibase changeset with `runInTransaction="false"`) gives `Autocommit` and `BeginBlock` windows. `OneTransactionPerFile` (`transaction_mode = "one_transaction_per_file"`, or any other Liquibase changeset) makes every window a `ToolTransaction`. `OneQueryPerFile` (`transaction_mode = "one_query_per_file"`, the default, `TransactionMode::DEFAULT_FOR_PLAIN_SQL`: golang-migrate as it ships, which sends the file as one query) gives a unit of one SQL statement the windows of `OneStatementAtATime` and a unit of two or more the windows of `OneTransactionPerFile` with the kind `ImplicitTransaction`; statements are counted by span, so `DROP TABLE a, b` is one and so is `COMMIT AND CHAIN`, and a statement that fails to parse counts as the one statement it is. The config value is the variant in snake case (`TransactionMode::config_value`); `MigrationsConfig::plain_sql_transaction_mode` reads it for `SqlLoader`, and the Liquibase strategy ignores the key. `[migrations] run_in_transaction`, which the key replaces, is a config error whose message depends on the value written and on the `strategy` and `transaction_mode` written next to it (`KEYS_REMOVED_IN_3_0` in `src/config.rs`). `TransactionMode::from_run_in_transaction` maps the Liquibase bridge's per-changeset boolean and the `txn:` boolean of `lint_ctx!`. Under `OneTransactionPerFile` every window is a `ToolTransaction`, because the statements after the file's `COMMIT` run in a new transaction: golang-migrate's default single `Exec` runs them as a new implicit transaction (`verify/lock-tests/tests/pgm003_concurrently_after_commit.rs`; `verify/lock-tests/tests/migration_file_transaction_modes.rs` measures the one-query and one-statement-at-a-time modes), and JDBC runners with autocommit off (Flyway, Liquibase) send a fresh `BEGIN` (not measured). A `BEGIN` in the file does nothing there, because a transaction, the tool's, is always open. `psql --single-transaction` would run them as autocommit statements instead; the windows do not model that. Every node, `TransactionControl` included, is in exactly one window; a `BEGIN` inside a transaction and a `COMMIT`/`ROLLBACK` outside one do nothing, as in PostgreSQL. Look a statement's window up by index with `window_of(index)`, not by span: the two nodes of `COMMIT AND CHAIN` share a span but not a window. The windows are built on each call, not cached on the context. Do not use them to decide whether a table is new; `ctx.table_before_unit` does that.

A removed rule keeps its ID in `REMOVED_RULES` (`src/rules/removed.rs`), one `RemovedRule::new("PGM023", "3.0")` line per rule, and has no `RuleId` variant. A rule ID that a user writes (`--explain`, `rules.disabled`, `rules.enabled`, suppression comments) is parsed by `WrittenRuleId` (`src/rules/written_rule_id.rs`), the only place that folds letter case: it answers with the `RuleId`, the `RemovedRule` or an `UnknownRuleId` that carries the ID as written. `RuleId::from_str` and `RemovedRule::find` match the upper-case form only. A removed rule's ID is accepted and does nothing. A suppression comment that names it is read silently (`parse_suppressions` in `src/suppress.rs`): no warning, the comment's other IDs still apply, so nobody has to edit an applied migration because a rule was removed. `rules.disabled` and `rules.enabled` leave it out and record it in `RulesConfig::removed` (`WrittenRulesConfig` in `src/config.rs`); deserialization prints nothing, and `read_config_file` in `src/main.rs` prints one `RemovedRuleSetting::warning` per list and ID. `--explain` of it exits 2 with `RemovedRule::notice`. To remove a rule, undo the steps of "Adding a New Rule" and add its line to `REMOVED_RULES`.

#### Rule Severities
Four levels (`src/rules/severity.rs`), ordered `Info < Minor < Major < Critical`:
- **CRITICAL**: Causes downtime or data corruption (e.g., missing `CONCURRENTLY`)
- **MAJOR**: Performance issues or schema problems (e.g., missing FK index, no primary key)
- **MINOR**: Potentially unintended behavior
- **INFO**: Informational findings

`cli.fail_on` and `--fail-on` are read by `FailOn::parse` (`src/config.rs`), which also takes `none` and rejects `blocker` as removed in 3.0.

#### Rules (47 total)

**0xx — Unsafe DDL** (PGM001–PGM024): Missing CONCURRENTLY, table rewrites, unsafe constraint additions, silent side effects from DROP COLUMN, VACUUM FULL, REINDEX, partition operations (naming the partitioned parents one transaction locks together).
**1xx — Type Anti-patterns** (PGM101–PGM109): timestamp without tz, timestamp(0) rounding, char(n), money, serial, json, integer PK, varchar(n), floating-point. PGM108 (varchar(n)) is opt-in.
**2xx — Destructive Operations** (PGM201–PGM205): DROP TABLE, TRUNCATE (each MAJOR with CASCADE), DROP SCHEMA CASCADE.
**3xx — DML in Migrations** (PGM302): UPDATE, DELETE on existing tables; MAJOR without a WHERE clause.
**4xx — Idempotency Guards** (PGM401–PGM403): Missing IF EXISTS / IF NOT EXISTS, misleading IF NOT EXISTS no-ops. Opt-in.
**5xx — Schema Design** (PGM501–PGM509): Missing FK index, no PK, UNIQUE NOT NULL instead of PK, renames, unlogged tables, redundant indexes, mixed-case/reserved-word identifiers.
**9xx — Meta-behavior** (PGM902): Statements that fail to parse, which no other rule checks.

## Development Workflow

### Adding a New Rule

1. Define rule in `src/rules/pgmXXX.rs`, starting with `#![doc = include_str!("docs/pgmXXX.md")]`. The module does not implement `Rule`; it exposes `pub(super)` items that `dispatch_rules!` wires up:
   - `DESCRIPTION: &str` - short summary; the only copy of the rule's title
   - `EXPLAIN: &str` - `include_str!("docs/pgmXXX.md")`
   - `DEFAULT_SEVERITY: Severity` - Critical, Major, Minor, Info
   - `fn check(rule: impl Rule, statements: &[Located<IrNode>], ctx: &LintContext<'_>) -> Vec<Finding>` - main rule logic; build findings with `rule.make_finding(..)` and their messages with `finding_message!` (`src/message.rs`). A backtick in a template is syntax. It marks code the linter wrote. A literal backtick is written twice. A placeholder inside backticks takes a `Code` (`code!("...")`), never a name from a migration

   A rule that reports a statement because its table is an existing one asks `ctx.table_before_unit(index, name)`, with the statement's index in `statements` and the table's `name.relation()`, and reports when `.is_existing()` holds (`alter_table_check::check_alter_actions` does it for `ALTER TABLE` rules). Never look the statement's name up in `catalog_before` or `tables_created_in_change` yourself: a table renamed earlier in the file is under its old name there, and after a swap the old name means the new table. `InHistory(table)` gives the table's state from before the unit; pass the finding through `ctx.with_unseen_table_note(..)`.
2. Write `src/rules/docs/pgmXXX.md`, the rule's markdown body. It is the module doc, the `--explain` output (printed verbatim) and the `docs/rules.md` body. No title line, no headings, a language tag on every fence, absolute docs URLs for cross-references; `src/rules/rule_docs_tests.rs` enforces this. Every `sql` block sits under an `**Example**` (the rule reports it), `**Fix**` (the rule does not, and no rule reports it at MAJOR or above) or `**Still reported**` label, and `src/rules/rule_doc_examples_tests.rs` lints it that way; give the example's schema in that file's `SCHEMAS_BEFORE` when the doc does not show it. `CONTRIBUTING.md` step 6 has the conventions.
3. Register the rule:
   - `src/rules/rule_id.rs`: add a `PgmXXX` variant to `RuleId` in its family section (doc comment plus `#[strum(serialize = "PGMXXX")]`), and a `PgmXXX => pgmXXX,` line to the `dispatch_rules!` invocation
   - `src/rules/mod.rs`: add `mod pgmXXX;`, and bump the `RuleId::iter().count()` assertion in `test_rule_id_display_round_trip`
   - Opt-in rules only: add the variant to `RuleId::default_enabled()`
4. Add unit tests with positive and negative cases in the rule file's `#[cfg(test)] mod tests`, using `CatalogBuilder` plus `lint_ctx!` and `located` from `src/rules/test_helpers.rs`, calling `RuleId::PgmXXX.check(..)` and snapshotting the findings with `insta`
5. Add a violation to fixture repo `tests/fixtures/repos/all-rules/` and a suppressed one to `tests/fixtures/repos/suppressed/`; `tests/baseline.rs` fails if any lint rule does not fire in either
6. Update the hand-written rule count and family ranges: the count in `README.md` (twice), `docs/index.md` and the Rules heading above, and the family's range in `README.md` and this file when the new ID extends it. `docs/rules.md` fills in its count from `{{ rule_count }}`.
7. Run `cargo test --features docgen`, accept the `rules_md` snapshot along with the rule's own and the `--list-rules` snapshot of `tests/e2e.rs` (`cargo insta accept`), then `make docs-sync` to regenerate `docs/rules.md`. Any later change to a rule's markdown needs the same pass.

### Working with IR

When modifying the IR layer (`src/parser/ir.rs`):
- Changes cascade to parser, catalog replay, and all rules
- Update the IR contract first, then notify affected components
- Preserve `SourceSpan` (line numbers) for accurate error reporting

### Catalog Replay

The replay engine (`src/catalog/replay.rs`) applies a unit with:
```rust
pub(crate) fn apply(catalog: &mut Catalog, unit: &MigrationUnit);
```

`MigrationUnit` defaults to `MigrationUnit<ResolvedName>`, so replay only accepts units that have been through `resolve_units`. `apply` is `apply_statements` followed by `end_session`, which removes the unit's temporary tables.

`LintPipeline` (`src/pipeline.rs`) drives replay. It owns the catalog, `catalog_before_next_unit` and `tables_created_in_change`; `lint_history` feeds it the resolved units in order, calling `lint` for changed files, with the units after the linted one, and `replay` for the rest. Every unit is a forward migration:
```rust
impl LintPipeline {
    fn replay(&mut self, unit: &MigrationUnit) {
        self.catalog_before_next_unit = None;             // not applied twice; the next lint copies the catalog
        apply(&mut self.catalog, unit);
    }

    fn lint(&mut self, unit: &MigrationUnit, later_units: &[MigrationUnit], rules: &[RuleId]) -> Vec<Finding> {
        let mut catalog_before = self.catalog_before_next_unit.take()
            .unwrap_or_else(|| self.catalog.clone());     // a copy only for the first unit linted after a replayed one
        let tables_before_unit = apply_statements_tracing(&mut self.catalog, unit, &self.tables_created_in_change);
        record tables the unit creates in self.tables_created_in_change;
        run rules with (&catalog_before, &self.catalog);  // catalog_after is current catalog
                                                          // rest_of_file = later_units up to the last from unit's file,
                                                          // with the cell kept for that file; None for its last unit
        end_session(&mut self.catalog);                   // the unit's temporary tables go
        apply_without_warnings(&mut catalog_before, unit); // the same unit and end of session: now equal to self.catalog
        self.catalog_before_next_unit = Some(catalog_before);
    }
}
```

Copying the catalog for every linted unit made a run that lints a whole history quadratic in its length, so `lint` copies only for the first unit it is given and when the previous unit was replayed. `pipeline::tests::catalog_before_matches_a_copy_of_the_catalog` compares the findings with those of a pipeline that copies for every unit, over the fixture repos.

The `apply` function handles all `IrNode` variants.

### Catalog Test Builders

Use the builder pattern to set up catalog state in tests (defined in `src/catalog/builder.rs`):
```rust
let catalog = CatalogBuilder::new()
    .table("orders", |t| {
        t.column("id", "int", false)
         .column("status", "text", true)
         .index("idx_status", &["status"], false)
         .pk(&["id"])
         .fk("fk_customer", &["customer_id"], "customers", &["id"]);
    })
    .build();
```

Table names, including `fk`'s referenced table, are written `"orders"` (meaning `public.orders`; `TEST_DEFAULT_SCHEMA = "public"`) or `"audit.orders"`. `rel("orders")` and `rel_in("audit", "orders")` build the matching `RelationName`, and `test_relation(..)` accepts either written form.

To inspect a catalog in tests, use the `#[cfg(test)]` `CatalogAssertions` trait from the same file rather than `get_table(&rel(..))`; only tests of the lookup API itself call `get_table` directly. On failure each method panics with a message listing what the catalog actually holds:
- `catalog.table("orders") -> &TableState`
- `assert_table("orders")` / `assert_no_table("audit.orders")`
- `assert_partition_children("parent", &["child"])` - compared as sets
- `assert_index_owner("idx_status", "orders")` / `assert_index_unregistered("idx_status")` - index names are bare
- `assert_same_state_as(&expected)` - same tables, in the same state, the same index registrations and the same names seen without state

### Test Fixture Repos

Integration tests use fixture repos in `tests/fixtures/repos/`:
- `all-rules/` - One violation per rule
- `bridge-table/` - PGM501 negative case: a bridge table whose composite PK `(x_id, y_id)` the rule counts as covering both FKs. The FK on `y_id` is an accepted false negative, measured in `verify/tests/fk/pgm501_fk_nonleading_index_column.sql`
- `catalog-ops/` - Catalog operations (DROP NOT NULL, DROP CONSTRAINT, SET/DROP DEFAULT, hash indexes); `V008` and `V009` reuse temporary table and index names across migrations and against permanent relations, which replay takes without a warning; `V005` and `V006` are statements PostgreSQL rejects and replay leaves out (`V006` prints the `CREATE INDEX ... skipped` warning); `V010` and `V011` have UNIQUE identity and serial columns, which the catalog records as NOT NULL; `V012` and `V013` have primary keys written at table level and added by `ALTER TABLE`, whose columns the catalog records as NOT NULL (PGM016 negative case for a key swap onto a rebuilt index); `V014` runs `SET NOT NULL` on columns that are already NOT NULL, which PGM013 does not report, and on three nullable ones, which it does
- `clean/` - All migrations correct when every file is changed, expect 0 findings (`V003` indexes a table `V001` created without `CONCURRENTLY`)
- `enterprise/` - Realistic 31-file migration history
- `fk-with-later-index/` - PGM501 FK detection across migration boundaries; `V004__drop_index.sql` drops the covering index again, the drop-coverage case, and `V006__rename_then_drop_index.sql` drops it under the name an `ALTER INDEX ... RENAME TO` earlier in the file gave it
- `go-migrate/` - go-migrate convention (.up.sql files loaded, .down.sql files ignored)
- `goose/` - goose history for `strategy = "goose"` (`tests/goose.rs`): sequence and timestamp versions, a `NO TRANSACTION` file with `CREATE INDEX CONCURRENTLY`, the same in a file that runs in goose's transaction (PGM003), a function body in a `StatementBegin` block, an `ENVSUB` placeholder (PGM902), a `.go` migration that is not read, and down sections that drop what the up creates
- `go-migrate-real-world/` - golang-migrate history of patterns seen in real migration histories (repartition by swap, `CONCURRENTLY` files, `DO` blocks, up and down files that do not pair by name); `tests/real_world_go_migrate.rs` pins the exact findings per file, wrong and missing ones included
- `liquibase-fresh/` - Liquibase bridge on a fresh repo with every changeset changed, expect only PGM402
- `liquibase-multi-schema/` - Liquibase bridge with multi-schema changelogs
- `liquibase-real-world/` - Liquibase changelog of patterns seen in real migration histories (identity column, taken index name, nameless `<dropPrimaryKey>`, `<sqlFile>`, `dbms` preconditions, duplicate include, unresolved `${property}`, formatted SQL); `tests/real_world_liquibase.rs` pins the exact findings per file through the bridge under the default rules, wrong and missing ones included
- `liquibase-line-numbers/` - A YAML master that includes a formatted SQL, a YAML and a JSON changelog; `tests/bridge.rs` and the bridge's `ChangelogLineNumbersTest` check that each statement is reported on its line of the file (comments, `--rollback` and `--preconditions` lines, `splitStatements:false`, `endDelimiter`, two statements on one line, a `sql` block)
- `liquibase-rollback/` - Liquibase changesets with `<rollback>` blocks (inline SQL, nested changes, `<sqlFile>`, a `changeSetId` reference, empty, rollback only) and a derived rollback; the bridge must emit only the forward SQL
- `liquibase-search-path/` - Spring Boot layout for `[liquibase] search_paths`: a YAML master whose `include` and `includeAll` are relative to `src/main/resources`
- `liquibase-skipped-change/` - Changesets that hold a `loadData` beside other changes, in XML, YAML and JSON: the bridge skips the `loadData` alone and the other changes keep their lines
- `liquibase-sql-file/` - Changesets whose SQL is in files of their own (`sqlFile`, `createProcedure` and `createView` with `path`): the bridge reports their findings in the SQL files, and lints one when it or its changelog is changed, with the rest of its changeset; PGM501 judges such a unit at the end of its changelog (`MigrationUnit::migration_file`)
- `liquibase-xml/` - Liquibase XML changelog of 13 files; `tests/bridge.rs` lints each file as the only changed file through the bridge and compares severity, rule and line. The comments in each file say what is reported for its changesets
- `multi-schema/` - Cross-schema FKs, name isolation, drop isolation
- `parse-failures/` - Statements that fail to parse, run through the binary by `tests/parse_failures.rs` as text and SARIF: one in a replayed file (`V002`, stderr warning, its other statement replayed), one before a statement that is still linted (`V003`), a suppressed one (`V004`), five in one file that group (`V005`), an unterminated string that makes the whole file one finding (`V006`), the same suppressed by a next-statement comment at the top (`V007`) and by `suppress-file` (`V008`), and an unresolved `${...}` placeholder (`V009`)
- `paired-downs/` - Ignored `.down.sql` files: go-migrate downs that sort before their `.up.sql` and get no finding when changed, and `000003_scale_down.sql`, a forward migration named like a down, which is loaded and linted like any other
- `partition-lock-hazard/` - PGM024: a repartition of 5 partitioned parents in one transaction (one CRITICAL finding per parent, each naming all five; the default `group_threshold` reports the five as one grouped finding), the safe DETACH CONCURRENTLY then DROP, two whole hierarchies dropped partitions first in `V004__drop_whole_hierarchies.sql` (no finding), and `V005__parents_locked_alone_then_together.sql`, where per-unit dedup keeps each parent's CRITICAL finding from the shared transaction, not the MAJOR one from where it is locked alone
- `rename-in-file/` - golang-migrate history whose changed files rename a table and go on under the new name (#361), run through the binary by `tests/rename_in_file.rs` under the default rules; every file runs on PG against tables with rows: a rename followed by `UPDATE`, `SET NOT NULL`, `ALTER COLUMN TYPE`, `DROP COLUMN` and `CREATE INDEX` on the new name (`000004`), a swap by rename and `CREATE TABLE` of the old name (`000005`: only the `DROP TABLE` of the old table is reported), a swap by two renames (`000006`: the rename-away and the `DROP TABLE` of the old table are reported, nothing on the new table but the false PGM502 of #434), a renamed partitioned parent (`000007`: PGM024 names it by its new name) and a rename inside `BEGIN` ... `ROLLBACK` (`000008`: not followed, so the statement after it on the old name is reported and the one on the new name is not; the PGM504 on the rename that never happens is #371)
- `repeated-findings/` - Grouping: 20 `DROP TABLE` without IF EXISTS in one file (PGM201 and PGM401 floods), and a file where one suppressed statement keeps PGM401 below `group_threshold`
- `schema-qualified/` - Schema-qualified names and cross-schema references
- `suppressed/` - All violations suppressed, expect 0 findings
- `transaction-modes/` - `[migrations] transaction_mode`: a file that holds one `CREATE INDEX CONCURRENTLY` (PGM003 under `one_transaction_per_file` only) and a file that holds a `SET` before one (PGM003 under `one_transaction_per_file` and under `one_query_per_file`, which is also the run without the key, not under `one_statement_at_a_time`)
- `unseen-tables/` - A history that starts after its first tables exist, run through the binary by `tests/unseen_tables.rs` as text and SARIF: a finding with the unseen-table note, a suppressed one, a file whose findings with and without the note group separately, two table swaps, `CREATE TABLE IF NOT EXISTS` of an unseen name, `ALTER TABLE` on a view and a sequence the history creates (no finding), and `DROP TABLE IF EXISTS` of a name before the `CREATE TEMP TABLE` of it (no finding)
- `unpadded-versions/` - File order: `V10__index_orders.sql` indexes without CONCURRENTLY the table `V2__create_orders.sql` creates, and its PGM001 finding has no unseen-table note because `V2` is replayed before `V10`

## Important Constraints

- No `unwrap()` or `expect()` in library code - use `thiserror` for error handling
- Names, file names, SQL and bridge output come from the pull request's author. Write them only through `src/neutralise.rs`: `stderr_line!` (one message, one line), `stderr_lines!` / `stdout_lines!` (text whose line breaks are ours), `markdown::text` / `markdown::code_span` in comment bodies, `workflow_command::message` / `property` in annotations, `sarif::message_text`. Clippy enforces part of this: `println!`/`eprintln!` are denied in the library and the binary, and `std::io::stdout()`/`std::io::stderr()` are disallowed everywhere (`clippy.toml`) but at the sites with an `#[allow]` and a reason. It does not check that a comment body, an annotation or a SARIF message used its sink's function, nor that a value with a line break was put on one line before going into text that keeps line breaks; that is on you and the sink tests. Never neutralise a finding's message before it is grouped or hashed
- All public functions require doc comments
- A rule writes a list of names in a message through `src/rules/listing.rs`: `listed` or `listed_quoted` for tables and indexes (cut after 10), `listed_columns` for the columns of one key (cut after 32). A cut list ends with `, and {k} more`, and a list one name over its limit is written in full. `src/rules/listing_tests.rs` fails on a hand-written `.join(`, `.concat(`, `collect::<String>()`, `{:?}` or `{:#?}` in rule code
- Index column order must be preserved (affects PGM508's prefix-based redundant-index detection via `Overlap::between`)
- `pg_query` uses libpg_query bindings - use the pg_query_spike.rs test file to figure out the AST.
- Down migrations (name ends in `.down.sql`, any letter case) are ignored: the SQL loader drops them, and nothing in normalize, replay, the pipeline, the rules or the drivers knows about them. `_down.sql` is not a down convention: a forward migration must never be skipped
- Error paths: config errors exit 2. A statement that fails to parse is never a tool error: in a changed file it is a PGM902 finding, in a file that is only replayed `lint_history` warns with `MigrationUnit::parse_failure_warning`, which a run prints on stderr (with the path as reports write it) and there is no finding, so an old file never fails a later run. A changed file gets `MigrationUnit::parse_failure_warning_of_a_changed_unit`, which also says the statement is not linted and that PGM902 is disabled, when `rules.disabled` lists PGM902 (it is the only way the rule leaves the active set). A suppression comment does not silence that warning, and a suppressed PGM902 finding gets none. Replay skips the statement either way and records nothing about it
- A file whose path comes from changelog content or from walking a migrations directory is read through `ProjectFiles` (`src/input/project_files.rs`, built by `Config::project_files()`), never with `std::fs` directly. It refuses a file outside the project (the working directory, the config file's directory when it is or holds the working directory, and configured paths written outside both), with a `.git` directory anywhere in its path, under `/proc`, `/sys` or `/dev`, a file that is not regular and one over 64 MiB. `Config::project_files()` is fallible: a configured path written outside both directories that passes a symbolic link of the checkout, or leads into `.git`, `/proc`, `/sys` or `/dev`, is a configuration error (`RootError`). The bridge applies the same rules in `ProjectFiles.java` behind `ProjectResourceAccessor`, with the roots passed as `--readable-root`
- A report file is written through `ReportDirectory` (`src/output/report_directory.rs`, built by `Config::report_directory()`), never with `std::fs` directly: `[output] dir` and the checkout come from the pull request. It refuses a directory outside the working directory and the config file's directory when that holds it (the roots of `ProjectFiles` without the configured paths), a symbolic link or a non-directory anywhere from that root down to the report file, a report file that is a hard link or not regular, and a `.git` directory. A refusal is `ReportError::Refused`, which `report_failure` in `src/main.rs` turns into a configuration error (exit 2); the plain run checks the directory before linting only when a format writes a file, `github-review` always
- Never write inline spike tests or temporary test files — always add spike tests to `tests/pg_query_spike.rs`

## Key Files Reference

- **Rule pages**: `src/rules/docs/pgmXXX.md` - What each rule reports and what it doesn't; `docs/rules.md` is generated from them
- **User docs**: `README.md`, `docs/` - Configuration, the GitHub Action, Liquibase, upgrading
- **Design notes**: `design/` - Contributor notes on replay and its limits (`design/replay.md`) and on the `github-review` comment protocol (`design/github-review-comments.md`). Kept true by review; not a specification
- **Releases**: `RELEASING.md` - How a release is made. `.github/workflows/prepare-release.yml`, started by hand, builds the release files in the release pull request and commits their SHA-256 as `release-checksums.txt`; `.github/workflows/release-please.yml` builds nothing: on a push it sets the pull request's `release-checksums` status and, after the merge, publishes those files (format and reader: `scripts/release-checksums.sh`; the workflows' steps: `scripts/release/`, tested by `scripts/tests/test-release-scripts.sh`). `scripts/download-binary.sh`, the Action's installer, verifies against that file (`scripts/tests/test-download-binary.sh`). Never write `release-checksums.txt` by hand

The code is the source of truth for behaviour. A behaviour change updates the rule page or user doc that describes it, and `design/` when it changes what the notes there say.
