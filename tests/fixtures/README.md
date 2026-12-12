# Test Fixtures

This directory contains test fixtures for pg-migration-lint.

## Structure

- `repos/` - Full fixture repositories for integration tests
  - `all-rules/` - One violation per rule, expect findings for all rules
  - `bridge-table/` - Tests PGM501 on a bridge table whose composite PK `(x_id, y_id)` the rule counts as covering both FKs, expect no PGM501 finding. The FK on `y_id` is an accepted false negative: PostgreSQL does not use that index for it (`verify/tests/fk/pgm501_fk_nonleading_index_column.sql`)
  - `catalog-ops/` - Tests catalog operations: DROP NOT NULL, DROP CONSTRAINT, SET/DROP DEFAULT, hash indexes, an `ADD PRIMARY KEY USING INDEX` of another table's index and a `CREATE UNIQUE INDEX` onto another table's index name, which replay leaves out
  - `clean/` - All migrations correct, expect 0 findings
  - `default-schema/` - Tests that the findings depend on `default_schema`: the same tables are written bare and qualified with `app.`, so with `"app"` they are one table (PGM001 on existing tables, an index built under the qualified name covers a foreign key added under the bare name, an index name taken in schema `app` is PGM027, a `DROP INDEX` by bare name is PGM002 and PGM501) and with `"public"` they are not
  - `down-migrations/` - Tests that a down migration never changes the replayed schema: `V001__create_users_down.sql` drops the table `V001__create_users.sql` creates, and `V002__index_users_email.sql` still indexes an existing table (PGM001), linted or replayed
  - `enterprise/` - Realistic 31-file migration history based on anonymized production schema
  - `fk-with-later-index/` - Tests PGM501 FK detection across migration boundaries: an FK added before its covering index, the index dropped again later, created again, and then renamed and dropped under its new name in one file
  - `go-migrate/` - Tests go-migrate convention (.up.sql / .down.sql pairs)
  - `liquibase-fresh/` - Liquibase fixture for the bridge fresh-repo test (every changeset changed, expect only PGM402)
  - `liquibase-multi-schema/` - Tests Liquibase bridge with multi-schema changelogs
  - `liquibase-rollback/` - Liquibase changesets with `<rollback>` blocks (inline SQL, nested changes, `<sqlFile>`, a `changeSetId` reference, empty, rollback only) and a derived rollback; both loaders must emit only the forward SQL
  - `liquibase-xml/` - Liquibase XML fixture for bridge tests
  - `multi-schema/` - Tests catalog tracking across multiple schemas (cross-schema FKs, name isolation, drop isolation)
  - `paired-downs/` - Tests that a down migration is linted against the schema right after its up migration: go-migrate `.down.sql` files that sort before their `.up.sql` (`000002_index_users_email.down.sql` drops the index its up creates, PGM002 capped to INFO), and `000003_scale_down.sql`, a forward migration named like a down migration, which has no up migration and gets the stderr warning when linted
  - `partition-lock-hazard/` - Tests PGM024 and PGM026 on a repartition of 5 partitioned parents in one transaction (PGM024: one finding per parent; PGM026: one finding naming all five), the safe DETACH CONCURRENTLY then DROP, and two whole hierarchies dropped partitions first (neither rule fires)
  - `repeated-findings/` - Grouping: 20 `DROP TABLE` without IF EXISTS in one file (PGM201 and PGM401 floods), and a file where one suppressed statement keeps PGM401 below `group_threshold`
  - `schema-qualified/` - Tests schema-qualified names and cross-schema references
  - `suppressed/` - All violations suppressed via inline comments, expect 0 findings

## Usage

Component tests use individual SQL snippets.
Integration tests use the full repositories in `repos/`.
