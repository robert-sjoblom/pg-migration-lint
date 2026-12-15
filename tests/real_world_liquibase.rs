//! Each test lints one file of the `liquibase-real-world` fixture as the only
//! changed file, through the bridge JAR, with every rule, and pins the exact
//! findings `main` reports, right or wrong. Several of them are wrong or
//! missing today, and the test names say what is reported, so that a fix shows
//! up here as a changed expectation.
//!
//! The tests need Java and the bridge JAR, so they are gated like those in
//! `tests/bridge.rs`. The module is named `bridge` because the CI job that has
//! the JAR selects its tests by that word in the test path.

mod common;

#[cfg(feature = "bridge-tests")]
mod bridge {
    use std::path::PathBuf;

    use pg_migration_lint::changed_files::ChangedFiles;
    use pg_migration_lint::input::liquibase_bridge::{BridgeLoader, resolve_source_paths};
    use pg_migration_lint::input::{MigrationHistory, RawMigrationUnit};
    use pg_migration_lint::paths::RunDirectories;
    use pg_migration_lint::pipeline::lint_history;
    use pg_migration_lint::{Finding, IrNode, RuleId};

    use super::common;

    fn bridge_jar_path() -> PathBuf {
        if let Ok(path) = std::env::var("BRIDGE_JAR_PATH") {
            PathBuf::from(path)
        } else {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("bridge/target/liquibase-bridge-1.0.0.jar")
        }
    }

    fn changelog_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/repos/liquibase-real-world/changelog")
    }

    fn load_changesets() -> Vec<RawMigrationUnit> {
        let mut raw_units = BridgeLoader::new(bridge_jar_path())
            .load(&changelog_dir().join("master.xml"))
            .expect("Failed to load liquibase-real-world fixture via bridge");
        resolve_source_paths(&mut raw_units, &changelog_dir());
        raw_units
    }

    /// Runs `lint_history`, the function the binary runs, with every rule
    /// enabled and repeated findings not grouped, so that each finding is
    /// pinned on its own.
    fn lint_only(file_name: &str) -> Vec<Finding> {
        let mut config = common::every_rule();
        config.output.group_threshold = 0;
        config.migrations.strategy = "liquibase".to_string();
        config.migrations.paths = vec![changelog_dir().join("master.xml")];

        let history = MigrationHistory {
            units: load_changesets()
                .into_iter()
                .map(|raw_unit| raw_unit.into_migration_unit())
                .collect(),
        };
        let directories = RunDirectories::new(&common::fixture_repos(), None);
        let changed_files = ChangedFiles::given_on_the_command_line(
            &[changelog_dir().join(file_name)],
            &directories,
        );

        let run = lint_history(
            history,
            &config,
            &directories,
            Some(&changed_files),
            &mut |_| {},
        );
        assert!(
            run.unmatched_changed_files.is_empty(),
            "{file_name} is not in the fixture"
        );
        run.findings
    }

    fn reported(file_name: &str) -> Vec<(RuleId, usize)> {
        let mut reported: Vec<(RuleId, usize)> = lint_only(file_name)
            .iter()
            .map(|finding| (finding.rule_id, finding.start_line))
            .collect();
        reported.sort();
        reported
    }

    fn messages_of(rule: RuleId, file_name: &str) -> Vec<String> {
        lint_only(file_name)
            .into_iter()
            .filter(|finding| finding.rule_id == rule)
            .map(|finding| finding.message)
            .collect()
    }

    fn assert_one_contains(messages: &[String], expected_part: &str) {
        assert!(
            messages
                .iter()
                .any(|message| message.contains(expected_part)),
            "no message contains {expected_part:?}. Got: {messages:#?}"
        );
    }

    #[test]
    fn a_not_null_identity_column_added_to_an_existing_table_is_reported_for_its_table_rewrite_only()
     {
        let file_name = "002-add-scans-ordinal.xml";

        assert_eq!(reported(file_name), [(RuleId::Pgm006, 6)]);
        assert_one_contains(
            &messages_of(RuleId::Pgm006, file_name),
            "Adding identity column 'ordinal' to 'scans' rewrites the whole table",
        );
    }

    #[test]
    fn create_index_if_not_exists_under_a_name_another_tables_index_has_gets_no_finding_though_the_index_is_never_built()
     {
        assert_eq!(reported("004-index-copies-shelf-code.xml"), []);
    }

    #[test]
    fn a_foreign_key_whose_index_is_in_the_next_changeset_of_the_same_file_is_not_reported() {
        assert_eq!(
            reported("005-create-waitlist.xml"),
            [(RuleId::Pgm402, 6), (RuleId::Pgm402, 22)]
        );
    }

    #[test]
    fn one_add_column_tag_with_two_columns_gets_no_finding() {
        assert_eq!(reported("006-add-branch-contact-columns.xml"), []);
    }

    #[test]
    fn an_enum_replaced_by_a_new_type_of_the_same_name_is_reported_as_a_change_from_the_type_to_itself()
     {
        let file_name = "007-replace-loan-state-enum.xml";

        assert_eq!(
            reported(file_name),
            [
                (RuleId::Pgm007, 6),
                (RuleId::Pgm007, 9),
                (RuleId::Pgm108, 6),
            ]
        );
        assert_one_contains(
            &messages_of(RuleId::Pgm007, file_name),
            "('state': loan_state → loan_state)",
        );
    }

    #[test]
    fn a_composite_natural_primary_key_of_small_integer_columns_is_not_reported_as_able_to_run_out()
    {
        assert_eq!(reported("008-create-fee-bands.xml"), [(RuleId::Pgm402, 6)]);
    }

    #[test]
    fn validate_then_set_not_null_and_a_primary_key_swap_using_index_under_lock_timeout_get_no_finding()
     {
        assert_eq!(reported("010-require-due-on-and-swap-copies-key.xml"), []);
    }

    #[test]
    fn the_not_null_recipe_in_one_changeset_is_reported_only_for_its_backfill_update() {
        assert_eq!(
            reported("011-add-fines-reviewed-on.xml"),
            [(RuleId::Pgm302, 7)]
        );
    }

    #[test]
    fn a_column_retyped_after_its_rename_in_the_same_changeset_is_reported_with_an_unknown_old_type()
     {
        let file_name = "012-member-grades-as-integers.xml";

        assert_eq!(
            reported(file_name),
            [(RuleId::Pgm007, 7), (RuleId::Pgm505, 6)]
        );
        assert_one_contains(
            &messages_of(RuleId::Pgm007, file_name),
            "('grade': unknown → int4)",
        );
    }

    #[test]
    fn dropping_a_foreign_key_column_is_reported_only_as_a_column_drop() {
        assert_eq!(
            reported("014-drop-returns-receipt-id.xml"),
            [(RuleId::Pgm009, 6)]
        );
    }

    #[test]
    fn an_update_inside_the_with_of_an_insert_is_parsed_as_one_insert_and_gets_no_finding() {
        let changeset = load_changesets()
            .into_iter()
            .find(|changeset| changeset.id == "015-reset-enrolment-of-idle-members")
            .expect("015-reset-enrolment-of-idle-members is emitted by the bridge");
        let statements = changeset.into_migration_unit().statements;

        assert!(
            matches!(
                statements.as_slice(),
                [statement] if matches!(statement.node, IrNode::InsertInto(_))
            ),
            "Got: {statements:#?}"
        );
        assert_eq!(reported("015-reset-enrolment-of-idle-members.xml"), []);
    }

    #[test]
    fn dropping_a_table_made_by_select_into_gets_no_drop_table_finding_though_the_drop_after_it_does()
     {
        assert_eq!(
            reported("017-drop-retired-tables.xml"),
            [
                (RuleId::Pgm201, 7),
                (RuleId::Pgm401, 6),
                (RuleId::Pgm401, 7),
            ]
        );
    }

    #[test]
    fn create_index_without_concurrently_in_a_changeset_that_runs_outside_a_transaction_is_reported()
     {
        assert_eq!(
            reported("018-index-lost-loans.xml"),
            [(RuleId::Pgm001, 6), (RuleId::Pgm402, 6)]
        );
    }

    #[test]
    fn a_primary_key_dropped_without_naming_its_constraint_gets_no_finding_as_it_arrives_as_a_do_block()
     {
        assert_eq!(reported("019-drop-stamps-primary-key.xml"), []);
    }

    #[test]
    fn dropping_a_column_of_a_primary_key_dropped_without_naming_it_is_reported_as_removing_the_key_though_the_key_is_gone()
     {
        assert_eq!(
            reported("020-drop-stamps-slot-id.xml"),
            [(RuleId::Pgm009, 6), (RuleId::Pgm011, 6)]
        );
    }

    #[test]
    fn a_create_index_without_concurrently_in_a_sql_file_is_reported_on_its_line_of_that_file() {
        let changelogs_of_the_sql_file: Vec<Option<PathBuf>> = load_changesets()
            .into_iter()
            .filter(|changeset| changeset.id == "021-index-members-email")
            .map(|changeset| changeset.changelog_file)
            .collect();

        assert_eq!(
            changelogs_of_the_sql_file,
            [Some(changelog_dir().join("021-index-members-email.xml"))]
        );
        assert_eq!(
            reported("sql/index_members_email.sql"),
            [(RuleId::Pgm001, 1), (RuleId::Pgm402, 1)]
        );
    }

    #[test]
    fn changesets_guarded_by_dbms_preconditions_are_both_linted_though_only_the_postgresql_one_runs()
     {
        assert_eq!(
            reported("022-create-late-fees.xml"),
            [(RuleId::Pgm402, 6), (RuleId::Pgm402, 6)]
        );
    }

    #[test]
    fn a_changelog_file_included_twice_is_linted_twice_though_liquibase_runs_its_changeset_once() {
        assert_eq!(
            reported("023-create-notices.xml"),
            [(RuleId::Pgm402, 6), (RuleId::Pgm402, 6)]
        );
    }

    #[test]
    fn deletes_that_use_an_unresolved_changelog_property_are_reported_as_statements_that_fail_to_parse()
     {
        let changeset = load_changesets()
            .into_iter()
            .find(|changeset| changeset.id == "024-delete-closed-branch")
            .expect("024-delete-closed-branch is emitted by the bridge");
        assert!(changeset.sql.contains("${closedBranchId}"));
        let statements = changeset.into_migration_unit().statements;

        assert!(
            statements
                .iter()
                .all(|statement| matches!(statement.node, IrNode::Unparseable { .. })),
            "Got: {statements:#?}"
        );
        assert_eq!(
            reported("024-delete-closed-branch.xml"),
            [(RuleId::Pgm902, 6), (RuleId::Pgm902, 7)]
        );
    }

    #[test]
    fn the_changesets_of_one_formatted_sql_file_are_each_reported_at_the_line_of_their_statement() {
        assert_eq!(
            reported("025-index-loans.sql"),
            [
                (RuleId::Pgm001, 4),
                (RuleId::Pgm001, 7),
                (RuleId::Pgm402, 4),
                (RuleId::Pgm402, 7),
            ]
        );
    }
}
