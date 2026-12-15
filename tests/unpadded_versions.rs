//! The order of plain SQL migration files whose version numbers differ in
//! width (SPEC §2.3): what the loader returns, and what a run of the binary
//! reports when a finding depends on that order.

use std::path::{Path, PathBuf};
use std::process::Command;

use pg_migration_lint::input::sql::SqlLoader;

const ANY_STATEMENT: &str = "SELECT 1;\n";

const UNSEEN_TABLE_NOTE_START: &str = "The linter has not seen";

const CREATE_ORDERS: &str =
    "CREATE TABLE orders (id bigint PRIMARY KEY, customer_id bigint NOT NULL);\n";
const CREATE_ORDERS_WITH_AN_INDEX: &str = "\
    CREATE TABLE orders (id bigint PRIMARY KEY, customer_id bigint NOT NULL);\n\
    CREATE INDEX idx_orders_customer_id ON orders (customer_id);\n";
const INDEX_ORDERS: &str =
    "CREATE INDEX CONCURRENTLY idx_orders_customer_id ON orders (customer_id);\n";
const INDEX_ORDERS_AGAIN: &str =
    "CREATE INDEX CONCURRENTLY idx_orders_customer ON orders (customer_id);\n";

fn write_migrations(directory: &Path, migrations: &[(&str, &str)]) {
    std::fs::create_dir_all(directory).expect("create migrations dir");
    for (name, sql) in migrations {
        std::fs::write(directory.join(name), sql).expect("write migration");
    }
}

fn write_migrations_named(directory: &Path, names: &[&str]) {
    let migrations: Vec<(&str, &str)> = names.iter().map(|name| (*name, ANY_STATEMENT)).collect();
    write_migrations(directory, &migrations);
}

fn files_in_load_order(paths: &[PathBuf]) -> Vec<PathBuf> {
    SqlLoader::default()
        .load(paths)
        .expect("load migrations")
        .units
        .into_iter()
        .map(|unit| unit.source_file)
        .collect()
}

#[rstest::rstest]
#[case::unpadded_versions_of_different_widths(&[
    "1_e.up.sql",
    "2_d.up.sql",
    "9_c.up.sql",
    "10_b.up.sql",
    "100_a.up.sql",
])]
#[case::zero_padded_versions_among_unpadded_ones(&[
    "000009_c.up.sql",
    "10_b.up.sql",
    "000011_a.up.sql",
])]
#[case::sequence_numbers_before_the_timestamps_that_replaced_them(&[
    "000012_c.up.sql",
    "20240131120000_b.up.sql",
    "20240201090000_a.up.sql",
])]
#[case::versions_around_the_largest_64_bit_number(&[
    "18446744073709551615_d.up.sql",
    "18446744073709551616_c.up.sql",
    "18446744073709551617_b.up.sql",
    "100000000000000000000_a.up.sql",
])]
#[case::a_version_with_several_parts_before_the_version_it_extends(&[
    "V1.1__c.sql",
    "V1_1__b.sql",
    "V1__a.sql",
])]
fn the_loader_returns_the_files_of_a_directory_in_this_order(#[case] in_order: &[&str]) {
    let directory = tempfile::tempdir().expect("tempdir");
    write_migrations_named(directory.path(), in_order);

    let loaded = files_in_load_order(&[directory.path().to_path_buf()]);

    let expected: Vec<PathBuf> = in_order
        .iter()
        .map(|name| directory.path().join(name))
        .collect();
    assert_eq!(loaded, expected);
}

#[test]
fn files_of_several_directories_load_by_file_name_not_by_directory() {
    let project = tempfile::tempdir().expect("tempdir");
    let first = project.path().join("a");
    let second = project.path().join("b");
    write_migrations_named(&first, &["10_b.up.sql", "3_c.up.sql"]);
    write_migrations_named(&second, &["2_d.up.sql", "20_a.up.sql"]);

    assert_eq!(
        files_in_load_order(&[first.clone(), second.clone()]),
        [
            second.join("2_d.up.sql"),
            first.join("3_c.up.sql"),
            first.join("10_b.up.sql"),
            second.join("20_a.up.sql"),
        ]
    );
}

#[test]
fn files_of_one_name_in_two_directories_load_in_the_order_the_directories_are_given() {
    let project = tempfile::tempdir().expect("tempdir");
    let core = project.path().join("core");
    let billing = project.path().join("billing");
    write_migrations_named(&core, &["000001_init.up.sql"]);
    write_migrations_named(&billing, &["000001_init.up.sql"]);

    assert_eq!(
        files_in_load_order(&[core.clone(), billing.clone()]),
        [
            core.join("000001_init.up.sql"),
            billing.join("000001_init.up.sql")
        ]
    );
    assert_eq!(
        files_in_load_order(&[billing.clone(), core.clone()]),
        [
            billing.join("000001_init.up.sql"),
            core.join("000001_init.up.sql")
        ]
    );
}

fn project_with_migrations(migrations: &[(&str, &str)]) -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("tempdir");
    write_migrations(&project.path().join("migrations"), migrations);
    project
}

fn copy_of_the_unpadded_versions_fixture() -> tempfile::TempDir {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/repos/unpadded-versions/migrations");
    let project = tempfile::tempdir().expect("tempdir");
    let migrations = project.path().join("migrations");
    std::fs::create_dir_all(&migrations).expect("create migrations dir");
    for entry in std::fs::read_dir(fixture).expect("read fixture") {
        let entry = entry.expect("fixture entry");
        std::fs::copy(entry.path(), migrations.join(entry.file_name())).expect("copy migration");
    }
    project
}

/// `(rule, line, message)` of every finding the binary reports in SARIF when
/// `changed_file` of `project`'s migrations is the only changed file.
fn findings_of_a_run_with_one_changed_file(
    project: &tempfile::TempDir,
    changed_file: &str,
) -> Vec<(String, u64, String)> {
    std::fs::write(
        project.path().join("pg-migration-lint.toml"),
        "[migrations]\npaths = [\"migrations\"]\nstrategy = \"filename_lexicographic\"\n\n\
         [output]\nformats = [\"sarif\"]\ndir = \"output\"\n\n\
         [cli]\nfail_on = \"none\"\n",
    )
    .expect("write config");

    let output = Command::new(env!("CARGO_BIN_EXE_pg-migration-lint"))
        .current_dir(project.path())
        .args(["--changed-files", &format!("migrations/{changed_file}")])
        .output()
        .expect("run pg-migration-lint");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let sarif =
        std::fs::read_to_string(project.path().join("output/findings.sarif")).expect("read SARIF");
    let sarif: serde_json::Value = serde_json::from_str(&sarif).expect("parse SARIF");
    sarif["runs"][0]["results"]
        .as_array()
        .expect("results array")
        .iter()
        .map(|result| {
            let location = &result["locations"][0]["physicalLocation"];
            assert_eq!(
                location["artifactLocation"]["uri"].as_str(),
                Some(format!("migrations/{changed_file}").as_str()),
                "a finding outside the changed file: {result}"
            );
            (
                result["ruleId"].as_str().expect("ruleId").to_string(),
                location["region"]["startLine"].as_u64().expect("startLine"),
                result["message"]["text"]
                    .as_str()
                    .expect("message")
                    .to_string(),
            )
        })
        .collect()
}

fn rules_and_lines(findings: &[(String, u64, String)]) -> Vec<(&str, u64)> {
    findings
        .iter()
        .map(|(rule, line, _)| (rule.as_str(), *line))
        .collect()
}

#[test]
fn the_index_v10_creates_is_reported_as_on_the_table_v2_created() {
    let project = copy_of_the_unpadded_versions_fixture();

    let findings = findings_of_a_run_with_one_changed_file(&project, "V10__index_orders.sql");

    assert_eq!(rules_and_lines(&findings), [("PGM001", 1)]);
    assert!(
        !findings[0].2.contains(UNSEEN_TABLE_NOTE_START),
        "{}",
        findings[0].2
    );
}

#[rstest::rstest]
#[case::the_index_2_created_beside_down_files_that_drop_it(
    &[
        ("2_create_orders.up.sql", CREATE_ORDERS_WITH_AN_INDEX),
        ("2_create_orders.down.sql", "DROP TABLE orders;\n"),
        ("10_index_orders.up.sql", INDEX_ORDERS_AGAIN),
        ("10_index_orders.down.sql", "DROP INDEX idx_orders_customer;\n"),
    ],
    "10_index_orders.up.sql"
)]
#[case::the_index_10_created_in_a_history_of_9_10_and_100(
    &[
        ("9_create_orders.up.sql", CREATE_ORDERS),
        ("10_index_orders.up.sql", INDEX_ORDERS),
        ("100_index_orders_again.up.sql", INDEX_ORDERS_AGAIN),
    ],
    "100_index_orders_again.up.sql"
)]
fn the_index_the_changed_file_creates_duplicates(
    #[case] migrations: &[(&str, &str)],
    #[case] changed_file: &str,
) {
    let project = project_with_migrations(migrations);

    let findings = findings_of_a_run_with_one_changed_file(&project, changed_file);

    assert_eq!(rules_and_lines(&findings), [("PGM508", 1)]);
}
