mod common;

#[cfg(feature = "bridge-tests")]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::LazyLock;

    use pg_migration_lint::changed_files::ChangedFiles;
    use pg_migration_lint::input::liquibase_bridge::{BridgeLoader, resolve_source_paths};
    use pg_migration_lint::input::{MigrationHistory, RawMigrationUnit};
    use pg_migration_lint::paths::RunDirectories;
    use pg_migration_lint::pipeline::{LintRun, lint_history};
    use pg_migration_lint::rules::Severity;
    use pg_migration_lint::{Config, Finding, IrNode, RuleId};

    use super::common;

    fn bridge_jar_path() -> PathBuf {
        if let Ok(path) = std::env::var("BRIDGE_JAR_PATH") {
            PathBuf::from(path)
        } else {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("bridge/target/liquibase-bridge-1.0.0.jar")
        }
    }

    fn master_changelog_of(fixture_name: &str) -> PathBuf {
        common::fixture_repos()
            .join(fixture_name)
            .join("changelog/master.xml")
    }

    fn load_via_bridge(master_xml: &Path) -> Vec<RawMigrationUnit> {
        let base_dir = master_xml.parent().unwrap();
        let loader = BridgeLoader::new(bridge_jar_path());
        let mut raw_units = loader.load(master_xml).expect("Failed to load via bridge");
        resolve_source_paths(&mut raw_units, base_dir);
        raw_units
    }

    /// Runs `lint_history`, the function the binary runs, with every rule
    /// enabled on the units the bridge loaded from `master_xml`.
    /// `changed_changelogs` are files of the master changelog's directory;
    /// when empty, all units are linted.
    fn lint_loaded_units(
        raw_units: Vec<RawMigrationUnit>,
        master_xml: &Path,
        changed_changelogs: &[&str],
    ) -> Vec<Finding> {
        lint_loaded_units_under(
            raw_units,
            master_xml,
            changed_changelogs,
            &common::every_rule(),
        )
        .findings
    }

    /// [`lint_loaded_units`] under the rules of `config`.
    fn lint_loaded_units_under(
        raw_units: Vec<RawMigrationUnit>,
        master_xml: &Path,
        changed_changelogs: &[&str],
        config: &Config,
    ) -> LintRun {
        let mut config = config.clone();
        config.migrations.strategy = "liquibase".to_string();
        config.migrations.paths = vec![master_xml.to_path_buf()];

        let history = MigrationHistory {
            units: raw_units
                .into_iter()
                .map(|raw| raw.into_migration_unit())
                .collect(),
        };
        let directories = RunDirectories::new(&common::fixture_repos(), None);
        let changelog_dir = master_xml.parent().unwrap();
        let changed_files: Vec<PathBuf> = changed_changelogs
            .iter()
            .map(|changelog| changelog_dir.join(changelog))
            .collect();
        let changed_files = (!changed_files.is_empty())
            .then(|| ChangedFiles::given_on_the_command_line(&changed_files, &directories));

        let run = lint_history(
            history,
            &config,
            &directories,
            changed_files.as_ref(),
            &mut |_| {},
        );
        assert!(
            run.unmatched_changed_files.is_empty(),
            "changed changelogs that match no changeset: {:?}",
            run.unmatched_changed_files
        );
        run
    }

    fn lint_fixture_changelog(fixture_name: &str, changed_changelogs: &[&str]) -> Vec<Finding> {
        let master_xml = master_changelog_of(fixture_name);
        lint_loaded_units(
            load_via_bridge(&master_xml),
            &master_xml,
            changed_changelogs,
        )
    }

    fn lint_via_bridge(changed_changelogs: &[&str]) -> Vec<Finding> {
        lint_fixture_changelog("liquibase-xml", changed_changelogs)
    }

    fn sort_findings(findings: &mut [Finding]) {
        findings.sort_by(|a, b| {
            a.rule_id
                .cmp(&b.rule_id)
                .then_with(|| a.file.cmp(&b.file))
                .then_with(|| a.start_line.cmp(&b.start_line))
        });
    }

    static XML_FIXTURE_CHANGESETS: LazyLock<Vec<RawMigrationUnit>> =
        LazyLock::new(|| load_via_bridge(&master_changelog_of("liquibase-xml")));

    #[test]
    fn test_bridge_emits_a_unit_for_each_of_the_42_changesets_of_the_xml_fixture() {
        assert_eq!(XML_FIXTURE_CHANGESETS.len(), 42);
    }

    fn severity_rule_and_line_of_each_finding_in_only(
        xml_fixture_file: &str,
        config: &Config,
    ) -> Vec<(Severity, RuleId, usize)> {
        let run = lint_loaded_units_under(
            XML_FIXTURE_CHANGESETS.clone(),
            &master_changelog_of("liquibase-xml"),
            &[xml_fixture_file],
            config,
        );
        assert_eq!(
            run.linted_files.summary(),
            "pg-migration-lint: linted 1 of 13 migration file(s)",
            "{xml_fixture_file}"
        );
        assert!(
            run.findings
                .iter()
                .all(|finding| finding.file.ends_with(xml_fixture_file)),
            "{:?}",
            run.findings
        );
        let mut reported: Vec<(Severity, RuleId, usize)> = run
            .findings
            .iter()
            .map(|finding| (finding.severity, finding.rule_id, finding.start_line))
            .collect();
        reported.sort_by_key(|(_severity, rule, line)| (*rule, *line));
        reported
    }

    #[rstest::rstest]
    #[case::tables_created_are_reported_for_their_timestamp_columns_and_a_json_column_and_not_for_an_integer_key_no_sequence_fills(
        "001-base-tables.xml",
        &[
            (Severity::Minor, RuleId::Pgm101, 7),
            (Severity::Minor, RuleId::Pgm101, 26),
            (Severity::Minor, RuleId::Pgm101, 45),
            (Severity::Minor, RuleId::Pgm106, 64),
        ]
    )]
    #[case::tables_created_with_their_indexes_and_an_indexed_foreign_key_are_reported_for_their_timestamp_columns_only(
        "002-orders.xml",
        &[
            (Severity::Minor, RuleId::Pgm101, 7),
            (Severity::Minor, RuleId::Pgm101, 7),
            (Severity::Minor, RuleId::Pgm101, 32),
            (Severity::Minor, RuleId::Pgm101, 63),
        ]
    )]
    #[case::nullable_columns_added_to_existing_tables_one_with_a_literal_default_get_no_finding(
        "003-add-columns.xml",
        &[]
    )]
    #[case::each_create_index_on_an_existing_table_is_reported_for_lacking_concurrently(
        "004-create-indexes.xml",
        &[
            (Severity::Critical, RuleId::Pgm001, 13),
            (Severity::Critical, RuleId::Pgm001, 19),
            (Severity::Critical, RuleId::Pgm001, 26),
        ]
    )]
    #[case::each_foreign_key_added_to_an_existing_table_is_reported_for_lacking_not_valid_and_only_the_one_without_an_index_for_that(
        "005-add-fk.xml",
        &[
            (Severity::Critical, RuleId::Pgm014, 13),
            (Severity::Critical, RuleId::Pgm014, 22),
            (Severity::Critical, RuleId::Pgm014, 31),
            (Severity::Major, RuleId::Pgm501, 13),
        ]
    )]
    #[case::a_table_is_reported_for_unique_not_null_in_place_of_a_primary_key_and_one_for_no_key_and_its_unindexed_foreign_key(
        "006-table-no-pk.xml",
        &[
            (Severity::Minor, RuleId::Pgm101, 11),
            (Severity::Major, RuleId::Pgm501, 28),
            (Severity::Major, RuleId::Pgm502, 27),
            (Severity::Info, RuleId::Pgm503, 11),
        ]
    )]
    #[case::columns_that_default_to_now_and_foreign_keys_whose_columns_a_unique_constraint_holds_get_no_finding(
        "007-volatile-defaults.xml",
        &[]
    )]
    #[case::each_not_null_column_added_to_an_existing_table_without_a_default_is_reported_and_the_one_with_a_default_is_not(
        "008-add-not-null.xml",
        &[
            (Severity::Critical, RuleId::Pgm008, 13),
            (Severity::Critical, RuleId::Pgm008, 31),
        ]
    )]
    #[case::raw_sql_check_constraints_without_not_valid_and_a_primary_key_without_using_index_are_reported_and_the_concurrent_index_is_not(
        "009-raw-sql.xml",
        &[
            (Severity::Critical, RuleId::Pgm015, 7),
            (Severity::Critical, RuleId::Pgm015, 10),
            (Severity::Critical, RuleId::Pgm015, 36),
            (Severity::Critical, RuleId::Pgm016, 29),
        ]
    )]
    #[case::drops_a_truncate_cascade_a_primary_key_without_using_index_and_an_index_that_duplicates_an_earlier_one(
        "010-cleanup.xml",
        &[
            (Severity::Major, RuleId::Pgm002, 7),
            (Severity::Critical, RuleId::Pgm016, 31),
            (Severity::Minor, RuleId::Pgm201, 17),
            (Severity::Minor, RuleId::Pgm201, 26),
            (Severity::Major, RuleId::Pgm203, 12),
            (Severity::Minor, RuleId::Pgm508, 38),
        ]
    )]
    #[case::a_timestamp_and_a_char_column_are_reported_and_the_money_column_liquibase_writes_as_decimal_is_not(
        "011-dont-do-this-types.xml",
        &[
            (Severity::Minor, RuleId::Pgm101, 7),
            (Severity::Minor, RuleId::Pgm103, 14),
        ]
    )]
    #[case::a_file_whose_suppress_file_comment_names_both_rules_it_breaks_gets_no_finding(
        "012-suppressed.xml",
        &[]
    )]
    #[case::create_table_if_not_exists_for_an_existing_and_for_a_new_table_gets_no_finding(
        "013-if-not-exists.xml",
        &[]
    )]
    fn test_bridge_linting_only_the_xml_fixture_file_under_the_default_rules_reports(
        #[case] file_name: &str,
        #[case] expected: &[(Severity, RuleId, usize)],
    ) {
        assert_eq!(
            severity_rule_and_line_of_each_finding_in_only(file_name, &Config::default()),
            expected
        );
    }

    #[test]
    fn test_bridge_with_pgm403_enabled_too_create_table_if_not_exists_is_reported_for_the_existing_table_only()
     {
        let mut config = Config::default();
        config.rules.enabled.push(RuleId::Pgm403);

        assert_eq!(
            severity_rule_and_line_of_each_finding_in_only("013-if-not-exists.xml", &config),
            [(Severity::Minor, RuleId::Pgm403, 12)]
        );
    }

    const SUPPRESS_FILE_COMMENT_OF_THE_XML_FIXTURE: &str =
        "<!-- pgm-lint:suppress-file PGM001,PGM502 -->";

    const XML_FIXTURE_FILES: [&str; 14] = [
        "master.xml",
        "001-base-tables.xml",
        "002-orders.xml",
        "003-add-columns.xml",
        "004-create-indexes.xml",
        "005-add-fk.xml",
        "006-table-no-pk.xml",
        "007-volatile-defaults.xml",
        "008-add-not-null.xml",
        "009-raw-sql.xml",
        "010-cleanup.xml",
        "011-dont-do-this-types.xml",
        "012-suppressed.xml",
        "013-if-not-exists.xml",
    ];

    fn lint_only_the_suppressed_changelog_of_the_xml_fixture_with_its_comment_replaced_by(
        comment: &str,
    ) -> std::process::Output {
        let repo = copy_of_edited_fixture_changelog(
            "liquibase-xml",
            &XML_FIXTURE_FILES,
            |name, content| {
                if name == "012-suppressed.xml" {
                    assert!(content.contains(SUPPRESS_FILE_COMMENT_OF_THE_XML_FIXTURE));
                    content.replace(SUPPRESS_FILE_COMMENT_OF_THE_XML_FIXTURE, comment)
                } else {
                    content
                }
            },
            repo_with_bridge_config_and_an_xml_master,
        );

        run_lint_in(
            repo.path(),
            &["--changed-files", "changelog/012-suppressed.xml"],
        )
    }

    #[rstest::rstest]
    #[case::both_rules_as_the_fixture_has_it(SUPPRESS_FILE_COMMENT_OF_THE_XML_FIXTURE, &[])]
    #[case::only_pgm001(
        "<!-- pgm-lint:suppress-file PGM001 -->",
        &["MAJOR PGM502 line 21"]
    )]
    #[case::no_rule(
        "<!-- no suppression -->",
        &["CRITICAL PGM001 line 11", "MAJOR PGM502 line 21"]
    )]
    fn test_bridge_binary_reports_of_the_suppressed_xml_changelog_what_its_suppress_file_comment_does_not_name(
        #[case] comment: &str,
        #[case] expected: &[&str],
    ) {
        let output =
            lint_only_the_suppressed_changelog_of_the_xml_fixture_with_its_comment_replaced_by(
                comment,
            );

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(
            common::severity_rule_and_line_of_each_text_finding(&output),
            expected,
            "{output:?}"
        );
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("pg-migration-lint: linted 1 of 13 migration file(s)"),
            "{output:?}"
        );
    }

    #[test]
    fn test_bridge_lint_all_findings() {
        let mut findings = lint_via_bridge(&[]);
        sort_findings(&mut findings);

        insta::assert_yaml_snapshot!(findings, {
            "[].file" => insta::dynamic_redaction(|value, _path| {
                let s = value.as_str().unwrap();
                let filename = std::path::Path::new(s).file_name().unwrap().to_str().unwrap();
                filename.to_string()
            })
        });
    }

    #[test]
    fn test_bridge_lint_004_only() {
        let mut findings = lint_via_bridge(&["004-create-indexes.xml"]);
        sort_findings(&mut findings);

        insta::assert_yaml_snapshot!(findings, {
            "[].file" => insta::dynamic_redaction(|value, _path| {
                let s = value.as_str().unwrap();
                let filename = std::path::Path::new(s).file_name().unwrap().to_str().unwrap();
                filename.to_string()
            })
        });
    }

    #[test]
    fn test_bridge_lint_005_only() {
        let mut findings = lint_via_bridge(&["005-add-fk.xml"]);
        sort_findings(&mut findings);

        insta::assert_yaml_snapshot!(findings, {
            "[].file" => insta::dynamic_redaction(|value, _path| {
                let s = value.as_str().unwrap();
                let filename = std::path::Path::new(s).file_name().unwrap().to_str().unwrap();
                filename.to_string()
            })
        });
    }

    #[test]
    fn test_bridge_lint_006_only() {
        let mut findings = lint_via_bridge(&["006-table-no-pk.xml"]);
        sort_findings(&mut findings);

        insta::assert_yaml_snapshot!(findings, {
            "[].file" => insta::dynamic_redaction(|value, _path| {
                let s = value.as_str().unwrap();
                let filename = std::path::Path::new(s).file_name().unwrap().to_str().unwrap();
                filename.to_string()
            })
        });
    }

    #[test]
    fn test_bridge_lint_008_only() {
        let mut findings = lint_via_bridge(&["008-add-not-null.xml"]);
        sort_findings(&mut findings);

        insta::assert_yaml_snapshot!(findings, {
            "[].file" => insta::dynamic_redaction(|value, _path| {
                let s = value.as_str().unwrap();
                let filename = std::path::Path::new(s).file_name().unwrap().to_str().unwrap();
                filename.to_string()
            })
        });
    }

    #[test]
    fn test_bridge_lint_010_only() {
        let mut findings = lint_via_bridge(&["010-cleanup.xml"]);
        sort_findings(&mut findings);

        // The plain DROP INDEX / DROP TABLE should trigger PGM401
        let pgm401: Vec<_> = findings
            .iter()
            .filter(|f| f.rule_id.as_str() == "PGM401")
            .collect();
        assert_eq!(
            pgm401.len(),
            2,
            "Expected exactly 2 PGM401 findings (DROP INDEX + DROP TABLE without IF EXISTS).\n\
         The IF EXISTS variants must NOT fire.\nAll findings: {:?}",
            findings
                .iter()
                .map(|f| format!("{}: {}", f.rule_id, f.message))
                .collect::<Vec<_>>()
        );

        let pgm203_bridge: Vec<_> = findings
            .iter()
            .filter(|f| f.rule_id.as_str() == "PGM203")
            .collect();
        assert_eq!(
            pgm203_bridge.len(),
            1,
            "Expected exactly 1 PGM203 finding (TRUNCATE TABLE CASCADE on existing table).\nAll findings: {:?}",
            findings
                .iter()
                .map(|f| format!("{}: {}", f.rule_id, f.message))
                .collect::<Vec<_>>()
        );
        assert_eq!(pgm203_bridge[0].severity, Severity::Major);

        insta::assert_yaml_snapshot!(findings, {
            "[].file" => insta::dynamic_redaction(|value, _path| {
                let s = value.as_str().unwrap();
                let filename = std::path::Path::new(s).file_name().unwrap().to_str().unwrap();
                filename.to_string()
            })
        });
    }

    #[test]
    fn test_bridge_multi_schema_all_findings() {
        let mut findings = lint_fixture_changelog("liquibase-multi-schema", &[]);
        sort_findings(&mut findings);
        let findings = common::normalize_findings(findings, "liquibase-multi-schema");
        insta::assert_yaml_snapshot!(findings);
    }

    // --- Fresh repo tests (all changesets changed, no prior history) ---

    fn lint_bridge_fresh(changed_changelogs: &[&str]) -> Vec<Finding> {
        lint_run_of_the_fresh_fixture(changed_changelogs).findings
    }

    fn lint_run_of_the_fresh_fixture(changed_changelogs: &[&str]) -> LintRun {
        let master_xml = master_changelog_of("liquibase-fresh");
        lint_loaded_units_under(
            load_via_bridge(&master_xml),
            &master_xml,
            changed_changelogs,
            &common::every_rule(),
        )
    }

    fn rule_file_name_and_line_of_each_finding(run: &LintRun) -> Vec<(RuleId, String, usize)> {
        let mut reported: Vec<(RuleId, String, usize)> = run
            .findings
            .iter()
            .map(|finding| {
                let file_name = finding.file.file_name().expect("a finding names a file");
                (
                    finding.rule_id,
                    file_name.to_string_lossy().into_owned(),
                    finding.start_line,
                )
            })
            .collect();
        reported.sort();
        reported
    }

    #[test]
    fn test_bridge_fresh_repo_with_its_only_included_changelog_changed_is_reported_for_the_create_table_without_if_not_exists_that_no_comment_suppresses()
     {
        let run = lint_run_of_the_fresh_fixture(&["001-base-tables.xml"]);

        assert_eq!(
            run.linted_files.summary(),
            "pg-migration-lint: linted 1 of 1 migration file(s)"
        );
        assert_eq!(
            rule_file_name_and_line_of_each_finding(&run),
            [(RuleId::Pgm402, "001-base-tables.xml".to_string(), 7)]
        );
    }

    #[test]
    fn test_bridge_suppress_comment_above_a_wrapped_changeset_covers_all_its_statements() {
        let findings = lint_bridge_fresh(&[]);

        let pgm402_messages: Vec<&str> = findings
            .iter()
            .filter(|f| f.rule_id == RuleId::Pgm402)
            .map(|f| f.message.as_str())
            .collect();

        assert!(
            pgm402_messages.iter().any(|m| m.contains("users")),
            "PGM402 should fire for the users changeset, which has no suppress comment. Got:\n  {}",
            common::format_findings(&findings)
        );
        assert!(
            !pgm402_messages.iter().any(|m| m.contains("orders")),
            "PGM402 should be suppressed for both statements of the orders changeset. Got:\n  {}",
            common::format_findings(&findings)
        );
    }

    #[test]
    fn test_bridge_fresh_repo_with_only_its_master_changelog_changed_lints_no_file_as_each_changeset_is_of_the_included_file()
     {
        let master_xml = master_changelog_of("liquibase-fresh");
        let raw_units = load_via_bridge(&master_xml);
        let included_changelog = master_xml.with_file_name("001-base-tables.xml");

        assert_eq!(
            raw_units
                .iter()
                .map(|unit| (unit.id.as_str(), unit.source_file.as_path()))
                .collect::<Vec<_>>(),
            [
                ("001-create-users", included_changelog.as_path()),
                ("001-create-orders", included_changelog.as_path()),
            ]
        );

        let run = lint_run_of_the_fresh_fixture(&["master.xml"]);

        assert_eq!(
            run.linted_files.summary(),
            "pg-migration-lint: linted 0 of 1 migration file(s)"
        );
        assert_eq!(rule_file_name_and_line_of_each_finding(&run), []);
    }

    fn rollback_fixture_changelog() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/repos/liquibase-rollback/changelog/master.xml")
    }

    // 001-rollback-without-changes holds only a <rollback>, so it has no unit.
    const FORWARD_KEYWORDS_BY_ROLLBACK_FIXTURE_CHANGESET: [(&str, &str); 6] = [
        ("001-create-widgets", "CREATE TABLE"),
        ("001-index-widgets-name", "CREATE INDEX"),
        ("001-add-widgets-note", "ALTER TABLE"),
        ("001-add-widgets-price", "ALTER TABLE"),
        ("001-create-gadgets", "CREATE TABLE"),
        ("001-drop-gadgets", "DROP TABLE"),
    ];

    fn assert_units_hold_only_forward_sql(raw_units: Vec<RawMigrationUnit>) {
        let ids: Vec<&str> = raw_units.iter().map(|u| u.id.as_str()).collect();
        let forward_ids: Vec<&str> = FORWARD_KEYWORDS_BY_ROLLBACK_FIXTURE_CHANGESET
            .iter()
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(ids, forward_ids);

        for (unit, (id, forward_keywords)) in raw_units
            .into_iter()
            .zip(FORWARD_KEYWORDS_BY_ROLLBACK_FIXTURE_CHANGESET)
        {
            let sql = unit.sql.clone();
            assert!(
                !sql.contains("rollback_only"),
                "{id} holds rollback SQL:\n{sql}"
            );
            assert!(
                sql.starts_with(forward_keywords),
                "{id} should start with {forward_keywords}:\n{sql}"
            );
            let statements = unit.into_migration_unit().statements;
            assert_eq!(
                statements.len(),
                1,
                "{id} should hold only its forward statement:\n{sql}"
            );
            assert!(
                !matches!(statements[0].node, IrNode::Unparseable { .. }),
                "{id} should parse:\n{sql}"
            );
        }
    }

    #[test]
    fn test_bridge_units_hold_no_rollback_sql() {
        let raw_units = BridgeLoader::new(bridge_jar_path())
            .load(&rollback_fixture_changelog())
            .expect("Failed to load rollback fixture via bridge");

        assert_units_hold_only_forward_sql(raw_units);
    }

    const SEARCH_PATH_FIXTURE_FILES: [&str; 5] = [
        "shared-changelogs/db/migration/002b-create-payments.sql",
        "src/main/resources/db/changelog/db.changelog-master.yaml",
        "src/main/resources/db/changelog/001-create-accounts.sql",
        "src/main/resources/db/migration/002-create-invoices.sql",
        "src/main/resources/db/migration/003-index-invoices-account.sql",
    ];

    fn copy_of_search_path_fixture_with_config(
        liquibase_keys_and_later_tables: &str,
    ) -> tempfile::TempDir {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/repos/liquibase-search-path");
        let repo = tempfile::tempdir().expect("tempdir");
        for file in SEARCH_PATH_FIXTURE_FILES {
            let target = repo.path().join(file);
            std::fs::create_dir_all(target.parent().expect("parent")).expect("create dirs");
            std::fs::copy(fixture.join(file), target).expect("copy fixture file");
        }
        std::fs::write(
            repo.path().join("pg-migration-lint.toml"),
            format!(
                "[migrations]\n\
                 paths = [\"src/main/resources/db/changelog/db.changelog-master.yaml\"]\n\
                 strategy = \"liquibase\"\n\
                 [liquibase]\n{liquibase_keys_and_later_tables}"
            ),
        )
        .expect("write config");
        repo
    }

    fn bridge_with_search_path() -> String {
        format!(
            "strategy = \"bridge\"\nbridge_jar_path = {:?}\nsearch_paths = [\"src/main/resources\"]\n",
            bridge_jar_path()
        )
    }

    /// The linter binary. A nextest archive run on another machine names it
    /// at run time; the path compiled in is the build machine's.
    fn lint_binary() -> std::path::PathBuf {
        std::env::var_os("CARGO_BIN_EXE_pg-migration-lint")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(env!("CARGO_BIN_EXE_pg-migration-lint")))
    }

    fn run_lint_in(repo: &std::path::Path, args: &[&str]) -> std::process::Output {
        std::process::Command::new(lint_binary())
            .args(args)
            .args(["--format", "text", "--fail-on", "none"])
            .current_dir(repo)
            .output()
            .expect("failed to execute pg-migration-lint binary")
    }

    /// The rule and file of each finding of a text report, whose headings
    /// read `SEVERITY RULE path:line`.
    fn reported_rules_and_files(output: &std::process::Output) -> Vec<(String, String)> {
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with(' '))
            .map(|heading| {
                let mut parts = heading.splitn(3, ' ');
                let rule = parts.nth(1).expect("rule");
                let location = parts.next().expect("location");
                let (path, _line) = location.rsplit_once(':').expect("path:line");
                (rule.to_string(), path.to_string())
            })
            .collect()
    }

    fn linted_files_lines_of(output: &std::process::Output) -> Vec<String> {
        String::from_utf8_lossy(&output.stderr)
            .lines()
            .filter(|line| line.starts_with("pg-migration-lint: linted "))
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn test_bridge_search_path_changed_file_under_the_resource_root_is_the_only_file_linted() {
        let repo = copy_of_search_path_fixture_with_config(&bridge_with_search_path());
        let changed = "src/main/resources/db/changelog/001-create-accounts.sql";

        let output = run_lint_in(repo.path(), &["--changed-files", changed]);

        assert_eq!(
            reported_rules_and_files(&output),
            [("PGM101".to_string(), changed.to_string())]
        );
    }

    #[test]
    fn test_bridge_search_path_file_of_an_include_all_is_reported_by_its_path_on_disk() {
        let repo = copy_of_search_path_fixture_with_config(&bridge_with_search_path());
        let changed = "src/main/resources/db/migration/003-index-invoices-account.sql";

        let output = run_lint_in(repo.path(), &["--changed-files", changed]);

        assert_eq!(
            reported_rules_and_files(&output),
            [("PGM001".to_string(), changed.to_string())]
        );
    }

    #[test]
    fn test_bridge_search_path_every_file_is_reported_by_its_path_on_disk() {
        let repo = copy_of_search_path_fixture_with_config(&format!(
            "{}[rules]\nenabled = [\"PGM402\"]\n",
            bridge_with_search_path()
        ));

        let output = run_lint_in(repo.path(), &[]);

        assert_eq!(
            reported_findings(&output),
            [
                finding(
                    "PGM101",
                    "src/main/resources/db/changelog/001-create-accounts.sql",
                    4
                ),
                finding(
                    "PGM402",
                    "src/main/resources/db/changelog/001-create-accounts.sql",
                    4
                ),
                finding(
                    "PGM402",
                    "src/main/resources/db/migration/002-create-invoices.sql",
                    4
                ),
                finding(
                    "PGM402",
                    "src/main/resources/db/migration/003-index-invoices-account.sql",
                    4
                ),
            ],
            "{output:?}"
        );
        assert_eq!(
            linted_files_lines_of(&output),
            ["pg-migration-lint: linted 3 of 3 migration file(s)"],
            "{output:?}"
        );
    }

    #[test]
    fn test_bridge_without_search_paths_cannot_load_includes_relative_to_the_resource_root() {
        let repo = copy_of_search_path_fixture_with_config(&format!(
            "strategy = \"bridge\"\nbridge_jar_path = {:?}\n",
            bridge_jar_path()
        ));

        let output = run_lint_in(repo.path(), &[]);

        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("Bridge JAR exited with exit status: 1"),
            "{output:?}"
        );
    }

    fn files_loaded_from_two_search_paths() -> Vec<PathBuf> {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/repos/liquibase-search-path");
        let config = pg_migration_lint::config::LiquibaseConfig {
            bridge_jar_path: Some(bridge_jar_path()),
            search_paths: vec![
                fixture.join("src/main/resources"),
                fixture.join("shared-changelogs"),
            ],
            ..pg_migration_lint::config::LiquibaseConfig::default()
        };
        let master = fixture.join("src/main/resources/db/changelog/db.changelog-master.yaml");

        pg_migration_lint::input::liquibase_bridge::load_liquibase(&config, &[master])
            .expect("Failed to load the fixture from two search paths")
            .into_iter()
            .map(|unit| {
                unit.source_file
                    .strip_prefix(&fixture)
                    .expect("a file of the fixture")
                    .to_path_buf()
            })
            .collect()
    }

    const INCLUDE_ALL_MERGED_OVER_TWO_SEARCH_PATHS: [&str; 4] = [
        "src/main/resources/db/changelog/001-create-accounts.sql",
        "src/main/resources/db/migration/002-create-invoices.sql",
        "shared-changelogs/db/migration/002b-create-payments.sql",
        "src/main/resources/db/migration/003-index-invoices-account.sql",
    ];

    #[test]
    fn test_bridge_include_all_over_two_search_paths_is_merged_and_each_file_is_under_its_own() {
        assert_eq!(
            files_loaded_from_two_search_paths(),
            INCLUDE_ALL_MERGED_OVER_TWO_SEARCH_PATHS.map(PathBuf::from)
        );
    }

    fn lint_with_one_file_in_both_search_paths() -> std::process::Output {
        let repo = copy_of_search_path_fixture_with_config(&format!(
            "bridge_jar_path = {:?}\n{TWO_SEARCH_PATHS}",
            bridge_jar_path()
        ));
        let duplicate = repo
            .path()
            .join("shared-changelogs/db/changelog/001-create-accounts.sql");
        std::fs::create_dir_all(duplicate.parent().expect("parent")).expect("create dirs");
        std::fs::copy(
            repo.path()
                .join("src/main/resources/db/changelog/001-create-accounts.sql"),
            duplicate,
        )
        .expect("copy duplicate");

        run_lint_in(repo.path(), &[])
    }

    const TWO_SEARCH_PATHS: &str =
        "search_paths = [\"src/main/resources\", \"shared-changelogs\"]\n";

    #[test]
    fn test_bridge_changed_file_in_the_second_search_path_is_the_only_file_linted() {
        let repo = copy_of_search_path_fixture_with_config(&format!(
            "strategy = \"bridge\"\nbridge_jar_path = {:?}\n{TWO_SEARCH_PATHS}",
            bridge_jar_path()
        ));
        let changed = "shared-changelogs/db/migration/002b-create-payments.sql";

        let output = run_lint_in(repo.path(), &["--changed-files", changed]);

        assert_eq!(
            reported_rules_and_files(&output),
            [("PGM101".to_string(), changed.to_string())]
        );
    }

    fn lint_in_duplicate_file_mode_warn_with_a_second_accounts_file_that_pgm101_does_not_report()
    -> std::process::Output {
        let repo = copy_of_search_path_fixture_with_config(&format!(
            "bridge_jar_path = {:?}\n{TWO_SEARCH_PATHS}\
             pass_env = [\"LIQUIBASE_DUPLICATE_FILE_MODE\"]\n",
            bridge_jar_path()
        ));
        let duplicate = repo
            .path()
            .join("shared-changelogs/db/changelog/001-create-accounts.sql");
        std::fs::create_dir_all(duplicate.parent().expect("parent")).expect("create dirs");
        std::fs::write(
            duplicate,
            "--liquibase formatted sql\n\n--changeset dev:001-create-accounts\n\
             CREATE TABLE accounts (id bigint PRIMARY KEY);\n",
        )
        .expect("write duplicate");

        std::process::Command::new(lint_binary())
            .args(["--changed-files", ACCOUNTS_FILE_IN_THE_FIRST_SEARCH_PATH])
            .args(["--format", "text", "--fail-on", "none"])
            .env("LIQUIBASE_DUPLICATE_FILE_MODE", "WARN")
            .current_dir(repo.path())
            .output()
            .expect("failed to execute pg-migration-lint binary")
    }

    const ACCOUNTS_FILE_IN_THE_FIRST_SEARCH_PATH: &str =
        "src/main/resources/db/changelog/001-create-accounts.sql";

    #[test]
    fn test_bridge_duplicate_file_mode_warn_lints_the_file_of_the_first_search_path() {
        let output =
            lint_in_duplicate_file_mode_warn_with_a_second_accounts_file_that_pgm101_does_not_report();

        assert_eq!(
            reported_rules_and_files(&output),
            [(
                "PGM101".to_string(),
                ACCOUNTS_FILE_IN_THE_FIRST_SEARCH_PATH.to_string()
            )]
        );
    }

    #[test]
    fn test_bridge_file_found_in_two_search_paths_is_refused() {
        let output = lint_with_one_file_in_both_search_paths();

        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("001-create-accounts.sql"),
            "{output:?}"
        );
        assert!(
            !String::from_utf8_lossy(&output.stderr).contains("older than this release"),
            "a bridge that read the search paths is not suspected of being an older JAR: {output:?}"
        );
    }

    const LINE_NUMBER_FIXTURE_CHANGED_FILES: [&str; 3] = [
        "changelog/001-accounts.sql",
        "changelog/002-orders.yaml",
        "changelog/003-shipments.json",
    ];

    fn repo_with_bridge_config(changelog_files: &[(&str, &str)]) -> tempfile::TempDir {
        let repo = tempfile::tempdir().expect("tempdir");
        for (name, content) in changelog_files {
            let file = repo.path().join("changelog").join(name);
            std::fs::create_dir_all(file.parent().expect("changelog file has a parent"))
                .expect("create changelog dir");
            std::fs::write(file, content).expect("write changelog file");
        }
        std::fs::write(
            repo.path().join("pg-migration-lint.toml"),
            format!(
                "[migrations]\n\
                 paths = [\"changelog/master.yaml\"]\n\
                 strategy = \"liquibase\"\n\
                 [liquibase]\n\
                 strategy = \"bridge\"\n\
                 bridge_jar_path = {:?}\n",
                bridge_jar_path()
            ),
        )
        .expect("write config");
        repo
    }

    fn copy_of_fixture_changelog_with_bridge_config(
        fixture_repo: &str,
        changelog_files: &[&str],
    ) -> tempfile::TempDir {
        copy_of_edited_fixture_changelog(
            fixture_repo,
            changelog_files,
            |_name, content| content,
            repo_with_bridge_config,
        )
    }

    /// A copy of `changelog_files` of a fixture repo, each with the content
    /// `edit` gives it from its name and its content in the fixture, in the
    /// repo `repo_with_config` makes of them.
    fn copy_of_edited_fixture_changelog(
        fixture_repo: &str,
        changelog_files: &[&str],
        edit: impl Fn(&str, String) -> String,
        repo_with_config: fn(&[(&str, &str)]) -> tempfile::TempDir,
    ) -> tempfile::TempDir {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/repos")
            .join(fixture_repo)
            .join("changelog");
        let files: Vec<(String, String)> = changelog_files
            .iter()
            .map(|name| {
                let content =
                    std::fs::read_to_string(fixture.join(name)).expect("read fixture file");
                (name.to_string(), edit(name, content))
            })
            .collect();
        let files: Vec<(&str, &str)> = files
            .iter()
            .map(|(name, content)| (name.as_str(), content.as_str()))
            .collect();
        repo_with_config(&files)
    }

    fn copy_of_line_number_fixture_with_bridge_config() -> tempfile::TempDir {
        copy_of_fixture_changelog_with_bridge_config(
            "liquibase-line-numbers",
            &[
                "master.yaml",
                "000-customers.sql",
                "001-accounts.sql",
                "002-orders.yaml",
                "003-shipments.json",
            ],
        )
    }

    /// The lines of the findings of `rule` in `file`, from a text report
    /// whose headings read `SEVERITY RULE path:line`.
    fn reported_lines(output: &std::process::Output, rule: &str, file: &str) -> Vec<usize> {
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let heading_start = format!("{rule} {file}:");
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| !line.starts_with(' '))
            .filter_map(|heading| heading.split_once(' '))
            .filter_map(|(_severity, rest)| rest.strip_prefix(&heading_start))
            .map(|line| line.trim().parse().expect("a line number"))
            .collect()
    }

    fn lint_changed_files_of_the_line_number_fixture() -> std::process::Output {
        let repo = copy_of_line_number_fixture_with_bridge_config();
        run_lint_in(
            repo.path(),
            &[
                "--changed-files",
                &LINE_NUMBER_FIXTURE_CHANGED_FILES.join(","),
            ],
        )
    }

    #[test]
    fn test_bridge_formatted_sql_findings_are_on_the_lines_of_their_statements() {
        let output = lint_changed_files_of_the_line_number_fixture();

        assert_eq!(
            reported_lines(&output, "PGM001", "changelog/001-accounts.sql"),
            [45, 48],
            "{output:?}"
        );
        assert_eq!(
            reported_lines(&output, "PGM508", "changelog/001-accounts.sql"),
            [36, 41],
            "{output:?}"
        );
    }

    #[test]
    fn test_bridge_yaml_findings_are_on_the_lines_of_their_changes_and_sql_statements() {
        let output = lint_changed_files_of_the_line_number_fixture();

        assert_eq!(
            reported_lines(&output, "PGM001", "changelog/002-orders.yaml"),
            [44, 53],
            "{output:?}"
        );
    }

    #[test]
    fn test_bridge_json_findings_are_on_the_lines_of_their_changes() {
        let output = lint_changed_files_of_the_line_number_fixture();

        assert_eq!(
            reported_lines(&output, "PGM001", "changelog/003-shipments.json"),
            [53],
            "{output:?}"
        );
    }

    const MASTER_OF_CUSTOMERS_AND_INDEXES: &str = "\
databaseChangeLog:
  - include:
      file: 000-customers.sql
  - include:
      file: 001-indexes.sql
  - include:
      file: 002-indexes.yaml
";

    const CUSTOMERS_TABLE: &str = "\
--liquibase formatted sql

--changeset dev:create-customers
CREATE TABLE customers (id bigint PRIMARY KEY, name text, email text, city text);
";

    const FORMATTED_SQL_WITH_SUPPRESSIONS: &str = "\
--liquibase formatted sql

-- pgm-lint:suppress PGM001
--changeset dev:suppressed-as-a-whole
--comment: both statements are covered
CREATE INDEX customers_name_idx ON customers (name);
CREATE INDEX customers_email_idx ON customers (email);

--changeset dev:one-statement-suppressed
CREATE INDEX customers_city_idx ON customers (city);
-- pgm-lint:suppress PGM001
CREATE INDEX customers_city_name_idx ON customers (city, name);

--changeset dev:not-suppressed
CREATE INDEX customers_email_name_idx ON customers (email, name);
";

    const YAML_WITH_SUPPRESSIONS: &str = "\
databaseChangeLog:
  # pgm-lint:suppress PGM001
  - changeSet:
      id: suppressed-as-a-whole
      author: dev
      changes:
        - createIndex:
            indexName: customers_name_city_idx
            tableName: customers
            columns:
              - column:
                  name: name
              - column:
                  name: city
        - sql:
            sql: |
              CREATE INDEX customers_name_email_idx ON customers (name, email);
  - changeSet:
      id: one-change-suppressed
      author: dev
      changes:
        - createIndex:
            indexName: customers_email_city_idx
            tableName: customers
            columns:
              - column:
                  name: email
              - column:
                  name: city
        # pgm-lint:suppress PGM001
        - createIndex:
            indexName: customers_city_email_idx
            tableName: customers
            columns:
              - column:
                  name: city
              - column:
                  name: email
        # pgm-lint:suppress PGM001
        - sql:
            sql: CREATE INDEX customers_name_id_idx ON customers (name, id)
        - sql:
            sql: CREATE INDEX customers_id_city_idx ON customers (id, city)
";

    fn lint_changed_files_with_suppressions() -> std::process::Output {
        let repo = repo_with_bridge_config(&[
            ("master.yaml", MASTER_OF_CUSTOMERS_AND_INDEXES),
            ("000-customers.sql", CUSTOMERS_TABLE),
            ("001-indexes.sql", FORMATTED_SQL_WITH_SUPPRESSIONS),
            ("002-indexes.yaml", YAML_WITH_SUPPRESSIONS),
        ]);
        run_lint_in(
            repo.path(),
            &[
                "--changed-files",
                "changelog/001-indexes.sql,changelog/002-indexes.yaml",
            ],
        )
    }

    #[test]
    fn test_bridge_comment_above_a_formatted_sql_changeset_or_statement_suppresses_it() {
        let output = lint_changed_files_with_suppressions();

        assert_eq!(
            reported_lines(&output, "PGM001", "changelog/001-indexes.sql"),
            [10, 15],
            "{output:?}"
        );
    }

    #[test]
    fn test_bridge_comment_above_a_yaml_change_set_or_change_suppresses_it() {
        let output = lint_changed_files_with_suppressions();

        assert_eq!(
            reported_lines(&output, "PGM001", "changelog/002-indexes.yaml"),
            [22, 43],
            "{output:?}"
        );
    }

    const MASTER_OF_CUSTOMERS_AND_MOVED_CHANGELOGS: &str = "\
databaseChangeLog:
  - include:
      file: 000-customers.sql
  - include:
      file: 001-indexes.sql
  - include:
      file: 002-indexes.xml
  - include:
      file: 003-indexes.yaml
";

    const FORMATTED_SQL_WITH_A_LOGICAL_FILE_PATH: &str = "\
--liquibase formatted sql logicalFilePath:legacy/001-indexes.sql

--changeset dev:index-customers-name-and-email
CREATE INDEX customers_name_idx ON customers (name);
-- pgm-lint:suppress PGM001
CREATE INDEX customers_email_idx ON customers (email);
";

    const XML_CHANGESETS_ONE_OF_THEM_SUPPRESSED: &str = "    \
    <changeSet id=\"index-customers-city\" author=\"dev\">
        <sql>CREATE INDEX customers_city_idx ON customers (city)</sql>
    </changeSet>
    <!-- pgm-lint:suppress PGM001 -->
    <changeSet id=\"index-customers-city-name\" author=\"dev\">
        <sql>CREATE INDEX customers_city_name_idx ON customers (city, name)</sql>
    </changeSet>
</databaseChangeLog>
";

    const YAML_WITH_A_LOGICAL_FILE_PATH: &str = "\
databaseChangeLog:
  - logicalFilePath: legacy/003-indexes.yaml
  - changeSet:
      id: index-customers-email-name
      author: dev
      changes:
        - sql:
            sql: CREATE INDEX customers_email_name_idx ON customers (email, name)
        # pgm-lint:suppress PGM001
        - sql:
            sql: CREATE INDEX customers_name_email_idx ON customers (name, email)
";

    const CHANGELOGS_WITH_A_LOGICAL_FILE_PATH: [&str; 3] = [
        "changelog/001-indexes.sql",
        "changelog/002-indexes.xml",
        "changelog/003-indexes.yaml",
    ];

    fn lint_changed_changelogs_that_set_a_logical_file_path() -> std::process::Output {
        let xml = format!(
            "{}{XML_CHANGESETS_ONE_OF_THEM_SUPPRESSED}",
            XML_CHANGELOG_HEADER.replace(
                "<databaseChangeLog ",
                "<databaseChangeLog logicalFilePath=\"legacy/002-indexes.xml\" "
            )
        );
        let repo = repo_with_bridge_config(&[
            ("master.yaml", MASTER_OF_CUSTOMERS_AND_MOVED_CHANGELOGS),
            ("000-customers.sql", CUSTOMERS_TABLE),
            ("001-indexes.sql", FORMATTED_SQL_WITH_A_LOGICAL_FILE_PATH),
            ("002-indexes.xml", &xml),
            ("003-indexes.yaml", YAML_WITH_A_LOGICAL_FILE_PATH),
        ]);
        run_lint_in(
            repo.path(),
            &[
                "--changed-files",
                &CHANGELOGS_WITH_A_LOGICAL_FILE_PATH.join(","),
            ],
        )
    }

    #[test]
    fn test_bridge_changed_changelog_that_sets_a_logical_file_path_is_linted_on_the_lines_of_its_file()
     {
        let output = lint_changed_changelogs_that_set_a_logical_file_path();

        let unsuppressed_lines = CHANGELOGS_WITH_A_LOGICAL_FILE_PATH
            .map(|changelog| reported_lines(&output, "PGM001", changelog));
        assert_eq!(unsuppressed_lines, [[4], [6], [8]], "{output:?}");
    }

    #[test]
    fn test_bridge_nothing_is_reported_under_a_logical_file_path_and_no_changed_file_is_left_out() {
        let output = lint_changed_changelogs_that_set_a_logical_file_path();

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!stdout.contains("legacy/"), "{stdout}");
        assert!(
            !stderr.contains("no changeset was loaded from it"),
            "{stderr}"
        );
    }

    const MASTER_OF_CUSTOMERS_AND_ONE_XML_CHANGELOG: &str = "\
databaseChangeLog:
  - include:
      file: 000-customers.sql
  - include:
      file: 002-indexes.xml
";

    #[rstest::rstest]
    #[case::with_the_classpath_prefix("classpath:002-indexes.xml")]
    #[case::with_the_classpath_prefix_and_a_slash("classpath:/002-indexes.xml")]
    #[case::with_a_leading_slash("/002-indexes.xml")]
    #[case::through_another_directory("elsewhere/../002-indexes.xml")]
    fn test_bridge_changed_changelog_recorded_under_its_own_path_in_another_spelling_is_linted(
        #[case] logical_file_path: &str,
    ) {
        let xml = format!(
            "{}{XML_CHANGESETS_ONE_OF_THEM_SUPPRESSED}",
            XML_CHANGELOG_HEADER.replace(
                "<databaseChangeLog ",
                &format!("<databaseChangeLog logicalFilePath=\"{logical_file_path}\" ")
            )
        );
        let repo = repo_with_bridge_config(&[
            ("master.yaml", MASTER_OF_CUSTOMERS_AND_ONE_XML_CHANGELOG),
            ("000-customers.sql", CUSTOMERS_TABLE),
            ("002-indexes.xml", &xml),
        ]);

        let output = run_lint_in(
            repo.path(),
            &["--changed-files", "changelog/002-indexes.xml"],
        );

        assert_eq!(
            reported_lines(&output, "PGM001", "changelog/002-indexes.xml"),
            [6],
            "{output:?}"
        );
    }

    fn skipped_change_fixture_changelog() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/repos/liquibase-skipped-change/changelog/master.yaml")
    }

    fn lint_changed_files_of_the_skipped_change_fixture(
        changed_files: &[&str],
    ) -> std::process::Output {
        let repo = copy_of_fixture_changelog_with_bridge_config(
            "liquibase-skipped-change",
            &[
                "master.yaml",
                "000-countries.xml",
                "001-regions.yaml",
                "002-country-indexes.json",
                "003-region-indexes.xml",
                "data/countries.csv",
                "data/regions.csv",
            ],
        );
        run_lint_in(repo.path(), &["--changed-files", &changed_files.join(",")])
    }

    #[test]
    fn test_bridge_changeset_with_a_load_data_keeps_its_create_table_and_create_index() {
        let raw_units = BridgeLoader::new(bridge_jar_path())
            .load(&skipped_change_fixture_changelog())
            .expect("Failed to load via bridge");

        let unit = raw_units
            .into_iter()
            .find(|unit| unit.id == "create-and-load-countries")
            .expect("create-and-load-countries is emitted by the bridge")
            .into_migration_unit();

        assert!(
            matches!(
                unit.statements
                    .iter()
                    .map(|statement| &statement.node)
                    .collect::<Vec<_>>()[..],
                [IrNode::CreateTable(_), IrNode::CreateIndex(_)]
            ),
            "Got: {:#?}",
            unit.statements
        );
    }

    #[test]
    fn test_bridge_table_created_beside_a_load_data_is_not_reported_as_never_seen_created() {
        let output =
            lint_changed_files_of_the_skipped_change_fixture(&["changelog/001-regions.yaml"]);

        assert_eq!(
            reported_lines(&output, "PGM001", "changelog/001-regions.yaml"),
            [49],
            "{output:?}"
        );
        assert!(
            !String::from_utf8_lossy(&output.stdout).contains("has not seen"),
            "{output:?}"
        );
    }

    #[test]
    fn test_bridge_json_findings_around_a_skipped_change_are_on_the_lines_of_their_changes() {
        let output = lint_changed_files_of_the_skipped_change_fixture(&[
            "changelog/002-country-indexes.json",
        ]);

        assert_eq!(
            reported_lines(&output, "PGM001", "changelog/002-country-indexes.json"),
            [9, 26],
            "{output:?}"
        );
    }

    #[test]
    fn test_bridge_xml_findings_around_a_skipped_change_follow_the_change_set_line() {
        let output =
            lint_changed_files_of_the_skipped_change_fixture(&["changelog/003-region-indexes.xml"]);

        assert_eq!(
            reported_lines(&output, "PGM001", "changelog/003-region-indexes.xml"),
            [7, 8],
            "{output:?}"
        );
    }

    #[test]
    fn test_bridge_skipped_change_is_named_with_its_changeset_on_stderr() {
        let output =
            lint_changed_files_of_the_skipped_change_fixture(&["changelog/001-regions.yaml"]);

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.lines().any(|line| line
                == "[bridge] Warning: Skipped change 'loadData' of changeset 'reload-and-index-countries' \
                    (001-regions.yaml): the bridge does not read the file data/countries.csv, \
                    so the SQL of the change is not known"),
            "{stderr}"
        );
    }

    const SQL_FILE_FIXTURE_FILES: [&str; 17] = [
        "master.yaml",
        "001-create-members-and-loans.xml",
        "002-index-members.xml",
        "003-reports.yaml",
        "004-index-loans.xml",
        "005-reservations-and-fines.xml",
        "sql/002-index-members.sql",
        "sql/003-member-loan-count.sql",
        "sql/003-overdue-loans.sql",
        "sql/003-move-returned-loans.sql",
        "sql/004-index-loans-member.sql",
        "sql/004-index-loans-due-on.sql",
        "sql/004-index-loans-due-on.oracle.sql",
        "sql/005-create-reservations.sql",
        "sql/005-index-reservations.sql",
        "sql/005-index-fines.sql",
        "sql/unused.sql",
    ];

    fn sql_file_fixture_changelog() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/repos/liquibase-sql-file/changelog/master.yaml")
    }

    fn lint_changed_files_of_the_sql_file_fixture(changed_files: &[&str]) -> std::process::Output {
        let repo = copy_of_fixture_changelog_with_bridge_config(
            "liquibase-sql-file",
            &SQL_FILE_FIXTURE_FILES,
        );
        run_lint_in(repo.path(), &["--changed-files", &changed_files.join(",")])
    }

    /// The rule, file and line of each finding of a text report.
    fn reported_findings(output: &std::process::Output) -> Vec<(String, String, usize)> {
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let mut findings: Vec<(String, String, usize)> = String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with(' '))
            .map(|heading| {
                let mut parts = heading.splitn(3, ' ');
                let rule = parts.nth(1).expect("rule");
                let (path, line) = parts
                    .next()
                    .expect("location")
                    .rsplit_once(':')
                    .expect("path:line");
                (
                    rule.to_string(),
                    path.to_string(),
                    line.trim().parse().expect("a line number"),
                )
            })
            .collect();
        findings.sort();
        findings
    }

    fn finding(rule: &str, file: &str, line: usize) -> (String, String, usize) {
        (rule.to_string(), file.to_string(), line)
    }

    fn findings_of_the_index_members_sql_file() -> Vec<(String, String, usize)> {
        vec![
            finding("PGM001", "changelog/sql/002-index-members.sql", 3),
            finding("PGM001", "changelog/sql/002-index-members.sql", 8),
        ]
    }

    #[test]
    fn test_bridge_changed_sql_file_of_an_unchanged_changelog_is_linted_on_the_lines_of_the_sql_file()
     {
        let output =
            lint_changed_files_of_the_sql_file_fixture(&["changelog/sql/002-index-members.sql"]);

        assert_eq!(
            reported_findings(&output),
            findings_of_the_index_members_sql_file(),
            "{output:?}"
        );
    }

    #[test]
    fn test_bridge_unchanged_sql_file_of_a_changed_changelog_is_linted_and_reported_in_the_sql_file()
     {
        let output =
            lint_changed_files_of_the_sql_file_fixture(&["changelog/002-index-members.xml"]);

        assert_eq!(
            reported_findings(&output),
            findings_of_the_index_members_sql_file(),
            "{output:?}"
        );
        assert!(
            !String::from_utf8_lossy(&output.stderr).contains("matched no"),
            "{output:?}"
        );
    }

    #[test]
    fn test_bridge_sql_file_is_not_linted_when_neither_it_nor_its_changelog_is_changed() {
        let output = lint_changed_files_of_the_sql_file_fixture(&[
            "changelog/001-create-members-and-loans.xml",
        ]);

        assert_eq!(reported_findings(&output), [], "{output:?}");
        assert_eq!(
            linted_files_lines_of(&output),
            ["pg-migration-lint: linted 1 of 12 migration file(s)"],
            "{output:?}"
        );
    }

    #[test]
    fn test_bridge_changed_sql_file_that_no_changeset_names_is_not_linted() {
        let output = lint_changed_files_of_the_sql_file_fixture(&["changelog/sql/unused.sql"]);

        assert_eq!(reported_findings(&output), [], "{output:?}");
        assert_eq!(
            linted_files_lines_of(&output),
            ["pg-migration-lint: linted 0 of 12 migration file(s)"],
            "{output:?}"
        );
    }

    #[test]
    fn test_bridge_sql_file_of_a_changeset_outside_a_transaction_may_create_an_index_concurrently()
    {
        let output = lint_changed_files_of_the_sql_file_fixture(&["changelog/004-index-loans.xml"]);

        assert_eq!(
            reported_findings(&output),
            [finding(
                "PGM003",
                "changelog/sql/004-index-loans-due-on.sql",
                2
            )],
            "{output:?}"
        );
    }

    #[test]
    fn test_bridge_changes_around_a_sql_file_are_reported_in_the_changelog_and_its_statements_in_the_sql_file()
     {
        let output = lint_changed_files_of_the_sql_file_fixture(&["changelog/003-reports.yaml"]);

        assert_eq!(
            reported_findings(&output),
            [
                finding("PGM001", "changelog/003-reports.yaml", 29),
                finding("PGM302", "changelog/sql/003-move-returned-loans.sql", 4),
                finding("PGM502", "changelog/003-reports.yaml", 17),
            ],
            "{output:?}"
        );
    }

    #[test]
    fn test_bridge_foreign_key_of_one_sql_file_is_covered_by_the_index_of_the_next_changesets_sql_file()
     {
        let whole_changelog = lint_changed_files_of_the_sql_file_fixture(&[
            "changelog/005-reservations-and-fines.xml",
        ]);
        let only_the_file_with_the_key = lint_changed_files_of_the_sql_file_fixture(&[
            "changelog/sql/005-create-reservations.sql",
        ]);

        assert_eq!(
            reported_findings(&whole_changelog),
            [],
            "{whole_changelog:?}"
        );
        assert_eq!(
            reported_findings(&only_the_file_with_the_key),
            [],
            "{only_the_file_with_the_key:?}"
        );
        assert_eq!(
            linted_files_lines_of(&whole_changelog),
            ["pg-migration-lint: linted 4 of 12 migration file(s)"],
            "{whole_changelog:?}"
        );
        assert_eq!(
            linted_files_lines_of(&only_the_file_with_the_key),
            ["pg-migration-lint: linted 1 of 12 migration file(s)"],
            "{only_the_file_with_the_key:?}"
        );
    }

    #[test]
    fn test_bridge_changed_sql_file_may_index_the_table_its_changeset_creates_in_the_changelog() {
        let output =
            lint_changed_files_of_the_sql_file_fixture(&["changelog/sql/005-index-fines.sql"]);

        assert_eq!(reported_findings(&output), [], "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("linted 2 of "),
            "{output:?}"
        );
    }

    #[test]
    fn test_bridge_units_of_sql_files_name_the_file_and_the_changelog_and_parse() {
        let master = sql_file_fixture_changelog();
        let directory = master.parent().expect("the fixture has a directory");
        let mut raw_units = BridgeLoader::new(bridge_jar_path())
            .load(&master)
            .expect("Failed to load via bridge");
        resolve_source_paths(&mut raw_units, directory);

        let in_files: Vec<(String, PathBuf, Option<PathBuf>, usize)> = raw_units
            .into_iter()
            .filter(|unit| unit.changelog_file.is_some())
            .map(|unit| {
                let (id, file, changelog) = (
                    unit.id.clone(),
                    unit.source_file.clone(),
                    unit.changelog_file.clone(),
                );
                let statements = unit.into_migration_unit().statements;
                assert!(
                    statements
                        .iter()
                        .all(|statement| !matches!(statement.node, IrNode::Unparseable { .. })),
                    "{id}: {statements:#?}"
                );
                (id, file, changelog, statements[0].span.start_line)
            })
            .collect();

        let unit = |id: &str, sql_file: &str, changelog: &str, first_line: usize| {
            (
                id.to_string(),
                directory.join(sql_file),
                Some(directory.join(changelog)),
                first_line,
            )
        };
        assert_eq!(
            in_files,
            [
                unit(
                    "index-members",
                    "sql/002-index-members.sql",
                    "002-index-members.xml",
                    3
                ),
                unit(
                    "report-functions-and-views",
                    "sql/003-member-loan-count.sql",
                    "003-reports.yaml",
                    2
                ),
                unit(
                    "report-functions-and-views",
                    "sql/003-overdue-loans.sql",
                    "003-reports.yaml",
                    1
                ),
                unit(
                    "archive-loans",
                    "sql/003-move-returned-loans.sql",
                    "003-reports.yaml",
                    1
                ),
                unit(
                    "index-loans-member",
                    "sql/004-index-loans-member.sql",
                    "004-index-loans.xml",
                    1
                ),
                unit(
                    "index-loans-due-on",
                    "sql/004-index-loans-due-on.sql",
                    "004-index-loans.xml",
                    2
                ),
                unit(
                    "create-reservations",
                    "sql/005-create-reservations.sql",
                    "005-reservations-and-fines.xml",
                    1
                ),
                unit(
                    "index-reservations",
                    "sql/005-index-reservations.sql",
                    "005-reservations-and-fines.xml",
                    1
                ),
                unit(
                    "create-fines",
                    "sql/005-index-fines.sql",
                    "005-reservations-and-fines.xml",
                    1
                ),
            ]
        );
    }

    fn repo_with_a_sql_file_under_a_second_search_path() -> tempfile::TempDir {
        let repo = tempfile::tempdir().expect("tempdir");
        let write = |file: &str, content: &str| {
            let file = repo.path().join(file);
            std::fs::create_dir_all(file.parent().expect("a parent")).expect("create dirs");
            std::fs::write(file, content).expect("write file");
        };
        write(
            "src/main/resources/db/changelog/master.yaml",
            "databaseChangeLog:\n\
             \x20 - include:\n\
             \x20     file: db/changelog/001-create-parcels.yaml\n\
             \x20 - include:\n\
             \x20     file: db/changelog/002-index-parcels.yaml\n",
        );
        write(
            "src/main/resources/db/changelog/001-create-parcels.yaml",
            "databaseChangeLog:\n\
             \x20 - changeSet:\n\
             \x20     id: create-parcels\n\
             \x20     author: dev\n\
             \x20     changes:\n\
             \x20       - sql:\n\
             \x20           sql: CREATE TABLE parcels (id bigint PRIMARY KEY, depot text)\n",
        );
        write(
            "src/main/resources/db/changelog/002-index-parcels.yaml",
            "databaseChangeLog:\n\
             \x20 - changeSet:\n\
             \x20     id: index-parcels\n\
             \x20     author: dev\n\
             \x20     changes:\n\
             \x20       - sqlFile:\n\
             \x20           path: db/sql/index-parcels.sql\n",
        );
        write(
            "shared/db/sql/index-parcels.sql",
            "\nCREATE INDEX parcels_depot_idx ON parcels (depot);\n",
        );
        write(
            "pg-migration-lint.toml",
            &format!(
                "[migrations]\n\
                 paths = [\"src/main/resources/db/changelog/master.yaml\"]\n\
                 strategy = \"liquibase\"\n\
                 [liquibase]\n\
                 strategy = \"bridge\"\n\
                 bridge_jar_path = {:?}\n\
                 search_paths = [\"src/main/resources\", \"shared\"]\n",
                bridge_jar_path()
            ),
        );
        repo
    }

    #[rstest::rstest]
    #[case::the_sql_file_is_changed("shared/db/sql/index-parcels.sql")]
    #[case::the_changelog_is_changed("src/main/resources/db/changelog/002-index-parcels.yaml")]
    fn test_bridge_sql_file_found_in_a_search_path_is_reported_by_its_path_on_disk(
        #[case] changed: &str,
    ) {
        let repo = repo_with_a_sql_file_under_a_second_search_path();

        let output = run_lint_in(repo.path(), &["--changed-files", changed]);

        assert_eq!(
            reported_findings(&output),
            [finding("PGM001", "shared/db/sql/index-parcels.sql", 2)],
            "{output:?}"
        );
    }

    #[rstest::rstest]
    #[case::sql_file("<sqlFile path=\"../../outside.sql\" relativeToChangelogFile=\"true\"/>")]
    #[case::create_procedure(
        "<createProcedure path=\"../../outside.sql\" relativeToChangelogFile=\"true\"/>"
    )]
    #[case::create_view(
        "<createView viewName=\"leak\" path=\"../../outside.sql\" relativeToChangelogFile=\"true\"/>"
    )]
    fn test_bridge_sql_file_outside_the_project_is_refused_and_nothing_of_it_is_shown(
        #[case] change: &str,
    ) {
        let parent = tempfile::tempdir().expect("tempdir");
        let repo = parent.path().join("repo");
        std::fs::create_dir_all(repo.join("changelog")).expect("create dirs");
        std::fs::write(
            parent.path().join("outside.sql"),
            "SELECT 'text-of-a-file-outside-the-project';\n",
        )
        .expect("write the file outside");
        std::fs::write(
            repo.join("changelog/master.xml"),
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                 <databaseChangeLog xmlns=\"http://www.liquibase.org/xml/ns/dbchangelog\"\n\
                 \x20   xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"\n\
                 \x20   xsi:schemaLocation=\"http://www.liquibase.org/xml/ns/dbchangelog\n\
                 \x20   http://www.liquibase.org/xml/ns/dbchangelog/dbchangelog-4.20.xsd\">\n\
                 <changeSet id=\"read\" author=\"mallory\">{change}</changeSet>\n\
                 </databaseChangeLog>\n"
            ),
        )
        .expect("write changelog");
        std::fs::write(
            repo.join("pg-migration-lint.toml"),
            format!(
                "[migrations]\npaths = [\"changelog/master.xml\"]\nstrategy = \"liquibase\"\n\
                 [liquibase]\nstrategy = \"bridge\"\nbridge_jar_path = {:?}\n",
                bridge_jar_path()
            ),
        )
        .expect("write config");

        let output = std::process::Command::new(lint_binary())
            .args(["--format", "text", "--fail-on", "none"])
            .current_dir(&repo)
            .output()
            .expect("failed to execute pg-migration-lint binary");

        let printed = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.status.code(), Some(2), "{printed}");
        assert!(printed.contains("refused to read '"), "{printed}");
        assert!(
            printed.contains("which is outside the project"),
            "{printed}"
        );
        assert!(
            !printed.contains("text-of-a-file-outside-the-project"),
            "{printed}"
        );
    }

    #[test]
    fn test_bridge_does_not_run_the_command_of_an_execute_command_change() {
        let repo = repo_with_bridge_config(&[("master.yaml", "databaseChangeLog: []\n")]);
        let marker = repo.path().join("command-ran");
        std::fs::write(
            repo.path().join("changelog/master.yaml"),
            format!(
                "databaseChangeLog:
  - changeSet:
      id: create-orders-and-run-a-command
      author: dev
      changes:
        - createTable:
            tableName: orders
            columns:
              - column:
                  name: id
                  type: bigint
        - executeCommand:
            executable: touch
            args:
              - arg:
                  value: {marker:?}
"
            ),
        )
        .expect("write changelog");

        let output = run_lint_in(repo.path(), &["--changed-files", "changelog/master.yaml"]);

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert!(!marker.exists(), "the command ran: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.lines().any(|line| line
                == "[bridge] Warning: Skipped change 'executeCommand' of changeset \
                    'create-orders-and-run-a-command' (master.yaml): the bridge does not run \
                    commands or custom code of a changelog; the change has no SQL"),
            "{stderr}"
        );
    }

    #[test]
    fn test_bridge_refuses_a_changelog_value_liquibase_would_construct_a_class_from() {
        let repo = repo_with_bridge_config(&[(
            "master.yaml",
            "databaseChangeLog:
  - changeSet:
      id: create-orders
      author: dev
      preConditions:
        - tableExists:
            tableName: 'orders!{java.lang.StringBuilder}'
      changes:
        - createTable:
            tableName: orders
            columns:
              - column:
                  name: id
                  type: bigint
",
        )]);

        let output = run_lint_in(repo.path(), &["--changed-files", "changelog/master.yaml"]);

        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(
                "Error processing changelog: master.yaml: the value \
                 'orders!{java.lang.StringBuilder}' has the form 'text!{class}', from which \
                 Liquibase constructs an object of that class; the bridge does not read a \
                 changelog that holds one. If the value is data, write its change as a sql \
                 change of two or more lines, or in a formatted SQL changelog"
            ),
            "{stderr}"
        );
    }

    #[test]
    fn test_bridge_include_written_with_the_classpath_prefix_ends_the_run_with_what_to_write() {
        let repo = repo_with_bridge_config(&[
            (
                "master.yaml",
                "databaseChangeLog:
  - include:
      file: classpath:000-customers.sql
",
            ),
            ("000-customers.sql", CUSTOMERS_TABLE),
        ]);

        let output = run_lint_in(repo.path(), &[]);

        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(
                "The Liquibase bridge refused the changelog ./changelog/master.yaml:\n\
                 [bridge] Error processing changelog: master.yaml: the path \
                 'classpath:000-customers.sql' was not found: the bridge does not resolve the \
                 classpath: prefix. Write the path without the prefix, '000-customers.sql', \
                 which Liquibase resolves the same way at run time. If the path is relative to \
                 a resource root that is not the directory of the master changelog, name that \
                 root in [liquibase] search_paths\n"
            ),
            "{stderr}"
        );
        assert!(!stderr.contains("Exception"), "{stderr}");
    }

    fn repo_with_bridge_config_and_an_xml_master(
        changelog_files: &[(&str, &str)],
    ) -> tempfile::TempDir {
        let repo = repo_with_bridge_config(changelog_files);
        std::fs::write(
            repo.path().join("pg-migration-lint.toml"),
            format!(
                "[migrations]\npaths = [\"changelog/master.xml\"]\nstrategy = \"liquibase\"\n\n\
                 [liquibase]\nbridge_jar_path = {:?}\n",
                bridge_jar_path()
            ),
        )
        .expect("write config");
        repo
    }

    fn assert_refused(repo: &tempfile::TempDir, refusal: &str) {
        let output = run_lint_in(repo.path(), &["--changed-files", "changelog/master.xml"]);

        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!(
                "The Liquibase bridge refused the changelog ./changelog/master.xml:\n\
                 [bridge] Error processing changelog: {refusal}"
            )),
            "{stderr}"
        );
    }

    const XML_CHANGELOG_HEADER: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<databaseChangeLog xmlns=\"http://www.liquibase.org/xml/ns/dbchangelog\"
    xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"
    xsi:schemaLocation=\"http://www.liquibase.org/xml/ns/dbchangelog
    http://www.liquibase.org/xml/ns/dbchangelog/dbchangelog-4.20.xsd\">
";

    #[test]
    fn test_bridge_xml_changelog_with_a_class_constructing_value_is_refused() {
        let repo = repo_with_bridge_config_and_an_xml_master(&[(
            "master.xml",
            &format!(
                "{XML_CHANGELOG_HEADER}    <changeSet id=\"create-orders\" author=\"dev\">
        <preConditions onFail=\"MARK_RAN\">
            <tableExists tableName=\"orders!{{java.lang.StringBuilder}}\"/>
        </preConditions>
        <createTable tableName=\"orders\">
            <column name=\"id\" type=\"bigint\"/>
        </createTable>
    </changeSet>
</databaseChangeLog>
"
            ),
        )]);

        assert_refused(
            &repo,
            "master.xml: the value 'orders!{java.lang.StringBuilder}' has the form 'text!{class}'",
        );
    }

    #[test]
    fn test_bridge_changelog_with_an_include_all_filter_is_refused() {
        let repo = repo_with_bridge_config_and_an_xml_master(&[(
            "master.xml",
            &format!(
                "{XML_CHANGELOG_HEADER}    <includeAll path=\"included\" \
                 filter=\"java.lang.StringBuilder\"/>
</databaseChangeLog>
"
            ),
        )]);
        let included = repo.path().join("changelog/included");
        std::fs::create_dir(&included).expect("create included dir");
        std::fs::write(
            included.join("001-orders.xml"),
            format!(
                "{XML_CHANGELOG_HEADER}    <changeSet id=\"create-orders\" author=\"dev\">
        <createTable tableName=\"orders\">
            <column name=\"id\" type=\"bigint\"/>
        </createTable>
    </changeSet>
</databaseChangeLog>
"
            ),
        )
        .expect("write included changelog");

        assert_refused(
            &repo,
            "the bridge does not load the class 'java.lang.StringBuilder' that an includeAll \
             names as its filter; the bridge does not read a changelog that names one",
        );
    }

    #[test]
    fn test_bridge_jar_exits_with_its_own_status_when_it_refuses_a_changelog() {
        let repo = repo_with_bridge_config(&[(
            "master.yaml",
            "databaseChangeLog:
  - changeSet:
      id: create-orders
      author: dev
      preConditions:
        - tableExists:
            tableName: 'orders!{java.lang.StringBuilder}'
",
        )]);

        let output = std::process::Command::new("java")
            .arg("-jar")
            .arg(bridge_jar_path())
            .arg("--changelog")
            .arg(repo.path().join("changelog/master.yaml"))
            .output()
            .expect("failed to execute java");

        assert_eq!(output.status.code(), Some(3), "{output:?}");
    }

    const VARIABLE_OF_THE_LINT_JOB: &str = "PGML_TEST_DEPLOY_TOKEN";
    const VALUE_OF_THE_VARIABLE: &str = "deploytokenvalue0x1";
    const SYSTEM_PROPERTY_OF_THE_JVM: &str = "pgml.test.signing.key";
    const VALUE_OF_THE_SYSTEM_PROPERTY: &str = "signingkeyvalue0x2";
    const VALUE_OF_HOME: &str = "homevalue0x3";

    /// A changelog that writes a variable of the lint job, a variable the
    /// JVM is started with and a system property of the JVM into the names
    /// of tables without a primary key, which findings quote, and into a
    /// changeset id, which the warning for an unfilled variable quotes.
    fn changelog_that_reads_the_environment() -> String {
        format!(
            "{XML_CHANGELOG_HEADER}    <changeSet id=\"create-${{JAVA_TOOL_OPTIONS}}-${{{variable}}}\" author=\"dev\">
        <createTable tableName=\"orders_${{{variable}}}_${{{lower_case_variable}}}\">
            <column name=\"id\" type=\"bigint\"/>
        </createTable>
    </changeSet>
    <changeSet id=\"create-invoices\" author=\"dev\">
        <createTable tableName=\"invoices_${{{property}}}\">
            <column name=\"id\" type=\"bigint\"/>
        </createTable>
    </changeSet>
    <changeSet id=\"create-archive\" author=\"dev\">
        <createTable tableName=\"archive_${{HOME}}\">
            <column name=\"id\" type=\"bigint\"/>
        </createTable>
    </changeSet>
</databaseChangeLog>
",
            variable = VARIABLE_OF_THE_LINT_JOB,
            lower_case_variable = VARIABLE_OF_THE_LINT_JOB.to_lowercase(),
            property = SYSTEM_PROPERTY_OF_THE_JVM,
        )
    }

    fn repo_whose_changelog_reads_the_environment(liquibase_keys: &str) -> tempfile::TempDir {
        let repo =
            repo_with_bridge_config(&[("master.xml", &changelog_that_reads_the_environment())]);
        std::fs::write(
            repo.path().join("pg-migration-lint.toml"),
            format!(
                "[migrations]\npaths = [\"changelog/master.xml\"]\nstrategy = \"liquibase\"\n\
                 [output]\ndir = \"reports\"\n\
                 [liquibase]\nstrategy = \"bridge\"\nbridge_jar_path = {:?}\n{liquibase_keys}",
                bridge_jar_path()
            ),
        )
        .expect("write config");
        repo
    }

    fn lint_with_the_variable_and_the_system_property_set(
        repo: &std::path::Path,
        format: &str,
    ) -> std::process::Output {
        std::process::Command::new(lint_binary())
            .args(["--changed-files", "changelog/master.xml"])
            .args(["--format", format, "--fail-on", "none"])
            .env(VARIABLE_OF_THE_LINT_JOB, VALUE_OF_THE_VARIABLE)
            .env("HOME", VALUE_OF_HOME)
            .env(
                "JAVA_TOOL_OPTIONS",
                format!("-D{SYSTEM_PROPERTY_OF_THE_JVM}={VALUE_OF_THE_SYSTEM_PROPERTY}"),
            )
            .current_dir(repo)
            .output()
            .expect("failed to execute pg-migration-lint binary")
    }

    /// Everything a run wrote: stdout, stderr and its report files. The
    /// JVM's own note of the options it was started with is left out: it
    /// repeats what the caller set, whatever the changelog holds.
    fn everything_written_by(output: &std::process::Output, repo: &std::path::Path) -> String {
        let mut written = String::from_utf8_lossy(&output.stdout).into_owned();
        written.extend(
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .filter(|line| !line.starts_with("[bridge] Picked up JAVA_TOOL_OPTIONS:"))
                .map(|line| format!("{line}\n")),
        );
        if let Ok(reports) = std::fs::read_dir(repo.join("reports")) {
            for report in reports {
                let report = report.expect("report file").path();
                written.push_str(&std::fs::read_to_string(report).expect("read report"));
            }
        }
        written
    }

    #[rstest::rstest]
    fn test_bridge_value_of_an_unlisted_variable_or_a_system_property_is_in_no_output(
        #[values("text", "sarif")] format: &str,
    ) {
        let repo = repo_whose_changelog_reads_the_environment("");

        let output = lint_with_the_variable_and_the_system_property_set(repo.path(), format);

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let written = everything_written_by(&output, repo.path());
        assert!(!written.contains(VALUE_OF_THE_VARIABLE), "{written}");
        assert!(!written.contains(VALUE_OF_THE_SYSTEM_PROPERTY), "{written}");
        assert!(!written.contains(VALUE_OF_HOME), "{written}");
        assert!(
            written.contains("${HOME}"),
            "the findings should quote the placeholder as it is written: {written}"
        );
        assert!(
            written.contains("${PGML_TEST_DEPLOY_TOKEN}"),
            "the findings should quote the placeholder as it is written: {written}"
        );
        assert_eq!(
            format == "sarif",
            repo.path().join("reports/findings.sarif").exists()
        );
    }

    #[test]
    fn test_bridge_unlisted_variable_a_changelog_reads_is_named_with_the_setting_on_stderr() {
        let repo = repo_whose_changelog_reads_the_environment("");

        let output = lint_with_the_variable_and_the_system_property_set(repo.path(), "text");

        let stderr = String::from_utf8_lossy(&output.stderr);
        let warnings: Vec<&str> = stderr
            .lines()
            .filter(|line| line.contains("not filled in"))
            .collect();
        assert_eq!(
            warnings,
            [
                "[bridge] Warning: the changelog reads ${pgml.test.signing.key}, which was not \
                 filled in: the bridge fills in no Java system property. Define \
                 'pgml.test.signing.key' as a property of the changelog",
                "Warning: changeset 'create-${JAVA_TOOL_OPTIONS}-${PGML_TEST_DEPLOY_TOKEN}' \
                 (./changelog/master.xml) holds ${PGML_TEST_DEPLOY_TOKEN}, which was not filled \
                 in. PGML_TEST_DEPLOY_TOKEN is an environment variable of this run, and a \
                 changelog reads an environment variable only when [liquibase] pass_env lists \
                 it: pass_env = [\"PGML_TEST_DEPLOY_TOKEN\"]",
                "Warning: changeset 'create-archive' (./changelog/master.xml) holds ${HOME}, \
                 which was not filled in. HOME is an environment variable of this run, and a \
                 changelog reads an environment variable only when [liquibase] pass_env lists \
                 it: pass_env = [\"HOME\"]",
            ],
            "{stderr}"
        );
    }

    #[test]
    fn test_bridge_variable_listed_in_pass_env_is_filled_in_and_the_system_property_is_not() {
        let repo =
            repo_whose_changelog_reads_the_environment("pass_env = [\"PGML_TEST_DEPLOY_TOKEN\"]\n");

        let output = lint_with_the_variable_and_the_system_property_set(repo.path(), "text");

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let written = everything_written_by(&output, repo.path());
        assert!(
            written.contains(&format!(
                "orders_{VALUE_OF_THE_VARIABLE}_{VALUE_OF_THE_VARIABLE}"
            )),
            "{written}"
        );
        assert!(!written.contains("${PGML_TEST_DEPLOY_TOKEN}"), "{written}");
        assert!(!written.contains(VALUE_OF_THE_SYSTEM_PROPERTY), "{written}");
        assert!(!written.contains(VALUE_OF_HOME), "{written}");
    }

    #[test]
    fn test_bridge_unlisted_variable_in_an_include_path_gets_a_hint_with_the_setting() {
        let repo = repo_with_bridge_config(&[(
            "master.yaml",
            "databaseChangeLog:\n  - include:\n      file: ${PGML_TEST_DEPLOY_TOKEN}/001.yaml\n",
        )]);

        let output = std::process::Command::new(lint_binary())
            .args(["--format", "text", "--fail-on", "none"])
            .env(VARIABLE_OF_THE_LINT_JOB, VALUE_OF_THE_VARIABLE)
            .current_dir(repo.path())
            .output()
            .expect("failed to execute pg-migration-lint binary");

        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.lines().any(|line| line
                == "Hint: ${PGML_TEST_DEPLOY_TOKEN} was not filled in. PGML_TEST_DEPLOY_TOKEN is \
                    an environment variable of this run, and a changelog reads an environment \
                    variable only when [liquibase] pass_env lists it: \
                    pass_env = [\"PGML_TEST_DEPLOY_TOKEN\"]"),
            "{stderr}"
        );
        assert!(!stderr.contains(VALUE_OF_THE_VARIABLE), "{stderr}");
    }

    /// A changelog under each name a tool might read unasked. Reading one
    /// fails: none of them is a changelog.
    const CHANGELOGS_NOBODY_ASKED_FOR: [&str; 4] = [
        "master.xml",
        "changelog.xml",
        "db.changelog-master.xml",
        "db.changelog-master.yaml",
    ];

    #[test]
    fn test_bridge_jar_answers_the_protocol_argument_with_its_protocol_and_reads_no_changelog() {
        let directory = tempfile::tempdir().expect("temp dir");
        for name in CHANGELOGS_NOBODY_ASKED_FOR {
            std::fs::write(directory.path().join(name), "this is not a changelog <")
                .expect("write file");
        }

        let output = std::process::Command::new("java")
            .env_remove("JAVA_TOOL_OPTIONS")
            .env_remove("JDK_JAVA_OPTIONS")
            .env_remove("_JAVA_OPTIONS")
            .arg("-jar")
            .arg(bridge_jar_path())
            .arg("--bridge-protocol")
            .current_dir(directory.path())
            .output()
            .expect("failed to execute java");

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "pg-migration-lint bridge protocol 3\n"
        );
        assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    }

    #[test]
    fn test_bridge_jar_takes_the_protocol_argument_only_alone() {
        let output = std::process::Command::new("java")
            .arg("-jar")
            .arg(bridge_jar_path())
            .args(["--bridge-protocol", "--changelog", "master.xml"])
            .output()
            .expect("failed to execute java");

        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    }

    fn lint_a_changelog_with_jvm_option_in(variable: &str, option: &str) -> std::process::Output {
        let repo = repo_whose_changelog_reads_the_environment("");

        std::process::Command::new(lint_binary())
            .args(["--changed-files", "changelog/master.xml"])
            .args(["--format", "text", "--fail-on", "none"])
            .env_remove("JAVA_TOOL_OPTIONS")
            .env_remove("JDK_JAVA_OPTIONS")
            .env_remove("_JAVA_OPTIONS")
            .env(variable, option)
            .current_dir(repo.path())
            .output()
            .expect("failed to execute pg-migration-lint binary")
    }

    #[rstest::rstest]
    #[case::log_in_java_tool_options("JAVA_TOOL_OPTIONS", "-Xlog:gc")]
    #[case::log_in_jdk_java_options("JDK_JAVA_OPTIONS", "-Xlog:gc")]
    #[case::flags_printed_by_the_vm("JAVA_TOOL_OPTIONS", "-XX:+PrintCommandLineFlags")]
    #[case::log_to_a_file_in_the_options_read_last("_JAVA_OPTIONS", "-Xlog:gc*:file=jvm-gc.log")]
    fn test_bridge_hotspot_option_that_prints_does_not_reach_the_stdout_the_linter_parses(
        #[case] variable: &str,
        #[case] option: &str,
    ) {
        let output = lint_a_changelog_with_jvm_option_in(variable, option);

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let report = String::from_utf8_lossy(&output.stdout);
        assert!(report.contains("PGM502 changelog/master.xml:6"), "{report}");
    }

    #[test]
    fn test_bridge_under_a_hotspot_jvm_that_logs_on_stdout_is_reported_with_its_stdout_and_not_called_an_older_jar()
     {
        let output = lint_a_changelog_with_jvm_option_in("_JAVA_OPTIONS", "-Xlog:gc");

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(
            stderr.contains(
                "The bridge prints only the JSON of the changesets on stdout, so something else \
                 printed there too. _JAVA_OPTIONS is set. Check it for an option that makes the \
                 JVM print on stdout, such as -Xlog in _JAVA_OPTIONS or a Java agent. The first \
                 lines of its stdout that are not blank:\n[bridge] ["
            ),
            "{stderr}"
        );
        assert!(stderr.contains("][info][gc] Using "), "{stderr}");
        assert!(!stderr.contains("older than this release"), "{stderr}");
    }

    #[test]
    fn test_bridge_jar_rejects_an_argument_it_does_not_know() {
        let output = std::process::Command::new("java")
            .arg("-jar")
            .arg(bridge_jar_path())
            .args(["--changelog", "master.xml", "--resource-root", "src"])
            .output()
            .expect("failed to execute java");

        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("Error: unknown argument '--resource-root'"),
            "{output:?}"
        );
    }

    /// A project directory with a bridge config (`master.xml` in
    /// `changelog/`), beside a directory that is not part of it.
    #[cfg(unix)]
    struct ProjectBesideOtherFiles {
        _temp: tempfile::TempDir,
        project: PathBuf,
        outside: PathBuf,
    }

    #[cfg(unix)]
    impl ProjectBesideOtherFiles {
        const SECRET_OF_THE_OUTSIDE_FILE: &str = "secretvalue0x7";

        fn with_master_changelog(changes_of_the_master: &str) -> Self {
            let temp = tempfile::tempdir().expect("tempdir");
            let base = std::fs::canonicalize(temp.path()).expect("canonical tempdir");
            let project = base.join("project");
            let outside = base.join("outside");
            std::fs::create_dir_all(project.join("changelog")).expect("create changelog dir");
            std::fs::create_dir_all(&outside).expect("create outside dir");
            let files = Self {
                _temp: temp,
                project,
                outside,
            };
            files.write_changelog("changelog/master.xml", changes_of_the_master);
            std::fs::write(
                files.project.join("pg-migration-lint.toml"),
                format!(
                    "[migrations]\npaths = [\"changelog/master.xml\"]\nstrategy = \"liquibase\"\n\n\
                     [liquibase]\nbridge_jar_path = {:?}\n",
                    bridge_jar_path()
                ),
            )
            .expect("write config");
            files
        }

        fn write_changelog(&self, path_in_the_project: &str, changes: &str) {
            let file = self.project.join(path_in_the_project);
            std::fs::create_dir_all(file.parent().expect("changelog has a parent"))
                .expect("create changelog dir");
            std::fs::write(
                file,
                format!("{XML_CHANGELOG_HEADER}{changes}</databaseChangeLog>\n"),
            )
            .expect("write changelog");
        }

        fn write_outside(&self, name: &str, content: &str) -> PathBuf {
            let file = self.outside.join(name);
            std::fs::write(&file, content).expect("write outside file");
            file
        }

        fn lint(&self) -> std::process::Output {
            run_lint_in(&self.project, &[])
        }
    }

    const TABLE_NAMED_BY_A_PROPERTY: &str = "    <changeSet id=\"create-notes\" author=\"dev\">
        <createTable tableName=\"notes_${suffix}\">
            <column name=\"id\" type=\"bigint\"/>
        </createTable>
    </changeSet>
";

    const TABLE_WITHOUT_A_PRIMARY_KEY: &str = "    <changeSet id=\"create-notes\" author=\"dev\">
        <createTable tableName=\"notes\">
            <column name=\"id\" type=\"bigint\"/>
        </createTable>
    </changeSet>
";

    #[cfg(unix)]
    fn outside_the_project(file: &std::path::Path) -> String {
        format!(
            "it is {}, which is outside the project: a file is read only under the working \
             directory, the directory of the config file when it holds the working \
             directory, migrations.paths and liquibase.search_paths",
            file.display()
        )
    }

    #[cfg(unix)]
    fn everything_printed_by(output: &std::process::Output) -> String {
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    }

    #[cfg(unix)]
    #[test]
    fn test_bridge_property_file_outside_the_project_is_refused() {
        let files = ProjectBesideOtherFiles::with_master_changelog(&format!(
            "    <property file=\"../../outside/secret.properties\" \
                 relativeToChangelogFile=\"true\"/>\n{TABLE_NAMED_BY_A_PROPERTY}"
        ));
        let secret = files.write_outside(
            "secret.properties",
            &format!(
                "suffix={}\n",
                ProjectBesideOtherFiles::SECRET_OF_THE_OUTSIDE_FILE
            ),
        );

        let output = files.lint();

        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let printed = everything_printed_by(&output);
        assert!(
            printed.contains(&format!(
                "Error processing changelog: refused to read \
                 '../../outside/secret.properties': {}",
                outside_the_project(&secret)
            )),
            "{printed}"
        );
        assert!(
            !printed.contains(ProjectBesideOtherFiles::SECRET_OF_THE_OUTSIDE_FILE),
            "{printed}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_bridge_property_file_beside_a_config_file_kept_outside_the_working_directory_is_refused()
     {
        let files = ProjectBesideOtherFiles::with_master_changelog(&format!(
            "    <property file=\"../../outside/secret.properties\" \
                 relativeToChangelogFile=\"true\"/>\n{TABLE_NAMED_BY_A_PROPERTY}"
        ));
        let secret = files.write_outside(
            "secret.properties",
            &format!(
                "suffix={}\n",
                ProjectBesideOtherFiles::SECRET_OF_THE_OUTSIDE_FILE
            ),
        );
        files.write_outside(
            "pg-migration-lint.toml",
            &format!(
                "[migrations]\npaths = [{:?}]\nstrategy = \"liquibase\"\n\n\
                 [liquibase]\nstrategy = \"bridge\"\nbridge_jar_path = {:?}\n",
                files.project.join("changelog/master.xml"),
                bridge_jar_path()
            ),
        );

        let output = run_lint_in(
            &files.project,
            &["--config", "../outside/pg-migration-lint.toml"],
        );

        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let printed = everything_printed_by(&output);
        assert!(
            printed.contains(&format!(
                "Error processing changelog: refused to read \
                 '../../outside/secret.properties': {}",
                outside_the_project(&secret)
            )),
            "{printed}"
        );
        assert!(
            !printed.contains(ProjectBesideOtherFiles::SECRET_OF_THE_OUTSIDE_FILE),
            "{printed}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_bridge_include_that_leaves_its_directory_and_stays_in_the_project_is_linted() {
        let files = ProjectBesideOtherFiles::with_master_changelog(
            "    <include file=\"../shared/notes.xml\" relativeToChangelogFile=\"true\"/>\n",
        );
        files.write_changelog("shared/notes.xml", TABLE_WITHOUT_A_PRIMARY_KEY);

        let output = files.lint();

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let printed = everything_printed_by(&output);
        assert!(printed.contains("PGM502 shared/notes.xml:"), "{printed}");
    }

    #[cfg(unix)]
    #[test]
    fn test_bridge_included_changelog_that_is_a_link_out_of_the_project_is_refused() {
        let files = ProjectBesideOtherFiles::with_master_changelog(
            "    <include file=\"notes.xml\" relativeToChangelogFile=\"true\"/>\n",
        );
        let outside_changelog = files.write_outside(
            "notes.xml",
            &format!("{XML_CHANGELOG_HEADER}{TABLE_WITHOUT_A_PRIMARY_KEY}</databaseChangeLog>\n"),
        );
        std::os::unix::fs::symlink(
            &outside_changelog,
            files.project.join("changelog/notes.xml"),
        )
        .expect("symlink");

        let output = files.lint();

        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let printed = everything_printed_by(&output);
        assert!(
            printed.contains(&format!(
                "refused to read 'notes.xml': {}",
                outside_the_project(&outside_changelog)
            )),
            "{printed}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_bridge_changelog_directory_written_outside_the_project_is_read_with_its_includes() {
        let files = ProjectBesideOtherFiles::with_master_changelog("");
        std::fs::write(
            files.outside.join("master.xml"),
            format!(
                "{XML_CHANGELOG_HEADER}    <include file=\"notes.xml\" \
                 relativeToChangelogFile=\"true\"/>\n</databaseChangeLog>\n"
            ),
        )
        .expect("write outside master");
        files.write_outside(
            "notes.xml",
            &format!("{XML_CHANGELOG_HEADER}{TABLE_WITHOUT_A_PRIMARY_KEY}</databaseChangeLog>\n"),
        );
        std::fs::write(
            files.project.join("pg-migration-lint.toml"),
            format!(
                "[migrations]\npaths = [\"../outside/master.xml\"]\nstrategy = \"liquibase\"\n\n\
                 [liquibase]\nstrategy = \"bridge\"\nbridge_jar_path = {:?}\n",
                bridge_jar_path()
            ),
        )
        .expect("write config");

        let output = files.lint();

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let printed = everything_printed_by(&output);
        assert!(
            printed.contains("PGM502 ../outside/notes.xml:"),
            "{printed}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_bridge_property_file_under_proc_is_refused_by_its_place() {
        let files = ProjectBesideOtherFiles::with_master_changelog(&format!(
            "    <property file=\"/proc/version\" relativeToChangelogFile=\"true\"/>\n\
                 {TABLE_NAMED_BY_A_PROPERTY}"
        ));

        let output = files.lint();

        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let printed = everything_printed_by(&output);
        assert!(
            printed.contains(
                "Error processing changelog: refused to read '/proc/version': it is \
                 /proc/version, which is under /proc"
            ),
            "{printed}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_bridge_file_outside_the_project_named_as_logical_file_path_is_not_read_for_lines_or_suppressions()
     {
        let files = ProjectBesideOtherFiles::with_master_changelog("");
        files.write_outside(
            "notes.xml",
            "<!-- pgm-lint:suppress-file PGM502 -->\n\n\n<changeSet id=\"create-notes\" \
             author=\"dev\">\n",
        );
        files.write_changelog(
            "changelog/master.xml",
            "\n\n\n\n    <changeSet id=\"create-notes\" author=\"dev\" \
             logicalFilePath=\"../../outside/notes.xml\">
        <createTable tableName=\"notes\">
            <column name=\"id\" type=\"bigint\"/>
        </createTable>
    </changeSet>
",
        );

        let output = files.lint();

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stdout.contains("PGM502 changelog/master.xml:10\n"),
            "{stdout}{stderr}"
        );
        assert!(!stderr.contains("refused to read"), "{stderr}");
    }

    #[cfg(unix)]
    #[test]
    fn test_bridge_search_paths_outside_the_working_directory_that_became_links_fail_the_run_and_show_no_file()
     {
        let temp = tempfile::tempdir().expect("tempdir");
        let base = std::fs::canonicalize(temp.path()).expect("canonical tempdir");
        let repo = base.join("repo");
        let service = repo.join("svc");
        std::fs::create_dir_all(service.join("changelog")).expect("create changelog dir");
        std::fs::create_dir_all(repo.join(".git")).expect("create .git");
        std::fs::create_dir_all(base.join("outside")).expect("create outside");
        std::fs::write(
            repo.join(".git/config"),
            format!(
                "suffix={}\n",
                ProjectBesideOtherFiles::SECRET_OF_THE_OUTSIDE_FILE
            ),
        )
        .expect("write .git/config");
        std::fs::write(
            base.join("outside/other"),
            format!(
                "suffix={}\n",
                ProjectBesideOtherFiles::SECRET_OF_THE_OUTSIDE_FILE
            ),
        )
        .expect("write outside file");
        std::fs::write(
            service.join("changelog/master.xml"),
            format!(
                "{XML_CHANGELOG_HEADER}    <property file=\"config\"/>\n\
                 {TABLE_NAMED_BY_A_PROPERTY}</databaseChangeLog>\n"
            ),
        )
        .expect("write changelog");
        std::fs::write(
            service.join("pg-migration-lint.toml"),
            format!(
                "[migrations]\npaths = [\"changelog/master.xml\"]\nstrategy = \"liquibase\"\n\n\
                 [liquibase]\nstrategy = \"bridge\"\nbridge_jar_path = {:?}\n\
                 search_paths = [\"changelog\", \"../shared\", \"../shared2\"]\n",
                bridge_jar_path()
            ),
        )
        .expect("write config");
        std::os::unix::fs::symlink(".git", repo.join("shared")).expect("symlink");
        std::os::unix::fs::symlink("../outside", repo.join("shared2")).expect("symlink");

        let output = run_lint_in(&service, &[]);

        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let printed = everything_printed_by(&output);
        assert!(
            printed.contains(&format!(
                "Configuration error: configured path '../shared' passes the symbolic link \
                 '{}', which leads to {}.",
                repo.join("shared").display(),
                repo.join(".git").display()
            )),
            "{printed}"
        );
        assert!(
            !printed.contains(ProjectBesideOtherFiles::SECRET_OF_THE_OUTSIDE_FILE),
            "{printed}"
        );
    }

    /// A changelog whose table, with a name outside ASCII, has no primary
    /// key, so PGM502 names it.
    const CHANGELOG_WITH_A_TABLE_NAMED_OUTSIDE_ASCII: &str = "databaseChangeLog:
  - changeSet:
      id: skapa-räksmörgås
      author: åsa
      changes:
        - createTable:
            tableName: räksmörgås
            columns:
              - column:
                  name: pålägg
                  type: text
";

    /// Runs the linter, and so the JVM of the bridge, under the given locale
    /// and no other locale setting, whatever locale the tests run under.
    fn run_lint_under_locale(repo: &std::path::Path, lc_all: &str) -> std::process::Output {
        run_lint_under_locale_with(repo, lc_all, &[])
    }

    /// [`run_lint_under_locale`] with more variables in the linter's
    /// environment.
    fn run_lint_under_locale_with(
        repo: &std::path::Path,
        lc_all: &str,
        variables: &[(&str, &str)],
    ) -> std::process::Output {
        let mut command = std::process::Command::new(lint_binary());
        for (name, _) in std::env::vars_os() {
            let name_text = name.to_string_lossy();
            if name_text.starts_with("LC_") || name_text == "LANG" || name_text == "LANGUAGE" {
                command.env_remove(&name);
            }
        }
        command
            .env("LC_ALL", lc_all)
            .envs(variables.iter().copied())
            .args(["--format", "text", "--fail-on", "none"])
            .current_dir(repo)
            .output()
            .expect("failed to execute pg-migration-lint binary")
    }

    #[rstest::rstest]
    #[case::posix("POSIX")]
    #[case::c("C")]
    #[case::utf8("C.UTF-8")]
    fn test_bridge_finding_names_an_identifier_outside_ascii_as_the_changelog_has_it_under_locale(
        #[case] lc_all: &str,
    ) {
        let repo =
            repo_with_bridge_config(&[("master.yaml", CHANGELOG_WITH_A_TABLE_NAMED_OUTSIDE_ASCII)]);

        let output = run_lint_under_locale(repo.path(), lc_all);

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let report = String::from_utf8(output.stdout).expect("the report is UTF-8");
        assert!(
            report.contains("PGM502 changelog/master.yaml:")
                && report.contains("Table 'räksmörgås' has no primary key"),
            "{report}"
        );
    }

    /// A repository whose changelog is in a directory named outside ASCII,
    /// which the linter passes to the bridge as an argument.
    fn repo_with_a_changelog_directory_named_outside_ascii() -> tempfile::TempDir {
        let repo = tempfile::tempdir().expect("tempdir");
        let directory = repo.path().join("ändringar");
        std::fs::create_dir_all(&directory).expect("create changelog dir");
        std::fs::write(
            directory.join("master.yaml"),
            CHANGELOG_WITH_A_TABLE_NAMED_OUTSIDE_ASCII,
        )
        .expect("write changelog");
        std::fs::write(
            repo.path().join("pg-migration-lint.toml"),
            format!(
                "[migrations]\n\
                 paths = [\"ändringar/master.yaml\"]\n\
                 strategy = \"liquibase\"\n\
                 [liquibase]\n\
                 strategy = \"bridge\"\n\
                 bridge_jar_path = {:?}\n",
                bridge_jar_path()
            ),
        )
        .expect("write config");
        repo
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn test_bridge_changelog_path_outside_ascii_is_read_and_reported_under_a_utf8_locale() {
        let repo = repo_with_a_changelog_directory_named_outside_ascii();

        let output = run_lint_under_locale(repo.path(), "C.UTF-8");

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let report = String::from_utf8(output.stdout).expect("the report is UTF-8");
        assert!(report.contains("PGM502 ändringar/master.yaml:"), "{report}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_bridge_changelog_path_outside_ascii_is_refused_with_the_reason_under_a_posix_locale() {
        let repo = repo_with_a_changelog_directory_named_outside_ascii();

        let output = run_lint_under_locale(repo.path(), "POSIX");

        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let printed = everything_printed_by(&output);
        assert!(
            printed.contains(
                "refused to read files: the --changelog argument holds characters outside \
                 ASCII that this JVM could not decode, and this JVM encodes file names as "
            ) && printed.contains(
                ", not UTF-8, which the locale it runs under decides (LC_ALL, LC_CTYPE, LANG): \
                 run it under a UTF-8 locale, such as LC_ALL=C.UTF-8"
            ),
            "{printed}"
        );
        assert!(!printed.contains("PGM502"), "{printed}");
        assert!(!printed.contains("ndringar/master.yaml'"), "{printed}");
    }

    /// A repository whose formatted SQL changelog is in ISO-8859-1, which a
    /// formatted SQL changelog cannot say of itself, and whose config has
    /// the given line under `[liquibase]`.
    fn repo_with_a_formatted_sql_changelog_in_iso_8859_1(
        liquibase_config_line: &str,
    ) -> tempfile::TempDir {
        let repo = repo_with_bridge_config(&[(
            "master.yaml",
            "databaseChangeLog:\n  - include:\n      file: orders.sql\n      \
             relativeToChangelogFile: true\n",
        )]);
        std::fs::write(
            repo.path().join("changelog/orders.sql"),
            b"--liquibase formatted sql\n\n--changeset dev:1\n\
              CREATE TABLE \"r\xe4ksm\xf6rg\xe5s\" (id bigint);\n",
        )
        .expect("write changelog");
        let config = repo.path().join("pg-migration-lint.toml");
        let mut config_text = std::fs::read_to_string(&config).expect("read config");
        config_text.push_str(liquibase_config_line);
        std::fs::write(config, config_text).expect("write config");
        repo
    }

    const TABLE_OF_THE_CHANGELOG_IN_ISO_8859_1: &str = "Table 'räksmörgås' has no primary key";

    #[rstest::rstest]
    #[case::posix("POSIX")]
    #[case::utf8("C.UTF-8")]
    fn test_bridge_file_encoding_of_liquibase_listed_in_pass_env_is_followed_under_locale(
        #[case] lc_all: &str,
    ) {
        let repo = repo_with_a_formatted_sql_changelog_in_iso_8859_1(
            "pass_env = [\"LIQUIBASE_FILE_ENCODING\"]\n",
        );

        let output = run_lint_under_locale_with(
            repo.path(),
            lc_all,
            &[("LIQUIBASE_FILE_ENCODING", "ISO-8859-1")],
        );

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let report = String::from_utf8(output.stdout).expect("the report is UTF-8");
        assert!(
            report.contains(TABLE_OF_THE_CHANGELOG_IN_ISO_8859_1),
            "{report}"
        );
    }

    #[test]
    fn test_bridge_file_encoding_of_liquibase_not_listed_in_pass_env_changes_nothing() {
        let repo = repo_with_a_formatted_sql_changelog_in_iso_8859_1("");

        let output = run_lint_under_locale_with(
            repo.path(),
            "POSIX",
            &[("LIQUIBASE_FILE_ENCODING", "ISO-8859-1")],
        );

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let report = String::from_utf8(output.stdout).expect("the report is UTF-8");
        assert!(report.contains("has no primary key"), "{report}");
        assert!(
            !report.contains(TABLE_OF_THE_CHANGELOG_IN_ISO_8859_1),
            "{report}"
        );
    }

    /// `PATH` with the directory of the `java` that locks the hsperfdata
    /// file of the JVM it starts in front of it.
    #[cfg(target_os = "linux")]
    fn path_whose_java_finds_its_hsperfdata_file_locked() -> std::ffi::OsString {
        let directory_of_the_locking_java = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/java-whose-hsperfdata-file-is-locked");
        let rest = std::env::var_os("PATH").expect("PATH is set");
        std::env::join_paths(
            std::iter::once(directory_of_the_locking_java).chain(std::env::split_paths(&rest)),
        )
        .expect("no directory on PATH holds a colon")
    }

    const WARNING_ABOUT_A_LOCKED_HSPERFDATA_FILE: &str = "because it is locked by another process";

    #[cfg(target_os = "linux")]
    #[test]
    fn test_bridge_hotspot_without_the_options_of_the_linter_warns_on_stdout_about_its_locked_hsperfdata_file()
     {
        let output = std::process::Command::new("java")
            .env("PATH", path_whose_java_finds_its_hsperfdata_file_locked())
            .arg("-jar")
            .arg(bridge_jar_path())
            .arg("--bridge-protocol")
            .output()
            .expect("failed to execute java");

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains(WARNING_ABOUT_A_LOCKED_HSPERFDATA_FILE),
            "{output:?}"
        );
        assert!(
            stdout.contains("pg-migration-lint bridge protocol 3"),
            "{output:?}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_bridge_changelog_is_linted_when_the_hsperfdata_file_of_each_hotspot_jvm_is_locked() {
        let repo = copy_of_line_number_fixture_with_bridge_config();

        let output = std::process::Command::new(lint_binary())
            .env("PATH", path_whose_java_finds_its_hsperfdata_file_locked())
            .args(["--changed-files", "changelog/001-accounts.sql"])
            .args(["--format", "text", "--fail-on", "none"])
            .current_dir(repo.path())
            .output()
            .expect("failed to execute pg-migration-lint binary");

        assert_eq!(
            reported_lines(&output, "PGM001", "changelog/001-accounts.sql"),
            [45, 48],
            "{output:?}"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !stderr.contains(WARNING_ABOUT_A_LOCKED_HSPERFDATA_FILE),
            "{stderr}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_bridge_warning_of_a_hotspot_jvm_that_keeps_its_hsperfdata_file_is_forwarded_on_stderr()
    {
        let repo = copy_of_line_number_fixture_with_bridge_config();

        let output = std::process::Command::new(lint_binary())
            .env("PATH", path_whose_java_finds_its_hsperfdata_file_locked())
            .env_remove("JAVA_TOOL_OPTIONS")
            .env_remove("JDK_JAVA_OPTIONS")
            .env("_JAVA_OPTIONS", "-XX:+UsePerfData")
            .args(["--changed-files", "changelog/001-accounts.sql"])
            .args(["--format", "text", "--fail-on", "none"])
            .current_dir(repo.path())
            .output()
            .expect("failed to execute pg-migration-lint binary");

        assert_eq!(
            reported_lines(&output, "PGM001", "changelog/001-accounts.sql"),
            [45, 48],
            "{output:?}"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        let forwarded_warning = stderr
            .lines()
            .find(|line| line.contains(WARNING_ABOUT_A_LOCKED_HSPERFDATA_FILE));
        assert!(
            forwarded_warning.is_some_and(|line| line.starts_with("[bridge] [")),
            "{stderr}"
        );
    }
}
