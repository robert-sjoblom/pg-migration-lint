# pg-migration-lint

Static analyzer for PostgreSQL migration files.

![CI](https://github.com/robert-sjoblom/pg-migration-lint/actions/workflows/ci.yml/badge.svg)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![codecov](https://codecov.io/gh/robert-sjoblom/pg-migration-lint/graph/badge.svg?token=NBOA6Y7GB2)](https://codecov.io/gh/robert-sjoblom/pg-migration-lint)

## What it does

pg-migration-lint catches dangerous migrations before they reach production: a missing `CONCURRENTLY`, a table rewrite, a foreign key without an index, a constraint added the unsafe way, a `DROP COLUMN` that silently takes a constraint with it.

It replays your whole migration history to build its own picture of the schema. Then it lints only the new or changed migration files, against 47 rules. It reads plain SQL migrations (golang-migrate style) and Liquibase changelogs. Down migrations (`.down.sql` files) aren't linted.

It never connects to a database. It works from the migration files alone, so it can report a problem that doesn't happen and miss one that does.

Findings are printed as text. The GitHub Action posts them as review comments on the pull request. It also writes a SARIF report that you can upload to GitHub Code Scanning.

## Quick start

### GitHub Action

Copy this to `.github/workflows/migration-lint.yml`:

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

The action lints the migration files the pull request changes and posts the findings as inline review comments. It reads migrations from `db/migrations` unless a [config file](#configuration) says otherwise. It needs a Linux x86_64 runner, such as `ubuntu-latest`.

[GitHub Actions Integration](https://robert-sjoblom.github.io/pg-migration-lint/github-actions) explains each line of the workflow. It also has the inputs and outputs, how to pin a release, Liquibase, pull requests from forks, and the SARIF upload to Code Scanning.

### Run it locally

The prebuilt binary is for Linux x86_64. On other platforms, [build from source](#building-from-source).

```bash
version=3.0.0
archive="pg-migration-lint-$version-x86_64-unknown-linux-musl.tar.gz"
base="https://github.com/robert-sjoblom/pg-migration-lint/releases/download/v$version"
curl -fLO "$base/$archive"
# Optional: verify the download against the published checksum
curl -fLO "$base/$archive.sha256"
sha256sum -c "$archive.sha256"
tar xzf "$archive" pg-migration-lint
chmod +x pg-migration-lint
```

The archive holds the binary and the [licence texts](#license). The `tar` line unpacks the binary only.

The URL names a version on purpose. The archive has no `latest` URL, so you get a new release when you change `version`. The [releases page](https://github.com/robert-sjoblom/pg-migration-lint/releases) lists them.

```bash
# Lint specific changed files and print the findings
./pg-migration-lint --changed-files db/migrations/V042__add_index.sql

# Write a SARIF report to build/reports/migration-lint/findings.sarif instead
./pg-migration-lint --changed-files db/migrations/V042__add_index.sql --format sarif

# Explain what a specific rule checks for
./pg-migration-lint --explain PGM001
```

### Liquibase

A Java program that ships with every release, `liquibase-bridge.jar`, reads Liquibase changelogs. It needs Java 17 or newer. On the GitHub Action from v3.0.0 on, `bridge: true` installs it. The [Liquibase quick start](https://robert-sjoblom.github.io/pg-migration-lint/liquibase#quick-start) has the setup.

## Rules

pg-migration-lint ships with 47 rules in seven families. Some are opt-in and run only when the config file enables them.

- **Unsafe DDL (PGM001-PGM024)**. Missing `CONCURRENTLY`, table rewrites, unsafe constraint additions, silent side effects of `DROP COLUMN`, `VACUUM FULL`, `CLUSTER`.
- **Type Anti-patterns (PGM101-PGM109)**. `timestamp` without time zone, `char(n)`, `money`, `serial`, `json`, `integer` primary keys, `varchar(n)` (opt-in), floating-point columns.
- **Destructive Operations (PGM201-PGM205)**. `DROP TABLE`, `TRUNCATE`, `DROP SCHEMA CASCADE`.
- **DML in Migrations (PGM302)**. `UPDATE` and `DELETE` on existing tables.
- **Idempotency Guards (PGM401-PGM403)**, opt-in. Missing `IF EXISTS` / `IF NOT EXISTS`, misleading no-ops.
- **Schema Design (PGM501-PGM509)**. Missing foreign key index, no primary key, risky renames, unlogged tables, redundant indexes, mixed-case identifiers.
- **Meta-behavior (PGM902)**. A statement that fails to parse, so the linter couldn't check it.

The [rule reference](https://robert-sjoblom.github.io/pg-migration-lint/rules) has every rule with its severity, examples and fixes. It also says how to [suppress a finding](https://robert-sjoblom.github.io/pg-migration-lint/rules#suppression) with a comment, and how the linter treats [tables the migration history never creates](https://robert-sjoblom.github.io/pg-migration-lint/rules#tables-the-migration-history-never-creates).

`--explain` prints one rule in the terminal, and `--list-rules` lists them all. Rule ids are read in any letter case.

```bash
./pg-migration-lint --explain PGM001
./pg-migration-lint --list-rules
```

## Configuration

The linter reads `pg-migration-lint.toml` in the directory it runs in, or the file you pass with `--config`. Every key has a default, so the file is optional.

```toml
[migrations]
paths = ["db/migrations"]

[rules]
disabled = ["PGM101"]

[cli]
fail_on = "major"
```

[Configuration](https://robert-sjoblom.github.io/pg-migration-lint/configuration) has every key. `./pg-migration-lint --explain-config` prints the keys in the terminal.

## Documentation

- [Rule reference](https://robert-sjoblom.github.io/pg-migration-lint/rules). Every rule, suppression comments, severities.
- [Configuration](https://robert-sjoblom.github.io/pg-migration-lint/configuration). Every key of the config file.
- [GitHub Actions](https://robert-sjoblom.github.io/pg-migration-lint/github-actions). The action, its inputs, pinning, SARIF upload.
- [Liquibase](https://robert-sjoblom.github.io/pg-migration-lint/liquibase). The bridge, changelog formats, line numbers.
- [Security model](https://robert-sjoblom.github.io/pg-migration-lint/security). What linting runs and reads, what's trusted, and how to lint pull requests from forks.
- [Upgrading to 3.0](https://robert-sjoblom.github.io/pg-migration-lint/upgrading-to-3). What breaks when you come from 2.x, and what to change.

## CLI reference

```
pg-migration-lint [OPTIONS] [COMMAND]

OPTIONS:
  -c, --config <path>              Path to configuration file
                                   (default: ./pg-migration-lint.toml)
  --changed-files <list>           Comma-separated list of changed files to
                                   lint, added to those of --changed-files-from
  --changed-files-from <path>      Path to file containing changed file paths
                                   (one per line), added to those of
                                   --changed-files
  --format <format>                Override output format with one of
                                   sarif, text (in any letter case)
  --fail-on <severity>             Override exit code threshold:
                                   critical, major, minor, info, none
  --explain <rule>                 Print detailed explanation of a rule and exit
  --explain-config [section]       Print configuration reference and exit.
                                   Omit section to print all; valid sections:
                                   migrations, liquibase, output, cli, rules
  --list-rules [filter]            List rules with severity and whether each
                                   is enabled, and exit. With --config: enabled
                                   under that file. Without it: the defaults,
                                   and ./pg-migration-lint.toml is not read.
                                   Filters: enabled, disabled (omit for all)
  --validate-config                Load the configuration, check the migration
                                   paths and the Liquibase bridge JAR, and exit
  -V, --version                    Print version and exit
  -h, --help                       Print help

COMMANDS:
  github-review                    Lint a pull request's changed files and
                                   post the findings on it (what the GitHub
                                   Action runs)
  help                             Print help for the tool or for a subcommand
```

Without `--changed-files` or `--changed-files-from`, the linter lints every migration file. With one of them, it still replays the rest of the history, so it knows the schema the changed files run against.

`--changed-files` picks a migration by its full path. The linter tries a relative path from the working directory and from the repository root, so `git diff --name-only` output works in a subdirectory. [Changed files](https://robert-sjoblom.github.io/pg-migration-lint/configuration#changed-files) has the details.

`github-review` reads the pull request from the GitHub Actions environment, or from its own options:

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

`github-review` reads only the flags written after it. `pg-migration-lint --config ci.toml github-review` is a usage error (exit 2) that names the flag. Write `pg-migration-lint github-review --config ci.toml`. The same goes for `--fail-on`. A flag `github-review` doesn't have, like `--format`, can't be used with it.

### Exit codes

| Code | Meaning |
|------|---------|
| 0 | No findings at or above the `fail_on` severity (default `critical`) |
| 1 | One or more findings at or above it |
| 2 | Tool error (invalid config, missing files, I/O error) or a command line the linter doesn't accept |

A statement PG can't parse doesn't exit 2. In a changed file it's a PGM902 finding, Critical, and the rest of the file is linted. In an unchanged file it's a warning on stderr and no finding. With PGM902 disabled, a changed file gets a warning too.

## PostgreSQL version support

pg-migration-lint targets the supported PG versions, 14 and up. The advice in the rules, such as `REINDEX CONCURRENTLY` or `DETACH PARTITION CONCURRENTLY`, assumes one of them. Migrations written for an older version can get findings that are wrong for it.

The linter parses migrations with the PG 18 grammar, so it understands PG 18 syntax such as a table-level `NOT NULL column` constraint. A statement that uses syntax added after PG 18 fails to parse and gets a PGM902 finding.

## Comparison with Squawk and Eugene

There are three active static analyzers for PG migrations. This is how their linting coverage differs:

| What gets checked | pg-migration-lint | [Squawk](https://squawkhq.com/) | [Eugene](https://kaveland.no/eugene/) |
|---|---|---|---|
| Unsafe DDL (missing `CONCURRENTLY`, table rewrites, unsafe constraint additions) | Yes | Yes | Yes |
| Lock safety (statements holding `AccessExclusiveLock` unnecessarily) | Partial | Partial | Yes, static analysis plus dynamic lock tracing against a live Postgres instance |
| Missing lock timeout | No | Yes (`require-timeout-settings`) | Yes (E9) |
| Type anti-patterns (`char`, `money`, `serial`, `json`, `timestamp` without tz, `varchar(n)`, floating-point) | Yes (9 rules, `varchar(n)` opt-in) | Partial (prefer-text, prefer-timestamptz, prefer-bigint, prefer-identity) | No |
| Missing FK index | Yes, catalog-aware, detects across migration boundaries | No | Trace-only (E15) |
| Destructive operations (`DROP TABLE`, `TRUNCATE`, `DROP SCHEMA CASCADE`) | Yes | Partial (`ban-drop-table`, `ban-truncate-cascade`) | No |
| DML in migrations (`UPDATE`/`DELETE` on existing tables) | Yes | No | No |
| Idempotency guards (`IF EXISTS` / `IF NOT EXISTS`) | Yes (opt-in) | No | No |
| Schema design (missing PK, risky renames, unlogged tables, redundant indexes, reserved-word identifiers) | Yes | No | No |
| Catalog-aware analysis (schema state before vs. after each migration) | Yes, replays full migration history | No | No |
| PostgreSQL version-aware rules | No | Yes (`pg_version` config suppresses rules that don't apply to your version) | No |

**pg-migration-lint** replays your full migration history before linting. That lets it report an unsafe `ALTER TABLE` only on a table that already exists, find a missing foreign key index when the key and the index are in different migration files, and spot redundant indexes that piled up over time.

**Squawk** is mostly about safety-critical DDL patterns and type preferences. It also has a VS Code extension that gives live feedback while you write migrations.

**Eugene** is about lock safety. Its `trace` mode runs your SQL against a real PG instance and records exactly which locks each statement takes. That makes it the most precise tool for diagnosing lock contention and for checking that a sequence of migrations is safe.

## Building from source

You need a recent stable Rust toolchain and a C compiler (for the `pg_query` native bindings). A default build needs Rust 1.91 or later, because the locked dependencies (`Cargo.lock`) need it. The crate's own code needs 1.88 (2024 edition with let chains). `Cargo.toml` declares no minimum version, so a dependency update can raise it. CI builds with the current stable release.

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

To build the Liquibase bridge JAR you need Docker. `bridge/Dockerfile` names the Maven image, pinned by digest. This builds it:

```bash
./bridge/build.sh

# The JAR is at tools/liquibase-bridge.jar, the default of bridge_jar_path
# when the config file is in the repository root (the path is relative to the
# directory of the config file).
```

With a local Maven and JDK, `mvn -f bridge/pom.xml package -DskipTests` builds `bridge/target/liquibase-bridge-1.0.0.jar` instead. You need Maven 3.9 or a later 3.x. The POM refuses Maven 4 and its pre-releases. You need JDK 17 or later. The POM compiles for Java 17, CI tests on 17 and 21, and the release build uses 21. The POM names the version of every Maven plugin the build runs, so the plugins are the same with any Maven it accepts.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT License ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.

Copyright 2026 pg-migration-lint contributors. `LICENSE-APACHE` is the Apache License 2.0 as the Apache Software Foundation publishes it, unchanged, so it names no copyright holder. This line and the one in `LICENSE-MIT` do.

That's the licence of this project's own code. The `liquibase-bridge.jar` of a release also contains third-party libraries under their own licences. They are Liquibase 4.33.0 (the last Liquibase release under the Apache License 2.0), the libraries it needs, and Gson. All of them are under the Apache License 2.0 except `jaxb-api` (CDDL 1.1 or GPL 2 with the Classpath Exception). The JAR carries the licence texts and the notices. `META-INF/LICENSE` in it is the Apache License 2.0 followed by a list of every library with its licence. The other licence texts are under `META-INF/licenses/`. `META-INF/NOTICE` holds the libraries' notices. See [Bundled libraries](bridge/README.md#bundled-libraries).

The binary archive of a release carries its licence texts too. `LICENSE-APACHE` and `LICENSE-MIT` are this project's. `THIRD-PARTY-LICENSES.txt` has the licence text of every Rust crate compiled into the binary, generated from `Cargo.lock` when the release is built. After the crates it has the licence texts of what else is linked in: libpg_query with the PostgreSQL code in it, musl libc and the Rust standard library. `THIRD-PARTY-LICENSES-RUST-STD.html` has the copyright notices of the Rust standard library. It and the standard library's licence texts are copied from the Rust toolchain that built the binary. The GitHub Action puts only the binary on `PATH`.
