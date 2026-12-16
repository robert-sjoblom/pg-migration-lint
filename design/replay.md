# Catalog and replay

The linter never connects to a database. It replays every migration, in order, against an in-memory catalog (`src/catalog/types.rs`), and the rules read that catalog. Where the catalog differs from the real schema, a rule can report a problem that isn't there or miss one that is. This note says what replay models and lists what it does not follow.

Replay is in `src/catalog/replay.rs` and the catalog in `src/catalog/types.rs`. `src/catalog/generated_names.rs` has the names PG generates, `src/normalize.rs` resolves names and tracks temporary ones, and `src/pipeline.rs` decides which catalog a rule gets.

## What the catalog holds

- Tables, keyed by schema and name. The schema is always set. `normalize::resolve_units` resolves an unqualified name into `default_schema` before replay.
- Per table: columns (type, nullability, default), indexes (entries in order, uniqueness, `WHERE` text, access method, `ON ONLY`), constraints, whether it has a primary key, its partition key and its partition parent.
- An index registry: index name to owning table. An index lives in its table's schema.
- Names the history has seen without a table to go with them (`Catalog::is_seen_without_state`). `Catalog::has_seen_relation` is true for these and for every relation the catalog holds. A dropped or renamed-away permanent table leaves its name there. So does a relation replay records by name only (see below).

A table that no migration creates is not in the catalog. Replay keeps nothing for it: an `ALTER TABLE` or `CREATE INDEX` on it changes nothing, so what your own migrations add to such a table is unknown too. `LintContext` (`src/rules/lint_context.rs`) sorts a name into created in the change, in the history, never seen, or seen with no table. The user-facing side is "Tables the migration history never creates" in `docs/rules.md.j2`.

## How statements are replayed

- `CREATE TABLE` adds the table. `PARTITION OF` copies the parent's columns when the catalog has the parent and records the parent.
- `CREATE TABLE IF NOT EXISTS` of a table the catalog has is skipped with a stderr warning. Without `IF NOT EXISTS` the new definition replaces the old one, also with a warning. PG rejects that statement while the table exists, so in a history that ran, the table was dropped somewhere replay did not see, and the new definition is the schema.
- `ALTER TABLE` runs in passes: drops, column changes, added constraints, `VALIDATE CONSTRAINT`, then attach and detach. So `DROP CONSTRAINT pk, ALTER COLUMN a DROP NOT NULL` makes `a` nullable, as in PG.
- A column is NOT NULL when created so (`NOT NULL`, inline `PRIMARY KEY`, a serial type, an identity column), after `SET NOT NULL`, or as a key column of a primary key however the key is written. It stays NOT NULL after the key is dropped, as in PG. `DROP NOT NULL` on a key column of the table's primary key changes nothing.
- `SET NOT NULL` and an accepted `DROP NOT NULL` on a partitioned table reach every partition under it, at every level, unless the statement says `ONLY`.
- `DROP COLUMN` removes the column, every index with a key or expression that references it, and every constraint that involves it.
- `CREATE INDEX` adds the index to its table. When a relation in the table's schema already has the name, nothing is created and stderr gets a `CREATE INDEX ... skipped` warning. PG rejects that statement, or skips it with `IF NOT EXISTS`.
- `DROP INDEX` of the index behind a PRIMARY KEY, UNIQUE or EXCLUDE constraint changes nothing. PG rejects it.
- `ADD PRIMARY KEY` or `ADD UNIQUE ... USING INDEX` that names an index of another table leaves the whole statement out. PG rejects it.
- A table, index or constraint rename onto a taken name changes nothing. PG rejects it.
- A PRIMARY KEY or UNIQUE constraint and its index share one name. Replay drops and renames the two together. An unnamed constraint or index gets the name PG would generate, cut to 63 bytes and numbered when taken (`generated_names.rs`, measured in `verify/tests/naming/`).
- `ALTER INDEX ... ATTACH PARTITION` clears the parent index's `ON ONLY` flag.
- `ATTACH PARTITION` sets the child's parent. Every form of `DETACH PARTITION` clears it.
- `DROP TABLE` removes the table. Dropping a partitioned parent removes its partitions too, with or without `CASCADE`.
- `DROP SCHEMA ... CASCADE` removes every table in the schema. Without `CASCADE` it changes nothing.
- `CREATE TABLE ... AS`, `SELECT ... INTO`, `CREATE MATERIALIZED VIEW`, `CREATE VIEW`, `CREATE SEQUENCE`, `CREATE FOREIGN TABLE` and `CREATE TYPE ... AS (...)` record the name as seen and nothing else.
- DML, `TRUNCATE`, `CLUSTER`, `VACUUM`, `REINDEX`, transaction control, statements the IR ignores and statements that failed to parse change nothing.
- Down migrations are never replayed. The loader leaves them out of the history.

No rule reports a statement because the catalog shows that PG rejects it. A rule reports such a statement as it would one PG accepts, reading the catalog replay leaves.

## Temporary tables

An unqualified `CREATE TEMPORARY TABLE` is keyed in the schema `pg_temp`, and so are its named indexes. A temporary relation and a permanent one of the same name are separate entries. `normalize::SessionNames` resolves later unqualified uses of the name in the same unit into `pg_temp`.

Replay takes each unit to run in a session of its own. `replay::end_session` removes every `pg_temp` table when the unit ends. The `catalog_after` a rule sees for a linted unit still has them.

## Which catalog a rule gets

`LintPipeline` (`src/pipeline.rs`) walks the history once. For a changed unit it applies the unit and hands the rules both states: `catalog_before` and `catalog_after`. `catalog_before` is a second catalog the pipeline keeps one unit behind while consecutive units are linted, so it copies the catalog only for a linted unit that does not directly follow another linted one. A rule that needs the schema just before one statement uses `replay::map_with_state_before`, which replays the unit's earlier statements on a copy of `catalog_before`.

`catalog_before` has each table under the name it had before the unit. After `ALTER TABLE orders RENAME TO purchases` a statement writes `purchases`, and `catalog_before` has no such table. So the pipeline's replay of a changed unit also writes `TablesBeforeUnit` (`src/catalog/replay/tables_before_unit.rs`). It compares the catalog before and after each `CREATE TABLE`, `CREATE TABLE ... AS`, table rename, `DROP TABLE` and `DROP SCHEMA`, and records what each name means from that statement on. It never judges a rename itself, so a rename replay rejects leaves no entry. A rule asks `LintContext::table_before_unit(statement index, name)` and gets the table as it was before the unit, a table the change created, an unseen table or no table.

Only a name that an accepted table rename of the unit takes or gives is followed this way. Every other name gets one answer for the whole unit, so `DROP TABLE x; CREATE TABLE x (...)` makes `x` a new table in all of the file, with or without a rename of another table next to it. A unit without a table rename records nothing. A unit with a `ROLLBACK`, `ROLLBACK TO` or `ROLLBACK PREPARED` records nothing either, because replay applies the statements they undo (#371). `ROLLBACK TO` and `ROLLBACK PREPARED` have no IR node, so `replay::rolls_something_back` goes by the first keyword of a statement the IR ignores or that failed to parse. Its names are judged as before the unit, so a rename that is not rolled back isn't followed there. The rules behind `alter_table_check::check_alter_actions` ask `table_before_unit`. So do PGM201 and PGM203. Their `CASCADE` list is read under the name the table had before the unit, and a referencing table the unit renamed is listed under its old name (#435). PGM005 asks it for the parent and for the table to attach. PGM024 (`partition_parent_lock.rs`) reads which table is a partition of which from `catalog_before` and compares tables by the name they had before the unit (`LintContext::name_before_unit`). That goes for the partition a statement drops, the tables the unit drops and the partitions it detaches. Its message names the parent by the name it has when the statement runs. PG locks the same relations after a rename (`verify/lock-tests/tests/partition_parent_lock_after_rename.rs`). PGM001, PGM006, PGM013, PGM016, PGM017, PGM018, PGM020, PGM021, PGM302, PGM403, PGM504 and PGM505 ask `table_before_unit` for the table their statement names. PGM002 gets the table from the index it drops. That table is the one `catalog_before` has the index on, so the rule asks what that name meant at the first statement. When a rename takes or gives that name and the unit has a statement that can give an index a name (`CREATE INDEX`, `CREATE TABLE`, `ALTER TABLE`, `ALTER INDEX ... RENAME`), the rule also replays the unit up to the `DROP INDEX`. An index of that name on another table there is the one the statement drops. The drop is reported under that table's name when the table is an existing one, and isn't reported when the change created the table. No rule asks by the name alone (#361), and the `LintContext` helpers that answered that way are gone. `tests/fixtures/repos/rename-in-file/` has these cases as migration files.

## What replay does not follow

Each of these can give a false finding or hide a real one. Check here before you trust the catalog in a new rule.

Statements replay can't read:

- A statement that fails to parse, and everything inside a `DO` block or a function. The catalog does not record what such a statement touched, so later statements are linted against a schema without its changes. PGM902 reports a parse failure in a changed file. In a file that is only replayed the run warns on stderr, and in a changed file too when PGM902 is disabled. A baseline schema file would fix the schema past such a file (#513).
- Changes made outside the tracked migrations.
- `ROLLBACK`. A statement in a transaction that is rolled back is replayed like any other (#371).

Relations without state:

- A table made by `CREATE TABLE ... AS`, `SELECT ... INTO` or `CREATE MATERIALIZED VIEW` has no columns in the catalog (#437).
- Views, sequences and foreign tables are names only. Dropping one is not replayed, so its name stays seen. The sequence behind a serial or identity column is not recorded at all.
- Columns that a table gets from `LIKE` or `INHERITS` are not in the catalog (#395).

Columns and nullability:

- `ADD COLUMN IF NOT EXISTS` always adds the column and its inline constraints, also when the table already has the column and PG skips the statement (#441).
- `ADD PRIMARY KEY` on a partitioned table marks the key columns NOT NULL on that table only. PG marks them on every existing partition too (#400).
- `ADD COLUMN` and `DROP COLUMN` on a partitioned table change the named table only. The partitions keep the columns they copied when they were created.
- `ALTER COLUMN ... ADD GENERATED ... AS IDENTITY` and `DROP IDENTITY` are not replayed.
- `DROP NOT NULL` is not checked against identity columns, which PG rejects. On a partition whose primary key comes from its parent it makes the column nullable, though PG rejects it. The catalog gives the partition no primary key constraint of its own.
- Replay marks key columns NOT NULL for an `ADD PRIMARY KEY` that PG rejects, such as a second primary key on a table.
- A named `NOT NULL` constraint (`CONSTRAINT name NOT NULL`) loses its name. `DROP CONSTRAINT` of it changes nothing, so the column stays NOT NULL (#287).

Indexes and constraints:

- A partial index whose `WHERE` clause references a dropped column is kept, though PG drops it (#319).
- `DROP COLUMN` of a column that an expression element of an EXCLUDE constraint references removes the constraint, though PG rejects the statement without `CASCADE`.
- The index replay makes for a PRIMARY KEY or UNIQUE constraint has no `INCLUDE` columns (#360) and is recorded as btree. With `USING INDEX` the constraint takes the existing index as it is.
- An EXCLUDE constraint has no index in the catalog.
- Foreign keys on other tables that reference a dropped table are not removed.
- `CREATE INDEX` on a table the catalog does not have is not recorded.

Taken names:

- Sequences, views and the indexes PG creates on partitions are relations in PG. The catalog doesn't count their names as taken (#281). A `CREATE INDEX` or rename onto one of their names is replayed, though PG rejects it.
- A drop or rename that replay misses leaves the old name taken. A later `CREATE INDEX` that reuses the name then gets a false `skipped` warning and its index is missing from the catalog. Known gaps: `ALTER TABLE` naming an index in a rename and `ALTER INDEX` naming a table (#278), and drops in a `DO` block.
- `ADD CONSTRAINT` or `CREATE TABLE` with a PRIMARY KEY, UNIQUE or EXCLUDE constraint whose name a relation already has is still replayed, though PG rejects it.
- A second `CREATE TABLE` of a name replaces the first. A migration that repeats a table by mistake gets only the stderr warning (#557). The skipped `CREATE INDEX` gets only its warning too (#537).

Temporary tables:

- A temporary table without `ON COMMIT DROP` lives until its session ends. A tool that runs several migrations over one connection leaves it in place for the next migration. Replay removes it at the end of the unit.
- Within a unit a temporary table stays to the end. A `COMMIT` that drops an `ON COMMIT DROP` table and a `ROLLBACK` that undoes its creation are not modelled.
- `CREATE TEMPORARY TABLE ... AS` and `SELECT ... INTO TEMPORARY` are not known to be temporary. Their names resolve into `default_schema` (#366).
- An unqualified index name resolves into `pg_temp` only when a `CREATE INDEX` or `ALTER INDEX ... RENAME TO` of the unit wrote it. The generated name of an unnamed index, or of a constraint's index, on a temporary table resolves into `default_schema`.
