---
layout: default
title: Liquibase Support
---

# Liquibase Support

If your migrations are managed by Liquibase XML changelogs, set the strategy in your config file:

```toml
[migrations]
paths = ["db/changelog/migrations.xml"]
strategy = "liquibase"

[liquibase]
bridge_jar_path = "tools/liquibase-bridge.jar"
strategy = "auto"
```

With the [GitHub Action](github-actions#liquibase-changelogs) and its `bridge: true` input, leave `bridge_jar_path` out: the action installs the JAR and the linter finds it. Set `strategy = "bridge"` there, so that a bridge that cannot run is an error and not a silent fallback to `update-sql`.

`[migrations] strategy` is `"liquibase"` or `"filename_lexicographic"`, and `[liquibase] strategy` is `"auto"`, `"bridge"` or `"update-sql"`. Any other value in either is a config error (exit 2).

For Liquibase, `paths` must point to the root changelog file (e.g. `migrations.xml`), not the directory containing it. The tool follows `<include>` elements from this entrypoint to discover changesets in order.

## Where includes are resolved from

Liquibase opens a changelog, and every file it includes, by a name relative to a resource root. There are two common layouts, and the second needs a setting.

**Includes relative to the changelog file.** The master changelog and the files it includes are in one directory tree, and the includes are written relative to the master's directory:

```text
db/changelog/master.xml
db/changelog/001-create-accounts.xml
```

```xml
<include file="001-create-accounts.xml"/>
```

This needs no setting: the directory of each `paths` entry is the resource root.

**Includes relative to the resource root.** The changelogs are on the application's classpath, and includes are written relative to the classpath root, not to the master. This is the usual Spring Boot layout:

```text
src/main/resources/db/changelog/db.changelog-master.yaml
src/main/resources/db/changelog/001-create-accounts.sql
src/main/resources/db/migration/002-create-invoices.sql
```

```yaml
databaseChangeLog:
  - include:
      file: db/changelog/001-create-accounts.sql
  - includeAll:
      path: db/migration/
```

Here `db/changelog/001-create-accounts.sql` is not a path under the master's directory, and without a setting the changelog fails to load. Name the resource root in `search_paths`:

```toml
[migrations]
paths = ["src/main/resources/db/changelog/db.changelog-master.yaml"]
strategy = "liquibase"

[liquibase]
search_paths = ["src/main/resources"]
```

- `paths` still names the real master changelog. It must be under one of the `search_paths`, and is opened by its path relative to that root.
- List several roots when the includes span them, such as a shared changelog module. Includes resolve against all of them, and an `includeAll` directory that exists in several roots is read from all of them. A file that two roots have under the same relative path is refused by Liquibase by default, and the run exits 2. When Liquibase is told to warn instead (`LIQUIBASE_DUPLICATE_FILE_MODE=WARN` in the environment, and `pass_env = ["LIQUIBASE_DUPLICATE_FILE_MODE"]` so that Liquibase gets the variable, see [Environment variables in changelogs](#environment-variables-in-changelogs)), the file of the first root in `search_paths` order is used, with both strategies.
- Findings name the files on disk (`src/main/resources/db/changelog/001-create-accounts.sql`), and `--changed-files` takes the same paths, as without the setting.
- Both strategies take the setting. `liquibase update-sql` gets the roots as its `--search-path`, which separates them with commas, so a root with a comma in its path is a config error (exit 2) with that strategy. `--validate-config` reports it as an error under `strategy = "update-sql"` and as a note under `"auto"`, where the run fails on it only when the bridge does not load the changelog.
- The bridge JAR must be the one released with this version of pg-migration-lint or later. An older JAR is not used (see [An older bridge JAR](#an-older-bridge-jar)): with `strategy = "bridge"` the run fails with a message that says the JAR is older than this release. With `"auto"` the run falls back to `liquibase update-sql` when that works, and prints a warning on stderr that names the JAR.
- `--validate-config` checks that every root is a directory and that each changelog is under one of them.
- The warning for a changed changelog that no changeset was loaded from (see the notes below) then covers every changelog under a root, not only those under the master's directory.

You need the setting when an `include` or `includeAll` path only exists under some parent directory of the master changelog. Includes marked `relativeToChangelogFile: true` resolve either way. The setting does not change what the bridge can read: it still skips a `sqlFile` change (see [Changes the bridge skips](#changes-the-bridge-skips)).

Limitation: an include written with a `classpath:` prefix (`file: classpath:db/changelog/001.sql`) is not found, with either strategy and with `search_paths` set. Write the path without the prefix (`file: db/changelog/001.sql`), which Liquibase resolves the same way at run time.

## Two-tier processing

The tool uses a two-tier approach for Liquibase XML processing (JRE required):

1. **Bridge JAR (preferred)** -- A small Java CLI that embeds Liquibase to extract exact changeset-to-SQL-to-line mappings. Requires a JRE. Where the JAR comes from depends on how you run the linter:

   - **With the GitHub Action**, set its `bridge: true` input. The action installs the JAR of the same release as the binary, verified against the release's `liquibase-bridge.jar.sha256`, and the linter uses it. The workflow has no download step and the config file needs no `bridge_jar_path`. See [Liquibase changelogs](github-actions#liquibase-changelogs).
   - **Anywhere else**, download `liquibase-bridge.jar` from the [release](https://github.com/robert-sjoblom/pg-migration-lint/releases) your binary came from and place it at the configured `bridge_jar_path`. From v3.0.0 on a release also has `liquibase-bridge.jar.sha256`: run `sha256sum -c liquibase-bridge.jar.sha256` next to the JAR to check the download.

2. **`liquibase update-sql` (secondary)** -- If the bridge JAR is unavailable but the Liquibase binary is on the PATH, the tool invokes `liquibase update-sql` for less structured but functional output.

## Which JAR is used

The linter takes the path of the bridge JAR from the first of these that applies:

1. `bridge_jar_path` under `[liquibase]` in the config file. A relative path is resolved against the directory of the config file.
2. The environment variable `PG_MIGRATION_LINT_BRIDGE_JAR`, when it is set and not empty. The GitHub Action sets it with `bridge: true`. The path is used as it is written, so a relative one is relative to the working directory.
3. The default, `tools/liquibase-bridge.jar`, next to the config file, or in the working directory when there is no config file.

When the JAR is not at a path that the variable set, the error names the variable: `Bridge JAR not found at: <path> (set by the environment variable PG_MIGRATION_LINT_BRIDGE_JAR)`. For the other two it names the path alone.

`pg-migration-lint --validate-config` prints the path and which of the three set it, for example `bridge JAR: found (<runner temp>/pg-migration-lint-bridge/liquibase-bridge.jar; set by the environment variable PG_MIGRATION_LINT_BRIDGE_JAR)`. `found` says that a file is at the path: `--validate-config` starts no JVM, so an older JAR is `found` there too and is refused only by a lint run (see [An older bridge JAR](#an-older-bridge-jar)).

## Java

The bridge JAR runs as `java -jar`, so a `java` of version 17 or newer must be on `PATH`. GitHub-hosted `ubuntu-latest` runners have one. On a runner without Java, or with an older default such as `ubuntu-22.04` with Java 11, add [`actions/setup-java`](https://github.com/actions/setup-java) before the lint step. When `java` is not found the error is ``Failed to execute java: no `java` was found on PATH``, followed by that advice. With `strategy = "bridge"` it is the error of the run. With `strategy = "auto"` the linter then tries `liquibase update-sql`, and the message is part of the error only when that fails too. When `update-sql` succeeds and the JAR's path came from `PG_MIGRATION_LINT_BRIDGE_JAR`, the run goes on and prints one warning on stderr, `Warning: the bridge JAR that PG_MIGRATION_LINT_BRIDGE_JAR names, <path>, was not used:` followed by the bridge's error, whatever made the bridge fail (`..., <path>, is not there` when the JAR is missing). The one exception is a JAR older than this release: it gets the warning that says so, and no second one. Set `strategy = "bridge"` when you install the JAR with the GitHub Action, so that a bridge that cannot run fails the run instead.

## What the bridge runs

The bridge reads changelogs and generates SQL. It is built to run no command and no code that a changelog names, so that linting a changelog executes nothing from it. This is what it refuses:

- **`executeCommand`** is never run. The change has no SQL, so it is left out, and the other changes of its changeset are read as usual.
- **`customChange`** is left out the same way. The class it names is not loaded, so the changelog also loads when that class is not available to the bridge.
- For each such change the bridge prints one line on stderr:

  ```text
  Warning: Skipped change 'executeCommand' of changeset 'refresh-cache' (db/changelog/004-cache.xml): the bridge does not run commands or custom code of a changelog; the change has no SQL
  ```

- **`output`** prints nothing.
- **Preconditions** (`sqlCheck`, `customPrecondition` and the others) are read and never evaluated. Every changeset is linted, whatever its preconditions say.
- **`includeAll`** with a `resourceComparator` reads the files in Liquibase's standard order: the class is not loaded, and the bridge prints `Warning: the bridge does not load the class '<class>' that an includeAll names as its resourceComparator; the files are read in Liquibase's standard order`. With a `filter` the run fails, as the bridge cannot apply the filter: `Error processing changelog: the bridge does not load the class '<class>' that an includeAll names as its filter; the bridge does not read a changelog that names one`.
- **A value of the form `text!{some.Class}`** anywhere in an XML, YAML or JSON changelog fails the run. Liquibase would construct an object of that class from such a value; the form belongs to its snapshot files, and a changelog has no use for it. The error names the file and the value:

  ```text
  Error processing changelog: db/changelog/004-cache.xml: the value 'orders!{some.Class}' has the form 'text!{class}', from which Liquibase constructs an object of that class; the bridge does not read a changelog that holds one. If the value is data, write its change as a sql change of two or more lines, or in a formatted SQL changelog
  ```

  The value is judged as Liquibase would read it, with its `${...}` properties filled in. The test is on the form alone, so data of that form is refused too, though Liquibase would not convert it: any single-line value that holds `!{` and ends in `}`, such as a column `defaultValue` or an `insert` column `value` of `{"greeting":"Hi !{name}"}`, or the single-line text of a `sql` change that ends in `}`. Write such a change as a raw `sql` change whose text spans two or more lines, or in a formatted SQL changelog: a value of several lines is never refused, and formatted SQL changelogs are not affected.
- **A changelog the bridge refuses ends the run** (exit 2), with `strategy = "bridge"` and with `"auto"` alike. The two refusals are the `text!{some.Class}` value and the `includeAll` `filter`. Under `"auto"` the changelog is not handed to `liquibase update-sql`, which would do what the bridge refused to; the error ends with `A changelog the bridge refuses is not handed to liquibase update-sql.` `"auto"` falls back to `update-sql` only when the bridge cannot run or cannot read the changelog: no Java, no JAR, an older JAR, or any other failure of the bridge.
- XML is parsed with Liquibase's `secureParsing` on. `LIQUIBASE_SECURE_PARSING`, or the system property, does not turn it off for the bridge.

What a skipped change does to the database is unknown to the linter: a table that a `customChange` creates is one the linter has not seen created.

What the bridge does not control:

- **The bridge JAR itself.** The linter runs the JAR the configuration names and trusts it. Before v3.0.0 the bridge ran the command of an `executeCommand` change, and Liquibase constructed the classes named by a `customChange`, an `includeAll` and a `text!{class}` value while the bridge read the changelog. The linter gives such a JAR no changelog to read (see [An older bridge JAR](#an-older-bridge-jar)), but it tells an older bridge from this release's by asking the JAR, so a file at that path that is not a bridge at all still runs: use the `liquibase-bridge.jar` of v3.0.0 or later.
- **`strategy = "update-sql"`, and `"auto"` when it falls back.** `update-sql` hands the changelog to the Liquibase CLI, and so does `"auto"` when the bridge cannot run or fails without refusing the changelog. The CLI applies Liquibase's own rules, not the bridge's: it prints the command of an `executeCommand` as a comment without running it, and it loads and constructs the classes a changelog names. A project that lints changelogs it does not trust should set `strategy = "bridge"`, so that only the bridge ever reads them.
- **Files outside the changelog's directory.** An `include`, `includeAll` or `<property file="...">` path may hold `..`, and Liquibase follows it: `<include file="../outside/other.xml"/>` and `<property file="../outside/secret.properties"/>` are read, with or without `relativeToChangelogFile` or `search_paths`. A file read that way is parsed as a changelog or a properties file, and what it holds can appear in the SQL of findings.
- **Environment variables and Java system properties with `update-sql`.** The Liquibase CLI fills every environment variable it is started with, and every Java system property (`user.name`, `user.home`, `java.home`), into `${...}` in a changelog. The linter can only limit the variables it starts the CLI with. See [Environment variables in changelogs](#environment-variables-in-changelogs).

## Environment variables in changelogs

Liquibase fills environment variables and Java system properties into `${...}` in a changelog, before the changelog's own properties of the same name: `tableName="t_${DEPLOY_TOKEN}"` becomes a table name that holds the value, and the value then appears in generated SQL and in the messages of findings. In a pull request workflow that would let a changelog print any variable of the lint job, its secrets included.

The linter therefore keeps the environment out of `${...}`. A changelog reads a variable that way only when the config file lists it:

```toml
[liquibase]
pass_env = ["DEPLOY_REGION", "TENANT"]
```

This is about what `${...}` is filled in with, not about files. A changelog can still make Liquibase read a file outside its own directory as a properties file or a changelog (see "Files outside the changelog's directory" under [What the bridge does not control](#what-the-bridge-runs)), and where the operating system or a tool keeps environment variables in a file, that file is one a changelog can read. The linter does not limit which files a changelog reads.

- **What the child processes get.** `java` (for the bridge JAR) and the `liquibase` binary (for `update-sql`, and for the `liquibase --version` check of `--validate-config`) are not started with the environment of the linter. They get the variables a JVM needs to run, when they are set: `PATH`, `JAVA_HOME`, `JAVA_TOOL_OPTIONS`, `JDK_JAVA_OPTIONS`, `_JAVA_OPTIONS`, `LANG`, `LANGUAGE`, every `LC_*` variable, `TZ`, `TMPDIR`, `TEMP`, `TMP` and `HOME`, on Windows also `SystemRoot`, `USERPROFILE` and `PATHEXT`. They get the variables `pass_env` lists. They get nothing else: no `GITHUB_TOKEN`, no job secret, and no `LIQUIBASE_*` variable (`LIQUIBASE_COMMAND_PASSWORD`, `LIQUIBASE_LICENSE_KEY`, `LIQUIBASE_HOME`, `LIQUIBASE_DUPLICATE_FILE_MODE`) unless `pass_env` lists it. `JAVA_OPTS` is not passed either.
- **What a changelog can read with the bridge.** A `${name}` is filled in from, in this order: Liquibase's own parameters (`database.*`, `LIQUIBASE_EXECUTION_*`) and the properties the changelogs define (`<property>`, a `--property` line, a `<property file="...">`); then the variables `pass_env` lists. A changelog's own property therefore wins over a listed variable of the same name. Names are compared without regard to letter case, as Liquibase compares them. Nothing else of the environment is filled in: not the variables a JVM needs (`${HOME}`, `${PATH}`), and no Java system property (`${user.name}`, `${java.home}`, a `-D` option in `JAVA_TOOL_OPTIONS`). A `${name}` with no value stays in the SQL as it is written. Liquibase's parameters for the names of its own tables and their schema (`${database.databaseChangeLogTableName}`, `${database.databaseChangeLogLockTableName}`, `${database.liquibaseSchemaName}`) are fixed to `databasechangelog`, `databasechangeloglock` and `public`, whatever `liquibase.*` system properties or `LIQUIBASE_*` variables say.
- **`JAVA_TOOL_OPTIONS` is printed by the JVM.** A JVM that is started with `JAVA_TOOL_OPTIONS` (or `JDK_JAVA_OPTIONS`, `_JAVA_OPTIONS`) prints its content on stderr (`Picked up JAVA_TOOL_OPTIONS: ...`), and the linter forwards the bridge's stderr, so these variables should hold no secrets. No changelog has a part in that.
- **`pass_env` entries** are exact names of variables: letters, digits and `_`, not starting with a digit. A pattern such as `LIQUIBASE_*`, an empty entry or `NAME=value` is a config error (exit 2), and so are two entries that differ only in letter case (`region` and `REGION`), which would be one name to a changelog. A listed variable that is not set is passed to nobody and fills in nothing. A listed variable is readable by every changelog the run loads, so list only what may appear in findings.
- **With `update-sql`** the Liquibase CLI fills in every variable it gets, so there the JVM variables above (`${HOME}`, `${PATH}`, `${JAVA_TOOL_OPTIONS}`) and the listed ones are readable, and they win over a changelog's own property of the same name. The CLI still exposes every Java system property, which the linter cannot prevent. Set `strategy = "bridge"` when the changelogs are not trusted.

**Upgrading.** Before v3.0.0 every variable and system property was filled in. A changelog that relies on one now keeps its `${NAME}` until the config file lists `NAME` in `pass_env`, or, for a system property, until the changelog defines a property of that name. `${database.liquibaseSchemaName}`, which had no value and stayed as written, is now `public`, and `${database.databaseChangeLogTableName}` and `${database.databaseChangeLogLockTableName}` no longer follow `liquibase.*` system properties. What the run then reports:

- For a variable that is set in the environment of the linter and not listed, one warning on stderr per variable, with either strategy:

  ```text
  Warning: changeset 'create-orders' (db/changelog/001-orders.xml) holds ${DEPLOY_REGION}, which was not filled in. DEPLOY_REGION is an environment variable of this run, and a changelog reads an environment variable only when [liquibase] pass_env lists it: pass_env = ["DEPLOY_REGION"]
  ```

  The warning covers a `${NAME}` that reached the SQL of a changeset, and is always one line. One in the path of an `include`, an `includeAll` or a `<property file="...">` makes the bridge fail on the path (`Illegal character in opaque part`, or a file that does not exist). The error of the run then ends with `Hint: ${DEPLOY_REGION} was not filled in. DEPLOY_REGION is an environment variable of this run, ...`, with the same advice. `update-sql` gets no such hint.

  The warning and the hint tell which variable names exist in the environment of the run, when a changelog names them. They never hold a value.
- For a Java system property, the bridge prints `Warning: the changelog reads ${user.name}, which was not filled in: the bridge fills in no Java system property. Define 'user.name' as a property of the changelog`.
- A statement that no longer parses because of the `${NAME}` in it is reported as [PGM902](rules#pgm902), which names the placeholder. A `${NAME}` inside a string parses and is linted as it is written.

### An older bridge JAR

A bridge JAR from before v3.0.0 fills every environment variable and system property it is started with into changelogs, and what it prints while it reads a changelog, on stdout and on stderr, is partly the changelog's to choose. Nothing such a run prints can therefore prove which JAR ran, or be shown. The linter asks before any changelog is read: once per run it starts the JAR with the one argument `--bridge-protocol`, in the same cut-down environment. The bridge of this release reads no changelog then, prints `pg-migration-lint bridge protocol 2` on stdout and exits 0. Every older bridge exits 2 with its usage text, as it does without a `--changelog` argument. Only a JAR that gave the answer is run on a changelog. The question costs one start of the JVM, about 50 ms.

- With `strategy = "bridge"` and an older JAR the run fails (exit 2): ``The bridge JAR at <path> is older than this release of pg-migration-lint: it fills every environment variable and Java system property it is started with into ${...} in a changelog, where this release fills in only what liquibase.pass_env lists. It was not given a changelog to read. Replace it with the liquibase-bridge.jar of this release: download it from the assets of the release on GitHub, or set `bridge: true` on the GitHub Action, which installs it.``
- With `strategy = "auto"` the run falls back to `liquibase update-sql` when that works, and prints the same text as a warning on stderr, followed by `The changelogs were loaded with liquibase update-sql instead.`
- An older JAR never reads the changelog, so it prints nothing of it and runs nothing from it.
- A JAR that neither answers nor exits with the usage of a bridge (a corrupt file, a JVM that does not start, a JAR that is something else) is reported with its exit status and what it printed, and is not called older. It read no changelog either.

After the answer, a bridge whose stdout is not JSON is reported as `Failed to parse bridge JSON: ...`, with the advice to look for a JVM option that logs on stdout (`-Xlog` in `JAVA_TOOL_OPTIONS`, `JDK_JAVA_OPTIONS` or `_JAVA_OPTIONS`): the bridge prints only JSON there.

## Line numbers

With the bridge JAR a finding is on a line of the changelog file. How exact that line is depends on the format of the file:

| Format | A finding is on |
|--------|-----------------|
| Formatted SQL (`--liquibase formatted sql`) | The line its statement starts on. |
| YAML, JSON | The line that names the change that generates the statement, such as `- createIndex:`. All statements of one change are on that line. A statement of a `sql` change is on the line where its text starts: the line of the inner `sql:` key, or its own line of a block (`sql: \|`). |
| XML | The changeset's line (the line that holds `id="..."`) for its first statement, and one line further down for each statement after it. |

The lines of a formatted SQL changeset are found by looking for each statement in the file. `--rollback`, `--preconditions`, `--comment` and other comment lines, blank lines, `splitStatements:false` and `endDelimiter` do not shift them, and two statements written on one line are both on that line. Liquibase hands over the statements with their comments removed and their properties filled in. Each statement is therefore looked for in the lines with their comments taken out, so a copy of it inside a comment is not taken for it. A statement that is still not found is placed on the first line after the statement before it that holds its first keyword.

In YAML and JSON a change that is not written under `changes:` is on the line of its `changeSet` key, and so is every change of a changeset whose changes Liquibase reports differently from the way the file lists them. A change that generates SQL of several lines, such as a `createView` with a query of several lines, takes those lines from its own line down; a change after it is still on its own line.

A plain SQL file that a changelog includes, one without a `--changeset` line, is reported on its own lines too.

A changeset the bridge cannot find in its file has every finding on line 1 of the file, never on a line counted from the changeset, and the bridge prints `Warning: N changeset(s) of formatted SQL, YAML or JSON changelogs were not found in their files` on stderr. That happens when Liquibase records the changeset under a path that is not a file (a `logicalFilePath`). A YAML or JSON `id` that YAML reads as a number, a boolean or a date (`002`, `1.10`, `yes`, `2024-01-15`) is found: the bridge compares it the way Liquibase reports it, and takes a changeset by its place in the file when the file holds as many changesets as Liquibase reports for it. A YAML or JSON changeset written once per database under one `id` (`dbms: oracle`, `dbms: postgresql`) is found at the one whose `dbms` allows PostgreSQL; when the file still holds more changesets of that `id` and author than Liquibase reports, none is picked and they are reported on line 1. A changelog that is not UTF-8 is read as ISO-8859-1.

This needs the `liquibase-bridge.jar` of v3.0.0 or later. An older JAR is not used at all: see [An older bridge JAR](#an-older-bridge-jar).

`liquibase update-sql` does not say where a changeset stands in its file. With that strategy every changeset's statements are numbered from line 1, in every format.

## Changes the bridge skips

The bridge takes the SQL of each change of a changeset from Liquibase, without a database. A change whose SQL it does not have is skipped, alone: the other changes of its changeset are read, linted and replayed as usual.

Before v3.0.0 one such change made the bridge skip its whole changeset, so a table created next to a `loadData` was unknown to the linter, and findings on it said the linter had not seen it created. Those changesets are now read, so a run can report findings that it did not report before: on the other changes of such a changeset, and on later statements that work on what it creates.

For each skipped change the bridge prints one line on stderr that names the change, its changeset and the file. At the end it prints one line with a count. The count leaves out the `executeCommand` and `customChange` changes, which have no SQL to miss:

```text
Warning: Skipped change 'loadData' of changeset 'create-and-load-countries' (db/changelog/001-countries.xml): the bridge does not read the file data/countries.csv, so the SQL of the change is not known
Warning: 1 change(s) were skipped; their SQL is neither linted nor replayed. The other changes of their changesets are read as usual
```

| Change | What happens |
|--------|--------------|
| `loadData`, `loadUpdateData` | Always skipped, whether the CSV file exists or not: the bridge does not read it. The rows are not seen as `INSERT` statements, so PGM301 does not report them. |
| `sqlFile` | Always skipped: the bridge does not read the file ([#623](https://github.com/robert-sjoblom/pg-migration-lint/issues/623)). |
| `createProcedure`, `createView` with `path` | Always skipped, for the same reason. Written with the SQL inline, they are read. |
| `stop` | Always skipped. The changes before and after it in the changeset, and the changesets after it, are read, though Liquibase would stop there. |
| `executeCommand`, `customChange` | Always skipped: the bridge never runs them. See [What the bridge runs](#what-the-bridge-runs). |
| `output` | Not skipped: it has no SQL, prints nothing and gets no warning. |
| Any other change | Skipped when Liquibase fails to generate its SQL. The line on stderr gives Liquibase's message. |

The SQL of a skipped change is absent from the schema the linter builds. What a skipped `sqlFile`, `createProcedure` or `createView` creates, alters or drops is not known to later changesets: a statement on a table it creates is reported as one on a table the linter has not seen created, and a table it alters is judged as it was before. A `loadData` only inserts rows, so skipping it leaves the schema as it is.

A changeset whose changes are all skipped, or have no SQL, gives nothing to lint. The statements that remain keep their lines: in YAML and JSON each is on the line of its own change, and in XML they follow the changeset's line one after the other, without a line for the skipped change.

`liquibase update-sql` reads these files itself: with that strategy the rows of a `loadData` arrive as `INSERT` statements and the SQL of a `sqlFile` is linted. A `loadData` whose CSV file does not exist makes `update-sql` fail, as it makes Liquibase fail.

## Suppression comments

`pgm-lint:suppress-file` works in every format that has comments, with both strategies. `pgm-lint:suppress` needs the bridge JAR, and what it covers depends on the format:

A directive reaches over blank lines and comment lines (`--` lines, single-line `<!-- ... -->` comments and, in YAML, `#` lines) to the next line that is none of these. A line that holds a `/* ... */` comment is not passed over: it is the line the directive covers. A directive left at the end of a changeset, above its `--rollback` lines or as a dangling `#` comment before the next `- changeSet:`, therefore covers that next changeset.

**Formatted SQL.** A `-- pgm-lint:suppress` comment directly above a `--changeset` line covers every statement of that changeset. Directly above a statement it covers that statement, as in a plain SQL file. Other comment lines and blank lines may stand in between. In a formatted SQL file that is linted as a plain SQL file (`[migrations] strategy = "filename_lexicographic"`, the default), a comment above a `--changeset` line covers the statement after it, as any comment above a statement does.

```sql
--liquibase formatted sql

-- pgm-lint:suppress PGM001
--changeset dev:index-orders
CREATE INDEX orders_status_idx ON orders (status);
CREATE INDEX orders_created_idx ON orders (created_at);

--changeset dev:index-customers
CREATE INDEX customers_name_idx ON customers (name);
-- pgm-lint:suppress PGM001
CREATE INDEX customers_email_idx ON customers (email);
```

Here only `customers_name_idx` is still reported.

**YAML.** A `# pgm-lint:suppress` comment covers the YAML node it stands directly above: every line from the next line down to the next line that is indented no deeper. The items of a list written in the column of its key (`changes:` with `- createIndex:` directly under the `c`) belong to that key. Directly above the `- changeSet:` line that is every change of the changeset. Directly above a change (`- createIndex:`, `- sql:`) it is every statement of that change, however the change is written. A changeset written wholly in flow style (`- {changeSet: {...}}`) is the exception: a `#` comment above it covers nothing, so use `# pgm-lint:suppress-file` for it. `# pgm-lint:suppress-file` covers the file.

```yaml
databaseChangeLog:
  # pgm-lint:suppress PGM001
  - changeSet:
      id: index-orders
      author: dev
      changes:
        - createIndex:
            indexName: orders_status_idx
            tableName: orders
            columns:
              - column:
                  name: status
  - changeSet:
      id: index-customers
      author: dev
      changes:
        # pgm-lint:suppress PGM001
        - createIndex:
            indexName: customers_email_idx
            tableName: customers
            columns:
              - column:
                  name: email
```

To cover one statement of a `sql` change that holds several, write a SQL comment above the statement, inside the block:

```yaml
        - sql:
            sql: |
              CREATE INDEX CONCURRENTLY customers_name_idx ON customers (name);
              -- pgm-lint:suppress PGM001
              CREATE INDEX customers_city_idx ON customers (city);
```

**JSON.** JSON has no comments, so a JSON changelog cannot hold a suppression comment. Disable the rule in the configuration (`[rules] disabled`), or move the changeset to a changelog of another format.

**XML.** A `<!-- pgm-lint:suppress PGM001 -->` comment directly above a `<changeSet>`, or inside it, suppresses the rule for every statement of that changeset. The `<changeSet` tag may be wrapped over several lines, but its `id` must be written `id="..."`, with double quotes and no spaces around `=`: otherwise the bridge does not find the changeset's line and the comment does nothing.

With `liquibase update-sql` the lines of findings are counted from each changeset, not from the start of the file, so a `-- pgm-lint:suppress` comment is matched against the wrong line (it covers a finding only where the two happen to agree, as it always has there) and a `#` comment covers nothing. Use `pgm-lint:suppress-file` there.

## Notes

> **Note:** Rollback SQL is never linted. Both strategies read only the SQL a changeset runs on `update`: the contents of `<rollback>` blocks, and the rollback Liquibase derives for changes like `createTable`, never reach the linter or its schema model. The filename rule that makes the SQL loader ignore down migrations (`.down.sql`) is not applied to Liquibase changelogs or to the files they include.

> **Note:** A changed changelog that no changeset was loaded from is not linted. When such a file exists, lies under the master changelog's directory and holds a changeset, the linter prints `Warning: changed file '...' is under the changelog directory but no changeset was loaded from it` on stderr. The usual causes are a new changelog file that no changelog includes yet, and a `logicalFilePath` that makes Liquibase record the changesets under a path other than the file's. A changelog that only includes other files gets no warning.

> **Note:** With `strategy = "auto"`, when both the bridge JAR and `update-sql` fail, the error lists what each of them reported, with a loader's output indented under its name. The hint to check the JRE, `bridge_jar_path` and `binary_path` is printed only when neither `java` nor `liquibase` could be run; once one of them ran, what it reported is the cause.

> **Note:** `liquibase update-sql` rejects changelogs that `<include>` the same file more than once ("duplicate identifiers" validation error). The bridge JAR does not have this limitation. In production, Liquibase silently skips already-applied changesets, so duplicate includes are harmless. Prefer the bridge JAR for maximum compatibility.

> **Note:** Once one rule fires `group_threshold` times in one file (default 5, under `[output]`), the findings are reported as one finding at the lowest line. Code Scanning tracks an alert by that primary location, so in a single-file changelog a new changeset's violation can join an existing group instead of showing up as a new alert. Set `group_threshold = 0` under `[output]` to report every finding separately.
