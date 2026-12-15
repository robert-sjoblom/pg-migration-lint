# pg-migration-lint

Static analyzer for PostgreSQL migration files.

![CI](https://github.com/robert-sjoblom/pg-migration-lint/actions/workflows/ci.yml/badge.svg)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![codecov](https://codecov.io/gh/robert-sjoblom/pg-migration-lint/graph/badge.svg?token=NBOA6Y7GB2)](https://codecov.io/gh/robert-sjoblom/pg-migration-lint)

## What it does

pg-migration-lint replays your full migration history to build an internal table catalog, then lints only new or changed migration files against 47 safety and correctness rules. It catches dangerous operations -- missing `CONCURRENTLY`, table rewrites, missing indexes on foreign keys, unsafe constraint additions, silent constraint removal, risky renames, type anti-patterns -- before they reach production. It is a static analyzer: it replays your migrations against its own catalog and never applies them to a database, so it can report problems that do not occur (false positives) and miss ones that do (false negatives).

Findings are printed as human-readable text by default. A SARIF report (for GitHub Code Scanning inline PR annotations) is written when you ask for it; the GitHub Action writes one on every run.

## Comparison with Squawk and Eugene

Three active static analyzers exist for PostgreSQL migrations. This is how their linting coverage differs:

| What gets checked | pg-migration-lint | [Squawk](https://squawkhq.com/) | [Eugene](https://kaveland.no/eugene/) |
|---|---|---|---|
| Unsafe DDL (missing `CONCURRENTLY`, table rewrites, unsafe constraint additions) | Yes | Yes | Yes |
| Lock safety — statements holding `AccessExclusiveLock` unnecessarily | Partial | Partial | Yes — static analysis plus dynamic lock tracing against a live Postgres instance |
| Missing lock timeout | No | Yes (`require-timeout-settings`) | Yes (E9) |
| Type anti-patterns (`char`, `money`, `serial`, `json`, `timestamp` without tz, `varchar(n)`, floating-point) | Yes (9 rules, `varchar(n)` opt-in) | Partial (prefer-text, prefer-timestamptz, prefer-bigint, prefer-identity) | No |
| Missing FK index | Yes — catalog-aware, detects across migration boundaries | No | Trace-only (E15) |
| Destructive operations (`DROP TABLE`, `TRUNCATE`, `DROP SCHEMA CASCADE`) | Yes | Partial (`ban-drop-table`, `ban-truncate-cascade`) | No |
| DML in migrations (`UPDATE`/`DELETE` on existing tables) | Yes | No | No |
| Idempotency guards (`IF EXISTS` / `IF NOT EXISTS`) | Yes (opt-in) | No | No |
| Schema design (missing PK, risky renames, unlogged tables, redundant indexes, reserved-word identifiers) | Yes | No | No |
| Catalog-aware analysis (schema state before vs. after each migration) | Yes — replays full migration history | No | No |
| PostgreSQL version-aware rules | No | Yes (`pg_version` config suppresses rules that don't apply to your version) | No |

**pg-migration-lint** replays your full migration history to build a table catalog before linting. This enables checks that require knowing prior schema state — flagging unsafe `ALTER TABLE` only on pre-existing tables, detecting a missing FK index even when the FK and the covering index live in different migration files, or warning about redundant indexes that accumulated over time.

**Squawk** focuses on safety-critical DDL patterns and type preferences. It also ships a VS Code extension for live feedback while writing migrations.

**Eugene** specializes in lock safety. Its `trace` mode runs your SQL against an actual Postgres instance and records exactly which locks each statement acquires, making it the most precise tool for diagnosing lock contention and verifying safe migration sequences.

## Quick Start

### Install from release

The prebuilt binary is for Linux x86_64. On other platforms, build from source with `cargo build --release`.

```bash
base=https://github.com/robert-sjoblom/pg-migration-lint/releases/latest/download
curl -fLO "$base/pg-migration-lint-x86_64-linux.tar.gz"
# Optional: verify the download against the published checksum
curl -fLO "$base/pg-migration-lint-x86_64-linux.tar.gz.sha256"
sha256sum -c pg-migration-lint-x86_64-linux.tar.gz.sha256
tar xzf pg-migration-lint-x86_64-linux.tar.gz
chmod +x pg-migration-lint
```

### Run locally

```bash
# Lint specific changed files and print the findings
./pg-migration-lint --changed-files db/migrations/V042__add_index.sql

# Lint all migrations (useful for first adoption or full-repo scans)
./pg-migration-lint

# Write a SARIF report to build/reports/migration-lint/findings.sarif instead
./pg-migration-lint --format sarif

# Explain what a specific rule checks for
./pg-migration-lint --explain PGM001
```

## GitHub Action

pg-migration-lint ships as a GitHub Action (`robert-sjoblom/pg-migration-lint@v2`) that lints only the files changed in a pull request and posts findings as inline PR review comments, using the same rule engine as the CLI. Under the hood it downloads this repo's release binary and runs `pg-migration-lint github-review` -- a Rust subcommand, not a shell script -- but that's an implementation detail; nothing on the consumer side needs to know it.

Add a workflow like this:

```yaml
name: PostgreSQL Migration Lint

on:
  pull_request:

permissions:
  contents: read
  pull-requests: write

concurrency:
  group: migration-lint-${{ github.event.pull_request.number }}
  cancel-in-progress: true

jobs:
  lint-migrations:
    runs-on: ubuntu-latest
    timeout-minutes: 15
    steps:
      - name: Checkout PR head
        uses: actions/checkout@v7
        with:
          ref: ${{ github.event.pull_request.head.sha }}
          persist-credentials: false

      - name: Lint changed migrations
        uses: robert-sjoblom/pg-migration-lint@v2
        with:
          fail-on: major
```

Eleven details matter here:

- **The action requires a Linux x86_64 runner, such as `ubuntu-latest`.** It installs the Linux x86_64 release binary, so on a macOS, Windows or ARM runner it stops with an error before downloading anything.

- **`@v2` follows the newest v2 release.** After each `v2.x.y` release the release workflow moves the `v2` tag to it, and the action installs the binary of the newest published `v2.x.y` release, so you get fixes and new rules without editing the workflow, but never a new major version. When a release changes this repository's own workflow files, the tag may have to be moved by hand and can lag behind that release for a while; the binary still comes from the newest `v2.x.y` release. Since minor releases can add rules, a pull request can get new findings with no change on your side. To upgrade on your own schedule, pin an exact release tag such as `@v2.16.2`, which runs that release's action and binary, and bump it when you want a newer version; [the releases page](https://github.com/robert-sjoblom/pg-migration-lint/releases) lists them. `@vN` is the only ref that follows new releases.
- **A commit SHA installs exactly its own release.** Pinned to the commit SHA of a release tag, the action runs that release's code and installs that release's binary, and no newer one, until you change the SHA:

  ```yaml
  - uses: robert-sjoblom/pg-migration-lint@<commit SHA of the v3.0.0 tag> # v3.0.0
  ```

  From v3.0.0 on the pin covers the bytes of the binary too, and of the bridge JAR with `bridge: true`. The commit of a release holds the SHA-256 of that release's files in `release-checksums.txt`, written before the release was published, and the action verifies what it downloads against that file whenever it installs the release the file names. A release asset that is replaced later fails the step. In every other case (an older commit, `@vN` in the minutes before its tag has moved to a new release, a `version` that names another release) the action verifies against the `.sha256` published with the release, which guards against a damaged download only. A line in the job log says which of the two it was. The hashes say which files the release workflow built, not that those files are good: GitHub, the workflow, its build tools (the stable Rust toolchain of the day, apt's `musl-tools`, a Maven image tag), the crates and Maven dependencies, and the contents of the release branch at build time are trusted as before.

  Dependabot and Renovate, when enabled for GitHub Actions, move such a pin to each new release in a pull request and keep the `# vX.Y.Z` comment up to date. A pin-update pull request opened in the minutes after a release, before its assets are uploaded, fails once with the run-again message; Renovate's `minimumReleaseAge` avoids that. The release is the one that `[package]` `version` in the `Cargo.toml` at that commit names, which every release commit updates and nothing else changes. So a commit between two releases installs the earlier one, and a branch such as `@main` installs the last release made from it, not a build of the branch. For a full commit SHA the run names the release in a line of the job log; for a branch or any other such ref it prints a notice naming the release and saying that it is not a build of the ref. In the minutes after a release commit is merged its release or its binary may not be published yet: the run then fails and says to run the job again. That holds for action code from 3.0.0 on: the action code of v2.17.0 and older installs the newest release of any major version for a commit SHA or a branch, so set `version` with it.
- **The `version` input chooses the release whatever the ref is.** With `version` the action installs exactly that release and fails when it does not exist: `@v2` with `version: v2.16.2` runs the newest v2 action code with the v2.16.2 binary. The action code and the binary then come from different releases, so keep them on the same major version.

  The `version` input exists from v2.17.0 on. Action code from an older release, tag or commit does not know it: the run only warns about an unexpected input and installs the release its ref leads to, for a commit SHA the newest one of any major version. The oldest release `version` accepts is v2.16.0, the first whose binary has the `github-review` subcommand the action runs.

- **`permissions:` needs both `pull-requests: write` and `contents: read`.** Posting PR review comments needs `pull-requests: write` on `GITHUB_TOKEN`. Many orgs default `GITHUB_TOKEN` to read-only repository permissions, so omitting this block is the single most common way to get a silent 403 the first time you wire this action up. A `permissions:` block sets every scope it does not list to `none`, so `contents: read` has to be listed too, or `actions/checkout` cannot read a private repository.
- **The `concurrency:` group cancels a run that a newer push to the same pull request has superseded**, so two quick pushes do not race each other. A duplicate summary comment that such a race leaves is removed by the next run.
- **A re-run does not repost its comments.** Each run compares its findings with the comments already on the pull request. A finding that is still there keeps its comment, with the thread's replies and resolved state, also when its line shifted; when the line the comment sits on was itself changed, GitHub marks the comment as outdated and the finding gets a new one. A group of repeated findings is identified by its first statement in the diff, so it gets a new comment when that statement goes away. Only new findings get a comment, in one review, and a run with nothing new submits none. The comment of a finding that is gone is deleted, or, when someone replied in its thread, edited to say that the finding is no longer reported, so the replies stay. The summary comment is one comment that is edited in place.
- **Several jobs can lint one pull request**, for example one per service of a monorepo. Every comment carries a scope in its hidden marker, and a run edits and deletes only the comments of its own scope, so each job keeps its own inline comments and its own summary comment, whose title names the scope. The scope is where the run lints, relative to the repository root: the `config-path` file when one is given, the `working-directory` otherwise. Two jobs with the same `working-directory` and `config-path` need a `comment-scope` input each. Setting, removing or renaming `config-path` on an existing setup changes the scope: on open pull requests the comments and the summary of the old scope are left as they are and the findings are posted again, unless you also set `comment-scope` to the old scope (`.` for a job at the repository root that had no `config-path`). See [Several jobs on one pull request](https://robert-sjoblom.github.io/pg-migration-lint/github-actions#several-jobs-on-one-pull-request).
- **Check out the PR head commit explicitly**, via `ref: ${{ github.event.pull_request.head.sha }}`. On a `pull_request` trigger, `actions/checkout` defaults to the ephemeral merge commit rather than the PR's actual head, and this action's line numbers come from the GitHub Files API computed against head content -- checking out anything else risks mismatched line numbers on PRs with conflicts. The default (shallow) `fetch-depth: 1` is fine as-is: the action never runs `git diff` itself, it only reads whatever files are on disk plus the changed-file list from the GitHub API.
- **Pull requests from forks cannot be commented on with the default token.** On a `pull_request` trigger, a run originating from a fork always receives a read-only `GITHUB_TOKEN`, no matter what the `permissions:` block asks for, so comment posting fails with a 403. The action does not treat that as a failure of its own: it logs a warning, prints every finding in the job log and adds each one as a workflow annotation, and the exit code still follows `fail-on`. A fork pull request therefore fails only when it has findings at or above the threshold. Do not move the lint to the [`pull_request_target`](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#pull_request_target) trigger to get comments there: the workflow would then run with the repository's token and secrets while the pull request's checkout, its config file included, decides what the linter runs. See the [Security Model](https://robert-sjoblom.github.io/pg-migration-lint/security#privileged-triggers). Same-repository pull requests, including those from branches pushed by org members, are unaffected.
- **`timeout-minutes` and `persist-credentials: false` limit what a pull request can do with the job.** The pull request chooses the files the job reads, so the job is bounded in time and `actions/checkout` does not keep its token for the rest of the job (up to v5 it is kept in `.git/config`, from v6 on in a file under `$RUNNER_TEMP` that `.git/config` points to); the action does not need those credentials. The [Security Model](https://robert-sjoblom.github.io/pg-migration-lint/security) says what the linter runs and reads, what it trusts, and how to lint pull requests from forks.

### Inputs

| Input | Default | Description |
|---|---|---|
| `github-token` | `${{ github.token }}` | Token for GitHub API calls (fetching changed files, posting comments) and for downloading the action's own release binary. Usually fine to leave at its default. |
| `working-directory` | `.` | Directory to run pg-migration-lint from, relative to the consumer repository root. |
| `config-path` | _(none)_ | Path to a `pg-migration-lint.toml` config file, passed through as `--config`. A path that doesn't exist fails the run (exit 2). Without the input the linter reads `pg-migration-lint.toml` in the working directory, and uses the built-in defaults when that file isn't there. |
| `fail-on` | _(tool default: `critical`)_ | Severity threshold passed through as `--fail-on`: `critical`, `major`, `minor`, `info`, `none`. |
| `comment-scope` | _(where the run lints)_ | Names the comments this run owns on the pull request, passed through as `--comment-scope`. A run edits and deletes only the comments of its own scope. Without it the scope is the `config-path` file when one is given and the `working-directory` otherwise, relative to the repository root. Set it when two jobs on one pull request have the same `working-directory` and `config-path`. Exists from v3.0.0 on; an older binary rejects the flag, so leave the input unset with one. |
| `version` | _(chosen by the action ref)_ | Release whose binary the action runs, written `v2.16.2` or `2.16.2`. The action installs exactly that release and fails when it does not exist or has no binary or no checksum for it; any other value, such as `v2` or `latest`, and any release older than v2.16.0, is an error. Without it the ref the action is pinned to chooses the release: `@v2` follows the newest v2.x.y release, an exact tag and a commit SHA install exactly their own release, and a branch installs the release its `Cargo.toml` names. Exists from v2.17.0 on; older action code ignores it. |
| `bridge` | `false` | `true` also installs the Liquibase bridge JAR of the same release as the binary, verified like the binary (against the checksums committed with the action when they are for that release, against the release's `liquibase-bridge.jar.sha256` otherwise), and sets `PG_MIGRATION_LINT_BRIDGE_JAR` to its path for the rest of the job, so the linter finds it without a `bridge_jar_path` in the config file. A JAR that cannot be verified fails the step and nothing is installed; so does a release older than v3.0.0. `false` downloads no JAR, and so does an empty value. Any other value is an error. Exists from v3.0.0 on; older action code ignores it. See [Liquibase](https://robert-sjoblom.github.io/pg-migration-lint/github-actions#liquibase-changelogs). |

For Liquibase changelogs, set `bridge: true` (action code and release v3.0.0 or newer). The action installs the bridge JAR of the same release as the binary, verified against its checksum, and the linter uses it when the config file sets no `liquibase.bridge_jar_path`: no download step, no path. The bridge needs a `java` of version 17 or newer on `PATH`; GitHub-hosted `ubuntu-latest` runners have one, on other runners add `actions/setup-java` before the action. The bridge is the only Liquibase loader, so a bridge that cannot run fails the run (exit 2): there is nothing to set for that.

```yaml
      - name: Lint changed migrations
        uses: robert-sjoblom/pg-migration-lint@v3
        with:
          bridge: true
          fail-on: major
```

The config file is `pg-migration-lint.toml` at the root of the repository. It only needs the master changelog:

```toml
[migrations]
paths = ["db/changelog/migrations.xml"]
strategy = "liquibase"
```

The [Liquibase quick start](https://robert-sjoblom.github.io/pg-migration-lint/liquibase#quick-start) has the Spring Boot layout and what you need without the action.

### Outputs

| Output | Description |
|---|---|
| `exit-code` | Exit code of the linter: 0 = no findings at or above the threshold, 1 = findings at or above the threshold. On exit code 2 (a tool or configuration error) this output is empty. |
| `findings-count` | Total number of findings reported by pg-migration-lint. Repeated findings grouped into one (see `group_threshold` in the [configuration reference](#configuration-reference)) count once. |

## PostgreSQL Version Support

pg-migration-lint targets currently supported PostgreSQL versions (14+). Rule advice (e.g. recommending `REINDEX CONCURRENTLY` or `DETACH PARTITION CONCURRENTLY`) assumes a modern PostgreSQL release. Running against migrations intended for older, unsupported versions may produce false positives.

Migrations are parsed with the PostgreSQL 18 grammar, so PostgreSQL 18 syntax such as a table-level `NOT NULL column` constraint is understood. A statement that uses syntax added after PostgreSQL 18 fails to parse: PGM902 reports it, and it is neither linted nor replayed into the catalog.

## Rules

pg-migration-lint ships with 47 rules across seven categories. 43 run by default; PGM108 and the three Idempotency Guards (PGM401-PGM403) are opt-in and run only when the configuration enables them:

- **Unsafe DDL (PGM001-PGM024)** -- mostly Critical/Major (a few Minor/Info). Missing `CONCURRENTLY`, table rewrites, unsafe constraint additions, silent side effects from `DROP COLUMN`,
`VACUUM FULL`, `CLUSTER`.
- **Type Anti-patterns (PGM101-PGM109)** -- mostly Minor/Info (PGM107 is Major). `timestamp` without time zone, `char(n)`, `money`, `serial`, `json`, `integer` primary keys fed by a sequence, `varchar(n)`, floating-point columns.
Derived from the PostgreSQL wiki "Don't Do This" page. PGM108 (`varchar(n)`) is opt-in (off by default), as a length limit is often a deliberate constraint. Enable it with `enabled = ["PGM108"]` under `[rules]`.
- **Destructive Operations (PGM201-PGM205)** -- Minor, Major with `CASCADE`; PGM205 is Critical. `DROP TABLE`, `TRUNCATE`, `DROP SCHEMA CASCADE`.
- **DML in Migrations (PGM302)** -- Minor, or Major without a `WHERE` clause. `UPDATE`, `DELETE` on existing tables.
- **Idempotency Guards (PGM401-PGM403)** -- Minor, opt-in (off by default). Missing `IF EXISTS` / `IF NOT EXISTS`, misleading no-ops. Enable them with `enabled = ["PGM401", "PGM402", "PGM403"]` under `[rules]`.
- **Schema Design (PGM501-PGM509)** -- Major/Minor/Info. Missing FK index, no primary key, risky renames, unlogged tables, redundant indexes, mixed-case identifiers.
- **Meta-behavior (PGM902)** -- Critical. A statement that fails to parse, which the linter could not check.

Use `--explain <RULE_ID>` for a detailed explanation of any rule, including why it is dangerous and how to fix it. The rule ID is read in any letter case, so `--explain pgm001` works too:

```bash
./pg-migration-lint --explain PGM001
```

See the [full rule reference](https://robert-sjoblom.github.io/pg-migration-lint/rules) for every rule with examples and fixes.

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

When a finding on such a table is wrong, acknowledge it with a suppression comment. A table created with `CREATE TABLE ... AS`, `SELECT ... INTO` or `CREATE MATERIALIZED VIEW` is not one of these tables: the linter sees it created, though it does not record its columns. A view, a sequence or a foreign table that a migration creates is not one either, so `ALTER TABLE` on it is not reported. Statements written for another kind of relation (`ALTER VIEW`, `ALTER SEQUENCE`, `ALTER FOREIGN TABLE`, `ALTER TYPE`) are never reported by these rules.

### Down migrations are ignored

A file whose name ends in `.down.sql` is a down migration, as in golang-migrate (`000001_create_users.down.sql`). The suffix matches in any letter case, so `X.DOWN.sql` is one too. Down migrations are ignored: they are not linted, they get no findings when they are among the changed files, and they change nothing in the schema later migrations are linted against. Until 3.0 they were linted with every finding capped to Info (PGM901).

Every other `.sql` file is a forward migration and is never skipped. That includes names ending in `_down.sql`, such as `V012__scale_down.sql`, which 2.x treated as down migrations. If your project names its down migrations `X_down.sql`, rename them to `X.down.sql` or keep them outside `migrations.paths`; otherwise they are replayed and linted as forward migrations.

Liquibase changelogs are not affected: the SQL of `<rollback>` blocks is never read.

## Integrations

- [GitHub Actions](https://robert-sjoblom.github.io/pg-migration-lint/github-actions) -- Workflow YAML for linting changed migrations on PRs with SARIF upload
- [Liquibase](https://robert-sjoblom.github.io/pg-migration-lint/liquibase) -- Bridge JAR configuration
- [Security model](https://robert-sjoblom.github.io/pg-migration-lint/security) -- What linting runs and reads, what is trusted, and how to lint pull requests from forks
- [Upgrading to 3.0](https://robert-sjoblom.github.io/pg-migration-lint/upgrading-to-3) -- What breaks when you come from 2.x, and what to change

## Configuration Reference

Default config file: `pg-migration-lint.toml` in the working directory. Override with `--config <path>`.

With no config file at the default path, the linter prints a warning and uses the built-in defaults. It then reads migrations from `db/migrations` in the working directory and fails (exit 2) when that directory isn't there. `--config` with a file that doesn't exist fails too (exit 2).

Relative paths in the config file (`migrations.paths`, `liquibase.bridge_jar_path`, `liquibase.search_paths` and `output.dir`) are resolved against the directory of the config file, not the working directory. With `--config ci/pg-migration-lint.toml`, `dir = "build/reports"` writes to `ci/build/reports`. Absolute paths are used as they are.

A section or key the tool does not know, such as `disable` for `disabled`, is an error: the tool exits 2 and names the config file, the key, its line, its section and the keys that section accepts. A key written in the wrong section gets a pointer to the section that has it.

```console
$ pg-migration-lint --config ci/pg-migration-lint.toml
Error: Failed to load configuration from ci/pg-migration-lint.toml: Invalid configuration:
line 6: unknown key 'disable' in [rules]. Valid keys: disabled, enabled
line 9: unknown section [bogus]. Valid sections: [migrations], [liquibase], [output], [cli], [rules]
```

`migrations.include` and `migrations.exclude` were removed in 3.0. They never had any effect, so a configuration that still has one is an error (exit 2) that names the key and its line and tells you to delete it. A working exclusion is tracked in [#527](https://github.com/robert-sjoblom/pg-migration-lint/issues/527).

The `update-sql` and `auto` Liquibase strategies were removed in 3.0: the bridge JAR is the only Liquibase loader, and the linter no longer starts the `liquibase` binary. `[liquibase] strategy = "update-sql"` and `strategy = "auto"` are config errors (exit 2), and so are the keys only `update-sql` read, `liquibase.binary_path` and `liquibase.properties_file`. Each message names the line and says what to do: delete the line (or write `strategy = "bridge"`), and make sure the runner has Java 17 or newer and the `liquibase-bridge.jar` of the release, which `bridge: true` on the GitHub Action installs. With `bridge: true`, also delete a `bridge_jar_path` line: it wins over the JAR the action installs. `--validate-config` now exits 2 for a Liquibase project without the bridge JAR. See [Liquibase Support](https://robert-sjoblom.github.io/pg-migration-lint/liquibase#upgrading-from-update-sql-or-auto).

Every error in the config file starts with `Failed to load configuration from` and the path of the file, also when the file is the default `pg-migration-lint.toml`.

You can also view this reference from the CLI with `--explain-config`:

```bash
./pg-migration-lint --explain-config              # all sections
./pg-migration-lint --explain-config migrations    # just [migrations]
```

```toml
[migrations]
# Paths to migration sources. Scanned in order.
# For filename_lexicographic: directories containing .sql files.
# For liquibase: the root changelog file (e.g. "db/changelog/migrations.xml").
# Default: ["db/migrations"]
paths = ["db/migrations"]

# How to determine migration order.
#   "filename_lexicographic" - sorted by filename (go-migrate, Flyway convention).
#     A run of digits compares as a number, so V2__x.sql comes before V10__y.sql.
#   "liquibase" - order derived from Liquibase changelog includes
# Any other value is a config error (exit 2).
# Default: "filename_lexicographic"
strategy = "filename_lexicographic"

# Default schema for unqualified table names.
# Unqualified names like "orders" are normalized to "public.orders" for
# catalog lookups, so that "orders" and "public.orders" resolve to the
# same table. Set this to your service's search_path schema if it
# differs from "public".
# Default: "public"
default_schema = "public"

# How the migration runner sends a plain SQL file to PostgreSQL, which
# decides the transaction each statement runs in. PGM003 (CONCURRENTLY
# inside a transaction) and PGM024 (which names the partitioned parents one
# transaction locks) read it, along with the file's own BEGIN, COMMIT and
# ROLLBACK.
#   "one_query_per_file" - the runner opens no transaction and sends the
#     whole file as one query. golang-migrate does this unless
#     x-multi-statement is on. PostgreSQL runs a file of one statement
#     outside a transaction block, and a file of several statements inside
#     one, whatever BEGIN it holds. A COMMIT in the file ends that
#     transaction, and the statements after it run in a new one.
#   "one_statement_at_a_time" - the runner opens no transaction and sends
#     each statement on its own. golang-migrate does this with
#     x-multi-statement=true. Each statement is a transaction of its own
#     unless the file opens one with BEGIN.
#   "one_transaction_per_file" - the runner opens a transaction and runs
#     the file in it. A COMMIT in the file ends the transaction, and the
#     statements after it run in a new one. golang-migrate never does this.
# Any other value is a config error (exit 2). The "liquibase" strategy
# ignores the key: each changeset carries its own runInTransaction.
# Default: "one_query_per_file"
transaction_mode = "one_query_per_file"

[liquibase]
# Path to liquibase-bridge.jar, which reads the changelogs and is the only
# Liquibase loader. Running it needs a java of version 17 or newer on PATH.
# Default: the path in the environment variable PG_MIGRATION_LINT_BRIDGE_JAR
# when it is set and not empty (the GitHub Action sets it with `bridge: true`),
# otherwise "tools/liquibase-bridge.jar". A path written here always wins,
# so leave it out with `bridge: true` on the GitHub Action. Set it only when
# you keep the bridge somewhere else.
# bridge_jar_path = "tools/liquibase-bridge.jar"

# Resource roots of the changelogs, for includes written relative to the
# classpath (the Spring Boot layout): a master at
# src/main/resources/db/changelog/master.yaml that includes
# "db/changelog/001.sql". Each migrations.paths entry must be under one of
# them, and includes resolve against all of them. Findings and --changed-files
# keep using the paths of the files on disk. Leave it out when includes are
# relative to the master changelog's directory.
# Default: [] (the directory of each master changelog)
# search_paths = ["src/main/resources"]

# Environment variables a changelog may read as ${NAME}. The java of the
# bridge is started with the variables a JVM needs (PATH, JAVA_HOME, ...)
# and the ones listed here, and with no other variable of the linter's
# environment. The bridge fills only the listed ones into ${...}, and no
# Java system property. Exact names only; a pattern is a config error.
# See docs/liquibase.md, "Environment variables in changelogs".
# Default: [] (no environment variable is filled into ${NAME})
# pass_env = ["DEPLOY_REGION"]

# The Liquibase loader. The bridge JAR is the only one, so the key has one
# value and can be left out. Any other value is a config error (exit 2),
# whatever [migrations] strategy is. ("auto" and "update-sql" were removed
# in 3.0.)
# Default: "bridge"
strategy = "bridge"

# How many seconds one run of the bridge may take: the java that reads one
# migrations.paths entry. A run that takes longer is stopped and the lint
# fails (exit 2), so a changelog that makes Liquibase hang or loop holds the
# bridge no longer than this. Raise it when the changelogs really take
# longer to read. 1 to 86400; 0, a negative number and anything larger are
# config errors, and there is no value for "no timeout".
# The output of a run is bounded too, by limits that are not settings: see
# docs/liquibase.md, "Time and output limits".
# Default: 300
timeout_seconds = 300

[output]
# Output formats to produce. One or more of: "sarif", "text", in any letter case.
# Any other name is a config error. ("sonarqube" was removed in 3.0.)
# "text" prints the findings on stdout. "sarif" writes <dir>/findings.sarif
# and names the file on stderr. With the default no report file is written.
# Default: ["text"] (it was ["sarif"] before 3.0)
formats = ["text"]

# Directory for the SARIF report. A plain lint run uses it only when
# formats names "sarif"; github-review always writes its report here.
# It must be inside the project (under the working directory, or under the
# directory of this file when that holds the working directory) and reached
# through no symbolic link. Anything else is a config error (exit 2).
# Default: "build/reports/migration-lint"
dir = "build/reports/migration-lint"

# Optional prefix to strip from finding file paths before emitting reports.
# Report paths are relative to the working directory and have no leading "./";
# the prefix is matched against that path, by whole path components.
# Useful when running from a project root but the report consumer expects module-relative paths.
# Example: strip_prefix = "impl/" turns "impl/src/main/..." into "src/main/..."
# Default: none
# strip_prefix = "impl/"

# Group repeated findings. Once one rule reports at least this many findings
# at one severity in one file, they are reported as one finding at the lowest
# line that names the lines of the others (SARIF: one result with every
# location). A group counts as one finding in the finding count. Suppressed
# statements are not counted.
# A single-file changelog may want 0: a new violation can join an existing
# group instead of showing up as a new alert.
# 1 = one finding per rule, severity and file; 0 = never group.
# Default: 5
group_threshold = 5

[rules]
# Rule IDs to disable globally. Findings from disabled rules are not emitted.
# Invalid rule IDs cause a config-load error (exit 2). The ID of a removed
# rule (PGM012, PGM023, PGM025, PGM026, PGM027, PGM202, PGM204, PGM301, PGM303, PGM507 and PGM901, removed in 3.0) is ignored, here and in enabled, with one
# warning on stderr per list that names it. Rule IDs in `disabled` and
# `enabled` are read in any letter case.
# Default: []
disabled = []

# Rule IDs to force-enable. Some rules are opt-in and only run when listed
# here: PGM108, PGM401, PGM402 and PGM403 today. Run `--list-rules disabled` to
# list them, or `--explain <RULE>` to check one rule. Listing the same rule in both `enabled` and `disabled` is a
# config error.
# Default: []
enabled = []

[cli]
# Exit non-zero if any finding meets or exceeds this severity.
# One of: "critical", "major", "minor", "info", "none"
# ("blocker" was removed in 3.0.)
# Default: "critical"
fail_on = "critical"
```

The `blocker` severity was removed in 3.0. No finding ever had it, so `fail_on = "blocker"` never failed a run. It is now an error (exit 2) before anything is linted, in the config file and as `--fail-on blocker`, and the message names the valid values. Write `none` to keep a run that never fails, or the severity you meant.

golang-migrate never opens a transaction around a file. Unless `x-multi-statement` is on, it sends the file as one query: PostgreSQL runs a file that holds a single statement outside a transaction block, and a file of several statements inside one. That is why golang-migrate's documentation says to give `CREATE INDEX CONCURRENTLY` a file of its own when multi-statement mode is off. `transaction_mode = "one_query_per_file"`, the default, models it: PGM003 reports a `CONCURRENTLY` statement only in a file that holds another statement. A `COMMIT` before the statement does not get it out of a transaction, as PostgreSQL runs the statements after the `COMMIT` as a new implicit transaction, and PGM003 reports it. With `x-multi-statement=true`, write `transaction_mode = "one_statement_at_a_time"`.

A configuration without the key is linted that way. Where the default is wrong for the runner, it shows as a finding: PGM003 reports a `CONCURRENTLY` statement in a file of several statements, and its message names the line to add when the runner sends one statement at a time. A runner that wraps each file in a transaction needs `transaction_mode = "one_transaction_per_file"`, under which PGM003 reports a `CONCURRENTLY` statement in every plain SQL file, a file of one statement included. That was the behaviour without the key until 3.0.

`run_in_transaction` was removed in 3.0. A configuration that still has it is a config error (exit 2) that says what to write in its place. For `false`: `transaction_mode = "one_statement_at_a_time"` with golang-migrate and `x-multi-statement=true`, or any runner that sends each statement on its own, and deleting the line with golang-migrate without it, as the default accepts a `CONCURRENTLY` statement in a file of its own. For `true`: either `transaction_mode = "one_transaction_per_file"`, when the runner really wraps each file in a transaction, or what fits golang-migrate: deleting the line, as the default is what golang-migrate does unless `x-multi-statement` is on, or `transaction_mode = "one_statement_at_a_time"` with `x-multi-statement=true`. Under `strategy = "liquibase"`, which never read the key, and in a configuration that already sets `transaction_mode`, the message says to delete the line.

## Suppression

Sometimes a finding is intentional and should be suppressed. pg-migration-lint supports inline suppression comments in SQL files and in Liquibase XML, formatted SQL and YAML changelogs.

### SQL files

**Suppress a single rule on the next statement:**

```sql
-- pgm-lint:suppress PGM001
CREATE INDEX idx_foo ON bar (col);
```

**Suppress multiple rules on the next statement:**

```sql
-- pgm-lint:suppress PGM001,PGM501
CREATE INDEX idx_foo ON bar (col);
```

**Suppress rules for the entire file:**

```sql
-- pgm-lint:suppress-file PGM001,PGM501
```

The comment applies to the whole file wherever it stands, also after the statements it suppresses. Put it at the top, where a reader sees it first.

A directive is a whole-line `--` comment that starts with exactly `pgm-lint:suppress` or `pgm-lint:suppress-file`, followed by rule IDs separated by commas. The following are not directives, and suppress nothing:

- A comment after a statement on the same line (`CREATE INDEX ...; -- pgm-lint:suppress PGM001`).
- A `/* pgm-lint:suppress PGM001 */` block comment.
- A space after the colon (`-- pgm-lint: suppress PGM001`).
- An uppercase directive (`-- PGM-LINT:SUPPRESS PGM001`). Only the rule IDs are read in any letter case: `-- pgm-lint:suppress pgm001` suppresses PGM001.
- Text after a rule ID. `-- pgm-lint:suppress PGM001 small table` is read as the unknown rule `PGM001 small table`: it is ignored with a warning on stderr, and PGM001 is still reported. Write the reason in a comment line of its own. A comment line between the directive and the statement is fine.

The ID of a removed rule (PGM012, PGM023, PGM025, PGM026, PGM027, PGM202, PGM204, PGM301, PGM303, PGM507 and PGM901, removed in 3.0), in any letter case, is accepted silently: it suppresses nothing, prints no warning, and the other IDs in the same comment still apply. A migration that has already been applied never needs editing because a rule was removed. PGM202 was merged into PGM201, PGM204 into PGM203 and PGM303 into PGM302, so a suppression that names PGM202, PGM204 or PGM303 no longer suppresses anything: a `DROP TABLE ... CASCADE` finding is suppressed as PGM201, a `TRUNCATE ... CASCADE` finding as PGM203 and a `DELETE` finding as PGM302. The same holds in the configuration: disabling PGM201 or PGM203 now also silences the `CASCADE` finding, which PGM202 and PGM204 used to report on their own, and a configuration that disabled PGM202 or PGM204 now gets the `CASCADE` finding under PGM201 or PGM203.

Suppressions apply before repeated findings are grouped (`group_threshold`): suppressing one statement removes only that statement from its group.

### Liquibase XML files

The same directives work inside XML comments:

```xml
<!-- pgm-lint:suppress PGM001 -->
<changeSet id="42" author="dev">
    <createIndex indexName="idx_foo" tableName="bar">
        <column name="col"/>
    </createIndex>
</changeSet>
```

```xml
<!-- pgm-lint:suppress-file PGM001,PGM501 -->
```

In an XML changelog, `pgm-lint:suppress` covers the whole changeset: put the comment directly above the `<changeSet>` line, or anywhere inside the changeset, and it suppresses the listed rules for every statement the changeset generates. It cannot pick one statement of a changeset, because findings are numbered by the generated SQL, not by XML lines. The `<changeSet` tag may be wrapped over several lines. This needs the bridge JAR, which reports where each changeset starts. It finds a changeset by the text `id="..."` with double quotes and no spaces around `=`: a changeset written `id='...'` or `id = "..."` is not found, and `pgm-lint:suppress` does nothing for it. For such a changeset, use `pgm-lint:suppress-file`.

Only single-line XML comments are recognized. Multi-line `<!-- ... -->` comments spanning multiple lines are not parsed for directives. Other comments, single-line or multi-line, may stand between a directive and the `<changeSet>` line.

### Liquibase formatted SQL and YAML files

In a formatted SQL changelog (`--liquibase formatted sql`), a comment directly above a `--changeset` line covers every statement of that changeset, and a comment directly above a statement covers that statement:

```sql
-- pgm-lint:suppress PGM001
--changeset dev:index-orders
CREATE INDEX orders_status_idx ON orders (status);
CREATE INDEX orders_created_idx ON orders (created_at);

--changeset dev:index-customers
CREATE INDEX customers_name_idx ON customers (name);
-- pgm-lint:suppress PGM001
CREATE INDEX customers_email_idx ON customers (email);
```

In a YAML changelog the directives are `#` comments. A comment covers the YAML node it stands directly above, down to the next line that is indented no deeper: above a `- changeSet:` line that is every change of the changeset, and above a change (`- createIndex:`, `- sql:`) every statement of that change:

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
```

```yaml
# pgm-lint:suppress-file PGM001,PGM501
```

A directive reaches over blank lines and comment lines (`--` lines and, in YAML, `#` lines; not a line that holds a `/* ... */` comment, which is itself the line covered) to the next line, so one left at the end of a changeset (above its `--rollback` lines, or a dangling `#` comment before the next `- changeSet:`) covers the next changeset. To cover one statement of a YAML `sql` block that holds several, write a `-- pgm-lint:suppress` comment above the statement, inside the block. A JSON changelog has no comments and cannot hold a directive.

`pgm-lint:suppress` in these formats needs the bridge JAR of v3.0.0 or later, which reports where each changeset and statement stands in the file. An older JAR is refused before it reads a changelog. See [Liquibase Support](https://robert-sjoblom.github.io/pg-migration-lint/liquibase) for the line each format reports.

### SQL files that a Liquibase changeset runs

With the bridge JAR, the statements of a `sqlFile` change, and of a `createProcedure` or `createView` change written with `path`, are linted and reported in the SQL file, on its lines. Suppress them there, as in a plain SQL file: `-- pgm-lint:suppress PGM001` above the statement, or `-- pgm-lint:suppress-file PGM001`. A comment in the changelog does not cover them. Such a file is linted when it or the changelog that names it is among the changed files, together with the rest of the changeset that runs it. See [Liquibase](https://robert-sjoblom.github.io/pg-migration-lint/liquibase#sql-in-a-file-of-its-own).

## CLI Reference

```
pg-migration-lint [OPTIONS] [COMMAND]

OPTIONS:
  -c, --config <path>              Path to configuration file
                                   (default: ./pg-migration-lint.toml)
  --changed-files <list>           Comma-separated list of changed files to lint
  --changed-files-from <path>      Path to file containing changed file paths
                                   (one per line)
  --format <format>                Override output format with one of
                                   sarif, text (in any letter case)
  --fail-on <severity>             Override exit code threshold:
                                   critical, major, minor, info, none
  --explain <rule>                 Print detailed explanation of a rule and exit
  --explain-config [section]       Print configuration reference and exit.
                                   Omit section to print all; valid sections:
                                   migrations, liquibase, output, cli, rules
  --list-rules [filter]            List rules with severity and enabled-by-
                                   default status, and exit. Omit filter to
                                   list all; valid filters: enabled, disabled
  --validate-config                Load the configuration, check that the
                                   Liquibase bridge JAR is there, and exit
  -V, --version                    Print version and exit
  -h, --help                       Print help

COMMANDS:
  github-review                    Lint a pull request's changed files and
                                   post the findings on it (what the GitHub
                                   Action runs)
  help                             Print help for the tool or for a subcommand
```

`--validate-config` exits 2 when the file given with `--config` does not exist, or when the configuration does not parse or is invalid (for example an unknown `strategy`). Without `--config` and without `./pg-migration-lint.toml` you get a warning and the defaults are checked. That exits 0 when `db/migrations` exists and 2 when it doesn't.

With `strategy = "liquibase"` it also reports whether the bridge JAR is at its path. The line names the path and what set it: `set by liquibase.bridge_jar_path`, `set by the environment variable PG_MIGRATION_LINT_BRIDGE_JAR`, or `the default`. It starts no program: neither `java` nor a `liquibase` binary. It exits 2 when:

- the bridge JAR is missing (through 2.x this passed under the default `auto` strategy). When `liquibase.bridge_jar_path` set the path, the error says to delete that line with `bridge: true` on the GitHub Action, as the line wins over the JAR the action installs
- a `search_paths` entry is missing or is not a directory, or a changelog file of `migrations.paths` is under none of them (an empty entry, `""`, is rejected when the config is read)

`github-review` is the subcommand behind the [GitHub Action](#github-action). It reads the pull request from the GitHub Actions environment, or from its own options:

```
pg-migration-lint github-review [OPTIONS]

OPTIONS:
  --pr <number>                    Pull request number (default: read from
                                   the event file at $GITHUB_EVENT_PATH)
  --repo <owner/repo>              Repository (default: $GITHUB_REPOSITORY)
  --github-token <token>           Token for the GitHub API (default:
                                   $GITHUB_TOKEN, then $GH_TOKEN)
  -c, --config <path>              Path to configuration file
  --fail-on <severity>             Override exit code threshold
  --comment-scope <scope>          Name of the comments this run owns on
                                   the pull request (default: the --config
                                   file, or else the working directory,
                                   relative to the repository root)
  -h, --help                       Print help
```

A run edits and deletes only the pull request comments of its own scope, so several runs can lint one pull request. The scope is relative to the repository root. `github-review` takes the nearest directory with `.git`, at or above the working directory and inside `$GITHUB_WORKSPACE`, that holds every file of the pull request. A submodule that the pull request adds is never the root. With no `.git` there it takes the highest directory that holds a file of the pull request, if that directory holds them all. Otherwise the root is the nearest `.git`, then `$GITHUB_WORKSPACE`. With neither there's no repository root, and the scope is relative to the working directory. A working directory inside a submodule or a nested clone is taken for the root when it holds every file of the pull request, so don't run a job there, or give it a `--comment-scope`. In a source tree without `.git` on a CI system that doesn't set the variable, every run without `--config` that starts in the directory it lints has the scope `.`, so give each of several runs on one pull request a `--comment-scope` of its own. An explicit scope is taken as written, at most 200 bytes in the form a marker holds; a longer one is an error (exit 2).

When `--changed-files` is omitted, all migration files are linted.

`--changed-files` picks a migration by its full path. With the working directory `services/a`, `services/b/db/migrations/V002__index.sql` doesn't pick `db/migrations/V002__index.sql`.

- An absolute path is used as written.
- A relative path is tried from the working directory and from the repository root, so `git diff --name-only` output works in a subdirectory.
- A path that starts with `./` or `../` is tried from the working directory only.

The repository root is the nearest directory at or above the working directory with `.git`. The search stops at `$GITHUB_WORKSPACE`, and that's the root when there's no `.git`. With no `.git` and no `$GITHUB_WORKSPACE` there's no repository root. Paths are tried from the working directory only. Use `git diff --name-only --relative` or absolute paths.

If a relative path is a file from both directories, each one that's a loaded migration is linted and a warning says how to pick one. If only one of the two exists, that one is linted. `github-review` tries the pull request's paths from the repository root only. With no repository root it lints none of them.

A changed file that matches no migration isn't linted. If no file is at its path and the path ends like a migration's path, a warning on stderr names that migration and says what to write. Only the first 5 such files get a line, and one more line counts the rest. A changed file that is a `.sql` file under `migrations.paths` (and not a down migration), or with Liquibase a changelog with changesets under the master changelog's directory, gets a `Warning: changed file '...'` line on stderr, and the GitHub Action also annotates the file with it. Other files, such as a README or source code, get no warning, and the exit code is not affected. The Action gives no warning for a file that the pull request deletes.

Without `--format` and without `[output] formats` in the config file, the findings are printed on stdout as text and no report file is written. `--format sarif`, or `"sarif"` in `[output] formats`, writes `findings.sarif` to `[output] dir` and prints `pg-migration-lint: wrote <path>` on stderr. The counts (`linted N of M migration file(s)`, `N finding(s)`) and all warnings go to stderr, so stdout holds nothing but the findings.

Names, file names and SQL from the migrations are printed as text only. A control character in one is written as its escape sequence (`\u{1b}` for an escape character, `\n` for a line break), so a migration cannot recolour or hide lines of a terminal or a CI log, and no line of the output can be a GitHub Actions workflow command (`::error::`) that the linter did not mean. In pull request comments such text is escaped so that it renders as it is written, not as Markdown. With Liquibase, every line the bridge printed is shown after `[bridge] `, so it cannot pass for a line of the linter. Output for ordinary names is unchanged.

When `--format` is provided, it overrides the `[output].formats` setting from the config file with a single format. To produce multiple formats in one run, use the config file.

`[output] formats` and `--format` apply to the plain lint run only. `github-review` has no `--format` and does not act on `[output] formats`: it always writes the SARIF report to `[output] dir`, names it on stderr with the same `wrote` line, and prints no text report, as its findings go to the pull request.

A report is written only inside the project, and never through a symbolic link (3.0, breaking). `[output] dir` must be under the working directory, or under the directory of the config file when that holds the working directory. No directory from there down to it may be a symbolic link, the report file may not be one either, and the directory may not be inside `.git`. Anything else is a configuration error: the tool exits 2, writes nothing, and names the path and what to change. In CI the config file and the checkout come from the pull request, and without this rule an `[output] dir` such as `/tmp/reports` or `../..`, or a symbolic link committed where the report goes, would let a pull request overwrite files elsewhere on the runner. If you need the report somewhere else, write it inside the project and copy it in a later step. A config file kept beside the checkout can still name a directory in it, by an absolute path into the working directory or by a relative one that leads there (`dir = "../checkout/out"` with the config file in the directory above the checkout). A report file that is a hard link is refused as well. An existing report file is overwritten as before, and a run that only prints text does not check `[output] dir`. The working directory itself is trusted: see [GitHub Actions](https://robert-sjoblom.github.io/pg-migration-lint/github-actions) on `working-directory`.

Format names are read in any letter case, on the command line and in the config file. A name that is not a format, which includes a comma-separated list passed to `--format`, is an error: the tool exits 2 before it lints anything.

## Exit Codes

| Code | Meaning |
|------|---------|
| 0 | No findings at or above the configured severity threshold |
| 1 | One or more findings at or above the threshold (blocks CI) |
| 2 | Tool error (invalid config, missing files, I/O error) |

A SQL statement that fails to parse is not a tool error. In a changed file it is a Critical finding (PGM902) on that statement, and the rest of the file is linted as usual. In a file that is not changed it gives a warning on stderr and no finding, so a file that was merged long ago does not fail every later run. Either way the statement is not replayed, so later migrations are linted as if it changed nothing. A statement that holds a placeholder such as `${name}`, which is replaced before the SQL runs, fails to parse too: the finding names the placeholder, and the answer is to define the value where the linter can see it (a `<property>` tag in a Liquibase changelog) or to suppress the finding. A suppression comment does not silence the stderr warning of an unchanged file: it suppresses findings, and the warning says that the schema the linter builds is missing that statement, which stays true. Until 3.0 the whole file was skipped without a finding or a warning.

## Building from Source

Requires a recent stable Rust toolchain and a C compiler (for the `pg_query` native bindings). A default build needs Rust 1.91 or later, as required by the locked dependencies (`Cargo.lock`); the crate's own code needs 1.88 (2024 edition with let chains). No minimum version is declared in `Cargo.toml`, so a dependency update can raise it; CI builds with the current stable release.

```bash
# Install system dependencies (Debian/Ubuntu)
sudo apt-get install build-essential libclang-dev clang

# Build optimized release binary
cargo build --release

# Binary is at target/release/pg-migration-lint
```

To run the test suite:

```bash
cargo test
```

To build the Liquibase bridge JAR (requires Docker; `bridge/Dockerfile` names the Maven image, pinned by digest):

```bash
./bridge/build.sh

# The JAR is at tools/liquibase-bridge.jar, the default of bridge_jar_path
# when the config file is in the repository root (the path is relative to the
# directory of the config file).
```

With a local Maven 3.9 or a later 3.x (the POM refuses Maven 4 and its pre-releases) and a JDK of version 17 or later (the POM compiles for Java 17; CI and the release build use 21), `mvn -f bridge/pom.xml package -DskipTests` builds `bridge/target/liquibase-bridge-1.0.0.jar` instead. The POM names the version of every Maven plugin the build runs, so the plugins are the same with any such Maven.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT License ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.

Copyright 2026 pg-migration-lint contributors. `LICENSE-APACHE` is the Apache License 2.0 as the Apache Software Foundation publishes it, unchanged, so it names no copyright holder; this line and the one in `LICENSE-MIT` do.

That is the licence of this project's own code. The `liquibase-bridge.jar` of a release also contains third-party libraries under their own licences: Liquibase 4.33.0, the last Liquibase release under the Apache License 2.0, the libraries it needs and Gson, which are under the Apache License 2.0 except `jaxb-api` (CDDL 1.1 or GPL 2 with the Classpath Exception). The JAR carries the texts: `META-INF/LICENSE` in it is the Apache License 2.0 followed by a list of every library with its licence, the other licence texts are under `META-INF/licenses/`, and `META-INF/NOTICE` holds the libraries' notices. See [Bundled libraries](bridge/README.md#bundled-libraries).
