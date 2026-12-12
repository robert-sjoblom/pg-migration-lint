---
layout: default
title: Rule Reference
---

# Rule Reference
{: #rule-reference}

`pg-migration-lint` ships with 56 lint rules across seven categories:

- **Unsafe DDL** (PGM001-PGM027) — detect locking, rewrites, runtime failures, and silent side effects in DDL migrations.
- **Type Anti-patterns** (PGM101-PGM109) — flag column types that should be avoided per PostgreSQL best practice.
- **Destructive Operations** (PGM201-PGM205) — flag data-loss operations.
- **DML in Migrations** (PGM301-PGM303) — flag data manipulation statements on existing tables.
- **Idempotency Guards** (PGM401-PGM403) — detect missing IF EXISTS / IF NOT EXISTS guards. Opt-in.
- **Schema Design** (PGM501-PGM509) — schema quality and informational findings.
- **Meta-behavior** (PGM901) — cross-cutting behavior modifiers (not standalone lint rules).

## How to use

Run `pg-migration-lint --explain PGM001` to see the full explanation for any rule from the CLI.

### Opt-in rules

3 of the 56 rules are opt-in: [PGM401](#pgm401), [PGM402](#pgm402), [PGM403](#pgm403). They are off by default and run only when the configuration file lists them:

```toml
[rules]
enabled = ["PGM401", "PGM402", "PGM403"]
```

`pg-migration-lint --list-rules disabled` lists them from the CLI.

### Suppression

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
- Uppercase (`-- PGM-LINT:SUPPRESS PGM001`), or a lowercase rule ID (`pgm001`).
- Text after a rule ID. `-- pgm-lint:suppress PGM001 small table` is read as the unknown rule `PGM001 small table`: it is ignored with a warning on stderr, and PGM001 is still reported. Write the reason in a comment line of its own. A comment line between the directive and the statement is fine.

## Severity levels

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

Detects `CREATE INDEX` on an existing table without the `CONCURRENTLY` option. Without `CONCURRENTLY`, PostgreSQL acquires a SHARE lock for the entire duration of the index build, blocking all writes (inserts, updates, deletes) while allowing reads.

**Example** (bad):
```sql
CREATE INDEX idx_orders_status ON orders (status);
```

**Fix** (in a migration of its own, outside a transaction):
```sql
CREATE INDEX CONCURRENTLY idx_orders_status ON orders (status);
```

`CREATE INDEX CONCURRENTLY` cannot run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere); [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] run_in_transaction` for all of them: while that is true, PGM003 reports such a migration even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.

Does not fire when the table is created in the same set of changed files (locking an empty table is harmless). It does fire on a `CREATE INDEX` whose name a table or index in the schema already has, which [PGM027](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm027) reports too: with a free name, the statement still needs `CONCURRENTLY`.

---

### PGM002 — Missing CONCURRENTLY on DROP INDEX
{: #pgm002}

**Severity**: Critical

Detects `DROP INDEX` without the `CONCURRENTLY` option, where the index belongs to a pre-existing table. Without `CONCURRENTLY`, PostgreSQL acquires an ACCESS EXCLUSIVE lock on the table.

**Example** (bad):
```sql
DROP INDEX idx_orders_status;
```

**Fix** (in a migration of its own, outside a transaction):
```sql
DROP INDEX CONCURRENTLY idx_orders_status;
```

`DROP INDEX CONCURRENTLY` cannot run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere); [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] run_in_transaction` for all of them: while that is true, PGM003 reports such a migration even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.

While [PGM027](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm027) is enabled, it does not fire on a `DROP INDEX` that names the index behind a PRIMARY KEY or UNIQUE constraint, alone or with other indexes. PostgreSQL rejects the whole statement and drops nothing, and PGM027 reports it.

---

### PGM003 — CONCURRENTLY inside transaction
{: #pgm003}

**Severity**: Critical

Detects `CREATE INDEX CONCURRENTLY`, `DROP INDEX CONCURRENTLY`, `ALTER TABLE ... DETACH PARTITION ... CONCURRENTLY`, or `REINDEX ... CONCURRENTLY` that runs inside a transaction block. PostgreSQL does not allow any of these CONCURRENTLY operations inside a transaction block: the command fails at runtime with SQLSTATE 25001.

A statement runs inside a transaction block when the migration tool runs the migration in a transaction (a Liquibase changeset without `runInTransaction="false"`, or a plain SQL file while `run_in_transaction` is true), or when the file opens one itself with `BEGIN` or `START TRANSACTION`.

A `COMMIT` in a migration the tool runs in a transaction does not get the statements after it out of one. It ends the tool's transaction, and the statements after it run in a new one: a JDBC runner such as Flyway or Liquibase starts one before the next statement, and golang-migrate's default mode sends the file as one query, in which PostgreSQL runs the statements after the `COMMIT` as a new implicit transaction. Give the `CONCURRENTLY` statement a migration of its own that runs outside a transaction instead.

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

**Example** (bad, a plain SQL file while `run_in_transaction` is true, the default):
```sql
CREATE INDEX CONCURRENTLY idx_foo ON bar (col);
```

The statement has to run outside a transaction, and the linter has to be told that it does. How a migration tool is made to run a plain SQL file outside a transaction is up to that tool, and the linter does not see it. It reads one setting for all plain SQL files: `run_in_transaction` under `[migrations]` in the configuration.

**Fix** (the migration tool runs plain SQL files outside a transaction, and the configuration says so with `run_in_transaction = false`):
```sql
CREATE INDEX CONCURRENTLY idx_foo ON bar (col);
```

**Still reported** (the migration tool runs only this file without a transaction, and `run_in_transaction` stays true for the other files): the linter reads no per-file setting for plain SQL files ([#353](https://github.com/robert-sjoblom/pg-migration-lint/issues/353)), so the rule reports the file all the same. A `suppress-file` comment in the file acknowledges the finding:
```sql
-- pgm-lint:suppress-file PGM003
CREATE INDEX CONCURRENTLY idx_foo ON bar (col);
```

**Example** (bad, a plain SQL file with `run_in_transaction = false` that opens a transaction block itself):
```sql
BEGIN;
CREATE INDEX CONCURRENTLY idx_foo ON bar (col);
COMMIT;
```

**Fix**: drop the `BEGIN` and `COMMIT`, so the statement runs outside a transaction:
```sql
CREATE INDEX CONCURRENTLY idx_foo ON bar (col);
```

While [PGM027](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm027) is enabled, it does not fire on a `DROP INDEX CONCURRENTLY` that names the index behind a PRIMARY KEY or UNIQUE constraint. PostgreSQL rejects it in or out of a transaction, and PGM027 reports it; its fix, `ALTER TABLE ... DROP CONSTRAINT`, needs no `CONCURRENTLY`. It does fire on a `CREATE INDEX CONCURRENTLY` whose name is already taken, which [PGM027](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm027) reports too: inside a transaction PostgreSQL fails it on the transaction first, and with a free name it still has to run outside one.

See also [PGM001](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm001), [PGM002](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm002), and [PGM022](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm022).

---

### PGM004 — DETACH PARTITION on existing table without CONCURRENTLY
{: #pgm004}

**Severity**: Critical

Detects `ALTER TABLE ... DETACH PARTITION` on a pre-existing partitioned table without the `CONCURRENTLY` option. Plain `DETACH PARTITION` acquires ACCESS EXCLUSIVE on the parent and child, blocking all reads and writes for the duration. PostgreSQL 14+ supports `DETACH PARTITION ... CONCURRENTLY`, which takes only SHARE UPDATE EXCLUSIVE on the parent instead, so it does not block readers and writers through the parent the way the plain form does.

Two things to plan for with `CONCURRENTLY`:

1. It cannot run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere); [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] run_in_transaction` for all of them: while that is true, PGM003 reports such a migration even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.
2. It still waits for conflicting traffic on the parent, and an interrupted wait does not roll back. The first phase has already committed, so the child is left pending-detach in `pg_inherits` (`inhdetachpending`). Queries routed through the parent already skip the partition's rows while the rows remain in it, and the state does not self-resolve. A retry of the same `DETACH ... CONCURRENTLY` fails with SQLSTATE `55000` (hint: `FINALIZE`). Recovery is `DETACH PARTITION ... FINALIZE` or `DROP TABLE` on the child. While pending, that `DROP TABLE` still takes ACCESS EXCLUSIVE on the parent. It can lose to the same traffic that caused the interruption.

When one transaction locks several partitioned parents, with plain `DETACH PARTITION` or the statements [PGM024](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm024) reports, [PGM026](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm026) reports that as well: each parent stays locked while the transaction waits for the next.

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

Detects `ALTER TABLE ... ATTACH PARTITION` where the child table already exists and has no CHECK constraint that references the partition key columns. Without a pre-validated CHECK constraint that implies the partition bound, PostgreSQL performs a full table scan under ACCESS EXCLUSIVE lock to verify every row.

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

Commit the `ADD CONSTRAINT` before `VALIDATE CONSTRAINT` runs, as in [PGM013](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm013). `NOT VALID` skips the scan but not the lock: PostgreSQL's documentation gives `ADD CONSTRAINT ... CHECK` an ACCESS EXCLUSIVE lock on the child either way, and a transaction holds its locks until it ends, so when both statements run in one transaction, such as the one a migration tool runs a migration in by default, the validation scan runs with reads and writes on the child blocked, which is what the pattern is meant to avoid. A runner that commits each statement on its own, such as golang-migrate with `x-multi-statement=true`, is not affected.

The attach gets a migration of its own because this rule judges the child's CHECK constraints as they stand before the migration: it accepts a CHECK validated in an earlier migration, not one validated earlier in the same migration.

---

### PGM006 — Volatile default on column
{: #pgm006}

**Severity**: Minor

Detects `ALTER TABLE ... ADD COLUMN` with a volatile function call as the DEFAULT expression on an existing table. On PostgreSQL 11+, non-volatile defaults are applied lazily without rewriting the table. Volatile defaults (`random()`, `gen_random_uuid()`, `clock_timestamp()`, etc.) force a full table rewrite under an ACCESS EXCLUSIVE lock.

Note: `now()` and `current_timestamp` are **STABLE** in PostgreSQL, not volatile. They are evaluated once at ALTER TABLE time and the single value is stored in the catalog — no table rewrite occurs.

**Severity levels per finding**:
- **Minor**: Known volatile functions (`random`, `gen_random_uuid`, `uuid_generate_v4`, `clock_timestamp`, `timeofday`, `txid_current`, `nextval`)
- **Info**: Unknown function calls — developer should verify volatility
- **No finding**: Stable functions (`now`, `current_timestamp`, `statement_timestamp`, etc.) and literal defaults

**Example** (flagged):
```sql
ALTER TABLE orders ADD COLUMN token uuid DEFAULT gen_random_uuid();
```

**Fix**:
```sql
ALTER TABLE orders ADD COLUMN token uuid;
-- Then backfill:
UPDATE orders SET token = gen_random_uuid() WHERE token IS NULL;
```

Does not fire on `CREATE TABLE` (no existing rows to rewrite).

---

### PGM007 — ALTER COLUMN TYPE on existing table causes table rewrite
{: #pgm007}

**Severity**: Critical

Detects `ALTER TABLE ... ALTER COLUMN ... TYPE ...` on pre-existing tables. Most type changes require a full table rewrite under an ACCESS EXCLUSIVE lock.

**Safe casts** (no finding):
- `varchar(N)` → `varchar(M)` where M > N
- `varchar(N)` → `text`
- `numeric(P,S)` → `numeric(P2,S)` where P2 > P and same scale
- `varbit(N)` → `varbit(M)` where M > N

**Info cast**: `timestamp` → `timestamptz` (safe in PG 9.2+ when timezone=UTC; verify your timezone config)

**Example** (bad):
```sql
ALTER TABLE orders ALTER COLUMN amount TYPE bigint;
```

**Fix**:
```sql
-- Create a new column, backfill, and swap:
ALTER TABLE orders ADD COLUMN amount_new bigint;
UPDATE orders SET amount_new = amount;
ALTER TABLE orders DROP COLUMN amount;
ALTER TABLE orders RENAME COLUMN amount_new TO amount;
```

---

### PGM008 — ADD COLUMN NOT NULL without DEFAULT on existing table
{: #pgm008}

**Severity**: Critical

Detects `ALTER TABLE ... ADD COLUMN ... NOT NULL` without a `DEFAULT` clause on a pre-existing table. This will fail immediately if the table has any rows.

**Example** (bad):
```sql
ALTER TABLE orders ADD COLUMN status text NOT NULL;
```

**Fix** (option A — add with default):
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

Detects `ALTER TABLE ... DROP COLUMN` on a pre-existing table. The DDL is cheap (PostgreSQL marks the column as dropped without rewriting), but the risk is application-level: queries referencing the dropped column will break.

**Example**:
```sql
ALTER TABLE orders DROP COLUMN legacy_status;
```

**Recommended approach**:
1. Remove all application references to the column.
2. Deploy the application change.
3. Drop the column in a subsequent migration.

---

### PGM010 — DROP COLUMN silently removes unique constraint
{: #pgm010}

**Severity**: Minor

Detects `ALTER TABLE ... DROP COLUMN` where the dropped column participates in a UNIQUE constraint or unique index. PostgreSQL automatically drops dependent constraints, silently removing uniqueness guarantees.

**Example** (bad):
```sql
-- Table has UNIQUE(email)
ALTER TABLE users DROP COLUMN email;
-- The unique constraint is silently removed.
```

**Fix**: Verify that the uniqueness guarantee is no longer needed before dropping the column.

See also [PGM011](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm011), [PGM012](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm012), [PGM025](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm025).

---

### PGM011 — DROP COLUMN silently removes primary key
{: #pgm011}

**Severity**: Major

Detects `ALTER TABLE ... DROP COLUMN` where the dropped column participates in the table's primary key. The table loses its row identity, affecting replication, ORMs, query planning, and data integrity.

**Example** (bad):
```sql
-- Table has PRIMARY KEY (id)
ALTER TABLE orders DROP COLUMN id;
-- The primary key is silently removed.
```

**Fix**: Add a new primary key on remaining columns before or after dropping the column.

See also [PGM010](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm010), [PGM012](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm012), [PGM025](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm025).

---

### PGM012 — DROP COLUMN silently removes foreign key
{: #pgm012}

**Severity**: Minor

Detects `ALTER TABLE ... DROP COLUMN` where the dropped column participates in a FOREIGN KEY constraint. The referential integrity guarantee is silently lost, potentially allowing orphaned rows.

**Example** (bad):
```sql
-- Table has FOREIGN KEY (customer_id) REFERENCES customers(id)
ALTER TABLE orders DROP COLUMN customer_id;
-- The foreign key constraint is silently removed.
```

**Fix**: Verify that the referential integrity guarantee is no longer needed before dropping the column.

See also [PGM010](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm010), [PGM011](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm011), [PGM025](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm025).

---

### PGM013 — SET NOT NULL on existing table requires ACCESS EXCLUSIVE lock
{: #pgm013}

**Severity**: Critical

Detects `ALTER TABLE ... ALTER COLUMN ... SET NOT NULL`, or PostgreSQL 18's `ALTER TABLE ... ADD [CONSTRAINT name] NOT NULL col` without `NOT VALID`, on a pre-existing table. This acquires an ACCESS EXCLUSIVE lock and performs a full table scan to verify no existing rows contain NULL. PostgreSQL 12+ skips the scan when a valid CHECK constraint already proves the column holds no NULLs. The rule stays silent only when such a CHECK is exactly `col IS NOT NULL`.

**Example** (bad):
```sql
ALTER TABLE orders ALTER COLUMN status SET NOT NULL;
```

**Fix** (safe pattern, PostgreSQL 12+):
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

The rule checks each `SET NOT NULL` against the schema as the migration's earlier statements leave it, so the CHECK can come from an earlier migration or from earlier in the same one. The CHECK counts once it is valid (validated, or added without `NOT VALID`), and no longer once it is dropped, before the statement or by the statement itself. PostgreSQL runs every `DROP CONSTRAINT` of an `ALTER TABLE` before its `SET NOT NULL`, whatever the written order, so keep the optional `DROP CONSTRAINT` a statement of its own: written into the `SET NOT NULL` statement, it brings the scan back.

The rule recognizes only a CHECK that is exactly `status IS NOT NULL`. It does not recognize a CHECK that combines the test with other conditions, even though PostgreSQL may use it to skip the scan, and still reports the `SET NOT NULL`.

Commit the `ADD CONSTRAINT` before `VALIDATE CONSTRAINT` runs, which is why it has a migration of its own above. `ADD CONSTRAINT ... CHECK` takes an ACCESS EXCLUSIVE lock, with or without `NOT VALID`, and a transaction holds its locks until it ends. When the migration tool runs all three statements in one transaction, the validation scan therefore runs with reads and writes blocked. This rule looks at the `SET NOT NULL` only, so it does not report that.

See also [PGM015](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm015).

---

### PGM014 — ADD FOREIGN KEY on existing table without NOT VALID
{: #pgm014}

**Severity**: Critical

Detects `ALTER TABLE ... ADD CONSTRAINT ... FOREIGN KEY` on a pre-existing table without the `NOT VALID` modifier. Without `NOT VALID`, PostgreSQL immediately validates all existing rows under a SHARE ROW EXCLUSIVE lock on both the referencing and the referenced table.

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

Commit the `ADD CONSTRAINT` before `VALIDATE CONSTRAINT` runs, which is why it has a migration of its own above, as in [PGM013](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm013). `NOT VALID` skips the scan but not the lock: PostgreSQL's documentation gives `ADD FOREIGN KEY` a SHARE ROW EXCLUSIVE lock on both tables either way, and a transaction holds its locks until it ends, so when both statements run in one transaction, such as the one a migration tool runs a migration in by default, the validation scan runs with writes to both tables blocked. A runner that commits each statement on its own, such as golang-migrate with `x-multi-statement=true`, is not affected. This rule does not report the two statements in one transaction.

See also [PGM015](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm015).

---

### PGM015 — ADD CHECK on existing table without NOT VALID
{: #pgm015}

**Severity**: Critical

Detects `ALTER TABLE ... ADD CONSTRAINT ... CHECK (...)` on a pre-existing table without `NOT VALID`. Without `NOT VALID`, PostgreSQL acquires an ACCESS EXCLUSIVE lock and scans the entire table to verify all existing rows, blocking concurrent reads and writes for the duration.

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

Commit the `ADD CONSTRAINT` before `VALIDATE CONSTRAINT` runs, which is why it has a migration of its own above, as in [PGM013](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm013). `NOT VALID` skips the scan but not the lock: PostgreSQL's documentation gives `ADD CONSTRAINT ... CHECK` an ACCESS EXCLUSIVE lock either way, and a transaction holds its locks until it ends, so when both statements run in one transaction, such as the one a migration tool runs a migration in by default, the validation scan runs with reads and writes blocked. A runner that commits each statement on its own, such as golang-migrate with `x-multi-statement=true`, is not affected. This rule does not report the two statements in one transaction.

See also [PGM013](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm013), [PGM014](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm014).

---

### PGM016 — ADD PRIMARY KEY on existing table without USING INDEX
{: #pgm016}

**Severity**: Major

Detects `ALTER TABLE ... ADD PRIMARY KEY` on an existing table that doesn't use `USING INDEX`. Without `USING INDEX`, PostgreSQL builds a new index under ACCESS EXCLUSIVE lock, even if a matching unique index already exists.

Additionally, even with `USING INDEX`, if any PK columns are nullable, PostgreSQL implicitly runs `SET NOT NULL` under ACCESS EXCLUSIVE lock.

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

`CREATE INDEX CONCURRENTLY` cannot run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere); [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] run_in_transaction` for all of them: while that is true, PGM003 reports Migration 1 even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.

**Fix** when the primary key columns are nullable: `USING INDEX` alone is not enough, as PostgreSQL still runs an implicit `SET NOT NULL` (full table scan under ACCESS EXCLUSIVE). Make columns NOT NULL first using the safe CHECK-constraint pattern from [PGM013](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm013), which adds the CHECK in a migration of its own:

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

Keep the `DROP CONSTRAINT` a statement of its own: PostgreSQL runs every `DROP CONSTRAINT` of an `ALTER TABLE` before its `SET NOT NULL`, whatever the written order, so written into the `SET NOT NULL` statement it brings the scan back.

Then build the unique index and add the primary key in two further migrations, as in the fix above; with the columns NOT NULL, `USING INDEX` runs no implicit `SET NOT NULL`.

The rule checks `USING INDEX` against the schema as the migration's earlier statements leave it, so it also accepts an index built, and columns made NOT NULL, earlier in the same migration. That is a statement about this rule, not advice to put the index build there: `CREATE INDEX CONCURRENTLY` in the same migration only works when that migration does not run in a transaction, and PGM003 reports it when it does.

**Example** (bad, partitioned table):
```sql
ALTER TABLE events ADD CONSTRAINT events_pkey PRIMARY KEY (id, at);
```

On a partitioned table the statement builds an index on every partition. While it does, it holds ACCESS EXCLUSIVE on the partitioned table, which blocks every query that goes through it, and a lock on every partition that blocks writes to it: SHARE up to PostgreSQL 17, ACCESS EXCLUSIVE from PostgreSQL 18, and ACCESS EXCLUSIVE on every version for a partition where a key column is not yet NOT NULL. The fix above does not work there: PostgreSQL rejects both `CREATE INDEX CONCURRENTLY` and `ADD CONSTRAINT ... USING INDEX` on a partitioned table. The rule reports `USING INDEX` on a partitioned table for that reason. Build the constraint partition by partition instead:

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

The parent's index becomes valid when the last partition is attached. `ALTER TABLE ONLY` on a partitioned table is not reported. The key columns must already be NOT NULL on the parent and on every partition, or PostgreSQL rejects Migration 1.

---

### PGM017 — ADD UNIQUE on existing table without USING INDEX
{: #pgm017}

**Severity**: Critical

Detects `ALTER TABLE ... ADD CONSTRAINT ... UNIQUE` on an existing table without `USING INDEX`. Without `USING INDEX`, PostgreSQL builds a new unique index under ACCESS EXCLUSIVE lock. `NOT VALID` does **not** apply to UNIQUE constraints.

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

`CREATE INDEX CONCURRENTLY` cannot run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere); [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] run_in_transaction` for all of them: while that is true, PGM003 reports Migration 1 even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.

The rule checks `USING INDEX` against the schema as the migration's earlier statements leave it, so it also accepts an index built earlier in the same migration. That is a statement about this rule, not advice to put the index build there: `CREATE INDEX CONCURRENTLY` in the same migration only works when that migration does not run in a transaction, and PGM003 reports it when it does.

**Example** (bad, partitioned table):
```sql
ALTER TABLE events ADD CONSTRAINT events_email_key UNIQUE (email, at);
```

On a partitioned table the statement builds an index on every partition. While it does, it holds ACCESS EXCLUSIVE on the partitioned table, which blocks every query that goes through it, and a lock on every partition that blocks writes to it: SHARE up to PostgreSQL 17, ACCESS EXCLUSIVE from PostgreSQL 18. The fix above does not work there: PostgreSQL rejects both `CREATE INDEX CONCURRENTLY` and `ADD CONSTRAINT ... USING INDEX` on a partitioned table. The rule reports `USING INDEX` on a partitioned table for that reason. Build the constraint partition by partition instead:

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

The parent's index becomes valid when the last partition is attached. `ALTER TABLE ONLY` on a partitioned table is not reported.

See also [PGM016](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm016).

---

### PGM018 — CLUSTER on existing table
{: #pgm018}

**Severity**: Critical

Detects a `CLUSTER` statement targeting a table that already exists in the database. `CLUSTER` rewrites the entire table and all its indexes in a new physical order, holding an ACCESS EXCLUSIVE lock for the full duration. Unlike `VACUUM FULL`, there is no online alternative. On large tables this causes complete unavailability for minutes to hours.

**Example**:
```sql
CLUSTER orders USING idx_orders_created_at;
```

**Recommended approach**:
1. Schedule `CLUSTER` during a maintenance window when downtime is acceptable.
2. Consider `pg_repack` or `pg_squeeze` for online table rewrites.
3. For new tables, `CLUSTER` is fine — this rule only fires on existing tables.

---

### PGM019 — ADD EXCLUDE constraint on existing table
{: #pgm019}

**Severity**: Critical

Detects `ALTER TABLE ... ADD CONSTRAINT ... EXCLUDE (...)` on a table that already exists. Adding an EXCLUDE constraint acquires an ACCESS EXCLUSIVE lock and scans all existing rows to verify the exclusion condition. Unlike CHECK and FOREIGN KEY constraints, PostgreSQL does not support `NOT VALID` for EXCLUDE constraints — there is no safe online path.

**Example** (bad):
```sql
ALTER TABLE reservations
  ADD CONSTRAINT excl_overlap
  EXCLUDE USING gist (room WITH =, period WITH &&);
```

**Recommended approach**:
1. Schedule the migration during a maintenance window when downtime is acceptable.
2. For new tables, adding EXCLUDE constraints in `CREATE TABLE` is fine — this rule only fires on existing tables.

---

### PGM020 — DISABLE TRIGGER on table suppresses FK enforcement
{: #pgm020}

**Severity**: Minor

Detects `ALTER TABLE ... DISABLE TRIGGER` (specific name, ALL, or USER) on any table. Fires at MINOR on existing tables and at INFO on all other tables (new or unknown). Since re-enables are not tracked, all tables are flagged to catch cases where triggers may be left disabled.

**Example** (bad):
```sql
ALTER TABLE orders DISABLE TRIGGER ALL;
INSERT INTO orders SELECT * FROM staging;
```

**Still reported** (re-enabled in the same migration): re-enables are not tracked, so the rule reports this migration like the one above. Re-enabling in the same migration does keep the triggers from being left disabled. Once that is checked, acknowledge the finding with a suppression comment:
```sql
-- pgm-lint:suppress PGM020
ALTER TABLE orders DISABLE TRIGGER ALL;
INSERT INTO orders SELECT * FROM staging;
ALTER TABLE orders ENABLE TRIGGER ALL;
```

**Recommended approach**:
1. Avoid disabling triggers in migrations entirely.
2. If you must disable triggers for bulk data loading, ensure the DISABLE and ENABLE are in the same migration and wrapped in a transaction.
3. On tables that are not pre-existing (new or unknown), this rule fires at INFO severity.

---

### PGM021 — VACUUM FULL on existing table
{: #pgm021}

**Severity**: Critical

Detects `VACUUM FULL` targeting an existing table. `VACUUM FULL` rewrites the entire table into a new data file under an ACCESS EXCLUSIVE lock, blocking all reads and writes for the duration. On large tables this means minutes to hours of downtime.

**Example** (flagged):
```sql
VACUUM FULL orders;
```

**Fix** (use an online compaction tool):
```text
pg_repack --table orders --no-superuser-check -d mydb
```

Or schedule during a maintenance window when downtime is acceptable.

---

### PGM022 — Missing CONCURRENTLY on REINDEX
{: #pgm022}

**Severity**: Critical

Detects `REINDEX TABLE`, `REINDEX INDEX`, `REINDEX SCHEMA`, `REINDEX DATABASE`, or `REINDEX SYSTEM` without the `CONCURRENTLY` option. Without `CONCURRENTLY`, `REINDEX` acquires an ACCESS EXCLUSIVE lock on the target table (or parent table for `REINDEX INDEX`), blocking all reads and writes for the duration of the rebuild.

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

The `CONCURRENTLY` option (PostgreSQL 12+) rebuilds the index without holding an exclusive lock for the entire operation. It takes longer but allows normal reads and writes to continue.

`REINDEX ... CONCURRENTLY` cannot run inside a transaction block, so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere); [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] run_in_transaction` for all of them: while that is true, PGM003 reports such a migration even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.

See also [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003).

---

### PGM023 — Multiple ALTER TABLE statements on the same table can be combined
{: #pgm023}

**Severity**: Minor

Detects multiple separate `ALTER TABLE` statements targeting the same table within a single migration file, where all statements operate at the same lock level. Each separate statement acquires and releases the table lock independently, increasing the total lock contention window unnecessarily.

**Example** (bad, two lock acquisitions):
```sql
ALTER TABLE authors ADD COLUMN bio text;
ALTER TABLE authors ADD COLUMN website text;
```

**Fix** (one lock acquisition):
```sql
ALTER TABLE authors
  ADD COLUMN bio text,
  ADD COLUMN website text;
```

Chains are broken by any intervening statement that references the same table (e.g., `CREATE INDEX CONCURRENTLY`). Statements with different lock levels (e.g., `VALIDATE CONSTRAINT` vs `SET NOT NULL`) are tracked independently and do not trigger this rule against each other.

A statement with a `DROP CONSTRAINT` is not combined with an earlier statement that has a `SET NOT NULL` (or PostgreSQL 18's `ADD [CONSTRAINT name] NOT NULL col` without `NOT VALID`). PostgreSQL runs every `DROP CONSTRAINT` of an `ALTER TABLE` before its `SET NOT NULL`, whatever the written order, so in one statement the drop could remove the valid CHECK that lets the `SET NOT NULL` skip its full table scan (see [PGM013](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm013)). The rule does not look at which constraint is dropped. The `DROP CONSTRAINT` statement starts a new chain instead, so later statements can still be combined with it.

**Example** (the `SET DEFAULT` is reported, the `DROP CONSTRAINT` is not):
```sql
ALTER TABLE orders ALTER COLUMN status SET NOT NULL;
-- Not reported: keep the drop out of the SET NOT NULL statement
ALTER TABLE orders DROP CONSTRAINT orders_status_nn;
-- Reported: can be combined with the DROP CONSTRAINT above
ALTER TABLE orders ALTER COLUMN status SET DEFAULT 'new';
```

A `DROP CONSTRAINT` written before the `SET NOT NULL` is reported as usual: the drop runs first either way, so combining the two changes nothing.

`ATTACH PARTITION` and `DETACH PARTITION` are never reported by this rule. PostgreSQL's grammar makes `partition_cmd` occupy the entire `ALTER TABLE` statement, so these actions can never be combined with anything else, and "combine them" is not applicable advice for this pair.

Tables created within the same set of changed files are exempt — lock contention for brand-new tables is harmless.

---

### PGM024 — DROP TABLE or CREATE TABLE PARTITION OF locks the parent partitioned table
{: #pgm024}

**Severity**: Critical

Detects two statement shapes that both take ACCESS EXCLUSIVE on a pre-existing partitioned parent table: dropping a live partition child with `DROP TABLE`, and creating a new child directly with `CREATE TABLE ... PARTITION OF`. Both lock the parent, not just the child, and hold that lock until commit — blocking every reader and writer routed through the parent, and therefore every sibling partition, for the duration. A reader or writer already holding the parent does not make either statement fail outright: it queues behind them, and a merely queued lock request already blocks new readers the current holder would have allowed. `DROP TABLE` additionally destroys the child's data irreversibly and has no `CONCURRENTLY` variant at all.

For `DROP TABLE`, the safe alternative is `DETACH PARTITION ... CONCURRENTLY` (PostgreSQL 14+) in a migration of its own, then dropping the now-standalone table in a later one. See [PGM004](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm004).

For `CREATE TABLE ... PARTITION OF`, there is no `CONCURRENTLY` form. Instead, create the table standalone and `ATTACH PARTITION` it: `ATTACH` takes only `SHARE UPDATE EXCLUSIVE` on the parent, plus a brief `ACCESS EXCLUSIVE` on the new table itself, which nothing is using yet and so is uncontended. See PGM005 for the `CHECK` constraint that lets the attach skip a full scan of the child.

The rule does not fire when the same migration also drops the parent, whether by name, along with a partitioned table above it, or with `DROP SCHEMA ... CASCADE`: reads and writes routed through the parent fail once the migration has run, so detaching the partition first would protect none of them. [PGM201](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm201) still reports each `DROP TABLE`.

Both fixes below assume the parent has no `DEFAULT` partition, which the linter does not track. PostgreSQL's documentation says that `DETACH PARTITION ... CONCURRENTLY` is not allowed while the partitioned table has a default partition. With one, the detach has to be the plain form, which takes ACCESS EXCLUSIVE on the parent: give it a short migration of its own so that the lock is held as briefly as possible. [PGM004](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm004) reports that plain detach all the same. The documentation also says that `ATTACH PARTITION` takes ACCESS EXCLUSIVE on the default partition, and scans it for rows that belong in the new partition unless a `CHECK` constraint on the default partition already excludes the new partition's bounds.

When one transaction locks several parents this way, [PGM026](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm026) reports that as well: each parent stays locked while the transaction waits for the next.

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

`DETACH PARTITION ... CONCURRENTLY` cannot run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere); [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] run_in_transaction` for all of them: while that is true, PGM003 reports Migration 1 even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that. Run the drop only once the detach has finished: an interrupted detach leaves the partition pending detach, where `DROP TABLE` still takes ACCESS EXCLUSIVE on the parent (see [PGM004](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm004)).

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

### PGM025 — DROP COLUMN silently removes EXCLUDE constraint
{: #pgm025}

**Severity**: Minor

Detects `ALTER TABLE ... DROP COLUMN` where the dropped column participates in an EXCLUDE constraint. PostgreSQL automatically drops the whole EXCLUDE constraint, silently removing the exclusion guarantee.

**Example** (bad):
```sql
-- Table has EXCLUDE USING gist (room WITH =, period WITH &&)
ALTER TABLE bookings DROP COLUMN room;
-- The EXCLUDE constraint is silently removed.
```

**Fix**: Verify that the exclusion guarantee is no longer needed before dropping the column.

When the column appears only inside an expression element of the constraint, such as `EXCLUDE USING btree (lower(email) WITH =)`, PostgreSQL does not drop the constraint: it rejects the `DROP COLUMN` unless it says `CASCADE`. The rule still reports that statement as a silent removal.

See also [PGM010](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm010), [PGM011](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm011), [PGM012](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm012).

---

### PGM026 — One transaction locks several partitioned parent tables
{: #pgm026}

**Severity**: Critical

Detects one transaction that takes ACCESS EXCLUSIVE on two or more partitioned parent tables that existed before the change. `DROP TABLE` of a partition and `CREATE TABLE ... PARTITION OF` each lock the partition's parent ([PGM024](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm024)), as does a plain `ALTER TABLE ... DETACH PARTITION` ([PGM004](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm004)), and a transaction holds every lock it takes until it ends. Once the transaction has locked the first parent, reads and writes routed through it wait, and they go on waiting while the transaction queues for the next parent's lock behind the traffic already running there. Each further parent adds its wait to the time the earlier ones stay blocked. If one of those locks cannot be taken, because a `lock_timeout` expires or the transaction deadlocks with application traffic that touches two of the parents, the transaction aborts: the work on every parent rolls back, after the earlier parents were blocked for nothing.

The rule looks at each transaction of the migration on its own: the whole file when the migration tool runs it in a transaction, a `BEGIN ... COMMIT` block, or one statement outside a transaction block. A `COMMIT` in a file the tool runs in a transaction ends the tool's transaction, and the statements after it run in a new one, which the rule counts on its own. `DROP TABLE a, b` is one statement, and so one transaction, that locks the parents of both `a` and `b`: it holds the lock on `a`'s parent while it waits for `b`'s. The rule fires once per transaction that locks two or more parents, at the first statement that locks one, and names them all. golang-migrate's default mode runs a file of several statements as one implicit transaction, which `run_in_transaction = true` models; with `false`, the rule counts each statement on its own and misses two parents locked in such a file.

`ATTACH PARTITION` and `DETACH PARTITION ... CONCURRENTLY` do not count. They take only SHARE UPDATE EXCLUSIVE on the parent, which lets reads and writes go on, and `DETACH ... CONCURRENTLY` cannot run inside a transaction block at all. Dropping a partition that the migration detached earlier locks no parent either, as the table is no longer a partition, but a plain `DETACH` before the drop has already locked the parent and counts. A parent created in the same change does not count, as nothing uses it yet. Nor does a parent the migration itself drops, in any of its transactions: reads and writes routed through it fail once the migration has run, whichever statement locked it first.

PGM024 flags the same `DROP TABLE` and `CREATE TABLE ... PARTITION OF` statements (one finding per parent in the unit), and PGM004 each plain `DETACH PARTITION`: they say that each parent gets locked, this rule that one transaction holds several of those locks at once. Their fixes (detach the partition concurrently, then drop it; create the new table standalone, then attach it) avoid the ACCESS EXCLUSIVE lock and so clear this rule as well. Where the ACCESS EXCLUSIVE locks are acceptable, change one parent per transaction, so that each lock is held only for that parent's own work. A separate migration per parent is the safest way to get there. A `COMMIT` inside a migration the tool runs in a transaction does split it, but if a statement after the `COMMIT` fails, the migration is left half applied.

**Example** (bad):
```sql
BEGIN;
DROP TABLE measurements_2023;
CREATE TABLE readings_2026 PARTITION OF readings
    FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
COMMIT;
```

**Fix** where the ACCESS EXCLUSIVE locks are acceptable: one migration per parent:
```sql
-- Migration 1: locks measurements only
DROP TABLE measurements_2023;
```

```sql
-- Migration 2: locks readings only
CREATE TABLE readings_2026 PARTITION OF readings
    FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
```

[PGM024](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm024) still reports both statements, as each one locks its parent. Its fixes clear both rules.

---

### PGM027 — Statement fails against the schema from earlier migrations
{: #pgm027}

**Severity**: Major

Detects a statement that PostgreSQL will reject, given the schema built from the earlier migrations and the earlier statements of the same migration. The deploy breaks at that statement. Inside a transaction the whole migration rolls back; outside one, the statements before it stay applied and the migration is left half-done, so a rerun starts from a state nobody planned for.

Each statement is checked against the schema as it stands just before it, so a name freed or taken earlier in the same migration counts. The rule fires only on positive evidence: an object the migration history does not show may exist outside it, so a missing table, index or constraint is never reported.

The statements after a rejected one are still checked, by this rule and by the others, as if the migration went on past it, in or out of a transaction. Once the failing statement is fixed and the migration runs again, they run too, so their findings still apply.

Temporary tables and their indexes live in a schema of their own and are gone when the migration ends, so a name one of them has is free for permanent tables and indexes, and for the temporary tables of later migrations. A table made with `CREATE TEMPORARY TABLE ... AS` or `SELECT ... INTO TEMPORARY` is not recognised as temporary yet: an index on it that reuses the name of a permanent table or index is reported though PostgreSQL accepts it.

Down migrations (`.down.sql`, `_down.sql`) are not checked. This dates from when a down file was linted against the schema at its place in the filename order, which for a go-migrate `000001_create_users.down.sql` is the schema before its up migration ran. A down migration is now linted against the schema right after its up migration, and checking it is planned as the last step of [#328](https://github.com/robert-sjoblom/pg-migration-lint/issues/328). The rules that leave a statement this rule reports to it (listed below) report a down migration's statements as usual.

It currently detects:

- `ADD PRIMARY KEY` or `ADD UNIQUE ... USING INDEX idx` where `idx` belongs to another table. PostgreSQL looks the index up in the altered table's schema and requires it to be one of that table's indexes.
- Renaming a table, index or constraint onto a name that is taken. A table or index needs the name free among the schema's tables and indexes. A constraint needs it free among its table's constraints. Renaming a PRIMARY KEY, UNIQUE or EXCLUDE constraint renames its index too, and the other way round, so those need both.
- `DROP INDEX` of the index behind a PRIMARY KEY or UNIQUE constraint. PostgreSQL refuses with or without `CONCURRENTLY`, `IF EXISTS` or `CASCADE`; the constraint has to be dropped instead.
- `CREATE INDEX idx`, with or without `CONCURRENTLY`, where a table or index in the indexed table's schema already has the name `idx`, the index behind a PRIMARY KEY, UNIQUE or EXCLUDE constraint included. Index names share one namespace with tables, so PostgreSQL fails the statement and builds nothing. An unnamed `CREATE INDEX` gets a generated name that is free, and `CREATE INDEX IF NOT EXISTS` skips the statement instead of failing, so neither is reported. Sequences, views and the indexes PostgreSQL creates on partitions take names too, but the schema built from the migration history does not track them, so a clash with one of those goes unreported. The other way round, a drop or rename that the schema misses, such as `ALTER TABLE` used to rename an index or a `DROP INDEX` inside a `DO` block or a statement the parser cannot read, leaves the old name looking taken, so a later `CREATE INDEX` reusing it is reported though it succeeds.

**Example** (bad):
```sql
-- V001
CREATE TABLE customers (id bigint PRIMARY KEY, email text, created_at timestamptz);
CREATE UNIQUE INDEX customers_email_idx ON customers (email);
CREATE INDEX idx_created_at ON customers (created_at);
CREATE TABLE orders (id bigint PRIMARY KEY, email text, created_at timestamptz);
CREATE TABLE archive (id bigint PRIMARY KEY);

-- V002: each statement fails
ALTER TABLE orders ADD CONSTRAINT orders_email_key UNIQUE USING INDEX customers_email_idx;
ALTER TABLE archive RENAME TO orders;
DROP INDEX orders_pkey;
CREATE INDEX idx_created_at ON orders (created_at);
```

**Fix**: build the index on the table the constraint is for, pick a free name (or drop or rename the object that holds it first), and remove a constraint's index with `ALTER TABLE ... DROP CONSTRAINT`:
```sql
-- Migration 1, outside a transaction: build the unique index on orders
CREATE UNIQUE INDEX CONCURRENTLY orders_email_idx ON orders (email);
```

```sql
-- Migration 2, outside a transaction: build the other index under a free name
CREATE INDEX CONCURRENTLY orders_created_at_idx ON orders (created_at);
```

```sql
-- Migration 3: the statements that need no CONCURRENTLY
ALTER TABLE orders ADD CONSTRAINT orders_email_key UNIQUE USING INDEX orders_email_idx;
ALTER TABLE archive RENAME TO orders_archive;
ALTER TABLE orders DROP CONSTRAINT orders_pkey;
```

`CREATE INDEX CONCURRENTLY` cannot run inside a transaction block (SQLSTATE 25001), so each one gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere); [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] run_in_transaction` for all of them: while that is true, PGM003 reports Migrations 1 and 2 even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.

While this rule is enabled, a statement it reports is not reported by [PGM002](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm002), [PGM016](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm016), [PGM017](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm017), [PGM107](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm107), [PGM401](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm401), [PGM402](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm402), [PGM501](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm501) or [PGM504](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm504), since it never takes effect, nor a `DROP INDEX CONCURRENTLY` by [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003), as its fix needs no `CONCURRENTLY`. Disabling this rule in the configuration, for example because it reports a statement that PostgreSQL in fact accepts, makes those rules judge the statement as they would one PostgreSQL accepts, which may mean no finding: PGM016, PGM017 and PGM107 then judge another table's index named in `USING INDEX` as if it were the altered table's own. Suppressing a finding of this rule with a `pgm-lint:suppress` or `pgm-lint:suppress-file` comment does not have that effect: suppression comments are applied after every rule has run, so those rules still skip the statement. Disabling this rule does not change the schema the linter builds from the migrations either: a `CREATE INDEX` onto a taken name still builds no index there, so [PGM508](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm508) does not report it, and [PGM501](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm501) does not count it as covering a foreign key; a `DROP INDEX` of only a constraint's index still drops nothing there, so PGM501 does not report a foreign key it would leave without a covering index.

A `CREATE INDEX` onto a taken name is still reported by [PGM001](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm001) on an existing table, and by [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) with `CONCURRENTLY` inside a transaction: once it has a free name, it still needs `CONCURRENTLY` on an existing table, and `CONCURRENTLY` still cannot run inside a transaction.

---

## 1xx — Type Anti-pattern Rules

These rules flag column types that should be avoided per the PostgreSQL wiki's ["Don't Do This"](https://wiki.postgresql.org/wiki/Don't_Do_This) recommendations.

### PGM101 — Column uses timestamp without time zone
{: #pgm101}

**Severity**: Minor

Detects columns declared as `timestamp` (which PostgreSQL interprets as `timestamp without time zone`). This type stores no timezone context, making values ambiguous across environments.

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

Detects timestamp columns with precision 0. Precision 0 causes **rounding**, not truncation — a value of `'23:59:59.9'` rounds to the next day.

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

Detects columns declared as `money`. The `money` type formats output according to the `lc_monetary` locale setting, making it unreliable across environments and causing data corruption when moving data between servers.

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

Detects columns declared as `serial`, `bigserial`, or `smallserial`. Since PostgreSQL 10, identity columns (`GENERATED ALWAYS AS IDENTITY`) provide the same auto-incrementing behavior with tighter ownership, better permission handling, and SQL standard compliance.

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

Detects primary key columns that use `integer` (`int4`) or `smallint` (`int2`) instead of `bigint` (`int8`). High-write tables routinely exhaust the ~2.1 billion (`integer`) or ~32 000 (`smallint`) limit. Migrating to `bigint` later requires an ACCESS EXCLUSIVE lock and full table rewrite.

**Example** (flagged):
```sql
CREATE TABLE orders (id integer PRIMARY KEY);
```

**Fix**:
```sql
CREATE TABLE orders (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY
);
```

`ALTER TABLE ... ADD PRIMARY KEY` reads the column types as they stand just before the statement, so a column added or retyped earlier in the same migration counts with its new type.

---

### PGM108 — Column uses varchar(n) instead of text
{: #pgm108}

**Severity**: Info

Detects columns declared as `varchar(n)` or `character varying(n)`. In PostgreSQL, `varchar(n)` has zero performance benefit over `text` — they share identical `varlena` storage. The length constraint adds an artificial limit that may require future schema changes.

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

Detects columns declared as `real` (`float4`), `double precision` (`float8`), or `float`. IEEE 754 floating-point types suffer from precision issues — for example, `0.1 + 0.2 ≠ 0.3`. For money, quantities, measurements, or any domain where exact decimal values matter, `numeric`/`decimal` is the correct choice.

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

Detects `DROP TABLE` targeting a pre-existing table. All data in the table is permanently lost, and any queries, views, foreign keys, or application code referencing it will break.

**Table outside any partitioned hierarchy: not a downtime risk**: the DDL itself is instant. PostgreSQL does not scan the table or hold an extended lock, so the risk is data loss, not downtime.

**Table inside a partitioned hierarchy: this IS a downtime risk**: `DROP TABLE child` takes ACCESS EXCLUSIVE on the **parent** partitioned table, not just on the child, and holds it until the transaction commits.

- A reader or writer holding the parent does not make the drop fail outright: the drop waits for ACCESS EXCLUSIVE on the parent. With a migration-grade `lock_timeout` that wait ends as SQLSTATE `55P03` and the transaction rolls back; without one it waits for as long as the traffic holds the parent.
- While the drop is queued, its pending ACCESS EXCLUSIVE already blocks new readers that the current lock holder would have let through, so an unbounded wait stalls the whole parent table.
- One transaction holds ACCESS EXCLUSIVE on every parent it has touched until `COMMIT`, so a single lock it cannot get discards all the work the migration had already done.
- Traffic aimed straight at a sibling partition does **not** block the drop. It is traffic routed through the parent that does, so an idle-looking partition is no evidence that the drop is safe.

**Example**:
```sql
DROP TABLE orders;
```

**Recommended approach**:
1. Ensure no application code, views, or foreign keys reference the table.
2. Consider renaming the table first and waiting before dropping.
3. Take a backup of the table data if it may be needed later.
4. If the table is a partition, `DETACH PARTITION ... CONCURRENTLY` first, then `DROP` the now-standalone table.

`DETACH PARTITION ... CONCURRENTLY` cannot run inside a transaction block, and it still waits for traffic on the parent — it can fail with `55P03` too. An interrupted detach leaves the partition pending detach, where `DROP TABLE` still takes ACCESS EXCLUSIVE on the parent. See also [PGM004](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm004).

---

### PGM202 — DROP TABLE CASCADE on existing table
{: #pgm202}

**Severity**: Major

Detects `DROP TABLE ... CASCADE` targeting a pre-existing table. `CASCADE` silently drops all dependent objects — foreign keys, views, triggers, and rules — that reference the dropped table. The developer may not be aware of all dependencies, leading to unexpected breakage.

A plain `DROP TABLE` (without `CASCADE`) would fail if dependencies exist, which is a safer default. `CASCADE` bypasses that safety net.

**Example**:
```sql
DROP TABLE customers CASCADE;
-- If 'orders' has a FK referencing 'customers', CASCADE silently drops that FK.
```

**Recommended approach**:
1. Identify all dependent objects before dropping.
2. Explicitly drop or alter dependencies in separate migration steps.
3. Use plain `DROP TABLE` (without `CASCADE`) so PostgreSQL will error if unexpected dependencies remain.

---

### PGM203 — TRUNCATE TABLE on existing table
{: #pgm203}

**Severity**: Minor

Detects `TRUNCATE TABLE` targeting a pre-existing table. Unlike `DELETE`, `TRUNCATE` does not fire `ON DELETE` triggers, does not log individual row deletions, and cannot be filtered with a `WHERE` clause. The operation is irreversible once committed.

**Example**:
```sql
TRUNCATE TABLE audit_trail;
```

**Recommended approach**:
1. Ensure the data is truly disposable or has been backed up.
2. Consider whether `ON DELETE` triggers need to fire — if so, use `DELETE`.
3. If truncating for a schema migration, document the intent clearly.

---

### PGM204 — TRUNCATE TABLE CASCADE on existing table
{: #pgm204}

**Severity**: Major

Detects `TRUNCATE TABLE ... CASCADE` targeting a pre-existing table. `CASCADE` silently extends the truncation to all tables that have foreign key references to the truncated table, and recursively to their dependents. The developer may not be aware of the full cascade chain, leading to unexpected data loss across multiple tables.

A plain `TRUNCATE` (without `CASCADE`) would fail if FK dependencies exist, which is a safer default.

**Example**:
```sql
TRUNCATE TABLE customers CASCADE;
-- If 'orders' has a FK referencing 'customers', CASCADE silently truncates 'orders' as well.
```

**Recommended approach**:
1. Identify all dependent tables before truncating.
2. Explicitly truncate each table in the correct order.
3. Use plain `TRUNCATE` (without `CASCADE`) so PostgreSQL will error if unexpected dependencies remain.

---

### PGM205 — DROP SCHEMA CASCADE
{: #pgm205}

**Severity**: Critical

Detects `DROP SCHEMA ... CASCADE`. This is the most destructive single DDL statement in PostgreSQL — it silently drops every object in the schema: tables, views, sequences, functions, types, and indexes.

Unlike `DROP TABLE CASCADE` (which only removes objects that depend on one table), `DROP SCHEMA CASCADE` destroys the entire namespace and everything in it.

**Example**:
```sql
DROP SCHEMA myschema CASCADE;
-- Silently drops every table, view, function, sequence, and type in 'myschema'.
```

**Recommended approach**:
1. Enumerate all objects in the schema before dropping.
2. Explicitly drop or migrate each object in separate migration steps.
3. Use plain `DROP SCHEMA` (without `CASCADE`) so PostgreSQL will error if the schema is non-empty.

---

## 3xx — DML in Migration Rules

### PGM301 — INSERT INTO existing table in migration
{: #pgm301}

**Severity**: Info

Detects `INSERT INTO` targeting a table that already exists in the database (not created in the same migration file). While seed data and lookup table population are valid use cases, they deserve review because large inserts can cause lock contention, WAL pressure, and timeouts.

**Example** (flagged):
```sql
INSERT INTO config (key, value) VALUES ('feature_x', 'enabled');
```

Not flagged when inserting into a table created in the same migration file.

---

### PGM302 — UPDATE on existing table in migration
{: #pgm302}

**Severity**: Minor

Detects `UPDATE` targeting a table that already exists in the database. On large tables, updates hold row locks for the full statement duration, generate WAL (spiking replication lag), and may time out under migration tool limits.

**Example** (flagged):
```sql
UPDATE orders SET status = 'pending' WHERE status IS NULL;
```

**Recommended approach**:
1. Verify the row count is bounded (small lookup table = fine).
2. For large tables, batch the update in chunks.
3. Consider running the update outside the migration transaction.

---

### PGM303 — DELETE FROM existing table in migration
{: #pgm303}

**Severity**: Minor

Detects `DELETE FROM` targeting a table that already exists in the database. On large tables, deletes hold row locks, generate WAL, fire `ON DELETE` triggers, and produce dead tuples until autovacuum runs.

**Example** (flagged):
```sql
DELETE FROM audit_log WHERE created_at < '2020-01-01';
```

**Recommended approach**:
1. Verify the row count is bounded.
2. For large deletes, batch in chunks.
3. If no triggers need to fire, consider `TRUNCATE` instead.

---

## 4xx — Idempotency Guard Rules

### PGM401 — Missing IF EXISTS on DROP TABLE / DROP INDEX
{: #pgm401}

**Severity**: Minor · **Opt-in** (off by default)

Detects `DROP TABLE` or `DROP INDEX` without the `IF EXISTS` clause. Without `IF EXISTS`, the statement fails if the object does not exist, causing hard failures in migration pipelines that may be re-run.

This rule is opt-in: it is off by default. To turn it on, list it in the configuration file under `[rules]`, as in `enabled = ["PGM401"]`.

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

The index of an existing table is dropped with `CONCURRENTLY` as well, or [PGM002](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm002) reports the statement. `DROP INDEX CONCURRENTLY` cannot run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere); [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] run_in_transaction` for all of them: while that is true, PGM003 reports such a migration even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.

While [PGM027](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm027) is enabled, it does not fire on a `DROP INDEX` that names the index behind a PRIMARY KEY or UNIQUE constraint. PostgreSQL rejects it with or without `IF EXISTS`, and PGM027 reports it.

---

### PGM402 — Missing IF NOT EXISTS on CREATE TABLE / CREATE INDEX
{: #pgm402}

**Severity**: Minor · **Opt-in** (off by default)

Detects `CREATE TABLE` or `CREATE INDEX` without the `IF NOT EXISTS` clause. Without `IF NOT EXISTS`, the statement fails if the object already exists, causing hard failures in migration pipelines that may be re-run.

This rule is opt-in: it is off by default. To turn it on, list it in the configuration file under `[rules]`, as in `enabled = ["PGM402"]`.

An unnamed `CREATE INDEX` is not reported. PostgreSQL gives it a generated name that is free in the schema, so it cannot fail on an existing index, and `IF NOT EXISTS` requires a name.

Nor, while [PGM027](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm027) is enabled, is a `CREATE INDEX` whose name a table or index in the schema already has. PostgreSQL rejects it, and `IF NOT EXISTS` would only turn that into a silent no-op that builds no index; PGM027 reports it.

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

Detects `CREATE TABLE IF NOT EXISTS` targeting a table that already exists in the migration history. `IF NOT EXISTS` makes the statement a silent no-op — if the column definitions differ from the actual table state, the migration author may believe the table has the shape described in this statement, when in reality PostgreSQL ignores it entirely.

This rule is opt-in: it is off by default. To turn it on, list it in the configuration file under `[rules]`, as in `enabled = ["PGM403"]`.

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

**Fix**: Remove the redundant `CREATE TABLE IF NOT EXISTS`. If the intent is to add columns, use `ALTER TABLE ... ADD COLUMN` instead.

---

## 5xx — Schema Design Rules

### PGM501 — Foreign key without covering index on referencing columns
{: #pgm501}

**Severity**: Major

Detects foreign key constraints where the referencing table has no usable index containing any of the FK columns. Without such an index, any query joining or filtering on those columns forces a sequential scan on the referencing table — and so does a referential integrity check when a referenced row is deleted or its key columns are updated.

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

The index comes first, so the foreign key is covered from the migration that adds it. On an existing table the index is built with `CONCURRENTLY` ([PGM001](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm001)), and the foreign key is added `NOT VALID` and validated in a later migration ([PGM014](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm014)). `CREATE INDEX CONCURRENTLY` cannot run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere); [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] run_in_transaction` for all of them: while that is true, PGM003 reports Migration 1 even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.

**Dropping the covering index**: the rule also fires when a migration removes the last usable index covering a foreign key that already exists and stays. That happens with `DROP INDEX` (with or without `CONCURRENTLY`), with `ALTER TABLE ... DROP CONSTRAINT` of a PRIMARY KEY or UNIQUE constraint, whose index goes with it, and with `ALTER TABLE ... DROP COLUMN` of any column of the index, even one the foreign key does not use. A partition's foreign key covered by its parent's index loses that coverage when the parent's index is dropped. Each statement is checked against the schema as it stands just before it, so an index renamed earlier in the same migration is found under its new name: with `ALTER INDEX ... RENAME TO`, with `ALTER TABLE ... RENAME CONSTRAINT` of its PRIMARY KEY or UNIQUE constraint, or with `ADD CONSTRAINT ... USING INDEX`, which gives it the constraint's name. So is an index the migration created.

**Example** (bad, dropping the covering index):
```sql
-- order_items has FOREIGN KEY (order_id) REFERENCES orders(id),
-- covered only by idx_order_items_order_id.
DROP INDEX CONCURRENTLY idx_order_items_order_id;
```

It does not fire when the same file drops the foreign key too, when another usable index still covers it once the file is done, one the file creates included, when the foreign key had no covering index before the file, as with a temporary index the file creates and drops again, or when the same file adds the foreign key, which the first check already reports once. Nor, while [PGM027](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm027) is enabled, does it fire on a statement PostgreSQL rejects, such as a `DROP INDEX` that also names the index behind a PRIMARY KEY or UNIQUE constraint: nothing is dropped, and PGM027 reports it. When several statements in a file drop covering indexes of one foreign key, the finding goes to the statement that leaves the key without a covering index, or to the last such statement when the file covers the key again in between.

**Known limitation**: the schema built from the migration history does not record the index PostgreSQL gives each partition for an index on its partitioned parent, so a partition's foreign key counts as covered through the parent's index instead. After `ALTER TABLE ... DETACH PARTITION`, the rule no longer counts the parent's index for the detached table, though PostgreSQL leaves the table its own copy of it. So the rule does not report the detach, nor a drop that leaves the foreign key covered through the parent until a later `DETACH PARTITION` in the same file. Once a partition is detached, dropping its own covering index is reported even when the copy of the parent's index still covers the foreign key.

**Column matching**: FK columns `(a, b)` count as covered by any usable index that contains at least one of `a` or `b`, in any position: `(a, b)`, `(b, a)`, `(a)` and `(c, b)` all count. An index that leads with an FK column avoids the sequential scan even when it holds only some of the FK columns, as `(a)` does: PostgreSQL uses it for the column it has and filters on the rest, though an index on all the FK columns performs better (`verify/tests/fk/pgm501_fk_seqscan_without_index.sql`). An index that holds the FK columns only after another column, such as `(c, b)`, counts too, though it often does not avoid the scan; see the known limitation below. The check uses the catalog state after the entire file is processed, so creating the index later in the same file avoids a false positive. A `CREATE INDEX` whose name a table or index in the schema already has creates nothing, as PostgreSQL rejects it ([PGM027](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm027)), so it does not count.

**Known limitation**: the rule accepts an index that holds the FK columns only in a non-leading position, and stays silent where PostgreSQL still reads the whole table. Measured on PostgreSQL 14 to 19 in `verify/tests/fk/pgm501_fk_nonleading_index_column.sql`, for a foreign key on `b` whose only index is `(c, b)`, and for one on `(a, b)` whose only index is `(c, a, b)`:

- On PostgreSQL 14 to 17, deleting a referenced row or updating its key sequentially scans the referencing table, whatever `c` holds. So does a query filtering on the FK columns.
- From PostgreSQL 18, a B-tree skip scan serves the lookup when `c` has few distinct values (3 in the measurement). When `c` is different in every row, PostgreSQL 18 and 19 still scan the table sequentially.
- When the rows are wide, so that the index is much smaller than the table, every version reads the whole index instead of the table. The plan shows an Index Scan, but the work still grows with the table.

A bridge table is the common case. With only its primary key `(x_id, y_id)`, neither foreign key of `xy` is reported, though only the one on `x_id` leads an index. Deleting a row of `y` scans all of `xy`: always on PostgreSQL 14 to 17, and from 18 unless `x_id` has few distinct values.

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

**Known limitation**: an FK whose only indexed column is low-cardinality (e.g. 10 distinct values over 1M rows) produces no warning, even though the check still degrades to a Bitmap Heap Scan touching a large fraction of the table. Index shape alone can't tell a selective index from an unselective one — the catalog has no column statistics, and requiring the index to also be UNIQUE would not help, since the false-negative case is not unique in the referencing table either.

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

Temporary tables are excluded. When [PGM503](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm503) fires (UNIQUE NOT NULL substitute detected), PGM502 does not fire for the same table.

---

### PGM503 — UNIQUE NOT NULL used instead of PRIMARY KEY
{: #pgm503}

**Severity**: Info

Detects tables that have no primary key but have at least one UNIQUE constraint where all constituent columns are NOT NULL. This is functionally equivalent to a PK but less conventional.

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

When PGM503 fires, [PGM502](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm502) does not fire for the same table.

---

### PGM504 — RENAME TABLE on existing table
{: #pgm504}

**Severity**: Info

Detects `ALTER TABLE ... RENAME TO` on a pre-existing table. Renaming breaks all queries, views, and functions referencing the old name. The rename itself is instant DDL (metadata-only), but downstream breakage can be severe.

**Example** (bad):
```sql
ALTER TABLE orders RENAME TO orders_archive;
-- All queries referencing 'orders' will fail.
```

**Still reported** (backward-compatible, a view takes the old name): the linter does not track views, so the rule reports the rename all the same. Once everything that used the old name is known to work through the view, acknowledge the finding with a suppression comment:
```sql
-- pgm-lint:suppress PGM504
ALTER TABLE orders RENAME TO orders_v2;
CREATE VIEW orders AS SELECT * FROM orders_v2;
```

Does not fire when a replacement table with the old name is created in the same migration unit (safe swap pattern).

---

### PGM505 — RENAME COLUMN on existing table
{: #pgm505}

**Severity**: Info

Detects `ALTER TABLE ... RENAME COLUMN` on a pre-existing table. A column rename silently invalidates all queries, views, and application code referencing the old name.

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

### PGM507 — DROP NOT NULL on existing table allows NULL values
{: #pgm507}

**Severity**: Info

Detects `ALTER TABLE ... ALTER COLUMN ... DROP NOT NULL` on tables that already exist. Dropping the NOT NULL constraint silently allows NULL values where application code may assume non-NULL.

**Example** (flagged):
```sql
ALTER TABLE orders ALTER COLUMN status DROP NOT NULL;
```

**Why it matters**:
- Aggregations behave differently with NULLs (`COUNT(col)` skips NULLs, `SUM` returns NULL if any input is NULL).
- Joins on nullable columns use NULL-unsafe equality (`NULL != NULL`).
- Application code that doesn't check for NULL may fail or produce incorrect results.

**Recommended approach**:
1. Verify that all application code paths handle NULLs in the column.
2. Update aggregations and joins that assume non-NULL.
3. Consider a CHECK constraint if only certain rows should allow NULL.

---

### PGM508 — Duplicate or redundant index detected (prefix of another index)
{: #pgm508}

**Severity**: Info

Detects `CREATE INDEX` where the new index's columns are an exact duplicate or a leading prefix of another index on the same table. Redundant indexes waste disk space, slow writes, and add vacuum overhead.

**Example** (flagged):
```sql
-- Existing index: CREATE INDEX idx_orders_cust ON orders (customer_id);
CREATE INDEX idx_orders_cust_dup ON orders (customer_id);
-- Exact duplicate of idx_orders_cust.

CREATE INDEX idx_orders_cust_short ON orders (customer_id);
-- Redundant: idx_orders_cust_date ON (customer_id, created_at) covers this prefix.
```

**Why it matters**:
- Every INSERT, UPDATE, and DELETE must maintain all indexes on the table.
- Redundant indexes double the I/O cost for no query benefit.
- A btree index on `(a, b)` already serves lookups on `(a)` alone.

**Does NOT fire when**:
- The shorter index is UNIQUE (it enforces a constraint the longer one doesn't).
- Either index is partial (has a WHERE clause).
- Either index has expression entries.
- The indexes use different access methods (btree vs GIN vs ...).
- The new index's name is already taken by a relation in the table's schema, an index or a table alike. PostgreSQL creates nothing: it skips a `CREATE INDEX IF NOT EXISTS` with a notice and rejects any other, which [PGM027](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm027) reports. An unnamed index never has a taken name: when its generated name (`{table}_{columns}_idx`) is taken, PostgreSQL adds a numeric suffix (`orders_customer_id_idx1`), and the finding uses that name.
- A later statement of the file adds a constraint of the new index's name to the table, so the linter cannot tell which of the two indexes the statement created. PostgreSQL rejects that later statement.

**Fix**: leave the redundant index out of the migration. When it is already deployed, drop it in a migration of its own, outside a transaction:
```sql
DROP INDEX CONCURRENTLY idx_orders_cust_short;
```

`DROP INDEX CONCURRENTLY` cannot run inside a transaction block (SQLSTATE 25001), so it gets a migration of its own that runs outside one (`runInTransaction="false"` for Liquibase, the equivalent setting elsewhere); [PGM003](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm003) reports it otherwise. For plain SQL files the linter reads no per-file setting, only `[migrations] run_in_transaction` for all of them: while that is true, PGM003 reports such a migration even when the tool runs it outside a transaction, and `-- pgm-lint:suppress-file PGM003` in the file silences that.

---

### PGM509 — Mixed-case identifier or reserved word requires double-quoting
{: #pgm509}

**Severity**: Info

Detects table and column names that require perpetual double-quoting — either because they contain uppercase characters or because they match a PostgreSQL reserved word.

**Example** (flagged):
```sql
CREATE TABLE "User" ("Id" bigint PRIMARY KEY, "order" text);
-- Every query must now use: SELECT "Id", "order" FROM "User";
```

**Why it matters**:
- Every query must use the exact case and double-quotes — forgetting them silently references a different (lowercased) identifier.
- IDE autocompletion and ORMs may generate incorrect SQL.
- `pg_dump` output becomes harder to read and modify.

**Does NOT fire when**:
- The identifier is all-lowercase and not a PostgreSQL reserved word.
- The identifier is a schema name or index name (only table and column names are checked).

**Fix**: Use a lowercase, non-reserved name:
```sql
CREATE TABLE users (id bigint PRIMARY KEY, order_status text);
```

---

## 9xx — Meta-behavior Rules

### PGM901 — Down migration severity cap
{: #pgm901}

**Severity**: Info

Not a standalone lint rule. When a migration file is identified as a down migration, all findings from other rules are capped to INFO severity. Down migrations are informational only — they represent the undo path and are not expected to follow the same safety rules as forward migrations.

A down migration never changes the schema that later migrations are linted against, as it undoes a migration rather than following it. It is linted against the schema right after its up migration, the file in the same directory with the matching name: `X.up.sql` or `X.sql` for `X.down.sql`, and `X_up.sql` or `X.sql` for `X_down.sql`. Where the down file sorts does not matter: a go-migrate `.down.sql` sorts before its own `.up.sql` and is still linted after it.

A down migration with no up migration is linted against the schema at its place in the filename order, and linting it prints a warning to stderr.

Detection is by filename suffix: the stem (filename minus `.sql` extension) must end with `.down` or `_down`. Examples:
- `000001_create_users.down.sql` — detected (go-migrate convention)
- `V001__create_users_down.sql` — detected (underscore convention)
- `downtown_orders.sql` — **not** detected (contains "down" but not as a suffix)

A forward migration whose stem ends in `_down` or `.down`, such as `V012__scale_down.sql`, is detected too: its findings are capped, and its changes are left out of the schema later migrations are linted against. It has no up migration, so the warning above names it. Rename such a file so its stem no longer ends that way.

Liquibase changesets are never down migrations: the Liquibase loaders take only the SQL a changeset runs on `update`, so the SQL of `<rollback>` blocks is never linted.

This rule cannot be suppressed (it is applied automatically by the pipeline).

---

## Quick reference table

| Rule | Severity | Default | Description |
|------|----------|---------|-------------|
| [PGM001](#pgm001) | Critical | On | Missing CONCURRENTLY on CREATE INDEX |
| [PGM002](#pgm002) | Critical | On | Missing CONCURRENTLY on DROP INDEX |
| [PGM003](#pgm003) | Critical | On | CONCURRENTLY inside transaction |
| [PGM004](#pgm004) | Critical | On | DETACH PARTITION on existing table without CONCURRENTLY |
| [PGM005](#pgm005) | Major | On | ATTACH PARTITION of existing table without pre-validated CHECK |
| [PGM006](#pgm006) | Minor | On | Volatile default on column |
| [PGM007](#pgm007) | Critical | On | ALTER COLUMN TYPE on existing table causes table rewrite |
| [PGM008](#pgm008) | Critical | On | ADD COLUMN NOT NULL without DEFAULT on existing table |
| [PGM009](#pgm009) | Info | On | DROP COLUMN on existing table |
| [PGM010](#pgm010) | Minor | On | DROP COLUMN silently removes unique constraint |
| [PGM011](#pgm011) | Major | On | DROP COLUMN silently removes primary key |
| [PGM012](#pgm012) | Minor | On | DROP COLUMN silently removes foreign key |
| [PGM013](#pgm013) | Critical | On | SET NOT NULL on existing table requires ACCESS EXCLUSIVE lock |
| [PGM014](#pgm014) | Critical | On | ADD FOREIGN KEY on existing table without NOT VALID |
| [PGM015](#pgm015) | Critical | On | ADD CHECK on existing table without NOT VALID |
| [PGM016](#pgm016) | Major | On | ADD PRIMARY KEY on existing table without USING INDEX |
| [PGM017](#pgm017) | Critical | On | ADD UNIQUE on existing table without USING INDEX |
| [PGM018](#pgm018) | Critical | On | CLUSTER on existing table |
| [PGM019](#pgm019) | Critical | On | ADD EXCLUDE constraint on existing table |
| [PGM020](#pgm020) | Minor | On | DISABLE TRIGGER on table suppresses FK enforcement |
| [PGM021](#pgm021) | Critical | On | VACUUM FULL on existing table |
| [PGM022](#pgm022) | Critical | On | Missing CONCURRENTLY on REINDEX |
| [PGM023](#pgm023) | Minor | On | Multiple ALTER TABLE statements on the same table can be combined |
| [PGM024](#pgm024) | Critical | On | DROP TABLE or CREATE TABLE PARTITION OF locks the parent partitioned table |
| [PGM025](#pgm025) | Minor | On | DROP COLUMN silently removes EXCLUDE constraint |
| [PGM026](#pgm026) | Critical | On | One transaction locks several partitioned parent tables |
| [PGM027](#pgm027) | Major | On | Statement fails against the schema from earlier migrations |
| [PGM101](#pgm101) | Minor | On | Column uses timestamp without time zone |
| [PGM102](#pgm102) | Minor | On | Column uses timestamp or timestamptz with precision 0 |
| [PGM103](#pgm103) | Minor | On | Column uses char(n) type |
| [PGM104](#pgm104) | Minor | On | Column uses the money type |
| [PGM105](#pgm105) | Info | On | Column uses serial/bigserial instead of identity column |
| [PGM106](#pgm106) | Minor | On | Column uses json type instead of jsonb |
| [PGM107](#pgm107) | Major | On | Primary key column uses integer or smallint instead of bigint |
| [PGM108](#pgm108) | Info | On | Column uses varchar(n) instead of text |
| [PGM109](#pgm109) | Minor | On | Column uses floating-point type instead of numeric |
| [PGM201](#pgm201) | Minor | On | DROP TABLE on existing table |
| [PGM202](#pgm202) | Major | On | DROP TABLE CASCADE on existing table |
| [PGM203](#pgm203) | Minor | On | TRUNCATE TABLE on existing table |
| [PGM204](#pgm204) | Major | On | TRUNCATE TABLE CASCADE on existing table |
| [PGM205](#pgm205) | Critical | On | DROP SCHEMA CASCADE |
| [PGM301](#pgm301) | Info | On | INSERT INTO existing table in migration |
| [PGM302](#pgm302) | Minor | On | UPDATE on existing table in migration |
| [PGM303](#pgm303) | Minor | On | DELETE FROM existing table in migration |
| [PGM401](#pgm401) | Minor | Off (opt-in) | Missing IF EXISTS on DROP TABLE / DROP INDEX |
| [PGM402](#pgm402) | Minor | Off (opt-in) | Missing IF NOT EXISTS on CREATE TABLE / CREATE INDEX |
| [PGM403](#pgm403) | Minor | Off (opt-in) | CREATE TABLE IF NOT EXISTS for already-existing table is a misleading no-op |
| [PGM501](#pgm501) | Major | On | Foreign key without covering index on referencing columns |
| [PGM502](#pgm502) | Major | On | Table without primary key |
| [PGM503](#pgm503) | Info | On | UNIQUE NOT NULL used instead of PRIMARY KEY |
| [PGM504](#pgm504) | Info | On | RENAME TABLE on existing table |
| [PGM505](#pgm505) | Info | On | RENAME COLUMN on existing table |
| [PGM506](#pgm506) | Info | On | CREATE UNLOGGED TABLE |
| [PGM507](#pgm507) | Info | On | DROP NOT NULL on existing table allows NULL values |
| [PGM508](#pgm508) | Info | On | Duplicate or redundant index detected (prefix of another index) |
| [PGM509](#pgm509) | Info | On | Mixed-case identifier or reserved word requires double-quoting |
| [PGM901](#pgm901) | Info | Always applied | Down migration severity cap |
