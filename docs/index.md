---
layout: default
---

# pg-migration-lint

Static analysis for PostgreSQL migration files. Catches unsafe DDL, type anti-patterns, destructive operations, and schema design issues before they hit production.

## Quick links

- [Rule Reference](rules) -- all 47 lint rules with examples and fixes (PGM108 and PGM401-PGM403 are opt-in, off by default)
- [Configuration](configuration) -- every key of `pg-migration-lint.toml`
- [GitHub Actions Integration](github-actions) -- the GitHub Action for PR review comments, and SARIF upload to Code Scanning
- [Liquibase Support](liquibase) -- bridge JAR configuration
- [Security Model](security) -- what linting runs and reads, what is trusted, and how to lint pull requests from forks
- [Upgrading to 3.0](upgrading-to-3) -- what breaks when you come from 2.x, and what to change
- [GitHub Repository](https://github.com/robert-sjoblom/pg-migration-lint)

## Installation

Download the latest release binary (Linux x86_64) from the [releases page](https://github.com/robert-sjoblom/pg-migration-lint/releases), or build from source:

```bash
git clone https://github.com/robert-sjoblom/pg-migration-lint.git
cd pg-migration-lint
cargo build --release
# Binary is at target/release/pg-migration-lint
```

## Usage

```bash
# Lint all migrations
pg-migration-lint --config pg-migration-lint.toml

# Lint only changed files (typical CI usage). Paths are relative to the
# working directory or the repository root.
pg-migration-lint --changed-files db/migrations/V042__add_index.sql,db/migrations/V043__add_fk.sql

# Explain a specific rule
pg-migration-lint --explain PGM001
```
