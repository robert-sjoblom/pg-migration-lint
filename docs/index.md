---
layout: default
---

# pg-migration-lint

pg-migration-lint is a static analyzer for PostgreSQL migration files. It catches unsafe DDL, type anti-patterns, destructive operations and schema design problems before they reach production.

## Quick links

- [Rule Reference](rules) -- all 47 rules, with examples and fixes (PGM108 and PGM401-PGM403 are opt-in, off until you turn them on)
- [Configuration](configuration) -- every key of `pg-migration-lint.toml`
- [GitHub Actions Integration](github-actions) -- the GitHub Action that posts review comments on pull requests, and how to upload SARIF to Code Scanning
- [Liquibase Support](liquibase) -- how to configure the bridge
- [goose Support](goose) -- how goose files are read
- [Security Model](security) -- what linting runs and reads, what the linter trusts, and how to lint pull requests from forks
- [Upgrading to 3.0](upgrading-to-3) -- what breaks when you come from 2.x, and what to change
- [GitHub Repository](https://github.com/robert-sjoblom/pg-migration-lint)

## Installation

Get the binary of the latest release from the [releases page](https://github.com/robert-sjoblom/pg-migration-lint/releases). It's for Linux x86_64. Or build from source:

```bash
git clone https://github.com/robert-sjoblom/pg-migration-lint.git
cd pg-migration-lint
cargo build --release
# Binary is at target/release/pg-migration-lint
```

## Usage

```bash
# Lint only changed files (typical CI usage). Paths are relative to the
# working directory or the repository root.
pg-migration-lint --changed-files db/migrations/V042__add_index.sql,db/migrations/V043__add_fk.sql

# Explain a specific rule
pg-migration-lint --explain PGM001
```
