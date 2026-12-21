---
layout: default
title: goose Support
---

# goose Support

The linter reads the SQL migrations of [goose](https://github.com/pressly/goose). A goose file holds the up and the down migration, split by `-- +goose Up` and `-- +goose Down`.

## Quick start

Put this in `pg-migration-lint.toml` at the root of your repository:

```toml
[migrations]
paths = ["db/migrations"]
strategy = "goose"
```

`paths` is the directory you give goose as `-dir`.

## What is linted

```sql
-- +goose Up
CREATE TABLE users (id bigint PRIMARY KEY);

-- +goose Down
DROP TABLE users;
```

The linter reads the statements between `-- +goose Up` and `-- +goose Down`. Findings point at the lines of the file. [Suppression comments](rules#suppression) work as in any SQL file. A `-- pgm-lint:suppress-file` comment covers the up section wherever it stands, also in the down section.

The down section is ignored. It gets no findings and changes nothing in the schema the linter builds.

`-- +goose StatementBegin`, `-- +goose StatementEnd` and the `ENVSUB` lines are comments to the linter. It reads the SQL with PG's parser, which finds the end of a function body on its own. goose still needs them.

## Which files are read

A migration is a file directly in the directory whose name is a version number, an underscore, anything, and `.sql`.

| File | Read |
|---|---|
| `00003_add_orders.sql` | yes |
| `20240131120000_add_orders.sql` | yes |
| `schema.sql` | no, it has no version. Warning on stderr |
| `0_init.sql` | no, a version starts at 1. Warning on stderr |
| `00003_add_orders.SQL` | no, goose wants `.sql` in lower case |
| `seeds/00004_countries.sql` | no, subdirectories aren't read |
| `00005_backfill.go` | no, see [Limits](#limits) |

Files are ordered by version number. `9_x.sql` comes before `00010_y.sql`, and sequence numbers come before timestamps. With several `paths`, the files of all of them are ordered together.

A `.sql` file in the directory without a version, like `schema.sql`, isn't read. Every run prints a warning on stderr that names it, because the goose CLI fails while the directory holds such a file. goose's Provider API skips it.

Two files of one directory with the same version fail the run (exit 2). goose stops on that too. A Go migration counts, so `00005_backfill.go` next to `00005_add_orders.sql` fails the run.

A path in `paths` can also be one migration file. A file that isn't a goose SQL migration there fails the run (exit 2).

A changed `.sql` file under `migrations.paths` that isn't a loaded goose migration gets a `Warning: changed file '...'` line on stderr.

## Transactions

```sql
-- +goose NO TRANSACTION
-- +goose Up
CREATE INDEX CONCURRENTLY idx_orders_created_at ON orders (created_at);
```

goose runs a file in one transaction. A file with `-- +goose NO TRANSACTION` runs one statement at a time, outside a transaction. The linter reads that line from each file, so `transaction_mode` in the config file is ignored.

[PGM003](rules#pgm003) reports a `CONCURRENTLY` statement in a file without `-- +goose NO TRANSACTION`. Add the line to fix it.

## Files goose rejects

goose fails on a file whose annotations it can't make sense of, and runs none of it. The linter checks the same things. A changed file gets a [PGM902](rules#pgm902) finding at the line goose fails on. An unchanged file gets a warning on stderr. Either way none of the file's statements is linted or replayed.

goose rejects:

- A file with no `-- +goose Up` line, or with SQL or a `-- +goose StatementBegin` before it. Comments and blank lines before it are fine.
- A second `-- +goose Up` or a second `-- +goose Down`, or `-- +goose Down` before `-- +goose Up`.
- `-- +goose StatementBegin` without `-- +goose StatementEnd`, or the end without the begin.
- `-- +goose Down` or a second `-- +goose StatementBegin` inside a `StatementBegin` block.
- A space or a tab before `-- +goose`.
- A comment line that holds `+goose` and isn't an annotation, like `-- +goose Upp` or `-- see the +goose docs`.
- A statement in the up section that no line ends with a semicolon. goose ends a statement at a line whose last word ends in a semicolon. A `--` comment after it is fine, a `/* */` comment isn't.
- A byte order mark at the start of the file.
- A line of 4 MiB or more.

The name of an annotation can be in any letter case, so `-- +goose up` works. `+goose` has to be in lower case. To goose `-- +GOOSE Up` is a plain comment, so the file has no `-- +goose Up` line.

## Limits

- Go migrations (`.go` files) aren't read. A table a Go migration creates is one [the migration history never creates](rules#tables-the-migration-history-never-creates). What a Go migration alters or drops stays as it was in the schema the linter builds.
- With `-- +goose ENVSUB ON` goose fills in `${VAR}` before it runs a statement. The linter reads the text as written. A statement that doesn't parse with the placeholder in it gets PGM902 in a changed file and a warning on stderr in an unchanged one.
- goose splits statements by line and the linter splits them with PG's parser. In a `NO TRANSACTION` file, goose sends two statements on one line, or in one `StatementBegin` block, to PG as one query. The linter lints each of them as a statement sent on its own.
- A file that runs in goose's transaction shouldn't hold a `COMMIT`. goose opens one transaction for the file and no second one, so the statements after the `COMMIT` run outside a transaction. The linter lints them as if they ran in a new transaction.
- After a `StatementBegin` block with no SQL in it, goose leaves out the next line that isn't empty and isn't a comment. A line of only spaces counts as that line. The linter leaves it out too, so what it lints is what goose sends.
- A statement without a semicolon in the down section isn't reported. The goose CLI finds it only when it migrates down. goose's Provider API fails on it when migrating up too.
- All of this follows the source of goose v3.30.2. It hasn't been tested against a running goose.
