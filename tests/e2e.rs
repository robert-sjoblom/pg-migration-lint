//! End-to-end tests that invoke the compiled `pg-migration-lint` binary as a subprocess.
//!
//! These tests exercise the full pipeline including CLI argument parsing, config loading,
//! output file generation, and exit codes.

mod common;

use common::{
    binary_path, linted_files_summaries, run_lint_in, severity_rule_and_line_of_each_text_finding,
};
use pg_migration_lint::config::{FailOn, OutputFormat};
use pg_migration_lint::rules::RuleId;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use strum::VariantArray;

/// Root of the test fixtures directory.
fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/repos")
}

/// Path to a specific fixture repo.
fn fixture_path(name: &str) -> PathBuf {
    fixtures_dir().join(name)
}

/// `suppressed/migrations/V001__baseline.sql` is a symbolic link to the
/// baseline of `all-rules`, which the linter reads only in a project that
/// holds both repos.
fn directory_of_the_fixture_repos_that_share_a_baseline() -> PathBuf {
    fixtures_dir()
}

/// Run the binary with the given arguments in a new, empty directory, so
/// that it finds no config file and no migration the arguments do not name.
fn run_lint(args: &[&str]) -> Output {
    output_in_an_empty_directory(Command::new(binary_path()).args(args))
}

fn output_in_an_empty_directory(command: &mut Command) -> Output {
    let empty_directory = tempfile::tempdir().expect("tempdir");
    command
        .current_dir(empty_directory.path())
        .output()
        .expect("failed to execute pg-migration-lint binary")
}

/// Write a minimal TOML config file pointing to the given migrations dir,
/// with output in the given output dir. Returns the path to the config file.
fn write_temp_config(
    dir: &Path,
    migrations_path: &str,
    output_dir: &str,
    formats: &[&str],
    fail_on: &str,
) -> PathBuf {
    let format_list = formats
        .iter()
        .map(|f| format!("\"{}\"", f))
        .collect::<Vec<_>>()
        .join(", ");

    let config_content = format!(
        r#"[migrations]
paths = ["{}"]
strategy = "filename_lexicographic"

[output]
formats = [{}]
dir = "{}"

[cli]
fail_on = "{}"
"#,
        migrations_path, format_list, output_dir, fail_on
    );

    let config_path = dir.join("pg-migration-lint.toml");
    std::fs::write(&config_path, config_content).expect("write config");
    config_path
}

/// Append raw TOML to an existing config file written by `write_temp_config`.
/// Used to add a `[rules]` section without changing `write_temp_config`'s
/// signature (it has many call sites that don't care about rule selection).
fn append_to_config(config_path: &Path, extra_toml: &str) {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(config_path)
        .expect("open config for append");
    file.write_all(extra_toml.as_bytes())
        .expect("append to config");
}

/// Collect all .sql file paths in the migrations dir of a fixture, as absolute paths.
fn all_migration_files(fixture_name: &str) -> Vec<PathBuf> {
    let migrations_dir = fixture_path(fixture_name).join("migrations");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&migrations_dir)
        .expect("read migrations dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map(|e| e == "sql").unwrap_or(false))
        .collect();
    files.sort();
    files
}

/// Collect non-baseline .sql file paths (everything except V001) as absolute paths.
/// V001 is the baseline that gets replayed but not linted.
fn changed_migration_files(fixture_name: &str) -> Vec<PathBuf> {
    let migrations_dir = fixture_path(fixture_name).join("migrations");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&migrations_dir)
        .expect("read migrations dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.extension().map(|e| e == "sql").unwrap_or(false)
                && !p.file_name().unwrap().to_string_lossy().starts_with("V001")
        })
        .collect();
    files.sort();
    files
}

/// Join file paths into a comma-separated string for --changed-files.
fn comma_join(files: &[PathBuf]) -> String {
    files
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join(",")
}

// ===========================================================================
// Exit code tests
// ===========================================================================

#[test]
fn test_exit_0_clean_repo() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("clean").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["text"],
        "critical",
    );

    let files = all_migration_files("clean");
    let changed = comma_join(&files);

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--changed-files",
        &changed,
        "--format",
        "text",
    ]);

    assert_eq!(
        output.status.code(),
        Some(0),
        "Clean repo should exit 0. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_exit_1_findings_above_threshold() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["text"],
        "info", // fail on INFO means any finding triggers exit 1
    );

    let changed = comma_join(&changed_migration_files("all-rules"));

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--changed-files",
        &changed,
        "--format",
        "text",
    ]);

    assert_eq!(
        output.status.code(),
        Some(1),
        "All-rules repo with --fail-on info should exit 1. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_exit_0_findings_below_threshold() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("suppressed").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["text"],
        "critical",
    );

    let changed = comma_join(&changed_migration_files("suppressed"));

    let output = run_lint_in(
        &directory_of_the_fixture_repos_that_share_a_baseline(),
        &[
            "--config",
            &config_path.to_string_lossy(),
            "--changed-files",
            &changed,
            "--format",
            "text",
        ],
    );

    assert_eq!(
        output.status.code(),
        Some(0),
        "Suppressed repo should exit 0. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn test_exit_2_bad_config_nonexistent() {
    let output = run_lint(&["--config", "nonexistent_config_12345.toml"]);

    assert_eq!(
        output.status.code(),
        Some(2),
        "Nonexistent config should exit 2. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Config file not found"),
        "Should mention config file not found. stderr: {}",
        stderr
    );
}

fn assert_strategy_config_exits_2(strategy_settings: &str, extra_args: &[&str], expected: &str) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let config_path = tmp.path().join("pg-migration-lint.toml");
    let migrations = fixture_path("all-rules").join("migrations");
    std::fs::write(
        &config_path,
        format!(
            "[migrations]\npaths = [\"{}\"]\n{strategy_settings}",
            migrations.display()
        ),
    )
    .expect("write config");
    let config_arg = config_path.to_string_lossy().to_string();
    let mut args = vec!["--config", config_arg.as_str(), "--format", "text"];
    args.extend(extra_args);

    let output = run_lint(&args);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(stderr.contains(expected), "stderr: {stderr}");
    assert!(output.stdout.is_empty());
}

#[rstest::rstest]
#[case::lint(&[])]
#[case::validate_config(&["--validate-config"])]
#[case::list_rules(&["--list-rules"])]
fn unknown_migrations_strategy_exits_2_and_lists_the_valid_ones(#[case] extra_args: &[&str]) {
    assert_strategy_config_exits_2(
        "strategy = \"flyway\"\n",
        extra_args,
        "unknown migrations.strategy 'flyway'. Valid values: filename_lexicographic, liquibase, goose",
    );
}

#[rstest::rstest]
#[case::lint(&[])]
#[case::validate_config(&["--validate-config"])]
#[case::list_rules(&["--list-rules"])]
fn unknown_liquibase_strategy_exits_2_when_the_migrations_strategy_is_not_liquibase(
    #[case] extra_args: &[&str],
) {
    assert_strategy_config_exits_2(
        "strategy = \"filename_lexicographic\"\n[liquibase]\nstrategy = \"brige\"\n",
        extra_args,
        "line 5: unknown liquibase.strategy 'brige'. Valid values: bridge",
    );
}

const HOW_TO_GET_THE_BRIDGE_JAR: &str = "The bridge needs a `java` of version 17 or newer on PATH \
     and the liquibase-bridge.jar of this release: set `bridge: true` on the GitHub Action, which \
     installs it, or download it from the assets of the release on GitHub and set \
     liquibase.bridge_jar_path to it.";

#[rstest::rstest]
fn liquibase_strategy_of_a_removed_loader_exits_2_and_says_what_to_do_instead(
    #[values("auto", "update-sql")] removed_strategy: &str,
    #[values(&[], &["--validate-config"], &["--list-rules"])] extra_args: &[&str],
) {
    assert_strategy_config_exits_2(
        &format!("strategy = \"liquibase\"\n[liquibase]\nstrategy = \"{removed_strategy}\"\n"),
        extra_args,
        &format!(
            "Invalid configuration: line 5: liquibase.strategy = \"{removed_strategy}\" was \
             removed in 3.0: the bridge JAR is the only Liquibase loader, and `liquibase \
             update-sql` is no longer run. Delete the line, or write strategy = \"bridge\". \
             {HOW_TO_GET_THE_BRIDGE_JAR}"
        ),
    );
}

#[rstest::rstest]
fn liquibase_strategy_of_a_removed_loader_in_a_plain_sql_project_exits_2_without_bridge_advice(
    #[values("auto", "update-sql")] removed_strategy: &str,
    #[values(&[], &["--validate-config"], &["--list-rules"])] extra_args: &[&str],
) {
    assert_strategy_config_exits_2(
        &format!(
            "strategy = \"filename_lexicographic\"\n[liquibase]\nstrategy = \"{removed_strategy}\"\n"
        ),
        extra_args,
        &format!(
            "Invalid configuration: line 5: liquibase.strategy = \"{removed_strategy}\" was \
             removed in 3.0: the bridge JAR is the only Liquibase loader, and `liquibase \
             update-sql` is no longer run. Delete the line, or write strategy = \"bridge\"\n"
        ),
    );
}

#[rstest::rstest]
fn liquibase_binary_path_exits_2_as_a_removed_key(
    #[values(&[], &["--validate-config"], &["--list-rules"])] extra_args: &[&str],
) {
    assert_strategy_config_exits_2(
        "strategy = \"liquibase\"\n[liquibase]\nbinary_path = \"/usr/local/bin/liquibase\"\n",
        extra_args,
        &format!(
            "Invalid configuration: line 5: liquibase.binary_path was removed in 3.0. It \
             named the Liquibase CLI for `liquibase update-sql`, which is no longer run: the \
             bridge JAR is the only Liquibase loader. Delete this line. \
             {HOW_TO_GET_THE_BRIDGE_JAR}"
        ),
    );
}

#[test]
fn liquibase_properties_file_exits_2_as_a_removed_key() {
    assert_strategy_config_exits_2(
        "strategy = \"liquibase\"\n[liquibase]\nproperties_file = \"liquibase.properties\"\n",
        &[],
        "Invalid configuration: line 5: liquibase.properties_file was removed in 3.0. Only \
         `liquibase update-sql` read it, as --defaults-file, and that loader is no longer run. \
         The bridge JAR, the only Liquibase loader, never read it; delete this line",
    );
}

#[test]
fn test_exit_2_invalid_config_content() {
    // Create a file with invalid TOML content
    let tmp = tempfile::tempdir().expect("tempdir");
    let config_path = tmp.path().join("bad.toml");
    std::fs::write(&config_path, "this is not { valid toml =").expect("write bad config");

    let output = run_lint(&["--config", &config_path.to_string_lossy()]);

    assert_eq!(
        output.status.code(),
        Some(2),
        "Invalid TOML config should exit 2. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn an_unreadable_config_file_is_reported_once() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output = run_lint(&["--config", &tmp.path().to_string_lossy()]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    let expected_start = format!(
        "Error: Failed to load configuration from {}: IO error reading config file: ",
        tmp.path().display()
    );
    let error_line = stderr
        .lines()
        .find(|line| line.starts_with(&expected_start))
        .unwrap_or_else(|| panic!("no config error. stderr: {stderr}"));
    let cause = error_line
        .rsplit(": ")
        .next()
        .expect("rsplit yields at least one part");
    assert_eq!(error_line.matches(cause).count(), 1, "stderr: {stderr}");
}

#[test]
fn a_toml_syntax_error_is_reported_once_with_no_empty_line_after_it() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let config_path = tmp.path().join("bad.toml");
    std::fs::write(&config_path, "[migrations").expect("write bad config");

    let output = run_lint(&["--config", &config_path.to_string_lossy()]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(
        stderr.starts_with(&format!(
            "Error: Failed to load configuration from {}: TOML parse error",
            config_path.display()
        )),
        "stderr: {stderr}"
    );
    assert_eq!(stderr.matches("TOML parse error").count(), 1, "{stderr}");
    assert_eq!(stderr.matches("unclosed table").count(), 1, "{stderr}");
    assert!(
        stderr.ends_with("unclosed table, expected `]`\n"),
        "stderr: {stderr:?}"
    );
}

#[test]
fn a_missing_migrations_path_is_reported_once() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let missing = tmp.path().join("no-such-dir");
    let config_path = write_temp_config(
        tmp.path(),
        &missing.to_string_lossy(),
        &tmp.path().join("out").to_string_lossy(),
        &["text"],
        "none",
    );

    let output = run_lint(&["--config", &config_path.to_string_lossy()]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    let expected = format!(
        "Error: Failed to load migrations: IO error reading {}: path does not exist",
        missing.display()
    );
    assert!(
        stderr.lines().any(|line| line == expected),
        "stderr: {stderr}"
    );
}

#[test]
fn a_report_directory_that_is_a_file_is_a_configuration_error_that_names_the_file() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations = tmp.path().join("migrations");
    std::fs::create_dir_all(&migrations).expect("create migrations dir");
    std::fs::write(tmp.path().join("out"), "").expect("write file");
    let config_path = write_temp_config(tmp.path(), "migrations", "out", &["sarif"], "none");

    let output = run_lint_in(tmp.path(), &["--config", &config_path.to_string_lossy()]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert_eq!(
        stderr,
        format!(
            "Error: Configuration error: output.dir 'out' passes {}, which is not a directory. \
             Delete or rename it, or set [output] dir to another directory of the project\n",
            std::fs::canonicalize(tmp.path())
                .expect("canonical tempdir")
                .join("out")
                .display()
        )
    );
}

#[test]
fn a_report_directory_that_cannot_be_looked_at_is_reported_once_with_its_path() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations = tmp.path().join("migrations");
    std::fs::create_dir_all(&migrations).expect("create migrations dir");
    let name_over_the_limit_of_a_file_system = "n".repeat(300);
    let config_path = write_temp_config(
        tmp.path(),
        "migrations",
        &name_over_the_limit_of_a_file_system,
        &["sarif"],
        "none",
    );

    let output = run_lint_in(tmp.path(), &["--config", &config_path.to_string_lossy()]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    let directory = std::fs::canonicalize(tmp.path())
        .expect("canonical tempdir")
        .join(&name_over_the_limit_of_a_file_system);
    let start = format!(
        "Error: Failed to check the report directory: cannot look at '{}': ",
        directory.display()
    );
    let cause = stderr
        .strip_prefix(&start)
        .unwrap_or_else(|| panic!("no report error. stderr: {stderr}"))
        .trim_end();
    assert_eq!(stderr.lines().count(), 1, "stderr: {stderr}");
    assert_eq!(stderr.matches(cause).count(), 1, "stderr: {stderr}");
}

// ===========================================================================
// Output file tests
// ===========================================================================

#[test]
fn test_sarif_output_file_created() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["sarif"],
        "critical",
    );

    let changed = comma_join(&changed_migration_files("all-rules"));

    let _output = run_lint_in(
        tmp.path(),
        &[
            "--config",
            &config_path.to_string_lossy(),
            "--changed-files",
            &changed,
            "--format",
            "sarif",
        ],
    );

    let sarif_path = output_dir.join("findings.sarif");
    assert!(
        sarif_path.exists(),
        "SARIF file should be created at {}",
        sarif_path.display()
    );

    let content = std::fs::read_to_string(&sarif_path).expect("read SARIF file");
    let parsed: serde_json::Value = serde_json::from_str(&content).expect("parse SARIF JSON");

    // Verify it has the SARIF schema and version
    assert_eq!(
        parsed["$schema"],
        "https://raw.githubusercontent.com/oasis-tcs/sarif-spec/main/sarif-2.1/schema/sarif-schema-2.1.0.json",
        "SARIF $schema should be the 2.1.0 schema URL"
    );
    assert_eq!(parsed["version"], "2.1.0", "SARIF version should be 2.1.0");

    // Verify there are results
    let results = parsed["runs"][0]["results"]
        .as_array()
        .expect("results array");
    assert!(
        !results.is_empty(),
        "SARIF results should not be empty for all-rules fixture"
    );
}

fn assert_exits_2_with_stderr(output: &Output, expected_stderr: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert_eq!(stderr, expected_stderr);
}

#[test]
fn a_config_asking_for_the_removed_sonarqube_format_is_a_config_error() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let output_dir = tmp.path().join("output");
    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["sarif", "sonarqube"],
        "critical",
    );

    let output = run_lint(&["--config", &config_path.to_string_lossy()]);

    assert_exits_2_with_stderr(
        &output,
        &format!(
            "Error: Failed to load configuration from {}: Invalid configuration: \
             the output format 'sonarqube' in output.formats was removed in 3.0. \
             Remaining formats: sarif, text\n",
            config_path.display()
        ),
    );
    assert!(!output_dir.exists(), "no report is written");
}

#[test]
fn the_format_flag_asking_for_the_removed_sonarqube_format_exits_2_without_calling_it_configuration()
 {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let output_dir = tmp.path().join("output");
    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["sarif"],
        "critical",
    );

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--format",
        "sonarqube",
    ]);

    assert_exits_2_with_stderr(
        &output,
        "Error: the output format 'sonarqube' for --format was removed in 3.0. \
         Remaining formats: sarif, text\n",
    );
    assert!(!output_dir.exists(), "no report is written");
}

fn lint_fixture_with_formats(
    tmp: &Path,
    fixture: &str,
    config_formats: &[&str],
    extra_args: &[&str],
) -> Output {
    let config_path = write_temp_config(
        tmp,
        &fixture_path(fixture).join("migrations").to_string_lossy(),
        &tmp.join("output").to_string_lossy(),
        config_formats,
        "none",
    );
    let config_arg = config_path.to_string_lossy().to_string();
    let mut args = vec!["--config", config_arg.as_str()];
    args.extend(extra_args);
    run_lint_in(tmp, &args)
}

fn lint_clean_fixture_with_formats(
    tmp: &Path,
    config_formats: &[&str],
    format_arg: Option<&str>,
) -> Output {
    match format_arg {
        Some(format_arg) => {
            lint_fixture_with_formats(tmp, "clean", config_formats, &["--format", format_arg])
        }
        None => lint_fixture_with_formats(tmp, "clean", config_formats, &[]),
    }
}

#[test]
fn format_argument_in_upper_case_writes_that_report() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output = lint_clean_fixture_with_formats(tmp.path(), &["text"], Some("SARIF"));

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert!(
        tmp.path().join("output/findings.sarif").exists(),
        "stderr: {stderr}"
    );
}

#[test]
fn config_formats_in_upper_case_write_those_reports() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output = lint_fixture_with_formats(tmp.path(), "all-rules", &["SARIF", "Text"], &[]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert!(tmp.path().join("output/findings.sarif").exists());
    assert!(stdout.contains("V001__baseline.sql"), "stdout: {stdout}");
}

#[rstest::rstest]
#[case::unknown_name("junit")]
#[case::misspelled("sarfi")]
#[case::empty("")]
fn unknown_format_argument_exits_2_before_linting(#[case] format_arg: &str) {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output = lint_clean_fixture_with_formats(tmp.path(), &["sarif"], Some(format_arg));

    assert_exits_2_with_stderr(
        &output,
        &format!(
            "Error: unknown output format '{format_arg}' for --format. \
             Valid values: sarif, text\n"
        ),
    );
    assert!(!tmp.path().join("output").exists());
}

#[rstest::rstest]
#[case::two_formats("text,sarif")]
#[case::trailing_comma("sarif,")]
fn comma_list_as_format_argument_exits_2_saying_where_several_formats_go(#[case] format_arg: &str) {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output = lint_clean_fixture_with_formats(tmp.path(), &["sarif"], Some(format_arg));

    assert_exits_2_with_stderr(
        &output,
        &format!(
            "Error: unknown output format '{format_arg}' for --format. \
             Valid values: sarif, text. --format takes one format; to write several reports, \
             list them under [output] formats in the config file\n"
        ),
    );
    assert!(!tmp.path().join("output").exists());
}

#[rstest::rstest]
#[case::unknown_name(
    "junit",
    "Error: unknown output format 'junit' for --format. Valid values: sarif, text\n"
)]
#[case::removed_format(
    "sonarqube",
    "Error: the output format 'sonarqube' for --format was removed in 3.0. \
     Remaining formats: sarif, text\n"
)]
fn validate_config_rejects_an_unknown_format_argument(
    #[case] format_arg: &str,
    #[case] expected_stderr: &str,
) {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output = lint_fixture_with_formats(
        tmp.path(),
        "clean",
        &["sarif"],
        &["--validate-config", "--format", format_arg],
    );

    assert_exits_2_with_stderr(&output, expected_stderr);
}

#[test]
fn list_rules_rejects_a_config_file_with_an_unknown_format() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output =
        lint_fixture_with_formats(tmp.path(), "clean", &["sarif", "junit"], &["--list-rules"]);

    assert_exits_2_with_stderr(
        &output,
        &format!(
            "Error: Failed to load configuration from {}: Invalid configuration: \
             unknown output format 'junit' in output.formats. Valid values: sarif, text\n",
            tmp.path().join("pg-migration-lint.toml").display()
        ),
    );
}

fn paragraph_starting_with<'a>(text: &'a str, start: &str) -> &'a str {
    text.split("\n\n")
        .find(|paragraph| paragraph.trim_start().starts_with(start))
        .unwrap_or_else(|| panic!("no paragraph starts with {start:?} in:\n{text}"))
}

#[test]
fn every_output_format_is_named_in_the_format_help_and_the_output_config_reference() {
    let help = run_lint(&["--help"]);
    let help = String::from_utf8_lossy(&help.stdout);
    let format_help = paragraph_starting_with(&help, "--format");
    let reference = run_lint(&["--explain-config", "output"]);
    let reference = String::from_utf8_lossy(&reference.stdout);
    let formats_values = paragraph_starting_with(&reference, "formats =")
        .lines()
        .find(|line| line.trim_start().starts_with("Values:"))
        .expect("the formats entry lists its values");

    for format in OutputFormat::VARIANTS {
        let name = format.name();
        assert!(format_help.contains(name), "{name} in: {format_help}");
        assert!(
            formats_values.contains(&format!("\"{name}\"")),
            "{name} in: {formats_values}"
        );
    }
}

#[test]
fn the_fail_on_help_the_cli_config_reference_and_the_error_list_the_same_values() {
    let listed = FailOn::VALID_VALUES.join(", ");
    let quoted = FailOn::VALID_VALUES
        .map(|value| format!("\"{value}\""))
        .join(", ");

    let github_review_help: &[&str] = &["github-review", "--help"];
    let help_of_every_command = [&["--help"][..], github_review_help]
        .into_iter()
        .filter(|args| *args != github_review_help || cfg!(feature = "github-review"));
    for help_args in help_of_every_command {
        let help = run_lint(help_args);
        let help = String::from_utf8_lossy(&help.stdout);
        let fail_on_help = paragraph_starting_with(&help, "--fail-on");
        assert!(
            fail_on_help.contains(&format!("({listed})")),
            "{help_args:?}: {fail_on_help}"
        );
    }

    let reference = run_lint(&["--explain-config", "cli"]);
    let reference = String::from_utf8_lossy(&reference.stdout);
    assert!(
        reference.contains(&format!("    Values: {quoted}\n")),
        "{reference}"
    );

    let rejected = run_lint(&["--fail-on", "sometimes"]);
    let stderr = String::from_utf8_lossy(&rejected.stderr);
    assert!(
        stderr.ends_with(&format!("Valid values: {listed}\n")),
        "stderr: {stderr}"
    );
}

const BLOCKER_REMOVED_VALID_VALUES: &str = "was removed in 3.0. No finding ever had it, so it \
     never failed a run; write none to keep that. Valid values: critical, major, minor, info, none";

#[test]
fn fail_on_blocker_in_the_config_file_exits_2_before_linting() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let config_path = write_temp_config(
        tmp.path(),
        &fixture_path("all-rules")
            .join("migrations")
            .to_string_lossy(),
        &tmp.path().join("output").to_string_lossy(),
        &["text"],
        "blocker",
    );

    let output = run_lint(&["--config", &config_path.to_string_lossy()]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(
        stderr.contains(&format!(
            "the severity 'blocker' in cli.fail_on {BLOCKER_REMOVED_VALID_VALUES}"
        )),
        "stderr: {stderr}"
    );
    assert!(!stderr.contains("finding(s)"), "stderr: {stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
}

fn lint_all_rules_fixture_with_fail_on_flag(value: &str) -> Output {
    let tmp = tempfile::tempdir().expect("tempdir");
    let config_path = write_temp_config(
        tmp.path(),
        &fixture_path("all-rules")
            .join("migrations")
            .to_string_lossy(),
        &tmp.path().join("output").to_string_lossy(),
        &["text"],
        "critical",
    );

    run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--fail-on",
        value,
    ])
}

#[test]
fn fail_on_blocker_on_the_command_line_exits_2_before_linting() {
    let output = lint_all_rules_fixture_with_fail_on_flag("blocker");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert_eq!(
        stderr,
        format!("Error: the severity 'blocker' for --fail-on {BLOCKER_REMOVED_VALID_VALUES}\n")
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
}

#[test]
fn unknown_fail_on_on_the_command_line_exits_2_before_linting() {
    let output = lint_all_rules_fixture_with_fail_on_flag("sometimes");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert_eq!(
        stderr,
        "Error: unknown severity 'sometimes' for --fail-on. \
         Valid values: critical, major, minor, info, none\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
}

#[rstest::rstest]
#[case::empty("")]
#[case::leading_space(" critical")]
#[case::trailing_space("critical ")]
fn an_empty_or_whitespace_padded_fail_on_flag_is_rejected_as_written(#[case] value: &str) {
    let output = lint_all_rules_fixture_with_fail_on_flag(value);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert_eq!(
        stderr,
        format!(
            "Error: unknown severity '{value}' for --fail-on. \
             Valid values: critical, major, minor, info, none\n"
        )
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
}

#[rstest::rstest]
#[case::removed(
    "blocker",
    "Error: the severity 'blocker' for --fail-on was removed in 3.0."
)]
#[case::unknown("sometimes", "Error: unknown severity 'sometimes' for --fail-on.")]
fn validate_config_rejects_a_bad_fail_on_flag(#[case] value: &str, #[case] message_start: &str) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let config_path = write_temp_config(
        tmp.path(),
        &fixture_path("clean").join("migrations").to_string_lossy(),
        &tmp.path().join("output").to_string_lossy(),
        &["text"],
        "critical",
    );

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--validate-config",
        "--fail-on",
        value,
    ]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(stderr.starts_with(message_start), "stderr: {stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
}

#[cfg(feature = "github-review")]
#[test]
fn github_review_rejects_a_bad_fail_on_flag_before_it_needs_a_pull_request() {
    for (value, message) in [
        (
            "blocker",
            format!("Error: the severity 'blocker' for --fail-on {BLOCKER_REMOVED_VALID_VALUES}\n"),
        ),
        (
            "sometimes",
            "Error: unknown severity 'sometimes' for --fail-on. \
             Valid values: critical, major, minor, info, none\n"
                .to_string(),
        ),
    ] {
        let output = output_in_an_empty_directory(
            Command::new(binary_path())
                .args(["github-review", "--fail-on", value])
                .env_remove("GITHUB_EVENT_PATH")
                .env_remove("GITHUB_REPOSITORY")
                .env_remove("GITHUB_TOKEN")
                .env_remove("GH_TOKEN"),
        );

        assert_eq!(output.status.code(), Some(2));
        assert_eq!(String::from_utf8_lossy(&output.stderr), message);
    }
}

/// Runs `github-review` in a repository with two migrations, the second of
/// which has a PGM001 finding, against an API that lists `changed_files`
/// (`(filename, status)`) for pull request 1, has no comments on it and
/// refuses every comment with HTTP 403, as it does for a fork's token.
#[cfg(feature = "github-review")]
async fn github_review_of_a_pull_request_that_changes(changed_files: &[(&str, &str)]) -> Output {
    let repo = tempfile::tempdir().expect("tempdir");
    let seeds_dir = repo.path().join("db/migrations/seeds");
    std::fs::create_dir_all(&seeds_dir).expect("mkdir");
    std::fs::write(
        repo.path().join("db/migrations/V001__orders.sql"),
        "CREATE TABLE orders (id bigint PRIMARY KEY);\n",
    )
    .expect("write migration");
    std::fs::write(
        repo.path().join("db/migrations/V002__index_orders.sql"),
        "CREATE INDEX idx_orders_id ON orders (id);\n",
    )
    .expect("write migration");
    std::fs::write(seeds_dir.join("countries.sql"), "SELECT 1;\n").expect("write seed");
    std::fs::write(repo.path().join("README.md"), "").expect("write readme");
    write_temp_config(repo.path(), "db/migrations", "build", &["text"], "info");

    github_review_that_may_not_post(repo.path(), changed_files)
        .await
        .output
}

#[cfg(feature = "github-review")]
struct ReviewThatMayNotPost {
    output: Output,
    /// The `body` of each comment the run tried to post, in order.
    comment_bodies: Vec<String>,
    /// Method and path of each request that edits or deletes a comment.
    comment_edits_and_deletions: Vec<String>,
}

/// Runs `github-review` in `repo` against a GitHub API whose pull request
/// changes `changed_files` (file name and status) and that answers every
/// attempt to post with HTTP 403, as it does for the token of a fork.
#[cfg(feature = "github-review")]
async fn github_review_that_may_not_post(
    repo: &Path,
    changed_files: &[(&str, &str)],
) -> ReviewThatMayNotPost {
    github_review_that_may_not_post_from(repo, repo, changed_files).await
}

/// [`github_review_that_may_not_post`] started in `working_dir`, a directory
/// of the checkout at `repo`, as the Action does with `working-directory`.
#[cfg(feature = "github-review")]
async fn github_review_that_may_not_post_from(
    working_dir: &Path,
    repo: &Path,
    changed_files: &[(&str, &str)],
) -> ReviewThatMayNotPost {
    github_review_of_a_pull_request_with_issue_comments(
        working_dir,
        repo,
        changed_files,
        serde_json::json!([]),
    )
    .await
}

/// A new temporary directory for a test of a run that must find no `.git`:
/// the linter looks for one in every directory above its working
/// directory, so the test's result depends on where the directory is.
///
/// # Panics
///
/// When a directory above the new one holds `.git`, with what to do.
#[cfg(feature = "github-review")]
fn temporary_directory_with_no_git_above_it() -> tempfile::TempDir {
    let directory = tempfile::tempdir().expect("tempdir");
    let canonical = directory.path().canonicalize().expect("canonical path");
    let checkout_above = canonical
        .ancestors()
        .find(|above| above.join(".git").symlink_metadata().is_ok());
    if let Some(checkout_above) = checkout_above {
        panic!(
            "this test needs a temporary directory with no .git in any directory above it, \
             because the linter takes the nearest .git for the repository root. '{}' has '{}' \
             above it. TMPDIR is {}: set it to a directory outside every git checkout.",
            canonical.display(),
            checkout_above.join(".git").display(),
            std::env::var("TMPDIR").map_or("not set".to_string(), |tmpdir| format!("'{tmpdir}'")),
        );
    }
    directory
}

/// Where `$GITHUB_WORKSPACE` points for a `github-review` run in a test.
#[cfg(feature = "github-review")]
#[derive(Clone, Copy)]
enum GithubWorkspace {
    TheRepository,
    NotSet,
}

/// [`github_review_that_may_not_post_from`] for a pull request that already
/// has `issue_comments`.
#[cfg(feature = "github-review")]
async fn github_review_of_a_pull_request_with_issue_comments(
    working_dir: &Path,
    repo: &Path,
    changed_files: &[(&str, &str)],
    issue_comments: serde_json::Value,
) -> ReviewThatMayNotPost {
    github_review_with(
        working_dir,
        repo,
        changed_files,
        issue_comments,
        GithubWorkspace::TheRepository,
    )
    .await
}

#[cfg(feature = "github-review")]
async fn github_review_with(
    working_dir: &Path,
    repo: &Path,
    changed_files: &[(&str, &str)],
    issue_comments: serde_json::Value,
    github_workspace: GithubWorkspace,
) -> ReviewThatMayNotPost {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let github_output = repo.join("github-output");
    std::fs::write(&github_output, "").expect("write GITHUB_OUTPUT file");

    let api = MockServer::start().await;
    let files: Vec<serde_json::Value> = changed_files
        .iter()
        .map(|(filename, status)| {
            serde_json::json!({
                "filename": filename,
                "status": status,
                "additions": 1,
                "deletions": 1,
                "changes": 2,
                "contents_url": format!("https://api.github.com/repos/o/r/contents/{filename}"),
            })
        })
        .collect();
    let pull_request = serde_json::json!({
        "id": 1,
        "number": 1,
        "url": "https://api.github.com/repos/o/r/pulls/1",
        "locked": false,
        "head": { "ref": "change", "sha": "deadbeef" },
        "base": { "ref": "main", "sha": "cafef00d" },
    });
    for (listing, body) in [
        ("/repos/o/r/pulls/1/files", serde_json::json!(files)),
        ("/repos/o/r/pulls/1", pull_request),
        ("/repos/o/r/pulls/1/comments", serde_json::json!([])),
        ("/repos/o/r/issues/1/comments", issue_comments),
    ] {
        Mock::given(method("GET"))
            .and(path(listing))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&api)
            .await;
    }

    for posting in ["/repos/o/r/pulls/1/reviews", "/repos/o/r/issues/1/comments"] {
        Mock::given(method("POST"))
            .and(path(posting))
            .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
                "message": "Resource not accessible by integration",
                "documentation_url": "https://docs.github.com/rest",
            })))
            .mount(&api)
            .await;
    }

    let mut command = Command::new(binary_path());
    command
        .args(["github-review", "--pr", "1", "--repo", "o/r"])
        .args(["--github-token", "unused"])
        .current_dir(working_dir)
        .env("GITHUB_API_URL", api.uri())
        .env("GITHUB_OUTPUT", &github_output);
    match github_workspace {
        GithubWorkspace::TheRepository => command.env("GITHUB_WORKSPACE", repo),
        GithubWorkspace::NotSet => command.env_remove("GITHUB_WORKSPACE"),
    };
    let output = tokio::task::spawn_blocking(move || command.output())
        .await
        .expect("the binary's thread")
        .expect("failed to execute pg-migration-lint binary");
    let requests = api.received_requests().await.unwrap_or_default();
    let comment_bodies = requests
        .iter()
        .filter(|request| request.method == wiremock::http::Method::POST)
        .filter_map(|request| request.body_json::<serde_json::Value>().ok())
        .filter_map(|posted| posted["body"].as_str().map(str::to_string))
        .collect();
    let comment_edits_and_deletions = requests
        .iter()
        .filter(|request| {
            request.method == wiremock::http::Method::PATCH
                || request.method == wiremock::http::Method::DELETE
        })
        .map(|request| format!("{} {}", request.method, request.url.path()))
        .collect();
    ReviewThatMayNotPost {
        output,
        comment_bodies,
        comment_edits_and_deletions,
    }
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_annotates_an_unlinted_file_that_looks_like_a_migration_and_no_removed_one() {
    let output = github_review_of_a_pull_request_that_changes(&[
        ("README.md", "modified"),
        ("db/migrations/V000__dropped.sql", "removed"),
        ("db/migrations/seeds/countries.sql", "modified"),
    ])
    .await;

    let message = "changed file 'db/migrations/seeds/countries.sql' is under migrations.paths \
                   but is not a loaded migration, so it was not linted. Check the spelling and \
                   letter case of its path; only .sql files directly in a migrations.paths \
                   directory are loaded. A deleted file needs no linting.";
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!(
            "::warning file=db/migrations/seeds/countries.sql,\
             title=pg-migration-lint%3A file not linted::{message}\n"
        )
    );
    assert_eq!(
        unmatched_changed_file_warnings(&output),
        [format!("Warning: {message}")]
    );
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_that_cannot_post_annotates_the_unlinted_file_before_the_findings() {
    let output = github_review_of_a_pull_request_that_changes(&[
        ("db/migrations/V002__index_orders.sql", "added"),
        ("db/migrations/seeds/countries.sql", "modified"),
    ])
    .await;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "::warning file=db/migrations/seeds/countries.sql,title=pg-migration-lint%3A file not \
         linted::changed file 'db/migrations/seeds/countries.sql' is under migrations.paths but \
         is not a loaded migration, so it was not linted. Check the spelling and letter case of \
         its path; only .sql files directly in a migrations.paths directory are loaded. A \
         deleted file needs no linting.\n\
         ::error file=db/migrations/V002__index_orders.sql,line=1,endLine=1,\
         title=pg-migration-lint PGM001::CREATE INDEX on existing table 'orders' should use \
         CONCURRENTLY to avoid holding a SHARE lock that blocks writes.\n\
         ::notice file=db/migrations/V002__index_orders.sql,line=1,endLine=1,\
         title=pg-migration-lint PGM508::Index 'idx_orders_id' on 'orders' (id) is an exact \
         duplicate of index 'orders_pkey'.\n"
    );
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_of_a_pull_request_that_only_removes_a_migration_prints_no_warning() {
    let output = github_review_of_a_pull_request_that_changes(&[(
        "db/migrations/V000__dropped.sql",
        "removed",
    )])
    .await;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(
        unmatched_changed_file_warnings(&output),
        Vec::<String>::new()
    );
}

#[cfg(feature = "github-review")]
async fn github_review_of_service_a_in_a_monorepo_whose_pull_request_changes(
    changed_file: &str,
) -> Output {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    let service = repo.path().join("services/a");
    write_temp_config(&service, "db/migrations", "build", &["text"], "info");

    github_review_that_may_not_post_from(&service, repo.path(), &[(changed_file, "added")])
        .await
        .output
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_in_a_service_directory_lints_no_file_for_a_sibling_services_file_of_the_same_name()
 {
    let output = github_review_of_service_a_in_a_monorepo_whose_pull_request_changes(
        "services/b/db/migrations/V002__index.sql",
    )
    .await;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(
        linted_files_summaries(&stderr),
        ["pg-migration-lint: linted 0 of 2 migration file(s)"],
        "stderr: {stderr}"
    );
    assert_eq!(
        unmatched_changed_file_warnings(&output),
        Vec::<String>::new()
    );
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_in_a_service_directory_lints_the_services_own_changed_file() {
    let output = github_review_of_service_a_in_a_monorepo_whose_pull_request_changes(
        "services/a/db/migrations/V002__index.sql",
    )
    .await;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "::error file=services/a/db/migrations/V002__index.sql,line=1,endLine=1,\
         title=pg-migration-lint PGM001::CREATE INDEX on existing table 'orders' should use \
         CONCURRENTLY to avoid holding a SHARE lock that blocks writes.\n"
    );
    assert_eq!(
        linted_files_summaries(&stderr),
        ["pg-migration-lint: linted 1 of 2 migration file(s)"],
        "stderr: {stderr}"
    );
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_in_a_service_directory_does_not_lint_its_file_for_the_same_path_at_the_repository_root()
 {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    write_orders_migrations_with_an_index_finding(repo.path());
    let service = repo.path().join("services/a");
    write_temp_config(&service, "db/migrations", "build", &["text"], "info");

    let output = github_review_that_may_not_post_from(
        &service,
        repo.path(),
        &[("db/migrations/V002__index.sql", "modified")],
    )
    .await
    .output;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(
        linted_files_summaries(&stderr),
        ["pg-migration-lint: linted 0 of 2 migration file(s)"],
        "stderr: {stderr}"
    );
}

#[cfg(feature = "github-review")]
const INDEX_FINDING_ANNOTATION_OF_SERVICE_A: &str = "::error file=services/a/db/migrations/V002__index.sql,line=1,endLine=1,\
     title=pg-migration-lint PGM001::CREATE INDEX on existing table 'orders' should use \
     CONCURRENTLY to avoid holding a SHARE lock that blocks writes.\n";

#[cfg(feature = "github-review")]
fn comment_scope_of(stderr: &str) -> Option<&str> {
    let (_, after) = stderr.split_once("comment scope '")?;
    after.split_once('\'').map(|(scope, _)| scope)
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_at_the_root_of_a_checkout_without_git_below_the_github_workspace_lints_the_changed_file()
 {
    let workspace = tempfile::tempdir().expect("tempdir");
    let checkout = workspace.path().join("main");
    write_orders_migrations_with_an_index_finding(&checkout);

    let output = github_review_that_may_not_post_from(
        &checkout,
        workspace.path(),
        &[("db/migrations/V002__index.sql", "modified")],
    )
    .await
    .output;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "::error file=db/migrations/V002__index.sql,line=1,endLine=1,\
         title=pg-migration-lint PGM001::CREATE INDEX on existing table 'orders' should use \
         CONCURRENTLY to avoid holding a SHARE lock that blocks writes.\n"
    );
    assert_eq!(comment_scope_of(&stderr), Some("."), "stderr: {stderr}");
    let notice = format!(
        "pg-migration-lint: the repository root is '{}', which holds every file of the pull \
         request; '{}', which .git or GITHUB_WORKSPACE names, does not",
        canonical(&checkout),
        canonical(workspace.path())
    );
    assert!(
        stderr.lines().any(|line| line == notice),
        "stderr: {stderr}"
    );
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_in_a_service_of_a_checkout_without_git_below_the_github_workspace_lints_the_changed_file()
 {
    let workspace = workspace_with_a_gitless_checkout_in_main();

    let output = github_review_that_may_not_post_from(
        &workspace.path().join("main/services/a"),
        workspace.path(),
        &[
            ("services/a/db/migrations/V002__index.sql", "modified"),
            ("services/b/db/migrations/V002__index.sql", "modified"),
        ],
    )
    .await
    .output;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        INDEX_FINDING_ANNOTATION_OF_SERVICE_A
    );
    assert_eq!(
        comment_scope_of(&stderr),
        Some("services/a"),
        "stderr: {stderr}"
    );
}

#[cfg(feature = "github-review")]
#[rstest::rstest]
#[case::a_directory(false)]
#[case::a_file(true)]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_in_a_service_directory_that_holds_a_git_entry_of_its_own_lints_the_changed_file_under_the_services_scope(
    #[case] git_entry_is_a_file: bool,
) {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    let service = repo.path().join("services/a");
    if git_entry_is_a_file {
        std::fs::write(service.join(".git"), "gitdir: ../../.git/modules/a\n").expect("write");
    } else {
        std::fs::create_dir(service.join(".git")).expect("create .git");
    }

    let output = github_review_that_may_not_post_from(
        &service,
        repo.path(),
        &[("services/a/db/migrations/V002__index.sql", "modified")],
    )
    .await
    .output;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        INDEX_FINDING_ANNOTATION_OF_SERVICE_A
    );
    assert_eq!(
        comment_scope_of(&stderr),
        Some("services/a"),
        "stderr: {stderr}"
    );
}

#[cfg(feature = "github-review")]
fn summary_comment_of_the_scope_of_a_run_at_the_repository_root() -> serde_json::Value {
    let user = serde_json::json!({
        "login": "github-actions[bot]",
        "id": 1,
        "node_id": "n",
        "avatar_url": "https://example.com/a",
        "gravatar_id": "",
        "url": "https://example.com/u",
        "html_url": "https://example.com/u",
        "followers_url": "https://example.com/u/followers",
        "following_url": "https://example.com/u/following",
        "gists_url": "https://example.com/u/gists",
        "starred_url": "https://example.com/u/starred",
        "subscriptions_url": "https://example.com/u/subscriptions",
        "organizations_url": "https://example.com/u/orgs",
        "repos_url": "https://example.com/u/repos",
        "events_url": "https://example.com/u/events",
        "received_events_url": "https://example.com/u/received_events",
        "type": "Bot",
        "site_admin": false,
        "name": null,
        "patch_url": null,
    });
    serde_json::json!([{
        "id": 7,
        "node_id": "n",
        "url": "https://example.com/c",
        "html_url": "https://example.com/c",
        "body": "## pg-migration-lint\n\n1 finding\n\n<!-- pg-migration-lint:summary scope=. -->",
        "user": user,
        "created_at": "2024-01-01T00:00:00Z",
    }])
}

/// The monorepo with a pull request's files in it that mirror the
/// repository under `services/a`: a bad migration of service a, a harmless
/// file at the same path below `services/a`, and paths that are a symbolic
/// link at the root and a regular file below `services/a`. Returns the
/// pull request's files.
#[cfg(feature = "github-review")]
fn write_a_pull_request_that_mirrors_the_repository_under_service_a(
    repo: &Path,
) -> Vec<(&'static str, &'static str)> {
    let service = repo.join("services/a");
    let mirror = service.join("services/a");
    std::fs::create_dir_all(mirror.join("db/migrations")).expect("create mirror");
    std::fs::write(
        service.join("db/migrations/V003__bad.sql"),
        "CREATE INDEX idx_orders_id_customer ON orders (id, customer_id);\n",
    )
    .expect("write migration");
    std::fs::write(mirror.join("db/migrations/V003__bad.sql"), "SELECT 1;\n").expect("write");
    std::os::unix::fs::symlink("../../services", mirror.join("services")).expect("symlink");
    std::os::unix::fs::symlink("services", repo.join("x")).expect("symlink");
    std::fs::write(service.join("x"), "").expect("write");
    std::fs::write(mirror.join("x"), "").expect("write");
    vec![
        ("services/a/db/migrations/V003__bad.sql", "added"),
        ("services/a/services/a/db/migrations/V003__bad.sql", "added"),
        ("services/a/services/a/services", "added"),
        ("services/a/services/a/x", "added"),
        ("services/a/x", "added"),
        ("x", "added"),
    ]
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_lints_a_bad_migration_of_a_pull_request_that_mirrors_the_repository_under_the_working_directory()
 {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    let changed_files =
        write_a_pull_request_that_mirrors_the_repository_under_service_a(repo.path());

    let review = github_review_of_a_pull_request_with_issue_comments(
        &repo.path().join("services/a"),
        repo.path(),
        &changed_files,
        summary_comment_of_the_scope_of_a_run_at_the_repository_root(),
    )
    .await;

    let stderr = String::from_utf8_lossy(&review.output.stderr);
    let stdout = String::from_utf8_lossy(&review.output.stdout);
    assert_eq!(review.output.status.code(), Some(1), "stderr: {stderr}");
    assert!(
        stdout.contains(
            "::error file=services/a/db/migrations/V003__bad.sql,line=1,endLine=1,\
             title=pg-migration-lint PGM001::"
        ),
        "stdout: {stdout}"
    );
    assert_eq!(
        comment_scope_of(&stderr),
        Some("services/a"),
        "stderr: {stderr}"
    );
    assert_eq!(review.comment_edits_and_deletions, Vec::<String>::new());
}

/// The monorepo with a pull request's files in it that add a submodule at
/// `services/a`, which mirrors the pull request's paths, and a bad migration
/// at the repository root. `actions/checkout` with `submodules: true` leaves
/// a `.git` file in the submodule. Returns the pull request's files.
#[cfg(feature = "github-review")]
fn write_a_pull_request_that_adds_a_submodule_at_service_a_which_mirrors_its_paths(
    repo: &Path,
) -> Vec<(&'static str, &'static str)> {
    let service = repo.join("services/a");
    write_orders_migrations_with_an_index_finding(repo);
    std::fs::write(repo.join(".gitmodules"), "").expect("write");
    std::fs::write(
        repo.join("db/migrations/V005__rootbad.sql"),
        "CREATE INDEX idx_orders_id_customer ON orders (id, customer_id);\n",
    )
    .expect("write migration");
    std::fs::write(service.join(".git"), "gitdir: ../../.git/modules/a\n").expect("write");
    std::fs::write(service.join(".gitmodules"), "").expect("write");
    std::fs::create_dir_all(service.join("services/a")).expect("create mirror");
    std::fs::write(
        service.join("db/migrations/V005__rootbad.sql"),
        "SELECT 1;\n",
    )
    .expect("write");
    vec![
        (".gitmodules", "added"),
        ("services/a", "added"),
        ("db/migrations/V005__rootbad.sql", "added"),
    ]
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_in_a_submodule_that_the_pull_request_adds_keeps_the_scope_of_the_directory_and_lints_no_file_of_the_submodule()
 {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    let changed_files =
        write_a_pull_request_that_adds_a_submodule_at_service_a_which_mirrors_its_paths(
            repo.path(),
        );

    let review = github_review_of_a_pull_request_with_issue_comments(
        &repo.path().join("services/a"),
        repo.path(),
        &changed_files,
        summary_comment_of_the_scope_of_a_run_at_the_repository_root(),
    )
    .await;

    let stderr = String::from_utf8_lossy(&review.output.stderr);
    assert_eq!(review.output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(
        comment_scope_of(&stderr),
        Some("services/a"),
        "stderr: {stderr}"
    );
    assert_eq!(
        linted_files_summaries(&stderr),
        ["pg-migration-lint: linted 0 of 3 migration file(s)"],
        "stderr: {stderr}"
    );
    assert_eq!(review.comment_edits_and_deletions, Vec::<String>::new());
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_at_the_root_of_a_pull_request_that_adds_a_submodule_lints_the_root_migration()
 {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    let changed_files =
        write_a_pull_request_that_adds_a_submodule_at_service_a_which_mirrors_its_paths(
            repo.path(),
        );

    let output = github_review_that_may_not_post_from(repo.path(), repo.path(), &changed_files)
        .await
        .output;

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(
        stdout.contains("::error file=db/migrations/V005__rootbad.sql,line=1,endLine=1,"),
        "stdout: {stdout}"
    );
    assert_eq!(comment_scope_of(&stderr), Some("."), "stderr: {stderr}");
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_without_git_lints_the_root_migration_though_a_listed_file_is_only_under_the_working_directory()
 {
    let workspace = tempfile::tempdir().expect("tempdir");
    write_two_services_with_the_same_migration_file_names(workspace.path());
    let service = workspace.path().join("services/a");
    std::fs::create_dir_all(service.join("services/a/db/migrations")).expect("create mirror");
    std::fs::write(service.join("services/a/db/migrations/V002__index.sql"), "").expect("write");
    std::fs::write(service.join("ghost"), "").expect("write");

    let output = github_review_that_may_not_post_from(
        &service,
        workspace.path(),
        &[
            ("services/a/db/migrations/V002__index.sql", "modified"),
            ("ghost", "added"),
        ],
    )
    .await
    .output;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        INDEX_FINDING_ANNOTATION_OF_SERVICE_A
    );
    assert_eq!(
        comment_scope_of(&stderr),
        Some("services/a"),
        "stderr: {stderr}"
    );
    let warning = format!(
        "Warning: the files of the pull request do not show where the repository root is. \
         '{root}' is the highest directory that holds one of them and it does not hold them \
         all. It is taken to be '{root}'. A file of the pull request that is not at its path \
         from the repository root is not linted.",
        root = canonical(workspace.path())
    );
    assert!(
        stderr.lines().any(|line| line == warning),
        "stderr: {stderr}"
    );
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_in_a_checkout_without_git_below_the_workspace_warns_and_lints_nothing_when_a_listed_file_is_missing()
 {
    let workspace = workspace_with_a_gitless_checkout_in_main();
    let changed_file = "services/a/db/migrations/V002__index.sql";

    let output = github_review_that_may_not_post_from(
        &workspace.path().join("main/services/a"),
        workspace.path(),
        &[(changed_file, "modified"), ("not/checked/out", "added")],
    )
    .await
    .output;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    let root_warning = format!(
        "Warning: the files of the pull request do not show where the repository root is. \
         '{}' is the highest directory that holds one of them and it does not hold them all. \
         It is taken to be '{}'. A file of the pull request that is not at its path from the \
         repository root is not linted.",
        canonical(&workspace.path().join("main")),
        canonical(workspace.path())
    );
    assert!(
        stderr.lines().any(|line| line == root_warning),
        "stderr: {stderr}"
    );
    assert_eq!(
        unmatched_changed_file_warnings(&output),
        [format!(
            "Warning: changed file '{changed_file}' matches no migration, so it was not linted. \
             No file is at that path from the repository root '{}'. The migration \
             'db/migrations/V002__index.sql' ends the same way. If that is the file, the linter \
             did not find the pull request's files on disk. Run github-review in a checkout of \
             the pull request.",
            canonical(workspace.path())
        )]
    );
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_without_git_and_github_workspace_lints_at_the_root_of_the_tree() {
    let tree = temporary_directory_with_no_git_above_it();
    write_orders_migrations_with_an_index_finding(tree.path());

    let review = github_review_with(
        tree.path(),
        tree.path(),
        &[("db/migrations/V002__index.sql", "modified")],
        serde_json::json!([]),
        GithubWorkspace::NotSet,
    )
    .await;

    let stderr = String::from_utf8_lossy(&review.output.stderr);
    assert_eq!(review.output.status.code(), Some(1), "stderr: {stderr}");
    assert_eq!(
        linted_files_summaries(&stderr),
        ["pg-migration-lint: linted 1 of 2 migration file(s)"],
        "stderr: {stderr}"
    );
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_without_git_and_github_workspace_in_a_subdirectory_knows_no_root_and_lints_nothing()
 {
    let tree = temporary_directory_with_no_git_above_it();
    write_two_services_with_the_same_migration_file_names(tree.path());
    let changed_file = "services/a/db/migrations/V002__index.sql";

    let review = github_review_with(
        &tree.path().join("services/a"),
        tree.path(),
        &[(changed_file, "modified")],
        serde_json::json!([]),
        GithubWorkspace::NotSet,
    )
    .await;

    let stderr = String::from_utf8_lossy(&review.output.stderr);
    assert_eq!(review.output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(
        linted_files_summaries(&stderr),
        ["pg-migration-lint: linted 0 of 2 migration file(s)"],
        "stderr: {stderr}"
    );
    assert_eq!(
        unmatched_changed_file_warnings(&review.output),
        [format!(
            "Warning: changed file '{changed_file}' matches no migration, so it was not linted. \
             No repository root is known to take that path from. The migration \
             'db/migrations/V002__index.sql' ends the same way. If that is the file, the linter \
             did not find the pull request's files on disk. Run github-review in a checkout of \
             the pull request."
        )]
    );
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_without_git_and_github_workspace_looks_for_no_listed_path_above_the_working_directory()
 {
    let tree = temporary_directory_with_no_git_above_it();
    write_orders_migrations_with_an_index_finding(tree.path());

    let review = github_review_with(
        tree.path(),
        tree.path(),
        &[
            ("db/migrations/V002__index.sql", "modified"),
            ("etc/hostname", "added"),
        ],
        serde_json::json!([]),
        GithubWorkspace::NotSet,
    )
    .await;

    let stderr = String::from_utf8_lossy(&review.output.stderr);
    assert_eq!(review.output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(comment_scope_of(&stderr), Some("."), "stderr: {stderr}");
    assert_eq!(
        linted_files_summaries(&stderr),
        ["pg-migration-lint: linted 0 of 2 migration file(s)"],
        "stderr: {stderr}"
    );
    let warning = format!(
        "Warning: the files of the pull request do not show where the repository root is. \
         '{}' is the highest directory that holds one of them and it does not hold them all. \
         No repository root is known. A file of the pull request that is not at its path from \
         the repository root is not linted.",
        canonical(tree.path())
    );
    assert!(
        stderr.lines().any(|line| line == warning),
        "stderr: {stderr}"
    );
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_at_the_repository_root_edits_or_deletes_the_summary_comment_of_its_scope() {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    write_orders_migrations_with_an_index_finding(repo.path());

    let review = github_review_of_a_pull_request_with_issue_comments(
        repo.path(),
        repo.path(),
        &[("README.md", "modified")],
        summary_comment_of_the_scope_of_a_run_at_the_repository_root(),
    )
    .await;

    let stderr = String::from_utf8_lossy(&review.output.stderr);
    assert_eq!(comment_scope_of(&stderr), Some("."), "stderr: {stderr}");
    assert_eq!(
        review.comment_edits_and_deletions.len(),
        1,
        "stderr: {stderr}"
    );
    assert!(
        review.comment_edits_and_deletions[0].ends_with(" /repos/o/r/issues/comments/7"),
        "{:?}",
        review.comment_edits_and_deletions
    );
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_keeps_its_scope_over_pushes_that_list_a_root_directory_which_is_a_file_under_the_working_directory()
 {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    std::fs::create_dir(repo.path().join("tools")).expect("create tools");
    std::fs::write(repo.path().join("tools/README.md"), "").expect("write");
    std::fs::write(repo.path().join("services/a/tools"), "").expect("write");
    let service = repo.path().join("services/a");
    let migration = ("services/a/db/migrations/V002__index.sql", "modified");
    let submodule = ("tools", "modified");
    let pushes: [&[(&str, &str)]; 3] = [&[migration], &[migration, submodule], &[submodule]];

    let mut exit_codes_and_scopes = Vec::new();
    for changed_files in pushes {
        let output = github_review_that_may_not_post_from(&service, repo.path(), changed_files)
            .await
            .output;
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        exit_codes_and_scopes.push((
            output.status.code(),
            comment_scope_of(&stderr).map(str::to_string),
        ));
    }

    let scope = Some("services/a".to_string());
    assert_eq!(
        exit_codes_and_scopes,
        [
            (Some(1), scope.clone()),
            (Some(1), scope.clone()),
            (Some(0), scope)
        ]
    );
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_whose_pull_request_files_are_nowhere_at_or_above_the_working_directory_annotates_the_one_that_ends_like_a_migration()
 {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    let changed_file = "backend/services/a/db/migrations/V002__index.sql";

    let output = github_review_that_may_not_post_from(
        &repo.path().join("services/a"),
        repo.path(),
        &[
            (changed_file, "modified"),
            ("backend/README.md", "modified"),
        ],
    )
    .await
    .output;

    let message = format!(
        "changed file '{changed_file}' matches no migration, so it was not linted. No file is \
         at that path from the repository root '{}'. The migration \
         'db/migrations/V002__index.sql' ends the same way. If that is the file, the linter \
         did not find the pull request's files on disk. Run github-review in a checkout of \
         the pull request.",
        canonical(repo.path())
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!(
            "::warning file={changed_file},title=pg-migration-lint%3A file not linted::{message}\n"
        )
    );
    assert_eq!(
        unmatched_changed_file_warnings(&output),
        [format!("Warning: {message}")]
    );
}

#[cfg(feature = "github-review")]
#[test]
fn github_review_rejects_a_comment_scope_over_the_limit_with_exit_2_before_any_request() {
    let output = output_in_an_empty_directory(
        Command::new(binary_path())
            .args(["github-review", "--pr", "1", "--repo", "o/r"])
            .args([
                "--github-token",
                "unused",
                "--comment-scope",
                &"a".repeat(201),
            ])
            .env_remove("GITHUB_API_URL"),
    );

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Error: --comment-scope is too long: it takes 201 bytes in a comment's marker and the \
         limit is 200. A letter, a digit and each of `.`, `_`, `/` and `-` takes one byte, any \
         other byte of the scope takes three\n"
    );
}

#[test]
fn unknown_format_in_the_config_file_exits_2_before_linting() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output = lint_clean_fixture_with_formats(tmp.path(), &["sarif", "junit"], None);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(
        stderr
            .contains("unknown output format 'junit' in output.formats. Valid values: sarif, text"),
        "stderr: {stderr}"
    );
    assert!(!stderr.contains("finding(s)"), "stderr: {stderr}");
    assert!(!tmp.path().join("output").exists());
}

#[test]
fn test_text_output_to_stdout() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["text"],
        "critical",
    );

    let changed = comma_join(&changed_migration_files("all-rules"));

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--changed-files",
        &changed,
        "--format",
        "text",
    ]);

    let stdout = String::from_utf8_lossy(&output.stdout);

    // Text format writes findings to stdout; should contain PGM rule IDs
    assert!(
        stdout.contains("PGM001"),
        "Text output should contain PGM001. stdout: {}",
        stdout
    );
    assert!(
        stdout.contains("CRITICAL"),
        "Text output should contain severity. stdout: {}",
        stdout
    );
}

const TABLE_WITHOUT_PRIMARY_KEY: &str = "CREATE TABLE events (payload text);\n";

fn project_with_one_migration_in_the_default_path() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("tempdir");
    let migrations = project.path().join("db/migrations");
    std::fs::create_dir_all(&migrations).expect("create migrations dir");
    std::fs::write(
        migrations.join("V001__events.sql"),
        TABLE_WITHOUT_PRIMARY_KEY,
    )
    .expect("write migration");
    project
}

fn entries_of(dir: &Path) -> Vec<String> {
    let mut entries: Vec<String> = std::fs::read_dir(dir)
        .expect("read dir")
        .map(|entry| {
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    entries.sort();
    entries
}

#[test]
fn a_run_without_a_config_file_prints_the_findings_on_stdout_and_writes_no_file() {
    let project = project_with_one_migration_in_the_default_path();

    let output = run_lint_in(project.path(), &[]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "MAJOR PGM502 db/migrations/V001__events.sql:1\n  Table 'events' has no primary key.\n"
    );
    assert!(
        stderr.ends_with("pg-migration-lint: 1 finding(s)\n"),
        "stderr: {stderr}"
    );
    assert!(!stderr.contains("wrote"), "stderr: {stderr}");
    assert_eq!(entries_of(project.path()), ["db"]);
}

#[test]
fn a_config_file_without_output_formats_prints_text_and_writes_no_file() {
    let project = project_with_one_migration_in_the_default_path();
    std::fs::write(
        project.path().join("pg-migration-lint.toml"),
        "[output]\ndir = \"reports\"\n",
    )
    .expect("write config");

    let output = run_lint_in(project.path(), &[]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.starts_with("MAJOR PGM502 "), "stdout: {stdout}");
    assert_eq!(entries_of(project.path()), ["db", "pg-migration-lint.toml"]);
}

fn project_with_three_migrations_that_each_create_a_table_without_a_primary_key()
-> tempfile::TempDir {
    let project = tempfile::tempdir().expect("tempdir");
    let migrations = project.path().join("db/migrations");
    std::fs::create_dir_all(&migrations).expect("create migrations dir");
    for (file_name, table) in [
        ("V001__events.sql", "events"),
        ("V002__visits.sql", "visits"),
        ("V003__clicks.sql", "clicks"),
    ] {
        std::fs::write(
            migrations.join(file_name),
            format!("CREATE TABLE {table} (name text);\n"),
        )
        .expect("write migration");
    }
    project
}

fn files_with_a_finding_when_one_list_is_given_by_each_changed_files_flag(
    changed_files: &str,
    lines_of_the_list_file: &str,
) -> Vec<String> {
    let project = project_with_three_migrations_that_each_create_a_table_without_a_primary_key();
    std::fs::write(project.path().join("changed.txt"), lines_of_the_list_file)
        .expect("write list file");

    let output = run_lint_in(
        project.path(),
        &[
            "--changed-files",
            changed_files,
            "--changed-files-from",
            "changed.txt",
        ],
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    common::text_findings(&output)
        .into_iter()
        .map(|finding| finding.file)
        .collect()
}

#[test]
fn changed_files_and_changed_files_from_together_lint_the_files_of_both_lists_and_no_other() {
    assert_eq!(
        files_with_a_finding_when_one_list_is_given_by_each_changed_files_flag(
            "db/migrations/V001__events.sql",
            "db/migrations/V003__clicks.sql\n",
        ),
        [
            "db/migrations/V001__events.sql",
            "db/migrations/V003__clicks.sql"
        ]
    );
}

#[test]
fn a_file_named_by_both_changed_files_and_changed_files_from_is_reported_once() {
    assert_eq!(
        files_with_a_finding_when_one_list_is_given_by_each_changed_files_flag(
            "db/migrations/V002__visits.sql",
            "db/migrations/V002__visits.sql\n",
        ),
        ["db/migrations/V002__visits.sql"]
    );
}

const EMPTY_OUTPUT_FORMATS_ERROR: &str = "Error: Failed to load configuration from \
    pg-migration-lint.toml: Invalid configuration: output.formats is empty. \
    List at least one format. Valid values: sarif, text\n";

#[rstest::rstest]
#[case::a_lint_run(&[])]
#[case::validate_config(&["--validate-config"])]
#[case::list_rules(&["--list-rules"])]
#[case::a_lint_run_with_the_format_flag(&["--format", "text"])]
#[case::a_lint_run_with_the_format_flag_asking_for_sarif(&["--format", "sarif"])]
fn an_empty_output_formats_list_exits_2_naming_the_formats_and_reports_nothing(
    #[case] flags: &[&str],
) {
    let project = project_with_one_migration_in_the_default_path();
    std::fs::write(
        project.path().join("pg-migration-lint.toml"),
        "[output]\nformats = []\n",
    )
    .expect("write config");
    let mut args = vec!["--config", "pg-migration-lint.toml"];
    args.extend_from_slice(flags);

    let output = run_lint_in(project.path(), &args);

    assert_exits_2_with_stderr(&output, EMPTY_OUTPUT_FORMATS_ERROR);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(entries_of(project.path()), ["db", "pg-migration-lint.toml"]);
}

#[test]
fn an_empty_output_formats_list_in_the_config_file_of_the_working_directory_exits_2() {
    let project = project_with_one_migration_in_the_default_path();
    std::fs::write(
        project.path().join("pg-migration-lint.toml"),
        "[output]\nformats = []\n",
    )
    .expect("write config");

    let output = run_lint_in(project.path(), &[]);

    assert_exits_2_with_stderr(&output, EMPTY_OUTPUT_FORMATS_ERROR);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
}

#[test]
fn the_format_flag_given_twice_exits_2_naming_the_flag() {
    let project = project_with_one_migration_in_the_default_path();

    let output = run_lint_in(project.path(), &["--format", "text", "--format", "sarif"]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(stderr.contains("--format"), "stderr: {stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(entries_of(project.path()), ["db"]);
}

#[rstest::rstest]
#[case::each_name_twice("\"text\", \"text\", \"sarif\", \"sarif\"")]
#[case::in_another_letter_case("\"text\", \"TEXT\", \"sarif\", \"SARIF\"")]
#[case::sarif_first("\"Sarif\", \"text\", \"sarif\", \"Text\", \"text\"")]
fn output_formats_listed_more_than_once_print_one_text_report_and_write_one_sarif_report(
    #[case] formats: &str,
) {
    let project = project_with_one_migration_in_the_default_path();
    std::fs::write(
        project.path().join("pg-migration-lint.toml"),
        format!("[output]\nformats = [{formats}]\ndir = \"reports\"\n"),
    )
    .expect("write config");

    let output = run_lint_in(project.path(), &[]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "MAJOR PGM502 db/migrations/V001__events.sql:1\n  Table 'events' has no primary key.\n"
    );
    assert_eq!(
        stderr
            .lines()
            .filter(|line| line.starts_with("pg-migration-lint: wrote "))
            .collect::<Vec<_>>(),
        ["pg-migration-lint: wrote reports/findings.sarif"],
        "stderr: {stderr}"
    );
    assert_eq!(
        entries_of(&project.path().join("reports")),
        ["findings.sarif"]
    );
}

#[rstest::rstest]
#[case::asked_for_by_the_config(&["sarif"], &[])]
#[case::asked_for_by_the_format_flag(&["text"], &["--format", "sarif"])]
fn a_run_that_writes_the_sarif_report_names_the_file_on_stderr_and_prints_nothing_on_stdout(
    #[case] config_formats: &[&str],
    #[case] extra_args: &[&str],
) {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output = lint_fixture_with_formats(tmp.path(), "all-rules", config_formats, extra_args);

    let stderr = String::from_utf8_lossy(&output.stderr);
    let report = tmp.path().join("output/findings.sarif");
    assert!(report.exists(), "stderr: {stderr}");
    assert!(
        stderr
            .lines()
            .any(|line| line == format!("pg-migration-lint: wrote {}", report.display())),
        "stderr: {stderr}"
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
}

#[test]
fn text_and_sarif_in_the_config_give_the_text_on_stdout_the_report_file_and_the_wrote_line() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output = lint_fixture_with_formats(tmp.path(), "all-rules", &["text", "sarif"], &[]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let report = tmp.path().join("output/findings.sarif");
    assert!(stdout.contains(" PGM502 "), "stdout: {stdout}");
    assert!(report.exists(), "stderr: {stderr}");
    assert!(
        stderr
            .lines()
            .any(|line| line == format!("pg-migration-lint: wrote {}", report.display())),
        "stderr: {stderr}"
    );
}

#[rstest::rstest]
#[case::asked_for_by_a_config_file_in_the_working_directory(
    Some("[output]\nformats = [\"sarif\"]\n"),
    &[]
)]
#[case::asked_for_by_the_format_flag_without_a_config_file(None, &["--format", "sarif"])]
fn the_wrote_line_names_a_relative_path_without_dot_slash_directly_before_the_finding_count(
    #[case] config: Option<&str>,
    #[case] args: &[&str],
) {
    let project = project_with_one_migration_in_the_default_path();
    if let Some(config) = config {
        std::fs::write(project.path().join("pg-migration-lint.toml"), config)
            .expect("write config");
    }

    let output = run_lint_in(project.path(), args);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.ends_with(
            "pg-migration-lint: wrote build/reports/migration-lint/findings.sarif\n\
             pg-migration-lint: 1 finding(s)\n"
        ),
        "stderr: {stderr}"
    );
}

#[test]
fn the_format_flag_asking_for_text_writes_no_report_the_config_asks_for() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output =
        lint_fixture_with_formats(tmp.path(), "all-rules", &["sarif"], &["--format", "text"]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("PGM502"), "stdout: {stdout}");
    assert!(!tmp.path().join("output").exists());
}

#[test]
fn the_default_config_reports_every_rule_of_the_all_rules_fixture_except_the_four_opt_in_rules() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["text"],
        "info",
    );

    let changed = comma_join(&changed_migration_files("all-rules"));

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--changed-files",
        &changed,
        "--format",
        "text",
    ]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    let reported_rules: BTreeSet<String> = severity_rule_and_line_of_each_text_finding(&output)
        .iter()
        .filter_map(|finding| finding.split(' ').nth(1))
        .map(str::to_string)
        .collect();
    let every_rule_that_is_not_opt_in: BTreeSet<String> = RuleId::lint_rules()
        .map(|rule| rule.as_str().to_string())
        .filter(|rule| !["PGM108", "PGM401", "PGM402", "PGM403"].contains(&rule.as_str()))
        .collect();
    assert_eq!(reported_rules, every_rule_that_is_not_opt_in);
}

#[test]
fn test_idempotency_rules_enabled_via_config() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["text"],
        "info",
    );
    append_to_config(
        &config_path,
        "\n[rules]\nenabled = [\"PGM401\", \"PGM402\", \"PGM403\"]\n",
    );

    let changed = comma_join(&changed_migration_files("all-rules"));

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--changed-files",
        &changed,
        "--format",
        "text",
    ]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    for id in ["PGM401", "PGM402", "PGM403"] {
        assert!(
            stdout.contains(id),
            "{id} should fire once explicitly enabled. stdout: {}",
            stdout
        );
    }
}

/// The binary's text output for the all-rules fixture's
/// `V004__dont_do_this_types.sql`, which adds a `varchar(255)` column, with
/// `rules_toml` appended to the config.
fn text_output_for_a_varchar_column(rules_toml: &str) -> String {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let output_dir = tmp.path().join("output");
    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["text"],
        "info",
    );
    append_to_config(&config_path, rules_toml);
    let changed = migrations_dir.join("V004__dont_do_this_types.sql");

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--changed-files",
        &changed.to_string_lossy(),
        "--format",
        "text",
    ]);

    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn pgm108_does_not_run_under_the_default_config() {
    let stdout = text_output_for_a_varchar_column("");

    assert!(
        stdout.contains("PGM101"),
        "the other type rules should still report the file. stdout: {stdout}"
    );
    assert!(
        !stdout.contains("PGM108"),
        "PGM108 should be off by default. stdout: {stdout}"
    );
}

#[test]
fn pgm108_runs_when_listed_in_rules_enabled() {
    let stdout = text_output_for_a_varchar_column("\n[rules]\nenabled = [\"PGM108\"]\n");

    assert!(
        stdout.contains("PGM108"),
        "PGM108 should report the varchar(255) column once enabled. stdout: {stdout}"
    );
}

#[test]
fn a_suppress_file_comment_naming_pgm108_gets_no_warning_while_the_rule_is_off() {
    let output = lint_orders_migrations(
        "",
        &[(
            "V001__create_orders.sql",
            "-- pgm-lint:suppress-file PGM108\nCREATE TABLE orders (id bigint PRIMARY KEY, reference varchar(64));\n",
        )],
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.lines().any(|line| line.starts_with("Warning:")),
        "stderr: {stderr}"
    );
    assert_eq!(output.status.code(), Some(0));
}

fn replay_warnings(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .filter(|line| line.starts_with("Warning: ") && line.contains(": CREATE "))
        .map(str::to_owned)
        .collect()
}

fn lint_migrations_from_their_project(migrations: &[(&str, &str)]) -> Output {
    let project = tempfile::tempdir().expect("tempdir");
    let migrations_dir = project.path().join("migrations");
    std::fs::create_dir_all(&migrations_dir).expect("create migrations dir");
    for (file_name, sql) in migrations {
        std::fs::write(migrations_dir.join(file_name), sql).expect("write migration");
    }
    write_temp_config(project.path(), "migrations", "out", &["text"], "none");

    Command::new(binary_path())
        .current_dir(project.path())
        .output()
        .expect("failed to execute pg-migration-lint binary")
}

#[test]
fn create_index_if_not_exists_onto_a_name_another_relation_has_warns_on_stderr() {
    let output = lint_migrations_from_their_project(&[
        (
            "V001__create_tables.sql",
            "CREATE TABLE customers (id bigint PRIMARY KEY, email text);\n\
             CREATE TABLE orders (id bigint PRIMARY KEY, status text);\n\
             CREATE INDEX lookup_idx ON customers (email);\n",
        ),
        (
            "V002__index_orders_status.sql",
            "CREATE INDEX IF NOT EXISTS lookup_idx ON orders (status);\n",
        ),
    ]);

    assert_eq!(
        replay_warnings(&output),
        [
            "Warning: migrations/V002__index_orders_status.sql:1: CREATE INDEX IF NOT EXISTS \
             `lookup_idx` skipped: a relation of that name already exists in catalog. The \
             migration chain may be inconsistent."
        ]
    );
}

const ORDERS_WITH_A_STATUS_INDEX: &str = "CREATE TABLE orders (id bigint PRIMARY KEY, status text);\n\
     CREATE INDEX orders_status_idx ON orders (status);\n";

const ORDERS_CREATED_AGAIN_THREE_WAYS: &str = "-- Orders, again.\n\
     \n\
     CREATE TABLE IF NOT EXISTS orders (\n\
     \x20   id bigint PRIMARY KEY,\n\
     \x20   placed_at timestamp\n\
     );\n\
     \n\
     CREATE INDEX orders_status_idx\n\
     \x20   ON orders (id);\n\
     CREATE TABLE orders (id bigint PRIMARY KEY);\n";

#[test]
fn each_replay_warning_is_printed_once_with_the_file_and_line_a_finding_on_its_statement_names() {
    let output = lint_migrations_from_their_project(&[
        ("000011_orders.up.sql", ORDERS_WITH_A_STATUS_INDEX),
        ("000012_orders.up.sql", ORDERS_CREATED_AGAIN_THREE_WAYS),
    ]);

    assert_eq!(
        replay_warnings(&output),
        [
            "Warning: migrations/000012_orders.up.sql:3: CREATE TABLE IF NOT EXISTS `orders` \
             skipped: table already exists in catalog. The migration chain may be inconsistent.",
            "Warning: migrations/000012_orders.up.sql:8: CREATE INDEX `orders_status_idx` \
             skipped: a relation of that name already exists in catalog. The migration chain \
             may be inconsistent.",
            "Warning: migrations/000012_orders.up.sql:10: CREATE TABLE `orders` overwrites \
             existing table in catalog. The table may have been dropped outside tracked \
             migrations, or this is a duplicate definition."
        ]
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout
            .lines()
            .any(|line| line == "MINOR PGM101 migrations/000012_orders.up.sql:3"),
        "stdout: {stdout}"
    );
}

#[test]
fn catalog_ops_fixture_warns_about_its_create_index_onto_a_taken_name_and_not_about_its_reused_temporary_names()
 {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations = fixture_path("catalog-ops").join("migrations");
    let config_path = write_temp_config(
        tmp.path(),
        &migrations.to_string_lossy(),
        &tmp.path().join("output").to_string_lossy(),
        &["text"],
        "none",
    );

    let output = run_lint(&["--config", &config_path.to_string_lossy()]);

    assert_eq!(
        replay_warnings(&output),
        [format!(
            "Warning: {}:5: CREATE INDEX `customers_id_idx` skipped: a relation of that name \
             already exists in catalog. The migration chain may be inconsistent.",
            migrations
                .join("V006__create_index_onto_taken_name.sql")
                .display()
        )]
    );
}

#[test]
fn unknown_config_key_exits_2_and_names_the_key_and_its_section() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let config_path = tmp.path().join("pg-migration-lint.toml");
    std::fs::write(
        &config_path,
        "[cli]\nfail_on = \"none\"\n\n[rules]\ndisable = [\"PGM101\"]\n",
    )
    .expect("write config");

    let output = run_lint(&["--config", &config_path.to_string_lossy()]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(
        stderr.contains("line 5: unknown key 'disable' in [rules]. Valid keys: disabled, enabled"),
        "stderr: {stderr}"
    );
    assert!(output.stdout.is_empty());
}

#[test]
fn unknown_config_keys_and_sections_are_all_reported_with_the_config_file_path() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let config_path = tmp.path().join("typo.toml");
    std::fs::write(
        &config_path,
        "[rules]\ndisable = [\"PGM101\"]\n\n[output]\nfail_on = \"major\"\n\n[[bogus]]\nkey = 1\n",
    )
    .expect("write config");

    let output = run_lint(&["--config", &config_path.to_string_lossy()]);

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!(
            "Error: Failed to load configuration from {}: Invalid configuration:\n\
             line 2: unknown key 'disable' in [rules]. Valid keys: disabled, enabled\n\
             line 5: unknown key 'fail_on' in [output]. Valid keys: formats, dir, strip_prefix, \
             group_threshold. 'fail_on' is a key of [cli]\n\
             line 7: unknown section [[bogus]]. Valid sections: [migrations], [liquibase], \
             [output], [cli], [rules]\n",
            config_path.display()
        )
    );
}

const MIGRATIONS_INCLUDE_WAS_REMOVED: &str = "migrations.include was removed in 3.0. \
    It never had any effect; delete it from the configuration file";
const MIGRATIONS_EXCLUDE_WAS_REMOVED: &str = "migrations.exclude was removed in 3.0. \
    It never had any effect; delete it from the configuration file";

fn removed_on_line_3(removed: &str) -> String {
    format!(" line 3: {removed}\n")
}

fn both_removed_keys_on_lines_3_and_4() -> String {
    format!(
        "\nline 3: {MIGRATIONS_INCLUDE_WAS_REMOVED}\nline 4: {MIGRATIONS_EXCLUDE_WAS_REMOVED}\n"
    )
}

fn removed_key_on_line_3_and_typo_on_line_8() -> String {
    format!(
        "\nline 3: {MIGRATIONS_INCLUDE_WAS_REMOVED}\n\
         line 8: unknown key 'group_treshold' in [output]. Valid keys: formats, dir, \
         strip_prefix, group_threshold\n"
    )
}

#[rstest::rstest]
#[case::include(
    "include = [\"*.sql\"]\n",
    removed_on_line_3(MIGRATIONS_INCLUDE_WAS_REMOVED)
)]
#[case::exclude(
    "exclude = [\"**/test/**\"]\n",
    removed_on_line_3(MIGRATIONS_EXCLUDE_WAS_REMOVED)
)]
#[case::both(
    "include = [\"*.sql\"]\nexclude = [\"**/test/**\"]\n",
    both_removed_keys_on_lines_3_and_4()
)]
#[case::next_to_an_unknown_key(
    "include = [\"*.sql\"]\n\n[output]\nformats = [\"text\"]\n\ngroup_treshold = 3\n",
    removed_key_on_line_3_and_typo_on_line_8()
)]
fn a_removed_migrations_key_exits_2_saying_it_never_had_any_effect(
    #[case] below_migrations_paths: &str,
    #[case] messages: String,
    #[values(&[], &["--validate-config"])] flags: &[&str],
) {
    let tmp = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir(tmp.path().join("migrations")).expect("create migrations dir");
    let config_path = tmp.path().join("pg-migration-lint.toml");
    std::fs::write(
        &config_path,
        format!("[migrations]\npaths = [\"migrations\"]\n{below_migrations_paths}"),
    )
    .expect("write config");

    let config = config_path.to_string_lossy();
    let mut args = vec!["--config", &*config];
    args.extend_from_slice(flags);
    let output = run_lint(&args);

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!(
            "Error: Failed to load configuration from {}: Invalid configuration:{messages}",
            config_path.display()
        )
    );
    assert!(output.stdout.is_empty());
}

const RUN_IN_TRANSACTION_TRUE_WAS_REMOVED: &str = "migrations.run_in_transaction was removed \
    in 3.0. If the runner really wraps each file in a transaction, write \
    transaction_mode = \"one_transaction_per_file\" in its place. golang-migrate does not: for \
    it delete this line, as the default, transaction_mode = \"one_query_per_file\", is what it \
    does unless x-multi-statement is on, or write \
    transaction_mode = \"one_statement_at_a_time\" in its place with x-multi-statement=true";
const RUN_IN_TRANSACTION_FALSE_WAS_REMOVED: &str = "migrations.run_in_transaction was removed \
    in 3.0. With golang-migrate and x-multi-statement=true, or any runner that sends each \
    statement on its own, write transaction_mode = \"one_statement_at_a_time\" in its place, \
    which is the same behaviour. With golang-migrate without it, delete this line: the default, \
    transaction_mode = \"one_query_per_file\", accepts a CONCURRENTLY statement in a file of \
    its own";
const RUN_IN_TRANSACTION_WAS_REMOVED_UNDER_LIQUIBASE: &str = "migrations.run_in_transaction was \
    removed in 3.0. It was never read under strategy = \"liquibase\", where the bridge gives the \
    setting per changeset; delete this line";

#[rstest::rstest]
#[case::written_true("filename_lexicographic", "true", RUN_IN_TRANSACTION_TRUE_WAS_REMOVED)]
#[case::written_false(
    "filename_lexicographic",
    "false",
    RUN_IN_TRANSACTION_FALSE_WAS_REMOVED
)]
#[case::liquibase_written_true("liquibase", "true", RUN_IN_TRANSACTION_WAS_REMOVED_UNDER_LIQUIBASE)]
#[case::liquibase_written_false(
    "liquibase",
    "false",
    RUN_IN_TRANSACTION_WAS_REMOVED_UNDER_LIQUIBASE
)]
fn run_in_transaction_exits_2_with_the_advice_for_the_strategy_and_the_value_written(
    #[case] strategy: &str,
    #[case] written: &str,
    #[case] removed: &str,
    #[values(&[], &["--validate-config"])] flags: &[&str],
) {
    let tmp = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir(tmp.path().join("migrations")).expect("create migrations dir");
    let config_path = tmp.path().join("pg-migration-lint.toml");
    std::fs::write(
        &config_path,
        format!(
            "[migrations]\npaths = [\"migrations\"]\nstrategy = \"{strategy}\"\n\
             run_in_transaction = {written}\n"
        ),
    )
    .expect("write config");

    let config = config_path.to_string_lossy();
    let mut args = vec!["--config", &*config];
    args.extend_from_slice(flags);
    let output = run_lint(&args);

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!(
            "Error: Failed to load configuration from {}: Invalid configuration: \
             line 4: {removed}\n",
            config_path.display()
        )
    );
    assert!(output.stdout.is_empty());
}

#[test]
fn unknown_transaction_mode_exits_2_and_lists_the_valid_ones() {
    assert_strategy_config_exits_2(
        "transaction_mode = \"statement_at_a_time\"\n",
        &[],
        "unknown migrations.transaction_mode 'statement_at_a_time'. Valid values: \
         one_query_per_file, one_statement_at_a_time, one_transaction_per_file",
    );
}

#[test]
fn boolean_transaction_mode_exits_2_and_lists_the_valid_ones() {
    assert_strategy_config_exits_2(
        "transaction_mode = true\n",
        &[],
        "unknown migrations.transaction_mode 'true'. Valid values: \
         one_query_per_file, one_statement_at_a_time, one_transaction_per_file",
    );
}

const FILE_OF_ONE_CONCURRENTLY_STATEMENT: &str = "V002__index_orders_status.sql";
const FILE_OF_A_SET_AND_A_CONCURRENTLY_STATEMENT: &str = "V003__index_orders_code.sql";

fn files_pgm003_reports_in_the_transaction_modes_fixture(migrations_settings: &str) -> Vec<String> {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations = fixture_path("transaction-modes").join("migrations");
    let config_path = tmp.path().join("pg-migration-lint.toml");
    std::fs::write(
        &config_path,
        format!(
            "[migrations]\npaths = [\"{}\"]\n{migrations_settings}",
            migrations.display()
        ),
    )
    .expect("write config");

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--format",
        "text",
        "--fail-on",
        "none",
    ]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    stdout
        .lines()
        .filter(|line| line.starts_with("CRITICAL PGM003 "))
        .map(|line| {
            let location = line.rsplit('/').next().unwrap_or(line);
            location.split(':').next().unwrap_or(location).to_string()
        })
        .collect()
}

#[test]
fn one_transaction_per_file_reports_concurrently_alone_in_a_file_and_beside_a_statement() {
    assert_eq!(
        files_pgm003_reports_in_the_transaction_modes_fixture(
            "transaction_mode = \"one_transaction_per_file\"\n"
        ),
        [
            FILE_OF_ONE_CONCURRENTLY_STATEMENT,
            FILE_OF_A_SET_AND_A_CONCURRENTLY_STATEMENT
        ]
    );
}

#[rstest::rstest]
#[case::key_absent("")]
#[case::key_written("transaction_mode = \"one_query_per_file\"\n")]
fn one_query_per_file_the_default_reports_concurrently_only_beside_another_statement(
    #[case] migrations_settings: &str,
) {
    assert_eq!(
        files_pgm003_reports_in_the_transaction_modes_fixture(migrations_settings),
        [FILE_OF_A_SET_AND_A_CONCURRENTLY_STATEMENT]
    );
}

#[test]
fn one_statement_at_a_time_reports_no_concurrently_statement_outside_a_begin_block() {
    assert_eq!(
        files_pgm003_reports_in_the_transaction_modes_fixture(
            "transaction_mode = \"one_statement_at_a_time\"\n"
        ),
        Vec::<String>::new()
    );
}

#[test]
fn without_transaction_mode_the_pgm003_message_names_the_setting_for_one_statement_at_a_time() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations = fixture_path("transaction-modes").join("migrations");
    let config_path = tmp.path().join("pg-migration-lint.toml");
    std::fs::write(
        &config_path,
        format!("[migrations]\npaths = [\"{}\"]\n", migrations.display()),
    )
    .expect("write config");

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--format",
        "text",
    ]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(1), "stdout: {stdout}");
    assert!(
        stdout.contains(
            "  CONCURRENTLY cannot run inside a transaction block. This file is linted as sent \
             to PostgreSQL in one query, as golang-migrate sends it by default \
             (transaction_mode = \"one_query_per_file\", the default), and PostgreSQL runs \
             every statement of a query of several statements in a transaction block. Move \
             this statement to a file of its own that holds nothing else. If the migration \
             tool sends one statement at a time (golang-migrate with x-multi-statement=true), \
             say so under [migrations] in the config: \
             transaction_mode = \"one_statement_at_a_time\". If it runs each file in a \
             transaction: transaction_mode = \"one_transaction_per_file\".\n"
        ),
        "stdout: {stdout}"
    );
}

#[test]
fn a_config_error_in_the_default_config_file_names_that_file() {
    let tmp = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        tmp.path().join("pg-migration-lint.toml"),
        "[cli]\nfail_on = \"sometimes\"\n",
    )
    .expect("write config");

    let output = run_lint_in(tmp.path(), &[]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(
        stderr.starts_with(
            "Error: Failed to load configuration from pg-migration-lint.toml: \
             Invalid configuration: "
        ),
        "stderr: {stderr}"
    );
}

#[test]
fn test_rule_in_both_enabled_and_disabled_rejected() {
    // A rule cannot be listed in both `rules.enabled` and `rules.disabled` --
    // that's a self-contradictory config (there's no config layering here to
    // justify one silently overriding the other), so it's a load-time error
    // rather than an arbitrary precedence rule.
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["text"],
        "info",
    );
    append_to_config(
        &config_path,
        "\n[rules]\nenabled = [\"PGM401\"]\ndisabled = [\"PGM401\"]\n",
    );

    let changed = comma_join(&changed_migration_files("all-rules"));

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--changed-files",
        &changed,
        "--format",
        "text",
    ]);

    assert_exits_2_with_stderr(
        &output,
        &format!(
            "Error: Failed to load configuration from {}: Invalid configuration: rule(s) PGM401 \
             appear in both rules.enabled and rules.disabled -- remove each from one of the two \
             lists\n",
            config_path.display()
        ),
    );
}

// ===========================================================================
// CLI behavior tests
// ===========================================================================

fn validate_config_with_migrations_paths(tmp: &Path, paths_toml: &str) -> Output {
    let config_path = tmp.join("pg-migration-lint.toml");
    std::fs::write(
        &config_path,
        format!("[migrations]\npaths = {paths_toml}\n"),
    )
    .expect("write config");
    run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--validate-config",
    ])
}

const BRIDGE_JAR_ENV: &str = "PG_MIGRATION_LINT_BRIDGE_JAR";

fn validate_liquibase_config(
    tmp: &Path,
    liquibase_section: &str,
    installed_bridge_jar: Option<&Path>,
) -> Output {
    run_with_liquibase_config(
        tmp,
        liquibase_section,
        installed_bridge_jar,
        &["--validate-config"],
    )
}

fn run_with_liquibase_config(
    tmp: &Path,
    liquibase_section: &str,
    installed_bridge_jar: Option<&Path>,
    args: &[&str],
) -> Output {
    std::fs::write(tmp.join("changelog.xml"), "<databaseChangeLog/>\n").expect("write changelog");
    let config_path = tmp.join("pg-migration-lint.toml");
    std::fs::write(
        &config_path,
        format!(
            "[migrations]\npaths = [\"changelog.xml\"]\nstrategy = \"liquibase\"\n\n{liquibase_section}"
        ),
    )
    .expect("write config");
    let mut command = Command::new(binary_path());
    command
        .arg("--config")
        .arg(&config_path)
        .args(args)
        .env_remove(BRIDGE_JAR_ENV);
    if let Some(jar) = installed_bridge_jar {
        command.env(BRIDGE_JAR_ENV, jar);
    }
    output_in_an_empty_directory(&mut command)
}

fn installed_bridge_jar_in(tmp: &Path) -> PathBuf {
    let jar = tmp.join("runner-temp").join("liquibase-bridge.jar");
    std::fs::create_dir_all(tmp.join("runner-temp")).expect("create the JAR's directory");
    std::fs::write(&jar, "not a real JAR").expect("write the JAR");
    jar
}

#[test]
fn validate_config_finds_the_bridge_jar_the_environment_variable_names() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let jar = installed_bridge_jar_in(tmp.path());

    let output = validate_liquibase_config(
        tmp.path(),
        "[liquibase]\nstrategy = \"bridge\"\n",
        Some(&jar),
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "stdout: {stdout}");
    let expected = format!(
        "  bridge JAR: found ({}; set by the environment variable PG_MIGRATION_LINT_BRIDGE_JAR)",
        jar.display()
    );
    assert!(
        stdout.lines().any(|line| line == expected),
        "stdout: {stdout}"
    );
}

#[test]
fn validate_config_reports_a_missing_bridge_jar_the_environment_variable_names() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let missing_jar = tmp.path().join("runner-temp").join("liquibase-bridge.jar");

    let output = validate_liquibase_config(
        tmp.path(),
        "[liquibase]\nstrategy = \"bridge\"\n",
        Some(&missing_jar),
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    let expected = format!(
        "Error: bridge JAR not found: {} (set by the environment variable \
         PG_MIGRATION_LINT_BRIDGE_JAR). {HOW_TO_GET_THE_BRIDGE_JAR}",
        missing_jar.display()
    );
    assert!(
        stderr.lines().any(|line| line == expected),
        "stderr: {stderr}"
    );
}

#[test]
fn validate_config_prefers_the_bridge_jar_path_of_the_config_file_to_the_environment_variable() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let installed_jar = installed_bridge_jar_in(tmp.path());
    let own_jar = tmp.path().join("own-bridge.jar");
    std::fs::write(&own_jar, "not a real JAR").expect("write the JAR");

    let output = validate_liquibase_config(
        tmp.path(),
        "[liquibase]\nbridge_jar_path = \"own-bridge.jar\"\nstrategy = \"bridge\"\n",
        Some(&installed_jar),
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "stdout: {stdout}");
    let expected = format!(
        "  bridge JAR: found ({}; set by liquibase.bridge_jar_path)",
        own_jar.display()
    );
    assert!(
        stdout.lines().any(|line| line == expected),
        "stdout: {stdout}"
    );
}

const BRIDGE_JAR_PATH_OF_THE_2_X_EXAMPLE: &str =
    "[liquibase]\nbridge_jar_path = \"tools/liquibase-bridge.jar\"\n";

fn advice_for_a_bridge_jar_path_line_that_overrides(installed_jar: &Path) -> String {
    format!(
        "liquibase.bridge_jar_path in the configuration file sets this path, and it wins over \
         the JAR that `bridge: true` on the GitHub Action installs: with `bridge: true`, delete \
         the bridge_jar_path line. The environment variable PG_MIGRATION_LINT_BRIDGE_JAR names \
         {}, which exists, and the bridge_jar_path line overrides it. Without the Action, put \
         the liquibase-bridge.jar of this release, from the assets of the release on GitHub, at \
         that path. The bridge needs a `java` of version 17 or newer on PATH.",
        installed_jar.display()
    )
}

#[test]
fn validate_config_says_to_delete_a_bridge_jar_path_line_that_hides_the_installed_jar() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let installed_jar = installed_bridge_jar_in(tmp.path());

    let output = validate_liquibase_config(
        tmp.path(),
        BRIDGE_JAR_PATH_OF_THE_2_X_EXAMPLE,
        Some(&installed_jar),
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    let expected = format!(
        "Error: bridge JAR not found: {} (set by liquibase.bridge_jar_path). {}",
        tmp.path().join("tools/liquibase-bridge.jar").display(),
        advice_for_a_bridge_jar_path_line_that_overrides(&installed_jar)
    );
    assert!(
        stderr.lines().any(|line| line == expected),
        "stderr: {stderr}"
    );
}

#[test]
fn lint_says_to_delete_a_bridge_jar_path_line_that_hides_the_installed_jar() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let installed_jar = installed_bridge_jar_in(tmp.path());

    let output = run_with_liquibase_config(
        tmp.path(),
        BRIDGE_JAR_PATH_OF_THE_2_X_EXAMPLE,
        Some(&installed_jar),
        &["--changed-files", "changelog.xml"],
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    let expected = format!(
        "Error: Failed to load Liquibase migrations: Liquibase bridge failed: Bridge JAR not \
         found at: {} (set by liquibase.bridge_jar_path)\n{}\n",
        tmp.path().join("tools/liquibase-bridge.jar").display(),
        advice_for_a_bridge_jar_path_line_that_overrides(&installed_jar)
    );
    assert!(stderr.ends_with(&expected), "stderr: {stderr}");
}

#[test]
fn validate_config_names_the_default_bridge_jar_path_when_nothing_sets_it() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output =
        validate_liquibase_config(tmp.path(), "[liquibase]\nstrategy = \"bridge\"\n", None);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    let expected = format!(
        "Error: bridge JAR not found: {} (the default). {HOW_TO_GET_THE_BRIDGE_JAR}",
        tmp.path().join("tools/liquibase-bridge.jar").display()
    );
    assert!(
        stderr.lines().any(|line| line == expected),
        "stderr: {stderr}"
    );
}

#[test]
fn lint_with_the_installed_bridge_jar_and_no_java_on_path_exits_2_and_names_setup_java() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let jar = installed_bridge_jar_in(tmp.path());
    std::fs::write(tmp.path().join("changelog.xml"), "<databaseChangeLog/>\n")
        .expect("write changelog");
    let config_path = tmp.path().join("pg-migration-lint.toml");
    std::fs::write(
        &config_path,
        "[migrations]\npaths = [\"changelog.xml\"]\nstrategy = \"liquibase\"\n\n[liquibase]\nstrategy = \"bridge\"\n",
    )
    .expect("write config");
    let directory_without_java = tmp.path().join("empty-path");
    std::fs::create_dir(&directory_without_java).expect("create the PATH directory");

    let output = output_in_an_empty_directory(
        Command::new(binary_path())
            .args(["--config", &config_path.to_string_lossy()])
            .env(BRIDGE_JAR_ENV, &jar)
            .env("PATH", &directory_without_java),
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(
        stderr.contains(
            "Failed to execute java: no `java` was found on PATH. The Liquibase bridge JAR \
             needs a Java runtime: install one, or in GitHub Actions add an \
             actions/setup-java step before the lint step"
        ),
        "stderr: {stderr}"
    );
}

#[test]
fn explain_config_names_the_environment_variable_as_the_default_of_bridge_jar_path() {
    let output = run_lint(&["--explain-config", "liquibase"]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "stdout: {stdout}");
    assert!(stdout.contains(BRIDGE_JAR_ENV), "stdout: {stdout}");
    assert!(
        stdout.contains("A bridge_jar_path written here always wins over the variable."),
        "stdout: {stdout}"
    );
}

#[test]
fn validate_config_passes_when_every_migrations_path_exists() {
    let tmp = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(tmp.path().join("migrations")).expect("create migrations dir");

    let output = validate_config_with_migrations_paths(tmp.path(), r#"["migrations"]"#);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "stdout: {stdout}");
    assert!(
        stdout.contains("migrations path: found ("),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("Validation passed."), "stdout: {stdout}");
}

#[test]
fn validate_config_exits_2_and_names_each_missing_migrations_path() {
    let tmp = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(tmp.path().join("migrations")).expect("create migrations dir");

    let output = validate_config_with_migrations_paths(
        tmp.path(),
        r#"["migrations", "no-such-dir", "also-missing"]"#,
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stdout: {stdout}");
    assert!(!stdout.contains("Validation passed."), "stdout: {stdout}");
    for missing in ["no-such-dir", "also-missing"] {
        let expected = format!(
            "Error: migrations path not found: {}",
            tmp.path().join(missing).display()
        );
        assert!(
            stderr.lines().any(|line| line == expected),
            "stderr: {stderr}"
        );
    }
    assert!(
        stderr.contains("configuration validation failed with 2 error(s)"),
        "stderr: {stderr}"
    );
}

#[test]
fn validate_config_passes_when_no_migrations_paths_are_configured() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output = validate_config_with_migrations_paths(tmp.path(), "[]");

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "stdout: {stdout}");
    assert!(
        stdout.contains("migrations paths: none configured"),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("Validation passed."), "stdout: {stdout}");
}

fn write_a_file_at_the_default_bridge_jar_path(tmp: &Path) {
    std::fs::create_dir_all(tmp.join("tools")).expect("create the JAR's directory");
    std::fs::write(tmp.join("tools/liquibase-bridge.jar"), "not a real JAR").expect("write JAR");
}

fn validate_liquibase_config_with_changelog_path(tmp: &Path) -> Output {
    write_a_file_at_the_default_bridge_jar_path(tmp);
    let config_path = tmp.join("pg-migration-lint.toml");
    std::fs::write(
        &config_path,
        "[migrations]\npaths = [\"changelog.xml\"]\nstrategy = \"liquibase\"\n",
    )
    .expect("write config");
    run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--validate-config",
    ])
}

#[test]
fn validate_config_passes_when_the_liquibase_changelog_is_a_file() {
    let tmp = tempfile::tempdir().expect("tempdir");
    std::fs::write(tmp.path().join("changelog.xml"), "<databaseChangeLog/>\n")
        .expect("write changelog");

    let output = validate_liquibase_config_with_changelog_path(tmp.path());

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "stdout: {stdout}");
    assert!(
        stdout.contains("migrations path: found ("),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("Validation passed."), "stdout: {stdout}");
}

#[test]
fn validate_config_exits_2_when_the_liquibase_changelog_path_is_a_directory() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let changelog_dir = tmp.path().join("changelog.xml");
    std::fs::create_dir_all(&changelog_dir).expect("create directory");

    let output = validate_liquibase_config_with_changelog_path(tmp.path());

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stdout: {stdout}");
    assert!(
        stdout.contains("migrations path: NOT a changelog file ("),
        "stdout: {stdout}"
    );
    assert!(!stdout.contains("Validation passed."), "stdout: {stdout}");
    let expected = format!(
        "Error: migrations path is a directory, but the liquibase strategy takes each path as a changelog file: {}",
        changelog_dir.display()
    );
    assert!(
        stderr.lines().any(|line| line == expected),
        "stderr: {stderr}"
    );
}

#[test]
fn validate_config_checks_the_changelog_path_of_the_liquibase_strategy() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output = validate_liquibase_config_with_changelog_path(tmp.path());

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(
        stderr.contains("Error: migrations path not found: "),
        "stderr: {stderr}"
    );
}

fn validate_liquibase_config_with_search_paths(tmp: &Path, search_paths_toml: &str) -> Output {
    write_a_file_at_the_default_bridge_jar_path(tmp);
    let resources = tmp.join("src/main/resources/db/changelog");
    std::fs::create_dir_all(&resources).expect("create resources");
    std::fs::write(resources.join("master.yaml"), "databaseChangeLog: []\n")
        .expect("write changelog");
    let config_path = tmp.join("pg-migration-lint.toml");
    std::fs::write(
        &config_path,
        format!(
            "[migrations]\npaths = [\"src/main/resources/db/changelog/master.yaml\"]\n\
             strategy = \"liquibase\"\n[liquibase]\nsearch_paths = {search_paths_toml}\n"
        ),
    )
    .expect("write config");
    run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--validate-config",
    ])
}

#[test]
fn validate_config_passes_when_a_liquibase_search_path_contains_the_changelog() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output =
        validate_liquibase_config_with_search_paths(tmp.path(), r#"["src/main/resources"]"#);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "stdout: {stdout}");
    assert!(
        stdout.contains("liquibase search path: found ("),
        "stdout: {stdout}"
    );
}

#[test]
fn validate_config_exits_2_and_names_a_missing_liquibase_search_path() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output =
        validate_liquibase_config_with_search_paths(tmp.path(), r#"["src/main/resorces"]"#);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    let expected = format!(
        "Error: liquibase.search_paths entry not found: {}",
        tmp.path().join("src/main/resorces").display()
    );
    assert!(
        stderr.lines().any(|line| line == expected),
        "stderr: {stderr}"
    );
}

#[test]
fn validate_config_exits_2_when_no_liquibase_search_path_contains_the_changelog() {
    let tmp = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(tmp.path().join("src/test/resources")).expect("create root");

    let output =
        validate_liquibase_config_with_search_paths(tmp.path(), r#"["src/test/resources"]"#);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(
        stderr.contains("is not under any liquibase.search_paths entry"),
        "stderr: {stderr}"
    );
}

fn validate_config_with_a_comma_in_the_search_path() -> Output {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("resources,shared");
    std::fs::create_dir_all(&root).expect("create root");
    std::fs::write(root.join("master.yaml"), "databaseChangeLog: []\n").expect("write changelog");
    let config_path = tmp.path().join("pg-migration-lint.toml");
    std::fs::write(
        &config_path,
        "[migrations]\npaths = [\"resources,shared/master.yaml\"]\nstrategy = \"liquibase\"\n\
         [liquibase]\nsearch_paths = [\"resources,shared\"]\n\
         bridge_jar_path = \"pg-migration-lint.toml\"\n",
    )
    .expect("write config");
    run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--validate-config",
    ])
}

#[test]
fn validate_config_passes_for_a_search_path_with_a_comma() {
    let output = validate_config_with_a_comma_in_the_search_path();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "stdout: {stdout}");
    assert!(!stdout.contains("comma"), "stdout: {stdout}");
}

#[test]
fn liquibase_search_paths_that_is_not_an_array_is_a_config_error() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output = validate_liquibase_config_with_search_paths(tmp.path(), r#""src/main/resources""#);

    let error_that_points_at_the_value = [
        &format!(
            "Error: Failed to load configuration from {}: TOML parse error at line 5, column 16",
            tmp.path().join("pg-migration-lint.toml").display()
        ),
        "  |",
        "5 | search_paths = \"src/main/resources\"",
        "  |                ^^^^^^^^^^^^^^^^^^^^",
        "invalid type: string \"src/main/resources\", expected a sequence",
        "",
    ]
    .join("\n");
    assert_exits_2_with_stderr(&output, &error_that_points_at_the_value);
}

#[test]
fn test_version_flag() {
    let output = run_lint(&["--version"]);

    assert_eq!(
        output.status.code(),
        Some(0),
        "--version should exit 0. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("pg-migration-lint"),
        "--version output should contain 'pg-migration-lint'. stdout: {}",
        stdout
    );
}

#[test]
fn explain_accepts_a_lower_case_rule_id() {
    let output = run_lint(&["--explain", "pgm001"]);

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.starts_with("Rule: PGM001\n"), "stdout: {stdout}");
}

#[test]
fn test_explain_unknown_rule() {
    let output = run_lint(&["--explain", "PGM999"]);

    assert_eq!(
        output.status.code(),
        Some(2),
        "--explain PGM999 should exit 2. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Unknown rule"),
        "--explain PGM999 should say 'Unknown rule'. stderr: {}",
        stderr
    );
}

#[test]
fn the_removed_down_migration_cap_in_a_suppression_comment_is_accepted_silently() {
    let output = lint_orders_migrations(
        "",
        &[(
            "V001__create_orders.sql",
            "-- pgm-lint:suppress PGM901\nCREATE TABLE orders (id bigint PRIMARY KEY);\n",
        )],
    );

    assert_eq!(
        String::from_utf8_lossy(&output.stderr)
            .matches("PGM901")
            .count(),
        0
    );
    assert!(removed_rule_warnings(&output).is_empty());
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn explain_of_a_removed_rule_exits_2_and_says_when_it_was_removed() {
    let output = run_lint(&["--explain", "PGM023"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Error: rule PGM023 was removed in 3.0\n"
    );
}

#[test]
fn explain_of_a_removed_rule_in_lower_case_gives_the_same_error_with_the_canonical_id() {
    let output = run_lint(&["--explain", "pgm023"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Error: rule PGM023 was removed in 3.0\n"
    );
}

#[test]
fn explain_of_an_unknown_rule_echoes_the_id_as_written() {
    let output = run_lint(&["--explain", "pgm999"]);

    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Error: Unknown rule: pgm999\n"
    );
}

fn lint_orders_migrations(rules_section: &str, migrations: &[(&str, &str)]) -> Output {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = tmp.path().join("migrations");
    std::fs::create_dir_all(&migrations_dir).expect("create migrations dir");
    for (file_name, sql) in migrations {
        std::fs::write(migrations_dir.join(file_name), sql).expect("write migration");
    }
    let config_path = write_temp_config(tmp.path(), "migrations", "out", &["text"], "info");
    let mut config = std::fs::read_to_string(&config_path).expect("read config");
    config.push_str(rules_section);
    std::fs::write(&config_path, config).expect("write config");

    run_lint(&["--config", &config_path.to_string_lossy()])
}

fn removed_rule_warnings(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .filter(|line| line.contains("was removed in"))
        .map(str::to_owned)
        .collect()
}

const ORDERS_WITH_A_PRIMARY_KEY: &str = "CREATE TABLE orders (id bigint PRIMARY KEY);\n";

#[test]
fn a_removed_rule_in_rules_disabled_is_accepted_with_a_warning() {
    let output = lint_orders_migrations(
        "\n[rules]\ndisabled = [\"PGM023\"]\n",
        &[("V001__create_orders.sql", ORDERS_WITH_A_PRIMARY_KEY)],
    );

    assert_eq!(
        removed_rule_warnings(&output),
        ["Warning: rule 'PGM023' in rules.disabled was removed in 3.0 and is ignored"]
    );
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn a_removed_rule_in_rules_enabled_is_accepted_with_a_warning() {
    let output = lint_orders_migrations(
        "\n[rules]\nenabled = [\"PGM023\"]\n",
        &[("V001__create_orders.sql", ORDERS_WITH_A_PRIMARY_KEY)],
    );

    assert_eq!(
        removed_rule_warnings(&output),
        ["Warning: rule 'PGM023' in rules.enabled was removed in 3.0 and is ignored"]
    );
    assert_eq!(output.status.code(), Some(0));
}

fn merged_rule_warnings(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .filter(|line| line.contains("was merged into"))
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_merged_rule_in_rules_disabled_is_accepted_with_a_warning_that_says_to_disable_its_successor() {
    let output = lint_orders_migrations(
        "\n[rules]\ndisabled = [\"PGM303\"]\n",
        &[("V001__create_orders.sql", ORDERS_WITH_A_PRIMARY_KEY)],
    );

    assert_eq!(
        merged_rule_warnings(&output),
        [
            "Warning: rule 'PGM303' in rules.disabled was merged into PGM302 in 3.0 and is \
             ignored. To keep its findings off, disable PGM302. That turns off everything else \
             PGM302 reports too."
        ]
    );
    assert!(removed_rule_warnings(&output).is_empty());
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn a_merged_rule_in_rules_enabled_is_accepted_with_a_warning_that_its_successor_is_on_by_default() {
    let output = lint_orders_migrations(
        "\n[rules]\nenabled = [\"pgm202\"]\n",
        &[("V001__create_orders.sql", ORDERS_WITH_A_PRIMARY_KEY)],
    );

    assert_eq!(
        merged_rule_warnings(&output),
        [
            "Warning: rule 'PGM202' in rules.enabled was merged into PGM201 in 3.0 and is \
             ignored. PGM201 is on by default, so delete the entry."
        ]
    );
    assert!(removed_rule_warnings(&output).is_empty());
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn a_merged_rule_in_rules_disabled_leaves_its_findings_reported_under_its_successor() {
    let output = lint_orders_migrations(
        "\n[rules]\ndisabled = [\"PGM303\"]\n",
        &[(
            "V001__delete_orders.sql",
            "DELETE FROM orders WHERE id < 100;\n",
        )],
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("PGM302"), "stdout: {stdout}");
    assert_eq!(merged_rule_warnings(&output).len(), 1);
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn a_merged_rule_in_rules_disabled_next_to_its_successor_is_told_to_delete_the_entry_and_the_findings_stay_off()
 {
    let output = lint_orders_migrations(
        "\n[rules]\ndisabled = [\"PGM303\", \"pgm302\"]\n",
        &[(
            "V001__delete_orders.sql",
            "DELETE FROM orders WHERE id < 100;\n",
        )],
    );

    assert_eq!(
        merged_rule_warnings(&output),
        [
            "Warning: rule 'PGM303' in rules.disabled was merged into PGM302 in 3.0 and is \
             ignored. PGM302 is already disabled, so delete the entry."
        ]
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("PGM302"), "stdout: {stdout}");
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn explain_of_a_merged_rule_exits_2_and_points_to_explain_of_its_successor() {
    let output = run_lint(&["--explain", "PGM303"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Error: rule PGM303 was merged into PGM302 in 3.0. Run --explain PGM302\n"
    );
}

#[test]
fn a_removed_rule_in_lower_case_in_a_rules_list_gets_the_warning_with_the_canonical_id() {
    let output = lint_orders_migrations(
        "\n[rules]\ndisabled = [\"pgm023\"]\nenabled = [\"Pgm023\"]\n",
        &[("V001__create_orders.sql", ORDERS_WITH_A_PRIMARY_KEY)],
    );

    assert_eq!(
        removed_rule_warnings(&output),
        [
            "Warning: rule 'PGM023' in rules.disabled was removed in 3.0 and is ignored",
            "Warning: rule 'PGM023' in rules.enabled was removed in 3.0 and is ignored",
        ]
    );
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn a_removed_rule_written_in_two_letter_cases_in_one_rules_list_is_warned_about_once() {
    let output = lint_orders_migrations(
        "\n[rules]\ndisabled = [\"PGM023\", \"pgm023\"]\n",
        &[("V001__create_orders.sql", ORDERS_WITH_A_PRIMARY_KEY)],
    );

    assert_eq!(
        removed_rule_warnings(&output),
        ["Warning: rule 'PGM023' in rules.disabled was removed in 3.0 and is ignored"]
    );
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn a_lower_case_opt_in_rule_in_rules_enabled_turns_the_rule_on() {
    let output = lint_orders_migrations(
        "\n[rules]\nenabled = [\"pgm402\"]\n",
        &[("V001__create_orders.sql", ORDERS_WITH_A_PRIMARY_KEY)],
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("PGM402"), "stdout: {stdout}");
}

#[test]
fn explain_of_an_empty_rule_id_is_an_unknown_rule() {
    let output = run_lint(&["--explain", ""]);

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Error: Unknown rule:\n"
    );
}

#[test]
fn a_lower_case_rule_in_rules_disabled_turns_the_rule_off() {
    let output = lint_orders_migrations(
        "\n[rules]\ndisabled = [\"pgm502\"]\n",
        &[(
            "V001__create_orders.sql",
            "CREATE TABLE orders (id bigint);\n",
        )],
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("PGM502"), "stdout: {stdout}");
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn a_removed_rule_in_both_rules_lists_is_warned_about_once_per_list() {
    let output = lint_orders_migrations(
        "\n[rules]\nenabled = [\"PGM023\"]\ndisabled = [\"PGM023\"]\n",
        &[("V001__create_orders.sql", ORDERS_WITH_A_PRIMARY_KEY)],
    );

    assert_eq!(
        removed_rule_warnings(&output),
        [
            "Warning: rule 'PGM023' in rules.disabled was removed in 3.0 and is ignored",
            "Warning: rule 'PGM023' in rules.enabled was removed in 3.0 and is ignored",
        ]
    );
    assert_eq!(output.status.code(), Some(0));
}

fn assert_stderr_says_nothing_about_the_removed_rule(output: &Output) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("PGM023"), "stderr: {stderr}");
    assert!(!stderr.contains("was removed in"), "stderr: {stderr}");
    assert!(!stderr.contains("unknown rule"), "stderr: {stderr}");
}

#[test]
fn a_removed_rule_in_a_suppress_file_comment_is_accepted_silently() {
    let output = lint_orders_migrations(
        "",
        &[(
            "V001__create_orders.sql",
            "-- pgm-lint:suppress-file PGM023\nCREATE TABLE orders (id bigint PRIMARY KEY);\n",
        )],
    );

    assert_stderr_says_nothing_about_the_removed_rule(&output);
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn a_removed_rule_in_a_next_statement_comment_is_accepted_silently() {
    let output = lint_orders_migrations(
        "",
        &[(
            "V001__create_orders.sql",
            "-- pgm-lint:suppress PGM023\nCREATE TABLE orders (id bigint PRIMARY KEY);\n",
        )],
    );

    assert_stderr_says_nothing_about_the_removed_rule(&output);
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn a_removed_rule_in_a_next_statement_comment_leaves_the_other_rules_of_the_comment_suppressed() {
    let output = lint_orders_migrations(
        "",
        &[(
            "V001__create_orders.sql",
            "-- pgm-lint:suppress PGM023,PGM502\nCREATE TABLE orders (id bigint);\n",
        )],
    );

    assert_stderr_says_nothing_about_the_removed_rule(&output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("PGM502"), "stdout: {stdout}");
    assert_eq!(output.status.code(), Some(0));
}

#[rstest::rstest]
#[case::suppress_file("-- pgm-lint:suppress-file pgm023,pgm502")]
#[case::next_statement("-- pgm-lint:suppress Pgm023,pgm502")]
fn a_lower_case_removed_rule_in_a_suppression_comment_is_accepted_silently(
    #[case] directive: &str,
) {
    let output = lint_orders_migrations(
        "",
        &[(
            "V001__create_orders.sql",
            &format!("{directive}\nCREATE TABLE orders (id bigint);\n"),
        )],
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.lines().any(|line| line.starts_with("Warning:")),
        "stderr: {stderr}"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("PGM502"), "stdout: {stdout}");
    assert_eq!(output.status.code(), Some(0));
}

#[rstest::rstest]
#[case::suppress_file(
    "-- pgm-lint:suppress-file pgm9999",
    "Warning: unknown rule 'pgm9999' in suppress-file comment, ignoring"
)]
#[case::next_statement(
    "-- pgm-lint:suppress pgm9999",
    "Warning: unknown rule 'pgm9999' in suppression comment, ignoring"
)]
fn an_unknown_rule_in_a_suppression_comment_is_warned_about_as_written(
    #[case] directive: &str,
    #[case] warning: &str,
) {
    let output = lint_orders_migrations(
        "",
        &[(
            "V001__create_orders.sql",
            &format!("{directive}\nCREATE TABLE orders (id bigint PRIMARY KEY);\n"),
        )],
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.lines().any(|line| line == warning),
        "stderr: {stderr}"
    );
}

fn lint_a_changed_migration_after_the_one_creating_orders(changed_sql: &str) -> Output {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = tmp.path().join("migrations");
    std::fs::create_dir_all(&migrations_dir).expect("create migrations dir");
    std::fs::write(
        migrations_dir.join("V001__create_orders.sql"),
        ORDERS_WITH_A_PRIMARY_KEY,
    )
    .expect("write migration");
    let changed_path = migrations_dir.join("V002__changed.sql");
    std::fs::write(&changed_path, changed_sql).expect("write migration");
    let config_path = write_temp_config(tmp.path(), "migrations", "out", &["text"], "none");

    run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--changed-files",
        &changed_path.to_string_lossy(),
    ])
}

#[rstest::rstest]
#[case::drop_table("PGM201", "DROP TABLE IF EXISTS orders")]
#[case::truncate("PGM203", "TRUNCATE TABLE orders")]
fn a_plain_statement_and_a_cascade_statement_on_one_table_are_reported_as_one_minor_and_one_major_finding(
    #[case] rule: &str,
    #[case] statement: &str,
) {
    let output = lint_a_changed_migration_after_the_one_creating_orders(&format!(
        "{statement};\n{statement};\n{statement} CASCADE;\n"
    ));

    assert_eq!(
        severity_rule_and_line_of_each_text_finding(&output),
        [
            format!("MINOR {rule} line 1"),
            format!("MAJOR {rule} line 3")
        ]
    );
}

#[rstest::rstest]
#[case::drop_table("PGM201", "DROP TABLE IF EXISTS orders CASCADE;")]
#[case::truncate("PGM203", "TRUNCATE TABLE orders CASCADE;")]
fn a_next_statement_suppression_of_the_merged_rule_suppresses_its_cascade_finding(
    #[case] rule: &str,
    #[case] statement: &str,
) {
    let output = lint_a_changed_migration_after_the_one_creating_orders(&format!(
        "-- pgm-lint:suppress {rule}\n{statement}\n{statement}\n"
    ));

    assert_eq!(
        severity_rule_and_line_of_each_text_finding(&output),
        [format!("MAJOR {rule} line 3")]
    );
}

#[rstest::rstest]
#[case::drop_table("PGM202", "DROP TABLE IF EXISTS orders CASCADE;", "PGM201")]
#[case::truncate("PGM204", "TRUNCATE TABLE orders CASCADE;", "PGM203")]
fn a_suppression_of_a_removed_cascade_rule_leaves_the_statement_reported_by_the_rule_it_was_merged_into(
    #[case] removed_rule: &str,
    #[case] statement: &str,
    #[case] reported_as: &str,
) {
    let output = lint_a_changed_migration_after_the_one_creating_orders(&format!(
        "-- pgm-lint:suppress {removed_rule}\n{statement}\n"
    ));

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(reported_as), "stdout: {stdout}");
    assert!(stdout.contains("CASCADE"), "stdout: {stdout}");
    assert!(!stdout.contains(removed_rule), "stdout: {stdout}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains(removed_rule), "stderr: {stderr}");
    assert!(stderr.contains("1 finding(s)"), "stderr: {stderr}");
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn a_suppression_of_the_removed_pgm303_leaves_the_delete_reported_as_pgm302() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = tmp.path().join("migrations");
    std::fs::create_dir_all(&migrations_dir).expect("create migrations dir");
    std::fs::write(
        migrations_dir.join("V001__create_orders.sql"),
        ORDERS_WITH_A_PRIMARY_KEY,
    )
    .expect("write migration");
    let delete_path = migrations_dir.join("V002__delete_old_orders.sql");
    std::fs::write(
        &delete_path,
        "-- pgm-lint:suppress PGM303\nDELETE FROM orders WHERE id < 100;\n",
    )
    .expect("write migration");
    let config_path = write_temp_config(tmp.path(), "migrations", "out", &["text"], "none");

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--changed-files",
        &delete_path.to_string_lossy(),
    ]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("PGM302"), "stdout: {stdout}");
    assert!(!stdout.contains("PGM303"), "stdout: {stdout}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("PGM303"), "stderr: {stderr}");
    assert!(stderr.contains("1 finding(s)"), "stderr: {stderr}");
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn a_removed_rule_in_a_comment_does_not_change_the_exit_code_of_a_failing_run() {
    let without_the_comment = lint_orders_migrations(
        "",
        &[(
            "V001__create_orders.sql",
            "CREATE TABLE orders (id bigint);\n",
        )],
    );
    let with_the_comment = lint_orders_migrations(
        "",
        &[(
            "V001__create_orders.sql",
            "-- pgm-lint:suppress PGM023\nCREATE TABLE orders (id bigint);\n",
        )],
    );

    assert_eq!(without_the_comment.status.code(), Some(1));
    assert_eq!(with_the_comment.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&with_the_comment.stdout).contains("PGM502"));
    assert_stderr_says_nothing_about_the_removed_rule(&with_the_comment);
}

#[test]
fn list_rules_with_a_config_that_names_a_removed_rule_warns_and_does_not_list_it() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let config_path = tmp.path().join("pg-migration-lint.toml");
    std::fs::write(&config_path, "[rules]\ndisabled = [\"PGM023\"]\n").expect("write config");

    let output = run_lint(&["--list-rules", "--config", &config_path.to_string_lossy()]);

    assert_eq!(removed_rule_warnings(&output).len(), 1);
    assert!(!String::from_utf8_lossy(&output.stdout).contains("PGM023"));
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn test_list_rules_invalid_filter_exits_2() {
    let output = run_lint(&["--list-rules", "garbage"]);

    assert_eq!(
        output.status.code(),
        Some(2),
        "--list-rules garbage should exit 2. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("possible values"),
        "stderr should list valid filters. stderr: {}",
        stderr
    );
}

/// Finds the `--list-rules` output line for `rule_id`, if listed.
fn list_rules_line<'a>(stdout: &'a str, rule_id: &str) -> Option<&'a str> {
    stdout.lines().find(|l| l.starts_with(rule_id))
}

#[test]
fn test_list_rules_config_reflects_enabled_override() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("clean").join("migrations");
    let output_dir = tmp.path().join("output");
    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["text"],
        "critical",
    );
    // PGM401 is disabled by default.
    append_to_config(&config_path, "\n[rules]\nenabled = [\"PGM401\"]\n");

    let output = run_lint(&["--list-rules", "--config", &config_path.to_string_lossy()]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "--list-rules --config should exit 0. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = list_rules_line(&stdout, "PGM401")
        .unwrap_or_else(|| panic!("PGM401 missing from output. stdout: {}", stdout));
    assert!(
        line.split_whitespace().nth(2) == Some("enabled"),
        "PGM401 should show enabled once the config enables it. line: {}",
        line
    );
}

#[test]
fn test_list_rules_config_reflects_disabled_override() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("clean").join("migrations");
    let output_dir = tmp.path().join("output");
    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["text"],
        "critical",
    );
    // PGM001 is enabled by default.
    append_to_config(&config_path, "\n[rules]\ndisabled = [\"PGM001\"]\n");

    let output = run_lint(&["--list-rules", "--config", &config_path.to_string_lossy()]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "--list-rules --config should exit 0. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = list_rules_line(&stdout, "PGM001")
        .unwrap_or_else(|| panic!("PGM001 missing from output. stdout: {}", stdout));
    assert!(
        line.split_whitespace().nth(2) == Some("disabled"),
        "PGM001 should show disabled once the config disables it. line: {}",
        line
    );
}

#[test]
fn test_list_rules_enabled_filter_respects_config() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("clean").join("migrations");
    let output_dir = tmp.path().join("output");
    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["text"],
        "critical",
    );
    append_to_config(
        &config_path,
        "\n[rules]\nenabled = [\"PGM401\"]\ndisabled = [\"PGM001\"]\n",
    );

    let output = run_lint(&[
        "--list-rules",
        "enabled",
        "--config",
        &config_path.to_string_lossy(),
    ]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "--list-rules enabled --config should exit 0. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        list_rules_line(&stdout, "PGM401").is_some(),
        "PGM401 should be listed under 'enabled' once the config enables it. stdout: {}",
        stdout
    );
    assert!(
        list_rules_line(&stdout, "PGM001").is_none(),
        "PGM001 should be excluded from 'enabled' once the config disables it. stdout: {}",
        stdout
    );
}

#[test]
fn test_list_rules_missing_config_file_exits_2() {
    let output = run_lint(&[
        "--list-rules",
        "--config",
        "/nonexistent/pg-migration-lint.toml",
    ]);
    assert_eq!(
        output.status.code(),
        Some(2),
        "--list-rules --config <missing file> should exit 2, not silently fall back to \
         defaults. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn stdout_of_a_run_that_exits_0_and_writes_nothing_on_stderr(args: &[&str]) -> String {
    let output = run_lint(args);
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{args:?} stderr: {stderr} stdout: {stdout}"
    );
    assert_eq!(stderr, "", "{args:?}");
    stdout
}

fn assert_ends_with_exactly_one_newline(text: &str) {
    assert!(
        text.ends_with('\n') && !text.ends_with("\n\n"),
        "ends with {:?}",
        text.chars().rev().take(20).collect::<Vec<_>>()
    );
}

fn documentation_file_of(rule: RuleId) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src/rules/docs")
        .join(format!("{}.md", rule.as_str().to_lowercase()));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

#[rstest::rstest]
#[case::a_rule_that_is_on_by_default(
    "PGM001",
    "Rule: PGM001\n\
     Severity: CRITICAL\n\
     Enabled by default: true\n\
     Description: Missing CONCURRENTLY on CREATE INDEX\n\
     \n",
    include_str!("../src/rules/docs/pgm001.md")
)]
#[case::an_opt_in_rule(
    "PGM401",
    "Rule: PGM401\n\
     Severity: MINOR\n\
     Enabled by default: false\n\
     Description: Missing IF EXISTS on DROP TABLE / DROP INDEX\n\
     \n",
    include_str!("../src/rules/docs/pgm401.md")
)]
fn explain_prints_the_four_header_lines_a_blank_line_and_the_documentation_file_of_the_rule(
    #[case] rule: &str,
    #[case] header: &str,
    #[case] documentation: &str,
) {
    let stdout = stdout_of_a_run_that_exits_0_and_writes_nothing_on_stderr(&["--explain", rule]);

    assert_eq!(stdout, format!("{header}{documentation}"));
}

#[test]
fn explain_of_every_rule_prints_its_own_id_severity_default_title_and_documentation_file() {
    use pg_migration_lint::Rule as _;

    for rule in RuleId::lint_rules() {
        let stdout = stdout_of_a_run_that_exits_0_and_writes_nothing_on_stderr(&[
            "--explain",
            rule.as_str(),
        ]);

        assert_eq!(
            stdout,
            format!(
                "Rule: {}\nSeverity: {}\nEnabled by default: {}\nDescription: {}\n\n{}",
                rule.as_str(),
                rule.default_severity(),
                rule.default_enabled(),
                rule.description(),
                documentation_file_of(rule)
            )
        );
    }
}

#[test]
fn explain_needs_no_config_file_and_does_not_read_the_one_named() {
    let with_a_missing_config = stdout_of_a_run_that_exits_0_and_writes_nothing_on_stderr(&[
        "--explain",
        "PGM001",
        "--config",
        "no-such-config.toml",
    ]);

    assert_eq!(
        with_a_missing_config,
        stdout_of_a_run_that_exits_0_and_writes_nothing_on_stderr(&["--explain", "PGM001"])
    );
}

#[test]
fn list_rules_prints_the_id_severity_state_and_title_of_every_rule_in_id_order() {
    let stdout = stdout_of_a_run_that_exits_0_and_writes_nothing_on_stderr(&["--list-rules"]);

    let listed: Vec<&str> = stdout
        .lines()
        .map(|line| line.split_whitespace().next().unwrap_or_default())
        .collect();
    let every_rule: Vec<&str> = RuleId::lint_rules().map(|rule| rule.as_str()).collect();
    assert_eq!(listed, every_rule);
    assert!(listed.is_sorted(), "{listed:?}");
    assert_ends_with_exactly_one_newline(&stdout);
    insta::assert_snapshot!(stdout);
}

#[rstest::rstest]
#[case::all("all", &["enabled", "disabled"])]
#[case::enabled("enabled", &["enabled"])]
#[case::disabled("disabled", &["disabled"])]
fn list_rules_with_a_filter_prints_the_lines_of_the_whole_list_in_that_state(
    #[case] filter: &str,
    #[case] states: &[&str],
) {
    let whole_list = stdout_of_a_run_that_exits_0_and_writes_nothing_on_stderr(&["--list-rules"]);
    let lines_in_those_states: Vec<&str> = whole_list
        .lines()
        .filter(|line| {
            let state = line.split_whitespace().nth(2).unwrap_or_default();
            states.contains(&state)
        })
        .collect();

    let filtered =
        stdout_of_a_run_that_exits_0_and_writes_nothing_on_stderr(&["--list-rules", filter]);

    assert_eq!(filtered.lines().collect::<Vec<_>>(), lines_in_those_states);
    assert!(!lines_in_those_states.is_empty());
}

const CONFIG_SECTIONS_IN_REFERENCE_ORDER: [&str; 5] =
    ["migrations", "liquibase", "output", "cli", "rules"];

#[test]
fn explain_config_without_a_section_prints_the_reference_of_every_section() {
    let stdout = stdout_of_a_run_that_exits_0_and_writes_nothing_on_stderr(&["--explain-config"]);

    assert_ends_with_exactly_one_newline(&stdout);
    insta::assert_snapshot!(stdout);
}

#[test]
fn explain_config_all_prints_what_explain_config_without_a_section_prints() {
    assert_eq!(
        stdout_of_a_run_that_exits_0_and_writes_nothing_on_stderr(&["--explain-config", "all"]),
        stdout_of_a_run_that_exits_0_and_writes_nothing_on_stderr(&["--explain-config"])
    );
}

#[test]
fn explain_config_of_each_section_prints_its_part_of_the_whole_reference() {
    let references: Vec<String> = CONFIG_SECTIONS_IN_REFERENCE_ORDER
        .iter()
        .map(|section| {
            let reference = stdout_of_a_run_that_exits_0_and_writes_nothing_on_stderr(&[
                "--explain-config",
                section,
            ]);
            assert!(
                reference.starts_with(&format!("[{section}]\n")),
                "{section}: {reference}"
            );
            assert_eq!(
                reference.matches("\n[").count(),
                0,
                "{section}: {reference}"
            );
            assert_ends_with_exactly_one_newline(&reference);
            reference
        })
        .collect();

    assert_eq!(
        references.join("\n"),
        stdout_of_a_run_that_exits_0_and_writes_nothing_on_stderr(&["--explain-config"])
    );
}

#[rstest::rstest]
#[case::a_name_no_section_has("garbage")]
#[case::an_empty_name("")]
fn explain_config_of_an_unknown_section_exits_2_lists_the_sections_and_prints_no_reference(
    #[case] section: &str,
) {
    let output = run_lint(&["--explain-config", section]);

    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_exits_2_with_stderr(
        &output,
        &format!(
            "Error: Invalid configuration: unknown config section '{section}'. \
             Valid sections: {}\n",
            CONFIG_SECTIONS_IN_REFERENCE_ORDER.join(", ")
        ),
    );
}

#[test]
fn test_no_config_falls_back_to_defaults() {
    // Run from a temp dir without any config file but WITH a db/migrations dir
    // containing at least one valid .sql file, so the default paths work.
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_migrations = tmp.path().join("db/migrations");
    std::fs::create_dir_all(&db_migrations).expect("create db/migrations");

    // Write a simple clean migration so loading succeeds
    std::fs::write(
        db_migrations.join("V001__init.sql"),
        "CREATE TABLE test_table (id bigint PRIMARY KEY);\n",
    )
    .expect("write migration");

    let output = Command::new(binary_path())
        .current_dir(tmp.path())
        .args(["--format", "text"])
        .output()
        .expect("execute binary");

    let stderr = String::from_utf8_lossy(&output.stderr);

    // Should warn about missing config
    assert!(
        stderr.contains("Config file") && stderr.contains("not found"),
        "Should warn about missing config. stderr: {}",
        stderr
    );

    assert_eq!(
        output.status.code(),
        Some(0),
        "With valid default migrations dir, should exit 0. stderr: {}",
        stderr
    );
}

#[test]
fn migrations_section_without_paths_lints_the_default_migrations_dir() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_migrations = tmp.path().join("db/migrations");
    std::fs::create_dir_all(&db_migrations).expect("create db/migrations");
    std::fs::write(
        db_migrations.join("V001__create_orders.sql"),
        "CREATE TABLE orders (id bigint PRIMARY KEY, status text);\n",
    )
    .expect("write migration");
    let index_migration = db_migrations.join("V002__index_orders_status.sql");
    std::fs::write(
        &index_migration,
        "CREATE INDEX idx_orders_status ON orders (status);\n",
    )
    .expect("write migration");
    let config_path = tmp.path().join("pg-migration-lint.toml");
    std::fs::write(
        &config_path,
        "[migrations]\ntransaction_mode = \"one_statement_at_a_time\"\n",
    )
    .expect("write config");

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--changed-files",
        &index_migration.to_string_lossy(),
        "--format",
        "text",
    ]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stdout.contains("PGM001"),
        "Should report PGM001. stdout: {stdout} stderr: {stderr}"
    );
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
}

#[test]
fn unknown_rule_in_a_suppress_file_comment_is_reported_as_a_suppress_file_comment() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations = tmp.path().join("migrations");
    std::fs::create_dir_all(&migrations).expect("create migrations dir");
    std::fs::write(
        migrations.join("V001__create_orders.sql"),
        "-- pgm-lint:suppress-file PGM9999\nCREATE TABLE orders (id bigint PRIMARY KEY);\n",
    )
    .expect("write migration");
    let config_path = write_temp_config(
        tmp.path(),
        &migrations.to_string_lossy(),
        &tmp.path().join("out").to_string_lossy(),
        &["text"],
        "none",
    );

    let output = run_lint(&["--config", &config_path.to_string_lossy()]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unknown rule 'PGM9999' in suppress-file comment, ignoring"),
        "stderr: {stderr}"
    );
    assert!(!stderr.contains("config file"), "stderr: {stderr}");
}

#[test]
fn a_changed_files_from_list_naming_two_files_of_the_all_rules_fixture_lints_those_two_files() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["text"],
        "info",
    );

    let json_column = migrations_dir.join("V006__json_type.sql");
    let vacuum_full = migrations_dir.join("V017__vacuum_full.sql");
    let changed_files_path = tmp.path().join("changed.txt");
    std::fs::write(
        &changed_files_path,
        format!("{}\n{}\n", json_column.display(), vacuum_full.display()),
    )
    .expect("write changed files list");

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--changed-files-from",
        &changed_files_path.to_string_lossy(),
        "--format",
        "text",
    ]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    let severity_rule_and_location_of_each_finding: Vec<&str> = stdout
        .lines()
        .filter(|line| line.starts_with(char::is_uppercase))
        .collect();
    assert_eq!(
        severity_rule_and_location_of_each_finding,
        [
            format!("MINOR PGM106 {}:2", json_column.display()),
            format!("CRITICAL PGM021 {}:2", vacuum_full.display()),
        ],
        "stdout: {stdout}"
    );
    assert_eq!(
        linted_files_summaries(&stderr),
        [format!(
            "pg-migration-lint: linted 2 of {} migration file(s)",
            all_migration_files("all-rules").len()
        )],
        "stderr: {stderr}"
    );
}

#[test]
fn the_fail_on_flag_overrides_fail_on_in_the_config_file() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["text"],
        "none",
    );

    let changed = comma_join(&changed_migration_files("all-rules"));

    let output_no_override = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--changed-files",
        &changed,
        "--format",
        "text",
    ]);
    assert_eq!(
        output_no_override.status.code(),
        Some(0),
        "With fail_on=none, should exit 0. stderr: {}",
        String::from_utf8_lossy(&output_no_override.stderr)
    );

    let output_override = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--changed-files",
        &changed,
        "--format",
        "text",
        "--fail-on",
        "info",
    ]);
    assert_eq!(
        output_override.status.code(),
        Some(1),
        "With --fail-on info override, should exit 1. stderr: {}",
        String::from_utf8_lossy(&output_override.stderr)
    );
}

// ===========================================================================
// Full pipeline E2E
// ===========================================================================

#[test]
fn test_full_pipeline_with_findings() {
    // Showcase E2E test: run against all-rules fixture, generate SARIF
    // output, verify exit code, output file, and content.
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["sarif"],
        "info",
    );
    // Some rules are opt-in by default, but this test asserts every
    // registered rule fires, so force all of them on rather than hardcoding
    // which ones currently default to off.
    let all_rules = RuleId::lint_rules()
        .map(|r| format!("\"{}\"", r.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    append_to_config(
        &config_path,
        &format!("\n[rules]\nenabled = [{all_rules}]\n"),
    );

    let changed = comma_join(&changed_migration_files("all-rules"));

    let output = run_lint_in(
        tmp.path(),
        &[
            "--config",
            &config_path.to_string_lossy(),
            "--changed-files",
            &changed,
        ],
    );

    // Exit code should be 1 (findings above INFO threshold)
    assert_eq!(
        output.status.code(),
        Some(1),
        "Full pipeline should exit 1 with findings. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Verify stderr mentions finding count
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("finding(s)"),
        "stderr should contain finding count summary. stderr: {}",
        stderr
    );

    // Verify SARIF output file
    let sarif_path = output_dir.join("findings.sarif");
    assert!(
        sarif_path.exists(),
        "SARIF file should exist at {}",
        sarif_path.display()
    );
    let sarif_content = std::fs::read_to_string(&sarif_path).expect("read SARIF");
    let sarif: serde_json::Value = serde_json::from_str(&sarif_content).expect("parse SARIF");

    let sarif_results = sarif["runs"][0]["results"]
        .as_array()
        .expect("SARIF results array");

    // Should have found all the expected rules
    let sarif_rule_ids: std::collections::HashSet<&str> = sarif_results
        .iter()
        .map(|r| r["ruleId"].as_str().expect("ruleId"))
        .collect();

    // Build expected set from all lint rules.
    for id in RuleId::lint_rules() {
        assert!(
            sarif_rule_ids.contains(id.as_str()),
            "Rule {} is registered but not found in SARIF results. \
             Add a violation to the all-rules fixture. Found: {:?}",
            id,
            sarif_rule_ids
        );
    }
}

#[test]
fn test_full_pipeline_clean_repo_no_output_content() {
    // Verify that a clean repo produces empty results in output files.
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("clean").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["sarif"],
        "critical",
    );

    let files = all_migration_files("clean");
    let changed = comma_join(&files);

    let output = run_lint_in(
        tmp.path(),
        &[
            "--config",
            &config_path.to_string_lossy(),
            "--changed-files",
            &changed,
        ],
    );

    assert_eq!(output.status.code(), Some(0));

    let sarif_path = output_dir.join("findings.sarif");
    assert!(
        sarif_path.exists(),
        "SARIF file should be created even with no findings"
    );

    let sarif_content = std::fs::read_to_string(&sarif_path).expect("read SARIF");
    let sarif: serde_json::Value = serde_json::from_str(&sarif_content).expect("parse SARIF");
    let results = sarif["runs"][0]["results"]
        .as_array()
        .expect("results array");
    assert!(
        results.is_empty(),
        "Clean repo should produce empty SARIF results. Got {} results",
        results.len()
    );
}

#[test]
fn suppression_and_replay_warnings_start_with_warning_prefix() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations = tmp.path().join("migrations");
    std::fs::create_dir_all(&migrations).expect("create migrations dir");
    std::fs::write(
        migrations.join("V001__create_orders.sql"),
        "CREATE TABLE orders (id bigint PRIMARY KEY);\n",
    )
    .expect("write migration");
    std::fs::write(
        migrations.join("V002__create_orders_again.sql"),
        "-- pgm-lint:suppress-file PGM9999\n\
         -- pgm-lint:suppress PGM8888\n\
         CREATE TABLE orders (id bigint PRIMARY KEY);\n",
    )
    .expect("write migration");
    let config_path = write_temp_config(
        tmp.path(),
        &migrations.to_string_lossy(),
        &tmp.path().join("out").to_string_lossy(),
        &["text"],
        "none",
    );

    let output = run_lint(&["--config", &config_path.to_string_lossy()]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    for expected in [
        "unknown rule 'PGM9999'",
        "unknown rule 'PGM8888'",
        "overwrites existing table",
    ] {
        let line = stderr
            .lines()
            .find(|line| line.contains(expected))
            .unwrap_or_else(|| panic!("no warning about {expected}. stderr: {stderr}"));
        assert!(line.starts_with("Warning: "), "stderr: {stderr}");
    }
}

#[test]
fn test_stderr_contains_summary() {
    // Verify that stderr always contains the summary line with finding count.
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("clean").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["text"],
        "critical",
    );

    let files = all_migration_files("clean");
    let changed = comma_join(&files);

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--changed-files",
        &changed,
        "--format",
        "text",
    ]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("pg-migration-lint:") && stderr.contains("finding(s)"),
        "stderr should contain summary. stderr: {}",
        stderr
    );
}

#[test]
fn test_enterprise_fixture_via_binary() {
    // Run the enterprise fixture (30 migrations) through the binary to
    // verify it handles a realistic migration history without errors.
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("enterprise").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["sarif"],
        "critical",
    );

    let output = run_lint_in(
        tmp.path(),
        &[
            "--config",
            &config_path.to_string_lossy(),
            "--format",
            "sarif",
        ],
    );

    // The enterprise fixture has critical findings when all files are linted
    // (because all are "changed"), so exit 1 is expected.
    let exit_code = output.status.code().expect("exit code");
    assert!(
        exit_code == 0 || exit_code == 1,
        "Enterprise fixture should exit 0 or 1, not 2. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    // SARIF file should exist
    let sarif_path = output_dir.join("findings.sarif");
    assert!(
        sarif_path.exists(),
        "SARIF file should exist after running enterprise fixture"
    );

    let sarif_content = std::fs::read_to_string(&sarif_path).expect("read SARIF");
    let sarif: serde_json::Value = serde_json::from_str(&sarif_content).expect("parse SARIF");
    assert_eq!(sarif["version"], "2.1.0");
}

#[test]
fn test_go_migrate_fixture_via_binary() {
    // Run the go-migrate fixture through the binary. It includes both .up.sql
    // and .down.sql files; the down files are ignored.
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("go-migrate").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["sarif"],
        "major",
    );

    let output = run_lint_in(
        tmp.path(),
        &[
            "--config",
            &config_path.to_string_lossy(),
            "--format",
            "sarif",
        ],
    );

    let exit_code = output.status.code().expect("exit code");
    assert!(
        exit_code == 0 || exit_code == 1,
        "go-migrate fixture should exit 0 or 1, not 2. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let sarif_path = output_dir.join("findings.sarif");
    assert!(sarif_path.exists(), "SARIF file should exist");
}

#[test]
fn test_multiple_format_outputs() {
    // Verify that passing multiple formats via config produces every report.
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let output_dir = tmp.path().join("output");

    // Config with both sarif and text as default formats
    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["sarif", "text"],
        "critical",
    );

    let changed = comma_join(&changed_migration_files("all-rules"));

    // Do NOT pass --format so the config's default formats are used
    let output = run_lint_in(
        tmp.path(),
        &[
            "--config",
            &config_path.to_string_lossy(),
            "--changed-files",
            &changed,
        ],
    );

    let exit_code = output.status.code().expect("exit code");
    assert!(
        exit_code == 0 || exit_code == 1,
        "Should not exit 2. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    assert!(
        output_dir.join("findings.sarif").exists(),
        "SARIF file should exist"
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("PGM001"),
        "the text report should be on stdout"
    );
}

// ===========================================================================
// Changed-file path matching tests
// ===========================================================================

const INDEX_WITHOUT_CONCURRENTLY_FINDING: &str = "CRITICAL PGM001 db/migrations/V002__index.sql:1\n  \
     CREATE INDEX on existing table 'orders' should use CONCURRENTLY to avoid holding a SHARE \
     lock that blocks writes.\n";

/// A checkout with the services `a` and `b`, whose migration files have the
/// same names and the same content. `V002__index.sql` has a PGM001 finding.
fn monorepo_of_two_services_with_the_same_migration_file_names() -> tempfile::TempDir {
    let repo = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir(repo.path().join(".git")).expect("create .git");
    write_two_services_with_the_same_migration_file_names(repo.path());
    repo
}

/// The services `a` and `b` under `root/services`, without a `.git`.
fn write_two_services_with_the_same_migration_file_names(root: &Path) {
    for service in ["a", "b"] {
        write_orders_migrations_with_an_index_finding(&root.join("services").join(service));
    }
}

/// `db/migrations` under `project`: `V001__orders.sql`, and `V002__index.sql`
/// with a PGM001 finding.
fn write_orders_migrations_with_an_index_finding(project: &Path) {
    let migrations = project.join("db/migrations");
    std::fs::create_dir_all(&migrations).expect("create migrations dir");
    std::fs::write(
        migrations.join("V001__orders.sql"),
        "CREATE TABLE orders (id bigint PRIMARY KEY, customer_id bigint);\n",
    )
    .expect("write migration");
    std::fs::write(
        migrations.join("V002__index.sql"),
        "CREATE INDEX idx_orders_customer ON orders (customer_id);\n",
    )
    .expect("write migration");
}

/// The warning for `changed_file`, at whose path no file is `where_no_file_is`
/// and that ends like service a's index migration.
fn warning_that_the_path_ends_like_the_index_migration(
    changed_file: &str,
    where_no_file_is: &str,
) -> String {
    format!(
        "Warning: changed file '{changed_file}' matches no migration, so it was not linted. \
         No file is at that path{where_no_file_is}. The migration \
         'db/migrations/V002__index.sql' ends the same way. If you meant it, write \
         'db/migrations/V002__index.sql' or its absolute path. A deleted file needs no \
         linting."
    )
}

fn assert_no_file_was_linted_and_the_only_warning_is(output: &Output, warning: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(
        linted_files_summaries(&stderr),
        ["pg-migration-lint: linted 0 of 2 migration file(s)"],
        "stderr: {stderr}"
    );
    assert_eq!(unmatched_changed_file_warnings(output), [warning]);
}

fn canonical(path: &Path) -> String {
    path.canonicalize()
        .expect("canonical path")
        .display()
        .to_string()
}

#[test]
fn a_root_relative_path_behind_a_dot_slash_is_not_linted_and_says_what_to_write() {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    let changed_file = "./services/a/db/migrations/V002__index.sql";

    let output = lint_service_a_of(repo.path(), &["--changed-files", changed_file]);

    assert_no_file_was_linted_and_the_only_warning_is(
        &output,
        &warning_that_the_path_ends_like_the_index_migration(
            changed_file,
            &format!(
                " from the working directory '{}'",
                canonical(&repo.path().join("services/a"))
            ),
        ),
    );
}

#[test]
fn an_absolute_path_of_another_machine_is_not_linted_and_says_what_to_write() {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    let changed_file = "/builds/ci/repo/services/a/db/migrations/V002__index.sql";

    let output = lint_service_a_of(repo.path(), &["--changed-files", changed_file]);

    assert_no_file_was_linted_and_the_only_warning_is(
        &output,
        &warning_that_the_path_ends_like_the_index_migration(changed_file, ""),
    );
}

#[rstest::rstest]
#[case::a_directory_misspelt_above_the_migrations_directory(
    "services/A/db/migrations/V002__index.sql"
)]
#[case::a_bare_file_name("V002__index.sql")]
fn a_path_where_no_file_is_from_either_directory_is_not_linted_and_says_what_to_write(
    #[case] changed_file: &str,
) {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();

    let output = lint_service_a_of(repo.path(), &["--changed-files", changed_file]);

    assert_no_file_was_linted_and_the_only_warning_is(
        &output,
        &warning_that_the_path_ends_like_the_index_migration(
            changed_file,
            &format!(
                " from the working directory '{}' or the repository root '{}'",
                canonical(&repo.path().join("services/a")),
                canonical(repo.path())
            ),
        ),
    );
}

#[test]
fn only_the_first_five_paths_where_no_file_is_get_a_warning_line_and_the_rest_are_counted() {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    let changed_files: Vec<String> = (1..=7)
        .map(|n| format!("services/A{n}/db/migrations/V002__index.sql"))
        .collect();

    let output = lint_service_a_of(repo.path(), &["--changed-files", &changed_files.join(",")]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    let warned: Vec<String> = unmatched_changed_file_warnings(&output)
        .iter()
        .filter_map(|warning| warning.split('\'').nth(1).map(str::to_string))
        .collect();
    assert_eq!(warned, changed_files[..5]);
    let other_warnings: Vec<&str> = stderr
        .lines()
        .filter(|line| line.contains("more changed file(s)"))
        .collect();
    assert_eq!(
        other_warnings,
        ["Warning: 2 more changed file(s) match no migration in the same way and were not linted."]
    );
}

/// A workspace whose checkout, the two services, is in `main` and has no
/// `.git`, as `actions/checkout` with `path: main` leaves it when it
/// downloads the files without git.
fn workspace_with_a_gitless_checkout_in_main() -> tempfile::TempDir {
    let workspace = tempfile::tempdir().expect("tempdir");
    write_two_services_with_the_same_migration_file_names(&workspace.path().join("main"));
    workspace
}

fn lint_in_with_github_workspace(dir: &Path, github_workspace: &Path, args: &[&str]) -> Output {
    Command::new(binary_path())
        .args(args)
        .current_dir(dir)
        .env("GITHUB_WORKSPACE", github_workspace)
        .output()
        .expect("failed to execute pg-migration-lint binary")
}

#[test]
fn a_root_relative_path_under_a_github_workspace_above_the_checkout_is_not_linted_and_names_the_root_it_was_taken_from()
 {
    let workspace = workspace_with_a_gitless_checkout_in_main();
    let service = workspace.path().join("main/services/a");
    let changed_file = "services/a/db/migrations/V002__index.sql";

    let output = lint_in_with_github_workspace(
        &service,
        workspace.path(),
        &["--changed-files", changed_file],
    );

    assert_no_file_was_linted_and_the_only_warning_is(
        &output,
        &warning_that_the_path_ends_like_the_index_migration(
            changed_file,
            &format!(
                " from the working directory '{}' or the repository root '{}'",
                canonical(&service),
                canonical(workspace.path())
            ),
        ),
    );
}

#[test]
fn in_a_tree_without_git_the_github_workspace_is_the_root_that_a_relative_path_is_taken_from() {
    let workspace = tempfile::tempdir().expect("tempdir");
    write_two_services_with_the_same_migration_file_names(workspace.path());

    let output = lint_in_with_github_workspace(
        &workspace.path().join("services/a"),
        workspace.path(),
        &[
            "--changed-files",
            "services/a/db/migrations/V002__index.sql,services/b/db/migrations/V002__index.sql",
        ],
    );

    assert_only_the_index_migration_of_service_a_was_linted(&output);
}

#[test]
fn a_root_relative_path_whose_file_is_only_under_the_working_directory_lints_that_file_without_a_warning()
 {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    let root_migrations = repo.path().join("db/migrations");
    std::fs::create_dir_all(&root_migrations).expect("create migrations dir");
    std::fs::write(root_migrations.join("V001__orders.sql"), "SELECT 1;\n").expect("write file");

    let output = lint_service_a_of(
        repo.path(),
        &["--changed-files", "db/migrations/V002__index.sql"],
    );

    assert_only_the_index_migration_of_service_a_was_linted(&output);
    assert_eq!(
        unmatched_changed_file_warnings(&output),
        Vec::<String>::new()
    );
}

/// Runs the binary in `dir`, which is in a checkout: the nearest `.git` at or
/// above it marks the repository root, whatever the test run's own
/// environment says.
fn run_lint_in_a_checkout(dir: &Path, args: &[&str]) -> Output {
    Command::new(binary_path())
        .args(args)
        .current_dir(dir)
        .env_remove("GITHUB_WORKSPACE")
        .output()
        .expect("failed to execute pg-migration-lint binary")
}

fn lint_service_a_of(repo: &Path, args: &[&str]) -> Output {
    run_lint_in_a_checkout(&repo.join("services/a"), args)
}

fn assert_no_file_of_service_a_was_linted(output: &Output) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(
        linted_files_summaries(&stderr),
        ["pg-migration-lint: linted 0 of 2 migration file(s)"],
        "stderr: {stderr}"
    );
    assert_eq!(
        unmatched_changed_file_warnings(output),
        Vec::<String>::new()
    );
}

fn assert_only_the_index_migration_of_service_a_was_linted(output: &Output) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        INDEX_WITHOUT_CONCURRENTLY_FINDING
    );
    assert_eq!(
        linted_files_summaries(&stderr),
        ["pg-migration-lint: linted 1 of 2 migration file(s)"],
        "stderr: {stderr}"
    );
}

#[rstest::rstest]
#[case::relative_to_the_repository_root("services/b/db/migrations/V002__index.sql")]
#[case::through_the_parent_directory("../b/db/migrations/V002__index.sql")]
fn a_changed_file_of_a_sibling_service_with_the_same_name_lints_no_file_of_this_service(
    #[case] changed_file: &str,
) {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();

    let output = lint_service_a_of(repo.path(), &["--changed-files", changed_file]);

    assert_no_file_of_service_a_was_linted(&output);
}

#[test]
fn an_absolute_changed_file_of_a_sibling_service_lints_no_file_of_this_service() {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    let changed_file = repo.path().join("services/b/db/migrations/V002__index.sql");

    let output = lint_service_a_of(
        repo.path(),
        &["--changed-files", &changed_file.to_string_lossy()],
    );

    assert_no_file_of_service_a_was_linted(&output);
}

#[rstest::rstest]
#[case::relative_to_the_repository_root("services/a/db/migrations/V002__index.sql")]
#[case::relative_to_the_working_directory("db/migrations/V002__index.sql")]
#[case::with_a_leading_dot_slash("./db/migrations/V002__index.sql")]
#[case::through_the_parent_directory("../a/db/./migrations/../migrations/V002__index.sql")]
fn a_changed_file_of_this_service_is_linted_however_its_path_is_written(
    #[case] changed_file: &str,
) {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();

    let output = lint_service_a_of(repo.path(), &["--changed-files", changed_file]);

    assert_only_the_index_migration_of_service_a_was_linted(&output);
}

#[test]
fn an_absolute_changed_file_of_this_service_is_linted() {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    let changed_file = repo.path().join("services/a/db/migrations/V002__index.sql");

    let output = lint_service_a_of(
        repo.path(),
        &["--changed-files", &changed_file.to_string_lossy()],
    );

    assert_only_the_index_migration_of_service_a_was_linted(&output);
}

#[test]
fn a_changed_files_list_of_the_whole_monorepo_lints_only_the_files_of_this_service() {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    let list = repo.path().join("changed.txt");
    std::fs::write(
        &list,
        "README.md\n\
         services/a/db/migrations/V002__index.sql\n\
         services/b/db/migrations/V001__orders.sql\n\
         services/b/db/migrations/V002__index.sql\n",
    )
    .expect("write list");

    let output = lint_service_a_of(
        repo.path(),
        &["--changed-files-from", &list.to_string_lossy()],
    );

    assert_only_the_index_migration_of_service_a_was_linted(&output);
}

#[test]
fn a_changed_files_list_with_carriage_return_line_ends_lints_the_file_it_names() {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    let list = repo.path().join("changed.txt");
    std::fs::write(
        &list,
        "README.md\r\n\
         services/a/db/migrations/V002__index.sql\r\n\
         services/b/db/migrations/V002__index.sql\r\n",
    )
    .expect("write list");

    let output = lint_service_a_of(
        repo.path(),
        &["--changed-files-from", &list.to_string_lossy()],
    );

    assert_only_the_index_migration_of_service_a_was_linted(&output);
}

#[test]
fn a_comma_list_with_a_space_after_each_comma_lints_the_file_it_names() {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();

    let output = lint_service_a_of(
        repo.path(),
        &[
            "--changed-files",
            "README.md, services/a/db/migrations/V002__index.sql, \
             services/b/db/migrations/V002__index.sql",
        ],
    );

    assert_only_the_index_migration_of_service_a_was_linted(&output);
}

#[test]
fn a_changed_file_in_the_wrong_letter_case_is_not_linted_and_warned_about() {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();

    let output = lint_service_a_of(
        repo.path(),
        &[
            "--changed-files",
            "services/a/db/migrations/v002__INDEX.sql",
        ],
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(
        unmatched_changed_file_warnings(&output),
        [
            "Warning: changed file 'services/a/db/migrations/v002__INDEX.sql' is under \
             migrations.paths but is not a loaded migration, so it was not linted. Check the \
             spelling and letter case of its path; only .sql files directly in a \
             migrations.paths directory are loaded. A deleted file needs no linting."
        ]
    );
}

#[test]
fn a_changed_file_that_names_a_file_under_the_working_directory_and_one_under_the_repository_root_lints_what_is_loaded_and_warns()
 {
    let repo = monorepo_of_two_services_with_the_same_migration_file_names();
    let root_migrations = repo.path().join("db/migrations");
    std::fs::create_dir_all(&root_migrations).expect("create migrations dir");
    std::fs::write(root_migrations.join("V002__index.sql"), "SELECT 1;\n").expect("write file");

    let output = lint_service_a_of(
        repo.path(),
        &["--changed-files", "db/migrations/V002__index.sql"],
    );

    assert_only_the_index_migration_of_service_a_was_linted(&output);
    let root = repo.path().canonicalize().expect("canonical root");
    assert_eq!(
        unmatched_changed_file_warnings(&output),
        [format!(
            "Warning: changed file 'db/migrations/V002__index.sql' names two files: \
             '{working_dir_file}' from the working directory and '{root_file}' from the \
             repository root. Each of them that is a loaded migration was linted. To name \
             one, write its absolute path, or start the path with './' for the file under \
             the working directory.",
            working_dir_file = root
                .join("services/a/db/migrations/V002__index.sql")
                .display(),
            root_file = root.join("db/migrations/V002__index.sql").display(),
        )]
    );
}

#[test]
fn a_changed_file_that_is_only_the_end_of_a_migrations_path_is_not_linted_and_says_what_to_write() {
    let checkout = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir(checkout.path().join(".git")).expect("create .git");
    write_temp_config(
        checkout.path(),
        &fixture_path("all-rules")
            .join("migrations")
            .to_string_lossy(),
        "output",
        &["text"],
        "info",
    );
    let changed_file = "all-rules/migrations/V002__violations.sql";
    let migration = fixture_path("all-rules").join("migrations/V002__violations.sql");

    let output = run_lint_in_a_checkout(checkout.path(), &["--changed-files", changed_file]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(
        unmatched_changed_file_warnings(&output),
        [format!(
            "Warning: changed file '{changed_file}' matches no migration, so it was not \
             linted. No file is at that path from the working directory '{checkout}'. The \
             migration '{migration}' ends the same way. If you meant it, write \
             '{migration}'. A deleted file needs no linting.",
            checkout = canonical(checkout.path()),
            migration = migration.display(),
        )]
    );
}

#[test]
fn test_changed_files_bare_filename_does_not_match() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["text"],
        "info",
    );

    let bare_filename = "V002__violations.sql";

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--changed-files",
        bare_filename,
        "--format",
        "text",
    ]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    // The bare filename should NOT match, so no findings should be produced.
    // V002 contains PGM001 -- if it matched, we would see it.
    assert!(
        !stdout.contains("PGM001"),
        "Bare filename should NOT match. Expected no PGM001 finding.\nstdout: {}\nstderr: {}",
        stdout,
        stderr
    );

    // With no matched files, we get 0 findings -> exit 0
    assert_eq!(
        output.status.code(),
        Some(0),
        "Should exit 0 when bare filename does not match any migration unit. stderr: {}",
        stderr
    );

    // Verify that the summary confirms 0 findings
    assert!(
        stderr.contains("0 finding(s)"),
        "Should report 0 findings when no files matched. stderr: {}",
        stderr
    );
}

// ===========================================================================
// Selective mode: empty --changed-files writes report with 0 findings
// ===========================================================================

#[test]
fn test_empty_changed_files_from_writes_empty_report() {
    // Selective mode with an empty --changed-files-from file: nothing is
    // linted, but the report file is still written.
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["sarif"],
        "critical",
    );

    let changed_file = tmp.path().join("changed.txt");
    std::fs::write(&changed_file, "").expect("write empty changed file");

    let output = run_lint_in(
        tmp.path(),
        &[
            "--config",
            &config_path.to_string_lossy(),
            "--changed-files-from",
            &changed_file.to_string_lossy(),
        ],
    );

    assert_eq!(
        output.status.code(),
        Some(0),
        "Empty --changed-files-from should exit 0. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    assert!(
        output_dir.join("findings.sarif").exists(),
        "findings.sarif should be created even with empty --changed-files-from"
    );
}

#[test]
fn test_empty_changed_files_writes_empty_sarif() {
    // When --changed-files is present but empty, selective mode is active:
    // no files are linted, but the output report file is still written.
    // This lets CI always invoke the tool and guarantees the report file exists.
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let output_dir = tmp.path().join("output");

    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["sarif"],
        "critical",
    );

    let output = run_lint_in(
        tmp.path(),
        &[
            "--config",
            &config_path.to_string_lossy(),
            "--changed-files",
            "",
        ],
    );

    assert_eq!(
        output.status.code(),
        Some(0),
        "Empty --changed-files should exit 0. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let sarif_path = output_dir.join("findings.sarif");
    assert!(
        sarif_path.exists(),
        "SARIF file should be created even with empty --changed-files"
    );

    let content = std::fs::read_to_string(&sarif_path).expect("read findings.sarif");
    let parsed: serde_json::Value = serde_json::from_str(&content).expect("parse SARIF JSON");

    assert_eq!(parsed["version"], "2.1.0");
    let results = parsed["runs"][0]["results"]
        .as_array()
        .expect("results array");
    assert!(
        results.is_empty(),
        "Empty --changed-files should produce 0 SARIF results, got {}",
        results.len()
    );
}

// ===========================================================================
// strip_prefix: finding paths get prefix stripped in reports
// ===========================================================================

#[test]
fn test_strip_prefix_in_sarif_output() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let output_dir = tmp.path().join("output");

    let prefix_to_strip = format!(
        "{}/",
        fixture_path("all-rules")
            .parent()
            .expect("parent")
            .to_string_lossy()
    );

    let config_content = format!(
        r#"[migrations]
paths = ["{}"]
strategy = "filename_lexicographic"

[output]
formats = ["sarif"]
dir = "{}"
strip_prefix = "{}"

[cli]
fail_on = "info"
"#,
        migrations_dir.to_string_lossy(),
        output_dir.to_string_lossy(),
        prefix_to_strip,
    );

    let config_path = tmp.path().join("pg-migration-lint.toml");
    std::fs::write(&config_path, config_content).expect("write config");

    let changed = comma_join(&changed_migration_files("all-rules"));

    let output = run_lint_in(
        tmp.path(),
        &[
            "--config",
            &config_path.to_string_lossy(),
            "--changed-files",
            &changed,
        ],
    );

    assert_eq!(
        output.status.code(),
        Some(1),
        "Should find violations. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let sarif_path = output_dir.join("findings.sarif");
    let content = std::fs::read_to_string(&sarif_path).expect("read findings.sarif");
    let parsed: serde_json::Value = serde_json::from_str(&content).expect("parse SARIF JSON");

    let results = parsed["runs"][0]["results"]
        .as_array()
        .expect("results array");
    assert!(!results.is_empty(), "Should have findings");

    for result in results {
        let uri = result["locations"][0]["physicalLocation"]["artifactLocation"]["uri"]
            .as_str()
            .expect("uri");
        assert!(
            uri.starts_with("all-rules/migrations/"),
            "Expected stripped SARIF uri starting with 'all-rules/migrations/', got: {}",
            uri
        );
    }
}

fn write_repo_with_an_awkwardly_named_migration(root: &Path, strip_prefix_line: &str) {
    let migrations = root.join("db").join("my migrations");
    std::fs::create_dir_all(&migrations).expect("create migrations dir");
    std::fs::write(
        migrations.join("001 no#pk.sql"),
        "CREATE TABLE nopk (a int);\n",
    )
    .expect("write migration");
    std::fs::write(
        root.join("pg-migration-lint.toml"),
        format!(
            "[migrations]\npaths = [\"db/my migrations\"]\n\n[output]\nformats = [\"sarif\", \"text\"]\ndir = \"out\"\n{strip_prefix_line}\n"
        ),
    )
    .expect("write config");
}

fn sarif_uris(root: &Path) -> Vec<String> {
    let content = std::fs::read_to_string(root.join("out/findings.sarif")).expect("read sarif");
    let parsed: serde_json::Value = serde_json::from_str(&content).expect("parse sarif");
    parsed["runs"][0]["results"]
        .as_array()
        .expect("results")
        .iter()
        .map(|result| {
            result["locations"][0]["physicalLocation"]["artifactLocation"]["uri"]
                .as_str()
                .expect("uri")
                .to_string()
        })
        .collect()
}

fn text_report_paths(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with(' '))
        .map(|heading| {
            let location = heading.splitn(3, ' ').nth(2).expect("location");
            let (path, _line) = location.rsplit_once(':').expect("path:line");
            path.to_string()
        })
        .collect()
}

#[test]
fn a_name_an_index_had_only_within_one_alter_table_is_free_again_in_the_next_migration() {
    let project = tempfile::tempdir().expect("tempdir");
    let migrations = project.path().join("db/migrations");
    std::fs::create_dir_all(&migrations).expect("create migrations dir");
    std::fs::write(
        migrations.join("V001__key_created_and_renamed_then_dropped.sql"),
        "CREATE TABLE t (a int, z int);\n\
         CREATE TABLE u (a int, b int);\n\
         CREATE TABLE u_pkey (a int);\n\
         ALTER TABLE t ADD CONSTRAINT u_pkey1 UNIQUE (z), \
         ADD CONSTRAINT y UNIQUE USING INDEX u_pkey1;\n\
         DROP TABLE t;\n",
    )
    .expect("write migration");
    std::fs::write(
        migrations.join("V002__primary_key_and_its_duplicate.sql"),
        "ALTER TABLE u ADD PRIMARY KEY (a);\nCREATE INDEX probe ON u (a);\n",
    )
    .expect("write migration");

    let output = run_lint_in(project.path(), &["--fail-on", "none"]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    let duplicates: Vec<&str> = stdout
        .lines()
        .filter(|line| line.contains("duplicate of index"))
        .collect();
    assert_eq!(
        duplicates,
        ["  Index 'probe' on 'u' (a) is an exact duplicate of index 'u_pkey1'."]
    );
    assert!(!stderr.contains("internal error"), "stderr: {stderr}");
}

#[test]
fn default_config_lookup_reports_paths_without_a_leading_dot_slash() {
    let tmp = tempfile::tempdir().expect("tempdir");
    write_repo_with_an_awkwardly_named_migration(tmp.path(), "");

    let output = run_lint_in(tmp.path(), &["--fail-on", "none"]);

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        text_report_paths(&output),
        ["db/my migrations/001 no#pk.sql"]
    );
    assert_eq!(
        sarif_uris(tmp.path()),
        ["db/my%20migrations/001%20no%23pk.sql"]
    );
}

#[test]
fn strip_prefix_applies_with_the_default_config_lookup() {
    let tmp = tempfile::tempdir().expect("tempdir");
    write_repo_with_an_awkwardly_named_migration(tmp.path(), "strip_prefix = \"db/\"");

    let output = run_lint_in(tmp.path(), &["--fail-on", "none"]);

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(text_report_paths(&output), ["my migrations/001 no#pk.sql"]);
    assert_eq!(
        sarif_uris(tmp.path()),
        ["my%20migrations/001%20no%23pk.sql"]
    );
}

#[test]
fn an_absolute_config_path_reports_paths_relative_to_the_working_directory() {
    let tmp = tempfile::tempdir().expect("tempdir");
    write_repo_with_an_awkwardly_named_migration(tmp.path(), "");
    let config = tmp.path().join("pg-migration-lint.toml");

    let output = run_lint_in(
        tmp.path(),
        &["--config", &config.to_string_lossy(), "--fail-on", "none"],
    );

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        text_report_paths(&output),
        ["db/my migrations/001 no#pk.sql"]
    );
    assert_eq!(
        sarif_uris(tmp.path()),
        ["db/my%20migrations/001%20no%23pk.sql"]
    );
}

fn write_repo_with_its_config_in_a_subdirectory(root: &Path, strip_prefix_line: &str) -> PathBuf {
    let migrations = root.join("db").join("migrations");
    std::fs::create_dir_all(&migrations).expect("create migrations dir");
    std::fs::write(
        migrations.join("001_nopk.sql"),
        "CREATE TABLE nopk (a int);\n",
    )
    .expect("write migration");
    let config = root.join("ci").join("cfg.toml");
    std::fs::create_dir_all(root.join("ci")).expect("create config dir");
    std::fs::write(
        &config,
        format!(
            "[migrations]\npaths = [\"../db/migrations\"]\n\n[output]\nformats = [\"sarif\", \"text\"]\ndir = \"../out\"\n{strip_prefix_line}\n"
        ),
    )
    .expect("write config");
    config
}

#[test]
fn a_config_in_a_subdirectory_with_parent_dir_paths_reports_paths_relative_to_the_working_directory()
 {
    let tmp = tempfile::tempdir().expect("tempdir");
    let absolute_config = write_repo_with_its_config_in_a_subdirectory(tmp.path(), "");

    for config in ["ci/cfg.toml", &absolute_config.to_string_lossy()] {
        let output = run_lint_in(tmp.path(), &["--config", config, "--fail-on", "none"]);

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(
            text_report_paths(&output),
            ["db/migrations/001_nopk.sql"],
            "--config {config}"
        );
        assert_eq!(
            sarif_uris(tmp.path()),
            ["db/migrations/001_nopk.sql"],
            "--config {config}"
        );
    }
}

#[test]
fn strip_prefix_applies_with_a_config_in_a_subdirectory_with_parent_dir_paths() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let absolute_config =
        write_repo_with_its_config_in_a_subdirectory(tmp.path(), "strip_prefix = \"db\"");

    for config in ["ci/cfg.toml", &absolute_config.to_string_lossy()] {
        let output = run_lint_in(tmp.path(), &["--config", config, "--fail-on", "none"]);

        assert_eq!(output.status.code(), Some(0), "{output:?}");
        assert_eq!(
            text_report_paths(&output),
            ["migrations/001_nopk.sql"],
            "--config {config}"
        );
        assert_eq!(
            sarif_uris(tmp.path()),
            ["migrations/001_nopk.sql"],
            "--config {config}"
        );
    }
}

#[test]
fn a_migration_directory_above_the_working_directory_keeps_its_leading_parent_dir_components() {
    let tmp = tempfile::tempdir().expect("tempdir");
    write_repo_with_its_config_in_a_subdirectory(tmp.path(), "");
    let working_dir = tmp.path().join("elsewhere");
    std::fs::create_dir_all(&working_dir).expect("create working dir");

    let output = run_lint_in(
        &working_dir,
        &[
            "--config",
            "../ci/cfg.toml",
            "--fail-on",
            "none",
            "--format",
            "text",
        ],
    );

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        text_report_paths(&output),
        ["../db/migrations/001_nopk.sql"]
    );
}

// ===========================================================================
// Config path resolution: config in a different directory
// ===========================================================================

#[test]
fn test_config_paths_resolve_relative_to_config_dir() {
    // Place config in a subdirectory with relative paths to migrations and output.
    // Run the binary from a different CWD. Paths should resolve relative to the config dir.
    let tmp = tempfile::tempdir().expect("tempdir");
    let config_dir = tmp.path().join("project");
    std::fs::create_dir_all(&config_dir).expect("create config dir");

    // Create a migrations dir under the config dir
    let migrations_dir = config_dir.join("db/migrations");
    std::fs::create_dir_all(&migrations_dir).expect("create migrations dir");

    // Copy a clean migration into it
    std::fs::write(
        migrations_dir.join("V001__init.sql"),
        "CREATE TABLE test_table (id bigint PRIMARY KEY);\n",
    )
    .expect("write migration");

    // Write config with relative paths (relative to config dir)
    let config_content = r#"[migrations]
paths = ["db/migrations"]
strategy = "filename_lexicographic"

[output]
formats = ["sarif"]
dir = "build/output"

[cli]
fail_on = "critical"
"#;
    let config_path = config_dir.join("pg-migration-lint.toml");
    std::fs::write(&config_path, config_content).expect("write config");

    // Run from a DIFFERENT directory (tmp root, not config_dir)
    let output = Command::new(binary_path())
        .current_dir(tmp.path())
        .args([
            "--config",
            &config_path.to_string_lossy(),
            "--format",
            "sarif",
        ])
        .output()
        .expect("execute binary");

    let stderr = String::from_utf8_lossy(&output.stderr);

    assert_eq!(
        output.status.code(),
        Some(0),
        "Config-relative paths should resolve correctly. stderr: {}",
        stderr
    );

    // Output dir should be under config_dir, not under CWD
    let expected_output = config_dir.join("build/output/findings.sarif");
    assert!(
        expected_output.exists(),
        "Output should be written relative to config dir at {}. stderr: {}",
        expected_output.display(),
        stderr
    );
}

/// Lints the `repeated-findings` fixture's changed files with PGM401 enabled,
/// writing a SARIF report to `<tmp>/output`. `extra_output_toml`
/// is added to the config's `[output]` section.
fn lint_repeated_findings(tmp: &Path, extra_output_toml: &str, fail_on: &str) -> Output {
    let migrations_dir = fixture_path("repeated-findings").join("migrations");
    let config_path = tmp.join("pg-migration-lint.toml");
    std::fs::write(
        &config_path,
        format!(
            "[migrations]\npaths = [\"{}\"]\n\n\
             [output]\nformats = [\"sarif\"]\ndir = \"{}\"\n{extra_output_toml}\n\n\
             [cli]\nfail_on = \"{fail_on}\"\n\n\
             [rules]\nenabled = [\"PGM401\"]\n",
            migrations_dir.to_string_lossy(),
            tmp.join("output").to_string_lossy(),
        ),
    )
    .expect("write config");

    run_lint_in(
        tmp,
        &[
            "--config",
            &config_path.to_string_lossy(),
            "--changed-files",
            &comma_join(&changed_migration_files("repeated-findings")),
        ],
    )
}

fn read_json_report(tmp: &Path, filename: &str) -> serde_json::Value {
    let content = std::fs::read_to_string(tmp.join("output").join(filename)).expect("read report");
    serde_json::from_str(&content).expect("parse report")
}

#[test]
fn test_repeated_findings_are_grouped_by_default() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output = lint_repeated_findings(tmp.path(), "", "none");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert!(
        stderr.contains("pg-migration-lint: 7 finding(s)"),
        "20 PGM201 and 20 PGM401 in V002 make 2 groups; in V003 5 PGM201 make 1 group \
         and 4 PGM401 stay below the threshold. stderr: {stderr}"
    );

    let sarif = read_json_report(tmp.path(), "findings.sarif");
    let results = sarif["runs"][0]["results"]
        .as_array()
        .expect("results array");
    let location_counts: Vec<(&str, usize)> = results
        .iter()
        .map(|r| {
            (
                r["ruleId"].as_str().expect("ruleId"),
                r["locations"].as_array().expect("locations").len(),
            )
        })
        .collect();
    assert_eq!(
        location_counts,
        vec![
            ("PGM201", 20),
            ("PGM401", 20),
            ("PGM201", 5),
            ("PGM401", 1),
            ("PGM401", 1),
            ("PGM401", 1),
            ("PGM401", 1),
        ]
    );
}

#[test]
fn test_group_threshold_zero_reports_every_statement() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output = lint_repeated_findings(tmp.path(), "group_threshold = 0", "none");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("pg-migration-lint: 49 finding(s)"),
        "stderr: {stderr}"
    );
    let sarif = read_json_report(tmp.path(), "findings.sarif");
    let results = sarif["runs"][0]["results"]
        .as_array()
        .expect("results array");
    assert_eq!(results.len(), 49);
    assert!(
        results
            .iter()
            .all(|r| r["locations"].as_array().map(Vec::len) == Some(1))
    );
}

#[test]
fn test_group_threshold_is_configurable() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output = lint_repeated_findings(tmp.path(), "group_threshold = 4", "none");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("pg-migration-lint: 4 finding(s)"),
        "with a threshold of 4 the 4 PGM401 findings in V003 group too. stderr: {stderr}"
    );
}

#[test]
fn test_grouped_finding_keeps_its_severity_for_fail_on() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let output = lint_repeated_findings(tmp.path(), "", "minor");

    assert_eq!(
        output.status.code(),
        Some(1),
        "the MINOR groups meet --fail-on minor. stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn index_duplicating_many_others_shows_their_total_in_the_grouped_text_and_sarif_finding() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations = tmp.path().join("migrations");
    std::fs::create_dir(&migrations).expect("create migrations dir");
    std::fs::write(
        migrations.join("V001__orders.sql"),
        format!(
            "CREATE TABLE orders (id bigint PRIMARY KEY, email text);\n{}",
            "CREATE INDEX ON orders (email);\n".repeat(300)
        ),
    )
    .expect("write history");
    let changed = migrations.join("V002__index_orders_email.sql");
    std::fs::write(
        &changed,
        "CREATE INDEX CONCURRENTLY idx_orders_email ON orders (email);\n",
    )
    .expect("write changed migration");
    let config = write_temp_config(
        tmp.path(),
        &migrations.to_string_lossy(),
        &tmp.path().join("output").to_string_lossy(),
        &["text", "sarif"],
        "none",
    );

    let output = run_lint_in(
        tmp.path(),
        &[
            "--config",
            &config.to_string_lossy(),
            "--changed-files",
            &changed.to_string_lossy(),
        ],
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    let total_of_overlapping_indexes = "Index 'idx_orders_email' on 'orders' (email) duplicates, \
         is redundant with or makes redundant 300 other indexes on the table. Only the first 10 \
         are named, in findings of their own.";
    let stdout = String::from_utf8_lossy(&output.stdout);
    let pgm508_text: Vec<&str> = stdout
        .lines()
        .skip_while(|line| !line.starts_with("MINOR PGM508 "))
        .skip(1)
        .take(2)
        .collect();
    assert_eq!(
        pgm508_text,
        [
            format!("  {total_of_overlapping_indexes}").as_str(),
            "  Also 10 more findings at this line.",
        ],
        "stdout: {stdout}"
    );

    let sarif = read_json_report(tmp.path(), "findings.sarif");
    let pgm508_results: Vec<&serde_json::Value> = sarif["runs"][0]["results"]
        .as_array()
        .expect("results array")
        .iter()
        .filter(|result| result["ruleId"] == "PGM508")
        .collect();
    assert_eq!(pgm508_results.len(), 1, "{pgm508_results:#?}");
    assert_eq!(
        pgm508_results[0]["message"]["text"],
        format!("{total_of_overlapping_indexes} Also 10 more findings at this line.")
    );
}

fn report_bytes_for_one_file_adding_a_partition_to_each_of(parent_count: usize) -> usize {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations = tmp.path().join("migrations");
    std::fs::create_dir(&migrations).expect("create migrations dir");
    let parents: String = (1..=parent_count)
        .map(|n| format!("CREATE TABLE parent_{n} (id bigint) PARTITION BY RANGE (id);\n"))
        .collect();
    std::fs::write(migrations.join("V001__parents.sql"), parents).expect("write history");
    let partitions: String = (1..=parent_count)
        .map(|n| {
            format!(
                "CREATE TABLE parent_{n}_low PARTITION OF parent_{n} FOR VALUES FROM (0) TO (10);\n"
            )
        })
        .collect();
    let changed = migrations.join("V002__partitions.sql");
    std::fs::write(&changed, partitions).expect("write changed migration");
    let config = write_temp_config(
        tmp.path(),
        &migrations.to_string_lossy(),
        &tmp.path().join("output").to_string_lossy(),
        &["text", "sarif"],
        "none",
    );

    let output = run_lint_in(
        tmp.path(),
        &[
            "--config",
            &config.to_string_lossy(),
            "--changed-files",
            &changed.to_string_lossy(),
        ],
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let named_and_counted = format!(
        "takes ACCESS EXCLUSIVE on {parent_count} partitioned parents ('parent_1', 'parent_2', \
         'parent_3', 'parent_4', 'parent_5', 'parent_6', 'parent_7', 'parent_8', 'parent_9', \
         'parent_10', and {} more)",
        parent_count - 10
    );
    assert!(stdout.contains(&named_and_counted), "stdout: {stdout}");
    let sarif = std::fs::read(tmp.path().join("output").join("findings.sarif")).expect("report");
    output.stdout.len() + sarif.len()
}

#[test]
fn report_of_one_file_locking_many_parents_grows_in_proportion_to_the_file() {
    let bytes_for_200_parents = report_bytes_for_one_file_adding_a_partition_to_each_of(200);
    let bytes_for_400_parents = report_bytes_for_one_file_adding_a_partition_to_each_of(400);

    assert!(
        bytes_for_400_parents < bytes_for_200_parents * 5 / 2,
        "twice the statements made the report {bytes_for_400_parents} bytes, up from \
         {bytes_for_200_parents}: more than in proportion"
    );
}

fn stderr_of_linting_paired_downs(changed_file_names: Option<&[&str]>) -> String {
    let output = lint_paired_downs(changed_file_names, "none");

    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    stderr
}

fn lint_paired_downs(changed_file_names: Option<&[&str]>, fail_on: &str) -> Output {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("paired-downs").join("migrations");
    let output_dir = tmp.path().join("output");
    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &output_dir.to_string_lossy(),
        &["text"],
        fail_on,
    );
    let config_arg = config_path.to_string_lossy().to_string();
    let mut args = vec!["--config", config_arg.as_str()];
    let changed_files = changed_file_names.map(|names| {
        let files: Vec<PathBuf> = names.iter().map(|name| migrations_dir.join(name)).collect();
        comma_join(&files)
    });
    if let Some(changed_files) = &changed_files {
        args.extend(["--changed-files", changed_files.as_str()]);
    }

    run_lint(&args)
}

#[test]
fn linting_every_file_says_all_migration_files_were_linted() {
    let stderr = stderr_of_linting_paired_downs(None);

    assert_eq!(
        linted_files_summaries(&stderr),
        ["pg-migration-lint: linted 3 of 3 migration file(s)"],
        "stderr: {stderr}"
    );
}

#[test]
fn linting_changed_files_says_how_many_of_the_loaded_files_were_linted() {
    let stderr = stderr_of_linting_paired_downs(Some(&["000002_index_users_email.up.sql"]));

    assert_eq!(
        linted_files_summaries(&stderr),
        ["pg-migration-lint: linted 1 of 3 migration file(s)"],
        "stderr: {stderr}"
    );
}

#[test]
fn a_changed_list_that_names_no_migration_says_no_file_was_linted() {
    let stderr = stderr_of_linting_paired_downs(Some(&["000009_not_there.sql"]));

    assert_eq!(
        linted_files_summaries(&stderr),
        ["pg-migration-lint: linted 0 of 3 migration file(s)"],
        "stderr: {stderr}"
    );
}

fn unmatched_changed_file_warnings(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stderr)
        .lines()
        .filter(|line| line.starts_with("Warning: changed file"))
        .map(str::to_string)
        .collect()
}

#[test]
fn a_changed_sql_file_under_the_migrations_path_that_matches_no_migration_warns_once_and_exits_0() {
    let output = lint_paired_downs(
        Some(&[
            "000002_index_users_emial.up.sql",
            "./000002_index_users_emial.up.sql",
        ]),
        "info",
    );

    let unmatched = fixture_path("paired-downs").join("migrations/000002_index_users_emial.up.sql");
    assert_eq!(
        unmatched_changed_file_warnings(&output),
        [format!(
            "Warning: changed file '{}' is under migrations.paths but is not a loaded \
             migration, so it was not linted. Check the spelling and letter case of its path; \
             only .sql files directly in a migrations.paths directory are loaded. \
             A deleted file needs no linting.",
            unmatched.display()
        )]
    );
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        linted_files_summaries(&String::from_utf8_lossy(&output.stderr)),
        ["pg-migration-lint: linted 0 of 3 migration file(s)"]
    );
}

#[rstest::rstest]
#[case::down_migration("000001_create_users.down.sql")]
#[case::linted_migration("000002_index_users_email.up.sql")]
fn a_changed_file_that_is_no_unmatched_migration_gets_no_warning(#[case] changed_file: &str) {
    let output = lint_paired_downs(Some(&[changed_file]), "none");

    assert_eq!(unmatched_changed_file_warnings(&output), [] as [&str; 0]);
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn the_linted_files_summary_comes_before_the_count_of_findings() {
    let stderr = stderr_of_linting_paired_downs(None);

    let lines: Vec<&str> = stderr.lines().collect();
    let linted_files_summary = lines
        .iter()
        .position(|line| line.contains("migration file(s)"));
    let count_of_findings = lines.iter().position(|line| line.contains("finding(s)"));

    assert!(
        linted_files_summary.is_some() && linted_files_summary < count_of_findings,
        "stderr: {stderr}"
    );
}

#[test]
fn the_linted_files_summary_is_not_written_to_stdout() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = fixture_path("all-rules").join("migrations");
    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &tmp.path().join("output").to_string_lossy(),
        &["text"],
        "none",
    );

    let output = run_lint(&["--config", &config_path.to_string_lossy()]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("PGM109"), "stdout: {stdout}");
    assert!(!stdout.contains("migration file(s)"), "stdout: {stdout}");
}

#[test]
fn changed_downs_that_drop_a_table_and_an_index_exit_0_without_a_finding() {
    let output = lint_paired_downs(
        Some(&[
            "000001_create_users.down.sql",
            "000002_index_users_email.down.sql",
        ]),
        "info",
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert!(!stdout.contains("PGM"), "stdout: {stdout}");
    assert!(!stderr.contains("Warning"), "stderr: {stderr}");
    assert_eq!(
        linted_files_summaries(&stderr),
        ["pg-migration-lint: linted 0 of 3 migration file(s)"],
        "stderr: {stderr}"
    );
}

#[test]
fn a_changed_forward_migration_whose_name_ends_in_underscore_down_is_linted_and_fails() {
    let output = lint_paired_downs(Some(&["000003_scale_down.sql"]), "critical");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stdout: {stdout}");
    assert!(
        stdout.contains("PGM008") && stdout.contains("000003_scale_down.sql"),
        "stdout: {stdout}"
    );
    assert_eq!(
        linted_files_summaries(&stderr),
        ["pg-migration-lint: linted 1 of 3 migration file(s)"],
        "stderr: {stderr}"
    );
}

#[test]
fn a_migration_after_an_unchanged_underscore_down_file_sees_the_schema_it_leaves() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations = tmp.path().join("migrations");
    std::fs::create_dir_all(&migrations).expect("create migrations dir");
    for (file_name, sql) in [
        (
            "V001__create_users_and_accounts.sql",
            "CREATE TABLE users (id bigint PRIMARY KEY, email text);\n\
             CREATE TABLE accounts (id bigint PRIMARY KEY, email text);\n",
        ),
        ("V002__wind_down.sql", "DROP TABLE users;\n"),
        (
            "V003__index_users_and_accounts.sql",
            "CREATE INDEX idx_users_email ON users (email);\n\
             CREATE INDEX idx_accounts_email ON accounts (email);\n",
        ),
    ] {
        std::fs::write(migrations.join(file_name), sql).expect("write migration");
    }
    let config_path = write_temp_config(
        tmp.path(),
        &migrations.to_string_lossy(),
        &tmp.path().join("out").to_string_lossy(),
        &["text"],
        "none",
    );
    let changed = migrations.join("V003__index_users_and_accounts.sql");

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--changed-files",
        &changed.to_string_lossy(),
    ]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(
        severity_rule_and_line_of_each_text_finding(&output),
        ["CRITICAL PGM001 line 2"],
        "users was dropped by V002__wind_down.sql, so only the index on accounts is on an \
         existing table"
    );
}

#[test]
fn a_migration_after_a_changed_down_that_drops_its_table_still_sees_the_table() {
    let output = lint_paired_downs(
        Some(&[
            "000001_create_users.down.sql",
            "000002_index_users_email.up.sql",
        ]),
        "critical",
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(1), "stdout: {stdout}");
    assert!(stdout.contains("PGM001"), "stdout: {stdout}");
    assert!(!stdout.contains(".down.sql"), "stdout: {stdout}");
}

/// The `RULE file:line` of each finding the binary reports, in text format,
/// when `changed_file` is the changed file of a repository whose
/// `V001__create_accounts.sql` starts with a UTF-8 byte order mark and whose
/// `V002__index_accounts_email.sql` indexes the table it creates.
fn findings_with_a_byte_order_mark_in_the_first_migration(changed_file: &str) -> Vec<String> {
    let tmp = tempfile::tempdir().expect("tempdir");
    let migrations_dir = tmp.path().join("migrations");
    std::fs::create_dir(&migrations_dir).expect("create migrations dir");
    std::fs::write(
        migrations_dir.join("V001__create_accounts.sql"),
        "\u{feff}CREATE TABLE accounts (id bigint, email text);\n",
    )
    .expect("write V001");
    std::fs::write(
        migrations_dir.join("V002__index_accounts_email.sql"),
        "CREATE INDEX idx_accounts_email ON accounts (email);\n",
    )
    .expect("write V002");
    let config_path = write_temp_config(
        tmp.path(),
        &migrations_dir.to_string_lossy(),
        &tmp.path().join("output").to_string_lossy(),
        &["text"],
        "info",
    );

    let output = run_lint(&[
        "--config",
        &config_path.to_string_lossy(),
        "--changed-files",
        &migrations_dir.join(changed_file).to_string_lossy(),
        "--format",
        "text",
    ]);

    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.starts_with(char::is_whitespace))
        .filter_map(|line| {
            let mut words = line.split_whitespace().skip(1);
            let rule = words.next()?;
            let location = Path::new(words.next()?).file_name()?.to_string_lossy();
            Some(format!("{rule} {location}"))
        })
        .collect()
}

#[test]
fn migration_starting_with_a_byte_order_mark_is_linted() {
    assert_eq!(
        findings_with_a_byte_order_mark_in_the_first_migration("V001__create_accounts.sql"),
        ["PGM502 V001__create_accounts.sql:1"]
    );
}

#[test]
fn migration_starting_with_a_byte_order_mark_is_replayed_for_later_migrations() {
    assert_eq!(
        findings_with_a_byte_order_mark_in_the_first_migration("V002__index_accounts_email.sql"),
        ["PGM001 V002__index_accounts_email.sql:1"]
    );
}

/// One entry of a bridge's output: a changeset of `file`, which is named
/// relative to the directory of the master changelog.
#[cfg(unix)]
fn bridge_changeset(id: &str, file: &str, line: usize, sql: &str) -> serde_json::Value {
    serde_json::json!({
        "changeset_id": id,
        "sql": sql,
        "xml_file": file,
        "xml_line": line,
        "run_in_transaction": true,
    })
}

/// Makes `program` in the `bin/` of `project` a link to `stand_in`, a script
/// of `tests/fixtures/liquibase-bin`.
///
/// No test writes or copies a program it then starts: while one test has
/// such a file open for writing, a child another test starts inherits the
/// descriptor until its own `exec`, and starting the program fails with
/// "Text file busy" until then. A link opens no file for writing.
#[cfg(unix)]
fn link_program_to_stand_in(project: &Path, program: &str, stand_in: &str) {
    let bin = project.join("bin");
    std::fs::create_dir_all(&bin).expect("create the PATH directory");
    std::os::unix::fs::symlink(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/liquibase-bin")
            .join(stand_in),
        bin.join(program),
    )
    .expect("link the program to its stand-in");
}

/// A project whose `changelog.xml` holds no changeset and whose `java`, in
/// `bin/`, stands in for the bridge: it answers the protocol probe and
/// prints `changesets` for the changelog.
#[cfg(unix)]
fn project_whose_bridge_prints(changesets: &[serde_json::Value]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().expect("tempdir");
    std::fs::write(tmp.path().join("changelog.xml"), "<databaseChangeLog/>\n")
        .expect("write changelog");
    std::fs::write(tmp.path().join("liquibase-bridge.jar"), "").expect("write JAR");
    std::fs::write(
        tmp.path().join("changesets.json"),
        serde_json::Value::from(changesets.to_vec()).to_string(),
    )
    .expect("write bridge output");
    link_program_to_stand_in(
        tmp.path(),
        "java",
        "bridge-prints-the-changesets-of-its-project.sh",
    );
    std::fs::write(
        tmp.path().join("pg-migration-lint.toml"),
        "[migrations]\npaths = [\"changelog.xml\"]\nstrategy = \"liquibase\"\n\n\
         [liquibase]\nbridge_jar_path = \"liquibase-bridge.jar\"\n",
    )
    .expect("write config");
    tmp
}

/// `PATH` with the `bin/` of `project` before everything else.
#[cfg(unix)]
fn path_with_the_programs_of(project: &Path) -> std::ffi::OsString {
    std::env::join_paths(
        std::iter::once(project.join("bin")).chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        )),
    )
    .expect("join PATH")
}

/// Lint `project` with its config file and its `bin/` first on `PATH`.
#[cfg(unix)]
fn lint_project_with_its_programs(project: &Path, args: &[&str]) -> Output {
    output_in_an_empty_directory(
        Command::new(binary_path())
            .arg("--config")
            .arg(project.join("pg-migration-lint.toml"))
            .args(args)
            .env("PATH", path_with_the_programs_of(project))
            .env_remove(BRIDGE_JAR_ENV),
    )
}

#[cfg(unix)]
fn run_with_a_token_and_a_region_in_the_environment(project: &Path, args: &[&str]) -> Output {
    Command::new(binary_path())
        .args(args)
        .current_dir(project)
        .env("PATH", path_with_the_programs_of(project))
        .env("PGML_TEST_DEPLOY_TOKEN", "value-of-the-deploy-token")
        .env("LIQUIBASE_COMMAND_PASSWORD", "value-of-the-password")
        .env("PGML_TEST_REGION", "north")
        .output()
        .expect("failed to execute pg-migration-lint binary")
}

#[cfg(unix)]
fn variables_java_was_started_with(project: &Path, record: &str) -> Vec<String> {
    std::fs::read_to_string(project.join("started-with").join(record))
        .unwrap_or_else(|error| panic!("no program was started for {record}: {error}"))
        .lines()
        .map(str::to_string)
        .collect()
}

#[cfg(unix)]
fn project_whose_java_records_its_environment(pass_env: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().expect("tempdir");
    std::fs::write(tmp.path().join("changelog.xml"), "<databaseChangeLog/>\n")
        .expect("write changelog");
    std::fs::write(tmp.path().join("liquibase-bridge.jar"), "").expect("write JAR");
    std::fs::create_dir(tmp.path().join("started-with")).expect("create the record directory");
    link_program_to_stand_in(
        tmp.path(),
        "java",
        "bridge-records-the-variables-it-is-started-with.sh",
    );
    std::fs::write(
        tmp.path().join("pg-migration-lint.toml"),
        format!(
            "[migrations]\npaths = [\"changelog.xml\"]\nstrategy = \"liquibase\"\n\n\
             [liquibase]\nstrategy = \"bridge\"\nbridge_jar_path = \"liquibase-bridge.jar\"\n\
             {pass_env}"
        ),
    )
    .expect("write config");
    tmp
}

#[cfg(unix)]
#[rstest::rstest]
#[case::asked_for_its_protocol("protocol")]
#[case::given_the_changelog("changelog")]
fn java_of_the_bridge_is_started_without_the_variables_pass_env_does_not_list(
    #[case] record: &str,
) {
    let project = project_whose_java_records_its_environment("pass_env = [\"PGML_TEST_REGION\"]\n");

    let output = run_with_a_token_and_a_region_in_the_environment(project.path(), &[]);

    let variables = variables_java_was_started_with(project.path(), record);
    assert!(
        !variables.contains(&"PGML_TEST_DEPLOY_TOKEN".to_string())
            && !variables.contains(&"LIQUIBASE_COMMAND_PASSWORD".to_string()),
        "{variables:?} {output:?}"
    );
    assert!(
        variables.contains(&"PGML_TEST_REGION".to_string())
            && variables.contains(&"PATH".to_string()),
        "{variables:?} {output:?}"
    );
}

/// Puts a `liquibase` in the `bin/` of `project` that leaves
/// `liquibase-was-started` in the project when it is started.
#[cfg(unix)]
fn add_a_liquibase_that_records_its_start(project: &Path) {
    link_program_to_stand_in(project, "liquibase", "liquibase-records-its-start.sh");
}

#[cfg(unix)]
#[test]
fn lint_of_a_liquibase_project_does_not_start_the_liquibase_on_path() {
    let project = project_whose_java_records_its_environment("");
    add_a_liquibase_that_records_its_start(project.path());

    let output = run_with_a_token_and_a_region_in_the_environment(project.path(), &[]);

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(
        project.path().join("started-with/changelog").exists(),
        "the bridge was not given the changelog: {output:?}"
    );
    assert!(
        !project.path().join("liquibase-was-started").exists(),
        "{output:?}"
    );
}

#[cfg(unix)]
#[test]
fn validate_config_of_a_liquibase_project_starts_neither_liquibase_nor_java() {
    let project = project_whose_java_records_its_environment("");
    add_a_liquibase_that_records_its_start(project.path());

    let output =
        run_with_a_token_and_a_region_in_the_environment(project.path(), &["--validate-config"]);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(stdout.contains("Validation passed."), "stdout: {stdout}");
    assert!(!stdout.contains("liquibase binary"), "stdout: {stdout}");
    assert!(
        !project.path().join("liquibase-was-started").exists(),
        "{output:?}"
    );
    let programs_started: Vec<_> = std::fs::read_dir(project.path().join("started-with"))
        .expect("read the record directory")
        .collect();
    assert!(programs_started.is_empty(), "{programs_started:?}");
}

#[cfg(unix)]
fn project_whose_java_is(stand_in: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().expect("temp dir");
    link_program_to_stand_in(tmp.path(), "java", stand_in);
    std::fs::write(tmp.path().join("liquibase-bridge.jar"), "").expect("write JAR");
    std::fs::write(tmp.path().join("changelog.xml"), "").expect("write changelog");
    std::fs::write(
        tmp.path().join("pg-migration-lint.toml"),
        "[migrations]\npaths = [\"changelog.xml\"]\nstrategy = \"liquibase\"\n\n\
         [liquibase]\nstrategy = \"bridge\"\nbridge_jar_path = \"liquibase-bridge.jar\"\n",
    )
    .expect("write config");
    tmp
}

/// A checkout whose services `a` and `b` each have a Liquibase changelog at
/// `db/master.xml`, and a `java` for `PATH` whose bridge reports one
/// changeset of `master.xml`, a table without a primary key.
#[cfg(unix)]
fn monorepo_of_two_liquibase_services_with_the_same_changelog_name() -> tempfile::TempDir {
    let repo = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir(repo.path().join(".git")).expect("create .git");
    std::fs::create_dir(repo.path().join("bin")).expect("create bin dir");
    std::os::unix::fs::symlink(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/liquibase-bin/bridge-prints-one-changeset.sh"),
        repo.path().join("bin/java"),
    )
    .expect("link the stand-in for java");
    for service in ["a", "b"] {
        let service = repo.path().join("services").join(service);
        std::fs::create_dir_all(service.join("db")).expect("create changelog dir");
        std::fs::write(service.join("db/master.xml"), "<databaseChangeLog/>\n")
            .expect("write changelog");
        std::fs::write(service.join("liquibase-bridge.jar"), "").expect("write JAR");
        std::fs::write(
            service.join("pg-migration-lint.toml"),
            "[migrations]\npaths = [\"db/master.xml\"]\nstrategy = \"liquibase\"\n\n\
             [liquibase]\nstrategy = \"bridge\"\nbridge_jar_path = \"liquibase-bridge.jar\"\n",
        )
        .expect("write config");
    }
    repo
}

#[cfg(unix)]
fn lint_liquibase_service_a_of(repo: &Path, changed_file: &str) -> Output {
    Command::new(binary_path())
        .args(["--changed-files", changed_file])
        .current_dir(repo.join("services/a"))
        .env("PATH", path_with_the_programs_of(repo))
        .env_remove("GITHUB_WORKSPACE")
        .output()
        .expect("failed to execute pg-migration-lint binary")
}

#[cfg(unix)]
#[rstest::rstest]
#[case::relative_to_the_repository_root("services/a/db/master.xml")]
#[case::relative_to_the_working_directory("db/master.xml")]
fn a_changed_changelog_of_this_liquibase_service_is_linted(#[case] changed_file: &str) {
    let repo = monorepo_of_two_liquibase_services_with_the_same_changelog_name();

    let output = lint_liquibase_service_a_of(repo.path(), changed_file);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "MAJOR PGM502 db/master.xml:1\n  Table 'orders' has no primary key.\n"
    );
    assert_eq!(
        linted_files_summaries(&stderr),
        ["pg-migration-lint: linted 1 of 1 migration file(s)"],
        "stderr: {stderr}"
    );
}

#[cfg(unix)]
#[test]
fn a_changed_changelog_of_a_sibling_liquibase_service_with_the_same_name_lints_no_changelog_of_this_service()
 {
    let repo = monorepo_of_two_liquibase_services_with_the_same_changelog_name();

    let output = lint_liquibase_service_a_of(repo.path(), "services/b/db/master.xml");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    assert_eq!(
        linted_files_summaries(&stderr),
        ["pg-migration-lint: linted 0 of 1 migration file(s)"],
        "stderr: {stderr}"
    );
}

#[cfg(unix)]
fn project_whose_java_sleeps_20_seconds_with_timeout_seconds(seconds: u64) -> tempfile::TempDir {
    let project = project_whose_java_is("bridge-sleeps-on-its-protocol.sh");
    let config = project.path().join("pg-migration-lint.toml");
    let written = std::fs::read_to_string(&config).expect("read config");
    std::fs::write(&config, format!("{written}timeout_seconds = {seconds}\n"))
        .expect("write config");
    project
}

#[cfg(unix)]
const LONG_BEFORE_THE_STAND_IN_FOR_JAVA_ENDS_BY_ITSELF: std::time::Duration =
    std::time::Duration::from_secs(10);

#[cfg(unix)]
#[test]
fn lint_whose_java_hangs_exits_2_after_timeout_seconds_and_names_the_setting() {
    let project = project_whose_java_sleeps_20_seconds_with_timeout_seconds(1);
    let started = std::time::Instant::now();

    let output = run_with_a_token_and_a_region_in_the_environment(project.path(), &[]);

    assert!(
        started.elapsed() < LONG_BEFORE_THE_STAND_IN_FOR_JAVA_ENDS_BY_ITSELF,
        "{:?}",
        started.elapsed()
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.ends_with(
            "Error: Failed to load Liquibase migrations: Liquibase bridge failed: The bridge was \
             asked for its protocol (--bridge-protocol) and had not answered within its timeout \
             (liquibase.timeout_seconds = 1), so it was stopped. It reads no changelog for that, \
             so the `java` on PATH hangs or is very slow to start. Raise the setting (default \
             300) if it really takes that long.\n"
        ),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn lint_with_a_timeout_of_0_seconds_exits_2_before_java_is_started() {
    let project = project_whose_java_sleeps_20_seconds_with_timeout_seconds(0);
    let started = std::time::Instant::now();

    let output = run_with_a_token_and_a_region_in_the_environment(project.path(), &[]);

    assert!(started.elapsed() < LONG_BEFORE_THE_STAND_IN_FOR_JAVA_ENDS_BY_ITSELF);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "liquibase.timeout_seconds = 0 is not a timeout. Write the number of seconds one \
             run of the bridge may take, from 1 to 86400 (a day). There is no value for \"no \
             timeout\"; the default is 300"
        ),
        "{stderr}"
    );
}

#[cfg(unix)]
#[rstest::rstest]
#[case::that_ends_with_a_stack_overflow_after_logging_what_it_filled_in(
    "older-bridge-overflows-its-stack.sh"
)]
#[case::that_its_changelog_kills_after_printing_what_it_filled_in("older-bridge-is-killed.sh")]
#[case::whose_changelog_prints_a_json_object_before_it_fails(
    "older-bridge-prints-a-forged-object-and-fails.sh"
)]
#[case::that_reads_its_changelog_without_a_failure("older-bridge-prints-changesets.sh")]
fn older_bridge_jar_is_given_no_changelog_and_nothing_it_would_print_is_shown(
    #[case] stand_in: &str,
) {
    let project = project_whose_java_is(stand_in);

    let output = run_with_a_token_and_a_region_in_the_environment(project.path(), &[]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        stderr.contains(
            "is older than this release of pg-migration-lint: it fills every environment \
             variable and Java system property it is started with into ${...} in a changelog"
        ),
        "{stderr}"
    );
    assert!(
        !format!("{output:?}").contains("value-an-older-bridge-filled-in"),
        "{output:?}"
    );
    assert!(
        !project
            .path()
            .join("liquibase-bridge.jar.read-a-changelog")
            .exists(),
        "the older JAR was run on the changelog"
    );
}

#[cfg(unix)]
#[test]
fn a_table_whose_primary_key_is_added_by_the_next_changeset_of_its_changelog_file_is_not_reported()
{
    let tmp = project_whose_bridge_prints(&[
        bridge_changeset(
            "create-orders",
            "changelog.xml",
            2,
            "CREATE TABLE orders (id bigint NOT NULL, placed_on date);",
        ),
        bridge_changeset(
            "key-orders",
            "changelog.xml",
            8,
            "ALTER TABLE orders ADD CONSTRAINT pk_orders PRIMARY KEY (id);",
        ),
        bridge_changeset(
            "create-invoices",
            "changelog.xml",
            12,
            "CREATE TABLE invoices (id bigint NOT NULL, sent_on date);",
        ),
    ]);

    let output = lint_from_the_project_directory_without_a_config_argument(
        tmp.path(),
        &["--changed-files", "changelog.xml", "--fail-on", "none"],
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let reported: Vec<&str> = stdout
        .lines()
        .filter(|line| line.contains(" PGM"))
        .collect();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(reported.len(), 1, "stdout: {stdout}");
    assert!(
        reported[0].contains(" PGM502 ") && stdout.contains("Table 'invoices' has no primary key"),
        "stdout: {stdout}"
    );
}

#[cfg(unix)]
#[test]
fn a_dropped_primary_key_column_gets_the_new_key_message_when_the_next_changeset_of_its_changelog_file_adds_a_key()
 {
    let tmp = project_whose_bridge_prints(&[
        bridge_changeset(
            "create-orders",
            "changelog.xml",
            2,
            "CREATE TABLE orders (id bigint PRIMARY KEY, placed_on date);\n\
             CREATE TABLE invoices (id bigint PRIMARY KEY, sent_on date);",
        ),
        bridge_changeset(
            "drop-orders-id",
            "changelog.xml",
            8,
            "ALTER TABLE orders DROP COLUMN id;",
        ),
        bridge_changeset(
            "key-orders",
            "changelog.xml",
            12,
            "ALTER TABLE orders ADD COLUMN order_no bigint NOT NULL;\n\
             ALTER TABLE orders ADD CONSTRAINT pk_orders PRIMARY KEY (order_no);",
        ),
        bridge_changeset(
            "drop-invoices-id",
            "changelog.xml",
            18,
            "ALTER TABLE invoices DROP COLUMN id;",
        ),
    ]);

    let output = lint_from_the_project_directory_without_a_config_argument(
        tmp.path(),
        &["--changed-files", "changelog.xml", "--fail-on", "none"],
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let reported: Vec<&str> = stdout
        .lines()
        .filter(|line| line.contains(" PGM"))
        .collect();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(reported.len(), 2, "stdout: {stdout}");
    assert!(
        reported.iter().all(|line| line.contains(" PGM011 ")),
        "stdout: {stdout}"
    );
    assert!(
        stdout.contains(
            "Dropping column 'id' from table 'orders' silently removes the primary key. The \
             table gets a new primary key later, so check that nothing needs the key in between."
        ),
        "stdout: {stdout}"
    );
    assert!(
        stdout.contains(
            "Dropping column 'id' from table 'invoices' silently removes the primary key. The \
             table will have no row identity."
        ),
        "stdout: {stdout}"
    );
}

#[cfg(unix)]
#[test]
fn every_changeset_of_a_changed_changelog_file_is_linted() {
    let tmp = project_whose_bridge_prints(&[
        bridge_changeset(
            "customers",
            "changelog.xml",
            2,
            "CREATE TABLE customers (id bigint PRIMARY KEY);",
        ),
        bridge_changeset(
            "orders",
            "changelog.xml",
            5,
            "CREATE TABLE orders (id bigint);",
        ),
        bridge_changeset(
            "invoices",
            "changelog.xml",
            8,
            "CREATE TABLE invoices (id bigint);",
        ),
    ]);

    let output = lint_project_with_its_programs(
        tmp.path(),
        &[
            "--changed-files",
            &tmp.path().join("changelog.xml").to_string_lossy(),
        ],
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let tables_without_a_primary_key: Vec<&str> = ["customers", "orders", "invoices"]
        .into_iter()
        .filter(|table| stdout.contains(&format!("Table '{table}' has no primary key")))
        .collect();
    assert_eq!(
        tables_without_a_primary_key,
        ["orders", "invoices"],
        "stdout: {stdout}"
    );
}

#[cfg(unix)]
fn changesets_creating_one_table_each(file: &str, count: usize) -> Vec<serde_json::Value> {
    let table_prefix: String = file.chars().filter(char::is_ascii_alphanumeric).collect();
    (1..=count)
        .map(|number| {
            bridge_changeset(
                &format!("{table_prefix}-{number}"),
                file,
                number + 1,
                &format!("CREATE TABLE {table_prefix}_{number} (id bigint PRIMARY KEY);"),
            )
        })
        .collect()
}

#[cfg(unix)]
fn project_whose_bridge_prints_changesets_of_two_changelogs(
    changesets_of_changelog_xml: usize,
    changesets_of_included_xml: usize,
) -> tempfile::TempDir {
    let mut changesets =
        changesets_creating_one_table_each("changelog.xml", changesets_of_changelog_xml);
    changesets.extend(changesets_creating_one_table_each(
        "included.xml",
        changesets_of_included_xml,
    ));
    let project = project_whose_bridge_prints(&changesets);
    std::fs::write(
        project.path().join("included.xml"),
        "<databaseChangeLog/>\n",
    )
    .expect("write the included changelog");
    project
}

#[cfg(unix)]
fn lint_from_the_project_directory_without_a_config_argument(
    project: &Path,
    args: &[&str],
) -> Output {
    Command::new(binary_path())
        .args(args)
        .current_dir(project)
        .env("PATH", path_with_the_programs_of(project))
        .env_remove(BRIDGE_JAR_ENV)
        .output()
        .expect("failed to execute pg-migration-lint binary")
}

#[cfg(unix)]
fn many_changesets_warning(count: usize, file: &str) -> String {
    format!(
        "Warning: {count} changesets from './{file}' matched as changed. If this is a single-file \
         changelog, findings may include historical changesets. Consider using <include> with \
         one changeset per file for accurate changed-file detection."
    )
}

#[cfg(unix)]
fn lines_about_many_changesets(stream: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(stream)
        .lines()
        .filter(|line| line.contains("changesets from") || line.contains("matched as changed"))
        .map(str::to_string)
        .collect()
}

#[cfg(unix)]
#[rstest::rstest]
#[case::exactly_20(20)]
#[case::more_than_20(21)]
fn a_changed_changelog_with_20_or_more_changesets_is_warned_about_once_on_stderr_with_exit_0(
    #[case] changesets: usize,
) {
    let project = project_whose_bridge_prints_changesets_of_two_changelogs(changesets, 0);

    let output = lint_from_the_project_directory_without_a_config_argument(
        project.path(),
        &["--changed-files", "changelog.xml"],
    );

    assert_eq!(
        lines_about_many_changesets(&output.stderr),
        [many_changesets_warning(changesets, "changelog.xml")],
        "{output:?}"
    );
    assert_eq!(
        lines_about_many_changesets(&output.stdout),
        [] as [&str; 0],
        "{output:?}"
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
}

#[cfg(unix)]
#[rstest::rstest]
#[case::a_changed_changelog_with_19_changesets(19, 0, &["--changed-files", "changelog.xml"], 1, 1)]
#[case::a_run_without_changed_files_and_20_changesets(20, 0, &[], 1, 1)]
#[case::two_changed_changelogs_with_19_changesets_each(
    19,
    19,
    &["--changed-files", "changelog.xml,included.xml"],
    2,
    2
)]
#[case::an_unchanged_changelog_with_20_changesets(
    1,
    20,
    &["--changed-files", "changelog.xml"],
    1,
    2
)]
fn no_many_changesets_warning_is_printed_and_the_run_exits_0(
    #[case] changesets_of_changelog_xml: usize,
    #[case] changesets_of_included_xml: usize,
    #[case] args: &[&str],
    #[case] files_linted: usize,
    #[case] files_loaded: usize,
) {
    let project = project_whose_bridge_prints_changesets_of_two_changelogs(
        changesets_of_changelog_xml,
        changesets_of_included_xml,
    );

    let output = lint_from_the_project_directory_without_a_config_argument(project.path(), args);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&format!(
            "linted {files_linted} of {files_loaded} migration file(s)"
        )),
        "{output:?}"
    );
    assert!(!stderr.contains("Warning"), "{output:?}");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
}

#[cfg(unix)]
#[test]
fn many_changesets_warning_names_only_the_changed_file_that_has_20_changesets() {
    let project = project_whose_bridge_prints_changesets_of_two_changelogs(19, 20);

    let output = lint_from_the_project_directory_without_a_config_argument(
        project.path(),
        &["--changed-files", "changelog.xml,included.xml"],
    );

    assert_eq!(
        lines_about_many_changesets(&output.stderr),
        [many_changesets_warning(20, "included.xml")],
        "{output:?}"
    );
}

#[cfg(unix)]
#[test]
fn each_changed_file_with_20_or_more_changesets_gets_its_own_many_changesets_warning() {
    let project = project_whose_bridge_prints_changesets_of_two_changelogs(20, 21);

    let output = lint_from_the_project_directory_without_a_config_argument(
        project.path(),
        &["--changed-files", "changelog.xml,included.xml"],
    );

    let mut warnings = lines_about_many_changesets(&output.stderr);
    warnings.sort();
    assert_eq!(
        warnings,
        [
            many_changesets_warning(20, "changelog.xml"),
            many_changesets_warning(21, "included.xml"),
        ],
        "{output:?}"
    );
    assert_eq!(output.status.code(), Some(0), "{output:?}");
}

#[cfg(unix)]
#[rstest::rstest]
#[case::below_the_threshold(19)]
#[case::at_the_threshold(20)]
fn a_finding_fails_the_run_with_exit_1_with_and_without_the_many_changesets_warning(
    #[case] changesets: usize,
) {
    let mut tables_and_one_without_a_primary_key =
        changesets_creating_one_table_each("changelog.xml", changesets - 1);
    tables_and_one_without_a_primary_key.push(bridge_changeset(
        "table-without-primary-key",
        "changelog.xml",
        90,
        "CREATE TABLE events (payload text);",
    ));
    let project = project_whose_bridge_prints(&tables_and_one_without_a_primary_key);

    let output = lint_from_the_project_directory_without_a_config_argument(
        project.path(),
        &["--changed-files", "changelog.xml", "--fail-on", "major"],
    );

    assert_eq!(
        lines_about_many_changesets(&output.stderr).len(),
        usize::from(changesets == 20),
        "{output:?}"
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains(" PGM502 "),
        "{output:?}"
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
}

#[cfg(unix)]
#[test]
fn bridge_output_that_is_not_utf8_fails_the_run_and_nothing_is_linted_from_it() {
    let changesets = [bridge_changeset(
        "tables",
        "changelog.xml",
        2,
        "CREATE TABLE räksmörgås (id bigint);",
    )];
    let tmp = project_whose_bridge_prints(&changesets);
    let in_iso_8859_1: Vec<u8> = serde_json::Value::from(changesets.to_vec())
        .to_string()
        .chars()
        .map(|character| u8::try_from(u32::from(character)).expect("a character of ISO-8859-1"))
        .collect();
    std::fs::write(tmp.path().join("changesets.json"), in_iso_8859_1).expect("write bridge output");

    let output = lint_project_with_its_programs(tmp.path(), &["--fail-on", "none"]);

    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("The bridge's output is not UTF-8 (invalid utf-8 sequence"),
        "{stderr}"
    );
    assert!(output.stdout.is_empty(), "{output:?}");
}

#[cfg(unix)]
#[test]
fn a_changed_changelog_that_liquibase_loads_no_changeset_from_warns_and_the_master_does_not() {
    let tmp = project_whose_bridge_prints(&[bridge_changeset(
        "tables",
        "changes/001.xml",
        2,
        "CREATE TABLE customers (id bigint PRIMARY KEY);",
    )]);
    let not_included = tmp.path().join("changes/002.xml");
    std::fs::create_dir(tmp.path().join("changes")).expect("mkdir");
    std::fs::write(
        &not_included,
        "<databaseChangeLog><changeSet/></databaseChangeLog>",
    )
    .expect("write changelog");
    let changed_files = comma_join(&[tmp.path().join("changelog.xml"), not_included.clone()]);

    let output = lint_project_with_its_programs(
        tmp.path(),
        &["--changed-files", &changed_files, "--fail-on", "info"],
    );

    assert_eq!(
        unmatched_changed_file_warnings(&output),
        [format!(
            "Warning: changed file '{}' is under the changelog directory but no changeset was \
             loaded from it, so it was not linted. Either no changelog includes it, or none of \
             its changesets has SQL for PostgreSQL.",
            not_included.display()
        )]
    );
    assert_eq!(output.status.code(), Some(0));
}

#[cfg(unix)]
#[test]
fn a_deleted_file_beside_a_liquibase_master_changelog_at_the_repository_root_does_not_warn() {
    let tmp = project_whose_bridge_prints(&[bridge_changeset(
        "tables",
        "changelog.xml",
        2,
        "CREATE TABLE customers (id bigint PRIMARY KEY);",
    )]);
    let changed_files = comma_join(&[
        tmp.path().join("package.json"),
        tmp.path().join(".github/workflows/ci.yml"),
        tmp.path().join("changes/009.xml"),
    ]);

    let output = lint_project_with_its_programs(tmp.path(), &["--changed-files", &changed_files]);

    assert_eq!(
        unmatched_changed_file_warnings(&output),
        Vec::<String>::new()
    );
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        linted_files_summaries(&String::from_utf8_lossy(&output.stderr)),
        ["pg-migration-lint: linted 0 of 1 migration file(s)"]
    );
}

#[cfg(unix)]
#[test]
fn replay_warning_of_a_later_changeset_is_printed_once_when_an_earlier_one_is_judged_at_end_of_file()
 {
    let tmp = project_whose_bridge_prints(&[
        bridge_changeset(
            "tables",
            "changelog.xml",
            2,
            "CREATE TABLE customers (id bigint PRIMARY KEY);\n\
             CREATE TABLE orders (id bigint PRIMARY KEY, customer_id bigint);",
        ),
        bridge_changeset(
            "foreign-key",
            "changelog.xml",
            6,
            "ALTER TABLE orders ADD CONSTRAINT fk_orders_customer \
             FOREIGN KEY (customer_id) REFERENCES customers (id);",
        ),
        bridge_changeset(
            "index",
            "changelog.xml",
            9,
            "CREATE INDEX IF NOT EXISTS customers ON orders (customer_id);",
        ),
    ]);

    let output = lint_project_with_its_programs(tmp.path(), &[]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("PGM501"), "stdout: {stdout}");
    assert_eq!(
        stderr.matches("`customers` skipped").count(),
        1,
        "stderr: {stderr}"
    );
}

/// The lines of the PGM001 findings of a text report, whose headings read
/// `SEVERITY RULE path:line`.
fn pgm001_lines(output: &Output) -> Vec<usize> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.starts_with(' '))
        .filter_map(|heading| heading.split_once(" PGM001 "))
        .filter_map(|(_severity, location)| location.rsplit_once(':'))
        .map(|(_path, line)| line.trim().parse().expect("a line number"))
        .collect()
}

fn lint_plain_sql_file_written_as_a_formatted_sql_changelog(changelog: &str) -> Output {
    let repo = tempfile::tempdir().expect("tempdir");
    let migrations = repo.path().join("migrations");
    std::fs::create_dir(&migrations).expect("create migrations dir");
    std::fs::write(
        migrations.join("V001__create_notes.sql"),
        "CREATE TABLE notes (id bigint PRIMARY KEY, title text, body text);\n",
    )
    .expect("write V001");
    std::fs::write(migrations.join("V002__index_notes.sql"), changelog).expect("write V002");
    std::fs::write(
        repo.path().join("pg-migration-lint.toml"),
        "[migrations]\npaths = [\"migrations\"]\n",
    )
    .expect("write config");

    Command::new(binary_path())
        .args(["--changed-files", "migrations/V002__index_notes.sql"])
        .args(["--format", "text", "--fail-on", "none"])
        .current_dir(repo.path())
        .output()
        .expect("failed to execute pg-migration-lint binary")
}

#[test]
fn suppress_comment_above_a_changeset_line_of_a_plain_sql_file_covers_the_next_statement_only() {
    let output = lint_plain_sql_file_written_as_a_formatted_sql_changelog(
        "--liquibase formatted sql\n\
         \n\
         -- pgm-lint:suppress PGM001\n\
         --changeset dev:index-notes\n\
         CREATE INDEX notes_title_idx ON notes (title);\n\
         CREATE INDEX notes_body_idx ON notes (body);\n",
    );

    assert_eq!(pgm001_lines(&output), [6], "{output:?}");
}

#[test]
fn suppress_comment_above_a_statement_of_a_plain_sql_file_written_as_a_changelog_covers_it() {
    let output = lint_plain_sql_file_written_as_a_formatted_sql_changelog(
        "--liquibase formatted sql\n\
         \n\
         --changeset dev:index-notes\n\
         CREATE INDEX notes_title_idx ON notes (title);\n\
         -- pgm-lint:suppress PGM001\n\
         CREATE INDEX notes_body_idx ON notes (body);\n",
    );

    assert_eq!(pgm001_lines(&output), [4], "{output:?}");
}

/// A project directory with one migration, beside a directory that is not
/// part of it. The linter runs in the project, where its config file is.
#[cfg(unix)]
struct ProjectBesideOtherFiles {
    _temp: tempfile::TempDir,
    project: PathBuf,
    outside: PathBuf,
}

#[cfg(unix)]
impl ProjectBesideOtherFiles {
    const UNINDEXED_TABLE: &str = "CREATE TABLE notes (id bigint PRIMARY KEY, title text);\n";
    const INDEX_WITHOUT_CONCURRENTLY: &str = "CREATE INDEX notes_title_idx ON notes (title);\n";

    fn with_migrations_path(migrations_path: &str) -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let base = std::fs::canonicalize(temp.path()).expect("canonical tempdir");
        let project = base.join("project");
        let outside = base.join("outside");
        std::fs::create_dir_all(project.join("migrations")).expect("create migrations");
        std::fs::create_dir_all(&outside).expect("create outside");
        std::fs::write(
            project.join("migrations/V001__notes.sql"),
            Self::UNINDEXED_TABLE,
        )
        .expect("write V001");
        std::fs::write(
            project.join("pg-migration-lint.toml"),
            format!("[migrations]\npaths = [\"{migrations_path}\"]\n"),
        )
        .expect("write config");
        Self {
            _temp: temp,
            project,
            outside,
        }
    }

    fn new() -> Self {
        Self::with_migrations_path("migrations")
    }

    fn link(&self, link: &str, target: &Path) {
        std::os::unix::fs::symlink(target, self.project.join(link)).expect("symlink");
    }

    fn lint(&self) -> Output {
        Command::new(binary_path())
            .args(["--format", "text", "--fail-on", "none"])
            .current_dir(&self.project)
            .output()
            .expect("failed to execute pg-migration-lint binary")
    }
}

#[cfg(unix)]
fn assert_run_fails_refusing(output: &Output, refusal: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        stderr.lines().any(|line| line.ends_with(refusal)),
        "{stderr}"
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "", "{output:?}");
}

#[cfg(unix)]
#[test]
fn migration_file_that_is_a_link_to_a_file_outside_the_project_fails_the_run() {
    let repo = ProjectBesideOtherFiles::new();
    let secret = repo.outside.join("secret.sql");
    std::fs::write(&secret, ProjectBesideOtherFiles::INDEX_WITHOUT_CONCURRENTLY)
        .expect("write secret");
    repo.link("migrations/V002__index.sql", &secret);

    let output = repo.lint();

    assert_run_fails_refusing(
        &output,
        &format!(
            "refused to read './migrations/V002__index.sql': it is {}, which is outside the \
             project: a file is read only under the working directory, the directory of the \
             config file when it holds the working directory, migrations.paths and \
             liquibase.search_paths",
            secret.display()
        ),
    );
}

#[cfg(unix)]
#[test]
fn migration_file_that_is_a_link_to_a_file_of_the_project_is_linted() {
    let repo = ProjectBesideOtherFiles::new();
    std::fs::create_dir(repo.project.join("shared")).expect("create shared");
    std::fs::write(
        repo.project.join("shared/index.sql"),
        ProjectBesideOtherFiles::INDEX_WITHOUT_CONCURRENTLY,
    )
    .expect("write shared");
    repo.link(
        "migrations/V002__index.sql",
        Path::new("../shared/index.sql"),
    );

    let output = repo.lint();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("linted 2 of 2 migration file(s)"),
        "{output:?}"
    );
}

#[cfg(unix)]
#[test]
fn migrations_path_that_is_a_link_to_a_directory_of_the_project_is_linted() {
    let repo = ProjectBesideOtherFiles::with_migrations_path("linked-migrations");
    repo.link("linked-migrations", Path::new("migrations"));

    let output = repo.lint();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("linted 1 of 1 migration file(s)"),
        "{output:?}"
    );
}

#[cfg(unix)]
#[test]
fn migrations_path_in_the_project_that_is_a_link_to_a_directory_outside_fails_the_run_without_naming_its_files()
 {
    let repo = ProjectBesideOtherFiles::with_migrations_path("linked-migrations");
    std::fs::write(
        repo.outside.join("V001__secret.sql"),
        ProjectBesideOtherFiles::UNINDEXED_TABLE,
    )
    .expect("write outside");
    repo.link("linked-migrations", &repo.outside);

    let output = repo.lint();

    assert_run_fails_refusing(
        &output,
        &format!(
            "refused to read './linked-migrations': it is {}, which is outside the project: a \
             file is read only under the working directory, the directory of the config file when it \
             holds the working directory, migrations.paths and liquibase.search_paths",
            repo.outside.display()
        ),
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("V001__secret"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn migrations_path_written_as_a_directory_outside_the_project_is_linted() {
    let repo = ProjectBesideOtherFiles::with_migrations_path("../outside");
    std::fs::write(
        repo.outside.join("V001__notes.sql"),
        ProjectBesideOtherFiles::UNINDEXED_TABLE,
    )
    .expect("write outside");

    let output = repo.lint();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("linted 1 of 1 migration file(s)"),
        "{output:?}"
    );
}

#[cfg(unix)]
#[test]
fn migration_file_that_is_a_link_into_the_git_directory_fails_the_run() {
    let repo = ProjectBesideOtherFiles::new();
    std::fs::create_dir(repo.project.join(".git")).expect("create .git");
    std::fs::write(repo.project.join(".git/config"), "[credential]\n").expect("write .git/config");
    repo.link("migrations/V002__config.sql", Path::new("../.git/config"));

    let output = repo.lint();

    assert_run_fails_refusing(
        &output,
        &format!(
            "refused to read './migrations/V002__config.sql': it is {}, which is inside a .git \
             directory",
            repo.project.join(".git/config").display()
        ),
    );
}

#[cfg(unix)]
#[test]
fn migration_file_that_is_a_link_to_no_file_fails_the_run() {
    let repo = ProjectBesideOtherFiles::new();
    repo.link("migrations/V002__gone.sql", Path::new("no-such-file.sql"));

    let output = repo.lint();

    assert_run_fails_refusing(
        &output,
        "refused to read './migrations/V002__gone.sql': it is a symbolic link that leads to no file",
    );
}

/// A project whose `java` stands in for the bridge and reports one changeset
/// with the given `xml_file`, which is where the linter then looks for
/// suppression comments.
#[cfg(unix)]
fn project_whose_bridge_reports_a_changeset_of(xml_file: &str) -> ProjectBesideOtherFiles {
    let repo = liquibase_project_beside_other_files_whose_java_is(
        "bridge-prints-the-changesets-of-its-project.sh",
    );
    std::fs::write(
        repo.project.join("changesets.json"),
        serde_json::json!([{
            "changeset_id": "index",
            "sql": "CREATE INDEX notes_title_idx ON notes (title);",
            "xml_file": xml_file,
        }])
        .to_string(),
    )
    .expect("write bridge output");
    repo
}

#[cfg(unix)]
fn liquibase_project_beside_other_files_whose_java_is(stand_in: &str) -> ProjectBesideOtherFiles {
    let repo = ProjectBesideOtherFiles::new();
    std::fs::write(repo.project.join("changelog.xml"), "<databaseChangeLog/>\n")
        .expect("write changelog");
    std::fs::write(repo.project.join("liquibase-bridge.jar"), "").expect("write JAR");
    link_program_to_stand_in(&repo.project, "java", stand_in);
    std::fs::write(
        repo.project.join("pg-migration-lint.toml"),
        "[migrations]\npaths = [\"changelog.xml\"]\nstrategy = \"liquibase\"\n\n\
         [liquibase]\nstrategy = \"bridge\"\nbridge_jar_path = \"liquibase-bridge.jar\"\n",
    )
    .expect("write config");
    repo
}

#[cfg(unix)]
fn lint_with_the_stand_in_for_java(repo: &ProjectBesideOtherFiles) -> Output {
    let path = std::env::join_paths(std::iter::once(repo.project.join("bin")).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .expect("join PATH");
    Command::new(binary_path())
        .args(["--format", "text", "--fail-on", "none"])
        .current_dir(&repo.project)
        .env("PATH", path)
        .output()
        .expect("failed to execute pg-migration-lint binary")
}

#[cfg(unix)]
#[test]
fn suppression_comments_are_not_read_from_a_file_outside_the_project_that_a_changeset_is_recorded_under()
 {
    let repo = project_whose_bridge_reports_a_changeset_of("../outside/recorded.sql");
    std::fs::write(
        repo.outside.join("recorded.sql"),
        "-- pgm-lint:suppress-file PGM001\n",
    )
    .expect("write the file outside");

    let output = lint_with_the_stand_in_for_java(&repo);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains(" PGM001 "),
        "{output:?}"
    );
    assert!(
        stderr.contains(&format!(
            "Warning: refused to read './../outside/recorded.sql': it is {}, which is outside \
             the project: a file is read only under the working directory, the directory of the config file when it holds the working directory, migrations.paths and liquibase.search_paths; its suppression \
             comments are not applied\n",
            repo.outside.join("recorded.sql").display()
        )),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn suppression_comments_are_read_from_a_file_of_the_project_that_a_changeset_is_recorded_under() {
    let repo = project_whose_bridge_reports_a_changeset_of("changes/recorded.sql");
    std::fs::create_dir(repo.project.join("changes")).expect("create changes");
    std::fs::write(
        repo.project.join("changes/recorded.sql"),
        "-- pgm-lint:suppress-file PGM001\n",
    )
    .expect("write the recorded file");

    let output = lint_with_the_stand_in_for_java(&repo);

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(
        !String::from_utf8_lossy(&output.stdout).contains(" PGM001 "),
        "{output:?}"
    );
}

#[cfg(unix)]
#[test]
fn bridge_is_given_the_working_directory_as_a_readable_root() {
    let repo =
        liquibase_project_beside_other_files_whose_java_is("bridge-records-its-arguments.sh");

    let output = lint_with_the_stand_in_for_java(&repo);

    let arguments =
        std::fs::read_to_string(repo.project.join("arguments")).expect("the bridge was run");
    assert!(
        arguments.trim_end().ends_with(&format!(
            "--changelog ./changelog.xml --readable-root {}",
            repo.project.display()
        )),
        "{arguments} {output:?}"
    );
}

/// A checkout `repo` that is linted from its directory `repo/svc`, where the
/// config file is, beside a directory that is not part of the checkout. The
/// checkout holds a `.git/config` with a credential.
#[cfg(unix)]
struct CheckoutLintedFromAServiceDirectory {
    _temp: tempfile::TempDir,
    repo: PathBuf,
    outside: PathBuf,
}

#[cfg(unix)]
impl CheckoutLintedFromAServiceDirectory {
    const CREDENTIAL: &str = "credentialvalue0x9";

    fn with_config(config: &str) -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let base = std::fs::canonicalize(temp.path()).expect("canonical tempdir");
        let repo = base.join("repo");
        let outside = base.join("outside");
        std::fs::create_dir_all(repo.join("svc/migrations")).expect("create migrations");
        std::fs::create_dir_all(repo.join(".git")).expect("create .git");
        std::fs::create_dir_all(&outside).expect("create outside");
        std::fs::write(
            repo.join(".git/config"),
            format!("CREATE TABLE {} (id bigint);\n", Self::CREDENTIAL),
        )
        .expect("write .git/config");
        std::fs::write(
            repo.join("svc/migrations/V001__notes.sql"),
            ProjectBesideOtherFiles::UNINDEXED_TABLE,
        )
        .expect("write V001");
        std::fs::write(repo.join("svc/pg-migration-lint.toml"), config).expect("write config");
        Self {
            _temp: temp,
            repo,
            outside,
        }
    }

    fn link(&self, link_in_the_checkout: &str, target: &str) {
        std::os::unix::fs::symlink(target, self.repo.join(link_in_the_checkout)).expect("symlink");
    }

    fn lint_with(&self, arguments: &[&str]) -> Output {
        Command::new(binary_path())
            .args(arguments)
            .args(["--format", "text", "--fail-on", "none"])
            .current_dir(self.repo.join("svc"))
            .output()
            .expect("failed to execute pg-migration-lint binary")
    }

    fn lint(&self) -> Output {
        self.lint_with(&[])
    }

    fn link_error(&self, link_in_the_checkout: &str, target: &std::path::Path) -> String {
        format!(
            "passes the symbolic link '{}', which leads to {}.",
            self.repo.join(link_in_the_checkout).display(),
            target.display()
        )
    }
}

#[cfg(unix)]
fn assert_run_fails_on_the_configuration(output: &Output, error: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        stderr.lines().any(|line| line
            .starts_with("Error: Configuration error: configured path '")
            && line.contains(error)),
        "{stderr}"
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "", "{output:?}");
    assert!(
        !stderr.contains(CheckoutLintedFromAServiceDirectory::CREDENTIAL),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn migrations_path_written_outside_the_working_directory_that_became_a_link_to_the_git_directory_fails_the_run()
 {
    let checkout = CheckoutLintedFromAServiceDirectory::with_config(
        "[migrations]\npaths = [\"migrations\", \"../shared\"]\n",
    );
    checkout.link("shared", ".git");
    checkout.link("svc/migrations/V002__x.sql", "../../.git/config");

    let output = checkout.lint();

    assert_run_fails_on_the_configuration(
        &output,
        &checkout.link_error("shared", &checkout.repo.join(".git")),
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Error: Configuration error: configured path '../shared' passes the"),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn link_of_the_checkout_that_leads_above_a_config_file_kept_outside_the_checkout_fails_the_run() {
    let checkout = CheckoutLintedFromAServiceDirectory::with_config("");
    let config_dir = checkout.outside.join("conf");
    std::fs::create_dir_all(checkout.outside.join("secrets")).expect("create secrets");
    std::fs::create_dir_all(&config_dir).expect("create config dir");
    std::fs::write(
        checkout.outside.join("secrets/V002__secret.sql"),
        format!(
            "CREATE TABLE {} (id bigint);\n",
            CheckoutLintedFromAServiceDirectory::CREDENTIAL
        ),
    )
    .expect("write secret");
    std::fs::write(
        config_dir.join("pg-migration-lint.toml"),
        format!(
            "[migrations]\npaths = [{:?}, {:?}]\n",
            checkout.repo.join("svc/migrations"),
            checkout.repo.join("shared/secrets")
        ),
    )
    .expect("write config");
    checkout.link("shared", "../outside");

    let output = checkout.lint_with(&["--config", "../../outside/conf/pg-migration-lint.toml"]);

    assert_run_fails_on_the_configuration(
        &output,
        &checkout.link_error("shared", &checkout.outside),
    );
}

#[cfg(unix)]
#[test]
fn migrations_path_written_outside_the_working_directory_that_became_a_link_out_of_the_checkout_fails_the_run()
 {
    let checkout = CheckoutLintedFromAServiceDirectory::with_config(
        "[migrations]\npaths = [\"migrations\", \"../shared\"]\n",
    );
    std::fs::write(
        checkout.outside.join("V002__secret.sql"),
        format!(
            "CREATE TABLE {} (id bigint);\n",
            CheckoutLintedFromAServiceDirectory::CREDENTIAL
        ),
    )
    .expect("write outside");
    checkout.link("shared", "../outside");

    let output = checkout.lint();

    assert_run_fails_on_the_configuration(
        &output,
        &checkout.link_error("shared", &checkout.outside),
    );
}

#[cfg(unix)]
#[test]
fn absolute_migrations_path_into_the_checkout_that_became_a_link_fails_the_run() {
    let checkout = CheckoutLintedFromAServiceDirectory::with_config("");
    std::fs::write(
        checkout.repo.join("svc/pg-migration-lint.toml"),
        format!(
            "[migrations]\npaths = [\"migrations\", {:?}]\n",
            checkout.repo.join("shared")
        ),
    )
    .expect("write config");
    checkout.link("shared", ".git");

    let output = checkout.lint();

    assert_run_fails_on_the_configuration(
        &output,
        &checkout.link_error("shared", &checkout.repo.join(".git")),
    );
}

#[cfg(unix)]
#[test]
fn migrations_path_written_outside_the_working_directory_that_is_a_directory_of_the_checkout_is_linted()
 {
    let checkout = CheckoutLintedFromAServiceDirectory::with_config(
        "[migrations]\npaths = [\"migrations\", \"../shared\"]\n",
    );
    std::fs::create_dir(checkout.repo.join("shared")).expect("create shared");
    std::fs::write(
        checkout.repo.join("shared/V002__index.sql"),
        ProjectBesideOtherFiles::INDEX_WITHOUT_CONCURRENTLY,
    )
    .expect("write V002");

    let output = checkout.lint();

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("linted 2 of 2 migration file(s)"),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn search_path_written_outside_the_working_directory_that_became_a_link_fails_the_run_before_the_bridge_is_started()
 {
    let checkout = CheckoutLintedFromAServiceDirectory::with_config(
        "[migrations]\npaths = [\"changelog/master.xml\"]\nstrategy = \"liquibase\"\n\n\
         [liquibase]\nstrategy = \"bridge\"\nbridge_jar_path = \"liquibase-bridge.jar\"\n\
         search_paths = [\"changelog\", \"../shared\", \"../shared2\"]\n",
    );
    let service = checkout.repo.join("svc");
    std::fs::create_dir_all(service.join("changelog")).expect("create changelog dir");
    std::fs::write(
        service.join("changelog/master.xml"),
        "<databaseChangeLog/>\n",
    )
    .expect("write changelog");
    std::fs::write(service.join("liquibase-bridge.jar"), "").expect("write JAR");
    link_program_to_stand_in(&service, "java", "java-records-its-start.sh");
    checkout.link("shared", ".git");
    checkout.link("shared2", "../outside");
    let path = std::env::join_paths(std::iter::once(service.join("bin")).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .expect("join PATH");

    let output = Command::new(binary_path())
        .args(["--format", "text", "--fail-on", "none"])
        .current_dir(&service)
        .env("PATH", path)
        .output()
        .expect("failed to execute pg-migration-lint binary");

    assert_run_fails_on_the_configuration(
        &output,
        &checkout.link_error("shared", &checkout.repo.join(".git")),
    );
    assert!(!service.join("java-was-started").exists(), "{output:?}");
}

#[cfg(unix)]
#[test]
fn validate_config_reports_a_configured_path_that_passes_a_link_of_the_checkout() {
    let checkout = CheckoutLintedFromAServiceDirectory::with_config(
        "[migrations]\npaths = [\"migrations\", \"../shared\"]\n",
    );
    checkout.link("shared", "../outside");

    let output = checkout.lint_with(&["--validate-config"]);

    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&checkout.link_error("shared", &checkout.outside)),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn migration_that_links_to_a_file_beside_a_config_file_kept_outside_the_working_directory_fails_the_run()
 {
    let repo = ProjectBesideOtherFiles::new();
    let secret = repo.outside.join("secret.sql");
    std::fs::write(&secret, ProjectBesideOtherFiles::INDEX_WITHOUT_CONCURRENTLY)
        .expect("write secret");
    std::fs::write(
        repo.outside.join("pg-migration-lint.toml"),
        format!(
            "[migrations]\npaths = [{:?}]\n",
            repo.project.join("migrations")
        ),
    )
    .expect("write config");
    repo.link("migrations/V002__index.sql", &secret);

    let output = Command::new(binary_path())
        .args(["--config", "../outside/pg-migration-lint.toml"])
        .args(["--format", "text", "--fail-on", "none"])
        .current_dir(&repo.project)
        .output()
        .expect("failed to execute pg-migration-lint binary");

    assert_run_fails_refusing(
        &output,
        &format!(
            "refused to read '{}': it is {}, which is outside the project: a file is read only \
             under the working directory, the directory of the config file when it holds the \
             working directory, migrations.paths and liquibase.search_paths",
            repo.project.join("migrations/V002__index.sql").display(),
            secret.display()
        ),
    );
}

#[cfg(unix)]
#[test]
fn migration_that_links_to_a_file_beside_a_config_file_above_the_working_directory_is_linted() {
    let repo = ProjectBesideOtherFiles::new();
    let service = repo.project.join("svc");
    std::fs::create_dir_all(service.join("migrations")).expect("create migrations");
    std::fs::create_dir(repo.project.join("shared")).expect("create shared");
    std::fs::write(
        repo.project.join("shared/notes.sql"),
        ProjectBesideOtherFiles::UNINDEXED_TABLE,
    )
    .expect("write the linked file");
    std::os::unix::fs::symlink(
        "../../shared/notes.sql",
        service.join("migrations/V001__notes.sql"),
    )
    .expect("symlink");
    std::fs::write(
        repo.project.join("pg-migration-lint.toml"),
        "[migrations]\npaths = [\"svc/migrations\"]\n",
    )
    .expect("write config");

    let output = Command::new(binary_path())
        .args(["--config", "../pg-migration-lint.toml"])
        .args(["--format", "text", "--fail-on", "none"])
        .current_dir(&service)
        .output()
        .expect("failed to execute pg-migration-lint binary");

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("linted 1 of 1 migration file(s)"),
        "{stderr}"
    );
}

/// A table name that holds an escape sequence, line breaks, a GitHub Actions
/// workflow command in both of its forms, a Markdown link and a mention.
#[cfg(unix)]
const TABLE_NAMED_TO_BE_READ_AS_MORE_THAN_TEXT: &str =
    "o\u{1b}[2K\n::warning::x\n##[error]y [a](http://e.example) @octocat";

/// A file name with the same, but for what a file name cannot hold.
#[cfg(unix)]
const FILE_NAMED_TO_BE_READ_AS_MORE_THAN_TEXT: &str =
    "V002__a\u{1b}[2K\n::warning::b [c](d) @octocat.sql";

/// A repository whose `db/migrations` creates the table of
/// [`TABLE_NAMED_TO_BE_READ_AS_MORE_THAN_TEXT`] and then, in the file of
/// [`FILE_NAMED_TO_BE_READ_AS_MORE_THAN_TEXT`], indexes it without
/// `CONCURRENTLY`. The file is written here: a file with such a name is not
/// kept in the repository.
#[cfg(unix)]
fn repo_whose_names_are_to_be_read_as_more_than_text(formats: &[&str]) -> tempfile::TempDir {
    let repo = tempfile::tempdir().expect("tempdir");
    let migrations = repo.path().join("db/migrations");
    std::fs::create_dir_all(&migrations).expect("mkdir");
    std::fs::write(
        migrations.join("V001__create.sql"),
        format!(
            "CREATE TABLE \"{TABLE_NAMED_TO_BE_READ_AS_MORE_THAN_TEXT}\" (id bigint PRIMARY KEY);\n"
        ),
    )
    .expect("write migration");
    std::fs::write(
        migrations.join(FILE_NAMED_TO_BE_READ_AS_MORE_THAN_TEXT),
        format!("CREATE INDEX idx_o ON \"{TABLE_NAMED_TO_BE_READ_AS_MORE_THAN_TEXT}\" (id);\n"),
    )
    .expect("write migration");
    let config = write_temp_config(repo.path(), "db/migrations", "build", formats, "none");
    append_to_config(&config, "\n[rules]\ndisabled = [\"PGM508\"]\n");
    repo
}

/// What every report and log shows for
/// [`TABLE_NAMED_TO_BE_READ_AS_MORE_THAN_TEXT`] on a line of its own text.
#[cfg(unix)]
const TABLE_NAME_ON_ONE_LINE: &str =
    "o\\u{1b}[2K\\n::warning::x\\n##[error]y [a](http://e.example) @octocat";

#[cfg(unix)]
const FILE_NAME_ON_ONE_LINE: &str = "V002__a\\u{1b}[2K\\n::warning::b [c](d) @octocat.sql";

#[cfg(unix)]
fn lint_the_file_named_to_be_read_as_more_than_text(repo: &Path) -> Output {
    Command::new(binary_path())
        .arg("--changed-files")
        .arg(format!(
            "db/migrations/{FILE_NAMED_TO_BE_READ_AS_MORE_THAN_TEXT}"
        ))
        .current_dir(repo)
        .output()
        .expect("failed to execute pg-migration-lint binary")
}

#[cfg(unix)]
#[test]
fn text_report_writes_escape_sequences_line_breaks_and_workflow_commands_of_names_as_text() {
    let repo = repo_whose_names_are_to_be_read_as_more_than_text(&["text"]);

    let output = lint_the_file_named_to_be_read_as_more_than_text(repo.path());

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!(
            "CRITICAL PGM001 db/migrations/{FILE_NAME_ON_ONE_LINE}:1\n  \
             CREATE INDEX on existing table '{}' should use CONCURRENTLY to avoid holding a \
             SHARE lock that blocks writes.\n",
            TABLE_NAME_ON_ONE_LINE.replace("##[", "#\\u{23}[")
        )
    );
    assert!(!output.stdout.contains(&0x1b), "{output:?}");
}

#[cfg(unix)]
#[test]
fn sarif_report_percent_encodes_the_file_name_and_writes_the_message_as_text_without_a_link() {
    let repo = repo_whose_names_are_to_be_read_as_more_than_text(&["sarif"]);

    let output = lint_the_file_named_to_be_read_as_more_than_text(repo.path());

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let sarif: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(repo.path().join("build/findings.sarif")).expect("read SARIF"),
    )
    .expect("SARIF is JSON");
    let results = sarif["runs"][0]["results"].as_array().expect("results");
    let pgm001 = results
        .iter()
        .find(|result| result["ruleId"] == "PGM001")
        .expect("PGM001 is reported");
    assert_eq!(
        pgm001["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "db/migrations/V002__a%1B%5B2K%0A%3A%3Awarning%3A%3Ab%20%5Bc%5D(d)%20@octocat.sql"
    );
    assert_eq!(
        pgm001["message"]["text"],
        format!(
            "CREATE INDEX on existing table '{}' should use CONCURRENTLY to avoid holding a \
             SHARE lock that blocks writes.",
            TABLE_NAME_ON_ONE_LINE.replace("](", "]\\u{28}")
        )
    );
}

#[cfg(all(unix, feature = "github-review"))]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_writes_names_as_text_in_its_log_its_annotations_and_its_comment() {
    let repo = repo_whose_names_are_to_be_read_as_more_than_text(&["text"]);
    let changed_file = format!("db/migrations/{FILE_NAMED_TO_BE_READ_AS_MORE_THAN_TEXT}");

    let review = github_review_that_may_not_post(repo.path(), &[(&changed_file, "added")]).await;

    assert_eq!(review.output.status.code(), Some(0), "{:?}", review.output);
    assert_eq!(
        String::from_utf8_lossy(&review.output.stdout),
        "::error file=db/migrations/V002__a\\u{1b}[2K%0A%3A%3Awarning%3A%3Ab [c](d) @octocat.sql,\
         line=1,endLine=3,title=pg-migration-lint PGM001::CREATE INDEX on existing table \
         'o\\u{1b}[2K\\n::warning::x\\n##[error]y [a](http://e.example) @octocat' should use \
         CONCURRENTLY to avoid holding a SHARE lock that blocks writes.\n"
    );
    let stderr = String::from_utf8_lossy(&review.output.stderr);
    let finding_lines: Vec<&str> = stderr
        .lines()
        .filter(|line| line.starts_with("  [summary"))
        .collect();
    assert_eq!(
        finding_lines,
        [format!(
            "  [summary:PatchTooLarge] CRITICAL PGM001 db/migrations/{FILE_NAME_ON_ONE_LINE}:1-3 \
             -- CREATE INDEX on existing table 'o\\u{{1b}}[2K ::warning::x #\\u{{23}}[error]y \
             [a](http://e.example) @octocat' should use CONCURRENTLY to avoid holding a SHARE \
             lock that blocks writes."
        )]
    );
    let [summary_comment] = review.comment_bodies.as_slice() else {
        panic!("one comment is posted: {:?}", review.comment_bodies);
    };
    let listed_findings: Vec<&str> = summary_comment
        .lines()
        .filter(|line| line.starts_with("- **"))
        .collect();
    assert_eq!(
        listed_findings,
        [
            "- **error** `PGM001` db/migrations/V002__a\\\\u{1b}[2K\\\\n::warning::b [c\\](d) \
          @&#8203;octocat.sql:1-3 -- `CREATE INDEX` on existing table \
          'o\\\\u{1b}[2K\\\\n::warning::x\\\\n##[error]y [a\\](http:&#8203;//e.example) \
          @&#8203;octocat' should use `CONCURRENTLY` to avoid holding a SHARE lock that blocks \
          writes. (file's diff is too large for GitHub to report line ranges)"
        ]
    );
}

#[cfg(unix)]
#[test]
fn stderr_of_the_bridge_is_forwarded_as_marked_lines_that_are_no_hint_and_no_command() {
    let project = project_whose_java_is("bridge-prints-forged-lines-and-one-changeset.sh");

    let output = lint_project_with_its_programs(project.path(), &["--fail-on", "none"]);

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let from_the_bridge: Vec<&str> = stderr
        .lines()
        .filter(|line| line.contains("forged"))
        .collect();
    assert_eq!(
        from_the_bridge,
        [
            "[bridge] Hint: forged by the changelog",
            "[bridge] ::warning::forged by the changelog",
            "[bridge] INFO #\\u{23}[error]forged by the changelog",
            "[bridge] INFO shown\\u{1b}[2K\\rError: forged by the changelog",
        ]
    );
    assert!(!output.stderr.contains(&0x1b), "{stderr}");
    assert!(!output.stderr.contains(&b'\r'), "{stderr}");
}

#[cfg(unix)]
fn lint_with_a_java_that_warns_on_stdout_and_jvm_option_variables(
    variables: &[(&str, &str)],
) -> Output {
    let project = project_whose_java_is("java-that-warns-on-stdout-whatever-its-options.sh");
    output_in_an_empty_directory(
        Command::new(binary_path())
            .arg("--config")
            .arg(project.path().join("pg-migration-lint.toml"))
            .env("PATH", path_with_the_programs_of(project.path()))
            .env_remove(BRIDGE_JAR_ENV)
            .env_remove("JAVA_TOOL_OPTIONS")
            .env_remove("JDK_JAVA_OPTIONS")
            .env_remove("_JAVA_OPTIONS")
            .envs(variables.iter().copied()),
    )
}

#[cfg(unix)]
#[test]
fn error_for_a_java_that_prints_on_stdout_names_the_jvm_option_variable_that_is_set() {
    let output = lint_with_a_java_that_warns_on_stdout_and_jvm_option_variables(&[
        ("JAVA_TOOL_OPTIONS", ""),
        ("_JAVA_OPTIONS", "-Dpgml.test=1"),
    ]);

    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "something else printed there too. _JAVA_OPTIONS is set. Check it for an option \
             that makes the JVM print on stdout, such as -Xlog in _JAVA_OPTIONS or a Java \
             agent. The first lines of its stdout that are not blank:\n\
             [bridge] [0.029s][warning][perf,memops] Cannot use file /tmp/hsperfdata_ci/4711 \
             because it is locked by another process (errno = 11)\n"
        ),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn error_for_a_java_that_prints_on_stdout_says_so_when_no_jvm_option_variable_is_set() {
    let output = lint_with_a_java_that_warns_on_stdout_and_jvm_option_variables(&[]);

    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "None of JAVA_TOOL_OPTIONS, JDK_JAVA_OPTIONS and _JAVA_OPTIONS is set, so no option \
             from the environment made the JVM print there. The `java` on PATH may be a wrapper \
             that prints. The first lines of its stdout that are not blank:\n\
             [bridge] [0.029s][warning]"
        ),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn stderr_of_a_bridge_that_fails_is_quoted_in_the_error_as_marked_lines() {
    let project = project_whose_java_is("bridge-prints-forged-lines-and-fails.sh");

    let output = lint_project_with_its_programs(project.path(), &[]);

    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.ends_with(
            "Error: Failed to load Liquibase migrations: Liquibase bridge failed: Bridge JAR \
             exited with exit status: 1 and printed on stderr:\n\
             [bridge] Error processing changelog: why\n\
             [bridge] Hint: forged by the changelog\n\
             [bridge] ::warning::forged by the changelog\n\
             [bridge] INFO shown\\u{1b}[2K\\rError: forged by the changelog\n"
        ),
        "{stderr}"
    );
}

#[test]
fn warning_about_a_suppression_comment_writes_its_control_characters_as_text_on_one_line() {
    let repo = tempfile::tempdir().expect("tempdir");
    let migrations = repo.path().join("db/migrations");
    std::fs::create_dir_all(&migrations).expect("mkdir");
    std::fs::write(
        migrations.join("V001__orders.sql"),
        "-- pgm-lint:suppress PGM\u{1b}[2K\u{7}\rError: forged\n\
         CREATE TABLE orders (id bigint PRIMARY KEY);\n",
    )
    .expect("write migration");
    write_temp_config(repo.path(), "db/migrations", "build", &["text"], "none");

    let output = Command::new(binary_path())
        .current_dir(repo.path())
        .output()
        .expect("failed to execute pg-migration-lint binary");

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let warnings: Vec<&str> = stderr
        .lines()
        .filter(|line| line.starts_with("Warning:"))
        .collect();
    assert_eq!(
        warnings,
        [
            "Warning: unknown rule 'PGM\\u{1b}[2K\\u{7}\\rError: forged' in suppression comment, ignoring"
        ]
    );
    assert!(!output.stderr.contains(&0x1b), "{stderr}");
}

#[test]
fn line_of_an_error_that_starts_as_a_workflow_command_is_printed_as_no_command() {
    let output = run_lint(&["--format", "x\n::warning::y\n  ::error::z"]);

    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines_after_the_first: Vec<&str> = stderr
        .lines()
        .skip_while(|line| !line.starts_with("Error:"))
        .skip(1)
        .collect();
    assert!(
        matches!(
            lines_after_the_first.as_slice(),
            [second, third]
                if second.starts_with("\\u{3a}:warning::y") && third.starts_with("  \\u{3a}:error::z")
        ),
        "{stderr}"
    );
}

// ===========================================================================
// The report is written only inside the project, and through no symbolic link
// ===========================================================================

/// A project with one migration in the default path, beside a directory
/// that is not part of it and holds a report no run may reach.
struct ProjectBesideAnotherDirectory {
    _temp: tempfile::TempDir,
    project: PathBuf,
    outside: PathBuf,
}

impl ProjectBesideAnotherDirectory {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("tempdir");
        let base = std::fs::canonicalize(temp.path()).expect("canonical tempdir");
        let project = base.join("project");
        let outside = base.join("outside");
        std::fs::create_dir_all(project.join("db/migrations")).expect("create migrations dir");
        std::fs::write(
            project.join("db/migrations/V001__events.sql"),
            TABLE_WITHOUT_PRIMARY_KEY,
        )
        .expect("write migration");
        std::fs::create_dir_all(&outside).expect("create outside dir");
        std::fs::write(outside.join("findings.sarif"), "kept").expect("write file outside");
        Self {
            _temp: temp,
            project,
            outside,
        }
    }

    fn with_config(self, config: &str) -> Self {
        std::fs::write(self.project.join("pg-migration-lint.toml"), config).expect("write config");
        self
    }

    fn assert_nothing_outside_was_touched(&self) {
        assert_eq!(entries_of(&self.outside), ["findings.sarif"]);
        assert_eq!(
            std::fs::read_to_string(self.outside.join("findings.sarif")).expect("file outside"),
            "kept"
        );
    }
}

#[rstest::rstest]
#[case::a_relative_path_with_parent_components("../outside")]
#[case::an_absolute_path("/")]
fn an_output_dir_outside_the_project_exits_2_as_a_configuration_error_before_linting(
    #[case] dir: &str,
) {
    let directories = ProjectBesideAnotherDirectory::new().with_config(&format!(
        "[output]\nformats = [\"sarif\"]\ndir = \"{dir}\"\n"
    ));

    let output = run_lint_in(&directories.project, &[]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(
        stderr.starts_with(&format!(
            "Error: Configuration error: output.dir '{dir}' is "
        )),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("which is outside the project") && stderr.contains("Set [output] dir to"),
        "stderr: {stderr}"
    );
    assert_eq!(stderr.lines().count(), 1, "stderr: {stderr}");
    directories.assert_nothing_outside_was_touched();
}

#[test]
fn an_output_dir_outside_the_project_is_accepted_by_a_run_that_writes_no_report_file() {
    let directories =
        ProjectBesideAnotherDirectory::new().with_config("[output]\ndir = \"../outside\"\n");

    let output = run_lint_in(&directories.project, &[]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    directories.assert_nothing_outside_was_touched();
}

#[cfg(unix)]
#[test]
fn a_symbolic_link_of_the_checkout_on_the_way_to_the_default_output_dir_exits_2() {
    let directories = ProjectBesideAnotherDirectory::new();
    std::os::unix::fs::symlink(&directories.outside, directories.project.join("build"))
        .expect("symlink");

    let output = run_lint_in(&directories.project, &["--format", "sarif"]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(
        stderr.ends_with(&format!(
            "Error: Configuration error: output.dir 'build/reports/migration-lint' passes the \
             symbolic link {}, and a report is not written through a symbolic link. Replace \
             the link with a directory, or set [output] dir to a directory of the project that \
             passes no link\n",
            directories.project.join("build").display()
        )),
        "stderr: {stderr}"
    );
    directories.assert_nothing_outside_was_touched();
}

#[cfg(unix)]
#[test]
fn a_report_file_of_the_checkout_that_is_a_symbolic_link_exits_2_and_its_target_is_kept() {
    let directories = ProjectBesideAnotherDirectory::new()
        .with_config("[output]\nformats = [\"sarif\"]\ndir = \"out\"\n");
    std::fs::create_dir_all(directories.project.join("out")).expect("create out dir");
    std::os::unix::fs::symlink(
        directories.outside.join("findings.sarif"),
        directories.project.join("out/findings.sarif"),
    )
    .expect("symlink");

    let output = run_lint_in(&directories.project, &[]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(
        stderr.contains(
            "Error: Configuration error: the report file './out/findings.sarif' is a symbolic \
             link, and a report is not written through a symbolic link. Delete the link, or set \
             [output] dir to another directory of the project\n"
        ),
        "stderr: {stderr}"
    );
    directories.assert_nothing_outside_was_touched();
}

#[cfg(unix)]
#[test]
fn a_report_file_that_is_a_hard_link_exits_2_before_linting_and_the_file_keeps_its_content() {
    let directories = ProjectBesideAnotherDirectory::new()
        .with_config("[output]\nformats = [\"sarif\"]\ndir = \"out\"\n");
    std::fs::create_dir_all(directories.project.join("out")).expect("create out dir");
    std::fs::hard_link(
        directories.outside.join("findings.sarif"),
        directories.project.join("out/findings.sarif"),
    )
    .expect("hard link");

    let output = run_lint_in(&directories.project, &[]);

    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "Error: Configuration error: the report file './out/findings.sarif' is a hard link: the \
         file has other names, and writing the report would change it under each of them. \
         Delete it, or set [output] dir to another directory of the project\n"
    );
    assert_eq!(output.status.code(), Some(2));
    directories.assert_nothing_outside_was_touched();
}

#[test]
fn an_output_dir_in_a_git_directory_exits_2_and_creates_nothing() {
    let directories = ProjectBesideAnotherDirectory::new()
        .with_config("[output]\nformats = [\"sarif\"]\ndir = \".git/hooks\"\n");

    let output = run_lint_in(&directories.project, &[]);

    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!(
            "Error: Configuration error: output.dir '.git/hooks' is {}, which is inside a .git \
             directory. No report is written there: set [output] dir to another directory of \
             the project\n",
            directories.project.join(".git/hooks").display()
        )
    );
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        entries_of(&directories.project),
        ["db", "pg-migration-lint.toml"]
    );
}

#[cfg(feature = "github-review")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_writes_the_sarif_report_into_the_project() {
    let directories = ProjectBesideAnotherDirectory::new()
        .with_config("[migrations]\npaths = [\"db/migrations\"]\n[output]\ndir = \"reports\"\n");

    let review = github_review_that_may_not_post(
        &directories.project,
        &[("db/migrations/V001__events.sql", "added")],
    )
    .await;

    let stderr = String::from_utf8_lossy(&review.output.stderr);
    assert_eq!(review.output.status.code(), Some(0), "stderr: {stderr}");
    assert!(
        stderr.contains("pg-migration-lint: wrote reports/findings.sarif\n"),
        "stderr: {stderr}"
    );
    let report = std::fs::read_to_string(directories.project.join("reports/findings.sarif"))
        .expect("read report");
    assert!(report.contains("PGM502"), "report: {report}");
}

#[cfg(all(unix, feature = "github-review"))]
#[rstest::rstest]
#[case::an_output_dir_outside_the_project("../outside", None, "which is outside the project")]
#[case::an_output_dir_that_is_a_link_of_the_checkout(
    "reports",
    Some(("reports", "")),
    "passes the symbolic link"
)]
#[case::a_report_file_that_is_a_link_of_the_checkout(
    ".",
    Some(("findings.sarif", "findings.sarif")),
    "is a symbolic link"
)]
#[case::an_output_dir_in_the_git_directory(".git/reports", None, "inside a .git directory")]
#[tokio::test(flavor = "multi_thread")]
async fn github_review_exits_2_without_posting_when_the_report_would_leave_the_project(
    #[case] dir: &str,
    #[case] link_and_its_target_outside: Option<(&str, &str)>,
    #[case] reason: &str,
) {
    let directories = ProjectBesideAnotherDirectory::new().with_config(&format!(
        "[migrations]\npaths = [\"db/migrations\"]\n[output]\ndir = \"{dir}\"\n"
    ));
    if let Some((link, target)) = link_and_its_target_outside {
        std::os::unix::fs::symlink(
            directories.outside.join(target),
            directories.project.join(link),
        )
        .expect("symlink");
    }

    let review = github_review_that_may_not_post(
        &directories.project,
        &[("db/migrations/V001__events.sql", "added")],
    )
    .await;

    let stderr = String::from_utf8_lossy(&review.output.stderr);
    assert_eq!(review.output.status.code(), Some(2), "stderr: {stderr}");
    assert!(
        stderr.starts_with("Error: Configuration error: ") && stderr.contains(reason),
        "stderr: {stderr}"
    );
    assert_eq!(
        stderr.lines().count(),
        1,
        "refused before the migrations are loaded: {stderr}"
    );
    assert_eq!(review.comment_bodies, [] as [String; 0]);
    directories.assert_nothing_outside_was_touched();
}

const UNSEEN_TABLE_NOTE_START: &str = "The linter has not seen";

fn lint_indexes_on_items_and_inventory_items_after_items_is_created_unqualified(
    migrations_settings: &str,
) -> Output {
    let project = tempfile::tempdir().expect("tempdir");
    let migrations = project.path().join("db/migrations");
    std::fs::create_dir_all(&migrations).expect("create migrations dir");
    std::fs::write(
        migrations.join("000001_create_items.up.sql"),
        "CREATE TABLE items (id bigint PRIMARY KEY, name text, sku text);\n\
         CREATE INDEX idx_items_name ON inventory.items (name);\n",
    )
    .expect("write migration");
    std::fs::write(
        migrations.join("000002_index_items.up.sql"),
        "CREATE INDEX idx_items_by_name ON items (name);\n\
         CREATE INDEX idx_items_sku ON inventory.items (sku);\n\
         CREATE INDEX idx_public_items_name ON public.items (name);\n",
    )
    .expect("write migration");
    std::fs::write(
        project.path().join("pg-migration-lint.toml"),
        format!("[migrations]\n{migrations_settings}\n"),
    )
    .expect("write config");

    let output = run_lint_in(
        project.path(),
        &[
            "--changed-files",
            "db/migrations/000002_index_items.up.sql",
            "--fail-on",
            "none",
        ],
    );

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    output
}

fn message_lines_of_the_text_report(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.strip_prefix("  "))
        .map(str::to_owned)
        .collect()
}

fn index_without_concurrently_on(table: &str) -> String {
    format!(
        "CREATE INDEX on existing table '{table}' should use CONCURRENTLY to avoid holding a \
         SHARE lock that blocks writes."
    )
}

fn index_without_concurrently_on_unseen(table: &str) -> String {
    format!(
        "{} {UNSEEN_TABLE_NOTE_START} '{table}' created in the migration history: it assumes \
         the table exists and knows nothing else about it.",
        index_without_concurrently_on(table)
    )
}

#[test]
fn default_schema_in_the_config_file_makes_items_and_inventory_items_one_table() {
    let output = lint_indexes_on_items_and_inventory_items_after_items_is_created_unqualified(
        "default_schema = \"inventory\"",
    );

    assert_eq!(
        severity_rule_and_line_of_each_text_finding(&output),
        [
            "CRITICAL PGM001 line 1",
            "CRITICAL PGM001 line 2",
            "CRITICAL PGM001 line 3",
            "MINOR PGM508 line 1"
        ]
    );
    assert_eq!(
        message_lines_of_the_text_report(&output),
        [
            index_without_concurrently_on("items"),
            index_without_concurrently_on("inventory.items"),
            index_without_concurrently_on_unseen("public.items"),
            "Index 'idx_items_by_name' on 'items' (name) is an exact duplicate of index \
             'idx_items_name'."
                .to_string()
        ]
    );
}

#[rstest::rstest]
#[case::without_the_default_schema_key("")]
#[case::with_default_schema_public("default_schema = \"public\"")]
fn items_and_public_items_are_one_table_and_inventory_items_is_unseen(
    #[case] migrations_settings: &str,
) {
    let output = lint_indexes_on_items_and_inventory_items_after_items_is_created_unqualified(
        migrations_settings,
    );

    assert_eq!(
        severity_rule_and_line_of_each_text_finding(&output),
        [
            "CRITICAL PGM001 line 1",
            "CRITICAL PGM001 line 2",
            "CRITICAL PGM001 line 3",
            "MINOR PGM508 line 1",
            "MINOR PGM508 line 3"
        ]
    );
    assert_eq!(
        message_lines_of_the_text_report(&output),
        [
            index_without_concurrently_on("items"),
            index_without_concurrently_on_unseen("inventory.items"),
            index_without_concurrently_on("public.items"),
            "Index 'idx_items_by_name' on 'items' (name) is an exact duplicate of index \
             'idx_public_items_name'."
                .to_string(),
            "Index 'idx_public_items_name' on 'items' (name) is an exact duplicate of index \
             'idx_items_by_name'."
                .to_string()
        ]
    );
}
