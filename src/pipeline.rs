//! Lint pipeline — extracts the shared replay-and-lint loop body.
//!
//! The [`LintPipeline`] struct encapsulates the single-pass replay strategy:
//! catalog state, table-creation tracking, and the clone → replay → lint
//! sequence that was previously duplicated across `main.rs` and integration tests.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::Catalog;
use crate::catalog::replay;
use crate::input::MigrationUnit;
use crate::names::RelationName;
use crate::parser::ir::IrNode;
use crate::rules::{Finding, LintContext, RestOfFile, Rule, RuleId};

/// Encapsulates the single-pass replay + lint pipeline.
///
/// Callers feed migration units one at a time via [`replay`] (non-changed)
/// or [`lint`] (changed). The pipeline owns the catalog and the
/// `tables_created_in_change` set, handling the clone-replay-track
/// sequence internally. Every unit is a forward migration: the loaders never
/// produce a unit for a down migration (`input::sql::SqlLoader::load`).
///
/// [`replay`]: LintPipeline::replay
/// [`lint`]: LintPipeline::lint
pub struct LintPipeline {
    catalog: Catalog,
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
}

impl LintPipeline {
    /// Create a new pipeline with an empty catalog.
    pub fn new() -> Self {
        Self {
            catalog: Catalog::new(),
            tables_created_in_change: HashSet::new(),
            units_after_last_of_file: HashMap::new(),
            end_of_file_catalogs: HashMap::new(),
        }
    }

    /// Replay a unit without linting (for non-changed migration files).
    ///
    /// Applies the unit's statements to the catalog so that subsequent
    /// units see the correct schema state, without the temporary tables the
    /// unit created.
    pub fn replay(&mut self, unit: &MigrationUnit) {
        replay::apply(&mut self.catalog, unit);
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
    /// units see the new table under it. The unit's own rules do not: its
    /// statements before the rename mean the table that had the name until
    /// then, and a rule has one answer per name for the whole unit.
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

        let catalog_before = self.catalog.clone();
        replay::apply_statements(&mut self.catalog, unit);
        self.tables_created_in_change
            .extend(tables_created_by(unit, &catalog_before).cloned());

        let ctx = LintContext {
            catalog_before: &catalog_before,
            catalog_after: &self.catalog,
            tables_created_in_change: &self.tables_created_in_change,
            named_like_temporary_tables_of_unit: names_shared_with_temporary_tables_of(unit),
            transaction_mode: unit.transaction_mode,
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
/// `LintContext::is_existing_table` to treat as new. A `CREATE TABLE IF NOT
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
        if let IrNode::RenameTable { name, new_name } = &stmt.node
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
    use std::path::{Path, PathBuf};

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
}
