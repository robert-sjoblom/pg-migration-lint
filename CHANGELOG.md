# Changelog

## [3.0.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.17.0...v3.0.0) (2026-12-21)


### ⚠ BREAKING CHANGES

* **release:** the release asset pg-migration-lint-x86_64-linux.tar.gz is published as pg-migration-lint-<version>-x86_64-unknown-linux-musl.tar.gz from 3.0.0 on. A download by the old name fails; 2.x commit SHA pins of the Action no longer pick up 3.x releases.
* **pgm504:** PGM504 judges a table swap by whether the old name has a relation again at the end of the file. Compared with 2.17.0:
    - Gone: PGM504 on `ALTER TABLE t RENAME TO t_old` when a later statement
      of the file renames another table to `t` and `t` keeps that table to
      the end of the file.
    - Changed: a rename and the rename back (`t` to `t_old`, then `t_old` to
      `t`) is reported on the second rename. 2.17.0 reported the first.
    - New: PGM504 on `ALTER TABLE t RENAME TO t_old` followed by
      `CREATE TABLE t (...)` when the file then drops the new `t` or renames
      it away. 2.17.0 skipped the rename.
* **cli:** a command line with a flag before github-review, such as 'pg-migration-lint --config ci.toml github-review', exits 2. Write --config and --fail-on after github-review and remove the others.
* **rules:** PGM001, PGM002, PGM006, PGM013, PGM016, PGM017, PGM018, PGM020, PGM021, PGM302, PGM403, PGM504 and PGM505 follow a table renamed earlier in the same file, unless the file has a ROLLBACK. Compared with 2.17.0:
    - New: after `ALTER TABLE orders RENAME TO purchases`, a CREATE INDEX,
      SET NOT NULL, ADD PRIMARY KEY, ADD UNIQUE, CLUSTER, VACUUM FULL, UPDATE,
      DELETE, RENAME COLUMN or second RENAME TO on `purchases` is reported.
    - New: CREATE TABLE IF NOT EXISTS `purchases` after that rename gets
      PGM403.
    - New: after a table swap, those statements on the old table under its new
      name are reported, and so is a DROP INDEX of one of its indexes when the
      file created the new table under the old name. 2.17.0 reported only an
      ADD COLUMN of a serial column there, DISABLE TRIGGER at Info, and a
      DROP INDEX when the new table got the name by a rename.
    - New: a statement on `t` written before `ALTER TABLE t RENAME TO t_old;
      CREATE TABLE t (...)` is reported. 2.17.0 gave only DISABLE TRIGGER
      there, at Info.
    - New: PGM504 on `ALTER TABLE orders RENAME TO orders_old` written after a
      `CREATE TABLE IF NOT EXISTS orders (...)` that is a no-op.
    - Changed: DISABLE TRIGGER is Minor on a renamed existing table, not Info.
      It is Info, not Minor, on the name the table was renamed away from and
      on a new table that got the old name by a rename or was created with
      IF NOT EXISTS.
    - Changed: DROP INDEX names a renamed table by its new name.
      When the file gave the index's name to an index of another existing
      table, it names that table. 2.17.0 named the table that had the name
      before the file.
    - Gone: the findings on the name a table was renamed away from, PGM006 and
      PGM403 included.
    - Gone: every finding of these rules on the new table of a swap that got
      the old name by a rename or was created with IF NOT EXISTS, and PGM403
      on that CREATE TABLE IF NOT EXISTS.
    - Gone: PGM504 on `ALTER TABLE t RENAME TO t_old` when a later statement
      creates `t` with CREATE TABLE ... AS, with or without IF NOT EXISTS.
* **rules:** PGM005 and PGM024 follow a table renamed earlier in the same file, unless the file has a ROLLBACK. Compared with 2.17.0:
    - New: after `ALTER TABLE events RENAME TO happenings`, an ATTACH PARTITION
      to `happenings` and a CREATE TABLE ... PARTITION OF `happenings` are
      reported, and so is a dropped partition or an attached table that the
      file renamed earlier.
    - New: after `ALTER TABLE events RENAME TO events_old; CREATE TABLE events
      (...)`, a DROP TABLE of a partition of the old `events` is reported, and
      so is a PARTITION OF `events` or an ATTACH PARTITION to `events` written
      before the rename.
    - Changed: a DROP TABLE of a partition names a renamed parent by its new
      name.
    - Gone: a CREATE TABLE ... PARTITION OF a new table that took a renamed
      table's old name, which 2.17.0 reported when the new table got the name
      by a rename or was created with IF NOT EXISTS.
    - Gone: a DROP TABLE of a partition when the file also drops the renamed
      parent under its new name.
* **rules:** PGM201 and PGM203 report DROP TABLE and TRUNCATE on an existing table under the name an earlier statement of the same file renamed it to. PGM203 also reports a TRUNCATE on a table that comes before the file renames that table away and creates a new one under its name. Neither rule reports the new table that took an existing table's name in the file.
* **rules:** a statement on a table renamed earlier in the same file is reported by PGM004, PGM007, PGM008, PGM009, PGM014, PGM015 and PGM019 under its new name, where 2.x reported nothing. A new table that takes the old name in a swap is no longer reported by these rules. A statement on t that comes before ALTER TABLE t RENAME TO t_old; CREATE TABLE t (...) in the same file is reported by these rules, where 2.x was silent.
* **pgm007:** PGM007 judges a type change by the type the column has when the statement runs. A change that is a safe cast from the type before the file, and none from the type an earlier statement of the file gave the column, was not reported and is CRITICAL: varchar(10) to varchar(20) then to varchar(15), or DROP COLUMN, ADD COLUMN as text, then TYPE varchar(50). The second of two identical type changes in one file is CRITICAL as a change to the same type ([#840](https://github.com/robert-sjoblom/pg-migration-lint/issues/840)), unless the type is a varchar, numeric or varbit: TYPE text twice was not reported, and the second TYPE timestamptz was INFO or MAJOR.
* **pgm007:** PGM007 reports ALTER COLUMN ... TYPE timestamptz(n) with n below 6 on a timestamp column at CRITICAL, was INFO or MAJOR. A run with the default `--fail-on critical` now fails on it.
* **pgm007:** PGM007 reports ALTER COLUMN ... TYPE timestamptz on a timestamp column at MAJOR, was INFO, when an index has the column in its key or WHERE. A run with `--fail-on major` or `--fail-on minor` now fails on it; the default `--fail-on critical` is unaffected.
* **config:** a config file with `formats = []` under `[output]` fails with exit 2. List a format or delete the line to get the default.
* **cli:** a changed-files list no longer matches by path suffix. A list that is relative neither to the working directory nor to the repository root selects nothing, and each entry that ends like a migration's path gets a warning that says what to write. That is a root-relative list given to a run in a subdirectory where the root is not found (no .git at or above the working directory and GITHUB_WORKSPACE not set, as in a container that mounts only the service directory) or is found too high (GITHUB_WORKSPACE above a checkout without .git), and a list relative to any other directory, such as the parent of the migrations directory. Write the paths relative to the working directory (git diff --name-only --relative, run there) or absolute. Builds of main since comment scopes were added, which no release has, took $GITHUB_WORKSPACE for the root of the scope: a github-review run in a checkout made with actions/checkout and path: now has a scope relative to the checkout, so the summary comments of its old scope on open pull requests are left as they are. Pass --comment-scope with the old scope to keep updating them. Only summary comments are left behind: such a run could not post inline comments, as its paths were resolved against the workspace.
* **output:** an `[output] dir` outside the project (an absolute path elsewhere, a path that leaves through `..`, a path under a config file kept beside the working directory) or one reached through a symbolic link is a configuration error (exit 2). Set it to a directory inside the project and copy the report from there if another place needs it.
* **output:** every line of the Liquibase bridge's output that the linter shows starts with "[bridge] ", on stderr and inside errors, and the errors that quote it changed: "Bridge JAR exited with status X and printed on stderr:" and "The Liquibase bridge refused the changelog P:" are each followed by a line break and the marked lines, and so is "Before that it printed on stderr:". Blank lines at the end of the bridge's stderr are dropped. A script that matches forwarded lines such as "Warning: Skipped change" at the start of a line must match them after "[bridge] ". The error for a bridge that does not answer the protocol check changed from "It exited with X and printed: ..." to "It exited with X and printed on stdout and stderr:" followed by a line break and the marked lines. A bridge that fails without output is now reported as "Bridge JAR exited with status X and printed nothing on stderr". In a GitHub Actions annotation, a line break inside a name from a migration is shown in the message as \n where it was sent as %0A.
* **bridge:** a changelog that sets logicalFilePath (on databaseChangeLog, on a changeset, on the "--liquibase formatted sql" line, or on a changelog that includes it) is now linted under the file it is written in. A pull request run that changed only such files linted 0 files and passed; it now lints them and can fail --fail-on. Findings that were reported under the recorded path on line 1 move to the real file and line, so Code Scanning closes the old alerts and opens new ones. Suppression comments in the real files start to apply, and comments in a file at the recorded path no longer do.
* **bridge:** under a locale that is not UTF-8 (POSIX, C, none set, or a single-byte one such as ISO-8859-1), a sqlFile, createProcedure or createView path outside ASCII fails the run, whether the file exists or not, where the change was skipped with a warning and exit 0. Under a single-byte locale, a changelog whose own name is outside ASCII, a search path outside ASCII, and a changelog file with a name outside ASCII that an includeAll finds also fail the run, where they were read before. Set a UTF-8 locale such as LC_ALL=C.UTF-8 for the lint step, or keep file names in ASCII.
* **liquibase:** `[liquibase] strategy = "update-sql"` and `strategy = "auto"` are config errors (exit 2), and so are `liquibase.binary_path` and `liquibase.properties_file`. Delete those lines (or write `strategy = "bridge"`). The linter no longer starts the `liquibase` binary: a Liquibase project needs Java 17 or newer and the liquibase-bridge.jar of the release, which `bridge: true` on the GitHub Action installs; elsewhere download it from the release assets and set `liquibase.bridge_jar_path`. With `bridge: true`, delete a `bridge_jar_path` line from the config file, as it wins over the JAR the Action installs. A configuration without a `strategy` line ran `auto` and now runs the bridge, so where no JAR was present the run fails with "Bridge JAR not found" instead of falling back, and `--validate-config` exits 2 for a Liquibase project without the bridge JAR, where under the old default it passed with "NOT found".
* **bridge:** with the bridge JAR, the SQL of sqlFile changes and of createProcedure and createView changes written with a path is now linted and replayed. It was skipped before. A run can report findings in SQL files that no earlier run looked at, reported in the SQL file and not in the changelog, and findings on later changesets can change because the schema now includes what those files do. A path that Liquibase resolves to an existing file the linter may not read (through "..", an absolute path with relativeToChangelogFile, a symbolic link out of the project, a .git directory) was ignored before and now fails the run with exit 2. A path Liquibase finds no file for (a missing file, or an absolute path or file: URL without relativeToChangelogFile) is still a skipped change with a warning.
* **bridge:** the bridge reads changelogs as Liquibase 4.33.0 does, which differs from the 5.0.1 of earlier JARs in these ways:
* **liquibase:** a changelog that includes a file outside the working directory, where no configured path names that place, is refused. The directory of the config file counts only when it is the working directory or holds it, so a file beside a config file kept elsewhere is refused too. A symbolic link in a migrations directory that leaves the project, or a "*.sql" entry that is a link to no file or not a regular file (passed over before), fails the run. A configured path outside those directories that passes a symbolic link is a configuration error, also for a link of the repository itself and for a system link that is not on the way to the working directory; write the real path of the directory, or name the config file by its real path. A project under a directory named ".git" cannot be linted. The general remedy is to run the linter from a directory that holds every file it reads, usually the repository root, or to keep the config file there and run below it.
* **catalog:** the columns of a primary key written at table level or added by ALTER TABLE now count as NOT NULL, and stay so when the key is dropped. A table without a primary key whose UNIQUE constraint or unique index has only NOT NULL columns, once those columns count, is reported by PGM503 (INFO) where PGM502 (MAJOR) reported it. A run that failed on such a table at MAJOR now passes, and a run that disables or suppresses PGM502 gets a new INFO finding. PGM016 no longer reports ADD PRIMARY KEY USING INDEX over such columns as covering nullable columns.
* **catalog:** a table without a primary key whose UNIQUE key has only NOT NULL columns, once serial and identity columns count as NOT NULL, moves from PGM502 (MAJOR) to PGM503 (INFO). A run that failed on such a table at major now passes, and a run that disables PGM502 gets a new INFO finding.
* **liquibase:** a changelog no longer reads environment variables or Java system properties through ${...}. List each variable a changelog needs in [liquibase] pass_env; no LIQUIBASE_* variable reaches Liquibase unless it is listed. A bridge JAR older than this release is refused.
* **pgm006:** PGM006 reports ALTER COLUMN ... SET EXPRESSION on an existing table at CRITICAL unless the column is known to be a virtual generated column. SQL that was clean before gets a new finding.
* **action:** a branch or commit SHA ref of the action no longer follows newer releases of its major version; only @vN does.
* **pgm006:** PGM006 reports ADD COLUMN of an identity column or a stored generated column on an existing table at CRITICAL, which fails runs that passed before.
* **severity:** the `blocker` severity is removed. `fail_on = "blocker"` in the config file and `--fail-on blocker` are errors (exit 2); write `none` to keep a run that never fails, or one of critical, major, minor, info.
* **rules:** PGM202 and PGM204 are removed rule IDs. A statement with CASCADE gets one finding instead of two: PGM201 or PGM203 at MAJOR. A suppression comment that names PGM202 or PGM204 suppresses nothing; name PGM201 or PGM203. In rules.disabled and rules.enabled the two IDs are ignored with a warning. Disabling PGM201 or PGM203 now also silences the CASCADE finding, which PGM202 and PGM204 used to report on their own, and a config that disabled PGM202 or PGM204 now gets the CASCADE finding under PGM201 or PGM203.
* **parser:** a changed file with a statement that fails to parse now gets a CRITICAL PGM902 finding, and its other statements get the findings they were missing. With the default --fail-on such a run exits 1 where it exited 0. Runs print a warning on stderr for each replayed migration that holds such a statement.
* **pgm107:** PGM107 no longer reports an integer or smallint primary key column that no sequence feeds, nor any column of a primary key of several columns.
* **rules:** statements on a table that the migration history never creates are now reported by the existing-table rules (PGM001, PGM004, PGM005, PGM007 to PGM009, PGM013 to PGM019, PGM021, PGM024, PGM201, PGM203, PGM302, PGM504, PGM505), and PGM020 reports them at MINOR, was INFO. Each such finding ends with "The linter has not seen '<table>' created in the migration history: it assumes the table exists and knows nothing else about it." Repositories whose history starts from a baseline get new findings, which can raise the exit code under --fail-on. There is no configuration switch.
* **config:** plain SQL repositories that do not set [migrations] transaction_mode get different PGM003 findings. A CONCURRENTLY statement alone in its file is no longer reported, and one in a file of several statements is reported with a different message. A runner that wraps each file in a transaction keeps the old behaviour with transaction_mode = "one_transaction_per_file". golang-migrate with x-multi-statement=true writes transaction_mode = "one_statement_at_a_time". Liquibase is unaffected.
* **pgm508:** the default severity of PGM508 changed from INFO to MINOR. A run with `--fail-on minor` now fails on a duplicate or redundant index in an up migration; the default `--fail-on critical` and `--fail-on major` are unaffected. In SARIF the rule is still reported as a note.
* **pgm010:** PGM010 no longer reports a DROP COLUMN of the only column of a unique constraint or unique index, nor a statement that drops every column of one. The remaining findings have a new message, which says "unique index" for an index that backs no constraint. Severity stays MINOR.
* **pgm024:** PGM024 reports DROP TABLE of a partition and CREATE TABLE ... PARTITION OF at MAJOR, was CRITICAL, when the transaction locks one partitioned parent, so a run with the default --fail-on critical no longer fails on it. A transaction that locks two or more parents is still reported at CRITICAL. The default severity of the rule is MAJOR, so its default SARIF level is warning.
* **config:** `[migrations] run_in_transaction` is removed, and a configuration that still has it fails to load (exit 2). In its place:
    - `run_in_transaction = false`: write
      `transaction_mode = "one_statement_at_a_time"`.
    - `run_in_transaction = true` with a runner that wraps each file in a
      transaction: write `transaction_mode = "one_transaction_per_file"`.
    - `run_in_transaction = true` with golang-migrate: write
      `transaction_mode = "one_query_per_file"`, or
      `transaction_mode = "one_statement_at_a_time"` when the service sets
      `x-multi-statement=true`.
    - Under `strategy = "liquibase"` the key was never read: delete it.
    - Next to a `transaction_mode` that is already written: delete it.
* **rules:** PGM303 is removed. In rules.disabled or rules.enabled it prints a warning and is ignored, and a suppression comment naming it is read silently and suppresses nothing. DELETE findings are reported under PGM302, so disable or suppress PGM302 for them. An UPDATE or DELETE without a WHERE clause on an existing table is MAJOR instead of MINOR. A filtered UPDATE and a filtered DELETE of one table in one migration give one finding instead of two.
* **pgm006:** PGM006 reports ADD COLUMN with a known volatile default on an existing table at CRITICAL instead of MINOR. That includes adding a serial or bigserial column. A run with the default --fail-on critical now fails on these statements.
* **output:** a plain lint run no longer writes the SARIF report by default. To keep it, pass --format sarif or set formats = ["sarif"] under [output] in pg-migration-lint.toml. The GitHub Action (github-review) is not
* **rules:** the default severity of PGM016 changed from MAJOR to CRITICAL. A run with the default `--fail-on critical` now fails on an ADD PRIMARY KEY without USING INDEX on an existing table. In SARIF the rule is reported as an error instead of a warning.
* **rules:** the default severity of PGM002 changed from CRITICAL to MAJOR. A run with the default `--fail-on critical` no longer fails on a DROP INDEX without CONCURRENTLY; use `--fail-on major` to keep failing on it. In SARIF the rule is reported as a warning instead of an error.
* **rules:** the default severity of PGM504 and PGM505 changed from INFO to MAJOR. A run with `--fail-on major` now fails on a rename of an existing table or column; the default `--fail-on critical` is unaffected. In SARIF the two rules are now reported as a warning instead of a note.
* **pgm007:** PGM007 reports ALTER COLUMN ... TYPE ... USING <expression> as CRITICAL whatever the two types are. A safe cast with such an expression got no finding before, and timestamp to timestamptz with one got INFO.
* **rules:** PGM027 is removed. The ID is still accepted: ignored silently in suppression comments, with a warning in the configuration file.
* **input:** down migrations (.down.sql, in any letter case) are no longer linted and report nothing; 2.x treated X.DOWN.sql as a forward migration. Files ending in _down.sql are now linted and replayed as forward migrations: rename real down migrations to X.down.sql or keep them outside migrations.paths. PGM901 is removed. The ID is still accepted: ignored silently in suppression comments, with a warning in the configuration file.
* **rules:** PGM026 is removed. The ID is still accepted: ignored silently in suppression comments, with a warning in the configuration file.
* **config:** migrations.include and migrations.exclude are removed. They never had any effect; a configuration that still has one is an error (exit 2).
* **cli:** an unknown output format in output.formats or --format is now an error (exit 2).
* **config:** an unknown section or key in the configuration file is now an error (exit 2).
* **config:** an unknown migrations.strategy or liquibase.strategy value is now an error (exit 2).
* **rules:** PGM108 no longer runs by default. Add it to rules.enabled to keep it.
* **rules:** PGM301 is removed. The ID is still accepted: ignored silently in suppression comments, with a warning in the configuration file.
* **rules:** PGM507 is removed. The ID is still accepted: ignored silently in suppression comments, with a warning in the configuration file.
* **rules:** PGM025 is removed. The ID is still accepted: ignored silently in suppression comments, with a warning in the configuration file.
* **rules:** PGM012 is removed. The ID is still accepted: ignored silently in suppression comments, with a warning in the configuration file.
* **rules:** PGM023 is removed. The ID is still accepted: ignored silently in suppression comments, with a warning in the configuration file.
* **output:** the sonarqube output format is removed; use sarif or text.

### Features

* **action:** install and verify the Liquibase bridge JAR of the same release ([#639](https://github.com/robert-sjoblom/pg-migration-lint/issues/639)) ([990bba8](https://github.com/robert-sjoblom/pg-migration-lint/commit/990bba85e8b9b3806ace240b4eeaaf57417d2e9b)), closes [#610](https://github.com/robert-sjoblom/pg-migration-lint/issues/610)
* **action:** verify the binary and bridge JAR against checksums committed in the release commit ([#675](https://github.com/robert-sjoblom/pg-migration-lint/issues/675)) ([1e88b8b](https://github.com/robert-sjoblom/pg-migration-lint/commit/1e88b8b6a6409e1fd83e1a27ea8cf61bcce8efb6)), closes [#638](https://github.com/robert-sjoblom/pg-migration-lint/issues/638)
* **config:** default transaction_mode to one_query_per_file ([#595](https://github.com/robert-sjoblom/pg-migration-lint/issues/595)) ([a9a378d](https://github.com/robert-sjoblom/pg-migration-lint/commit/a9a378dbf6355ab6765d4b93c783fdce7edf5c3a)), closes [#353](https://github.com/robert-sjoblom/pg-migration-lint/issues/353)
* **config:** remove migrations.include and migrations.exclude ([#550](https://github.com/robert-sjoblom/pg-migration-lint/issues/550)) ([98173bf](https://github.com/robert-sjoblom/pg-migration-lint/commit/98173bff9e75206f2afbf97480c538cb1085b29b))
* **config:** replace run_in_transaction with transaction_mode ([#589](https://github.com/robert-sjoblom/pg-migration-lint/issues/589)) ([dda3ff8](https://github.com/robert-sjoblom/pg-migration-lint/commit/dda3ff833d68339372e8f729cf68eb9dcbc1a3c6)), closes [#353](https://github.com/robert-sjoblom/pg-migration-lint/issues/353)
* **github-review:** annotate changed files that were not linted, and stop warning about deleted ones ([#651](https://github.com/robert-sjoblom/pg-migration-lint/issues/651)) ([491e69d](https://github.com/robert-sjoblom/pg-migration-lint/commit/491e69d154ca8796d533335013635f41459df102)), closes [#618](https://github.com/robert-sjoblom/pg-migration-lint/issues/618)
* **input:** ignore down migrations ([#555](https://github.com/robert-sjoblom/pg-migration-lint/issues/555)) ([8544bdb](https://github.com/robert-sjoblom/pg-migration-lint/commit/8544bdba08b5f7328706c4732fa9e029cfc54118))
* **input:** lint goose migrations ([#983](https://github.com/robert-sjoblom/pg-migration-lint/issues/983)) ([0d5d69b](https://github.com/robert-sjoblom/pg-migration-lint/commit/0d5d69b734c101ce6bb7ce89286463f1386ca590))
* **liquibase:** search_paths names the resource roots of changelog includes ([#634](https://github.com/robert-sjoblom/pg-migration-lint/issues/634)) ([3e8aa5f](https://github.com/robert-sjoblom/pg-migration-lint/commit/3e8aa5f8b6089731c31d66acc431a216f59afa9a)), closes [#609](https://github.com/robert-sjoblom/pg-migration-lint/issues/609)
* **liquibase:** the bridge JAR is the only Liquibase loader ([#697](https://github.com/robert-sjoblom/pg-migration-lint/issues/697)) ([7fe69b0](https://github.com/robert-sjoblom/pg-migration-lint/commit/7fe69b03b7b037e088d86204af3972da0aa50c2b)), closes [#644](https://github.com/robert-sjoblom/pg-migration-lint/issues/644)
* **output:** print findings as text on stdout by default ([#584](https://github.com/robert-sjoblom/pg-migration-lint/issues/584)) ([d56a27d](https://github.com/robert-sjoblom/pg-migration-lint/commit/d56a27db1d99345a8ecdd9ab45ce97102123fdd1)), closes [#573](https://github.com/robert-sjoblom/pg-migration-lint/issues/573)
* **output:** remove the SonarQube output format ([#522](https://github.com/robert-sjoblom/pg-migration-lint/issues/522)) ([4b9d9dc](https://github.com/robert-sjoblom/pg-migration-lint/commit/4b9d9dcbd5aa3b02b1565925da7a73bcb09a972c))
* **parser:** report a statement that fails to parse and lint the rest of its file ([#602](https://github.com/robert-sjoblom/pg-migration-lint/issues/602)) ([061de87](https://github.com/robert-sjoblom/pg-migration-lint/commit/061de8743b9cabf3abb3c6d45ef7e26219a027ef)), closes [#352](https://github.com/robert-sjoblom/pg-migration-lint/issues/352)
* **pgm006:** report a known volatile default on ADD COLUMN at CRITICAL ([#587](https://github.com/robert-sjoblom/pg-migration-lint/issues/587)) ([5494b7f](https://github.com/robert-sjoblom/pg-migration-lint/commit/5494b7f0b219d769ddcbdf3d156dd069eaf2c2b2)), closes [#563](https://github.com/robert-sjoblom/pg-migration-lint/issues/563)
* **pgm010:** report only when other columns of the unique constraint remain ([#591](https://github.com/robert-sjoblom/pg-migration-lint/issues/591)) ([0e8be2c](https://github.com/robert-sjoblom/pg-migration-lint/commit/0e8be2c89f7d4c6ce5bf361c3ff09899c485ba80)), closes [#570](https://github.com/robert-sjoblom/pg-migration-lint/issues/570)
* **pgm024:** report one locked parent at MAJOR, several in one transaction at CRITICAL ([#590](https://github.com/robert-sjoblom/pg-migration-lint/issues/590)) ([5736a37](https://github.com/robert-sjoblom/pg-migration-lint/commit/5736a37ae11c8de28e5e732249b0ff010fadf03e)), closes [#564](https://github.com/robert-sjoblom/pg-migration-lint/issues/564)
* **pgm107:** report only a single-column key fed by a sequence or identity ([#601](https://github.com/robert-sjoblom/pg-migration-lint/issues/601)) ([fd48059](https://github.com/robert-sjoblom/pg-migration-lint/commit/fd48059dce6c3b7690466cef6334d144c4375680)), closes [#565](https://github.com/robert-sjoblom/pg-migration-lint/issues/565) [#391](https://github.com/robert-sjoblom/pg-migration-lint/issues/391)
* **pgm508:** raise PGM508 to MINOR ([#592](https://github.com/robert-sjoblom/pg-migration-lint/issues/592)) ([cdfd898](https://github.com/robert-sjoblom/pg-migration-lint/commit/cdfd8987e2177ff03cfd469415e18f6b77a71dd5)), closes [#561](https://github.com/robert-sjoblom/pg-migration-lint/issues/561)
* **release:** the binary archive carries the licence texts ([#941](https://github.com/robert-sjoblom/pg-migration-lint/issues/941)) ([8d48bb6](https://github.com/robert-sjoblom/pg-migration-lint/commit/8d48bb6251840c175c7ebcd4ff1c332c473dbb79)), closes [#936](https://github.com/robert-sjoblom/pg-migration-lint/issues/936)
* **release:** the binary archive has a new name from 3.0.0 on ([#889](https://github.com/robert-sjoblom/pg-migration-lint/issues/889)) ([4ffb95e](https://github.com/robert-sjoblom/pg-migration-lint/commit/4ffb95e673c7472ae72e3ece37c19219a6206c7a)), closes [#888](https://github.com/robert-sjoblom/pg-migration-lint/issues/888)
* **rules:** fold PGM026 into PGM024 ([#552](https://github.com/robert-sjoblom/pg-migration-lint/issues/552)) ([e737942](https://github.com/robert-sjoblom/pg-migration-lint/commit/e737942850013485cfee2b5feff0c5ce61b51094))
* **rules:** lower PGM002 to MAJOR ([#581](https://github.com/robert-sjoblom/pg-migration-lint/issues/581)) ([460229e](https://github.com/robert-sjoblom/pg-migration-lint/commit/460229e8a0becbd6cfcb50103d41dcb44862a030))
* **rules:** make PGM108 opt-in ([#547](https://github.com/robert-sjoblom/pg-migration-lint/issues/547)) ([63b860f](https://github.com/robert-sjoblom/pg-migration-lint/commit/63b860f5b75109df7d6fc17f64cae5952cd46ccf))
* **rules:** merge PGM202 into PGM201 and PGM204 into PGM203 ([#605](https://github.com/robert-sjoblom/pg-migration-lint/issues/605)) ([db04f5a](https://github.com/robert-sjoblom/pg-migration-lint/commit/db04f5afdbfc6d0ab80116954c5995abdc52b12d)), closes [#568](https://github.com/robert-sjoblom/pg-migration-lint/issues/568)
* **rules:** merge PGM303 into PGM302 and report UPDATE or DELETE without WHERE at MAJOR ([#588](https://github.com/robert-sjoblom/pg-migration-lint/issues/588)) ([0b289ac](https://github.com/robert-sjoblom/pg-migration-lint/commit/0b289ac42a9fd20362465f0d90487b9982c72fe1)), closes [#567](https://github.com/robert-sjoblom/pg-migration-lint/issues/567)
* **rules:** PGM006 and PGM509 use the functions and reserved words of PostgreSQL 19 ([#668](https://github.com/robert-sjoblom/pg-migration-lint/issues/668)) ([c11e302](https://github.com/robert-sjoblom/pg-migration-lint/commit/c11e302a27e172a92bae7fc466e1b0afba0ca25b)), closes [#654](https://github.com/robert-sjoblom/pg-migration-lint/issues/654)
* **rules:** raise PGM016 to CRITICAL ([#582](https://github.com/robert-sjoblom/pg-migration-lint/issues/582)) ([71c61be](https://github.com/robert-sjoblom/pg-migration-lint/commit/71c61be2e473a3e04ef54b652a7bc9d16588ba73))
* **rules:** raise PGM504 and PGM505 to MAJOR ([#579](https://github.com/robert-sjoblom/pg-migration-lint/issues/579)) ([a47d13c](https://github.com/robert-sjoblom/pg-migration-lint/commit/a47d13cafd8cb7c2f48e7658313114c9604031c4))
* **rules:** remove PGM012 ([#539](https://github.com/robert-sjoblom/pg-migration-lint/issues/539)) ([5d7c192](https://github.com/robert-sjoblom/pg-migration-lint/commit/5d7c19216be17199ae2ddef4ed8f79ede3a05fdc))
* **rules:** remove PGM023 ([#534](https://github.com/robert-sjoblom/pg-migration-lint/issues/534)) ([cc15577](https://github.com/robert-sjoblom/pg-migration-lint/commit/cc15577c18303e88277fa1419de5d24e1a4afc0a))
* **rules:** remove PGM025 ([#540](https://github.com/robert-sjoblom/pg-migration-lint/issues/540)) ([85a5cc1](https://github.com/robert-sjoblom/pg-migration-lint/commit/85a5cc19bd39d15e537767428b6aa36df2e03954))
* **rules:** remove PGM027 ([#558](https://github.com/robert-sjoblom/pg-migration-lint/issues/558)) ([8d5d2c1](https://github.com/robert-sjoblom/pg-migration-lint/commit/8d5d2c1a5087180e6bc101af891f291f61f5e6c5))
* **rules:** remove PGM301 ([#542](https://github.com/robert-sjoblom/pg-migration-lint/issues/542)) ([73591a0](https://github.com/robert-sjoblom/pg-migration-lint/commit/73591a0d3449d28964e525227547b28b3030ece7))
* **rules:** remove PGM507 ([#541](https://github.com/robert-sjoblom/pg-migration-lint/issues/541)) ([3a92874](https://github.com/robert-sjoblom/pg-migration-lint/commit/3a92874fe4df280fc45926e6c8f3dc181cde9f79))
* **rules:** treat a table the history never creates as an existing table ([#598](https://github.com/robert-sjoblom/pg-migration-lint/issues/598)) ([39b2a02](https://github.com/robert-sjoblom/pg-migration-lint/commit/39b2a02457be246301a62928f82a2e4b3817d2c1)), closes [#572](https://github.com/robert-sjoblom/pg-migration-lint/issues/572)
* **severity:** remove the blocker severity ([#615](https://github.com/robert-sjoblom/pg-migration-lint/issues/615)) ([efcc27e](https://github.com/robert-sjoblom/pg-migration-lint/commit/efcc27ef5579efe25b930de097bd598c8948053f)), closes [#475](https://github.com/robert-sjoblom/pg-migration-lint/issues/475)


### Bug Fixes

* **action:** a branch or commit SHA ref installs the newest release of the action's own major ([#613](https://github.com/robert-sjoblom/pg-migration-lint/issues/613)) ([ade5db1](https://github.com/robert-sjoblom/pg-migration-lint/commit/ade5db10e0d36ae9ab7ae417bc54fbf0e0968168)), closes [#608](https://github.com/robert-sjoblom/pg-migration-lint/issues/608)
* **action:** a SHA or branch ref installs exactly the release its Cargo.toml names ([#637](https://github.com/robert-sjoblom/pg-migration-lint/issues/637)) ([348b17f](https://github.com/robert-sjoblom/pg-migration-lint/commit/348b17ffbb4e97fc3eb126ebe148ceb451b2120b)), closes [#635](https://github.com/robert-sjoblom/pg-migration-lint/issues/635)
* **action:** fail on a manifest with multi-line strings instead of reading a wrong major ([#633](https://github.com/robert-sjoblom/pg-migration-lint/issues/633)) ([0162599](https://github.com/robert-sjoblom/pg-migration-lint/commit/01625995eb4b68e19f7de1b022e746170c244e25)), closes [#620](https://github.com/robert-sjoblom/pg-migration-lint/issues/620)
* **action:** never install an archive that was not verified ([#629](https://github.com/robert-sjoblom/pg-migration-lint/issues/629)) ([28eee8e](https://github.com/robert-sjoblom/pg-migration-lint/commit/28eee8eb01821ebcfe39fd1f1478a1f41e14e54c)), closes [#619](https://github.com/robert-sjoblom/pg-migration-lint/issues/619)
* **action:** the error for a malformed version input gives a 3.x example ([#940](https://github.com/robert-sjoblom/pg-migration-lint/issues/940)) ([95674b7](https://github.com/robert-sjoblom/pg-migration-lint/commit/95674b7eea77fac48f4f3b91b3b58bc1a1a0e9e5)), closes [#939](https://github.com/robert-sjoblom/pg-migration-lint/issues/939)
* **bridge:** bundle Liquibase 4.33.0 (Apache-2.0) instead of 5.0.1 (FSL) ([#692](https://github.com/robert-sjoblom/pg-migration-lint/issues/692)) ([01df28c](https://github.com/robert-sjoblom/pg-migration-lint/commit/01df28c12fe619e4f354529def216f9d6cdc5922)), closes [#655](https://github.com/robert-sjoblom/pg-migration-lint/issues/655)
* **bridge:** carry the licence texts and notices of the bundled libraries in the JAR ([#705](https://github.com/robert-sjoblom/pg-migration-lint/issues/705)) ([1dce56e](https://github.com/robert-sjoblom/pg-migration-lint/commit/1dce56e2ca853a41bf26146e00a46cbef1fc3889)), closes [#691](https://github.com/robert-sjoblom/pg-migration-lint/issues/691)
* **bridge:** compile against the Java 17 API ([#713](https://github.com/robert-sjoblom/pg-migration-lint/issues/713)) ([a456f85](https://github.com/robert-sjoblom/pg-migration-lint/commit/a456f850a99b7914f5a1620e6a39e809e70420a9)), closes [#710](https://github.com/robert-sjoblom/pg-migration-lint/issues/710)
* **bridge:** Dockerfile.test compares the bridge with the committed golden file ([#773](https://github.com/robert-sjoblom/pg-migration-lint/issues/773)) ([fb3b748](https://github.com/robert-sjoblom/pg-migration-lint/commit/fb3b748c0d2b7af5039505c5f95c11eae5dc12b4)), closes [#733](https://github.com/robert-sjoblom/pg-migration-lint/issues/733)
* **bridge:** keep what the JVM prints by itself off the stdout the linter parses ([#754](https://github.com/robert-sjoblom/pg-migration-lint/issues/754)) ([27f0465](https://github.com/robert-sjoblom/pg-migration-lint/commit/27f0465285b74b972eac8517a30c5d5a5829636b)), closes [#731](https://github.com/robert-sjoblom/pg-migration-lint/issues/731)
* **bridge:** lint a changelog that sets logicalFilePath under its real file ([#708](https://github.com/robert-sjoblom/pg-migration-lint/issues/708)) ([946635f](https://github.com/robert-sjoblom/pg-migration-lint/commit/946635fb6fa55945699ab214c3069a2dddb30ff4))
* **bridge:** Liquibase's INFO log lines are no longer printed on stderr ([#966](https://github.com/robert-sjoblom/pg-migration-lint/issues/966)) ([9b00ec2](https://github.com/robert-sjoblom/pg-migration-lint/commit/9b00ec25a043bb85e0afcd3d015771d1553fbdd1)), closes [#963](https://github.com/robert-sjoblom/pg-migration-lint/issues/963)
* **bridge:** list the foreign keys of a createTable in column order ([#694](https://github.com/robert-sjoblom/pg-migration-lint/issues/694)) ([e6a1ba3](https://github.com/robert-sjoblom/pg-migration-lint/commit/e6a1ba383143631db2a9866e0e2deb16c77e6de6)), closes [#656](https://github.com/robert-sjoblom/pg-migration-lint/issues/656)
* **bridge:** never run a command or custom code of a changelog while generating SQL ([#641](https://github.com/robert-sjoblom/pg-migration-lint/issues/641)) ([fd3e604](https://github.com/robert-sjoblom/pg-migration-lint/commit/fd3e6045f13de6a7b2ef4383bd6e8b4fecda48a3))
* **bridge:** read and write UTF-8 whatever the locale ([#707](https://github.com/robert-sjoblom/pg-migration-lint/issues/707)) ([7c764fb](https://github.com/robert-sjoblom/pg-migration-lint/commit/7c764fb6bc6c021794dff185bc379dfd58c5c53b))
* **bridge:** read the SQL of sqlFile, createProcedure and createView changes ([#695](https://github.com/robert-sjoblom/pg-migration-lint/issues/695)) ([42aa355](https://github.com/robert-sjoblom/pg-migration-lint/commit/42aa3554260243c34778263e028bf8d300211a68))
* **bridge:** report formatted SQL, YAML and JSON statements on their lines of the changelog file ([#640](https://github.com/robert-sjoblom/pg-migration-lint/issues/640)) ([580f7b0](https://github.com/robert-sjoblom/pg-migration-lint/commit/580f7b0b1632201c430748338fc61e9c30402825)), closes [#612](https://github.com/robert-sjoblom/pg-migration-lint/issues/612)
* **bridge:** say what to do about a path written with classpath: ([#719](https://github.com/robert-sjoblom/pg-migration-lint/issues/719)) ([f48a577](https://github.com/robert-sjoblom/pg-migration-lint/commit/f48a5771d4ab7a88ea85bbddbf571ebc17713cf3)), closes [#626](https://github.com/robert-sjoblom/pg-migration-lint/issues/626)
* **bridge:** skip a change whose SQL the bridge does not have, not its whole changeset ([#642](https://github.com/robert-sjoblom/pg-migration-lint/issues/642)) ([1d87631](https://github.com/robert-sjoblom/pg-migration-lint/commit/1d8763194c4bbdfed280482a839aceeb944717ef)), closes [#594](https://github.com/robert-sjoblom/pg-migration-lint/issues/594)
* **catalog:** record serial and identity columns as NOT NULL ([#672](https://github.com/robert-sjoblom/pg-migration-lint/issues/672)) ([26faafb](https://github.com/robert-sjoblom/pg-migration-lint/commit/26faafb83e3fbbfe311894edab87d813b272ead0))
* **catalog:** record the columns of every primary key as NOT NULL ([#673](https://github.com/robert-sjoblom/pg-migration-lint/issues/673)) ([d178fa9](https://github.com/robert-sjoblom/pg-migration-lint/commit/d178fa9b5f50e0351b8e42b3f129f3d430478f4c))
* **catalog:** replay warnings name the file and line of the statement ([#953](https://github.com/robert-sjoblom/pg-migration-lint/issues/953)) ([2393110](https://github.com/robert-sjoblom/pg-migration-lint/commit/23931109affe932720530aea8c26c44681f32808)), closes [#949](https://github.com/robert-sjoblom/pg-migration-lint/issues/949)
* **cli:** --list-rules aligns the severity column ([#828](https://github.com/robert-sjoblom/pg-migration-lint/issues/828)) ([01cb157](https://github.com/robert-sjoblom/pg-migration-lint/commit/01cb1579e2c6d179a73575c7392ebdabcec7487d)), closes [#771](https://github.com/robert-sjoblom/pg-migration-lint/issues/771)
* **cli:** a changed file selects a migration only when it names that file ([#762](https://github.com/robert-sjoblom/pg-migration-lint/issues/762)) ([631c57b](https://github.com/robert-sjoblom/pg-migration-lint/commit/631c57b2d5ea1f5d72a406acf00eff408749ab8f))
* **cli:** a flat-mode flag before github-review is a usage error ([#859](https://github.com/robert-sjoblom/pg-migration-lint/issues/859)) ([256f91c](https://github.com/robert-sjoblom/pg-migration-lint/commit/256f91cc6e99efbfcae4741d26f397c39c343f3c))
* **cli:** read rule IDs in any letter case ([#481](https://github.com/robert-sjoblom/pg-migration-lint/issues/481)) ([73faab1](https://github.com/robert-sjoblom/pg-migration-lint/commit/73faab12d104be76c122463cb66ff196cd2bae63)), closes [#480](https://github.com/robert-sjoblom/pg-migration-lint/issues/480)
* **cli:** reject an unknown output format instead of writing no report ([#487](https://github.com/robert-sjoblom/pg-migration-lint/issues/487)) ([0af8ee5](https://github.com/robert-sjoblom/pg-migration-lint/commit/0af8ee584c321ec3ff0dbb4e53592a7e57615607)), closes [#474](https://github.com/robert-sjoblom/pg-migration-lint/issues/474)
* **cli:** the github-review help no longer shows developer notes ([#938](https://github.com/robert-sjoblom/pg-migration-lint/issues/938)) ([935f5a0](https://github.com/robert-sjoblom/pg-migration-lint/commit/935f5a09fe5f45ecf16d5cc36d18f3acb09e5a5a)), closes [#937](https://github.com/robert-sjoblom/pg-migration-lint/issues/937)
* **cli:** warn about a changed migration file that matches no migration ([#617](https://github.com/robert-sjoblom/pg-migration-lint/issues/617)) ([060c85f](https://github.com/robert-sjoblom/pg-migration-lint/commit/060c85f391009bfc57bdf3fab8b6876c6e19699c)), closes [#490](https://github.com/robert-sjoblom/pg-migration-lint/issues/490)
* **config:** an empty output.formats is a config error ([#821](https://github.com/robert-sjoblom/pg-migration-lint/issues/821)) ([0973933](https://github.com/robert-sjoblom/pg-migration-lint/commit/09739338accb82562c66deb435ddfd238494f04e))
* **config:** reject an unknown strategy instead of falling back ([#488](https://github.com/robert-sjoblom/pg-migration-lint/issues/488)) ([aa449d5](https://github.com/robert-sjoblom/pg-migration-lint/commit/aa449d5d6029bba3db855c4bc8873363e123126b))
* **config:** reject unknown sections and keys in the config file ([#489](https://github.com/robert-sjoblom/pg-migration-lint/issues/489)) ([842e675](https://github.com/robert-sjoblom/pg-migration-lint/commit/842e675cb9921767a78a2cacdbc63ec6c6466a04)), closes [#472](https://github.com/robert-sjoblom/pg-migration-lint/issues/472)
* **config:** the warning for a merged rule names the rule it was merged into ([#825](https://github.com/robert-sjoblom/pg-migration-lint/issues/825)) ([228c954](https://github.com/robert-sjoblom/pg-migration-lint/commit/228c9549597d8ff346466a3eb5bf8f3e3bea47c5)), closes [#585](https://github.com/robert-sjoblom/pg-migration-lint/issues/585)
* **config:** the warning for PGM026 no longer says to disable PGM024 ([#897](https://github.com/robert-sjoblom/pg-migration-lint/issues/897)) ([06c85d4](https://github.com/robert-sjoblom/pg-migration-lint/commit/06c85d4304be2ae0abd6d97c0f801dd68d65da58)), closes [#892](https://github.com/robert-sjoblom/pg-migration-lint/issues/892)
* **docker:** Dockerfile.test runs the clippy command of CI ([#777](https://github.com/robert-sjoblom/pg-migration-lint/issues/777)) ([a80ea7c](https://github.com/robert-sjoblom/pg-migration-lint/commit/a80ea7c36b1ad74cdaad54a8f7670cbab83f0e49)), closes [#742](https://github.com/robert-sjoblom/pg-migration-lint/issues/742)
* **github-review:** keep the comments of other jobs on the same pull request ([#636](https://github.com/robert-sjoblom/pg-migration-lint/issues/636)) ([5c9cfc7](https://github.com/robert-sjoblom/pg-migration-lint/commit/5c9cfc742807cffd0c14198c185648a916ef1eb0)), closes [#614](https://github.com/robert-sjoblom/pg-migration-lint/issues/614)
* **github-review:** reconcile pull request comments instead of reposting them ([#628](https://github.com/robert-sjoblom/pg-migration-lint/issues/628)) ([a61c57f](https://github.com/robert-sjoblom/pg-migration-lint/commit/a61c57fa673b16b55dc8a4b4d742c63b8c7171cb)), closes [#382](https://github.com/robert-sjoblom/pg-migration-lint/issues/382)
* **github-review:** the summary comment names files as the inline comments do ([#824](https://github.com/robert-sjoblom/pg-migration-lint/issues/824)) ([482df2b](https://github.com/robert-sjoblom/pg-migration-lint/commit/482df2b05d4357f1b19e6f2b0dd33580b1db70f9)), closes [#784](https://github.com/robert-sjoblom/pg-migration-lint/issues/784)
* **github-review:** treat a 429 from GitHub as the rate limit it is ([#827](https://github.com/robert-sjoblom/pg-migration-lint/issues/827)) ([b1fd0d7](https://github.com/robert-sjoblom/pg-migration-lint/commit/b1fd0d77124c2f28c1e35046eb58ba834072bf3d))
* **github:** send the POST that creates a review or a summary comment once ([#806](https://github.com/robert-sjoblom/pg-migration-lint/issues/806)) ([580668a](https://github.com/robert-sjoblom/pg-migration-lint/commit/580668a3c99af10305916505a313a73f73f0138e)), closes [#785](https://github.com/robert-sjoblom/pg-migration-lint/issues/785)
* **github:** stop pointing fork pull requests to pull_request_target ([#717](https://github.com/robert-sjoblom/pg-migration-lint/issues/717)) ([a2a8320](https://github.com/robert-sjoblom/pg-migration-lint/commit/a2a8320bf0eec4cd9276775686e0edc9631dbdb1)), closes [#714](https://github.com/robert-sjoblom/pg-migration-lint/issues/714)
* **license:** make LICENSE-APACHE the published text of the Apache License 2.0 ([#706](https://github.com/robert-sjoblom/pg-migration-lint/issues/706)) ([b0c6264](https://github.com/robert-sjoblom/pg-migration-lint/commit/b0c62643d2eb2c31d6e2f3c4fa126e81204d081a)), closes [#704](https://github.com/robert-sjoblom/pg-migration-lint/issues/704)
* **liquibase:** keep the environment out of changelogs unless pass_env lists a variable ([#671](https://github.com/robert-sjoblom/pg-migration-lint/issues/671)) ([d4511de](https://github.com/robert-sjoblom/pg-migration-lint/commit/d4511deed47231a39bcafb2ee0ab5174f3f101bf))
* **liquibase:** read only files of the project from changelog paths and migration directories ([#689](https://github.com/robert-sjoblom/pg-migration-lint/issues/689)) ([a05b2aa](https://github.com/robert-sjoblom/pg-migration-lint/commit/a05b2aa92469b41b3e578bc1c0dd4f69a31c0233))
* **liquibase:** stop a bridge run that hangs or prints without end ([#709](https://github.com/robert-sjoblom/pg-migration-lint/issues/709)) ([ec405a2](https://github.com/robert-sjoblom/pg-migration-lint/commit/ec405a27ce79c35da2823b1c8f670526fe2e86bf))
* **output:** neutralise control characters, workflow commands and Markdown from migrations ([#712](https://github.com/robert-sjoblom/pg-migration-lint/issues/712)) ([915a601](https://github.com/robert-sjoblom/pg-migration-lint/commit/915a60161c339ad2fe5665d994bc8de1c9fc257b))
* **output:** write the report only inside the project, never through a symbolic link ([#721](https://github.com/robert-sjoblom/pg-migration-lint/issues/721)) ([6071020](https://github.com/robert-sjoblom/pg-migration-lint/commit/6071020443e3fdf43a01ff4fe7a163775c85e7f4))
* **parser:** read serial2, serial4 and serial8 as serial columns ([#819](https://github.com/robert-sjoblom/pg-migration-lint/issues/819)) ([1f1f31f](https://github.com/robert-sjoblom/pg-migration-lint/commit/1f1f31f78bdec02c703b5b83df6020f460de719e)), closes [#392](https://github.com/robert-sjoblom/pg-migration-lint/issues/392)
* **parser:** replay DETACH PARTITION ... FINALIZE as a detach ([#643](https://github.com/robert-sjoblom/pg-migration-lint/issues/643)) ([2b950a3](https://github.com/robert-sjoblom/pg-migration-lint/commit/2b950a39248190646acb44bb2a061a01021a8563)), closes [#621](https://github.com/robert-sjoblom/pg-migration-lint/issues/621)
* **pgm001:** the text gives the real reason a new table is not reported ([#918](https://github.com/robert-sjoblom/pg-migration-lint/issues/918)) ([511604c](https://github.com/robert-sjoblom/pg-migration-lint/commit/511604c13ac3f12c33246c991d974fac051dae80)), closes [#917](https://github.com/robert-sjoblom/pg-migration-lint/issues/917)
* **pgm006:** report a volatile call anywhere in a default expression ([#456](https://github.com/robert-sjoblom/pg-migration-lint/issues/456)) ([f55cd66](https://github.com/robert-sjoblom/pg-migration-lint/commit/f55cd66cdfa6f94cc2e3b37b7190d2e78ab16d3e))
* **pgm006:** report ADD COLUMN of an identity or stored generated column on an existing table ([#630](https://github.com/robert-sjoblom/pg-migration-lint/issues/630)) ([43ff659](https://github.com/robert-sjoblom/pg-migration-lint/commit/43ff6593a4a4ae7d7a2269664c711d609d9f149e)), closes [#399](https://github.com/robert-sjoblom/pg-migration-lint/issues/399)
* **pgm006:** report ALTER COLUMN ... SET EXPRESSION on an existing table ([#665](https://github.com/robert-sjoblom/pg-migration-lint/issues/665)) ([9b685de](https://github.com/robert-sjoblom/pg-migration-lint/commit/9b685deeacc6adf1000a31497480805c75d57f26)), closes [#627](https://github.com/robert-sjoblom/pg-migration-lint/issues/627)
* **pgm007:** array type changes are judged as array types ([#457](https://github.com/robert-sjoblom/pg-migration-lint/issues/457)) ([6609b32](https://github.com/robert-sjoblom/pg-migration-lint/commit/6609b32700331cf330a8b55658d83d346dc368aa))
* **pgm007:** read the column's old type from the schema just before the statement ([#842](https://github.com/robert-sjoblom/pg-migration-lint/issues/842)) ([e15c362](https://github.com/robert-sjoblom/pg-migration-lint/commit/e15c3627fe1ed372f01cb461427e595a27415be7))
* **pgm007:** report ALTER COLUMN TYPE with a USING expression ([#459](https://github.com/robert-sjoblom/pg-migration-lint/issues/459)) ([7882f7b](https://github.com/robert-sjoblom/pg-migration-lint/commit/7882f7bd6dccc21cdb407e3ecc748cc0bff67559)), closes [#451](https://github.com/robert-sjoblom/pg-migration-lint/issues/451)
* **pgm007:** say plainly that a USING of just the column changes nothing ([#924](https://github.com/robert-sjoblom/pg-migration-lint/issues/924)) ([ae33bb6](https://github.com/robert-sjoblom/pg-migration-lint/commit/ae33bb6ea08f8f921a8a36c2735ec78fa2a190d6)), closes [#923](https://github.com/robert-sjoblom/pg-migration-lint/issues/923)
* **pgm007:** say what timestamp to timestamptz does to the table and its indexes ([#834](https://github.com/robert-sjoblom/pg-migration-lint/issues/834)) ([9446a5c](https://github.com/robert-sjoblom/pg-migration-lint/commit/9446a5c443a5e200d5327b300ada791422b03231)), closes [#833](https://github.com/robert-sjoblom/pg-migration-lint/issues/833)
* **pgm007:** timestamp to timestamptz is MAJOR when the column is indexed ([#838](https://github.com/robert-sjoblom/pg-migration-lint/issues/838)) ([c523062](https://github.com/robert-sjoblom/pg-migration-lint/commit/c523062f821b2ea3af5bb0b2b775146b51422c8c))
* **pgm007:** timestamp to timestamptz(n) that rewrites the table is reported as a rewrite ([#839](https://github.com/robert-sjoblom/pg-migration-lint/issues/839)) ([b0a48b5](https://github.com/robert-sjoblom/pg-migration-lint/commit/b0a48b5986d646bc7b0ebe7062ac85d21d6b2c95))
* **pgm011:** a new primary key on a table renamed after the drop gets the new-key message ([#980](https://github.com/robert-sjoblom/pg-migration-lint/issues/980)) ([b76b63e](https://github.com/robert-sjoblom/pg-migration-lint/commit/b76b63e8ddb662a721b976fb270213bb4dfdb275))
* **pgm011:** a primary key added by a later changeset of the same file gets the new-key message ([#976](https://github.com/robert-sjoblom/pg-migration-lint/issues/976)) ([4413f8e](https://github.com/robert-sjoblom/pg-migration-lint/commit/4413f8ecf39c99493a739197c74f66eabe02d4d7))
* **pgm011:** the message no longer says the table has no key when the migration adds one ([#948](https://github.com/robert-sjoblom/pg-migration-lint/issues/948)) ([587896b](https://github.com/robert-sjoblom/pg-migration-lint/commit/587896b9d13843c992629d983ed65acef1fe82ff)), closes [#947](https://github.com/robert-sjoblom/pg-migration-lint/issues/947)
* **pgm013:** do not report SET NOT NULL on a column that is already NOT NULL ([#822](https://github.com/robert-sjoblom/pg-migration-lint/issues/822)) ([64962a6](https://github.com/robert-sjoblom/pg-migration-lint/commit/64962a699cbef729d47e6cd3833474eacad2b2f6)), closes [#397](https://github.com/robert-sjoblom/pg-migration-lint/issues/397)
* **pgm016,pgm017:** give advice that works on a partitioned table ([#462](https://github.com/robert-sjoblom/pg-migration-lint/issues/462)) ([529c58e](https://github.com/robert-sjoblom/pg-migration-lint/commit/529c58e0c53ab21ab8ab2e0b34080e22535a75be)), closes [#452](https://github.com/robert-sjoblom/pg-migration-lint/issues/452)
* **pgm018:** the text no longer says CLUSTER has no online alternative ([#911](https://github.com/robert-sjoblom/pg-migration-lint/issues/911)) ([42dc18a](https://github.com/robert-sjoblom/pg-migration-lint/commit/42dc18a352ef554d37ef05fe7aad2616d0496623))
* **pgm022:** name the locks a plain REINDEX really takes ([#905](https://github.com/robert-sjoblom/pg-migration-lint/issues/905)) ([b5fc307](https://github.com/robert-sjoblom/pg-migration-lint/commit/b5fc3072558df324a54594a8b37bcb8c9b96f0c8)), closes [#904](https://github.com/robert-sjoblom/pg-migration-lint/issues/904)
* **pgm022:** REINDEX on PG 18+ keeps the counts of a table with autovacuum off ([#910](https://github.com/robert-sjoblom/pg-migration-lint/issues/910)) ([252a507](https://github.com/robert-sjoblom/pg-migration-lint/commit/252a5077424010be161454769165488eca798914)), closes [#907](https://github.com/robert-sjoblom/pg-migration-lint/issues/907)
* **pgm101:** the text says what is wrong with timestamp ([#920](https://github.com/robert-sjoblom/pg-migration-lint/issues/920)) ([d0b5eef](https://github.com/robert-sjoblom/pg-migration-lint/commit/d0b5eefcfb69cf041f4005cba5423fa8658e3185)), closes [#919](https://github.com/robert-sjoblom/pg-migration-lint/issues/919)
* **pgm104:** the text no longer says money corrupts data ([#922](https://github.com/robert-sjoblom/pg-migration-lint/issues/922)) ([e0333e9](https://github.com/robert-sjoblom/pg-migration-lint/commit/e0333e94c8e66dc1d09c017d4584b37a549f1e5d)), closes [#921](https://github.com/robert-sjoblom/pg-migration-lint/issues/921)
* **pgm501:** count a covering index from a later changeset of the same file ([#603](https://github.com/robert-sjoblom/pg-migration-lint/issues/603)) ([b183dce](https://github.com/robert-sjoblom/pg-migration-lint/commit/b183dceb45cbe7f811f4decd931b26428f1d8fd6)), closes [#566](https://github.com/robert-sjoblom/pg-migration-lint/issues/566)
* **pgm501:** do not report a dropped covering index that a later changeset of the same file replaces ([#625](https://github.com/robert-sjoblom/pg-migration-lint/issues/625)) ([073bd6d](https://github.com/robert-sjoblom/pg-migration-lint/commit/073bd6d8f0a3e68789384491d1289b72a8db8838)), closes [#597](https://github.com/robert-sjoblom/pg-migration-lint/issues/597)
* **pgm502:** a primary key added by a later changeset of the same file counts ([#971](https://github.com/robert-sjoblom/pg-migration-lint/issues/971)) ([6828f0a](https://github.com/robert-sjoblom/pg-migration-lint/commit/6828f0a05fdd9f19dc801127e4961f25c0230caa))
* **pgm502:** a TimescaleDB hypertable without a primary key is not reported ([#965](https://github.com/robert-sjoblom/pg-migration-lint/issues/965)) ([7e60002](https://github.com/robert-sjoblom/pg-migration-lint/commit/7e600026665ab07dc2ef8872d766871137cd9787)), closes [#960](https://github.com/robert-sjoblom/pg-migration-lint/issues/960)
* **pgm502:** report a partitioned table without a primary key once, not once per partition ([#616](https://github.com/robert-sjoblom/pg-migration-lint/issues/616)) ([3f95263](https://github.com/robert-sjoblom/pg-migration-lint/commit/3f95263d4d684b28a32cf41b42b94e34168acb8a)), closes [#611](https://github.com/robert-sjoblom/pg-migration-lint/issues/611)
* **pgm504:** a table swap by two renames is not reported while the old name keeps a table ([#868](https://github.com/robert-sjoblom/pg-migration-lint/issues/868)) ([b8dbf2b](https://github.com/robert-sjoblom/pg-migration-lint/commit/b8dbf2b5956526cf6fa8e9e80e8b441a16556383))
* **pgm505:** do not report the rename of a column added in the same migration ([#596](https://github.com/robert-sjoblom/pg-migration-lint/issues/596)) ([14a296e](https://github.com/robert-sjoblom/pg-migration-lint/commit/14a296e27bb9f2c6da568dda68cd99517c387e8a)), closes [#574](https://github.com/robert-sjoblom/pg-migration-lint/issues/574)
* **pgm508:** compare sort order, operator class, collation and INCLUDE columns ([#427](https://github.com/robert-sjoblom/pg-migration-lint/issues/427)) ([a7455e2](https://github.com/robert-sjoblom/pg-migration-lint/commit/a7455e208e98f23671198c28c6a1f7cdb4f48c49)), closes [#403](https://github.com/robert-sjoblom/pg-migration-lint/issues/403)
* **pgm508:** report at most 11 findings per CREATE INDEX and cut long column lists ([#722](https://github.com/robert-sjoblom/pg-migration-lint/issues/722)) ([be1cf1b](https://github.com/robert-sjoblom/pg-migration-lint/commit/be1cf1b3023456b7e8c53df15ba0f34d7c1a30c4))
* **pgm508:** the text no longer says a redundant index doubles the I/O cost ([#916](https://github.com/robert-sjoblom/pg-migration-lint/issues/916)) ([997b8d7](https://github.com/robert-sjoblom/pg-migration-lint/commit/997b8d72d6cf4d41ad6496728f2ec8a2f5b643cd)), closes [#915](https://github.com/robert-sjoblom/pg-migration-lint/issues/915)
* **pipeline:** warn on stderr about a statement that fails to parse in a changed file when PGM902 is off ([#857](https://github.com/robert-sjoblom/pg-migration-lint/issues/857)) ([3b1317d](https://github.com/robert-sjoblom/pg-migration-lint/commit/3b1317d0cd5af972f4774a78a28bea19803f5673)), closes [#856](https://github.com/robert-sjoblom/pg-migration-lint/issues/856)
* **release:** the archive carries the licence texts of libpg_query and musl libc ([#979](https://github.com/robert-sjoblom/pg-migration-lint/issues/979)) ([c200615](https://github.com/robert-sjoblom/pg-migration-lint/commit/c200615ff5bcb795f22e04f4cbfcb671caf97ee6))
* **rules:** ALTER TABLE rules follow a table renamed earlier in the same file ([#844](https://github.com/robert-sjoblom/pg-migration-lint/issues/844)) ([ae903b2](https://github.com/robert-sjoblom/pg-migration-lint/commit/ae903b2dc9c9c35f2d26ca573270c808e1bc5654))
* **rules:** cut long lists of names in messages ([#753](https://github.com/robert-sjoblom/pg-migration-lint/issues/753)) ([7ea171d](https://github.com/robert-sjoblom/pg-migration-lint/commit/7ea171d96e74d2113bc71973f79724e662089861)), closes [#743](https://github.com/robert-sjoblom/pg-migration-lint/issues/743)
* **rules:** drop notes about PG versions older than the supported 14 ([#909](https://github.com/robert-sjoblom/pg-migration-lint/issues/909)) ([15e0a77](https://github.com/robert-sjoblom/pg-migration-lint/commit/15e0a77d09f87dded5218273ada8ffb6284aa91b))
* **rules:** DROP TABLE and TRUNCATE rules follow a table renamed earlier in the same file ([#845](https://github.com/robert-sjoblom/pg-migration-lint/issues/845)) ([a0a61f0](https://github.com/robert-sjoblom/pg-migration-lint/commit/a0a61f038e44ebc2cb3c349b7c0efc2070d057fc))
* **rules:** partition lock rules and PGM005 follow a table renamed earlier in the same file ([#849](https://github.com/robert-sjoblom/pg-migration-lint/issues/849)) ([cc8c7d1](https://github.com/robert-sjoblom/pg-migration-lint/commit/cc8c7d1fa0176900d43764fd8badda37630c777d))
* **rules:** the PGM015 and PGM017 messages for a constraint written inline in ADD COLUMN name that statement and a fix that works ([#964](https://github.com/robert-sjoblom/pg-migration-lint/issues/964)) ([4f493f8](https://github.com/robert-sjoblom/pg-migration-lint/commit/4f493f8251b3601f039dab496781768eb66987a9)), closes [#961](https://github.com/robert-sjoblom/pg-migration-lint/issues/961) [#962](https://github.com/robert-sjoblom/pg-migration-lint/issues/962)
* **rules:** the remaining rules follow a table renamed earlier in the same file ([#850](https://github.com/robert-sjoblom/pg-migration-lint/issues/850)) ([8ba43c1](https://github.com/robert-sjoblom/pg-migration-lint/commit/8ba43c19421b42941888e5ff998c2f2d4ac6ad70))


### Performance Improvements

* **catalog:** index taken names so a generated name is chosen without scanning the tables ([#770](https://github.com/robert-sjoblom/pg-migration-lint/issues/770)) ([5ccfa7a](https://github.com/robert-sjoblom/pg-migration-lint/commit/5ccfa7a5538a38279fdb8f7372f70fd85a91a249))
* **pgm501:** follow each foreign key through the unit without keeping every statement ([#778](https://github.com/robert-sjoblom/pg-migration-lint/issues/778)) ([33a958e](https://github.com/robert-sjoblom/pg-migration-lint/commit/33a958e66e7e9f4239410c07fcb05ebf9cc93fb5)), closes [#751](https://github.com/robert-sjoblom/pg-migration-lint/issues/751)
* **pipeline:** keep the catalog before a unit instead of copying it per linted unit ([#718](https://github.com/robert-sjoblom/pg-migration-lint/issues/718)) ([5c37993](https://github.com/robert-sjoblom/pg-migration-lint/commit/5c37993c5975f41fbe7da7a7a84e61f12f287d69))

## [2.17.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.16.2...v2.17.0) (2026-12-12)


### Features

* **action:** add a version input that chooses the release binary ([#390](https://github.com/robert-sjoblom/pg-migration-lint/issues/390)) ([aadea8d](https://github.com/robert-sjoblom/pg-migration-lint/commit/aadea8dbea09c166f8986c934ebdc395689e41d0))
* **action:** add Marketplace branding ([28da17e](https://github.com/robert-sjoblom/pg-migration-lint/commit/28da17ee16ca1ef77f69fcec57999bd7df1a81c9)), closes [#303](https://github.com/robert-sjoblom/pg-migration-lint/issues/303)
* **action:** moving v2 major tag and vN ref resolution ([#317](https://github.com/robert-sjoblom/pg-migration-lint/issues/317)) ([4287c5f](https://github.com/robert-sjoblom/pg-migration-lint/commit/4287c5f5f747fb027d448b9fd1cb3bfa009fece0)), closes [#305](https://github.com/robert-sjoblom/pg-migration-lint/issues/305)
* add PGM026 for several partitioned parents locked in one transaction ([#314](https://github.com/robert-sjoblom/pg-migration-lint/issues/314)) ([719d9e2](https://github.com/robert-sjoblom/pg-migration-lint/commit/719d9e24b58cb3d6f1992960bd4f0bff08a2bf9d)), closes [#308](https://github.com/robert-sjoblom/pg-migration-lint/issues/308)
* add PGM027 ([00378d7](https://github.com/robert-sjoblom/pg-migration-lint/commit/00378d71435e5928e4ffdced14591438b4f6f70d))
* **catalog:** schema-qualified relation keys and pg-generated names ([#257](https://github.com/robert-sjoblom/pg-migration-lint/issues/257)) ([90fb933](https://github.com/robert-sjoblom/pg-migration-lint/commit/90fb9331f4d4420b00d5cf7f0159c2cac1084a3e))
* group repeated findings of one rule per file ([a39be93](https://github.com/robert-sjoblom/pg-migration-lint/commit/a39be935635522f98e069d2ab7566edf8f731fe0)), closes [#294](https://github.com/robert-sjoblom/pg-migration-lint/issues/294)
* **input:** lint a down migration against the schema after its up ([#348](https://github.com/robert-sjoblom/pg-migration-lint/issues/348)) ([6463374](https://github.com/robert-sjoblom/pg-migration-lint/commit/6463374113a922403f7db98000764fe690260a64))
* **parser:** add TransactionControl IR node for BEGIN, COMMIT and ROLLBACK ([0cb66cf](https://github.com/robert-sjoblom/pg-migration-lint/commit/0cb66cf822f20ea5fb69c9e1e5e5dbf87d82a945)), closes [#306](https://github.com/robert-sjoblom/pg-migration-lint/issues/306)
* **parser:** upgrade pg_query to 18.1 and parse PG 18 table-level NOT NULL ([#335](https://github.com/robert-sjoblom/pg-migration-lint/issues/335)) ([462f153](https://github.com/robert-sjoblom/pg-migration-lint/commit/462f1534fa9d732ab2155f8a187be68b002b0823)), closes [#288](https://github.com/robert-sjoblom/pg-migration-lint/issues/288)
* **pgm003:** detect DETACH/REINDEX CONCURRENTLY in transactions ([2a4ba41](https://github.com/robert-sjoblom/pg-migration-lint/commit/2a4ba414f41cfb4af1448b5ce25763640a81873d))
* **pgm024:** add PGM024 rule for partition lock hazard ([#233](https://github.com/robert-sjoblom/pg-migration-lint/issues/233)) ([ab5590d](https://github.com/robert-sjoblom/pg-migration-lint/commit/ab5590dfc3712e1bf14d5211ba149b57b272302d))
* **pgm026:** count plain DETACH PARTITION and measure the lock claims ([f3b175b](https://github.com/robert-sjoblom/pg-migration-lint/commit/f3b175b9ba116ac1769982efb803c9cc188a0f42))
* **pgm027:** report CREATE INDEX onto a name already taken ([23fa5de](https://github.com/robert-sjoblom/pg-migration-lint/commit/23fa5dee8824dfd6e6416ac5c4941ff13d0cfbf7)), closes [#302](https://github.com/robert-sjoblom/pg-migration-lint/issues/302)
* **rules:** add PGM025 - DROP COLUMN silently removes EXCLUDE constraint ([#245](https://github.com/robert-sjoblom/pg-migration-lint/issues/245)) ([a145b4b](https://github.com/robert-sjoblom/pg-migration-lint/commit/a145b4b520207341a69420991cd2b77832450f2c))
* **rules:** add transaction windows to LintContext ([5c774ad](https://github.com/robert-sjoblom/pg-migration-lint/commit/5c774ad9201df3cc4ba8bb5edb1231459aaf7687)), closes [#307](https://github.com/robert-sjoblom/pg-migration-lint/issues/307)
* **rules:** defer rejected statements to PGM027 only while it is enabled ([#330](https://github.com/robert-sjoblom/pg-migration-lint/issues/330)) ([8422f74](https://github.com/robert-sjoblom/pg-migration-lint/commit/8422f74e76f76dfb321fa87ce561dea9022b6c61)), closes [#263](https://github.com/robert-sjoblom/pg-migration-lint/issues/263) [#264](https://github.com/robert-sjoblom/pg-migration-lint/issues/264)
* **rules:** disable idempotency rules by default ([e95b1e6](https://github.com/robert-sjoblom/pg-migration-lint/commit/e95b1e639a4b08a990d9250a7b9a860d2244573a))


### Bug Fixes

* **action:** fail early on runners that are not Linux x86_64 ([#310](https://github.com/robert-sjoblom/pg-migration-lint/issues/310)) ([1fbe29e](https://github.com/robert-sjoblom/pg-migration-lint/commit/1fbe29edede67985181c83a9023f031d9cab422e)), closes [#304](https://github.com/robert-sjoblom/pg-migration-lint/issues/304)
* **action:** never swap a pinned release or skip a listed checksum, and build releases with least privilege ([#384](https://github.com/robert-sjoblom/pg-migration-lint/issues/384)) ([1d95563](https://github.com/robert-sjoblom/pg-migration-lint/commit/1d955637b3966370030d89f98cc7cb86df07777b))
* **catalog:** back UNIQUE constraints with a synthetic index ([a4e3dd7](https://github.com/robert-sjoblom/pg-migration-lint/commit/a4e3dd7f0fdeadf91643ec48ac6ef338fce680b3))
* **catalog:** scope index names per schema and replay ALTER INDEX RENAME ([281e221](https://github.com/robert-sjoblom/pg-migration-lint/commit/281e2211e710d4fa84562106d24dcce4237de176))
* **catalog:** track EXCLUDE constraint columns ([191b14b](https://github.com/robert-sjoblom/pg-migration-lint/commit/191b14ba0f81428f0090a63ff5be932b0b35a4db))
* **ci:** correct generator scripts to avoid dates, add support for pg19 ([a6bde89](https://github.com/robert-sjoblom/pg-migration-lint/commit/a6bde8901d2be725c9a8861c8935677f710527f1))
* **cli:** --validate-config checks that the migration paths exist ([#485](https://github.com/robert-sjoblom/pg-migration-lint/issues/485)) ([c329216](https://github.com/robert-sjoblom/pg-migration-lint/commit/c329216ac5197e8691b6784f8ab97e378a60a56a))
* **cli:** make --list-rules show effective state under --config ([25d736a](https://github.com/robert-sjoblom/pg-migration-lint/commit/25d736a4baff6cb564d4cfaea2cc6388fa4f88e5))
* **cli:** print how many migration files were linted ([#494](https://github.com/robert-sjoblom/pg-migration-lint/issues/494)) ([9af7fc8](https://github.com/robert-sjoblom/pg-migration-lint/commit/9af7fc8983c172c4501100000bbfd65908445aa8))
* **cli:** print the cause of an error once ([#484](https://github.com/robert-sjoblom/pg-migration-lint/issues/484)) ([56ae8d4](https://github.com/robert-sjoblom/pg-migration-lint/commit/56ae8d44fec827d540a9628f096f68600c3222a9))
* **cli:** start every warning on stderr with Warning: ([#483](https://github.com/robert-sjoblom/pg-migration-lint/issues/483)) ([d8974da](https://github.com/robert-sjoblom/pg-migration-lint/commit/d8974dab91a5d23fb29d62082ebb907d5414576f))
* do not panic on a statement ending in a multibyte character, and default migrations.paths in a partial [migrations] section ([#380](https://github.com/robert-sjoblom/pg-migration-lint/issues/380)) ([f926c39](https://github.com/robert-sjoblom/pg-migration-lint/commit/f926c3992c55220ed4dce4233e1c662605375b55))
* **github-review:** keep findings visible when comments cannot be posted, and cap the summary comment ([#386](https://github.com/robert-sjoblom/pg-migration-lint/issues/386)) ([4936beb](https://github.com/robert-sjoblom/pg-migration-lint/commit/4936bebd5817a92a9076fb36c75fba4ef0e1027e))
* **github-review:** read the API base URL from GITHUB_API_URL for GitHub Enterprise Server ([#415](https://github.com/robert-sjoblom/pg-migration-lint/issues/415)) ([10e12eb](https://github.com/robert-sjoblom/pg-migration-lint/commit/10e12eb35445abe698eaa3e3bc897447cffa360c))
* **input:** detect down migrations with mixed-case SQL extensions ([#376](https://github.com/robert-sjoblom/pg-migration-lint/issues/376)) ([879cd3a](https://github.com/robert-sjoblom/pg-migration-lint/commit/879cd3aefa7943683c29991d045c53b12bcc497d))
* **input:** order migration files by filename with digit runs as numbers ([#468](https://github.com/robert-sjoblom/pg-migration-lint/issues/468)) ([9f93399](https://github.com/robert-sjoblom/pg-migration-lint/commit/9f93399ac7cdf434624548f2ef2ea1e873366c93))
* **input:** skip a UTF-8 byte order mark at the start of a migration file ([#469](https://github.com/robert-sjoblom/pg-migration-lint/issues/469)) ([b6c47ca](https://github.com/robert-sjoblom/pg-migration-lint/commit/b6c47cab756f3ee985e90bf8eb66400f2b4dba40))
* **liquibase:** report why each loader failed when the auto strategy fails ([#413](https://github.com/robert-sjoblom/pg-migration-lint/issues/413)) ([f18332d](https://github.com/robert-sjoblom/pg-migration-lint/commit/f18332db0e48c9ef7db8a82743f5b693c9bee8a3))
* minor fixes in preparation of schema layout rework ([#255](https://github.com/robert-sjoblom/pg-migration-lint/issues/255)) ([2a4e65b](https://github.com/robert-sjoblom/pg-migration-lint/commit/2a4e65b157d8d938bb70636e2b28e0bbd32761b1))
* **output:** report paths without ./, strip_prefix on that path, and valid SARIF uris ([#416](https://github.com/robert-sjoblom/pg-migration-lint/issues/416)) ([8ef35de](https://github.com/robert-sjoblom/pg-migration-lint/commit/8ef35de4a49768b1475efba87395e9fb46ca49e0))
* **parser:** index a file's newlines once instead of rescanning it for every statement ([#501](https://github.com/robert-sjoblom/pg-migration-lint/issues/501)) ([b9ce0dc](https://github.com/robert-sjoblom/pg-migration-lint/commit/b9ce0dc31037e18368da29e9789d63fcf45c2fc6))
* **parser:** keep byte offsets when uppercasing for table hints ([#297](https://github.com/robert-sjoblom/pg-migration-lint/issues/297)) ([0031aef](https://github.com/robert-sjoblom/pg-migration-lint/commit/0031aefc104e74ffa5700b731c89eafea5f990c9))
* **parser:** split quoted names in the table hint outside quotes ([#325](https://github.com/robert-sjoblom/pg-migration-lint/issues/325)) ([f7c5abe](https://github.com/robert-sjoblom/pg-migration-lint/commit/f7c5abef00c4d5576394e0f261ded48ce58a5a5e)), closes [#289](https://github.com/robert-sjoblom/pg-migration-lint/issues/289)
* **parser:** store parenthesized plain index column as a column ([42b4235](https://github.com/robert-sjoblom/pg-migration-lint/commit/42b4235d859bf844a99eb0d7f05990b5738338f7)), closes [#286](https://github.com/robert-sjoblom/pg-migration-lint/issues/286)
* **parser:** use the complete column walker for index and partition key expressions ([#321](https://github.com/robert-sjoblom/pg-migration-lint/issues/321)) ([ba38974](https://github.com/robert-sjoblom/pg-migration-lint/commit/ba38974407f80d71609d9dae5a36a217b795d4fe)), closes [#285](https://github.com/robert-sjoblom/pg-migration-lint/issues/285)
* **pgm003:** use transaction windows instead of the per-file flag ([a2d508b](https://github.com/robert-sjoblom/pg-migration-lint/commit/a2d508bee47aeabf549bd25dc4de4826bf961f0f)), closes [#291](https://github.com/robert-sjoblom/pg-migration-lint/issues/291)
* **pgm008:** do not report identity and generated columns ([#420](https://github.com/robert-sjoblom/pg-migration-lint/issues/420)) ([94e7a06](https://github.com/robert-sjoblom/pg-migration-lint/commit/94e7a06124fed8536afba0b0221ccbb0b470ca3d))
* **pgm013:** stay silent after a valid CHECK proving not-null ([#326](https://github.com/robert-sjoblom/pg-migration-lint/issues/326)) ([0510ee5](https://github.com/robert-sjoblom/pg-migration-lint/commit/0510ee59488e1df4311d6afc44a2141e6b6dca2e)), closes [#269](https://github.com/robert-sjoblom/pg-migration-lint/issues/269)
* **pgm023:** do not advise combining DROP CONSTRAINT with an earlier SET NOT NULL ([#347](https://github.com/robert-sjoblom/pg-migration-lint/issues/347)) ([390b5d3](https://github.com/robert-sjoblom/pg-migration-lint/commit/390b5d3e3e974264dc44676daedc1920becd6042)), closes [#340](https://github.com/robert-sjoblom/pg-migration-lint/issues/340)
* **pgm024:** address final review findings — docs count, TODO.md, e2e guard test, effort estimate ([cda0c91](https://github.com/robert-sjoblom/pg-migration-lint/commit/cda0c9103eb5470143147af5e62bdca3cacfbc6f))
* **pgm024:** do not report a partition statement whose parent the same migration drops ([#349](https://github.com/robert-sjoblom/pg-migration-lint/issues/349)) ([0f57c92](https://github.com/robert-sjoblom/pg-migration-lint/commit/0f57c924f083030e09317fd275f8586e922cef21))
* **pgm027:** temporary tables take no names from permanent relations or later migrations ([#351](https://github.com/robert-sjoblom/pg-migration-lint/issues/351)) ([177bf30](https://github.com/robert-sjoblom/pg-migration-lint/commit/177bf30c259b67837a30ce9d0ac741df6f763d6b))
* **pgm501:** find an index renamed before it is dropped ([#329](https://github.com/robert-sjoblom/pg-migration-lint/issues/329)) ([d0de063](https://github.com/robert-sjoblom/pg-migration-lint/commit/d0de063689603061183aba4b7172370a0b588d03))
* **pgm501:** stop flagging FK partial index coverage as seq scan ([#228](https://github.com/robert-sjoblom/pg-migration-lint/issues/228)) ([bef33e2](https://github.com/robert-sjoblom/pg-migration-lint/commit/bef33e291a885c5fda20d9f1e4ee8479f1615ad1))
* **pgm501:** tighten and correct the no-covering index message ([#230](https://github.com/robert-sjoblom/pg-migration-lint/issues/230)) ([2ff2f2b](https://github.com/robert-sjoblom/pg-migration-lint/commit/2ff2f2bf4e0e2a9a8f7b8ad0679de81deb16bf14))
* **pgm505:** report every RENAME COLUMN, not one per table ([#422](https://github.com/robert-sjoblom/pg-migration-lint/issues/422)) ([38be9a5](https://github.com/robert-sjoblom/pg-migration-lint/commit/38be9a5e79cbb5f0c24527a72f9bcfb45bfab6b3))
* **pipeline:** down migrations never change the replayed schema ([#337](https://github.com/robert-sjoblom/pg-migration-lint/issues/337)) ([3a8d0b2](https://github.com/robert-sjoblom/pg-migration-lint/commit/3a8d0b26009337c37d45e3694ef25b018427dc51))
* **replay:** skip ADD ... USING INDEX of another table's index ([7b59f91](https://github.com/robert-sjoblom/pg-migration-lint/commit/7b59f91e4432ee517237b709314a6ebc1b7eb07e))
* **rules:** judge DROP COLUMN constraint loss against the schema just before the statement ([#350](https://github.com/robert-sjoblom/pg-migration-lint/issues/350)) ([fed841d](https://github.com/robert-sjoblom/pg-migration-lint/commit/fed841dfa3ad756df8453aaae8c927e61766b62f))
* **rules:** pgm501 doesn't fire on hash index ([3f2f638](https://github.com/robert-sjoblom/pg-migration-lint/commit/3f2f638e6759e249c1368dabe18029adf3c4f929))
* **sarif:** describe a rule by its own title and default severity, not by its first finding ([#385](https://github.com/robert-sjoblom/pg-migration-lint/issues/385)) ([c41441e](https://github.com/robert-sjoblom/pg-migration-lint/commit/c41441e2f0b1ced8c51cd70e7d246d3d1079bd96))
* **suppress:** address review findings ([#414](https://github.com/robert-sjoblom/pg-migration-lint/issues/414)) ([775de4c](https://github.com/robert-sjoblom/pg-migration-lint/commit/775de4cb187f273757eb81fdf2683f236468b148))
* **suppress:** say an unknown rule ID is in a suppress-file comment, not the config file ([#482](https://github.com/robert-sjoblom/pg-migration-lint/issues/482)) ([177238d](https://github.com/robert-sjoblom/pg-migration-lint/commit/177238df0f5f6406dc09697df49decbe9072e064))

## [2.16.2](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.16.1...v2.16.2) (2026-09-08)


### Bug Fixes

* **main:** normalize leading ./ ([#226](https://github.com/robert-sjoblom/pg-migration-lint/issues/226)) ([335eafa](https://github.com/robert-sjoblom/pg-migration-lint/commit/335eafa384046621bab820f4b4578348d3f2148c))

## [2.16.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.16.0...v2.16.1) (2026-09-08)


### Bug Fixes

* **action:** stop naming the action-repo/ref capture vars GITHUB_* ([be259c3](https://github.com/robert-sjoblom/pg-migration-lint/commit/be259c3b19f67f622a13df3ab8955e386b6573ad))

## [2.16.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.15.0...v2.16.0) (2026-09-08)


### Features

* add github action ([#223](https://github.com/robert-sjoblom/pg-migration-lint/issues/223)) ([0fad886](https://github.com/robert-sjoblom/pg-migration-lint/commit/0fad886c2226bb93f342a5ef6af861f005a19a52))


### Bug Fixes

* reword pgm004 to be more explicit about child partitions ([2e97836](https://github.com/robert-sjoblom/pg-migration-lint/commit/2e97836311bae5e2622334fa19116428aaa5d079))
* update anyhow ([ed69dc7](https://github.com/robert-sjoblom/pg-migration-lint/commit/ed69dc7e0c5ae0b9a0d557713cf6e91cf8d3c197))
* update wording on pgm023 ([#220](https://github.com/robert-sjoblom/pg-migration-lint/issues/220)) ([20eb37c](https://github.com/robert-sjoblom/pg-migration-lint/commit/20eb37c5a1040e13b85ecd22677e9f939eac4c0b))

## [2.15.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.14.6...v2.15.0) (2026-03-13)


### Features

* **rules:** add PGM023 — multiple ALTER TABLE statements on same table ([da1a52b](https://github.com/robert-sjoblom/pg-migration-lint/commit/da1a52b407798c3226b9563fb860a6c2e7823471))

## [2.14.6](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.14.5...v2.14.6) (2026-03-12)


### Bug Fixes

* **config:** add --validate-config as CLI argument ([87b935b](https://github.com/robert-sjoblom/pg-migration-lint/commit/87b935bd5a70aaf07bf7a5de616e519bfde88304))

## [2.14.5](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.14.4...v2.14.5) (2026-03-09)


### Bug Fixes

* **rules:** deduplicate findings per (rule, table) per migration unit ([#174](https://github.com/robert-sjoblom/pg-migration-lint/issues/174)) ([d187b82](https://github.com/robert-sjoblom/pg-migration-lint/commit/d187b82256fa3e60e79bb58be4d648b8b558e1ff))

## [2.14.4](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.14.3...v2.14.4) (2026-03-06)


### Bug Fixes

* **parser:** correctly extract column names from expression-based partition keys ([bda3ac3](https://github.com/robert-sjoblom/pg-migration-lint/commit/bda3ac396c316fd9a5156076b3fabb2663ef18fa))

## [2.14.3](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.14.2...v2.14.3) (2026-03-05)


### Bug Fixes

* **constraints:** drop unique indexes when unique constraint is dropped ([1122b6d](https://github.com/robert-sjoblom/pg-migration-lint/commit/1122b6ddcb2d08467a30374fb88b0310b16e6e89))

## [2.14.2](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.14.1...v2.14.2) (2026-03-05)


### Bug Fixes

* drop bidirectional partition map support, derive on request ([3473287](https://github.com/robert-sjoblom/pg-migration-lint/commit/3473287382d7af90c2a3c7962ce99999f7d81205))

## [2.14.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.14.0...v2.14.1) (2026-03-04)


### Bug Fixes

* NOT VALID CHECK suppression in PGM005, custom-named PK drop in catalog ([97a5425](https://github.com/robert-sjoblom/pg-migration-lint/commit/97a54251195a15e9c720c42c4456407bb93303fd))

## [2.14.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.13.0...v2.14.0) (2026-03-02)


### Features

* **catalog:** add DropNotNull, DropConstraint, ValidateConstraint support ([3516094](https://github.com/robert-sjoblom/pg-migration-lint/commit/351609453dd28cb11bb19986730046b31001f8eb))
* **catalog:** add SET/DROP DEFAULT support and index access method tracking ([169c71b](https://github.com/robert-sjoblom/pg-migration-lint/commit/169c71b04deb045968c0344fec3d947fbdbefc80))
* **rules:** add PGM023 -- VACUUM FULL on existing table ([5e75bf8](https://github.com/robert-sjoblom/pg-migration-lint/commit/5e75bf808a2717e976f9371f35750ebf2601df99))
* **rules:** add PGM024 — REINDEX without CONCURRENTLY ([5c587af](https://github.com/robert-sjoblom/pg-migration-lint/commit/5c587afcca67e266a971322631dc1ce2a6edc7c1))
* **rules:** add PGM107 — integer primary key detection ([5cf0d12](https://github.com/robert-sjoblom/pg-migration-lint/commit/5cf0d1240aa1959ca09cd46a9baacf566bc10171))
* **rules:** add PGM108 — prefer text over varchar(n) ([3da0c6d](https://github.com/robert-sjoblom/pg-migration-lint/commit/3da0c6d8f080912812685176ae829a962e22a343))
* **rules:** add PGM109 — floating-point column type ([4844118](https://github.com/robert-sjoblom/pg-migration-lint/commit/484411855f0fdfefdabe40c3e2e766b2335ac8ec))
* **rules:** add PGM507 — DROP NOT NULL on existing table ([4277d1c](https://github.com/robert-sjoblom/pg-migration-lint/commit/4277d1cda633d2b6ef4d12da09bc4537916191a7))
* **rules:** add PGM508 — duplicate/redundant index detection ([1b4553f](https://github.com/robert-sjoblom/pg-migration-lint/commit/1b4553fbd6ac0ab8fde702898fae953eddc1615f))
* **rules:** add PGM509 — mixed-case identifiers or reserved words ([fce0f61](https://github.com/robert-sjoblom/pg-migration-lint/commit/fce0f619533714a3b298dacebf26fce72c015d6d))


### Bug Fixes

* **rules:** correct lock level and volatile functions ([264d9a6](https://github.com/robert-sjoblom/pg-migration-lint/commit/264d9a6df13fac02ab5d3c04892b13324dea56db))
* **rules:** use pgm021 and pgm022 instead of 23/24 ([d3e39cb](https://github.com/robert-sjoblom/pg-migration-lint/commit/d3e39cbd7d6b9e9fce9e97265d6131f735bc33d9))

## [2.13.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.12.0...v2.13.0) (2026-02-27)


### Features

* **rules:** add PGM205 — DROP SCHEMA CASCADE ([6d553a1](https://github.com/robert-sjoblom/pg-migration-lint/commit/6d553a1baa6bf536c7a7dcbeee53ab5078796c43))

## [2.12.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.11.0...v2.12.0) (2026-02-27)


### Features

* **rules:** add PGM019 — ADD EXCLUDE constraint on existing table ([97932e2](https://github.com/robert-sjoblom/pg-migration-lint/commit/97932e23a0dd54e2260bc4845dbdaa5ebf25bab1))
* **rules:** add PGM020 — DISABLE TRIGGER on tables ([1af3cd7](https://github.com/robert-sjoblom/pg-migration-lint/commit/1af3cd78601894e5b00d1b747cc16c8d4ffe20b9))


### Bug Fixes

* **ci:** add explicit permissions block to workflows ([#129](https://github.com/robert-sjoblom/pg-migration-lint/issues/129)) ([8fd0f19](https://github.com/robert-sjoblom/pg-migration-lint/commit/8fd0f19dcf884248675d996191fa6ca950940ca2))
* **rules:** remove bit(N)-&gt;bit(M) from PGM007 safe-widening list ([ed0cdba](https://github.com/robert-sjoblom/pg-migration-lint/commit/ed0cdba62a31d1277f51bcbb9cb8471724eed81a))

## [2.11.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.10.0...v2.11.0) (2026-02-26)


### Features

* **rules:** add ALTER INDEX ATTACH PARTITION support ([a22d29b](https://github.com/robert-sjoblom/pg-migration-lint/commit/a22d29b0a87c97a0360a42c76a053d3c197f893e))
* **rules:** make PGM005 CHECK matching partition-column-aware ([39c208e](https://github.com/robert-sjoblom/pg-migration-lint/commit/39c208e20eaa807d84734951f06ceefa70df44f6))

## [2.10.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.9.0...v2.10.0) (2026-02-25)


### Features

* **catalog:** add partition awareness to IR, parser, catalog, and replay ([07ced02](https://github.com/robert-sjoblom/pg-migration-lint/commit/07ced02b5bb4a2684ff24bd6bc3ad20e819c6527))
* **rules:** add PGM004 and PGM005 partition rules ([d73bf24](https://github.com/robert-sjoblom/pg-migration-lint/commit/d73bf24c4e2755a2e4fca8ceabfc75027fb0d75a))
* **rules:** make PGM001, PGM501, PGM502, PGM503 partition-aware (Pass 2) ([145a40d](https://github.com/robert-sjoblom/pg-migration-lint/commit/145a40d4678f3720b8d9cdb7cb704669364cb79b))

## [2.9.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.8.0...v2.9.0) (2026-02-23)


### Features

* add SonarQube native plugin design document ([144e4fc](https://github.com/robert-sjoblom/pg-migration-lint/commit/144e4fca538a985d4bce815f5ab610b7b8c2f6d1))
* **catalog:** track expression index column references for DROP/RENAME ([5ad8663](https://github.com/robert-sjoblom/pg-migration-lint/commit/5ad86630def98fec6a0bcb9e5a5e00805bc2a5d8))

## [2.8.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.7.0...v2.8.0) (2026-02-23)


### Features

* **catalog:** track partial and expression indexes in index pipeline ([dd89ce0](https://github.com/robert-sjoblom/pg-migration-lint/commit/dd89ce05532e766f0b016f1e4a0b73e32027b32b))

## [2.7.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.6.0...v2.7.0) (2026-02-20)


### Features

* **docs:** add GitHub Pages site and link SonarQube descriptions to docs ([1eb2458](https://github.com/robert-sjoblom/pg-migration-lint/commit/1eb2458753b9dcacbe618725b30bfabcb78508d9))

## [2.6.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.5.1...v2.6.0) (2026-02-19)


### Features

* **rules:** implement PGM018 — CLUSTER on existing table ([d5c66db](https://github.com/robert-sjoblom/pg-migration-lint/commit/d5c66dbb780ce61d8f80a56252daff70f40c364d))


### Bug Fixes

* **input:** warn when update-sql fails (duplication) ([0f009f5](https://github.com/robert-sjoblom/pg-migration-lint/commit/0f009f53d1745bc36be0d7c954e8368396a38585))
* **main:** CREATE TABLE IF NOT EXISTS no-op should not mask existing-table rules ([8c110c2](https://github.com/robert-sjoblom/pg-migration-lint/commit/8c110c24452589c91d490e973fba8155dfc7758f))

## [2.5.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.5.0...v2.5.1) (2026-02-19)


### Bug Fixes

* **input:** tighten down-migration filename detection to suffix-based matching ([68f8286](https://github.com/robert-sjoblom/pg-migration-lint/commit/68f82860c6b59fcaf7dd2e2dd6aa5a4b25be4301))

## [2.5.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.4.0...v2.5.0) (2026-02-18)


### Features

* **rules:** add PGM301, PGM302, PGM303, PGM506 — DML-in-migration and UNLOGGED TABLE rules ([4bca1a6](https://github.com/robert-sjoblom/pg-migration-lint/commit/4bca1a661a006fe47245b344f5ff4886177228fb))

## [2.4.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.3.0...v2.4.0) (2026-02-18)


### Features

* **rules:** add PGM203 + PGM204 — TRUNCATE TABLE rules ([4c06336](https://github.com/robert-sjoblom/pg-migration-lint/commit/4c06336c2ceb179207a819a678ce3a078e62b16a))
* **rules:** add PGM403 — CREATE TABLE IF NOT EXISTS for already-existing table ([ed1ce17](https://github.com/robert-sjoblom/pg-migration-lint/commit/ed1ce179969c75050631a99f9059d724d2bef881))


### Bug Fixes

* **bridge:** resolve XML line numbers for Liquibase changesets ([310f828](https://github.com/robert-sjoblom/pg-migration-lint/commit/310f828b9b2f6666eb3a8e7bd7bc4e897871e215))

## [2.3.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.2.2...v2.3.0) (2026-02-18)


### Features

* **rules:** add PGM202 — DROP TABLE CASCADE on existing table ([fd75c6e](https://github.com/robert-sjoblom/pg-migration-lint/commit/fd75c6ee397dc6d80a79a0e04a71178346fae7a5))

## [2.2.2](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.2.1...v2.2.2) (2026-02-18)


### Bug Fixes

* reorganize rule IDs into coherent numeric ranges [coverage] ([634f14f](https://github.com/robert-sjoblom/pg-migration-lint/commit/634f14f493f034ce95f9cd43d1316956b998059c))

## [2.2.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.2.0...v2.2.1) (2026-02-17)


### Bug Fixes

* **catalog:** skip CREATE TABLE/INDEX IF NOT EXISTS when target exists ([4ef83be](https://github.com/robert-sjoblom/pg-migration-lint/commit/4ef83be95f83466200b65bfea7564bba1546e91b))

## [2.2.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.1.0...v2.2.0) (2026-02-17)


### Features

* **rules:** implement PGM023 — missing IF NOT EXISTS on CREATE TABLE / CREATE INDEX ([23c7686](https://github.com/robert-sjoblom/pg-migration-lint/commit/23c7686592d0f3b8fb5932ea5d19d0483102b847))

## [2.1.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.0.1...v2.1.0) (2026-02-17)


### Features

* **rules:** implement PGM008 — missing IF EXISTS on DROP TABLE / DROP INDEX ([9f33031](https://github.com/robert-sjoblom/pg-migration-lint/commit/9f33031143e7c3a2225434988bb4895aa0ebd8f0))

## [2.0.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v2.0.0...v2.0.1) (2026-02-17)


### Bug Fixes

* **catalog:** resolve index columns into constraints created via USING INDEX ([4b20ad9](https://github.com/robert-sjoblom/pg-migration-lint/commit/4b20ad911f962425d23fff1f55e0959e4878433a))
* **rules:** rewrite PGM012/PGM021 to check USING INDEX instead of catalog index existence ([4f912ff](https://github.com/robert-sjoblom/pg-migration-lint/commit/4f912ff7fdca045eb919081bebecdfe4b0aa1f2e))

## [2.0.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.9.6...v2.0.0) (2026-02-17)


### ⚠ BREAKING CHANGES

* replace string-based rule IDs with strongly-typed RuleId enum
* SonarQube JSON output structure changed. Issues no longer carry engineId, severity, or type fields — these now live on rule definitions. Requires SonarQube 10.3+.

### Features

* upgrade SonarQube output to 10.3+ Generic Issue Import format ([5d768d9](https://github.com/robert-sjoblom/pg-migration-lint/commit/5d768d916c79f540877d1778c8baff54cf956cbe))


### Bug Fixes

* remove INSTA_UPDATE=always build layer that masked snapshot failures ([6d1f259](https://github.com/robert-sjoblom/pg-migration-lint/commit/6d1f2591e2d6b627e8cae949d3da649c2b2cfb3d))


### Code Refactoring

* replace string-based rule IDs with strongly-typed RuleId enum ([66e7d76](https://github.com/robert-sjoblom/pg-migration-lint/commit/66e7d76f6c12bce1f42c2ad6ad85546988e94c49))

## [1.9.6](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.9.5...v1.9.6) (2026-02-16)


### Bug Fixes

* resolve config paths relative to config file, not CWD ([97ce30b](https://github.com/robert-sjoblom/pg-migration-lint/commit/97ce30bc1514f74108a7b8e0750de63900e12a22))

## [1.9.5](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.9.4...v1.9.5) (2026-02-16)


### Bug Fixes

* PGM007 no longer fires for new tables ([0a65863](https://github.com/robert-sjoblom/pg-migration-lint/commit/0a6586370846400cf796be454e7e2ac6f9a69567))

## [1.9.4](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.9.3...v1.9.4) (2026-02-15)


### Bug Fixes

* add -DskipTests to release bridge build ([ffb7b5a](https://github.com/robert-sjoblom/pg-migration-lint/commit/ffb7b5a244380a323a33c847ef639b66b7e9e5f6))

## [1.9.3](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.9.2...v1.9.3) (2026-02-15)


### Bug Fixes

* replace unwrap() with let-else in apply_alter_table ([752e004](https://github.com/robert-sjoblom/pg-migration-lint/commit/752e0041c634defb020c361a152154242ad038fd))

## [1.9.2](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.9.1...v1.9.2) (2026-02-15)


### Bug Fixes

* replace unwrap() with let-else in apply_alter_table ([752e004](https://github.com/robert-sjoblom/pg-migration-lint/commit/752e0041c634defb020c361a152154242ad038fd))

## [1.9.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.9.0...v1.9.1) (2026-02-14)


### Bug Fixes

* **rules:** restore PGM013/014/015 scope to fire on any pre-existing table ([a080637](https://github.com/robert-sjoblom/pg-migration-lint/commit/a080637a26124dde1857e7e9d25ca3c7537c5d9f))

## [1.9.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.8.1...v1.9.0) (2026-02-14)


### Features

* **rules:** add PGM021 (ADD UNIQUE without USING INDEX) and PGM022 (DROP TABLE) ([45a7c7e](https://github.com/robert-sjoblom/pg-migration-lint/commit/45a7c7e37bd449e8975da3c4d880a255511fcd10))

## [1.8.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.8.0...v1.8.1) (2026-02-13)


### Bug Fixes

* **bridge:** skip changesets that fail SQL generation instead of aborting ([334299a](https://github.com/robert-sjoblom/pg-migration-lint/commit/334299a2ca8913c06e22417a7ec9ff0667ac2d86))

## [1.8.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.7.0...v1.8.0) (2026-02-12)


### Features

* **rules:** implement PGM016–PGM020 and PGM108 lint rules ([120e9c3](https://github.com/robert-sjoblom/pg-migration-lint/commit/120e9c3050a7c8cbd8026bec4708f70b368dfbae))

## [1.7.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.6.0...v1.7.0) (2026-02-12)


### Features

* **liquibase-xml:** support `references` shorthand on inline FK constraints ([a23e110](https://github.com/robert-sjoblom/pg-migration-lint/commit/a23e110503c9c8f0558c23f7e9c6bf44949a4404))


### Bug Fixes

* **bridge:** fix suppress warnings parser error in bridge runs due to relative path ([744f910](https://github.com/robert-sjoblom/pg-migration-lint/commit/744f910ee158a28ad6d9238c3f07c375ddcd13ce))

## [1.6.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.5.0...v1.6.0) (2026-02-12)


### Features

* **liquibase-xml:** extract inline FK constraints and map Liquibase types ([c8c9447](https://github.com/robert-sjoblom/pg-migration-lint/commit/c8c9447f059b2e9d38c29fda8703f002e3457598))

## [1.5.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.4.0...v1.5.0) (2026-02-12)


### Features

* **cli:** add --explain-config flag for built-in config reference ([c781454](https://github.com/robert-sjoblom/pg-migration-lint/commit/c7814549745c79e848fa675dd2382cb93922e612))
* **liquibase-xml:** add renameColumn, dropForeignKeyConstraint, dropPrimaryKey, dropUniqueConstraint, renameTable change types ([82dc036](https://github.com/robert-sjoblom/pg-migration-lint/commit/82dc036ace7753c274d01b603e42f1b0cb552ac5))


### Bug Fixes

* **pgm013,pgm015:** show constraint shape instead of '&lt;unnamed&gt;' for unnamed constraints ([a50f51f](https://github.com/robert-sjoblom/pg-migration-lint/commit/a50f51f5a3ebdd7a9bfd859f98a90677d0625bd8))

## [1.4.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.3.0...v1.4.0) (2026-02-12)


### Features

* **liquibase-xml:** add 5 change types, identifier quoting, run_in_transaction config ([44a843b](https://github.com/robert-sjoblom/pg-migration-lint/commit/44a843b454ee528a3895c74a2a04d93ac56b3ced))

## [1.3.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.2.2...v1.3.0) (2026-02-11)


### Features

* post-evaluation improvements (display names, config suppression, changed-files ([0b37adb](https://github.com/robert-sjoblom/pg-migration-lint/commit/0b37adb80f2349815ad44b61c540e32e7b9e57fb))

## [1.2.2](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.2.1...v1.2.2) (2026-02-11)


### Bug Fixes

* **liquibase:** skip duplicate includes and support formatted SQL ([6f7c415](https://github.com/robert-sjoblom/pg-migration-lint/commit/6f7c415be907b6c749ccc50e648e8616d2496b96))

## [1.2.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.2.0...v1.2.1) (2026-02-11)


### Bug Fixes

* **liquibase:** resolve XML includes relative to classpath root ([1fee1ae](https://github.com/robert-sjoblom/pg-migration-lint/commit/1fee1ae9ab84503e74354d97c33b50c9172172e1))

## [1.2.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.1.0...v1.2.0) (2026-02-11)


### Features

* **rules:** add PGM013 — DROP COLUMN silently removes unique constraint ([c1c9bd8](https://github.com/robert-sjoblom/pg-migration-lint/commit/c1c9bd8981a9d2a25146c5bcba79dd70bffd6c95))
* **rules:** add PGM014 — DROP COLUMN silently removes primary key ([0ce1364](https://github.com/robert-sjoblom/pg-migration-lint/commit/0ce136463d89aaeb2cda1aefa081e2e3ccc001e9))
* **rules:** add PGM015 — DROP COLUMN silently removes foreign key ([8ff1d90](https://github.com/robert-sjoblom/pg-migration-lint/commit/8ff1d900819be73bc2235a121cf832e6cdfd436a))
* schema-aware catalog with configurable default_schema ([4c79fec](https://github.com/robert-sjoblom/pg-migration-lint/commit/4c79fecab8c03d1b251da57b4a74b4ceb25da4f9))


### Bug Fixes

* **catalog:** remove_column now cleans up constraints ([33c7728](https://github.com/robert-sjoblom/pg-migration-lint/commit/33c77287bd549ad584c7df54a7e3aa78ccb582ef))

## [1.1.0](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.0.1...v1.1.0) (2026-02-11)


### Features

* **suppress:** warn on unknown rule IDs in suppression comments ([3227f89](https://github.com/robert-sjoblom/pg-migration-lint/commit/3227f894691bcae5b85d047b6ad904e8b76755f7))


### Bug Fixes

* **cli:** include blocker in --fail-on error message ([d823337](https://github.com/robert-sjoblom/pg-migration-lint/commit/d8233374674189c4536eb836f43c9ad638b2410e))
* **config:** validate fail_on at config load time ([ae90504](https://github.com/robert-sjoblom/pg-migration-lint/commit/ae90504008ec061291cfd2cbe61e752aec915bfb))
* **liquibase:** validate required XML attributes before generating SQL ([75d3605](https://github.com/robert-sjoblom/pg-migration-lint/commit/75d3605ca1f73e7f998c9a4c9639cbcb5471fe7d))
* **parser:** handle smallserial type as serial variant ([a120aea](https://github.com/robert-sjoblom/pg-migration-lint/commit/a120aea7c86bfcfe58d260471c65a6ea03156d13))
* **PGM002:** include index and table name in finding message ([ece37d7](https://github.com/robert-sjoblom/pg-migration-lint/commit/ece37d7f56b16ee28b7c1015f7872cfdfce4af26))
* **PGM009:** treat numeric(P) as equivalent to numeric(P, 0) ([2f612b2](https://github.com/robert-sjoblom/pg-migration-lint/commit/2f612b2908a3bd24bf9fa3bada20d3065ca1d96b))


### Performance Improvements

* **catalog:** O(1) index-to-table lookup via reverse map ([63f37fa](https://github.com/robert-sjoblom/pg-migration-lint/commit/63f37fa1ad2c5c1c6ff9c761d21c1a6d42b9a570))

## [1.0.1](https://github.com/robert-sjoblom/pg-migration-lint/compare/v1.0.0...v1.0.1) (2026-02-10)


### Bug Fixes

* **catalog:** track PK implicit index for FK covering-index checks ([f255336](https://github.com/robert-sjoblom/pg-migration-lint/commit/f2553362b6f327f91d82b4a0a1e6da0c48c591b1))
* **cli:** validate --fail-on severity and improve changed-file matching ([ecd0ae1](https://github.com/robert-sjoblom/pg-migration-lint/commit/ecd0ae1ea4576942cdd047c83a88f6e17f8f688f))
* **liquibase:** report errors for missing required XML attributes ([ecd0ae1](https://github.com/robert-sjoblom/pg-migration-lint/commit/ecd0ae1ea4576942cdd047c83a88f6e17f8f688f))
* **parser:** propagate inline constraints on ALTER TABLE ADD COLUMN ([73ce0ef](https://github.com/robert-sjoblom/pg-migration-lint/commit/73ce0ef6a954043b190d7422e6f1cfe781045662))
* **sarif:** use crate version, correct URL, and rule descriptions ([927d625](https://github.com/robert-sjoblom/pg-migration-lint/commit/927d6251f30ceabb98c55f12be27b49b0401208a))

## 1.0.0 — 2026-02-10

Initial release of pg-migration-lint.

### Features

- **16 lint rules** for PostgreSQL migration safety:
  - **PGM001**: `CREATE INDEX` on existing table missing `CONCURRENTLY`
  - **PGM002**: `DROP INDEX` on existing table missing `CONCURRENTLY`
  - **PGM003**: Foreign key without covering index
  - **PGM004**: Table without primary key
  - **PGM005**: Adding unique constraint without pre-existing unique index
  - **PGM006**: `CONCURRENTLY` used inside a transaction
  - **PGM007**: Volatile default expression (forces table rewrite)
  - **PGM008**: Down migration severity cap (all findings reduced to INFO)
  - **PGM009**: `ALTER COLUMN TYPE` causing table rewrite
  - **PGM010**: `ADD COLUMN NOT NULL` without default on existing table
  - **PGM011**: `DROP COLUMN` on existing table
  - **PGM012**: `ADD PRIMARY KEY` without prior `UNIQUE` constraint
  - **PGM101**: `timestamp` without time zone (use `timestamptz`)
  - **PGM102**: `timestamp(0)` / `timestamptz(0)` precision truncation
  - **PGM103**: `char(n)` type (use `text` or `varchar`)
  - **PGM104**: `money` type (use `numeric`)
  - **PGM105**: `serial` / `bigserial` (use identity columns)

- **Three output formats**: SARIF (GitHub Code Scanning), SonarQube Generic Issue Import, human-readable text
- **Inline suppression**: `-- pgm-lint:suppress PGM001` and `-- pgm-lint:suppress-file PGM001` comments in SQL; `<!-- pgm-lint:suppress ... -->` in Liquibase XML
- **Changed-file filtering**: `--changed-files` and `--changed-files-from` for CI incremental linting
- **Liquibase support**: Three-tier loading (bridge JAR, update-sql, XML fallback parser)
- **go-migrate support**: Detects `.up.sql` / `.down.sql` naming convention
- **Single-pass catalog replay**: Builds table state incrementally, lints only changed files
- **CLI**: `--explain PGM001` for detailed rule documentation, `--fail-on` severity threshold, `--format` override, `--version`
- **Configuration**: TOML config file with migration paths, output formats, severity thresholds, Liquibase settings
