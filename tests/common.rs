//! Integration tests for the full lint pipeline.
#![allow(dead_code)]

use pg_migration_lint::Config;
use pg_migration_lint::changed_files::ChangedFiles;
use pg_migration_lint::input::project_files::ProjectFiles;
use pg_migration_lint::input::sql::SqlLoader;
use pg_migration_lint::paths::RunDirectories;
use pg_migration_lint::pipeline::{LintedFiles, lint_history};
use pg_migration_lint::rules::{Finding, RuleId};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Return all non-baseline `.sql` filenames in a fixture's migrations dir.
/// V001 is always the baseline (replayed but not linted), so it is excluded.
pub fn changed_files_for(fixture_name: &str) -> Vec<String> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/repos")
        .join(fixture_name)
        .join("migrations");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("read fixture dir {}: {e}", dir.display()))
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().to_string_lossy().into_owned();
            if name.ends_with(".sql") && !name.starts_with("V001") {
                Some(name)
            } else {
                None
            }
        })
        .collect();
    names.sort();
    names
}

/// The directory of all fixture repos.
pub fn fixture_repos() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/repos")
}

fn rule(rule_id: &str) -> RuleId {
    RuleId::lint_rules()
        .find(|rule| rule.as_str() == rule_id)
        .unwrap_or_else(|| panic!("{rule_id} is not a lint rule"))
}

/// The default configuration with every lint rule enabled, also those that
/// are off by default.
pub fn every_rule() -> Config {
    let mut config = Config::default();
    config.rules.enabled = RuleId::lint_rules().collect();
    config
}

/// [`every_rule`] without `rule_ids`.
pub fn every_rule_except(rule_ids: &[&str]) -> Config {
    let mut config = every_rule();
    config.rules.disabled = rule_ids.iter().map(|id| rule(id)).collect();
    config
        .rules
        .enabled
        .retain(|id| !config.rules.disabled.contains(id));
    config
}

/// The default configuration with `rule_ids` as the only enabled rules.
pub fn only_rules(rule_ids: &[&str]) -> Config {
    let only: Vec<RuleId> = rule_ids.iter().map(|id| rule(id)).collect();
    let mut config = Config::default();
    config.rules.disabled = RuleId::lint_rules()
        .filter(|id| !only.contains(id))
        .collect();
    config.rules.enabled = only;
    config
}

/// The findings of a fixture run and the warnings a run of the binary
/// prints on stderr from `lint_history`.
pub struct FixtureRun {
    pub findings: Vec<Finding>,
    pub warnings: Vec<String>,
    pub linted_files: LintedFiles,
}

/// Runs `lint_history`, the function the binary runs, on a fixture repo
/// under `config`, whose `migrations.paths` is set to the fixture's
/// migrations directory. `changed_filenames` are files of that directory;
/// when empty, all files are linted.
///
/// # Panics
///
/// When a changed file is warned about because it matches no migration, so
/// that a misspelt file name does not make a test lint nothing.
pub fn lint_fixture<S: AsRef<str>>(
    fixture_name: &str,
    changed_filenames: &[S],
    config: &Config,
) -> Vec<Finding> {
    lint_fixture_run(fixture_name, changed_filenames, config).findings
}

/// [`lint_fixture`] with `rule_ids` as the only enabled rules.
pub fn lint_fixture_rules<S: AsRef<str>>(
    fixture_name: &str,
    changed_filenames: &[S],
    rule_ids: &[&str],
) -> Vec<Finding> {
    lint_fixture(fixture_name, changed_filenames, &only_rules(rule_ids))
}

/// [`lint_fixture`] that also returns the warnings.
pub fn lint_fixture_run<S: AsRef<str>>(
    fixture_name: &str,
    changed_filenames: &[S],
    config: &Config,
) -> FixtureRun {
    let migrations = fixture_repos().join(fixture_name).join("migrations");
    lint_migrations(&migrations, changed_filenames, config)
}

/// [`lint_fixture_run`] on any migrations directory. The project the loader
/// reads from is the directory of all fixture repos, because `suppressed`
/// links to the baseline of `all-rules`, and `migrations`.
pub fn lint_migrations<S: AsRef<str>>(
    migrations: &Path,
    changed_filenames: &[S],
    config: &Config,
) -> FixtureRun {
    let mut config = config.clone();
    config.migrations.paths = vec![migrations.to_path_buf()];

    let transaction_mode = config
        .migrations
        .plain_sql_transaction_mode()
        .expect("transaction mode");
    let project =
        ProjectFiles::new(&fixture_repos(), None, &config.migrations.paths).expect("roots");
    let history = SqlLoader::new(transaction_mode)
        .reading(project)
        .load(&config.migrations.paths)
        .expect("Failed to load fixture");

    let directories = RunDirectories::new(&fixture_repos(), None);
    let changed_files: Vec<PathBuf> = changed_filenames
        .iter()
        .map(|file| migrations.join(file.as_ref()))
        .collect();
    let changed_files = (!changed_files.is_empty())
        .then(|| ChangedFiles::given_on_the_command_line(&changed_files, &directories));

    let mut warnings = Vec::new();
    let run = lint_history(
        history,
        &config,
        &directories,
        changed_files.as_ref(),
        &mut |warning| warnings.push(warning.to_string()),
    );
    assert!(
        run.unmatched_changed_files.is_empty(),
        "changed files that match no migration: {:?}",
        run.unmatched_changed_files
    );

    FixtureRun {
        findings: run.findings,
        warnings,
        linted_files: run.linted_files,
    }
}

/// Helper: format findings for debug output in assertion messages.
pub fn format_findings(findings: &[Finding]) -> String {
    findings
        .iter()
        .map(|f| format!("{} {} (line {})", f.rule_id, f.message, f.start_line))
        .collect::<Vec<_>>()
        .join("\n  ")
}

/// Normalize finding paths for snapshot stability across machines.
///
/// Strips the machine-specific prefix from each finding's file path, keeping
/// only the portion starting from `repos/{fixture_name}/...`.
pub fn normalize_findings(findings: Vec<Finding>, fixture_name: &str) -> Vec<Finding> {
    let marker = format!("repos/{}/", fixture_name);
    findings
        .into_iter()
        .map(|mut f| {
            let path_str = f.file.to_string_lossy().to_string();
            if let Some(pos) = path_str.find(&marker) {
                f.file = std::path::PathBuf::from(&path_str[pos..]);
            }
            f
        })
        .collect()
}

/// Locate the compiled binary built by `cargo test`. A nextest archive run
/// on another machine names it at run time; the path compiled in is the
/// build machine's.
pub fn binary_path() -> PathBuf {
    std::env::var_os("CARGO_BIN_EXE_pg-migration-lint")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_pg-migration-lint")))
}

/// Run the binary with the given arguments in `root`.
pub fn run_lint_in(root: &Path, args: &[&str]) -> Output {
    Command::new(binary_path())
        .args(args)
        .current_dir(root)
        .output()
        .expect("failed to execute pg-migration-lint binary")
}

/// `SEVERITY RULE line N` of each finding of a text report on stdout.
pub fn severity_rule_and_line_of_each_text_finding(output: &Output) -> Vec<String> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let (severity, rest) = line.split_once(' ')?;
            let (rule, location) = rest.split_once(' ')?;
            let (_, line_number) = location.rsplit_once(':')?;
            (severity.chars().all(|c| c.is_ascii_uppercase()) && rule.starts_with("PGM"))
                .then(|| format!("{severity} {rule} line {line_number}"))
        })
        .collect()
}

/// A copy of a fixture repo's migrations in a project directory of its own,
/// where a run writes its report beside the migrations: a report is written
/// only inside the project, and the fixture itself must stay as it is.
pub fn copy_of_the_fixture(fixture_name: &str) -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("tempdir");
    let migrations = project.path().join("migrations");
    std::fs::create_dir_all(&migrations).expect("create migrations dir");
    let fixture = fixture_repos().join(fixture_name).join("migrations");
    for entry in std::fs::read_dir(fixture).expect("read fixture") {
        let entry = entry.expect("fixture entry");
        std::fs::copy(entry.path(), migrations.join(entry.file_name())).expect("copy migration");
    }
    project
}
