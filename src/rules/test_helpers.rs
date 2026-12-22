//! Shared test helpers for rule unit tests.

use crate::catalog::builder::TEST_DEFAULT_SCHEMA;
use crate::catalog::{Catalog, TablesBeforeUnit};
use crate::input::{MigrationUnit, TransactionMode};
use crate::names::RelationName;
use crate::normalize::{SessionNames, resolve_node};
use crate::parser::ir::*;
use crate::pipeline::LintPipeline;
use crate::rules::{Finding, LintContext, RuleId};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Build a `LintContext` for a unit the migration tool runs in a transaction
/// ([`TransactionMode::OneTransactionPerFile`]).
///
/// The mode is not [`TransactionMode::DEFAULT_FOR_PLAIN_SQL`]: nodes built
/// with [`located`] share one span, so under `OneQueryPerFile` any number of
/// them count as one statement, outside a transaction block.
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
        tables_before_unit: TablesBeforeUnit::unchanged(),
        named_like_temporary_tables_of_unit: HashSet::new(),
        transaction_mode: TransactionMode::OneTransactionPerFile,
        transaction_opt_out: crate::input::TransactionOptOut::ConfigSetting,
        file,
        rest_of_file: None,
    }
}

/// Build a `LintContext` with an explicit transaction mode.
pub fn make_ctx_with_mode<'a>(
    before: &'a Catalog,
    after: &'a Catalog,
    file: &'a Path,
    created: &'a HashSet<RelationName>,
    transaction_mode: TransactionMode,
) -> LintContext<'a> {
    LintContext {
        catalog_before: before,
        catalog_after: after,
        tables_created_in_change: created,
        tables_before_unit: TablesBeforeUnit::unchanged(),
        named_like_temporary_tables_of_unit: HashSet::new(),
        transaction_mode,
        transaction_opt_out: crate::input::TransactionOptOut::ConfigSetting,
        file,
        rest_of_file: None,
    }
}

/// Create a [`LintContext`], reducing the 3-line `file` + `created` +
/// `make_ctx` boilerplate to a single invocation. Without `txn:` or `mode:`
/// the unit runs in a transaction of the migration tool, as [`make_ctx`]
/// says.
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
/// // With a boolean: `txn: true` is `TransactionMode::OneTransactionPerFile`,
/// // `txn: false` is `TransactionMode::OneStatementAtATime`.
/// lint_ctx!(ctx, &before, &after, "migrations/001.sql", txn: false);
///
/// // With an explicit transaction mode:
/// lint_ctx!(ctx, &before, &after, "migrations/001.sql", mode: TransactionMode::OneQueryPerFile);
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
        $crate::rules::test_helpers::lint_ctx!(
            $ctx, $before, $after, $file,
            mode: $crate::input::TransactionMode::from_run_in_transaction($txn)
        );
    };
    ($ctx:ident, $before:expr, $after:expr, $file:expr, mode: $mode:expr) => {
        let __lint_file = ::std::path::PathBuf::from($file);
        let __lint_created = ::std::collections::HashSet::<$crate::names::RelationName>::new();
        let $ctx = $crate::rules::test_helpers::make_ctx_with_mode(
            $before, $after, &__lint_file, &__lint_created, $mode,
        );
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
        changelog_file: None,
        transaction_mode: TransactionMode::OneTransactionPerFile,
        transaction_opt_out: crate::input::TransactionOptOut::ConfigSetting,
    };
    let mut replayed = catalog.clone();
    crate::catalog::replay::apply_statements(&mut replayed, &unit);
    replayed
}

/// A changed migration handed to [`findings_per_changed_migration`].
pub struct ChangedMigration<'a> {
    /// The migration's SQL.
    pub sql: &'a str,
    /// How the migration tool sends it to PostgreSQL.
    pub transaction_mode: TransactionMode,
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
    let unit = |number: usize, sql: &str, transaction_mode: TransactionMode| MigrationUnit {
        id: format!("{number:03}"),
        statements: normalized(crate::parser::pg_query::parse_sql(sql)),
        source_file: PathBuf::from(format!("migrations/{number:03}.sql")),
        source_line_offset: 1,
        changelog_file: None,
        transaction_mode,
        transaction_opt_out: crate::input::TransactionOptOut::ConfigSetting,
    };
    let mut pipeline = LintPipeline::new();
    for (index, sql) in history.iter().enumerate() {
        pipeline.replay(&unit(
            index + 1,
            sql,
            TransactionMode::OneTransactionPerFile,
        ));
    }
    changes
        .iter()
        .enumerate()
        .map(|(index, change)| {
            let number = history.len() + index + 1;
            pipeline.lint(
                &unit(number, change.sql, change.transaction_mode),
                &[],
                rules,
            )
        })
        .collect()
}

/// The findings of `rule` for a changed migration `change`, run in a
/// transaction of the migration tool, on top of the unchanged migration
/// `history`; see [`findings_per_changed_migration`]. A tool transaction is
/// the mode in which PGM003 reports the most.
pub fn findings_for_change(rule: RuleId, history: &str, change: &str) -> Vec<Finding> {
    let change = ChangedMigration {
        sql: change,
        transaction_mode: TransactionMode::OneTransactionPerFile,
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
        .map(|finding| finding.message.as_str().to_string())
        .collect()
}

/// The messages of `rule` for each of `changesets`, in order: each is the SQL
/// of one unit of the changelog `changelog.xml`, and all are linted.
pub fn messages_per_changeset(rule: RuleId, changesets: &[&str]) -> Vec<Vec<String>> {
    let in_one_changelog: Vec<(&str, &str)> = changesets
        .iter()
        .map(|sql| ("changelog.xml", *sql))
        .collect();
    messages_per_unit(rule, &in_one_changelog)
}

/// The messages of `rule` for each of `units`, in order: each is the source
/// file and the SQL of one unit, and all are linted with the units after
/// them as the rest of the history.
pub fn messages_per_unit(rule: RuleId, units: &[(&str, &str)]) -> Vec<Vec<String>> {
    let units = units_of(units);
    let mut pipeline = LintPipeline::new();
    units
        .iter()
        .enumerate()
        .map(|(index, unit)| {
            pipeline
                .lint(unit, &units[index + 1..], &[rule])
                .into_iter()
                .map(|finding| finding.message.as_str().to_string())
                .collect()
        })
        .collect()
}

/// One unit for each source file and SQL of `units`, parsed and resolved
/// with `public` as the default schema.
pub fn units_of(units: &[(&str, &str)]) -> Vec<MigrationUnit> {
    units
        .iter()
        .enumerate()
        .map(|(index, (source_file, sql))| MigrationUnit {
            id: format!("{source_file}::{index}"),
            statements: normalized(crate::parser::pg_query::parse_sql(sql)),
            source_file: PathBuf::from(source_file),
            source_line_offset: 1,
            changelog_file: None,
            transaction_mode: TransactionMode::OneTransactionPerFile,
            transaction_opt_out: crate::input::TransactionOptOut::ConfigSetting,
        })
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
