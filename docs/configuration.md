---
layout: default
title: Configuration
---

# Configuration

The linter reads `pg-migration-lint.toml` in the directory it runs in. Pass `--config <path>` to use a file somewhere else.

```toml
[migrations]
paths = ["db/migrations"]

[cli]
fail_on = "major"
```

Every key has a default, so you only write the ones you change. [The whole file](#the-whole-file) at the end of this page has every key with its default.

On this page: [paths](#paths-in-the-config-file), [errors](#errors-in-the-config-file), [`[migrations]`](#migrations), [`[liquibase]`](#liquibase), [`[output]`](#output), [`[rules]`](#rules), [`[cli]`](#cli), [changed files](#changed-files), [checking the file](#check-the-config-file).

Without a config file the linter prints a warning and uses the defaults. It then reads migrations from `db/migrations` and fails (exit 2) if that directory isn't there. A `--config` path that doesn't exist fails too (exit 2).

`--explain-config` prints the reference in the terminal:

```bash
pg-migration-lint --explain-config              # all sections
pg-migration-lint --explain-config migrations   # only [migrations]
```

## Paths in the config file

With `--config ci/pg-migration-lint.toml`, `dir = "build/reports"` means `ci/build/reports`.

A relative path starts at the directory of the config file. The working directory doesn't change that. This goes for `migrations.paths`, `liquibase.bridge_jar_path`, `liquibase.search_paths` and `output.dir`. An absolute path is used as written.

## Errors in the config file

```console
$ pg-migration-lint --config ci/pg-migration-lint.toml
Error: Failed to load configuration from ci/pg-migration-lint.toml: Invalid configuration:
line 6: unknown key 'disable' in [rules]. Valid keys: disabled, enabled
line 9: unknown section [bogus]. Valid sections: [migrations], [liquibase], [output], [cli], [rules]
```

A section, key or value the linter doesn't know is an error (exit 2). Nothing is linted. For a section or key the message gives the line and what's valid there. If the key belongs to another section, it names that section. For a value it names the key and lists the valid values. For a rule id that isn't a rule it gives the line and the id.

Keys that 2.x had and 3.0 removed are errors too. [Upgrading to 3.0](upgrading-to-3#1-config-file) says what to write for each.

## [migrations]

| Key | Default | What it sets |
|---|---|---|
| `paths` | `["db/migrations"]` | Where the migrations are. |
| `strategy` | `"filename_lexicographic"` | How the migrations are read and ordered. The other values are `"liquibase"` and `"goose"`. |
| `default_schema` | `"public"` | The schema of a table name written without one. |
| `transaction_mode` | `"one_query_per_file"` | How your runner sends a plain SQL file to PostgreSQL. |

### paths and strategy

With `strategy = "filename_lexicographic"` each path is a directory of `.sql` files, or one `.sql` file. The linter reads the `.sql` files directly in a directory and skips its subdirectories.

Files are read as UTF-8. A file that isn't UTF-8 fails the run with exit code 2. A UTF-8 byte order mark at the start of a file is skipped. Line numbers and suppression comments work as in a file without it.

The files of all the paths are sorted together by file name. A run of digits compares as a number, so `V2__x.sql` comes before `V10__y.sql`. Only runs of digits are compared as numbers. A version with several parts isn't read as one version, so `V1.1__x.sql` sorts before `V1__y.sql`.

A file whose name ends in `.down.sql`, in any letter case, is a down migration, as in golang-migrate. Down migrations are ignored. They get no findings and change nothing in the schema the linter builds. Every other `.sql` file is a forward migration. That includes `V012__scale_down.sql` and any other name ending in `_down.sql`.

There's no key that leaves files out. [#527](https://github.com/robert-sjoblom/pg-migration-lint/issues/527) tracks one.

With `strategy = "liquibase"` each path is a master changelog file, like `db/changelog/migrations.xml`. The order comes from the changelog's includes. See [Liquibase Support](liquibase).

With `strategy = "goose"` each path is a directory of goose migrations. The linter reads the up section of each file and orders the files by version number. See [goose Support](goose).

### default_schema

`orders` and `public.orders` are the same table to the linter. If your tables live in another schema than `public`, set `default_schema` to the schema your search path puts first.

### transaction_mode

The linter can't see how your runner sends a plain SQL file to PG. This key tells it.

| Your runner | Write |
|---|---|
| golang-migrate, default | nothing, the default fits |
| golang-migrate with `x-multi-statement=true` | `transaction_mode = "one_statement_at_a_time"` |
| another runner that sends each statement on its own | `transaction_mode = "one_statement_at_a_time"` |
| wraps each file in a transaction | `transaction_mode = "one_transaction_per_file"` |
| Liquibase | nothing, the key is ignored |
| goose | nothing, the key is ignored |

- `"one_query_per_file"`: the runner opens no transaction and sends the whole file as one query. PG runs a file of one statement outside a transaction block, and a file of several statements inside one.
- `"one_statement_at_a_time"`: the runner opens no transaction and sends each statement on its own. Each statement is its own transaction unless the file opens one with `BEGIN`.
- `"one_transaction_per_file"`: the runner opens a transaction and runs the file in it.

[PGM003](rules#pgm003) and [PGM024](rules#pgm024) read the key. With the default, PGM003 reports a `CONCURRENTLY` statement in a file that holds another statement, and accepts it in a file of its own. With `"one_transaction_per_file"` it reports a `CONCURRENTLY` statement in every plain SQL file.

With `"one_query_per_file"` and `"one_transaction_per_file"`, the statements after a `COMMIT` in the file run in a new transaction. So a `COMMIT` before a `CONCURRENTLY` statement doesn't help.

Under `strategy = "liquibase"` each changeset carries its own `runInTransaction`. Under `strategy = "goose"` a file runs in one transaction unless it holds `-- +goose NO TRANSACTION`.

## [liquibase]

These keys are used with `[migrations] strategy = "liquibase"`. [Liquibase Support](liquibase) has the details.

| Key | Default | What it sets |
|---|---|---|
| `bridge_jar_path` | see below | Path to `liquibase-bridge.jar`. |
| `search_paths` | `[]` | Resource roots that includes are resolved against, like `["src/main/resources"]` in a Spring Boot project. An empty entry (`""`) is an error. See [Where includes are resolved from](liquibase#where-includes-are-resolved-from). |
| `pass_env` | `[]` | Environment variables a changelog may read as `${NAME}`. Exact names. See [Environment variables in changelogs](liquibase#environment-variables-in-changelogs). |
| `strategy` | `"bridge"` | The Liquibase loader. `"bridge"` is the only value, so leave the key out. |
| `timeout_seconds` | `300` | How many seconds one run of the bridge may take, from 1 to 86400. A run that takes longer is stopped and the lint fails (exit 2). See [Time and output limits](liquibase#time-and-output-limits). |

The linter takes the bridge from the first of these:

1. `bridge_jar_path` in the config file.
2. The environment variable `PG_MIGRATION_LINT_BRIDGE_JAR`, if it's set and not empty. The GitHub Action sets it with `bridge: true`.
3. `tools/liquibase-bridge.jar`.

So leave `bridge_jar_path` out when you use `bridge: true` on the action. The bridge needs Java 17 or newer on `PATH`.

## [output]

| Key | Default | What it sets |
|---|---|---|
| `formats` | `["text"]` | What the run writes: `"text"`, `"sarif"` or both. Any letter case. |
| `dir` | `"build/reports/migration-lint"` | The directory of the SARIF report. |
| `strip_prefix` | none | A prefix to cut from the file paths in reports. |
| `group_threshold` | `5` | How many findings of one rule in one file become one finding. |

### formats

`"text"` prints the findings on stdout. The counts and all warnings go to stderr, so stdout holds only findings.

`"sarif"` writes `findings.sarif` to `dir` and prints `pg-migration-lint: wrote <path>` on stderr.

A name you list twice counts once, also when the letter case differs. An empty list, `formats = []`, is a config error (exit 2). Leave the key out to get the default.

`--format` on the command line wins over the key. It takes one format. To get both in one run, write `formats = ["sarif", "text"]`. `--format` doesn't rescue an empty list in the config file. That's still an error.

The `github-review` subcommand, which the GitHub Action runs, doesn't use `formats`. It always writes the SARIF report to `dir` and prints no text report. A `formats` line that's a config error still stops it with exit 2.

Names, file names and SQL from your migrations are printed as text. A control character is written as its escape sequence, like `\u{1b}` for an escape character. So a migration can't recolour or hide lines in a terminal or a CI log, and it can't write a GitHub Actions workflow command like `::error::`.

### dir

The SARIF report is written inside the project only. `dir` must be under the working directory, or under the directory of the config file when that holds the working directory. It must not pass through a symbolic link or `.git`. Anything else is a configuration error (exit 2) and nothing is written.

If you need the report somewhere else, write it in the project and copy it in a later step. In CI the config file comes from the pull request, so it can't be allowed to pick where files get written. More in [Security Model](security).

A run that only prints text doesn't check `dir`.

### strip_prefix

`strip_prefix = "impl/"` turns `impl/src/main/x.sql` into `src/main/x.sql` in reports.

Report paths are relative to the working directory, with no leading `./`. The prefix is matched against that path by whole path components, so `db` matches `db/x.sql` and leaves `database/x.sql` alone. Use it when you run from the project root but the reader of the report expects paths relative to a module.

Pull request comments from `github-review` name a file by its path from the repository root, and `strip_prefix` doesn't change them. See [Several jobs on one pull request](github-actions#several-jobs-on-one-pull-request).

### group_threshold

Twenty `DROP TABLE` statements in one file would give twenty findings of the same rule. With the default of 5 they're reported as one finding at the lowest line, and its message names the other lines. In SARIF that's one result with every location.

Findings are grouped per rule, severity and file. A group counts as one finding in the finding count. Suppression comments are applied first, so a suppressed statement isn't in a group and doesn't count toward the threshold.

`0` turns grouping off. `1` gives one finding per rule, severity and file.

A single-file Liquibase changelog may want `0`. A new violation can join an existing group there, and then Code Scanning shows no new alert. See [Repeated findings](github-actions#repeated-findings).

## [rules]

```toml
[rules]
disabled = ["PGM101"]
enabled = ["PGM108"]
```

| Key | Default | What it sets |
|---|---|---|
| `disabled` | `[]` | Rules that never run. |
| `enabled` | `[]` | Opt-in rules to turn on. |

Some rules are off until you list them under `enabled`. [Opt-in rules](rules#opt-in-rules) lists them, and so does `pg-migration-lint --list-rules disabled`.

With [PGM902](rules#pgm902) disabled, a changed file with statements that fail to parse gets one warning on stderr and no finding. The warning names the first of them and counts the rest.

Rule ids are read in any letter case. An id that isn't a rule is an error (exit 2). So is the same id in both lists.

The id of a [removed rule](rules#removed-rules) is ignored. Each list that names it gets a warning on stderr.

To turn a rule off for one statement or one file, use a [suppression comment](rules#suppression).

## [cli]

| Key | Default | What it sets |
|---|---|---|
| `fail_on` | `"critical"` | The run exits 1 when a finding has this severity or a higher one. |

The values are `"critical"`, `"major"`, `"minor"`, `"info"` and `"none"`. With `"none"` findings never fail the run.

`--fail-on` on the command line wins over the key, and so does the `fail-on` input of the GitHub Action. `fail_on` and `--fail-on` are read in any letter case.

## Changed files

```bash
pg-migration-lint --changed-files db/migrations/V042__add_index.sql,db/migrations/V043__add_fk.sql
pg-migration-lint --changed-files-from changed.txt
```

Without `--changed-files` or `--changed-files-from`, all migration files are linted.

With both, the files of the two lists are linted. A file in both lists is linted once.

If the lists name no file, nothing is linted. The reports are still written.

Every lint run prints `pg-migration-lint: linted N of M migration file(s)` on stderr. M is the number of files a migration was loaded from, and N is how many of them this run linted. `linted 0 of M` means no changed file matched a migration.

`--changed-files` picks a migration by its full path. With the working directory `services/a`, `services/b/db/migrations/V002__index.sql` doesn't pick `db/migrations/V002__index.sql`.

- An absolute path is used as written.
- A relative path is tried from the working directory and from the repository root, so `git diff --name-only` output works in a subdirectory.
- A path that starts with `./` or `../` is tried from the working directory only.

The repository root is the nearest directory at or above the working directory with `.git`. The search stops at `$GITHUB_WORKSPACE`, and that's the root when there's no `.git`. With no `.git` and no `$GITHUB_WORKSPACE` there's no repository root. Paths are tried from the working directory only. Use `git diff --name-only --relative` or absolute paths.

If a relative path is a file from both directories, each one that's a loaded migration is linted and a warning says how to pick one. If only one of the two exists, that one is linted.

`github-review` tries the pull request's paths from the repository root only. With no repository root it lints none of them. [Several jobs on one pull request](github-actions#several-jobs-on-one-pull-request) says how it finds the root.

A changed file that matches no migration isn't linted. If no file is at its path and the path ends like a migration's path, a warning on stderr names that migration and says what to write. Only the first 5 such files get a line, and one more line counts the rest.

A changed `.sql` file under `migrations.paths` that wasn't loaded gets a `Warning: changed file '...'` line on stderr. A down migration doesn't. So does a Liquibase changelog with changesets, under the master changelog's directory, that no changeset was loaded from. Other files, such as a README or source code, get no warning. A warning never changes the exit code. More in [Changed files that are not linted](github-actions#changed-files-that-are-not-linted).

## Check the config file

```bash
pg-migration-lint --validate-config
```

This loads the config file, checks that each `migrations.paths` entry exists, and exits. It exits 2 when something is wrong. It lints nothing and starts no other program, so it doesn't tell you if `java` can run the bridge.

With `strategy = "liquibase"` it also checks that:

- each `migrations.paths` entry is a file
- the bridge is at its path. The line names the path and what set it: `set by liquibase.bridge_jar_path`, `set by the environment variable PG_MIGRATION_LINT_BRIDGE_JAR`, or `the default`
- each `search_paths` entry is a directory, and each changelog is under one of them

## The whole file

Every key, with its default. The commented lines are examples.

```toml
[migrations]
paths = ["db/migrations"]
strategy = "filename_lexicographic"
default_schema = "public"
transaction_mode = "one_query_per_file"

[liquibase]
# bridge_jar_path = "tools/liquibase-bridge.jar"
# search_paths = ["src/main/resources"]
# pass_env = ["DEPLOY_REGION"]
strategy = "bridge"
timeout_seconds = 300

[output]
formats = ["text"]
dir = "build/reports/migration-lint"
# strip_prefix = "impl/"
group_threshold = 5

[rules]
disabled = []
enabled = []

[cli]
fail_on = "critical"
```
