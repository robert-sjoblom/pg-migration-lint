//! Lint pipeline — extracts the shared replay-and-lint loop body.
//!
//! The [`LintPipeline`] struct encapsulates the single-pass replay strategy:
//! catalog state, table-creation tracking, and the replay → lint sequence
//! that was previously duplicated across `main.rs` and integration tests.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::Catalog;
use crate::catalog::replay::{self, ReplayWarning};
use crate::input::MigrationUnit;
use crate::names::RelationName;
use crate::parser::ir::IrNode;
use crate::rules::{Finding, LintContext, RestOfFile, Rule, RuleId};

mod lint_history;

pub use lint_history::{LintRun, LintedFiles, lint_history};

/// Encapsulates the single-pass replay + lint pipeline.
///
/// Callers feed migration units one at a time via [`replay`] (non-changed)
/// or [`lint`] (changed). The pipeline owns the catalog and the
/// `tables_created_in_change` set, handling the replay-track sequence
/// internally. Every unit is a forward migration: the loaders never
/// produce a unit for a down migration (`input::sql::SqlLoader::load`).
///
/// [`replay`]: LintPipeline::replay
/// [`lint`]: LintPipeline::lint
pub struct LintPipeline {
    catalog: Catalog,
    /// A second catalog in the state of `catalog`, for the next linted unit
    /// to use as its `catalog_before` while `catalog` moves on to
    /// `catalog_after`. Copying `catalog` for every linted unit instead
    /// costs the size of the catalog each time, which makes a run that lints
    /// a whole history quadratic in its length.
    ///
    /// [`lint`](LintPipeline::lint) leaves it here, brought up to date with
    /// the unit it linted. [`replay`](LintPipeline::replay) discards it
    /// instead of applying its unit twice, so units that are only replayed
    /// cost what they would without it, and the first unit linted after them
    /// copies `catalog` once.
    catalog_before_next_unit: Option<Catalog>,
    tables_created_in_change: HashSet<RelationName>,
    /// For each migration file ([`MigrationUnit::migration_file`]) of the
    /// history [`lint`](LintPipeline::lint) was given, how many units follow
    /// the file's last unit. Built on the first
    /// call from its `later_units`, so finding the rest of a unit's file
    /// costs one lookup however long the history is, and nothing is scanned
    /// for a file of one unit.
    units_after_last_of_file: HashMap<PathBuf, usize>,
    /// The catalog at the end of each migration file the pipeline is inside
    /// ([`LintContext::catalog_at_end_of_file`]), filled by the first rule
    /// that asks. It is the same for every unit of the file, so the file's
    /// later units read it instead of replaying the rest of the file again,
    /// also when units of other changed files run between them.
    end_of_file_catalogs: HashMap<PathBuf, OnceCell<Catalog>>,
    replay_warnings_not_yet_taken: Vec<ReplayWarningOfFile>,
}

/// A [`ReplayWarning`] with the file its unit was loaded from.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ReplayWarningOfFile {
    source_file: PathBuf,
    warning: ReplayWarning,
}

impl ReplayWarningOfFile {
    /// The `source_file` of the unit the statement is in, as loaded.
    pub(crate) fn source_file(&self) -> &Path {
        &self.source_file
    }

    pub(crate) fn line(&self) -> usize {
        self.warning.line()
    }

    pub(crate) fn message(&self) -> &str {
        self.warning.message()
    }
}

fn with_the_file_of(
    unit: &MigrationUnit,
    warnings: Vec<ReplayWarning>,
) -> impl Iterator<Item = ReplayWarningOfFile> + '_ {
    warnings.into_iter().map(|warning| ReplayWarningOfFile {
        source_file: unit.source_file.clone(),
        warning,
    })
}

impl LintPipeline {
    /// Create a new pipeline with an empty catalog.
    pub fn new() -> Self {
        Self {
            catalog: Catalog::new(),
            catalog_before_next_unit: None,
            tables_created_in_change: HashSet::new(),
            units_after_last_of_file: HashMap::new(),
            end_of_file_catalogs: HashMap::new(),
            replay_warnings_not_yet_taken: Vec::new(),
        }
    }

    /// Replay a unit without linting (for non-changed migration files).
    ///
    /// Applies the unit's statements to the catalog so that subsequent
    /// units see the correct schema state, without the temporary tables the
    /// unit created.
    pub fn replay(&mut self, unit: &MigrationUnit) {
        self.catalog_before_next_unit = None;
        let warnings = replay::apply(&mut self.catalog, unit);
        self.replay_warnings_not_yet_taken
            .extend(with_the_file_of(unit, warnings));
        self.debug_assert_names_of_a_small_catalog_match_its_tables();
    }

    /// The warnings of the units replayed since the last call, by
    /// [`replay`](LintPipeline::replay) or [`lint`](LintPipeline::lint), in
    /// the order of their statements. Each names the file of its own unit,
    /// so it does not matter how many units ran between two calls.
    pub(crate) fn take_replay_warnings(&mut self) -> Vec<ReplayWarningOfFile> {
        std::mem::take(&mut self.replay_warnings_not_yet_taken)
    }

    /// What is wrong with the names the catalog keeps beside its tables, or
    /// `None` when nothing is, which is always
    /// (`Catalog::name_index_drift`). It costs the size of the catalog, so
    /// a driver asks once, when it has given the pipeline the whole
    /// history, and reports an answer as a fault of the linter: generated
    /// names in the findings may then be wrong.
    pub fn name_index_drift(&self) -> Option<String> {
        self.catalog.name_index_drift()
    }

    /// Debug builds check the catalog's names after every unit while the
    /// catalog is small enough for the check to cost nothing next to the
    /// unit. Tests check after every statement, and every build checks once
    /// at the end ([`name_index_drift`](LintPipeline::name_index_drift)).
    fn debug_assert_names_of_a_small_catalog_match_its_tables(&self) {
        const TABLES_OF_A_SMALL_CATALOG: usize = 256;
        if self.catalog.table_count() <= TABLES_OF_A_SMALL_CATALOG {
            self.catalog.debug_assert_name_index_matches_tables();
        }
    }

    /// Lint a changed unit. Returns raw findings (before suppression).
    ///
    /// The unit is replayed as [`replay`](LintPipeline::replay) replays it,
    /// and the tables it creates are added to `tables_created_in_change`, so
    /// later units see both. The rules see the unit's temporary tables in
    /// `catalog_after`; they leave the catalog once the rules have run.
    ///
    /// A name the unit renames a table created in the change to is added to
    /// `tables_created_in_change` after the unit's rules have run. Later
    /// units see the new table under it. The unit's own rules do not find it
    /// in the set: its statements before the rename mean the table that had
    /// the name until then. A rule that asks
    /// [`LintContext::table_before_unit`] gets the answer for each statement
    /// from what the replay of the unit recorded
    /// (`replay::apply_statements_tracing`).
    ///
    /// `later_units` are the units that follow `unit` in the history, changed
    /// or not: every unit of the history after it, the same history on each
    /// call. The rules get those up to the last one from `unit`'s migration
    /// file ([`LintContext::rest_of_file`]), to judge what holds once the file
    /// is done. A unit whose SQL a Liquibase changelog reads from a file of
    /// its own is a unit of that changelog here
    /// ([`MigrationUnit::migration_file`]): the changelog is what a later
    /// changeset is added to, whichever file holds its SQL. They are replayed on a copy of the catalog, and only when a rule
    /// asks. The result is kept for the file's later units, which is correct
    /// only because the pipeline is given every unit of the history in
    /// order, by this method or by [`replay`](LintPipeline::replay): then the
    /// catalog a later unit of the file would build is the kept one. It is
    /// dropped by the first call at or after the file's last unit.
    pub fn lint(
        &mut self,
        unit: &MigrationUnit,
        later_units: &[MigrationUnit],
        rules: &[RuleId],
    ) -> Vec<Finding> {
        let rest_of_file = self.rest_of_file(unit, later_units);
        let files_with_later_units = &self.units_after_last_of_file;
        self.end_of_file_catalogs.retain(|migration_file, _| {
            files_with_later_units
                .get(migration_file)
                .is_some_and(|after_last| *after_last < later_units.len())
        });
        let catalog_at_end_of_file: Option<&OnceCell<Catalog>> = if rest_of_file.is_empty() {
            None
        } else {
            Some(
                self.end_of_file_catalogs
                    .entry(unit.migration_file().to_path_buf())
                    .or_default(),
            )
        };

        let mut catalog_before = self
            .catalog_before_next_unit
            .take()
            .unwrap_or_else(|| self.catalog.clone());
        let (tables_before_unit, warnings) = replay::apply_statements_tracing(
            &mut self.catalog,
            unit,
            &self.tables_created_in_change,
        );
        self.replay_warnings_not_yet_taken
            .extend(with_the_file_of(unit, warnings));
        #[cfg(test)]
        tables_before_unit.assert_agrees_with_replay(&catalog_before, &unit.statements);
        self.tables_created_in_change
            .extend(tables_created_by(unit, &catalog_before).cloned());

        let ctx = LintContext {
            catalog_before: &catalog_before,
            catalog_after: &self.catalog,
            tables_created_in_change: &self.tables_created_in_change,
            tables_before_unit,
            named_like_temporary_tables_of_unit: names_shared_with_temporary_tables_of(unit),
            transaction_mode: unit.transaction_mode,
            transaction_opt_out: unit.transaction_opt_out,
            file: &unit.source_file,
            rest_of_file: catalog_at_end_of_file
                .map(|catalog_at_end| RestOfFile::new(rest_of_file, catalog_at_end)),
        };
        let findings = rules
            .iter()
            .flat_map(|rule| rule.check(&unit.statements, &ctx))
            .collect();

        let renamed = names_given_to_created_tables(unit, &self.tables_created_in_change);
        self.tables_created_in_change.extend(renamed);
        replay::end_session(&mut self.catalog);
        replay::apply_without_warnings(&mut catalog_before, unit);
        self.catalog_before_next_unit = Some(catalog_before);
        self.debug_assert_names_of_a_small_catalog_match_its_tables();

        findings
    }

    /// The units of `later_units` up to the last one from `unit`'s migration
    /// file. Empty when none of them is from that file.
    ///
    /// The file's last unit is looked up by how many units follow it, which
    /// the first call counts for every file of `later_units`. A unit whose
    /// file is not counted, or is counted as ending after more units than
    /// `later_units` has, comes from another history, which is counted anew.
    fn rest_of_file<'u>(
        &mut self,
        unit: &MigrationUnit,
        later_units: &'u [MigrationUnit],
    ) -> &'u [MigrationUnit] {
        let units_left = |counted: &HashMap<PathBuf, usize>| {
            counted
                .get(unit.migration_file())
                .and_then(|after_last| later_units.len().checked_sub(*after_last))
        };
        let units_left = units_left(&self.units_after_last_of_file).unwrap_or_else(|| {
            self.units_after_last_of_file = units_after_last_of_each_file(unit, later_units);
            units_left(&self.units_after_last_of_file).unwrap_or_default()
        });
        let rest_of_file = later_units.get(..units_left).unwrap_or_default();
        debug_assert!(
            rest_of_file
                .last()
                .is_none_or(|last| last.migration_file() == unit.migration_file()),
            "the rest of {} ends with a unit of another file: was the pipeline given every unit \
             of the history in order?",
            unit.migration_file().display()
        );
        rest_of_file
    }
}

/// For the migration file of `unit` and of each of `later_units`, the units
/// that follow it in order, how many units follow the file's last unit.
fn units_after_last_of_each_file(
    unit: &MigrationUnit,
    later_units: &[MigrationUnit],
) -> HashMap<PathBuf, usize> {
    let mut after_last = HashMap::new();
    for (units_after, later) in later_units.iter().rev().enumerate() {
        if !after_last.contains_key(later.migration_file()) {
            after_last.insert(later.migration_file().to_path_buf(), units_after);
        }
    }
    after_last
        .entry(unit.migration_file().to_path_buf())
        .or_insert(later_units.len());
    after_last
}

/// The tables `unit` creates, run against `catalog_before`, for
/// `LintContext::table_before_unit` to treat as new. A `CREATE TABLE IF NOT
/// EXISTS` of a table `catalog_before` already holds is a no-op, not a
/// creation, and must not mask rules on later statements, so it is left out.
/// A relation made from a query (`IrNode::CreateTableAs`) is created by the
/// unit too, though it gets no table in the catalog, and is left out on the
/// same condition.
fn tables_created_by<'a>(
    unit: &'a MigrationUnit,
    catalog_before: &'a Catalog,
) -> impl Iterator<Item = &'a RelationName> {
    unit.statements
        .iter()
        .filter_map(move |stmt| match &stmt.node {
            IrNode::CreateTable(ct)
                if !(ct.if_not_exists && catalog_before.has_table(ct.name.relation())) =>
            {
                Some(ct.name.relation())
            }
            IrNode::CreateTableAs {
                name,
                if_not_exists,
                ..
            } if !(*if_not_exists && catalog_before.has_table(name.relation())) => {
                Some(name.relation())
            }
            _ => None,
        })
}

/// The names `unit` renames a table in `created` to, each of which is that
/// new table's name from then on. A rename of a rename target counts too.
fn names_given_to_created_tables(
    unit: &MigrationUnit,
    created: &HashSet<RelationName>,
) -> HashSet<RelationName> {
    let mut given = HashSet::new();
    for stmt in &unit.statements {
        if let IrNode::RenameTable { name, new_name, .. } = &stmt.node
            && (created.contains(name.relation()) || given.contains(name.relation()))
        {
            given.insert(name.relation().in_same_schema(new_name));
        }
    }
    given
}

/// The permanent relations that unqualified table names of `unit` resolve to
/// although the unit creates a temporary table of that name: the name is
/// written before the `CREATE TEMPORARY TABLE` or after the temporary table
/// is dropped, where normalization resolves it into the default schema. For
/// `LintContext::is_unseen_table`, which does not take such a name for a
/// table from before the history.
fn names_shared_with_temporary_tables_of(unit: &MigrationUnit) -> HashSet<RelationName> {
    let temporary_tables: HashSet<&str> = unit
        .statements
        .iter()
        .filter_map(|stmt| match &stmt.node {
            IrNode::CreateTable(ct)
                if ct.name.is_unqualified() && ct.name.relation().is_temporary() =>
            {
                Some(ct.name.name())
            }
            _ => None,
        })
        .collect();
    if temporary_tables.is_empty() {
        return HashSet::new();
    }
    unit.statements
        .iter()
        .flat_map(|stmt| stmt.node.table_names())
        .filter(|name| {
            name.is_unqualified()
                && !name.relation().is_temporary()
                && temporary_tables.contains(name.name())
        })
        .map(|name| name.relation().clone())
        .collect()
}

impl Default for LintPipeline {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::catalog::builder::{CatalogAssertions, TEST_DEFAULT_SCHEMA, test_relation};
    use crate::input::TransactionMode;
    use crate::normalize::resolve_units;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::Severity;

    const CREATE_USERS: &str =
        "CREATE TABLE users (id bigint PRIMARY KEY, email text NOT NULL UNIQUE);";
    const INDEX_USERS_EMAIL: &str = "CREATE INDEX idx_users_email ON users (email);";

    fn unit(file: &str, sql: &str) -> MigrationUnit {
        let parsed = MigrationUnit {
            id: file.to_string(),
            statements: parse_sql(sql),
            source_file: PathBuf::from(file),
            source_line_offset: 1,
            changelog_file: None,
            transaction_mode: TransactionMode::OneTransactionPerFile,
            transaction_opt_out: crate::input::TransactionOptOut::ConfigSetting,
        };
        resolve_units(vec![parsed], TEST_DEFAULT_SCHEMA)
            .pop()
            .expect("one unit in, one unit out")
    }

    fn pipeline_with_users_replayed() -> LintPipeline {
        let mut pipeline = LintPipeline::new();
        pipeline.replay(&unit("V001__create_users.sql", CREATE_USERS));
        pipeline
    }

    fn files_lines_and_messages(warnings: &[ReplayWarningOfFile]) -> Vec<(&str, usize, &str)> {
        warnings
            .iter()
            .map(|warning| {
                (
                    warning.source_file().to_str().expect("UTF-8 path"),
                    warning.line(),
                    warning.message(),
                )
            })
            .collect()
    }

    const USERS_AGAIN_ON_LINE_2: &str =
        "SELECT 1;\nCREATE TABLE IF NOT EXISTS users (id bigint PRIMARY KEY);";
    const USERS_SKIPPED: &str = "CREATE TABLE IF NOT EXISTS `users` skipped: table already \
         exists in catalog. The migration chain may be inconsistent.";
    const USERS_EMAIL_INDEX_SKIPPED: &str = "CREATE INDEX `idx_users_email` skipped: a relation \
         of that name already exists in catalog. The migration chain may be inconsistent.";

    #[test]
    fn replay_warnings_taken_after_several_units_each_name_the_file_of_their_own_unit() {
        let mut pipeline = pipeline_with_users_replayed();
        pipeline.replay(&unit("V002__users_again.sql", USERS_AGAIN_ON_LINE_2));
        pipeline.replay(&unit("V003__index_users_email.sql", INDEX_USERS_EMAIL));
        pipeline.lint(
            &unit("V004__index_users_email_again.sql", INDEX_USERS_EMAIL),
            &[],
            &[],
        );

        assert_eq!(
            files_lines_and_messages(&pipeline.take_replay_warnings()),
            [
                ("V002__users_again.sql", 2, USERS_SKIPPED),
                (
                    "V004__index_users_email_again.sql",
                    1,
                    USERS_EMAIL_INDEX_SKIPPED
                ),
            ]
        );
    }

    #[test]
    fn replay_warnings_are_taken_once() {
        let mut pipeline = pipeline_with_users_replayed();
        pipeline.replay(&unit("V002__users_again.sql", USERS_AGAIN_ON_LINE_2));
        pipeline.take_replay_warnings();

        assert_eq!(pipeline.take_replay_warnings(), []);
    }

    #[test]
    fn a_replayed_history_has_no_name_index_drift() {
        assert_eq!(pipeline_with_users_replayed().name_index_drift(), None);
    }

    #[test]
    fn the_pipeline_reports_a_name_index_that_differs_from_its_tables() {
        let mut pipeline = pipeline_with_users_replayed();

        pipeline.catalog.drift_the_name_index();

        let drift = pipeline.name_index_drift().unwrap_or_default();
        assert_eq!(
            drift.lines().next(),
            Some("the name index differs from the tables")
        );
    }

    fn pipeline_with_users_linted() -> LintPipeline {
        let mut pipeline = LintPipeline::new();
        pipeline.lint(&unit("V001__create_users.sql", CREATE_USERS), &[], &[]);
        pipeline
    }

    fn rule_ids(findings: &[Finding]) -> Vec<RuleId> {
        let mut ids: Vec<RuleId> = findings.iter().map(|finding| finding.rule_id).collect();
        ids.sort();
        ids
    }

    #[test]
    fn linting_a_unit_applies_it_and_records_the_tables_it_creates() {
        let pipeline = pipeline_with_users_linted();

        pipeline.catalog.assert_table("users");
        assert_eq!(
            pipeline.tables_created_in_change,
            HashSet::from([test_relation("users")])
        );
    }

    #[test]
    fn linting_a_unit_keeps_its_effect_for_later_units() {
        let mut pipeline = pipeline_with_users_replayed();

        pipeline.lint(&unit("V002__drop_users.sql", "DROP TABLE users;"), &[], &[]);

        pipeline.catalog.assert_no_table("users");
    }

    #[test]
    fn linting_a_unit_on_a_replayed_table_reports_at_the_rules_default_severity() {
        let findings = pipeline_with_users_replayed().lint(
            &unit("V002__index_users_email.sql", INDEX_USERS_EMAIL),
            &[],
            &[RuleId::Pgm001],
        );

        let [finding] = findings.as_slice() else {
            panic!("expected one PGM001 finding, got {findings:?}");
        };
        assert_eq!(finding.severity, Severity::Critical);
    }

    #[test]
    fn linting_a_unit_treats_tables_created_by_earlier_changed_units_as_new() {
        let findings = pipeline_with_users_linted().lint(
            &unit("V002__index_users_email.sql", INDEX_USERS_EMAIL),
            &[],
            &[RuleId::Pgm001],
        );

        assert_eq!(rule_ids(&findings), []);
    }

    #[test]
    fn linting_a_unit_does_not_count_create_table_if_not_exists_of_an_existing_table_as_new() {
        let mut pipeline = pipeline_with_users_replayed();

        pipeline.lint(
            &unit(
                "V002__create_users_again.sql",
                "CREATE TABLE IF NOT EXISTS users (id bigint PRIMARY KEY);",
            ),
            &[],
            &[],
        );

        assert_eq!(pipeline.tables_created_in_change, HashSet::new());
    }

    #[test]
    fn linting_a_unit_does_not_count_create_table_as_if_not_exists_of_an_existing_table_as_new() {
        let mut pipeline = pipeline_with_users_replayed();

        pipeline.lint(
            &unit(
                "V002__create_users_again.sql",
                "CREATE TABLE IF NOT EXISTS users AS SELECT 1 AS id;
                 CREATE MATERIALIZED VIEW IF NOT EXISTS users AS SELECT 1 AS id;",
            ),
            &[],
            &[],
        );

        assert_eq!(pipeline.tables_created_in_change, HashSet::new());
    }

    #[test]
    fn linting_a_unit_counts_create_table_as_if_not_exists_of_a_name_with_no_table_as_new() {
        let mut pipeline = pipeline_with_users_replayed();

        pipeline.lint(
            &unit(
                "V002__copy_users.sql",
                "CREATE TABLE IF NOT EXISTS users_copy AS SELECT * FROM users;",
            ),
            &[],
            &[],
        );

        assert_eq!(
            pipeline.tables_created_in_change,
            HashSet::from([test_relation("users_copy")])
        );
    }

    #[test]
    fn linting_a_unit_records_the_names_it_renames_tables_created_in_the_change_to() {
        let mut pipeline = pipeline_with_users_replayed();

        pipeline.lint(
            &unit(
                "V002__swap_users.sql",
                "CREATE TABLE users_new (id bigint PRIMARY KEY);
                 ALTER TABLE users RENAME TO users_old;
                 ALTER TABLE users_new RENAME TO users_next;
                 ALTER TABLE users_next RENAME TO users;",
            ),
            &[],
            &[],
        );

        assert_eq!(
            pipeline.tables_created_in_change,
            HashSet::from([
                test_relation("users_new"),
                test_relation("users_next"),
                test_relation("users"),
            ])
        );
    }

    const CUSTOMERS_ORDERS_AND_INVOICES: &str = "
        CREATE TABLE customers (id bigint PRIMARY KEY);
        CREATE TABLE orders (id bigint PRIMARY KEY, customer_id bigint, billed_to bigint);
        CREATE TABLE invoices (id bigint PRIMARY KEY, customer_id bigint);";

    const ADD_ORDERS_CUSTOMER_FK: &str = "ALTER TABLE orders ADD CONSTRAINT fk_orders_customer
        FOREIGN KEY (customer_id) REFERENCES customers (id);";
    const ADD_ORDERS_BILLED_TO_FK: &str = "ALTER TABLE orders ADD CONSTRAINT fk_orders_billed_to
        FOREIGN KEY (billed_to) REFERENCES customers (id);";
    const ADD_INVOICES_CUSTOMER_FK: &str =
        "ALTER TABLE invoices ADD CONSTRAINT fk_invoices_customer
        FOREIGN KEY (customer_id) REFERENCES customers (id);";
    const INDEX_ORDERS_CUSTOMER_ID: &str =
        "CREATE INDEX idx_orders_customer_id ON orders (customer_id);";
    const INDEX_ORDERS_BILLED_TO: &str = "CREATE INDEX idx_orders_billed_to ON orders (billed_to);";

    fn orders_changelog_adding_two_foreign_keys_around_a_unit_of_another_file() -> Vec<MigrationUnit>
    {
        vec![
            unit(
                "orders.xml",
                &format!("CREATE TEMPORARY TABLE scratch (id bigint);\n{ADD_ORDERS_CUSTOMER_FK}"),
            ),
            unit("notes.xml", "CREATE TABLE notes (id bigint PRIMARY KEY);"),
            unit(
                "orders.xml",
                &format!(
                    "CREATE TEMPORARY TABLE scratch_later (id bigint);\n{ADD_ORDERS_BILLED_TO_FK}"
                ),
            ),
            unit("orders.xml", INDEX_ORDERS_CUSTOMER_ID),
            unit("V900__index_billed_to.sql", INDEX_ORDERS_BILLED_TO),
        ]
    }

    fn pipeline_with_customers_orders_and_invoices_replayed() -> LintPipeline {
        let mut pipeline = LintPipeline::new();
        pipeline.replay(&unit(
            "V001__customers_orders_and_invoices.sql",
            CUSTOMERS_ORDERS_AND_INVOICES,
        ));
        pipeline
    }

    fn catalog_after_replaying(units: &[MigrationUnit]) -> Catalog {
        let mut pipeline = pipeline_with_customers_orders_and_invoices_replayed();
        for unit in units {
            pipeline.replay(unit);
        }
        pipeline.catalog
    }

    fn lint_with_pgm501(
        pipeline: &mut LintPipeline,
        units: &[MigrationUnit],
        index: usize,
    ) -> Vec<RuleId> {
        rule_ids(&pipeline.lint(&units[index], &units[index + 1..], &[RuleId::Pgm501]))
    }

    fn kept_end_of_file_catalog<'p>(
        pipeline: &'p LintPipeline,
        source_file: &str,
    ) -> Option<&'p Catalog> {
        pipeline
            .end_of_file_catalogs
            .get(Path::new(source_file))
            .and_then(OnceCell::get)
    }

    fn files_with_an_end_of_file_catalog(pipeline: &LintPipeline) -> Vec<&str> {
        let mut files: Vec<&str> = pipeline
            .end_of_file_catalogs
            .keys()
            .map(|source_file| source_file.to_str().expect("a UTF-8 test path"))
            .collect();
        files.sort();
        files
    }

    #[test]
    fn the_end_of_file_catalog_a_rule_asks_for_is_the_history_replayed_through_the_files_last_unit()
    {
        let units = orders_changelog_adding_two_foreign_keys_around_a_unit_of_another_file();
        let mut pipeline = pipeline_with_customers_orders_and_invoices_replayed();

        lint_with_pgm501(&mut pipeline, &units, 0);

        kept_end_of_file_catalog(&pipeline, "orders.xml")
            .expect("PGM501 asked for it")
            .assert_same_state_as(&catalog_after_replaying(&units[..4]));
    }

    #[test]
    fn the_end_of_file_catalog_is_kept_until_the_files_last_unit_is_linted() {
        let units = orders_changelog_adding_two_foreign_keys_around_a_unit_of_another_file();
        let mut pipeline = pipeline_with_customers_orders_and_invoices_replayed();

        lint_with_pgm501(&mut pipeline, &units, 0);
        lint_with_pgm501(&mut pipeline, &units, 1);
        let reported_for_the_second_key = lint_with_pgm501(&mut pipeline, &units, 2);

        assert_eq!(reported_for_the_second_key, [RuleId::Pgm501]);
        kept_end_of_file_catalog(&pipeline, "orders.xml")
            .expect("kept for the last unit of orders.xml")
            .assert_same_state_as(&catalog_after_replaying(&units[..4]));

        lint_with_pgm501(&mut pipeline, &units, 3);

        assert_eq!(files_with_an_end_of_file_catalog(&pipeline), [""; 0]);
    }

    #[test]
    fn the_end_of_file_catalog_of_a_file_whose_last_unit_was_replayed_is_dropped_by_the_next_lint()
    {
        let units = orders_changelog_adding_two_foreign_keys_around_a_unit_of_another_file();
        let mut pipeline = pipeline_with_customers_orders_and_invoices_replayed();
        lint_with_pgm501(&mut pipeline, &units, 0);
        for unit in &units[1..4] {
            pipeline.replay(unit);
        }
        assert_eq!(files_with_an_end_of_file_catalog(&pipeline), ["orders.xml"]);

        lint_with_pgm501(&mut pipeline, &units, 4);

        assert_eq!(files_with_an_end_of_file_catalog(&pipeline), [""; 0]);
    }

    #[test]
    fn a_later_unit_of_the_file_is_judged_by_the_kept_end_of_file_catalog_without_replaying_the_file_again()
     {
        let units = orders_changelog_adding_two_foreign_keys_around_a_unit_of_another_file();
        let mut pipeline = pipeline_with_customers_orders_and_invoices_replayed();
        lint_with_pgm501(&mut pipeline, &units, 0);
        pipeline.end_of_file_catalogs.insert(
            PathBuf::from("orders.xml"),
            OnceCell::from(catalog_after_replaying(&units)),
        );

        pipeline.replay(&units[1]);
        let reported_for_the_second_key = lint_with_pgm501(&mut pipeline, &units, 2);

        assert_eq!(reported_for_the_second_key, []);
    }

    #[test]
    fn two_changed_files_whose_units_alternate_each_keep_their_end_of_file_catalog() {
        let units = [
            unit("orders.xml", ADD_ORDERS_CUSTOMER_FK),
            unit("invoices.xml", ADD_INVOICES_CUSTOMER_FK),
            unit("orders.xml", ADD_ORDERS_BILLED_TO_FK),
            unit(
                "invoices.xml",
                "CREATE TABLE notes (id bigint PRIMARY KEY);",
            ),
            unit("orders.xml", INDEX_ORDERS_CUSTOMER_ID),
        ];
        let mut pipeline = pipeline_with_customers_orders_and_invoices_replayed();

        lint_with_pgm501(&mut pipeline, &units, 0);
        lint_with_pgm501(&mut pipeline, &units, 1);

        kept_end_of_file_catalog(&pipeline, "orders.xml")
            .expect("PGM501 asked for it on unit 0")
            .assert_same_state_as(&catalog_after_replaying(&units));
        kept_end_of_file_catalog(&pipeline, "invoices.xml")
            .expect("PGM501 asked for it on unit 1")
            .assert_same_state_as(&catalog_after_replaying(&units[..4]));

        pipeline.end_of_file_catalogs.insert(
            PathBuf::from("orders.xml"),
            OnceCell::from(catalog_after_replaying(&[unit(
                "V900__index_billed_to.sql",
                INDEX_ORDERS_BILLED_TO,
            )])),
        );
        let reported_for_the_second_orders_key = lint_with_pgm501(&mut pipeline, &units, 2);

        assert_eq!(reported_for_the_second_orders_key, []);
    }

    #[test]
    fn no_end_of_file_catalog_is_built_for_a_unit_whose_rules_do_not_ask() {
        let units = orders_changelog_adding_two_foreign_keys_around_a_unit_of_another_file();
        let mut pipeline = pipeline_with_customers_orders_and_invoices_replayed();

        pipeline.lint(&units[0], &units[1..], &[RuleId::Pgm001]);

        assert!(kept_end_of_file_catalog(&pipeline, "orders.xml").is_none());
    }

    #[test]
    fn the_last_unit_of_each_file_is_counted_from_the_end_of_the_history() {
        let units = orders_changelog_adding_two_foreign_keys_around_a_unit_of_another_file();

        let after_last = units_after_last_of_each_file(&units[0], &units[1..]);

        assert_eq!(
            after_last,
            HashMap::from([
                (PathBuf::from("orders.xml"), 1),
                (PathBuf::from("notes.xml"), 3),
                (PathBuf::from("V900__index_billed_to.sql"), 0),
            ])
        );
    }

    #[test]
    fn the_files_of_a_history_are_counted_once_for_all_its_units() {
        let units = orders_changelog_adding_two_foreign_keys_around_a_unit_of_another_file();
        let mut pipeline = pipeline_with_customers_orders_and_invoices_replayed();
        pipeline.lint(&units[0], &units[1..], &[]);
        pipeline
            .units_after_last_of_file
            .insert(PathBuf::from("orders.xml"), 2);

        pipeline.replay(&units[1]);
        lint_with_pgm501(&mut pipeline, &units, 2);

        assert_eq!(files_with_an_end_of_file_catalog(&pipeline), [""; 0]);
    }

    #[test]
    fn a_unit_of_a_file_the_pipeline_has_not_counted_has_the_files_counted_anew() {
        let units = [
            unit("orders.xml", ADD_ORDERS_CUSTOMER_FK),
            unit("orders.xml", INDEX_ORDERS_CUSTOMER_ID),
        ];
        let mut pipeline = pipeline_with_customers_orders_and_invoices_replayed();
        pipeline.lint(
            &unit("V002__notes.sql", "CREATE TABLE notes (id bigint);"),
            &[],
            &[],
        );

        let reported = lint_with_pgm501(&mut pipeline, &units, 0);

        assert_eq!(reported, []);
    }

    #[test]
    fn a_unit_given_fewer_later_units_than_its_file_was_counted_with_is_judged_by_those() {
        let units = orders_changelog_adding_two_foreign_keys_around_a_unit_of_another_file();
        let mut pipeline = pipeline_with_customers_orders_and_invoices_replayed();
        lint_with_pgm501(&mut pipeline, &units, 0);

        let reported = rule_ids(&pipeline.lint(&units[2], &[], &[RuleId::Pgm501]));

        assert_eq!(reported, [RuleId::Pgm501]);
        assert_eq!(files_with_an_end_of_file_catalog(&pipeline), [""; 0]);
    }

    #[test]
    fn a_unit_whose_file_was_counted_as_ending_beyond_its_later_units_has_the_files_counted_anew() {
        let longer_history = [
            unit("orders.xml", "CREATE TABLE notes (id bigint PRIMARY KEY);"),
            unit("V002__a.sql", "CREATE TABLE a (id bigint PRIMARY KEY);"),
            unit("V003__b.sql", "CREATE TABLE b (id bigint PRIMARY KEY);"),
            unit("V004__c.sql", "CREATE TABLE c (id bigint PRIMARY KEY);"),
        ];
        let units = [
            unit("orders.xml", ADD_ORDERS_CUSTOMER_FK),
            unit("orders.xml", INDEX_ORDERS_CUSTOMER_ID),
        ];
        let mut pipeline = pipeline_with_customers_orders_and_invoices_replayed();
        pipeline.lint(&longer_history[0], &longer_history[1..], &[]);

        let reported = lint_with_pgm501(&mut pipeline, &units, 0);

        assert_eq!(reported, []);
    }

    fn unit_of_sql_file(changelog: &str, sql_file: &str, sql: &str) -> MigrationUnit {
        MigrationUnit {
            changelog_file: Some(PathBuf::from(changelog)),
            ..unit(sql_file, sql)
        }
    }

    #[rstest::rstest]
    #[case::each_in_a_sql_file_of_its_own(
        unit_of_sql_file("orders.xml", "sql/orders-keys.sql", ADD_ORDERS_CUSTOMER_FK),
        unit_of_sql_file("orders.xml", "sql/orders-indexes.sql", INDEX_ORDERS_CUSTOMER_ID)
    )]
    #[case::the_key_in_the_changelog_and_the_index_in_a_sql_file(
        unit("orders.xml", ADD_ORDERS_CUSTOMER_FK),
        unit_of_sql_file("orders.xml", "sql/orders-indexes.sql", INDEX_ORDERS_CUSTOMER_ID)
    )]
    #[case::the_key_in_a_sql_file_and_the_index_in_the_changelog(
        unit_of_sql_file("orders.xml", "sql/orders-keys.sql", ADD_ORDERS_CUSTOMER_FK),
        unit("orders.xml", INDEX_ORDERS_CUSTOMER_ID)
    )]
    fn a_foreign_key_is_covered_by_an_index_later_in_its_changelog_whichever_file_holds_the_sql_of_either(
        #[case] adds_the_key: MigrationUnit,
        #[case] indexes_it: MigrationUnit,
    ) {
        let units = [adds_the_key, indexes_it];
        let mut pipeline = pipeline_with_customers_orders_and_invoices_replayed();

        let reported = lint_with_pgm501(&mut pipeline, &units, 0);

        assert_eq!(reported, []);
    }

    #[test]
    fn a_foreign_key_in_a_sql_file_is_not_covered_by_an_index_that_a_later_changelog_creates() {
        let units = [
            unit_of_sql_file("orders.xml", "sql/orders-keys.sql", ADD_ORDERS_CUSTOMER_FK),
            unit_of_sql_file(
                "orders-indexes.xml",
                "sql/orders-indexes.sql",
                INDEX_ORDERS_CUSTOMER_ID,
            ),
        ];
        let mut pipeline = pipeline_with_customers_orders_and_invoices_replayed();

        let reported = lint_with_pgm501(&mut pipeline, &units, 0);

        assert_eq!(reported, [RuleId::Pgm501]);
    }

    #[test]
    fn a_sql_file_that_two_changelogs_run_does_not_make_them_one_file() {
        let units = [
            unit_of_sql_file("orders.xml", "sql/shared.sql", ADD_ORDERS_CUSTOMER_FK),
            unit_of_sql_file("later.xml", "sql/shared.sql", INDEX_ORDERS_CUSTOMER_ID),
        ];
        let mut pipeline = pipeline_with_customers_orders_and_invoices_replayed();

        let reported = lint_with_pgm501(&mut pipeline, &units, 0);

        assert_eq!(reported, [RuleId::Pgm501]);
    }

    #[test]
    fn the_end_of_file_catalog_of_a_unit_of_a_sql_file_is_kept_under_its_changelog() {
        let units = [
            unit_of_sql_file("orders.xml", "sql/orders-keys.sql", ADD_ORDERS_CUSTOMER_FK),
            unit("notes.xml", "CREATE TABLE notes (id bigint PRIMARY KEY);"),
            unit("orders.xml", INDEX_ORDERS_CUSTOMER_ID),
        ];
        let mut pipeline = pipeline_with_customers_orders_and_invoices_replayed();

        lint_with_pgm501(&mut pipeline, &units, 0);

        assert_eq!(files_with_an_end_of_file_catalog(&pipeline), ["orders.xml"]);
    }

    const CREATE_TEMPORARY_STAGING: &str = "CREATE TEMPORARY TABLE staging (id bigint);
         CREATE INDEX idx_staging_id ON staging (id);";

    #[test]
    fn linting_a_unit_keeps_a_second_catalog_in_the_state_of_the_catalog_for_the_next_unit() {
        let mut pipeline = pipeline_with_users_linted();

        pipeline.lint(
            &unit("V002__index_users_email.sql", INDEX_USERS_EMAIL),
            &[],
            &[],
        );

        let catalog_before_next_unit = pipeline
            .catalog_before_next_unit
            .as_ref()
            .expect("kept by lint");
        catalog_before_next_unit.assert_index_owner("idx_users_email", "users");
        catalog_before_next_unit.assert_same_state_as(&pipeline.catalog);
    }

    #[test]
    fn create_hypertable_call_named_like_a_later_temporary_table_leaves_the_permanent_table_unseen()
    {
        let changed = unit(
            "V001__scratch.sql",
            "SELECT create_hypertable('scratch', 'at');
             CREATE TEMP TABLE scratch (at timestamptz);
             ALTER TABLE public.scratch ADD COLUMN x int NOT NULL;",
        );

        let findings = LintPipeline::new().lint(&changed, &[], &[RuleId::Pgm008]);

        let lines: Vec<usize> = findings.iter().map(|finding| finding.start_line).collect();
        assert_eq!(lines, [3]);
    }

    #[test]
    fn the_catalog_kept_for_the_next_unit_has_none_of_the_linted_units_temporary_tables() {
        let mut pipeline = pipeline_with_users_replayed();

        pipeline.lint(&unit("V002__stage.sql", CREATE_TEMPORARY_STAGING), &[], &[]);

        let catalog_before_next_unit = pipeline
            .catalog_before_next_unit
            .as_ref()
            .expect("kept by lint");
        catalog_before_next_unit.assert_no_table("pg_temp.staging");
        catalog_before_next_unit.assert_same_state_as(&pipeline.catalog);
    }

    #[test]
    fn replaying_a_unit_discards_the_catalog_kept_for_the_next_unit() {
        let mut pipeline = pipeline_with_users_linted();

        pipeline.replay(&unit("V002__index_users_email.sql", INDEX_USERS_EMAIL));

        assert!(pipeline.catalog_before_next_unit.is_none());
    }

    #[test]
    fn a_unit_linted_after_a_replayed_one_is_judged_against_the_replayed_units_tables() {
        let mut pipeline = pipeline_with_users_linted();
        pipeline.replay(&unit(
            "V002__create_orders.sql",
            "CREATE TABLE orders (id bigint PRIMARY KEY, user_id bigint);",
        ));

        let findings = pipeline.lint(
            &unit(
                "V003__index_orders_user_id.sql",
                "CREATE INDEX idx_orders_user_id ON orders (user_id);",
            ),
            &[],
            &[RuleId::Pgm001],
        );

        assert_eq!(rule_ids(&findings), [RuleId::Pgm001]);
    }

    mod catalog_before_matches_a_copy_of_the_catalog {
        use super::*;
        use crate::input::project_files::ProjectFiles;
        use crate::input::sql::SqlLoader;

        /// Which units of a history are linted; the rest are replayed.
        #[derive(Debug, Clone, Copy)]
        enum Linted {
            Every,
            EveryNth { nth: usize, offset: usize },
            From { fraction_of_eighths: usize },
            Until { fraction_of_eighths: usize },
            LastOnly,
            Scattered { seed: usize },
        }

        impl Linted {
            const SELECTIONS: [Linted; 13] = [
                Linted::Every,
                Linted::EveryNth { nth: 2, offset: 0 },
                Linted::EveryNth { nth: 2, offset: 1 },
                Linted::EveryNth { nth: 3, offset: 1 },
                Linted::From {
                    fraction_of_eighths: 4,
                },
                Linted::From {
                    fraction_of_eighths: 7,
                },
                Linted::Until {
                    fraction_of_eighths: 4,
                },
                Linted::Until {
                    fraction_of_eighths: 1,
                },
                Linted::LastOnly,
                Linted::Scattered { seed: 1 },
                Linted::Scattered { seed: 2 },
                Linted::Scattered { seed: 3 },
                Linted::Scattered { seed: 4 },
            ];

            fn holds(self, index: usize, unit_count: usize) -> bool {
                match self {
                    Linted::Every => true,
                    Linted::EveryNth { nth, offset } => index % nth == offset,
                    Linted::From {
                        fraction_of_eighths,
                    } => index >= unit_count * fraction_of_eighths / 8,
                    Linted::Until {
                        fraction_of_eighths,
                    } => index <= unit_count * fraction_of_eighths / 8,
                    Linted::LastOnly => index + 1 == unit_count,
                    Linted::Scattered { seed } => {
                        let mixed = (index + 1)
                            .wrapping_mul(0x9E37_79B9)
                            .wrapping_add(seed.wrapping_mul(0x85EB_CA6B));
                        (mixed >> 7) % 3 == 0
                    }
                }
            }
        }

        #[derive(Debug, Clone, Copy, PartialEq)]
        enum CatalogBefore {
            KeptFromThePreviousUnit,
            CopiedForEveryUnit,
        }

        struct Outcome {
            findings_per_linted_unit: Vec<String>,
            catalog: Catalog,
            tables_created_in_change: HashSet<RelationName>,
        }

        fn run(units: &[MigrationUnit], linted: Linted, catalog_before: CatalogBefore) -> Outcome {
            let every_rule: Vec<RuleId> = RuleId::lint_rules().collect();
            let mut pipeline = LintPipeline::new();
            let mut findings_per_linted_unit = Vec::new();
            for (index, unit) in units.iter().enumerate() {
                if !linted.holds(index, units.len()) {
                    pipeline.replay(unit);
                    continue;
                }
                if catalog_before == CatalogBefore::CopiedForEveryUnit {
                    pipeline.catalog_before_next_unit = None;
                }
                let findings = pipeline.lint(unit, &units[index + 1..], &every_rule);
                findings_per_linted_unit.push(format!("{}: {findings:#?}", unit.id));
                pipeline
                    .catalog_before_next_unit
                    .as_ref()
                    .expect("kept by lint")
                    .assert_same_state_as(&pipeline.catalog);
            }
            Outcome {
                findings_per_linted_unit,
                catalog: pipeline.catalog,
                tables_created_in_change: pipeline.tables_created_in_change,
            }
        }

        /// Panics unless each selection of `units` gets the same findings, in
        /// the same order, and leaves the same catalog whether the pipeline
        /// keeps `catalog_before` from the previous unit or copies the
        /// catalog for every linted unit. Returns how many units were linted
        /// over all selections.
        fn assert_same_findings_either_way(history: &str, units: &[MigrationUnit]) -> usize {
            let mut linted_units = 0;
            for linted in Linted::SELECTIONS {
                let kept = run(units, linted, CatalogBefore::KeptFromThePreviousUnit);
                let copied = run(units, linted, CatalogBefore::CopiedForEveryUnit);

                assert_eq!(
                    kept.findings_per_linted_unit, copied.findings_per_linted_unit,
                    "{history} with {linted:?} linted"
                );
                kept.catalog.assert_same_state_as(&copied.catalog);
                assert_eq!(
                    kept.tables_created_in_change, copied.tables_created_in_change,
                    "{history} with {linted:?} linted"
                );
                linted_units += kept.findings_per_linted_unit.len();
            }
            linted_units
        }

        /// `cargo test` and nextest name the repository at run time,
        /// nextest as the checkout that an archive of the test binaries is
        /// run in; the path compiled in is the build machine's. That one is
        /// used when the variable is not set or names a directory without
        /// the fixtures, which is not this repository.
        fn repository_root() -> PathBuf {
            std::env::var_os("CARGO_MANIFEST_DIR")
                .map(PathBuf::from)
                .filter(|named| named.join("tests/fixtures").is_dir())
                .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")))
        }

        fn fixture_repos_dir() -> PathBuf {
            repository_root().join("tests/fixtures/repos")
        }

        fn fixture_repos() -> Vec<PathBuf> {
            let mut repos: Vec<PathBuf> = std::fs::read_dir(fixture_repos_dir())
                .expect("the fixture repos directory")
                .map(|entry| entry.expect("a fixture repo").path())
                .collect();
            repos.sort();
            repos
        }

        fn is_liquibase_repo(repo: &Path) -> bool {
            repo.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("liquibase-"))
        }

        #[test]
        fn in_every_sql_fixture_repo() {
            let sql_repos: Vec<PathBuf> = fixture_repos()
                .into_iter()
                .filter(|repo| !is_liquibase_repo(repo))
                .collect();
            assert!(sql_repos.len() >= 18, "{sql_repos:?}");

            let files_of_every_repo =
                ProjectFiles::new(&fixture_repos_dir(), None, &[]).expect("roots");
            for repo in sql_repos {
                let history = SqlLoader::default()
                    .reading(files_of_every_repo.clone())
                    .load(&[repo.join("migrations")])
                    .unwrap_or_else(|error| panic!("{}: {error}", repo.display()));
                let units = resolve_units(history.units, TEST_DEFAULT_SCHEMA);
                assert!(!units.is_empty(), "{}", repo.display());

                let linted_units =
                    assert_same_findings_either_way(&repo.display().to_string(), &units);

                assert!(linted_units >= units.len(), "{}", repo.display());
            }
        }

        fn history_of_temporary_tables_renames_drops_and_a_changelog_of_several_units()
        -> Vec<MigrationUnit> {
            vec![
                unit("V001__create_users.sql", CREATE_USERS),
                unit("V002__stage.sql", CREATE_TEMPORARY_STAGING),
                unit(
                    "V003__stage_again.sql",
                    "CREATE TEMPORARY TABLE staging (id bigint, email text);
                     INSERT INTO users SELECT id, email FROM staging;
                     DROP TABLE staging;",
                ),
                unit(
                    "V004__customers_orders_and_invoices.sql",
                    CUSTOMERS_ORDERS_AND_INVOICES,
                ),
                unit("orders.xml", ADD_ORDERS_CUSTOMER_FK),
                unit("invoices.xml", ADD_INVOICES_CUSTOMER_FK),
                unit("orders.xml", ADD_ORDERS_BILLED_TO_FK),
                unit("V005__create_users_again.sql", CREATE_USERS),
                unit("orders.xml", INDEX_ORDERS_CUSTOMER_ID),
                unit(
                    "V006__rename_and_index.sql",
                    "ALTER TABLE users RENAME TO accounts;
                     CREATE INDEX idx_accounts_email ON accounts (email);
                     ALTER TABLE accounts DROP COLUMN email;",
                ),
                unit(
                    "V007__replace_invoices.sql",
                    "DROP TABLE invoices;
                     CREATE TABLE invoices (id bigint, customer_id bigint REFERENCES customers (id));
                     ALTER TABLE invoices ADD PRIMARY KEY (id);",
                ),
                unit("V008__index_users_email.sql", INDEX_USERS_EMAIL),
                unit("V009__drop_accounts.sql", "DROP TABLE accounts;"),
                unit("V010__create_users.sql", CREATE_USERS),
                unit("V011__index_users_email.sql", INDEX_USERS_EMAIL),
            ]
        }

        #[test]
        fn in_a_history_of_temporary_tables_renames_drops_and_a_changelog_of_several_units() {
            let units =
                history_of_temporary_tables_renames_drops_and_a_changelog_of_several_units();

            let linted_units = assert_same_findings_either_way("the history", &units);

            assert!(linted_units >= units.len());
        }

        #[test]
        fn the_histories_compared_lint_and_replay_units_in_turn_and_in_runs() {
            let unit_count = 12;
            let patterns: Vec<String> = Linted::SELECTIONS
                .iter()
                .map(|linted| {
                    (0..unit_count)
                        .map(|index| {
                            if linted.holds(index, unit_count) {
                                'L'
                            } else {
                                '.'
                            }
                        })
                        .collect()
                })
                .collect();

            insta::assert_debug_snapshot!(patterns);
        }

        /// The Liquibase fixture repos, read through the bridge JAR. The
        /// module is named `bridge` because the CI job that has the JAR
        /// selects the gated unit tests by a module of that name in their
        /// path (`BRIDGE_TESTS_FILTER` in `.github/workflows/ci.yml`).
        #[cfg(feature = "bridge-tests")]
        mod bridge {
            use super::*;
            use crate::config::BRIDGE_JAR_ENV;
            use crate::input::liquibase_bridge::{BridgeLoader, resolve_source_paths};

            const BRIDGE_JAR_OF_A_MAVEN_BUILD: &str = "bridge/target/liquibase-bridge-1.0.0.jar";

            #[cfg(target_os = "linux")]
            mod jvm_options_removed_before_main {
                include!("../tests/included/jvm_options_removed_before_main.rs");
            }

            /// The JAR `bridge_jar_path` of `tests/common.rs` gives the
            /// integration tests, found the same way.
            fn bridge_jar_path() -> PathBuf {
                let named = std::env::var_os(BRIDGE_JAR_ENV).filter(|path| !path.is_empty());
                let jar = repository_root().join(
                    named
                        .as_deref()
                        .map_or(Path::new(BRIDGE_JAR_OF_A_MAVEN_BUILD), Path::new),
                );
                assert!(
                    jar.is_file(),
                    "The tests behind the bridge-tests feature found no bridge JAR at {} ({}). \
                     Set {BRIDGE_JAR_ENV} to the path of the JAR, or build it at \
                     {BRIDGE_JAR_OF_A_MAVEN_BUILD} (see bridge/README.md).",
                    jar.display(),
                    match named {
                        Some(_) => format!("set by the environment variable {BRIDGE_JAR_ENV}"),
                        None => format!("{BRIDGE_JAR_ENV} is not set"),
                    }
                );
                jar
            }

            /// The master changelog of `repo`, and the search path its
            /// includes are written relative to when that is not the
            /// changelog's own directory.
            fn master_changelog(repo: &Path) -> (PathBuf, Option<PathBuf>) {
                let in_changelog_dir = ["master.xml", "master.yaml"]
                    .into_iter()
                    .map(|master| repo.join("changelog").join(master))
                    .find(|master| master.is_file());
                match in_changelog_dir {
                    Some(master) => (master, None),
                    None => {
                        let resources = repo.join("src/main/resources");
                        (
                            resources.join("db/changelog/db.changelog-master.yaml"),
                            Some(resources),
                        )
                    }
                }
            }

            #[test]
            fn in_every_liquibase_fixture_repo() {
                let liquibase_repos: Vec<PathBuf> = fixture_repos()
                    .into_iter()
                    .filter(|repo| is_liquibase_repo(repo))
                    .collect();
                assert!(liquibase_repos.len() >= 9, "{liquibase_repos:?}");

                for repo in liquibase_repos {
                    let (master, search_path) = master_changelog(&repo);
                    let found_by_search_path = search_path.is_some();
                    let loader = BridgeLoader::with_search_paths(
                        bridge_jar_path(),
                        search_path.into_iter().collect(),
                    );
                    let mut raw_units = loader
                        .load(&master)
                        .unwrap_or_else(|error| panic!("{}: {error}", master.display()));
                    if !found_by_search_path {
                        let base_dir = master.parent().expect("a changelog in a directory");
                        resolve_source_paths(&mut raw_units, base_dir);
                    }
                    let units = resolve_units(
                        raw_units
                            .into_iter()
                            .map(|raw_unit| raw_unit.into_migration_unit())
                            .collect(),
                        TEST_DEFAULT_SCHEMA,
                    );
                    assert!(!units.is_empty(), "{}", repo.display());

                    let linted_units =
                        assert_same_findings_either_way(&repo.display().to_string(), &units);

                    assert!(linted_units >= units.len(), "{}", repo.display());
                }
            }
        }
    }
}
