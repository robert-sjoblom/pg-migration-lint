# pg-migration-lint — Specification v1

## 1. Overview

A Rust CLI tool that statically analyzes PostgreSQL migration files for common safety and correctness issues. It builds an internal table catalog by replaying the full migration history, then lints only new/changed files. Output is consumed by SonarQube (Generic Issue Import JSON) and GitHub Code Scanning (SARIF).

### Non-goals for v1

- SonarQube native plugin (deferred; external tool + import format)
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

- Individual `.up.sql` / `.down.sql` files (go-migrate convention)
- `_down.sql` suffix convention (e.g., `V001__create_users_down.sql`)
- Single-file-with-many-statements (`;`-delimited)
- Standalone `.sql` files

Down migrations are detected by filename suffix: the stem (filename minus `.sql` extension) must end with `.down` or `_down`. Files that merely contain "down" elsewhere in the name (e.g., `downtown_orders.sql`) are not treated as down migrations.

A down migration undoes a migration rather than following it, so it never changes the replayed schema (§3.3): every migration after it is linted against the schema the up migrations build. A changed down migration is linted against the schema right after its up migration: `catalog_before` is the catalog there, and `catalog_after` and `tables_created_in_change` add the down migration's own effect in copies that are dropped once its rules have run. Its findings are capped to INFO (PGM901).

The up migration of a down migration is found by filename, in the same directory only. For `X.down.sql` it is `X.up.sql`, or else `X.sql`; for `X_down.sql` it is `X_up.sql`, or else `X.sql`. The loader moves each down migration to directly follow its up migration in the order the files are replayed and linted in, wherever its filename sorts (a go-migrate `000001_create_users.down.sql` sorts before `000001_create_users.up.sql`), so linting only a changed down file still replays the history through its up migration first. No other file changes place.

- Names are compared as written (case-sensitive, like the `down` marker); the `.sql` extension matches in any case.
- A file that is itself a down migration is never an up migration: `X_down_down.sql` does not pair with `X_down.sql`.
- Two down migrations of one up migration (`X.down.sql` and `X_down.sql` next to `X.sql`) both follow it, in filename order, and each is linted against the schema right after it.
- A marker pairs only with the same separator: `X.down.sql` does not pair with `X_up.sql`, nor `X_down.sql` with `X.up.sql`.
- A file with the same name in another directory is not an up migration, even when both directories are configured in `migrations.paths`.

- **Down migration without an up migration**: it keeps its filename sort position and is linted against the schema there. When it is linted, a warning on stderr names the file and says that no up migration with the matching name was found, that it is treated as a down migration (findings capped to INFO, changes not applied to the schema later migrations are linted against), and that a forward migration should be renamed. Nothing is printed for one that is not linted (not in `--changed-files`).
- **Limitation, forward migrations named like a down migration**: detection goes by filename only, so a forward migration whose stem ends in `_down` or `.down` (`V012__scale_down.sql`, `V004__wind_down.sql`, `V010__cool_down.sql`) is treated as a down migration. Its findings are capped to INFO, and its changes are left out of the schema every later migration is linted against, so later migrations are linted against a schema without them. Such a file has no up migration, so linting it prints the warning above. Rename it so its stem no longer ends in `_down` or `.down`.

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
     Rust shells out to `java -jar liquibase-bridge.jar --changelog <path>` and parses the output. This gives exact changeset-to-SQL traceability with precise line mapping back to the XML source. Requires a JRE, which is already present in CI environments that use Liquibase.

  2. **Secondary**: invoke `liquibase update-sql` directly if the bridge jar is unavailable but the Liquibase binary exists. Less structured output (raw SQL without changeset-to-line mapping), parsed heuristically.

- Single XML files containing multiple `<changeSet>` elements are supported across both strategies.

- **Rollback blocks**: neither loader emits rollback SQL, so it is neither linted nor replayed. The bridge generates a changeset's `sql` from its forward changes only (`ChangeSet.getChanges()`), and `update-sql` prints the SQL that `update` runs. The contents of a `<rollback>` element (inline SQL, nested changes such as `<sql>`, `<sqlFile>` or `<createTable>`, a `changeSetId`/`changeSetAuthor` reference to another changeset, or an empty `<rollback/>`) and the rollback Liquibase derives for changes like `createTable` are used only by Liquibase's rollback commands (such as `rollback` and `rollback-sql`), and never reach a migration unit. A changeset that holds only a `<rollback>` produces no unit. Every Liquibase unit is therefore a forward unit with `is_down: false` (`tests/fixtures/repos/liquibase-rollback`, checked for both loaders in `tests/bridge.rs`).

- **Limitation — `update-sql` rejects duplicate changeset includes**: If a master changelog `<include>`s the same file more than once (duplicate `<include>` directives), `liquibase update-sql` fails validation with "changesets had duplicate identifiers". The bridge jar handles this correctly. In production Liquibase, duplicates are silently skipped via the DATABASECHANGELOG tracking table, so these changelogs are valid and will apply without error. This is a known fidelity gap: `update-sql` runs without a database and applies stricter validation than the real Liquibase runtime. When the bridge jar is available, prefer it for this reason.

### 2.3 Migration ordering

Configured explicitly per project (not inferred):

```toml
[migrations]
strategy = "liquibase"  # or "filename_lexicographic"
```

- `liquibase`: order derived from changelog include order
- `filename_lexicographic`: sorted by filename (go-migrate convention)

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
│   Grouping   │  Merges repeated findings per rule and file (§7.4)
└────┬─────────┘
     │
     ▼
┌──────────┐
│ Reporter │  SARIF, SonarQube JSON, text, --explain
└──────────┘
```

Suppression comments (§5) and per-unit dedup run on each unit's findings before grouping.

### 3.2 Intermediate Representation (IR)

The SQL AST from `pg_query` is transformed into a higher-level IR before rules execute. This decouples rule logic from parser internals and simplifies future rule authoring.

IR node types (non-exhaustive):

| IR Node | Source AST |
|---|---|
| `CreateTable { name, columns, constraints, persistence, partition_by, partition_of }` | `CreateStmt` |
| `AlterTable { name, actions[] }` | `AlterTableStmt` (objtype = ObjectTable) |
| `CreateIndex { index_name, table_name, columns, unique, concurrent, if_not_exists, where_clause, only, access_method }` | `IndexStmt` |
| `DropIndex { index_name, concurrent, if_exists }` | `DropStmt(OBJECT_INDEX)` |
| `DropTable { name, if_exists, cascade }` | `DropStmt(OBJECT_TABLE)` |
| `DropSchema { schema_name, cascade, if_exists }` | `DropStmt(OBJECT_SCHEMA)` |
| `AlterIndexAttachPartition { parent_index_name, child_index_name }` | `AlterTableStmt` (objtype = ObjectIndex, AT_AttachPartition) |
| `RenameTable { name, new_name }` | `RenameStmt` (ObjectTable) |
| `RenameColumn { table, old_name, new_name }` | `RenameStmt` (ObjectColumn) |
| `RenameIndex { index, new_name }` | `RenameStmt` (ObjectIndex) |
| `RenameConstraint { table, old_name, new_name }` | `RenameStmt` (ObjectTabconstraint) |
| `Cluster { table, index }` | `ClusterStmt` |
| `VacuumFull { table }` | `VacuumStmt` (FULL option) |
| `Reindex { kind, target, concurrent }` | `ReindexStmt` |
| `InsertInto { table_name }` | `InsertStmt` |
| `UpdateTable { table_name }` | `UpdateStmt` |
| `DeleteFrom { table_name }` | `DeleteStmt` |
| `TruncateTable { table_name, cascade }` | `TruncateStmt` |
| `TransactionControl(Begin \| Commit \| Rollback)` | `TransactionStmt` (BEGIN/START, COMMIT/END, ROLLBACK/ABORT) |

`AlterTableAction` variants: `AddColumn`, `DropColumn`, `AddConstraint { constraint, origin }`, `AlterColumnType`, `SetNotNull`, `DropNotNull`, `SetDefault`, `DropDefault`, `DropConstraint`, `ValidateConstraint`, `AttachPartition`, `DetachPartition`, `DisableTrigger`, `Other`.

`AddConstraint` carries a `ConstraintOrigin` naming the subcommand the constraint was written in: `AddColumn` for a column constraint written inline in an `ADD COLUMN` (`ADD COLUMN b int UNIQUE`), `AddConstraint` for an `ADD CONSTRAINT` subcommand (`ADD UNIQUE (b)`). A constraint with origin `AddColumn` directly follows the `AddColumn` it was written in, with that column's other inline constraints, in written order. Rules treat both origins alike. Replay uses the origin because Postgres names the constraints of one `ALTER TABLE` in pass order (`USING INDEX` constraints, then other index-backed ones, then CHECK and FOREIGN KEY), and within a pass names the constraints of each `ADD COLUMN` in turn (its CHECKs before its FOREIGN KEYs) before any `ADD CONSTRAINT`'s, which decides which of two colliding generated names gets the numeric suffix (`verify/tests/naming/collision_order.sql`).

**Constraint normalization**: Postgres supports both inline (`CREATE TABLE foo (baz int PRIMARY KEY)`) and table-level (`CREATE TABLE foo (baz int, PRIMARY KEY (baz))`) syntax for PK, FK, UNIQUE and CHECK constraints. These land in different places in the `pg_query` AST (`ColumnDef.constraints` vs `CreateStmt.tableElts`). The parser promotes every inline constraint to a `TableConstraint`: into `CreateTable.constraints`, in written order among the table-level ones, or, for `ALTER TABLE ... ADD COLUMN`, into `AddConstraint` actions with origin `AddColumn` right after the column's `AddColumn`. An inline PK is therefore in both places: `ColumnDef.is_inline_pk` flags it, and it is also a `TableConstraint::PrimaryKey`. Replay and the rules read only the `TableConstraint`, so both syntaxes produce identical `TableState`, and rules never deal with the syntactic variant.

**Not-null table constraints**: The parser uses the PostgreSQL 18 grammar (libpg_query 18, through the `pg_query` crate). PostgreSQL 18 also accepts a not-null constraint as a table constraint, `[CONSTRAINT name] NOT NULL col [NOT VALID] [NO INHERIT]`, in `CREATE TABLE` and in `ALTER TABLE ... ADD`. The IR has no not-null constraint, so the parser maps it onto the column forms:
- In `CREATE TABLE` it sets `nullable = false` on the column of that name in the statement's column list, also with `NOT VALID`: a new table has no rows that could hold a NULL. A column the statement does not list (one from `PARTITION OF`, `INHERITS` or `LIKE`) is not changed.
- In `ALTER TABLE ... ADD` it is `SetNotNull`, which PGM013 and replay handle like `ALTER COLUMN ... SET NOT NULL`: PGM013 reports it unless a valid CHECK proves the column holds no NULLs.
- In `ALTER TABLE ... ADD` with `NOT VALID` it is `Other`: existing rows may still hold NULLs, so the column stays nullable, and PGM013 does not fire.

The constraint's name is not kept, as for a column's `CONSTRAINT name NOT NULL` (#287), so a later `VALIDATE CONSTRAINT` or `DROP CONSTRAINT` of it changes nothing in the catalog (#280).

**Other PostgreSQL 18 syntax**: a virtual generated column (`GENERATED ALWAYS AS (expr)`, with or without `VIRTUAL`) is a plain column, as a stored one is. A PRIMARY KEY or UNIQUE with `WITHOUT OVERLAPS` keeps all its columns, and its index is recorded as btree, though PostgreSQL builds a GiST index. A FOREIGN KEY with `PERIOD` keeps all its columns. `NOT ENFORCED` on a CHECK or FOREIGN KEY reads as `NOT VALID`, written as a table constraint or on a column (where it qualifies the last constraint before it, skipping attributes such as `DEFERRABLE`), so PGM014 and PGM015 do not fire on it. `ALTER CONSTRAINT ... [NOT] ENFORCED` and `ALTER CONSTRAINT ... [NO] INHERIT` are `Other`.

**`serial`/`bigserial` expansion**: Postgres's parser expands `serial` into `integer` + `CREATE SEQUENCE` + `DEFAULT nextval(...)`. The IR sees the expanded form: the column's integer type, `is_serial`, and a `nextval` function-call default. `nextval` is volatile, so PGM006 reports an `ADD COLUMN ... serial` on an existing table, with a message of its own for the sequence default (see PGM006).

`ColumnDef` carries: `name`, `type_name`, `nullable`, `default_expr`, `is_inline_pk`, `is_serial`.

`TableConstraint` variants: `PrimaryKey { name, columns, include_columns, using_index }`, `ForeignKey { name, columns, ref_table, ref_columns, not_valid }`, `Unique { name, columns, include_columns, using_index }`, `Check { name, expression, referenced_columns, not_valid }`, `Exclude { name, elements, include_columns }`.

`TransactionControl` marks where a transaction block starts or ends: `Begin` for `BEGIN` and `START TRANSACTION`, `Commit` for `COMMIT` and `END`, `Rollback` for `ROLLBACK` and `ABORT`. `COMMIT AND CHAIN` and `ROLLBACK AND CHAIN` (also `END AND CHAIN`, `ABORT AND CHAIN`) produce two nodes with the statement's span, the end followed by `Begin`, because they start the next transaction at once. Savepoints (`SAVEPOINT`, `RELEASE`, `ROLLBACK TO`) and two-phase commit (`PREPARE TRANSACTION`, `COMMIT PREPARED`, `ROLLBACK PREPARED`) stay `Ignored`. Replay treats the node as a no-op, so a `ROLLBACK` does not undo the statements before it.

`Unparseable` nodes are preserved in the stream so the replay engine can mark catalog gaps.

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
    columns: Vec<ColumnState>,       // name, type, nullable, default
    indexes: Vec<IndexState>,        // name, entries (ordered), unique, where_clause, only
    constraints: Vec<ConstraintState>,  // PK, FK, unique, check
    has_primary_key: bool,
    incomplete: bool,                // true if any unparseable statement touched this table
    is_partitioned: bool,            // true if PARTITION BY was used
    partition_by: Option<PartitionByInfo>,  // strategy + columns
    parent_table: Option<RelationName>,  // catalog key of parent (if PARTITION OF)
}

IndexState {
    name: String,
    entries: Vec<IndexColumn>,       // Column(name) or Expression { text, referenced_columns }
    unique: bool,
    where_clause: Option<String>,    // partial index WHERE clause
    only: bool,                      // CREATE INDEX ON ONLY (parent stub, not recursive)
    access_method: String,           // "btree" (default), "gin", "gist", "hash", "brin"
}
```

- `CREATE TABLE` → insert into catalog; if `PARTITION OF`, record parent relationship
- `CREATE TEMPORARY TABLE` → insert under the schema `pg_temp` (§3.2), where its indexes are registered too, so a temporary relation and a permanent one of the same name are separate entries and neither takes the other's name. At the end of the unit every table in `pg_temp` is removed with its indexes: PostgreSQL drops a temporary table at the end of its session, or of its transaction with `ON COMMIT DROP` (PostgreSQL documentation, `CREATE TABLE`; not measured in `verify/`), and replay takes each unit to run in a session of its own. `catalog_after` of a linted unit still has the unit's temporary tables; `catalog_before` of the next unit does not. An unlogged table is a permanent relation and stays
- `DROP TABLE` → remove from catalog entirely; dropping a partitioned parent recursively removes its partitions, with or without CASCADE, as PostgreSQL does
- `DROP SCHEMA ... CASCADE` → remove every table in the schema; without CASCADE → no change, as PostgreSQL rejects dropping a non-empty schema
- `ALTER TABLE` → mutate existing entry; `ATTACH PARTITION` / `DETACH PARTITION` update parent-child tracking
- `ALTER TABLE ... DROP COLUMN` → remove the column, every index whose columns or expressions reference it, and every constraint that involves it. An index, EXCLUDE or partition key expression element records the distinct columns it references, in order of first appearance, wherever they appear in it (under COLLATE, in subscripts, `ARRAY[...]`, IN lists, BETWEEN bounds, IS TRUE, named arguments, ROW, IS JSON or field selections), and `RENAME COLUMN` renames them there. A partial index whose WHERE clause references the dropped column is kept, though PostgreSQL drops it (#319, measured in `verify/tests/other/drop_column_expression_index.sql`)
- `CREATE INDEX` → add to table's index list (preserving `only` flag); a `CREATE INDEX` whose name a relation in the table's schema already has (an index on any table, a table, or an index-backed constraint) → no change, as PostgreSQL rejects it (42P07, with or without `CONCURRENTLY`) or, with `IF NOT EXISTS`, skips it (`verify/tests/other/pgm027_create_index_onto_taken_name.sql`)
- `DROP INDEX` → remove the index from its table; `DROP INDEX` of the index behind a PRIMARY KEY, UNIQUE or EXCLUDE constraint → no change, as PostgreSQL rejects it (2BP01)
- `ALTER INDEX ATTACH PARTITION` → flip parent index's `only` from `true` to `false`
- Unparseable statements → if their table hint names a known table, mark that table `incomplete = true`; otherwise skip silently. The hint is a best-effort guess for SQL that failed to parse: the name after the first `ALTER TABLE`, or failing that the first `CREATE TABLE`, in the raw text, read as PostgreSQL reads a name, so it resolves to the key a parsed statement on that name gets. A dot splits the name only outside double quotes, `""` inside quotes is one `"`, quoted parts keep their case, unquoted parts are lowercased in ASCII only, each part is cut to 63 bytes, and a three-part name drops its database. An empty part, an unterminated quote, an unquoted part that cannot start an identifier, or more than three parts gives no hint, nor does a Unicode-escaped `U&"..."` name, which is not decoded
- Down migrations (§2.1) → no change, whether linted or not; linting one replays it on a copy of the catalog. A down migration is taken right after its up migration, not at its filename sort position, so that copy starts from the schema it undoes
- Every constraint and index has a name. One created without a name gets the name PostgreSQL generates from the bare table name: `{table}_pkey`, `{table}_{cols}_key`, `{table}_{cols}_fkey`, `{table}_{col}_check` (exactly one referenced column) or `{table}_check`, `{table}_{elements}_excl`, `{table}_{elements}_idx`, cut to 63 bytes as PostgreSQL does (measured in `verify/tests/naming/`). A generated name already taken in its schema gets a numbered label, as in PostgreSQL (`{table}_{cols}_key1`, `_key2`, ...), with the parts cut again to fit 63 bytes. CHECK and FOREIGN KEY names avoid every constraint name in the schema; PRIMARY KEY, UNIQUE and EXCLUDE names also avoid relation names (tables, and the indexes the catalog records); an unnamed `CREATE INDEX` avoids relation names only. Within one statement, names are chosen in the order PostgreSQL creates the objects, and each avoids the names created before it: `CREATE TABLE` names CHECKs, then the PRIMARY KEY, then UNIQUE and EXCLUDE, then FOREIGN KEYs; `ALTER TABLE` runs its drops first, then names `USING INDEX` constraints, then the other index-backed ones, then CHECKs and FOREIGN KEYs. The catalog still adds a statement's constraints in textual order. A PRIMARY KEY or UNIQUE constraint and its backing index share one name: `ADD PRIMARY KEY USING INDEX idx` names the constraint `idx`, and `ADD CONSTRAINT c PRIMARY KEY USING INDEX idx` renames the index to `c`. Renaming a table or column keeps every name. Renaming a PRIMARY KEY, UNIQUE or EXCLUDE constraint (`RENAME CONSTRAINT`) renames its index, and renaming the index (`ALTER INDEX ... RENAME`) renames the constraint; a CHECK or FOREIGN KEY constraint renames alone. A rename onto a name already taken changes nothing, since PostgreSQL fails the statement (`verify/tests/naming/rename_taken.sql`): a table, an index or an index-backed constraint needs the name free among the relations of its schema, and a constraint, or an index backing one, needs it free among the other constraints of its table. `DROP CONSTRAINT` matches the stored name only, and drops the index of the same name when the constraint is index-backed.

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

Base ref for diff is the caller's responsibility (CI script runs `git diff --name-only origin/main...HEAD`).

---

## 4. Rules

### 4.1 Rule identifiers

Format: `PGMnnn`. Stable across versions. Never reused.

- **PGM0xx**: Unsafe DDL rules — locking, rewrites, runtime failures, silent side effects
- **PGM1xx**: Type anti-pattern rules ("Don't Do This")
- **PGM2xx**: Destructive operation rules — data loss
- **PGM3xx**: DML in migrations rules — INSERT, UPDATE, DELETE on existing tables
- **PGM4xx**: Idempotency guard rules
- **PGM5xx**: Schema design & informational rules
- **PGM9xx**: Meta-behaviors that modify how other rules operate (not standalone rules)

### 4.2 v1 Rules

Rule sections define behaviour: severity, what triggers the rule, what does not, and the finding message. The rationale, worked examples and recommended fix for each rule live in exactly one place, `src/rules/docs/pgmXXX.md`, which is the rule's module doc, the body that `--explain` prints, and the source of its section in `docs/rules.md`. Each heading title here must equal the rule's `DESCRIPTION` and each Severity bullet must start with its `DEFAULT_SEVERITY`; `cargo test --features docgen` checks both.

#### PGM001 — Missing `CONCURRENTLY` on `CREATE INDEX`

- **Severity**: CRITICAL
- **Triggers**: `CREATE INDEX` on a table that exists in the catalog AND is not created in the same set of changed files.
- **Logic**: If the target table appears in a `CREATE TABLE` within the changed files, the index is on a new table → no finding. Otherwise, `CONCURRENTLY` is required.
- **Other rules**: fires on a `CREATE INDEX` onto a taken name that PGM027 reports. PGM027's fix, a free name, still needs `CONCURRENTLY`.
- **Message (non-partitioned)**: `CREATE INDEX on existing table '{table}' should use CONCURRENTLY to avoid holding a SHARE lock that blocks writes.`
- **Message (partitioned parent)**: `CREATE INDEX on partitioned table '{table}' will lock all partitions. Use CREATE INDEX ON ONLY, then CREATE INDEX CONCURRENTLY on each partition, then ALTER INDEX ... ATTACH PARTITION.`

#### PGM002 — Missing `CONCURRENTLY` on `DROP INDEX`

- **Severity**: CRITICAL
- **Triggers**: `DROP INDEX` without `CONCURRENTLY`, where the index belongs to an existing table (same logic as PGM001).
- **Message (non-partitioned)**: `DROP INDEX '{index}' on existing table '{table}' should use CONCURRENTLY to avoid holding an exclusive lock.`
- **Message (partitioned parent)**: `DROP INDEX '{index}' on partitioned table '{table}' will lock all partitions. CONCURRENTLY is not supported for partitioned parent indexes.`
- **Partition behavior**:
  - **ON ONLY index on partitioned parent**: Suppressed — dropping an invalid parent-only stub is safe, no child locks taken.
  - **Recursive/attached index on partitioned parent**: Emits the partition-specific message. PostgreSQL does NOT support `DROP INDEX CONCURRENTLY` on partitioned parent indexes; the standard advice does not apply.
  - **Non-partitioned table**: Standard CONCURRENTLY advice.
  - `ALTER INDEX ... ATTACH PARTITION` flips an ON ONLY index to recursive, so the suppression vs. warning is correctly distinguished even across migrations.
- **Does not fire when**:
  - PGM027 is enabled and the statement names the index behind a PRIMARY KEY or UNIQUE constraint, alone or with other indexes (`DROP INDEX a, b`), as PGM027 judges it. PostgreSQL rejects the whole statement and drops nothing; PGM027 reports it.

#### PGM003 — `CONCURRENTLY` inside transaction

- **Severity**: CRITICAL
- **Triggers**: `CREATE INDEX CONCURRENTLY`, `DROP INDEX CONCURRENTLY`, `ALTER TABLE ... DETACH PARTITION ... CONCURRENTLY`, or `REINDEX ... CONCURRENTLY` whose transaction window (`LintContext::transaction_windows`) is a transaction block, where PostgreSQL rejects it with SQLSTATE 25001:
  - A tool transaction (`ToolTransaction`): the unit runs in a transaction, as a Liquibase changeset without `runInTransaction="false"` or a plain SQL file while `[migrations] run_in_transaction` is true (the default). A `COMMIT` or `ROLLBACK` in the file ends the tool's transaction, and the statements after it run in a new one to the next `COMMIT` or `ROLLBACK` or the end of the unit, so a `CONCURRENTLY` statement after the file's `COMMIT` still fires. golang-migrate's default mode, which sends the file as one query, runs them that way (`verify/lock-tests/tests/pgm003_concurrently_after_commit.rs`); JDBC runners with autocommit off (Flyway, Liquibase) send a fresh `BEGIN` before the next statement, which is not measured here. A `BEGIN` in the file does nothing there, as the tool's transaction is always open.
  - A transaction block the file opens (`BeginBlock`), from `BEGIN` or `START TRANSACTION` (or `COMMIT AND CHAIN`) to the `COMMIT` or `ROLLBACK` that ends it or the end of the unit, when the unit does not run in a tool transaction (Liquibase `runInTransaction="false"`, or `run_in_transaction = false`).
- **Does not fire when**:
  - The statement is outside a transaction block: the unit does not run in a tool transaction, and the statement is not in a transaction block the file opens (`BEGIN`, `START TRANSACTION` or `COMMIT AND CHAIN`, to the `COMMIT` or `ROLLBACK` that ends it or the end of the unit).
  - PGM027 is enabled and `DROP INDEX CONCURRENTLY` names the index behind a PRIMARY KEY or UNIQUE constraint, as PGM027 judges it. PostgreSQL rejects it in or out of a transaction, and PGM027 reports it; its fix, `ALTER TABLE ... DROP CONSTRAINT`, needs no `CONCURRENTLY`.
- **Other rules**: fires on a `CREATE INDEX CONCURRENTLY` onto a taken name that PGM027 reports. Inside a transaction block PostgreSQL fails it with 25001 before it looks at the name (`verify/tests/other/pgm027_create_index_onto_taken_name.sql`), and PGM027's fix, a free name, still needs `CONCURRENTLY`.
- **Message (tool transaction from the start of the unit)**: `CONCURRENTLY cannot run inside a transaction. Run this migration outside one. Liquibase: runInTransaction="false" on the changeset. Plain SQL: once the migration tool runs the file outside a transaction, tell the linter with run_in_transaction = false in the config (all files) or -- pgm-lint:suppress-file PGM003 (this file).`
- **Message (tool transaction after a `COMMIT` or `ROLLBACK` in the file)**: `CONCURRENTLY cannot run inside a transaction. The {COMMIT|ROLLBACK} on line {line} ends the migration tool's transaction, but the tool runs the statements after it in a new one. Move this statement to a migration of its own that runs outside a transaction (runInTransaction="false" in Liquibase; for plain SQL see --explain PGM003).`
- **Message (transaction block the file opens)**: `CONCURRENTLY cannot run inside a transaction block, and this statement runs in the one the file opens on line {line}. Move it out of the BEGIN ... COMMIT block.`
- **Known limitation**: golang-migrate's default mode is neither setting exactly. It sends the file as one query, which PostgreSQL runs as one implicit transaction up to a `COMMIT`, and a new one after it, so `run_in_transaction = true` is the setting that matches a file of several statements. A file of one statement is not in a transaction block there, so the rule reports a `CONCURRENTLY` statement that runs fine on its own in such a file; the README suggests suppressing it with `-- pgm-lint:suppress-file PGM003`. Under `run_in_transaction`, a runner that sends each statement on its own and starts no transaction after the file's `COMMIT`, as `psql --single-transaction` does, runs a `CONCURRENTLY` statement after that `COMMIT` outside a transaction, and the rule still reports it.

#### PGM004 — `DETACH PARTITION` on existing table without `CONCURRENTLY`

- **Severity**: CRITICAL
- **Triggers**: `ALTER TABLE ... DETACH PARTITION child` without `CONCURRENTLY`, where the parent table exists in `catalog_before` (not created in the same set of changed files).
- **Safe alternative**: Use `DETACH PARTITION ... CONCURRENTLY` (PostgreSQL 14+), which uses SHARE UPDATE EXCLUSIVE instead, allowing concurrent reads and writes.
- **Does not fire when**:
  - `CONCURRENTLY` is present
  - The parent table is created in the same set of changed files
  - The parent table does not exist in `catalog_before`
- **Message**: `DETACH PARTITION on existing partitioned table '{table}' without CONCURRENTLY acquires ACCESS EXCLUSIVE on the entire table, blocking all reads and writes. Use DETACH PARTITION ... CONCURRENTLY (PostgreSQL 14+).`

#### PGM005 — `ATTACH PARTITION` of existing table without pre-validated `CHECK`

- **Severity**: MAJOR
- **Triggers**: `ALTER TABLE parent ATTACH PARTITION child FOR VALUES ...` where the child table exists in `catalog_before`, is not created in the same set of changed files, and has no validated CHECK constraint in `catalog_before` that references every partition key column, or, when the parent is missing from `catalog_before` or has no partition key there, no validated CHECK constraint at all.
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
  - The child has a validated CHECK constraint in `catalog_before` whose expression references every partition key column, or any validated CHECK constraint when the parent is missing from `catalog_before` or has no partition key there. A `NOT VALID` CHECK does not count.
  - The child is not in `catalog_before` (new table)
  - The child is created in the same set of changed files
  - The parent is created in the same set of changed files
- **Known limitation**: The rule checks that the CHECK references the partition key columns, used as a proxy for a partition-bound-matching CHECK. It does not verify expression semantics.
- **Message**: `ATTACH PARTITION of existing table '{child}' to '{parent}' will scan the entire child table under ACCESS EXCLUSIVE lock to verify the partition bound. Add a CHECK constraint mirroring the partition bound, validate it separately, then attach.`

#### PGM006 — Volatile default on column

- **Severity**: MINOR for `ADD COLUMN` with a default that calls a function known to be volatile (`random()`, `gen_random_uuid()`, `clock_timestamp()`, `timeofday()`, `nextval()` and the other functions `pg_proc` marks volatile). INFO for `ADD COLUMN` with a default that calls a function the rule does not know, such as `uuid_generate_v4()` from the `uuid-ossp` extension, and for every `SET DEFAULT` finding.
- **Triggers**: `ALTER TABLE ... ADD COLUMN ... DEFAULT fn(...)` or `ALTER TABLE ... ALTER COLUMN ... SET DEFAULT fn(...)`, where the default is a function call and the function is volatile or unknown, on a table that is not created in the same set of changed files. Volatility comes from a table generated from PostgreSQL's `pg_proc` (`src/rules/fn_volatility.rs`, `verify/tests/volatility/pgm006_fn_volatility.sql`); a function that is not in it, such as a user-defined or extension function, is unknown.
- **Does not fire when**:
  - The default is inline in `CREATE TABLE`: a new table has no rows to rewrite
  - The table is created in the same set of changed files
  - The function is stable or immutable. `now()` is stable, not volatile: PostgreSQL evaluates it once and stores the value, without a rewrite. `txid_current()` is stable too
  - The default is not a function call: a literal, or an expression such as `CURRENT_TIMESTAMP`, a cast or an operator
- **Note**: On PostgreSQL 11+, `ADD COLUMN` with a non-volatile default does not rewrite the table. A volatile default is evaluated for every existing row, which rewrites the table under an ACCESS EXCLUSIVE lock (`verify/tests/rewrites/pgm006_volatile_default_rewrite.sql`). `SET DEFAULT` never rewrites the table: it only changes the default of future inserts, and the finding says that existing rows are not backfilled.
- **Message (ADD COLUMN, known volatile)**: `Column '{col}' on '{table}' uses '{fn}()' as default (known volatile). Unlike non-volatile defaults, this forces a full table rewrite under an ACCESS EXCLUSIVE lock — every existing row must be physically updated with a computed value. For large tables, this causes extended downtime. Consider adding the column without a default, then backfilling with batched UPDATEs.`
- **Message (ADD COLUMN, nextval/serial)**: `Column '{col}' on '{table}' uses a sequence default (serial/bigserial). This is standard usage — suppress if intentional. Note: on ADD COLUMN to an existing table, this is volatile and forces a table rewrite.`
- **Message (ADD COLUMN, unknown function)**: `Column '{col}' on '{table}' uses function '{fn}()' as default. If this function is volatile (the default for user-defined functions), it forces a full table rewrite under an ACCESS EXCLUSIVE lock instead of a cheap catalog-only change. Verify the function's volatility classification.`
- **Message (SET DEFAULT, known volatile)**: `SET DEFAULT '{fn}()' on column '{col}' of '{table}' (known volatile). Note: SET DEFAULT only affects future INSERTs — existing rows are NOT backfilled. If you need to populate existing rows, use a batched UPDATE.`
- **Message (SET DEFAULT, nextval)**: `SET DEFAULT 'nextval()' on column '{col}' of '{table}' (serial/bigserial). This is standard usage — suppress if intentional. Note: SET DEFAULT only affects future INSERTs — existing rows are NOT backfilled.`
- **Message (SET DEFAULT, unknown function)**: `SET DEFAULT '{fn}()' on column '{col}' of '{table}' uses a function default. If this function is volatile, note that SET DEFAULT only affects future INSERTs — existing rows are NOT backfilled.`

#### PGM007 — `ALTER COLUMN TYPE` on existing table causes table rewrite

- **Severity**: CRITICAL
- **Triggers**: `ALTER TABLE ... ALTER COLUMN ... TYPE ...` where the table exists in the catalog (not created in the same set of changed files).
- **Note**: Most type changes require a full table rewrite and `ACCESS EXCLUSIVE` lock for the duration. Binary-coercible casts do NOT rewrite. The rule maintains a hardcoded allowlist of safe casts:
  - `varchar(n)` → `varchar(m)` where `m >= n`, or unbounded `varchar`
  - `varchar(n)` → `text`
  - `numeric(p,s)` → `numeric(p2,s)` where `p2 >= p` (same scale), or unconstrained `numeric`
  - `varbit(n)` → `varbit(m)` where `m >= n`, or unbounded `varbit`
- Safe casts produce no finding. All other type changes fire as CRITICAL, with one exception:
  - `timestamp` → `timestamptz` is reported as INFO instead of CRITICAL, with the same message. Without a `USING` clause and without a precision on the new type, PostgreSQL skips the table rewrite when the session `TimeZone` is `UTC` (or `GMT`, which has the same fixed zero offset) and rewrites the table otherwise. Indexes on the column are rebuilt even when the table is not rewritten, while the statement holds its ACCESS EXCLUSIVE lock. With a `USING` clause or a precision on the new type (`timestamptz(3)`), PostgreSQL rewrites the table in every time zone; the rule reports INFO for these forms too, as it compares only the type names. All of this is measured on PostgreSQL 14 to 19 in `verify/tests/rewrites/pgm007_timestamp_to_timestamptz.sql`; the PostgreSQL 12 release notes list the change, and versions before 14 are not measured. The linter cannot see the session time zone.
- `bit(n)` → `bit(m)` is not a safe cast: `bit(n)` is fixed-width, and PostgreSQL rejects the change without a `USING` clause (`verify/tests/rewrites/pgm007_alter_column_type_rewrite.sql`, which also measures the casts above).
- **Message**: `Changing column type on existing table '{table}' ('{col}': {old_type} → {new_type}) rewrites the entire table under an ACCESS EXCLUSIVE lock. For large tables, this causes extended downtime. Consider creating a new column, backfilling, and swapping instead.` `{old_type}` is `unknown` when the catalog does not have the column.

#### PGM008 — `ADD COLUMN NOT NULL` without `DEFAULT` on existing table

- **Severity**: CRITICAL
- **Triggers**: `ALTER TABLE ... ADD COLUMN ... NOT NULL` without a `DEFAULT` clause, where the table exists in the catalog.
- **Note**: On PG 11+, `ADD COLUMN ... NOT NULL DEFAULT <value>` is safe (no rewrite for non-volatile defaults). Without a default, the command fails outright if any rows exist. This is almost always a bug.
- **Message**: `Adding NOT NULL column '{col}' to existing table '{table}' without a DEFAULT will fail if the table has any rows. Add a DEFAULT value, or add the column as nullable and backfill.`

#### PGM009 — `DROP COLUMN` on existing table

- **Severity**: INFO
- **Triggers**: `ALTER TABLE ... DROP COLUMN` where the table exists in the catalog.
- **Note**: Postgres marks the column as dropped without rewriting the table, so this is cheap at the database level. The risk is application-level: queries referencing the column will break. This is informational to increase visibility.
- **Message**: `Dropping column '{col}' from existing table '{table}'. The DDL is cheap but ensure no application code references this column.`

#### PGM016 — `ADD PRIMARY KEY` on existing table without `USING INDEX`

- **Severity**: MAJOR
- **Triggers**: `ALTER TABLE ... ADD PRIMARY KEY` on an existing table that does not use `USING INDEX`, or where the referenced index does not exist, is not UNIQUE, is not btree, or covers nullable columns. The index and its columns are judged as they stand just before the statement, as PGM027 judges them: `catalog_before` with the earlier statements of the unit replayed on top. An index created, dropped or renamed earlier in the unit counts, and so does a column made NOT NULL or nullable there.
- **Does not fire when**:
  - Table is new (in `tables_created_in_change`)
  - Table doesn't exist in `catalog_before`
  - `USING INDEX` references a valid UNIQUE btree index and all PK columns are NOT NULL, also when the index was created, or the columns made NOT NULL, earlier in the same unit
  - PGM027 is enabled and `USING INDEX` names an index of another table in the table's schema, as PGM027 judges it. PostgreSQL rejects the statement and builds nothing; PGM027 reports it. While PGM027 is disabled, the rule judges that index as if it were the table's own.
- **Message (no USING INDEX)**: `ADD PRIMARY KEY on existing table '{table}' without USING INDEX on column(s) [{columns}]. Create a UNIQUE index CONCURRENTLY first, then use ADD PRIMARY KEY USING INDEX.`
- **Message (index not found)**: `ADD PRIMARY KEY USING INDEX '{idx_name}' on table '{table}': referenced index does not exist.`
- **Message (index not unique)**: `ADD PRIMARY KEY USING INDEX '{idx_name}' on table '{table}': referenced index is not UNIQUE.`
- **Message (non-btree)**: `ADD PRIMARY KEY USING INDEX '{idx_name}' on table '{table}': referenced index uses access method '{method}', but only btree indexes can back a PRIMARY KEY constraint.`
- **Message (nullable columns)**: `ADD PRIMARY KEY USING INDEX '{idx_name}' on table '{table}': column(s) [{cols}] are nullable. PostgreSQL will implicitly SET NOT NULL under ACCESS EXCLUSIVE lock. Run ALTER COLUMN ... SET NOT NULL with a CHECK constraint first.`

#### PGM010 — `DROP COLUMN` silently removes unique constraint

- **Severity**: MINOR
- **Triggers**: `ALTER TABLE ... DROP COLUMN col` where `col` participates in a `UNIQUE` constraint or unique index on the table. The table, its constraints and its indexes are read as they stand just before the statement: `catalog_before` with the earlier statements of the unit replayed on top. A constraint or index added or renamed earlier in the unit counts, and so does a column or table renamed there.
- **Logic**: On `AlterTableAction::DropColumn`, look up the table in the catalog just before the statement (`replay::map_with_state_before`), without the constraints the statement's own `DROP CONSTRAINT` subcommands name and the columns its earlier `DROP COLUMN` subcommands drop. Check if the dropped column appears in any `ConstraintState` of kind `Unique` or any `IndexState` where `is_unique` is true. If so, fire.
- **Does not fire when**:
  - The column is not part of any unique constraint or unique index
  - The migration dropped the constraint or index explicitly before the column: `DROP CONSTRAINT` or `DROP INDEX` in an earlier statement of the unit, or `DROP CONSTRAINT` in the same `ALTER TABLE` as the `DROP COLUMN`, written before or after it
  - An earlier `DROP COLUMN` of the same `ALTER TABLE` already removed the constraint or index: one spanning two columns the statement drops is reported once, with the first of them
  - The unit created the table, also when it dropped a table of that name first or renamed the new table since
  - The table is not in the catalog just before the statement. A table in `catalog_before` that the unit renamed earlier is, under its new name
- **Message**: `Dropping column '{col}' from table '{table}' silently removes unique constraint '{constraint}'. Verify that the uniqueness guarantee is no longer needed.`

#### PGM011 — `DROP COLUMN` silently removes primary key

- **Severity**: MAJOR
- **Triggers**: `ALTER TABLE ... DROP COLUMN col` where `col` participates in the table's primary key. The table and its constraints are read as they stand just before the statement: `catalog_before` with the earlier statements of the unit replayed on top. A constraint added or renamed earlier in the unit counts, and so does a column or table renamed there.
- **Logic**: On `AlterTableAction::DropColumn`, look up the table in the catalog just before the statement (`replay::map_with_state_before`), without the constraints the statement's own `DROP CONSTRAINT` subcommands name and the columns its earlier `DROP COLUMN` subcommands drop. Check if the dropped column appears in any `ConstraintState` of kind `PrimaryKey`. If so, fire.
- **Does not fire when**:
  - The column is not part of the primary key
  - The migration dropped the primary key explicitly before the column: `DROP CONSTRAINT` in an earlier statement of the unit, or `DROP CONSTRAINT` in the same `ALTER TABLE` as the `DROP COLUMN`, written before or after it
  - An earlier `DROP COLUMN` of the same `ALTER TABLE` already removed the primary key: one spanning two columns the statement drops is reported once, with the first of them
  - The unit created the table, also when it dropped a table of that name first or renamed the new table since
  - The table is not in the catalog just before the statement. A table in `catalog_before` that the unit renamed earlier is, under its new name
- **Message**: `Dropping column '{col}' from table '{table}' silently removes the primary key. The table will have no row identity. Add a new primary key or reconsider the column drop.`

#### PGM012 — `DROP COLUMN` silently removes foreign key

- **Severity**: MINOR
- **Triggers**: `ALTER TABLE ... DROP COLUMN col` where `col` participates in a `FOREIGN KEY` constraint on the table. The table and its constraints are read as they stand just before the statement: `catalog_before` with the earlier statements of the unit replayed on top. A constraint added or renamed earlier in the unit counts, and so does a column or table renamed there.
- **Logic**: On `AlterTableAction::DropColumn`, look up the table in the catalog just before the statement (`replay::map_with_state_before`), without the constraints the statement's own `DROP CONSTRAINT` subcommands name and the columns its earlier `DROP COLUMN` subcommands drop. Check if the dropped column appears in any `ConstraintState` of kind `ForeignKey`. If so, fire.
- **Does not fire when**:
  - The column is not part of any foreign key constraint
  - The migration dropped the foreign key explicitly before the column: `DROP CONSTRAINT` in an earlier statement of the unit, or `DROP CONSTRAINT` in the same `ALTER TABLE` as the `DROP COLUMN`, written before or after it
  - An earlier `DROP COLUMN` of the same `ALTER TABLE` already removed the foreign key: one spanning two columns the statement drops is reported once, with the first of them
  - The unit created the table, also when it dropped a table of that name first or renamed the new table since
  - The table is not in the catalog just before the statement. A table in `catalog_before` that the unit renamed earlier is, under its new name
- **Message**: `Dropping column '{col}' from table '{table}' silently removes foreign key '{constraint}' referencing '{ref_table}'. Verify that the referential integrity guarantee is no longer needed.`

#### PGM013 — `SET NOT NULL` on existing table requires `ACCESS EXCLUSIVE` lock

- **Severity**: CRITICAL
- **Triggers**: `ALTER TABLE ... ALTER COLUMN col SET NOT NULL`, or PostgreSQL 18's `ALTER TABLE ... ADD [CONSTRAINT name] NOT NULL col` without `NOT VALID` (§3.2), on a table that exists in `catalog_before` (not created in the same set of changed files), unless, just before the statement, the table has a valid CHECK constraint that is exactly `col IS NOT NULL` and the statement does not drop it.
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
  - The table does not exist in `catalog_before`
  - The PostgreSQL 18 form adds the not-null constraint `NOT VALID`
  - The table has a valid CHECK constraint whose expression is exactly `col IS NOT NULL` in the catalog just before the statement: `catalog_before` with the unit's earlier statements replayed on top. The CHECK can come from an earlier migration, or be added and validated, or added without `NOT VALID`, earlier in the same unit. A `NOT VALID` CHECK, a CHECK on another column or table, and one dropped before the statement or by the statement itself do not count. Neither does a CHECK validated or added by the statement itself. The rule does not recognize a CHECK that combines the test with other conditions, even though PostgreSQL may use it to skip the scan.
- **Message**: `SET NOT NULL on column '{col}' of existing table '{table}' requires an ACCESS EXCLUSIVE lock and full table scan. Use a CHECK constraint with NOT VALID, validate it, then set NOT NULL.`

#### PGM014 — `ADD FOREIGN KEY` on existing table without `NOT VALID`

- **Severity**: CRITICAL
- **Triggers**: `ALTER TABLE ... ADD CONSTRAINT ... FOREIGN KEY ...` without `NOT VALID`, on a table that exists in `catalog_before` (not created in the same set of changed files).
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
  - The table does not exist in `catalog_before`
  - The constraint includes `NOT VALID`
- **Interaction with PGM501**: PGM501 (missing FK index) fires independently. The rules are complementary.
- **Message**: `Adding FOREIGN KEY constraint on existing table '{table}' without NOT VALID will scan the entire table while holding a SHARE ROW EXCLUSIVE lock on both the referencing and referenced tables. Use ADD CONSTRAINT ... NOT VALID, then VALIDATE CONSTRAINT in a separate migration.`

#### PGM015 — `ADD CHECK` on existing table without `NOT VALID`

- **Severity**: CRITICAL
- **Triggers**: `ALTER TABLE ... ADD CONSTRAINT ... CHECK (...)` without `NOT VALID`, on a table that exists in `catalog_before` (not created in the same set of changed files).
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
  - The table does not exist in `catalog_before`
  - The constraint includes `NOT VALID`
- **Message**: `Adding CHECK constraint on existing table '{table}' without NOT VALID will scan the entire table while holding an ACCESS EXCLUSIVE lock, blocking concurrent reads and writes. Use ADD CONSTRAINT ... NOT VALID, then VALIDATE CONSTRAINT in a separate migration.`

#### PGM017 — `ADD UNIQUE` on existing table without `USING INDEX`

- **Severity**: CRITICAL
- **Triggers**: `ALTER TABLE ... ADD [CONSTRAINT ...] UNIQUE` on an existing table that does not use `USING INDEX`, or where the referenced index does not exist, is not UNIQUE, or is not btree. Without `USING INDEX` the rule fires even when a unique index or `UNIQUE` constraint on the same columns already exists, since PostgreSQL builds a new index anyway. The index is judged as it stands just before the statement, as PGM027 judges it: `catalog_before` with the earlier statements of the unit replayed on top. An index created, dropped or renamed earlier in the unit counts.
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
  - Table doesn't exist in `catalog_before`
  - `USING INDEX` references a UNIQUE btree index of the table, also when the index was created earlier in the same unit
  - PGM027 is enabled and `USING INDEX` names an index of another table in the table's schema, as PGM027 judges it. PostgreSQL rejects the statement and builds nothing; PGM027 reports it. While PGM027 is disabled, the rule judges that index as if it were the table's own.
- **Message (no USING INDEX)**: `ADD UNIQUE on existing table '{table}' without USING INDEX on column(s) [{columns}]. Create a unique index CONCURRENTLY first, then use ADD CONSTRAINT ... UNIQUE USING INDEX.`
- **Message (index not found)**: `ADD UNIQUE USING INDEX '{idx_name}' on table '{table}': referenced index does not exist.`
- **Message (index not unique)**: `ADD UNIQUE USING INDEX '{idx_name}' on table '{table}': referenced index is not UNIQUE.`
- **Message (non-btree)**: `ADD UNIQUE USING INDEX '{idx_name}' on table '{table}': referenced index uses access method '{method}', but only btree indexes can back a UNIQUE constraint.`

#### PGM018 — `CLUSTER` on existing table

- **Severity**: CRITICAL
- **Triggers**: `CLUSTER table_name [USING index_name]` where the table exists in `catalog_before` (not created in the same set of changed files).
- **Does not fire when**:
  - Table is new (in `tables_created_in_change`)
  - Table doesn't exist in `catalog_before`
- **Message**: `CLUSTER on table '{table}' rewrites the entire table under ACCESS EXCLUSIVE lock for the full duration. All reads and writes are blocked. This is rarely appropriate in an online migration.` With `USING`, ` USING '{index}'` follows the table name.

#### PGM019 — `ADD EXCLUDE` constraint on existing table

- **Severity**: CRITICAL
- **Triggers**: `ALTER TABLE ... ADD CONSTRAINT ... EXCLUDE (...)` where the table exists in `catalog_before` (not created in the same set of changed files).
- **Does not fire when**:
  - Table is new (in `tables_created_in_change`)
  - Table doesn't exist in `catalog_before`
  - The `EXCLUDE` constraint is part of a `CREATE TABLE` statement (only `ALTER TABLE` triggers)
- **Message**: `Adding EXCLUDE constraint on existing table '{table}' acquires ACCESS EXCLUSIVE lock and scans all rows. There is no online alternative — consider scheduling this during a maintenance window.`

#### PGM020 — `DISABLE TRIGGER` on table suppresses FK enforcement

- **Severity**: MINOR on existing tables, INFO on all other tables (new or unknown).
- **Triggers**: `ALTER TABLE ... DISABLE TRIGGER` (named trigger, `ALL`, or `USER`) on any table.
- **IR**: `AlterTableAction::DisableTrigger { scope: TriggerDisableScope }` where `TriggerDisableScope` is `Named(String)`, `All`, or `User`.
- **pg_query**: `AT_DisableTrig`, `AT_DisableTrigAll`, `AT_DisableTrigUser`.
- **Message (named trigger)**: `DISABLE TRIGGER '{trigger}' on table '{table}' suppresses the named trigger. If this trigger enforces business logic and is not re-enabled in the same migration, those guarantees are lost.`
- **Message (`ALL`)**: `DISABLE TRIGGER ALL on table '{table}' suppresses all triggers including foreign key enforcement. If this is not re-enabled in the same migration, referential integrity guarantees are lost.`
- **Message (`USER`)**: `DISABLE TRIGGER USER on table '{table}' suppresses user-defined triggers (FK enforcement triggers are not affected). If this is not re-enabled in the same migration, business logic guarantees are lost.`

#### PGM021 — `VACUUM FULL` on existing table

- **Severity**: CRITICAL
- **Triggers**: `VACUUM FULL` targeting a table that exists in `catalog_before`, or `VACUUM FULL` without a table list, which targets every table in the database.
- **Does not fire when**:
  - `VACUUM` without `FULL` (regular vacuum does not block reads)
  - Table doesn't exist in `catalog_before`
  - Table is new (in `tables_created_in_change`)
- **IR**: `IrNode::VacuumFull(VacuumFull { table: Option<ResolvedName> })`.
- **Message (named table)**: `VACUUM FULL on table '{table}' rewrites the entire table under ACCESS EXCLUSIVE lock, blocking all reads and writes. Use pg_repack or pg_squeeze for online compaction.`
- **Message (no table list)**: `VACUUM FULL without a table list targets every table in the database, each rewritten under ACCESS EXCLUSIVE lock. Use pg_repack or pg_squeeze for online compaction.`

#### PGM022 — Missing `CONCURRENTLY` on `REINDEX`

- **Severity**: CRITICAL
- **Triggers**: `REINDEX TABLE|INDEX|SCHEMA|DATABASE|SYSTEM` without the `CONCURRENTLY` option.
- **Does not fire when**:
  - `REINDEX ... CONCURRENTLY` is used
- **IR**: `IrNode::Reindex(Reindex { kind: ReindexObjectKind, target: ReindexTarget, concurrent: bool })`.
- **Note**: `REINDEX CONCURRENTLY` cannot run inside a transaction block. See PGM003.
- **Message**: `REINDEX {kind} '{target}' should use CONCURRENTLY to avoid holding an ACCESS EXCLUSIVE lock. Use REINDEX {kind} CONCURRENTLY '{target}' (PostgreSQL 12+).`

#### PGM023 — Multiple `ALTER TABLE` statements on the same table can be combined

- **Severity**: MINOR
- **Triggers**: Two or more `ALTER TABLE` statements targeting the same pre-existing table within a single migration file, where all statements operate at the same lock level.
- **Lock level classification**:
  - All actions are `VALIDATE CONSTRAINT` → `SHARE UPDATE EXCLUSIVE`
  - Any other action → `ACCESS EXCLUSIVE`
  - Statements with different lock levels are tracked independently.
- **Chain breaking**: Any intervening statement that references the same table and is not an `ALTER TABLE` action list (e.g., `CREATE INDEX`, `INSERT INTO`, or an `ALTER TABLE ... RENAME TO`, `RENAME COLUMN` or `RENAME CONSTRAINT`, none of which can join an action list) breaks the chain for that table.
- **Does not fire when**:
  - Single `ALTER TABLE` per table
  - Table is new (in `tables_created_in_change`)
  - Table doesn't exist in `catalog_before`
  - Two `ALTER TABLE` statements with different lock levels
  - Statements on the same table are separated by a chain-breaking statement
  - The statement has a `DROP CONSTRAINT` and an earlier statement of its chain has a `SET NOT NULL` (or PostgreSQL 18's `ADD [CONSTRAINT name] NOT NULL col` without `NOT VALID`), whichever constraint is dropped. PostgreSQL runs every `DROP CONSTRAINT` of an `ALTER TABLE` before its `SET NOT NULL`, so combined the drop could remove the valid CHECK that lets `SET NOT NULL` skip its scan (PGM013). The statement starts a new chain instead: later statements are reported against it, not against the statements before it. A `DROP CONSTRAINT` before the `SET NOT NULL` does not split the chain.
- **Message**: `Table '{table}' has multiple ALTER TABLE statements with the same lock level in this migration (preceding statement at line {line}). Combine them into a single ALTER TABLE to reduce lock contention.`

#### PGM024 — `DROP TABLE` or `CREATE TABLE PARTITION OF` locks the parent partitioned table

- **Severity**: CRITICAL
- **Triggers**: Either of two shapes, where in both cases the parent exists in `catalog_before` and is not created in the same set of changed files:
  1. `DROP TABLE child`, where `child` is a partition of the parent (per the catalog's `parent_table`).
  2. `CREATE TABLE child PARTITION OF parent`.
- **Safe alternative (`DROP TABLE`)**: `DETACH PARTITION child CONCURRENTLY` (PostgreSQL 14+) first, see PGM004, then drop the now-standalone table in a later unit. `DETACH ... CONCURRENTLY` cannot run inside a transaction block (SQLSTATE 25001, `verify/lock-tests/tests/pgm004_detach_partition_lock.rs`), so it is a unit of its own that does not run in a transaction; PGM003 reports it otherwise.
- **Safe alternative (`CREATE TABLE ... PARTITION OF`)**: There is no `CONCURRENTLY` form of this statement. Create the table standalone, then `ATTACH PARTITION` it — see PGM005 for the pre-validated `CHECK` constraint that avoids a full scan of the child during attach. `ATTACH PARTITION` takes only `SHARE UPDATE EXCLUSIVE` on the parent.
- **Does not fire when**:
  - The dropped table has no `parent_table` recorded (not a partition child)
  - The parent is created in the same set of changed files
  - The parent does not exist in `catalog_before`
  - `CREATE TABLE` does not use `PARTITION OF` (a plain standalone table)
  - The same migration unit `DETACH`es the child before dropping it (the safe pattern PGM004 recommends — see "Known limitation" below)
  - The same migration unit drops the parent: a `DROP TABLE` names the parent or a partitioned table the parent is a partition of, at any level, or a `DROP SCHEMA ... CASCADE` names the parent's schema. The drop may come before or after the partition statement and in any of the unit's transactions, not only the one the partition statement runs in. Reads and writes routed through the parent fail once the unit has run, so there is no traffic for a `DETACH ... CONCURRENTLY` to protect. PGM201 and PGM202 still report each `DROP TABLE`, and PGM205 the `DROP SCHEMA ... CASCADE`
- **Known limitation**: a same-unit `ATTACH PARTITION child` immediately followed by `DROP TABLE child` is not specially detected either way — this rule (like PGM201) reads `catalog_before`, which is fixed before the whole unit is replayed, so it cannot see a same-unit `ATTACH`'s effect on its own catalog state. This is a narrow, unusual shape.
- **Known limitation**: the parent's drop is matched by the name written in the statement. After `ALTER TABLE parent RENAME TO other` in the same unit, `DROP TABLE other` is not recognised as dropping the parent, and the rule still fires. A `ROLLBACK` in the file is not modelled either: a parent dropped in a transaction the file rolls back counts as dropped, as it does in replay.
- **Known limitation**: the linter does not track `DEFAULT` partitions, and both safe alternatives assume the parent has none. PostgreSQL's documentation says `DETACH PARTITION ... CONCURRENTLY` is not allowed while the partitioned table has a default partition (not measured in `verify/`), so there the detach must be the plain form, which takes ACCESS EXCLUSIVE on the parent and which PGM004 reports. It also says `ATTACH PARTITION` takes ACCESS EXCLUSIVE on the default partition and scans it unless a `CHECK` constraint on it excludes the new partition's bounds. `verify/lock-tests/tests/partition_ddl_lock_matrix.rs` notes that lock in a comment and leaves the default partition out of its setup on purpose, so neither the lock nor the scan is measured.
- **Message (`DROP TABLE`)**: `DROP TABLE '{child}' is a partition of '{parent}': this acquires ACCESS EXCLUSIVE on '{parent}' for the duration, blocking all reads and writes routed through it until commit — and the data is permanently lost. DETACH PARTITION '{child}' CONCURRENTLY first, then drop the now-standalone table.`
- **Message (`CREATE TABLE ... PARTITION OF`)**: `CREATE TABLE '{child}' PARTITION OF '{parent}' acquires ACCESS EXCLUSIVE on '{parent}' for the duration, blocking all reads and writes routed through it until commit. Create '{child}' as a standalone table and ATTACH PARTITION it instead — ATTACH only takes SHARE UPDATE EXCLUSIVE on the parent.`

#### PGM025 — `DROP COLUMN` silently removes EXCLUDE constraint

- **Severity**: MINOR
- **Triggers**: `ALTER TABLE ... DROP COLUMN col` where `col` participates in an `EXCLUDE` constraint on the table. The table and its constraints are read as they stand just before the statement: `catalog_before` with the earlier statements of the unit replayed on top. A constraint added or renamed earlier in the unit counts, and so does a column or table renamed there.
- **Logic**: On `AlterTableAction::DropColumn`, look up the table in the catalog just before the statement (`replay::map_with_state_before`), without the constraints the statement's own `DROP CONSTRAINT` subcommands name and the columns its earlier `DROP COLUMN` subcommands drop. Check if the dropped column appears in any `ConstraintState` of kind `Exclude`. If so, fire.
- **Does not fire when**:
  - The column is not part of any EXCLUDE constraint
  - The migration dropped the constraint explicitly before the column: `DROP CONSTRAINT` in an earlier statement of the unit, or `DROP CONSTRAINT` in the same `ALTER TABLE` as the `DROP COLUMN`, written before or after it
  - An earlier `DROP COLUMN` of the same `ALTER TABLE` already removed the constraint: one spanning two columns the statement drops is reported once, with the first of them
  - The unit created the table, also when it dropped a table of that name first or renamed the new table since
  - The table is not in the catalog just before the statement. A table in `catalog_before` that the unit renamed earlier is, under its new name
- **Known limitation**: PostgreSQL rejects `DROP COLUMN` without `CASCADE` (2BP01) when an EXCLUDE expression element, such as `lower(e)` or `(lower(e) COLLATE "C")`, references the column. Replay removes the constraint anyway and PGM025 reports it as silently removed. Tracked in #318, measured in `verify/tests/other/drop_column_expression_index.sql`.
- **Message**: `Dropping column '{col}' from table '{table}' silently removes EXCLUDE constraint '{constraint}'. Verify that the exclusion guarantee is no longer needed.`

#### PGM026 — One transaction locks several partitioned parent tables

- **Severity**: CRITICAL
- **Triggers**: One transaction whose statements lock two or more distinct partitioned parents, through `DROP TABLE child` where `child` is a partition (per the catalog's `parent_table`), `CREATE TABLE child PARTITION OF parent`, or `ALTER TABLE parent DETACH PARTITION child` without `CONCURRENTLY`, where the parent exists in `catalog_before` (for `DETACH`, as a partitioned table) and is not created in the same set of changed files. Each of the three takes ACCESS EXCLUSIVE on the parent (`verify/lock-tests/tests/partition_ddl_lock_matrix.rs`), and a transaction holds the locks of all of them together until it ends (`verify/lock-tests/tests/partition_multi_parent_txn.rs`). PGM024 flags the same `DROP TABLE` and `CREATE TABLE ... PARTITION OF` statements (one finding per parent in the unit), and PGM004 each plain `DETACH PARTITION`. A transaction is one of the unit's transaction windows (`LintContext::transaction_windows`): under `run_in_transaction`, the statements from the start of the unit, or from just after a `COMMIT` or `ROLLBACK` in the file, to the next `COMMIT` or `ROLLBACK` or the end of the unit (the whole unit when the file has neither), as the tool runs the statements after the file's `COMMIT` in a new transaction; without it, a `BEGIN` through the `COMMIT` or `ROLLBACK` that ends it, or one SQL statement outside a transaction block. `DROP TABLE a, b` is one statement, so it triggers alone when `a` and `b` are partitions of different parents: it holds ACCESS EXCLUSIVE on `a`'s parent while it waits for `b`'s (`verify/lock-tests/tests/partition_multi_parent_txn.rs`).
- **One finding per transaction**: at the first statement that locks a parent, naming each parent once, in the order the transaction first locks them.
- **Does not fire when**:
  - The transaction locks one parent, however many of its statements lock it
  - Each parent is locked in a different transaction: statements outside a transaction block without `run_in_transaction`, separate `BEGIN ... COMMIT` blocks, or, under `run_in_transaction`, statements on either side of a `COMMIT` or `ROLLBACK` in the file
  - A parent is created in the same set of changed files or is not in `catalog_before`, or, for a plain `DETACH PARTITION`, is not a partitioned table there; it does not count
  - A statement on a parent is `ATTACH PARTITION` or `DETACH PARTITION ... CONCURRENTLY`; it does not count. Both take only SHARE UPDATE EXCLUSIVE on the parent (`verify/lock-tests/tests/partition_ddl_lock_matrix.rs`, `verify/lock-tests/tests/pgm004_detach_partition_lock.rs`), and `DETACH ... CONCURRENTLY` cannot run inside a transaction block (SQLSTATE 25001, `verify/lock-tests/tests/pgm004_detach_partition_lock.rs`)
  - The dropped child is `DETACH`ed in the same migration unit (as for PGM024); the drop does not count, but a plain `DETACH` before it does
  - A parent is dropped in the same migration unit (as for PGM024: by `DROP TABLE` of it or of a partitioned table above it, or by `DROP SCHEMA ... CASCADE`, anywhere in the unit); it does not count, whichever statement locks it, a plain `DETACH PARTITION` included. The rule fires only when two or more of the parents a transaction locks outlive the unit, and names only those
- **Other rules**: PGM024 flags the same `DROP TABLE` and `CREATE TABLE ... PARTITION OF` statements (one finding per parent in the unit), and PGM004 each plain `DETACH PARTITION`; they fire alongside this rule, which fires once per transaction.
- **Known limitation**: golang-migrate's default mode sends the file as one query, which PostgreSQL runs as one implicit transaction up to a `COMMIT`, and a new one after it. `run_in_transaction = true` models that; with `run_in_transaction = false` the rule counts each statement outside a `BEGIN` block as a transaction of its own, so it misses two parents locked in such a file. Under `run_in_transaction`, a runner that sends each statement on its own and starts no transaction after the file's `COMMIT`, as `psql --single-transaction` does, runs the statements after that `COMMIT` one transaction each, so the rule can report parents that such a runner locks in separate transactions.
- **Message**: `One transaction takes ACCESS EXCLUSIVE on {count} partitioned parents ('{parent}', '{parent}', ...) and holds each lock until it ends. While it waits for the next parent's lock, all reads and writes on the parents it already locked are blocked, and if a lock times out, the work on every parent rolls back. Change one parent per transaction, for example one migration per parent.`

#### PGM027 — Statement fails against the schema from earlier migrations

- **Severity**: MAJOR
- **Triggers**: A statement PostgreSQL rejects, given the schema replayed from earlier migrations. Each statement is judged against `catalog_before` with the earlier statements of its unit replayed on top, so a name an earlier statement of the unit frees or takes counts. Fires only on positive evidence, in these cases:
  1. `ALTER TABLE t ADD [CONSTRAINT c] PRIMARY KEY USING INDEX idx` or `... UNIQUE USING INDEX idx`, where an index `idx` is registered in `t`'s schema and belongs to another table. PostgreSQL fails it with 55000 (`verify/tests/other/pgm027_using_index_of_another_table.sql`). `t` itself need not be in the catalog.
  2. `ALTER TABLE ... RENAME TO`, `ALTER INDEX ... RENAME TO` or `ALTER TABLE ... RENAME CONSTRAINT` onto a taken name, as `Catalog::table_rename_clash`, `index_rename_clash` and `constraint_rename_clash` judge it (`verify/tests/naming/rename_taken.sql`): a table, an index or an index-backed constraint needs the name free among the relations of its schema (tables, indexes, and the indexes of index-backed constraints), and a constraint, or an index backing one, needs it free among the other constraints of its table. Renaming onto the current name counts.
  3. `DROP INDEX idx`, with or without `CONCURRENTLY` or `IF EXISTS`, where `idx` is a registered index backing a PRIMARY KEY or UNIQUE constraint of its table. PostgreSQL fails it with 2BP01 (`verify/tests/other/pgm027_drop_constraint_index.sql`). An EXCLUDE constraint's index counts once the catalog registers one.
  4. `CREATE [UNIQUE] INDEX [CONCURRENTLY] idx ON t ...` without `IF NOT EXISTS`, where a relation in `t`'s schema already has the name `idx`, as `replay::relation_holding_index_name` judges it: a table, an index of any table, or the index of a PRIMARY KEY, UNIQUE or EXCLUDE constraint. PostgreSQL fails it with 42P07 and builds nothing (`verify/tests/other/pgm027_create_index_onto_taken_name.sql`); replay leaves it out on the same predicate. `t` itself need not be in the catalog: PostgreSQL fails the statement either way (42P01 when `t` does not exist).
- **Does not fire when**:
  - The `USING INDEX` index, the renamed table, index or constraint, or the dropped index is not in the catalog
  - The `USING INDEX` index belongs to the altered table, or only another schema has an index of that name
  - The new name is taken only in another schema, or, for a CHECK or FOREIGN KEY constraint, only by a relation or by another table's constraint
  - An earlier statement of the unit freed the name, by dropping or renaming away the object that had it
  - An earlier statement of the unit dropped the constraint behind the index
  - The `CREATE INDEX` has no name. PostgreSQL generates a free one (`verify/tests/naming/collisions.sql`).
  - The `CREATE INDEX` has `IF NOT EXISTS`. PostgreSQL skips it with a notice instead of failing, and replay changes nothing. PGM403 reports only `CREATE TABLE IF NOT EXISTS`, so no rule reports this no-op yet (#271).
  - The name of the `CREATE INDEX` is taken only in another schema, or only by a CHECK or FOREIGN KEY constraint
  - The name is taken only by a temporary table or an index of one, or the statement is about a temporary relation and the name is taken only by a permanent one: the two are in different schemas (§3.2). A temporary relation of an earlier migration takes no name at all, as replay removes it when its unit ends (§3.3). Two temporary relations of one unit do clash, and a statement about a permanent relation is judged as in a unit without temporary tables.
  - The unit is a down migration (`is_down`). A down migration is now linted against the schema right after its up migration (§2.1), so this exception is no longer needed for a paired one; it stays until the last step of #328 removes the rule-level down migration special cases. `rejected_statements::unit_is_judged` decides this for this rule, for `RejectedStatements` and for `UsingIndex::for_rule_deferring_to_pgm027`, so the rules listed under Other rules report a down migration's statements as if none were rejected.
- **Known limitation**: sequences, views and the indexes PostgreSQL creates on the partitions of a partitioned table are relations too, so a `CREATE INDEX` onto one of their names fails with 42P07 as well (`verify/tests/other/pgm027_create_index_onto_taken_name.sql`). The catalog does not record them (#281), so this rule does not report that.
- **Known limitation**: a drop or rename that replay misses leaves the old name taken in the catalog, so a later `CREATE INDEX` that reuses the name is reported though PostgreSQL accepts it. Known gaps: `ALTER TABLE` renaming an index and `ALTER INDEX` renaming a table (#278), and drops inside a `DO` block or a statement the parser cannot read.
- **Known limitation**: temporary tables are modelled per unit, from the `CREATE TEMPORARY TABLE` statement alone (§3.2, §3.3). What that leaves out:
  - A temporary table without `ON COMMIT DROP` lives until its session ends. A tool that applies several migrations over one connection leaves it, and its indexes, in place for the next migration, where a second `CREATE TEMPORARY TABLE` or `CREATE INDEX` of the same name fails with 42P07. Which tools do that is not measured, and it depends on which migrations one run applies, so this rule does not report it.
  - Within a unit a temporary table stays to the end of the unit: a `COMMIT` that drops an `ON COMMIT DROP` table and a `ROLLBACK` that undoes its creation are not modelled, so an unqualified name after either still resolves to the temporary table.
  - `CREATE TEMPORARY TABLE ... AS` and `SELECT ... INTO TEMPORARY` are not `CreateTable` nodes, so the table they create is not known to be temporary: its names resolve into `default_schema`, and a `CREATE INDEX` on it whose name a permanent relation has is reported though PostgreSQL accepts it.
  - An unqualified index name resolves into `pg_temp` only when a `CREATE INDEX` or `ALTER INDEX ... RENAME TO` of the unit wrote it. The generated name of an unnamed index and the name of a constraint's index need the catalog, which normalization does not have, so `DROP INDEX` or `ALTER INDEX` of such an index of a temporary table resolves into `default_schema`: it is judged, and replayed, as a statement about the permanent index of that name, if there is one.
- **Not yet reported**: `ALTER TABLE ... ADD CONSTRAINT` and `CREATE TABLE` with a PRIMARY KEY, UNIQUE or EXCLUDE constraint whose name a relation in the schema already has also fail with 42P07, but replay still applies them (#322). They are where the catalog can still register a table's index under a name another table's index has.
- **One finding per statement**: `DROP INDEX a, b` reports only the first index that fails, as PostgreSQL stops there.
- **Message (USING INDEX)**: `ADD {PRIMARY KEY|UNIQUE} USING INDEX '{index}' on table '{table}' fails: the index belongs to table '{owner}'.`
- **Message (rename)**: `Renaming table '{table}' to '{new_name}' fails: {reason}.`, `Renaming index '{index}' to '{new_name}' fails: {reason}.` or `Renaming constraint '{constraint}' on table '{table}' to '{new_name}' fails: {reason}.`, where `{reason}` is `table '{holder}' already has that name`, `index '{new_name}' on table '{holder}' already has that name` or `table '{holder}' already has a constraint named '{new_name}'`. An index backing a constraint, renamed onto a constraint name of its table, adds `the index backs a constraint that is renamed with it, and ` before the reason; an index-backed constraint renamed onto a relation name adds `the constraint's index is renamed with it, and `.
- **Message (DROP INDEX)**: `DROP INDEX '{index}' fails: constraint '{constraint}' on table '{table}' requires it. Drop the constraint instead.`
- **Message (CREATE INDEX)**: `CREATE INDEX '{index}' on table '{table}' fails: {reason}.`, where `{reason}` is `table '{holder}' already has that name` or `index '{index}' on table '{holder}' already has that name`.
- **Other rules**: while this rule is enabled, PGM504 does not fire on a rename this rule reports. PGM016 and PGM017 do not fire on a `USING INDEX` of another table's index, and PGM107 does not read that index's columns. PGM002, PGM003, PGM401 and PGM501 do not fire on a `DROP INDEX` this rule reports, including the other indexes it names. PGM402 does not fire on a `CREATE INDEX` this rule reports; PGM001 and PGM003 do, as its fix, a free name, still needs `CONCURRENTLY`. `rejected_statements::unit_is_judged` is the one decision: a unit is judged when this rule is among the rules it is linted with (`LintContext::pgm027_enabled`, which the pipeline sets from the active rule set, so `rules.disabled` and `rules.enabled` count) and it is not a down migration. In a unit that is not judged these rules judge the statements as if none were rejected, and PGM016, PGM017 and PGM107 take an index of another table for the altered table's own. Disabling this rule therefore makes no rule skip a statement because this rule would report it: each reports it as it would a statement PostgreSQL accepts, which may be nothing.
- **Known limitation**: suppressing this rule's finding on a statement (`-- pgm-lint:suppress PGM027`, or `-- pgm-lint:suppress-file PGM027` for the file) does not make the other rules report the statement. Suppression filters findings after every rule has run (§5.1), so those rules still skip it. Disable the rule in the configuration instead.
- **Replay does not depend on this rule**: replay is the same whichever rules are enabled, so a rule that reads the catalog sees the same schema with this rule disabled. PGM508 does not fire on a `CREATE INDEX` this rule would report, as replay builds no index for it, and PGM501 does not count that index as coverage; PGM502 does not count an `ADD PRIMARY KEY USING INDEX` of another table's index as a key. PGM501 does not fire on a `DROP INDEX` of only the index behind a PRIMARY KEY or UNIQUE constraint, even when that index is a foreign key's only cover: replay keeps the index, and PGM501 does not count it as dropped.
- **Statements after a rejected one**: still checked, by this rule and by the others. Replay goes on past the rejected statement, in or out of a transaction, since the migration runs them once the failing statement is fixed (#264).

#### PGM201 — `DROP TABLE` on existing table

- **Severity**: MINOR
- **Triggers**: `DROP TABLE` targeting a table that exists in `catalog_before` (not created in the same set of changed files).
- **Does not fire when**:
  - Table is new (in `tables_created_in_change`)
  - Table doesn't exist in `catalog_before`
- **Message**: `DROP TABLE '{table}' removes an existing table. This is irreversible and all data will be lost.`

#### PGM202 — `DROP TABLE CASCADE` on existing table

- **Severity**: MAJOR
- **Triggers**: `DROP TABLE ... CASCADE` targeting a table that exists in `catalog_before` (not created in the same set of changed files).
- **Does not fire when**:
  - Table is new (in `tables_created_in_change`)
  - Table doesn't exist in `catalog_before`
  - `DROP TABLE` without `CASCADE` (handled by PGM201)
- **Message (no known FK deps)**: `DROP TABLE CASCADE on '{table}' will silently drop dependent objects. Views, triggers, and rules referencing this table are not tracked by the catalog and may also be affected.`
- **Message (with FK deps)**: `DROP TABLE CASCADE on '{table}' will silently drop dependent objects. Known FK dependencies from: {dep_tables}.`

#### PGM203 — `TRUNCATE TABLE` on existing table

- **Severity**: MINOR
- **Triggers**: `TRUNCATE TABLE` targeting a table that exists in `catalog_before` (not created in the same set of changed files).
- **Does not fire when**:
  - Table is new (in `tables_created_in_change`)
  - Table doesn't exist in `catalog_before`
- **Message**: `TRUNCATE TABLE '{table}' removes all rows from an existing table. This is irreversible and does not fire ON DELETE triggers.`

#### PGM204 — `TRUNCATE TABLE CASCADE` on existing table

- **Severity**: MAJOR
- **Triggers**: `TRUNCATE TABLE ... CASCADE` where the target table exists in `catalog_before` (not created in the same set of changed files).
- **Does not fire when**:
  - Table is new (in `tables_created_in_change`)
  - Table doesn't exist in `catalog_before`
  - `TRUNCATE` without `CASCADE` (handled by PGM203)
- **Message (no known FK deps)**: `TRUNCATE TABLE '{table}' CASCADE silently extends to all tables with foreign key references to '{table}', and recursively to their dependents. Verify the full cascade chain is intentionally truncated.`
- **Message (with FK deps)**: `TRUNCATE TABLE '{table}' CASCADE silently extends to all tables with foreign key references to '{table}', and recursively to their dependents. Known FK dependencies from: {dep_tables}.`

#### PGM205 — `DROP SCHEMA CASCADE`

- **Severity**: CRITICAL
- **Triggers**: `DROP SCHEMA ... CASCADE` regardless of catalog state.
- **Does not fire when**:
  - `DROP SCHEMA` without `CASCADE` (PostgreSQL errors at runtime if the schema is non-empty)
- **Message (no known tables)**: `DROP SCHEMA '{schema}' CASCADE drops every object in the schema — tables, views, sequences, functions, and types. This is irreversible.`
- **Message (with known tables)**: `DROP SCHEMA '{schema}' CASCADE drops every object in the schema — tables, views, sequences, functions, and types. This is irreversible. Known affected tables: {table_list}.`

#### PGM301 — `INSERT INTO` existing table in migration

- **Severity**: INFO
- **Triggers**: `INSERT INTO` targeting a table that exists in `catalog_before` (not created in the same set of changed files).
- **Does not fire when**:
  - The target table is created in the same set of changed files.
  - The table does not exist in `catalog_before`.
- **Message**: `INSERT INTO existing table '{table}' in a migration. Ensure this is intentional seed data and that row volume is bounded.`

#### PGM302 — `UPDATE` on existing table in migration

- **Severity**: MINOR
- **Triggers**: `UPDATE` targeting a table that exists in `catalog_before` (not created in the same set of changed files).
- **Does not fire when**:
  - The target table is created in the same set of changed files.
  - The table does not exist in `catalog_before`.
- **Message**: `UPDATE on existing table '{table}' in a migration. Unbatched updates hold row locks for the full statement duration. Verify row volume and consider batched execution.`

#### PGM303 — `DELETE FROM` existing table in migration

- **Severity**: MINOR
- **Triggers**: `DELETE FROM` targeting a table that exists in `catalog_before` (not created in the same set of changed files).
- **Does not fire when**:
  - The target table is created in the same set of changed files.
  - The table does not exist in `catalog_before`.
- **Message**: `DELETE FROM existing table '{table}' in a migration. Unbatched deletes hold row locks and generate significant WAL. Verify row volume and consider batched execution.`

#### PGM402 — Missing `IF NOT EXISTS` on `CREATE TABLE` / `CREATE INDEX`

- **Severity**: MINOR
- **Enabled by default**: no. Opt-in: runs only when listed in `[rules] enabled` (`RuleId::default_enabled`).
- **Triggers**: `CREATE TABLE` or `CREATE INDEX` without the `IF NOT EXISTS` clause.
- **Does not fire when**:
  - The statement already includes `IF NOT EXISTS`
  - The `CREATE INDEX` has no name. PostgreSQL generates one that is free in the schema (`{table}_{cols}_idx`, then `_idx1`, `_idx2`, ...; `verify/tests/naming/collisions.sql`), so the statement cannot fail on an existing index, and `IF NOT EXISTS` requires a name
  - PGM027 is enabled and a relation in the table's schema already has the `CREATE INDEX`'s name, as PGM027 judges it. PostgreSQL rejects the statement, and `IF NOT EXISTS` would turn that into a silent no-op that builds no index; PGM027 reports it.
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
  - PGM027 is enabled and `DROP INDEX` names the index behind a PRIMARY KEY or UNIQUE constraint, as PGM027 judges it. PostgreSQL rejects it with or without `IF EXISTS`; PGM027 reports it.
- **Message (DROP TABLE)**: `DROP TABLE '{table}' without IF EXISTS will fail if the table does not exist.`
- **Message (DROP INDEX)**: `DROP INDEX '{index}' without IF EXISTS will fail if the index does not exist.`

#### PGM501 — Foreign key without covering index on referencing columns

- **Severity**: MAJOR
- **Triggers**:
  1. A foreign key on `cols` added by `CREATE TABLE` (a `FOREIGN KEY (cols) REFERENCES ...` table constraint, or a column's inline `REFERENCES`) or by `ALTER TABLE` (`ADD CONSTRAINT ... FOREIGN KEY (cols) REFERENCES ...`, or `ADD COLUMN ... REFERENCES`), where no usable index (B-tree or hash, non-partial, not ON ONLY) on the referencing table contains any of `cols`.
  2. A statement that drops a usable index covering a foreign key that exists before and after the unit, so the key is covered in `catalog_before` and not in `catalog_after`: `DROP INDEX [CONCURRENTLY]`; `ALTER TABLE ... DROP CONSTRAINT` of a PRIMARY KEY or UNIQUE constraint, which drops its index; `ALTER TABLE ... DROP COLUMN` of any column of the index, which drops the index while a key on its other columns stays. The key is matched by table and constraint name. A partition child's key covered by its parent's recursive index loses that coverage when the parent's index is dropped. Each statement is judged against the catalog just before it (`catalog_before` with the earlier statements of the unit replayed on top): the dropped index is looked up there, so one renamed earlier in the unit (`ALTER INDEX ... RENAME TO`, `ALTER TABLE ... RENAME CONSTRAINT` of a PRIMARY KEY or UNIQUE constraint, or `ADD CONSTRAINT ... USING INDEX`, which gives the index the constraint's name) is found under its new name, and so is one created earlier in the unit. The finding goes to the statement that ends the key's coverage: the key is covered just before it and not just after it, as the catalog after that statement, or `catalog_after` after the last, holds it. When the unit covers the key again and drops that coverage too, the one finding goes to the last such statement.
- **Column matching**: FK columns `(a, b)` count as covered by any usable index containing at least one of `a` or `b`, in any position: `(a, b)`, `(b, a)`, `(a)` and `(c, b)` all count. The rule does not look at column order or position (contrast with PGM508's prefix-based redundant-index check, which does). An index that leads with an FK column avoids the sequential scan even when it holds only some of the FK columns (Index Scan with a Filter, or Bitmap Heap Scan with a Recheck), though an index on all the FK columns performs better (`verify/tests/fk/pgm501_fk_seqscan_without_index.sql`).
- **Known limitation (non-leading FK column)**: an index that holds the FK columns only after another column is accepted, though it often does not avoid the scan, so the rule has a false negative there. Measured on PostgreSQL 14 to 19 in `verify/tests/fk/pgm501_fk_nonleading_index_column.sql` and its `.check.sh`, on the lookup path and on the referential-integrity check of a `DELETE` or key `UPDATE` of the referenced row, with a custom and with a generic plan:
  - FK on `b` with only index `(c, b)`; FK on `(a, b)` with only index `(c, a, b)`; a bridge table `(x_id, y_id)` with `PRIMARY KEY (x_id, y_id)` and an FK on `y_id`: Seq Scan on the referencing table on PostgreSQL 14 to 17, whether the leading column is unique per row or has 3 distinct values.
  - From PostgreSQL 18, the B-tree skip scan turns the 3-distinct-values case into an Index Scan (`Index Searches: 4`). With a leading column unique per row, PostgreSQL 18 and 19 still use a Seq Scan.
  - With wide rows (index of 30 pages, heap of 909), every version plans an Index Scan on `(c, b)` that reads the whole index (29 pages) instead of the heap: no Seq Scan node, but still work that grows with the table.
  - The `bridge-table` fixture pins the rule's side of this: no finding for either FK of `xy`, though only the FK on `x_id` leads the PRIMARY KEY index.
- **Catalog lookup**: checks indexes on the referencing table after the full file/changeset is processed (not at the point of FK creation). This avoids false positives when the index is created later in the same file/changeset. A `CREATE INDEX` whose name is already taken creates no index, as PostgreSQL rejects it and PGM027 reports it, so it covers nothing.
- **Index exclusions**: Partial indexes (with WHERE clause) and ON ONLY indexes (`only: true`) are excluded from coverage checks — partial indexes only cover a subset of rows, and ON ONLY indexes are invalid parent stubs that don't provide real FK coverage. Only B-tree and hash indexes count: GIN, GiST, BRIN and other access methods don't serve the equality lookups FK enforcement needs.
- **Partition behavior**:
  - **Partitioned parent tables**: Checks `has_indexed_fk_column` normally. A recursive index (not ON ONLY) satisfies coverage. An ON ONLY index does not.
  - **Partition children**: Checks the child's own indexes first. If none found, delegates to the parent table's indexes via `parent_table`. If the parent is not in the catalog, suppresses conservatively (common in incremental CI where the parent was created outside tracked migrations).
  - `ALTER INDEX ... ATTACH PARTITION` flips `only` to `false`, so after all children are attached, the parent index correctly satisfies FK coverage.
- **Does not fire (trigger 2) when**:
  - The foreign key is dropped in the same unit, with `DROP CONSTRAINT`, by dropping one of its columns, or with its table.
  - Another usable index contains one of the key's columns in `catalog_after`, one the unit creates included, as when the unit drops an index and creates it again, or renames it, creates a replacement and drops the renamed one.
  - The unit adds a foreign key on the same table and columns, including one dropped and added back under its name. Trigger 1 reports it once.
  - The statement is `DROP INDEX` of the index behind a PRIMARY KEY, UNIQUE or EXCLUDE constraint, which PostgreSQL rejects. Replay keeps the index whether or not PGM027 is enabled, and PGM027, while enabled, reports the statement.
  - PGM027 is enabled and the statement that ends the key's coverage is one PostgreSQL rejects, as PGM027 judges it, such as `DROP INDEX` of a covering index together with the index behind a PRIMARY KEY or UNIQUE constraint (`DROP INDEX covering_idx, orders_pkey`). It drops nothing, though replay drops the covering index; PGM027 reports it. Nothing is reported, even if an earlier accepted statement dropped another covering index.
  - The key had no usable covering index in `catalog_before`, such as a temporary index the unit creates and drops again. The unit loses no coverage.
  - The statement that ends the key's coverage drops no covering index. That is `ALTER TABLE ... DETACH PARTITION`, which this rule does not judge (see the DETACH PARTITION known limitation below), when it follows a drop that left the key covered through the parent.
  - The dropped constraint is an EXCLUDE constraint. The catalog records no index for it, so it never counts as coverage.
- **Message (trigger 1)**: `Foreign key on '{table}({cols})' has no covering index. Queries joining or filtering on these columns, and referential integrity checks, cause sequential scans on the referencing table.`
- **Message (trigger 2, DROP INDEX)**: `Dropping index '{index}' leaves foreign key '{fk}' on '{table}({cols})' without a covering index. Queries joining or filtering on these columns, and referential integrity checks, cause sequential scans on the referencing table.`
- **Message (trigger 2, DROP CONSTRAINT)**: `Dropping constraint '{constraint}' drops its index, which leaves foreign key '{fk}' on '{table}({cols})' without a covering index. Queries joining ...` (same closing sentence)
- **Message (trigger 2, DROP COLUMN)**: `Dropping column '{column}' drops index '{index}', which leaves foreign key '{fk}' on '{table}({cols})' without a covering index. Queries joining ...` (same closing sentence; `drops indexes 'a', 'b'` when it drops more than one that covered the key)
- **Known limitation**: the catalog does not record the index PostgreSQL gives each partition for an index on its partitioned parent; a partition child's key counts as covered through `parent_table` instead. `ALTER TABLE ... DETACH PARTITION` clears `parent_table`, so the catalog no longer counts the parent's index for the detached table, though PostgreSQL leaves the table its own copy (the index is detached from the parent's, not dropped; PostgreSQL documentation, not measured in `verify/`). This rule does not report `DETACH PARTITION`, nor a drop that leaves the key covered through the parent until a later `DETACH PARTITION` in the unit. After the detach, a drop of the detached table's own covering index is reported even when that copy still covers the key. Judging `DETACH PARTITION` needs the partition indexes in the catalog first (#272).
- **Accepted false negative**: an FK whose only indexed column is low-cardinality (e.g. 10 distinct values over 1M rows) produces no warning, even though the RI check still degrades to a Bitmap Heap Scan touching a large fraction of the table. This cannot be distinguished from a genuinely selective index using shape alone — the catalog has no column statistics, and requiring the covering index to also be UNIQUE does not rescue it, since the false-negative case is not unique in the referencing table either.

#### PGM502 — Table without primary key

- **Severity**: MAJOR
- **Triggers**: `CREATE TABLE` (non-temporary) with no `PRIMARY KEY` constraint, checked after the full file/changeset is processed (to allow `ALTER TABLE ... ADD PRIMARY KEY` later in the same file). An `ADD PRIMARY KEY USING INDEX` of another table's index adds no key, as PostgreSQL rejects it and PGM027 reports it; one of an index the catalog does not have counts.
- **Message**: `Table '{table}' has no primary key.`

#### PGM503 — `UNIQUE NOT NULL` used instead of `PRIMARY KEY`

- **Severity**: INFO
- **Triggers**: Table has no PK but has at least one `UNIQUE` constraint where all constituent columns are `NOT NULL`.
- **Message**: `Table '{table}' uses UNIQUE NOT NULL instead of PRIMARY KEY. Functionally equivalent but PRIMARY KEY is conventional and more explicit.`

#### PGM504 — `RENAME TABLE` on existing table

- **Severity**: INFO
- **Triggers**: `ALTER TABLE ... RENAME TO ...` on a table that exists in `catalog_before`.
- **Replacement detection**: Does **not** fire if, within the same migration unit, a `CREATE TABLE` with the old name appears after the rename. This is a common pattern (rename old table away, create replacement with the original name).
- **Does not fire when**:
  - The table does not exist in `catalog_before`
  - A replacement table with the old name is created in the same migration unit
  - PGM027 is enabled and the new name is taken (`Catalog::table_rename_clash`, judged against the state just before the statement as PGM027 judges it). PostgreSQL rejects the rename, so nothing breaks; PGM027 reports it.
- **Message**: `Renaming existing table '{old_name}' to '{new_name}' will break all queries, views, and functions referencing the old name.`

#### PGM505 — `RENAME COLUMN` on existing table

- **Severity**: INFO
- **Triggers**: `ALTER TABLE ... RENAME COLUMN ... TO ...` on a table that exists in `catalog_before`.
- **Does not fire when**:
  - The table does not exist in `catalog_before`
- **Message**: `Renaming column '{old_name}' to '{new_name}' on existing table '{table}' will break queries referencing the old column name.`

#### PGM506 — `CREATE UNLOGGED TABLE`

- **Severity**: INFO
- **Triggers**: `CREATE TABLE ... UNLOGGED` for any table.
- **Does not fire when**:
  - The `UNLOGGED` keyword is absent (permanent or temporary tables).
- **Message**: `CREATE UNLOGGED TABLE '{table}'. Unlogged tables are truncated on crash recovery and are not replicated to standbys.`

#### PGM507 — `DROP NOT NULL` on existing table allows NULL values

- **Severity**: INFO
- **Triggers**: `ALTER TABLE ... ALTER COLUMN ... DROP NOT NULL` on a table that exists in `catalog_before` (not created in the same set of changed files).
- **Does not fire when**:
  - The table is created in the same set of changed files
  - The table does not exist in `catalog_before`
- **Message**: `DROP NOT NULL on column '{col}' of existing table '{table}' allows NULL values where the application may assume non-NULL. Verify that all code paths handle NULLs.`

#### PGM508 — Duplicate or redundant index detected (prefix of another index)

- **Severity**: INFO
- **Triggers**: `CREATE INDEX` in the changed file where, after applying the migration (`catalog_after`), a non-unique index on a table is a column prefix of another index on the same table. Fires in three directions:
  1. The new index is an exact duplicate of an existing index (same columns, same access method).
  2. The new index is redundant (its columns are a prefix of an existing index).
  3. The new index makes an existing non-unique index redundant (existing index's columns are a prefix of the new one).
- **Does not fire when**:
  - The shorter (potentially redundant) index is a UNIQUE index — it enforces a constraint that the longer index does not.
  - Either index is a partial index (has a WHERE clause) — partial indexes serve different query patterns.
  - Either index has expression entries — expression indexes are not directly comparable by column name.
  - The indexes use different access methods (e.g., btree vs GIN) — different access methods serve fundamentally different query types.
  - At that point in the migration history, a relation in the table's schema already has the new index's name: an index on any table, a table, or an index-backed constraint. PostgreSQL creates no index, rejecting the statement (PGM027 reports it) or, with `IF NOT EXISTS`, skipping it with a notice, and the catalog replay creates none either. A generated name is never taken: it gets a collision suffix instead (§3.3).
  - More than one index on the table has the new index's name after the unit, so which one the statement created is unknown. The name was free just before the statement, so this takes a later statement of the unit that adds a constraint of that name to the table, which PostgreSQL rejects and the catalog replay still applies.
- **Message (exact duplicate)**: `Index '{new_idx}' on '{table}' ({cols}) is an exact duplicate of index '{existing_idx}'.`
- **Message (new is prefix)**: `Index '{shorter_idx}' on '{table}' ({shorter_cols}) is redundant — index '{longer_idx}' ({longer_cols}) covers the same prefix.`
- **Message (new makes existing redundant)**: `Index '{new_idx}' on '{table}' ({new_cols}) makes existing index '{existing_idx}' ({existing_cols}) redundant — the new index covers the same prefix.`

#### PGM509 — Mixed-case identifier or reserved word requires double-quoting

- **Severity**: INFO
- **Triggers**: Table or column names that require perpetual double-quoting. Detected in `CREATE TABLE` (table name and all column names), `ALTER TABLE ... ADD COLUMN` (column name), `RENAME TABLE` (new name), and `RENAME COLUMN` (new name). A name requires quoting if it contains uppercase characters or is a PostgreSQL reserved word.
- **Detection strategy**: `pg_query` (libpg_query) lowercases unquoted identifiers and preserves case for quoted ones. If a name contains uppercase characters, it was necessarily quoted in the DDL. If a name is a reserved word and the parse succeeded, it was necessarily quoted.
- **Does not fire when**:
  - The identifier is all-lowercase and not a PostgreSQL reserved word.
  - The identifier is a schema name or index name (only table and column names are checked).
- **Message (table)**: `Table '{name}' requires double-quoting ({reason}).`
- **Message (column)**: `Column '{col}' on table '{table}' requires double-quoting ({reason}).`
- **Message (renamed table)**: `Table '{new_name}' (renamed from '{old_name}') requires double-quoting ({reason}).`

#### PGM901 — Down migration severity cap

- **All down-migration findings are capped at INFO severity**, regardless of what the rule would normally produce.
- The same rules run on down migrations, but findings are informational only.
- A down migration is linted against the schema right after its up migration, or at its filename sort position with a warning on stderr when no up migration is found, and never changes the schema replayed for the migrations after it (§2.1).
- PGM901 is a meta-behavior, not a standalone lint rule. It has no `Rule` trait implementation and cannot be suppressed or disabled via inline comments. The 9xx range is reserved for meta-behaviors that modify how other rules operate.
- **Scope**: Down migration detection relies on filename patterns (`.down.sql` / `_down.sql` suffixes). It never applies to Liquibase changesets: neither Liquibase loader emits the SQL of `<rollback>` blocks, so no rollback SQL is linted (see §2.2).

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
- **Message**: `Column '{col}' on '{table}' uses '{type}'. The char(n) type pads with spaces, wastes storage, and is no faster than text or varchar in PostgreSQL. Use text or varchar instead.`, where `{type}` is `char({n})`. `char` and `character` written without a length print `char(1)`; only a column written `bpchar` prints `char`.

#### PGM104 — Column uses the `money` type

- **Severity**: MINOR
- **Triggers**: Column type with `TypeName.name == "money"`.
- **Message**: `Column '{col}' on '{table}' uses the 'money' type. The money type depends on the lc_monetary locale setting, making it unreliable across environments. Use numeric(p,s) instead.`

#### PGM105 — Column uses `serial`/`bigserial` instead of identity column

- **Severity**: INFO
- **Triggers**: Column with `DefaultExpr::FunctionCall { name: "nextval", .. }` on an `int4`, `int8`, or `int2` typed column. (pg_query expands `serial`→`int4 + nextval()`, `bigserial`→`int8 + nextval()`.)
- **Interaction with PGM006**: Both PGM105 and PGM006 fire on `nextval()` defaults. This is intentional — PGM006 warns about the volatile default aspect, PGM105 recommends the identity column alternative.
- **Message**: `Column '{col}' on '{table}' uses a sequence default (serial/bigserial). Prefer GENERATED { ALWAYS | BY DEFAULT } AS IDENTITY for new tables (PostgreSQL 10+). Identity columns have better ownership semantics and are the SQL standard approach.`

#### PGM106 — Column uses `json` type instead of `jsonb`

- **Severity**: MINOR
- **Triggers**: Column type with `TypeName.name == "json"` in `CREATE TABLE`, `ADD COLUMN`, or `ALTER COLUMN TYPE`.
- **Message**: `Column '{col}' on '{table}' uses 'json'. Use 'jsonb' instead — it's faster, smaller, indexable, and supports containment operators. Only use 'json' if you need to preserve exact text representation or key order.`

#### PGM107 — Primary key column uses `integer` or `smallint` instead of `bigint`

- **Severity**: MAJOR
- **Triggers**: A primary key column with `TypeName.name` in `("int4", "int2")` — i.e., `integer`, `smallint`, or their aliases. Detected in `CREATE TABLE` (inline PK or table-level `PRIMARY KEY` constraint), whose own column definitions give the types, and `ALTER TABLE ... ADD PRIMARY KEY`, which reads the types from the table as it stands just before the statement (`catalog_before` with the earlier statements of the unit replayed on top), so a column added or retyped earlier in the unit counts with its new type. For `ADD PRIMARY KEY USING INDEX`, resolves PK columns from the referenced index as it stands then too.
- **Does not fire when**:
  - The PK column type is `int8` / `bigint`
  - The column is not part of a primary key
  - `ALTER TABLE ... ADD PRIMARY KEY` on a table not in the catalog just before the statement
  - `ALTER TABLE ... ADD PRIMARY KEY (cols)` after an earlier statement of the unit changed the columns to `bigint`
  - `ADD PRIMARY KEY USING INDEX` names an index that is missing just before the statement, or, while PGM027 is enabled, one that belongs to another table (PostgreSQL rejects the statement; PGM027 reports it). While PGM027 is disabled, the rule reads the columns of another table's index as the table's own.
- **Message**: `Primary key column '{col}' on '{table}' uses {type}. Consider using bigint to avoid exhausting the integer range on high-write tables.`

#### PGM108 — Column uses `varchar(n)` instead of `text`

- **Severity**: INFO
- **Triggers**: Column type with `TypeName.name == "varchar"` and non-empty `TypeName.modifiers` (i.e., `varchar(n)` with a length) in `CREATE TABLE`, `ADD COLUMN`, or `ALTER COLUMN TYPE`. Bare `varchar` without a length is not flagged.
- **Message**: `Column '{col}' on '{table}' uses varchar({n}). Prefer text — varchar(n) has no performance benefit in PostgreSQL and adds an artificial limit that may require future schema changes.`

#### PGM109 — Column uses floating-point type instead of `numeric`

- **Severity**: MINOR
- **Triggers**: Column type with `TypeName.name` in `("float4", "float8")` in `CREATE TABLE`, `ADD COLUMN`, or `ALTER COLUMN TYPE`.
- **Message**: `Column '{col}' on '{table}' uses '{type}'. Floating-point types have precision issues (0.1 + 0.2 ≠ 0.3). Use numeric for exact values.`

#### Deferred "Don't Do This" Rules

The following rules are specified but deferred. Rule IDs are assigned only when a rule is promoted to implementation.

- Don't use `INHERITS` for partitioning (MINOR). Requires IR extension to detect `CREATE TABLE ... INHERITS`.

### 4.4 `--explain PGMnnn`

Prints a detailed explanation of the rule: what it detects, why it's dangerous, concrete examples of the failure mode, and how to fix it. The header lines (rule, severity, enabled by default, description) are followed by the rule's `src/rules/docs/pgmXXX.md` printed verbatim as CommonMark. Exits 0. No file scanning.

### 4.5 `--list-rules [enabled|disabled]`

Lists every non-meta rule with its ID, default severity, and enabled-by-default status, one per line. Omit the filter to list all rules; `enabled`/`disabled` narrow the listing to rules matching that `default_enabled()` state. Exits 0. An unrecognized filter value is a CLI parse error (exit 2). No file scanning.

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

A directive is a whole-line `--` comment (or a single-line `<!-- ... -->` comment in XML) that starts with exactly `pgm-lint:suppress` or `pgm-lint:suppress-file`, followed by rule IDs separated by commas. The following are not directives, and suppress nothing:

- A comment after a statement on the same line (`CREATE INDEX ...; -- pgm-lint:suppress PGM001`).
- A `/* pgm-lint:suppress PGM001 */` block comment.
- A space after the colon (`-- pgm-lint: suppress PGM001`).
- Uppercase (`-- PGM-LINT:SUPPRESS PGM001`), or a lowercase rule ID (`pgm001`).
- Text after a rule ID. `-- pgm-lint:suppress PGM001 small table` is read as the unknown rule `PGM001 small table`: it is ignored with a warning on stderr, and PGM001 is still reported. Write the reason in a comment line of its own. A comment line between the directive and the statement is fine.

Multiple rules in one comment: `-- pgm-lint:suppress PGM001,PGM501`

Suppressions apply before grouping (§7.4). A next-statement suppression removes that one statement from its group and from the count that decides whether the rule's findings are grouped; a file-level suppression removes the whole group.

Suppressions apply after every rule has run, so suppressing one rule's findings never changes what another rule reports. In particular, the rules that leave a statement PostgreSQL rejects to PGM027 still skip it when PGM027's finding is suppressed; only disabling PGM027 in the configuration stops them skipping it (see PGM027).

### 5.2 SonarQube suppression

SonarQube's built-in "Won't Fix" / "False Positive" workflow applies to imported findings. No special handling needed from the tool.

---

## 6. Configuration

File: `pg-migration-lint.toml` in the working directory, or the path given with `--config`.

Relative paths in the file (`migrations.paths`, `liquibase.bridge_jar_path`, `liquibase.properties_file`, `output.dir`, and a `liquibase.binary_path` with more than one path component) are resolved against the directory of the config file, not the working directory (`Config::resolve_paths`). A bare `liquibase.binary_path` such as `liquibase` is looked up on `$PATH`. Absolute paths are left unchanged.

```toml
[migrations]
# Ordered list of migration source directories/files
paths = ["db/migrations", "db/changelog.xml"]

# Ordering strategy: "liquibase" | "filename_lexicographic"
strategy = "liquibase"

# File patterns to include
include = ["*.sql", "*.xml"]

# File patterns to exclude
exclude = ["**/test/**"]

# Default schema for unqualified table names (default: "public").
# Unqualified names resolve to the schema <default_schema> for catalog lookups.
default_schema = "public"

# Whether plain SQL files run inside a transaction the migration tool opens
# (default: true when absent). Set to false when the tool runs each file
# outside a transaction. Liquibase ignores this: with the bridge a
# changeset's own runInTransaction applies, and update-sql always assumes
# true. See PGM003 and PGM026.
run_in_transaction = true

[liquibase]
# Path to liquibase-bridge.jar (preferred; enables exact changeset-to-SQL mapping)
bridge_jar_path = "tools/liquibase-bridge.jar"

# Path to liquibase binary (secondary; enables update-sql pre-processing)
binary_path = "/usr/local/bin/liquibase"

# Liquibase properties file (for update-sql connection info, secondary strategy only)
properties_file = "liquibase.properties"

# Strategy order: "bridge" → "update-sql"
strategy = "auto"

[rules]
# Rule IDs to disable globally. Findings from disabled rules are not emitted.
# Invalid rule IDs cause a config-load error (exit 2).
disabled = []

# Rule IDs to force-enable, overriding a rule's default-enabled state.
# Some rules are opt-in and only run when listed here (PGM401, PGM402 and
# PGM403 today) -- run `--list-rules disabled` to list them.
# Listing the same rule in both `enabled` and `disabled` is a config error.
enabled = []

# Per-rule severity overrides (future, not v1 — included for schema stability)
# [rules.PGM001]
# severity = "MAJOR"

[output]
# Formats to produce: "sarif", "sonarqube", "text" (default: ["sarif"])
formats = ["sarif", "sonarqube"]

# Output directory
dir = "build/reports/migration-lint"

# Optional prefix to strip from the file path of every finding before the
# reports are written (default: none). "impl/" turns impl/src/main/... into
# src/main/..., for a report consumer that expects module-relative paths.
# strip_prefix = "impl/"

# Group repeated findings (§7.4): once one rule reports at least this many
# findings at one severity in one file, report them as one finding.
# 1 = one finding per rule, severity and file; 0 = never group. Default: 5.
group_threshold = 5

[cli]
# Exit code threshold: "blocker", "critical", "major", "minor", "info", "none"
# Tool returns non-zero if any finding meets or exceeds this severity
fail_on = "critical"
```

---

## 7. Output Formats

### 7.1 SonarQube Generic Issue Import

SonarQube 10.3+ format: rule metadata (`cleanCodeAttribute`, `type`, `impacts`) lives in a top-level `rules` array that lists only the rules that fired, and each issue carries `ruleId`, `effortMinutes` and `primaryLocation`. A grouped finding (§7.4) is one issue: its lowest-line finding is the `primaryLocation` and the other findings are `secondaryLocations`, each with its own message (several can share a line when the rule fires per column). Its `effortMinutes` is the rule's effort times the number of findings in the group, so grouping does not lower the technical debt SonarQube adds up.

```json
{
  "rules": [
    {
      "id": "PGM401",
      "name": "Missing IF EXISTS on DROP TABLE / DROP INDEX",
      "description": "Missing IF EXISTS on DROP TABLE / DROP INDEX. See https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm401",
      "engineId": "pg-migration-lint",
      "cleanCodeAttribute": "COMPLETE",
      "type": "CODE_SMELL",
      "severity": "MINOR",
      "impacts": [{ "softwareQuality": "MAINTAINABILITY", "severity": "MEDIUM" }]
    }
  ],
  "issues": [
    {
      "ruleId": "PGM401",
      "effortMinutes": 30,
      "primaryLocation": {
        "message": "DROP TABLE 'report_a' without IF EXISTS will fail if the table does not exist.",
        "filePath": "db/migrations/V043__drop_reports.sql",
        "textRange": { "startLine": 1, "endLine": 1 }
      },
      "secondaryLocations": [
        {
          "message": "DROP TABLE 'report_b' without IF EXISTS will fail if the table does not exist.",
          "filePath": "db/migrations/V043__drop_reports.sql",
          "textRange": { "startLine": 2, "endLine": 2 }
        },
        {
          "message": "DROP TABLE 'report_c' without IF EXISTS will fail if the table does not exist.",
          "filePath": "db/migrations/V043__drop_reports.sql",
          "textRange": { "startLine": 3, "endLine": 3 }
        }
      ]
    }
  ]
}
```

An ungrouped finding has no `secondaryLocations`.

### 7.2 SARIF

Standard SARIF 2.1.0 schema. Upload to GitHub via `github/codeql-action/upload-sarif@v4`. This produces inline PR annotations with no API integration needed.

A grouped finding (§7.4) is one result. Its `locations` hold one location per finding, lowest line first, and each location carries that finding's own `message`. GitHub Code Scanning shows only the first location, so the result message is the first finding's message followed by the other lines (§7.4), for example `Also at lines 2, 3.` GitHub rejects an upload in which one result has more than 1,000 locations, so a group of more than 1,000 findings becomes one result per 1,000 findings, each built the same way.

### 7.3 Text

Human-readable for local development:

```
CRITICAL PGM001 db/migrations/V042__add_order_index.sql:3
  CREATE INDEX on existing table 'orders' should use CONCURRENTLY.

MAJOR PGM501 db/migrations/V042__add_order_index.sql:7
  Foreign key on 'order_items(order_id)' has no covering index.
```

A grouped finding (§7.4) is reported at its lowest line, with one more line naming the other lines (§7.4):

```
MINOR PGM401 db/migrations/V043__drop_reports.sql:1
  DROP TABLE 'report_a' without IF EXISTS will fail if the table does not exist.
  Also at lines 2, 3.
```

### 7.4 Grouped findings

When one rule fires many times in one file (for example 192 `DROP TABLE` statements without `IF EXISTS`, each a PGM401 finding), the tool reports one finding for them that lists every location.

- **When**: once a rule reports at least `output.group_threshold` findings at the same severity in one file (default 5). Findings at different severities group separately, so a group never changes a finding's severity: a rule that reports some statements at a lower severity (PGM006, PGM007, PGM020) forms one group per severity. PGM901's INFO cap applies per unit before grouping, and down migrations are files of their own. `group_threshold = 1` makes one finding per rule, severity and file; `group_threshold = 0` turns grouping off.
- **Order**: suppression comments (§5) and per-unit dedup apply first, so a suppressed statement is never a member and does not count toward the threshold. Grouping runs once over every changed unit's findings, so the findings of one file group together even when the file holds several units (Liquibase changesets).
- **Shape**: the group's lowest-line finding is its primary location, with that finding's message. The other findings are its additional locations, ordered by line, each with the message the rule gave it. A rule that fires per column (PGM101, PGM105, PGM108) can put several findings on one statement, so several locations can share a line. The group takes the place of the first of its findings in the output order; other findings keep their order.
- **Naming the other lines**: where a reporter shows one location per finding (text, the SARIF result message, `github-review`), it follows the message with the start lines of the group's other locations, each named once and leaving out the line the finding is shown at: `Also at lines 15, 22.` When the group has more findings than the lines named, the sentence counts them: `Also at lines 15, 22 (5 more findings).`, or `Also 2 more findings at this line.` when they all share the shown line.
- **Counting**: a group is one finding everywhere findings are counted: the `pg-migration-lint: N finding(s)` summary, the `github-review` severity table and `findings-count` output. `--fail-on` compares each finding's severity with the threshold, and a group keeps the severity of its members, so grouping never changes the exit code.
- **Reporters**: SARIF (§7.2), SonarQube (§7.1) and text (§7.3) as described above. `github-review` posts one inline comment for the group, anchored at its lowest-line location that lies in the pull request's diff. The comment shows that location's message and names the other lines, earlier ones included, in a second paragraph. In a modified file the group's lowest line can be old code outside the diff while a later member is new, so only a group with no location in the diff is listed in the summary comment ("outside this pull request's diff"), with the other lines named after its message.
- **Single-file changelogs**: Code Scanning and SonarQube track an alert or issue by its primary location. When one file keeps growing (a single-file Liquibase changelog, or a long-lived file edited in place), a new violation of a rule that already has a group in that file joins the existing group instead of showing up as a new alert or issue. Such layouts may want `group_threshold = 0`.

---

## 8. CLI Interface

```
pg-migration-lint [OPTIONS] [COMMAND]

OPTIONS:
  -c, --config <path>          Config file (default: ./pg-migration-lint.toml)
  --changed-files <list>       Comma-separated list of changed files
  --changed-files-from <path>  File containing changed file paths (one per line)
  --format <fmt>               Override output format (sarif|sonarqube|text)
  --fail-on <severity>         Override exit code threshold
  --explain <rule>             Print rule explanation and exit (§4.4)
  --list-rules [filter]        List rules and exit (§4.5)
  --explain-config [section]   Print the configuration reference and exit
  --validate-config            Check the configuration and exit
  -V, --version                Print version and exit
  -h, --help                   Print help

COMMANDS:
  github-review                Lint a pull request's changed files and post the findings on it

EXIT CODES:
  0  No findings at or above threshold
  1  Findings at or above threshold
  2  Tool error (config error, missing files, I/O error)
```

`--config` given explicitly must name an existing file (exit 2 otherwise). Without it, a missing `./pg-migration-lint.toml` gives a warning on stderr and the defaults.

`--explain`, `--explain-config` and `--list-rules` scan no files, and the first of them present, in that order, decides what runs.

### 8.1 `--explain-config [section]`

Prints the reference for every configuration key: its type, accepted values and default. With a section name (`migrations`, `liquibase`, `output`, `cli`, `rules`) it prints that section only. Exits 0; an unknown section is a tool error (exit 2). Reads no config file.

### 8.2 `--validate-config`

Loads the configuration (a file that does not parse or validate is exit 2, as in a lint run), prints the migration strategy, and exits without loading migrations. For `strategy = "liquibase"` it also checks the Liquibase tools and prints one line for each:

- `liquibase.bridge_jar_path`: whether the file exists. Missing is an error only when `liquibase.strategy = "bridge"`.
- `liquibase.binary_path`: a bare name is run with `--version`, a path is checked for existence. Unreachable is an error only when `liquibase.strategy = "update-sql"`.
- `liquibase.properties_file`, when set: whether the file exists. Missing is an error.

Exits 0 with `Validation passed.` when there is no error, and 2 otherwise. It does not check that `migrations.paths` or `output.dir` exist; for any other strategy it checks nothing beyond loading the file.

### 8.3 `github-review`

```
pg-migration-lint github-review [OPTIONS]

OPTIONS:
  --pr <number>           Pull request number (default: .pull_request.number in the file at $GITHUB_EVENT_PATH)
  --repo <owner/repo>     Repository (default: $GITHUB_REPOSITORY)
  --github-token <token>  Token for the GitHub REST API (default: $GITHUB_TOKEN, then $GH_TOKEN)
  -c, --config <path>     Config file, as for the lint run
  --fail-on <severity>    Override exit code threshold, as for the lint run
```

The subcommand behind the GitHub Action (`action.yml`), compiled in by the default-on `github-review` Cargo feature. It fetches the pull request's changed files and diff hunks from the GitHub API, lints those files through the same pipeline as a lint run with `--changed-files`, and posts the findings on the pull request: a finding (or group, §7.4) on a line in the diff as an inline review comment, the others in a summary comment. It always writes the SARIF report to `output.dir`, whatever `output.formats` says, and no other format. It appends `exit-code` and `findings-count` to the file at `$GITHUB_OUTPUT`, which must be set. Exit codes are those above. When the token may not post comments, as on a pull request from a fork, the findings go to the job log and to workflow annotations instead, and the exit code is still 0 or 1. The command runs in the working directory; it has no working-directory option.

**Known limitation**: a SQL statement that cannot be parsed is not a tool error. The whole file that contains it is skipped without a warning: none of its statements are linted or replayed into the catalog, and the exit code is the one the remaining findings give, 0 when there are none ([#352](https://github.com/robert-sjoblom/pg-migration-lint/issues/352)).

---

## 9. Line Number Mapping

- **Raw SQL files**: exact line numbers from `pg_query` parse positions.
- **Liquibase XML (bridge jar)**: exact line numbers. The bridge emits `xml_line` per changeset, and `pg_query` gives statement offsets within the SQL. Combined, this maps findings to precise XML source locations.
- **Liquibase XML (update-sql)**: changeset-level granularity only. Heuristic mapping from generated SQL comments back to changeset IDs.

---

## 10. Distribution

Each GitHub release carries three assets, built by `.github/workflows/release-please.yml`:

- `pg-migration-lint-x86_64-linux.tar.gz`: the binary for Linux x86_64, statically linked (`x86_64-unknown-linux-musl`). Other platforms build from source.
- `pg-migration-lint-x86_64-linux.tar.gz.sha256`: its SHA-256 checksum.
- `liquibase-bridge.jar`: the bridge jar (§2.2). Teams using Liquibase XML download both the binary and the jar, and need a JRE.

The GitHub Action (`action.yml` in the repository root) downloads the release binary and runs `github-review` (§8.3). No container image is published.

---

## 11. Project Structure

```
pg-migration-lint/
├── Cargo.toml
├── action.yml               # GitHub Action (composite): downloads the release binary, runs github-review
├── scripts/                 # Scripts the action runs
├── src/
│   ├── main.rs              # CLI entry point (clap), lint_history
│   ├── lib.rs
│   ├── config.rs            # TOML config parsing, --explain-config text
│   ├── pipeline.rs          # LintPipeline: single-pass replay and lint
│   ├── normalize.rs         # Resolves names against default_schema
│   ├── names.rs             # RelationName, ResolvedName
│   ├── paths.rs
│   ├── suppress.rs          # Suppression comment parsing
│   ├── docgen.rs            # Generates docs/rules.md (docgen feature)
│   ├── github.rs, github/   # github-review subcommand (github-review feature)
│   ├── input/
│   │   ├── sql.rs           # Raw SQL file loading, down pairing
│   │   ├── liquibase_bridge.rs    # Shell out to bridge jar, parse JSON
│   │   └── liquibase_updatesql.rs # update-sql invocation
│   ├── parser/
│   │   ├── pg_query.rs      # pg_query bindings → IR
│   │   └── ir.rs            # IR type definitions
│   ├── catalog/
│   │   ├── replay.rs        # Migration replay engine
│   │   ├── types.rs         # Catalog, TableState, IndexState, etc.
│   │   ├── generated_names.rs # Names PostgreSQL generates for constraints and indexes
│   │   └── builder.rs       # CatalogBuilder for tests
│   ├── rules/
│   │   ├── mod.rs           # Rule trait
│   │   ├── rule_id.rs       # RuleId, dispatch_rules!
│   │   ├── pgm001.rs        # One file per rule
│   │   ├── ...
│   │   ├── *.rs             # Helpers shared by rules (finding.rs, lint_context.rs, transaction_window.rs, ...)
│   │   └── docs/            # One markdown file per rule: module doc, --explain body, docs/rules.md body
│   └── output/
│       ├── sarif.rs
│       ├── sonarqube.rs
│       └── text.rs
├── bridge/                   # Java subproject
│   ├── pom.xml              # Maven build, shaded jar with Liquibase dependency
│   └── src/main/java/       # LiquibaseBridge: changelog → JSON mapping
├── docs/                     # Published documentation site (docs/rules.md is generated)
├── verify/                   # PostgreSQL behaviour checks against real servers (not part of the analyzer)
└── tests/
    ├── *.rs                  # Integration tests; pg_query_spike.rs holds the parser spikes
    ├── fixtures/repos/       # Fixture migration repositories
    └── snapshots/
```

---

## 12. Future Work (Explicitly Deferred)

- Make meta-behavior rules (PGM9xx) disablable via `rules.disabled` config, so e.g. ignoring PGM901 skips the down-migration severity cap
- Severity overrides in config
- Native SonarQube plugin (Java, Plugin API)
- Jenkins PR comment integration
- Multiple independent migration sets (monorepo)
- Declarative rule DSL for user-authored rules
- Incremental replay with caching

Open work is tracked in the repository's GitHub issues.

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
| 1.32    | 2026-12-10 | Spec sync with the code, no behaviour change (#428). Message bullets of PGM001, PGM006, PGM018, PGM020, PGM021, PGM103, PGM202, PGM504, PGM505 and PGM506 are the texts the rules print. PGM006: `now()` is stable and not reported, the rule does not fire inside `CREATE TABLE`, and `SET DEFAULT` findings are listed. PGM007: `bit(n)` widening is not a safe cast, and the `timestamp` to `timestamptz` case is measured on PostgreSQL 14 to 19 (`verify/tests/rewrites/pgm007_timestamp_to_timestamptz.sql`). §6 lists `run_in_transaction` and `strip_prefix`; §8 lists `--list-rules`, `--explain-config`, `--validate-config` and `github-review`. §10 to §12 describe the current release. |
