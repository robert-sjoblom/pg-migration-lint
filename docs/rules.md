---
layout: default
title: Rule Reference
---

# Rule Reference
{: #rule-reference}

Each rule looks for one kind of problem in the changed migration files. Every finding has a severity. There are 47 rules. Click an id for what the rule reports and how to fix it. `pg-migration-lint --explain PGM001` prints a rule's text in the terminal.

To turn a rule off everywhere, list it under `disabled` in the `[rules]` section of the [config file](configuration#rules). To turn it off for one statement or one file, see [Suppression](#suppression).

The severity is what the rule usually reports. Some rules report some cases higher or lower. The rule's section says when. [Severity levels](#severity-levels) says what each level means.

An opt-in rule runs only when you list it under `enabled` in `[rules]`. See [Opt-in rules](#opt-in-rules).

An id from 2.x that isn't in the table is under [Removed rules](#removed-rules).

| Rule | Severity | Default | What it reports |
|------|----------|---------|-----------------|
| [PGM001](#pgm001) | Critical | On | Missing CONCURRENTLY on CREATE INDEX |
| [PGM002](#pgm002) | Major | On | Missing CONCURRENTLY on DROP INDEX |
| [PGM003](#pgm003) | Critical | On | CONCURRENTLY inside transaction |
| [PGM004](#pgm004) | Critical | On | DETACH PARTITION on existing table without CONCURRENTLY |
| [PGM005](#pgm005) | Major | On | ATTACH PARTITION of existing table without pre-validated CHECK |
| [PGM006](#pgm006) | Critical | On | Volatile default, identity or stored generated column on existing table |
| [PGM007](#pgm007) | Critical | On | ALTER COLUMN TYPE on existing table causes table rewrite |
| [PGM008](#pgm008) | Critical | On | ADD COLUMN NOT NULL without DEFAULT on existing table |
| [PGM009](#pgm009) | Info | On | DROP COLUMN on existing table |
| [PGM010](#pgm010) | Minor | On | DROP COLUMN silently removes unique constraint |
| [PGM011](#pgm011) | Major | On | DROP COLUMN silently removes primary key |
| [PGM013](#pgm013) | Critical | On | SET NOT NULL on existing table requires ACCESS EXCLUSIVE lock |
| [PGM014](#pgm014) | Critical | On | ADD FOREIGN KEY on existing table without NOT VALID |
| [PGM015](#pgm015) | Critical | On | ADD CHECK on existing table without NOT VALID |
| [PGM016](#pgm016) | Critical | On | ADD PRIMARY KEY on existing table without USING INDEX |
| [PGM017](#pgm017) | Critical | On | ADD UNIQUE on existing table without USING INDEX |
| [PGM018](#pgm018) | Critical | On | CLUSTER on existing table |
| [PGM019](#pgm019) | Critical | On | ADD EXCLUDE constraint on existing table |
| [PGM020](#pgm020) | Minor | On | DISABLE TRIGGER on table suppresses FK enforcement |
| [PGM021](#pgm021) | Critical | On | VACUUM FULL on existing table |
| [PGM022](#pgm022) | Critical | On | Missing CONCURRENTLY on REINDEX |
| [PGM024](#pgm024) | Major | On | DROP TABLE or CREATE TABLE PARTITION OF locks the parent partitioned table |
| [PGM101](#pgm101) | Minor | On | Column uses timestamp without time zone |
| [PGM102](#pgm102) | Minor | On | Column uses timestamp or timestamptz with precision 0 |
| [PGM103](#pgm103) | Minor | On | Column uses char(n) type |
| [PGM104](#pgm104) | Minor | On | Column uses the money type |
| [PGM105](#pgm105) | Info | On | Column uses serial/bigserial instead of identity column |
| [PGM106](#pgm106) | Minor | On | Column uses json type instead of jsonb |
| [PGM107](#pgm107) | Major | On | Primary key column uses integer or smallint instead of bigint |
| [PGM108](#pgm108) | Info | Opt-in | Column uses varchar(n) instead of text |
| [PGM109](#pgm109) | Minor | On | Column uses floating-point type instead of numeric |
| [PGM201](#pgm201) | Minor | On | DROP TABLE on existing table |
| [PGM203](#pgm203) | Minor | On | TRUNCATE TABLE on existing table |
| [PGM205](#pgm205) | Critical | On | DROP SCHEMA CASCADE |
| [PGM302](#pgm302) | Minor | On | UPDATE or DELETE on existing table in migration |
| [PGM401](#pgm401) | Minor | Opt-in | Missing IF EXISTS on DROP TABLE / DROP INDEX |
| [PGM402](#pgm402) | Minor | Opt-in | Missing IF NOT EXISTS on CREATE TABLE / CREATE INDEX |
| [PGM403](#pgm403) | Minor | Opt-in | CREATE TABLE IF NOT EXISTS for already-existing table is a misleading no-op |
| [PGM501](#pgm501) | Major | On | Foreign key without covering index on referencing columns |
| [PGM502](#pgm502) | Major | On | Table without primary key |
| [PGM503](#pgm503) | Info | On | UNIQUE NOT NULL used instead of PRIMARY KEY |
| [PGM504](#pgm504) | Major | On | RENAME TABLE on existing table |
| [PGM505](#pgm505) | Major | On | RENAME COLUMN on existing table |
| [PGM506](#pgm506) | Info | On | CREATE UNLOGGED TABLE |
| [PGM508](#pgm508) | Minor | On | Duplicate or redundant index detected (prefix of another index) |
| [PGM509](#pgm509) | Info | On | Mixed-case identifier or reserved word requires double-quoting |
| [PGM902](#pgm902) | Critical | On | Statement fails to parse |

## How to use

### Opt-in rules
{: #opt-in-rules}

4 of the 47 rules are opt-in: [PGM108](#pgm108), [PGM401](#pgm401), [PGM402](#pgm402), [PGM403](#pgm403). They are off by default and run only when the configuration file lists them:

```toml
[rules]
enabled = ["PGM108", "PGM401", "PGM402", "PGM403"]
```

`pg-migration-lint --list-rules disabled` lists them from the CLI.

### Tables the migration history never creates

Many rules report a statement only on an existing table, one that has rows to lock, scan, rewrite or lose. A table that an earlier migration creates is existing. A table that the changed files create is new, and those rules leave it alone.

A table that no migration creates is treated as existing too. Migration histories often start after the first tables exist: the history was begun from a baseline taken elsewhere, or the tables were made by hand or by another tool. Until 3.0 most rules skipped statements on such tables. Now they are reported, and each such finding ends with:

```text
The linter has not seen 'orders' created in the migration history: it assumes the table exists and knows nothing else about it.
```

The linter knows nothing of such a table's columns, indexes or constraints, which shows in three ways:

- Rules that report a statement unless the schema shows it is safe report it: PGM005 and PGM013 cannot see a validated `CHECK`, PGM007 cannot see the old column type, and PGM501 cannot see a covering index.
- Rules that report what the schema shows a statement breaks have nothing to report: PGM002, PGM010, PGM011, PGM508, `USING INDEX` in PGM016 and PGM017, and PGM107 for a key column the statement does not add itself.
- A table created where the linter cannot see it, in a `DO` block or by a function the migration calls, looks the same as one created before the history starts.

The linter keeps nothing about such a table, also not what your own migrations add to it. An index, a `CHECK` or a column that an earlier migration added is unknown too. So PGM501 reports a foreign key on it even when an earlier migration created the covering index.

A table that an earlier migration dropped or renamed away is not an existing table, and these rules skip statements on its old name. A statement on a table that no migration creates isn't reported either when a later statement of the same migration renames another table to its name. PGM006 is the exception. It reports on every table the changed files don't create. It skips a name whose table the same migration renamed away.

When a finding on such a table is wrong, acknowledge it with a suppression comment. A table created with `CREATE TABLE ... AS`, `SELECT ... INTO` or `CREATE MATERIALIZED VIEW` is not one of these tables: the linter sees it created, though it does not record its columns. A view, a sequence or a foreign table that a migration creates is not one either, so `ALTER TABLE` on it is not reported. Statements written for another kind of relation (`ALTER VIEW`, `ALTER SEQUENCE`, `ALTER FOREIGN TABLE`, `ALTER TYPE`) are never reported by these rules.

### Suppression
{: #suppression}

Rules can be suppressed inline with SQL comments:

```sql
-- Suppress a single statement:
-- pgm-lint:suppress PGM001
CREATE INDEX idx_foo ON bar (col);

-- Suppress an entire file:
-- pgm-lint:suppress-file PGM001,PGM501
```

A `suppress-file` comment applies to the whole file wherever it stands, also after the statements it suppresses. Put it at the top, where a reader sees it first.

A directive is a whole-line `--` comment that starts with exactly `pgm-lint:suppress` or `pgm-lint:suppress-file`, followed by rule IDs separated by commas. The following are not directives, and suppress nothing:

- A comment after a statement on the same line (`CREATE INDEX ...; -- pgm-lint:suppress PGM001`).
- A `/* pgm-lint:suppress PGM001 */` block comment.
- A space after the colon (`-- pgm-lint: suppress PGM001`).
- An uppercase directive (`-- PGM-LINT:SUPPRESS PGM001`). Only the rule IDs are read in any letter case: `-- pgm-lint:suppress pgm001` suppresses PGM001.
- Text after a rule ID. `-- pgm-lint:suppress PGM001 small table` is read as the unknown rule `PGM001 small table`: it is ignored with a warning on stderr, and PGM001 is still reported. Write the reason in a comment line of its own. A comment line between the directive and the statement is fine.

In a Liquibase XML changelog the directives are XML comments (`<!-- pgm-lint:suppress PGM001 -->`), and `pgm-lint:suppress` covers the whole changeset it stands above or in, not a single statement. See [Liquibase](https://robert-sjoblom.github.io/pg-migration-lint/liquibase).

## Severity levels
{: #severity-levels}

| Severity | Meaning |
|----------|---------|
| **Critical** | Causes downtime, data corruption, or deploy failure. Must be fixed. |
| **Major** | Performance issues or schema-integrity problems. Should be fixed. |
| **Minor** | Potentially unintended behavior or style issues. Review recommended. |
| **Info** | Informational — flags intentional but noteworthy operations. |

---

## 0xx — Unsafe DDL Rules

### PGM001 — Missing CONCURRENTLY on CREATE INDEX
{: #pgm001}

**Severity**: Critical

Detects `CREATE INDEX` on an existing table without the `CONCURRENTLY` option. Without `CONCURRENTLY`, PostgreSQL holds a SHARE lock for the whole index build. That blocks all writes (inserts, updates, deletes). Reads still work.

**Example** (bad):
```sql
CREATE INDEX idx_orders_status ON orders (status);
```

**Fix** (in a migration of its own, outside a transaction):
```sql
CREATE INDEX CONCURRENTLY idx_orders_status ON orders (status);
```

`CREATE INDEX CONCURRENTLY` can't run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere). [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] transaction_mode` for all of them. Under `"one_query_per_file"`, the default, a file that holds nothing but the `CONCURRENTLY` statement runs outside a transaction block. Under `"one_transaction_per_file"`, PGM003 reports such a migration even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.

Doesn't fire when the table is created in the same set of changed files (nothing uses the table yet, so the lock blocks no one).

On a partitioned table `CONCURRENTLY` isn't possible, and the finding says what to do there. Create the index `ON ONLY` the parent, build each partition's index with `CONCURRENTLY`, and attach it with `ALTER INDEX ... ATTACH PARTITION`. `CREATE INDEX ... ON ONLY` isn't reported.

---

### PGM002 — Missing CONCURRENTLY on DROP INDEX
{: #pgm002}

**Severity**: Major

Detects `DROP INDEX` without the `CONCURRENTLY` option, where the index belongs to an existing table. Without `CONCURRENTLY`, PostgreSQL takes an ACCESS EXCLUSIVE lock on the table. The statement waits behind any transaction that still holds a lock on the table, such as a long-running query, and every other query on the table waits behind it. The lock is held until the migration's transaction ends.

The rule reports nothing when the linter doesn't know the index, or when the changed files create its table.

On a partitioned table the finding doesn't suggest `CONCURRENTLY`. PG doesn't support `DROP INDEX CONCURRENTLY` on an index of a partitioned table, so the finding says that the drop locks every partition. An index created `ON ONLY` the partitioned table that has no partition index attached isn't reported.

**Example** (bad):
```sql
DROP INDEX idx_orders_status;
```

**Fix** (in a migration of its own, outside a transaction):
```sql
DROP INDEX CONCURRENTLY idx_orders_status;
```

`DROP INDEX CONCURRENTLY` can't run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere). [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] transaction_mode` for all of them. Under `"one_query_per_file"`, the default, a file that holds nothing but the `CONCURRENTLY` statement runs outside a transaction block. Under `"one_transaction_per_file"`, PGM003 reports such a migration even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.

---

### PGM003 — CONCURRENTLY inside transaction
{: #pgm003}

**Severity**: Critical

Detects `CREATE INDEX CONCURRENTLY`, `DROP INDEX CONCURRENTLY`, `ALTER TABLE ... DETACH PARTITION ... CONCURRENTLY`, or `REINDEX ... CONCURRENTLY` that runs inside a transaction block. PostgreSQL allows none of these CONCURRENTLY operations inside a transaction block. The command fails when it runs, with SQLSTATE 25001.

A statement runs inside a transaction block in any of these cases:

- The migration tool runs the migration in a transaction. That's a Liquibase changeset without `runInTransaction="false"`, a goose file without `-- +goose NO TRANSACTION`, or a plain SQL file under `transaction_mode = "one_transaction_per_file"`.
- The tool sends a plain SQL file of several statements as one query (`transaction_mode = "one_query_per_file"`). PG runs such a file in a transaction block.
- The file opens one itself with `BEGIN` or `START TRANSACTION`.

The linter doesn't see how a migration tool sends a plain SQL file to PG. `transaction_mode` under `[migrations]` in the configuration says it, for all plain SQL files:

- `"one_query_per_file"`, the default: the tool opens no transaction and sends the file as one query. golang-migrate does this unless `x-multi-statement` is on. PG runs a file of one statement outside a transaction block, and every statement of a file of several statements inside one.
- `"one_statement_at_a_time"`: the tool opens no transaction and sends each statement on its own. golang-migrate does this with `x-multi-statement=true`. A statement is in a transaction block only when the file opens one.
- `"one_transaction_per_file"`: the tool opens a transaction and runs the file in it. golang-migrate never does.

A `COMMIT` before the statement doesn't get it out of a transaction block. In a file sent as one query (`"one_query_per_file"`), PG runs the statements after the `COMMIT` as a new implicit transaction. In a migration the tool runs in a transaction, the `COMMIT` ends the tool's transaction and the tool runs the statements after it in a new one. Give the `CONCURRENTLY` statement a migration of its own that runs outside a transaction.

**Example** (bad, a Liquibase changeset with the default `runInTransaction`):
```xml
<changeSet id="1" author="dev">
  <sql>CREATE INDEX CONCURRENTLY idx_foo ON bar (col);</sql>
</changeSet>
```

**Fix**:
```xml
<changeSet id="1" author="dev" runInTransaction="false">
  <sql>CREATE INDEX CONCURRENTLY idx_foo ON bar (col);</sql>
</changeSet>
```

**Example** (bad, a plain SQL file under `transaction_mode = "one_query_per_file"`, the default, that holds another statement):
```sql
SET lock_timeout = '5s';
CREATE INDEX CONCURRENTLY idx_foo ON bar (col);
```

**Fix** (under `transaction_mode = "one_query_per_file"`, the statement in a file of its own that holds nothing else):
```sql
CREATE INDEX CONCURRENTLY idx_foo ON bar (col);
```

When the migration tool sends each statement on its own, as golang-migrate does with `x-multi-statement=true`, the file of the example runs as it is, and `transaction_mode = "one_statement_at_a_time"` under `[migrations]` says so.

**Example** (bad, a plain SQL file under `transaction_mode = "one_transaction_per_file"`, set for a migration tool that runs every file in a transaction):
```sql
CREATE INDEX CONCURRENTLY idx_foo ON bar (col);
```

**Fix** (the migration tool opens no transaction after all, and the configuration says so with `transaction_mode = "one_statement_at_a_time"`, or with `transaction_mode = "one_query_per_file"`, the default, as the file holds nothing else):
```sql
CREATE INDEX CONCURRENTLY idx_foo ON bar (col);
```

**Still reported** (the migration tool runs every file in a transaction except this one, so the configuration keeps `transaction_mode = "one_transaction_per_file"`): the linter reads no per-file setting for plain SQL files, so the rule reports the file all the same. A `suppress-file` comment in the file acknowledges the finding:
```sql
-- pgm-lint:suppress-file PGM003
CREATE INDEX CONCURRENTLY idx_foo ON bar (col);
```

**Example** (bad, a plain SQL file under `transaction_mode = "one_statement_at_a_time"` that opens a transaction block itself):
```sql
BEGIN;
CREATE INDEX CONCURRENTLY idx_foo ON bar (col);
COMMIT;
```

**Fix**: drop the `BEGIN` and `COMMIT`, so the statement runs outside a transaction:
```sql
CREATE INDEX CONCURRENTLY idx_foo ON bar (col);
```

See also [PGM001](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm001), [PGM002](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm002), and [PGM022](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm022).

---

### PGM004 — DETACH PARTITION on existing table without CONCURRENTLY
{: #pgm004}

**Severity**: Critical

Detects `ALTER TABLE ... DETACH PARTITION` on an existing partitioned table without the `CONCURRENTLY` option. Plain `DETACH PARTITION` takes ACCESS EXCLUSIVE on the parent and child. That blocks all reads and writes for the duration. `DETACH PARTITION ... CONCURRENTLY` takes only SHARE UPDATE EXCLUSIVE on the parent, so it doesn't block readers and writers through the parent the way the plain form does.

Two things to plan for with `CONCURRENTLY`:

1. It can't run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere). [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] transaction_mode` for all of them. Under `"one_query_per_file"`, the default, a file that holds nothing but the `CONCURRENTLY` statement runs outside a transaction block. Under `"one_transaction_per_file"`, PGM003 reports such a migration even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.
2. It still waits for conflicting traffic on the parent, and an interrupted wait doesn't roll back. The first phase has already committed, so the child is left pending-detach in `pg_inherits` (`inhdetachpending`). Queries routed through the parent already skip the partition's rows while the rows remain in it, and the state doesn't go away by itself. A retry of the same `DETACH ... CONCURRENTLY` fails with SQLSTATE `55000` (hint: `FINALIZE`). To recover, run `DETACH PARTITION ... FINALIZE` or `DROP TABLE` on the child. While pending, that `DROP TABLE` still takes ACCESS EXCLUSIVE on the parent. It can lose to the same traffic that caused the interruption. The rule doesn't report `DETACH PARTITION ... FINALIZE`, because like the `CONCURRENTLY` form it takes SHARE UPDATE EXCLUSIVE on the parent. It takes ACCESS EXCLUSIVE on the child and waits for older snapshots before it returns, so it can wait behind long-running transactions (measured on PG 14.24, 16.15 and 18.6).

When one transaction locks several partitioned parents, each parent stays locked while the transaction waits for the next. [PGM024](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm024) says so for the statements it reports, but doesn't count a parent locked only by a plain `DETACH PARTITION`. Detach from one parent per transaction.

**Example**:
```sql
ALTER TABLE measurements DETACH PARTITION measurements_2023;
```

**Fix** (in a migration of its own, outside a transaction):
```sql
ALTER TABLE measurements DETACH PARTITION measurements_2023 CONCURRENTLY;
```

---

### PGM005 — ATTACH PARTITION of existing table without pre-validated CHECK
{: #pgm005}

**Severity**: Major

Detects `ALTER TABLE ... ATTACH PARTITION` where the child table already exists and has no validated CHECK constraint that references every partition key column. Without a validated CHECK constraint that implies the partition bound, PostgreSQL scans the whole table under ACCESS EXCLUSIVE lock to verify every row.

**Example**:
```sql
ALTER TABLE measurements ATTACH PARTITION measurements_2024
    FOR VALUES FROM ('2024-01-01') TO ('2025-01-01');
```

**Fix** (recommended approach, three migrations):
1. Add a CHECK constraint mirroring the partition bound with `NOT VALID`.
2. Validate the constraint (`VALIDATE CONSTRAINT`, which allows concurrent reads and writes).
3. Attach the partition (the scan is skipped because the constraint is already validated).

```sql
-- Migration 1: add the CHECK with NOT VALID (no scan)
ALTER TABLE measurements_2024 ADD CONSTRAINT measurements_2024_bound
    CHECK (ts >= '2024-01-01' AND ts < '2025-01-01') NOT VALID;
```

```sql
-- Migration 2: validate (scans under SHARE UPDATE EXCLUSIVE, concurrent reads and writes OK)
ALTER TABLE measurements_2024 VALIDATE CONSTRAINT measurements_2024_bound;
```

```sql
-- Migration 3: attach (no scan)
ALTER TABLE measurements ATTACH PARTITION measurements_2024
    FOR VALUES FROM ('2024-01-01') TO ('2025-01-01');
```

Commit the `ADD CONSTRAINT` before `VALIDATE CONSTRAINT` runs, as in [PGM013](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm013). `NOT VALID` skips the scan but not the lock. PostgreSQL's documentation gives `ADD CONSTRAINT ... CHECK` an ACCESS EXCLUSIVE lock on the child either way, and a transaction holds its locks until it ends. So when both statements run in one transaction, such as the one a migration tool runs a migration in by default, the validation scan runs with reads and writes on the child blocked. That's what the pattern is meant to avoid. A runner that commits each statement on its own, such as golang-migrate with `x-multi-statement=true`, isn't affected.

The attach gets a migration of its own because this rule judges the child's CHECK constraints as they stand before the migration. It accepts a CHECK validated in an earlier migration, but not one validated earlier in the same migration.

On a child table the migration history never creates, the rule knows none of the child's constraints, so it reports every attach of it. The finding says that the linter hasn't seen the table created.

Nothing is reported when the changed files create the parent. PG still scans a child that has rows.

---

### PGM006 — Volatile default, identity or stored generated column on existing table
{: #pgm006}

**Severity**: Critical

Detects `ALTER TABLE ... ADD COLUMN` with a volatile function call in the DEFAULT expression on an existing table. PostgreSQL computes a volatile default (`random()`, `gen_random_uuid()`, `clock_timestamp()`, `nextval()`, etc.) for every existing row, so it rewrites the whole table under an ACCESS EXCLUSIVE lock, which blocks all reads and writes until the rewrite finishes. A non-volatile default is stored in the catalog and rewrites nothing.

The call can be anywhere in the default. `DEFAULT (gen_random_uuid())::text` and `DEFAULT md5(random()::text)` rewrite the table the same way `DEFAULT gen_random_uuid()` does, and they're reported at Critical too. So is a call inside an XML or SQL/JSON form like `XMLELEMENT(...)` or `JSON_OBJECT(...)`. The finding names every volatile function in the expression.

Adding a `smallserial`, `serial` or `bigserial` column, or one written `serial2`, `serial4` or `serial8`, is the same statement. Its default is `nextval()`, so it rewrites the table too.

Two more kinds of `ADD COLUMN` have no `DEFAULT` and rewrite the table in the same way, because PG writes a value to every existing row. Both are reported:
- An identity column (`GENERATED ALWAYS AS IDENTITY` or `GENERATED BY DEFAULT AS IDENTITY`). Every existing row gets a value from the column's sequence.
- A stored generated column (`GENERATED ALWAYS AS (expression) STORED`). The expression is computed and stored for every existing row.

A virtual generated column (`GENERATED ALWAYS AS (expression) VIRTUAL`, PG 18+) is computed when it's read and rewrites nothing, so it isn't reported. Neither is a generated column with neither keyword. PG 18 makes it virtual, and earlier versions reject the statement. `ALTER COLUMN ... ADD GENERATED ... AS IDENTITY`, which makes an existing column an identity column, rewrites nothing and isn't reported either.

`ALTER COLUMN ... SET EXPRESSION AS (expression)` (PG 17+) on a stored generated column of an existing table is reported as well. It rewrites the table in the same way. The new expression is computed and stored for every existing row, even when the expression is the one the column already has, and every index of the table is rebuilt. On a partitioned table every partition is rewritten. On a virtual generated column the statement rewrites nothing and isn't reported, though it still takes the ACCESS EXCLUSIVE lock for a moment. The statement doesn't say which kind the column is, so the rule looks the column up in the schema the migration history builds. It skips a column that was declared virtual there, and reports every other one. When the linter hasn't seen the table or the column created, it can't tell the column's kind, and the finding says so. `ALTER COLUMN ... DROP EXPRESSION`, which turns a stored generated column into a plain one, rewrites nothing and isn't reported.

`ALTER TABLE ONLY parent ALTER COLUMN ... SET EXPRESSION` on a partitioned table is the one form that rewrites nothing for a stored column, and it isn't reported. It changes the expression of the parent alone. Every existing partition keeps the old expression, for the rows it has and for the rows inserted into it later. Only a partition created afterwards gets the new one. The exception is a partitioned table with an index that involves the column: as a key column, in a key expression, in `INCLUDE`, in the `WHERE` clause of a partial index, or as the index of a `PRIMARY KEY` or `UNIQUE` constraint. There the statement succeeds and leaves that index unreadable on every existing partition. With a btree index, reads and writes on such a partition then fail, a plain `SELECT`, `INSERT`, `UPDATE`, `DELETE` and `VACUUM` included, until the partition's index is rebuilt with `REINDEX`. `ANALYZE` still works. To use the form safely, first drop the index, or the constraint it belongs to. No data is lost. This is a defect in PG, measured on PG 17 to 19. That form is reported, with a message of its own. `ONLY` on a table that isn't partitioned changes nothing. The table is rewritten.

`now()` and `current_timestamp` are **STABLE** in PG, so they don't count as volatile. PG evaluates them once at ALTER TABLE time and stores the single value in the catalog, so the table isn't rewritten.

A function is looked up by its bare name, without schema or argument types. A function of your own that is named like a built-in gets the built-in's volatility.

**Severity levels per finding**:
- **Critical**: `ADD COLUMN` with a known volatile function (`random`, `gen_random_uuid`, `clock_timestamp`, `timeofday`, `nextval`, etc.)
- **Critical**: `ADD COLUMN` of an identity column or a stored generated column
- **Critical**: `ALTER COLUMN ... SET EXPRESSION` on a column that isn't known to be a virtual generated column, except with `ONLY` on a partitioned table that has no index on the column
- **Info**: `ADD COLUMN` with a call of an unknown function and no known volatile one. The finding names every unknown function in the default. Check their volatility yourself
- **Info**: `ALTER COLUMN ... SET DEFAULT` with a volatile or unknown function. It rewrites nothing and existing rows aren't backfilled
- **No finding**: A default that calls only stable or immutable functions (`now`, `current_timestamp`, `statement_timestamp`, etc.), like `DEFAULT (now() + interval '30 days')`, and a literal default

A call inside a sub-select isn't seen, and PG rejects a sub-select in a default anyway. PG doesn't rewrite the table when it can drop the volatile call while it plans the expression, as in `COALESCE(1, random())` or `CASE WHEN true THEN 0 ELSE random() END`. The rule still reports those.

**Example** (flagged):
```sql
ALTER TABLE orders ADD COLUMN token uuid DEFAULT gen_random_uuid();
```

**Fix** (add the column without a default, set the default for new rows, then backfill the existing rows in batches):
```sql
ALTER TABLE orders ADD COLUMN token uuid;
ALTER TABLE orders ALTER COLUMN token SET DEFAULT gen_random_uuid();
```

```sql
UPDATE orders SET token = gen_random_uuid()
WHERE id IN (SELECT id FROM orders WHERE token IS NULL LIMIT 10000);
```

The first migration rewrites nothing. `ALTER COLUMN ... SET DEFAULT` changes only the catalog, and the default applies to rows inserted from then on. PGM006 still reports that statement at INFO, to say that it doesn't backfill existing rows. That's fine here, because the second migration backfills them. Run its `UPDATE` again until it updates no rows, each run in its own transaction, so that no run holds its row locks for long. PGM302 reports the `UPDATE` at MINOR, as it does every `UPDATE` on an existing table.

**Example** (flagged, a serial column):
```sql
ALTER TABLE orders ADD COLUMN position serial;
```

**Fix** for a sequence default (create the sequence, add the column as a plain integer type, set the default for new rows, then backfill the existing rows in batches):
```sql
CREATE SEQUENCE orders_position_seq;
ALTER TABLE orders ADD COLUMN position integer;
ALTER TABLE orders ALTER COLUMN position SET DEFAULT nextval('orders_position_seq');
ALTER SEQUENCE orders_position_seq OWNED BY orders.position;
```

```sql
UPDATE orders SET position = nextval('orders_position_seq')
WHERE id IN (SELECT id FROM orders WHERE position IS NULL LIMIT 10000);
```

The `SET DEFAULT nextval(...)` step is reported at INFO for the same reason, and the backfill is repeated the same way. A serial column is also NOT NULL. Once every row has a value, add that with the pattern from [PGM013](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm013).

**Example** (flagged, an identity column):
```sql
ALTER TABLE orders ADD COLUMN position bigint GENERATED ALWAYS AS IDENTITY;
```

No form of this `ADD COLUMN` avoids the rewrite. The fix for a sequence default above adds a column that takes its values from a sequence, and rewrites nothing. That column isn't an identity column. Its default is a plain `nextval()`. You can make it one later, once every row has a value and the column is NOT NULL. Drop the default and add the identity in one `ALTER TABLE`, and set the identity's new sequence to the column's current maximum in the same transaction. Neither statement rewrites the table. PG rejects `ADD GENERATED ... AS IDENTITY` while the column still has a default.

**Fix** (later, in one transaction, to make the backfilled column an identity column):
```sql
ALTER TABLE orders
  ALTER COLUMN position DROP DEFAULT,
  ALTER COLUMN position ADD GENERATED BY DEFAULT AS IDENTITY;
SELECT setval(pg_get_serial_sequence('orders', 'position'), (SELECT max(position) FROM orders));
```

**Example** (flagged, a stored generated column):
```sql
ALTER TABLE orders ADD COLUMN amount_text text GENERATED ALWAYS AS (amount::text) STORED;
```

**Fix** (PG 18+, a virtual generated column, which is computed when it's read):
```sql
ALTER TABLE orders ADD COLUMN amount_text text GENERATED ALWAYS AS (amount::text) VIRTUAL;
```

A virtual generated column can't be indexed. Before PG 18, or when the value has to be stored, add a plain column, backfill the existing rows in batches as above, and keep it up to date with a trigger or in the application.

**Example** (flagged, a new expression for a stored generated column):
```sql
ALTER TABLE orders ALTER COLUMN amount_text SET EXPRESSION AS (round(amount, 2)::text);
```

On a table that isn't partitioned, no form of this statement avoids the rewrite of a stored column, and `ONLY` on a partitioned table leaves the existing partitions on the old expression. To change the expression for existing rows without the rewrite, replace the column. Add a plain column, backfill the existing rows in batches as above, keep it up to date with a trigger or in the application, then drop the generated column and rename the new one in its place.

Doesn't fire on `CREATE TABLE`, or on a table created in the same change (no existing rows to rewrite).

---

### PGM007 — ALTER COLUMN TYPE on existing table causes table rewrite
{: #pgm007}

**Severity**: Critical

Detects `ALTER TABLE ... ALTER COLUMN ... TYPE ...` on existing tables. Most type changes rewrite the whole table under an ACCESS EXCLUSIVE lock.

**Safe casts** (no finding):
- `varchar(N)` → `varchar(M)` where M > N
- `varchar(N)` → `text`, or `varchar` with no length
- `numeric(P,S)` → `numeric(P2,S)` where P2 > P and same scale
- `numeric(P,S)` → `numeric` with no precision
- `varbit(N)` → `varbit(M)` where M > N

That list is for plain columns. On an array column PG rewrites the table when the element type changes, also for `varchar(10)[]` → `varchar(20)[]`, `varchar(20)[]` → `text[]` and, at UTC, `timestamp[]` → `timestamptz[]`. Those are CRITICAL. Two changes of an array column rewrite nothing and aren't reported. One is a change to the array type the column has. The other only takes the length or precision off the element type, like `varchar(20)[]` → `varchar[]` or `numeric(12,2)[]` → `numeric[]`. Measured on PG 14 to 19.

The rule goes by how the two array types are written. `int[]` and `integer[]` are one type, and so are `text[]` and `pg_catalog.text[]`. A type with a schema on one side only, like `label[]` → `public.label[]`, is reported even if both are the same type, because the rule doesn't know the search path. So is a type whose modifiers differ, like `geometry(Point)[]` → `geometry(Polygon)[]`.

The old type is the type the column has when the `ALTER` runs. If an earlier statement in the same file added, renamed or retyped the column, the rule goes by that.

A `USING` expression that computes a value (`USING upper(code)`) rewrites the table whatever the two types are, even for a safe cast and for a change to the same type. It's always reported. A `USING` that is just the column changes nothing, so the rule looks only at the old and new types. That covers the column alone, qualified by its table, or cast to the new type (`USING code`, `USING orders.code`, `USING code::text`).

**`timestamp` → `timestamptz`** depends on the session's `TimeZone`. At UTC (also `GMT`, `Etc/UTC` or `+00`), PostgreSQL keeps the table. It still rebuilds every index that has the column as a key, in an expression or in its `WHERE`, and it holds the ACCESS EXCLUSIVE lock while it does. With a zone that has rules of its own, such as `Europe/Stockholm` or `Europe/London`, it rewrites the table. Measured on PG 14 to 19.

- The column is in an index PG rebuilds: MAJOR. The finding names the indexes.
- The column is in no such index: INFO.

An index with the column only in `INCLUDE` is kept, so it doesn't count. The index behind a PRIMARY KEY, UNIQUE or EXCLUDE constraint counts like any other, unless the same statement drops the constraint. An index created or dropped earlier in the same file counts as the file leaves it at the `ALTER`.

On a partitioned table the finding names the table's own indexes and the indexes created on its partitions, at every level. The table's own index stands for the part of it that each partition has. An `ON ONLY` index with nothing attached counts too, because PG builds it on every partition during the `ALTER`.

The rule reads the `WHERE` of a partial index as text. A function or type in it that's spelled like the column counts as the column, so the finding can name an index PG keeps. The rule doesn't see the `WHERE` of an EXCLUDE constraint. A column named only there gets INFO, and PG rebuilds that index. If an index expression or `WHERE` isn't immutable for `timestamptz`, such as `date_trunc('day', seen)`, PG rejects the statement. The rule reports that index as rebuilt.

All of this is for `timestamptz` with no precision and for `timestamptz(6)`, whatever precision the old `timestamp` has. With a precision below 6, such as `timestamptz(3)`, PG rewrites the table in every time zone, UTC too. That's CRITICAL with or without an index, and the finding says the precision is why.

When the rule doesn't know the column's old type, it can't tell whether the change is one of the safe casts. That's so for every column of a table the migration history never creates, and for a column that nothing before the `ALTER` adds. The change is still reported, as it rewrites the table unless it's a safe cast, but the finding says that the linter can't tell, gives the old type as `unknown`, and on such a table says that the linter hasn't seen the table created. If the change is one of the safe casts above, acknowledge the finding with a suppression comment.

**Example** (bad):
```sql
ALTER TABLE orders ALTER COLUMN amount TYPE bigint;
```

**Fix** (the swap ends in a column rename, which PGM505 reports. Nothing uses the name `amount_new` unless the application was pointed at it, so acknowledge the finding with a suppression comment. Three migrations: add a new column, backfill it in batches, swap):
```sql
ALTER TABLE orders ADD COLUMN amount_new bigint;
```

```sql
UPDATE orders SET amount_new = amount WHERE id BETWEEN 1 AND 10000;
```

```sql
ALTER TABLE orders DROP COLUMN amount;
-- pgm-lint:suppress PGM505
ALTER TABLE orders RENAME COLUMN amount_new TO amount;
```

The second migration is one batch. Repeat its `UPDATE` per id range, each in its own transaction, until every row is backfilled. A single `UPDATE` of every row would hold its row locks until the transaction ends.

The fix gets two more findings. [PGM302](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm302) reports the backfill `UPDATE`, and [PGM009](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm009) reports the `DROP COLUMN`. Both statements are what the fix needs. Check that each batch is small and that nothing reads `amount` any more, then acknowledge the findings with suppression comments.

---

### PGM008 — ADD COLUMN NOT NULL without DEFAULT on existing table
{: #pgm008}

**Severity**: Critical

Detects `ALTER TABLE ... ADD COLUMN ... NOT NULL` without a `DEFAULT` clause on an existing table. The statement fails right away if the table has any rows.

An identity column (`GENERATED ... AS IDENTITY`) and a generated column (`GENERATED ALWAYS AS (...)`) aren't reported. PostgreSQL computes a value for every existing row. A `NOT NULL` generated column still fails when its expression is NULL for some row, which the rule can't know. Adding an identity or a stored generated column to an existing table rewrites the table under an ACCESS EXCLUSIVE lock, which [PGM006](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm006) reports.

A column with an inline `PRIMARY KEY` counts as `NOT NULL`, so `ADD COLUMN id bigint PRIMARY KEY` is reported. A `serial` column has a default and isn't.

**Example** (bad):
```sql
ALTER TABLE orders ADD COLUMN status text NOT NULL;
```

**Fix** (option A: add with default):
```sql
ALTER TABLE orders ADD COLUMN status text NOT NULL DEFAULT 'pending';
```

**Fix** (option B: add nullable and backfill, then constrain in later migrations):
```sql
ALTER TABLE orders ADD COLUMN status text;
UPDATE orders SET status = 'pending' WHERE status IS NULL;
```

Then make the column NOT NULL using the safe CHECK-constraint pattern from [PGM013](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm013). A plain `ALTER COLUMN status SET NOT NULL` scans the whole table under an ACCESS EXCLUSIVE lock, and PGM013 reports it.

---

### PGM009 — DROP COLUMN on existing table
{: #pgm009}

**Severity**: Info

Detects `ALTER TABLE ... DROP COLUMN` on an existing table. The DDL is cheap (PostgreSQL marks the column as dropped without rewriting). The risk is in the application. Queries that use the dropped column will break.

**Example**:
```sql
ALTER TABLE orders DROP COLUMN legacy_status;
```

**Recommended approach**:
1. Remove all application references to the column.
2. Deploy the application change.
3. Drop the column in a later migration.

---

### PGM010 — DROP COLUMN silently removes unique constraint
{: #pgm010}

**Severity**: Minor

Detects `ALTER TABLE ... DROP COLUMN` where the dropped column is one of several columns of a UNIQUE constraint or unique index and other columns of it remain. PostgreSQL drops the whole constraint or index with the column, so the remaining columns silently lose the uniqueness guarantee they were part of.

Dropping the only column of a unique constraint or index isn't reported, and neither is one statement that drops every column of it. Nothing is left for the guarantee to apply to.

Dropping a column that the constraint or index holds only as an `INCLUDE` column, or that only the `WHERE` clause of a partial unique index references, isn't reported either, though PG drops the constraint or index with it.

Nothing is reported when the migration drops the constraint or index itself in an earlier statement, or drops the constraint by name in the same `ALTER TABLE`. Nothing is reported on a table the same migration creates.

**Example** (bad):
```sql
-- Table has UNIQUE (tenant_id, email)
ALTER TABLE users DROP COLUMN email;
-- The unique constraint is silently removed, and tenant_id is left without it.
```

**Fix**: Check that you no longer need the uniqueness guarantee before you drop the column. If the remaining columns should still be unique, add a unique constraint or index on them.

See also [PGM011](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm011).

---

### PGM011 — DROP COLUMN silently removes primary key
{: #pgm011}

**Severity**: Major

Detects `ALTER TABLE ... DROP COLUMN` where the dropped column is part of the table's primary key. The table loses its row identity. That affects replication, ORMs, query planning, and data integrity.

Nothing is reported when the migration drops the primary key itself in an earlier statement or in the same `ALTER TABLE`, or on a table the same migration creates. A drop is still reported when a later statement in the same file adds a new primary key. The message then says so. With Liquibase the new key can come in a later changeset of the same changelog file. [PGM502](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm502) says when a key from a later changeset doesn't count. `ALTER TABLE ... SET SCHEMA` isn't followed. A table that's moved to another schema after the drop and gets its key there is reported as a table with no row identity. A new key still counts when the same SQL file or changeset rolls it back (`ROLLBACK`, `ROLLBACK TO`) or drops it in a `DO` block.

**Example** (bad):
```sql
-- Table has PRIMARY KEY (id)
ALTER TABLE orders DROP COLUMN id;
-- The primary key is silently removed.
```

**Fix**: Add a new primary key on remaining columns before or after dropping the column. On an existing table, do that with a unique index built `CONCURRENTLY` and `ADD PRIMARY KEY USING INDEX`. See [PGM016](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm016).

See also [PGM010](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm010).

---

### PGM013 — SET NOT NULL on existing table requires ACCESS EXCLUSIVE lock
{: #pgm013}

**Severity**: Critical

Detects `ALTER TABLE ... ALTER COLUMN ... SET NOT NULL`, or PostgreSQL 18's `ALTER TABLE ... ADD [CONSTRAINT name] NOT NULL col` without `NOT VALID`, on an existing table. This takes an ACCESS EXCLUSIVE lock and scans the whole table to check that no existing row holds NULL. PG skips the scan when a valid CHECK constraint already proves the column holds no NULLs. The rule doesn't report the statement when such a CHECK is exactly `col IS NOT NULL`.

**Example** (bad):
```sql
ALTER TABLE orders ALTER COLUMN status SET NOT NULL;
```

**Fix** (safe pattern):
```sql
-- Migration 1: add a CHECK constraint with NOT VALID (no scan)
ALTER TABLE orders ADD CONSTRAINT orders_status_nn
  CHECK (status IS NOT NULL) NOT VALID;
```

```sql
-- Migration 2: validate (scans under SHARE UPDATE EXCLUSIVE, concurrent reads and writes OK)
ALTER TABLE orders VALIDATE CONSTRAINT orders_status_nn;
-- Set NOT NULL (no scan: the valid CHECK proves the column holds no NULLs)
ALTER TABLE orders ALTER COLUMN status SET NOT NULL;
-- Optional, as a statement of its own: drop the now-redundant CHECK
ALTER TABLE orders DROP CONSTRAINT orders_status_nn;
```

The rule checks each `SET NOT NULL` against the schema as the migration's earlier statements leave it, so the CHECK can come from an earlier migration or from earlier in the same one. The CHECK counts once it's valid (validated, or added without `NOT VALID`), and no longer once it's dropped, before the statement or by the statement itself. PG runs every `DROP CONSTRAINT` of an `ALTER TABLE` before its `SET NOT NULL`, whatever the written order, so keep the optional `DROP CONSTRAINT` a statement of its own. Written into the `SET NOT NULL` statement, it brings the scan back.

The rule recognizes only a CHECK that is exactly `status IS NOT NULL`. It doesn't recognize a CHECK that combines the test with other conditions, even though PG may use it to skip the scan, and still reports the `SET NOT NULL`.

On a column that is already NOT NULL, `SET NOT NULL` scans nothing, so the rule doesn't report it. The rule goes by the migration history. It skips a column the history has as NOT NULL just before the statement. That covers a column declared `NOT NULL`, a primary key column, a `serial` or identity column, and a column an earlier statement set NOT NULL, in an earlier migration or earlier in the same one. When one migration sets a nullable column NOT NULL twice, the first statement gets the finding. After `DROP NOT NULL` the column is nullable again, and the next `SET NOT NULL` is reported. `DROP NOT NULL` on a partitioned table counts for its partitions too.

Commit the `ADD CONSTRAINT` before `VALIDATE CONSTRAINT` runs, which is why it has a migration of its own above. `ADD CONSTRAINT ... CHECK` takes an ACCESS EXCLUSIVE lock, with or without `NOT VALID`, and a transaction holds its locks until it ends. So when the migration tool runs all three statements in one transaction, the validation scan runs with reads and writes blocked. This rule looks at the `SET NOT NULL` only, so it doesn't report that.

On a table the migration history never creates, the rule knows none of the table's columns or constraints, so it reports every `SET NOT NULL` there. The finding says that the linter hasn't seen the table created. When the statement follows the steps above, acknowledge the finding with a suppression comment.

See also [PGM015](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm015).

---

### PGM014 — ADD FOREIGN KEY on existing table without NOT VALID
{: #pgm014}

**Severity**: Critical

Detects `ALTER TABLE ... ADD CONSTRAINT ... FOREIGN KEY` on an existing table without the `NOT VALID` modifier. Without `NOT VALID`, PostgreSQL validates all existing rows right away, under a SHARE ROW EXCLUSIVE lock on both the referencing and the referenced table.

**Example** (bad):
```sql
ALTER TABLE orders
  ADD CONSTRAINT fk_customer
  FOREIGN KEY (customer_id) REFERENCES customers (id);
```

**Fix** (safe pattern, two migrations):
```sql
-- Migration 1: add the foreign key with NOT VALID (no scan)
ALTER TABLE orders
  ADD CONSTRAINT fk_customer
  FOREIGN KEY (customer_id) REFERENCES customers (id)
  NOT VALID;
```

```sql
-- Migration 2: validate (scans under SHARE UPDATE EXCLUSIVE, concurrent reads and writes OK)
ALTER TABLE orders VALIDATE CONSTRAINT fk_customer;
```

Commit the `ADD CONSTRAINT` before `VALIDATE CONSTRAINT` runs, which is why it has a migration of its own above, as in [PGM013](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm013). `NOT VALID` skips the scan but not the lock. PostgreSQL's documentation gives `ADD FOREIGN KEY` a SHARE ROW EXCLUSIVE lock on both tables either way, and a transaction holds its locks until it ends. So when both statements run in one transaction, such as the one a migration tool runs a migration in by default, the validation scan runs with writes to both tables blocked. A runner that commits each statement on its own, such as golang-migrate with `x-multi-statement=true`, isn't affected. This rule doesn't report the two statements in one transaction.

A constraint added `NOT ENFORCED` (PG 18) is read as `NOT VALID`, since PG never validates it. The rule doesn't report it.

See also [PGM015](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm015).

---

### PGM015 — ADD CHECK on existing table without NOT VALID
{: #pgm015}

**Severity**: Critical

Detects `ALTER TABLE ... ADD CONSTRAINT ... CHECK (...)` on an existing table without `NOT VALID`. Without `NOT VALID`, PostgreSQL takes an ACCESS EXCLUSIVE lock and scans the whole table to verify all existing rows. That blocks concurrent reads and writes for the duration.

**Example** (bad):
```sql
ALTER TABLE orders ADD CONSTRAINT orders_status_check
  CHECK (status IN ('pending', 'shipped', 'delivered'));
```

**Fix** (safe pattern, two migrations):
```sql
-- Migration 1: add the CHECK with NOT VALID (no scan)
ALTER TABLE orders ADD CONSTRAINT orders_status_check
  CHECK (status IN ('pending', 'shipped', 'delivered')) NOT VALID;
```

```sql
-- Migration 2: validate (scans under SHARE UPDATE EXCLUSIVE, concurrent reads and writes OK)
ALTER TABLE orders VALIDATE CONSTRAINT orders_status_check;
```

Commit the `ADD CONSTRAINT` before `VALIDATE CONSTRAINT` runs, which is why it has a migration of its own above, as in [PGM013](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm013). `NOT VALID` skips the scan but not the lock. PostgreSQL's documentation gives `ADD CONSTRAINT ... CHECK` an ACCESS EXCLUSIVE lock either way, and a transaction holds its locks until it ends. So when both statements run in one transaction, such as the one a migration tool runs a migration in by default, the validation scan runs with reads and writes blocked. A runner that commits each statement on its own, such as golang-migrate with `x-multi-statement=true`, isn't affected. This rule doesn't report the two statements in one transaction.

A `CHECK` written inline in `ADD COLUMN` is reported too. A column constraint can't be `NOT VALID`, so add the column without the `CHECK`, then use the fix above.

A constraint added `NOT ENFORCED` (PG 18) is read as `NOT VALID`, since PG never validates it. The rule doesn't report it.

See also [PGM013](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm013), [PGM014](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm014).

---

### PGM016 — ADD PRIMARY KEY on existing table without USING INDEX
{: #pgm016}

**Severity**: Critical

Detects `ALTER TABLE ... ADD PRIMARY KEY` on an existing table that doesn't use `USING INDEX`. Without `USING INDEX`, PostgreSQL builds a new index under ACCESS EXCLUSIVE lock, even if a matching unique index already exists.

Even with `USING INDEX`, if any PK columns are nullable, PG implicitly runs `SET NOT NULL` under ACCESS EXCLUSIVE lock. A `serial` or identity column is already NOT NULL and isn't reported, unless `DROP NOT NULL` was run on it. So is every column of a primary key, including one written at table level (`PRIMARY KEY (a, b)`) or added by `ALTER TABLE`, and it stays NOT NULL when the key is dropped. That's why swapping a primary key onto a rebuilt index (`DROP CONSTRAINT orders_pkey, ADD CONSTRAINT orders_pkey PRIMARY KEY USING INDEX orders_pkey_new`) isn't reported.

**Example** (bad):
```sql
ALTER TABLE orders ADD PRIMARY KEY (id);
```

**Fix** (safe pattern, two migrations):
```sql
-- Migration 1, outside a transaction: build the unique index (concurrent reads and writes OK)
CREATE UNIQUE INDEX CONCURRENTLY idx_orders_pk ON orders (id);
```

```sql
-- Migration 2: turn the index into the primary key (no index build)
ALTER TABLE orders ADD PRIMARY KEY USING INDEX idx_orders_pk;
```

`CREATE INDEX CONCURRENTLY` can't run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere). [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] transaction_mode` for all of them. Under `"one_query_per_file"`, the default, a file that holds nothing but the `CONCURRENTLY` statement runs outside a transaction block. Under `"one_transaction_per_file"`, PGM003 reports Migration 1 even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.

**Fix** when the primary key columns are nullable: `USING INDEX` alone isn't enough, as PG still runs an implicit `SET NOT NULL` (full table scan under ACCESS EXCLUSIVE). Make columns NOT NULL first using the safe CHECK-constraint pattern from [PGM013](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm013), which adds the CHECK in a migration of its own:

```sql
-- Migration 1: add a CHECK constraint with NOT VALID (no scan)
ALTER TABLE orders ADD CONSTRAINT orders_id_nn
  CHECK (id IS NOT NULL) NOT VALID;
```

```sql
-- Migration 2: validate (scans under SHARE UPDATE EXCLUSIVE, concurrent reads and writes OK)
ALTER TABLE orders VALIDATE CONSTRAINT orders_id_nn;
-- Set NOT NULL (no scan: the valid CHECK proves the column holds no NULLs)
ALTER TABLE orders ALTER COLUMN id SET NOT NULL;
-- Optional, as a statement of its own: drop the now-redundant CHECK
ALTER TABLE orders DROP CONSTRAINT orders_id_nn;
```

Keep the `DROP CONSTRAINT` a statement of its own. PG runs every `DROP CONSTRAINT` of an `ALTER TABLE` before its `SET NOT NULL`, whatever the written order, so written into the `SET NOT NULL` statement it brings the scan back.

Then build the unique index and add the primary key in two further migrations, as in the fix above. With the columns NOT NULL, `USING INDEX` runs no implicit `SET NOT NULL`.

The rule checks `USING INDEX` against the schema as the migration's earlier statements leave it, so it also accepts an index built, and columns made NOT NULL, earlier in the same migration. That says what this rule accepts. It isn't advice to put the index build there. `CREATE INDEX CONCURRENTLY` in the same migration only works when that migration doesn't run in a transaction, and PGM003 reports it when it does. An index of that name that belongs to another table in the table's schema is judged as if it were the table's own, with its columns looked up on the altered table, though PG rejects the statement.

With `USING INDEX` the rule also reports an index that the migration history doesn't have, one that isn't unique, and one that isn't a B-tree index. On a table the history never creates it reports none of these.

**Example** (bad, partitioned table):
```sql
ALTER TABLE events ADD CONSTRAINT events_pkey PRIMARY KEY (id, at);
```

On a partitioned table the statement builds an index on every partition. While it does, it holds ACCESS EXCLUSIVE on the partitioned table, which blocks every query that goes through it, and a lock on every partition that blocks writes to it. That lock is SHARE up to PG 17, ACCESS EXCLUSIVE from PG 18, and ACCESS EXCLUSIVE on every version for a partition where a key column isn't yet NOT NULL. The fix above doesn't work there. PG rejects both `CREATE INDEX CONCURRENTLY` and `ADD CONSTRAINT ... USING INDEX` on a partitioned table. That's why the rule reports `USING INDEX` on a partitioned table. Build the constraint partition by partition:

**Fix** on a partitioned table (three migrations; the second and third once per partition):
```sql
-- Migration 1: the constraint on the parent alone (its index starts invalid, nothing is built)
ALTER TABLE ONLY events ADD CONSTRAINT events_pkey PRIMARY KEY (id, at);
```

```sql
-- Migration 2, outside a transaction: build the partition's index (concurrent reads and writes OK)
CREATE UNIQUE INDEX CONCURRENTLY events_2025_pkey_idx ON events_2025 (id, at);
```

```sql
-- Migration 3: turn the index into the partition's constraint and attach it to the parent's
ALTER TABLE events_2025 ADD CONSTRAINT events_2025_pkey PRIMARY KEY USING INDEX events_2025_pkey_idx;
ALTER INDEX events_pkey ATTACH PARTITION events_2025_pkey;
```

The parent's index becomes valid when the last partition is attached. `ALTER TABLE ONLY` on a partitioned table isn't reported unless it has `USING INDEX`. The key columns must already be NOT NULL on the parent and on every partition, or PG rejects Migration 1.

---

### PGM017 — ADD UNIQUE on existing table without USING INDEX
{: #pgm017}

**Severity**: Critical

Detects `ALTER TABLE ... ADD CONSTRAINT ... UNIQUE` on an existing table without `USING INDEX`. Without `USING INDEX`, PostgreSQL builds a new unique index under ACCESS EXCLUSIVE lock. `NOT VALID` does **not** apply to UNIQUE constraints.

The rule doesn't look for a unique index that already covers the same columns. Without `USING INDEX` PG builds a new index whether one exists or not.

A `UNIQUE` written inline in `ADD COLUMN` builds the same index and is reported too. Add the column without `UNIQUE`, then use the fix below.

**Example** (bad):
```sql
ALTER TABLE orders ADD CONSTRAINT uq_email UNIQUE (email);
```

**Fix** (safe pattern, two migrations):
```sql
-- Migration 1, outside a transaction: build the unique index (concurrent reads and writes OK)
CREATE UNIQUE INDEX CONCURRENTLY idx_orders_email ON orders (email);
```

```sql
-- Migration 2: turn the index into the constraint (no index build)
ALTER TABLE orders ADD CONSTRAINT uq_email UNIQUE USING INDEX idx_orders_email;
```

`CREATE INDEX CONCURRENTLY` can't run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere). [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] transaction_mode` for all of them. Under `"one_query_per_file"`, the default, a file that holds nothing but the `CONCURRENTLY` statement runs outside a transaction block. Under `"one_transaction_per_file"`, PGM003 reports Migration 1 even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.

The rule checks `USING INDEX` against the schema as the migration's earlier statements leave it, so it also accepts an index built earlier in the same migration. That says what this rule accepts. It isn't advice to put the index build there. `CREATE INDEX CONCURRENTLY` in the same migration only works when that migration doesn't run in a transaction, and PGM003 reports it when it does. An index of that name that belongs to another table in the table's schema is judged as if it were the table's own, though PG rejects the statement.

With `USING INDEX` the rule reports an index that the migration history doesn't have, one that isn't unique, and one that isn't a B-tree index. On a table the history never creates it reports none of these.

**Example** (bad, partitioned table):
```sql
ALTER TABLE events ADD CONSTRAINT events_email_key UNIQUE (email, at);
```

On a partitioned table the statement builds an index on every partition. While it does, it holds ACCESS EXCLUSIVE on the partitioned table, which blocks every query that goes through it, and a lock on every partition that blocks writes to it. That lock is SHARE up to PG 17, ACCESS EXCLUSIVE from PG 18. The fix above doesn't work there. PG rejects both `CREATE INDEX CONCURRENTLY` and `ADD CONSTRAINT ... USING INDEX` on a partitioned table. That's why the rule reports `USING INDEX` on a partitioned table. Build the constraint partition by partition:

**Fix** on a partitioned table (three migrations; the second and third once per partition):
```sql
-- Migration 1: the constraint on the parent alone (its index starts invalid, nothing is built)
ALTER TABLE ONLY events ADD CONSTRAINT events_email_key UNIQUE (email, at);
```

```sql
-- Migration 2, outside a transaction: build the partition's index (concurrent reads and writes OK)
CREATE UNIQUE INDEX CONCURRENTLY events_2025_email_idx ON events_2025 (email, at);
```

```sql
-- Migration 3: turn the index into the partition's constraint and attach it to the parent's
ALTER TABLE events_2025 ADD CONSTRAINT events_2025_email_key UNIQUE USING INDEX events_2025_email_idx;
ALTER INDEX events_email_key ATTACH PARTITION events_2025_email_key;
```

The parent's index becomes valid when the last partition is attached. `ALTER TABLE ONLY` on a partitioned table isn't reported unless it has `USING INDEX`.

See also [PGM016](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm016).

---

### PGM018 — CLUSTER on existing table
{: #pgm018}

**Severity**: Critical

Detects a `CLUSTER` statement on a table that already exists in the database. `CLUSTER` rewrites the whole table and all its indexes in a new physical order, and holds an ACCESS EXCLUSIVE lock the whole time. `CLUSTER` has no `CONCURRENTLY` option. On large tables the table is completely unavailable for minutes to hours.

**Example**:
```sql
CLUSTER orders USING idx_orders_created_at;
```

**Recommended approach**:
1. Schedule `CLUSTER` during a maintenance window when downtime is acceptable.
2. Consider `pg_repack` or `pg_squeeze` for online table rewrites.
3. For new tables, `CLUSTER` is fine. This rule only fires on existing tables.

---

### PGM019 — ADD EXCLUDE constraint on existing table
{: #pgm019}

**Severity**: Critical

Detects `ALTER TABLE ... ADD CONSTRAINT ... EXCLUDE (...)` on a table that already exists. Adding an EXCLUDE constraint takes an ACCESS EXCLUSIVE lock and scans all existing rows to verify the exclusion condition. Unlike CHECK and FOREIGN KEY constraints, PostgreSQL doesn't support `NOT VALID` for EXCLUDE constraints. There is no safe online path.

**Example** (bad):
```sql
ALTER TABLE reservations
  ADD CONSTRAINT excl_overlap
  EXCLUDE USING gist (room WITH =, period WITH &&);
```

**Recommended approach**:
1. Schedule the migration during a maintenance window when downtime is acceptable.
2. For new tables, adding EXCLUDE constraints in `CREATE TABLE` is fine. This rule only fires on existing tables.

---

### PGM020 — DISABLE TRIGGER on table suppresses FK enforcement
{: #pgm020}

**Severity**: Minor

Detects `ALTER TABLE ... DISABLE TRIGGER` (specific name, ALL, or USER) on any table. Fires at MINOR on existing tables and at INFO on every other table: one created in the same change, and a name the migration history has used and holds no table for, such as a table an earlier migration dropped or renamed. A table the migration history never creates counts as existing, and the finding says that the linter hasn't seen it created. Re-enables aren't tracked, so all tables are flagged, to catch cases where triggers may be left disabled.

**Example** (bad):
```sql
ALTER TABLE orders DISABLE TRIGGER ALL;
INSERT INTO orders SELECT * FROM staging;
```

**Still reported** (re-enabled in the same migration): re-enables aren't tracked, so the rule reports this migration like the one above. Re-enabling in the same migration does keep the triggers from being left disabled. Once that is checked, acknowledge the finding with a suppression comment:
```sql
-- pgm-lint:suppress PGM020
ALTER TABLE orders DISABLE TRIGGER ALL;
INSERT INTO orders SELECT * FROM staging;
ALTER TABLE orders ENABLE TRIGGER ALL;
```

**Recommended approach**:
1. Avoid disabling triggers in migrations entirely.
2. If you must disable triggers for bulk data loading, make sure the DISABLE and ENABLE are in the same migration and wrapped in a transaction.

---

### PGM021 — VACUUM FULL on existing table
{: #pgm021}

**Severity**: Critical

Detects `VACUUM FULL` on an existing table. `VACUUM FULL` rewrites the whole table into a new data file under an ACCESS EXCLUSIVE lock. That blocks all reads and writes for the duration. On large tables this means minutes to hours of downtime.

**Example** (flagged):
```sql
VACUUM FULL orders;
```

**Fix** (use an online compaction tool):
```text
pg_repack --table orders --no-superuser-check -d mydb
```

Or schedule it for a maintenance window when downtime is acceptable.

---

### PGM022 — Missing CONCURRENTLY on REINDEX
{: #pgm022}

**Severity**: Critical

Detects `REINDEX TABLE`, `REINDEX INDEX`, `REINDEX SCHEMA`, `REINDEX DATABASE`, or `REINDEX SYSTEM` without the `CONCURRENTLY` option. A plain `REINDEX` takes a SHARE lock on the table and an ACCESS EXCLUSIVE lock on each index it rebuilds. It holds them until its transaction ends. Writes to the table wait. So does every read that PostgreSQL has to plan, because the planner locks all indexes of the table, even the ones the query won't use. A prepared statement with a cached plan that doesn't use the index can get through, but don't count on it. When the table has changed since its statistics were written, `REINDEX` updates them and PG plans the statement again. From PG 18, `REINDEX` leaves them alone on a table with `autovacuum_enabled = off`, and the cached plan gets through. `REINDEX SCHEMA` works through one table at a time and releases its locks before the next.

**Example** (bad):
```sql
REINDEX TABLE orders;
REINDEX INDEX idx_orders_status;
```

**Fix** (each statement in a migration of its own, outside a transaction):
```sql
REINDEX TABLE CONCURRENTLY orders;
```

```sql
REINDEX INDEX CONCURRENTLY idx_orders_status;
```

The `CONCURRENTLY` option rebuilds the index without holding an exclusive lock for the whole operation. It takes longer, but normal reads and writes can go on.

`REINDEX ... CONCURRENTLY` can't run inside a transaction block, so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere). [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] transaction_mode` for all of them. Under `"one_query_per_file"`, the default, a file that holds nothing but the `CONCURRENTLY` statement runs outside a transaction block. Under `"one_transaction_per_file"`, PGM003 reports such a migration even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.

See also [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003).

---

### PGM024 — DROP TABLE or CREATE TABLE PARTITION OF locks the parent partitioned table
{: #pgm024}

**Severity**: Major

Detects two kinds of statement that both take ACCESS EXCLUSIVE on an existing partitioned parent table: dropping a live partition child with `DROP TABLE`, and creating a new child directly with `CREATE TABLE ... PARTITION OF`. Both lock the parent as well as the child, and hold that lock until commit. That blocks every reader and writer routed through the parent, and so every sibling partition, for the duration. A reader or writer that already holds the parent doesn't make either statement fail outright. The statement queues behind them, and a lock request that is only queued already blocks new readers the current holder would have allowed. `DROP TABLE` also destroys the child's data for good and has no `CONCURRENTLY` variant at all.

For `DROP TABLE`, the safe alternative is `DETACH PARTITION ... CONCURRENTLY` in a migration of its own, then dropping the now-standalone table in a later one. See [PGM004](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm004).

For `CREATE TABLE ... PARTITION OF`, there is no `CONCURRENTLY` form. Create the table standalone and `ATTACH PARTITION` it. `ATTACH` takes only `SHARE UPDATE EXCLUSIVE` on the parent, plus a brief `ACCESS EXCLUSIVE` on the new table itself. Nothing uses that table yet, so nothing contends for the lock. See [PGM005](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm005) for the `CHECK` constraint that lets the attach skip a full scan of the child.

The rule doesn't fire when the same migration also drops the parent, whether by name, along with a partitioned table above it, or with `DROP SCHEMA ... CASCADE`. Reads and writes routed through the parent fail once the migration has run, so detaching the partition first would protect none of them. [PGM201](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm201) still reports each `DROP TABLE`.

A `DROP TABLE` of a partition that the same migration detaches isn't reported either, whatever form the `DETACH PARTITION` has. The table is no partition when it's dropped. [PGM004](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm004) reports a plain `DETACH PARTITION`.

Both fixes below assume the parent has no `DEFAULT` partition, which the linter doesn't track. PostgreSQL's documentation says that `DETACH PARTITION ... CONCURRENTLY` isn't allowed while the partitioned table has a default partition. With one, the detach has to be the plain form, which takes ACCESS EXCLUSIVE on the parent. Give it a short migration of its own so that the lock is held as briefly as possible. [PGM004](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm004) reports that plain detach all the same. The documentation also says that `ATTACH PARTITION` takes ACCESS EXCLUSIVE on the default partition, and scans it for rows that belong in the new partition unless a `CHECK` constraint on the default partition already excludes the new partition's bounds.

A finding is MAJOR when its transaction locks one parent this way. The statement does little work, so the lock is brief unless the transaction keeps it or the statement queues behind a long-running query. It's CRITICAL when its transaction locks two or more parents, and each finding in that transaction, the first one included, also names those parents. A long list is cut after 10 parents and the rest are counted. A transaction holds every lock it takes until it ends, so each parent stays locked while the transaction waits for the next parent's lock behind the traffic already running there, and if one lock times out, the work on every parent rolls back. A transaction is the whole file, up to a `COMMIT` in the file and again after it, when the migration tool sends a file of several statements as one query (`transaction_mode = "one_query_per_file"`, the default, which is golang-migrate unless `x-multi-statement` is on) or runs the file in a transaction (`transaction_mode = "one_transaction_per_file"`). Otherwise, under `transaction_mode = "one_statement_at_a_time"` or in a file of one statement sent as one query, it's a `BEGIN ... COMMIT` block, or one statement on its own. `DROP TABLE a, b` is one statement, and so one transaction, even when `a` and `b` are partitions of different parents. The fixes below avoid the ACCESS EXCLUSIVE lock altogether. Where the locks are acceptable, change one parent per transaction, so that each lock is held only for that parent's own work. A separate migration per parent is the safest way to get there. A parent locked only by a plain `DETACH PARTITION` isn't counted with the others. A migration reports each parent once, at the highest severity any of its transactions gives that parent.

**Example**:
```sql
DROP TABLE measurements_2023;

CREATE TABLE measurements_2025 PARTITION OF measurements
    FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');
```

**Fix** for `DROP TABLE` (two migrations):
```sql
-- Migration 1, outside a transaction: detach (SHARE UPDATE EXCLUSIVE on the parent)
ALTER TABLE measurements DETACH PARTITION measurements_2023 CONCURRENTLY;
```

```sql
-- Migration 2: drop the now-standalone table (locks no parent)
DROP TABLE measurements_2023;
```

`DETACH PARTITION ... CONCURRENTLY` can't run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere). [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] transaction_mode` for all of them. Under `"one_query_per_file"`, the default, a file that holds nothing but the `CONCURRENTLY` statement runs outside a transaction block. Under `"one_transaction_per_file"`, PGM003 reports Migration 1 even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that. Run the drop only once the detach has finished. An interrupted detach leaves the partition pending detach, where `DROP TABLE` still takes ACCESS EXCLUSIVE on the parent (see [PGM004](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm004)).

**Fix** for `CREATE TABLE ... PARTITION OF`:
```sql
CREATE TABLE measurements_2025 (LIKE measurements INCLUDING ALL);
ALTER TABLE measurements_2025 ADD CONSTRAINT measurements_2025_bound
    CHECK (ts >= '2025-01-01' AND ts < '2026-01-01') NOT VALID;
ALTER TABLE measurements_2025 VALIDATE CONSTRAINT measurements_2025_bound;
ALTER TABLE measurements ATTACH PARTITION measurements_2025
    FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');
```

---

## 1xx — Type Anti-pattern Rules

These rules flag column types that should be avoided per the PostgreSQL wiki's ["Don't Do This"](https://wiki.postgresql.org/wiki/Don't_Do_This) recommendations.

### PGM101 — Column uses timestamp without time zone
{: #pgm101}

**Severity**: Minor

Detects columns declared as `timestamp` (which PostgreSQL interprets as `timestamp without time zone`). A `timestamp` value isn't a point in time. Which instant it means depends on the time zone its writer had in mind, and the column doesn't record that.

**Example** (bad):
```sql
CREATE TABLE events (id bigint PRIMARY KEY, created_at timestamp NOT NULL);
```

**Fix**:
```sql
CREATE TABLE events (id bigint PRIMARY KEY, created_at timestamptz NOT NULL);
```

---

### PGM102 — Column uses timestamp or timestamptz with precision 0
{: #pgm102}

**Severity**: Minor

Detects timestamp columns with precision 0. Precision 0 causes **rounding** where you might expect truncation. A value of `'23:59:59.9'` rounds to the next day.

**Example** (bad):
```sql
CREATE TABLE events (id bigint PRIMARY KEY, created_at timestamptz(0));
```

**Fix**:
```sql
CREATE TABLE events (id bigint PRIMARY KEY, created_at timestamptz);
```

---

### PGM103 — Column uses char(n) type
{: #pgm103}

**Severity**: Minor

Detects columns declared as `char(n)` or `character(n)`. In PostgreSQL, `char(n)` pads with trailing spaces, wastes storage, and is no faster than `text` or `varchar`.

**Example** (bad):
```sql
CREATE TABLE countries (id bigint PRIMARY KEY, code char(2) NOT NULL);
```

**Fix**:
```sql
CREATE TABLE countries (id bigint PRIMARY KEY, code text NOT NULL);
-- or: code varchar(2) NOT NULL
```

---

### PGM104 — Column uses the money type
{: #pgm104}

**Severity**: Minor

Detects columns declared as `money`. The `money` type formats output according to the `lc_monetary` locale setting. So a dump of `money` values may not load correctly on a server with another `lc_monetary` setting.

**Example** (bad):
```sql
CREATE TABLE orders (id bigint PRIMARY KEY, total money NOT NULL);
```

**Fix**:
```sql
CREATE TABLE orders (id bigint PRIMARY KEY, total numeric(12,2) NOT NULL);
```

---

### PGM105 — Column uses serial/bigserial instead of identity column
{: #pgm105}

**Severity**: Info

Detects columns declared as `serial`, `bigserial`, or `smallserial`, or with their other spellings `serial4`, `serial8` and `serial2`. Identity columns (`GENERATED ALWAYS AS IDENTITY`) give you the same auto-incrementing behavior with tighter ownership, better permission handling, and SQL standard compliance.

**Example** (flagged):
```sql
CREATE TABLE orders (id serial PRIMARY KEY);
```

**Fix**:
```sql
CREATE TABLE orders (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY
);
```

---

### PGM106 — Column uses json type instead of jsonb
{: #pgm106}

**Severity**: Minor

Detects columns declared as `json`. The `json` type stores exact input text and re-parses on every operation. `jsonb` stores a decomposed binary format that is faster, smaller, indexable (GIN), and supports containment operators.

**Example** (bad):
```sql
CREATE TABLE events (id bigint PRIMARY KEY, payload json NOT NULL);
```

**Fix**:
```sql
CREATE TABLE events (id bigint PRIMARY KEY, payload jsonb NOT NULL);
```

---

### PGM107 — Primary key column uses integer or smallint instead of bigint
{: #pgm107}

**Severity**: Major

Detects a single-column primary key of type `integer` (`int4`) or `smallint` (`int2`) that PostgreSQL fills from a sequence: a `serial` or `smallserial` column (also written `serial4` or `serial2`), an identity column (`GENERATED ... AS IDENTITY`), or a column whose default is `nextval(...)`. The sequence only counts up, so a table with many inserts reaches the ~2.1 billion (`integer`) or ~32 000 (`smallint`) limit, and every insert fails from then on. Moving to `bigint` at that point needs an ACCESS EXCLUSIVE lock and a full table rewrite.

**Example** (flagged):
```sql
CREATE TABLE orders (id serial PRIMARY KEY);
CREATE TABLE invoices (id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY);
```

**Fix**:
```sql
CREATE TABLE orders (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY
);
```

An integer key that no sequence feeds isn't reported, because its values come from somewhere else and it can't run out by itself: a tenant id, a hand-numbered lookup table (`id integer PRIMARY KEY`), a key that is also a foreign key.

`ALTER TABLE ... ADD PRIMARY KEY` reads the column as it stands just before the statement, so a column added, retyped or given a default earlier in the same migration counts as that leaves it. A column the statement itself adds (`ADD COLUMN id serial PRIMARY KEY`, or `ADD COLUMN id serial, ADD PRIMARY KEY (id)`), retypes or gives a default counts as the statement leaves it, wherever in the statement the key is written. With `USING INDEX`, the key column is the index's. The column of an index that belongs to another table in the table's schema is read as the table's own, though PG rejects the statement.

Not reported, although the key can run out: a primary key of several columns with an `integer` or `smallint` member that a sequence fills (the shape a partitioned table forces, as its key must include the partition key), a column made an identity column with `ALTER COLUMN ... ADD GENERATED ... AS IDENTITY`, a `nextval(...)` default set after the primary key was added, and a default that wraps `nextval(...)` in another expression.

---

### PGM108 — Column uses varchar(n) instead of text
{: #pgm108}

**Severity**: Info · **Opt-in** (off by default)

Detects columns declared as `varchar(n)` or `character varying(n)`. In PostgreSQL, `varchar(n)` has no performance benefit over `text`. They share the same `varlena` storage. The length constraint adds an artificial limit that may need schema changes later.

A `varchar` with no length isn't reported.

This rule is opt-in. It's off by default, because a length limit is often a deliberate constraint. To turn it on, list it in the configuration file under `[rules]`, as in `enabled = ["PGM108"]`.

**Example** (bad):
```sql
CREATE TABLE users (id bigint PRIMARY KEY, name varchar(100) NOT NULL);
```

**Fix**:
```sql
CREATE TABLE users (id bigint PRIMARY KEY, name text NOT NULL);
-- If a length limit is needed, use a CHECK constraint:
-- CREATE TABLE users (id bigint PRIMARY KEY, name text NOT NULL CONSTRAINT chk_name_len CHECK (length(name) <= 100));
```

To add such a CHECK to an existing table, add it `NOT VALID` and validate it in a later migration, as [PGM015](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm015) shows.

---

### PGM109 — Column uses floating-point type instead of numeric
{: #pgm109}

**Severity**: Minor

Detects columns declared as `real` (`float4`), `double precision` (`float8`), or `float`. IEEE 754 floating-point types have precision issues. For example, `0.1 + 0.2 ≠ 0.3`. For money, quantities, measurements, or anything else where exact decimal values matter, use `numeric`/`decimal`.

**Example** (bad):
```sql
CREATE TABLE products (id bigint PRIMARY KEY, price double precision NOT NULL);
```

**Fix**:
```sql
CREATE TABLE products (id bigint PRIMARY KEY, price numeric(10,2) NOT NULL);
```

---

## 2xx — Destructive Operation Rules

### PGM201 — DROP TABLE on existing table
{: #pgm201}

**Severity**: Minor

Detects `DROP TABLE` on an existing table. All data in the table is lost for good, and any queries, views, foreign keys, or application code that use it will break.

The finding is MINOR, and MAJOR when the statement has `CASCADE`. A plain `DROP TABLE` fails if anything depends on the table, which is the safer default. `CASCADE` bypasses that. It silently drops the dependent objects, such as foreign keys of other tables that reference the table, and views. You may not know about all of them, which leads to unexpected breakage. The message lists the tables known to have a foreign key to the dropped table. Views, triggers and rules aren't tracked. A long list is cut after 10 tables and the rest are counted.

Without `CASCADE` a table is reported once per migration. Every `DROP TABLE ... CASCADE` is reported, one finding per table it names.

**Table outside any partitioned hierarchy: not a downtime risk**: the DDL itself is instant. PostgreSQL doesn't scan the table or hold an extended lock, so the only risk is data loss.

**Table inside a partitioned hierarchy: this IS a downtime risk**: `DROP TABLE child` takes ACCESS EXCLUSIVE on the **parent** partitioned table as well as the child, and holds it until the transaction commits.

- A reader or writer holding the parent doesn't make the drop fail outright. The drop waits for ACCESS EXCLUSIVE on the parent. With a migration-grade `lock_timeout` that wait ends as SQLSTATE `55P03` and the transaction rolls back. Without one it waits for as long as the traffic holds the parent.
- While the drop is queued, its pending ACCESS EXCLUSIVE already blocks new readers that the current lock holder would have let through, so an unbounded wait stalls the whole parent table.
- One transaction holds ACCESS EXCLUSIVE on every parent it has touched until `COMMIT`, so a single lock it can't get discards all the work the migration had already done.
- Traffic aimed straight at a sibling partition does **not** block the drop. It is traffic routed through the parent that does, so an idle-looking partition is no evidence that the drop is safe.

**Example** (flagged, MINOR):
```sql
DROP TABLE orders;
```

**Example** (flagged, MAJOR):
```sql
DROP TABLE customers CASCADE;
-- If 'orders' has a FK referencing 'customers', CASCADE silently drops that FK.
```

**Recommended approach**:
1. Make sure no application code, views, or foreign keys reference the table.
2. Consider renaming the table first and waiting before dropping.
3. Take a backup of the table data if it may be needed later.
4. If the table is a partition, `DETACH PARTITION ... CONCURRENTLY` first, then `DROP` the now-standalone table.
5. Instead of `CASCADE`, find the dependent objects, drop or alter them explicitly in separate migration steps, and use plain `DROP TABLE` so PG fails if unexpected dependencies remain.

`DETACH PARTITION ... CONCURRENTLY` can't run inside a transaction block, and it still waits for traffic on the parent. It can fail with `55P03` too. An interrupted detach leaves the partition pending detach, where `DROP TABLE` still takes ACCESS EXCLUSIVE on the parent. See also [PGM004](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm004).

This rule replaces PGM202 (`DROP TABLE CASCADE` on existing table), removed in 3.0. A suppression comment that names PGM202 suppresses nothing. Name PGM201 to suppress a `DROP TABLE ... CASCADE` finding.

---

### PGM203 — TRUNCATE TABLE on existing table
{: #pgm203}

**Severity**: Minor

Detects `TRUNCATE TABLE` on an existing table. Unlike `DELETE`, `TRUNCATE` doesn't fire `ON DELETE` triggers, doesn't log individual row deletions, and can't be filtered with a `WHERE` clause. It can't be undone once committed.

The finding is MINOR, and MAJOR when the statement has `CASCADE`. A plain `TRUNCATE` fails if another table has a foreign key to the truncated table, which is the safer default. `CASCADE` silently extends the truncation to all tables that have foreign key references to the truncated table, and recursively to their dependents. You may not know the full cascade chain, which leads to unexpected data loss across several tables. The message lists the tables known to have a foreign key to the truncated table, which are only the ones that reference it directly, not the rest of the chain. A long list is cut after 10 tables and the rest are counted.

Without `CASCADE` a table is reported once per migration. Every `TRUNCATE ... CASCADE` is reported, one finding per table it names.

**Example** (flagged, MINOR):
```sql
TRUNCATE TABLE audit_trail;
```

**Example** (flagged, MAJOR):
```sql
TRUNCATE TABLE customers CASCADE;
-- If 'orders' has a FK referencing 'customers', CASCADE silently truncates 'orders' as well.
```

**Recommended approach**:
1. Make sure the data is really disposable or has been backed up.
2. Consider whether `ON DELETE` triggers need to fire. If so, use `DELETE`.
3. If truncating for a schema migration, document the intent clearly.
4. Instead of `CASCADE`, find all dependent tables, truncate each explicitly in the same `TRUNCATE` statement, and leave `CASCADE` out so PostgreSQL fails if unexpected dependencies remain.

This rule replaces PGM204 (`TRUNCATE TABLE CASCADE` on existing table), removed in 3.0. A suppression comment that names PGM204 suppresses nothing. Name PGM203 to suppress a `TRUNCATE ... CASCADE` finding.

---

### PGM205 — DROP SCHEMA CASCADE
{: #pgm205}

**Severity**: Critical

Detects `DROP SCHEMA ... CASCADE`. This is the most destructive single DDL statement in PostgreSQL. It silently drops every object in the schema: tables, views, sequences, functions, types, and indexes.

Unlike `DROP TABLE CASCADE` (which only removes objects that depend on one table), `DROP SCHEMA CASCADE` destroys the entire namespace and everything in it.

**Example**:
```sql
DROP SCHEMA myschema CASCADE;
-- Silently drops every table, view, function, sequence, and type in 'myschema'.
```

**Recommended approach**:
1. Enumerate all objects in the schema before dropping.
2. Explicitly drop or migrate each object in separate migration steps.
3. Use plain `DROP SCHEMA` (without `CASCADE`) so PG fails if the schema isn't empty.

---

## 3xx — DML in Migration Rules

### PGM302 — UPDATE or DELETE on existing table in migration
{: #pgm302}

**Severity**: Minor

Detects `UPDATE` and `DELETE` on a table that already exists in the database. On large tables, such a statement holds row locks until its transaction ends, generates WAL (spiking replication lag), leaves dead tuples for autovacuum, and may time out under migration tool limits. A `DELETE` also fires `ON DELETE` triggers and cascades through foreign keys.

The finding is MINOR when the statement has a `WHERE` clause and MAJOR when it has none, because a statement without one changes or deletes every row of the table. The condition isn't evaluated, so `WHERE true` counts as a `WHERE` clause. `UPDATE ... FROM` and `DELETE ... USING` without `WHERE` are reported at MAJOR like any other statement without one.

At MINOR a table is reported once per migration, at its first filtered `UPDATE` or `DELETE`. Every statement without a `WHERE` clause is reported.

A `DELETE` or `UPDATE` written inside a `WITH` clause of another statement isn't reported.

**Example** (flagged, MINOR):
```sql
UPDATE orders SET status = 'pending' WHERE status IS NULL;
DELETE FROM legacy_orders WHERE id < 1000;
```

**Example** (flagged, MAJOR):
```sql
UPDATE orders SET status = 'pending';
DELETE FROM legacy_orders;
```

**Recommended approach**:
1. Check that the row count is bounded (a small lookup table is fine).
2. For large tables, batch the statement in chunks.
3. Consider running it outside the migration transaction.

This rule replaces PGM303 (`DELETE FROM` existing table in migration), removed in 3.0. A suppression comment that names PGM303 suppresses nothing. Name PGM302 to suppress a `DELETE` finding.

---

## 4xx — Idempotency Guard Rules

### PGM401 — Missing IF EXISTS on DROP TABLE / DROP INDEX
{: #pgm401}

**Severity**: Minor · **Opt-in** (off by default)

Detects `DROP TABLE` or `DROP INDEX` without the `IF EXISTS` clause. Without `IF EXISTS`, the statement fails if the object doesn't exist. That causes hard failures in migration pipelines that may be re-run.

This rule is opt-in. It's off by default. To turn it on, list it in the configuration file under `[rules]`, as in `enabled = ["PGM401"]`.

**Example** (bad):
```sql
DROP TABLE legacy_orders;
DROP INDEX idx_orders_status;
```

**Fix**:
```sql
DROP TABLE IF EXISTS legacy_orders;
```

```sql
-- In a migration of its own, outside a transaction
DROP INDEX CONCURRENTLY IF EXISTS idx_orders_status;
```

The index of an existing table is dropped with `CONCURRENTLY` as well, or [PGM002](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm002) reports the statement. `DROP INDEX CONCURRENTLY` can't run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere). [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] transaction_mode` for all of them. Under `"one_query_per_file"`, the default, a file that holds nothing but the `CONCURRENTLY` statement runs outside a transaction block. Under `"one_transaction_per_file"`, PGM003 reports such a migration even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.

---

### PGM402 — Missing IF NOT EXISTS on CREATE TABLE / CREATE INDEX
{: #pgm402}

**Severity**: Minor · **Opt-in** (off by default)

Detects `CREATE TABLE` or `CREATE INDEX` without the `IF NOT EXISTS` clause. Without `IF NOT EXISTS`, the statement fails if the object already exists. That causes hard failures in migration pipelines that may be re-run.

This rule is opt-in. It's off by default. To turn it on, list it in the configuration file under `[rules]`, as in `enabled = ["PGM402"]`.

An unnamed `CREATE INDEX` isn't reported. PostgreSQL gives it a generated name that is free in the schema, so it can't fail on an existing index, and `IF NOT EXISTS` needs a name.

**Example** (bad):
```sql
CREATE TABLE orders (id bigint PRIMARY KEY, status text);
CREATE INDEX idx_orders_status ON orders (status);
```

**Fix**:
```sql
CREATE TABLE IF NOT EXISTS orders (id bigint PRIMARY KEY, status text);
CREATE INDEX IF NOT EXISTS idx_orders_status ON orders (status);
```

See also [PGM401](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm401).

---

### PGM403 — CREATE TABLE IF NOT EXISTS for already-existing table is a misleading no-op
{: #pgm403}

**Severity**: Minor · **Opt-in** (off by default)

Detects `CREATE TABLE IF NOT EXISTS` for a table that already exists in the migration history. `IF NOT EXISTS` makes the statement a silent no-op. If the column definitions differ from the actual table state, the migration author may believe the table has the shape this statement describes, when PostgreSQL ignores the statement entirely.

This rule is opt-in. It's off by default. To turn it on, list it in the configuration file under `[rules]`, as in `enabled = ["PGM403"]`.

**Example** (bad):
```sql
-- V001: original table
CREATE TABLE orders (id bigint PRIMARY KEY);
ALTER TABLE orders ADD COLUMN status text NOT NULL DEFAULT 'pending';

-- V010: redundant re-creation (silently ignored)
CREATE TABLE IF NOT EXISTS orders (
  id bigint PRIMARY KEY,
  status text NOT NULL DEFAULT 'pending',
  created_at timestamptz DEFAULT now()  -- this column will NOT be added
);
```

**Fix**: Remove the redundant `CREATE TABLE IF NOT EXISTS`. If you meant to add columns, use `ALTER TABLE ... ADD COLUMN`.

---

## 5xx — Schema Design Rules

### PGM501 — Foreign key without covering index on referencing columns
{: #pgm501}

**Severity**: Major

Detects foreign key constraints where the referencing table has no usable index containing any of the FK columns. Without such an index, any query that joins or filters on those columns forces a sequential scan on the referencing table. So does a referential integrity check when a referenced row is deleted or its key columns are updated.

**Example** (bad):
```sql
ALTER TABLE order_items
  ADD CONSTRAINT fk_order
  FOREIGN KEY (order_id) REFERENCES orders(id);
-- No index on order_items(order_id)
```

**Fix** (safe pattern on an existing table, three migrations):
```sql
-- Migration 1, outside a transaction: build the index (concurrent reads and writes OK)
CREATE INDEX CONCURRENTLY idx_order_items_order_id ON order_items (order_id);
```

```sql
-- Migration 2: add the foreign key with NOT VALID (no scan)
ALTER TABLE order_items
  ADD CONSTRAINT fk_order
  FOREIGN KEY (order_id) REFERENCES orders(id)
  NOT VALID;
```

```sql
-- Migration 3: validate (scans under SHARE UPDATE EXCLUSIVE, concurrent reads and writes OK)
ALTER TABLE order_items VALIDATE CONSTRAINT fk_order;
```

The index comes first, so the foreign key is covered from the migration that adds it. On an existing table the index is built with `CONCURRENTLY` ([PGM001](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm001)), and the foreign key is added `NOT VALID` and validated in a later migration ([PGM014](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm014)). `CREATE INDEX CONCURRENTLY` can't run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere). [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] transaction_mode` for all of them. Under `"one_query_per_file"`, the default, a file that holds nothing but the `CONCURRENTLY` statement runs outside a transaction block. Under `"one_transaction_per_file"`, PGM003 reports Migration 1 even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.

**Dropping the covering index**: the rule also fires when a migration removes the last usable index covering a foreign key that already exists and stays. That happens with `DROP INDEX` (with or without `CONCURRENTLY`), with `ALTER TABLE ... DROP CONSTRAINT` of a PRIMARY KEY or UNIQUE constraint, whose index goes with it, and with `ALTER TABLE ... DROP COLUMN` of any column of the index, even one the foreign key doesn't use. A partition's foreign key covered by its parent's index loses that coverage when the parent's index is dropped. Each statement is checked against the schema as it stands just before it, so an index renamed earlier in the same migration is found under its new name: with `ALTER INDEX ... RENAME TO`, with `ALTER TABLE ... RENAME CONSTRAINT` of its PRIMARY KEY or UNIQUE constraint, or with `ADD CONSTRAINT ... USING INDEX`, which gives it the constraint's name. So is an index the migration created.

**Example** (bad, dropping the covering index):
```sql
-- order_items has FOREIGN KEY (order_id) REFERENCES orders(id),
-- covered only by idx_order_items_order_id.
DROP INDEX CONCURRENTLY idx_order_items_order_id;
```

It doesn't fire in any of these cases:

- The same file drops the foreign key too.
- Another usable index still covers it once the file is done, one the file creates included.
- The foreign key had no covering index before the file, as with a temporary index the file creates and drops again.
- The same file adds the foreign key, which the first check already reports once.

Across the changesets of one Liquibase changelog file it's judged the same way. A changeset that drops the covering index isn't reported when another usable index covers the foreign key after the last changeset of the same file, under any name, or when the foreign key, one of its columns or its table is dropped by then. The replacement usually comes from a later changeset of the same file. One from another file counts too when it runs before that file's last changeset. A replacement created after that, in a later file, doesn't count. When several statements in a file drop covering indexes of one foreign key, the finding goes to the statement that leaves the key without a covering index, or to the last such statement when the file covers the key again in between.

On a table the migration history never creates, the rule knows none of the table's indexes, not even one the same migration creates. It still reports a foreign key added there, as a key with no covering index that the linter knows of, and the finding says that the linter hasn't seen the table created.

**Known limitation**: the schema built from the migration history doesn't record the index PostgreSQL gives each partition for an index on its partitioned parent, so a partition's foreign key counts as covered through the parent's index. After `ALTER TABLE ... DETACH PARTITION`, the rule no longer counts the parent's index for the detached table, though PG leaves the table its own copy of it. So the rule doesn't report the detach, nor a drop that leaves the foreign key covered through the parent until a later `DETACH PARTITION` in the same file. Once a partition is detached, dropping its own covering index is reported even when the copy of the parent's index still covers the foreign key.

**Usable index**: a B-tree or hash index that isn't partial. GIN, GiST and BRIN indexes don't count. An expression in an index never matches an FK column. An index created `ON ONLY` a partitioned table doesn't count until `ALTER INDEX ... ATTACH PARTITION` attaches a partition's index to it. When a partition's parent is a table no migration creates, the rule can't see the parent's indexes and reports nothing for the partition's foreign key.

**Column matching**: FK columns `(a, b)` count as covered by any usable index that contains at least one of `a` or `b`, in any position: `(a, b)`, `(b, a)`, `(a)` and `(c, b)` all count. An index that leads with an FK column avoids the sequential scan even when it holds only some of the FK columns, as `(a)` does. PG uses it for the column it has and filters on the rest, though an index on all the FK columns performs better (`verify/tests/fk/pgm501_fk_seqscan_without_index.sql`). An index that holds the FK columns only after another column, such as `(c, b)`, counts too, though it often doesn't avoid the scan. See the known limitation below. The check uses the catalog state after the entire file is processed, so creating the index later in the same file avoids a false positive. That holds across the changesets of one Liquibase changelog file too. A foreign key added in one changeset isn't reported when a later changeset of the same file gives it a covering index. The key is followed through later renames of its table, its constraint and its columns, and isn't reported when it or its table is dropped by the end of the file. An index counts when it exists after the last changeset of the key's file. One created after that, in a later file, doesn't. A SQL file that a changeset runs (a Liquibase `sqlFile`, read by the bridge) is part of the changelog file that runs it. A key added in such a file is covered by an index a later changeset of that changelog creates, in the changelog or in a SQL file of its own. A `CREATE INDEX` whose name a table or index in the schema already has creates nothing, as PG rejects it, so it doesn't count.

**Known limitation**: the rule accepts an index that holds the FK columns only in a non-leading position, and stays silent where PG still reads the whole table. Measured on PG 14 to 19 in `verify/tests/fk/pgm501_fk_nonleading_index_column.sql`, for a foreign key on `b` whose only index is `(c, b)`, and for one on `(a, b)` whose only index is `(c, a, b)`:

- On PG 14 to 17, deleting a referenced row or updating its key sequentially scans the referencing table, whatever `c` holds. So does a query filtering on the FK columns.
- From PG 18, a B-tree skip scan serves the lookup when `c` has few distinct values (3 in the measurement). When `c` is different in every row, PG 18 and 19 still scan the table sequentially.
- When the rows are wide, so that the index is much smaller than the table, every version reads the whole index instead of the table. The plan shows an Index Scan, but the work still grows with the table.

A bridge table is the common case. With only its primary key `(x_id, y_id)`, neither foreign key of `xy` is reported, though only the one on `x_id` leads an index. Deleting a row of `y` scans all of `xy`. On PG 14 to 17 it always does, and from 18 it does unless `x_id` has few distinct values.

**Fix** (bridge table, an index that leads with `y_id` avoids the scan):

```sql
CREATE TABLE xy (
  x_id bigint NOT NULL REFERENCES x(id),
  y_id bigint NOT NULL REFERENCES y(id),
  PRIMARY KEY (x_id, y_id)
);
-- The primary key leads with x_id only:
CREATE INDEX idx_xy_y_id ON xy (y_id);
```

**Known limitation**: an FK whose only indexed column is low-cardinality (e.g. 10 distinct values over 1M rows) gets no finding, even though the check still degrades to a Bitmap Heap Scan that touches a large fraction of the table. Index shape alone can't tell a selective index from an unselective one. The catalog has no column statistics, and requiring the index to also be UNIQUE wouldn't help, since the false-negative case isn't unique in the referencing table either.

---

### PGM502 — Table without primary key
{: #pgm502}

**Severity**: Major

Detects `CREATE TABLE` (non-temporary) that results in a table without a primary key after the entire file is processed.

**Example** (bad):
```sql
CREATE TABLE events (event_type text, payload jsonb);
```

**Fix**:
```sql
CREATE TABLE events (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  event_type text,
  payload jsonb
);
```

A primary key that a later statement in the same file adds counts, as in `ALTER TABLE events ADD PRIMARY KEY (id);`. With Liquibase the key can come in a later changeset of the same changelog file, like a `createTable` followed by an `addPrimaryKey`. A key that's added after the last changeset of that file doesn't count, and the table is reported in the file that creates it.

A table that a later changeset renames is followed to its new name. A table that's renamed in the SQL file or changeset that creates it is reported under its first name, even when it has a primary key or is a hypertable ([#434](https://github.com/robert-sjoblom/pg-migration-lint/issues/434)). A table that a later changeset drops is still reported, also when a new table of the same name is created with a key.

A key from a later changeset doesn't count when the linter can't tell that the table keeps it:

- A later changeset has a `ROLLBACK` in it (`ROLLBACK TO`, `ROLLBACK PREPARED` and `ABORT` count too).
- A later `DO` block has the table's name in it. So does a later statement that PG can't parse. Liquibase's `dropPrimaryKey` without a `constraintName` is such a `DO` block.

A changeset that adds the key counts even when its preconditions or its `context` keep it from running on your database. The bridge doesn't evaluate them. `ALTER TABLE ... SET SCHEMA` isn't followed. A table that's moved to another schema and gets its key there is still reported.

A partition isn't reported. It gets its primary key from its partitioned parent, so a parent without one is reported once, when it's created, and that finding covers its partitions. This holds for a table created with `PARTITION OF` and for one attached with `ATTACH PARTITION` in the file that creates it. A table that the same file detaches again is an ordinary table and is reported, unless it was created with `PARTITION OF` under a parent that has a primary key or that the migration history never creates. Such a table keeps its copy of the parent's key.

**Example** (bad, partitioned table: one finding, on `events`):
```sql
CREATE TABLE events (at timestamptz NOT NULL, payload jsonb) PARTITION BY RANGE (at);
CREATE TABLE events_2026 PARTITION OF events FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
```

A table that the same file turns into a TimescaleDB hypertable isn't reported. A primary key on a hypertable has to include the partitioning column, so most hypertables have none. A table is a hypertable when it's created `WITH (tsdb.hypertable)` (or `timescaledb.hypertable`), or when a later statement in the same file calls `create_hypertable` with its name, as in `SELECT create_hypertable('metrics', 'at');` or `SELECT * FROM create_hypertable('metrics', 'at');`. With Liquibase the call can be in a later changeset of the same changelog file. `create_distributed_hypertable` counts too. Any function named `create_hypertable` counts, whatever its schema. The table name has to be a string like `'metrics'` or `'audit."Metrics"'`. A call that gets the name from a variable isn't seen, and a call inside a `DO` block isn't either. The call has to be the whole query: one inside a `CASE` or a cast isn't seen, and neither is one in a query with `WHERE`, `GROUP BY`, `LIMIT`, `UNION` or another table in `FROM`. A call the file rolls back still counts. When the call is in a later file, the table is reported in the file that creates it.

Temporary tables are excluded. When [PGM503](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm503) fires (UNIQUE NOT NULL substitute detected), PGM502 doesn't fire for the same table.

`CREATE TABLE IF NOT EXISTS` of a table that already exists is judged like any `CREATE TABLE`. The table is reported when it has no primary key.

---

### PGM503 — UNIQUE NOT NULL used instead of PRIMARY KEY
{: #pgm503}

**Severity**: Info

Detects `CREATE TABLE` (non-temporary) that results in a table without a primary key but with at least one UNIQUE constraint, or unique index that isn't partial and has no expressions, whose columns are all NOT NULL, after the entire file is processed. This works the same as a PK but is less conventional.

A `smallserial`, `serial` or `bigserial` column and a `GENERATED ... AS IDENTITY` column are NOT NULL without the keyword, so a table whose only key is `id bigserial UNIQUE` or `id bigint GENERATED ALWAYS AS IDENTITY UNIQUE` is reported too. The columns of a primary key stay NOT NULL when the key is dropped, so a table that is left without a primary key but with a UNIQUE constraint or unique index over such columns is reported as well.

**Example** (flagged):
```sql
CREATE TABLE users (
  email text NOT NULL UNIQUE,
  name text
);
```

**Fix**:
```sql
CREATE TABLE users (
  email text PRIMARY KEY,
  name text
);
```

A partition isn't reported when its partitioned parent has a primary key once the file is processed. The partition gets that key from its parent. This holds for a table created with `PARTITION OF` and for one that the file creates, attaches with `ATTACH PARTITION` and leaves attached. A table created with `PARTITION OF` isn't reported either when no table has its parent's name once the file is processed. The parent is then one that no migration creates, or one that the file renames or drops afterwards. The linter can't then see whether the parent has a key. A partition whose parent has no primary key of its own is reported like any other table, even when that parent is itself a partition of a table with a key. So is a table that the file creates and then attaches to a parent that no migration creates, as the linter doesn't record that attach.

A table that gets a primary key later in the same file isn't reported. With Liquibase the key can come in a later changeset of the same changelog file. [PGM502](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm502) says which later key counts.

Temporary tables are excluded. When PGM503 fires, [PGM502](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm502) doesn't fire for the same table.

`CREATE TABLE IF NOT EXISTS` of a table that already exists is judged like any `CREATE TABLE`. The table is reported when it has no primary key and a UNIQUE NOT NULL key.

---

### PGM504 — RENAME TABLE on existing table
{: #pgm504}

**Severity**: Major

Detects `ALTER TABLE ... RENAME TO` on an existing table. Renaming breaks all queries, views, and functions that use the old name. The rename itself is instant DDL (metadata-only), but downstream breakage can be severe.

**Example** (bad):
```sql
ALTER TABLE orders RENAME TO orders_archive;
-- All queries referencing 'orders' will fail.
```

**Still reported** (backward-compatible, a view takes the old name): the linter doesn't track views, so the rule reports the rename all the same. Once everything that used the old name is known to work through the view, acknowledge the finding with a suppression comment:
```sql
-- pgm-lint:suppress PGM504
ALTER TABLE orders RENAME TO orders_v2;
CREATE VIEW orders AS SELECT * FROM orders_v2;
```

**Still reported** (a table swap, an earlier migration built `orders_new`): the rename of `orders` isn't reported, because the next statement gives the name `orders` to a table again. The rename of `orders_new` is reported. It's an existing table, and the linter can't know that nothing reads it yet. Suppress the finding once you know:
```sql
ALTER TABLE orders RENAME TO orders_old;
-- pgm-lint:suppress PGM504
ALTER TABLE orders_new RENAME TO orders;
```

A rename isn't reported when a later statement in the same file (the same changeset with Liquibase) gives the old name to a table again. That statement is a `CREATE TABLE`, a `CREATE TABLE ... AS`, a `CREATE MATERIALIZED VIEW` or a rename of another table to the old name. Whatever reads `orders` still finds a table.

The old name has to keep its table to the end of the file. If a later statement drops that table or renames it away, the first rename is reported. When the table that took the name is an existing table and gets renamed away again, that last rename is the one reported.

A rename of a table that the same pull request created isn't reported, whether this file or another changed file created it. So a swap is silent when the pull request creates `orders_new`.

Some later renames don't count:

- `ALTER TABLE IF EXISTS orders_new RENAME TO orders` counts only when the migrations create `orders_new` with `CREATE TABLE`. PostgreSQL skips an `IF EXISTS` rename when the table is missing. The linter can't rule that out for a table it has never seen created, or for one made by `CREATE TABLE ... AS`.
- A rename of a view, a sequence or an index that the migrations create doesn't count.
- A temporary table doesn't count, whether it's created under the old name or renamed to it.
- In a file with a `ROLLBACK` a later rename doesn't count.

A table the linter has never seen created is taken for an ordinary table, so a view, a sequence or a partition that no migration creates counts as one. `ALTER TABLE that_view RENAME TO orders` then counts as giving `orders` a table.

The linter doesn't check that the replacement has the columns the old table had. It doesn't check that the two statements run in one transaction either. It doesn't follow `ROLLBACK TO SAVEPOINT`. If one undoes the rename that gave the old name back, the first rename still isn't reported.

---

### PGM505 — RENAME COLUMN on existing table
{: #pgm505}

**Severity**: Major

Detects `ALTER TABLE ... RENAME COLUMN` on an existing table, once per `RENAME COLUMN` statement. A column rename silently breaks all queries, views, and application code that use the old name.

A rename of a column that the same migration added earlier isn't reported. No deployed code uses a column before the migration that adds it has run. The `ADD COLUMN` must be in the same file (the same changeset with Liquibase). A column that another migration added is reported, even when both migrations are part of the same change.

**Example** (bad):
```sql
ALTER TABLE orders RENAME COLUMN status TO order_status;
-- All queries using 'status' will fail with 'column does not exist'
```

**Fix** (multi-step approach):
1. Add the new column.
2. Backfill data from the old column.
3. Update application code to use the new column.
4. Drop the old column.

---

### PGM506 — CREATE UNLOGGED TABLE
{: #pgm506}

**Severity**: Info

Detects `CREATE TABLE` with the `UNLOGGED` keyword. Unlogged tables skip the write-ahead log for better write performance, but data is **truncated after a crash** and the table is **not replicated** to standby servers.

**Example** (flagged):
```sql
CREATE UNLOGGED TABLE scratch_data (id int, payload text);
```

**When unlogged tables are appropriate**:
- Ephemeral staging/import data that can be re-derived.
- Materialized caches where the source of truth lives elsewhere.
- ETL scratch space within a batch job.

---

### PGM508 — Duplicate or redundant index detected (prefix of another index)
{: #pgm508}

**Severity**: Minor

Detects `CREATE INDEX` where the new index's columns are an exact duplicate or a leading prefix of another index on the same table. Redundant indexes waste disk space, slow writes, and add vacuum overhead.

**Example** (flagged):
```sql
-- Existing index: CREATE INDEX idx_orders_cust ON orders (customer_id);
CREATE INDEX idx_orders_cust_dup ON orders (customer_id);
-- Exact duplicate of idx_orders_cust.

CREATE INDEX idx_orders_cust_short ON orders (customer_id);
-- Redundant: idx_orders_cust_date ON (customer_id, created_at) covers this prefix.
```

**Why**:
- Every INSERT, UPDATE, and DELETE must maintain all indexes on the table.
- A redundant index is one more to maintain, for no query benefit.
- A btree index on `(a, b)` already serves lookups on `(a)` alone.

**Does NOT fire when**:
- The shorter index is UNIQUE (it enforces a constraint the longer one doesn't).
- Either index is partial (has a WHERE clause).
- Either index has expression entries.
- The indexes use different access methods (btree vs GIN vs ...).
- A compared column differs in sort order (`DESC`, `NULLS FIRST`, `NULLS LAST`), operator class (`text_pattern_ops`) or collation, as written. Such indexes usually serve different queries, but the rule compares the text. An exact mirror (`(created_at)` against `(created_at DESC)`) isn't reported though PostgreSQL can scan one backward in place of the other, and a default operator class or collation written out by name counts as different.
- The indexes have the same key columns and each has an `INCLUDE` column the other lacks, or the shorter index has an `INCLUDE` column the longer one doesn't hold. With the same key columns, an index whose `INCLUDE` columns the other all has is reported as redundant: `(email)` next to `(email) INCLUDE (state)`.
- The new index's name is already taken by a relation in the table's schema, an index or a table alike. PG creates nothing. It skips a `CREATE INDEX IF NOT EXISTS` with a notice and rejects any other. An unnamed index never has a taken name. When its generated name (`{table}_{columns}_idx`) is taken, PG adds a numeric suffix (`orders_customer_id_idx1`), and the finding uses that name.
- A later statement of the file adds a constraint of the new index's name to the table, so the linter can't tell which of the two indexes the statement created. PG rejects that later statement.

**At most 11 findings per new index**: a new index that duplicates, is redundant with or makes redundant up to 11 other indexes gets one finding for each of them. With 12 or more, the first finding gives their number, and 10 findings follow for the first 10 in the order the table got them: `Index 'idx_orders_cust_dup' on 'orders' (customer_id) duplicates, is redundant with or makes redundant 14 other indexes on the table. Only the first 10 are named, in findings of their own.` When the file's PGM508 findings are grouped into one (`[output] group_threshold`), the group shows the message of its first line only. The total is the message shown when that statement is the first in the file with a PGM508 finding, and otherwise it's only in the SARIF report, as the message of that statement's location.

A message writes every column of an index PG can create, which is 32 at most. A list of 34 or more is cut after 32 columns, with `and 968 more` for the rest.

**Fix**: leave the redundant index out of the migration. When it's already deployed, drop it in a migration of its own, outside a transaction:
```sql
DROP INDEX CONCURRENTLY idx_orders_cust_short;
```

`DROP INDEX CONCURRENTLY` can't run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere). [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] transaction_mode` for all of them. Under `"one_query_per_file"`, the default, a file that holds nothing but the `CONCURRENTLY` statement runs outside a transaction block. Under `"one_transaction_per_file"`, PGM003 reports such a migration even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.

---

### PGM509 — Mixed-case identifier or reserved word requires double-quoting
{: #pgm509}

**Severity**: Info

Detects table and column names that always need double-quoting, either because they contain uppercase characters or because they match a PostgreSQL reserved word.

**Example** (flagged):
```sql
CREATE TABLE "User" ("Id" bigint PRIMARY KEY, "order" text);
-- Every query must now use: SELECT "Id", "order" FROM "User";
```

**Why**:
- Every query must use the exact case and double-quotes. Forgetting them silently references a different (lowercased) identifier.
- IDE autocompletion and ORMs may generate incorrect SQL.
- `pg_dump` output becomes harder to read and modify.

The reserved words are those of PG 19: the keywords `pg_get_keywords()` lists as reserved, including the ones that can be function or type names. PG 14 to 18 reserve no other word, so the list holds for every one of them. `system_user` is reserved from PG 16 and is reported whatever version the migration runs on.

**Does NOT fire when**:
- The identifier is all-lowercase and not a PG reserved word.
- The identifier is a schema name or index name (only table and column names are checked).

**Fix**: Use a lowercase, non-reserved name:
```sql
CREATE TABLE users (id bigint PRIMARY KEY, order_status text);
```

---

## 9xx — Meta-behavior Rules

### PGM902 — Statement fails to parse
{: #pgm902}

**Severity**: Critical

Reports a statement that fails to parse. The linter reads SQL with PostgreSQL's own parser (the grammar of PG 18). A statement with a real syntax error is one PG rejects too. The migration fails when it runs, and a runner that sends the file as one query, as golang-migrate does by default, then runs none of the file. A statement can also fail to parse because the linter reads text that isn't yet what runs. See the placeholders below.

The statement isn't linted, and it isn't replayed into the schema the linter builds. The statements and migrations after it are linted as if it changed nothing. The other statements of the file are linted as usual. The message quotes the parser's error, which names the token the parser stopped at.

Fix or suppress this finding before the ones after it. When the statement that fails is a `CREATE TABLE`, the linter hasn't seen that table created, so later statements on it are reported as changes to an existing table.

**Example** (flagged):
```sql
ALTER TABLE orders ADD COLUM note text;
```

**Fix**: correct the statement.
```sql
ALTER TABLE orders ADD COLUMN note text;
```

**Placeholders**: a `${name}` placeholder, or a template placeholder in double braces, is replaced before the SQL runs, by Liquibase (a changelog property), by a template step or by the deploy environment. The linter reads the text before that, so the statement fails to parse although what runs may be valid. The finding names the first placeholder of the statement. It stays Critical, because the linter can't lint the statement or know what it does to the schema.

**Example** (flagged, an unresolved placeholder):
```sql
GRANT SELECT ON orders TO ${APP_ROLE};
```

For Liquibase, define the property where the linter can see it, in a `<property>` tag of the changelog, and the statement is read with its value. A placeholder that names an environment variable is filled in only when `[liquibase] pass_env` in the config file lists the variable. See [Environment variables in changelogs](https://robert-sjoblom.github.io/pg-migration-lint/liquibase#environment-variables-in-changelogs). Otherwise suppress the finding on that statement. The statement is then still not linted and not replayed.

**Still reported**, acknowledged with a suppression comment:
```sql
-- pgm-lint:suppress PGM902
GRANT SELECT ON orders TO ${APP_ROLE};
```

**What else fails to parse**:
- `psql` meta-commands (`\set`, `\i`, `\connect`) and the data lines of `COPY ... FROM stdin`. Only `psql` understands them. A migration runner sends them to the server, which rejects them. A meta-command has no semicolon, so it is reported together with the statement that follows it.
- Syntax of a PG version newer than the linter's parser.
- With `strategy = "goose"`, a file goose rejects, like one without a `-- +goose Up` line. There is one finding for the whole file, at the line goose fails on, and none of the file's statements is linted. [Files goose rejects](https://robert-sjoblom.github.io/pg-migration-lint/goose#files-goose-rejects) has the list.
- An unterminated string, `/* comment` or dollar quote. The file can't be split into statements then, so there is one finding for the whole file, which says so and quotes the scanner's error, and none of the file's statements is linted. It starts at the file's first line that is neither blank nor a comment, so a suppression comment above that line suppresses it.

A migration that isn't among the changed files gets no finding. Such a migration with statements that fail to parse gives one warning on stderr instead, which names the first of them and counts the rest, so a file that was merged long ago doesn't fail every later run. A suppression comment doesn't silence that warning. Suppression applies to findings, and the warning says that the schema the linter builds is missing that statement, which stays true.

With PGM902 listed in `rules.disabled`, a changed migration gets one such warning too, and no finding. Its statements that fail to parse are still not linted and not replayed.

---

## Removed rules
{: #removed-rules}

These ids are gone. You can leave one where it is. In a suppression comment it's skipped. In the config file it's ignored and you get a warning on stderr. The warning names the rule under "Replaced by" when there is one. [Upgrading to 3.0](upgrading-to-3#rule-ids) says what to change.

| Removed rule | Removed in | Replaced by |
|--------------|------------|-------------|
| PGM012 | 3.0 | nothing |
| PGM023 | 3.0 | nothing |
| PGM025 | 3.0 | nothing |
| PGM026 | 3.0 | [PGM024](#pgm024) |
| PGM027 | 3.0 | nothing |
| PGM202 | 3.0 | [PGM201](#pgm201) |
| PGM204 | 3.0 | [PGM203](#pgm203) |
| PGM301 | 3.0 | nothing |
| PGM303 | 3.0 | [PGM302](#pgm302) |
| PGM507 | 3.0 | nothing |
| PGM901 | 3.0 | nothing |
