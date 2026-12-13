# pg-migration-lint — Specification v1

## 1. Overview

A Rust CLI tool that statically analyzes PostgreSQL migration files for common safety and correctness issues. It builds an internal table catalog by replaying the full migration history, then lints only new/changed files. Output is consumed by GitHub Code Scanning (SARIF), or read as text.

### Non-goals for v1

- Jenkins integration (deferred)
- Multiple independent migration sets / monorepo support (deferred)
- Declarative rule DSL / user-authored rules (deferred)
- Incremental/cached replay (deferred; brute-force on every run)
- Single-file Liquibase changelog support (deferred; when all changesets live in one file, changed-file detection cannot distinguish new vs. existing changesets without git diffing, which is out of scope — the tool's contract is "CI tells us what changed")
- Lightweight XML fallback parser (dropped; if you use Liquibase, a JRE is available — use the bridge jar or `update-sql`)
- Built-in git integration (explicitly rejected; weakens focus)

---

## 2. Input Sources

### 2.1 Raw SQL migrations

- Individual `.up.sql` files (go-migrate convention); their `.down.sql` files are ignored (see below)
- Single-file-with-many-statements (`;`-delimited)
- Standalone `.sql` files

Files are read as UTF-8. A UTF-8 byte order mark at the start of a file is skipped before the file is parsed and before its suppression comments are read, and line numbers are those of the file. The PostgreSQL server rejects a statement that starts with the mark, and `psql` strips it from the start of a script, so a migration file with the mark runs only under a migration runner that strips it. The linter reports nothing about the mark itself.

**Down migrations are ignored.** A down migration is a file whose name ends in `.down.sql`, the golang-migrate convention (`000001_create_users.down.sql`). The whole suffix matches in any letter case: `X.DOWN.sql` and `X.Down.SQL` are down migrations too. Under golang-migrate a file with that suffix is always a down migration.

Every other `.sql` file is a forward migration: loaded, replayed and linted. That includes a name ending in `_down.sql` in any letter case (`V001__create_users_down.sql`, `V012__scale_down.sql`, `X_DOWN.sql`), a name with `.down` before another marker (`000024_closures.down.up.sql`, `X.DOWN.UP.sql`), and a name that merely contains "down" (`downtown_orders.sql`). A name ending in `_down.sql` cannot be told from a forward migration named that way, and a forward migration must never be skipped, so `_down.sql` is not a down migration convention. A project that really names its down migrations `X_down.sql` must rename them to `X.down.sql` or keep them outside `migrations.paths`; otherwise they are replayed and linted as forward migrations.

The SQL loader leaves a down migration out of the migration history, so nothing after the loader knows it exists:

- It is never read or parsed, so a down file that cannot be read causes no error.
- It is never replayed: it changes nothing in the schema later migrations are linted against (§3.3).
- It is never linted: it gets no findings, also when it is named in `--changed-files`, and a run whose changed files are all down migrations exits 0. Nothing is printed about it, and it is not counted in the `linted N of M migration file(s)` summary.
- It does not need an up migration next to it, and a down migration given directly as a `migrations.paths` entry is left out too.

Linting down migrations (2.x: every finding capped to INFO, PGM901) found nothing useful on real migration histories: a down migration undoes its up migration, so it drops and rewrites by design, and is not what a pull request is reviewed for.

### 2.2 Liquibase

- **Raw SQL changesets**: parsed directly

- **XML changelogs**: two strategies, tried in order:

  1. **Preferred**: `liquibase-bridge.jar` — a minimal Java CLI (~100 LOC) that embeds Liquibase as a library. Takes a changelog path, programmatically resolves all includes and preconditions, and emits a JSON mapping:
     ```json
     [
       {
         "changeset_id": "20240315-1",
         "author": "robert",
         "sql": "CREATE TABLE orders (...);",
         "xml_file": "db/changelog/20240315-create-orders.xml",
         "xml_line": 5,
         "run_in_transaction": true
       }
     ]
     ```
     Rust shells out to `java -jar liquibase-bridge.jar --changelog <path>` and parses the output. This gives exact changeset-to-SQL traceability with precise line mapping back to the XML source. Requires a JRE, which is already present in CI environments that use Liquibase. When `java` is not on `PATH` the bridge error is ``Failed to execute java: no `java` was found on PATH. The Liquibase bridge JAR needs a Java runtime: install one, or in GitHub Actions add an actions/setup-java step before the lint step (GitHub-hosted Ubuntu runners already have Java).``; any other failure to start `java` keeps the operating system's error after `Failed to execute java: `. Which JAR is run is specified in §6. A JAR that is not at a path the environment variable set is reported as `Bridge JAR not found at: {path} (set by the environment variable PG_MIGRATION_LINT_BRIDGE_JAR)`; for a path from the config file or the default the message ends after the path. When `auto` completes with `update-sql` after the bridge failed, for any reason, and the JAR's path came from the variable, one warning goes to stderr: `Warning: the bridge JAR that PG_MIGRATION_LINT_BRIDGE_JAR names, {path}, was not used: {the bridge's error}`, or `..., {path}, is not there` when the JAR is missing, then on its own line `The changelogs were loaded with liquibase update-sql instead. Set strategy = "bridge" under [liquibase] to make a bridge that fails an error.` The exit code is not affected. A JAR from the config file or the default gives no such warning. When the bridge failed as a JAR older than this release that ignored `liquibase.search_paths`, that failure's own warning is printed and this one is not, so one fallback never prints two warnings.

  2. **Secondary**: invoke `liquibase update-sql` directly if the bridge jar is unavailable but the Liquibase binary exists. Less structured output (raw SQL without changeset-to-line mapping), parsed heuristically.

- Single XML files containing multiple `<changeSet>` elements are supported across both strategies.
- The bridge reads formatted SQL (`--liquibase formatted sql`), YAML and JSON changelogs as well. `xml_file` and `xml_line` keep their names for every format: `xml_line` is the line the changeset opens on in its file, and line N of `sql` stands for line `xml_line + N - 1` of the file (§9 says how exact that is per format). For formatted SQL, YAML and JSON the bridge lays `sql` out for this: it leaves blank lines for the lines of the file that hold no statement and puts statements of one line of the file on one line. When the bridge does not find such a changeset in its file, `xml_line` is 1 and every statement is on line 1 of `sql` (§9). A bridge JAR older than v3.0.0 reports `xml_line` 1 and one statement per line for these formats.

- **Resource roots (`[liquibase] search_paths`)**: Liquibase opens a changelog, and the files it includes, by a name relative to a resource root. Without the key, each loader uses the directory of the master changelog as the only root (the bridge builds its resource accessor over it, `update-sql` gets it as `--search-path`), so only includes relative to that directory resolve. With `search_paths = ["src/main/resources"]` (one or more directories) the roots are those directories, as the classpath is when Liquibase runs inside an application:
  - Each `migrations.paths` entry must be under one of them. It is opened by its path relative to the first root, in the order written, that contains it (compared after resolving symlinks and `.`/`..`), and its `include` and `includeAll` paths resolve against all the roots. An `includeAll` directory that exists in several roots is read from all of them, in Liquibase's order (by path). A file that two roots have under the same relative path is refused by Liquibase (its `duplicateFileMode` defaults to `ERROR`), and the run exits 2. With `duplicateFileMode` `WARN` (`LIQUIBASE_DUPLICATE_FILE_MODE=WARN`) the file of the first root in `search_paths` order is read and reported, with both loaders. The bridge writes nothing but its JSON to stdout: what Liquibase prints there, such as that warning, goes to stderr. An include written with a `classpath:` prefix is not resolved by either loader (known limitation). The key does not change which changes a loader can read: the bridge still skips a `sqlFile` change (see Skipped changes below).
  - The bridge gets one `--search-path <dir>` argument per root and builds a composite of directory resource accessors. `update-sql` gets the roots as one comma-separated `--search-path`; a root with a comma in its path is a config error there (`liquibase.search_paths entry contains a comma, which liquibase update-sql reads as a separator between search paths: {path}. Use the bridge JAR, or a directory without a comma in its path`), also when `auto` falls back to `update-sql`. `--validate-config` reports it as an error under `strategy = "update-sql"` and prints a note without failing under `"auto"`, where the run fails on it only when the bridge does not load the changelog.
  - Liquibase reports each changeset's file relative to a root (`db/changelog/001.sql`), and the loader maps it to the file on disk (`src/main/resources/db/changelog/001.sql`), so findings, suppression comments and `--changed-files` use the same paths as without the key. The bridge names, per changeset, the root Liquibase's own lookup found the file in (`search_path` in its JSON, the directory as it was passed, or `null` when no root has the file). `update-sql` does not, so there the file is taken from the first root that has it. A reported file that no root has, such as a `logicalFilePath`, is placed under the master's root.
  - Errors (exit 2), before a loader runs: `liquibase.search_paths entry not found: {path}`, `liquibase.search_paths entry is not a directory: {path}`, and `migrations path {path} is not under any liquibase.search_paths entry ({roots}). Add the resource root that contains it to search_paths, or remove search_paths to resolve includes relative to the changelog's directory`. `--validate-config` reports the same messages. An empty entry (`""`) is rejected when the config is read.
  - The bridge JAR must be the one released with this version or later. An older JAR ignores `--search-path`: when its output names no search path, the bridge loader fails with a config error that says the JAR is older than this release. A failed bridge is taken for an older JAR when its stderr has a line that starts with `Error processing changelog: `, which every bridge prints when it fails on a changelog, and none that starts with `Search paths: `, which a bridge that knows search paths prints whenever it fails while processing the changelog of a run with them (an argument error, exit 2, prints neither line). Its error then ends with `liquibase.search_paths is set, but this bridge JAR ignored it: the JAR is older than this release of pg-migration-lint. Replace it with the liquibase-bridge.jar of this release.` A failure with neither line, such as a corrupt JAR file or a JVM that does not start, gets no such ending: the error shows the exit status and what the JVM wrote to stderr, which is nothing when it wrote its message to stdout. Under `strategy = "bridge"` either failure ends the run (exit 2). Under `"auto"` the run goes on with `update-sql`, and when that succeeds it prints `Warning: liquibase.search_paths is set and the bridge JAR at {jar} ignored it: the JAR is older than this release of pg-migration-lint. The changelogs were loaded with liquibase update-sql instead; replace the JAR with the one of this release to use the bridge.` on stderr. A fallback after any other bridge failure prints no such warning. The bridge itself exits 2 on an argument it does not know or that lacks its value.
  - With the key, the warning for a changed file that matched no migration (§3.4) covers a changelog anywhere under a search path, not only under the master's directory, and reads `is under liquibase.search_paths` in place of `is under the changelog directory`.
  - Fixture `tests/fixtures/repos/liquibase-search-path`, checked for both loaders in `tests/bridge.rs`.

- **Skipped changes (bridge)**: the bridge takes SQL per change (`Change.generateStatements`, then the SQL generator, against an offline PostgreSQL connection). A change whose SQL it does not have is skipped alone: it contributes no statement, all or nothing, and the other changes of its changeset are emitted (#594). Until then the changeset was skipped as a whole, so a table created beside a `loadData` never reached the catalog and later statements on it were reported as on an unseen table (§4.2).
  - Skipped without being asked for SQL, because the SQL or the rows are in a file the bridge does not read (#623): `loadData`, `loadUpdateData`, `sqlFile`, and `createProcedure` and `createView` written with `path`. That holds whether the file exists or not and whatever `relativeToChangelogFile` or `search_paths` say. The reason on stderr is `the bridge does not read the file {path}, so the SQL of the change is not known`.
  - Skipped because Liquibase throws when asked: `stop`, which throws by design, and any other change for which `generateStatements` or the SQL generator throws. The reason is Liquibase's message with its line breaks replaced by spaces. The changes after a `stop` in its changeset, and the changesets after it, are emitted, though Liquibase would stop there.
  - Skipped because the bridge never runs it: `executeCommand` and `customChange` (see "The bridge runs nothing from a changelog" below).
  - A change that has no SQL is not skipped and gets no warning: an `output` change, an `empty` change, a statement for which the generator answers nothing.
  - Per skipped change the bridge prints one line on stderr, `Warning: Skipped change '{change}' of changeset '{id}' ({file}): {reason}`, where `{change}` is the name the changelog writes the change under. After the last changeset it prints `Warning: N change(s) were skipped; their SQL is neither linted nor replayed. The other changes of their changesets are read as usual`, where N counts the changes of the first two kinds. The loader forwards both to stderr. There is no finding.
  - The SQL of a skipped change is absent from the unit, so it is neither linted nor replayed: rows a `loadData` inserts are not `InsertInto` nodes (no PGM301), and whatever a skipped `sqlFile`, `createProcedure` or `createView` creates, alters or drops is missing from the catalog, so later statements are judged against the schema without it.
  - A changeset left without any statement produces no unit, as one that generates no SQL does.
  - Lines of the remaining statements: in YAML and JSON a skipped change keeps its place among the changes, so each other statement is on the line of its own change; in XML the statements follow the changeset's line one per line, with no line for the skipped change.
  - `update-sql` is not affected: Liquibase's CLI reads the CSV and SQL files, so its units hold the `INSERT` statements of a `loadData` and the SQL of a `sqlFile`. A `loadData` whose CSV file does not exist fails the `update-sql` run as a whole (`... does not exist`), where the bridge skips the change.
  - Fixture `tests/fixtures/repos/liquibase-skipped-change`, checked in `tests/bridge.rs` and the bridge's `SkippedChangeTest`.

- **Rollback blocks**: neither loader emits rollback SQL, so it is neither linted nor replayed. The bridge generates a changeset's `sql` from its forward changes only (`ChangeSet.getChanges()`), and `update-sql` prints the SQL that `update` runs. The contents of a `<rollback>` element (inline SQL, nested changes such as `<sql>`, `<sqlFile>` or `<createTable>`, a `changeSetId`/`changeSetAuthor` reference to another changeset, or an empty `<rollback/>`) and the rollback Liquibase derives for changes like `createTable` are used only by Liquibase's rollback commands (such as `rollback` and `rollback-sql`), and never reach a migration unit. A changeset that holds only a `<rollback>` produces no unit. Every Liquibase unit is therefore a forward unit, and the filename rule of §2.1 is never applied to a changelog or to a `<sqlFile>` (`tests/fixtures/repos/liquibase-rollback`, checked for both loaders in `tests/bridge.rs`).

- **The bridge runs nothing from a changelog**: it reads changelogs and generates SQL, and is built to run no command and no code that a changelog names. What it refuses, and by what:
  - `executeCommand`: the command is not started. Three things each prevent it alone: the bridge generates SQL under the conditions of `liquibase update-sql`, with a `LoggingExecutor` registered for its offline database; `Change.SHOULD_EXECUTE` is `false` in the Liquibase `Scope`; and `generateStatements` is never called for the change.
  - `output`: prints nothing, under the same two conditions (logging executor, `SHOULD_EXECUTE`). It has no SQL and gets no warning.
  - `customChange`: Liquibase's own change constructs the class the changelog names while the changelog is parsed. The bridge registers a change of its own under that name, which keeps the class name and loads nothing; that registration alone prevents the construction. `generateStatements` is never called for it either. A `customChange` whose class is not on the bridge's classpath therefore no longer fails the changelog.
  - An `executeCommand` or `customChange` contributes no statement, and the other changes of its changeset are emitted. Per change the bridge prints on stderr `Warning: Skipped change '{change}' of changeset '{id}' ({file}): the bridge does not run commands or custom code of a changelog; the change has no SQL`. A changeset left without any statement produces no unit.
  - `includeAll` with `resourceComparator` or `filter`: Liquibase loads the named class through the thread's context class loader, which loads no class while the bridge works (Liquibase's own classes come from the loader in the `Scope`). For a `resourceComparator` Liquibase falls back to its standard order and the bridge prints `Warning: the bridge does not load the class '{class}' that an includeAll names as its resourceComparator; the files are read in Liquibase's standard order`. A `filter` is a refusal (below): `the bridge does not load the class '{class}' that an includeAll names as its filter; the bridge does not read a changelog that names one`.
  - A value of the form `text!{some.Class}`: Liquibase constructs `new some.Class("text")` from it when it loads a precondition, a column or another object of a changelog (`AbstractLiquibaseSerializable.convertEscaped`). The bridge refuses the changelog instead (below): `{file}: the value '{value}' has the form 'text!{class}', from which Liquibase constructs an object of that class; the bridge does not read a changelog that holds one. If the value is data, write its change as a sql change of two or more lines, or in a formatted SQL changelog`. The check is on every string value of every XML, YAML and JSON changelog the parse reaches, included ones too, in changes, preconditions, rollback blocks and everywhere else, after its `${...}` properties are filled in: the bridge parses under changelog parameters of its own, whose `expandExpressions` Liquibase calls for each node value before it loads the node. The test is Liquibase's own pattern, `(.*)!\{(.*)\}` over the whole value, so a value of several lines never matches. A single-line value of that form that Liquibase would not convert is refused as well: the text of a `sql`, `createView` or `createProcedure` change, or a column `value` or `defaultValue` such as `{"greeting":"Hi !{name}"}`. The remedy is a raw `sql` change whose text spans two or more lines, or a formatted SQL changelog, which is exempt: its statements are never converted.
  - A refusal (the `text!{class}` value, the `includeAll` `filter`) ends the run wherever the value sits, never as a skipped changeset. The bridge prints `Error processing changelog: {reason}` on stderr and exits with status 3, which the bridge's own code uses for nothing else (an argument error exits 2, every other failure 1) and no older JAR ever returns. A JVM or a `java` wrapper can exit 3 for reasons of its own (`-XX:+ExitOnOutOfMemoryError`), so the loader reads a refusal only from status 3 together with a stderr line that starts with `Error processing changelog: `; status 3 without that line is an ordinary bridge failure, with the usual fallback under `auto`. The loader turns a refusal into `LoadError::ChangelogRefused`, whose message holds the bridge's stderr from that line on, and the linter exits 2 with it and `A changelog the bridge refuses is not handed to liquibase update-sql.` This holds for `strategy = "bridge"` and for `"auto"`: `auto` does not try `update-sql` on a refused changelog, as the Liquibase CLI would do what the bridge refused to. `auto` falls back to `update-sql` only for a bridge that could not run or could not read the changelog (no Java, no JAR, an older JAR, any failure that is no refusal).
  - Preconditions are parsed and never checked: a `sqlCheck` is not evaluated and the class of a `customPrecondition` is not loaded. Every changeset is emitted whatever its preconditions.
  - `liquibase.secureParsing` is `true` in the `Scope`, which outranks the `LIQUIBASE_SECURE_PARSING` environment variable and the system property. The bridge reads no `liquibase.properties` file.
  - What a skipped change does to the database is absent from the catalog.
  - Not controlled by the bridge:
    - A bridge JAR older than v3.0.0 has none of the above, and the loader does not check the JAR's version.
    - `strategy = "update-sql"`, and `"auto"` when it falls back because the bridge cannot run or failed without a refusal, hand the changelog to the Liquibase CLI, which applies Liquibase's own rules: it prints the command of an `executeCommand` as a SQL comment and does not run it, and it loads and constructs the classes a changelog names. A project that lints changelogs it does not trust should set `strategy = "bridge"`.
    - An `include`, `includeAll` or `<property file=...>` path with `..` names a file outside the resource roots and Liquibase reads it, in the default layout (`<include file="../outside/other.xml"/>`, `<property file="../outside/secret.properties"/>`) as well as with `relativeToChangelogFile` or `search_paths`. The file is parsed as a changelog or a properties file, and what it holds can appear in the SQL of findings.
    - Liquibase substitutes environment variables and Java system properties into `${...}` in a changelog (`tableName="t_${SOME_VAR}"`), with both loaders. Their values can appear in generated SQL and in finding messages.
  - Checked in the bridge's `NothingIsRunTest`, `ClassConstructingValueTest` and `BridgeSettingsTest`, and through the binary in `tests/bridge.rs`.

- **Limitation — `update-sql` rejects duplicate changeset includes**: If a master changelog `<include>`s the same file more than once (duplicate `<include>` directives), `liquibase update-sql` fails validation with "changesets had duplicate identifiers". The bridge jar handles this correctly. In production Liquibase, duplicates are silently skipped via the DATABASECHANGELOG tracking table, so these changelogs are valid and will apply without error. This is a known fidelity gap: `update-sql` runs without a database and applies stricter validation than the real Liquibase runtime. When the bridge jar is available, prefer it for this reason.

### 2.3 Migration ordering

Configured explicitly per project (not inferred):

```toml
[migrations]
strategy = "liquibase"  # or "filename_lexicographic"
```

- `liquibase`: order derived from changelog include order
- `filename_lexicographic`: sorted by filename (go-migrate convention), whatever the directory. Filenames are compared byte by byte, except that a run of ASCII digits compares as the number it writes: `V2__x.sql` comes before `V10__y.sql`, and `2_x.up.sql` before `10_y.up.sql`. Digit runs of equal width (zero-padded versions, timestamps) order as in a plain text comparison. Names that differ only in leading zeros (`V01__x.sql`, `V1__x.sql`) are ordered by the text comparison. Down migrations are not in the order at all: the loader leaves them out (§2.1).
  - **Limitation, versions with several parts**: only digit runs are compared as numbers. A Flyway version with several parts, written with a dot (`V1.1`) or an underscore (`V1_1`), is not read as one version. `V1.1__x.sql` sorts before `V1__y.sql`, as `.` sorts before `_`, and `V1_1__x.sql` sorts before `V1__y.sql`, as `1` sorts before `_`. Flyway runs `V1` first. A rule that needs what `V1__y.sql` creates can then miss a finding in the later file.

---

## 3. Architecture

### 3.1 Pipeline

```
Input Files
    │
    ▼
┌──────────┐
│  Parser  │  pg_query (libpg_query Rust bindings)
└────┬─────┘
     │
     ▼
┌──────────┐
│    IR    │  Intermediate Representation (§3.2)
└────┬─────┘
     │
     ▼
┌───────────┐
│ Normalize │  Resolves names against default_schema (§3.2)
└────┬──────┘
     │
     ▼
┌──────────────┐
│ Replay Engine│  Builds Table Catalog (§3.3)
└────┬─────────┘
     │
     ▼
┌──────────────┐
│ Rule Engine  │  Runs rules against changed files only
└────┬─────────┘
     │
     ▼
┌──────────────┐
│   Grouping   │  Merges repeated findings per rule and file (§7.3)
└────┬─────────┘
     │
     ▼
┌──────────┐
│ Reporter │  SARIF, text, --explain
└──────────┘
```

Suppression comments (§5) and per-unit dedup run on each unit's findings before grouping.

### 3.2 Intermediate Representation (IR)

The SQL AST from `pg_query` is transformed into a higher-level IR before rules execute. This decouples rule logic from parser internals and simplifies future rule authoring.

IR node types (non-exhaustive):

| IR Node | Source AST |
|---|---|
| `CreateTable { name, columns, constraints, persistence, partition_by, partition_of }` | `CreateStmt` |
| `CreateTableAs { name, if_not_exists }` | `CreateTableAsStmt` (`CREATE TABLE ... AS`, `CREATE MATERIALIZED VIEW`) and `SelectStmt` with an `INTO` clause, which has no `IF NOT EXISTS`; the relation's columns are not modelled (#437) |
| `CreateOtherRelation { name }` | `ViewStmt` (`CREATE [OR REPLACE] VIEW`), `CreateSeqStmt`, `CreateForeignTableStmt` and `CompositeTypeStmt` (`CREATE TYPE ... AS (...)`): a relation that is not a table |
| `AlterTable { name, only, actions[] }` | `AlterTableStmt` (objtype = ObjectTable); `only` is `ALTER TABLE ONLY`. An `AlterTableStmt` written for another kind of relation (`ALTER VIEW`, `ALTER MATERIALIZED VIEW`, `ALTER FOREIGN TABLE`, `ALTER SEQUENCE`, `ALTER TYPE ... ADD/ALTER/DROP ATTRIBUTE`) is `Ignored` |
| `CreateIndex { index_name, table_name, columns, key_options, include_columns, unique, concurrent, if_not_exists, where_clause, only, access_method }` | `IndexStmt` |
| `DropIndex { index_name, concurrent, if_exists }` | `DropStmt(OBJECT_INDEX)` |
| `DropTable { name, if_exists, cascade }` | `DropStmt(OBJECT_TABLE)` |
| `DropSchema { schema_name, cascade, if_exists }` | `DropStmt(OBJECT_SCHEMA)` |
| `AlterIndexAttachPartition { parent_index_name, child_index_name }` | `AlterTableStmt` (objtype = ObjectIndex, AT_AttachPartition) |
| `RenameTable { name, new_name }` | `RenameStmt` (ObjectTable) |
| `RenameColumn { table, old_name, new_name }` | `RenameStmt` (ObjectColumn, relation_type = ObjectTable); `RENAME COLUMN` of a view, materialized view or foreign table and `ALTER TYPE ... RENAME ATTRIBUTE` are `Ignored` |
| `RenameIndex { index, new_name }` | `RenameStmt` (ObjectIndex) |
| `RenameConstraint { table, old_name, new_name }` | `RenameStmt` (ObjectTabconstraint) |
| `Cluster { table, index }` | `ClusterStmt` |
| `VacuumFull { table }` | `VacuumStmt` (FULL option) |
| `Reindex { kind, target, concurrent }` | `ReindexStmt` |
| `InsertInto { table_name }` | `InsertStmt` |
| `UpdateTable { table_name, has_where_clause }` | `UpdateStmt` |
| `DeleteFrom { table_name, has_where_clause }` | `DeleteStmt` |
| `TruncateTable { table_name, cascade }` | `TruncateStmt` |
| `TransactionControl(Begin \| Commit \| Rollback)` | `TransactionStmt` (BEGIN/START, COMMIT/END, ROLLBACK/ABORT) |

`CreateIndex.key_options` holds, per key in `columns`, `IndexKeyOptions { descending, nulls_first, operator_class, collation }`, with `nulls_first` filled in from the direction when the statement does not say (`DESC` sorts NULLs first); it is empty when every key has the defaults.

`AlterTableAction` variants: `AddColumn`, `DropColumn`, `AddConstraint { constraint, origin }`, `AlterColumnType`, `SetNotNull`, `DropNotNull`, `SetDefault`, `DropDefault`, `SetExpression`, `DropConstraint`, `ValidateConstraint`, `AttachPartition`, `DetachPartition { child, mode }`, `DisableTrigger`, `Other`. `DetachPartitionMode` is `Plain`, `Concurrently` or `Finalize` (`DETACH PARTITION child [CONCURRENTLY | FINALIZE]`).

`AddConstraint` carries a `ConstraintOrigin` naming the subcommand the constraint was written in: `AddColumn` for a column constraint written inline in an `ADD COLUMN` (`ADD COLUMN b int UNIQUE`), `AddConstraint` for an `ADD CONSTRAINT` subcommand (`ADD UNIQUE (b)`). A constraint with origin `AddColumn` directly follows the `AddColumn` it was written in, with that column's other inline constraints, in written order. Rules treat both origins alike. Replay uses the origin because Postgres names the constraints of one `ALTER TABLE` in pass order (`USING INDEX` constraints, then other index-backed ones, then CHECK and FOREIGN KEY), and within a pass names the constraints of each `ADD COLUMN` in turn (its CHECKs before its FOREIGN KEYs) before any `ADD CONSTRAINT`'s, which decides which of two colliding generated names gets the numeric suffix (`verify/tests/naming/collision_order.sql`).

**Constraint normalization**: Postgres supports both inline (`CREATE TABLE foo (baz int PRIMARY KEY)`) and table-level (`CREATE TABLE foo (baz int, PRIMARY KEY (baz))`) syntax for PK, FK, UNIQUE and CHECK constraints. These land in different places in the `pg_query` AST (`ColumnDef.constraints` vs `CreateStmt.tableElts`). The parser promotes every inline constraint to a `TableConstraint`: into `CreateTable.constraints`, in written order among the table-level ones, or, for `ALTER TABLE ... ADD COLUMN`, into `AddConstraint` actions with origin `AddColumn` right after the column's `AddColumn`. An inline PK is therefore in both places: `ColumnDef.is_inline_pk` flags it, and it is also a `TableConstraint::PrimaryKey`. Replay and the rules read only the `TableConstraint`, so both syntaxes produce identical `TableState`, and rules never deal with the syntactic variant.

**Not-null table constraints**: The parser uses the PostgreSQL 18 grammar (libpg_query 18, through the `pg_query` crate). PostgreSQL 18 also accepts a not-null constraint as a table constraint, `[CONSTRAINT name] NOT NULL col [NOT VALID] [NO INHERIT]`, in `CREATE TABLE` and in `ALTER TABLE ... ADD`. The IR has no not-null constraint, so the parser maps it onto the column forms:
- In `CREATE TABLE` it sets `nullable = false` on the column of that name in the statement's column list, also with `NOT VALID`: a new table has no rows that could hold a NULL. A column the statement does not list (one from `PARTITION OF`, `INHERITS` or `LIKE`) is not changed.
- In `ALTER TABLE ... ADD` it is `SetNotNull`, which PGM013 and replay handle like `ALTER COLUMN ... SET NOT NULL`: PGM013 reports it unless a valid CHECK proves the column holds no NULLs.
- In `ALTER TABLE ... ADD` with `NOT VALID` it is `Other`: existing rows may still hold NULLs, so the column stays nullable, and PGM013 does not fire.

The constraint's name is not kept, as for a column's `CONSTRAINT name NOT NULL` (#287), so a later `VALIDATE CONSTRAINT` or `DROP CONSTRAINT` of it changes nothing in the catalog (#280).

**Other PostgreSQL 18 syntax**: a virtual generated column (`GENERATED ALWAYS AS (expr)`, with or without `VIRTUAL`) is recorded as `generated = VirtualExpression` on its `ColumnDef`, a stored one as `StoredExpression`, and nothing more. A PRIMARY KEY or UNIQUE with `WITHOUT OVERLAPS` keeps all its columns, and its index is recorded as btree, though PostgreSQL builds a GiST index. A FOREIGN KEY with `PERIOD` keeps all its columns. `NOT ENFORCED` on a CHECK or FOREIGN KEY reads as `NOT VALID`, written as a table constraint or on a column (where it qualifies the last constraint before it, skipping attributes such as `DEFERRABLE`), so PGM014 and PGM015 do not fire on it. `ALTER CONSTRAINT ... [NOT] ENFORCED` and `ALTER CONSTRAINT ... [NO] INHERIT` are `Other`.

**`smallserial`/`serial`/`bigserial` expansion**: pg_query does not expand the serial types. The linter's parser (`convert_column_def` in `src/parser/pg_query.rs`) maps `smallserial`, `serial` and `bigserial` to `int2`, `int4` and `int8`, sets `is_serial`, and synthesizes a `nextval()` default for the column. It emits no `CREATE SEQUENCE`. `nextval` is in the known volatile function list, so PGM006 reports a serial column added to an existing table at CRITICAL, with a message that names the sequence default: the statement rewrites the table.

`ColumnDef` carries: `name`, `type_name`, `nullable`, `default_expr`, `is_inline_pk`, `is_serial`, `generated`. `generated` is `Identity` for `GENERATED { ALWAYS | BY DEFAULT } AS IDENTITY`, `StoredExpression` for `GENERATED ALWAYS AS (expr) STORED`, `VirtualExpression` for `GENERATED ALWAYS AS (expr) VIRTUAL` or with neither keyword (which the PostgreSQL 18 grammar reads as `VIRTUAL`), and unset otherwise.

`TableConstraint` variants: `PrimaryKey { name, columns, include_columns, using_index }`, `ForeignKey { name, columns, ref_table, ref_columns, not_valid }`, `Unique { name, columns, include_columns, using_index }`, `Check { name, expression, referenced_columns, not_valid }`, `Exclude { name, elements, include_columns }`.

`TransactionControl` marks where a transaction block starts or ends: `Begin` for `BEGIN` and `START TRANSACTION`, `Commit` for `COMMIT` and `END`, `Rollback` for `ROLLBACK` and `ABORT`. `COMMIT AND CHAIN` and `ROLLBACK AND CHAIN` (also `END AND CHAIN`, `ABORT AND CHAIN`) produce two nodes with the statement's span, the end followed by `Begin`, because they start the next transaction at once. Savepoints (`SAVEPOINT`, `RELEASE`, `ROLLBACK TO`) and two-phase commit (`PREPARE TRANSACTION`, `COMMIT PREPARED`, `ROLLBACK PREPARED`) stay `Ignored`. Replay treats the node as a no-op, so a `ROLLBACK` does not undo the statements before it.

`Unparseable` nodes (`{ raw_sql, parse_error }`) are preserved in the stream. Replay skips them. `parse_error` is set for SQL that failed to parse, which PGM902 reports: it holds the parser's or scanner's message and whether one statement failed (`Statement`) or a whole source that could not be split (`UnsplitSource`). It is unset for a statement that parsed and is opaque (a `DO` block).

**Statement-level parsing**: a source that parses as a whole is converted statement by statement from that one parse. When the parse fails, the source is split at every semicolon the scanner reports outside strings, comments and dollar quotes, and each piece is parsed on its own: a piece that parses becomes its IR nodes, and a piece that does not becomes one `Unparseable` node with the parser's message. Each has the span it would have in a source that parsed: from the statement's first token to its semicolon, or to the end of the source for a last statement without one. A piece that fails with `syntax error at end of input` may be a statement with semicolons of its own (`CREATE RULE ... DO (a; b)`, a `BEGIN ATOMIC` function body), so it is parsed again together with the pieces that follow, one more at a time for as long as the parser reports that error, and the first run that parses is one statement. At most 256 pieces are put together this way; when no run that long parses, the first piece alone is the failed statement and the pieces after it are parsed on their own. The parser's message is kept on one line and cut after 160 characters.

Known limitations of statement-level parsing:
- A source the scanner rejects cannot be split: an unterminated string, `/* comment` or dollar quote, or a NUL byte. It becomes one `Unparseable` node (`UnsplitSource`) with the scanner's message, not the parser's message for an earlier statement, and none of its statements is linted or replayed. Its span runs from the first line that is neither blank nor a comment (`--` lines and closed `/* */` comments are skipped, nested ones are not followed) to the last line, so a next-statement suppression comment at the top of the file points at it.
- A `psql` meta-command (`\set`, `\i`, `\connect`) has no semicolon, so it fails together with the statement that follows it, which is then neither linted nor replayed. The data lines of `COPY ... FROM stdin` are read as SQL: they fail to parse, or the scanner rejects the file on a quote in them. A migration runner sends such a file to the server, which rejects it too.
- A statement that fails inside a `BEGIN ATOMIC` function body is cut at the body's semicolons, and the body's closing `END` is then read as `COMMIT`.
- A rule action list or `BEGIN ATOMIC` body of more than 256 pieces between semicolons, in a file where another statement fails to parse, is not kept whole: its first piece fails and the rest are parsed on their own. The bound keeps a construct that is never closed from being parsed again with every later statement of its file.
- The parser reports no position, only the token it stopped at, so a finding is on the statement, not on the token.
- The grammar is that of the PostgreSQL version `pg_query` is built from (18). Newer syntax fails to parse.
- A placeholder that is replaced before the SQL runs (a Liquibase `${property}` that has no value when the changelog is read, an environment or template placeholder in a plain SQL file) stays in the text the linter reads, and its statement fails to parse. PGM902 says so in its message (§4.4).

Relation names in the IR start as `QualifiedName { schema: Option<String>, name }`, as the parser read them. Normalization resolves each against `default_schema` into a `ResolvedName`, which holds the catalog key (`RelationName { schema, name }`) and remembers whether the SQL wrote the schema, so messages show the name as the user wrote it. Replay and rules only see resolved names.

**Temporary tables**: an unqualified `CREATE TEMPORARY TABLE` resolves into the schema `pg_temp` (`names::TEMPORARY_SCHEMA`), not `default_schema`, and displays without it. A temporary table lives in its session's temporary schema, which PostgreSQL searches before every other schema, so it shares no names with permanent relations and an unqualified name means the temporary table while one of that name exists (PostgreSQL documentation, `CREATE TABLE`, the `TEMPORARY` parameter, and the `search_path` setting; not measured in `verify/`). Normalization follows that through each unit, in statement order: from the `CREATE TEMPORARY TABLE` until a `DROP TABLE` or `ALTER TABLE ... RENAME TO` of it, an unqualified table name equal to the temporary table's resolves into `pg_temp`, and so does the unqualified name of an index that a `CREATE INDEX` or `ALTER INDEX ... RENAME TO` of the unit gave one of its indexes. The name of a `CREATE TABLE` that is not temporary always resolves as written. A name written `pg_temp.x` resolves into `pg_temp` like any qualified name. Each unit starts without temporary tables (§3.3).

### 3.3 Table Catalog

Built by replaying all migration files in configured order. Represents the schema state at each point in the migration history. The tool is a static analyzer: it replays the migrations against this catalog and never applies them to a database, so where the catalog differs from the real schema, after a statement replay does not model or a change made outside the tracked migrations, rules can report problems that do not occur (false positives) and miss ones that do (false negatives).

```
Catalog {
    tables: HashMap<RelationName, TableState>,     // RelationName { schema, name }; schema always set
    index_to_table: HashMap<RelationName, RelationName>, // reverse lookup: index → table key; an index is in its table's schema
}

TableState {
    name: RelationName,
    columns: Vec<ColumnState>,       // name, type, nullable, default, identity, virtual generated
    indexes: Vec<IndexState>,        // name, entries (ordered), unique, where_clause, only
    constraints: Vec<ConstraintState>,  // PK, FK, unique, check
    has_primary_key: bool,
    is_partitioned: bool,            // true if PARTITION BY was used
    partition_by: Option<PartitionByInfo>,  // strategy + columns
    parent_table: Option<RelationName>,  // catalog key of parent (if PARTITION OF)
}

IndexState {
    name: String,
    entries: Vec<IndexColumn>,       // Column(name) or Expression { text, referenced_columns }
    key_options: Vec<IndexKeyOptions>,  // per entry: sort order, operator class, collation; empty = all default
    include_columns: Vec<String>,    // INCLUDE columns of a CREATE INDEX; not recorded for a constraint's index (#360)
    unique: bool,
    where_clause: Option<String>,    // partial index WHERE clause
    only: bool,                      // CREATE INDEX ON ONLY (parent stub, not recursive)
    access_method: String,           // "btree" (default), "gin", "gist", "hash", "brin"
}
```

- `CREATE TABLE` → insert into catalog; if `PARTITION OF`, record parent relationship
- `CREATE TEMPORARY TABLE` → insert under the schema `pg_temp` (§3.2), where its indexes are registered too, so a temporary relation and a permanent one of the same name are separate entries and neither takes the other's name. At the end of the unit every table in `pg_temp` is removed with its indexes: PostgreSQL drops a temporary table at the end of its session, or of its transaction with `ON COMMIT DROP` (PostgreSQL documentation, `CREATE TABLE`; not measured in `verify/`), and replay takes each unit to run in a session of its own. `catalog_after` of a linted unit still has the unit's temporary tables; `catalog_before` of the next unit does not. An unlogged table is a permanent relation and stays
- `CREATE TABLE ... AS`, `SELECT ... INTO`, `CREATE MATERIALIZED VIEW` (`IrNode::CreateTableAs`) → no table: the relation's columns are not modelled (#437). The catalog records only that the history has seen the name (`Catalog::has_seen_relation`), so the relation is not taken for an unseen table (§4.2)
- `CREATE VIEW`, `CREATE SEQUENCE`, `CREATE FOREIGN TABLE`, `CREATE TYPE ... AS (...)` (`IrNode::CreateOtherRelation`) → no table: the name is recorded as seen in the same way, because PostgreSQL lets `ALTER TABLE` address a view, a sequence and a foreign table. Dropping one is not replayed, so its name stays seen. The sequence behind a `serial` or identity column is not recorded
- `ALTER TABLE ... RENAME TO` of a name that is seen and has no table in the catalog → the new name is recorded as seen too
- `DROP TABLE` → remove from catalog entirely; the name of a permanent table stays a seen one (`Catalog::has_seen_relation`, §4.2), also after `DROP SCHEMA ... CASCADE` or a rename away from it; dropping a partitioned parent recursively removes its partitions, with or without CASCADE, as PostgreSQL does
- `DROP SCHEMA ... CASCADE` → remove every table in the schema; without CASCADE → no change, as PostgreSQL rejects dropping a non-empty schema
- `ALTER TABLE` → mutate existing entry; `ATTACH PARTITION` / `DETACH PARTITION` update parent-child tracking. Every form of `DETACH PARTITION` clears the child's `parent_table`: plain, `CONCURRENTLY` and `FINALIZE`, which completes an interrupted `DETACH ... CONCURRENTLY` (`verify/lock-tests/tests/partition_safe_rewrite.rs` measures that it removes the child from `pg_inherits`)
- `ALTER TABLE ... DROP COLUMN` → remove the column, every index whose columns or expressions reference it, and every constraint that involves it. An index, EXCLUDE or partition key expression element records the distinct columns it references, in order of first appearance, wherever they appear in it (under COLLATE, in subscripts, `ARRAY[...]`, IN lists, BETWEEN bounds, IS TRUE, named arguments, ROW, IS JSON or field selections), and `RENAME COLUMN` renames them there. A partial index whose WHERE clause references the dropped column is kept, though PostgreSQL drops it (#319, measured in `verify/tests/other/drop_column_expression_index.sql`)
- `CREATE INDEX` → add to table's index list (preserving `only` flag); a `CREATE INDEX` whose name a relation in the table's schema already has (an index on any table, a table, or an index-backed constraint) → no change, as PostgreSQL rejects it (42P07, with or without `CONCURRENTLY`) or, with `IF NOT EXISTS`, skips it (`verify/tests/other/create_index_onto_taken_name.sql`). Either way replay prints a warning on stderr, `Warning: CREATE INDEX [IF NOT EXISTS] `{index}` skipped: a relation of that name already exists in catalog. The migration chain may be inconsistent.`; no rule reports the statement (#537)
- `DROP INDEX` → remove the index from its table; `DROP INDEX` of the index behind a PRIMARY KEY, UNIQUE or EXCLUDE constraint → no change, as PostgreSQL rejects it (2BP01, `verify/tests/other/drop_constraint_index.sql`)
- `ALTER TABLE ... ADD PRIMARY KEY USING INDEX` or `ADD UNIQUE USING INDEX` naming an index the catalog places on another table in the altered table's schema → no change for the whole statement, as PostgreSQL rejects it (55000, `verify/tests/other/using_index_of_another_table.sql`)
- `ALTER TABLE ... RENAME TO`, `ALTER INDEX ... RENAME TO` or `ALTER TABLE ... RENAME CONSTRAINT` onto a taken name (`Catalog::table_rename_clash`, `index_rename_clash`, `constraint_rename_clash`) → no change, as PostgreSQL rejects it (`verify/tests/naming/rename_taken.sql`)
  - **Note** on the `CREATE INDEX`, `DROP INDEX`, `USING INDEX` and rename cases above: no rule reports a statement because the catalog shows that PostgreSQL rejects it. Each rule reports such a statement as it would one PostgreSQL accepts, reading the catalog replay leaves.
- `ALTER INDEX ATTACH PARTITION` → flip parent index's `only` from `true` to `false`
- Unparseable statements (SQL that failed to parse, `DO` blocks) → no change. The catalog does not record which tables such a statement may have touched, so the statements and migrations after one are linted against a schema without its changes. PGM902 reports a statement that failed to parse in a changed file; in a file that is only replayed it gives a warning on stderr (§8). A baseline schema file ([#513](https://github.com/robert-sjoblom/pg-migration-lint/issues/513)) is the way to give the linter a correct schema past such a file
- Down migrations (§2.1) → never replayed: the loader leaves them out of the history
- Every constraint and index has a name. One created without a name gets the name PostgreSQL generates from the bare table name: `{table}_pkey`, `{table}_{cols}_key`, `{table}_{cols}_fkey`, `{table}_{col}_check` (exactly one referenced column) or `{table}_check`, `{table}_{elements}_excl`, `{table}_{elements}_idx`, cut to 63 bytes as PostgreSQL does (measured in `verify/tests/naming/`). A generated name already taken in its schema gets a numbered label, as in PostgreSQL (`{table}_{cols}_key1`, `_key2`, ...), with the parts cut again to fit 63 bytes. CHECK and FOREIGN KEY names avoid every constraint name in the schema; PRIMARY KEY, UNIQUE and EXCLUDE names also avoid relation names (tables, and the indexes the catalog records); an unnamed `CREATE INDEX` avoids relation names only. Within one statement, names are chosen in the order PostgreSQL creates the objects, and each avoids the names created before it: `CREATE TABLE` names CHECKs, then the PRIMARY KEY, then UNIQUE and EXCLUDE, then FOREIGN KEYs; `ALTER TABLE` runs its drops first, then names `USING INDEX` constraints, then the other index-backed ones, then CHECKs and FOREIGN KEYs. The catalog still adds a statement's constraints in textual order. A PRIMARY KEY or UNIQUE constraint and its backing index share one name: `ADD PRIMARY KEY USING INDEX idx` names the constraint `idx`, and `ADD CONSTRAINT c PRIMARY KEY USING INDEX idx` renames the index to `c`. Renaming a table or column keeps every name. Renaming a PRIMARY KEY, UNIQUE or EXCLUDE constraint (`RENAME CONSTRAINT`) renames its index, and renaming the index (`ALTER INDEX ... RENAME`) renames the constraint; a CHECK or FOREIGN KEY constraint renames alone. A rename onto a name already taken changes nothing, since PostgreSQL fails the statement (`verify/tests/naming/rename_taken.sql`): a table, an index or an index-backed constraint needs the name free among the relations of its schema, and a constraint, or an index backing one, needs it free among the other constraints of its table. `DROP CONSTRAINT` matches the stored name only, and drops the index of the same name when the constraint is index-backed.

**Known limitations of taken names**: whether a name is taken is read from the catalog, so it is only as good as replay. These apply to the cases above that leave a statement out and to the `CREATE INDEX ... skipped` warning:

- Sequences, views and the indexes PostgreSQL creates on the partitions of a partitioned table are relations too, so PostgreSQL rejects a `CREATE INDEX` or rename onto one of their names (`verify/tests/other/create_index_onto_taken_name.sql`). The catalog does not record them (#281), so replay applies the statement and prints no warning.
- A drop or rename that replay misses leaves the old name taken in the catalog. A later `CREATE INDEX` that reuses the name then gets a false `skipped` warning and its index is missing from the catalog, though PostgreSQL accepts it; a later rename onto the name is left out the same way. Known gaps: `ALTER TABLE` renaming an index and `ALTER INDEX` renaming a table (#278), and drops inside a `DO` block or a statement the parser cannot read.
- `ALTER TABLE ... ADD CONSTRAINT` and `CREATE TABLE` with a PRIMARY KEY, UNIQUE or EXCLUDE constraint whose name a relation in the schema already has fail with 42P07 in PostgreSQL, but replay still applies them (#322). They are where the catalog can still register a table's index under a name another table's index has. A second `CREATE TABLE` of a name, temporary or not, without `IF NOT EXISTS` replaces the first in the catalog with a warning on stderr. This is deliberate: PostgreSQL rejects the statement while the table exists, so in a history that ran the table was dropped in a way replay did not see, and the new definition is the schema. A new migration that repeats a table by mistake gets only the warning (#557).
- Temporary tables are modelled per unit, from the `CREATE TEMPORARY TABLE` statement alone (§3.2):
  - A temporary table without `ON COMMIT DROP` lives until its session ends. A tool that applies several migrations over one connection leaves it, and its indexes, in place for the next migration, where a second `CREATE TEMPORARY TABLE` or `CREATE INDEX` of the same name fails with 42P07. Which tools do that is not measured; replay removes every temporary table when its unit ends.
  - Within a unit a temporary table stays to the end of the unit: a `COMMIT` that drops an `ON COMMIT DROP` table and a `ROLLBACK` that undoes its creation are not modelled, so an unqualified name after either still resolves to the temporary table.
  - `CREATE TEMPORARY TABLE ... AS` and `SELECT ... INTO TEMPORARY` are `CreateTableAs` nodes, not `CreateTable` nodes, so the table they create is not known to be temporary: its names resolve into `default_schema`, and a `CREATE INDEX` on it whose name a permanent relation has gets the `skipped` warning though PostgreSQL accepts it.
  - An unqualified index name resolves into `pg_temp` only when a `CREATE INDEX` or `ALTER INDEX ... RENAME TO` of the unit wrote it. The generated name of an unnamed index and the name of a constraint's index need the catalog, which normalization does not have, so `DROP INDEX` or `ALTER INDEX` of such an index of a temporary table resolves into `default_schema` and is replayed as a statement about the permanent index of that name, if there is one.

### 3.4 Changed file detection

The tool does NOT invoke `git` directly. CI passes changed files via:

```
pg-migration-lint --changed-files db/migrations/V042__add_index.sql,db/migrations/V043__add_fk.sql ...
```

Or via a file:

```
pg-migration-lint --changed-files-from changed.txt
```

If `--changed-files` is omitted, all migration files are linted (useful for full-repo scans / first adoption).

A changed file that matches no loaded migration is not linted. Such a file gets one warning on stderr when it plausibly is a migration, and nothing otherwise, as the list may hold every file of a pull request (`github-review` passes them all). The warning never changes the exit code. A control character in the file's name, such as a line break, and the separators U+2028 and U+2029 are printed as their escape sequences (`\n`), so the warning is always one line. `github-review` prints it on stderr too and also makes a workflow annotation of it (§7.5). A file that a pull request deletes is not a changed file to `github-review`, so it gets no warning there; `--changed-files` and `--changed-files-from` carry no such status, and a deleted file named there is handled like any other entry.

- **Plain SQL**: the file lies inside a `migrations.paths` directory, at any depth, and has a name the loader reads: `.sql`, and not a down migration (§2.1). This covers a misspelled file name, a file name in the wrong letter case and a file in a subdirectory, which the loader does not read. A directory component that is misspelled or in the wrong letter case names another directory, so such a file is outside the migrations directory and gets no warning. Message: `Warning: changed file '<file>' is under migrations.paths but is not a loaded migration, so it was not linted. Check the spelling and letter case of its path; only .sql files directly in a migrations.paths directory are loaded. A deleted file needs no linting.`
- **Liquibase**: the file lies in the directory tree of a `migrations.paths` changelog (the directory that holds it, at any depth), has the extension `.xml`, `.yaml`, `.yml`, `.json` or `.sql`, and opens a changeset: its first 1 MiB holds `<changeSet`, `changeSet:`, `"changeSet"`, `--changeset` or `-- changeset`, in any letter case. A changelog that only includes other files, as a master changelog usually does, and an SQL file without a changeset get no warning. A file that does not exist gets none either: its content cannot be read, so a deleted `package.json` or workflow YAML beside a master changelog at the repository root cannot be told from a deleted changelog. A misspelled changelog path in `--changed-files` is therefore not warned about; the `linted N of M migration file(s)` line (§8) still shows that it selected nothing. Only a regular file is opened, a symlink to one included: a directory or a device gets no warning, and neither does a file that cannot be read or one whose first changeset lies beyond 1 MiB. A file with another extension is never opened. Message: `Warning: changed file '<file>' is under the changelog directory but no changeset was loaded from it, so it was not linted. Either no changelog includes it, or its changesets are recorded under another path (logicalFilePath).` With `[liquibase] search_paths` the directory trees are those of the search paths (§2.2), and the message reads `is under liquibase.search_paths` in place of `is under the changelog directory`.

A relative changed file is taken as relative to the working directory. One that is relative to a directory above it, as the paths of a pull request are when the linter runs in a subdirectory, is found inside a migrations directory when it names at least two of the directory's trailing components (`services/a/db/migrations/V1.sql` for `/repo/services/a/db/migrations`). So a bare filename gets no warning unless the working directory is the migrations directory. A file the change deletes and that `--changed-files` or `--changed-files-from` names is still in the list: with plain SQL it gets the warning as well, with Liquibase it gets none, as it does not exist. `github-review` does not have it in its list. A file named more than once (`x.sql` and `./x.sql`) gets one warning.

Base ref for diff is the caller's responsibility (CI script runs `git diff --name-only origin/main...HEAD`).

---

## 4. Rules

### 4.1 Rule identifiers

Format: `PGMnnn`. Stable across versions. Never reused.

- **PGM0xx**: Unsafe DDL rules — locking, rewrites, runtime failures, silent side effects
- **PGM1xx**: Type anti-pattern rules ("Don't Do This")
- **PGM2xx**: Destructive operation rules — data loss
- **PGM3xx**: DML in migrations rules — UPDATE, DELETE on existing tables
- **PGM4xx**: Idempotency guard rules
- **PGM5xx**: Schema design & informational rules
- **PGM9xx**: Meta-behavior rules — what the linter could not read or check (a statement that fails to parse)

**Removed rules**: PGM012, PGM023, PGM025, PGM026, PGM027, PGM202, PGM204, PGM301, PGM303, PGM507 and PGM901 (all removed in 3.0). PGM901 was a rule in the PGM9xx range (meta-behaviors), whose only rule is now PGM902. The ID of a removed rule is still accepted in `rules.disabled`, in `rules.enabled` and in suppression comments, where it does nothing. In a suppression comment (`suppress` and `suppress-file`, SQL and XML form) it is accepted silently: nothing is printed, it suppresses nothing, and the other IDs of the comment still apply, so a migration that has already been applied never needs editing because a rule was removed. In the configuration file each list that names the ID prints one warning to stderr when the configuration is loaded, `Warning: rule 'PGM023' in {list} was removed in 3.0 and is ignored`, where `{list}` is `rules.disabled` or `rules.enabled`; an ID in both lists gives two lines. `--explain` of a removed rule exits 2 with `Error: rule PGM023 was removed in 3.0`. The ID of a removed rule is read in any letter case, like that of an existing rule (§4.5): `pgm023` gives the same warning and the same `--explain` error as `PGM023`, both of which print `PGM023`, and is accepted silently in a suppression comment. An ID that never existed is handled as before: a config error in `[rules]`, an "unknown rule" warning in a suppression comment, `Unknown rule` from `--explain`.

**Severities**: there are four levels, ordered `INFO < MINOR < MAJOR < CRITICAL`. Every finding has one, and `cli.fail_on` and `--fail-on` name one as the exit code threshold (§6). The `blocker` level was removed in 3.0: no rule reported at it and no setting raises a rule's severity, so no finding ever had it.

### 4.2 v1 Rules

Rule sections define behaviour: severity, what triggers the rule, what does not, and the finding message. The rationale, worked examples and recommended fix for each rule live in exactly one place, `src/rules/docs/pgmXXX.md`, which is the rule's module doc, the body that `--explain` prints, and the source of its section in `docs/rules.md`. Each heading title here must equal the rule's `DESCRIPTION` and each Severity bullet must start with its `DEFAULT_SEVERITY`; `cargo test --features docgen` checks both.

#### Existing, new and unseen tables

Many rules report a statement only when its table is an *existing table*: one with rows to lock, scan, rewrite or lose. Every rule asks that question in one place, `LintContext::is_existing_table`, which sorts a table name into one of four cases:

- **New**: a table the same set of changed files creates, with `CREATE TABLE`, `CREATE TABLE ... AS`, `SELECT ... INTO` or `CREATE MATERIALIZED VIEW`. A `CREATE TABLE IF NOT EXISTS`, `CREATE TABLE IF NOT EXISTS ... AS` or `CREATE MATERIALIZED VIEW IF NOT EXISTS` of a table already in `catalog_before` creates nothing and does not make it new; with a name the catalog holds no table for, an unseen one included, it makes a new table, as nothing says the table is there. A name a changed file renames a new table to is new in the changed files after it (see "A table swap" below). A new table is never an existing table.
- **In the history**: a table in `catalog_before` that is not new. It is an existing table, and the catalog holds its columns, indexes, constraints and partitioning.
- **Unseen**: a table the linter has not seen created. It is not new, its name is not a temporary one (schema `pg_temp`, §3.3) nor an unqualified name the unit creates a temporary table under (below), and the replayed history has never had a relation of its name: no migration creates one, and none drops or renames one away. Such a table was there before the migration history starts: the history begins from a baseline taken elsewhere, or the table was made by hand or by another tool. It is an existing table (3.0; until then most rules skipped it), and the catalog holds nothing about it.
- **Seen, with no table in the catalog**: a name the history has used that `catalog_before` holds no table for. A table an earlier migration dropped, the old name of a renamed table, a relation an earlier migration made with `CREATE TABLE ... AS`, `SELECT ... INTO` or `CREATE MATERIALIZED VIEW`, whose columns the catalog does not model (#437), a view, sequence, foreign table or composite type an earlier migration created (§3.3), an index the catalog holds, and the name any of these was renamed to with `ALTER TABLE ... RENAME TO`. It is not an existing table, as before 3.0: PostgreSQL rejects a statement on a dropped or renamed-away table, nothing is known about a relation made from a query, and the others are not tables. The new name of a table the unit itself renames is the same case (it is in `catalog_after` only), unless the renamed table is unseen: replay does not follow the rename of a table it does not hold, so the new name is unseen too.

A dropped temporary table (§3.3) leaves no trace: its name is free for an unseen table of a later unit. A name written with the schema `pg_temp` is never unseen and never existing unless the catalog holds the table: a temporary table lives in one session, so none was there before the history starts. That covers `pg_temp.staging` after a `CREATE TEMPORARY TABLE staging AS ...`, which is not known to be temporary (§3.3), and the temporary table of an earlier migration.

An unqualified name resolves into `pg_temp` only from the `CREATE TEMPORARY TABLE` of that name until the table is dropped or renamed (§3.2). Before and after that it resolves into `default_schema`, where the history usually has no table of the name:

```sql
DROP TABLE IF EXISTS tmp_ids;            -- not reported: tmp_ids is not unseen
CREATE TEMPORARY TABLE tmp_ids (id bigint);
```

Such a name is not unseen anywhere in a unit that creates a temporary table under it with an unqualified `CREATE TEMPORARY TABLE`, in an earlier or a later statement: the statement is written for the temporary table (`LintContext::named_like_temporary_tables_of_unit`, which the pipeline fills from the unit's statements). This holds for every statement that names the table and so for every rule, `DROP TABLE`, `TRUNCATE` and `DELETE FROM` among them. When `catalog_before` holds a table of that name in `default_schema`, the statement is on that table and is reported as before, without the note. The name written with its schema (`DROP TABLE public.tmp_ids`) is a permanent table's and is unseen as any other, unless the same unit also writes it unqualified outside the temporary table's lifetime: the answer is one per name and unit.

**Statements for other kinds of relation.** Only a statement written for a table is read as one on a table. `ALTER VIEW`, `ALTER MATERIALIZED VIEW`, `ALTER FOREIGN TABLE`, `ALTER SEQUENCE` and `ALTER TYPE` are ignored in every form (§3.2), so no rule reports them, on an unseen name or any other. `ALTER TABLE` is reported on an unseen name whatever kind of relation it has in the database, as the statement does not say: the history has to create the view, sequence or foreign table for the linter to know that it is not a table.

**A table swap.** A rule gives a table name one answer for the whole unit, with these two exceptions for the file that replaces a table by renaming:

```sql
CREATE TABLE orders_new (id bigint PRIMARY KEY);
ALTER TABLE orders RENAME TO orders_old;   -- PGM504, with the note when orders is unseen
ALTER TABLE orders_new RENAME TO orders;
DROP TABLE orders_old;                     -- PGM201 with the note when orders is unseen
```

- PGM504 judges whether the renamed table is unseen by the catalog just before its statement, so the rename of the unseen `orders` is reported though a later statement gives its name to the new table.
- A name the unit renames a table to is not unseen for the unit's other statements, so statements on the replacement after the swap are not reported as on an unseen table. The rename of a relation made from a query (`CREATE TABLE orders_new AS ...`) counts, as replay records the new name as seen. In the changed files after this one the name is a new table's.

**The unseen-table note.** The message of a finding that a rule reports on an unseen table because the table is an existing one ends with one more sentence, after a space, the same for every rule (`LintContext::with_unseen_table_note`):

`The linter has not seen '{table}' created in the migration history: it assumes the table exists and knows nothing else about it.`

`{table}` is the name as the finding's message writes it. The note is part of each finding's message, not shown once per table or file: suppression, per-table dedup and grouping (§7.3) all run after the rules, a grouped finding keeps each member's own message, and a SARIF result or review comment is read on its own line. A finding also records that it has the note (`Finding::has_unseen_table_note`), and grouping never puts a finding that has it in a group with one that does not (§7.3). PGM005 adds it for the child and for the parent, so its message can end with two notes. Rules that report a statement whatever its table (below) add no note.

**What each rule does on an unseen table.** The catalog has no column types, nullability, indexes, constraints or partitioning to read, and no rule makes any up:

| On an unseen table | Rules |
|---|---|
| Reported from the statement alone, with the note | PGM001, PGM004, PGM006, PGM008, PGM009, PGM014, PGM015, PGM016 and PGM017 without `USING INDEX`, PGM018, PGM019, PGM020 (at MINOR), PGM021, PGM024 for `CREATE TABLE ... PARTITION OF` an unseen parent, PGM201, PGM203, PGM302, PGM504, PGM505 |
| Reported with the note, because the rule reports a statement unless the catalog shows what makes it safe, and for an unseen table it shows nothing | PGM005 (no validated CHECK is known on an unseen child), PGM007 (the old type is `unknown`, so no cast counts as safe, and the message says the linter cannot tell whether the change rewrites the table), PGM013 (no CHECK is known that proves the column not null), PGM501 (no covering index is known; the message says so) |
| Not reported: the rule reports what the catalog shows the statement breaks, duplicates or locks | PGM002 (which table an index belongs to), PGM010 and PGM011 (the constraints a dropped column is part of), PGM016 and PGM017 with `USING INDEX` (the index, and for PGM016 its columns), PGM024 for `DROP TABLE` (whether the table is a partition), PGM107 for a key column the statement does not add itself (the column's type and whether a sequence fills it), PGM508 (the table's other indexes) |
| Unaffected: reports a statement whatever its table, or only tables the statement itself creates. No note | PGM003, PGM022, PGM101 to PGM106, PGM107 for `CREATE TABLE` and for a key column the statement adds itself, PGM108, PGM109, PGM205, PGM401, PGM402, PGM403, PGM502, PGM503, PGM506, PGM509, PGM902 |

The partitioned-table variants of PGM001, PGM016 and PGM017 need `is_partitioned`, so an unseen table gets the plain-table message.

**Known limitations**:

- A table made where the linter cannot see it, by a `DO` block or a function the migration calls, is unseen: a later statement on it is reported as on an existing table, also when the same changed file made it. The note says why, and a suppression comment (§5) acknowledges it. There is no guard for this: the text of a `DO` block or a function call does not say which tables it creates.
- A `CREATE TABLE ... AS` or `SELECT ... INTO` with `TEMPORARY` is not known to be temporary (§3.3, #366), so its name stays seen in `default_schema` after its unit.
- `DROP TABLE` of an unseen table leaves no trace in the catalog, so a later statement on that name is still reported as on an unseen table, though PostgreSQL rejects it.
- Replay keeps no state for an unseen table. What earlier migrations or the same file add to it is not recorded: not an index, not a CHECK constraint, not a column or its type. So PGM013 reports `SET NOT NULL` on an unseen table even when an earlier migration added and validated the CHECK that makes it safe, PGM007 reports a type change of a column even when an earlier migration added the column with a type that makes the cast safe, PGM005 reports an unseen child whose CHECK an earlier migration validated, and PGM501 reports a foreign key on an unseen table even when an earlier migration created the index that covers it.
- `DROP INDEX` of an index on an unseen table is not reported by PGM002, also when an earlier migration created the index: the catalog does not record an index of a table it holds no state for, so nothing says which table the index belongs to.
- In the file that swaps a table (above), only PGM504 judges the old table by the state before its statement. Any other statement on an unseen table before a later statement gives its name to a new table is not reported, as before 3.0: in `DROP TABLE orders; ALTER TABLE orders_new RENAME TO orders;` the drop of the unseen `orders` gets no PGM201. When the swapped table is in the history, statements on the replacement later in the same file are still reported as on the old table, as before 3.0.
- A view, sequence or foreign table from before the history is unseen like a table, so `ALTER TABLE` on one is reported with the note. The sequence a `serial` or identity column creates is not recorded as seen either.
- An unqualified name that means a temporary table of an earlier migration resolves into `default_schema` (§3.3), where it is unseen: a statement on it is reported with the note unless it writes `pg_temp.`.
- A unit that creates a temporary table under an unqualified name and, before the `CREATE TEMPORARY TABLE` or after the temporary table is gone, works on a permanent table of that name from before the history gets no finding for those statements when it writes the name unqualified. A temporary table made with `CREATE TEMPORARY TABLE ... AS` needs no such rule: its name is a new table's in `default_schema` (§3.3).
- A group (§7.3) holds only findings with the note or only findings without it, and a reporter that shows one location per finding shows the message of the group's first line. For a group with the note, that message and its note name the table of the first line; the group's other lines are on other unseen tables, which only SARIF names, in each location's own message.
- There is no configuration switch for this behaviour. A baseline schema file (#513) is the way to give the linter the tables it has not seen.

#### PGM001 — Missing `CONCURRENTLY` on `CREATE INDEX`

- **Severity**: CRITICAL
- **Triggers**: `CREATE INDEX` on an existing table (§4.2).
- **Logic**: If the target table appears in a `CREATE TABLE` within the changed files, the index is on a new table → no finding. On a table in the history or an unseen table (§4.2), `CONCURRENTLY` is required. An unseen table gets the non-partitioned message, with the unseen-table note.
- **Message**: `CREATE INDEX on existing table '{table}' should use CONCURRENTLY to avoid holding an exclusive lock.`

#### PGM002 — Missing `CONCURRENTLY` on `DROP INDEX`

- **Severity**: MAJOR
- **Triggers**: `DROP INDEX` without `CONCURRENTLY`, where the catalog places the index on a table that is not created in the same set of changed files.
- **Does not fire when**: the catalog does not have the index. That includes every index of an unseen table (§4.2): the statement names no table, so nothing says whether the index is on an existing table or on one the changed files create.
- **Message (non-partitioned)**: `DROP INDEX '{index}' on existing table '{table}' should use CONCURRENTLY to avoid holding an exclusive lock.`
- **Message (partitioned parent)**: `DROP INDEX '{index}' on partitioned table '{table}' will lock all partitions. CONCURRENTLY is not supported for partitioned parent indexes.`
- **Partition behavior**:
  - **ON ONLY index on partitioned parent**: Suppressed — dropping an invalid parent-only stub is safe, no child locks taken.
  - **Recursive/attached index on partitioned parent**: Emits the partition-specific message. PostgreSQL does NOT support `DROP INDEX CONCURRENTLY` on partitioned parent indexes; the standard advice does not apply.
  - **Non-partitioned table**: Standard CONCURRENTLY advice.
  - `ALTER INDEX ... ATTACH PARTITION` flips an ON ONLY index to recursive, so the suppression vs. warning is correctly distinguished even across migrations.

#### PGM003 — `CONCURRENTLY` inside transaction

- **Severity**: CRITICAL
- **Triggers**: `CREATE INDEX CONCURRENTLY`, `DROP INDEX CONCURRENTLY`, `ALTER TABLE ... DETACH PARTITION ... CONCURRENTLY`, or `REINDEX ... CONCURRENTLY` whose transaction window (`LintContext::transaction_windows`) is a transaction block, where PostgreSQL rejects it with SQLSTATE 25001:
  - A tool transaction (`ToolTransaction`): the unit runs in a transaction, as a Liquibase changeset without `runInTransaction="false"` or a plain SQL file under `[migrations] transaction_mode = "one_transaction_per_file"`. A `COMMIT` or `ROLLBACK` in the file ends the tool's transaction, and the statements after it run in a new one to the next `COMMIT` or `ROLLBACK` or the end of the unit, so a `CONCURRENTLY` statement after the file's `COMMIT` still fires. golang-migrate's default mode, which sends the file as one query, runs them that way (`verify/lock-tests/tests/pgm003_concurrently_after_commit.rs`); JDBC runners with autocommit off (Flyway, Liquibase) send a fresh `BEGIN` before the next statement, which is not measured here. A `BEGIN` in the file does nothing there, as the tool's transaction is always open.
  - An implicit transaction block (`ImplicitTransaction`): a plain SQL file of two or more statements under `transaction_mode = "one_query_per_file"` (the default). The runner sends the file as one query, and PostgreSQL runs every statement of a query of several statements in a transaction block, the first one included, whatever `BEGIN` the file holds. A `COMMIT` or `ROLLBACK` in the file ends the block, and the statements after it run in a new one, also when only one follows (`verify/lock-tests/tests/migration_file_transaction_modes.rs`). A file of one statement runs outside a transaction block.
  - A transaction block the file opens (`BeginBlock`), from `BEGIN` or `START TRANSACTION` (or `COMMIT AND CHAIN`) to the `COMMIT` or `ROLLBACK` that ends it or the end of the unit, when the runner sends each statement on its own (Liquibase `runInTransaction="false"`, or `transaction_mode = "one_statement_at_a_time"`).
- **Does not fire when**:
  - The statement is outside a transaction block: the unit does not run in a tool transaction, it is not a file of several statements sent as one query, and the statement is not in a transaction block the file opens (`BEGIN`, `START TRANSACTION` or `COMMIT AND CHAIN`, to the `COMMIT` or `ROLLBACK` that ends it or the end of the unit). So under `transaction_mode = "one_query_per_file"`, the default, a `CONCURRENTLY` statement alone in its file is not reported.
  - The statement is `ALTER TABLE ... DETACH PARTITION ... FINALIZE`. It is not a `CONCURRENTLY` statement: PostgreSQL rejects only `DETACH PARTITION ... CONCURRENTLY` inside a transaction block (PostgreSQL source; not measured in `verify/`).
- **Message (tool transaction from the start of the unit)**: `CONCURRENTLY cannot run inside a transaction. Run this migration outside one. Liquibase: runInTransaction="false" on the changeset. Plain SQL: transaction_mode = "one_transaction_per_file" in the config says the migration tool runs every file in a transaction. If the tool runs this file outside one, acknowledge it with -- pgm-lint:suppress-file PGM003. If it opens no transaction around any file, change the setting: "one_query_per_file" for golang-migrate, "one_statement_at_a_time" for golang-migrate with x-multi-statement=true.` A plain SQL file gets it only under a written `transaction_mode = "one_transaction_per_file"`, which is what the message assumes.
- **Message (tool transaction after a `COMMIT` or `ROLLBACK` in the file)**: `CONCURRENTLY cannot run inside a transaction. The {COMMIT|ROLLBACK} on line {line} ends the migration tool's transaction, but the tool runs the statements after it in a new one. Move this statement to a migration of its own that runs outside a transaction (runInTransaction="false" in Liquibase; for plain SQL see --explain PGM003).`
- **Message (implicit transaction block)**: `CONCURRENTLY cannot run inside a transaction block. This file is linted as sent to PostgreSQL in one query, as golang-migrate sends it by default (transaction_mode = "one_query_per_file", the default), and PostgreSQL runs every statement of a query of several statements in a transaction block. Move this statement to a file of its own that holds nothing else. If the migration tool sends one statement at a time (golang-migrate with x-multi-statement=true), say so under [migrations] in the config: transaction_mode = "one_statement_at_a_time". If it runs each file in a transaction: transaction_mode = "one_transaction_per_file".` A configuration without the key gets this message, so it names the line to add for each kind of runner the default is wrong for.
- **Message (transaction block the file opens)**: `CONCURRENTLY cannot run inside a transaction block, and this statement runs in the one the file opens on line {line}. Move it out of the BEGIN ... COMMIT block.`
- **Known limitation**: the rule knows the runner only through `transaction_mode`, and the default, `"one_query_per_file"`, is golang-migrate as it ships. For a runner that sends each statement on its own (golang-migrate with `x-multi-statement=true`), the default reports a `CONCURRENTLY` statement in a file of several statements, which that runner runs outside a transaction block; the message names the line to add, `transaction_mode = "one_statement_at_a_time"`. For a runner that wraps each file in a transaction, the default misses a `CONCURRENTLY` statement alone in its file; such a repository sets `transaction_mode = "one_transaction_per_file"`. Under `"one_transaction_per_file"`, a runner that sends each statement on its own and starts no transaction after the file's `COMMIT`, as `psql --single-transaction` does, runs a `CONCURRENTLY` statement after that `COMMIT` outside a transaction, and the rule still reports it.

#### PGM004 — `DETACH PARTITION` on existing table without `CONCURRENTLY`

- **Severity**: CRITICAL
- **Triggers**: `ALTER TABLE ... DETACH PARTITION child` without `CONCURRENTLY`, where the parent is an existing table (§4.2).
- **Safe alternative**: Use `DETACH PARTITION ... CONCURRENTLY` (PostgreSQL 14+), which uses SHARE UPDATE EXCLUSIVE instead, allowing concurrent reads and writes.
- **Does not fire when**:
  - `CONCURRENTLY` is present
  - The statement is `DETACH PARTITION ... FINALIZE`, which completes an interrupted `DETACH ... CONCURRENTLY`: it takes SHARE UPDATE EXCLUSIVE on the parent, as the `CONCURRENTLY` form does, and ACCESS EXCLUSIVE on the child, and it waits for older snapshots before it returns (PostgreSQL source, `AlterTableGetLockLevel`; measured by hand on PostgreSQL 14.24, 16.15 and 18.6 in review, not in `verify/`)
  - The parent table is created in the same set of changed files
  - The history has seen the parent's name and holds no table for it (§4.2)
- **Message**: `DETACH PARTITION on existing partitioned table '{table}' without CONCURRENTLY acquires ACCESS EXCLUSIVE on the entire table, blocking all reads and writes. Use DETACH PARTITION ... CONCURRENTLY (PostgreSQL 14+).`

#### PGM005 — `ATTACH PARTITION` of existing table without pre-validated `CHECK`

- **Severity**: MAJOR
- **Triggers**: `ALTER TABLE parent ATTACH PARTITION child FOR VALUES ...` where the parent and the child are both existing tables (§4.2), and the child has no validated CHECK constraint in `catalog_before` that references every partition key column, or, when the parent is unseen or has no partition key in `catalog_before`, no validated CHECK constraint at all. An unseen child has no known constraints, so it is always reported.
- **Safe alternative** (three migrations):
  ```sql
  -- Migration 1: add CHECK mirroring partition bound (NOT VALID: no scan, ACCESS EXCLUSIVE on the child until commit)
  ALTER TABLE orders_2024 ADD CONSTRAINT orders_2024_bound_check
    CHECK (created_at >= '2024-01-01' AND created_at < '2025-01-01') NOT VALID;
  -- Migration 2: validate (SHARE UPDATE EXCLUSIVE, allows reads and writes)
  ALTER TABLE orders_2024 VALIDATE CONSTRAINT orders_2024_bound_check;
  -- Migration 3: attach (scan skipped)
  ALTER TABLE orders_partitioned ATTACH PARTITION orders_2024
    FOR VALUES FROM ('2024-01-01') TO ('2025-01-01');
  ```
  Migration 1 must commit before the validation runs. `ADD CONSTRAINT ... CHECK` takes ACCESS EXCLUSIVE with or without `NOT VALID`, as PostgreSQL's `ALTER TABLE` documentation states (measured without `NOT VALID` in `verify/lock-tests/tests/pgm015_add_check_lock.rs`; the `NOT VALID` form is not measured), and a transaction holds it until it ends, so in the same transaction as `VALIDATE CONSTRAINT` the validation scan runs with reads and writes on the child blocked. A runner that commits each statement on its own is not affected. PGM005 does not report the two statements in one transaction. The SHARE UPDATE EXCLUSIVE lock of `VALIDATE CONSTRAINT` is from the same documentation and is not measured for a CHECK; `verify/lock-tests/tests/pgm014_validate_constraint_lock.rs` measures only that validating a foreign key allows reads and writes. The attach needs a migration of its own because the rule reads the child's CHECK constraints in `catalog_before`, which lacks a CHECK added earlier in the same unit and still holds one validated there as `NOT VALID`.
- **Does not fire when**:
  - The child has a validated CHECK constraint in `catalog_before` whose expression references every partition key column, or any validated CHECK constraint when the parent is unseen or has no partition key there. A `NOT VALID` CHECK does not count.
  - The history has seen the child's or the parent's name and holds no table for it (§4.2)
  - The child is created in the same set of changed files
  - The parent is created in the same set of changed files
- **Known limitation**: The rule checks that the CHECK references the partition key columns, used as a proxy for a partition-bound-matching CHECK. It does not verify expression semantics.
- **Message**: `ATTACH PARTITION of existing table '{child}' to '{parent}' will scan the entire child table under ACCESS EXCLUSIVE lock to verify the partition bound. Add a CHECK constraint mirroring the partition bound, validate it separately, then attach.`

#### PGM006 — Volatile default, identity or stored generated column on existing table

- **Severity**: CRITICAL for `ADD COLUMN` with a known volatile function as default (`random()`, `gen_random_uuid()`, `clock_timestamp()`, `timeofday()`, `nextval()` and the other built-in functions PostgreSQL marks volatile), for `ADD COLUMN` of an identity column or a stored generated column, and for `ALTER COLUMN ... SET EXPRESSION` on a column that is not known to be a virtual generated column (except with `ONLY` on a partitioned table that has no index on the column). INFO for `ADD COLUMN` with any function the built-in volatility table does not know, and for every `SET DEFAULT` finding.
- **Triggers**: `ALTER TABLE ... ADD COLUMN ... DEFAULT fn()` or `ALTER TABLE ... ALTER COLUMN ... SET DEFAULT fn()`, where `fn` is a known volatile or an unknown function. Adding a `smallserial`, `serial` or `bigserial` column is an `ADD COLUMN` with a `nextval()` default, so it is CRITICAL. Also `ALTER TABLE ... ADD COLUMN ... GENERATED { ALWAYS | BY DEFAULT } AS IDENTITY` and `ALTER TABLE ... ADD COLUMN ... GENERATED ALWAYS AS (expr) STORED`, with or without `NOT NULL`: neither has a default, and PostgreSQL writes a value to every existing row all the same (#399). Also `ALTER TABLE ... ALTER COLUMN ... SET EXPRESSION AS (expr)` (PostgreSQL 17+), which computes and stores the new expression of a stored generated column for every existing row (#627). One finding per `SET EXPRESSION` subcommand.
- **Does not fire when**:
  - The default is a literal, another expression that is not a function call, or a function known to be stable or immutable (`now()`, `current_timestamp`, `statement_timestamp()`, `txid_current()`)
  - The table is created in the same set of changed files. Every other table is reported, as before 3.0: a table in the history, an unseen table (§4.2), whose findings get the unseen-table note, and a name the history has seen and holds no table for
  - The column is defined in `CREATE TABLE` (no existing rows to rewrite)
  - The added column is a virtual generated column: `GENERATED ALWAYS AS (expr) VIRTUAL`, or `GENERATED ALWAYS AS (expr)` with neither keyword, which the PostgreSQL 18 grammar the linter parses with reads as `VIRTUAL` (PostgreSQL 17 and earlier reject it). It is computed when read and rewrites nothing
  - The column of a `SET EXPRESSION` is a virtual generated column: it was declared `VIRTUAL`, or with neither keyword, in the catalog as the unit's earlier statements leave it, or the same `ALTER TABLE` adds it as one. The statement does not say whether the column is stored or virtual, so every other column is reported: a stored generated column, a column the catalog does not have, and every column of an unseen table (§4.2). For a column the linter has not seen created the message says that it cannot tell the column's kind. A column the catalog knows as a plain or identity column is reported as a stored one; PostgreSQL rejects the statement on it (55000)
  - The `SET EXPRESSION` is written with `ONLY` on a table the catalog, as the unit's earlier statements leave it, knows as partitioned, and no index of that table involves the column. The statement then changes the expression of the parent alone and rewrites nothing: every existing partition keeps the old expression, for its rows and for rows inserted later, and a partition created afterwards gets the new one. When an index of the partitioned table depends on the column (`IndexState::depends_on_column`), the form is reported with a message of its own: the statement succeeds and leaves that index unreadable on every existing partition. With a btree index, reads and writes on such a partition then fail with XX001 until the partition's index is reindexed: a plain `SELECT` with default settings, a sequential-scan read, `INSERT`, `UPDATE`, `DELETE` and `VACUUM`; `ANALYZE` works, and no data is lost. Dropping the index first, or the constraint it belongs to, leaves the form without an index to break. An index depends on the column when the column is a key column, is referenced in a key expression, is an `INCLUDE` column, or is named in the `WHERE` clause of a partial index; the index of a `PRIMARY KEY` or `UNIQUE` constraint counts by its key columns (its `INCLUDE` columns are not recorded, #360, so such a column is missed). The `WHERE` clause is deparsed text, so the column is matched by name, not resolved: a bare identifier or a double-quoted one that equals the column name exactly counts, wherever it stands. The contents of a single-quoted string literal are skipped, and so is a bare word directly before one, the literal's prefix (`b'0001'`, `x'1F'`, `E'a\\b'`); the deparser writes every string literal in that form, dollar-quoted and `U&'...'` ones included. One imprecision remains: a function, type or other name spelled like the column counts too (`char 'n'` for a column named `char`), which reports a statement that is safe. Replay renames the column in the clause on `RENAME COLUMN`, with the same reading of identifiers. The lookup uses the catalog just before the statement, so an index created or dropped earlier in the unit counts as it then stands. `ONLY` on a table that is not partitioned, on a partition, and on an unseen table is reported as without `ONLY`
  - A generated column's expression is dropped with `ALTER COLUMN ... DROP EXPRESSION`, which rewrites nothing and stays an `Other` action
  - An existing column is made an identity column with `ALTER COLUMN ... ADD GENERATED ... AS IDENTITY`, which rewrites nothing (measured on PostgreSQL 14 to 19 in `verify/tests/rewrites/pgm006_make_column_identity.sql`)
- **Note**: On Postgres 11+, a non-volatile default on `ADD COLUMN` is stored in the catalog and rewrites nothing. A volatile default is computed for every existing row, which rewrites the table under an ACCESS EXCLUSIVE lock, the same damage PGM007 reports at CRITICAL. `SET DEFAULT` rewrites nothing and stays INFO. An added identity column gets a sequence value in every existing row and an added stored generated column the value of its expression, so both rewrite the table too; a virtual generated column does not. Measured on PostgreSQL 14 to 19 in `verify/tests/other/pgm008_add_column_generated.sql` (18 and 19: `pgm008_add_column_generated_virtual.sql`). `SET EXPRESSION` on a stored generated column rewrites the table and rebuilds every index of it, also when the table is empty or the expression unchanged, and on a partitioned table every partition, holding ACCESS EXCLUSIVE on each; with `ONLY` on a partitioned table it rewrites nothing, and locks the parent alone when no index involves the column; when one does, it takes ACCESS EXCLUSIVE on the partition and the partition's index too and leaves that index unreadable on the existing partitions, a known upstream PostgreSQL defect (measured for a key column, a key expression, an `INCLUDE` column, a partial index's `WHERE` clause, and the index of a `UNIQUE` and of a `PRIMARY KEY` constraint); on a virtual generated column it takes the ACCESS EXCLUSIVE lock and rewrites nothing; `DROP EXPRESSION` rewrites nothing. PostgreSQL 14 to 16 do not have `SET EXPRESSION` (syntax error). Measured on PostgreSQL 17 to 19 in `verify/tests/rewrites/pgm006_set_expression_rewrite.sql` (virtual, 18 and 19: `pgm006_set_expression_virtual.sql`).
- **Volatility table**: the built-in functions and their volatility are those of PostgreSQL 19, read from `pg_proc` (`pg_catalog`, plain functions) by `verify/gen-fn-volatility.sh` into `src/rules/fn_volatility.rs`. A name is looked up without its schema and has one volatility, that of its most volatile overload. So a user-defined or schema-qualified function with the name of a PostgreSQL 19 built-in gets that built-in's volatility, also on a server that does not have the built-in: a default that calls a function of your own named `uuid()` is taken for the immutable `uuid(bytea)` of PostgreSQL 19 and gets no finding. Older versions are not merged in (#654). A function that PostgreSQL 19 no longer has is an unknown function: of those in PostgreSQL 14 to 18, the volatile ones are `pg_start_backup`, `pg_stop_backup`, `pg_is_in_backup` (14), `pg_read_file_old`, `pg_rotate_logfile_old` (14 to 16) and `binary_upgrade_logical_slot_has_caught_up` (17, 18). No function in both PostgreSQL 18 and 19 changed volatility. Across 14 to 19 two did, both between 14 and 15: `interval_out` (immutable to stable, no finding either way) and `timezone`, whose overload `timezone(text, time with time zone)` is volatile on 14 and stable from 15 (`verify/tests/volatility/pgm006_timezone_time_with_time_zone.sql`). Taking the most volatile version would report every `DEFAULT timezone('UTC', now())`, which rewrites nothing on any version, so `timezone` is stable. **Known limitation**: on PostgreSQL 14, `ADD COLUMN ... DEFAULT timezone('UTC', current_time)` on a `time with time zone` column rewrites the table and is not reported.
- **Message (known volatile)**: `Adding column '{col}' to '{table}' with the volatile default '{fn}()' rewrites the whole table under an ACCESS EXCLUSIVE lock, which blocks all reads and writes until it finishes: the default is computed for every existing row. Add the column without a default, set the default with ALTER COLUMN ... SET DEFAULT (a catalog-only change that applies to new rows), then backfill the existing rows with batched UPDATEs.`
- **Message (nextval/serial)**: `Adding column '{col}' to '{table}' with a sequence default (smallserial, serial or bigserial, or nextval()) rewrites the whole table under an ACCESS EXCLUSIVE lock, which blocks all reads and writes until it finishes: a sequence value is written to every existing row. Create the sequence, add the column as a plain integer type without a default, set the default to nextval() with ALTER COLUMN ... SET DEFAULT (a catalog-only change that applies to new rows), then backfill the existing rows with batched UPDATEs.`
- **Message (identity column)**: `Adding identity column '{col}' to '{table}' rewrites the whole table under an ACCESS EXCLUSIVE lock, which blocks all reads and writes until it finishes: a sequence value is written to every existing row. To avoid the rewrite, create a sequence, add the column as a plain integer type without a default, set the default to nextval() with ALTER COLUMN ... SET DEFAULT (a catalog-only change that applies to new rows), then backfill the existing rows with batched UPDATEs. That column takes its values from the sequence, as a serial column does; it is not an identity column.`
- **Message (stored generated column)**: `Adding stored generated column '{col}' to '{table}' rewrites the whole table under an ACCESS EXCLUSIVE lock, which blocks all reads and writes until it finishes: the expression is computed and stored for every existing row. On PostgreSQL 18 or later, a VIRTUAL generated column is computed when it is read and rewrites nothing. Otherwise add a plain column, backfill the existing rows with batched UPDATEs, and keep it up to date with a trigger or in the application.`
- **Message (`SET EXPRESSION`)**: `SET EXPRESSION on stored generated column '{col}' of '{table}' rewrites the whole table under an ACCESS EXCLUSIVE lock, which blocks all reads and writes until it finishes: the new expression is computed and stored for every existing row. To avoid the rewrite, add a plain column, backfill the existing rows with batched UPDATEs, keep it up to date with a trigger or in the application, then drop the generated column and rename the new one in its place. A VIRTUAL generated column (PostgreSQL 18 or later) is computed when it is read, and SET EXPRESSION on one rewrites nothing.`
- **Message (`SET EXPRESSION`, column not seen created)**: `SET EXPRESSION on column '{col}' of '{table}', unless it is a virtual generated column, rewrites the whole table under an ACCESS EXCLUSIVE lock, which blocks all reads and writes until it finishes: the new expression is computed and stored for every existing row. To avoid the rewrite, add a plain column, backfill the existing rows with batched UPDATEs, keep it up to date with a trigger or in the application, then drop the generated column and rename the new one in its place. The linter has not seen '{col}' created, so it cannot tell whether the column is stored or virtual (PostgreSQL 18 or later): SET EXPRESSION on a virtual generated column rewrites nothing.`
- **Message (`SET EXPRESSION` with `ONLY`, partitioned table with an index that depends on the column)**: `SET EXPRESSION with ONLY on stored generated column '{col}' of partitioned table '{table}', which has an index that involves the column, leaves that index unreadable on every existing partition. With a btree index, reads and writes on such a partition then fail, plain SELECTs included, until the partition's index is rebuilt with REINDEX. No data is lost. This is a PostgreSQL defect, measured on PostgreSQL 17 to 19. With ONLY the statement changes the expression of the parent alone and rewrites nothing: existing partitions keep the old expression. Drop the index, or the constraint it belongs to, first, or change the expression without ONLY, which rewrites every partition under an ACCESS EXCLUSIVE lock.`
- **Message (unknown function)**: `Column '{col}' on '{table}' uses function '{fn}()' as default. If this function is volatile (the default for user-defined functions), it forces a full table rewrite under an ACCESS EXCLUSIVE lock instead of a cheap catalog-only change. Verify the function's volatility classification.`
- **Message (`SET DEFAULT`, known volatile)**: `SET DEFAULT '{fn}()' on column '{col}' of '{table}' (known volatile). Note: SET DEFAULT only affects future INSERTs; existing rows are NOT backfilled. If you need to populate existing rows, use a batched UPDATE.`
- **Message (`SET DEFAULT`, nextval)**: `SET DEFAULT 'nextval()' on column '{col}' of '{table}' sets a sequence default. It applies to new rows only and rewrites nothing: existing rows are NOT backfilled. To populate them, use batched UPDATEs.`
- **Message (`SET DEFAULT`, unknown function)**: `SET DEFAULT '{fn}()' on column '{col}' of '{table}' uses a function default. If this function is volatile, note that SET DEFAULT only affects future INSERTs; existing rows are NOT backfilled.`

#### PGM007 — `ALTER COLUMN TYPE` on existing table causes table rewrite

- **Severity**: CRITICAL
- **Triggers**: `ALTER TABLE ... ALTER COLUMN ... TYPE ...` where the table is an existing table (§4.2).
- **Note**: Most type changes require a full table rewrite and `ACCESS EXCLUSIVE` lock for the duration. Binary-coercible casts do NOT rewrite. The rule maintains a hardcoded allowlist of safe casts:
  - `varchar(n)` → `varchar(m)` where `m > n` (or unbounded `varchar`/`text`)
  - `varchar(n)` → `text`
  - `numeric(p,s)` → `numeric(p2,s)` where `p2 > p` (same scale)
  - `bit(n)` → `bit(m)` where `m > n`
  - `varbit(n)` → `varbit(m)` where `m > n`
  - `timestamp` → `timestamptz` (safe in PG 15+ when session timezone is UTC; flagged as INFO instead of CRITICAL with a note to verify timezone config)
- Safe casts produce no finding. All other type changes fire as CRITICAL. When the old type is not known, the linter cannot tell whether the change is one of the safe casts. It is still reported as CRITICAL, with a message of its own (below) that says so instead of stating that the table is rewritten: a column the catalog does not have, and every column of an unseen table (§4.2). With a `USING` expression the rewrite is certain whatever the old type is, so the usual message is used, with `unknown` for `{old_type}`.
- **`USING`**: a `USING` expression that computes a value rewrites the table whatever the two types are, so it fires as CRITICAL also for a pair on the allowlist, and its message says `... ('{col}': {old_type} → {new_type}) with a USING expression rewrites the entire table ...`. `USING` that is just the column, alone, in parentheses, qualified by the altered table's name (`USING orders.code`) or cast to the new type, is treated as no `USING` (`verify/tests/rewrites/pgm007_using_expression_rewrite.sql`).
- **Message**: `Changing column type on existing table '{table}' ('{col}': {old_type} → {new_type}) rewrites the entire table under an ACCESS EXCLUSIVE lock. For large tables, this causes extended downtime. Consider creating a new column, backfilling, and swapping instead.`
- **Message (old type not known, no `USING` expression)**: `The linter cannot tell whether changing column type on existing table '{table}' ('{col}': unknown → {new_type}) rewrites the table, because it does not know the column's current type. The change rewrites the entire table under an ACCESS EXCLUSIVE lock unless it is one of the safe casts, such as widening a varchar. For large tables, a rewrite causes extended downtime. Consider creating a new column, backfilling, and swapping instead.`

#### PGM008 — `ADD COLUMN NOT NULL` without `DEFAULT` on existing table

- **Severity**: CRITICAL
- **Triggers**: `ALTER TABLE ... ADD COLUMN ... NOT NULL` without a `DEFAULT` clause, where the table is an existing table (§4.2). A column with an inline `PRIMARY KEY` counts as `NOT NULL`, and a `serial` column has a `DEFAULT`.
- **Does not fire when**:
  - The column is an identity column (`GENERATED { ALWAYS | BY DEFAULT } AS IDENTITY`): PostgreSQL gives every existing row a value, so on an ordinary table the statement does not fail because the table has rows
  - The column is a generated column (`GENERATED ALWAYS AS (expr)`, `STORED` or `VIRTUAL`): PostgreSQL computes the value for every existing row. The statement still fails when the expression is NULL for some row, which the rule cannot know and does not report
- **Note**: On PG 11+, `ADD COLUMN ... NOT NULL DEFAULT <value>` is safe (no rewrite for non-volatile defaults). Without a default, the command fails outright if any rows exist. This is almost always a bug. Adding an identity or stored generated column rewrites the table under its ACCESS EXCLUSIVE lock; PGM006 reports that rewrite. Measured on PostgreSQL 14 to 19 in `verify/tests/other/pgm008_add_column_generated.sql`.
- **Message**: `Adding NOT NULL column '{col}' to existing table '{table}' without a DEFAULT will fail if the table has any rows. Add a DEFAULT value, or add the column as nullable and backfill.`

#### PGM009 — `DROP COLUMN` on existing table

- **Severity**: INFO
- **Triggers**: `ALTER TABLE ... DROP COLUMN` where the table is an existing table (§4.2).
- **Note**: Postgres marks the column as dropped without rewriting the table, so this is cheap at the database level. The risk is application-level: queries referencing the column will break. This is informational to increase visibility.
- **Message**: `Dropping column '{col}' from existing table '{table}'. The DDL is cheap but ensure no application code references this column.`

#### PGM016 — `ADD PRIMARY KEY` on existing table without `USING INDEX`

- **Severity**: CRITICAL
- **Triggers**: `ALTER TABLE ... ADD PRIMARY KEY` on an existing table that does not use `USING INDEX`, or where the referenced index does not exist, is not UNIQUE, is not btree, or covers nullable columns. The index and its columns are judged as they stand just before the statement: `catalog_before` with the earlier statements of the unit replayed on top. An index created, dropped or renamed earlier in the unit counts, and so does a column made NOT NULL or nullable there. An index of that name on another table in the table's schema is judged as if it were the table's own, with its columns looked up on the altered table, though PostgreSQL rejects the statement.
- **Partitioned tables**: PostgreSQL rejects `ADD CONSTRAINT ... USING INDEX` and `CREATE INDEX CONCURRENTLY` on a partitioned table, and `ADD PRIMARY KEY` there builds an index on every partition while it holds ACCESS EXCLUSIVE on the partitioned table and a lock on every partition that blocks writes: SHARE up to PostgreSQL 17, ACCESS EXCLUSIVE from PostgreSQL 18, and ACCESS EXCLUSIVE on every version for a partition where a key column is nullable (`verify/tests/partitions/pgm016_pgm017_partitioned_table.sql`). When the altered table is partitioned, the rule fires with a message that gives the per-partition path: `ALTER TABLE ONLY parent ADD PRIMARY KEY` (builds nothing, the parent index starts invalid), then per partition `CREATE UNIQUE INDEX CONCURRENTLY`, `ADD PRIMARY KEY USING INDEX` and `ALTER INDEX parent_index ATTACH PARTITION partition_index`. It fires on `USING INDEX` on a partitioned table too, with or without `ONLY`, since PostgreSQL rejects it, whichever table the index belongs to. It does not fire on `ALTER TABLE ONLY` without `USING INDEX` on a partitioned table. `ONLY` on a table that is not partitioned changes nothing. Known limit: the rule does not check that PostgreSQL accepts the `ONLY` statement, which it rejects when a key column is nullable on a partition.
- **Does not fire when**:
  - Table is new (in `tables_created_in_change`)
  - The history has seen the table's name and holds no table for it (§4.2)
  - The table is unseen (§4.2) and the statement uses `USING INDEX`: the catalog holds no index of an unseen table, also not one the same unit creates, so nothing says whether the index exists, is UNIQUE, is btree or covers nullable columns. Without `USING INDEX` an unseen table is reported
  - The table is not partitioned and `USING INDEX` references a valid UNIQUE btree index and all PK columns are NOT NULL, also when the index was created, or the columns made NOT NULL, earlier in the same unit
  - The table is partitioned and the statement is `ALTER TABLE ONLY` without `USING INDEX`
- **Message (no USING INDEX)**: `ADD PRIMARY KEY on existing table '{table}' without USING INDEX on column(s) [{columns}]. Create a UNIQUE index CONCURRENTLY first, then use ADD PRIMARY KEY USING INDEX.`
- **Message (index not found)**: `ADD PRIMARY KEY USING INDEX '{idx_name}' on table '{table}': referenced index does not exist.`
- **Message (index not unique)**: `ADD PRIMARY KEY USING INDEX '{idx_name}' on table '{table}': referenced index is not UNIQUE.`
- **Message (non-btree)**: `ADD PRIMARY KEY USING INDEX '{idx_name}' on table '{table}': referenced index uses access method '{method}', but only btree indexes can back a PRIMARY KEY constraint.`
- **Message (nullable columns)**: `ADD PRIMARY KEY USING INDEX '{idx_name}' on table '{table}': column(s) [{cols}] are nullable. PostgreSQL will implicitly SET NOT NULL under ACCESS EXCLUSIVE lock. Run ALTER COLUMN ... SET NOT NULL with a CHECK constraint first.`
- **Message (partitioned table, no USING INDEX)**: `ADD PRIMARY KEY on partitioned table '{table}' on column(s) [{columns}] holds ACCESS EXCLUSIVE on the table and blocks writes to every partition while it builds an index on each, and USING INDEX is not supported on a partitioned table. Use ALTER TABLE ONLY ... ADD PRIMARY KEY on the parent, which builds nothing; the key columns must already be NOT NULL on the parent and on every partition. Then on each partition CREATE UNIQUE INDEX CONCURRENTLY and ADD PRIMARY KEY USING INDEX, and ALTER INDEX ... ATTACH PARTITION the partition's index to the parent's.`
- **Message (partitioned table, USING INDEX)**: `ADD PRIMARY KEY USING INDEX '{idx_name}' on partitioned table '{table}': PostgreSQL does not support ADD CONSTRAINT ... USING INDEX on a partitioned table. Use ALTER TABLE ONLY ... ADD PRIMARY KEY on the parent, which builds nothing; the key columns must already be NOT NULL on the parent and on every partition. Then on each partition CREATE UNIQUE INDEX CONCURRENTLY and ADD PRIMARY KEY USING INDEX, and ALTER INDEX ... ATTACH PARTITION the partition's index to the parent's.`

#### PGM010 — `DROP COLUMN` silently removes unique constraint

- **Severity**: MINOR
- **Triggers**: `ALTER TABLE ... DROP COLUMN col` where `col` is one of several columns of a `UNIQUE` constraint or unique index on the table, and at least one other column of it is still on the table after the statement. PostgreSQL drops the whole constraint or index, so the remaining columns lose the uniqueness guarantee they were part of. The table, its constraints and its indexes are read as they stand just before the statement: `catalog_before` with the earlier statements of the unit replayed on top. A constraint or index added or renamed earlier in the unit counts, and so does a column or table renamed there.
- **Logic**: On `AlterTableAction::DropColumn`, look up the table in the catalog just before the statement (`replay::map_with_state_before`), without the constraints the statement's own `DROP CONSTRAINT` subcommands name and the columns its earlier `DROP COLUMN` subcommands drop. For each `ConstraintState` of kind `Unique` and each unique `IndexState` that is not the backing index of a constraint, where the dropped column appears, take its columns minus every column the statement drops (all of its `DROP COLUMN` subcommands). If any remain, fire. The columns of a constraint are its key columns. The columns of an index are its plain key columns plus the columns its expression keys reference; `INCLUDE` columns and the columns of a partial index's `WHERE` clause do not count.
- **Remaining columns**: judged by the state after the statement, not after the unit. `DROP COLUMN a, DROP COLUMN b` on `UNIQUE (a, b)` in one `ALTER TABLE` leaves nothing and is not reported. `DROP COLUMN a` and `DROP COLUMN b` in two statements of one unit is reported at the first, where `b` remains.
- **Does not fire when**:
  - The column is not part of any unique constraint or unique index
  - The column is the only column of the constraint or index (3.0: this was reported before)
  - The statement drops every column of the constraint or index
  - The migration dropped the constraint or index explicitly before the column: `DROP CONSTRAINT` or `DROP INDEX` in an earlier statement of the unit, or `DROP CONSTRAINT` in the same `ALTER TABLE` as the `DROP COLUMN`, written before or after it
  - An earlier `DROP COLUMN` of the same `ALTER TABLE` already removed the constraint or index: one spanning three columns of which the statement drops two is reported once, with the first of them
  - The unit created the table, also when it dropped a table of that name first or renamed the new table since
  - The table is not in the catalog just before the statement, which includes every unseen table (§4.2): the catalog holds none of its constraints. A table in `catalog_before` that the unit renamed earlier is, under its new name
  - The constraint is the primary key (PGM011)
- **Known limitations**: three cases where other columns remain and nothing is reported.
  - The `INCLUDE` columns of the index behind a `UNIQUE` constraint are not recorded (#360), so dropping one is not seen to remove the constraint.
  - Dropping an `INCLUDE` column of a plain `CREATE UNIQUE INDEX ... (a) INCLUDE (b)`: the catalog records the `INCLUDE` columns of such an index, but the lookup of the indexes a column is in reads key columns only (#360).
  - Dropping a column that only the `WHERE` clause of a partial unique index references (#319).
- **Message**: `Dropping column '{col}' from table '{table}' silently removes unique {constraint|index} '{name}' on ({keys}). The remaining column(s) [{remaining}] lose that uniqueness guarantee. Add a unique constraint or index on them if it is still needed.` `{keys}` are the key columns as written, an expression key as its SQL text.

#### PGM011 — `DROP COLUMN` silently removes primary key

- **Severity**: MAJOR
- **Triggers**: `ALTER TABLE ... DROP COLUMN col` where `col` participates in the table's primary key. The table and its constraints are read as they stand just before the statement: `catalog_before` with the earlier statements of the unit replayed on top. A constraint added or renamed earlier in the unit counts, and so does a column or table renamed there.
- **Logic**: On `AlterTableAction::DropColumn`, look up the table in the catalog just before the statement (`replay::map_with_state_before`), without the constraints the statement's own `DROP CONSTRAINT` subcommands name and the columns its earlier `DROP COLUMN` subcommands drop. Check if the dropped column appears in any `ConstraintState` of kind `PrimaryKey`. If so, fire.
- **Does not fire when**:
  - The column is not part of the primary key
  - The migration dropped the primary key explicitly before the column: `DROP CONSTRAINT` in an earlier statement of the unit, or `DROP CONSTRAINT` in the same `ALTER TABLE` as the `DROP COLUMN`, written before or after it
  - An earlier `DROP COLUMN` of the same `ALTER TABLE` already removed the primary key: one spanning two columns the statement drops is reported once, with the first of them
  - The unit created the table, also when it dropped a table of that name first or renamed the new table since
  - The table is not in the catalog just before the statement, which includes every unseen table (§4.2): the catalog holds none of its constraints. A table in `catalog_before` that the unit renamed earlier is, under its new name
- **Message**: `Dropping column '{col}' from table '{table}' silently removes the primary key. The table will have no row identity. Add a new primary key or reconsider the column drop.`

#### PGM013 — `SET NOT NULL` on existing table requires `ACCESS EXCLUSIVE` lock

- **Severity**: CRITICAL
- **Triggers**: `ALTER TABLE ... ALTER COLUMN col SET NOT NULL`, or PostgreSQL 18's `ALTER TABLE ... ADD [CONSTRAINT name] NOT NULL col` without `NOT VALID` (§3.2), on an existing table (§4.2), unless, just before the statement, the table has a valid CHECK constraint that is exactly `col IS NOT NULL` and the statement does not drop it.
- **Safe alternative**:
  ```sql
  -- Migration 1: add check constraint (no scan, ACCESS EXCLUSIVE until commit)
  ALTER TABLE orders ADD CONSTRAINT orders_status_nn
    CHECK (status IS NOT NULL) NOT VALID;
  -- Migration 2: validate (SHARE UPDATE EXCLUSIVE, allows reads and writes),
  -- then SET NOT NULL, whose scan PostgreSQL 12+ skips due to the validated CHECK
  ALTER TABLE orders VALIDATE CONSTRAINT orders_status_nn;
  ALTER TABLE orders ALTER COLUMN status SET NOT NULL;
  ALTER TABLE orders DROP CONSTRAINT orders_status_nn;
  ```
  Migration 1 must commit before the validation runs. A transaction holds the ACCESS EXCLUSIVE lock `ADD CONSTRAINT ... CHECK` takes until it ends, with or without `NOT VALID`, so in the same transaction as `VALIDATE CONSTRAINT` the validation scan runs with reads and writes blocked. PGM013 does not report that. The `DROP CONSTRAINT` stays a statement of its own: PostgreSQL runs every `DROP CONSTRAINT` of an `ALTER TABLE` before its `SET NOT NULL`, whatever the written order, so in the same statement it brings the scan back.
- **Does not fire when**:
  - The table is created in the same set of changed files
  - The history has seen the table's name and holds no table for it (§4.2)
  - The PostgreSQL 18 form adds the not-null constraint `NOT VALID`
  - The table has a valid CHECK constraint whose expression is exactly `col IS NOT NULL` in the catalog just before the statement: `catalog_before` with the unit's earlier statements replayed on top. The CHECK can come from an earlier migration, or be added and validated, or added without `NOT VALID`, earlier in the same unit. A `NOT VALID` CHECK, a CHECK on another column or table, and one dropped before the statement or by the statement itself do not count. Neither does a CHECK validated or added by the statement itself. The rule does not recognize a CHECK that combines the test with other conditions, even though PostgreSQL may use it to skip the scan.
- **Unseen tables** (§4.2): always reported. The catalog holds no constraint of an unseen table, also not a CHECK the history or the same unit adds and validates, so the CHECK that lets PostgreSQL skip the scan cannot be recognized. The unseen-table note says so; a suppression comment acknowledges a statement that follows the recipe.
- **Message**: `SET NOT NULL on column '{col}' of existing table '{table}' requires an ACCESS EXCLUSIVE lock and full table scan. Use a CHECK constraint with NOT VALID, validate it, then set NOT NULL.`

#### PGM014 — `ADD FOREIGN KEY` on existing table without `NOT VALID`

- **Severity**: CRITICAL
- **Triggers**: `ALTER TABLE ... ADD CONSTRAINT ... FOREIGN KEY ...` without `NOT VALID`, on an existing table (§4.2).
- **Safe alternative**:
  ```sql
  -- Migration 1: add constraint without validation (no scan, SHARE ROW EXCLUSIVE on both tables until commit)
  ALTER TABLE orders ADD CONSTRAINT fk_customer
    FOREIGN KEY (customer_id) REFERENCES customers(id) NOT VALID;
  -- Migration 2: validate separately (SHARE UPDATE EXCLUSIVE, allows reads and writes)
  ALTER TABLE orders VALIDATE CONSTRAINT fk_customer;
  ```
  Migration 1 must commit before the validation runs. `ADD FOREIGN KEY` takes SHARE ROW EXCLUSIVE on both the referencing and the referenced table, with or without `NOT VALID`, as PostgreSQL's `ALTER TABLE` documentation states (only that it blocks writes but not reads on the referencing table is measured, without `NOT VALID`, in `verify/lock-tests/tests/pgm014_add_fk_lock.rs`), and a transaction holds both locks until it ends, so in the same transaction as `VALIDATE CONSTRAINT` the validation scan runs with writes to both tables blocked. A runner that commits each statement on its own is not affected. PGM014 does not report that. The SHARE UPDATE EXCLUSIVE lock of `VALIDATE CONSTRAINT` is from the same documentation; that it allows reads and writes on the referencing table is measured in `verify/lock-tests/tests/pgm014_validate_constraint_lock.rs`.
- **Does not fire when**:
  - The table is created in the same set of changed files
  - The history has seen the table's name and holds no table for it (§4.2)
  - The constraint includes `NOT VALID`
- **Interaction with PGM501**: PGM501 (missing FK index) fires independently. The rules are complementary.
- **Message**: `Adding FOREIGN KEY constraint on existing table '{table}' without NOT VALID will scan the entire table while holding a SHARE ROW EXCLUSIVE lock on both the referencing and referenced tables. Use ADD CONSTRAINT ... NOT VALID, then VALIDATE CONSTRAINT in a separate migration.`

#### PGM015 — `ADD CHECK` on existing table without `NOT VALID`

- **Severity**: CRITICAL
- **Triggers**: `ALTER TABLE ... ADD CONSTRAINT ... CHECK (...)` without `NOT VALID`, on an existing table (§4.2).
- **Safe alternative**:
  ```sql
  -- Migration 1: add constraint without validation (no scan, ACCESS EXCLUSIVE until commit)
  ALTER TABLE orders ADD CONSTRAINT orders_status_valid
    CHECK (status IN ('pending', 'shipped', 'delivered')) NOT VALID;
  -- Migration 2: validate separately (SHARE UPDATE EXCLUSIVE, allows reads and writes)
  ALTER TABLE orders VALIDATE CONSTRAINT orders_status_valid;
  ```
  Migration 1 must commit before the validation runs. `ADD CONSTRAINT ... CHECK` takes ACCESS EXCLUSIVE with or without `NOT VALID`, as PostgreSQL's `ALTER TABLE` documentation states (measured without `NOT VALID` in `verify/lock-tests/tests/pgm015_add_check_lock.rs`; the `NOT VALID` form is not measured), and a transaction holds it until it ends, so in the same transaction as `VALIDATE CONSTRAINT` the validation scan runs with reads and writes blocked. A runner that commits each statement on its own is not affected. PGM015 does not report that. The SHARE UPDATE EXCLUSIVE lock of `VALIDATE CONSTRAINT` is from the same documentation and is not measured for a CHECK; `verify/lock-tests/tests/pgm014_validate_constraint_lock.rs` measures only that validating a foreign key allows reads and writes.
- **Does not fire when**:
  - The table is created in the same set of changed files
  - The history has seen the table's name and holds no table for it (§4.2)
  - The constraint includes `NOT VALID`
- **Message**: `Adding CHECK constraint on existing table '{table}' without NOT VALID will scan the entire table while holding an ACCESS EXCLUSIVE lock, blocking concurrent reads and writes. Use ADD CONSTRAINT ... NOT VALID, then VALIDATE CONSTRAINT in a separate migration.`

#### PGM017 — `ADD UNIQUE` on existing table without `USING INDEX`

- **Severity**: CRITICAL
- **Triggers**: `ALTER TABLE ... ADD [CONSTRAINT ...] UNIQUE` on an existing table that does not use `USING INDEX`, or where the referenced index does not exist, is not UNIQUE, or is not btree. Without `USING INDEX` the rule fires even when a unique index or `UNIQUE` constraint on the same columns already exists, since PostgreSQL builds a new index anyway. The index is judged as it stands just before the statement: `catalog_before` with the earlier statements of the unit replayed on top. An index created, dropped or renamed earlier in the unit counts. An index of that name on another table in the table's schema is judged as if it were the table's own, though PostgreSQL rejects the statement.
- **Partitioned tables**: PostgreSQL rejects `ADD CONSTRAINT ... USING INDEX` and `CREATE INDEX CONCURRENTLY` on a partitioned table, and `ADD UNIQUE` there builds an index on every partition while it holds ACCESS EXCLUSIVE on the partitioned table and a lock on every partition that blocks writes: SHARE up to PostgreSQL 17, ACCESS EXCLUSIVE from PostgreSQL 18 (`verify/tests/partitions/pgm016_pgm017_partitioned_table.sql`). When the altered table is partitioned, the rule fires with a message that gives the per-partition path: `ALTER TABLE ONLY parent ADD CONSTRAINT ... UNIQUE` (builds nothing, the parent index starts invalid), then per partition `CREATE UNIQUE INDEX CONCURRENTLY`, `ADD CONSTRAINT ... UNIQUE USING INDEX` and `ALTER INDEX parent_index ATTACH PARTITION partition_index`. It fires on `USING INDEX` on a partitioned table too, with or without `ONLY`, since PostgreSQL rejects it, whichever table the index belongs to. It does not fire on `ALTER TABLE ONLY` without `USING INDEX` on a partitioned table. `ONLY` on a table that is not partitioned changes nothing.
- **Safe alternative**:
  ```sql
  -- Migration 1, outside a transaction: build the unique index (concurrent reads and writes OK)
  CREATE UNIQUE INDEX CONCURRENTLY idx_orders_email ON orders (email);
  ```
  ```sql
  -- Migration 2: turn the index into the constraint (no index build)
  ALTER TABLE orders ADD CONSTRAINT uq_email UNIQUE USING INDEX idx_orders_email;
  ```
  `CREATE INDEX CONCURRENTLY` cannot run inside a transaction block (SQLSTATE 25001, `verify/lock-tests/tests/pgm003_concurrently_after_commit.rs`), so it is a unit of its own that does not run in a transaction; PGM003 reports it otherwise.
- **Does not fire when**:
  - Table is new (in `tables_created_in_change`)
  - The history has seen the table's name and holds no table for it (§4.2)
  - The table is unseen (§4.2) and the statement uses `USING INDEX`: the catalog holds no index of an unseen table, also not one the same unit creates, so nothing says whether the index exists, is UNIQUE or is btree. Without `USING INDEX` an unseen table is reported
  - The table is not partitioned and `USING INDEX` references a UNIQUE btree index of the table, also when the index was created earlier in the same unit
  - The table is partitioned and the statement is `ALTER TABLE ONLY` without `USING INDEX`
- **Message (no USING INDEX)**: `ADD UNIQUE on existing table '{table}' without USING INDEX on column(s) [{columns}]. Create a unique index CONCURRENTLY first, then use ADD CONSTRAINT ... UNIQUE USING INDEX.`
- **Message (index not found)**: `ADD UNIQUE USING INDEX '{idx_name}' on table '{table}': referenced index does not exist.`
- **Message (index not unique)**: `ADD UNIQUE USING INDEX '{idx_name}' on table '{table}': referenced index is not UNIQUE.`
- **Message (non-btree)**: `ADD UNIQUE USING INDEX '{idx_name}' on table '{table}': referenced index uses access method '{method}', but only btree indexes can back a UNIQUE constraint.`
- **Message (partitioned table, no USING INDEX)**: `ADD UNIQUE on partitioned table '{table}' on column(s) [{columns}] holds ACCESS EXCLUSIVE on the table and blocks writes to every partition while it builds an index on each, and USING INDEX is not supported on a partitioned table. Use ALTER TABLE ONLY ... ADD CONSTRAINT ... UNIQUE on the parent, which builds nothing. Then on each partition CREATE UNIQUE INDEX CONCURRENTLY and ADD CONSTRAINT ... UNIQUE USING INDEX, and ALTER INDEX ... ATTACH PARTITION the partition's index to the parent's.`
- **Message (partitioned table, USING INDEX)**: `ADD UNIQUE USING INDEX '{idx_name}' on partitioned table '{table}': PostgreSQL does not support ADD CONSTRAINT ... USING INDEX on a partitioned table. Use ALTER TABLE ONLY ... ADD CONSTRAINT ... UNIQUE on the parent, which builds nothing. Then on each partition CREATE UNIQUE INDEX CONCURRENTLY and ADD CONSTRAINT ... UNIQUE USING INDEX, and ALTER INDEX ... ATTACH PARTITION the partition's index to the parent's.`

#### PGM018 — `CLUSTER` on existing table

- **Severity**: CRITICAL
- **Triggers**: `CLUSTER table_name [USING index_name]` where the table is an existing table (§4.2).
- **Does not fire when**:
  - Table is new (in `tables_created_in_change`)
  - The history has seen the table's name and holds no table for it (§4.2)
- **Message**: `CLUSTER on table '{table}' [USING '{index}'] rewrites the entire table under ACCESS EXCLUSIVE lock for the full duration. All reads and writes are blocked. This is rarely appropriate in an online migration.`

#### PGM019 — `ADD EXCLUDE` constraint on existing table

- **Severity**: CRITICAL
- **Triggers**: `ALTER TABLE ... ADD CONSTRAINT ... EXCLUDE (...)` where the table is an existing table (§4.2).
- **Does not fire when**:
  - Table is new (in `tables_created_in_change`)
  - The history has seen the table's name and holds no table for it (§4.2)
  - The `EXCLUDE` constraint is part of a `CREATE TABLE` statement (only `ALTER TABLE` triggers)
- **Message**: `Adding EXCLUDE constraint on existing table '{table}' acquires ACCESS EXCLUSIVE lock and scans all rows. There is no online alternative — consider scheduling this during a maintenance window.`

#### PGM020 — `DISABLE TRIGGER` on table suppresses FK enforcement

- **Severity**: MINOR on existing tables (§4.2), which includes unseen tables, with the unseen-table note. INFO on all other tables: new ones, and names the history has seen and holds no table for.
- **Triggers**: `ALTER TABLE ... DISABLE TRIGGER` (named trigger, `ALL`, or `USER`) on any table.
- **IR**: `AlterTableAction::DisableTrigger { scope: TriggerDisableScope }` where `TriggerDisableScope` is `Named(String)`, `All`, or `User`.
- **pg_query**: `AT_DisableTrig`, `AT_DisableTrigAll`, `AT_DisableTrigUser`.
- **Message**: Varies by trigger scope — includes scope label (ALL, USER, or trigger name) and scope-specific detail about what guarantees are lost.

#### PGM021 — `VACUUM FULL` on existing table

- **Severity**: CRITICAL
- **Triggers**: `VACUUM FULL` targeting an existing table (§4.2).
- **Does not fire when**:
  - `VACUUM` without `FULL` (regular vacuum does not block reads)
  - The history has seen the table's name and holds no table for it (§4.2)
  - Table is new (in `tables_created_in_change`)
- **IR**: `IrNode::VacuumFull(VacuumFull { table: Option<ResolvedName> })`.
- **Message**: `VACUUM FULL on existing table '{table}' rewrites the entire table under an ACCESS EXCLUSIVE lock. Use pg_repack or pg_squeeze for online compaction.`

#### PGM022 — Missing `CONCURRENTLY` on `REINDEX`

- **Severity**: CRITICAL
- **Triggers**: `REINDEX TABLE|INDEX|SCHEMA|DATABASE|SYSTEM` without the `CONCURRENTLY` option.
- **Does not fire when**:
  - `REINDEX ... CONCURRENTLY` is used
- **IR**: `IrNode::Reindex(Reindex { kind: ReindexObjectKind, target: ReindexTarget, concurrent: bool })`.
- **Note**: `REINDEX CONCURRENTLY` cannot run inside a transaction block. See PGM003.
- **Message**: `REINDEX {kind} '{target}' should use CONCURRENTLY to avoid holding an ACCESS EXCLUSIVE lock. Use REINDEX {kind} CONCURRENTLY '{target}' (PostgreSQL 12+).`

#### PGM024 — `DROP TABLE` or `CREATE TABLE PARTITION OF` locks the parent partitioned table

- **Severity**: MAJOR when the statement's transaction locks one parent this rule reports. CRITICAL when it locks two or more (see "Several parents in one transaction" below): every finding of that transaction is CRITICAL, the first one included, and they are the findings whose message carries the several-parents sentences. For one parent the ACCESS EXCLUSIVE lock is brief, unless the transaction keeps it or the statement queues behind a long-running query; with several, each parent stays locked while the transaction waits for the next.
- **Triggers**: Either of two shapes, where in both cases the parent is an existing table (§4.2):
  1. `DROP TABLE child`, where `child` is a partition of the parent (per the catalog's `parent_table`). An unseen child is not known to be a partition, so its drop is not reported; a child in the history whose parent is unseen is.
  2. `CREATE TABLE child PARTITION OF parent`.
- **Safe alternative (`DROP TABLE`)**: `DETACH PARTITION child CONCURRENTLY` (PostgreSQL 14+) first, see PGM004, then drop the now-standalone table in a later unit. `DETACH ... CONCURRENTLY` cannot run inside a transaction block (SQLSTATE 25001, `verify/lock-tests/tests/pgm004_detach_partition_lock.rs`), so it is a unit of its own that does not run in a transaction; PGM003 reports it otherwise.
- **Safe alternative (`CREATE TABLE ... PARTITION OF`)**: There is no `CONCURRENTLY` form of this statement. Create the table standalone, then `ATTACH PARTITION` it — see PGM005 for the pre-validated `CHECK` constraint that avoids a full scan of the child during attach. `ATTACH PARTITION` takes only `SHARE UPDATE EXCLUSIVE` on the parent.
- **Does not fire when**:
  - The dropped table has no `parent_table` recorded (not a partition child)
  - The parent is created in the same set of changed files
  - The history has seen the parent's name and holds no table for it (§4.2)
  - `CREATE TABLE` does not use `PARTITION OF` (a plain standalone table)
  - The same migration unit `DETACH`es the child before dropping it (the safe pattern PGM004 recommends, see "Known limitation" below), in any form: plain, `CONCURRENTLY` or `FINALIZE`
  - The same migration unit drops the parent: a `DROP TABLE` names the parent or a partitioned table the parent is a partition of, at any level, or a `DROP SCHEMA ... CASCADE` names the parent's schema. The drop may come before or after the partition statement and in any of the unit's transactions, not only the one the partition statement runs in. Reads and writes routed through the parent fail once the unit has run, so there is no traffic for a `DETACH ... CONCURRENTLY` to protect. PGM201 and PGM202 still report each `DROP TABLE`, and PGM205 the `DROP SCHEMA ... CASCADE`
- **Known limitation**: a same-unit `ATTACH PARTITION child` immediately followed by `DROP TABLE child` is not specially detected either way — this rule (like PGM201) reads `catalog_before`, which is fixed before the whole unit is replayed, so it cannot see a same-unit `ATTACH`'s effect on its own catalog state. This is a narrow, unusual shape.
- **Known limitation**: the parent's drop is matched by the name written in the statement. After `ALTER TABLE parent RENAME TO other` in the same unit, `DROP TABLE other` is not recognised as dropping the parent, and the rule still fires. A `ROLLBACK` in the file is not modelled either: a parent dropped in a transaction the file rolls back counts as dropped, as it does in replay.
- **Known limitation**: the linter does not track `DEFAULT` partitions, and both safe alternatives assume the parent has none. PostgreSQL's documentation says `DETACH PARTITION ... CONCURRENTLY` is not allowed while the partitioned table has a default partition (not measured in `verify/`), so there the detach must be the plain form, which takes ACCESS EXCLUSIVE on the parent and which PGM004 reports. It also says `ATTACH PARTITION` takes ACCESS EXCLUSIVE on the default partition and scans it unless a `CHECK` constraint on it excludes the new partition's bounds. `verify/lock-tests/tests/partition_ddl_lock_matrix.rs` notes that lock in a comment and leaves the default partition out of its setup on purpose, so neither the lock nor the scan is measured.
- **Message (`DROP TABLE`)**: `DROP TABLE '{child}' is a partition of '{parent}': this acquires ACCESS EXCLUSIVE on '{parent}' for the duration, blocking all reads and writes routed through it until commit — and the data is permanently lost. DETACH PARTITION '{child}' CONCURRENTLY first, then drop the now-standalone table.`
- **Message (`CREATE TABLE ... PARTITION OF`)**: `CREATE TABLE '{child}' PARTITION OF '{parent}' acquires ACCESS EXCLUSIVE on '{parent}' for the duration, blocking all reads and writes routed through it until commit. Create '{child}' as a standalone table and ATTACH PARTITION it instead — ATTACH only takes SHARE UPDATE EXCLUSIVE on the parent.`
- **Several parents in one transaction**: when the statements this rule reports in one transaction lock two or more distinct parents, the message of each finding in that transaction ends with one more sentence group, after a space: `The same transaction takes ACCESS EXCLUSIVE on {count} partitioned parents ('{parent}', '{parent}', ...) and holds each lock until it ends: each parent stays locked while the transaction waits for the next, and if a lock times out, the work on every parent rolls back. If these locks are acceptable, change one parent per transaction, for example one migration per parent.` It names each parent once, in the order the transaction first locks it. A transaction holds the locks of all its statements together until it ends (`verify/lock-tests/tests/partition_multi_parent_txn.rs`). A transaction is one of the unit's transaction windows (`LintContext::transaction_windows`): under `transaction_mode = "one_transaction_per_file"`, and in a file of several statements under `"one_query_per_file"` (the default), the statements from the start of the unit, or from just after a `COMMIT` or `ROLLBACK` in the file, to the next `COMMIT` or `ROLLBACK` or the end of the unit; under `"one_statement_at_a_time"`, and in a file of one statement under `"one_query_per_file"`, a `BEGIN` through the `COMMIT` or `ROLLBACK` that ends it, or one SQL statement outside a transaction block. `DROP TABLE a, b` is one statement, so both of its findings carry the addition when `a` and `b` are partitions of different parents. The message is unchanged, and the finding MAJOR, when the transaction locks one parent, however many of its statements lock it, and when each parent is locked in a different transaction. Only parents this rule reports count: not a parent the unit drops or one created in the change, and not a parent locked only by a plain `DETACH PARTITION`, which PGM004 reports. This replaces PGM026, which reported such a transaction as a finding of its own.
- **Findings per parent**: every finding carries its parent as dedup key, and per-unit dedup keeps one finding per parent in the unit: the first at the highest severity the parent has there. A parent locked alone in one transaction of the unit and together with another parent in a different one is reported once, at CRITICAL, at its first statement in the multi-parent transaction; the MAJOR finding of the single-parent transaction is dropped. Dedup runs after suppression comments, so when the CRITICAL statements are suppressed the MAJOR finding is reported.
- **Known limitation**: when a unit has two multi-parent transactions that lock the same parent, per-unit dedup keeps that parent's finding from the first of them, so the parents named in its message are those of that transaction.
- **Known limitation**: with `output.group_threshold` or more PGM024 findings at one severity in a file, the grouped entry (§7.4) shows only its first finding's message. MAJOR and CRITICAL findings group separately, so every line of a CRITICAL group is in a multi-parent transaction, but the parents the entry names are those of its first finding's transaction.
- **Known limitation**: the transactions are those of the configured `transaction_mode`, not of the runner. With `"one_statement_at_a_time"` each statement outside a `BEGIN` block is a transaction of its own, so two parents locked in a file that golang-migrate's default mode sends as one query are not named together, and their findings are therefore MAJOR; `"one_query_per_file"`, the default, models that mode. Under `"one_transaction_per_file"`, a runner that starts no transaction after the file's `COMMIT`, as `psql --single-transaction` does, runs the statements after it one transaction each, so the message can name parents that such a runner locks in separate transactions.

#### PGM201 — `DROP TABLE` on existing table

- **Severity**: MINOR. MAJOR when the statement has `CASCADE`.
- **Triggers**: `DROP TABLE`, with or without `CASCADE`, targeting an existing table (§4.2).
- **Findings per table**: the MINOR findings carry the table as dedup key, so a unit keeps one per table. A MAJOR finding has no dedup key: every `DROP TABLE ... CASCADE` is reported, also on a table that has a MINOR finding. `DROP TABLE a, b CASCADE` gives one MAJOR finding per existing table it names, each with its own message, all on the statement's lines.
- **Known FK dependencies**: the tables in `catalog_before`, other than the dropped table, with a foreign key that references it, by display name, sorted and comma-separated. Only the MAJOR message lists them.
- **Grouped findings**: grouping is by file, rule, severity and the unseen-table note (§7.3), so the MINOR and the MAJOR findings of a file are counted and grouped separately.
- **Does not fire when**, with or without `CASCADE`:
  - Table is new (in `tables_created_in_change`)
  - The history has seen the table's name and holds no table for it (§4.2)
- **Replaces PGM202**: `DROP TABLE ... CASCADE` got a PGM201 finding and a PGM202 finding until 3.0, and gets one PGM201 finding at MAJOR now. PGM202 is a removed rule ID (§4.1) and is not mapped to PGM201: a suppression comment that names PGM202 is read silently and suppresses nothing, and `rules.disabled = ["PGM202"]` warns and disables nothing. For a configuration this cuts both ways: disabling PGM201 now also silences the `CASCADE` finding, which PGM202 used to report on its own, and a configuration that disabled PGM202 now gets the `CASCADE` finding under PGM201.
- **Message (without `CASCADE`)**: `DROP TABLE '{table}' removes an existing table. This is irreversible and all data will be lost.`
- **Message (`CASCADE`, no known FK deps)**: `DROP TABLE '{table}' CASCADE removes an existing table and silently drops the objects that depend on it. This is irreversible and all data will be lost. Views, triggers, and rules referencing this table are not tracked by the catalog and may also be affected.`
- **Message (`CASCADE`, with FK deps)**: `DROP TABLE '{table}' CASCADE removes an existing table and silently drops the objects that depend on it. This is irreversible and all data will be lost. Known FK dependencies from: {dep_tables}.`

#### PGM203 — `TRUNCATE TABLE` on existing table

- **Severity**: MINOR. MAJOR when the statement has `CASCADE`.
- **Triggers**: `TRUNCATE TABLE`, with or without `CASCADE`, targeting an existing table (§4.2).
- **Findings per table**: the MINOR findings carry the table as dedup key, so a unit keeps one per table. A MAJOR finding has no dedup key: every `TRUNCATE ... CASCADE` is reported, also on a table that has a MINOR finding. `TRUNCATE a, b CASCADE` gives one MAJOR finding per existing table it names, each with its own message, all on the statement's lines.
- **Known FK dependencies**: the tables in `catalog_before`, other than the truncated table, with a foreign key that references it, by display name, sorted and comma-separated. Only the MAJOR message lists them. The list has only the tables that reference the truncated table directly, while `TRUNCATE ... CASCADE` also truncates the tables that reference those, at any depth.
- **Grouped findings**: grouping is by file, rule, severity and the unseen-table note (§7.3), so the MINOR and the MAJOR findings of a file are counted and grouped separately.
- **Does not fire when**, with or without `CASCADE`:
  - Table is new (in `tables_created_in_change`)
  - The history has seen the table's name and holds no table for it (§4.2)
- **Replaces PGM204**: `TRUNCATE ... CASCADE` got a PGM203 finding and a PGM204 finding until 3.0, and gets one PGM203 finding at MAJOR now. PGM204 is a removed rule ID (§4.1) and is not mapped to PGM203: a suppression comment that names PGM204 is read silently and suppresses nothing, and `rules.disabled = ["PGM204"]` warns and disables nothing. For a configuration this cuts both ways: disabling PGM203 now also silences the `CASCADE` finding, which PGM204 used to report on its own, and a configuration that disabled PGM204 now gets the `CASCADE` finding under PGM203.
- **Message (without `CASCADE`)**: `TRUNCATE TABLE '{table}' removes all rows from an existing table. This is irreversible and does not fire ON DELETE triggers.`
- **Message (`CASCADE`, no known FK deps)**: `TRUNCATE TABLE '{table}' CASCADE removes all rows from an existing table and silently extends to all tables with foreign key references to '{table}', and recursively to their dependents. This is irreversible and does not fire ON DELETE triggers. Verify the full cascade chain is intentionally truncated.`
- **Message (`CASCADE`, with FK deps)**: `TRUNCATE TABLE '{table}' CASCADE removes all rows from an existing table and silently extends to all tables with foreign key references to '{table}', and recursively to their dependents. This is irreversible and does not fire ON DELETE triggers. Known FK dependencies from: {dep_tables}.`

#### PGM205 — `DROP SCHEMA CASCADE`

- **Severity**: CRITICAL
- **Triggers**: `DROP SCHEMA ... CASCADE` regardless of catalog state.
- **Does not fire when**:
  - `DROP SCHEMA` without `CASCADE` (PostgreSQL errors at runtime if the schema is non-empty)
- **Message (no known tables)**: `DROP SCHEMA '{schema}' CASCADE drops every object in the schema — tables, views, sequences, functions, and types. This is irreversible.`
- **Message (with known tables)**: `DROP SCHEMA '{schema}' CASCADE drops every object in the schema — tables, views, sequences, functions, and types. This is irreversible. Known affected tables: {table_list}.`

#### PGM302 — `UPDATE` or `DELETE` on existing table in migration

- **Severity**: MINOR when the statement has a `WHERE` clause. MAJOR when it has none.
- **Triggers**: `UPDATE` or `DELETE FROM` targeting an existing table (§4.2).
- **WHERE clause**: only its presence is read, never the condition, so `WHERE true` and `WHERE CURRENT OF` are MINOR. `UPDATE ... FROM` and `DELETE ... USING` without `WHERE` are MAJOR: the joined tables are not a filter.
- **Findings per table**: the MINOR findings carry the table as dedup key, so a unit keeps one per table, its first `UPDATE` or `DELETE` with a `WHERE` clause. A MAJOR finding has no dedup key: every statement without a `WHERE` clause is reported, also on a table that has a MINOR finding.
- **Grouped findings**: a grouped PGM302 finding (§7.3) can list both statement kinds, because grouping is by file, rule and severity: its message is that of its lowest-line statement, and each other location in `additional_locations` keeps its own `UPDATE` or `DELETE` message.
- **Does not fire when**:
  - The target table is created in the same set of changed files, with or without a `WHERE` clause.
  - The history has seen the table's name and holds no table for it (§4.2).
  - The `UPDATE` or `DELETE` is in a `WITH` clause (`WITH d AS (DELETE FROM orders RETURNING id) INSERT INTO ...`). Only the statement itself is read, never a data-modifying CTE inside it. This is a known limit: such a statement changes rows of an existing table and is not reported.
- **Replaces PGM303**: `DELETE FROM` was PGM303 until 3.0. PGM303 is a removed rule ID (§4.1) and is not mapped to PGM302: a suppression comment that names PGM303 is read silently and suppresses nothing, so a `DELETE` it used to suppress is reported under PGM302, and `rules.disabled = ["PGM303"]` warns and disables nothing.
- **Message (`UPDATE` with `WHERE`)**: `UPDATE on existing table '{table}' in a migration. Unbatched updates hold row locks until the transaction ends. Verify row volume and consider batched execution.`
- **Message (`DELETE` with `WHERE`)**: `DELETE FROM existing table '{table}' in a migration. Unbatched deletes hold row locks and generate significant WAL. Verify row volume and consider batched execution.`
- **Message (`UPDATE` without `WHERE`)**: `UPDATE without a WHERE clause on existing table '{table}' in a migration. It updates every row of the table in one statement, holding the row locks until the transaction ends and writing a new version of every row. Add a WHERE clause, or update in batches if every row must change.`
- **Message (`DELETE` without `WHERE`)**: `DELETE FROM without a WHERE clause on existing table '{table}' in a migration. It deletes every row of the table in one statement, holding the row locks until the transaction ends and generating WAL for every row. Add a WHERE clause, or delete in batches if every row must go.`

#### PGM402 — Missing `IF NOT EXISTS` on `CREATE TABLE` / `CREATE INDEX`

- **Severity**: MINOR
- **Enabled by default**: no. Opt-in: runs only when listed in `[rules] enabled` (`RuleId::default_enabled`).
- **Triggers**: `CREATE TABLE` or `CREATE INDEX` without the `IF NOT EXISTS` clause.
- **Does not fire when**:
  - The statement already includes `IF NOT EXISTS`
  - The `CREATE INDEX` has no name. PostgreSQL generates one that is free in the schema (`{table}_{cols}_idx`, then `_idx1`, `_idx2`, ...; `verify/tests/naming/collisions.sql`), so the statement cannot fail on an existing index, and `IF NOT EXISTS` requires a name
- **Message (CREATE TABLE)**: `CREATE TABLE '{table}' without IF NOT EXISTS will fail if the table already exists.`
- **Message (CREATE INDEX)**: `CREATE INDEX '{index}' without IF NOT EXISTS will fail if the index already exists.`

#### PGM403 — `CREATE TABLE IF NOT EXISTS` for already-existing table is a misleading no-op

- **Severity**: MINOR
- **Enabled by default**: no. Opt-in: runs only when listed in `[rules] enabled` (`RuleId::default_enabled`).
- **Triggers**: `CREATE TABLE IF NOT EXISTS` targeting a table that already exists in `catalog_before` at that point in the migration history.
- **Does not fire when**:
  - The table does not already exist in the catalog (the statement genuinely creates it).
  - `IF NOT EXISTS` is absent (a duplicate `CREATE TABLE` without the guard would fail at runtime, which is a different problem).
- **Message**: `CREATE TABLE IF NOT EXISTS '{table}' is a no-op — the table already exists in the migration history. The definition in this statement is silently ignored by PostgreSQL. If the column definitions differ from the actual table state, this migration is misleading.`

#### PGM401 — Missing `IF EXISTS` on `DROP TABLE` / `DROP INDEX`

- **Severity**: MINOR
- **Enabled by default**: no. Opt-in: runs only when listed in `[rules] enabled` (`RuleId::default_enabled`).
- **Triggers**: `DROP TABLE` or `DROP INDEX` without the `IF EXISTS` clause.
- **Does not fire when**:
  - The statement already includes `IF EXISTS`
- **Message (DROP TABLE)**: `DROP TABLE '{table}' without IF EXISTS will fail if the table does not exist.`
- **Message (DROP INDEX)**: `DROP INDEX '{index}' without IF EXISTS will fail if the index does not exist.`

#### PGM501 — Foreign key without covering index on referencing columns

- **Severity**: MAJOR
- **Triggers**:
  1. A foreign key on `cols` added by `CREATE TABLE` (a `FOREIGN KEY (cols) REFERENCES ...` table constraint, or a column's inline `REFERENCES`) or by `ALTER TABLE` (`ADD CONSTRAINT ... FOREIGN KEY (cols) REFERENCES ...`, or `ADD COLUMN ... REFERENCES`), where no usable index (B-tree or hash, non-partial, not ON ONLY) on the referencing table contains any of `cols`.
  2. A statement that drops a usable index covering a foreign key that exists before and after the unit, so the key is covered in `catalog_before` and not in `catalog_after`: `DROP INDEX [CONCURRENTLY]`; `ALTER TABLE ... DROP CONSTRAINT` of a PRIMARY KEY or UNIQUE constraint, which drops its index; `ALTER TABLE ... DROP COLUMN` of any column of the index, which drops the index while a key on its other columns stays. The key is matched by table and constraint name. A partition child's key covered by its parent's recursive index loses that coverage when the parent's index is dropped. Each statement is judged against the catalog just before it (`catalog_before` with the earlier statements of the unit replayed on top): the dropped index is looked up there, so one renamed earlier in the unit (`ALTER INDEX ... RENAME TO`, `ALTER TABLE ... RENAME CONSTRAINT` of a PRIMARY KEY or UNIQUE constraint, or `ADD CONSTRAINT ... USING INDEX`, which gives the index the constraint's name) is found under its new name, and so is one created earlier in the unit. The finding goes to the statement that ends the key's coverage: the key is covered just before it and not just after it, as the catalog after that statement, or `catalog_after` after the last, holds it. When the unit covers the key again and drops that coverage too, the one finding goes to the last such statement. A key the unit leaves uncovered is judged again at the end of the unit's source file, as in trigger 1 (see Catalog lookup): the drop is reported only when the key still exists there without a covering index.
- **Column matching**: FK columns `(a, b)` count as covered by any usable index containing at least one of `a` or `b`, in any position: `(a, b)`, `(b, a)`, `(a)` and `(c, b)` all count. The rule does not look at column order or position (contrast with PGM508's prefix-based redundant-index check, which does). An index that leads with an FK column avoids the sequential scan even when it holds only some of the FK columns (Index Scan with a Filter, or Bitmap Heap Scan with a Recheck), though an index on all the FK columns performs better (`verify/tests/fk/pgm501_fk_seqscan_without_index.sql`).
- **Known limitation (non-leading FK column)**: an index that holds the FK columns only after another column is accepted, though it often does not avoid the scan, so the rule has a false negative there. Measured on PostgreSQL 14 to 19 in `verify/tests/fk/pgm501_fk_nonleading_index_column.sql` and its `.check.sh`, on the lookup path and on the referential-integrity check of a `DELETE` or key `UPDATE` of the referenced row, with a custom and with a generic plan:
  - FK on `b` with only index `(c, b)`; FK on `(a, b)` with only index `(c, a, b)`; a bridge table `(x_id, y_id)` with `PRIMARY KEY (x_id, y_id)` and an FK on `y_id`: Seq Scan on the referencing table on PostgreSQL 14 to 17, whether the leading column is unique per row or has 3 distinct values.
  - From PostgreSQL 18, the B-tree skip scan turns the 3-distinct-values case into an Index Scan (`Index Searches: 4`). With a leading column unique per row, PostgreSQL 18 and 19 still use a Seq Scan.
  - With wide rows (index of 30 pages, heap of 909), every version plans an Index Scan on `(c, b)` that reads the whole index (29 pages) instead of the heap: no Seq Scan node, but still work that grows with the table.
  - The `bridge-table` fixture pins the rule's side of this: no finding for either FK of `xy`, though only the FK on `x_id` leads the PRIMARY KEY index.
- **Catalog lookup**: trigger 1 checks indexes on the referencing table after the full unit (file or changeset) is processed, not at the point of FK creation, so an index created later in the same unit counts. When the unit leaves the key uncovered and later units come from the same source file (the later changesets of one Liquibase changelog file), it judges the key again in the catalog once the file's last unit is replayed. The key itself is judged there: it is followed through the later `ALTER TABLE ... RENAME TO` of its table and `RENAME CONSTRAINT` of its constraint, and tested on the columns it then has, so a `RENAME COLUMN` is followed too. The rule does not fire when a usable index contains one of those columns there, nor when the key or its table is gone by then: a key a later changeset drops, with `DROP CONSTRAINT` or by dropping one of its columns, and a dropped table need no index. A key dropped with `DROP CONSTRAINT` is gone also when a later statement adds a key of the same name: that one is reported by the unit that adds it. Nor does it fire when coverage cannot be told there, the table being a partition of a parent the catalog lacks, as in the unit's own catalog. A table or column that only takes over the name the key was added under does not count: after `ALTER TABLE orders RENAME TO orders_old` and a new `orders` with an index, the key on `orders_old` is reported. So a changelog file whose first changeset adds the foreign keys and whose second adds the indexes gets no finding. An index counts when it exists after the last changeset of the key's file, whichever unit created it: units of other files that run between that file's changesets are replayed too. An index created after that, in a later file or a later changeset of another file, does not count. Files are told apart by their path as the loader gives it. A key on a temporary table is judged by its own unit alone, in any changeset: the table is gone when the unit ends. Trigger 2 uses the same end-of-file catalog and the same judgement for a key whose coverage a unit drops: the key, as the catalog after the unit holds it, is followed through the same renames, and the drop is not reported when a usable index covers the key after the file's last unit, when the key or its table is gone by then, or when coverage cannot be told there. So a changeset that drops a key's covering index is not reported when a later changeset of the same file creates a replacement, under any name, or drops the foreign key, one of its columns or the table. A replacement created in a later file does not count. The end-of-file catalog is built at most once per file, whichever trigger asks first. A key on an unseen table (§4.2) stays reported, with the note, also when a later changeset of the same file indexes its columns: replay keeps no state for an unseen table, so the end-of-file catalog has no such index (the partial-state limitation of §4.2). A `CREATE INDEX` whose name is already taken creates no index, as PostgreSQL rejects it, so it covers nothing.
- **Known limitation (end of file)**: a key the end-of-file check cannot follow is judged by the table and columns it was added with, asking only whether an index covers columns of those names on a table of that name. That is a key the adding unit itself renames away after adding it (its table, or the constraint). A table rename PostgreSQL would reject is followed like any other. For trigger 2 that means silence: when one changeset runs `DROP INDEX idx_orders_customer_id;` and a later one `ALTER TABLE orders RENAME TO customers;` while `customers` exists, the key is followed to `customers`, is not found on that table, and the drop is not reported. When later units of the file cover the key and then drop that index again, the adding unit reports the key (trigger 1) and the dropping unit reports the drop (trigger 2), two findings for one uncovered key. A later unit that drops the key's table and creates it again with a key of the same name and no index (`DROP TABLE orders; CREATE TABLE orders (...)`) also gives two findings for one key, the drop (trigger 2) and the new key (trigger 1): `DROP TABLE` does not end the followed key the way `DROP CONSTRAINT` does. Likewise, when a unit drops a key's covering index, a later unit of the file covers the key again and a third drops that index too, both dropping units report the drop (trigger 2): the file ends with the key uncovered, and each of them ended its coverage.
- **Index exclusions**: Partial indexes (with WHERE clause) and ON ONLY indexes (`only: true`) are excluded from coverage checks — partial indexes only cover a subset of rows, and ON ONLY indexes are invalid parent stubs that don't provide real FK coverage. Only B-tree and hash indexes count: GIN, GiST, BRIN and other access methods don't serve the equality lookups FK enforcement needs.
- **Partition behavior**:
  - **Partitioned parent tables**: Checks `has_indexed_fk_column` normally. A recursive index (not ON ONLY) satisfies coverage. An ON ONLY index does not.
  - **Partition children**: Checks the child's own indexes first. If none found, delegates to the parent table's indexes via `parent_table`. If the parent is not in the catalog, suppresses conservatively (common in incremental CI where the parent was created outside tracked migrations).
  - `ALTER INDEX ... ATTACH PARTITION` flips `only` to `false`, so after all children are attached, the parent index correctly satisfies FK coverage.
- **Does not fire (trigger 2) when**:
  - The foreign key is dropped in the same unit, with `DROP CONSTRAINT`, by dropping one of its columns, or with its table.
  - Another usable index contains one of the key's columns in `catalog_after`, one the unit creates included, as when the unit drops an index and creates it again, or renames it, creates a replacement and drops the renamed one.
  - The key needs no index once the unit's source file is done, as when a later changeset of a Liquibase changelog file covers it again or removes the need: after the file's last unit a usable index contains one of the key's columns, whichever unit created it, a unit of another file that runs before the file's last unit included, or the key, one of its columns or its table is dropped (see Catalog lookup). A plain SQL file is one unit, so nothing changes for it.
  - The unit adds a foreign key on the same table and columns, including one dropped and added back under its name. Trigger 1 reports it once.
  - The statement is `DROP INDEX` of the index behind a PRIMARY KEY, UNIQUE or EXCLUDE constraint, which PostgreSQL rejects. Replay keeps the index.
  - The key had no usable covering index in `catalog_before`, such as a temporary index the unit creates and drops again. The unit loses no coverage.
  - The statement that ends the key's coverage drops no covering index. That is `ALTER TABLE ... DETACH PARTITION`, which this rule does not judge (see the DETACH PARTITION known limitation below), when it follows a drop that left the key covered through the parent.
  - The dropped constraint is an EXCLUDE constraint. The catalog records no index for it, so it never counts as coverage.
- **Unseen tables** (§4.2): a foreign key added to an unseen table with `ALTER TABLE` is reported by trigger 1, as before 3.0. The catalog holds no index of an unseen table, also not one the same unit creates, so the finding says only that the linter knows of none, and ends with the unseen-table note. Trigger 2 needs the key and its indexes in the catalog and reports nothing on an unseen table.
- **Message (trigger 1)**: `Foreign key on '{table}({cols})' has no covering index. Queries joining or filtering on these columns, and referential integrity checks, cause sequential scans on the referencing table.`
- **Message (trigger 1, unseen table)**: `Foreign key on '{table}({cols})' has no covering index that the linter knows of. Queries joining ...` (same closing sentence, then the unseen-table note)
- **Message (trigger 2, DROP INDEX)**: `Dropping index '{index}' leaves foreign key '{fk}' on '{table}({cols})' without a covering index. Queries joining or filtering on these columns, and referential integrity checks, cause sequential scans on the referencing table.`
- **Message (trigger 2, DROP CONSTRAINT)**: `Dropping constraint '{constraint}' drops its index, which leaves foreign key '{fk}' on '{table}({cols})' without a covering index. Queries joining ...` (same closing sentence)
- **Message (trigger 2, DROP COLUMN)**: `Dropping column '{column}' drops index '{index}', which leaves foreign key '{fk}' on '{table}({cols})' without a covering index. Queries joining ...` (same closing sentence; `drops indexes 'a', 'b'` when it drops more than one that covered the key)
- **Known limitation**: the catalog does not record the index PostgreSQL gives each partition for an index on its partitioned parent; a partition child's key counts as covered through `parent_table` instead. `ALTER TABLE ... DETACH PARTITION` clears `parent_table`, so the catalog no longer counts the parent's index for the detached table, though PostgreSQL leaves the table its own copy (the index is detached from the parent's, not dropped; PostgreSQL documentation, not measured in `verify/`). This rule does not report `DETACH PARTITION`, nor a drop that leaves the key covered through the parent until a later `DETACH PARTITION` in the unit. After the detach, a drop of the detached table's own covering index is reported even when that copy still covers the key. Judging `DETACH PARTITION` needs the partition indexes in the catalog first (#272).
- **Accepted false negative**: an FK whose only indexed column is low-cardinality (e.g. 10 distinct values over 1M rows) produces no warning, even though the RI check still degrades to a Bitmap Heap Scan touching a large fraction of the table. This cannot be distinguished from a genuinely selective index using shape alone — the catalog has no column statistics, and requiring the covering index to also be UNIQUE does not rescue it, since the false-negative case is not unique in the referencing table either.

#### PGM502 — Table without primary key

- **Severity**: MAJOR
- **Triggers**: `CREATE TABLE` (non-temporary) with no `PRIMARY KEY` constraint, checked after the full file/changeset is processed (to allow `ALTER TABLE ... ADD PRIMARY KEY` later in the same file). An `ADD PRIMARY KEY USING INDEX` of another table's index adds no key, as PostgreSQL rejects it; one of an index the catalog does not have counts.
- **Does not fire when**:
  - The table is temporary
  - The table is a partition after the full file/changeset is processed: created with `PARTITION OF`, or attached with `ATTACH PARTITION` in the unit that creates it. A partition gets its primary key from its partitioned parent, so the finding on a parent without one, given when the parent is created, covers its partitions. This holds for a partition at any level and whatever the parent's key state, also when the history never creates the parent: replay records no `ATTACH PARTITION` to a parent the catalog does not have, so the rule reads that one from the unit's statements (the last `ATTACH PARTITION` or `DETACH PARTITION` that names the table decides). A plain table from an earlier migration that is attached now has no `CREATE TABLE` in the unit and gets no finding
  - The table was created with `PARTITION OF`, the unit detaches it again, and its parent has a primary key or is a table the history never creates: the detached table keeps its copy of the parent's key (PostgreSQL documentation, not measured in `verify/`), which the catalog does not record. Any other table the unit detaches again is an ordinary table and is reported
  - PGM503 reports the table
- **Known limitations**: for a table created with `PARTITION OF` and detached in the same unit, the parent's key state is read at the end of the unit, not at the `DETACH`. A `DETACH PARTITION` followed in the same unit by `ADD PRIMARY KEY` on the parent, or by `DROP TABLE` of the parent, leaves the detached table unreported though it has no key. So does a rename of the parent before the `DETACH PARTITION`, as the parent is looked up by the name the `CREATE TABLE` wrote. A plain table without a key that the unit creates, attaches to a parent with a primary key and detaches again is reported, though PostgreSQL gave it the parent's key at the attach and it keeps that key.
- **Message**: `Table '{table}' has no primary key.`
- **Message (table created with `PARTITION BY`)**: `Partitioned table '{table}' has no primary key. Its partitions are not reported separately.`

#### PGM503 — `UNIQUE NOT NULL` used instead of `PRIMARY KEY`

- **Severity**: INFO
- **Triggers**: `CREATE TABLE` (non-temporary) of a table that has no PK but has at least one `UNIQUE` constraint, or unique index (btree, not partial, no expressions), where all constituent columns are `NOT NULL`, checked after the full file/changeset is processed: a `UNIQUE` constraint, unique index or `NOT NULL` that a later statement of the unit adds counts, and one that a later statement of the unit drops again does not.
- **Does not fire when**:
  - The table is temporary: created with `TEMPORARY` or `TEMP`. A `CREATE TABLE pg_temp.name` without the keyword is not taken for temporary and is reported like any other table
  - The unit has no `CREATE TABLE` of the table: a table from an earlier migration that gets a `UNIQUE` constraint, a unique index or a `NOT NULL` in the unit gets no finding. A `CREATE TABLE IF NOT EXISTS` of an existing table counts as a `CREATE TABLE` of it, though it creates nothing: the table is judged as it stands after the unit and reported on that statement
  - The table is a partition and its parent has a primary key in `catalog_after`: the partition gets that key from its parent. The parent is the one named by `PARTITION OF` in the `CREATE TABLE`, also when the unit detaches the table again; for a table created without `PARTITION OF`, it is the table's `parent_table` in `catalog_after`, set by an `ATTACH PARTITION` in the unit that creates the table and cleared again by a `DETACH PARTITION`
  - The table is created with `PARTITION OF` a parent that `catalog_after` does not have under the name the `CREATE TABLE` wrote, such as one created outside the linted history: whether that parent has a key is unknown, and the rule assumes it has
- **Known limitations**: the parent of a table created with `PARTITION OF` is looked up in `catalog_after` by the name the `CREATE TABLE` wrote. When the unit renames the parent after the `CREATE TABLE`, or detaches the table and drops the parent, the catalog has no table of that name and the table is not reported, though the parent has no primary key. The table itself is looked up the same way, so a table the unit renames after its `CREATE TABLE` is not reported by this rule. PGM502 reports it instead, as a table that has no primary key (#434).
- **Partitions that are reported**: a partition whose parent `catalog_after` has, under the name the `CREATE TABLE` wrote or as the table's `parent_table`, without a primary key is reported like any other table. Unlike PGM502, which reports no partition at all, this rule reads only the direct parent's own key, and only for the cases above, so it also reports:
  - A partition of a parent that is itself a partition and gets its key from its own parent: replay records a primary key only on the table that declares it
  - A table the unit creates and attaches to a parent the catalog does not have: replay records no `ATTACH PARTITION` to such a parent, and this rule does not read the attach from the unit's statements
- **Message**: `Table '{table}' uses UNIQUE NOT NULL instead of PRIMARY KEY. Functionally equivalent but PRIMARY KEY is conventional and more explicit.`

#### PGM504 — `RENAME TABLE` on existing table

- **Severity**: MAJOR
- **Triggers**: `ALTER TABLE ... RENAME TO ...` on an existing table (§4.2).
- **Replacement detection**: Does **not** fire if, within the same migration unit, a `CREATE TABLE` with the old name appears after the rename. This is a common pattern (rename old table away, create replacement with the original name).
- **Does not fire when**:
  - The history has seen the table's name and holds no table for it (§4.2)
  - A replacement table with the old name is created in the same migration unit
  - The change creates a relation with the old name from a query (`CREATE TABLE ... AS`, `SELECT ... INTO` or `CREATE MATERIALIZED VIEW`), in the same unit: the name is then a new table's (§4.2), not an existing table's. So `ALTER TABLE orders RENAME TO orders_old; CREATE TABLE orders AS SELECT ...` on an `orders` in the history is not reported, as with a plain `CREATE TABLE orders (...)`. With `IF NOT EXISTS` on a name `catalog_before` holds a table for, the statement creates nothing and the rename is reported
- **Message**: `Renaming table '{old_name}' to '{new_name}'. Ensure all application queries, views, and functions referencing the old name are updated.`

#### PGM505 — `RENAME COLUMN` on existing table

- **Severity**: MAJOR
- **Triggers**: `ALTER TABLE ... RENAME COLUMN ... TO ...` on an existing table (§4.2). Each rename gets its own finding, also several on one table in one file.
- **Does not fire when**:
  - The history has seen the table's name and holds no table for it (§4.2)
  - The column was added by an `ALTER TABLE ... ADD COLUMN` earlier in the same migration unit and not dropped since: no deployed code uses a column before the migration that adds it has run. The column is followed through the unit's renames, so a second rename of it is not reported either, and neither is the rename that gives a new column the name of a column the unit dropped (add, backfill, drop the old column, rename). A rename before the `ADD COLUMN`, of a column of the same name on another table, or of a pre-existing column after `ADD COLUMN IF NOT EXISTS` of its name (which adds nothing) is reported.
- **Known limitations**:
  - A column added by another changed unit (an earlier file, or an earlier Liquibase changeset, of the same change) is reported when renamed, though no deployed code uses it.
  - A column added by something replay does not read as an `ADD COLUMN`, such as a `DO` block, is reported when renamed.
  - A column that one `ALTER TABLE` statement drops and adds again (`DROP COLUMN amount, ADD COLUMN amount bigint`) is reported when renamed. This holds for a pre-existing column and for a column the unit added in an earlier statement.
  - Dropping a pre-existing column, adding a column of the same name in a later statement and renaming that column is not reported: the renamed column is new, though deployed code may still use its name.
  - `ADD COLUMN IF NOT EXISTS` counts as adding the column whenever replay does not know the table has it: the table was created with `LIKE` or `INHERITS`, got the column from a `DO` block, or is an unseen table (§4.2), none of whose columns replay knows. A later rename of that column in the unit is then not reported, even though the column may be pre-existing.
  - A `ROLLBACK` in the file is not modelled, so a column added in a transaction the file rolls back counts as added, as it does in replay.
- **Message**: `Renaming column '{old_name}' to '{new_name}' on existing table '{table}' will break queries referencing the old column name.`

#### PGM506 — `CREATE UNLOGGED TABLE`

- **Severity**: INFO
- **Triggers**: `CREATE TABLE ... UNLOGGED` for any table.
- **Does not fire when**:
  - The `UNLOGGED` keyword is absent (permanent or temporary tables).
- **Message**: `CREATE UNLOGGED TABLE '{table}'. Unlogged tables are truncated on crash recovery and not replicated to standbys. Confirm this is intentional.`

#### PGM508 — Duplicate or redundant index detected (prefix of another index)

- **Severity**: MINOR
- **Triggers**: `CREATE INDEX` in the changed file where, after applying the migration (`catalog_after`), a non-unique index on a table is a column prefix of another index on the same table. Fires in three directions:
  1. The new index is an exact duplicate of an existing index (same columns, same access method, same `INCLUDE` columns in any order).
  2. The new index is redundant (its columns are a prefix of an existing index).
  3. The new index makes an existing non-unique index redundant (existing index's columns are a prefix of the new one).

  Two indexes on the same key columns whose `INCLUDE` columns differ are judged like a prefix: the one whose `INCLUDE` columns the other all has is the redundant one (`(email)` against `(email) INCLUDE (state)`, `(email) INCLUDE (state)` against `(email) INCLUDE (state, created_at)`), in either creation order, unless it is UNIQUE.
- **Does not fire when**:
  - The shorter (potentially redundant) index is a UNIQUE index — it enforces a constraint that the longer index does not.
  - Either index is a partial index (has a WHERE clause) — partial indexes serve different query patterns.
  - Either index has expression entries — expression indexes are not directly comparable by column name.
  - The indexes use different access methods (e.g., btree vs GIN) — different access methods serve fundamentally different query types.
  - A compared key column differs in sort order (`DESC`, `NULLS FIRST`, `NULLS LAST`), operator class or collation, as written. For a prefix only the shorter index's columns are compared. An order written out in full equals the default it spells (`ASC NULLS LAST`, `DESC NULLS FIRST`). An index that is the exact mirror of another (`(a DESC)` against `(a)`) is not reported either, though PostgreSQL can scan one backward in place of the other.
  - Two indexes on the same key columns each have an `INCLUDE` column the other lacks (`INCLUDE (state)` against `INCLUDE (created_at)`).
  - The shorter index has an `INCLUDE` column that the longer index has neither as a key column nor in its own `INCLUDE`.
  - At that point in the migration history, a relation in the table's schema already has the new index's name: an index on any table, a table, or an index-backed constraint. PostgreSQL creates no index, rejecting the statement or, with `IF NOT EXISTS`, skipping it with a notice, and the catalog replay creates none either. A generated name is never taken: it gets a collision suffix instead (§3.3).
  - More than one index on the table has the new index's name after the unit, so which one the statement created is unknown. The name was free just before the statement, so this takes a later statement of the unit that adds a constraint of that name to the table, which PostgreSQL rejects and the catalog replay still applies.
  - An operator class or collation is written on one index and left out on the other, also when the written one is the default.
  - The table is not in `catalog_after`, which includes every unseen table (§4.2): the catalog holds none of its indexes to compare with.
  - **Known limitation**: the INCLUDE columns of the index behind a PRIMARY KEY or UNIQUE constraint are not recorded (#360), so such an index is compared as one without them.
- **Message (exact duplicate)**: `Index '{new_idx}' on '{table}' ({cols}) is an exact duplicate of index '{existing_idx}'.`
- **Message (new is prefix)**: `Index '{shorter_idx}' on '{table}' ({shorter_cols}) is redundant — index '{longer_idx}' ({longer_cols}) covers the same prefix.`
- **Message (new makes existing redundant)**: `Index '{new_idx}' on '{table}' ({new_cols}) makes existing index '{existing_idx}' ({existing_cols}) redundant — the new index covers the same prefix.`
- **Message (same keys, new has fewer INCLUDE columns)**: `Index '{new_idx}' on '{table}' ({cols}) is redundant — index '{existing_idx}' ({cols}) INCLUDE ({existing_include}) covers the same columns.`
- **Message (same keys, new has more INCLUDE columns)**: `Index '{new_idx}' on '{table}' ({cols}) INCLUDE ({new_include}) makes existing index '{existing_idx}' ({cols}) redundant — the new index covers the same columns.` In both, an index with `INCLUDE` columns is written with its `INCLUDE (...)` clause and one without them as its key columns alone.

#### PGM509 — Mixed-case identifier or reserved word requires double-quoting

- **Severity**: INFO
- **Triggers**: Table or column names that require perpetual double-quoting. Detected in `CREATE TABLE` (table name and all column names), `ALTER TABLE ... ADD COLUMN` (column name), `RENAME TABLE` (new name), and `RENAME COLUMN` (new name). A name requires quoting if it contains uppercase characters or is a PostgreSQL reserved word.
- **Detection strategy**: `pg_query` (libpg_query) lowercases unquoted identifiers and preserves case for quoted ones. If a name contains uppercase characters, it was necessarily quoted in the DDL. If a name is a reserved word and the parse succeeded, it was necessarily quoted.
- **Reserved words**: the words PostgreSQL 19 reserves, read from `pg_get_keywords()` (catcode `R`, reserved, and `T`, reserved but usable as a function or type name) by `verify/gen-reserved-keywords.sh` into `src/rules/reserved_keywords.rs`. That list is also the union over the supported versions (#654): PostgreSQL 16 to 19 reserve the same 101 words, and 14 and 15 reserve them all except `system_user` (`verify/tests/other/pgm509_reserved_words.sql`). `system_user` is reported whatever version the migration targets. The parser is that of PostgreSQL 18 (§3.2), whose reserved words are the same 101, so an unquoted reserved word fails to parse and is reported by PGM902, also an unquoted `system_user` in a migration for PostgreSQL 14 or 15. The keywords PostgreSQL 19 adds (`ignore`, `lsn`, `repack`, `respect`, `wait`) are all unreserved: as names they need no quoting and parse, and the PostgreSQL 19 statements that use them as keywords do not parse (PGM902).
- **Does not fire when**:
  - The identifier is all-lowercase and not a PostgreSQL reserved word.
  - The identifier is a schema name or index name (only table and column names are checked).
- **Message (table)**: `Table '{name}' requires double-quoting ({reason}).`
- **Message (column)**: `Column '{col}' on table '{table}' requires double-quoting ({reason}).`
- **Message (renamed table)**: `Table '{new_name}' (renamed from '{old_name}') requires double-quoting ({reason}).`

### 4.3 Type Anti-pattern Rules (PGM1xx)

Rules derived from the [PostgreSQL "Don't Do This" wiki](https://wiki.postgresql.org/wiki/Don%27t_Do_This). These detect column type anti-patterns in `CREATE TABLE`, `ALTER TABLE ... ADD COLUMN`, and `ALTER TABLE ... ALTER COLUMN TYPE` statements.

PGM101–PGM104, PGM106, PGM108 and PGM109 share a common detection pattern: inspect `TypeName` on `ColumnDef` in `CreateTable` columns, `AddColumn` actions, and `AlterColumnType` actions.

**Type name canonicalization** (verified against `pg_query` output):

| SQL Syntax | IR `TypeName.name` | Notes |
|------------|-------------------|-------|
| `timestamp` / `timestamp without time zone` | `"timestamp"` | pg_query normalizes both |
| `timestamptz` / `timestamp with time zone` | `"timestamptz"` | |
| `char(n)` / `character(n)` | `"bpchar"` | NOT `"char"` — pg_query canonical form |
| `char` / `character` (no length) | `"bpchar"` | Implicit modifier `[1]` |
| `money` | `"money"` | |
| `serial` | `"int4"` + `nextval()` default | Parser maps and synthesizes |
| `bigserial` | `"int8"` + `nextval()` default | Parser maps and synthesizes |
| `smallserial` | `"int2"` + `nextval()` default | Parser maps and synthesizes |
| `float` / `double precision` | `"float8"` | |
| `real` | `"float4"` | |
| `varchar(n)` / `character varying(n)` | `"varchar"` | Modifiers: `[n]` |

#### PGM101 — Column uses `timestamp` without time zone

- **Severity**: MINOR
- **Triggers**: Column type with `TypeName.name == "timestamp"` in `CREATE TABLE`, `ADD COLUMN`, or `ALTER COLUMN TYPE`.
- **Message**: `Column '{col}' on '{table}' uses 'timestamp without time zone'. Use 'timestamptz' (timestamp with time zone) instead to store unambiguous points in time.`

#### PGM102 — Column uses `timestamp` or `timestamptz` with precision 0

- **Severity**: MINOR
- **Triggers**: Column type with `TypeName.name` in `("timestamp", "timestamptz")` and `TypeName.modifiers == [0]`.
- **Message**: `Column '{col}' on '{table}' uses '{type}(0)'. Precision 0 causes rounding, not truncation — a value of '23:59:59.9' rounds to the next day. Use full precision and format on output instead.`

#### PGM103 — Column uses `char(n)` type

- **Severity**: MINOR
- **Triggers**: Column type with `TypeName.name == "bpchar"` (pg_query canonical form for SQL `char`/`character`).
- **Message**: `Column '{col}' on '{table}' uses 'char({n})'. The char(n) type pads with spaces, wastes storage, and is no faster than text or varchar in PostgreSQL. Use text or varchar instead.`

#### PGM104 — Column uses the `money` type

- **Severity**: MINOR
- **Triggers**: Column type with `TypeName.name == "money"`.
- **Message**: `Column '{col}' on '{table}' uses the 'money' type. The money type depends on the lc_monetary locale setting, making it unreliable across environments. Use numeric(p,s) instead.`

#### PGM105 — Column uses `serial`/`bigserial` instead of identity column

- **Severity**: INFO
- **Triggers**: Column with `DefaultExpr::FunctionCall { name: "nextval", .. }` on an `int4`, `int8`, or `int2` typed column. (pg_query expands `serial`→`int4 + nextval()`, `bigserial`→`int8 + nextval()`.)
- **Interaction with PGM006**: Both PGM105 and PGM006 fire on `nextval()` defaults. This is intentional — PGM006 warns about the volatile default aspect, PGM105 recommends the identity column alternative. PGM006 reports an identity column added to an existing table as well, since it rewrites the table like a `serial` one.
- **Message**: `Column '{col}' on '{table}' uses a sequence default (serial/bigserial). Prefer GENERATED { ALWAYS | BY DEFAULT } AS IDENTITY for new tables (PostgreSQL 10+). Identity columns have better ownership semantics and are the SQL standard approach.`

#### PGM106 — Column uses `json` type instead of `jsonb`

- **Severity**: MINOR
- **Triggers**: Column type with `TypeName.name == "json"` in `CREATE TABLE`, `ADD COLUMN`, or `ALTER COLUMN TYPE`.
- **Message**: `Column '{col}' on '{table}' uses 'json'. Use 'jsonb' instead — it's faster, smaller, indexable, and supports containment operators. Only use 'json' if you need to preserve exact text representation or key order.`

#### PGM107 — Primary key column uses `integer` or `smallint` instead of `bigint`

- **Severity**: MAJOR
- **Triggers**: A primary key of exactly one column, where that column has `TypeName.name` in `("int4", "int2")` (`integer`, `smallint`, or their aliases) and PostgreSQL fills it from a sequence. A column is filled from a sequence when it is
  - declared `serial` or `smallserial` (the parser gives it a `nextval()` default),
  - an identity column (`GENERATED { ALWAYS | BY DEFAULT } AS IDENTITY`), or
  - a column whose default is a call of `nextval` (`DEFAULT nextval('orders_id_seq')`, with or without a `::regclass` cast or a schema before `nextval`).

  Detected in:
  - `CREATE TABLE` (inline `PRIMARY KEY` or a table-level `PRIMARY KEY (col)` constraint), whose own column definitions give the type, the default and the identity clause.
  - `ALTER TABLE ... ADD PRIMARY KEY (col)`, which reads the column from the table as it stands just before the statement (`catalog_before` with the earlier statements of the unit replayed on top), so a column added, retyped, or given or stripped of a default earlier in the unit counts as that leaves it. A column the table does not hold then and the statement itself adds (`ADD COLUMN id serial PRIMARY KEY`, `ADD COLUMN id serial, ADD PRIMARY KEY (id)`) is read from that `ADD COLUMN`. The statement's own `ALTER COLUMN ... TYPE`, `SET DEFAULT` and `DROP DEFAULT` of the column then apply, wherever in the statement the key is written: PostgreSQL changes the columns before it builds the statement's constraints.
  - `ADD PRIMARY KEY USING INDEX`, where the key column is the only column of the referenced index as it stands just before the statement.
- **Does not fire when**:
  - No sequence fills the column: `id integer PRIMARY KEY`, a constant or other default, a column generated from an expression. Such a key takes its values from elsewhere (a tenant id, a hand-numbered lookup table, another table's key) and does not run out by itself.
  - The primary key has two or more columns (see Known limitations). `INCLUDE` columns do not count as key columns.
  - The column type is `int8` / `bigint` (`bigserial` included)
  - The column is not the primary key: a `serial` column beside a key on another column, or under a `UNIQUE` constraint
  - `ALTER TABLE ... ADD PRIMARY KEY` on a table not in the catalog just before the statement, which includes every unseen table (§4.2), unless the statement itself adds the column. That case is reported from the statement alone, without the unseen-table note, as the rule does not report the statement for its table being an existing one.
  - `ADD COLUMN IF NOT EXISTS id ... PRIMARY KEY` on a table that holds `id` just before the statement, when the held column is not an `integer` or `smallint` column that a sequence fills. The held column decides, not the definition the statement writes: the statement is reported when the held column is one, also when it writes `id bigint`. A held column the statement also drops (`DROP COLUMN id, ADD COLUMN id serial PRIMARY KEY`) does not count, and the added definition is read.
  - `ADD PRIMARY KEY USING INDEX` names an index that is missing just before the statement. The column of another table's index of that name in the table's schema is read as the table's own, though PostgreSQL rejects the statement.
- **Known limitations**: cases where the key can run out and nothing is reported.
  - A primary key of several columns with an `integer` or `smallint` member that a sequence fills, such as `PRIMARY KEY (id, created_at)` with `id serial`. A partitioned table forces this shape, as its primary key must include the partition key. The sequence runs out there as it does under a single-column key.
  - `ALTER COLUMN ... ADD GENERATED ... AS IDENTITY` is not modelled, so a column made an identity column that way (as `pg_dump` writes it, and Liquibase's `addAutoIncrement`) is not known to be one. `DROP IDENTITY` is not modelled either, so a column created as an identity column stays one.
  - A sequence attached after the key exists: `ALTER COLUMN id SET DEFAULT nextval(...)` on a column that is already the primary key. The order `pg_dump` writes, the default first and the key after it, is reported.
  - A default that is not a plain call of `nextval`, such as `(nextval('s'))::integer` or a function that calls `nextval` itself.
  - `serial4` and `serial2`, which the parser does not read as serial types (#392).
  - A table whose columns the statement does not write out: `CREATE TABLE ... (LIKE ...)` with a primary key over a copied column.
- **Message**: `Primary key column '{col}' on '{table}' uses {type}. Consider using bigint to avoid exhausting the integer range on high-write tables.`

#### PGM108 — Column uses `varchar(n)` instead of `text`

- **Severity**: INFO
- **Enabled by default**: no. Opt-in: runs only when listed in `[rules] enabled` (`RuleId::default_enabled`).
- **Triggers**: Column type with `TypeName.name == "varchar"` and non-empty `TypeName.modifiers` (i.e., `varchar(n)` with a length) in `CREATE TABLE`, `ADD COLUMN`, or `ALTER COLUMN TYPE`. Bare `varchar` without a length is not flagged.
- **Message**: `Column '{col}' on '{table}' uses varchar({n}). Prefer text — varchar(n) has no performance benefit in PostgreSQL and adds an artificial limit that may require future schema changes.`

#### PGM109 — Column uses floating-point type instead of `numeric`

- **Severity**: MINOR
- **Triggers**: Column type with `TypeName.name` in `("float4", "float8")` in `CREATE TABLE`, `ADD COLUMN`, or `ALTER COLUMN TYPE`.
- **Message**: `Column '{col}' on '{table}' uses '{type}'. Floating-point types have precision issues (0.1 + 0.2 ≠ 0.3). Use numeric for exact values.`

#### Deferred "Don't Do This" Rules

The following rules are specified but deferred. Rule IDs are assigned only when a rule is promoted to implementation.

- Don't use `INHERITS` for partitioning (MINOR). Requires IR extension to detect `CREATE TABLE ... INHERITS`.

### 4.4 Meta-behavior Rules (PGM9xx)

Rules about the linter's own reading of a migration, not about what its SQL does.

#### PGM902 — Statement fails to parse

- **Severity**: CRITICAL
- **Triggers**: a statement of a changed file that the parser rejects (§3.2, "Statement-level parsing"). One finding per statement, on the statement's lines: its first token through its semicolon. The other statements of the file are linted and replayed as usual. A statement with a real syntax error is one PostgreSQL rejects too, so the migration fails when it runs; a statement with a placeholder (below) may be valid once the placeholder is replaced.
- **Does not fire when**:
  - The statement parses, whatever it is. A `DO` block parses, though the linter does not read its body.
  - The file is not among the changed files. A statement of such a file that fails to parse gives a warning on stderr (§8), so that a file merged long ago does not fail every later run.
- **Effect on the rest of the run**: the statement is not linted by any other rule and is not replayed (§3.3), so the statements and migrations after it are linted as if it changed nothing. When it is a `CREATE TABLE`, later statements on that table are judged as statements on a table the linter has not seen created, and get existing-table findings with the unseen-table note. Fix or suppress the PGM902 finding first: the findings after it are judged without the statement. It counts as a statement of its file for `transaction_mode = "one_query_per_file"` (§6).
- **Placeholders**: when the text of the failed statement holds `${`...`}` or `{{`...`}}` closed on the same line, the message names the first such placeholder and says what to do. The finding stays CRITICAL: the linter reads the text before the placeholder is replaced (a Liquibase changelog property whose value is given at deploy time, an environment or template placeholder in a plain SQL file), so it cannot lint the statement or replay it. A Liquibase property defined in a `<property>` tag of the changelog is resolved before the linter reads the SQL, and such a statement parses. A placeholder in a statement that parses, for example inside a string, is not reported.
- **A file that cannot be split**: a source the scanner rejects (§3.2) is one finding with a message of its own that quotes the scanner's error, from the file's first line that is neither blank nor a comment to its last line. None of its statements is linted or replayed. A placeholder in such a file is not named.
- **Like any other finding**: it is suppressed by a suppression comment (§5), disabled with `rules.disabled`, grouped (§7.3), counted for `--fail-on` and written by every reporter. A next-statement comment goes above the first line of the statement, and for a file that cannot be split above its first line that is neither blank nor a comment, so `-- pgm-lint:suppress PGM902` at the top of such a file suppresses its finding; `suppress-file` works in both cases. A suppressed or disabled finding does not make the statement linted or replayed.
- **Liquibase**: the SQL of a changeset is parsed the same way, and the finding is on the line the statement maps to (§9): with the bridge, the changeset's line plus the statement's line in the generated SQL; with `update-sql`, the statement's line in the changeset's SQL.
- **Known limitation**: §3.2 lists the limitations of statement-level parsing (`psql` meta-commands, `COPY ... FROM stdin` data, `BEGIN ATOMIC` bodies, the bound of 256 pieces, newer syntax).
- **Known limitation**: with `output.group_threshold` or more PGM902 findings in a file, the grouped entry (§7.3) shows only its first finding's message in the text report, so only the first parser error and, when that statement has one, only its placeholder. The other statements are listed by line.
- **Message**: `Statement fails to parse: {parser error}. It is not linted, and the statements and migrations after it are linted as if it changed nothing. The parser is that of PostgreSQL 18; --explain PGM902 lists the causes.`
- **Message (placeholder)**: `Statement holds the unresolved placeholder '{placeholder}' and fails to parse: {parser error}. The linter reads the text before the placeholder is replaced, so it cannot lint the statement, and the statements and migrations after it are linted as if it changed nothing. Define the value where the linter can see it (for Liquibase, a <property> tag in the changelog), or suppress PGM902 on this statement.`
- **Message (file that cannot be split)**: `This migration cannot be split into statements: {scanner error}. None of its statements is linted, and the migrations after it are linted as if it changed nothing. The parser is that of PostgreSQL 18; --explain PGM902 lists the causes.`

### 4.5 `--explain PGMnnn`

Prints a detailed explanation of the rule: what it detects, why it's dangerous, concrete examples of the failure mode, and how to fix it. The header lines (rule, severity, enabled by default, description) are followed by the rule's `src/rules/docs/pgmXXX.md` printed verbatim as CommonMark. Exits 0. No file scanning.

A rule ID is read without regard to ASCII letter case wherever one is given: `--explain pgm001`, the `[rules]` lists in the configuration file, and suppression comments (`suppress` and `suppress-file`, SQL and XML form). That holds for the ID of a removed rule too (§4.1). Output always shows the upper-case form: findings, `--list-rules`, the `Rule:` line of `--explain`, and the removed-rule warning and error. An ID that names no rule in any letter case is handled as before, and its message shows the ID as it was written: `--explain pgm999` exits 2 with `Error: Unknown rule: pgm999`, and in `[rules]` the config error is the TOML location of the list followed by `unknown rule ID 'pgm999'`.

### 4.6 `--list-rules [enabled|disabled]`

Lists every rule with its ID, default severity, and enabled-by-default status, one per line. Omit the filter to list all rules; `enabled`/`disabled` narrow the listing to rules matching that `default_enabled()` state. Exits 0. An unrecognized filter value is a CLI parse error (exit 2). No file scanning.

---

## 5. Suppression

### 5.1 Inline comment suppression

**Next-statement scope:**

```sql
-- pgm-lint:suppress PGM001
CREATE INDEX idx_foo ON bar (col);
```

**File-level scope:**

```sql
-- pgm-lint:suppress-file PGM001
```

File-level suppression applies to the whole file wherever the comment stands, also after the statements it suppresses (`parse_suppressions` scans every line). The top of the file is the recommended place.

A directive is a whole-line `--` comment (or a single-line `<!-- ... -->` comment in XML, or a whole-line `#` comment in a file named `.yaml` or `.yml`) that starts with exactly `pgm-lint:suppress` or `pgm-lint:suppress-file`, followed by rule IDs separated by commas. The following are not directives, and suppress nothing:

- A comment after a statement on the same line (`CREATE INDEX ...; -- pgm-lint:suppress PGM001`).
- A `/* pgm-lint:suppress PGM001 */` block comment.
- A space after the colon (`-- pgm-lint: suppress PGM001`).
- An uppercase directive (`-- PGM-LINT:SUPPRESS PGM001`). Only the rule IDs are read in any letter case: `-- pgm-lint:suppress pgm001` suppresses PGM001.
- Text after a rule ID. `-- pgm-lint:suppress PGM001 small table` is read as the unknown rule `PGM001 small table`: it is ignored with a warning on stderr, and PGM001 is still reported. Write the reason in a comment line of its own. A comment line between the directive and the statement is fine.

Multiple rules in one comment: `-- pgm-lint:suppress PGM001,PGM501`

In a Liquibase XML changelog the scope of `pgm-lint:suppress` is the changeset, not one statement. A changeset's findings are numbered from its `<changeSet>` line by the SQL statements Liquibase generates, which are not lines of the XML, so a directive cannot pick one of them. A directive whose next non-comment line is the `<changeSet>` line, or any line of the changeset through its `</changeSet>` line, covers every finding of that changeset and none of another changeset. Comments between the directive and that line are skipped, multi-line XML comments included. This needs the changeset's line, which only the bridge strategy reports: with `update-sql`, use `pgm-lint:suppress-file`. The bridge reports the first line of the file that contains `id="<changeset id>"`; when the `<changeSet` tag is wrapped and that line is a later line of the tag, the scope is still the whole changeset. Known limit: the bridge does not find an `id` written with single quotes or with spaces around `=`, reports line 1 for that changeset, and a `pgm-lint:suppress` directive then does not cover it.

In a Liquibase formatted SQL, YAML or JSON changelog the lines of findings are lines of the file (§9), so the scope of `pgm-lint:suppress` is the finding on the line the directive targets, as in a plain SQL file, with one addition: a directive that targets the line the changeset opens on covers every finding of that changeset and none of another.

- Formatted SQL: a directive targets the next line that is neither blank nor a comment, as in a plain SQL file, so a directive directly above a statement covers that statement. In a file whose first non-blank line is the `--liquibase formatted sql` header, the first `--changeset` line passed over on the way is a second target, and a unit that opens on it is covered whole. A directive directly above a `--changeset` line therefore covers the changeset when the bridge reports the changeset's line, and otherwise (the file linted as plain SQL, `update-sql`, an older bridge JAR) targets the line of the next statement alone, as before `--changeset` lines were read. `--comment`, `--preconditions`, `--rollback` and other comment lines between a directive and its target are passed over, as are blank lines.
- YAML: a directive is a `#` comment, and `#` comments are passed over on the way to the target. A `#` directive targets the next line that is neither blank nor a comment and every line of the YAML node that line opens: the lines after it down to the next non-blank, non-comment line that is indented no deeper. When the target is a key and not a sequence item, `- ` items at the key's own indentation belong to its value (`changes:` followed by `- createIndex:` in the same column) and do not end the node. Directly above the `- changeSet:` line it covers the changeset; directly above a change (`- createIndex:`, `- sql:`) it covers every statement of that change, on whichever of the change's lines they are reported (§9); directly above an inner key it covers the lines of that key's value. One statement of a `sql` change that holds several is covered by a `-- pgm-lint:suppress` SQL comment above it inside the scalar.
- JSON has no comments, so a JSON changelog holds no directive.

A directive reaches its target over blank lines and the comment lines named above (`--` lines, single-line or multi-line `<!-- ... -->` comments, `#` lines in YAML); a line that holds a `/* ... */` comment is not one of them and is itself the target. So a directive that stands after the last statement of a changeset (above its `--rollback` lines, or a `#` comment before the next `- changeSet:`) targets the next changeset and covers it.

This needs the changeset's line and file lines for the statements, which the bridge JAR of v3.0.0 or later reports. The two kinds of target that only these formats have, a `--changeset` line and the lines of the YAML node under a `#` directive, are read only for a unit whose scope is `StatementOrChangeset`. With an older bridge JAR and with `update-sql` the unit's line is 1, its scope is `Statement`, and a directive has exactly the targets it had before 1.77: the next non-blank, non-comment line for a `--` or `<!-- -->` directive, none for a `#` directive. The lines of such a unit's findings are counted from its changeset (§9), so a match with a target is accidental and only `pgm-lint:suppress-file` works. The scope is decided by the unit's line: `StatementOrChangeset` when it is a `--changeset` line of a formatted SQL changelog or starts, after an optional `- `, with a `changeSet` key (`- changeSet:`, `changeSet:`, `"changeSet": {`), `Changeset` for an XML `<changeSet>`, `Statement` otherwise. A YAML changeset written wholly in flow style (`- {changeSet: {...}}`) does not start with the key, so its unit has `Statement` scope and a `#` directive above it covers nothing; its lines are still those of the file (§9).

Suppressions apply before grouping (§7.3). A next-statement suppression removes that one statement from its group and from the count that decides whether the rule's findings are grouped; a file-level suppression removes the whole group.

Suppressions apply after every rule has run, so suppressing one rule's findings never changes what another rule reports.

---

## 6. Configuration

File: `pg-migration-lint.toml` in the working directory, or the path given with `--config`.

Relative paths in the file (`migrations.paths`, `liquibase.bridge_jar_path`, `liquibase.properties_file`, `liquibase.search_paths`, `output.dir`, and a `liquibase.binary_path` with more than one path component) are resolved against the directory of the config file, not the working directory (`Config::resolve_paths`). A bare `liquibase.binary_path` such as `liquibase` is looked up on `$PATH`. Absolute paths are left unchanged.

The path of the bridge JAR is the first of: `liquibase.bridge_jar_path` when the config file has the key, also when its value equals the default; the value of the environment variable `PG_MIGRATION_LINT_BRIDGE_JAR` when it is set and not empty, used as written and not resolved against the config file's directory; the default `tools/liquibase-bridge.jar`. The same holds without a config file, where only the variable and the default apply. The GitHub Action sets the variable when it installs the JAR (§10). `--validate-config` prints the path with what set it, `bridge JAR: found ({path}; {source})` or `bridge JAR: NOT found ({path}; {source})`, where `{source}` is `set by liquibase.bridge_jar_path`, `set by the environment variable PG_MIGRATION_LINT_BRIDGE_JAR` or `the default`; under `[liquibase] strategy = "bridge"` a missing JAR is the error `bridge JAR not found: {path} ({source})`. `--explain-config liquibase` describes the same order.

A section or key that the file format does not have is a config error (exit 2). The message names each unknown key with its line and its section, in the order they appear in the file, and lists the keys that section accepts. When another section has the key, the message names that section (`'fail_on' is a key of [cli]`), also for a key written outside any section. An unknown array of tables is reported as an unknown section, `[[name]]`. One message follows `Invalid configuration:` on the same line; several are printed one to a line below it.

`migrations.include` and `migrations.exclude` were removed in 3.0. Both were read and documented in 2.x and never applied: the SQL loader takes every `*.sql` file under `paths`. A configuration that still has one under `[migrations]` is a config error (exit 2), also under `--validate-config`. It is reported with the unknown sections and keys, in the same run and on its own line, with its own message in place of the unknown-key one: `line 4: migrations.include was removed in 3.0. It never had any effect; delete it from the configuration file`. Neither key is listed among the valid keys of `[migrations]` or named by the pointer to another section, and `include` or `exclude` in any other place is an unknown key like any other. An exclusion that works is tracked in [#527](https://github.com/robert-sjoblom/pg-migration-lint/issues/527).

`migrations.transaction_mode` says how the migration runner sends a plain SQL file to PostgreSQL, which decides the transaction each statement runs in (`input::TransactionMode`; the transaction windows of PGM003 and PGM024 are built from it):

- `"one_query_per_file"`: the runner opens no transaction and sends the file as one query. golang-migrate does this unless `x-multi-statement` is on. PostgreSQL runs a file of one statement outside a transaction block, and a file of two or more statements inside one.
- `"one_statement_at_a_time"`: the runner opens no transaction and sends each statement on its own. golang-migrate does this with `x-multi-statement=true`. Each statement is a transaction of its own unless the file opens one with `BEGIN`.
- `"one_transaction_per_file"`: the runner opens a transaction and runs the file in it. golang-migrate never does.

The default, when the key or the whole `[migrations]` section is absent, is `"one_query_per_file"`: golang-migrate as it ships. Where it is wrong for the runner, the result is a PGM003 finding whose message names the line to add, not a missed one, except for a runner that wraps each file in a transaction, which sets `"one_transaction_per_file"`. Any other value is a config error (exit 2): `unknown migrations.transaction_mode '{value}'. Valid values: one_query_per_file, one_statement_at_a_time, one_transaction_per_file`. A value that is not a string, such as `transaction_mode = true`, gets the same message with the value as TOML writes it (`'true'`). Under `strategy = "liquibase"` the key is validated and otherwise not read: the bridge gives the setting per changeset (`runInTransaction`), and the `update-sql` loader treats every changeset as run in a transaction.

`migrations.run_in_transaction` was removed in 3.0 and `transaction_mode` replaces it. It is not mapped, because `true` was written both for a runner that wraps each file in a transaction and for golang-migrate, which does not. A configuration that still has the key is a config error (exit 2), reported like `include` and `exclude` above, with a message that depends on the other keys of `[migrations]` and on the value written. The first of these that applies:

- `strategy = "liquibase"` is written, whatever the value: `line 4: migrations.run_in_transaction was removed in 3.0. It was never read under strategy = "liquibase", where the bridge gives the setting per changeset; delete this line`
- `transaction_mode` is written too, whatever the value: `line 4: migrations.run_in_transaction was removed in 3.0. Delete this line; transaction_mode is already set`
- `true`: `line 4: migrations.run_in_transaction was removed in 3.0. If the runner really wraps each file in a transaction, write transaction_mode = "one_transaction_per_file" in its place. golang-migrate does not: for it delete this line, as the default, transaction_mode = "one_query_per_file", is what it does unless x-multi-statement is on, or write transaction_mode = "one_statement_at_a_time" in its place with x-multi-statement=true`
- `false`: `line 4: migrations.run_in_transaction was removed in 3.0. With golang-migrate and x-multi-statement=true, or any runner that sends each statement on its own, write transaction_mode = "one_statement_at_a_time" in its place, which is the same behaviour. With golang-migrate without it, delete this line: the default, transaction_mode = "one_query_per_file", accepts a CONCURRENTLY statement in a file of its own`
- A value that is not a boolean: `line 4: migrations.run_in_transaction was removed in 3.0. Write transaction_mode in its place, with one of: one_query_per_file, one_statement_at_a_time, one_transaction_per_file`

Every error from loading the config file (unreadable file, TOML syntax, unknown section or key, invalid value) is printed as `Error: Failed to load configuration from {path}: {cause}`, where `{path}` is the `--config` value as given, or `pg-migration-lint.toml` for the default lookup. The exception is a `--config` path that does not exist, which is reported as `Error: Config file not found: {path}`.

```text
Error: Failed to load configuration from ci/pg-migration-lint.toml: Invalid configuration:
line 6: unknown key 'disable' in [rules]. Valid keys: disabled, enabled
line 9: unknown section [bogus]. Valid sections: [migrations], [liquibase], [output], [cli], [rules]
```

```toml
[migrations]
# Ordered list of migration source directories/files
paths = ["db/migrations", "db/changelog.xml"]

# Ordering strategy: "liquibase" | "filename_lexicographic"
# Any other value is a config error (exit 2). The same holds for the
# [liquibase] strategy below.
strategy = "liquibase"

# Default schema for unqualified table names (default: "public").
# Unqualified names resolve to the schema <default_schema> for catalog lookups.
default_schema = "public"

# How the runner sends a plain SQL file to PostgreSQL:
# "one_query_per_file" | "one_statement_at_a_time" | "one_transaction_per_file"
# (default: "one_query_per_file"). Not read under strategy = "liquibase".
transaction_mode = "one_query_per_file"

[liquibase]
# Path to liquibase-bridge.jar (preferred; enables exact changeset-to-SQL mapping).
# Without the key: $PG_MIGRATION_LINT_BRIDGE_JAR when set, else this default.
bridge_jar_path = "tools/liquibase-bridge.jar"

# Path to liquibase binary (secondary; enables update-sql pre-processing)
binary_path = "/usr/local/bin/liquibase"

# Liquibase properties file (for update-sql connection info, secondary strategy only)
properties_file = "liquibase.properties"

# Resource roots for includes written relative to the classpath (§2.2).
# Default: [] (the directory of each master changelog)
search_paths = ["src/main/resources"]

# Strategy order: "bridge" → "update-sql"
strategy = "auto"

[rules]
# Rule IDs to disable globally. Findings from disabled rules are not emitted.
# Invalid rule IDs cause a config-load error (exit 2). The ID of a removed
# rule (PGM012, PGM023, PGM025, PGM026, PGM027, PGM202, PGM204, PGM301, PGM303, PGM507 and PGM901, removed in 3.0) is ignored, here and in enabled, with one
# warning on stderr per list that names it.
# Rule IDs in `disabled` and `enabled` are read in any letter case (§4.5).
disabled = []

# Rule IDs to force-enable, overriding a rule's default-enabled state.
# Some rules are opt-in and only run when listed here (PGM108, PGM401, PGM402
# and PGM403 today) -- run `--list-rules disabled` to list them.
# Listing the same rule in both `enabled` and `disabled` is a config error.
enabled = []

[output]
# Formats to produce: "sarif", "text", in any letter case.
# Any other name is a config error (exit 2), as is any other --format value.
# --format takes one format.
# Default: ["text"], which prints the findings on stdout and writes no file.
formats = ["sarif", "text"]

# Directory of the SARIF report. Default: "build/reports/migration-lint"
dir = "build/reports/migration-lint"

# Group repeated findings (§7.3): once one rule reports at least this many
# findings at one severity in one file, report them as one finding.
# 1 = one finding per rule, severity and file; 0 = never group. Default: 5.
group_threshold = 5

[cli]
# Exit code threshold: "critical", "major", "minor", "info", "none"
# Tool returns non-zero if any finding meets or exceeds this severity
fail_on = "critical"
```

**Exit code threshold**: `cli.fail_on` and `--fail-on` take `critical`, `major`, `minor`, `info` or `none`, read in any letter case. A run exits 1 when a finding has that severity or a higher one, and `none` never exits 1. `--fail-on` overrides `cli.fail_on`.

Any other value is an error (exit 2) before anything is linted, and its message names the valid values and says where the value was written, `in cli.fail_on` or `for --fail-on`. The value in `cli.fail_on` is a config error, so every command that loads the config file rejects it. `github-review` rejects a bad `--fail-on` before it calls the GitHub API; it loads the config file after fetching the pull request, so a bad `cli.fail_on` is reported then, before linting.

`blocker` was a value in 2.x and was removed in 3.0 with the severity (§4.1). It was accepted and could never fail a run, so it behaved as `none` without saying so. The message for it says that:

- `Invalid configuration: the severity 'blocker' in cli.fail_on was removed in 3.0. No finding ever had it, so it never failed a run; write none to keep that. Valid values: critical, major, minor, info, none`
- `the severity 'blocker' for --fail-on was removed in 3.0. No finding ever had it, so it never failed a run; write none to keep that. Valid values: critical, major, minor, info, none`
- Any other unknown value: `unknown severity 'sometimes' for --fail-on. Valid values: critical, major, minor, info, none`

---

## 7. Output Formats

The formats are `sarif` and `text`, read in any letter case. Any other name in `output.formats` or as `--format` is an error (exit 2) before anything is linted, and its message names the valid formats. The name in `output.formats` is a config error, so every command that loads the config file rejects it; `--format` takes one format, so a comma-separated list is an unknown name too. The `sonarqube` format was removed in 3.0, and the message for that name says so and names the remaining formats. Both messages say where the name was written, `in output.formats` or `for --format`, and the one for a `--format` value with a comma in it adds that several formats go in the config file.

The default is `formats = ["text"]`: a run with no `--format` and no `output.formats` prints the findings on stdout (§7.2) and writes no file (3.0; the default was `["sarif"]`). The formats of a run are the one `--format` names, or else `output.formats`. `text` always goes to stdout and never to a file. `sarif` writes `findings.sarif` in `output.dir`, creating the directory, and the run then prints `pg-migration-lint: wrote <path>` on stderr, one line per file written, before its count of findings. A relative `<path>` is printed without a leading `./`. `output.dir` is not created by a run that writes no report. A run in `--changed-files` mode that selects nothing still writes the SARIF report it was asked for, with no results.

`output.formats` and `--format` apply to the plain lint run only. `github-review` has no `--format` and does not act on `output.formats`, though an unknown name in it is still a config error there: every run of it writes the SARIF report to `output.dir` and prints the same `wrote` line, and it prints no text report, as its findings go to the pull request.

`--format` is checked by lint runs and by `--validate-config`. `--list-rules`, `--explain` and `--explain-config` ignore the flag, whatever its value. Names are matched in any letter case but are not trimmed, so `" sarif"` is an unknown name.

### 7.1 SARIF

Standard SARIF 2.1.0 schema. Upload to GitHub via `github/codeql-action/upload-sarif@v4`. This produces inline PR annotations with no API integration needed.

`artifactLocation.uri` is the finding's report path (§7.4) as a URI reference: forward slashes, and every character RFC 3986 does not allow in a path segment percent-encoded as UTF-8 (`db/my migrations/003 no#pk.sql` becomes `db/my%20migrations/003%20no%23pk.sql`). A path that is still absolute, a file outside the working directory, becomes a `file:///` URI.

A grouped finding (§7.3) is one result. Its `locations` hold one location per finding, lowest line first, and each location carries that finding's own `message`. GitHub Code Scanning shows only the first location, so the result message is the first finding's message followed by the other lines (§7.3), for example `Also at lines 2, 3.` GitHub rejects an upload in which one result has more than 1,000 locations, so a group of more than 1,000 findings becomes one result per 1,000 findings, each built the same way.

### 7.2 Text

Human-readable, printed on stdout. This is the default format of a plain lint run; `github-review` never prints it (§7). Findings are separated by a blank line, and a run with no findings prints nothing on stdout. The counts and every warning go to stderr.

```
CRITICAL PGM001 db/migrations/V042__add_order_index.sql:3
  CREATE INDEX on existing table 'orders' should use CONCURRENTLY.

MAJOR PGM501 db/migrations/V042__add_order_index.sql:7
  Foreign key on 'order_items(order_id)' has no covering index.
```

A grouped finding (§7.3) is reported at its lowest line, with one more line naming the other lines (§7.3):

```
MINOR PGM401 db/migrations/V043__drop_reports.sql:1
  DROP TABLE 'report_a' without IF EXISTS will fail if the table does not exist.
  Also at lines 2, 3.
```

### 7.3 Grouped findings

When one rule fires many times in one file (for example 192 `DROP TABLE` statements without `IF EXISTS`, each a PGM401 finding), the tool reports one finding for them that lists every location.

- **When**: once a rule reports at least `output.group_threshold` findings at the same severity in one file (default 5). Findings at different severities group separately, so a group never changes a finding's severity: a rule that reports some statements at a lower severity (PGM006, PGM007, PGM020, PGM024) forms one group per severity. Findings with the unseen-table note (§4.2) and findings without it group separately too, and each kind is counted against the threshold on its own. A reporter that shows only the group's first message then never drops the note from findings that have it, and never shows it for a table in the history. Five PGM001 findings in a file, one on a table in the history and four on unseen tables, are therefore five findings at the default threshold. `group_threshold = 1` makes one finding per rule, severity and file, or two when the file has findings with and without the unseen-table note; `group_threshold = 0` turns grouping off.
- **Order**: suppression comments (§5) and per-unit dedup apply first, so a suppressed statement is never a member and does not count toward the threshold. Grouping runs once over every changed unit's findings, so the findings of one file group together even when the file holds several units (Liquibase changesets).
- **Shape**: the group's lowest-line finding is its primary location, with that finding's message. The other findings are its additional locations, ordered by line, each with the message the rule gave it. A rule that fires per column (PGM101, PGM105, PGM108) can put several findings on one statement, so several locations can share a line. The group takes the place of the first of its findings in the output order; other findings keep their order.
- **Naming the other lines**: where a reporter shows one location per finding (text, the SARIF result message, `github-review`), it follows the message with the start lines of the group's other locations, each named once and leaving out the line the finding is shown at: `Also at lines 15, 22.` When the group has more findings than the lines named, the sentence counts them: `Also at lines 15, 22 (5 more findings).`, or `Also 2 more findings at this line.` when they all share the shown line.
- **Counting**: a group is one finding everywhere findings are counted: the `pg-migration-lint: N finding(s)` summary, the `github-review` severity table and `findings-count` output. `--fail-on` compares each finding's severity with the threshold, and a group keeps the severity of its members, so grouping never changes the exit code.
- **Reporters**: SARIF (§7.1) and text (§7.2) as described above. `github-review` posts one inline comment for the group, anchored at its lowest-line location that lies in the pull request's diff. The comment shows that location's message and names the other lines, earlier ones included, in a second paragraph. In a modified file the group's lowest line can be old code outside the diff while a later member is new, so only a group with no location in the diff is listed in the summary comment ("outside this pull request's diff"), with the other lines named after its message.
- **Single-file changelogs**: Code Scanning tracks an alert by its primary location. When one file keeps growing (a single-file Liquibase changelog, or a long-lived file edited in place), a new violation of a rule that already has a group in that file joins the existing group instead of showing up as a new alert. Such layouts may want `group_threshold = 0`.

### 7.4 Report paths

Every reporter names a finding's file by the same path, worked out once before the reports are written:

1. `./` components are dropped, so the default config lookup (paths resolved against `.`) gives `db/migrations/V001.sql`, not `./db/migrations/V001.sql`. A `..` component is removed together with the directory before it, so `--config ci/pg-migration-lint.toml` with `paths = ["../db/migrations"]` gives `db/migrations/V001.sql`, not `ci/../db/migrations/V001.sql`. This works on the text of the path alone: the filesystem is not read, so a symlinked directory before a `..` is not resolved.
2. An absolute path under the working directory becomes relative to it, so `--config /abs/repo/pg-migration-lint.toml` gives the same paths as `--config pg-migration-lint.toml` run from `/abs/repo`. A file outside the working directory keeps its absolute path, and a relative path is never resolved against the working directory: one that climbs above it keeps its leading `..` components (`../shared/V001.sql` stays).
3. `[output] strip_prefix`, when set, is removed from the front of that path. It matches whole path components (`db` matches `db/x.sql`, not `database/x.sql`), with or without a trailing `/` or a leading `./`. An absolute `strip_prefix` is matched against the absolute path from before step 2. A path that does not start with it is left alone.

Changed-file matching (`--changed-files`) and `github-review` comment placement use the migration's own path, before any of these steps.

### 7.5 Pull request comments (`github-review`)

`github-review` runs on every push to a pull request, so a run reconciles the comments of earlier runs with its findings. It does not delete and repost them.

**Which comments are the tool's own.** A comment is the tool's own by the shape of its body alone, not by its author, so a changed token or identity does not matter. The body, without whitespace at either end, has to start the way the tool's bodies start and end with the tool's hidden marker:

- an inline comment is a top-level review comment that starts with `**error** `, `**warning** ` or `**note** ` and ends with `<!-- pg-migration-lint:inline scope={scope} key={key} -->`, where `{scope}` is a scope token (below) and `{key}` is one or more ASCII letters, digits and `-`. It may also end with `<!-- pg-migration-lint:inline key={key} -->` or `<!-- pg-migration-lint:inline -->`, the markers from before scopes and before keys, which no version writes any more;
- the summary comment is an issue comment whose first line is `## pg-migration-lint`, alone or followed by `` (`{scope name}`) ``, and that ends with `<!-- pg-migration-lint:summary scope={scope} -->`, or with `<!-- pg-migration-lint:summary -->`, the marker from before scopes.

Every other comment is left untouched, whatever it contains: a reply in a thread, a quoted copy (it starts with `> `), a comment with text after the marker or before the badge, and a marker in a form this version does not know, such as one with another attribute, with the attributes in another order, with a scope and no key, or with a scope or key of another shape, which a later version may have written. A comment that someone copies verbatim, unquoted and whole, as a new top-level comment cannot be told from the tool's own.

**Scope.** Several runs can lint one pull request, such as one job per service of a monorepo. Each run has a scope, every marker it writes names that scope, and the run reconciles only the comments its scope owns: those whose marker names the same scope, and those whose marker names none. A comment of another scope is another run's. It is never matched to a finding, edited, deleted or counted, also when this run has no findings, and that holds for inline comments and summary comments alike. Two runs with the same scope are the same owner.

The scope is, in this order:

1. `--comment-scope <scope>` (the Action's `comment-scope` input), unless it is empty or all whitespace. Line breaks and runs of whitespace in it count as one space. Otherwise it is taken as written: `services/billing/` is another scope than `services/billing`, only `.` is the scope of the repository root, and a run given the scope another run derives shares that run's comments. A scope whose token (below) is longer than 200 bytes is an error (exit 2) before any request is made: `--comment-scope is too long: it takes {N} bytes in a comment's marker and the limit is 200. ...`.
2. The path of the `--config` file relative to the repository root, when `--config` is given and does not name `pg-migration-lint.toml` in the working directory, the file a run reads without the flag.
3. The working directory relative to the repository root; `.` at the root.

The repository root is `$GITHUB_WORKSPACE`, or the working directory when that is not set; without the variable every run that has no `--config` and starts in the directory it lints has the scope `.`. The config file is named by its path as written: made absolute against the working directory, with `.` components and `dir/..` pairs removed from the text, and written with `/`, so `./ci/lint.toml` and `ci/lint.toml` are one scope. A `..` is removed from the text without following symlinks: `services/a/../lint.toml` is named `services/lint.toml` even when `services/a` is a symlink to a directory elsewhere. The file itself is never resolved as a symlink: `services/a/lint.toml` and `services/b/lint.toml` are two scopes also when both link to one shared file. Symlinks are resolved in the repository root and the working directory. An absolute `--config` path that is not under the resolved root as written, which is the case when the path spells the root through a symlink, has the symlinks of its directory resolved, all of them, and the file is named by the resolved directory and its own name. With a root spelled through a symlink and service directories that are symlinks to one directory, two absolute `--config` paths therefore name one scope. A relative `--config` path, or `--comment-scope`, avoids that. A config file or working directory outside the repository root is named by its absolute path. Runners with other checkout or temporary directories do not get that scope again, so stderr gets `Warning: the comment scope '{scope}' is an absolute path, because this run lints from outside the repository root. ... Set --comment-scope (the action's comment-scope input) to a name of your own.` The scope does not depend on the job, the run or the runner, so it is the same on every push; the legs of a matrix that lint the same directory with the same config file have one scope and need `--comment-scope` to be told apart.

A run whose scope changes, because `--config` is added, removed, renamed or moved, or the working directory is renamed, no longer owns the comments of its old scope. On a pull request that is open then, they and the old summary comment are left as they are, and the run posts its findings again under the new scope. `--comment-scope` with the old scope (`.` for a run at the root that had no `--config`) keeps them.

A marker spells the scope as a token: ASCII letters, digits, `.`, `_`, `/` and `-` stand for themselves, and every other byte of the scope's UTF-8 form is written `%XX` with upper-case hex digits. A `-` directly after another `-` is written `%2D` as well, so a token never holds `--` and no scope can end the marker's HTML comment early: `a-->b c` is `a-%2D%3Eb%20c`. Different scopes have different tokens, and scopes are compared by token. A token in a marker is one or more of those characters and `%`, without `--`; a `scope` attribute that holds anything else is a form this version does not know. A token is at most 200 bytes, which keeps the summary comment, whose title and marker both name the scope, within GitHub's limit. A derived scope with a longer token, from a very deep path, is spelled as the first 183 bytes of that token, `.`, and the 64-bit FNV-1a hash of the whole token as 16 hex digits; the summary title still shows the whole path.

A comment without a scope is one that a release before scopes wrote. Whichever run lists it first deals with it as with its own: a comment a finding takes is edited, which gives it the run's scope, and any other is treated as one whose finding is gone. From then on no other scope owns it, so a second run with another scope that reports the same finding posts its own comment, and neither run touches the other's afterwards. When a pull request with such comments is linted by runs of several scopes, this happens once per pull request: the run that lists a scope-less inline comment first removes it when the comment's finding is another run's, and that run posts its own; when the comment's thread has replies it is not deleted but edited to say the finding is no longer reported, though the other run still reports it in a new comment; the scope-less summary comment goes to one run and the other creates its own. Runs that are in flight together, such as the legs of a matrix, can both list the same scope-less comment and both act on it (the second edit or deletion of a comment that is gone is not an error), so one more run of each may be needed before every run has only its own comments.

**Inline comments.** A finding whose lines overlap the pull request's diff gets one review comment (§7.3 for a group). Its body is `**{level}** {message} ({rule id})`, for a group a second paragraph naming the other lines, and the marker with the finding's key, `{rule id}-{hash}`. The key identifies the finding across runs. The hash is the 64-bit FNV-1a hash, as 16 hex digits, of three texts, each followed by a zero byte: the rule id, the file's path as GitHub spells it, and the message of the statement the comment is anchored at. The message goes in as it is, with the names it quotes, so findings on different objects have different keys: the PGM103 findings on columns `addr1` and `addr2` of one `CREATE TABLE` do, and so do those on `orders_2026_01` and `orders_2026_02`. One thing in the message is not part of the key: the digits of a line number, written `line` as a word of its own, a space and digits, are read as `#`. That is how a PGM003 message names the line of another statement (`The COMMIT on line 12`, `the one the file opens on line 3`), which changes when lines above are added or removed while the finding stays the same; no other rule's message holds a line number. Also not part of the key: the finding's own line, its severity, and the other lines of a group, which are not in the message. A count in a message is part of the key: the one message with a count, PGM024's `{count} partitioned parents ({names})`, changes its names whenever it changes its count, so it is another finding then. A group's key is that of its first statement in the diff, so a group gets a new comment when that statement goes away or another one comes before it.

Each run lists the pull request's review comments and then:

- **Unchanged finding**: a finding takes one of the tool's comments on its file whose `line` lies within the lines of the finding's statement (its start line through its end line) and that GitHub does not show as outdated. GitHub moves a comment's `line` along with the diff (measured, below), so the comment of an unchanged finding is on the lines of its statement, wherever they were when the comment was posted. It need not be on the line this run would anchor a new comment at: for a statement of several lines in a modified file that line is the first one of the statement in the diff, and a later push that touches an earlier line of the statement moves it, while the comment stays where it is. A comment is never moved. A finding never takes a comment from outside its statement, since an edit changes a comment's text and never its line. For a group the statement is the one the comment is anchored at. Several findings can have one key: PGM003 with the same message on every `CONCURRENTLY` statement of a file, or with messages that differ only in a line number. Matching therefore goes from the best fit to the worst, each step over all findings still without a comment: first the comment whose body is already the one this run would write, on the anchor line and then elsewhere in the statement; then the comment that has the finding's key and another body, in the same two places. Where one step could give a finding several comments, one with the run's scope goes before one without a scope, then one whose thread has replies goes first, then the one listed first, so of two identical comments the one nobody replied to is the one deleted. When the comment's body is the one this run would write, nothing is sent for it: the thread, its replies and its resolved state stay as they are.
- **Changed body**: when the body differs, which happens when a line number in the message changes, when the other lines of a group change, when a severity override changes the level, or when the comment's marker has no scope yet, the comment is edited in place. The thread is kept.
- **New finding**: a finding with no comment of its key within its statement gets one, on its anchor line. All of them are submitted as one review with event `COMMENT` and no body, so the review adds nothing to the conversation but its comments. A run with no new finding submits no review. GitHub accepts such a review (measured, below); should it reject one with HTTP 422, the review is sent once more with the body `pg-migration-lint findings`.
- **Finding that is gone** (fixed, suppressed, or no longer in the diff): a comment of the tool that no finding took is that of a finding that is gone. It is deleted when its thread has no replies. When it has replies the comment is not deleted, since the replies would lose the comment they answer. It is edited instead: the body becomes `_pg-migration-lint no longer reports this finding here._`, the old text as a quote, and the marker `<!-- pg-migration-lint:inline-resolved -->`. Later runs ignore a comment with that marker. The tool never resolves or reopens a thread.
- **Outdated comment**: a comment GitHub shows as outdated, because the line it was on changed, has no `line` and is treated as one whose finding is gone. A finding that is still reported gets a new comment on its current line.
- **Renamed file**: the path is part of the key, so when a file is renamed between two runs its findings get new comments, and the comments on the old path are treated as gone.
- **Comments of earlier releases**, with the marker without a key: one on the finding's file and within its statement whose body is otherwise the one this run would write is taken as the finding's comment, when no comment with its key is there, and edited in place to carry the key. Any other is treated as one whose finding is gone.

**What GitHub does**, measured on a pull request on 2026-12-13:

- A live comment's `line` follows later pushes: comments posted on lines 2 and 4 read `line` 4 and 6 after two lines were inserted above them, while `original_line` kept 2 and 4.
- In one measurement of the timing, the comments' `line` values and the pull request's head commit changed together: 1.2 s after a push both were still the old ones, and at 2.6 s the lines had moved (4 and 6 to 5 and 7) and the head was the new commit. A comment's `line` moved no later than the pull request's head did.
- A comment whose own line was changed is outdated, and its `line` is `null`.
- A reply's `in_reply_to_id` is the id of the thread's top-level comment, also for a reply made to a reply. A thread has replies when any comment names its top-level comment there.
- A review with event `COMMENT`, `comments` and no `body` is accepted, and its body is empty.

**Summary comment.** One issue comment per scope on a pull request: a severity table, the findings that are not shown inline with the reason, and the explanation of each rule that fired. Its title is `## pg-migration-lint` for the scope `.` and ``## pg-migration-lint (`{scope}`)`` for any other, with a backtick in the scope shown as `'`, so the summaries of several runs can be told apart. It is created when the scope owns none and edited in place when its body differs from this run's; a body that is the same, ignoring line endings and whitespace at either end, is not sent again. When the scope owns several summary comments, which two runs started close together can cause, the oldest with the run's scope is kept, or the oldest without a scope when none has it, and the others are deleted. A run with no findings deletes the summary comments its scope owns. The summary comment of another scope is never edited or deleted.

A run whose writes all went through therefore leaves nothing to do: a second run with the same findings sends no write request at all, whatever runs of other scopes did in between.

**Failures.**

- A comment that is already gone when the run edits or deletes it (HTTP 404), because someone or a run racing this one removed it, counts as dealt with. A finding whose comment was to be edited then gets a new comment in the run's review, and a summary comment that was to be edited is created again.
- Any other failure to edit or delete one existing inline comment, or to delete a duplicate summary comment, does not stop the run: stderr gets `Warning: failed to {update|mark as resolved|delete} inline review comment {id} on {owner}/{repo}#{N}: {error}` or `Warning: failed to delete duplicate summary comment {id} on ...`, the review and the summary comment are still posted, and the exit code follows `--fail-on`.
- When the review cannot be submitted, the run goes on as well: the summary comment quotes the error and lists the findings that did not get a comment. Findings that already had one are not listed, as their comments are still there.
- A failure to list the comments, to create or edit the summary comment or, on a run with no findings, to delete it ends the run. With HTTP 403, as for a pull request from a fork, whose token is read-only, the run logs a warning that says `no comments were posted on PR #N`, or, when it had already posted, edited or removed inline comments, `posting comments on PR #N stopped part-way: A inline comment(s) were posted, B updated and C removed before it`, prints each finding as a workflow annotation, and exits by `--fail-on` as usual. GitHub also answers 403 for a rate limit; when the response's message names a rate limit the warning says so instead of naming the token's permissions, and the run is otherwise handled the same. With any other status it is a tool error (exit 2).

**Limitations.**

- The comments belong to the pull request, not to a job. Two jobs that run `github-review` on the same pull request, for example with different working directories or config files, each treat the other's inline comments as findings that are gone and overwrite the other's summary comment. Run it once per pull request.
- Reviews that releases before this behaviour submitted, one per push and each with a body, stay in the pull request's timeline: a submitted review cannot be deleted.
- Liquibase: different changesets of one changelog file can have the same finding lines, and a finding's lines are not always lines of the changelog file. With `update-sql` every changeset's statements are numbered from line 1, whatever the changeset's place in the file (§9: changeset-level granularity). With the bridge and an XML changelog a statement's line is the changeset's line in the XML plus the statement's line within the changeset's SQL minus 1 (§9), which reaches into the lines of the next changeset when the SQL has more lines than the changeset has in the XML. With the bridge and a formatted SQL, YAML or JSON changelog the lines are lines of the file and follow it (§9); the statements of one YAML or JSON change share the line of the change. Within one changeset each statement has its own lines. Comments are therefore placed, and found again, by lines that statements of different changesets share, and with `update-sql` by lines that do not follow the file: after a push that shifts the changelog file GitHub moves the comments while the findings keep their lines. A comment can then be edited to the text of a finding of another changeset that has its key, or be deleted and posted again though its finding did not change.
- Statements whose lines overlap: when a comment lies on a line that the statements of two findings with one key share and is on the anchor line of neither, the finding listed first takes it, also when the comment has replies and was posted for the other one. Which one that is can change the outcome of a run; the next run settles it.
- Writes are sent one after another and are not retried after a rate limit.

The last `github-review:` line on stderr says what the run did. `{counts}` is `inline comments: A unchanged, B new, C updated, D removed`, then `, E not posted (listed in the summary comment)` when the review failed, then `, F edit(s) or deletion(s) refused` when such writes failed, then `; summary comment {absent|unchanged|created|updated|deleted}`. A comment that was already gone counts as removed.

- `PR #N is clean -- no comments posted`: no findings, and nothing on the pull request to change.
- `PR #N is clean -- {counts}`: no findings, and the run removed, or failed to remove, comments of earlier runs.
- `PR #N comments are up to date -- {counts}`: findings, and every write went through. This includes a run that sent none.
- `PR #N comments are incomplete, see the warnings above -- {counts}`: findings, and the review or an edit or deletion failed.

The exit code and the `exit-code` and `findings-count` outputs do not depend on what was posted.

**Changed files.** The changed files of the run are the files the GitHub API lists for the pull request, without those it lists with the status `removed`. A deleted file is neither linted nor warned about (§3.4). A renamed file is listed under its new path only, so its old path is not a changed file either.

**Files that were not linted.** Each changed file that gets the warning of §3.4 on stderr also gets a workflow annotation at the level `warning`, on stdout, so that it shows on the pull request and the workflow run and not only in the job log: `::warning file={path},title=pg-migration-lint%3A file not linted::{message}`, where `{path}` is the path the API gave, with every `\` written as `/`, and `{message}` is the stderr warning without its leading `Warning: `. They are printed directly after linting, before any comment is posted and before the finding annotations of a run that cannot post (above), on every run, whatever the token may do. A run makes at most 4 of them. With 4 files or fewer each file gets one. With more, the first 3 files get one and the fourth annotation is `::warning title=pg-migration-lint%3A file not linted::N more changed files look like migrations and were not linted, see the job log`, where N counts the files without an annotation; stderr has the warning of every file. The cap is there because the Actions runner keeps the first 10 annotations of each level that a step prints: at least 6 are left for findings. In the file's path every other control character, and the line and paragraph separators U+2028 and U+2029, are written as their escape sequences (`\u{1b}`), as they are in the message, and `%`, carriage return, line feed, `:` and `,` are percent-encoded, and in the message `%`, carriage return and line feed, as workflow commands require, so a file name cannot end the command or start another. These annotations, and the finding annotations of a run that cannot post, are all that `github-review` prints on stdout.

---

## 8. CLI Interface

```
pg-migration-lint [OPTIONS]

OPTIONS:
  --config <path>              Config file (default: ./pg-migration-lint.toml)
  --changed-files <list>       Comma-separated list of changed files
  --changed-files-from <path>  File containing changed file paths (one per line)
  --format <fmt>               Override output format with one of
                               sarif|text (in any letter case)
  --fail-on <severity>         Override exit code threshold with one of
                               critical|major|minor|info|none
  --explain <rule>             Print rule explanation and exit

EXIT CODES:
  0  No findings at or above threshold
  1  Findings at or above threshold
  2  Tool error (config error, missing files, I/O error)
```

Every lint run, `github-review` included, prints `pg-migration-lint: linted N of M migration file(s)` on stderr before its count of findings. M counts the migration files that were loaded and N those selected for linting: all of them without `--changed-files`, otherwise the ones a changed file names. With Liquibase both count the changelog files that hold a changeset, so a changelog file with many changesets counts once. N counts files, not statements: a selected file with no statement in it counts, and so does one whose every statement fails to parse. A run that selected nothing, for example because no changed file named a migration, shows as `linted 0 of M`; a changed file that looks like a migration and matched none gets a warning (§3.4). Reports and the text output are not affected: they go to files and stdout. The last stderr line of a plain lint run is `pg-migration-lint: N finding(s)`, whatever the formats; a `pg-migration-lint: wrote <path>` line for each report file written (§7) comes directly before it. `github-review` prints its `wrote` line, for the SARIF report it always writes (§7), before its own `github-review:` summary line.

A statement that fails to parse is not a tool error. In a changed file it is a PGM902 finding (CRITICAL), which counts toward the exit code like any other finding. In a file that is only replayed it gives one warning on stderr per migration unit and no finding, so it never changes the exit code: `Warning: '{file}' line {line}: statement fails to parse ({parser error}). It is not replayed, so later migrations are linted as if it changed nothing.`, for the unit's first such statement, followed by ` 1 more statement of it fails to parse.` or ` {n} more statements of it fail to parse.` when there are others. For a unit that cannot be split into statements (§3.2) the warning is `Warning: '{file}' line {line}: migration cannot be split into statements ({scanner error}). None of it is replayed, so later migrations are linted as if it changed nothing.` `{file}` is the path as the reports write it (§7.4). A changed file gets no such warning. A suppression comment does not silence the warning, also when it suppresses the finding the same statement gets in a changed file: suppression applies to findings, and the warning says that the schema the linter builds is missing the statement, which is true whether or not the finding was acknowledged.

---

## 9. Line Number Mapping

- **Raw SQL files**: exact line numbers from `pg_query` parse positions.
- **Liquibase XML (bridge jar)**: changeset-level line numbers. The bridge emits `xml_line` per changeset, the first line of the file that holds `id="<changeset id>"`, and `pg_query` gives statement offsets within the SQL. A statement's line is `xml_line` plus its line within the changeset's SQL minus 1, so the first statement is on the changeset's line and each later one a line further down, whatever lines of the XML the changes are written on.
- **Liquibase formatted SQL (bridge jar)**: statement-level line numbers. `xml_line` is the `--changeset` line, found by Liquibase's own pattern for that line and matched to the changeset by id and author with the changelog's properties filled in. Liquibase reports a changeset's statements without positions, with comments removed (unless `stripComments:false`) and properties filled in, so the bridge finds each statement in the lines of the changeset, in order, by the text of its first line, comparing with whitespace runs collapsed and properties filled in. Directive lines (`--rollback`, `--preconditions`, `--precondition-sql-check`, `--comment`, `--validCheckSum`), other comments, blank lines, `splitStatements:false` and `endDelimiter` therefore do not shift a statement's line, and statements written on one line share it. The search reads the lines with their `--` and `/* */` comments taken out first, so a copy of a statement inside a comment does not take its line, and the lines as written second, for a statement that is itself reported with a comment. A statement whose first line is found in neither form is placed on the first line, from the end of the statement before it, that holds its first word outside a comment; one that is not found that way either is placed on the line the statement before it ends on, or on the first line of the changeset that is neither blank nor a comment. Inside a statement of several lines the lines are those of the file as long as Liquibase removed no whole line from it; the start line is exact either way.
- **Plain SQL file in a Liquibase changelog (bridge jar)**: a `.sql` file without a `--changeset` line, which Liquibase runs as one changeset (`raw`), is that changeset whatever its id: `xml_line` is 1 and its statements are found in the lines of the whole file as for formatted SQL.
- **Liquibase YAML and JSON (bridge jar)**: change-level line numbers. `xml_line` is the line of the `changeSet` key, read with the YAML parser Liquibase itself uses for both formats. Every statement a change generates is on the line of the key that names the change under `changes` (`- createIndex:`, `"createIndex": {`). The statements of a `sql` change are looked for in the lines of the change as for formatted SQL, so a statement written in a block scalar (`sql: |`) is on its own line, statements written on one line share it, and one that is not found is on the line of the change. When the changes under `changes` are not, one for one and by name, the changes Liquibase reports for the changeset (a change written directly under `changeSet`), every statement is on the changeset's line. A change that generates SQL of several lines takes them from its own line down; the change after it is on its own line, or directly after that SQL when it reaches past it.
- **Liquibase (bridge jar), changeset not found**: a YAML or JSON changeset is matched by its id and author as Liquibase reports them, which for a plain scalar is the value YAML resolves it to (`002` is `2`, `1.10` is `1.1`, `yes` is `true`), and a formatted SQL changeset by the text of its `--changeset` line. A YAML or JSON changeset whose `dbms` rules PostgreSQL out, as Liquibase reads the attribute (comma list, `!name`, `all`, `none`), is not among those Liquibase reports and is never matched, so one id written once per database is found at the changeset for PostgreSQL. A changeset that matches none is taken by its place among the remaining changesets of the file when the file holds as many as Liquibase reports for it. A formatted SQL, YAML or JSON changeset is not found when its file is not on disk under the path Liquibase reports (a `logicalFilePath`), when the file cannot be read or parsed (a file that is not UTF-8 is read as ISO-8859-1), when no id and author match and the counts differ, when the file holds more changesets of its id and author than Liquibase reports for the file, or when laying out its statements fails. Then `xml_line` is 1 and every statement is on line 1: its findings are reported on line 1 of the file, never on a line counted from the changeset. A statement is flattened to one line for this unless it holds a `--` comment. The bridge prints one line on stderr for the run, `Warning: N changeset(s) of formatted SQL, YAML or JSON changelogs were not found in their files; their findings are reported on line 1 of the file`. An XML changeset whose `id` is not written `id="..."` has `xml_line` 1 and its statements numbered from 1, one per line, as before. A bridge JAR older than v3.0.0 does the same for every formatted SQL, YAML and JSON changeset.
- **Liquibase (update-sql)**: no line numbers of the file, in any changelog format. `update-sql` does not say where a changeset stands in its file, so every changeset's statements are numbered from line 1 by their line in the SQL it prints.

---

## 10. Distribution

- **Primary**: statically linked Rust binary for `x86_64-unknown-linux-gnu` (musl for static linking).
- **Secondary**: OCI container image (includes JRE + bridge jar for full Liquibase support out of the box).
- **Bridge jar**: `liquibase-bridge.jar` published as a separate release artifact. Teams using Liquibase XML download both the binary and the jar.
- **Checksums**: each release has `pg-migration-lint-x86_64-linux.tar.gz.sha256` and, from 3.0.0 on, `liquibase-bridge.jar.sha256`, both one line in the format `sha256sum` writes (`{hash}  {file name}`).
- **GitHub Action** (`action.yml`, `scripts/download-binary.sh`): installs the binary of one release, verified against its `.sha256`, and puts it on `PATH`. With the input `bridge: true` (default `false`; an empty value means `false`; any other value is an error before anything is downloaded) it also installs `liquibase-bridge.jar` of that same release into a directory of its own, verified against `liquibase-bridge.jar.sha256` in the same way, and appends `PG_MIGRATION_LINT_BRIDGE_JAR={path of the JAR}` to `$GITHUB_ENV` (§6). There is no unverified install: when the JAR or its checksum is not among the release's assets, cannot be downloaded, or the hash differs, the step fails, no JAR is left behind, nothing is written to `$GITHUB_ENV` or `$GITHUB_PATH`, and the binary is not installed either. With `bridge: true` a JAR that an earlier run left in that directory is removed before anything is downloaded, and a binary that cannot be extracted from its archive after the JAR was verified removes the JAR again. A release older than 3.0.0, which has no checksum for the JAR and whose binary does not read the variable, is an error with `bridge: true` before anything is downloaded, and so is a major-version ref older than `@v3`. The JAR always comes from the release the binary comes from. A release that is named exactly, by the `version` input, an exact release tag ref, or the `Cargo.toml` of a branch or commit SHA ref, is installed whole or not at all: when it lacks the JAR or its checksum the step fails and no other release is looked at. Only a major-version ref (`@v3`) chooses among releases, and with `bridge: true` it follows the newest release of the major that has all four assets. Without `bridge: true` no JAR asset is looked for or downloaded, nothing is written to `$GITHUB_ENV`, and a JAR and a variable that an earlier step of the job set up are left as they are. The action does not install or check Java.
- Build via GitHub Actions. Release binaries and jar attached to GitHub releases.

---

## 11. Project Structure

```
pg-migration-lint/
├── Cargo.toml
├── src/
│   ├── main.rs              # CLI entry point (clap)
│   ├── config.rs            # TOML config parsing
│   ├── input/
│   │   ├── mod.rs
│   │   ├── sql.rs           # Raw SQL file loading
│   │   ├── liquibase_bridge.rs  # Shell out to bridge jar, parse JSON
│   │   └── liquibase_updatesql.rs # update-sql invocation
│   ├── parser/
│   │   ├── mod.rs
│   │   ├── pg_query.rs      # pg_query bindings → IR
│   │   └── ir.rs            # IR type definitions
│   ├── catalog/
│   │   ├── mod.rs
│   │   ├── replay.rs        # Migration replay engine
│   │   └── types.rs         # TableState, IndexState, etc.
│   ├── rules/
│   │   ├── mod.rs           # Rule trait, dispatch
│   │   ├── pgm001.rs        # One file per rule
│   │   ├── pgm002.rs
│   │   ├── ...
│   │   └── docs/            # One markdown file per rule: module doc, --explain body, docs/rules.md body
│   │       ├── pgm001.md
│   │       └── ...
│   ├── suppress.rs          # Suppression comment parsing
│   └── output/
│       ├── mod.rs
│       ├── sarif.rs
│       └── text.rs
├── bridge/                   # Java subproject
│   ├── pom.xml              # Maven build, shaded jar with Liquibase dependency
│   └── src/main/java/
│       └── LiquibaseBridge.java  # ~100 LOC: changelog → JSON mapping
├── docs/
│   └── pg_query_spike.md    # Phase 0 spike: canonical type names, serial expansion,
│                            # inline vs table-level constraint AST mapping
└── tests/
    ├── fixtures/             # Sample migration files
    └── integration/          # End-to-end tests
```

---

## 12. Future Work (Explicitly Deferred)

- Severity overrides in config
- Config parsing unit tests (TOML validation, error paths, default handling)
- Jenkins PR comment integration
- Multiple independent migration sets (monorepo)
- Declarative rule DSL for user-authored rules
- Incremental replay with caching
- Fuzz testing / property-based testing of parser and catalog replay

---

## 13. Revision History

| Version | Date       | Changes |
|---------|------------|---------|
| 1.0     | 2026-02-09 | Initial specification. 11 rules (PGM001–PGM011). Rust CLI with `pg_query` parser, IR layer, replay-based table catalog. Liquibase bridge jar for exact changeset-to-SQL traceability. SARIF + SonarQube Generic Issue Import output. GitHub Actions integration via `upload-sarif`. |
| 1.1     | 2026-02-10 | Added PGM012 (ADD PRIMARY KEY without UNIQUE). Added "Don't Do This" rules PGM101–PGM105 (timestamp, timestamp(0), char(n), money, serial). Deferred PGM106 (varchar), PGM107 (float), PGM111 (INHERITS) until per-rule config. Documented pg_query type name canonicalization. Added `is_serial` to IR `ColumnDef`. Explicitly deferred single-file Liquibase changelog support and rejected built-in git integration as non-goals. |
| 1.2     | 2026-02-11 | Specified PGM013 (DROP COLUMN removes unique constraint, WARNING), PGM014 (DROP COLUMN removes primary key, MAJOR), PGM015 (DROP COLUMN removes foreign key, WARNING). Noted prerequisite catalog fix: `remove_column` must also clean up constraints, not just indexes. |
| 1.3     | 2026-02-11 | Implemented PGM013, PGM014, PGM015. Fixed `remove_column` to clean up constraints. Added schema-aware catalog with configurable `default_schema` (default: `"public"`). Unqualified table names are normalized to `<schema>.<name>` for catalog lookups, so `orders` and `public.orders` resolve to the same table. Total: 19 rules. |
| 1.4     | 2026-02-12 | Documented recursive `<includeAll>` as non-goal for XML fallback parser. Improved warning message to direct users toward bridge JAR or `liquibase update-sql` for nested directory layouts. |
| 1.5     | 2026-02-12 | Added PGM016 (SET NOT NULL on existing column, CRITICAL), PGM017 (ADD FOREIGN KEY without NOT VALID, CRITICAL), PGM018 (ADD CHECK without NOT VALID, CRITICAL), PGM019 (RENAME TABLE with replacement detection, INFO), PGM020 (RENAME COLUMN, INFO), PGM108 (Don't use json, WARNING). Target PostgreSQL 14+. IR impacts: new `SetNotNull` action, `not_valid` field on FK/CHECK constraints, rename support via `RenameStmt` mapping. |
| 1.6     | 2026-02-14 | Added PGM106 (integer primary key, MAJOR). Removed rule IDs from deferred rules — IDs are now assigned only when a rule is promoted to implementation. |
| 1.7     | 2026-02-14 | Spec sync with implementation. Added PGM021 (ADD UNIQUE without USING INDEX, CRITICAL), PGM022 (DROP TABLE on existing table, MINOR). Normalized severity vocabulary: WARNING → MINOR across all rule definitions to match 5-level scheme (INFO, MINOR, MAJOR, CRITICAL, BLOCKER). Documented `rules.disabled` config for globally disabling rules. Updated PGM008 scope to PGM001–PGM022. Added severity level reference in §4.1. |
| 1.8     | 2026-02-15 | Added PGM023 (missing IF NOT EXISTS on CREATE TABLE/CREATE INDEX, MINOR) and PGM024 (missing IF EXISTS on DROP TABLE/DROP INDEX, MINOR). IR changes: `if_not_exists` on `CreateTable`/`CreateIndex`, `if_exists` on `DropTable`/`DropIndex`. Updated PGM008 scope to PGM001–PGM024. |
| 1.9     | 2026-02-15 | Dropped lightweight XML fallback parser. Liquibase now requires a JRE — two-tier strategy: bridge jar → update-sql. Removed `liquibase_xml.rs` from project structure, removed `"xml-only"` config option. |
| 1.10    | 2026-02-16 | Fleshed out full rule definitions for PGM021 (ADD UNIQUE without USING INDEX), PGM022 (DROP TABLE), PGM023 (missing IF NOT EXISTS), PGM024 (missing IF EXISTS), PGM106 (integer primary key). Removed stale IDs from deferred rules in §4.3. Synced `docs/dont-do-this-rules.md` with current spec state. |
| 1.11    | 2026-02-16 | Renamed PGM008 → PGM901. Established 9xx range for meta-behaviors that modify how other rules operate. |
| 1.12    | 2026-02-17 | Renumbered PGM024 (missing IF EXISTS) → PGM008 (slot freed by PGM008 → PGM901 rename). Updated PGM901 scope to PGM001–PGM023. |
| 1.13    | 2026-02-18 | Promoted PGM1403 → PGM403 (CREATE TABLE IF NOT EXISTS for already-existing table, MINOR). No IR or catalog changes required. |
| 1.14    | 2026-02-18 | Added PGM3xx DML-in-migrations category: PGM301 (INSERT INTO, INFO), PGM302 (UPDATE, MINOR), PGM303 (DELETE FROM, MINOR). Added PGM506 (CREATE UNLOGGED TABLE, INFO). IR changes: replaced `temporary: bool` on `CreateTable` with `TablePersistence` enum (Permanent/Unlogged/Temporary); added `InsertInto`, `UpdateTable`, `DeleteFrom` IR nodes. |
| 1.15    | 2026-02-25 | Spec sync with implementation. Added PGM004 (DETACH PARTITION without CONCURRENTLY, CRITICAL) and PGM005 (ATTACH PARTITION without CHECK, CRITICAL). Added partition support: `AlterIndexAttachPartition` IR node, `only` field on `IndexState`, partition-aware behavior for PGM002 and PGM501. Renumbered old PGM016–PGM020 (v1.5) to their current IDs: PGM013 (SET NOT NULL), PGM014 (ADD FK NOT VALID), PGM015 (ADD CHECK NOT VALID), PGM504 (RENAME TABLE), PGM505 (RENAME COLUMN). Added PGM018 (CLUSTER on existing table, CRITICAL) and PGM019 (ADD EXCLUDE constraint, CRITICAL) in freed 0xx slots. Updated IR table with all implemented nodes (Cluster, RenameTable, RenameColumn, AlterIndexAttachPartition) and fields (partition_by, partition_of on CreateTable; only on CreateIndex). Updated `TableConstraint` to reflect `not_valid`, `using_index`, `name` fields. Updated `ColumnDef` to reflect `is_inline_pk`, `is_serial` fields. Updated Catalog/TableState/IndexState structs with partition fields. Removed all stale "Status: Implemented/Not yet implemented" markers and "IR impact" notes — all described rules and IR changes are now implemented. |
| 1.16    | 2026-02-27 | Added PGM020 (DISABLE TRIGGER on table, MINOR/INFO). Added PGM205 (DROP SCHEMA CASCADE, CRITICAL). New `DropSchema` IR node mapped from `DropStmt(OBJECT_SCHEMA)`. Catalog replay removes all tables with matching schema prefix on CASCADE. Rule always fires on CASCADE regardless of catalog state — lists known affected tables for context. |
| 1.17    | 2026-03-02 | Added PGM021 (VACUUM FULL on existing table, CRITICAL) and PGM022 (REINDEX without CONCURRENTLY, CRITICAL). New IR nodes: `VacuumFull`, `Reindex`. |
| 1.18    | 2026-03-02 | Spec sync with implementation. Added PGM107 (integer PK, MAJOR), PGM108 (prefer text over varchar(n), INFO), PGM109 (floating-point type, MINOR) — promoted from deferred "Don't Do This" rules. Added PGM507 (DROP NOT NULL, INFO), PGM508 (duplicate/redundant index, INFO), PGM509 (mixed-case identifiers or reserved words, INFO). Updated PGM016 definition to match implementation (USING INDEX focused, with nullable-column and non-btree checks). Updated IR table: `CreateIndex` gains `index_name`, `if_not_exists`, `where_clause`, `access_method`; `DropIndex` gains `if_exists`; `DropTable` gains `if_exists`, `cascade`. Added `access_method` to `IndexState`. Added missing `AlterTableAction` variants: `DropNotNull`, `SetDefault`, `DropDefault`, `DropConstraint`, `ValidateConstraint`. Removed stale XML fallback reference from pipeline diagram. Removed "(Proposed)" from §11 heading. Total: 52 rules. |
| 1.19    | 2026-09-10 | Added PGM024 (DROP TABLE or CREATE TABLE PARTITION OF locking a pre-existing partition parent, CRITICAL). No IR or catalog changes required — reads the existing `parent_table`/`partition_of` fields. Added `LintContext::parent_display_name` helper. |
| 1.20    | 2026-09-17 | Rule text has a single source: `src/rules/docs/pgmXXX.md` is the module doc, the `--explain` body (printed verbatim as CommonMark) and the `docs/rules.md` body. Rule sections in §4.2/§4.3 now define behaviour only: removed every per-rule **Why** bullet, aligned 29 headings with `DESCRIPTION`, and aligned Severity bullets with `DEFAULT_SEVERITY` (7 stale `WARNING` to `MINOR`, PGM005 `CRITICAL` to `MAJOR`, PGM006 leads with `MINOR`). A `docgen`-gated test enforces heading, severity and the absence of **Why** bullets. |
| 1.21    | 2026-09-18 | Added PGM025 (DROP COLUMN silently removes EXCLUDE constraint, MINOR). Same shape as PGM010/011/012: shares `drop_column_check::check_drop_column_constraints`, matches `ConstraintState::Exclude`. No IR or catalog changes required — `ConstraintState::Exclude` and its `involves_column`/`remove_column` handling already existed. |
| 1.22    | 2026-11-17 | Added PGM027 (statement fails against the schema from earlier migrations, MAJOR): `USING INDEX` of another table's index, renames onto a taken name, and `DROP INDEX` of a constraint's index. Each statement is judged against the catalog just before it (`catalog_before` with the unit's earlier statements replayed, `replay::map_with_state_before`). PGM504 skips a rename PGM027 reports; PGM016/017 skip, and PGM107 ignores, a `USING INDEX` of another table's index. Replay keeps the index on a rejected `DROP INDEX`. |
| 1.23    | 2026-11-18 | Grouped findings (§7.4): once one rule reports `output.group_threshold` (default 5) findings at one severity in one file, they are reported as one finding with `additional_locations`, after suppression and per-unit dedup. SARIF renders a group as one result with every finding in `locations` (split per 1,000 locations, GitHub's limit), SonarQube as one issue with `secondaryLocations`, text and `github-review` as one finding naming each other line once; `github-review` anchors a group at its first location in the diff. §7.1 example updated to the 10.3+ format the reporter emits. |
| 1.24    | 2026-11-18 | Added PGM026 (one transaction locks several partitioned parent tables, CRITICAL): counts the distinct pre-existing parents that `DROP TABLE` of a partition and `CREATE TABLE ... PARTITION OF` lock in each transaction window (`LintContext::transaction_windows`), and fires once per window with two or more, at the first statement that locks one. Shares `partition_parent_lock::ParentLocks` with PGM024, which flags the same statements. No IR or catalog changes required. |
| 1.25    | 2026-11-18 | PGM026 also counts the parent a plain `ALTER TABLE ... DETACH PARTITION` locks (not `CONCURRENTLY`; the parent must be partitioned in `catalog_before`). `ParentLockingStatement` gains `PlainDetachPartition`, which PGM024 skips, as PGM004 reports it. The PGM026 lock claims are now measured on PostgreSQL 14 to 19 in `verify/lock-tests/`: `DROP TABLE a, b` holds `a`'s parent while it waits for `b`'s, plain `DETACH` holds its parent's ACCESS EXCLUSIVE until the transaction ends, and `DETACH ... CONCURRENTLY` takes only SHARE UPDATE EXCLUSIVE on the parent and cannot run inside a transaction block. |
| 1.26    | 2026-11-18 | Transaction windows: under `run_in_transaction`, a `COMMIT` or `ROLLBACK` in the file ends the tool's transaction and the statements after it run in a new tool transaction, to the next `COMMIT` or `ROLLBACK` or the end of the unit, instead of as autocommit statements, as golang-migrate's default mode runs them (`verify/lock-tests/tests/pgm003_concurrently_after_commit.rs`) and JDBC runners with autocommit off do (not measured). PGM003 reads the statement's window instead of the unit's `run_in_transaction` flag: it now also fires on `CONCURRENTLY` inside a `BEGIN` block the file opens when the unit does not run in a transaction, still fires after a `COMMIT` under `run_in_transaction`, and names the `COMMIT` or the `BEGIN` line in its message. PGM026 counts the parents locked after such a `COMMIT` together. |
| 1.27    | 2026-11-18 | Index, EXCLUDE and partition key expression elements record their columns with the walker CHECK constraints use, so columns under COLLATE, in subscripts, `ARRAY[...]`, IN lists, BETWEEN bounds, IS TRUE, named arguments, ROW, IS JSON and field selections count, in order of first appearance (#285). `DROP COLUMN` and `RENAME COLUMN` replay, PGM005, PGM010, PGM025 and PGM501 follow them. §3.3 documents `DROP COLUMN` replay and the partial-index gap (#319); PGM025 gains a known limitation for EXCLUDE expression elements (#318). Measured on PostgreSQL 14 to 19 in `verify/tests/other/drop_column_expression_index.sql`. |
| 1.28    | 2026-11-19 | PGM027 also reports `CREATE INDEX idx` without `IF NOT EXISTS` when a relation in the table's schema already has the name `idx` (42P07, measured in `verify/tests/other/pgm027_create_index_onto_taken_name.sql`). Replay leaves such a statement out instead of adding a second index of that name, on the same predicate (`replay::relation_holding_index_name`), as it already did for `IF NOT EXISTS`; `created_index_names` gives `None` for it. PGM402 and PGM508 skip a `CREATE INDEX` PGM027 reports; PGM001 still reports one on an existing table, and PGM003 one with `CONCURRENTLY` inside a transaction. PGM027 skips down migrations, whose replay order (before their up file) is not modelled, and the rules that leave rejected statements to it (`RejectedStatements`) report a down migration's statements as if none were rejected. |
| 1.29    | 2026-12-07 | PGM024 and PGM026 no longer count a lock on a partitioned parent that the same migration unit drops (`DROP TABLE` of the parent or of a partitioned table above it, or `DROP SCHEMA ... CASCADE` of its schema, anywhere in the unit): tearing down a whole partitioned table, partitions first, reports only PGM201. `partition_parent_lock::ParentLocks::taken_by` applies it for both rules. PGM024 documents that its safe alternatives assume no `DEFAULT` partition, which the linter does not track. |
| 1.30    | 2026-12-09 | PGM501 documentation only, no behaviour change: the claim that an index holding an FK column in any position avoids the sequential scan was measured on PostgreSQL 14 to 19 (`verify/tests/fk/pgm501_fk_nonleading_index_column.sql`) and is false for a non-leading FK column. Such an index (`(c, b)` for an FK on `b`, `(c, a, b)` for one on `(a, b)`, a bridge table's `PRIMARY KEY (x_id, y_id)` for the FK on `y_id`) leaves a Seq Scan on PostgreSQL 14 to 17, and on 18 and 19 unless the leading column has few distinct values, where the skip scan serves it. The rule still accepts these indexes; the Column matching bullet now claims the avoided scan only for an index that leads with an FK column, and a known limitation records the false negative. |
| 1.31    | 2026-12-10 | PGM008 no longer reports `ADD COLUMN ... NOT NULL` for identity and generated columns, which PostgreSQL fills in for existing rows. `ColumnDef` gains `generated` (`Identity` or `Expression`). Measured on PostgreSQL 14 to 19 in `verify/tests/other/pgm008_add_column_generated.sql` (18 and 19: `pgm008_add_column_generated_virtual.sql`). |
| 1.32    | 2026-12-12 | Removed the SonarQube Generic Issue Import output format, its per-rule metadata and §5.2 (3.0, breaking). `sonarqube` in `output.formats` or as `--format` is a config error (exit 2) that names the remaining formats, `sarif` and `text`. §7.2 to §7.5 are renumbered §7.1 to §7.4; earlier rows of this table use the old numbers. |
| 1.33    | 2026-12-12 | Removed PGM023 (multiple `ALTER TABLE` statements on the same table can be combined) (3.0, breaking). Its claim holds only when each statement runs in its own transaction, which neither golang-migrate nor Liquibase does by default. §4.1 lists removed rules: their IDs are still accepted and do nothing: silently in suppression comments, with one warning per list in `[rules]`. |
| 1.34    | 2026-12-12 | Removed PGM012 (`DROP COLUMN` silently removes foreign key) (3.0, breaking). For a single-column key the finding says nothing the statement does not, as the referencing column is gone, and on real histories every sampled finding was the intended effect. PGM010, PGM011 and PGM025 stay. The ID is listed with the removed rules in §4.1. |
| 1.35    | 2026-12-12 | Removed PGM025 (`DROP COLUMN` silently removes EXCLUDE constraint) (3.0, breaking). The rule was correct, but it never fired on real histories (690 SQL files, 2,528 Liquibase changesets). Reporting the case from PGM010 is tracked in #525; until then a `DROP COLUMN` that removes an EXCLUDE constraint is reported only by PGM009. Replay still removes the constraint with the column. The ID is listed with the removed rules in §4.1. |
| 1.36    | 2026-12-12 | Removed PGM507 (`DROP NOT NULL` on existing table allows NULL values) (3.0, breaking). The statement is safe to run, as it changes only the catalog, nobody writes it by accident, and the risk it points at is in application code the linter cannot see. On real histories all 8 sampled findings were intended. Replay still makes the column nullable. The ID is listed with the removed rules in §4.1. |
| 1.37    | 2026-12-12 | Removed PGM301 (`INSERT INTO` existing table in migration) (3.0, breaking). It reported every `INSERT INTO` an existing table, and on real histories most findings were seed rows and lookup values (17 of 24 sampled were noise), a normal use of a migration. PGM302 and PGM303 stay. The `InsertInto` IR node stays, though no rule reads it. The ID is listed with the removed rules in §4.1. |
| 1.38    | 2026-12-12 | PGM108 (column uses `varchar(n)` instead of `text`) is opt-in (3.0, breaking): it runs only when listed in `rules.enabled`. A length limit is often a deliberate constraint, and `varchar(255)` is how a string column is usually written in Liquibase; on real histories it was the largest style rule (594 findings) and 17 of 17 sampled were noise. Its triggers, severity and message are unchanged. |
| 1.39    | 2026-12-12 | An unknown `[migrations] strategy` is a config error (exit 2) that names the valid values (3.0, breaking). It printed a note and loaded the paths as plain SQL files. An unknown `[liquibase] strategy` is the same error when the config is loaded, whatever `[migrations] strategy` is; it was an error only when the Liquibase loader ran. Names are matched exactly. |
| 1.40    | 2026-12-12 | A section or key the config file format does not have is a config error (exit 2) (3.0, breaking); it was read as if the key were not there. The message names every unknown section and key with its line and its section, in file order, and lists what is valid there (§6). Every error from loading the config file now names the file: `Failed to load configuration from {path}: ...`. |
| 1.41    | 2026-12-12 | An unknown output format is an error (3.0, breaking). A name other than `sarif` or `text` in `output.formats` is a config error (exit 2), and so is one given as `--format` (exit 2, before any migration is read); the message names the valid formats. Before, the tool warned, wrote no report for that name and exited as if it had. Format names are read in any letter case, so `--format SARIF` now writes the SARIF report. `--format` takes one format, and a comma-separated list is an unknown name. `sonarqube` keeps its own message saying the format was removed in 3.0. |
| 1.42    | 2026-12-12 | `migrations.include` and `migrations.exclude` are removed (3.0, breaking). Both were documented throughout 2.x and never applied: the SQL loader takes every `*.sql` file under `paths`, so setting `exclude` excluded nothing and said nothing. A configuration that still has one is a config error (exit 2), reported with its line next to any unknown key, whose message names the key and says it never had any effect and can be deleted. An exclusion that works is tracked in #527. |
| 1.43    | 2026-12-12 | Folded PGM026 (one transaction locks several partitioned parent tables) into PGM024 and removed it as a rule (3.0, breaking). It fired only where PGM024 already reported each parent. When the statements PGM024 reports in one transaction lock two or more parents, each of those findings now also names all of them and says each stays locked while the transaction waits for the next; the single-parent message is unchanged. A parent locked only by a plain `DETACH PARTITION` (PGM004) is no longer counted with the others. The ID is listed with the removed rules in §4.1. |
| 1.44    | 2026-12-12 | Down migrations are ignored (3.0, breaking). A file whose name ends in `.down.sql`, in any letter case, is left out by the SQL loader: never parsed, replayed or linted, and without findings when it is a changed file (§2.1). Linting them found nothing useful on real migration histories. Removed with it: the pairing of a down migration with its up migration, the warning for a down migration without an up migration, the down migration exception of PGM027, and PGM901 (down migration severity cap), whose ID is listed with the removed rules in §4.1; the PGM9xx range is empty. Also breaking: a name ending in `_down.sql` is no longer a down migration but a forward migration, loaded, replayed and linted at full severity, because it cannot be told from a forward migration named like one (`V012__scale_down.sql`) and a forward migration must never be skipped; rename such down migrations to `X.down.sql` or keep them outside `migrations.paths`. The `.down` marker now matches in any letter case, so `X.DOWN.sql`, a forward migration in 2.x, is ignored. Liquibase is unaffected: rollback SQL was never read (§2.2). |
| 1.45    | 2026-12-12 | Removed PGM027 (statement fails against the schema from earlier migrations) (3.0, breaking). On real migration histories (690 SQL files, 2,528 Liquibase changesets) it produced no finding, true or false, while it carried a module of its own and skip hooks in nine other rules. Those rules no longer skip a statement PostgreSQL rejects: PGM002, PGM003 and PGM401 report a `DROP INDEX` of a constraint's index, PGM402 a `CREATE INDEX` onto a taken name, PGM504 a rename onto a taken name and PGM501 a `DROP INDEX` that names a covering index together with a constraint's index, each as it would a statement PostgreSQL accepts; PGM016, PGM017 and PGM107 judge a `USING INDEX` of another table's index as if it were the altered table's own. This is what they did while PGM027 was disabled. Replay is unchanged and now specified in §3.3: such a statement changes nothing, and a `CREATE INDEX` onto a taken name still prints its warning on stderr (a finding for it is tracked in #537). The three `verify/tests/other/pgm027_*.sql` files lose the prefix. The ID is listed with the removed rules in §4.1. |
| 1.46    | 2026-12-13 | PGM007 reports `ALTER COLUMN ... TYPE ... USING <expression>` as CRITICAL whatever the two types are (3.0, breaking). The `USING` expression was never read, so a pair on the safe-cast allowlist (`varchar(10)` to `text USING upper(code)`) got no finding and `timestamp` to `timestamptz` with an expression got INFO, although PostgreSQL rewrites the table. The message of such a finding has the words `with a USING expression`. `USING` that is just the column, alone, in parentheses, qualified by the altered table's name or cast to the new type, is treated as no `USING` and judged by the types as before (`verify/tests/rewrites/pgm007_using_expression_rewrite.sql`). |
| 1.47    | 2026-12-13 | PGM016 and PGM017 on a partitioned table (#452). PostgreSQL rejects `ADD CONSTRAINT ... USING INDEX` and `CREATE INDEX CONCURRENTLY` there, so the plain-table advice did not work. When the altered table is partitioned, the message gives the per-partition path (`ALTER TABLE ONLY parent ADD ...`, then per partition `CREATE UNIQUE INDEX CONCURRENTLY`, `ADD ... USING INDEX` and `ALTER INDEX ... ATTACH PARTITION`), `USING INDEX` is reported as not supported, and `ALTER TABLE ONLY` without `USING INDEX` is not reported. Nothing changes for a table that is not partitioned. `AlterTable` gets `only` (§3.2). Measured on PostgreSQL 14 to 19 in `verify/tests/partitions/pgm016_pgm017_partitioned_table.sql`. |
| 1.48    | 2026-12-13 | PGM508 compares each key's sort order, operator class and collation, and the `INCLUDE` columns (#403). It compared column names only, so `(created_at)` against `(created_at DESC NULLS LAST)`, `(email)` against `(email text_pattern_ops)` or `(email COLLATE "C")`, and `(email) INCLUDE (state)` against `(email) INCLUDE (created_at)` were reported as duplicates. Now two indexes are exact duplicates only with the same options on every key and the same `INCLUDE` columns in any order, and a shorter index is redundant only when its keys have the options of the keys they are compared with and the longer index holds each of its `INCLUDE` columns, as a key or in its own `INCLUDE`. Two indexes on the same keys where one has all the `INCLUDE` columns of the other and more (`(email)` against `(email) INCLUDE (state)`) are still reported, with a message that says which one is redundant instead of calling them exact duplicates, and not when the redundant one is UNIQUE. An order written out in full equals the default it spells; an exact mirror (`(a DESC)` against `(a)`) and a written operator class or collation that is the default one count as different. The change adds no finding: it removes some and rewords those. IR and catalog: `CreateIndex.key_options` and `IndexState.key_options` (`IndexKeyOptions { descending, nulls_first, operator_class, collation }` per key, empty when every key has the defaults), and `IndexState.include_columns` for a `CREATE INDEX`, which `RENAME COLUMN` renames; the `INCLUDE` columns of the index behind a PRIMARY KEY or UNIQUE constraint are still not recorded (#360). |
| 1.49    | 2026-12-13 | Raised PGM504 (`RENAME TABLE` on existing table) and PGM505 (`RENAME COLUMN` on existing table) from INFO to MAJOR (3.0, breaking). A rename breaks the running application the moment it commits, and on real migration histories most sampled findings were ones a reviewer should act on. A run with `--fail-on major` now fails on a rename of an existing table or column; `--fail-on critical` (the default) is unaffected. In SARIF the two rules are reported as a warning instead of a note. The fix in the PGM007 doc ends in a column rename and now says that PGM505 reports it and carries the suppression comment that acknowledges the finding. |
| 1.50    | 2026-12-13 | Lowered PGM002 (missing `CONCURRENTLY` on `DROP INDEX`) from CRITICAL to MAJOR (3.0, breaking). A plain `DROP INDEX` does little work, so its ACCESS EXCLUSIVE lock is short unless the transaction keeps it, and the risk is queueing behind a long-running query; PGM001, where the lock lasts for the whole index build, stays CRITICAL, as do the other rules for locks that last and for data loss. A run with the default `--fail-on critical` no longer fails on a PGM002 finding; `--fail-on major` still does. In SARIF the rule's level is `warning` instead of `error`. |
| 1.51    | 2026-12-13 | Raised PGM016 (`ADD PRIMARY KEY` on existing table without `USING INDEX`) from MAJOR to CRITICAL (3.0, breaking). It reports the same hazard as PGM017 (`ADD UNIQUE` without `USING INDEX`), a unique index built under ACCESS EXCLUSIVE, with the same fix, and PGM017 was already CRITICAL; a primary key can also scan the table to set NOT NULL. Both rule IDs stay. A run with the default `--fail-on critical` now fails on a PGM016 finding. In SARIF the rule's level is `error` instead of `warning`. |
| 1.52    | 2026-12-13 | Text on stdout is the default output (3.0, breaking). `output.formats` defaults to `["text"]`, was `["sarif"]`: a run with no `--format` and no `output.formats` prints its findings on stdout and writes no file. It used to write `build/reports/migration-lint/findings.sarif` and print only the count of findings. The SARIF report is written when `--format sarif` or `output.formats` asks for it, and a run that writes a report file prints `pg-migration-lint: wrote <path>` on stderr, a relative path without a leading `./`. `github-review` is unchanged but for that line: it writes the SARIF report on every run, whatever `output.formats` says, as `output.formats` applies to the plain lint run only. |
| 1.53    | 2026-12-13 | PGM006 reports `ADD COLUMN` with a known volatile default at CRITICAL (3.0, breaking). It was MINOR, although the statement rewrites the table under an ACCESS EXCLUSIVE lock, which PGM007 reports at CRITICAL. This includes `nextval()`, so adding a `smallserial`, `serial` or `bigserial` column to an existing table is CRITICAL. The rule's default severity is now CRITICAL. An unknown function stays INFO, and so does every `SET DEFAULT` finding. The known volatile and sequence messages open with the rewrite and the lock, and end with the three steps that avoid it: add the column without a default, set the default with `SET DEFAULT`, backfill in batches. Neither sequence message calls the statement standard usage any more; the `SET DEFAULT` one says it applies to new rows only and rewrites nothing. The section now also specifies the `SET DEFAULT` findings and lists their three messages, and no longer lists `now()`, `current_timestamp` or `CREATE TABLE`, which the rule never reported. |
| 1.54    | 2026-12-13 | Merged PGM303 (`DELETE FROM` existing table in migration) into PGM302 and removed it as a rule (3.0, breaking) (#567). The two were one rule with one piece of advice. PGM302 reports `UPDATE` and `DELETE` on an existing table: MINOR as before when the statement has a `WHERE` clause, MAJOR when it has none, with a message of its own. Only the presence of the clause is read. The MINOR findings of a unit are kept once per table across both statements, so a filtered `UPDATE` and a filtered `DELETE` of one table give one finding where they gave two; every statement without a `WHERE` clause is reported. The MINOR `UPDATE` message says the row locks are held until the transaction ends, where it said for the full statement duration. `UpdateTable` and `DeleteFrom` get `has_where_clause` (§3.2). PGM303 is listed with the removed rules in §4.1 and is not mapped to PGM302: a suppression comment naming it suppresses nothing. |
| 1.55    | 2026-12-13 | `[migrations] transaction_mode` replaces `[migrations] run_in_transaction` (3.0, breaking, #353). Its values say how the runner sends a plain SQL file to PostgreSQL: `"one_query_per_file"` (golang-migrate unless `x-multi-statement` is on), `"one_statement_at_a_time"` (golang-migrate with `x-multi-statement=true`) and `"one_transaction_per_file"` (a runner that wraps each file in a transaction), which stays the default, so a configuration without the key gets the findings it got. `one_query_per_file` is new: under it PGM003 does not report a `CONCURRENTLY` statement alone in its file, reports one in a file of several statements with a message of its own, and PGM024 treats a file of several statements as one transaction. `run_in_transaction` is a config error (exit 2) whose message names the `transaction_mode` to write for the value it had, or says to delete the line under `strategy = "liquibase"`, which never read it, and next to a `transaction_mode`; it is not mapped, as `true` was in use with two meanings. PGM003's tool-transaction message names the new key and its two golang-migrate values. |
| 1.56    | 2026-12-13 | PGM024 reports at two severities (3.0, breaking) (#564). A finding is MAJOR when its transaction locks one partitioned parent, where it was CRITICAL: that ACCESS EXCLUSIVE lock is brief. It stays CRITICAL when its transaction locks two or more parents the rule reports, the findings that carry the several-parents sentences, and every finding of such a transaction is CRITICAL, the first one included. The rule's default severity is now MAJOR, so in SARIF its default level is `warning`, while a CRITICAL result still has level `error`. A run with the default `--fail-on critical` no longer fails on a transaction that locks one parent; `--fail-on major` still does. Per-unit dedup (`dedup_findings`) keeps, per rule and dedup key, the first finding at the key's highest severity, where it kept the first finding: a parent locked alone in one transaction of a unit and with another parent in a later one is reported at CRITICAL, with the several-parents sentences, which the earlier MAJOR finding used to hide. No other rule reports one dedup key at two severities, so nothing changes for them. |
| 1.57    | 2026-12-13 | PGM010 reports only a unique constraint or unique index of several columns where other columns remain after the statement (3.0, breaking) (#570). Dropping the only column of a single-column `UNIQUE` drops a constraint with nothing left to constrain, which is the intent: 7 of 10 sampled findings on real histories were noise. A statement that drops every column of the constraint is not reported either. Remaining columns are judged after the statement, so columns dropped by separate statements of one unit are reported at the first. The message names the key and the remaining columns, and says `unique index` for an index that backs no constraint. Severity stays MINOR. PGM011 is unchanged. |
| 1.58    | 2026-12-13 | Raised PGM508 (duplicate or redundant index) from INFO to MINOR (3.0, breaking) (#561). On real migration histories one service later dropped 108 of the 115 indexes the rule named, so the finding is one to act on, and since 1.48 the rule no longer calls indexes duplicates that differ in sort order, operator class, collation or `INCLUDE` columns. A run with `--fail-on minor` now fails on a PGM508 finding in an up migration; `--fail-on major` and the default `--fail-on critical` are unaffected. In SARIF the rule's level stays `note`. The triggers and messages are unchanged. |
| 1.59    | 2026-12-13 | `[migrations] transaction_mode` defaults to `"one_query_per_file"`, was `"one_transaction_per_file"` (3.0, breaking, #353). A configuration without the key is linted as golang-migrate sends files as it ships: PGM003 no longer reports a `CONCURRENTLY` statement alone in its file, reports one in a file of several statements with the implicit-transaction message, and PGM024 names the parents a file of several statements locks together as before. Where the default is wrong for the runner it shows as a PGM003 finding whose message names the line to add for a runner that sends one statement at a time (`transaction_mode = "one_statement_at_a_time"`) or runs each file in a transaction (`"one_transaction_per_file"`), where the old default reported every `CONCURRENTLY` statement of a golang-migrate repository. A runner that wraps each file in a transaction sets `transaction_mode = "one_transaction_per_file"` to keep the findings it had. Liquibase is unchanged: the bridge gives the setting per changeset and the `update-sql` loader treats every changeset as run in a transaction. PGM003's implicit-transaction message says that the file is linted as one query and that this is the default, its tool-transaction message addresses a configuration that sets `"one_transaction_per_file"`, and the `run_in_transaction` config errors say to delete the line for golang-migrate without `x-multi-statement`. |
| 1.60    | 2026-12-13 | PGM505 does not report the rename of a column that an `ADD COLUMN` earlier in the same migration unit added (#574). No deployed code uses such a column, and the add, backfill and swap written as one migration ends in such a rename. The column is followed through the unit's renames and stops counting as added when the unit drops it. A column added by an earlier migration is still reported, also when that migration is part of the same change (known limitation). |
| 1.61    | 2026-12-13 | A table the linter has not seen created counts as an existing table (3.0, breaking) (#572). A statement on a table that no replayed migration and no changed file creates got no existing-table finding, though such tables are a project's oldest: on one real history 104 of 171 changesets touched one. `LintContext::is_existing_table` now holds for such an unseen table, so PGM001, PGM004, PGM005, PGM007, PGM008, PGM009, PGM013 to PGM019, PGM021, PGM024 (`CREATE TABLE ... PARTITION OF`), PGM201 to PGM204, PGM302, PGM504 and PGM505 report it, and PGM020 reports it at MINOR, was INFO. Each such finding, and the PGM006 and PGM501 findings that were already reported, ends with the unseen-table note: `The linter has not seen '{table}' created in the migration history: it assumes the table exists and knows nothing else about it.` Rules that report what the catalog shows stay silent: PGM002, PGM010, PGM011, PGM016, PGM017 and PGM107 with `USING INDEX`, PGM024 for `DROP TABLE`, PGM508. PGM501 on an unseen table says `has no covering index that the linter knows of`. A name the history has seen and holds no table for is not unseen: the catalog remembers the names of dropped and renamed-away tables (`Catalog::has_seen_relation`), and the new IR node `CreateTableAs` (`CREATE TABLE ... AS`, `SELECT ... INTO`, `CREATE MATERIALIZED VIEW`, all `Ignored` before) records the relation's name without modelling it (#437 stays open) and makes it a new table in the changed files that create it. No configuration switch. New §4.2 section "Existing, new and unseen tables". Only statements written for a table are read as on one: `ALTER VIEW`, `ALTER MATERIALIZED VIEW`, `ALTER FOREIGN TABLE`, `ALTER SEQUENCE` and `ALTER TYPE`, which the parser used to turn into `AlterTable` or `RenameColumn` nodes, are `Ignored`, and the new IR node `CreateOtherRelation` records the name of a view, sequence, foreign table or composite type the history creates, so `ALTER TABLE` on one is not reported. A name in `pg_temp` is never unseen. Neither is an unqualified name under which the same unit creates a temporary table, so `DROP TABLE IF EXISTS tmp_ids; CREATE TEMPORARY TABLE tmp_ids (...)` is not reported. `CreateTableAs` carries `if_not_exists`, and such a statement on a table in the catalog does not make it new. Grouping (§7.3) keeps findings with the note apart from findings without it. PGM504 judges an unseen table by the catalog just before the rename, so the rename-away in a table swap is reported, and a name a changed file renames a new table to is a new table's in later changed files. When PGM007 does not know the old type and there is no `USING` expression, its message says the linter cannot tell whether the change rewrites the table. Known limitations, among them that replay keeps no indexes, CHECK constraints or column types for an unseen table, are listed in §4.2. |
| 1.62    | 2026-12-13 | PGM107 reports only a single-column primary key of type `integer` or `smallint` that a sequence fills (3.0, breaking) (#565): a `serial` or `smallserial` column, an identity column, or a column with a `nextval()` default. It reported every `integer` or `smallint` member of any primary key, and on real migration histories 123 of 158 findings were on keys no sequence feeds (tenant ids, members of composite keys, hand-numbered lookup tables), which cannot run out. A primary key of several columns is no longer reported, also when a sequence fills one of its members (a known limitation). #391's own example, `ADD COLUMN id int NOT NULL, ADD PRIMARY KEY (id)`, stays silent, as no sequence feeds the column. Severity stays MAJOR and the message is unchanged. `ALTER TABLE ... ADD PRIMARY KEY` now also reads a column the statement itself adds, retypes or gives a default (#391), so `ADD COLUMN id serial PRIMARY KEY` and `ADD COLUMN id serial, ADD PRIMARY KEY (id)` are reported, on an unseen table too (without the unseen-table note), and `ALTER COLUMN id TYPE bigint, ADD PRIMARY KEY (id)` is not. A column the table holds decides before the statement's `ADD COLUMN` of the same name, unless the statement drops it. With `USING INDEX` the index must have one column. The catalog records whether a column was created as an identity column (`ColumnState::is_identity`). Known limitations, among them `ALTER COLUMN ... ADD GENERATED ... AS IDENTITY` and a `nextval()` default set after the key exists, are listed with the rule. |
| 1.63    | 2026-12-13 | A statement that fails to parse is reported, and no longer hides its file (3.0, breaking) (#352). Parsing is per statement: when a file does not parse as a whole it is split at its semicolons and each statement is parsed on its own, so the statements that parse are linted and replayed, where the whole file used to be skipped without a finding or a warning (§3.2). Added PGM028 (statement fails to parse, CRITICAL), one finding per such statement of a changed file, on the statement's lines; it is suppressed, disabled, grouped and counted for `--fail-on` like any other finding. Breaking: a run over a changed file with such a statement now has a CRITICAL finding and, with the default `--fail-on`, exits 1 where it exited 0, and the file's other statements now get their findings. A statement of a replayed file that fails to parse gives a warning on stderr and no finding, so an old file does not fail later runs (§8). Replay still skips such a statement and records nothing about it. The same holds for the SQL of a Liquibase changeset. A statement that holds an unresolved `${...}` or `{{...}}` placeholder gets a message that names it, and a file that cannot be split into statements gets a message that says so with the scanner's error. |
| 1.64    | 2026-12-13 | PGM501 judges a foreign key's coverage at the end of its source file (#566). A foreign key that one unit adds and leaves uncovered is not reported when a later unit of the same file, such as the next changeset of a Liquibase changelog file, gives it a covering index. Each changeset is a unit of its own, so the rule reported the usual changelog that adds the foreign keys in one changeset and the indexes in the next: 23 of 250 findings on real histories, all false. An index counts when it exists after the last changeset of the key's file; one created after that does not, and plain SQL files, one unit each, are judged as before. The key is followed through later renames of its table, its constraint and its columns, and is not reported when it or its table is dropped by the end of the file. A key on an unseen table stays reported, as no catalog holds an index of such a table. The drop check (trigger 2) stays per unit; the Catalog lookup bullet and a known limitation record what the end-of-file check leaves out. |
| 1.65    | 2026-12-13 | Merged PGM202 (`DROP TABLE CASCADE` on existing table) into PGM201 and PGM204 (`TRUNCATE TABLE CASCADE` on existing table) into PGM203, and removed both as rules (3.0, breaking) (#568). A statement with `CASCADE` got two findings, one from each rule of the pair. PGM201 and PGM203 report MINOR as before without `CASCADE` and MAJOR with it, in one finding whose message says what `CASCADE` adds and lists the known FK dependencies as the removed rules did. The scope is unchanged: all four rules reported only an existing table (§4.2), and the `CASCADE` messages end with the unseen-table note on an unseen table, as those of PGM202 and PGM204 did. The MINOR findings are kept once per table as before; every statement with `CASCADE` is reported, as PGM202 and PGM204 reported it. PGM202 and PGM204 are listed with the removed rules in §4.1 and are not mapped to PGM201 and PGM203: a suppression comment naming one suppresses nothing. |
| 1.66    | 2026-12-13 | Renumbered PGM028 (statement fails to parse) → PGM902 (#606). The rule reports that the linter could not read a statement, not what the SQL does, so it belongs with the meta-behaviors and not with unsafe DDL. Its section moved from §4.2 to the new §4.4 (Meta-behavior Rules), and `--explain` and `--list-rules` are now §4.5 and §4.6. PGM9xx is a rule family again, with PGM902 its only rule (§4.1); rules are listed with it last. PGM901 is not reused: it is a removed rule, so a 2.x `rules.disabled` entry or suppression comment that names it would have turned the new rule off without a word. PGM028 was never released, so it is not a removed rule: it is an unknown ID again and the next free PGM0xx ID. Severity, triggers and messages are unchanged apart from the ID. |
| 1.67    | 2026-12-13 | Rule IDs are read in any letter case (#480). `--explain pgm001`, `disabled` and `enabled` under `[rules]`, and suppression comments (`suppress` and `suppress-file`, SQL and XML form) accept `pgm001` for `PGM001`; they matched the upper-case form only, so `--explain pgm001` exited 2 with `Unknown rule`, a lower-case ID in `[rules]` was a config error, and a lower-case ID in a suppression comment was warned about and suppressed nothing. The ID of a removed rule is read the same way: `pgm023` gives the warning and the `--explain` error of `PGM023`, and is accepted silently in a suppression comment. Output always shows the upper-case ID, and the message for an ID that names no rule shows it as written (§4.1, §4.5, §5.1, §6). The config error for such an ID in `[rules]` now names it, `unknown rule ID 'pgm999'` after the TOML location; it said `Matching variant not found`. Only the rule IDs changed: the directive `pgm-lint:suppress` is still matched exactly. |
| 1.68    | 2026-12-13 | Removed the `blocker` severity (3.0, breaking) (#475). There are four severities, `INFO < MINOR < MAJOR < CRITICAL` (§4.1). No rule reported at `blocker` and no setting raises a rule's severity, so `fail_on = "blocker"` was accepted and could never fail a run, and the `--fail-on` help left the value out while the config reference, the README and the error message listed it. `blocker` in `cli.fail_on` or as `--fail-on` is an error (exit 2) whose message says it was removed in 3.0 and names the valid values: `critical`, `major`, `minor`, `info`, `none` (§6). An unknown `--fail-on` value is rejected before anything is linted, and by `github-review` before it calls the GitHub API; it was rejected after the findings were reported, and by `github-review` after the comments were posted. The message for an unknown value starts `unknown severity '...' in cli.fail_on` or `for --fail-on`; it was `invalid fail_on value` and `Unknown severity`. |
| 1.69    | 2026-12-13 | A changed file that matches no migration gets a warning on stderr when it plausibly is a migration (#490). Such an entry of `--changed-files`, `--changed-files-from` or a pull request was dropped without a word, so a misspelled path, or a Liquibase changelog that nothing includes, gave a run that linted nothing and exited 0. Plain SQL: a `.sql` file that is not a down migration, inside a `migrations.paths` directory at any depth. Liquibase: a `.xml`, `.yaml`, `.yml`, `.json` or `.sql` file in the directory tree of a `migrations.paths` changelog that opens a changeset in its first 1 MiB or does not exist, so a changelog that only includes other files gets none. Every other changed file stays silent, as `github-review` passes all files of the pull request. The exit code is not affected, and `github-review` makes no workflow annotation of the warning. §3.4 has the rule and both messages. |
| 1.70    | 2026-12-13 | PGM502 reports a partitioned table without a primary key once, not once per partition (#611). A partition gets its primary key from its parent, so a finding on each partition of a parent without one said nothing the parent's finding did not. A table that is a partition when its unit ends gets no finding, whether it was created with `PARTITION OF` or attached in the unit that creates it, at any level of partitioning and also when the history never creates the parent (an `ATTACH PARTITION` to such a parent is read from the unit's statements, as replay records nothing for it). A table the unit detaches again is reported as an ordinary table, unless it was created with `PARTITION OF` under a parent that has a key or that the history never creates. The parent's key state is read at the end of the unit, not at the `DETACH`. The finding on a table created with `PARTITION BY` has its own message, which says that its partitions are not reported separately. PGM503 is unchanged. |
| 1.71    | 2026-12-13 | PGM501 judges a dropped covering index at the end of its source file too (#597). A unit that drops the last usable index covering a foreign key (trigger 2) is not reported when a later unit of the same file, such as the next changeset of a Liquibase changelog file, covers the key again, under the same or another index name, or drops the key, one of its columns or its table. Since 1.64 only an added key (trigger 1) was judged there, so a changelog that drops an index in one changeset and creates its replacement in the next was reported, though the same statements in one plain SQL file were not. Both triggers share the end-of-file catalog, built at most once per file, and the same judgement: the key is followed through later renames of its table, constraint and columns. A replacement created in a later file does not count, and plain SQL files, one unit each, are judged as before. Messages are unchanged. The end-of-file known limitation now records that two units of one file that each drop the key's coverage are both reported when the file ends with the key uncovered, that a later unit recreating the key's table with the key and no index gives two findings, and that a rejected table rename onto a taken name silences the drop. |
| 1.72    | 2026-12-13 | `github-review` reconciles its pull request comments instead of deleting and reposting them on every run (#382), described in the new §7.5. An unchanged finding keeps its inline comment untouched, with the thread's replies and resolved state; only findings without a comment are posted, as one review without a body, and a run with nothing new submits no review. A finding is identified by a key in the comment's hidden marker (rule, file and message, with a line number in the message left out) and takes the comment with that key within the lines of its statement, where GitHub moves it along with the diff. The comment of a finding that is gone is deleted, or, when its thread has replies, edited to say so. The summary comment is edited only when its body changes, and duplicates of it are deleted. A comment is the tool's own only when its body has the exact shape the tool writes, so quoted copies and markers of an unknown form are left alone. A comment that is already gone when it is edited or deleted is not an error, and a refused edit or deletion of one comment is a warning that does not stop the run. Earlier, every run deleted all inline comments and submitted a new review with a body, which left one review entry per push in the conversation, notified subscribers each time and reopened resolved threads. The last `github-review:` stderr line now says what the run changed. |
| 1.73    | 2026-12-13 | PGM006 reports `ADD COLUMN` of an identity column (`GENERATED { ALWAYS \| BY DEFAULT } AS IDENTITY`) or a stored generated column (`GENERATED ALWAYS AS (expr) STORED`) on an existing table at CRITICAL (3.0, breaking) (#399). Both rewrite the table under the ACCESS EXCLUSIVE lock of the `ALTER TABLE`, as `ADD COLUMN ... serial` does, and no rule reported it: replacing the `serial` that PGM006 reports with the identity column PGM105 recommends removed the finding and kept the rewrite. Each has a message of its own; neither calls the column's value a volatile default. A virtual generated column is not reported, nor is one with neither `STORED` nor `VIRTUAL`, which the PostgreSQL 18 grammar reads as virtual, nor `ALTER COLUMN ... ADD GENERATED ... AS IDENTITY`, which rewrites nothing (`verify/tests/rewrites/pgm006_make_column_identity.sql`). New tables and unseen tables are handled as for the rule's other findings. The rule's title is now `Volatile default, identity or stored generated column on existing table`. `GeneratedColumn::Expression` is split into `StoredExpression` and `VirtualExpression`. Measured on PostgreSQL 14 to 19 in `verify/tests/other/pgm008_add_column_generated.sql` (18 and 19: `pgm008_add_column_generated_virtual.sql`). |
| 1.74    | 2026-12-13 | Added `[liquibase] search_paths` (#609): one or more resource roots for changelogs whose includes are written relative to the classpath, the Spring Boot layout. Each `migrations.paths` entry is opened by its path relative to the root that contains it and its includes resolve against the roots; the bridge takes them as `--search-path` arguments and names the root each file was found in, and `update-sql` takes them as Liquibase's `--search-path`. Findings and `--changed-files` keep the paths of the files on disk, and the warning for a changed file that matched no migration covers every changelog under a root. A root that is missing, empty or not a directory, a changelog under no root, and a root with a comma under `update-sql` are config errors (exit 2). A bridge JAR older than this release ends the run (exit 2) under `strategy = "bridge"`; under `"auto"` the run prints a warning when `update-sql` loads the changelogs. The bridge exits 2 on an argument it does not know. Without the key nothing changes. |
| 1.75    | 2026-12-13 | `github-review` comments carry a scope, and a run reconciles only the comments of its own scope (#614, §7.5). Two runs on one pull request, such as one job per service of a monorepo, each took the other's comments for their own, found no finding for them and deleted them, and overwrote or deleted the other's summary comment. The markers are now `<!-- pg-migration-lint:inline scope={scope} key={key} -->` and `<!-- pg-migration-lint:summary scope={scope} -->`. The scope is `--comment-scope` (new, with the Action input `comment-scope`) or else where the run lints, relative to the repository root: the `--config` file when one is given other than the default one, the working directory otherwise, `.` at the root. The config file is named by its path as written, never by what a symlink there points to. Anything but ASCII letters, digits, `.`, `_`, `/` and single `-` is written `%XX` in the marker, and that token is at most 200 bytes: a longer `--comment-scope` is an error (exit 2), and a longer derived scope ends in a hash. A scope derived from outside the repository root is an absolute path and gets a warning on stderr. Each scope has its own summary comment, whose title names every scope but `.`. A comment without a scope, from an earlier release, is owned by whichever run lists it first, and gets that run's scope when a finding takes it. The first `github-review:` stderr line names the scope. |
| 1.76    | 2026-12-13 | The GitHub Action installs the Liquibase bridge JAR (#610). Releases publish `liquibase-bridge.jar.sha256` next to the JAR, from 3.0.0 on. The Action's new `bridge` input (default `false`) installs the JAR of the same release as the binary, verified against that checksum, and sets `PG_MIGRATION_LINT_BRIDGE_JAR` to its path; a JAR that cannot be verified, or a release older than 3.0.0, fails the step with nothing installed (§10). The linter reads the variable as the default of `liquibase.bridge_jar_path`: a path in the config file wins, then the variable, then `tools/liquibase-bridge.jar`, and `--validate-config` names what set the path (§6). A `java` that is not on `PATH` is reported with the fix, `actions/setup-java`, instead of the operating system's "No such file or directory", a missing JAR that the variable named is reported with the variable, and an `auto` run that falls back to `update-sql` after the bridge at that JAR failed prints a warning (§2.2). Earlier, a Liquibase repository added its own download step with a second version number and no integrity check. |
| 1.77    | 2026-12-13 | The bridge reports the statements of formatted SQL, YAML and JSON changelogs on their lines of the file (#612). It reported such a changeset at line 1, so every finding was numbered from the start of its changeset: text and SARIF locations were wrong and `github-review` comments landed on the wrong line or in the summary. `xml_line` is now the `--changeset` line or the line of the `changeSet` key, and `sql` is laid out so that its line N is line `xml_line + N - 1` of the file: a formatted SQL statement on the line it starts on, a statement of a YAML or JSON change on the line that names the change, a statement of a `sql` change written as a block on its own line (§9). With file lines, `pgm-lint:suppress` works in these formats (§5.1): directly above a `--changeset` line or a `- changeSet:` line it covers the changeset, directly above a statement or a change it covers that one, and a YAML file takes the directives as `#` comments, each covering the YAML node below it. A unit without a changeset line (`update-sql`, an older bridge JAR, a formatted SQL file linted as plain SQL) sees the same directive targets as before: a directive above a `--changeset` line targets the next statement, and a `#` directive targets nothing. A changeset the bridge does not find in its file is reported on line 1 of the file, with one warning on stderr (§9). XML changelogs and `update-sql` are unchanged, except that `# pgm-lint:suppress-file` in a YAML changelog is read with every strategy. The bridge's JSON has no new field: a bridge JAR from before this release with this linter reports as before, and this JAR with an older linter reports the new lines. |
| 1.78    | 2026-12-13 | The bridge runs nothing from a changelog (§2.2). It ran the command of an `executeCommand` change when it generated the change's SQL, and Liquibase constructed classes a changelog names while the bridge parsed it: that of a `customChange`, of an `includeAll` `filter` or `resourceComparator`, and of a value written `text!{some.Class}`. The bridge now generates SQL as `liquibase update-sql` does, with a logging executor registered for its offline database, never asks an `executeCommand` or `customChange` for its statements, replaces Liquibase's `customChange` by one that loads no class, loads no class an `includeAll` names, and refuses a changelog with a `text!{class}` value or an `includeAll` `filter`: it exits with status 3, and the run ends with exit 2 under `strategy = "auto"` as well, where such a changelog is not handed to `update-sql`. An `executeCommand` or `customChange` is left out with one stderr line, `Warning: Skipped change '{change}' of changeset '{id}' ({file}): the bridge does not run commands or custom code of a changelog; the change has no SQL`, and the other changes of its changeset are emitted; an `output` change prints nothing and no longer drops its changeset. A changelog with a `customChange` whose class the bridge does not have now loads. `liquibase.secureParsing` is pinned on. Preconditions were never evaluated and are not now. The section also records what the bridge does not control: an older JAR, the `update-sql` strategy, `..` in include and property-file paths, and environment variables substituted into `${...}`. `update-sql` is unchanged. |
| 1.79    | 2026-12-13 | The bridge skips a change whose SQL it does not have, not its whole changeset (#594). A changeset that holds a `createTable` and a `loadData` was skipped as a whole, because Liquibase throws on the `loadData` in the bridge, so the table never reached the catalog and later statements on it were reported as on a table the linter has not seen created. The bridge now takes SQL per change. A change whose SQL is in a file the bridge does not read (`loadData`, `loadUpdateData`, `sqlFile`, `createProcedure` and `createView` with `path`) and a change for which Liquibase throws (`stop`, others) contribute no statement and are named with their changeset on one stderr line, `Warning: Skipped change '{change}' of changeset '{id}' ({file}): {reason}`; the other changes of the changeset are emitted on the lines they would have had (§2.2). The skipped change's SQL is still neither linted nor replayed: the rows of a `loadData` get no PGM301 finding, and the SQL of a `sqlFile` is still missing from the catalog (#623). Changesets that were skipped as a whole now contribute their other changes, so a run can report findings on them, and on later statements, that it did not report before. `update-sql` is unchanged. |
| 1.80    | 2026-12-13 | `ALTER TABLE ... DETACH PARTITION ... FINALIZE` is replayed as a detach (#621). The parser mapped only the plain and `CONCURRENTLY` forms to `DetachPartition` and left `FINALIZE`, which PostgreSQL parses as a subtype of its own, as `Other`, so replay kept the child's `parent_table`. Rules then took the detached table for a partition: PGM502 did not report it when it had no primary key, and PGM024 reported a later `DROP TABLE` of it as locking the parent, also in the same unit. `AlterTableAction::DetachPartition` now carries `mode: DetachPartitionMode` (`Plain`, `Concurrently`, `Finalize`) in place of `concurrent: bool`. PGM004 reports only `Plain` and PGM003 only `Concurrently`, so neither reports `FINALIZE`: it takes SHARE UPDATE EXCLUSIVE on the parent (measured by hand on PostgreSQL 14.24, 16.15 and 18.6 in review, not in `verify/`) and may run in a transaction block (PostgreSQL source, not measured in `verify/`). PGM501 treats it as it does every detach: the detached table no longer counts its former parent's index. |
| 1.81    | 2026-12-13 | The PGM503 section states the partition exemption the rule already had (#622); no behaviour change. A partition whose parent has a primary key when its unit ends is not reported, nor is a table created with `PARTITION OF` a parent the catalog does not have. The section also lists the partitions the rule does report: one whose parent has no key of its own, including a parent that is itself a partition of a table with a key, and a table attached to a parent the catalog does not have. A table created with `PARTITION OF` a parent the unit then renames is not reported whatever that parent's key, a known limitation. |
| 1.82    | 2026-12-13 | The warning for a changed file that matched no migration is visible on the pull request and quieter (#618, follows 1.69). `github-review` also prints it as a `warning` workflow annotation on the file, on stdout: at most 4 per run, the fourth being `N more changed files look like migrations and were not linted, see the job log` when more than 4 files are warned about, so that at least 6 of the 10 annotations the runner keeps per level and step are left for the findings of a run that cannot post comments. `github-review` leaves out the files the pull request deletes (status `removed`), which used to get the warning. Under Liquibase a file that does not exist no longer gets the warning, as a deleted `package.json` beside a master changelog at the repository root got it; a misspelled changelog path in `--changed-files` is thereby no longer warned about, and the Liquibase message loses its last sentence, `A deleted file needs no linting.` A control character in the file's name, and the line and paragraph separators U+2028 and U+2029, are printed as their escape sequences (`\n`, `\u{2028}`), so the stderr warning is one line whatever the file is named; the annotation's message has them the same way, and so has its `file=` property, but for the carriage return and line feed, which are percent-encoded there like `%`, `:` and `,`. Plain SQL is unchanged for `--changed-files`. §3.4 and §7.5. |
| 1.83    | 2026-12-13 | The PGM503 section states which tables the rule judges (#645); no behaviour change. It skips temporary tables, as PGM502 does, and judges only the tables the unit has a `CREATE TABLE` of, as they stand when the unit ends: a `UNIQUE` constraint, unique index or `NOT NULL` that a later statement of the unit adds counts, one that it drops again does not, and a table from an earlier migration that gets one in the unit gets no finding, unless the unit also has a `CREATE TABLE IF NOT EXISTS` of it. The section also says that a unique index (btree, not partial, no expressions) counts like a `UNIQUE` constraint. A `CREATE TABLE pg_temp.name` without `TEMPORARY` is not taken for temporary. A table the unit renames after its `CREATE TABLE` is not reported by this rule and PGM502 reports it instead (#434), a known limitation. The rule's markdown opens as PGM502's does and says that temporary tables are excluded. |
| 1.84    | 2026-12-13 | PGM006 reports `ALTER COLUMN ... SET EXPRESSION AS (expr)` on an existing table at CRITICAL (3.0, breaking) (#627). The statement (PostgreSQL 17+) computes and stores the new expression of a stored generated column for every existing row, so it rewrites the table and rebuilds every index of it under the ACCESS EXCLUSIVE lock of the `ALTER TABLE`, as adding the column does, and no rule reported it. On a virtual generated column it rewrites nothing, and the statement does not say which kind the column is: the catalog now records whether a column was declared virtual (`ColumnState::is_virtual_generated`, from `GENERATED ALWAYS AS (expr) VIRTUAL` or neither keyword), and the rule skips such a column, judged as the unit's earlier statements leave it. Every other column is reported, among them a column the catalog does not have and every column of an unseen table, with a message that says the linter cannot tell the column's kind. With `ONLY` on a partitioned table the statement changes the parent alone, rewrites nothing and leaves the existing partitions on the old expression, so it is not reported, unless an index of the table depends on the column (key column, key expression, `INCLUDE` column, partial index `WHERE` clause, or a constraint's index): the statement then leaves that index unreadable on every existing partition, so that with a btree index reads and writes on the partition fail until it is reindexed, and the rule reports it with a third message. Replay now renames a column in the `WHERE` clause of a partial index on `RENAME COLUMN`, so that the lookup follows a rename. New tables are handled as for the rule's other findings. `DROP EXPRESSION` rewrites nothing and is not reported. New IR action `AlterTableAction::SetExpression { column_name }`, which was `Other`; replay changes nothing for it, as the column's kind stays what it was. The rule's title is unchanged. Measured on PostgreSQL 17 to 19 in `verify/tests/rewrites/pgm006_set_expression_rewrite.sql` (virtual, 18 and 19: `pgm006_set_expression_virtual.sql`); PostgreSQL 14 to 16 reject the statement as a syntax error. |
| 1.85    | 2026-12-13 | The function volatility table (PGM006) and the reserved word list (PGM509) are generated from PostgreSQL 19, not 18 (#654). Reserved words: no change, PostgreSQL 18.6 and 19.0 reserve the same 101 words, and that list is the union over PostgreSQL 14 to 19 (only `system_user` differs, reserved from 16). The five keywords new in 19 (`ignore`, `lsn`, `repack`, `respect`, `wait`) are unreserved. Volatility: no function changed volatility between 18.6 and 19.0. 42 names are new and no longer unknown functions to PGM006: 26 immutable and 8 stable ones, which get no finding (among them `error_on_null`, `uuid`, `oid8`, `tid_block`, `tid_offset`, `to_regdatabase`), and 8 volatile ones, CRITICAL on `ADD COLUMN` (`pg_restore_extended_stats`, `pg_clear_extended_stats`, `pg_get_multixact_stats`, `pg_get_dsm_registry_allocations`, `pg_stat_get_lock` and three `binary_upgrade_*` functions). 31 names PostgreSQL 19 removed are unknown functions now (INFO): the 30 `MULE_INTERNAL` conversion functions (`latin1_to_mic`, `mic_to_sjis` and the like, immutable, not callable from SQL as they take an `internal` argument) and `binary_upgrade_logical_slot_has_caught_up` (volatile). The lists come from the newest supported version alone; the PGM006 and PGM509 sections say what that means for PostgreSQL 14 to 18, including the known limitation for `timezone(text, time with time zone)` on PostgreSQL 14, which is not new. The parser stays on the PostgreSQL 18 grammar. |
