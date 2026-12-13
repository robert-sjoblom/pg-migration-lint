# Test Fixtures

This directory contains test fixtures for pg-migration-lint.

## Structure

- `repos/` - Full fixture repositories for integration tests
  - `all-rules/` - One violation per rule, expect findings for all rules
  - `bridge-table/` - Tests PGM501 on a bridge table whose composite PK `(x_id, y_id)` the rule counts as covering both FKs, expect no PGM501 finding. The FK on `y_id` is an accepted false negative: PostgreSQL does not use that index for it (`verify/tests/fk/pgm501_fk_nonleading_index_column.sql`)
  - `catalog-ops/` - Tests catalog operations: DROP NOT NULL, DROP CONSTRAINT, SET/DROP DEFAULT, hash indexes, an `ADD PRIMARY KEY USING INDEX` of another table's index and a `CREATE UNIQUE INDEX` onto another table's index name, which replay leaves out
  - `clean/` - All migrations correct when every file is changed, expect 0 findings (`V003` indexes a table `V001` created without `CONCURRENTLY`)
  - `enterprise/` - Realistic 31-file migration history based on anonymized production schema
  - `fk-with-later-index/` - Tests PGM501 FK detection across migration boundaries: an FK added before its covering index, the index dropped again later, created again, and then renamed and dropped under its new name in one file
  - `go-migrate/` - Tests go-migrate convention (.up.sql files are loaded, their .down.sql files are ignored)
  - `go-migrate-real-world/` - golang-migrate history of migration patterns seen in real migration histories, with invented names: repartitions by swap (with and without `IF NOT EXISTS`), `CONCURRENTLY` statements one per file and many per file, `ON ONLY` and `ATTACH PARTITION` inside `DO` blocks, `DROP TABLE ... CASCADE` then `CREATE TABLE IF NOT EXISTS`, a hypertable conversion, up and down files that do not pair by name (every down file is ignored). `tests/real_world_go_migrate.rs` lints each file as the only changed file and pins the exact findings, including the ones that are wrong or missing today
  - `liquibase-fresh/` - Liquibase fixture for the bridge fresh-repo test (every changeset changed, expect only PGM402)
  - `liquibase-line-numbers/` - A YAML master that includes a formatted SQL, a YAML and a JSON changelog. `tests/bridge.rs` runs the binary over a copy through the bridge, and the bridge's `ChangelogLineNumbersTest` reads it directly: each statement must be reported on its line of the file, whatever comments, `--rollback` and `--preconditions` lines, `splitStatements:false`, `endDelimiter` or `sql` blocks stand around it
  - `liquibase-multi-schema/` - Tests Liquibase bridge with multi-schema changelogs
  - `liquibase-real-world/` - Liquibase changelog of patterns seen in real migration histories, with invented names: an identity column added to an existing table, an index name that is taken, a foreign key indexed in the next changeset, the NOT NULL recipe with and without `lock_timeout`, an enum replaced by a type of the same name, a nameless `<dropPrimaryKey>`, `<sqlFile>`, `dbms` preconditions, a file included twice, an unresolved `${property}`, a formatted SQL file with two changesets. `tests/real_world_liquibase.rs` lints each file as the only changed file through the bridge (CI only) and pins the exact findings, including the ones that are wrong or missing today
  - `liquibase-rollback/` - Liquibase changesets with `<rollback>` blocks (inline SQL, nested changes, `<sqlFile>`, a `changeSetId` reference, empty, rollback only) and a derived rollback; both loaders must emit only the forward SQL
  - `liquibase-search-path/` - Spring Boot layout for `[liquibase] search_paths`: a YAML master under `src/main/resources/db/changelog` whose `include` and `includeAll` are written relative to `src/main/resources`. `tests/bridge.rs` runs the binary over a copy with each loader and checks that findings and `--changed-files` use the paths on disk
  - `liquibase-skipped-change/` - A YAML master that includes an XML, a YAML and a JSON changelog whose changesets hold a `loadData` beside a `createTable` or `createIndex`. The bridge skips the `loadData` alone: `tests/bridge.rs` and the bridge's `SkippedChangeTest` check that the other changes are emitted on their lines, that a table created beside a `loadData` is known to later changesets, and that a changeset of only a `loadData` gives no unit
  - `liquibase-xml/` - Liquibase XML fixture for bridge tests
  - `multi-schema/` - Tests catalog tracking across multiple schemas (cross-schema FKs, name isolation, drop isolation)
  - `paired-downs/` - Tests that `.down.sql` files are ignored: go-migrate down files that sort before their `.up.sql` and drop the table or index it creates; they get no finding when changed. `000003_scale_down.sql` is a forward migration named like a down migration: it is loaded and linted (PGM008)
  - `partition-lock-hazard/` - Tests PGM024 on a repartition of 5 partitioned parents in one transaction (one CRITICAL finding per parent, each naming all five), the safe DETACH CONCURRENTLY then DROP, two whole hierarchies dropped partitions first (no finding), and two parents locked alone and then together, where per-unit dedup keeps each parent's CRITICAL finding from the shared transaction, not the MAJOR one from where it is locked alone
  - `repeated-findings/` - Grouping: 20 `DROP TABLE` without IF EXISTS in one file (PGM201 and PGM401 floods), and a file where one suppressed statement keeps PGM401 below `group_threshold`
  - `schema-qualified/` - Tests schema-qualified names and cross-schema references
  - `suppressed/` - All violations suppressed via inline comments, expect 0 findings
  - `transaction-modes/` - `[migrations] transaction_mode`: a file that holds one `CREATE INDEX CONCURRENTLY` (PGM003 under `one_transaction_per_file` only) and a file that holds a `SET` before one (PGM003 under `one_transaction_per_file` and under `one_query_per_file`, which is also the run without the key, not under `one_statement_at_a_time`)
  - `unseen-tables/` - A history that starts after its first tables exist: `V001` creates one table, a view and a sequence, and the later files work on tables no migration creates. `tests/unseen_tables.rs` runs the binary over it with `V002` onwards changed and reads the text and SARIF reports: `V002` gets a finding with the unseen-table note, `V003` a suppressed one, `V004` has PGM001 findings on tables in the history and on unseen tables, which group separately, `V005` and `V006` swap an unseen table for a new one (the rename-away and the drop of the old table are reported, statements on the replacement are not), `V007` creates a table `IF NOT EXISTS` under an unseen name, which makes it a new table, `V008` alters a view and a sequence the history creates with `ALTER TABLE` (no finding), and `V009` drops `tmp_ids` if it exists before it creates a temporary table of that name (no finding: the name is not an unseen table's). The PGM502 finding on `V005` is wrong today: the rule looks the created table up under the name it had before the rename
  - `unpadded-versions/` - Tests the file order with version numbers of different widths: `V10__index_orders.sql` indexes without CONCURRENTLY the table `V2__create_orders.sql` creates, and gets PGM001 because `V2` is replayed before `V10`

## Usage

Component tests use individual SQL snippets.
Integration tests use the full repositories in `repos/`.
