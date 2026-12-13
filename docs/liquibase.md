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
