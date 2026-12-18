---
layout: default
title: Upgrading to 3.0
nav_title: Upgrading
---

# Upgrading from 2.x to 3.0

If you use the GitHub Action, change `@v2` to `@v3` first. If you pin a commit SHA or a branch, or download the binary yourself, read [section 6](#the-github-action) before anything else.

Then go through the sections in order. Section 1 is what stops a run with exit 2. Section 2 is what makes a run pass or fail differently. You can skip the others if you don't use what they're about.

## 1. Config file

2.x accepted sections, keys, strategies and output formats it didn't know. 3.0 exits 2 on them. The error says what's wrong and what's valid. For a section or key it also gives the line. A run reports every unknown section and key together. After that it stops at the first bad value. So go through the whole table before you push, or you'll fix one line per run.

| 2.x | 3.0 |
|---|---|
| `[migrations] run_in_transaction` | Removed. See the next table. |
| `[migrations] include`, `exclude` | Delete the line. It never did anything. |
| `[liquibase] strategy = "auto"` or `"update-sql"` | Delete the line. |
| `[liquibase] binary_path`, `properties_file` | Delete the line. |
| `formats = ["sonarqube"]`, `--format sonarqube` | Use `sarif` or `text`. SonarQube output is gone. |
| `formats = []` | List a format, or delete the line to get the default. Without `--format`, 2.x ran and reported nothing. |
| `fail_on = "blocker"`, `--fail-on blocker`, `fail-on: blocker` on the Action | Write `none`. No finding ever had that severity. |
| No `formats` line, and a later step reads `findings.sarif` | Write `formats = ["sarif"]` or pass `--format sarif`. The default is text on stdout and no file. |
| A flag before `github-review`, like `--config ci.toml github-review` | Write `--config` and `--fail-on` after `github-review`. Delete any other flag. 2.x ignored them all. |
| A SARIF report with `[output] dir` outside the project, or reached through a symbolic link | Use a directory inside the project. Copy the report from there in a later step. |

A symbolic link in a migrations directory that leaves the project also fails the run (exit 2). So does a `migrations.paths` entry that is such a link, or goes through one.

`transaction_mode` replaces `run_in_transaction`. Find your runner:

| Your runner | Write |
|---|---|
| golang-migrate, default | Delete the line. |
| golang-migrate with `x-multi-statement=true` | `transaction_mode = "one_statement_at_a_time"` |
| another runner that sends each statement on its own | `transaction_mode = "one_statement_at_a_time"` |
| wraps each file in a transaction | `transaction_mode = "one_transaction_per_file"` |
| Liquibase | Delete the line. |

The default is `one_query_per_file`. That changes what [PGM003](rules#pgm003) reports:

- If you had no `run_in_transaction` line, or `true`, 2.x reported a `CONCURRENTLY` statement that's alone in its file. 3.0 accepts it.
- If you had `false` and now take the default, 3.0 reports a `CONCURRENTLY` statement in a file with other statements, at Critical.

## 2. CI results

These findings changed severity. The last column is what a 3.0 run does with that `fail-on` value. 2.x did the opposite. The default `fail-on` is `critical`.

| Rule | Finding | 2.x | 3.0 | Result in 3.0 |
|---|---|---|---|---|
| [PGM002](rules#pgm002) | `DROP INDEX` without `CONCURRENTLY` | Critical | Major | passes with `critical` |
| [PGM006](rules#pgm006) | `ADD COLUMN` with a volatile default, `serial` included | Minor | Critical | fails with `critical` and `major` |
| [PGM007](rules#pgm007) | `ALTER COLUMN TYPE` with a `USING` expression that computes a value, where 2.x only looked at the two types | none, or Info | Critical | fails with `critical`, `major` and `minor`, and with `info` where 2.x gave no finding |
| [PGM007](rules#pgm007) | `timestamp` to `timestamptz` on a column that has an index | Info | Major | fails with `major` and `minor` |
| [PGM007](rules#pgm007) | `timestamp` to `timestamptz(n)` with `n` below 6 | Info | Critical | fails with `critical`, `major` and `minor` |
| [PGM007](rules#pgm007) | a change of an array column's element type that 2.x took for a change of a plain column, such as `varchar(10)[]` to `varchar(20)[]`, `varchar(20)[]` to `text[]` or `timestamp[]` to `timestamptz[]` | none, or Info | Critical | fails with `critical`, `major` and `minor`, and with `info` where 2.x gave no finding |
| [PGM016](rules#pgm016) | `ADD PRIMARY KEY` without `USING INDEX` | Major | Critical | fails with `critical` |
| [PGM020](rules#pgm020) | `DISABLE TRIGGER` on a table the history never creates | Info | Minor | fails with `minor` |
| [PGM024](rules#pgm024) | a transaction that locks one partitioned parent | Critical | Major | passes with `critical` |
| [PGM302](rules#pgm302) | `UPDATE` or `DELETE` without `WHERE` | Minor | Major | fails with `major` |
| [PGM504](rules#pgm504), [PGM505](rules#pgm505) | rename of an existing table or column | Info | Major | fails with `major` and `minor` |
| [PGM508](rules#pgm508) | duplicate or redundant index | Info | Minor | fails with `minor` |

The `level` in a SARIF report follows the severity. Critical is `error`, Major is `warning`, Minor and Info are `note`. So it changes for these findings too, except PGM020 and PGM508, which stay `note`.

You'll also get findings 2.x never gave you:

- A table that no migration creates now counts as an existing table. 2.x skipped most statements on those. If your history starts from a baseline you'll see these findings. Each one ends with "The linter has not seen '...' created in the migration history". There's no switch for it, so suppress the ones that are wrong.
- A statement that fails to parse in a changed file is [PGM902](rules#pgm902), Critical. 2.x skipped the whole file and said nothing. 3.0 lints the other statements in the file, so they can get findings too. If you disable PGM902, you get one warning on stderr per file. It names the first statement that fails and counts the rest.
- PGM007 reads the column's old type as it is when the `ALTER` runs. 2.x used the type from before the file. So `TYPE varchar(20)` then `TYPE varchar(15)` in one file, on a `varchar(10)` column, passed in 2.x. 3.0 reports the second one at Critical. It also reports the second of two identical changes in one file to a type without a length or precision, such as `TYPE text` twice or `TYPE timestamptz` twice, at Critical, though PG does nothing for it.
- An `ALTER TABLE`, `DROP TABLE` or `TRUNCATE` on a table that the same file renamed earlier is reported. After `ALTER TABLE orders RENAME TO purchases`, 2.x took `purchases` for no table it knew and skipped the statements on it. 3.0 reports them under the new name. That's PGM004, PGM007, PGM008, PGM009, PGM014, PGM015, PGM019, PGM201 and PGM203. So the `DROP TABLE t_old` that ends a table swap gets PGM201. In a table swap the new table that takes the old name is a new table to these rules, so they drop the findings 2.x gave on it. An `ALTER TABLE` or `TRUNCATE` on `t` that comes before `ALTER TABLE t RENAME TO t_old; CREATE TABLE t (...)` in the same file is on the old table, and these rules report it. 2.x was silent there. These rules don't follow a rename in a file that has a `ROLLBACK`, `ROLLBACK TO` or `ROLLBACK PREPARED`. There they go by the table names from before the file, as 2.x did.
- PGM005 and PGM024 follow a table that the same file renamed earlier too. They don't follow a rename in a file with a `ROLLBACK`, like the rules in the bullet above.
  - After `ALTER TABLE events RENAME TO happenings`, an `ATTACH PARTITION` to `happenings` and a `CREATE TABLE ... PARTITION OF happenings` are reported. 2.x skipped both. A partition you drop or a table you attach is found under its new name too when the file renamed it.
  - A `DROP TABLE` of a partition names the parent `happenings`. 2.x said `events`. If the file also drops `happenings`, the partition's drop isn't reported. 2.x reported it.
  - A new table that takes a renamed table's old name is a new table, so a `CREATE TABLE ... PARTITION OF` it isn't reported. 2.x reported it when the new table got the name by a rename or was created with `IF NOT EXISTS`.
  - After `ALTER TABLE events RENAME TO events_old; CREATE TABLE events (...)`, dropping a partition of the old `events` is reported. So is a `PARTITION OF events` or an `ATTACH PARTITION` to `events` that comes before the rename. 2.x was silent on all three.
- So do PGM001, PGM002, PGM006, PGM013, PGM016, PGM017, PGM018, PGM020, PGM021, PGM302, PGM403, PGM504 and PGM505. They don't follow a rename in a file with a `ROLLBACK` either.
  - After `ALTER TABLE orders RENAME TO purchases`, a `CREATE INDEX`, `SET NOT NULL`, `ADD PRIMARY KEY`, `ADD UNIQUE`, `CLUSTER`, `VACUUM FULL`, `UPDATE`, `DELETE` or `RENAME COLUMN` on `purchases` is reported. So is a second rename, `ALTER TABLE purchases RENAME TO sales`. 2.x skipped them all. `DISABLE TRIGGER` on `purchases` is Minor. 2.x gave it Info.
  - The same statements on `orders` after the rename aren't reported, and `DISABLE TRIGGER` there is Info. No table has that name, so PG rejects them. 2.x reported them, and an `ADD COLUMN` of a serial column too.
  - `DROP INDEX` of an index on the renamed table names the table `purchases`. 2.x said `orders`.
  - `CREATE TABLE IF NOT EXISTS purchases` after the rename is a no-op and gets PGM403. `CREATE TABLE IF NOT EXISTS orders` creates a table and gets nothing. 2.x had the two the wrong way round.
  - In a table swap the new table that takes the old name is a new table to these rules. 2.x reported every statement on it when it got the name by a rename or was created with `IF NOT EXISTS`, and it called that `CREATE TABLE IF NOT EXISTS` a no-op.
  - After a swap, statements on the old table under its new name are reported. 2.x only reported an `ADD COLUMN` of a serial column there, `DISABLE TRIGGER` at Info, and a `DROP INDEX` when the new table got the name by a rename.
  - A statement on `t` that comes before `ALTER TABLE t RENAME TO t_old; CREATE TABLE t (...)` is on the old table, and these rules report it. 2.x only gave `DISABLE TRIGGER` there, at Info.
  - `CREATE TABLE IF NOT EXISTS orders (...)` before `ALTER TABLE orders RENAME TO orders_old` is a no-op, so the rename leaves no `orders` and gets PGM504. 2.x skipped that rename.
  - PGM504 reports `ALTER TABLE t RENAME TO t_old` when a later statement creates `t` again and the file then drops that table or renames it away. 2.x skipped the rename.
- PGM006 reports `ADD COLUMN` of an identity or stored generated column, and `ALTER COLUMN ... SET EXPRESSION`, at Critical.
- PGM006 reports a volatile call anywhere in the default of an `ADD COLUMN`, at Critical. `DEFAULT (gen_random_uuid())::text` and `DEFAULT md5(random()::text)` got no finding in 2.x. An unknown function inside the default gets the Info finding, and so does `SET DEFAULT` with a volatile or unknown call inside its expression.
- A column written `serial2`, `serial4` or `serial8` is a serial column. It gets [PGM105](rules#pgm105), [PGM107](rules#pgm107) when it's an `integer` or `smallint` primary key, and PGM006 at Critical when you add it to an existing table. 2.x didn't know those spellings.
- PGM107 reports a primary key on a serial or identity column that the same `ALTER TABLE` adds, like `ADD COLUMN id serial PRIMARY KEY`. 2.x didn't.
- PGM016 and [PGM017](rules#pgm017) report `ADD PRIMARY KEY` and `ADD UNIQUE` with `USING INDEX` on a partitioned table, at Critical. PG rejects `USING INDEX` there. 2.x gave nothing.

A changed file picks a migration by its full path. 2.x also picked every migration whose path ended the same way, so a job in `services/a` linted its own `db/migrations/V002__index.sql` when `services/b/db/migrations/V002__index.sql` changed. If your `--changed-files` list isn't relative to the working directory or the repository root, a warning names the migration and says what to write.

The warning about a `CREATE TABLE` or `CREATE INDEX` of a name that already exists starts with the file and line of the statement. 2.x printed ``Warning: CREATE TABLE `orders` overwrites existing table in catalog. ...``. 3.0 prints ``Warning: migrations/000012_orders.up.sql:3: CREATE TABLE `orders` overwrites existing table in catalog. ...``. A script that looks for `Warning: CREATE` finds nothing. The `CREATE TABLE IF NOT EXISTS` warning also reads `skipped: table already exists`, where 2.x had a dash for the colon.

And some findings go away:

- [PGM108](rules#pgm108) (`varchar(n)`) is off by default. Write `enabled = ["PGM108"]` under `[rules]` if you want it.
- [PGM010](rules#pgm010) only reports a dropped column when other columns of the unique constraint or index are left.
- [PGM107](rules#pgm107) only reports a single-column `integer` or `smallint` primary key that a sequence or identity fills.
- [PGM013](rules#pgm013) doesn't report `SET NOT NULL` on a column the migration history has as NOT NULL. PG scans nothing there.
- Serial, identity and primary key columns count as NOT NULL. A table with no primary key and a unique key made of only those columns moves from [PGM502](rules#pgm502) (Major) to [PGM503](rules#pgm503) (Info).
- [PGM008](rules#pgm008) and [PGM016](rules#pgm016) don't report a column written `serial2`, `serial4` or `serial8`. 2.x took it for a nullable column with no default.
- [PGM504](rules#pgm504) skips `ALTER TABLE t RENAME TO t_old` when a later statement in the file renames another table to `t` and `t` keeps that table to the end of the file. 2.x reported the rename.
- [PGM504](rules#pgm504) skips `ALTER TABLE t RENAME TO t_old` when a later statement in the file creates `t` again with `CREATE TABLE t AS ...`, with or without `IF NOT EXISTS`, and `t` keeps that table to the end of the file. 2.x reported the rename.
- [PGM502](rules#pgm502) reports a partitioned table without a primary key once, on the parent. 2.x reported every partition too.
- [PGM502](rules#pgm502) doesn't report a table without a primary key when the file that creates it also makes it a TimescaleDB hypertable. 2.x reported it.
- [PGM505](rules#pgm505) skips the rename of a column that the same file added (the same changeset with Liquibase). 2.x reported it.
- [PGM508](rules#pgm508) compares sort order, operator class, collation and `INCLUDE` columns. 2.x called `(a, b DESC)` an exact duplicate of `(a, b)`. One `CREATE INDEX` gets at most 11 findings.
- [PGM016](rules#pgm016) and [PGM017](rules#pgm017) don't report `ALTER TABLE ONLY ... ADD PRIMARY KEY` or `ADD UNIQUE` without `USING INDEX` on a partitioned table. PG builds no index for it.
- [PGM024](rules#pgm024) doesn't report `DROP TABLE` of a table that an earlier file detached with `DETACH PARTITION ... FINALIZE`. 2.x still took it for a partition.
- [PGM302](rules#pgm302) gives one finding per table and file (per changeset with Liquibase) for the `UPDATE` and `DELETE` statements that have a `WHERE`. 2.x gave one for the `UPDATE` statements and one for the `DELETE` statements.
- PGM007 doesn't report the second of two identical changes to a `varchar(n)` or `numeric(p,s)` type in one file, like `TYPE numeric(11,2)` twice. 2.x reported both.
- PGM007 doesn't report a change of an array column to the type it has, like `TYPE text[]` on a `text[]` column. 2.x reported it unless the element type was `varchar`, `numeric` or `varbit`.
- PGM007 doesn't report a change that only takes the precision off an array column's element type, like `timestamptz(0)[]` to `timestamptz[]` or `interval(3)[]` to `interval[]`. 2.x reported both.
- PGM007 prints an array type with its brackets, like `varchar(20)[]`. 2.x printed `varchar(20)`.
- A rule id in lower case works. So `-- pgm-lint:suppress pgm201` suppresses the finding. 2.x printed a warning and suppressed nothing.
- The removed rules in the next section.

## 3. Rule ids
{: #rule-ids}

PGM012, PGM023, PGM025, PGM027, PGM301, PGM507 and PGM901 are gone and nothing replaces them. Four more were merged into another rule:

| Removed | Use | What that rule reports for it |
|---|---|---|
| PGM026 | PGM024 | Critical when a transaction locks several parents. |
| PGM202 | PGM201 | `DROP TABLE ... CASCADE`, one finding, Major. |
| PGM204 | PGM203 | `TRUNCATE ... CASCADE`, one finding, Major. |
| PGM303 | PGM302 | `DELETE`. |

You can leave a removed id where it is, but it does nothing:

- In a suppression comment it's skipped without a warning, and the other ids in the comment still work. So `-- pgm-lint:suppress PGM303` suppresses nothing and the `DELETE` is reported under PGM302. Write the id from the "Use" column.
- In `rules.disabled` or `rules.enabled` it's ignored and you get a warning on stderr. For a rule with no replacement that's `Warning: rule 'PGM301' in rules.disabled was removed in 3.0 and is ignored`.
- For a merged rule the warning names the new id: `Warning: rule 'PGM303' in rules.disabled was merged into PGM302 in 3.0 and is ignored. To keep its findings off, disable PGM302. That turns off everything else PGM302 reports too.` If you had PGM202, PGM204 or PGM303 disabled, those findings come back under the new id until you do. If the new id is already in `rules.disabled`, the warning tells you to delete the old entry.
- PGM026 is the exception. Its finding is gone, and the PGM024 findings stay Critical when a transaction locks several parents with `DROP TABLE` or `CREATE TABLE ... PARTITION OF`, as they were in 2.x. Each of them now also names the parents. So the warning tells you to delete the entry: `Warning: rule 'PGM026' in rules.disabled was merged into PGM024 in 3.0 and is ignored. It adds no finding to PGM024, so delete the entry.`
- `--explain PGM301` fails with `rule PGM301 was removed in 3.0`. `--explain PGM303` fails with `rule PGM303 was merged into PGM302 in 3.0. Run --explain PGM302`.

It goes the other way too. If you disable or suppress PGM201, PGM203 or PGM302, you also lose what PGM202, PGM204 and PGM303 used to report.

A SARIF report has the new id for these findings. Code Scanning will most likely close the alerts under PGM202, PGM204 and PGM303. We haven't tested that.

## 4. Down migrations

| File name | 2.x | 3.0 |
|---|---|---|
| `X.down.sql` | linted, findings capped at Info | ignored |
| `X.DOWN.sql`, `X.DOWN.SQL` | linted and replayed as a forward migration | ignored |
| `X_down.sql` | linted, findings capped at Info | linted and replayed as a forward migration |

Rename your `X_down.sql` files to `X.down.sql`, or keep them outside `migrations.paths`.

## 5. Liquibase

The bridge is the only thing that reads changelogs now. The linter doesn't start the `liquibase` binary.

- You need Java 17 or newer and the `liquibase-bridge.jar` from the release. On the GitHub Action, `bridge: true` installs the JAR. Delete any `bridge_jar_path` line from the config file, because it wins over the installed JAR. Anywhere else, download the JAR from the release assets on GitHub and set `bridge_jar_path` to it.
- A missing JAR fails the run (exit 2), and so does a JAR from before 3.0. The 2.x default fell back to `update-sql`.
- If 2.x linted your project through `update-sql`, findings move to the lines of the changelog file. Check that your suppression comments still sit above the right statement. See [Upgrading from update-sql or auto](liquibase#upgrading-from-update-sql-or-auto).
- Findings in formatted SQL, YAML and JSON changelogs move to the lines of the changelog file too, also if 2.x used the bridge. The 2.x bridge counted their lines from the start of the changeset. Check your suppression comments there as well. See [Line numbers](liquibase#line-numbers).
- The bridge reads changelogs the way Liquibase 4.33.0 does. See [The Liquibase in the bridge](liquibase#the-liquibase-in-the-bridge).
- `${NAME}` only gets a value from the environment if `pass_env` lists the variable, like `pass_env = ["DEPLOY_REGION"]`. See [Environment variables in changelogs](liquibase#environment-variables-in-changelogs).
- The bridge only reads files in the project. If a changelog includes a file outside it, the run fails (exit 2). Run the linter from the repository root. See [Which files a changelog can read](liquibase#which-files-a-changelog-can-read).
- The bridge reads changelogs as UTF-8 in any locale. A file name outside ASCII needs a UTF-8 locale, like `LC_ALL=C.UTF-8`.
- The linter stops a bridge run after `timeout_seconds`. The default is 300.
- An `-Xlog` in `JAVA_TOOL_OPTIONS` or `JDK_JAVA_OPTIONS` doesn't log for the bridge's JVM any more. Put it in `_JAVA_OPTIONS` with `file=<path>`. See [Java](liquibase#java).
- The linter reads the SQL in a `sqlFile`, and in a `createProcedure` or `createView` that has a `path`. Findings point at the SQL file.
- A changeset with a `loadData` or `loadUpdateData` next to other changes is linted. Only that change is skipped. 2.x skipped the whole changeset, so the linter didn't know a table it created. See [Changes the bridge skips](liquibase#changes-the-bridge-skips).
- The bridge never runs an `executeCommand` and never loads the class of a `customChange`. It skips those changes with a warning. A `text!{some.Class}` value in a changelog fails the run (exit 2). See [What the bridge runs](liquibase#what-the-bridge-runs).
- Every line the bridge prints on stderr starts with `[bridge] ` in the linter's output. The skip warning also has new text. 2.x printed `Warning: Skipped changeset '...'`. 3.0 prints `[bridge] Warning: Skipped change '...' of changeset '...'`. A script that looks for the old line finds nothing. See [What the bridge prints](liquibase#what-the-bridge-prints).
- Liquibase's INFO log lines aren't shown any more, like the `Reading resource: ...` line for every file of an `includeAll`. 2.x showed them. Liquibase's warnings and errors are still shown. When a changelog fails to parse, the bridge prints `Last file read before the failure: <file>` before its error. See [What the bridge prints](liquibase#what-the-bridge-prints).
- [PGM501](rules#pgm501) counts an index that a later changeset of the same changelog file creates. 2.x reported a foreign key whose index came in the next changeset, and a dropped index that the next changeset replaced.
- [PGM502](rules#pgm502) and [PGM503](rules#pgm503) count a primary key that a later changeset of the same changelog file adds. 2.x reported a table whose `createTable` and `addPrimaryKey` were in two changesets.
- A changelog that sets `logicalFilePath` is linted under the file it's written in. In 2.x a pull request that only changed those files linted nothing and passed. In 3.0 it's linted and can fail. Code Scanning closes the old alerts and opens new ones.

## 6. The GitHub Action
{: #the-github-action}

This is what your workflow installs once 3.0.0 is out:

| Your ref | Installs | What to do |
|---|---|---|
| `@v2` | the newest 2.x | Change it to `@v3` to upgrade. |
| `@v2.17.0` or another exact tag | that release | Change it to `@v3` or `@v3.0.0` to upgrade. |
| the commit SHA of `v2.17.0` | the newest 2.x, which is 2.17.0 | To upgrade, pin the commit SHA of the `v3.0.0` tag. |
| the commit SHA of a 2.16.x release | nothing, the step fails at the download while the latest release is a 3.x one | To stay on 2.x, use `@v2` or `@v2.17.0`. To upgrade, pin the commit SHA of the `v3.0.0` tag. |
| `@main` | 3.0.0 | To stay on 2.x, use `@v2` or `@v2.17.0`. |

With 3.0 action code, a commit SHA or a branch installs exactly the release that commit names. See [Which release each ref installs](github-actions#which-release-each-ref-installs).

The Action's pull request comments work differently:

- A finding that is still there keeps its comment, and a thread you resolved stays resolved. 2.x deleted all its inline comments on every push and posted a new review. See [Comments across pushes](github-actions#comments-across-pushes).
- Several jobs can run the Action on one pull request. Each job only touches its own comments. In 2.x they deleted each other's. See [Several jobs on one pull request](github-actions#several-jobs-on-one-pull-request).
- A changed file that looks like a migration but wasn't linted gets a warning annotation. See [Changed files that are not linted](github-actions#changed-files-that-are-not-linted).
- A name from a migration is shown as plain text in a comment. `*x*` isn't emphasis and `@name` notifies nobody.

The Action still writes `findings.sarif` on every run. If your workflow runs the binary itself, it needs `--format sarif`.

The binary archive has a new name, with the version in it. A download of `releases/latest/download/pg-migration-lint-x86_64-linux.tar.gz` fails with a 404 while the latest release is a 3.x one.

| | Archive |
|---|---|
| 2.x | `pg-migration-lint-x86_64-linux.tar.gz` |
| 3.0.0 | `pg-migration-lint-3.0.0-x86_64-unknown-linux-musl.tar.gz` |
| any later X.Y.Z | `pg-migration-lint-X.Y.Z-x86_64-unknown-linux-musl.tar.gz` |

The checksum file is the archive's name plus `.sha256`. The binary is still `pg-migration-lint` at the top of the archive. The archive also holds four licence files now, `LICENSE-APACHE`, `LICENSE-MIT`, `THIRD-PARTY-LICENSES.txt` and `THIRD-PARTY-LICENSES-RUST-STD.html`, so `tar xzf "$archive"` unpacks five files. `tar xzf "$archive" pg-migration-lint` unpacks the binary only. Download the archive from `releases/download/v3.0.0/`. There's no `latest` URL for it any more, because the name changes with every release. [Run the binary without the Action](github-actions#alternative-run-the-binary-without-the-action) has the commands. `liquibase-bridge.jar` keeps its name.

The new name is what keeps a 2.x commit SHA pin on 2.x. The 2.17.0 action code picks the newest release that has the old file name, and no 3.x release has it.
