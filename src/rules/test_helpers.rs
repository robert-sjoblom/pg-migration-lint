//! Shared test helpers for rule unit tests.

use crate::catalog::Catalog;
use crate::catalog::builder::TEST_DEFAULT_SCHEMA;
use crate::input::MigrationUnit;
use crate::names::RelationName;
use crate::normalize::{SessionNames, resolve_node};
use crate::parser::ir::*;
use crate::pipeline::LintPipeline;
use crate::rules::{Finding, LintContext, RuleId};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Build a `LintContext` with default settings (in transaction, not a down
/// migration, PGM027 enabled).
pub fn make_ctx<'a>(
    before: &'a Catalog,
    after: &'a Catalog,
    file: &'a Path,
    created: &'a HashSet<RelationName>,
) -> LintContext<'a> {
    LintContext {
        catalog_before: before,
        catalog_after: after,
        tables_created_in_change: created,
        run_in_transaction: true,
        is_down: false,
        pgm027_enabled: true,
        file,
    }
}

/// Build a `LintContext` with an explicit `run_in_transaction` flag.
pub fn make_ctx_with_txn<'a>(
    before: &'a Catalog,
    after: &'a Catalog,
    file: &'a Path,
    created: &'a HashSet<RelationName>,
    run_in_transaction: bool,
) -> LintContext<'a> {
    LintContext {
        catalog_before: before,
        catalog_after: after,
        tables_created_in_change: created,
        run_in_transaction,
        is_down: false,
        pgm027_enabled: true,
        file,
    }
}

/// Create a [`LintContext`] with default settings, reducing the 3-line
/// `file` + `created` + `make_ctx` boilerplate to a single invocation.
///
/// The macro creates hygienic bindings for `PathBuf` and `HashSet` that live
/// in the caller's scope (satisfying the borrow lifetimes on `LintContext`).
///
/// ```ignore
/// // Empty created set:
/// lint_ctx!(ctx, &before, &after, "migrations/002.sql");
///
/// // With tables created in the same change, named like `CatalogBuilder`
/// // names them (`"orders"` is `public.orders`):
/// lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["orders"]);
///
/// // With explicit run_in_transaction flag:
/// lint_ctx!(ctx, &before, &after, "migrations/001.sql", txn: false);
///
/// // With PGM027 left out of the rules the unit is linted with:
/// lint_ctx!(ctx, &before, &after, "migrations/001.sql", pgm027_enabled: false);
/// ```
macro_rules! lint_ctx {
    ($ctx:ident, $before:expr, $after:expr, $file:expr) => {
        let __lint_file = ::std::path::PathBuf::from($file);
        let __lint_created = ::std::collections::HashSet::<$crate::names::RelationName>::new();
        let $ctx = $crate::rules::test_helpers::make_ctx(
            $before, $after, &__lint_file, &__lint_created,
        );
    };
    ($ctx:ident, $before:expr, $after:expr, $file:expr, created: [$($table:expr),+ $(,)?]) => {
        let __lint_file = ::std::path::PathBuf::from($file);
        let __lint_created: ::std::collections::HashSet<$crate::names::RelationName> =
            [$($crate::catalog::builder::test_relation($table)),+].into_iter().collect();
        let $ctx = $crate::rules::test_helpers::make_ctx(
            $before, $after, &__lint_file, &__lint_created,
        );
    };
    ($ctx:ident, $before:expr, $after:expr, $file:expr, txn: $txn:expr) => {
        let __lint_file = ::std::path::PathBuf::from($file);
        let __lint_created = ::std::collections::HashSet::<$crate::names::RelationName>::new();
        let $ctx = $crate::rules::test_helpers::make_ctx_with_txn(
            $before, $after, &__lint_file, &__lint_created, $txn,
        );
    };
    ($ctx:ident, $before:expr, $after:expr, $file:expr, pgm027_enabled: $enabled:expr) => {
        let __lint_file = ::std::path::PathBuf::from($file);
        let __lint_created = ::std::collections::HashSet::<$crate::names::RelationName>::new();
        let $ctx = $crate::rules::LintContext {
            pgm027_enabled: $enabled,
            ..$crate::rules::test_helpers::make_ctx($before, $after, &__lint_file, &__lint_created)
        };
    };
}

pub(crate) use lint_ctx;

/// Wrap a parser-form `IrNode` in a `Located` with a dummy span at line 1,
/// resolved with `public` as the default schema, as the pipeline would.
pub fn located(node: IrNode<QualifiedName>) -> Located<IrNode> {
    located_at(node, 1)
}

/// Wrap a parser-form `IrNode` in a `Located` with a dummy span at the given
/// line, resolved with `public` as the default schema, as the pipeline would.
pub fn located_at(node: IrNode<QualifiedName>, line: usize) -> Located<IrNode> {
    Located {
        node: resolve_node(node, TEST_DEFAULT_SCHEMA),
        span: SourceSpan::at(line, line),
    }
}

/// A statement a test hands to [`normalized`]: parser output, which gets
/// resolved, or the output of [`located`], which already is.
pub trait TestStatement {
    /// The statement in resolved form, as the next statement of `session`.
    fn into_resolved(self, session: &mut SessionNames<'_>) -> Located<IrNode>;
}

impl TestStatement for Located<IrNode<QualifiedName>> {
    fn into_resolved(self, session: &mut SessionNames<'_>) -> Located<IrNode> {
        Located {
            node: session.resolve_node(self.node),
            span: self.span,
        }
    }
}

impl TestStatement for Located<IrNode> {
    fn into_resolved(self, _session: &mut SessionNames<'_>) -> Located<IrNode> {
        self
    }
}

/// Run statements through the pipeline's name resolution as one unit, with
/// `public` as the default schema, so unqualified names display without it.
pub fn normalized<S: TestStatement>(statements: Vec<S>) -> Vec<Located<IrNode>> {
    let mut session = SessionNames::new(TEST_DEFAULT_SCHEMA);
    statements
        .into_iter()
        .map(|statement| statement.into_resolved(&mut session))
        .collect()
}

/// Build the catalog the pipeline produces for `sql`: parsed, resolved with
/// `public` as the default schema, then replayed into an empty catalog.
pub fn catalog_from_sql(sql: &str) -> Catalog {
    replayed(
        &Catalog::new(),
        &normalized(crate::parser::pg_query::parse_sql(sql)),
    )
}

/// `catalog` with `statements` replayed on top, as the pipeline replays a
/// unit of them: the `catalog_after` of a unit whose `catalog_before` is
/// `catalog`, which still has the unit's temporary tables.
pub fn replayed(catalog: &Catalog, statements: &[Located<IrNode>]) -> Catalog {
    let unit = MigrationUnit {
        id: "replayed".to_string(),
        statements: statements.to_vec(),
        source_file: PathBuf::new(),
        source_line_offset: 1,
        run_in_transaction: true,
        is_down: false,
    };
    let mut replayed = catalog.clone();
    crate::catalog::replay::apply_statements(&mut replayed, &unit);
    replayed
}

/// A changed migration handed to [`findings_per_changed_migration`].
pub struct ChangedMigration<'a> {
    /// The migration's SQL.
    pub sql: &'a str,
    /// Whether the migration tool runs it in a transaction.
    pub run_in_transaction: bool,
}

/// The findings of `rules` for each of the changed migrations `changes`, in
/// order, on top of the unchanged migrations `history`, as the pipeline
/// lints them: all are parsed, resolved with `public` as the default schema
/// and fed to one [`LintPipeline`], `history` replayed and `changes` linted.
pub fn findings_per_changed_migration(
    rules: &[RuleId],
    history: &[&str],
    changes: &[ChangedMigration<'_>],
) -> Vec<Vec<Finding>> {
    let unit = |number: usize, sql: &str, run_in_transaction: bool| MigrationUnit {
        id: format!("{number:03}"),
        statements: normalized(crate::parser::pg_query::parse_sql(sql)),
        source_file: PathBuf::from(format!("migrations/{number:03}.sql")),
        source_line_offset: 1,
        run_in_transaction,
        is_down: false,
    };
    let mut pipeline = LintPipeline::new();
    for (index, sql) in history.iter().enumerate() {
        pipeline.replay(&unit(index + 1, sql, true));
    }
    changes
        .iter()
        .enumerate()
        .map(|(index, change)| {
            let number = history.len() + index + 1;
            pipeline.lint(&unit(number, change.sql, change.run_in_transaction), rules)
        })
        .collect()
}

/// The findings of `rule` for a changed migration `change` on top of the
/// unchanged migration `history`; see [`findings_per_changed_migration`].
pub fn findings_for_change(rule: RuleId, history: &str, change: &str) -> Vec<Finding> {
    let change = ChangedMigration {
        sql: change,
        run_in_transaction: true,
    };
    findings_per_changed_migration(&[rule], &[history], &[change])
        .into_iter()
        .flatten()
        .collect()
}

/// The messages of [`findings_for_change`], in order.
pub fn messages_for_change(rule: RuleId, history: &str, change: &str) -> Vec<String> {
    findings_for_change(rule, history, change)
        .into_iter()
        .map(|finding| finding.message)
        .collect()
}

/// The fenced blocks of a rule doc as `(text above, language, body)`.
pub fn fenced_blocks(rule_doc: &str) -> Vec<(&str, &str, &str)> {
    let mut parts = rule_doc.split("```");
    let mut blocks = Vec::new();
    while let (Some(text_above), Some(fence)) = (parts.next(), parts.next()) {
        if let Some((language, body)) = fence.split_once('\n') {
            blocks.push((text_above, language, body));
        }
    }
    blocks
}

/// The bodies of the `sql` blocks of a rule doc, in order.
pub fn sql_blocks(rule_doc: &str) -> Vec<&str> {
    fenced_blocks(rule_doc)
        .into_iter()
        .filter(|(_, language, _)| *language == "sql")
        .map(|(_, _, body)| body)
        .collect()
}
