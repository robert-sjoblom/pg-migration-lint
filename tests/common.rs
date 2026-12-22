//! Integration tests for the full lint pipeline.
#![allow(dead_code)]

use pg_migration_lint::Config;
use pg_migration_lint::changed_files::ChangedFiles;
use pg_migration_lint::config::BRIDGE_JAR_ENV;
use pg_migration_lint::input::MigrationHistory;
use pg_migration_lint::input::goose::GooseLoader;
use pg_migration_lint::input::project_files::ProjectFiles;
use pg_migration_lint::input::sql::SqlLoader;
use pg_migration_lint::paths::RunDirectories;
use pg_migration_lint::pipeline::{LintedFiles, lint_history};
use pg_migration_lint::rules::{Finding, RuleId};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The repository, where the fixtures, the snapshots and the bridge JAR a
/// Maven build leaves are. `cargo test` and nextest name it at run time,
/// nextest as the checkout that an archive of the test binaries is run in;
/// the path compiled in is the build machine's. That one is used when the
/// variable is not set or names a directory without the fixtures, which is
/// not this repository.
pub fn repository_root() -> PathBuf {
    std::env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .filter(|named| named.join("tests/fixtures").is_dir())
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")))
}

/// Return all non-baseline `.sql` filenames in a fixture's migrations dir.
/// V001 is always the baseline (replayed but not linted), so it is excluded.
pub fn changed_files_for(fixture_name: &str) -> Vec<String> {
    let dir = fixture_repos().join(fixture_name).join("migrations");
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
    repository_root().join("tests/fixtures/repos")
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

    lint_loaded_history(history, migrations, changed_filenames, &config)
}

/// [`lint_fixture_run`] on a fixture repo of goose migrations, loaded as
/// `[migrations] strategy = "goose"` loads them.
pub fn lint_goose_fixture_run<S: AsRef<str>>(
    fixture_name: &str,
    changed_filenames: &[S],
    config: &Config,
) -> FixtureRun {
    let migrations = fixture_repos().join(fixture_name).join("migrations");
    let mut config = config.clone();
    config.migrations.strategy = "goose".to_string();
    config.migrations.paths = vec![migrations.clone()];

    let project =
        ProjectFiles::new(&fixture_repos(), None, &config.migrations.paths).expect("roots");
    let history = GooseLoader::new()
        .reading(project)
        .load(&config.migrations.paths)
        .expect("Failed to load fixture");

    lint_loaded_history(history, &migrations, changed_filenames, &config)
}

fn lint_loaded_history<S: AsRef<str>>(
    history: MigrationHistory,
    migrations: &Path,
    changed_filenames: &[S],
    config: &Config,
) -> FixtureRun {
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
        config,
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
        .map(|f| {
            format!(
                "{} {} (line {})",
                f.rule_id,
                f.message.as_str(),
                f.start_line
            )
        })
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

/// The locale every program the tests start runs under, unless a test sets
/// another.
pub const LOCALE_OF_THE_TESTS: &str = "C.UTF-8";

const INHERITED_BY_THE_PROGRAMS_OF_THE_TESTS: [&str; 3] =
    ["PATH", "JAVA_HOME", "LLVM_PROFILE_FILE"];

/// Gives `command` the environment of the tests in place of the one the
/// tests were started in: [`LOCALE_OF_THE_TESTS`], and of the developer's
/// variables only where programs are found, where a `java` on `PATH` that
/// is a launcher finds its JDK, and where a coverage build writes its
/// profile. `HOME` is not among them. Whatever else a test needs, it sets
/// on the command this returns.
pub fn in_the_environment_of_the_tests(command: &mut Command) -> &mut Command {
    command.env_clear().env("LC_ALL", LOCALE_OF_THE_TESTS);
    for variable in INHERITED_BY_THE_PROGRAMS_OF_THE_TESTS {
        if let Some(value) = std::env::var_os(variable) {
            command.env(variable, value);
        }
    }
    command
}

/// The binary with the given arguments, to run in `root`
/// [`in_the_environment_of_the_tests`].
pub fn lint_command_in(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(binary_path());
    in_the_environment_of_the_tests(&mut command)
        .args(args)
        .current_dir(root);
    command
}

/// What the binary of `command` printed and how it ended.
pub fn output_of(command: &mut Command) -> Output {
    command
        .output()
        .expect("failed to execute pg-migration-lint binary")
}

/// Run the binary with the given arguments in `root`.
pub fn run_lint_in(root: &Path, args: &[&str]) -> Output {
    output_of(&mut lint_command_in(root, args))
}

/// A finding as a text report shows it in its heading,
/// `SEVERITY RULE file:line`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextFinding {
    pub severity: String,
    pub rule: String,
    pub file: String,
    pub line: usize,
}

/// Each finding of a text report on stdout, in the order of the report.
///
/// # Panics
///
/// When a line that is neither blank nor indented is not the heading of a
/// finding: a text report holds nothing else. The message holds the stderr
/// of the run.
pub fn text_findings(output: &Output) -> Vec<TextFinding> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with(' '))
        .map(|heading| {
            text_finding_of(heading).unwrap_or_else(|| {
                panic!(
                    "not the heading of a finding: {heading:?}\nstderr of the run:\n{}",
                    String::from_utf8_lossy(&output.stderr)
                )
            })
        })
        .collect()
}

fn text_finding_of(heading: &str) -> Option<TextFinding> {
    let (severity, rest) = heading.split_once(' ')?;
    let (rule, location) = rest.split_once(' ')?;
    let (file, line) = location.rsplit_once(':')?;
    (severity.chars().all(|c| c.is_ascii_uppercase()) && rule.starts_with("PGM")).then_some(())?;
    Some(TextFinding {
        severity: severity.to_string(),
        rule: rule.to_string(),
        file: file.to_string(),
        line: line.trim().parse().ok()?,
    })
}

/// `SEVERITY RULE line N` of each finding of a text report on stdout.
pub fn severity_rule_and_line_of_each_text_finding(output: &Output) -> Vec<String> {
    text_findings(output)
        .into_iter()
        .map(|finding| {
            format!(
                "{} {} line {}",
                finding.severity, finding.rule, finding.line
            )
        })
        .collect()
}

/// The lines of stderr that say how many migration files a run linted.
pub fn linted_files_summaries(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter(|line| line.contains("migration file(s)"))
        .collect()
}

/// A copy of everything under `from` in the directory `to`, which is
/// created when it is not there.
///
/// # Panics
///
/// When `from` holds a symbolic link: no fixture copied this way has one.
pub fn copy_directory(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap_or_else(|e| panic!("create {}: {e}", to.display()));
    let entries =
        std::fs::read_dir(from).unwrap_or_else(|e| panic!("read {}: {e}", from.display()));
    for entry in entries {
        let original = entry
            .unwrap_or_else(|e| panic!("read an entry of {}: {e}", from.display()))
            .path();
        assert!(
            !original.is_symlink(),
            "{} is a symbolic link",
            original.display()
        );
        let copy = to.join(original.file_name().expect("a directory entry has a name"));
        if original.is_dir() {
            copy_directory(&original, &copy);
        } else {
            std::fs::copy(&original, &copy).unwrap_or_else(|e| {
                panic!("copy {} to {}: {e}", original.display(), copy.display())
            });
        }
    }
}

/// A copy of a fixture repo's migrations in a project directory of its own,
/// where a run writes its report beside the migrations: a report is written
/// only inside the project, and the fixture itself must stay as it is.
pub fn copy_of_the_fixture(fixture_name: &str) -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("tempdir");
    copy_directory(
        &fixture_repos().join(fixture_name).join("migrations"),
        &project.path().join("migrations"),
    );
    project
}

/// Where a Maven build of `bridge/` leaves the JAR, from [`repository_root`].
pub const BRIDGE_JAR_OF_A_MAVEN_BUILD: &str = "bridge/target/liquibase-bridge-1.0.0.jar";

/// The Liquibase bridge JAR the tests behind the `bridge-tests` feature run:
/// the one [`BRIDGE_JAR_ENV`] names when it is set and not empty, the
/// variable the linter reads for an installed JAR, else
/// [`BRIDGE_JAR_OF_A_MAVEN_BUILD`]. The path is absolute: a relative value
/// of the variable is resolved against [`repository_root`], so that it
/// names the same file to a linter that a test runs in a temporary
/// directory.
///
/// # Panics
///
/// When no file is at the path, naming the variable to set and whether it
/// was set.
pub fn bridge_jar_path() -> PathBuf {
    let named = std::env::var_os(BRIDGE_JAR_ENV).filter(|path| !path.is_empty());
    let jar = repository_root().join(
        named
            .as_deref()
            .map_or(Path::new(BRIDGE_JAR_OF_A_MAVEN_BUILD), Path::new),
    );
    assert!(
        jar.is_file(),
        "The tests behind the bridge-tests feature found no bridge JAR at {} ({}). Set \
         {BRIDGE_JAR_ENV} to the path of the JAR, or build it at {BRIDGE_JAR_OF_A_MAVEN_BUILD} \
         (see bridge/README.md).",
        jar.display(),
        match named {
            Some(_) => format!("set by the environment variable {BRIDGE_JAR_ENV}"),
            None => format!("{BRIDGE_JAR_ENV} is not set"),
        }
    );
    jar
}

#[cfg(all(feature = "bridge-tests", target_os = "linux"))]
mod jvm_options_removed_before_main {
    include!("included/jvm_options_removed_before_main.rs");
}

/// The `[liquibase]` key that names the bridge as the way to load a
/// changelog. `bridge` is the only strategy and the default, so a config
/// with the key and one without it are read the same.
pub const BRIDGE_STRATEGY: &str = "strategy = \"bridge\"\n";

/// Writes `pg-migration-lint.toml` into `directory`: a Liquibase project
/// whose changelog is `master_changelog`, read through [`bridge_jar_path`].
/// `liquibase_keys_and_later_tables` follows `bridge_jar_path` in the
/// `[liquibase]` table.
pub fn write_bridge_config(
    directory: &Path,
    master_changelog: &str,
    liquibase_keys_and_later_tables: &str,
) {
    std::fs::write(
        directory.join("pg-migration-lint.toml"),
        format!(
            "[migrations]\n\
             paths = [{master_changelog:?}]\n\
             strategy = \"liquibase\"\n\
             [liquibase]\n\
             bridge_jar_path = {:?}\n\
             {liquibase_keys_and_later_tables}",
            bridge_jar_path()
        ),
    )
    .expect("write config");
}
