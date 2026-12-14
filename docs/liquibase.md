---
layout: default
title: Liquibase Support
---

# Liquibase Support

The linter reads Liquibase changelogs with the bridge. That's a Java program, `liquibase-bridge.jar`, that comes with every release.

## Quick start

Put this in a file named `pg-migration-lint.toml` at the root of your repository:

```toml
[migrations]
paths = ["db/changelog/migrations.xml"]
strategy = "liquibase"
```

`paths` is the master changelog file. Don't point it at the directory. The linter follows the includes from there.

Then add `bridge: true` to the action step in your workflow. The whole workflow is in [Liquibase changelogs](github-actions#liquibase-changelogs).

```yaml
      - name: Lint changed migrations
        uses: robert-sjoblom/pg-migration-lint@v3
        with:
          bridge: true
          fail-on: major
```

The action then installs the bridge from the same release as the linter. The bridge needs Java 17 or newer. GitHub-hosted `ubuntu-latest` runners have it.

The linter looks for `pg-migration-lint.toml` in the directory it runs in. That's the repository root unless you set `working-directory`. If your config file has another name or is somewhere else, set `config-path`.

Don't set `bridge_jar_path` when you use `bridge: true`. The path in the config file wins over the bridge the action installed. If there's no bridge at that path, the run fails with `Bridge JAR not found at: <path>`.

### Spring Boot layout

In a Spring Boot project the includes are relative to `src/main/resources`. Tell the linter:

```toml
[liquibase]
search_paths = ["src/main/resources"]
```

`paths` is still the full path to the master changelog, like `src/main/resources/db/changelog/db.changelog-master.yaml`. More in [Where includes are resolved from](#where-includes-are-resolved-from).

### Without the action

Download `liquibase-bridge.jar` from the same [release](https://github.com/robert-sjoblom/pg-migration-lint/releases) as your binary. Put it at `tools/liquibase-bridge.jar` next to the config file. If you want it somewhere else, set `bridge_jar_path` under `[liquibase]`. You also need Java 17 or newer on `PATH`. More in [Which JAR is used](#which-jar-is-used) and [Java](#java).

## The strategy keys

`[migrations] strategy` is `"liquibase"` or `"filename_lexicographic"`. `[liquibase] strategy` has one value, `"bridge"`. It's the default, so you can leave the key out. Any other value in either key is a config error (exit 2). `"auto"` and `"update-sql"` are gone, see [Upgrading from update-sql or auto](#upgrading-from-update-sql-or-auto).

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
- List several roots when the includes span them, such as a shared changelog module. Includes resolve against all of them, and an `includeAll` directory that exists in several roots is read from all of them. A file that two roots have under the same relative path is refused by Liquibase by default, and the run exits 2. When Liquibase is told to warn instead (`LIQUIBASE_DUPLICATE_FILE_MODE=WARN` in the environment, and `pass_env = ["LIQUIBASE_DUPLICATE_FILE_MODE"]` so that Liquibase gets the variable, see [Environment variables in changelogs](#environment-variables-in-changelogs)), the file of the first root in `search_paths` order is used.
- Findings name the files on disk (`src/main/resources/db/changelog/001-create-accounts.sql`), and `--changed-files` takes the same paths, as without the setting.
- `--validate-config` checks that every root is a directory and that each changelog is under one of them.
- The warning for a changed changelog that no changeset was loaded from (see the notes below) then covers every changelog under a root, not only those under the master's directory.

You need the setting when an `include` or `includeAll` path only exists under some parent directory of the master changelog. Includes marked `relativeToChangelogFile: true` resolve either way. The path of a `sqlFile` change, and of a `createProcedure` or `createView` written with `path`, is resolved the same way: against the roots, or beside the changelog with `relativeToChangelogFile` (see [SQL in a file of its own](#sql-in-a-file-of-its-own)).

**Paths written with a `classpath:` prefix.** The bridge reads directories and does not resolve the `classpath:` or `classpath*:` prefix, with `search_paths` set or not. Write the path without the prefix (`file: db/changelog/001.sql`), which Liquibase resolves the same way at run time, and name its resource root in `search_paths` when that is not the directory of the master changelog.

- An `include` or `includeAll` path written with the prefix ends the run (exit 2). The error names the changelog that holds the path and what to write:

  ```text
  [bridge] Error processing changelog: db/changelog/master.yaml: the path 'classpath:db/changelog/001.sql' was not found: the bridge does not resolve the classpath: prefix. Write the path without the prefix, 'db/changelog/001.sql', which Liquibase resolves the same way at run time. If the path is relative to a resource root that is not the directory of the master changelog, name that root in [liquibase] search_paths
  ```

  For a path marked `relativeToChangelogFile` the error ends at `at run time`, without the sentence about `search_paths`. A `<property file="...">` path gets the same error, unless it is marked `relativeToChangelogFile`, which fails with Liquibase's own message.
- A `sqlFile` path written with the prefix, or the `path` of a `createProcedure` or `createView`, is not found either. The change is skipped with a warning that says the same, and its SQL is not linted (see [SQL in a file of its own](#sql-in-a-file-of-its-own)).
- In one place the prefix loads: `classpath:` or `classpath:/` (not `classpath*:`) on an `include` or `includeAll` marked `relativeToChangelogFile: true`, in a changelog that lies directly in a resource root. Liquibase drops the prefix there itself. Other spellings fail in practice; one with `..` directly after the prefix (`classpath:/../db/001.sql`) can load, because Liquibase normalizes the path before it looks.
- A `migrations.paths` entry is a path to a file on disk and takes no prefix.

## The bridge JAR

Changelogs are read by the bridge JAR: a small Java program that embeds Liquibase and reports the SQL of each changeset with the file and the line it comes from. It is the only Liquibase loader, so a Liquibase project needs the JAR and a Java runtime (see [Java](#java)). The linter never starts the `liquibase` binary, and a Liquibase CLI on the runner is not used. The JAR bundles Liquibase 4.33.0, see [The Liquibase in the bridge](#the-liquibase-in-the-bridge). Where the JAR comes from depends on how you run the linter:

- **With the GitHub Action**, set its `bridge: true` input. The action installs the JAR of the same release as the binary, verified against its SHA-256, and the linter uses it. The workflow has no download step and the config file needs no `bridge_jar_path`. See [Liquibase changelogs](github-actions#liquibase-changelogs).
- **Anywhere else**, download `liquibase-bridge.jar` from the [release](https://github.com/robert-sjoblom/pg-migration-lint/releases) your binary came from and place it at the configured `bridge_jar_path`. From v3.0.0 on a release also has `liquibase-bridge.jar.sha256`: run `sha256sum -c liquibase-bridge.jar.sha256` next to the JAR to check the download.

### Upgrading from update-sql or auto

Before v3.0.0, `[liquibase] strategy` also took `"update-sql"`, which ran the `liquibase update-sql` of a Liquibase CLI on the runner, and `"auto"`, the default, which tried the bridge and then `update-sql`. Both were removed in 3.0, with the two keys only `update-sql` read. A configuration that still has one of these is a config error (exit 2) that names the line and says what to do:

| In the config file | What to do |
|---|---|
| `strategy = "update-sql"` or `strategy = "auto"` | Delete the line, or write `strategy = "bridge"`. |
| `binary_path` | Delete the line. The Liquibase CLI is no longer started. |
| `properties_file` | Delete the line. Only `update-sql` read it, as `--defaults-file`; the bridge never did. |
| `bridge_jar_path`, with `bridge: true` on the GitHub Action | Delete the line. A path written in the config file wins over the JAR the action installs, so a line left from the 2.x example, `bridge_jar_path = "tools/liquibase-bridge.jar"`, fails with `Bridge JAR not found at: <path> (set by liquibase.bridge_jar_path)`. Keep the line only when it names a JAR of your own. |
| no `strategy` line | Nothing to change in the file. The default is now `"bridge"`. |

Then make sure the bridge can run: the runner needs Java 17 or newer and the `liquibase-bridge.jar` of the release, as described above. With the GitHub Action that is `bridge: true`. A project that ran on `"auto"` without a bridge JAR was linted through `update-sql` and now fails with `Bridge JAR not found at: <path>` until the JAR is there. `--validate-config` fails for such a project too (exit 2): under `"auto"` it passed with `bridge JAR: NOT found`, as `update-sql` could still run.

What changes for a project that was linted through `update-sql`:

- Findings are on the lines of the changelog file. `update-sql` counted the lines of every changeset from 1, so a `-- pgm-lint:suppress` comment was matched against the wrong line; with the bridge it covers the statement below it (see [Suppression comments](#suppression-comments)).
- The statements of a `sqlFile` are reported in the SQL file, not in the changelog (see [SQL in a file of its own](#sql-in-a-file-of-its-own)).
- `runInTransaction="false"` is read per changeset. `update-sql` did not report it, so PGM003 fired on `CONCURRENTLY` statements of such changesets.
- A changelog that includes the same file twice is read. `update-sql` rejected it.
- The rows of a `loadData` are not read: the change is skipped with a warning (see [Changes the bridge skips](#changes-the-bridge-skips)). `update-sql` turned them into `INSERT` statements.
- The bridge reads changelogs as Liquibase 4.33.0 does, not as the Liquibase CLI of the runner did, and under its own rules: see [What the bridge runs](#what-the-bridge-runs), [Environment variables in changelogs](#environment-variables-in-changelogs) and [Which files a changelog can read](#which-files-a-changelog-can-read). A value from a `liquibase.properties` file is not read; define it as a property of the changelog, or pass it as an environment variable listed in `pass_env`.

## The Liquibase in the bridge

The bridge JAR bundles Liquibase 4.33.0 and reads your changelogs as that version does, whatever version of Liquibase applies them to your databases. 4.33.0 is the last release under the Apache License 2.0; Liquibase 5.0 and later are under the Functional Source License, and the JAR does not contain them. The other libraries in the JAR are the ones Liquibase 4.33.0 needs and Gson, all under the Apache License 2.0 except `jaxb-api`, which is under CDDL 1.1 or GPL 2 with the Classpath Exception. The JAR carries the texts: `META-INF/LICENSE` in it is the Apache License 2.0 followed by a list of every library with its licence, the other licence texts are under `META-INF/licenses/`, and `META-INF/NOTICE` holds the libraries' notices.

Changelogs written for Liquibase 5 are read with these limits:

- **An XML changelog that names a later schema**, such as `dbchangelog-5.0.xsd`, is checked against the schema of 4.33.0. The bridge prints `Warning: a changelog names the schema dbchangelog-5.0.xsd, which the Liquibase in the bridge (4.33.0) does not have; the changelog is checked against the schema of that Liquibase`. `dbchangelog-latest.xsd` is the schema of 4.33.0 too, without a warning.
- **An element or attribute only the 5.0 schema has**, such as `failOnError` on `modifyChangeSets`, fails the bridge with the XML parser's error. YAML and JSON changelogs have no schema, and `failOnError` is accepted there.
- **A formatted SQL changelog with a second `--liquibase formatted sql` line** fails with `Duplicate formatted SQL header at line <n>`. Liquibase 5 reads that line as a comment.
- **`logicalFilePath:` on the `--liquibase formatted sql` line** is honoured, as it is on a `--changeset` line: Liquibase records the changesets of the file under that path. Liquibase 5.0.1 ignored the attribute on that line. The linter is not affected: it reports a changeset under the file it is written in (see the [notes](#notes)).
- **The formatted SQL directives of Liquibase 5** (`--include file:`, `--includeAll`, `--tagDatabase:`, `--rollbackSqlFile`) are plain comments to 4.33.0. The files they name are not read and not linted, and nothing is printed about it. Include such files from an XML, YAML or JSON changelog to have them linted.
- **An unknown change in another XML namespace** that has no attributes and no children, such as `<ext:foo/>`, is passed over without a message. Liquibase 5 fails with `Unknown change type`.

The bridge lists the foreign keys of a `createTable` in the order the changelog lists their columns. Liquibase's own order for them is arbitrary and changes with the Java version and the machine, so findings on such a table could come in a different order from one run to another.

## Which JAR is used

The linter takes the path of the bridge JAR from the first of these that applies:

1. `bridge_jar_path` under `[liquibase]` in the config file. A relative path is resolved against the directory of the config file.
2. The environment variable `PG_MIGRATION_LINT_BRIDGE_JAR`, when it is set and not empty. The GitHub Action sets it with `bridge: true`. The path is used as it is written, so a relative one is relative to the working directory.
3. The default, `tools/liquibase-bridge.jar`, next to the config file, or in the working directory when there is no config file.

Use the bridge from the same release as the linter. An older one is refused, see [An older bridge JAR](#an-older-bridge-jar).

When the JAR is not at its path the run fails (exit 2) with `Bridge JAR not found at: <path>`, followed by what the bridge needs and where to get the JAR. When the variable set the path, the error names the variable: `Bridge JAR not found at: <path> (set by the environment variable PG_MIGRATION_LINT_BRIDGE_JAR)`. When the config file set it, the error says `(set by liquibase.bridge_jar_path)` and that the line wins over the JAR the GitHub Action installs: with `bridge: true`, delete the `bridge_jar_path` line. If the variable names a JAR that is there, the error says that the line overrides it. For the default it names the path alone.

`pg-migration-lint --validate-config` prints the path and which of the three set it, for example `bridge JAR: found (<runner temp>/pg-migration-lint-bridge/liquibase-bridge.jar; set by the environment variable PG_MIGRATION_LINT_BRIDGE_JAR)`. A JAR that is not at its path is an error there too (exit 2). `found` says that a file is at the path: `--validate-config` starts no program, neither a JVM nor a `liquibase` binary, so an older JAR is `found` there too and is refused only by a lint run (see [An older bridge JAR](#an-older-bridge-jar)).

## Java

The bridge JAR runs as `java -jar`, so a `java` of version 17 or newer must be on `PATH`. GitHub-hosted `ubuntu-latest` runners have one. On a runner without Java, or with an older default such as `ubuntu-22.04` with Java 11, add [`actions/setup-java`](https://github.com/actions/setup-java) before the lint step. When `java` is not found the error is ``Failed to execute java: no `java` was found on PATH``, followed by that advice. It is the error of the run (exit 2): there is no other loader to fall back to.

The linter reads the bridge's JSON from stdout. HotSpot prints its own warnings there too. If two JVMs start at the same moment under one user, one of them can print `[warning][perf,memops] Cannot use file /tmp/hsperfdata_<user>/<pid> because it is locked by another process` before the JSON. A Gradle or Maven build next to the lint step is enough. So the linter starts `java` with these options:

| Option | What it does |
|---|---|
| `-XX:-UsePerfData` | No file under `/tmp/hsperfdata_<user>`. `jps` and `jstat` don't see the bridge. |
| `-Xlog:disable -Xlog:all=warning:stderr` | JVM warnings and errors go to stderr. An `-Xlog` in `JAVA_TOOL_OPTIONS` or `JDK_JAVA_OPTIONS` stops working. If it names a file, the file is created and stays empty. |
| `-XX:+DisplayVMOutputToStderr` | Other JVM output, like `-XX:+PrintCommandLineFlags`, goes to stderr. |

Some things can still print on stdout:

- An `-Xlog` in `_JAVA_OPTIONS`, because the JVM reads that variable last.
- `--show-version` in `JDK_JAVA_OPTIONS`.
- A Java agent.
- A `java` on `PATH` that is a wrapper script and prints.

The run then fails with exit 2 and `Failed to parse bridge JSON: ...`. The error shows the first 5 lines of stdout that aren't blank, each cut at 200 characters, so you can see what printed there. It also says which of `JAVA_TOOL_OPTIONS`, `JDK_JAVA_OPTIONS` and `_JAVA_OPTIONS` are set.

To log the bridge's JVM, put `-Xlog:...:file=<path>` in `_JAVA_OPTIONS`. A log that goes to a file doesn't touch stdout.

OpenJ9 ignores the two `-XX` options. It prints `JVMJ9VM007W Command-line option unrecognised` for each `-Xlog` option. You'll see those two lines in the log. The run works. Other JVMs that aren't HotSpot were not tested.

## Time and output limits

The linter runs on pull requests, so a changelog is input nobody has reviewed yet, and how long the bridge runs and how much it prints is partly the changelog's to choose. Each run of the bridge is therefore bounded:

```toml
[liquibase]
timeout_seconds = 300
```

- **Time.** One run of `java` may take `timeout_seconds` (default 300): the run that reads one `migrations.paths` entry, and the short one before it that asks the JAR for its protocol. A run that takes longer is stopped and the lint fails (exit 2): `The bridge was started to read the changelog <path> and had not finished within its timeout (liquibase.timeout_seconds = 300), so it was stopped. Raise the setting (default 300) if the changelogs really take longer to read. A changelog that makes Liquibase hang or loop ends here too.` What the bridge had printed on stderr follows. Raise the setting when your changelogs really take that long, for instance on a slow runner. It takes 1 to 86400 (a day); 0, a negative number and anything larger are config errors, and there is no value for "no timeout".
- **stdout.** The bridge prints the JSON of the changesets there, about 350 bytes for a small changeset, so some megabytes for ten thousand of them. A run that prints more than 128 MiB is stopped at once and the lint fails (exit 2): `The bridge was started to read the changelog <path> and printed more than 128 MiB on stdout, so it was stopped. Its stdout is the JSON of the changesets, which is far smaller for any project; a changelog that makes the bridge print without end stops here. The limit is not a setting.`
- **stderr.** The bridge prints its warnings there, such as the line for a change it skips. More than 1 MiB of it does not fail the run: the lines in the first and in the last 512 KiB are kept, with a line between them that says how many bytes were left out, and shown as always. Only whole lines are kept, so a line that is cut at either end of the gap is left out with it. If the reason for a failure was in the part that was left out, the error does not show it; run the bridge on the changelog by hand to see all of it.

The two output limits are not settings. They are far above what any project prints, and they keep one run of the bridge from filling the memory of the job.

The limits are on the bridge, the `java` the linter starts. The linter's own work on the changesets the bridge returns is not timed.

Only that `java` is stopped. The bridge starts no program of its own (see [What the bridge runs](#what-the-bridge-runs)), so with a `java` that is the JVM nothing is left running. A `java` on `PATH` that is a wrapper script and starts the JVM without `exec` is different: stopping the wrapper leaves its JVM running. If such a wrapper exits while a process it started still holds its output, the lint fails after 5 seconds and says so, instead of waiting for that process.

## What the bridge prints

The linter shows what the bridge prints on stderr: after a run that succeeded as lines of its own stderr, and after a run that failed inside its error. Every such line starts with `[bridge] `:

```text
[bridge] Warning: Skipped change 'loadData' of changeset 'create-and-load-countries' (db/changelog/001-countries.xml): the bridge does not read the file data/countries.csv, so the SQL of the change is not known
```

```text
Error: Failed to load Liquibase migrations: Liquibase bridge failed: Bridge JAR exited with exit status: 1 and printed on stderr:
[bridge] Error processing changelog: liquibase.exception.SetupException: The file changes/001-orders.xml was not found in the configured search path:
[bridge] More locations can be added with the 'searchPath' parameter.
[bridge] liquibase.exception.ChangeLogParseException: liquibase.exception.SetupException: The file changes/001-orders.xml was not found in the configured search path:
[bridge] More locations can be added with the 'searchPath' parameter.
[bridge] 	at liquibase.parser.core.xml.AbstractChangeLogParser.parse(AbstractChangeLogParser.java:25)
[bridge] 	at com.pgmigrationlint.LiquibaseBridge.entriesOf(LiquibaseBridge.java:680)
```

That is the start of what a run prints for a master changelog that includes a file which does not exist; the rest of the Java stack trace follows, about 30 more lines, each marked the same way. When the linter has a hint of its own for the failure, such as `Hint: ${NAME} was not filled in ...`, it follows the marked lines without the mark.

Much of what Liquibase prints is the changelog's to choose: a changeset id, a file name, a value it quotes. On a pull request that is the author's text, so the mark is there to tell it from the linter's own. A line that starts with `[bridge] ` was printed by the bridge, whatever it says after that; a `Hint:`, `Warning:` or `Error:` line without the mark is the linter's. In a marked line a control character is written out (`\u{1b}` for an escape character, `\r` for a carriage return; a tab is kept, as the frames of a stack trace start with one), so a changelog cannot overwrite the mark, recolour the log or hide lines, and no line can be a GitHub Actions workflow command.

Before v3.0.0 these lines were printed as they came, and a failed run had the bridge's first line directly after `Bridge JAR exited with status ...: `. A script that picks `Warning: Skipped change` lines out of the linter's stderr by their start now finds them after `[bridge] `.

## Encoding and locale

The bridge reads changelogs as UTF-8 and writes UTF-8, whatever the locale of the job: `LC_ALL=POSIX`, `C` or no locale at all, as in many containers, gives the same findings as a UTF-8 locale. A table named `räksmörgås` is reported as `räksmörgås`. An XML changelog that declares another encoding, and a `sqlFile` with an `encoding` attribute, are read in that encoding. A properties file is read as ISO-8859-1, as Liquibase reads one.

A formatted SQL changelog cannot name its encoding. If yours are not UTF-8, set Liquibase's own `LIQUIBASE_FILE_ENCODING` (for example `ISO-8859-1`) for the lint step and list it in `[liquibase] pass_env`; without the `pass_env` entry the variable does not reach the bridge.

File names are the one limit. On Linux the JVM takes the encoding of file names from the locale, and nothing else can set it. Under a locale that is not UTF-8, a changelog, a search path, an included file or a SQL file whose name holds a character outside ASCII cannot be opened or cannot be reported under its name, and the bridge refuses the changelog (exit 2) with the reason:

```text
Error processing changelog: refused to read 'tabeller/smörgås.xml': its name holds characters outside ASCII, and this JVM encodes file names as ANSI_X3.4-1968, not UTF-8, which the locale it runs under decides (LC_ALL, LC_CTYPE, LANG): run it under a UTF-8 locale, such as LC_ALL=C.UTF-8
```

A path given on the command line or found in a directory is not quoted, because the JVM does not have it as it is written: the message says which it is (`refused to read files: the --changelog argument holds characters outside ASCII that this JVM could not decode, and ...`, `refused to read 'alla': the name of a file under it holds characters outside ASCII, and ...`). The encoding in the message is the JVM's name for that of the locale (`ANSI_X3.4-1968` is ASCII). A file in an `includeAll` directory that Liquibase would not read as a changelog, such as a `LÄSMIG.md`, fails nothing.

This also fails a run that used to pass: under a locale that is not UTF-8, a `sqlFile`, `createProcedure` or `createView` path outside ASCII was skipped with a warning, and is now refused.

Set `LC_ALL=C.UTF-8` (or another UTF-8 locale) for the lint step, or keep file names in ASCII. The linter passes `LANG` and the `LC_*` variables on to the JVM and sets none itself.

## What the bridge runs

The bridge reads changelogs and generates SQL. It is built to run no command and no code that a changelog names, so that linting a changelog executes nothing from it. The [Security Model](security) sums up this section and the limits on time, output, environment variables and files on one page, with what is not protected. This is what it refuses:

- **`executeCommand`** is never run. The change has no SQL, so it is left out, and the other changes of its changeset are read as usual.
- **`customChange`** is left out the same way. The class it names is not loaded, so the changelog also loads when that class is not available to the bridge.
- For each such change the bridge prints one line, which the linter shows on stderr (see [What the bridge prints](#what-the-bridge-prints)):

  ```text
  [bridge] Warning: Skipped change 'executeCommand' of changeset 'refresh-cache' (db/changelog/004-cache.xml): the bridge does not run commands or custom code of a changelog; the change has no SQL
  ```

- **`output`** prints nothing.
- **Preconditions** (`sqlCheck`, `customPrecondition` and the others) are read and never evaluated. Every changeset is linted, whatever its preconditions say.
- **`includeAll`** with a `resourceComparator` reads the files in Liquibase's standard order: the class is not loaded, and the bridge prints `Warning: the bridge does not load the class '<class>' that an includeAll names as its resourceComparator; the files are read in Liquibase's standard order`. In an XML changelog both messages name the class as the file writes it, a `${...}` not filled in. With a `filter` (or `resourceFilter`) the run fails, as the bridge cannot apply the filter: `Error processing changelog: the bridge does not load the class '<class>' that an includeAll names as its filter; the bridge does not read a changelog that names one`.
- **A value of the form `text!{some.Class}`** anywhere in an XML, YAML or JSON changelog fails the run. Liquibase would construct an object of that class from such a value; the form belongs to its snapshot files, and a changelog has no use for it. The error names the file and the value:

  ```text
  Error processing changelog: db/changelog/004-cache.xml: the value 'orders!{some.Class}' has the form 'text!{class}', from which Liquibase constructs an object of that class; the bridge does not read a changelog that holds one. If the value is data, write its change as a sql change of two or more lines, or in a formatted SQL changelog
  ```

  The value is judged as Liquibase would read it, with its `${...}` properties filled in. The test is on the form alone, so data of that form is refused too, though Liquibase would not convert it: any single-line value that holds `!{` and ends in `}`, such as a column `defaultValue` or an `insert` column `value` of `{"greeting":"Hi !{name}"}`, or the single-line text of a `sql` change that ends in `}`. Write such a change as a raw `sql` change whose text spans two or more lines, or in a formatted SQL changelog: a value of several lines is never refused, and formatted SQL changelogs are not affected.
- **A changelog the bridge refuses ends the run** (exit 2). The refusals are the `text!{some.Class}` value, the `includeAll` `filter`, a path written with a `classpath:` prefix that was not found (see [Where includes are resolved from](#where-includes-are-resolved-from)), and a file outside the project (see [Which files a changelog can read](#which-files-a-changelog-can-read)). The error starts with `The Liquibase bridge refused the changelog <path>:`.
- XML is parsed with Liquibase's `secureParsing` on. `LIQUIBASE_SECURE_PARSING`, or the system property, does not turn it off for the bridge.

What a skipped change does to the database is unknown to the linter: a table that a `customChange` creates is one the linter has not seen created.

What the bridge does not control:

- **The bridge JAR itself.** The linter runs the JAR the configuration names and trusts it. Before v3.0.0 the bridge ran the command of an `executeCommand` change, and Liquibase constructed the classes named by a `customChange`, an `includeAll` and a `text!{class}` value while the bridge read the changelog. The linter gives such a JAR no changelog to read (see [An older bridge JAR](#an-older-bridge-jar)), but it tells an older bridge from this release's by asking the JAR, so a file at that path that is not a bridge at all still runs: use the `liquibase-bridge.jar` of v3.0.0 or later.

## Environment variables in changelogs

Liquibase fills environment variables and Java system properties into `${...}` in a changelog, before the changelog's own properties of the same name: `tableName="t_${DEPLOY_TOKEN}"` becomes a table name that holds the value, and the value then appears in generated SQL and in the messages of findings. In a pull request workflow that would let a changelog print any variable of the lint job, its secrets included.

The linter therefore keeps the environment out of `${...}`. A changelog reads a variable that way only when the config file lists it:

```toml
[liquibase]
pass_env = ["DEPLOY_REGION", "TENANT"]
```

This is about what `${...}` is filled in with. Files are limited separately: a changelog reads only regular files of the project, and nothing under `/proc`, where Linux keeps the environment of a process in a file (see [Which files a changelog can read](#which-files-a-changelog-can-read)). A file inside the project that holds environment variables, such as a `.env` file a workflow step wrote into the checkout, is still readable as a properties file.

- **What the child process gets.** The `java` of the bridge JAR, the only program the linter starts for Liquibase, is not started with the environment of the linter. It gets the variables a JVM needs to run, when they are set: `PATH`, `JAVA_HOME`, `JAVA_TOOL_OPTIONS`, `JDK_JAVA_OPTIONS`, `_JAVA_OPTIONS`, `LANG`, `LANGUAGE`, every `LC_*` variable, `TZ`, `TMPDIR`, `TEMP`, `TMP` and `HOME`, on Windows also `SystemRoot`, `USERPROFILE` and `PATHEXT`. It gets the variables `pass_env` lists. It gets nothing else: no `GITHUB_TOKEN`, no job secret, and no `LIQUIBASE_*` variable (`LIQUIBASE_COMMAND_PASSWORD`, `LIQUIBASE_LICENSE_KEY`, `LIQUIBASE_HOME`, `LIQUIBASE_DUPLICATE_FILE_MODE`) unless `pass_env` lists it. `JAVA_OPTS` is not passed either.
- **What a changelog can read.** A `${name}` is filled in from, in this order: Liquibase's own parameters (`database.*`, `LIQUIBASE_EXECUTION_*`) and the properties the changelogs define (`<property>`, a `--property` line, a `<property file="...">`); then the variables `pass_env` lists. A changelog's own property therefore wins over a listed variable of the same name. Names are compared without regard to letter case, as Liquibase compares them. Nothing else of the environment is filled in: not the variables a JVM needs (`${HOME}`, `${PATH}`), and no Java system property (`${user.name}`, `${java.home}`, a `-D` option in `JAVA_TOOL_OPTIONS`). A `${name}` with no value stays in the SQL as it is written. Liquibase's parameters for the names of its own tables and their schema (`${database.databaseChangeLogTableName}`, `${database.databaseChangeLogLockTableName}`, `${database.liquibaseSchemaName}`) are fixed to `databasechangelog`, `databasechangeloglock` and `public`, whatever `liquibase.*` system properties or `LIQUIBASE_*` variables say.
- **`JAVA_TOOL_OPTIONS` is printed by the JVM.** A JVM that is started with `JAVA_TOOL_OPTIONS` (or `JDK_JAVA_OPTIONS`, `_JAVA_OPTIONS`) prints its content on stderr (`Picked up JAVA_TOOL_OPTIONS: ...`), and the linter forwards the bridge's stderr (as `[bridge] Picked up JAVA_TOOL_OPTIONS: ...`), so these variables should hold no secrets. No changelog has a part in that.
- **`pass_env` entries** are exact names of variables: letters, digits and `_`, not starting with a digit. A pattern such as `LIQUIBASE_*`, an empty entry or `NAME=value` is a config error (exit 2), and so are two entries that differ only in letter case (`region` and `REGION`), which would be one name to a changelog. A listed variable that is not set is passed to nobody and fills in nothing. A listed variable is readable by every changelog the run loads, so list only what may appear in findings.

**Upgrading.** Before v3.0.0 every variable and system property was filled in. A changelog that relies on one now keeps its `${NAME}` until the config file lists `NAME` in `pass_env`, or, for a system property, until the changelog defines a property of that name. `${database.liquibaseSchemaName}`, which had no value and stayed as written, is now `public`, and `${database.databaseChangeLogTableName}` and `${database.databaseChangeLogLockTableName}` no longer follow `liquibase.*` system properties. What the run then reports:

- For a variable that is set in the environment of the linter and not listed, one warning on stderr per variable:

  ```text
  Warning: changeset 'create-orders' (db/changelog/001-orders.xml) holds ${DEPLOY_REGION}, which was not filled in. DEPLOY_REGION is an environment variable of this run, and a changelog reads an environment variable only when [liquibase] pass_env lists it: pass_env = ["DEPLOY_REGION"]
  ```

  The warning covers a `${NAME}` that reached the SQL of a changeset, and is always one line. One in the path of an `include`, an `includeAll` or a `<property file="...">` makes the bridge fail on the path (`Illegal character in opaque part`, or a file that does not exist). The error of the run then ends with `Hint: ${DEPLOY_REGION} was not filled in. DEPLOY_REGION is an environment variable of this run, ...`, with the same advice.

  The warning and the hint tell which variable names exist in the environment of the run, when a changelog names them. They never hold a value.
- For a Java system property, the bridge prints `Warning: the changelog reads ${user.name}, which was not filled in: the bridge fills in no Java system property. Define 'user.name' as a property of the changelog`.
- A statement that no longer parses because of the `${NAME}` in it is reported as [PGM902](rules#pgm902), which names the placeholder. A `${NAME}` inside a string parses and is linted as it is written.

### An older bridge JAR

A bridge JAR from before v3.0.0 fills every environment variable and system property it is started with into changelogs, and what it prints while it reads a changelog, on stdout and on stderr, is partly the changelog's to choose. Nothing such a run prints can therefore prove which JAR ran, or be shown. The linter asks before any changelog is read: once per run it starts the JAR with the one argument `--bridge-protocol`, in the same cut-down environment. The bridge of this release reads no changelog then, prints `pg-migration-lint bridge protocol 3` on stdout and exits 0. Every older bridge exits 2 with its usage text, as it does without a `--changelog` argument. Only a JAR that gave the answer is run on a changelog: the answer also says that the JAR limits the files a changelog reads ([Which files a changelog can read](#which-files-a-changelog-can-read)). The question costs one start of the JVM, about 50 ms.

- With an older JAR the run fails (exit 2): ``The bridge JAR at <path> is older than this release of pg-migration-lint: it fills every environment variable and Java system property it is started with into ${...} in a changelog, where this release fills in only what liquibase.pass_env lists. It was not given a changelog to read. Replace it with the liquibase-bridge.jar of this release: download it from the assets of the release on GitHub, or set `bridge: true` on the GitHub Action, which installs it.`` When `bridge_jar_path` of the config file set the path, the message goes on to say that the line wins over the JAR the action installs and that with `bridge: true` the line should be deleted.
- An older JAR never reads the changelog, so it prints nothing of it and runs nothing from it.
- A JAR that neither answers nor exits with the usage of a bridge (a corrupt file, a JVM that does not start, a JAR that is something else) is reported with its exit status and what it printed, and is not called older. It read no changelog either.

## Which files a changelog can read

A changelog names files: `include`, `includeAll` and `<property file="...">` paths, and the `path` of a `sqlFile`, `createProcedure` or `createView` change. A migrations directory can hold symbolic links. In a pull request workflow such a path could name any file of the lint job, and what a changelog or a properties file holds can appear in findings and error messages.

The linter and the bridge therefore read such a file only when it is a regular file of the project. With every symbolic link in its path resolved, the file must lie under one of these directories:

- the working directory;
- the directory of the config file, when it is the working directory or a directory above it (the repository root, for a linter that runs in `repo/svc`);
- a `migrations.paths` entry (for a changelog, the directory that holds it) or a `liquibase.search_paths` entry that the config file writes as a path outside those directories, such as `../shared/db` or an absolute path elsewhere.

The config file is trusted: it names these directories and the bridge JAR. A workflow that has a write token or secrets must not lint a pull request's checkout at all, wherever its config file comes from. Under the `pull_request` trigger the config file is the pull request's, which gives the pull request nothing it does not already have. See the [Security Model](security#what-decides-what-runs). A config file that is kept anywhere else than in the working directory or above it (a second checkout of the base branch, a temporary directory) does not make its directory readable: the files beside it are refused like any other file outside the project, unless a configured path names their directory. Relative paths in such a config file are still resolved against its own directory, so it names the migrations of the checkout by absolute paths or with `..`. A config file kept in a directory above the checkout is the opposite case: that whole directory is on the list, so a link or a `..` path in a pull request can reach every file under it (a `.git` directory stays refused). Keep nothing there that a pull request should not read.

A configured path that is written as one inside the working directory, or inside a config file's directory that is on the list, adds nothing to it. When a symbolic link in the repository takes it somewhere else, the files behind the link are refused: the link is content of the repository, not configuration.

A configured path that is written outside them must be a path without symbolic links of the repository. With the working directory `repo/svc`, `../shared` is `repo/shared`, which a pull request can replace with a link to any directory, so a link in such a path is a configuration error (exit 2) that names the path and the link:

```text
Error: Configuration error: configured path '../shared' passes the symbolic link '/work/repo/shared', which leads to /work/repo/.git. A configured path outside the working directory may pass a symbolic link only on the way to the working directory: the link is in a directory that holds it, leads to another that holds it, and does not lie in the directory it leads to. Write the path without the link, or name the config file by its real path, or run pg-migration-lint from a directory that holds every configured path
```

The one link such a path may pass is a link of the system above the repository, through which the working directory is itself reached: `/work -> /mnt/work` when the repository is in `/mnt/work/dev/repo` and the config file writes `/work/dev/shared`. The test is made for the working directory: the directory the link is in holds it, the directory the link leads to holds it, and the link does not lie in the directory it leads to (`repo/shared -> ..` does). The directory of a config file kept elsewhere gives a link no pass. A configured path that leads into a `.git` directory or under `/proc`, `/sys` or `/dev` is a configuration error as well. `--validate-config` reports both.

Two honest layouts are refused by this, each with a remedy:

- **A system link that is not on the way to the working directory.** `/data -> /mnt/disk2/data` in the path `/data/shared/db`, while the repository is in `/mnt/work/dev/repo`. Write the real path of the directory in the config file: `/mnt/disk2/data/shared/db`. The same holds for a config file that is kept outside the working directory, reached through such a link (`--config /data/lint/pg-migration-lint.toml`) and names a relative path beside itself: name the config file by its real path.
- **A link of the repository itself in a path with `..`.** `repo/shared -> libs/shared`, with `../shared` configured from the working directory `repo/svc`. The linter cannot tell this link from one a pull request added. Write the directory the link leads to (`../libs/shared`), or run the linter from the repository root, where `shared` is a path inside the project and its link is followed as long as it stays in the project.

Inside those directories a file is still refused when:

- a `.git` directory is anywhere in its path, in any letter case (`.GIT`, `.Git`), since some file systems ignore case. This holds for the whole path, so a project that itself lies under a directory named `.git` cannot be linted;
- it is not a regular file: a directory, a device, a pipe, a socket, or a symbolic link that leads to no file;
- it is larger than 64 MiB. A `.gz` changelog or properties file, which Liquibase unpacks, is also limited to 64 MiB unpacked. The limit is not configurable.

Nothing under `/proc`, `/sys` or `/dev` is read, whatever the configuration says.

What is allowed, then: a path with `..` that stays in the project (`<include file="../common/types.xml" relativeToChangelogFile="true"/>`), an absolute path into the project where Liquibase takes one (a `<property file>` with `relativeToChangelogFile`), and a symbolic link to a file or directory of the project.

A refused file fails loudly, on one line that names the path as the changelog or the directory wrote it and gives the reason:

```text
Error processing changelog: refused to read '../../outside/secret.properties': it is /srv/outside/secret.properties, which is outside the project: a file is read only under the working directory, the directory of the config file when it holds the working directory, migrations.paths and liquibase.search_paths
```

The other reasons are `which is inside a .git directory`, `which is under /proc` (or `/sys`, `/dev`), `it is not a regular file`, `it is a symbolic link that leads to no file`, `it is larger than 64 MiB` and `it was replaced by another file while it was being opened`. The path in the message is the resolved one, so the message tells where a link leads.

- **A file a changelog includes, a properties file, a file an `includeAll` finds, the SQL file of a `sqlFile`, `createProcedure` or `createView`**: the bridge refuses the changelog and the run ends with exit 2. An `includeAll` passes over a `.git` directory without a word; a directory it would enter through a symbolic link that leaves the project fails the run.
- **A plain SQL migration file** (a symbolic link among the files of `migrations.paths`): the run ends with exit 2. A migration that is silently left out would change what every later file is linted against. This includes a symbolic link named `*.sql` that leads to no file, which earlier releases passed over. A `migrations.paths` directory that is itself a link out of the project is refused as a directory, and the files in it are not listed.
- **The file a `logicalFilePath` names** is never read, so it is never refused: line numbers and suppression comments come from the changelog file the changeset is written in.

What this does not cover:

- **A secret inside the project.** A file under the directories above is readable as a changelog, a properties file or the SQL file of a `sqlFile`, `createProcedure` or `createView` change, whatever it holds. A file read as SQL is parsed, and words of a statement that fails to parse can appear in the finding. Keep the credentials of the lint job out of the checkout. The token of `actions/checkout` is not readable by default: up to v5 the action keeps it in `.git/config`, which is refused, and from v6 on in a file under `$RUNNER_TEMP`, which is outside the project unless a configured path names that directory. `persist-credentials: false` keeps it nowhere.
- **Whether a path exists, and where a link leads.** A changelog can tell a file that exists from one that does not by the error it gets, anywhere on the machine, and a refusal names the resolved path of the file it refuses. The `path` of a `sqlFile`, `createProcedure` or `createView` is one more way to ask: a file that exists outside the project is refused, one that does not exist is a skipped change.
- **A hard link.** A hard link to a file outside the project is a file of the project and is read. Git does not store hard links, so a pull request cannot bring one; a step of the job that creates one can.
- **A link that moves a configured directory inside the repository.** When the working directory is two or more levels below the repository root (`repo/a/b`) and the config file names a directory outside it (`../../shared`), a pull request can make that directory a link to a directory that holds the working directory (`repo/shared -> a`). That link passes as a link of the system above the repository does, and the files of `repo/a` become readable. Such a link lies in the checkout and leads further down toward the working directory, so what becomes readable is always files of the same checkout, and `.git` stays refused. Running from the repository root, or keeping the config file there, closes this.
- **A file that is swapped while it is read.** The linter checks the file it has opened, not only its name. The bridge checks the name again after opening, which leaves a short window; a pull request cannot change files during the run unless the job runs its code. Neither asks a file for more than the limit and one byte, whatever the file's size says.
- **Windows** is not tested.

**Upgrading.** Layouts that earlier releases read and this one refuses:

- A changelog that includes a file outside the working directory where no configured path names that place. The directory of the config file counts only when it is the working directory or above it, so this includes a file beside a config file that is kept elsewhere.
- A migrations directory with a symbolic link that leaves the project, or with a `*.sql` link that leads to no file.
- A configured path outside the working directory, and outside a config file's directory above it, that passes a symbolic link.
- A project that lies under a directory named `.git`.

The remedy for the first three is to run the linter from a directory that holds all of the files, usually the repository root, or to keep the config file there while the linter runs below it: every file and every link target is then inside the project. Naming the directory a link leads to as one more `migrations.paths` entry is not a remedy: the files of that directory become migrations of their own, and a linked file is loaded twice. Adding it to `liquibase.search_paths` changes where Liquibase resolves every include from.

## Line numbers

A finding is on a line of the changelog file. How exact that line is depends on the format of the file:

| Format | A finding is on |
|--------|-----------------|
| Formatted SQL (`--liquibase formatted sql`) | The line its statement starts on. |
| YAML, JSON | The line that names the change that generates the statement, such as `- createIndex:`. All statements of one change are on that line. A statement of a `sql` change is on the line where its text starts: the line of the inner `sql:` key, or its own line of a block (`sql: \|`). |
| XML | The changeset's line (the line that holds `id="..."`) for its first statement, and one line further down for each statement after it. |

The lines of a formatted SQL changeset are found by looking for each statement in the file. `--rollback`, `--preconditions`, `--comment` and other comment lines, blank lines, `splitStatements:false` and `endDelimiter` do not shift them, and two statements written on one line are both on that line. Liquibase hands over the statements with their comments removed and their properties filled in. Each statement is therefore looked for in the lines with their comments taken out, so a copy of it inside a comment is not taken for it. A statement that is still not found is placed on the first line after the statement before it that holds its first keyword.

In YAML and JSON a change that is not written under `changes:` is on the line of its `changeSet` key, and so is every change of a changeset whose changes Liquibase reports differently from the way the file lists them. A change that generates SQL of several lines, such as a `createView` with a query of several lines, takes those lines from its own line down; a change after it is still on its own line.

A plain SQL file that a changelog includes, one without a `--changeset` line, is reported on its own lines too. So is the file of a `sqlFile` change: see [SQL in a file of its own](#sql-in-a-file-of-its-own).

A changeset the bridge cannot find in its file has every finding on line 1 of the file, never on a line counted from the changeset, and the bridge prints `Warning: N changeset(s) of formatted SQL, YAML or JSON changelogs were not found in their files` on stderr. A `logicalFilePath` does not cause that: the bridge looks in the file the changeset is written in. A YAML or JSON `id` that YAML reads as a number, a boolean or a date (`002`, `1.10`, `yes`, `2024-01-15`) is found: the bridge compares it the way Liquibase reports it, and takes a changeset by its place in the file when the file holds as many changesets as Liquibase reports for it. A YAML or JSON changeset written once per database under one `id` (`dbms: oracle`, `dbms: postgresql`) is found at the one whose `dbms` allows PostgreSQL; when the file still holds more changesets of that `id` and author than Liquibase reports, none is picked and they are reported on line 1. A changelog that is not UTF-8 is read as ISO-8859-1.

This needs the `liquibase-bridge.jar` of v3.0.0 or later. An older JAR is not used at all: see [An older bridge JAR](#an-older-bridge-jar).

## SQL in a file of its own

A `sqlFile` change keeps its SQL in a file, and so does a `createProcedure` or `createView` change written with `path`. The bridge has Liquibase read that file, and the linter lints and replays its statements.

Before v3.0.0 the bridge skipped these changes ([#623](https://github.com/robert-sjoblom/pg-migration-lint/issues/623)): their SQL was never linted and never reached the schema the linter builds. A run with this release can therefore report findings in SQL files that no earlier run looked at, and later changesets are judged against what those files create, alter and drop.

**Findings are reported in the SQL file**, on the line of that file each statement starts on, not in the changelog. Comment lines and blank lines above a statement do not shift it. A `createView` is reported on the first line of its file that is not blank, since the file holds only the query. Paths are the ones on disk, as for changelogs.

**Changed files.** Such a file is linted when it is among the changed files, and also when the changelog whose changeset names it is, since a new changeset can run a file that was already there. Pass both kinds of file in `--changed-files`; a list of every changed file of a pull request has them. A SQL file that no changeset names is not linted. The `linted N of M migration file(s)` line counts each SQL file as a file.

A changeset is linted as a whole. When a changed SQL file is run by a changeset that also has changes written in the changelog, or runs other SQL files, those parts are linted too and their findings are reported, though their file is not among the changed files. A changeset is one transaction, and its parts cannot be judged apart: a `CREATE INDEX` in the SQL file on a table that a `createTable` of the same changeset creates is an index on a new table, and is not reported by PGM001. The other changesets of the changelog are not linted because of a changed SQL file.

**Rules that look at a whole file** treat the SQL file as part of the changelog that runs it. PGM501 does not report a foreign key when a later change or changeset of the same changelog indexes its columns, whether the key and the index are written in the changelog, in one SQL file or in two. An index created by another changelog later does not count, as with any changelog.

**Suppression comments** go in the SQL file and work as in a plain SQL migration: `-- pgm-lint:suppress PGM001` above a statement, `-- pgm-lint:suppress-file PGM001` anywhere in the file. A comment in the changelog, such as one above the `<changeSet>`, does not cover findings in the SQL file.

**What Liquibase does with the file is kept**, as the bridge takes the statements from Liquibase:

| Attribute | Effect |
|-----------|--------|
| `path`, `relativeToChangelogFile` | The file is looked up as Liquibase does: under the resource roots (the changelog's directory, or `search_paths`), or beside the changelog file. |
| `splitStatements`, `endDelimiter` | The file is split into statements as Liquibase splits it. With `splitStatements="false"` it is one statement. |
| `stripComments` | Followed. Comments are not linted either way. |
| `encoding` | The file is read in that encoding. |
| `dbms` | A change whose `dbms` leaves PostgreSQL out (`oracle`, `!postgresql`) gives no SQL, and its file is not read. PostgreSQL is `postgresql`: for a name Liquibase does not know, such as `pg` or `postgres`, the bridge prints a warning that names the changeset, and the change gives no SQL. Liquibase itself refuses to run such a changelog. |
| `runInTransaction="false"` on the changeset | Reaches the linter as for any changeset, so `CREATE INDEX CONCURRENTLY` in such a file is not reported by PGM003. |
| `${property}` in the file | Filled in by Liquibase from the properties of the changelogs and from the variables listed in `pass_env`, as in a changelog (see [Environment variables in changelogs](#environment-variables-in-changelogs)). A `${...}` that is not filled in stays in the SQL. |

**Which files are read.** The path is content of the changelog, so the file is opened under the same rules as an included changelog (see [Which files a changelog can read](#which-files-a-changelog-can-read)). Nothing outside those rules is opened. What happens to the run depends on how Liquibase looks the path up:

- **Refused, and the run ends with exit 2**: a path that Liquibase resolves to a file that exists but may not be read. That is a path that leaves the project through `..` (with or without `relativeToChangelogFile`, with or without `search_paths`), an absolute path with `relativeToChangelogFile="true"`, a symbolic link that leads out of the project, a path into a `.git` directory, anything that is not a regular file, and a file over 64 MiB.
- **Not found, and the change is skipped with a warning**: a path Liquibase finds no file for. Without `relativeToChangelogFile` Liquibase takes every path as a name under the changelog's directory or the search paths, so an absolute path such as `/etc/passwd` and a `file:` URL are not found there. A `file:` URL with `relativeToChangelogFile="true"` and any path to a file that does not exist are not found either. The run goes on.

A changelog can so tell whether a file outside the project exists, by a refusal or a skipped change. That is the limitation listed under [Which files a changelog can read](#which-files-a-changelog-can-read); no content of such a file is read.

**A file that is not read** makes Liquibase fail when the changelog is applied. The bridge skips the change and says why on stderr, and the rest of the changeset is read:

```text
[bridge] Warning: Skipped change 'sqlFile' of changeset 'index-orders' (db/changelog.xml): file not found: sql/missing.sql, a path relative to the changelog file
```

Without `relativeToChangelogFile` the reason ends with `a path under the search path`. For a path written with a `classpath:` prefix it goes on to say that the bridge does not resolve the prefix, and which path to write. An `encoding` that Java has no charset for gives `unknown encoding <name>`. The path and the encoding are printed as the changelog writes them; nothing read from a file is printed.

**A file of comments alone**, `--` or `/* */`, has no statement and is not linted.

**A changeset that mixes these changes with others**, such as a `createTable`, a `sqlFile` and a `createIndex`, is read in the order Liquibase runs it. The statements written in the changelog are reported there, on their usual lines, and those of the SQL file in the SQL file. The parts are linted together (see Changed files above), but the linter sees them as separate migration units. Known limitation: a rule that looks at what runs in one transaction sees each part on its own. PGM024 raises its finding when one transaction locks several partitioned parents; it does not when two SQL files of one changeset, or a SQL file and the changelog, each lock a different parent. PGM003 is not affected, as `runInTransaction` reaches every part.

`loadData` and `loadUpdateData` are still skipped, see below.

## Changes the bridge skips

The bridge takes the SQL of each change of a changeset from Liquibase, without a database. A change whose SQL it does not have is skipped, alone: the other changes of its changeset are read, linted and replayed as usual.

Before v3.0.0 one such change made the bridge skip its whole changeset, so a table created next to a `loadData` was unknown to the linter, and findings on it said the linter had not seen it created. Those changesets are now read, so a run can report findings that it did not report before: on the other changes of such a changeset, and on later statements that work on what it creates.

For each skipped change the bridge prints one line on stderr that names the change, its changeset and the file. At the end it prints one line with a count. The count leaves out the `executeCommand` and `customChange` changes, which have no SQL to miss:

```text
[bridge] Warning: Skipped change 'loadData' of changeset 'create-and-load-countries' (db/changelog/001-countries.xml): the bridge does not read the file data/countries.csv, so the SQL of the change is not known
[bridge] Warning: 1 change(s) were skipped; their SQL is neither linted nor replayed. The other changes of their changesets are read as usual
```

| Change | What happens |
|--------|--------------|
| `loadData`, `loadUpdateData` | Always skipped, whether the CSV file exists or not: the bridge does not read it. The rows are not seen as `INSERT` statements. |
| `sqlFile`, and `createProcedure` or `createView` with `path` | Read, see [SQL in a file of its own](#sql-in-a-file-of-its-own). Skipped only when the file does not exist or Liquibase cannot read it. |
| `stop` | Always skipped. The changes before and after it in the changeset, and the changesets after it, are read, though Liquibase would stop there. |
| `executeCommand`, `customChange` | Always skipped: the bridge never runs them. See [What the bridge runs](#what-the-bridge-runs). |
| `output` | Not skipped: it has no SQL, prints nothing and gets no warning. |
| Any other change | Skipped when Liquibase fails to generate its SQL. The line on stderr gives Liquibase's message. |

The SQL of a skipped change is absent from the schema the linter builds. What a skipped `sqlFile`, `createProcedure` or `createView` would create, alter or drop is not known to later changesets: a statement on a table it creates is reported as one on a table the linter has not seen created, and a table it alters is judged as it was before. A `loadData` only inserts rows, so skipping it leaves the schema as it is.

A changeset whose changes are all skipped, or have no SQL, gives nothing to lint. The statements that remain keep their lines: in YAML and JSON each is on the line of its own change, and in XML they follow the changeset's line one after the other, without a line for the skipped change.

## Suppression comments

`pgm-lint:suppress-file` works in every format that has comments. What `pgm-lint:suppress` covers depends on the format:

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

## Notes

> **Note:** Rollback SQL is never linted. The bridge reads only the SQL a changeset runs on `update`: the contents of `<rollback>` blocks, and the rollback Liquibase derives for changes like `createTable`, never reach the linter or its schema model. The filename rule that makes the SQL loader ignore down migrations (`.down.sql`) is not applied to Liquibase changelogs or to the files they include.

> **Note:** A changed changelog that no changeset was loaded from is not linted. When such a file exists, lies under the master changelog's directory and holds a changeset, the linter prints `Warning: changed file '...' is under the changelog directory but no changeset was loaded from it` on stderr. The usual cause is a new changelog file that no changelog includes yet; a file whose changesets all have a `dbms` other than PostgreSQL gets it too. A changelog that only includes other files gets no warning.

> **Note:** `logicalFilePath` does not change what is linted or where findings are reported. Liquibase records a changeset under that path when it is set on `databaseChangeLog`, on a changeset, on the `--liquibase formatted sql` line of a formatted SQL changelog, or on a changelog that includes the file. The linter still treats the changeset as part of the file it is written in: `--changed-files` matches that file, findings name it and its lines, and suppression comments are read from it. Releases before 3.0 reported such changesets under the recorded path, so a changed file that set `logicalFilePath` was not linted; after upgrading, such files can show findings for the first time.

> **Note:** Once one rule fires `group_threshold` times in one file (default 5, under `[output]`), the findings are reported as one finding at the lowest line. Code Scanning tracks an alert by that primary location, so in a single-file changelog a new changeset's violation can join an existing group instead of showing up as a new alert. Set `group_threshold = 0` under `[output]` to report every finding separately.
