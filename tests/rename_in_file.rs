//! End-to-end run over `tests/fixtures/repos/rename-in-file/`: files that
//! rename a table and then change it under its new name (#361), through the
//! binary. `000001` to `000003` are replayed and every later file is
//! changed.

mod common;

use std::process::Output;

const RENAME_ORDERS: &str = "000004_rename_orders_to_purchases.up.sql";
const SWAP_CUSTOMERS_BY_CREATE: &str = "000005_swap_customers_by_create.up.sql";
const SWAP_PAYMENTS_BY_RENAMES: &str = "000006_swap_payments_by_renames.up.sql";
const RENAME_PARTITIONED_EVENTS: &str = "000007_rename_events_to_audit_events.up.sql";
const RENAME_REFUNDS_AND_ROLL_BACK: &str = "000008_try_renaming_refunds.up.sql";

const CHANGED_FILES: [&str; 5] = [
    RENAME_ORDERS,
    SWAP_CUSTOMERS_BY_CREATE,
    SWAP_PAYMENTS_BY_RENAMES,
    RENAME_PARTITIONED_EVENTS,
    RENAME_REFUNDS_AND_ROLL_BACK,
];

fn lint_the_changed_files() -> Output {
    let project = common::copy_of_the_fixture("rename-in-file");
    std::fs::write(
        project.path().join("pg-migration-lint.toml"),
        "[migrations]\npaths = [\"migrations\"]\n\n[cli]\nfail_on = \"none\"\n",
    )
    .expect("write config");
    let changed_files = CHANGED_FILES.map(|name| format!("migrations/{name}"));

    let output = common::run_lint_in(
        project.path(),
        &["--changed-files", &changed_files.join(",")],
    );

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn rules_and_lines_in(output: &Output, file: &str) -> Vec<(String, usize)> {
    common::text_findings(output)
        .into_iter()
        .filter(|finding| finding.file.ends_with(file))
        .map(|finding| (finding.rule, finding.line))
        .collect()
}

fn rule_and_line(rule: &str, line: usize) -> (String, usize) {
    (rule.to_string(), line)
}

#[test]
fn the_text_report_of_files_that_rename_tables() {
    let output = lint_the_changed_files();

    insta::assert_snapshot!(String::from_utf8_lossy(&output.stdout));
}

#[test]
fn every_migration_after_the_three_of_the_history_is_a_changed_file() {
    let migrations = common::changed_files_for("rename-in-file");

    assert_eq!(migrations[3..], CHANGED_FILES);
}

#[test]
fn statements_after_a_rename_are_reported_on_the_existing_table_under_its_new_name() {
    let output = lint_the_changed_files();

    assert_eq!(
        rules_and_lines_in(&output, RENAME_ORDERS),
        [
            rule_and_line("PGM001", 6),
            rule_and_line("PGM007", 4),
            rule_and_line("PGM009", 5),
            rule_and_line("PGM013", 3),
            rule_and_line("PGM302", 2),
            rule_and_line("PGM504", 1),
        ]
    );
}

#[test]
fn a_swap_by_create_reports_the_drop_of_the_old_table_and_nothing_on_the_new_one() {
    let output = lint_the_changed_files();

    assert_eq!(
        rules_and_lines_in(&output, SWAP_CUSTOMERS_BY_CREATE),
        [rule_and_line("PGM201", 24)]
    );
}

#[test]
fn a_swap_by_two_renames_reports_the_rename_away_the_drop_of_the_old_table_and_a_false_pgm502() {
    let output = lint_the_changed_files();

    assert_eq!(
        rules_and_lines_in(&output, SWAP_PAYMENTS_BY_RENAMES),
        [
            rule_and_line("PGM201", 26),
            // #434: PGM502 looks the created table up under the name it no
            // longer has after the swap, and the table has a primary key.
            rule_and_line("PGM502", 3),
            rule_and_line("PGM504", 14),
        ]
    );
}

#[test]
fn a_renamed_partitioned_parent_is_reported_under_its_new_name() {
    let output = lint_the_changed_files();

    assert_eq!(
        rules_and_lines_in(&output, RENAME_PARTITIONED_EVENTS),
        [
            rule_and_line("PGM013", 9),
            rule_and_line("PGM024", 5),
            rule_and_line("PGM201", 6),
            rule_and_line("PGM302", 8),
            rule_and_line("PGM504", 3),
        ]
    );
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(
        report.contains("acquires ACCESS EXCLUSIVE on 'audit_events'"),
        "{report}"
    );
}

#[test]
fn a_rolled_back_rename_is_reported_though_it_never_happens_and_the_old_name_stays_the_table() {
    let output = lint_the_changed_files();

    assert_eq!(
        rules_and_lines_in(&output, RENAME_REFUNDS_AND_ROLL_BACK),
        [
            rule_and_line("PGM001", 6),
            // #371: replay does not undo what a ROLLBACK undoes, so PGM504
            // reports a rename that never happens. No rule follows the
            // rename in such a file, so the type change on the new name
            // inside the rolled back transaction gets no PGM007.
            rule_and_line("PGM504", 2),
        ]
    );
}
