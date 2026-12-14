//! End-to-end run over `tests/fixtures/repos/parse-failures/`: migrations
//! with statements that fail to parse, through the binary. `V001` parses,
//! `V002` holds one statement that does not, and the tests choose which of
//! the later files are changed.

use std::path::PathBuf;
use std::process::Command;

struct Run {
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
    sarif: serde_json::Value,
}

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/repos/parse-failures")
}

const FILES_AFTER_THE_HISTORY: &[&str] = &[
    "V003__index_notes.sql",
    "V004__suppressed_typo.sql",
    "V005__five_typos.sql",
    "V006__unterminated_string.sql",
    "V007__suppressed_unterminated_string.sql",
    "V008__file_suppressed_unterminated_string.sql",
    "V009__grant_to_placeholder_role.sql",
];

/// A copy of the fixture in a directory of its own, where a run writes its
/// report beside the migrations: a report is written only inside the
/// project, and the fixture itself must stay as it is.
fn copy_of_the_fixture() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("tempdir");
    let migrations = project.path().join("migrations");
    std::fs::create_dir_all(&migrations).expect("create migrations dir");
    for entry in std::fs::read_dir(fixture_dir().join("migrations")).expect("read fixture") {
        let entry = entry.expect("fixture entry");
        std::fs::copy(entry.path(), migrations.join(entry.file_name())).expect("copy migration");
    }
    project
}

fn lint(changed_files: Option<&[&str]>, fail_on: &str, rules_toml: &str) -> Run {
    let project = copy_of_the_fixture();
    let output_dir = project.path().join("output");
    std::fs::write(
        project.path().join("pg-migration-lint.toml"),
        format!(
            "[migrations]\npaths = [\"migrations\"]\nstrategy = \"filename_lexicographic\"\n\n\
             [output]\nformats = [\"text\", \"sarif\"]\ndir = \"output\"\n\n\
             [cli]\nfail_on = \"{fail_on}\"\n\n{rules_toml}",
        ),
    )
    .expect("write config");

    let mut command = Command::new(env!("CARGO_BIN_EXE_pg-migration-lint"));
    command.current_dir(project.path());
    if let Some(changed_files) = changed_files {
        let paths: Vec<String> = changed_files
            .iter()
            .map(|name| format!("migrations/{name}"))
            .collect();
        command.args(["--changed-files", &paths.join(",")]);
    }
    let output = command.output().expect("run pg-migration-lint");

    let sarif = std::fs::read_to_string(output_dir.join("findings.sarif")).expect("read SARIF");
    Run {
        exit_code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        sarif: serde_json::from_str(&sarif).expect("parse SARIF"),
    }
}

/// `(rule, level, lines)` of every SARIF result in `file`: the line of each
/// of the result's locations.
fn sarif_results(run: &Run, file: &str) -> Vec<(String, String, Vec<u64>)> {
    run.sarif["runs"][0]["results"]
        .as_array()
        .expect("results array")
        .iter()
        .filter(|result| {
            result["locations"][0]["physicalLocation"]["artifactLocation"]["uri"]
                .as_str()
                .is_some_and(|uri| uri.ends_with(file))
        })
        .map(|result| {
            (
                result["ruleId"].as_str().expect("ruleId").to_string(),
                result["level"].as_str().expect("level").to_string(),
                result["locations"]
                    .as_array()
                    .expect("locations array")
                    .iter()
                    .map(|location| {
                        location["physicalLocation"]["region"]["startLine"]
                            .as_u64()
                            .expect("startLine")
                    })
                    .collect(),
            )
        })
        .collect()
}

fn parse_failure_warnings(run: &Run) -> Vec<&str> {
    run.stderr
        .lines()
        .filter(|line| line.contains("replayed, so later migrations"))
        .collect()
}

fn result(rule: &str, level: &str, lines: &[u64]) -> (String, String, Vec<u64>) {
    (rule.to_string(), level.to_string(), lines.to_vec())
}

#[test]
fn the_text_report_of_changed_files_with_statements_that_fail_to_parse() {
    let run = lint(Some(FILES_AFTER_THE_HISTORY), "none", "");

    assert_eq!(run.exit_code, Some(0), "stderr: {}", run.stderr);
    insta::assert_snapshot!(run.stdout);
}

#[test]
fn the_statement_that_fails_is_reported_and_the_one_after_it_is_still_linted() {
    let run = lint(Some(FILES_AFTER_THE_HISTORY), "none", "");

    assert_eq!(
        sarif_results(&run, "V003__index_notes.sql"),
        [
            result("PGM001", "error", &[2]),
            result("PGM902", "error", &[1]),
        ]
    );
}

#[test]
fn the_sarif_report_describes_the_rule() {
    let run = lint(Some(FILES_AFTER_THE_HISTORY), "none", "");

    let rules = run.sarif["runs"][0]["tool"]["driver"]["rules"]
        .as_array()
        .expect("rules array");
    let described: Vec<&str> = rules
        .iter()
        .filter(|rule| rule["id"] == "PGM902")
        .map(|rule| {
            rule["shortDescription"]["text"]
                .as_str()
                .expect("shortDescription")
        })
        .collect();
    assert_eq!(described, ["Statement fails to parse"]);
}

#[test]
fn a_suppression_comment_above_the_statement_that_fails_suppresses_the_finding() {
    let run = lint(Some(FILES_AFTER_THE_HISTORY), "none", "");

    assert_eq!(sarif_results(&run, "V004__suppressed_typo.sql"), []);
}

#[test]
fn five_statements_that_fail_in_one_file_are_one_grouped_finding() {
    let run = lint(Some(FILES_AFTER_THE_HISTORY), "none", "");

    assert_eq!(
        sarif_results(&run, "V005__five_typos.sql"),
        [result("PGM902", "error", &[1, 2, 3, 4, 6])]
    );
}

#[test]
fn a_file_with_an_unterminated_string_is_one_finding_at_its_first_line_and_nothing_else() {
    let run = lint(Some(FILES_AFTER_THE_HISTORY), "none", "");

    assert_eq!(
        sarif_results(&run, "V006__unterminated_string.sql"),
        [result("PGM902", "error", &[1])]
    );
}

#[test]
fn a_statement_that_fails_to_parse_fails_a_run_with_fail_on_critical() {
    let run = lint(Some(&["V006__unterminated_string.sql"]), "critical", "");

    assert_eq!(run.exit_code, Some(1), "stderr: {}", run.stderr);
}

#[test]
fn a_run_with_the_rule_disabled_reports_nothing_for_the_statement_and_exits_0() {
    let run = lint(
        Some(&["V006__unterminated_string.sql"]),
        "critical",
        "[rules]\ndisabled = [\"PGM902\"]\n",
    );

    assert_eq!(run.exit_code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(run.stdout, "");
}

#[test]
fn a_file_of_the_history_that_fails_to_parse_warns_on_stderr_and_does_not_fail_the_run() {
    let run = lint(Some(&["V004__suppressed_typo.sql"]), "info", "");

    assert_eq!(run.exit_code, Some(0), "stderr: {}", run.stderr);
    assert_eq!(run.stdout, "");
    assert_eq!(
        parse_failure_warnings(&run)[..2],
        [
            "Warning: 'migrations/V002__create_notes.sql' line 2: statement fails to parse \
             (syntax error at or near \"text\"). It is not replayed, so later migrations are \
             linted as if it changed nothing.",
            "Warning: 'migrations/V003__index_notes.sql' line 1: statement fails to parse \
             (syntax error at end of input). It is not replayed, so later migrations are \
             linted as if it changed nothing.",
        ]
    );
}

#[test]
fn an_unsplittable_file_of_the_history_warns_that_none_of_it_is_replayed() {
    let run = lint(Some(&["V004__suppressed_typo.sql"]), "info", "");

    let warnings: Vec<&str> = parse_failure_warnings(&run)
        .into_iter()
        .filter(|warning| warning.contains("V006__"))
        .collect();
    assert_eq!(
        warnings,
        [
            "Warning: 'migrations/V006__unterminated_string.sql' line 1: migration cannot be \
             split into statements (unterminated quoted string at or near \"'one row per \
             order; DROP TABLE notes; \"). None of it is replayed, so later migrations are \
             linted as if it changed nothing."
        ]
    );
}

#[test]
fn a_suppression_comment_in_a_file_of_the_history_does_not_silence_its_warning() {
    let run = lint(Some(&["V003__index_notes.sql"]), "none", "");

    let warned: Vec<&str> = parse_failure_warnings(&run)
        .into_iter()
        .filter(|warning| {
            warning.contains("V004__") || warning.contains("V007__") || warning.contains("V008__")
        })
        .collect();
    assert_eq!(warned.len(), 3, "stderr: {}", run.stderr);
}

#[test]
fn a_next_statement_suppression_at_the_top_of_an_unsplittable_file_suppresses_its_finding() {
    let run = lint(Some(FILES_AFTER_THE_HISTORY), "none", "");

    assert_eq!(
        sarif_results(&run, "V007__suppressed_unterminated_string.sql"),
        []
    );
}

#[test]
fn a_file_suppression_in_an_unsplittable_file_suppresses_its_finding() {
    let run = lint(Some(FILES_AFTER_THE_HISTORY), "none", "");

    assert_eq!(
        sarif_results(&run, "V008__file_suppressed_unterminated_string.sql"),
        []
    );
}

#[test]
fn a_statement_with_an_unresolved_placeholder_is_one_critical_finding() {
    let run = lint(Some(FILES_AFTER_THE_HISTORY), "none", "");

    assert_eq!(
        sarif_results(&run, "V009__grant_to_placeholder_role.sql"),
        [result("PGM902", "error", &[1])]
    );
}

#[test]
fn the_statements_that_parse_in_a_file_of_the_history_are_replayed() {
    let run = lint(Some(&["V003__index_notes.sql"]), "none", "");

    let stdout = &run.stdout;
    assert!(
        stdout.contains("CREATE INDEX on existing table 'notes' should use CONCURRENTLY")
            && !stdout.contains("has not seen 'notes' created"),
        "{stdout}"
    );
}

#[test]
fn linting_every_file_reports_the_statement_of_the_history_file_and_warns_about_nothing() {
    let run = lint(None, "none", "");

    assert_eq!(
        sarif_results(&run, "V002__create_notes.sql"),
        [result("PGM902", "error", &[2])]
    );
    assert_eq!(parse_failure_warnings(&run), [] as [&str; 0]);
}
