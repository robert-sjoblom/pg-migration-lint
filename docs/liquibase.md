---
layout: default
title: Liquibase XML Support
---

# Liquibase XML Support

If your migrations are managed by Liquibase XML changelogs, set the strategy in your config file:

```toml
[migrations]
paths = ["db/changelog/migrations.xml"]
strategy = "liquibase"

[liquibase]
bridge_jar_path = "tools/liquibase-bridge.jar"
strategy = "auto"
```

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
- List several roots when the includes span them, such as a shared changelog module. Includes resolve against all of them, and an `includeAll` directory that exists in several roots is read from all of them. A file that two roots have under the same relative path is refused by Liquibase by default, and the run exits 2. When Liquibase is told to warn instead (`LIQUIBASE_DUPLICATE_FILE_MODE=WARN`), the file of the first root in `search_paths` order is used, with both strategies.
- Findings name the files on disk (`src/main/resources/db/changelog/001-create-accounts.sql`), and `--changed-files` takes the same paths, as without the setting.
- Both strategies take the setting. `liquibase update-sql` gets the roots as its `--search-path`, which separates them with commas, so a root with a comma in its path is a config error (exit 2) with that strategy. `--validate-config` reports it as an error under `strategy = "update-sql"` and as a note under `"auto"`, where the run fails on it only when the bridge does not load the changelog.
- The bridge JAR must be the one released with this version of pg-migration-lint or later. An older JAR ignores the roots: with `strategy = "bridge"` the run then fails with a message that says the JAR is older than this release. With `"auto"` the run falls back to `liquibase update-sql` when that works, and prints a warning on stderr that names the JAR.
- `--validate-config` checks that every root is a directory and that each changelog is under one of them.
- The warning for a changed changelog that no changeset was loaded from (see the notes below) then covers every changelog under a root, not only those under the master's directory.

You need the setting when an `include` or `includeAll` path only exists under some parent directory of the master changelog. Includes marked `relativeToChangelogFile: true` resolve either way. The setting does not change what the bridge can read: it still skips a changeset that holds a `sqlFile`.

Limitation: an include written with a `classpath:` prefix (`file: classpath:db/changelog/001.sql`) is not found, with either strategy and with `search_paths` set. Write the path without the prefix (`file: db/changelog/001.sql`), which Liquibase resolves the same way at run time.

## Two-tier processing

The tool uses a two-tier approach for Liquibase XML processing (JRE required):

1. **Bridge JAR (preferred)** -- A small Java CLI that embeds Liquibase to extract exact changeset-to-SQL-to-line mappings. Download `liquibase-bridge.jar` from the [releases page](https://github.com/robert-sjoblom/pg-migration-lint/releases) and place it at the configured `bridge_jar_path`. Requires a JRE.

2. **`liquibase update-sql` (secondary)** -- If the bridge JAR is unavailable but the Liquibase binary is on the PATH, the tool invokes `liquibase update-sql` for less structured but functional output.

## Notes

> **Note:** Rollback SQL is never linted. Both strategies read only the SQL a changeset runs on `update`: the contents of `<rollback>` blocks, and the rollback Liquibase derives for changes like `createTable`, never reach the linter or its schema model. The filename rule that makes the SQL loader ignore down migrations (`.down.sql`) is not applied to Liquibase changelogs or to the files they include.

> **Note:** A changed changelog that no changeset was loaded from is not linted. When such a file lies under the master changelog's directory and holds a changeset, the linter prints `Warning: changed file '...' is under the changelog directory but no changeset was loaded from it` on stderr. The usual causes are a new changelog file that no changelog includes yet, and a `logicalFilePath` that makes Liquibase record the changesets under a path other than the file's. A changelog that only includes other files gets no warning.

> **Note:** With `strategy = "auto"`, when both the bridge JAR and `update-sql` fail, the error lists what each of them reported, with a loader's output indented under its name. The hint to check the JRE, `bridge_jar_path` and `binary_path` is printed only when neither `java` nor `liquibase` could be run; once one of them ran, what it reported is the cause.

> **Note:** A `<!-- pgm-lint:suppress PGM001 -->` comment directly above a `<changeSet>`, or inside it, suppresses the rule for every statement of that changeset. The `<changeSet` tag may be wrapped over several lines, but its `id` must be written `id="..."`, with double quotes and no spaces around `=`: otherwise the bridge does not find the changeset's line and the comment does nothing. This needs the bridge JAR. `liquibase update-sql` does not report where a changeset starts in the XML, so with it only `<!-- pgm-lint:suppress-file ... -->` works.

> **Note:** `liquibase update-sql` rejects changelogs that `<include>` the same file more than once ("duplicate identifiers" validation error). The bridge JAR does not have this limitation. In production, Liquibase silently skips already-applied changesets, so duplicate includes are harmless. Prefer the bridge JAR for maximum compatibility.

> **Note:** Once one rule fires `group_threshold` times in one file (default 5, under `[output]`), the findings are reported as one finding at the lowest line. Code Scanning tracks an alert by that primary location, so in a single-file changelog a new changeset's violation can join an existing group instead of showing up as a new alert. Set `group_threshold = 0` under `[output]` to report every finding separately.
