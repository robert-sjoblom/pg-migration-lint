# Contributing: Rule System Guide

This guide explains how to add new rules to `pg-migration-lint` and the key APIs available to rule authors.

## Rule system overview

The lint pipeline feeds rules like this:

```
SQL files → Parser → IR (IrNode) → Normalize → Catalog Replay → Rule Engine → Findings
```

Each migration unit is processed through the pipeline. For changed files, the engine clones the catalog before applying the unit, then passes both `catalog_before` and `catalog_after` to each rule via `LintContext`. Rules inspect IR nodes and catalog state, returning `Vec<Finding>`.

## Adding a new rule

### 1. Create the rule file

Create `src/rules/pgmXXX.rs`. Its first line pulls the rule's markdown file (step 6) in as the module doc, and the same file is the `EXPLAIN` text, so the prose is written once:

```rust
#![doc = include_str!("docs/pgmXXX.md")]

use crate::parser::ir::{IrNode, Located};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "Short one-line description";

pub(super) const EXPLAIN: &str = include_str!("docs/pgmXXX.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Major; // Info, Minor, Major, or Critical

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    // Rule logic here
}
```

`DESCRIPTION` is the only copy of the rule's title. `--explain`, `--list-rules`, the GitHub review comment and `docs/rules.md` each compose their own heading from it, so the markdown body must not repeat it (see step 6).

### 2. Add the enum variant

In `src/rules/rule_id.rs`, add a variant to the flat `RuleId` enum in the appropriate family section:

```rust
/// Short doc comment describing the rule.
#[strum(serialize = "PGMXXX")]
PgmXXX,
```

Then add one line to the `dispatch_rules!` macro invocation (also in `src/rules/rule_id.rs`), which generates all four `Rule` trait methods (`default_severity`, `description`, `explain`, `check`) from this single mapping:

```rust
dispatch_rules! {
    // ...
    PgmXXX => pgmXXX,
    // ...
}
```

The `#[strum(serialize)]` attribute handles `as_str()`, `FromStr`, and `Display` automatically via strum derives.

If the rule should be opt-in, also add it to the `matches!` in `RuleId::default_enabled()`, as PGM108 and PGM401-PGM403 are.

### 3. Add the module declaration

In `src/rules/mod.rs`, add:

```rust
mod pgmXXX;
```

The rule is automatically included: `RuleId::lint_rules()` iterates all enum variants via `strum::EnumIter`.

In the same file's tests, bump the `RuleId::iter().count()` assertion in `test_rule_id_display_round_trip`.

### 4. Add fixture SQL

Add a violation example in `tests/fixtures/repos/all-rules/migrations/`. The all-rules fixture should have one violation per rule and is tested by integration tests.

Add a suppressed violation in `tests/fixtures/repos/suppressed/migrations/` as well (e.g. `-- pgm-lint:suppress-file PGMXXX`). `tests/baseline.rs` fails if any lint rule does not fire in `all-rules/`, or does not fire before suppression in `suppressed/`.

### 5. Write unit tests

Add tests with positive and negative cases in the rule file's `#[cfg(test)] mod tests` section. Use `CatalogBuilder` and the `lint_ctx!` macro from `src/rules/test_helpers.rs` to set up test state:

```rust
#[test]
fn test_violation_fires() {
    let before = CatalogBuilder::new()
        .table("orders", |t| {
            t.column("id", "integer", false).pk(&["id"]);
        })
        .build();
    let after = before.clone();
    lint_ctx!(ctx, &before, &after, "migrations/002.sql");

    let stmts = vec![located(IrNode::AlterTable(AlterTable {
        name: QualifiedName::unqualified("orders"),
        actions: vec![/* ... */],
    }))];

    let findings = RuleId::PgmXXX.check(&stmts, &ctx);
    insta::assert_yaml_snapshot!(findings);
}
```

`lint_ctx!` also takes `created: ["orders"]` for tables created in the same change, `txn: false` for a unit that runs outside a transaction, or `mode:` with a `TransactionMode`.

### 6. Add the rule's markdown file

Create `src/rules/docs/pgmXXX.md`. This one file is the rule's module doc, the body that `--explain PGMXXX` prints verbatim, and the body of the rule's section in `docs/rules.md`, so it is written once and rendered three ways. Look at existing files for the shape: an opening paragraph on what is detected and why it matters, `**Example**` and `**Fix**` labels with fenced SQL, then notes and cross-references.

The file has to satisfy rustdoc, a terminal and Jekyll at once, so `src/rules/rule_docs_tests.rs` enforces these rules on every rule:

- body only: no title line and no `#` headings (the title comes from `DESCRIPTION`)
- every code fence carries a language tag (` ```sql `, ` ```text `, ` ```xml `). An untagged fence, or a line indented four spaces outside a fence, is a Rust doctest to rustdoc and `cargo test` would try to compile it
- no Jekyll, Liquid or kramdown syntax (`{:`, `{{`, `{%`)
- cross-references use the absolute docs URL, `[PGM004](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm004)`, never a bare `#pgm004` anchor, so they resolve in the terminal, in GitHub comments and in rustdoc
- the file ends with exactly one newline

The SQL examples are linted too. `src/rules/rule_doc_examples_tests.rs` runs every `sql` block through the rules, with the default rule set plus the documented rule, and goes by the label that opens the paragraph above the block:

- `**Example**`: the rule must report it. Comment lines such as `-- V001` and `-- V002` split the block into migrations, the last one the changed migration and the earlier ones history.
- `**Fix**`: the rule must not report it, and no rule may report it at MAJOR or above. A block that directly follows another one is the next migration of the same fix.
- `**Still reported**`: for a mitigation the rule cannot see. The rule must report it, and the block carries the `-- pgm-lint:suppress` comment that acknowledges the finding.

A migration that has to run outside a transaction says `outside a transaction` in its label or in its first comment line, and is then linted as `transaction_mode = "one_statement_at_a_time"`, and so is one whose label names that setting. A label that names only `transaction_mode = "one_query_per_file"` gets its migrations linted as one query per file. A migration that names no mode is linted in a transaction of the migration tool, where PGM003 reports the most, and its own rule has to judge it the same under the default mode, `one_query_per_file`; when the two differ, the label names the mode (`transaction_mode = "one_transaction_per_file"`). The schema an example runs against, when the doc does not show it, goes into `SCHEMAS_BEFORE` in the test file. A fix that keeps a finding of another rule needs an entry in `FINDINGS_A_FIX_KEEPS` that says why, and a fenced block that is not SQL an entry in `BLOCKS_NOT_LINTED`.

### 7. Update the rule count and family range

The rule count and the family ranges are written by hand in a few places. Bump the count in `README.md` (it appears twice) and `docs/index.md`. If the new ID extends its family's range, update the range in `README.md` and `docs/rules.md.j2`. `docs/rules.md` fills in its count from `{{ rule_count }}`, so the template's count needs no change.

### 8. Run tests and review snapshots

```bash
cargo test --features docgen
```

New insta snapshots will be created automatically. Review them with `cargo insta review` or inspect the files in `src/rules/snapshots/`. The docgen `rules_md` snapshot changes too.

After accepting snapshots, sync the generated docs:

```bash
make docs-sync
```

This updates `docs/rules.md` from the docgen snapshot. Commit both the snapshot and the generated docs.

## Key APIs

### LintContext

Provided to every rule's `check()` function:

| Field | Type | Purpose |
|-------|------|---------|
| `catalog_before` | `&Catalog` | State before the current unit was applied |
| `catalog_after` | `&Catalog` | State after the current unit was applied |
| `tables_created_in_change` | `&HashSet<RelationName>` | Tables created by the changed units so far |
| `transaction_mode` | `TransactionMode` | How the unit's statements reach PostgreSQL: `OneTransactionPerFile`, `OneStatementAtATime` or `OneQueryPerFile` |
| `file` | `&Path` | The source file being linted |

**Helper methods**:

- `ctx.table_before_unit(index, key)`: the table a name means just before the statement at `index` of the unit's statements: `TableBeforeUnit::InHistory(&TableState)`, `Unseen`, `CreatedInChange` or `NoTable`. `.is_existing()` is true for `InHistory` and `Unseen`. Use it for locking/performance rules where brand-new tables are exempt. It follows a table the file renamed earlier, so after `ALTER TABLE orders RENAME TO purchases` a statement on `purchases` is on the existing table. Don't look a statement's table up in `catalog_before` or `tables_created_in_change` by its name yourself. `catalog_before` has the table under its old name.
- `ctx.table_before_unit_matches_scope(index, key, scope)`: the same question against a `TableScope`:
  - `TableScope::ExcludeCreatedInChange`: same as `table_before_unit(index, key).is_existing()`
  - `TableScope::AnyPreExisting`: the table was in `catalog_before`, also when an earlier changed file created it
- `ctx.transaction_windows(statements)`: the unit's statements grouped by the transaction PostgreSQL runs them in, using `transaction_mode`. See [`transaction_window`](#transaction_window) under Shared helpers.

### Names

- Relation names in the IR that rules receive are `ResolvedName`s. `name.relation()` is the `&RelationName` catalog key, and `name.display_name()` is the text for messages: the bare name when the schema came from `default_schema`, `schema.name` when the SQL wrote one.
- `RelationName { schema, name }` has no `Display` impl, so a catalog key can't end up in a message. Use `display_name()`, or `TableState::display_name` for a table from the catalog.

### Catalog / TableState

The catalog is only as good as replay. [design/replay.md](design/replay.md) says what replay models and lists what it does not follow. Read the list before a new rule trusts the catalog, and update it when you change replay. [design/github-review-comments.md](design/github-review-comments.md) does the same for the pull request comments of `github-review`.

`Catalog` query methods:

- `catalog.has_table(key)` / `catalog.get_table(key)` — look up a table by its `&RelationName` key
- `catalog.get_index(key)` — look up an index by its `&RelationName` key, in that key's schema only
- `catalog.table_for_index(key)` — find which table owns an index, looked up the same way

`TableState` query methods:

- `table.get_column(name)` — look up a column by name
- `table.has_indexed_fk_column(fk_columns)` — true if any usable index contains at least one FK column, in any position (PGM501)
- `table.has_unique_not_null()` — detect UNIQUE NOT NULL substitute for PK (PGM503 reports it, PGM502 skips such a table)
- `table.constraints_involving_column(name)` — find constraints that reference a column
- `table.indexes_involving_column(name)` — find indexes that reference a column

### Finding construction

Build the message with `finding_message!` (`src/message.rs`). It takes a template literal and named arguments, and the build checks that every placeholder has an argument.

```rust
let message = finding_message!(
    "DROP TABLE '{table}' removes an existing table.",
    table = drop.name.display_name()
);
```

A backtick in a template is syntax. It marks code the linter wrote, and a review comment shows that part as code.

```rust
finding_message!(
    "`DROP TABLE` '{table}' `{option}` removes an existing table.",
    table = drop.name.display_name(),
    option = code!("CASCADE")
)
```

- For a backtick in the message itself, write two.
- A placeholder inside backticks takes a `Code`. Make one with `code!("...")`, which takes a string literal.
- A name from a migration is never a `Code`, so it doesn't compile inside backticks. Leave it outside, in quotes.

What to mark:

- SQL keywords and statements the message names, such as `CONCURRENTLY` or `ADD CONSTRAINT ... NOT VALID`.
- Config keys, values and flags, tool annotations and suppression comments.
- Types and PG settings the linter names, such as `bigint`, `char(n)`, `serial`, `TimeZone` or `lc_monetary`.
- A keyword phrase with a name in the middle gets one span on each side of the name. A span never crosses a name.

What to leave as text:

- Anything from the migration, type names included.
- Tool names and lock mode names.
- Fixed text the message already puts in quotes.

`src/rules/messages_as_markdown_tests.rs` and the snapshot of the `all-rules` comments in `tests/github_review.rs` show messages as a review comment shows them. A test in the first file reads every `finding_message!` template in the rule code under `src/rules/`. It fails when one with a backtick has no line in either snapshot that holds the template's text. It also fails on a template it can't read, such as a raw string. It finds a template by its text, so a second test fails when one such template's text sits inside another template. Write shared text once and pass it through a placeholder. A template without a backtick needs no case.

The test can't tell two templates apart when they render the same text. A new ``"`DISABLE TRIGGER {scope}` on table '{table}' {detail}"`` with a `Code` for `scope` passes on the line that `` `DISABLE TRIGGER ALL` `` already has. Add a case for such a template yourself.

Rules have two options for creating findings:

```rust
// Option A: Using the make_finding convenience method (uses rule's default severity)
rule.make_finding(message, ctx.file, &stmt.span)

// Option B: Direct construction (for per-finding severity overrides)
Finding::new(rule.id(), Severity::Info, message, ctx.file, &stmt.span)
```

## Shared helpers

### `alter_table_check::check_alter_actions`

For rules that inspect ALTER TABLE actions on existing tables. PGM004, PGM005, PGM007–PGM009, PGM013–PGM015 and PGM019 call it directly. PGM010 and PGM011 call it through `drop_column_check::check_drop_column_constraints`, which passes on only `DROP COLUMN` actions, along with the table's state in `catalog_before`. It handles the boilerplate of iterating statements, filtering to `AlterTable`, checking table scope, and iterating actions:

```rust
pub fn check_alter_actions<F>(
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
    scope: TableScope,
    check_action: F,
) -> Vec<Finding>
where
    F: FnMut(&AlterTable, &AlterTableAction, &Located<IrNode>, &LintContext<'_>) -> Vec<Finding>,
```

### `drop_column_check::check_drop_column_constraints`

For rules that report what `ALTER TABLE ... DROP COLUMN` silently removes along with the column (PGM010 and PGM011). It calls `check` for each `DROP COLUMN` on a table in `catalog_before` (`TableScope::AnyPreExisting`), with the dropped column's name and the table's state before the unit:

```rust
pub fn check_drop_column_constraints<F>(
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
    check: F,
) -> Vec<Finding>
where
    F: FnMut(&str, &AlterTable, &TableState, &Located<IrNode>, &LintContext<'_>) -> Vec<Finding>,
```

### `column_type_check::check_column_types`

For rules that flag specific column types across `CREATE TABLE`, `ADD COLUMN`, and `ALTER COLUMN TYPE` (PGM101–PGM104, PGM106, PGM108 and PGM109):

```rust
pub fn check_column_types(
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
    rule: impl Rule,
    predicate: impl Fn(&TypeName) -> bool,
    message_fn: impl Fn(&str, &ResolvedName, &TypeName) -> String,
) -> Vec<Finding>
```

### `existing_table_check::tables_with_foreign_key_to`

PGM201 and PGM203 report `CASCADE` at a higher severity than the plain statement, so they build their findings themselves: a finding is emitted when `ctx.table_before_unit(index, key).is_existing()` holds, and the one without `CASCADE` carries the table as its dedup key, so the rule reports each table at most once per unit. For the dependencies their `CASCADE` message lists they share `tables_with_foreign_key_to`. It returns the sorted display names of the other tables in the catalog with a foreign key that references the table directly:

```rust
pub fn tables_with_foreign_key_to(catalog: &Catalog, table: &RelationName) -> Vec<String>
```

### `using_index`

For rules that look at `ALTER TABLE ... ADD PRIMARY KEY USING INDEX` or `ADD UNIQUE USING INDEX` (PGM016, PGM017 and PGM107):

- `at.using_index_constraints()`: the index name of each `USING INDEX` constraint in an `AlterTable`, in statement order
- `has_using_index(node)`: true for an `ALTER TABLE` with a `USING INDEX` constraint
- `UsingIndex::in_catalog(catalog, table, index_name)`: what the index name refers to in the altered table's schema, `OfTable { index, table }` or `Missing`. An index of another table in that schema comes back as `OfTable`, as if PostgreSQL accepted the statement

PostgreSQL looks the index up when the statement runs, and attaching it renames it to the constraint's name, so judge each statement against the catalog just before it. `replay::map_with_state_before_if_needed` replays the unit's earlier statements on a copy of `catalog_before`, and only when some statement passes the filter:

```rust
map_with_state_before_if_needed(ctx.catalog_before, statements, has_using_index, |state, stmt| {
    // UsingIndex::in_catalog(state, at.name.relation(), index_name)
})
```

### Statements PostgreSQL rejects

Replay leaves out a statement the catalog shows PostgreSQL rejects: a `USING INDEX` of another table's index, a rename onto a taken name, `DROP INDEX` of the index behind a PRIMARY KEY, UNIQUE or EXCLUDE constraint, and `CREATE INDEX` onto a name a relation in the schema already has (for which it prints a warning on stderr). A later statement and `catalog_after` therefore see the schema PostgreSQL leaves. The exception is `DROP INDEX a, b` naming a constraint's index: PostgreSQL drops none of them, but replay still drops the plain ones (#266). No rule reports the rejection itself, and no rule skips such a statement: each reports it as it would a statement PostgreSQL accepts. A rule that reads the catalog sees what replay left: PGM508 does not fire on a `CREATE INDEX` onto a taken name, and PGM501 does not count a `DROP INDEX` of a constraint's index as a lost index.

### `transaction_window`

For rules about what one transaction does at once, such as the locks it holds until it ends, or about whether a statement runs inside a transaction block, where `CONCURRENTLY` fails. `ctx.transaction_windows(statements)` splits the unit into `TransactionWindow`s, in statement order:

- `TransactionWindowKind::Autocommit`: one SQL statement outside a transaction block. The nodes a statement is split into (`DROP TABLE a, b`) share its span and its window.
- `TransactionWindowKind::BeginBlock`: from a `BEGIN` or `START TRANSACTION` in the file through the `COMMIT` or `ROLLBACK` that ends it, or to the end of the unit when nothing does.
- `TransactionWindowKind::ToolTransaction`: a transaction the migration tool runs the unit in under `TransactionMode::OneTransactionPerFile` (`transaction_mode = "one_transaction_per_file"`, or a Liquibase changeset without `runInTransaction="false"`), from the first statement, or from the statement after a `COMMIT` or `ROLLBACK` in the file, to the next `COMMIT` or `ROLLBACK` or the end of the unit. In that mode every window is one, as no statement runs outside a transaction: after the file's `COMMIT`, golang-migrate's default mode, which sends the file as one query, runs the rest as a new implicit transaction (`verify/lock-tests/tests/pgm003_concurrently_after_commit.rs`), and JDBC runners with autocommit off (Flyway, Liquibase) send a fresh `BEGIN` before the next statement (not measured). A `BEGIN` in the file does nothing there, and a `COMMIT` as the last statement opens no window. A runner like `psql --single-transaction` runs the statements after the file's `COMMIT` one transaction each instead; the windows still hold them in one.
- `TransactionWindowKind::ImplicitTransaction`: the implicit transaction block PostgreSQL runs a query of two or more statements in, under `TransactionMode::OneQueryPerFile` (`transaction_mode = "one_query_per_file"`, the default; `verify/lock-tests/tests/migration_file_transaction_modes.rs`). It starts and ends where a tool transaction would. A unit of one SQL statement gets the windows of `OneStatementAtATime` instead.

Every statement, `TransactionControl` nodes included, is in exactly one window. As in PostgreSQL, a `BEGIN` inside a transaction stays in the open window and does nothing, and a `COMMIT` or `ROLLBACK` outside one does nothing and is an autocommit window of its own. `COMMIT AND CHAIN` arrives as `Commit` then `Begin` with the same span, so it ends one window and opens the next. A known limitation: `PREPARE TRANSACTION` ends the transaction block in PostgreSQL, but the IR keeps it `Ignored`, so its window continues past it.

```rust
let windows = ctx.transaction_windows(statements);
for window in &windows {
    // window.kind(), window.statement_range(), window.statements_in(statements)
}
for (index, stmt) in statements.iter().enumerate() {
    if windows.window_of(index).is_some_and(|w| w.is_transaction_block()) {
        // `stmt` runs inside a transaction block
    }
}
```

Look a statement up by its index, not its span: the two nodes of `COMMIT AND CHAIN` share a span but not a window. The windows are built on each call, in one pass, and not cached on the context, so a test can reuse one `lint_ctx!` context for several statement lists. Because `located` puts every node at the same span, a test that needs separate autocommit statements builds them with `located_at` on distinct lines, or parses SQL. They are not for deciding whether a table is new to the change; `ctx.is_existing_table` and `tables_created_in_change` do that.

### `partition_parent_lock`

For rules about the ACCESS EXCLUSIVE lock that `DROP TABLE` of a partition and `CREATE TABLE ... PARTITION OF` take on the partition's parent (PGM024). A plain `ALTER TABLE ... DETACH PARTITION` locks its parent too, but PGM004 reports that and this helper does not return it. `ParentLocks::of_unit(statements)` notes the children the unit detaches, since dropping one of those locks no parent. `taken_by(node, ctx)` then gives the `ParentLock` a statement takes, or `None`: `statement` (`DropPartition` or `CreatePartitionOf`), the `child` it drops or creates, and the `parent` (`LockedParent { key, display_name }`). A parent counts only when it is in `catalog_before`, not created in the change (`ctx.is_existing_table`) and not dropped by the unit:

```rust
let parent_locks = ParentLocks::of_unit(statements);
for stmt in statements {
    if let Some(lock) = parent_locks.taken_by(&stmt.node, ctx) {
        // lock.statement, lock.child.display_name(), lock.parent.key, lock.parent.display_name
    }
}
```

### Lookup tables

`fn_volatility::lookup(name)` gives a built-in function's volatility (PGM006), and `reserved_keywords::is_reserved(name)` says whether a lowercase name is a reserved keyword (PGM509). Both files are generated from PostgreSQL by scripts under `verify/`; do not edit them by hand.

## Testing patterns

### CatalogBuilder

Fluent API for building catalog state in tests:

```rust
let catalog = CatalogBuilder::new()
    .table("orders", |t| {
        t.column("id", "int", false)
         .column("status", "text", true)
         .index("idx_status", &["status"], false)
         .pk(&["id"])
         .fk("fk_customer", &["customer_id"], "customers", &["id"])
         .unique("uq_email", &["email"]);
    })
    .build();
```

Methods of the table builder the closure receives:

- columns: `column()`, `column_with_default()`
- indexes: `index()`, `index_with_method()` (an access method such as `"gin"`), `only_index()` (`ON ONLY`), `partial_index()` (with a `WHERE` clause), `expression_index()` (entries prefixed `"expr:"` are expressions)
- constraints: `pk()` (named `{table}_pkey`), `named_pk()`, `fk()`, `unique()`, `check_constraint()`, `exclude_constraint()`. An unnamed CHECK or EXCLUDE constraint gets the name PostgreSQL would generate. None of them adds a backing index
- table state: `partitioned_by()`, `partition_of()`, `display_name()`

To inspect a catalog in a test, use the `CatalogAssertions` trait from the same file: `table()`, `assert_table()`, `assert_no_table()`, `assert_partition_children()`, `assert_index_owner()`, `assert_index_unregistered()` and `assert_same_state_as()`. Each panics with what the catalog actually holds.

Table names, including `fk()`'s referenced table, are written `"orders"` (meaning `public.orders`) or `"audit.orders"`. `lint_ctx!` takes tables created in the same change in that written form, e.g. `lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["orders", "audit.orders"]);`. When a test needs a `RelationName` itself, `rel("orders")` and `rel_in("audit", "orders")` from `src/catalog/builder.rs` build it.

### test_helpers

- `lint_ctx!(ctx, &before, &after, "migrations/002.sql")`: the form rules use. Binds `ctx` through `make_ctx` and owns the file path and `created` set for you; append `created: ["orders"]` to fill the `created` set, `txn: false` for a unit that runs outside a transaction (`TransactionMode::OneStatementAtATime`; `txn: true` is `OneTransactionPerFile`, which the macro also uses when no mode is given), or `mode: TransactionMode::OneQueryPerFile` to name the mode itself. The macro does not follow the config default, `OneQueryPerFile`: nodes built with `located` share one span, so under it any number of them count as one statement, outside a transaction block. A test of that mode builds its statements through the parser. Both go through `make_ctx_with_mode`
- `make_ctx(before, after, file, created)`: build a `LintContext` for a unit the migration tool runs in a transaction (`TransactionMode::OneTransactionPerFile`), with the `created` set given
- `make_ctx_with_mode(before, after, file, created, transaction_mode)`: the same with an explicit `TransactionMode`
- `located(node)` — take a parser-form `IrNode<QualifiedName>`, resolve its names against `public` as the pipeline would, and wrap it in a `Located` with a dummy span at line 1
- `located_at(node, line)`: same as `located`, with the span at `line`, for tests whose findings depend on statement lines
- `normalized(statements)`: resolve a `Vec` of statements against `public`, either parser output such as `parse_sql(sql)` or statements `located` already resolved
- `catalog_from_sql(sql)`: the catalog the pipeline builds from `sql`, parsed, resolved against `public` and replayed into an empty catalog

### Insta snapshots

Most rule tests use `insta::assert_yaml_snapshot!()` for findings. Snapshots live in `src/rules/snapshots/`. When adding tests:

1. Write the test with `insta::assert_yaml_snapshot!(findings);`
2. Run `cargo test` — it will fail and create a `.snap.new` file
3. Run `cargo insta review` to accept or reject
4. Commit the `.snap` files

## Rule ID conventions

Rule IDs follow the pattern `PGM<family><number>`:

| Range | Family | Purpose |
|-------|--------|---------|
| 0xx | Unsafe DDL | Locking, table rewrites, silent side effects |
| 1xx | Type anti-patterns | PostgreSQL "Don't Do This" column types |
| 2xx | Destructive | Data loss operations (DROP TABLE, etc.) |
| 3xx | DML in migrations | UPDATE/DELETE in migration files |
| 4xx | Idempotency | Missing IF EXISTS / IF NOT EXISTS |
| 5xx | Schema design | Schema quality & informational |
| 9xx | Meta-behavior | What the linter could not read or check |

All variants live in a single flat `RuleId` enum (no per-family sub-enums). Gaps within a family are intentional. Do not reuse retired IDs.

**Proposed rules** use 4-digit IDs (e.g., PGM1403). When promoted to stable, they become 3-digit, typically keeping the same last three digits (e.g., PGM1403 → PGM403).

## Generated documentation (`docs/rules.md`)

`docs/rules.md` is **generated** — do not edit it by hand. It is produced from three sources:

1. **Rule metadata** — `DESCRIPTION` and `default_severity()` from each rule in `src/rules/`
2. **Rule markdown** — `src/rules/docs/pgmXXX.md`, read through `Rule::explain()` (one per rule)
3. **Template** — `docs/rules.md.j2` (minijinja template for the overall page structure)

The generation is feature-gated behind `--features docgen` (using the `minijinja` crate) and verified by an insta snapshot test.

### Workflow

```bash
# 1. Change rule code, examples, or template
# 2. Run tests — the docgen snapshot will fail if output changed
cargo test --features docgen

# 3. Review and accept the snapshot diff
cargo insta review

# 4. Sync snapshot → docs/rules.md
make docs-sync

# 5. Commit the snapshot + docs/rules.md together
```

### What triggers a snapshot failure

- Changing a rule's `DESCRIPTION` or `default_severity()`
- Editing any `src/rules/docs/pgmXXX.md` file
- Adding or removing a rule
- Changing `docs/rules.md.j2`

### File layout

| Path | Purpose |
|------|---------|
| `src/rules/docs/pgmXXX.md` | Per-rule content; also the module doc and the `--explain` body |
| `docs/rules.md.j2` | Page template |
| `src/docgen.rs` | Build context + render + snapshot test |
| `src/snapshots/…rules_md.snap` | Accepted snapshot (source of truth) |
| `docs/rules.md` | Generated output (synced from snapshot) |

## Conventions

- Rules must be `Send + Sync` (to support future parallel execution).
- No `unwrap()` or `expect()` in library code — use proper error handling.
- All public functions require doc comments.
- CI fails on a `cargo doc` warning, such as a doc link to something that doesn't exist. `make doc-check` runs the same check locally, and `make test` ends with it.
- The `EXPLAIN` markdown must follow the contract in step 6, which `src/rules/rule_docs_tests.rs` checks for every rule.
- Index column order must be preserved (affects PGM508's prefix-based redundant-index detection via `Overlap::between`).
- Down migrations (name ends in `.down.sql`, any letter case) are dropped by the SQL loader, so rules never see one. A `_down.sql` file is a forward migration.
- Error paths: a statement that fails to parse becomes `IrNode::Unparseable` with its `parse_error` set, and the statements around it are parsed as usual. Replay skips it, PGM902 reports it in a changed file, and a file that is only replayed gets a stderr warning (`MigrationUnit::parse_failure_warning`). So does a changed file when PGM902 is disabled (`parse_failure_warning_of_a_changed_unit`). No other rule sees what it says.
