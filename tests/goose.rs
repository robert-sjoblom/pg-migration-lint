//! The goose fixture repo: a small goose history loaded and linted as
//! `[migrations] strategy = "goose"` does it, in the library and through the
//! binary.

mod common;

use std::path::PathBuf;

use pg_migration_lint::input::TransactionMode;
use pg_migration_lint::input::goose::GooseLoader;
use pg_migration_lint::parser::ir::IrNode;
use pg_migration_lint::{Config, Finding, Severity};

const CREATE_USERS: &str = "00001_create_users.sql";
const CREATE_ORDERS: &str = "00002_create_orders.sql";
const FUNCTION_IN_A_STATEMENT_BLOCK: &str = "00003_touch_users_updated_at.sql";
const CONCURRENT_INDEX_WITH_NO_TRANSACTION: &str = "00004_index_orders_created_at.sql";
const CONCURRENT_INDEX_IN_THE_TRANSACTION: &str = "00005_add_orders_status.sql";
const INDEX_ON_USERS: &str = "20240131120000_add_users_display_name.sql";
const GRANT_WITH_A_PLACEHOLDER: &str = "20240215093000_grant_reporting.sql";

const ALL_SQL_MIGRATIONS_IN_VERSION_ORDER: [&str; 7] = [
    CREATE_USERS,
    CREATE_ORDERS,
    FUNCTION_IN_A_STATEMENT_BLOCK,
    CONCURRENT_INDEX_WITH_NO_TRANSACTION,
    CONCURRENT_INDEX_IN_THE_TRANSACTION,
    INDEX_ON_USERS,
    GRANT_WITH_A_PLACEHOLDER,
];

fn migrations_dir() -> PathBuf {
    common::fixture_repos().join("goose/migrations")
}

fn every_rule_but_the_if_not_exists_one() -> Config {
    common::every_rule_except(&["PGM402"])
}

fn findings_of(changed: &[&str]) -> Vec<Finding> {
    common::lint_goose_fixture_run("goose", changed, &every_rule_but_the_if_not_exists_one())
        .findings
}

fn rules_and_lines(findings: &[Finding]) -> Vec<(&str, usize)> {
    findings
        .iter()
        .map(|finding| (finding.rule_id.as_str(), finding.start_line))
        .collect()
}

#[test]
fn the_loader_loads_the_sql_migrations_in_version_order_and_no_go_migration() {
    let history = GooseLoader::new()
        .load(&[migrations_dir()])
        .expect("load the goose fixture");

    let ids: Vec<&str> = history.units.iter().map(|unit| unit.id.as_str()).collect();
    assert_eq!(ids, ALL_SQL_MIGRATIONS_IN_VERSION_ORDER);
}

#[test]
fn only_the_file_with_no_transaction_runs_outside_the_goose_transaction() {
    let history = GooseLoader::new()
        .load(&[migrations_dir()])
        .expect("load the goose fixture");

    let outside_a_transaction: Vec<&str> = history
        .units
        .iter()
        .filter(|unit| unit.transaction_mode == TransactionMode::OneStatementAtATime)
        .map(|unit| unit.id.as_str())
        .collect();
    assert_eq!(
        outside_a_transaction,
        [CONCURRENT_INDEX_WITH_NO_TRANSACTION]
    );
    assert!(
        history.units.iter().all(|unit| {
            unit.id == CONCURRENT_INDEX_WITH_NO_TRANSACTION
                || unit.transaction_mode == TransactionMode::OneTransactionPerFile
        }),
        "every other file runs in goose's transaction"
    );
}

#[test]
fn no_unit_holds_a_statement_of_a_down_section() {
    let history = GooseLoader::new()
        .load(&[migrations_dir()])
        .expect("load the goose fixture");

    let drops = history
        .units
        .iter()
        .flat_map(|unit| &unit.statements)
        .filter(|statement| matches!(statement.node, IrNode::DropTable(_) | IrNode::DropIndex(_)))
        .count();
    assert_eq!(drops, 0);
}

#[test]
fn concurrently_in_a_file_that_runs_in_the_goose_transaction_is_reported_at_its_line() {
    let findings = findings_of(&[CONCURRENT_INDEX_IN_THE_TRANSACTION]);

    assert_eq!(
        rules_and_lines(&findings),
        [("PGM003", 4)],
        "{}",
        common::format_findings(&findings)
    );
}

#[test]
fn concurrently_in_a_file_with_no_transaction_is_not_reported() {
    let findings = findings_of(&[CONCURRENT_INDEX_WITH_NO_TRANSACTION]);

    assert!(
        findings.is_empty(),
        "{}",
        common::format_findings(&findings)
    );
}

#[test]
fn the_down_section_of_a_changed_file_yields_no_findings() {
    let findings = findings_of(&[CREATE_USERS, CREATE_ORDERS]);

    let below_the_up_section: Vec<(&str, usize)> = rules_and_lines(&findings)
        .into_iter()
        .filter(|(_, line)| *line >= 10)
        .collect();
    assert_eq!(
        below_the_up_section,
        [],
        "DROP TABLE and DROP INDEX in the down sections start at line 11 or later"
    );
}

#[test]
fn a_later_migration_still_sees_the_table_that_an_earlier_down_section_drops() {
    let findings = findings_of(&[INDEX_ON_USERS]);

    assert_eq!(
        rules_and_lines(&findings),
        [("PGM001", 6)],
        "{}",
        common::format_findings(&findings)
    );
    assert!(
        !findings[0].message.as_str().contains("has not seen"),
        "{}",
        findings[0].message.as_str()
    );
}

#[test]
fn a_function_body_in_a_statement_block_parses_and_the_statement_after_it_is_read() {
    let run = common::lint_goose_fixture_run(
        "goose",
        &[FUNCTION_IN_A_STATEMENT_BLOCK],
        &every_rule_but_the_if_not_exists_one(),
    );

    assert!(
        run.findings.is_empty(),
        "{}",
        common::format_findings(&run.findings)
    );
    let history = GooseLoader::new()
        .load(&[migrations_dir()])
        .expect("load the goose fixture");
    let unit = history
        .units
        .iter()
        .find(|unit| unit.id == FUNCTION_IN_A_STATEMENT_BLOCK)
        .expect("the unit of the file");
    let lines: Vec<(usize, usize)> = unit
        .statements
        .iter()
        .map(|statement| (statement.span.start_line, statement.span.end_line))
        .collect();
    assert_eq!(lines, [(3, 8), (11, 13)]);
}

#[test]
fn a_changed_statement_with_an_envsub_placeholder_is_a_parse_failure_at_its_line() {
    let findings = findings_of(&[GRANT_WITH_A_PLACEHOLDER]);

    assert_eq!(
        rules_and_lines(&findings),
        [("PGM902", 3)],
        "{}",
        common::format_findings(&findings)
    );
    assert_eq!(findings[0].severity, Severity::Critical);
    assert!(
        findings[0].message.as_str().contains("'${REPORTING_ROLE}'"),
        "{}",
        findings[0].message.as_str()
    );
}

#[test]
fn an_unchanged_statement_with_an_envsub_placeholder_is_a_warning_and_no_finding() {
    let run = common::lint_goose_fixture_run(
        "goose",
        &[CREATE_USERS],
        &every_rule_but_the_if_not_exists_one(),
    );

    let about_the_grant: Vec<&String> = run
        .warnings
        .iter()
        .filter(|warning| warning.contains(GRANT_WITH_A_PLACEHOLDER))
        .collect();
    assert_eq!(about_the_grant.len(), 1, "{:?}", run.warnings);
    assert!(
        about_the_grant[0].contains("line 3: statement fails to parse"),
        "{}",
        about_the_grant[0]
    );
    assert!(
        run.findings
            .iter()
            .all(|finding| finding.file.ends_with(CREATE_USERS)),
        "{}",
        common::format_findings(&run.findings)
    );
}

#[test]
fn linting_every_file_reports_these_findings() {
    let findings = common::normalize_findings(findings_of(&[]), "goose");

    insta::assert_yaml_snapshot!(findings);
}

fn copy_of_the_fixture_as_a_project(config: &str) -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("tempdir");
    let migrations = project.path().join("db/migrations");
    std::fs::create_dir_all(&migrations).expect("create migrations dir");
    for entry in std::fs::read_dir(migrations_dir()).expect("read fixture") {
        let entry = entry.expect("fixture entry");
        std::fs::copy(entry.path(), migrations.join(entry.file_name())).expect("copy migration");
    }
    std::fs::write(project.path().join("pg-migration-lint.toml"), config).expect("write config");
    project
}

const GOOSE_CONFIG: &str = "[migrations]\npaths = [\"db/migrations\"]\nstrategy = \"goose\"\n";

#[test]
fn the_binary_lints_a_changed_goose_file_with_the_goose_strategy() {
    let project = copy_of_the_fixture_as_a_project(GOOSE_CONFIG);

    let output = common::run_lint_in(
        project.path(),
        &[
            "--changed-files",
            &format!("db/migrations/{CONCURRENT_INDEX_IN_THE_TRANSACTION}"),
        ],
    );

    let findings = common::text_findings(&output);
    let reported: Vec<(&str, &str, &str, usize)> = findings
        .iter()
        .map(|finding| {
            (
                finding.severity.as_str(),
                finding.rule.as_str(),
                finding.file.as_str(),
                finding.line,
            )
        })
        .collect();
    assert_eq!(
        reported,
        [(
            "CRITICAL",
            "PGM003",
            "db/migrations/00005_add_orders_status.sql",
            4
        )]
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("using goose strategy"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn the_transaction_mode_of_the_config_file_changes_nothing_with_the_goose_strategy() {
    let project = copy_of_the_fixture_as_a_project(&format!(
        "{GOOSE_CONFIG}transaction_mode = \"one_statement_at_a_time\"\n"
    ));

    let output = common::run_lint_in(
        project.path(),
        &[
            "--changed-files",
            &format!("db/migrations/{CONCURRENT_INDEX_IN_THE_TRANSACTION}"),
        ],
    );

    let rules: Vec<String> = common::text_findings(&output)
        .into_iter()
        .map(|finding| finding.rule)
        .collect();
    assert_eq!(rules, ["PGM003"]);
}

#[test]
fn a_changed_file_goose_rejects_is_a_parse_failure_at_the_line_goose_fails_on() {
    let project = copy_of_the_fixture_as_a_project(GOOSE_CONFIG);
    std::fs::write(
        project.path().join("db/migrations/20240301080000_add_invoices.sql"),
        "-- +goose Up\nCREATE TABLE invoices (id bigint PRIMARY KEY);\n\n-- +goose Up\nDROP TABLE invoices;\n",
    )
    .expect("write migration");

    let output = common::run_lint_in(
        project.path(),
        &[
            "--changed-files",
            "db/migrations/20240301080000_add_invoices.sql",
        ],
    );

    let findings = common::text_findings(&output);
    let reported: Vec<(&str, usize)> = findings
        .iter()
        .map(|finding| (finding.rule.as_str(), finding.line))
        .collect();
    assert_eq!(reported, [("PGM902", 4)]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(
            "  goose fails on this file: a second '-- +goose Up'. None of its statements is \
             linted, and the migrations after it are linted as if it changed nothing.\n"
        ),
        "{stdout}"
    );
    assert!(!stdout.contains("parser"), "{stdout}");
}

#[test]
fn an_unchanged_file_goose_rejects_is_a_warning_that_names_the_file_and_the_line() {
    let project = copy_of_the_fixture_as_a_project(GOOSE_CONFIG);
    std::fs::write(
        project
            .path()
            .join("db/migrations/00000007_add_invoices.sql"),
        "CREATE TABLE invoices (id bigint PRIMARY KEY);\n",
    )
    .expect("write migration");

    let output = common::run_lint_in(
        project.path(),
        &[
            "--changed-files",
            &format!("db/migrations/{CONCURRENT_INDEX_WITH_NO_TRANSACTION}"),
        ],
    );

    assert_eq!(common::text_findings(&output), []);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "Warning: 'db/migrations/00000007_add_invoices.sql' line 1: goose fails on this \
             file: text other than comments before '-- +goose Up'. None of it is replayed, so \
             later migrations are linted as if it changed nothing."
        ),
        "{stderr}"
    );
}

#[rstest::rstest]
#[case::above_the_statement(
    "-- +goose Up\n-- pgm-lint:suppress PGM003\nCREATE INDEX CONCURRENTLY idx_orders_total ON orders (total_cents);\n\n-- +goose Down\nDROP INDEX idx_orders_total;\n"
)]
#[case::above_a_statement_block(
    "-- +goose Up\n-- pgm-lint:suppress PGM003\n-- +goose StatementBegin\nCREATE INDEX CONCURRENTLY idx_orders_total ON orders (total_cents);\n-- +goose StatementEnd\n"
)]
#[case::for_the_file_above_the_up_line(
    "-- pgm-lint:suppress-file PGM003\n-- +goose Up\nCREATE INDEX CONCURRENTLY idx_orders_total ON orders (total_cents);\n"
)]
fn a_suppression_comment_in_a_goose_file_suppresses_the_finding(#[case] migration: &str) {
    let project = copy_of_the_fixture_as_a_project(GOOSE_CONFIG);
    std::fs::write(
        project
            .path()
            .join("db/migrations/20240301080000_index_orders_total.sql"),
        migration,
    )
    .expect("write migration");

    let output = common::run_lint_in(
        project.path(),
        &[
            "--changed-files",
            "db/migrations/20240301080000_index_orders_total.sql",
        ],
    );

    assert_eq!(common::text_findings(&output), []);
    assert_eq!(output.status.code(), Some(0));
}

fn stdout_of_a_run_with_one_new_changed_migration(name: &str, migration: &str) -> String {
    let project = copy_of_the_fixture_as_a_project(GOOSE_CONFIG);
    std::fs::write(project.path().join("db/migrations").join(name), migration)
        .expect("write migration");

    let output = common::run_lint_in(
        project.path(),
        &["--changed-files", &format!("db/migrations/{name}")],
    );

    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn concurrently_in_a_goose_transaction_is_told_to_add_the_no_transaction_line() {
    let stdout = stdout_of_a_run_with_one_new_changed_migration(
        "20240301080000_index_orders_total.sql",
        "-- +goose Up\nCREATE INDEX CONCURRENTLY idx_orders_total ON orders (total_cents);\n",
    );

    assert_eq!(
        stdout,
        "CRITICAL PGM003 db/migrations/20240301080000_index_orders_total.sql:2\n  \
         CONCURRENTLY cannot run inside a transaction. goose runs this file in one. Add \
         -- +goose NO TRANSACTION to the file, and goose runs each statement on its own.\n"
    );
}

#[test]
fn the_line_goose_drops_after_an_empty_statement_block_is_not_linted_or_replayed() {
    let project = copy_of_the_fixture_as_a_project(GOOSE_CONFIG);
    let migrations = project.path().join("db/migrations");
    std::fs::write(
        migrations.join("20240301080000_drop_orders.sql"),
        "-- +goose Up\n-- +goose StatementBegin\n-- +goose StatementEnd\nDROP TABLE orders;\n",
    )
    .expect("write migration");
    std::fs::write(
        migrations.join("20240302080000_index_orders_total.sql"),
        "-- +goose Up\nCREATE INDEX idx_orders_total ON orders (total_cents);\n",
    )
    .expect("write migration");

    let output = common::run_lint_in(
        project.path(),
        &[
            "--changed-files",
            "db/migrations/20240301080000_drop_orders.sql,db/migrations/20240302080000_index_orders_total.sql",
        ],
    );

    let reported: Vec<(String, String, usize)> = common::text_findings(&output)
        .into_iter()
        .map(|finding| (finding.rule, finding.file, finding.line))
        .collect();
    assert_eq!(
        reported,
        [(
            "PGM001".to_string(),
            "db/migrations/20240302080000_index_orders_total.sql".to_string(),
            2
        )]
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("existing table 'orders'"), "{stdout}");
    assert!(!stdout.contains("has not seen"), "{stdout}");
}

#[test]
fn a_statement_whose_first_line_goose_drops_is_linted_as_what_goose_sends() {
    let stdout = stdout_of_a_run_with_one_new_changed_migration(
        "20240301080000_add_users_x.sql",
        "-- +goose Up\n-- +goose StatementBegin\n-- +goose StatementEnd\nALTER TABLE users\n  ADD COLUMN x int;\n",
    );

    assert!(
        stdout.starts_with(
            "CRITICAL PGM902 db/migrations/20240301080000_add_users_x.sql:5\n  Statement fails \
             to parse: syntax error at or near \"ADD\"."
        ),
        "{stdout}"
    );
    assert_eq!(stdout.matches("PGM").count(), 2, "{stdout}");
}

#[test]
fn an_sql_file_without_a_version_in_the_directory_is_warned_about_on_every_run() {
    let project = copy_of_the_fixture_as_a_project(GOOSE_CONFIG);
    std::fs::write(
        project.path().join("db/migrations/schema.sql"),
        "CREATE TABLE dumped (id int);\n",
    )
    .expect("write file");

    let output = common::run_lint_in(
        project.path(),
        &[
            "--changed-files",
            &format!("db/migrations/{CONCURRENT_INDEX_WITH_NO_TRANSACTION}"),
        ],
    );

    assert_eq!(common::text_findings(&output), []);
    assert_eq!(output.status.code(), Some(0));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "Warning: 'db/migrations/schema.sql' is not read: its name does not start with a \
             version number of 1 or more and an underscore, so it is no goose migration. The \
             goose CLI fails while its migration directory holds such a .sql file, and runs no \
             migration.\n"
        ),
        "{stderr}"
    );
}

#[test]
fn the_fixture_has_no_file_that_is_warned_about_as_not_read() {
    let project = copy_of_the_fixture_as_a_project(GOOSE_CONFIG);

    let output = common::run_lint_in(project.path(), &[]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("is not read"), "{stderr}");
}

#[test]
fn a_path_that_is_a_file_without_a_goose_version_fails_the_run() {
    let project = copy_of_the_fixture_as_a_project(
        "[migrations]\npaths = [\"db/schema.sql\"]\nstrategy = \"goose\"\n",
    );
    std::fs::write(
        project.path().join("db/schema.sql"),
        "-- +goose Up\nCREATE TABLE dumped (id int);\n",
    )
    .expect("write file");

    let output = common::run_lint_in(project.path(), &[]);

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("db/schema.sql, which is not a goose SQL migration. goose reads a file")
            && stderr.contains("migrations.paths names "),
        "{stderr}"
    );
}

#[test]
fn a_go_and_an_sql_migration_with_one_version_fail_the_run_with_both_names() {
    let project = copy_of_the_fixture_as_a_project(GOOSE_CONFIG);
    std::fs::write(
        project.path().join("db/migrations/6_add_invoices.sql"),
        "-- +goose Up\nCREATE TABLE invoices (id bigint PRIMARY KEY);\n",
    )
    .expect("write migration");

    let output = common::run_lint_in(project.path(), &[]);

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("00006_backfill_orders_status.go")
            && stderr.contains("6_add_invoices.sql")
            && stderr.contains("both have version 6"),
        "{stderr}"
    );
}

#[test]
fn a_goose_file_is_one_forward_migration_with_the_default_strategy() {
    let project = copy_of_the_fixture_as_a_project("[migrations]\npaths = [\"db/migrations\"]\n");

    let output = common::run_lint_in(
        project.path(),
        &[
            "--changed-files",
            &format!("db/migrations/{CONCURRENT_INDEX_WITH_NO_TRANSACTION}"),
        ],
    );

    let reported: Vec<(String, usize)> = common::text_findings(&output)
        .into_iter()
        .map(|finding| (finding.rule, finding.line))
        .collect();
    assert_eq!(
        reported,
        [("PGM003".to_string(), 3), ("PGM003".to_string(), 6)],
        "the up and the down statement are linted as one file sent in one query"
    );
}

#[test]
fn two_files_with_one_version_fail_the_run_with_both_names() {
    let project = copy_of_the_fixture_as_a_project(GOOSE_CONFIG);
    std::fs::write(
        project.path().join("db/migrations/5_add_invoices.sql"),
        "-- +goose Up\nCREATE TABLE invoices (id bigint PRIMARY KEY);\n",
    )
    .expect("write migration");

    let output = common::run_lint_in(project.path(), &[]);

    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("00005_add_orders_status.sql")
            && stderr.contains("5_add_invoices.sql")
            && stderr.contains("both have version 5"),
        "{stderr}"
    );
}
