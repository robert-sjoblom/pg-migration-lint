//! Each test lints one file of the `go-migrate-real-world` fixture as the only
//! changed file, with every rule, and pins the exact findings `main` reports,
//! right or wrong. Several of them are wrong or missing today, and the test
//! names say what is reported, so that a fix shows up here as a changed
//! expectation.
//!
//! The files are linted with no `transaction_mode` set, so as golang-migrate
//! sends them by default, unless the test names another mode.

mod common;

use std::path::PathBuf;

use pg_migration_lint::input::TransactionMode;
use pg_migration_lint::input::sql::SqlLoader;
use pg_migration_lint::{Config, Finding, RuleId, Severity};

const FIXTURE: &str = "go-migrate-real-world";

fn migrations_dir() -> PathBuf {
    common::fixture_repos().join(FIXTURE).join("migrations")
}

fn every_rule_ungrouped() -> Config {
    let mut config = common::every_rule();
    config.output.group_threshold = 0;
    config
}

fn lint_only(file_name: &str) -> Vec<Finding> {
    lint_only_under(file_name, &every_rule_ungrouped())
}

fn lint_only_in_mode(file_name: &str, mode: TransactionMode) -> Vec<Finding> {
    let mut config = every_rule_ungrouped();
    config.migrations.transaction_mode = mode.config_value().to_string();
    lint_only_under(file_name, &config)
}

fn lint_only_under(file_name: &str, config: &Config) -> Vec<Finding> {
    let run = common::lint_fixture_run(FIXTURE, &[file_name], config);
    let summary = run.linted_files.summary();
    assert!(
        summary.starts_with("pg-migration-lint: linted 1 of "),
        "{file_name} is not in the fixture: {summary}"
    );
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

fn reported_in_mode(file_name: &str, mode: TransactionMode) -> Vec<(RuleId, usize)> {
    rules_and_lines(&lint_only_in_mode(file_name, mode))
}

fn pgm003_messages(file_name: &str) -> Vec<String> {
    lint_only(file_name)
        .into_iter()
        .filter(|finding| finding.rule_id == RuleId::Pgm003)
        .map(|finding| finding.message.as_str().to_string())
        .collect()
}

const SETTING_FOR_ONE_STATEMENT_AT_A_TIME: &str = "transaction_mode = \"one_statement_at_a_time\"";

fn the_one_finding_of(rule: RuleId, file_name: &str) -> Finding {
    let mut of_the_rule: Vec<Finding> = lint_only(file_name)
        .into_iter()
        .filter(|finding| finding.rule_id == rule)
        .collect();
    assert_eq!(of_the_rule.len(), 1, "{rule} findings in {file_name}");
    of_the_rule.remove(0)
}

fn pgm024_several_parents_sentences(file_name: &str, mode: TransactionMode) -> Vec<String> {
    lint_only_in_mode(file_name, mode)
        .into_iter()
        .filter(|finding| finding.rule_id == RuleId::Pgm024)
        .map(|finding| {
            finding
                .message
                .as_str()
                .find("The same transaction")
                .map(|start| finding.message.as_str()[start..].to_owned())
                .unwrap_or_default()
        })
        .collect()
}

fn holds_together(parent_names: &str) -> String {
    format!(
        "The same transaction takes ACCESS EXCLUSIVE on 2 partitioned parents ({parent_names}) \
         and holds each lock until it ends: each parent stays locked while the transaction \
         waits for the next, and if a lock times out, the work on every parent rolls back. If \
         these locks are acceptable, change one parent per transaction, for example one \
         migration per parent."
    )
}

fn loaded_unit_ids() -> Vec<String> {
    SqlLoader::default()
        .load(&[migrations_dir()])
        .expect("Failed to load go-migrate-real-world fixture")
        .units
        .into_iter()
        .map(|unit| unit.id)
        .collect()
}

#[test]
fn a_starter_table_without_a_primary_key_and_without_a_final_semicolon_is_reported_for_the_missing_key()
 {
    assert_eq!(
        reported("000001_create_shelf.up.sql"),
        [(RuleId::Pgm402, 1), (RuleId::Pgm502, 1)]
    );
}

#[test]
fn set_not_null_on_a_column_that_was_created_not_null_is_not_reported() {
    assert_eq!(reported("000006_require_member_email.up.sql"), []);
}

#[test]
fn a_repartition_by_swap_with_if_not_exists_takes_the_new_parents_for_new_tables_and_reports_no_lock_on_them_and_no_row_change_in_them()
 {
    assert_eq!(
        reported("000007_partition_loans.up.sql"),
        [
            (RuleId::Pgm402, 19),
            (RuleId::Pgm402, 23),
            (RuleId::Pgm402, 27),
            (RuleId::Pgm402, 41),
            (RuleId::Pgm402, 44),
            (RuleId::Pgm402, 47),
            (RuleId::Pgm502, 9),
            (RuleId::Pgm502, 31),
        ]
    );
}

#[test]
fn a_repartition_by_swap_with_plain_create_table_gets_no_lock_finding_either() {
    assert_eq!(
        reported("000008_partition_holds.up.sql"),
        [
            (RuleId::Pgm402, 5),
            (RuleId::Pgm402, 13),
            (RuleId::Pgm402, 17),
            (RuleId::Pgm402, 21),
            (RuleId::Pgm402, 29),
            (RuleId::Pgm402, 34),
            (RuleId::Pgm502, 5),
            (RuleId::Pgm502, 21),
        ]
    );
}

#[test]
fn a_primary_key_added_to_a_partitioned_parent_is_advised_to_build_it_partition_by_partition() {
    let file_name = "000009_add_loans_primary_key.up.sql";

    assert_eq!(reported(file_name), [(RuleId::Pgm016, 2)]);
    let advice = the_one_finding_of(RuleId::Pgm016, file_name).message;
    assert!(
        advice.as_str().contains(
            "USING INDEX is not supported on a partitioned table. \
             Use ALTER TABLE ONLY ... ADD PRIMARY KEY on the parent"
        ),
        "Got: {advice:?}"
    );
}

#[test]
fn unique_indexes_built_concurrently_and_promoted_to_primary_keys_are_reported_as_sent_in_one_query_by_default_and_each_finding_names_the_setting_for_a_file_that_runs_statement_by_statement()
 {
    let file_name = "000010_add_loan_note_keys.up.sql";

    assert_eq!(
        reported(file_name),
        [
            (RuleId::Pgm003, 1),
            (RuleId::Pgm003, 2),
            (RuleId::Pgm003, 3),
        ]
    );
    let messages = pgm003_messages(file_name);
    assert!(
        messages
            .iter()
            .all(|message| message.contains(SETTING_FOR_ONE_STATEMENT_AT_A_TIME)),
        "Got: {messages:?}"
    );
}

#[test]
fn unique_indexes_built_concurrently_and_promoted_to_primary_keys_get_no_finding_under_one_statement_at_a_time()
 {
    assert_eq!(
        reported_in_mode(
            "000010_add_loan_note_keys.up.sql",
            TransactionMode::OneStatementAtATime
        ),
        []
    );
}

#[test]
fn dropping_and_creating_partitions_of_two_parents_in_one_transaction_is_reported_once_per_parent_naming_both_in_every_transaction_mode()
 {
    let file_name = "000012_split_2026_into_quarters.up.sql";
    let expected = [
        (RuleId::Pgm024, 3),
        (RuleId::Pgm024, 4),
        (RuleId::Pgm201, 3),
        (RuleId::Pgm201, 4),
        (RuleId::Pgm401, 3),
        (RuleId::Pgm401, 4),
        (RuleId::Pgm402, 6),
        (RuleId::Pgm402, 7),
        (RuleId::Pgm402, 9),
        (RuleId::Pgm402, 14),
        (RuleId::Pgm402, 15),
        (RuleId::Pgm402, 17),
    ];

    let both_findings_name_both_parents = [
        holds_together("'loan_notes', 'loans'"),
        holds_together("'loan_notes', 'loans'"),
    ];

    assert_eq!(reported(file_name), expected);
    for mode in [
        TransactionMode::OneQueryPerFile,
        TransactionMode::OneStatementAtATime,
        TransactionMode::OneTransactionPerFile,
    ] {
        assert_eq!(reported_in_mode(file_name, mode), expected, "{mode:?}");
        assert_eq!(
            pgm024_several_parents_sentences(file_name, mode),
            both_findings_name_both_parents,
            "{mode:?}"
        );
    }
}

#[test]
fn a_file_holding_only_one_create_index_concurrently_gets_no_finding_by_default() {
    assert_eq!(reported("000013_hold_notes_p2024_kind_index.up.sql"), []);
}

#[test]
fn a_file_holding_only_one_create_index_concurrently_gets_no_finding_under_one_statement_at_a_time()
{
    assert_eq!(
        reported_in_mode(
            "000013_hold_notes_p2024_kind_index.up.sql",
            TransactionMode::OneStatementAtATime
        ),
        []
    );
}

#[test]
fn a_file_holding_only_one_create_index_concurrently_is_reported_under_one_transaction_per_file() {
    assert_eq!(
        reported_in_mode(
            "000013_hold_notes_p2024_kind_index.up.sql",
            TransactionMode::OneTransactionPerFile
        ),
        [(RuleId::Pgm003, 1)]
    );
}

#[test]
fn a_do_block_that_checks_the_partition_indexes_are_valid_gets_no_finding() {
    assert_eq!(reported("000015_check_hold_notes_kind_indexes.up.sql"), []);
}

#[test]
fn a_parent_index_created_on_only_inside_a_do_block_with_lock_timeout_gets_no_finding_as_the_block_is_not_read()
 {
    assert_eq!(reported("000016_hold_notes_kind_parent_index.up.sql"), []);
}

#[test]
fn a_partition_index_attached_inside_a_do_block_with_lock_timeout_gets_no_finding_as_the_block_is_not_read()
 {
    assert_eq!(
        reported("000017_attach_hold_notes_p2024_kind_index.up.sql"),
        []
    );
}

#[test]
fn a_do_block_that_checks_the_parent_index_is_valid_and_complete_gets_no_finding() {
    assert_eq!(
        reported("000019_check_hold_notes_kind_parent_index.up.sql"),
        []
    );
}

#[test]
fn a_repair_migration_of_concurrent_index_statements_is_reported_as_sent_in_one_query_by_default_and_each_finding_names_the_setting_for_a_file_that_runs_statement_by_statement()
 {
    let file_name = "000020_repair_open_loan_indexes.up.sql";

    assert_eq!(
        reported(file_name),
        [
            (RuleId::Pgm003, 1),
            (RuleId::Pgm003, 2),
            (RuleId::Pgm003, 5),
            (RuleId::Pgm003, 6),
            (RuleId::Pgm003, 7),
            (RuleId::Pgm003, 8),
        ]
    );
    let messages = pgm003_messages(file_name);
    assert!(
        messages
            .iter()
            .all(|message| message.contains(SETTING_FOR_ONE_STATEMENT_AT_A_TIME)),
        "Got: {messages:?}"
    );
}

#[test]
fn a_repair_migration_gets_no_finding_under_one_statement_at_a_time_though_it_drops_without_concurrently_a_parent_index_no_migration_creates()
 {
    assert_eq!(
        reported_in_mode(
            "000020_repair_open_loan_indexes.up.sql",
            TransactionMode::OneStatementAtATime
        ),
        []
    );
}

#[test]
fn create_table_if_not_exists_after_drop_table_cascade_is_reported_as_a_no_op_though_the_table_was_dropped_above()
 {
    assert_eq!(
        reported("000021_reset_visits.up.sql"),
        [
            (RuleId::Pgm201, 1),
            (RuleId::Pgm401, 1),
            (RuleId::Pgm403, 3),
        ]
    );
}

#[test]
fn keyless_tables_are_reported_in_the_file_that_creates_them_though_later_files_make_them_hypertables()
 {
    assert_eq!(
        reported("000005_create_visits.up.sql"),
        [
            (RuleId::Pgm402, 1),
            (RuleId::Pgm402, 8),
            (RuleId::Pgm402, 15),
            (RuleId::Pgm502, 1),
            (RuleId::Pgm502, 8),
        ]
    );
}

#[test]
fn keyless_table_made_a_hypertable_by_a_schema_qualified_call_in_its_own_file_gets_no_finding() {
    assert_eq!(reported("000029_create_gate_readings.up.sql"), []);
}

#[test]
fn keyless_table_created_with_the_hypertable_option_is_not_reported_and_the_plain_one_after_it_is()
{
    assert_eq!(
        reported("000030_create_shelf_scans.up.sql"),
        [(RuleId::Pgm502, 12)]
    );
}

#[test]
fn timestamp_to_timestamptz_using_at_time_zone_is_reported_as_a_critical_rewrite() {
    let file_name = "000022_members_enrolled_at_with_time_zone.up.sql";

    assert_eq!(reported(file_name), [(RuleId::Pgm007, 3)]);
    let rewrite = the_one_finding_of(RuleId::Pgm007, file_name);
    assert_eq!(rewrite.severity, Severity::Critical);
    assert!(
        rewrite
            .message
            .as_str()
            .contains("with a USING expression rewrites the entire table"),
        "Got: {}",
        rewrite.message.as_str()
    );
}

#[test]
fn widening_the_elements_of_a_varchar_array_is_reported_as_a_critical_rewrite() {
    let file_name = "000032_widen_shelf_genres.up.sql";

    assert_eq!(
        reported(file_name),
        [(RuleId::Pgm007, 1), (RuleId::Pgm108, 1)]
    );
    let rewrite = the_one_finding_of(RuleId::Pgm007, file_name);
    assert_eq!(rewrite.severity, Severity::Critical);
    assert!(
        rewrite.message.as_str().starts_with(
            "Changing column type on existing table 'shelf' ('genres': varchar(20)[] \u{2192} \
             varchar(40)[]) rewrites the entire table"
        ),
        "Got: {}",
        rewrite.message.as_str()
    );
}

#[test]
fn alter_table_statements_on_either_side_of_create_hypertable_get_no_finding() {
    assert_eq!(reported("000023_door_counts_hypertable.up.sql"), []);
}

#[test]
fn an_up_migration_whose_description_ends_in_down_is_loaded() {
    let ids = loaded_unit_ids();

    assert!(
        ids.iter()
            .any(|id| id == "000024_create_closures.down.up.sql"),
        "Got: {ids:?}"
    );
}

#[test]
fn no_down_file_is_loaded() {
    let down_files_on_disk = std::fs::read_dir(migrations_dir())
        .expect("the fixture directory is readable")
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".down.sql"))
        .count();
    let loaded_downs: Vec<String> = loaded_unit_ids()
        .into_iter()
        .filter(|id| id.ends_with(".down.sql"))
        .collect();

    assert_eq!(down_files_on_disk, 6);
    assert_eq!(loaded_downs, Vec::<String>::new());
}

#[test]
fn an_up_migration_whose_description_ends_in_down_is_linted_at_full_severity() {
    let file_name = "000024_create_closures.down.up.sql";

    assert_eq!(
        reported(file_name),
        [
            (RuleId::Pgm001, 7),
            (RuleId::Pgm402, 1),
            (RuleId::Pgm402, 7),
        ]
    );
    assert_eq!(
        the_one_finding_of(RuleId::Pgm001, file_name).severity,
        Severity::Critical
    );
}

#[test]
fn add_column_backfill_and_tighten_in_one_file_reports_the_scan_the_check_the_unique_index_and_both_updates()
 {
    assert_eq!(
        reported("000027_add_branch_desk_no.up.sql"),
        [
            (RuleId::Pgm013, 22),
            (RuleId::Pgm015, 22),
            (RuleId::Pgm017, 22),
            (RuleId::Pgm302, 13),
            (RuleId::Pgm302, 14),
        ]
    );
}

#[test]
fn a_backfill_without_where_is_major_and_the_filtered_update_after_it_minor() {
    let severities: Vec<(usize, Severity)> = lint_only("000027_add_branch_desk_no.up.sql")
        .into_iter()
        .filter(|finding| finding.rule_id == RuleId::Pgm302)
        .map(|finding| (finding.start_line, finding.severity))
        .collect();

    assert_eq!(severities, [(13, Severity::Major), (14, Severity::Minor)]);
}

#[test]
fn an_index_on_the_primary_key_columns_with_the_last_one_descending_is_not_a_duplicate_of_the_primary_key()
 {
    assert_eq!(
        reported("000028_create_reading_stats.up.sql"),
        [
            (RuleId::Pgm402, 3),
            (RuleId::Pgm402, 7),
            (RuleId::Pgm402, 14),
        ]
    );
}
