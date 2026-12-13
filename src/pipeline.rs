//! Lint pipeline — extracts the shared replay-and-lint loop body.
//!
//! The [`LintPipeline`] struct encapsulates the single-pass replay strategy:
//! catalog state, table-creation tracking, and the clone → replay → lint
//! sequence that was previously duplicated across `main.rs` and integration tests.

use std::collections::HashSet;

use crate::Catalog;
use crate::catalog::replay;
use crate::input::MigrationUnit;
use crate::names::RelationName;
use crate::parser::ir::IrNode;
use crate::rules::{Finding, LintContext, Rule, RuleId};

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
}

impl LintPipeline {
    /// Create a new pipeline with an empty catalog.
    pub fn new() -> Self {
        Self {
            catalog: Catalog::new(),
            tables_created_in_change: HashSet::new(),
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
    pub fn lint(&mut self, unit: &MigrationUnit, rules: &[RuleId]) -> Vec<Finding> {
        let catalog_before = self.catalog.clone();
        replay::apply_statements(&mut self.catalog, unit);
        self.tables_created_in_change
            .extend(tables_created_by(unit, &catalog_before).cloned());

        let findings = run_rules(
            unit,
            rules,
            &catalog_before,
            &self.catalog,
            &self.tables_created_in_change,
        );

        let renamed = names_given_to_created_tables(unit, &self.tables_created_in_change);
        self.tables_created_in_change.extend(renamed);
        replay::end_session(&mut self.catalog);

        findings
    }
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

/// Run `rules` on `unit` in a [`LintContext`] built from the given schema
/// state.
fn run_rules(
    unit: &MigrationUnit,
    rules: &[RuleId],
    catalog_before: &Catalog,
    catalog_after: &Catalog,
    tables_created_in_change: &HashSet<RelationName>,
) -> Vec<Finding> {
    let ctx = LintContext {
        catalog_before,
        catalog_after,
        tables_created_in_change,
        named_like_temporary_tables_of_unit: names_shared_with_temporary_tables_of(unit),
        transaction_mode: unit.transaction_mode,
        file: &unit.source_file,
    };

    rules
        .iter()
        .flat_map(|rule| rule.check(&unit.statements, &ctx))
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
        pipeline.lint(&unit("V001__create_users.sql", CREATE_USERS), &[]);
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

        pipeline.lint(&unit("V002__drop_users.sql", "DROP TABLE users;"), &[]);

        pipeline.catalog.assert_no_table("users");
    }

    #[test]
    fn linting_a_unit_on_a_replayed_table_reports_at_the_rules_default_severity() {
        let findings = pipeline_with_users_replayed().lint(
            &unit("V002__index_users_email.sql", INDEX_USERS_EMAIL),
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
}
