//! Each test lints one file of the `liquibase-real-world` fixture as the only
//! changed file, through the bridge JAR, and pins the exact findings `main`
//! reports, right or wrong. Several of them are wrong or missing today, and
//! the test names say what is reported, so that a fix shows up here as a
//! changed expectation.
//!
//! The files are linted under the default rules, by `lint_history`, the
//! function the binary runs. Two tests differ, and say so in their names: one
//! turns PGM402 on as well, the only rule that reports every unit of a file,
//! and one runs the binary, because replay writes its warnings straight to
//! stderr.
//!
//! The tests need Java and the bridge JAR, so they are gated like those in
//! `tests/bridge.rs`. The CI job that has the JAR runs this whole test binary
//! (`BRIDGE_TESTS_FILTER` in `.github/workflows/ci.yml`), so every test of
//! this file is in the gated module.

mod common;

#[cfg(feature = "bridge-tests")]
mod bridge {
    use std::path::PathBuf;
    use std::sync::LazyLock;

    use pg_migration_lint::changed_files::ChangedFiles;
    use pg_migration_lint::input::liquibase_bridge::{BridgeLoader, resolve_source_paths};
    use pg_migration_lint::input::{MigrationHistory, RawMigrationUnit};
    use pg_migration_lint::paths::RunDirectories;
    use pg_migration_lint::pipeline::lint_history;
    use pg_migration_lint::{Config, Finding, IrNode, RuleId};

    use super::common;

    const ONE_FILE_LINTED: &str = "pg-migration-lint: linted 1 of 25 migration file(s)";

    fn bridge_jar_path() -> PathBuf {
        if let Ok(path) = std::env::var("BRIDGE_JAR_PATH") {
            PathBuf::from(path)
        } else {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("bridge/target/liquibase-bridge-1.0.0.jar")
        }
    }

    fn changelog_dir() -> PathBuf {
        common::fixture_repos().join("liquibase-real-world/changelog")
    }

    static CHANGESETS: LazyLock<Vec<RawMigrationUnit>> = LazyLock::new(|| {
        let mut raw_units = BridgeLoader::new(bridge_jar_path())
            .load(&changelog_dir().join("master.xml"))
            .expect("Failed to load liquibase-real-world fixture via bridge");
        resolve_source_paths(&mut raw_units, &changelog_dir());
        raw_units
    });

    fn changeset(id: &str) -> RawMigrationUnit {
        let mut with_the_id = CHANGESETS.iter().filter(|changeset| changeset.id == id);
        let changeset = with_the_id
            .next()
            .unwrap_or_else(|| panic!("{id} is not emitted by the bridge"));
        assert!(with_the_id.next().is_none(), "{id} is emitted twice");
        changeset.clone()
    }

    fn default_config() -> Config {
        let mut config = Config::default();
        config.migrations.strategy = "liquibase".to_string();
        config.migrations.paths = vec![changelog_dir().join("master.xml")];
        config
    }

    fn lint_only(file_name: &str) -> Vec<Finding> {
        lint_only_under(file_name, &default_config())
    }

    fn lint_only_under(file_name: &str, config: &Config) -> Vec<Finding> {
        let history = MigrationHistory {
            units: CHANGESETS
                .iter()
                .cloned()
                .map(RawMigrationUnit::into_migration_unit)
                .collect(),
        };
        let directories = RunDirectories::new(&common::fixture_repos(), None);
        let changed_files = ChangedFiles::given_on_the_command_line(
            &[changelog_dir().join(file_name)],
            &directories,
        );

        let run = lint_history(
            history,
            config,
            &directories,
            Some(&changed_files),
            &mut |_| {},
        );
        assert_eq!(run.linted_files.summary(), ONE_FILE_LINTED, "{file_name}");
        run.findings
    }

    fn rules_and_lines(findings: &[Finding]) -> Vec<(RuleId, usize)> {
        let mut reported: Vec<(RuleId, usize)> = findings
            .iter()
            .map(|finding| (finding.rule_id, finding.start_line))
            .collect();
        reported.sort();
        reported
    }

    fn reported(file_name: &str) -> Vec<(RuleId, usize)> {
        rules_and_lines(&lint_only(file_name))
    }

    fn assert_one_message_contains(findings: &[Finding], rule: RuleId, expected_part: &str) {
        let messages: Vec<&str> = findings
            .iter()
            .filter(|finding| finding.rule_id == rule)
            .map(|finding| finding.message.as_str())
            .collect();
        assert!(
            messages
                .iter()
                .any(|message| message.contains(expected_part)),
            "no {rule} message contains {expected_part:?}. Got: {messages:#?}"
        );
    }

    fn lint_binary() -> PathBuf {
        std::env::var_os("CARGO_BIN_EXE_pg-migration-lint")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_pg-migration-lint")))
    }

    fn copy_of_the_fixture_with_bridge_config() -> tempfile::TempDir {
        let repo = tempfile::tempdir().expect("tempdir");
        for directory in ["changelog", "changelog/sql"] {
            let copy = repo.path().join(directory);
            std::fs::create_dir(&copy).expect("create directory");
            let fixture = common::fixture_repos()
                .join("liquibase-real-world")
                .join(directory);
            for entry in std::fs::read_dir(fixture).expect("read fixture directory") {
                let file = entry.expect("directory entry").path();
                if file.is_file() {
                    let name = file.file_name().expect("file name");
                    std::fs::copy(&file, copy.join(name)).expect("copy fixture file");
                }
            }
        }
        std::fs::write(
            repo.path().join("pg-migration-lint.toml"),
            format!(
                "[migrations]
                 paths = [\"changelog/master.xml\"]
                 strategy = \"liquibase\"
                 [liquibase]
                 strategy = \"bridge\"
                 bridge_jar_path = {:?}
",
                bridge_jar_path()
            ),
        )
        .expect("write config");
        repo
    }

    fn stderr_of_the_binary_linting_only(file_name: &str) -> Vec<String> {
        let repo = copy_of_the_fixture_with_bridge_config();
        let output = std::process::Command::new(lint_binary())
            .args(["--changed-files", &format!("changelog/{file_name}")])
            .args(["--format", "text", "--fail-on", "none"])
            .current_dir(repo.path())
            .output()
            .expect("failed to execute pg-migration-lint binary");
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        String::from_utf8_lossy(&output.stderr)
            .lines()
            .map(str::to_string)
            .collect()
    }

    #[rstest::rstest]
    #[case::create_index_if_not_exists_under_a_name_another_tables_index_has_gets_no_finding_though_the_index_is_never_built(
        "004-index-copies-shelf-code.xml",
        &[]
    )]
    #[case::a_foreign_key_whose_index_is_in_the_next_changeset_of_the_same_file_is_not_reported(
        "005-create-waitlist.xml",
        &[]
    )]
    #[case::one_add_column_tag_with_two_columns_gets_no_finding(
        "006-add-branch-contact-columns.xml",
        &[]
    )]
    #[case::a_composite_natural_primary_key_of_small_integer_columns_is_not_reported_as_able_to_run_out(
        "008-create-fee-bands.xml",
        &[]
    )]
    #[case::validate_then_set_not_null_and_a_primary_key_swap_using_index_under_lock_timeout_get_no_finding(
        "010-require-due-on-and-swap-copies-key.xml",
        &[]
    )]
    #[case::the_not_null_recipe_in_one_changeset_is_reported_only_for_its_backfill_update(
        "011-add-fines-reviewed-on.xml",
        &[(RuleId::Pgm302, 7)]
    )]
    #[case::dropping_a_foreign_key_column_is_reported_only_as_a_column_drop(
        "014-drop-returns-receipt-id.xml",
        &[(RuleId::Pgm009, 6)]
    )]
    #[case::dropping_a_table_made_by_select_into_gets_no_drop_table_finding_though_the_drop_after_it_does(
        "017-drop-retired-tables.xml",
        &[(RuleId::Pgm201, 7)]
    )]
    #[case::create_index_without_concurrently_in_a_changeset_that_runs_outside_a_transaction_is_reported(
        "018-index-lost-loans.xml",
        &[(RuleId::Pgm001, 6)]
    )]
    #[case::a_primary_key_dropped_without_naming_its_constraint_gets_no_finding_as_it_arrives_as_a_do_block(
        "019-drop-stamps-primary-key.xml",
        &[]
    )]
    #[case::dropping_a_column_of_a_primary_key_dropped_without_naming_it_is_reported_as_removing_the_key_though_the_key_is_gone(
        "020-drop-stamps-slot-id.xml",
        &[(RuleId::Pgm009, 6), (RuleId::Pgm011, 6)]
    )]
    #[case::changesets_guarded_by_dbms_preconditions_get_no_finding(
        "022-create-late-fees.xml",
        &[]
    )]
    #[case::a_changelog_file_included_twice_gets_no_finding("023-create-notices.xml", &[])]
    #[case::the_changesets_of_one_formatted_sql_file_are_each_reported_at_the_line_of_their_statement(
        "025-index-loans.sql",
        &[(RuleId::Pgm001, 4), (RuleId::Pgm001, 7)]
    )]
    fn linting_only_the_file_reports(
        #[case] file_name: &str,
        #[case] expected: &[(RuleId, usize)],
    ) {
        assert_eq!(reported(file_name), expected);
    }

    #[rstest::rstest]
    #[case::each_of_the_two_changesets_of_a_file_is_linted("005-create-waitlist.xml", [6, 22])]
    #[case::changesets_guarded_by_dbms_preconditions_are_both_linted_though_only_the_postgresql_one_runs_and_today_the_second_is_reported_at_the_line_of_the_first(
        "022-create-late-fees.xml",
        [6, 6]
    )]
    #[case::a_changelog_file_included_twice_is_linted_twice_though_liquibase_runs_its_changeset_once(
        "023-create-notices.xml",
        [6, 6]
    )]
    fn with_pgm402_enabled_too_every_unit_of_the_file_is_reported_for_its_create_without_if_not_exists(
        #[case] file_name: &str,
        #[case] lines: [usize; 2],
    ) {
        let mut config = default_config();
        config.rules.enabled.push(RuleId::Pgm402);

        assert_eq!(
            rules_and_lines(&lint_only_under(file_name, &config)),
            lines.map(|line| (RuleId::Pgm402, line))
        );
    }

    #[test]
    fn every_run_of_the_binary_warns_once_about_each_table_a_repeated_create_table_overwrites_whatever_file_is_changed()
     {
        let stderr = stderr_of_the_binary_linting_only("006-add-branch-contact-columns.xml");

        let about_an_overwritten_table: Vec<&str> = stderr
            .iter()
            .map(String::as_str)
            .filter(|line| line.contains("overwrites existing table"))
            .collect();
        let totals: Vec<&String> = stderr
            .iter()
            .filter(|line| {
                line.starts_with("pg-migration-lint: linted ") || line.ends_with(" finding(s)")
            })
            .collect();
        assert_eq!(
            about_an_overwritten_table,
            ["late_fees", "notices"].map(|table| format!(
                "Warning: CREATE TABLE `{table}` overwrites existing table in catalog. The \
                 table may have been dropped outside tracked migrations, or this is a duplicate \
                 definition."
            )),
            "{stderr:#?}"
        );
        assert_eq!(
            totals,
            [ONE_FILE_LINTED, "pg-migration-lint: 0 finding(s)"],
            "{stderr:#?}"
        );
    }

    #[test]
    fn a_not_null_identity_column_added_to_an_existing_table_is_reported_for_its_table_rewrite_only()
     {
        let findings = lint_only("002-add-scans-ordinal.xml");

        assert_eq!(rules_and_lines(&findings), [(RuleId::Pgm006, 6)]);
        assert_one_message_contains(
            &findings,
            RuleId::Pgm006,
            "Adding identity column 'ordinal' to 'scans' rewrites the whole table",
        );
    }

    #[test]
    fn an_enum_replaced_by_a_new_type_of_the_same_name_is_reported_as_a_change_from_the_type_to_itself()
     {
        let findings = lint_only("007-replace-loan-state-enum.xml");

        assert_eq!(
            rules_and_lines(&findings),
            [(RuleId::Pgm007, 6), (RuleId::Pgm007, 9)]
        );
        assert_one_message_contains(
            &findings,
            RuleId::Pgm007,
            "('state': loan_state → loan_state)",
        );
    }

    #[test]
    fn a_column_retyped_after_its_rename_in_the_same_changeset_is_reported_with_an_unknown_old_type()
     {
        let findings = lint_only("012-member-grades-as-integers.xml");

        assert_eq!(
            rules_and_lines(&findings),
            [(RuleId::Pgm007, 7), (RuleId::Pgm505, 6)]
        );
        assert_one_message_contains(&findings, RuleId::Pgm007, "('grade': unknown → int4)");
    }

    #[test]
    fn an_update_inside_the_with_of_an_insert_is_parsed_as_one_insert_and_gets_no_finding() {
        let statements = changeset("015-reset-enrolment-of-idle-members")
            .into_migration_unit()
            .statements;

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
    fn a_create_index_without_concurrently_in_a_sql_file_is_reported_on_its_line_of_that_file() {
        assert_eq!(
            changeset("021-index-members-email").changelog_file,
            Some(changelog_dir().join("021-index-members-email.xml"))
        );
        assert_eq!(
            reported("sql/index_members_email.sql"),
            [(RuleId::Pgm001, 1)]
        );
    }

    #[test]
    fn deletes_that_use_an_unresolved_changelog_property_are_reported_as_statements_that_fail_to_parse()
     {
        let changeset = changeset("024-delete-closed-branch");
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
}
