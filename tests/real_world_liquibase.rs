//! Each test lints one file of the `liquibase-real-world` fixture as the only
//! changed file, through the bridge JAR, with every rule, and pins the exact
//! findings `main` reports, right or wrong. Several of them are wrong or
//! missing today, and the test names say what is reported, so that a fix shows
//! up here as a changed expectation.
//!
//! The tests need Java and the bridge JAR, so they are gated like those in
//! `tests/bridge.rs`. The module is named `bridge` because the CI job that has
//! the JAR selects its tests by that word in the test path.

#[cfg(feature = "bridge-tests")]
mod bridge {
    use std::path::PathBuf;

    use pg_migration_lint::input::RawMigrationUnit;
    use pg_migration_lint::input::liquibase_bridge::{BridgeLoader, resolve_source_paths};
    use pg_migration_lint::rules::dedup_findings;
    use pg_migration_lint::{Finding, IrNode, LintPipeline, RuleId, normalize};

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

    fn lint_only(file_name: &str) -> Vec<Finding> {
        let units = normalize::resolve_units(
            load_changesets()
                .into_iter()
                .map(|raw_unit| raw_unit.into_migration_unit())
                .collect(),
            "public",
        );
        let every_rule: Vec<RuleId> = RuleId::lint_rules().collect();

        let mut pipeline = LintPipeline::new();
        let mut findings = Vec::new();
        for unit in &units {
            if unit.source_file.ends_with(file_name) {
                let mut unit_findings = pipeline.lint(unit, &every_rule);
                dedup_findings(&mut unit_findings);
                findings.extend(unit_findings);
            } else {
                pipeline.replay(unit);
            }
        }
        findings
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
    fn a_not_null_identity_column_added_to_an_existing_table_gets_no_finding() {
        assert_eq!(reported("002-add-scans-ordinal.xml"), []);
    }

    #[test]
    fn create_index_if_not_exists_under_a_name_another_tables_index_has_gets_no_finding_though_the_index_is_never_built()
     {
        assert_eq!(reported("004-index-copies-shelf-code.xml"), []);
    }

    #[test]
    fn a_foreign_key_whose_index_is_in_the_next_changeset_of_the_same_file_is_reported_as_not_indexed()
     {
        assert_eq!(
            reported("005-create-waitlist.xml"),
            [
                (RuleId::Pgm402, 6),
                (RuleId::Pgm402, 22),
                (RuleId::Pgm501, 7),
            ]
        );
    }

    #[test]
    fn one_add_column_tag_with_two_columns_is_advised_to_combine_its_alter_tables_though_liquibase_wrote_them()
     {
        assert_eq!(
            reported("006-add-branch-contact-columns.xml"),
            [(RuleId::Pgm023, 7)]
        );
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
                (RuleId::Pgm023, 9),
                (RuleId::Pgm108, 6),
            ]
        );
        assert_one_contains(
            &messages_of(RuleId::Pgm007, file_name),
            "('state': loan_state → loan_state)",
        );
    }

    #[test]
    fn each_small_integer_column_of_a_composite_natural_primary_key_is_reported_as_able_to_run_out_though_no_sequence_fills_it()
     {
        assert_eq!(
            reported("008-create-fee-bands.xml"),
            [
                (RuleId::Pgm107, 7),
                (RuleId::Pgm107, 7),
                (RuleId::Pgm107, 7),
                (RuleId::Pgm107, 7),
                (RuleId::Pgm402, 6),
            ]
        );
    }

    #[test]
    fn validate_then_set_not_null_and_a_primary_key_swap_using_index_under_lock_timeout_get_no_finding()
     {
        assert_eq!(reported("010-require-due-on-and-swap-copies-key.xml"), []);
    }

    #[test]
    fn the_not_null_recipe_in_one_changeset_is_advised_to_combine_add_constraint_with_set_not_null_though_validate_runs_between_them()
     {
        let file_name = "011-add-fines-reviewed-on.xml";

        assert_eq!(
            reported(file_name),
            [(RuleId::Pgm023, 10), (RuleId::Pgm302, 7)]
        );
        assert_one_contains(
            &messages_of(RuleId::Pgm023, file_name),
            "preceding statement at line 8",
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
    fn dropping_a_foreign_key_column_names_the_new_table_of_the_old_name_though_the_key_references_the_renamed_table()
     {
        let file_name = "014-drop-returns-receipt-id.xml";

        assert_eq!(
            reported(file_name),
            [(RuleId::Pgm009, 6), (RuleId::Pgm012, 6)]
        );
        assert_one_contains(
            &messages_of(RuleId::Pgm012, file_name),
            "foreign key 'returns_receipt_id_fkey' referencing 'receipts'",
        );
    }

    #[test]
    fn an_update_inside_with_gets_no_finding_and_only_the_insert_it_feeds_is_reported() {
        assert_eq!(
            reported("015-reset-enrolment-of-idle-members.xml"),
            [(RuleId::Pgm301, 6)]
        );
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
    fn a_sql_file_changeset_is_skipped_by_the_bridge_so_its_create_index_without_concurrently_gets_no_finding()
     {
        let emitted = load_changesets()
            .iter()
            .any(|changeset| changeset.id == "021-index-members-email");

        assert!(!emitted);
        assert_eq!(reported("021-index-members-email.xml"), []);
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
    fn deletes_that_use_an_unresolved_changelog_property_get_no_finding_as_the_changeset_does_not_parse()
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
        assert_eq!(reported("024-delete-closed-branch.xml"), []);
    }

    #[test]
    fn the_changesets_of_one_formatted_sql_file_are_all_reported_at_line_one() {
        assert_eq!(
            reported("025-index-loans.sql"),
            [
                (RuleId::Pgm001, 1),
                (RuleId::Pgm001, 1),
                (RuleId::Pgm402, 1),
                (RuleId::Pgm402, 1),
            ]
        );
    }
}
