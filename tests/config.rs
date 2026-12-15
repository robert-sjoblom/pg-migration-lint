mod common;

use rstest::rstest;

fn findings_for_a_migration_that_splits_a_partition_into_quarters_in_a_project_whose_config_file_ends_with(
    rules_section: &str,
) -> Vec<String> {
    let project = common::copy_of_the_fixture("go-migrate-real-world");
    std::fs::write(
        project.path().join("pg-migration-lint.toml"),
        format!("[migrations]\npaths = [\"migrations\"]\n{rules_section}"),
    )
    .expect("write config");

    let output = common::run_lint_in(
        project.path(),
        &[
            "--changed-files",
            "migrations/000012_split_2026_into_quarters.up.sql",
        ],
    );

    common::severity_rule_and_line_of_each_text_finding(&output)
}

#[rstest]
#[case::without_a_rules_section_runs_the_rules_that_are_on_by_default(
    "",
    &[
        "CRITICAL PGM024 line 3",
        "CRITICAL PGM024 line 4",
        "MINOR PGM201 line 3",
        "MINOR PGM201 line 4",
    ]
)]
#[case::disabled_takes_away_the_findings_of_that_rule_only(
    "\n[rules]\ndisabled = [\"PGM024\"]\n",
    &["MINOR PGM201 line 3", "MINOR PGM201 line 4"]
)]
#[case::enabled_adds_the_findings_of_that_opt_in_rule_only(
    "\n[rules]\nenabled = [\"PGM401\"]\n",
    &[
        "CRITICAL PGM024 line 3",
        "CRITICAL PGM024 line 4",
        "MINOR PGM201 line 3",
        "MINOR PGM201 line 4",
        "MINOR PGM401 line 3",
        "MINOR PGM401 line 4",
    ]
)]
#[case::disabled_and_enabled_in_one_file_each_change_their_own_rules(
    "\n[rules]\ndisabled = [\"PGM201\"]\nenabled = [\"PGM401\", \"PGM402\"]\n",
    &[
        "CRITICAL PGM024 line 3",
        "CRITICAL PGM024 line 4",
        "MINOR PGM401 line 3",
        "MINOR PGM401 line 4",
        "MINOR PGM402 line 6",
    ]
)]
fn the_rules_section_of_a_config_file_decides_which_rules_report_a_migration(
    #[case] rules_section: &str,
    #[case] expected: &[&str],
) {
    assert_eq!(
        findings_for_a_migration_that_splits_a_partition_into_quarters_in_a_project_whose_config_file_ends_with(
            rules_section
        ),
        expected
    );
}

#[test]
fn a_replayed_file_with_a_statement_that_fails_to_parse_is_warned_about_and_has_no_finding() {
    let run = common::lint_fixture_run(
        "parse-failures",
        &["V009__grant_to_placeholder_role.sql"],
        &common::every_rule(),
    );

    let about_the_first_failure: Vec<&String> = run
        .warnings
        .iter()
        .filter(|warning| warning.contains("V002__create_notes.sql' line 2"))
        .collect();
    assert_eq!(about_the_first_failure.len(), 1, "{:?}", run.warnings);
    assert!(
        run.findings.iter().all(|finding| finding
            .file
            .ends_with("V009__grant_to_placeholder_role.sql")),
        "{}",
        common::format_findings(&run.findings)
    );
}
