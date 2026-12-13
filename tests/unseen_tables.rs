//! End-to-end run over `tests/fixtures/repos/unseen-tables/`: a history that
//! starts after its first tables exist. `V001` is replayed and every later
//! file is changed.

use std::path::PathBuf;
use std::process::Command;

struct Report {
    stdout: String,
    sarif: serde_json::Value,
}

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/repos/unseen-tables")
}

fn changed_files() -> String {
    let migrations = fixture_dir().join("migrations");
    let mut files: Vec<String> = std::fs::read_dir(&migrations)
        .expect("read migrations dir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| !name.to_string_lossy().starts_with("V001"))
        })
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    files.sort();
    files.join(",")
}

fn lint_fixture_as_text_and_sarif() -> Report {
    let tmp = tempfile::tempdir().expect("tempdir");
    let output_dir = tmp.path().join("output");
    let config_path = tmp.path().join("pg-migration-lint.toml");
    std::fs::write(
        &config_path,
        format!(
            "[migrations]\npaths = [\"{migrations}\"]\nstrategy = \"filename_lexicographic\"\n\n\
             [output]\nformats = [\"text\", \"sarif\"]\ndir = \"{output}\"\n\n\
             [cli]\nfail_on = \"none\"\n",
            migrations = fixture_dir().join("migrations").display(),
            output = output_dir.display(),
        ),
    )
    .expect("write config");

    let output = Command::new(env!("CARGO_BIN_EXE_pg-migration-lint"))
        .current_dir(fixture_dir())
        .args(["--config", &config_path.to_string_lossy()])
        .args(["--changed-files", &changed_files()])
        .output()
        .expect("run pg-migration-lint");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let sarif = std::fs::read_to_string(output_dir.join("findings.sarif")).expect("read SARIF");
    Report {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        sarif: serde_json::from_str(&sarif).expect("parse SARIF"),
    }
}

/// One `(rule, line, message)` per location of every SARIF result in `file`.
/// A result with one location has its message on the result, and a grouped
/// result has one on each location.
fn sarif_location_messages(report: &Report, file: &str) -> Vec<Vec<(String, u64, String)>> {
    let results = report.sarif["runs"][0]["results"]
        .as_array()
        .expect("results array");
    results
        .iter()
        .filter(|result| {
            result["locations"][0]["physicalLocation"]["artifactLocation"]["uri"]
                .as_str()
                .is_some_and(|uri| uri.ends_with(file))
        })
        .map(|result| {
            let rule = result["ruleId"].as_str().expect("ruleId");
            result["locations"]
                .as_array()
                .expect("locations array")
                .iter()
                .map(|location| {
                    let message = location["message"]["text"]
                        .as_str()
                        .or(result["message"]["text"].as_str())
                        .expect("message");
                    (
                        rule.to_string(),
                        location["physicalLocation"]["region"]["startLine"]
                            .as_u64()
                            .expect("startLine"),
                        message.to_string(),
                    )
                })
                .collect()
        })
        .collect()
}

fn rules_and_lines(report: &Report, file: &str) -> Vec<(String, u64)> {
    sarif_location_messages(report, file)
        .into_iter()
        .flatten()
        .map(|(rule, line, _)| (rule, line))
        .collect()
}

const UNSEEN_TABLE_NOTE_START: &str = "The linter has not seen";

#[test]
fn the_text_report_of_a_history_with_unseen_tables() {
    let report = lint_fixture_as_text_and_sarif();

    insta::assert_snapshot!(report.stdout);
}

#[test]
fn the_sarif_report_gives_a_finding_on_an_unseen_table_the_note() {
    let report = lint_fixture_as_text_and_sarif();

    assert_eq!(
        sarif_location_messages(&report, "V002__index_orders.sql"),
        [[(
            "PGM001".to_string(),
            1,
            "CREATE INDEX on existing table 'orders' should use CONCURRENTLY to avoid holding \
             a SHARE lock that blocks writes. The linter has not seen 'orders' created in the \
             migration history: it assumes the table exists and knows nothing else about it."
                .to_string()
        )]]
    );
}

#[test]
fn a_suppressed_finding_on_an_unseen_table_is_not_reported() {
    let report = lint_fixture_as_text_and_sarif();

    assert_eq!(rules_and_lines(&report, "V003__drop_reports.sql"), []);
}

#[test]
fn findings_on_unseen_tables_and_on_tables_in_the_history_group_separately() {
    let report = lint_fixture_as_text_and_sarif();

    let lines_and_notes: Vec<Vec<(u64, bool)>> =
        sarif_location_messages(&report, "V004__index_regions.sql")
            .into_iter()
            .map(|result| {
                result
                    .into_iter()
                    .map(|(_, line, message)| (line, message.contains(UNSEEN_TABLE_NOTE_START)))
                    .collect()
            })
            .collect();
    assert_eq!(
        lines_and_notes,
        [
            vec![(1, false)],
            vec![(2, true), (3, true), (5, true), (6, true), (7, true)],
            vec![(4, false)],
        ]
    );
}

#[test]
fn a_swap_reports_the_rename_and_the_drop_of_the_unseen_table_and_nothing_on_its_replacement() {
    let report = lint_fixture_as_text_and_sarif();

    let noted: Vec<(String, u64)> = sarif_location_messages(&report, "V005__swap_orders.sql")
        .into_iter()
        .flatten()
        .filter(|(_, _, message)| message.contains(UNSEEN_TABLE_NOTE_START))
        .map(|(rule, line, _)| (rule, line))
        .collect();
    assert_eq!(
        noted,
        [("PGM201".to_string(), 4), ("PGM504".to_string(), 2)]
    );
    assert_eq!(
        rules_and_lines(&report, "V006__rebuild_legacy.sql"),
        [("PGM504".to_string(), 2)]
    );
}

#[test]
fn create_table_if_not_exists_of_an_unseen_name_makes_it_a_new_table() {
    let report = lint_fixture_as_text_and_sarif();

    assert_eq!(
        rules_and_lines(&report, "V007__create_settings_if_missing.sql"),
        []
    );
}

#[test]
fn altering_a_view_and_a_sequence_the_history_creates_is_not_reported() {
    let report = lint_fixture_as_text_and_sarif();

    assert_eq!(
        rules_and_lines(&report, "V008__rename_customer_emails.sql"),
        []
    );
}

#[test]
fn dropping_a_name_before_creating_a_temporary_table_under_it_is_not_reported() {
    let report = lint_fixture_as_text_and_sarif();

    assert_eq!(rules_and_lines(&report, "V009__stage_customer_ids.sql"), []);
}
