# PostgreSQL behaviour verification

`pg-migration-lint` makes factual claims about PostgreSQL in its rule explanations — that
`DROP INDEX` blocks reads, that `char(n)` pads, that `ATTACH PARTITION` only needs SHARE
UPDATE EXCLUSIVE. This directory checks those claims against real servers, PostgreSQL 14
through 19, so a claim cannot quietly become folklore.

Nothing here is part of the analyzer. `pg-migration-lint` has no database dependency and
never connects to one.

## The two suites

| | `tests/*.sql` | `lock-tests/` |
|---|---|---|
| Runs | one session | two or more concurrent sessions |
| Written in | SQL + plpgsql assertions | Rust (`postgres`, sync client) |
| Driven by | `run.sh` → `psql` in the container | `cargo test` |
| Good for | type behaviour, rewrites, catalog state, index propagation, plan shapes | lock modes, blocking, lock queues, transaction-scoped locks, SQLSTATEs |

**Which one does my test go in?** If it needs more than one session, or it cares about
timing or about *who* got blocked, it goes in `lock-tests/`. Otherwise SQL is less
ceremony. Lock behaviour is inherently multi-session, so in practice every lock claim now
lives in `lock-tests/` — the SQL suite's old `dblink` lock probes were replaced by real
connections, which can name the SQLSTATE a blocked statement received instead of just
observing that "something was raised".

## Running

Both suites need the servers up:

```bash
cd verify && docker compose up -d --wait
```

PG 14–19 land on ports 54314–54319. No local `psql` or Rust database setup is needed; the
SQL suite runs `psql` inside the container, and the Rust suite connects over the mapped
ports.

```bash
# SQL suite — all tests, all versions, prints a pass/fail matrix
./run.sh
./run.sh --pg 17                  # one version
./run.sh --test types/pgm101      # matching tests only
./run.sh --verbose --no-teardown  # per-assertion output, leave containers running

# Rust suite
cd lock-tests
cargo test
cargo test --test partition_drop_blocked_by_traffic   # one file
cargo test reader_on_parent                           # matching test names
```

A version whose container is unreachable is **skipped** by the Rust suite, with a note on
stderr. Set `PG_LOCK_TESTS_REQUIRE_ALL=1` to make that a failure instead — CI does, so a
container that never started cannot pass as a green run.

## Adding a test

**SQL suite.** Drop a `.sql` file under the matching `tests/` subdirectory. Start with
`-- @claim:` lines saying what it establishes, and `-- @min_version: N` if it does not apply
to every version. Call `assert_true` / `assert_false` / `assert_eq` /
`assert_explain_contains` from `lib/framework.sql`; the runner collects the results table.
For exact catalog names, `constraint_names`, `constraint_index` and `index_names` in the
same file return sorted text that is never NULL, ready for `assert_eq` (a NULL actual makes
`assert_eq` error out without recording a row).
Each file gets a freshly created database.

`psql` carries on after a statement that fails, so a test can provoke an error at top level
and assert on `LAST_ERROR_SQLSTATE` afterwards. A failed statement that calls an `assert_*`
function is different: its assertion recorded nothing, so the runner reports it as a failed
assertion and the file fails. That covers an `assert_*` call whose argument raises, a NULL
passed to `assert_eq`, and a `DO` block with assertions that lets an error escape. A helper
function that calls an assertion counts as well.

Assertions that are rolled back are not counted yet. Their rows in the results table go with
the transaction, and when no statement that calls an assertion fails, the runner has nothing
to report: assertions between `BEGIN` and `ROLLBACK`, assertions in a transaction that a later
failing statement aborts, and assertions in a `DO` block whose `EXCEPTION` handler swallows
the error. Keep assertions outside the transaction or block they are about.

**Rust suite.** Add a file under `lock-tests/tests/`. One `#[rstest]` function per claim,
parameterized `#[values(14, 15, 16, 17, 18, 19)]`, so a failure is attributable to one claim on
one version. Each test opens its own database via `TestDb::new(pg, "<unique_label>")` —
the label becomes the database name and **must be unique across the crate**. See
`lock-tests/src/lib.rs` for the harness API, and
`tests/partition_drop_blocked_by_traffic.rs` for the house style.

## CI

`.github/workflows/verify-pg.yml` runs both suites weekly and on manual dispatch — not per
PR, since it needs six database servers. `ci.yml` does lint `lock-tests` (fmt, clippy, and docs of its library) on
every PR, because a test suite that no longer compiles is worse than no suite. `make doc-check-lock-tests` in the
repository root runs the docs check, and `make test` includes it.

## Also here

Two generators build Rust source from a live server's catalogs, both against the `pg19`
service in `docker-compose.yml`:

- `gen-reserved-keywords.sh` → `src/rules/reserved_keywords.rs`, from `pg_get_keywords()`
- `gen-fn-volatility.sh` → `src/rules/fn_volatility.rs`, from `pg_proc.provolatile`

Both take the newest supported version alone, not a merge of 14 to 19. For reserved words
that is also the union: 16 to 19 reserve the same words and 14 and 15 only lack
`system_user` (`tests/other/pgm509_reserved_words.sql` fails on the version that breaks
this). For volatility a merge would be wrong: `timezone(text, time with time zone)` is
volatile on 14 alone (`tests/volatility/pgm006_timezone_time_with_time_zone.sql`), and
"most volatile wins" across versions would make every `timezone()` default volatile.

Each file records the server version it came from in its header. `--check` regenerates
and diffs against the committed file, header included, so a bumped image tag with stale
files fails. `.github/workflows/pg-generators.yml` runs both checks on every PR that
touches the compose file, the generator scripts, or the generated files, and weekly as a
backstop.

Every service in `docker-compose.yml` is pinned to a PostgreSQL minor. Dependabot bumps
the tags on each point release; a PR that bumps `pg19` must also regenerate both files:

```bash
./verify/gen-fn-volatility.sh
./verify/gen-reserved-keywords.sh
```

Majors are not bumped by the bot. The matrix tracks supported PostgreSQL majors and
changes by hand: add a service and port, extend `PG_VERSIONS` in `lock-tests/src/lib.rs`
and the `#[values(...)]` lists, and the port map in `run.sh`.
