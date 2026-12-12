//! Each test lints one file of the `go-migrate-real-world` fixture as the only
//! changed file, with every rule, and pins the exact findings `main` reports,
//! right or wrong. Several of them are wrong or missing today, and the test
//! names say what is reported, so that a fix shows up here as a changed
//! expectation.

use std::path::PathBuf;

use pg_migration_lint::input::sql::SqlLoader;
use pg_migration_lint::rules::dedup_findings;
use pg_migration_lint::{Finding, LintPipeline, RuleId, Severity, normalize};

const IN_A_TRANSACTION: bool = true;
const OUTSIDE_A_TRANSACTION: bool = false;

fn migrations_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/repos/go-migrate-real-world/migrations")
}

fn lint_only(file_name: &str, run_in_transaction: bool) -> Vec<Finding> {
    let history = SqlLoader::new(run_in_transaction)
        .load(&[migrations_dir()])
        .expect("Failed to load go-migrate-real-world fixture");
    let units = normalize::resolve_units(history.units, "public");
    let changed_file = migrations_dir().join(file_name);
    let every_rule: Vec<RuleId> = RuleId::lint_rules().collect();

    let mut pipeline = LintPipeline::new();
    let mut findings = Vec::new();
    let mut linted_units = 0;
    for unit in &units {
        if unit.source_file == changed_file {
            let mut unit_findings = pipeline.lint(unit, &every_rule);
            dedup_findings(&mut unit_findings);
            findings.extend(unit_findings);
            linted_units += 1;
        } else {
            pipeline.replay(unit);
        }
    }
    assert_eq!(linted_units, 1, "{file_name} is not in the fixture");
    findings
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
    rules_and_lines(&lint_only(file_name, IN_A_TRANSACTION))
}

fn reported_outside_a_transaction(file_name: &str) -> Vec<(RuleId, usize)> {
    rules_and_lines(&lint_only(file_name, OUTSIDE_A_TRANSACTION))
}

fn the_one_finding_of(rule: RuleId, file_name: &str) -> Finding {
    let mut of_the_rule: Vec<Finding> = lint_only(file_name, IN_A_TRANSACTION)
        .into_iter()
        .filter(|finding| finding.rule_id == rule)
        .collect();
    assert_eq!(of_the_rule.len(), 1, "{rule} findings in {file_name}");
    of_the_rule.remove(0)
}

fn pgm024_several_parents_sentences(file_name: &str, run_in_transaction: bool) -> Vec<String> {
    lint_only(file_name, run_in_transaction)
        .into_iter()
        .filter(|finding| finding.rule_id == RuleId::Pgm024)
        .map(|finding| {
            finding
                .message
                .find("The same transaction")
                .map(|start| finding.message[start..].to_owned())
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

fn unit_ids_and_down_flags() -> Vec<(String, bool)> {
    SqlLoader::default()
        .load(&[migrations_dir()])
        .expect("Failed to load go-migrate-real-world fixture")
        .units
        .into_iter()
        .map(|unit| (unit.id, unit.is_down))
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
fn set_not_null_is_reported_as_a_full_table_scan_though_the_column_was_created_not_null() {
    assert_eq!(
        reported("000006_require_member_email.up.sql"),
        [(RuleId::Pgm013, 3)]
    );
}

#[test]
fn a_repartition_by_swap_with_if_not_exists_reports_the_new_parents_as_no_ops_and_as_locked_existing_tables_though_the_rename_above_freed_their_names()
 {
    assert_eq!(
        reported("000007_partition_loans.up.sql"),
        [
            (RuleId::Pgm024, 19),
            (RuleId::Pgm024, 41),
            (RuleId::Pgm302, 52),
            (RuleId::Pgm402, 19),
            (RuleId::Pgm402, 23),
            (RuleId::Pgm402, 27),
            (RuleId::Pgm402, 41),
            (RuleId::Pgm402, 44),
            (RuleId::Pgm402, 47),
            (RuleId::Pgm403, 9),
            (RuleId::Pgm403, 31),
            (RuleId::Pgm502, 9),
            (RuleId::Pgm502, 31),
            (RuleId::Pgm502, 41),
            (RuleId::Pgm502, 44),
            (RuleId::Pgm502, 47),
        ]
    );
    assert_eq!(
        pgm024_several_parents_sentences("000007_partition_loans.up.sql", IN_A_TRANSACTION),
        [
            holds_together("'loans', 'loan_notes'"),
            holds_together("'loans', 'loan_notes'"),
        ]
    );
}

#[test]
fn a_repartition_by_swap_with_plain_create_table_gets_no_lock_finding_though_it_differs_from_the_one_above_only_by_if_not_exists()
 {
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
fn a_primary_key_added_to_a_partitioned_parent_is_advised_to_use_an_index_built_concurrently_though_postgres_rejects_that_on_a_partitioned_table()
 {
    let file_name = "000009_add_loans_primary_key.up.sql";

    assert_eq!(reported(file_name), [(RuleId::Pgm016, 2)]);
    let advice = the_one_finding_of(RuleId::Pgm016, file_name).message;
    assert!(
        advice.contains(
            "Create a UNIQUE index CONCURRENTLY first, then use ADD PRIMARY KEY USING INDEX."
        ),
        "Got: {advice}"
    );
}

#[test]
fn unique_indexes_built_concurrently_and_promoted_to_primary_keys_are_reported_as_inside_a_transaction_by_default_though_the_file_runs_statement_by_statement()
 {
    assert_eq!(
        reported("000010_add_loan_note_keys.up.sql"),
        [
            (RuleId::Pgm003, 1),
            (RuleId::Pgm003, 2),
            (RuleId::Pgm003, 3),
        ]
    );
}

#[test]
fn unique_indexes_built_concurrently_and_promoted_to_primary_keys_get_no_finding_outside_a_transaction()
 {
    assert_eq!(
        reported_outside_a_transaction("000010_add_loan_note_keys.up.sql"),
        []
    );
}

#[test]
fn dropping_and_creating_partitions_of_two_parents_in_one_transaction_is_reported_once_per_parent_naming_both()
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

    assert_eq!(reported(file_name), expected);
    assert_eq!(reported_outside_a_transaction(file_name), expected);

    let both_findings_name_both_parents = [
        holds_together("'loan_notes', 'loans'"),
        holds_together("'loan_notes', 'loans'"),
    ];
    assert_eq!(
        pgm024_several_parents_sentences(file_name, IN_A_TRANSACTION),
        both_findings_name_both_parents
    );
    assert_eq!(
        pgm024_several_parents_sentences(file_name, OUTSIDE_A_TRANSACTION),
        both_findings_name_both_parents
    );
}

#[test]
fn a_file_holding_only_one_create_index_concurrently_is_reported_as_inside_a_transaction_by_default_though_a_single_statement_is_no_transaction_block()
 {
    assert_eq!(
        reported("000013_hold_notes_p2024_kind_index.up.sql"),
        [(RuleId::Pgm003, 1)]
    );
}

#[test]
fn a_down_file_holding_only_one_drop_index_concurrently_is_reported_as_inside_a_transaction_at_info()
 {
    let file_name = "000013_hold_notes_p2024_kind_index.down.sql";

    assert_eq!(reported(file_name), [(RuleId::Pgm003, 1)]);
    assert_eq!(
        the_one_finding_of(RuleId::Pgm003, file_name).severity,
        Severity::Info
    );
}

#[test]
fn a_file_holding_only_one_create_index_concurrently_gets_no_finding_outside_a_transaction() {
    assert_eq!(
        reported_outside_a_transaction("000013_hold_notes_p2024_kind_index.up.sql"),
        []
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
fn a_repair_migration_of_concurrent_index_statements_is_reported_as_inside_a_transaction_by_default_though_the_file_runs_statement_by_statement()
 {
    assert_eq!(
        reported("000020_repair_open_loan_indexes.up.sql"),
        [
            (RuleId::Pgm003, 1),
            (RuleId::Pgm003, 2),
            (RuleId::Pgm003, 5),
            (RuleId::Pgm003, 6),
            (RuleId::Pgm003, 7),
            (RuleId::Pgm003, 8),
        ]
    );
}

#[test]
fn a_repair_migration_gets_no_finding_outside_a_transaction_though_it_drops_without_concurrently_a_parent_index_no_migration_creates()
 {
    assert_eq!(
        reported_outside_a_transaction("000020_repair_open_loan_indexes.up.sql"),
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
            (RuleId::Pgm202, 1),
            (RuleId::Pgm401, 1),
            (RuleId::Pgm403, 3),
            (RuleId::Pgm502, 3),
        ]
    );
}

#[test]
fn create_table_if_not_exists_after_drop_table_cascade_in_a_down_migration_is_reported_as_a_no_op_though_the_table_was_dropped_above()
 {
    assert_eq!(
        reported("000021_reset_visits.down.sql"),
        [
            (RuleId::Pgm201, 1),
            (RuleId::Pgm202, 1),
            (RuleId::Pgm401, 1),
            (RuleId::Pgm403, 3),
            (RuleId::Pgm502, 3),
        ]
    );
}

#[test]
fn timestamp_to_timestamptz_using_at_time_zone_is_reported_only_at_info_though_it_rewrites_the_table()
 {
    let file_name = "000022_members_enrolled_at_with_time_zone.up.sql";

    assert_eq!(reported(file_name), [(RuleId::Pgm007, 3)]);
    let rewrite = the_one_finding_of(RuleId::Pgm007, file_name);
    assert_eq!(rewrite.severity, Severity::Info);
    assert!(
        rewrite.message.contains("rewrites the entire table"),
        "Got: {}",
        rewrite.message
    );
}

#[test]
fn alter_table_statements_on_either_side_of_create_hypertable_get_no_finding() {
    assert_eq!(reported("000023_door_counts_hypertable.up.sql"), []);
}

#[test]
fn an_up_migration_whose_description_ends_in_down_is_loaded_as_an_up_directly_followed_by_its_down()
{
    let units = unit_ids_and_down_flags();
    let up = units
        .iter()
        .position(|(id, _)| id == "000024_create_closures.down.up.sql")
        .expect("000024_create_closures.down.up.sql is in the fixture");

    assert_eq!(
        units[up..up + 2],
        [
            ("000024_create_closures.down.up.sql".to_string(), false),
            ("000024_create_closures.down.down.sql".to_string(), true),
        ]
    );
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
fn a_down_whose_version_differs_from_its_up_is_unpaired_and_stays_before_the_up() {
    let history = SqlLoader::default()
        .load(&[migrations_dir()])
        .expect("Failed to load go-migrate-real-world fixture");
    let unpaired: Vec<PathBuf> = history.unpaired_downs.iter().cloned().collect();
    let ids: Vec<&str> = history.units.iter().map(|unit| unit.id.as_str()).collect();
    let down = ids
        .iter()
        .position(|id| *id == "000025_guard_loan_dates.down.sql")
        .expect("000025_guard_loan_dates.down.sql is in the fixture");

    assert_eq!(
        unpaired,
        [migrations_dir().join("000025_guard_loan_dates.down.sql")]
    );
    assert_eq!(
        ids[down..down + 2],
        [
            "000025_guard_loan_dates.down.sql",
            "000026_guard_loan_dates.up.sql",
        ]
    );
}

#[test]
fn a_down_that_drops_a_trigger_and_its_function_gets_no_finding() {
    assert_eq!(reported("000025_guard_loan_dates.down.sql"), []);
}

#[test]
fn add_column_backfill_and_tighten_in_one_file_reports_the_scan_the_check_the_unique_index_and_the_first_of_two_updates()
 {
    assert_eq!(
        reported("000027_add_branch_desk_no.up.sql"),
        [
            (RuleId::Pgm013, 22),
            (RuleId::Pgm015, 22),
            (RuleId::Pgm017, 22),
            (RuleId::Pgm302, 13),
        ]
    );
}

#[test]
fn an_index_on_the_primary_key_columns_with_the_last_one_descending_is_reported_as_an_exact_duplicate_though_its_sort_order_differs()
 {
    let file_name = "000028_create_reading_stats.up.sql";

    assert_eq!(
        reported(file_name),
        [
            (RuleId::Pgm402, 3),
            (RuleId::Pgm402, 7),
            (RuleId::Pgm402, 14),
            (RuleId::Pgm508, 14),
        ]
    );
    let duplicate = the_one_finding_of(RuleId::Pgm508, file_name).message;
    assert!(
        duplicate.contains("is an exact duplicate of index 'reading_stats_pkey'"),
        "Got: {duplicate}"
    );
}
