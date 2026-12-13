//! Liquibase Bridge Jar loader
//!
//! Strategy 1: Shell out to `java -jar <bridge_jar_path> --changelog <path>`,
//! with one `--search-path <dir>` per configured resource root, and parse the
//! JSON output to produce `RawMigrationUnit`s.
//!
//! The bridge jar is a small Java program that embeds Liquibase and produces
//! JSON with exact changeset-to-SQL-to-line mapping.

use crate::config::{
    BRIDGE_JAR_ENV, BridgeJarSource, LIQUIBASE_STRATEGIES, LiquibaseConfig, unknown_value_message,
};
use crate::input::LoadError;
use crate::input::RawMigrationUnit;
use crate::input::TransactionMode;
use crate::input::liquibase_search_paths::{
    locate_changelog, resolve_source_paths_in_search_paths,
};
use crate::input::liquibase_updatesql::LIQUIBASE_NOT_STARTED;
use serde::Deserialize;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Start of the error for a bridge JAR that is not at the configured path.
const JAR_NOT_FOUND: &str = "Bridge JAR not found";

/// Start of the error for a `java` that could not be started.
const JAVA_NOT_STARTED: &str = "Failed to execute java";

const JAVA_PROGRAM: &str = "java";

/// The error for a `java` that could not be started. A `java` that is not
/// on PATH gets the fix instead of the operating system's "No such file".
fn java_not_started_message(error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        format!(
            "{JAVA_NOT_STARTED}: no `java` was found on PATH. The Liquibase bridge JAR needs \
             a Java runtime: install one, or in GitHub Actions add an actions/setup-java \
             step before the lint step (GitHub-hosted Ubuntu runners already have Java)."
        )
    } else {
        format!("{JAVA_NOT_STARTED}: {error}")
    }
}

/// Loader that uses the Liquibase bridge JAR to extract migration SQL.
///
/// The bridge jar embeds Liquibase and produces structured JSON output
/// mapping changesets to their SQL statements with line numbers.
pub struct BridgeLoader {
    /// Path to the bridge JAR file.
    pub jar_path: PathBuf,
    /// Resource roots the bridge resolves the changelog and its includes
    /// against. Empty: the directory of the changelog is the only root.
    pub search_paths: Vec<PathBuf>,
}

/// A single changeset entry from the bridge JAR JSON output.
#[derive(Debug, Deserialize)]
struct BridgeChangeset {
    changeset_id: String,
    sql: String,
    xml_file: String,
    /// The search path the bridge found `xml_file` in, as it was passed.
    /// Absent: the bridge was given no search paths, or does not know them.
    /// `Some(None)` (JSON `null`): no search path has the file.
    #[serde(default, deserialize_with = "present")]
    search_path: Option<Option<String>>,
    #[serde(default = "default_xml_line")]
    xml_line: usize,
    #[serde(default = "default_run_in_transaction")]
    run_in_transaction: bool,
}

fn present<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

fn default_xml_line() -> usize {
    1
}

fn default_run_in_transaction() -> bool {
    true
}

impl BridgeLoader {
    /// Create a new BridgeLoader with the given JAR path.
    pub fn new(jar_path: PathBuf) -> Self {
        Self {
            jar_path,
            search_paths: Vec::new(),
        }
    }

    /// Create a new BridgeLoader that resolves changelogs against `search_paths`.
    pub fn with_search_paths(jar_path: PathBuf, search_paths: Vec<PathBuf>) -> Self {
        Self {
            jar_path,
            search_paths,
        }
    }

    /// Load migration units from a single changelog file using the bridge JAR.
    ///
    /// Shells out to `java -jar <jar_path> --changelog <changelog_path>`, plus
    /// `--search-path <dir>` for each search path, and parses the resulting
    /// JSON array of changeset entries.
    ///
    /// Without search paths each unit's `source_file` is the path Liquibase
    /// reports, relative to the changelog's directory. With them it is the
    /// file on disk: under the search path the bridge found it in, or, for a
    /// file no search path has (a `logicalFilePath`), under the one that
    /// contains the changelog.
    ///
    /// # Errors
    ///
    /// With search paths, [`LoadError::Config`] when the changelog is under
    /// none of them, and [`LoadError::OlderBridgeJar`] when the bridge's
    /// output does not name search paths, or when it fails as a bridge that
    /// does not know them: the JAR is older than this release and ignored
    /// them. [`LoadError::ChangelogRefused`] when the bridge refused the
    /// changelog ([`refusal_of_bridge`]).
    pub fn load(&self, changelog_path: &Path) -> Result<Vec<RawMigrationUnit>, LoadError> {
        self.load_with_java(JAVA_PROGRAM, changelog_path)
    }

    fn load_with_java(
        &self,
        java_program: &str,
        changelog_path: &Path,
    ) -> Result<Vec<RawMigrationUnit>, LoadError> {
        if !self.jar_path.exists() {
            return Err(LoadError::BridgeError {
                message: format!("{JAR_NOT_FOUND} at: {}", self.jar_path.display()),
            });
        }
        let changelog_root = if self.search_paths.is_empty() {
            None
        } else {
            Some(locate_changelog(changelog_path, &self.search_paths)?.root)
        };

        let output = Command::new(java_program)
            .arg("-jar")
            .arg(&self.jar_path)
            .arg("--changelog")
            .arg(changelog_path)
            .args(
                self.search_paths
                    .iter()
                    .flat_map(|root| [OsStr::new("--search-path"), root.as_os_str()]),
            )
            .output()
            .map_err(|error| LoadError::BridgeError {
                message: java_not_started_message(&error),
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(failure_of_exited_bridge(
                output.status.code(),
                &output.status.to_string(),
                &stderr,
                changelog_path,
                !self.search_paths.is_empty(),
            ));
        }

        // Forward any bridge warnings (e.g., skipped changesets) to stderr
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !stderr.is_empty() {
            eprint!("{}", stderr);
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let changesets = parse_bridge_changesets(&stdout)?;
        match changelog_root {
            None => Ok(changesets.into_iter().map(unit_as_reported).collect()),
            Some(changelog_root) => {
                units_on_disk_under_search_paths(changesets, &changelog_root, &self.jar_path)
            }
        }
    }
}

/// The exit status of a bridge that refused its changelog
/// (`REFUSED_EXIT_STATUS` in the bridge). The bridge's own code exits with
/// it for nothing else, and a bridge from before the refusals existed never
/// does. A JVM or a `java` wrapper can exit with it for reasons of its own
/// (`-XX:+ExitOnOutOfMemoryError`), so the status alone is not a refusal:
/// see [`refusal_of_bridge`].
const BRIDGE_REFUSED_EXIT_STATUS: i32 = 3;

/// What a bridge that refused its changelog printed about it: `stderr` from
/// the first line that reports the failure as a bridge does, without what
/// the JVM printed before it. `None` unless the bridge both exited with
/// [`BRIDGE_REFUSED_EXIT_STATUS`] and printed such a line.
fn refusal_of_bridge(exit_code: Option<i32>, stderr: &str) -> Option<&str> {
    if exit_code != Some(BRIDGE_REFUSED_EXIT_STATUS) {
        return None;
    }
    let mut line_start = 0;
    for line in stderr.split_inclusive('\n') {
        if line.starts_with(BRIDGE_REPORTS_ITS_FAILURE) {
            return Some(&stderr[line_start..]);
        }
        line_start += line.len();
    }
    None
}

/// The error for a bridge that exited with a failure:
/// [`LoadError::ChangelogRefused`] when it refused `changelog`, and what
/// [`bridge_failure`] makes of it otherwise.
fn failure_of_exited_bridge(
    exit_code: Option<i32>,
    status: &str,
    stderr: &str,
    changelog: &Path,
    search_paths_configured: bool,
) -> LoadError {
    match refusal_of_bridge(exit_code, stderr) {
        Some(refusal) => changelog_refused(changelog, refusal),
        None => bridge_failure(status, stderr, search_paths_configured),
    }
}

/// The error for a bridge that refused `changelog`, with what it printed
/// about the refusal.
fn changelog_refused(changelog: &Path, refusal: &str) -> LoadError {
    LoadError::ChangelogRefused {
        message: format!(
            "The Liquibase bridge refused the changelog {}: {}\n\
             A changelog the bridge refuses is not handed to liquibase update-sql.",
            changelog.display(),
            refusal.trim_end()
        ),
    }
}

/// Start of the stderr line a bridge that knows search paths prints when a
/// run with them fails (`SEARCH_PATHS_LINE_START` in the bridge).
const BRIDGE_NAMES_ITS_SEARCH_PATHS: &str = "Search paths: ";

/// Start of the stderr line every bridge prints when it fails on a changelog,
/// the bridges from before search paths existed included.
const BRIDGE_REPORTS_ITS_FAILURE: &str = "Error processing changelog: ";

/// How [`LoadError::BridgeError`] starts its message. An older JAR's failure
/// starts the same way.
const BRIDGE_FAILED: &str = "Liquibase bridge failed: ";

/// Whether `stderr` is that of a bridge from before search paths existed: it
/// reports its failure as a bridge does, and does not name the search paths
/// it was given. A JVM that never ran the bridge (a corrupt JAR, no memory)
/// prints neither line, and a bridge that knows search paths prints both.
fn failed_as_a_bridge_without_search_paths(stderr: &str) -> bool {
    let has_line = |start: &str| stderr.lines().any(|line| line.starts_with(start));
    has_line(BRIDGE_REPORTS_ITS_FAILURE) && !has_line(BRIDGE_NAMES_ITS_SEARCH_PATHS)
}

/// The error for a bridge that exited with a failure:
/// [`LoadError::OlderBridgeJar`] when search paths are configured and the
/// bridge failed as one that does not know them, with the reason said after
/// what it printed.
fn bridge_failure(status: &str, stderr: &str, search_paths_configured: bool) -> LoadError {
    let failure = format!("Bridge JAR exited with status {status}: {stderr}");
    if search_paths_configured && failed_as_a_bridge_without_search_paths(stderr) {
        LoadError::OlderBridgeJar {
            message: format!(
                "{BRIDGE_FAILED}{failure}\n\
                 liquibase.search_paths is set, but this bridge JAR ignored it: the JAR is \
                 older than this release of pg-migration-lint. Replace it with the \
                 liquibase-bridge.jar of this release."
            ),
        }
    } else {
        LoadError::BridgeError { message: failure }
    }
}

/// The stderr warning for an `auto` run that `update-sql` completed after
/// the bridge failed as a JAR from before search paths existed, so the
/// fallback and its cause do not pass unseen.
fn fell_back_from_an_older_jar_warning(
    bridge_failure: &LoaderFailure,
    config: &LiquibaseConfig,
) -> Option<String> {
    let LoaderFailure::Failed(LoadError::OlderBridgeJar { .. }) = bridge_failure else {
        return None;
    };
    let jar = config.bridge_jar_path.as_ref()?;
    Some(format!(
        "Warning: liquibase.search_paths is set and the bridge JAR at {} ignored it: the JAR is \
         older than this release of pg-migration-lint. The changelogs were loaded with liquibase \
         update-sql instead; replace the JAR with the one of this release to use the bridge.",
        jar.display()
    ))
}

fn parse_bridge_changesets(json_str: &str) -> Result<Vec<BridgeChangeset>, LoadError> {
    serde_json::from_str(json_str).map_err(|e| LoadError::BridgeError {
        message: format!("Failed to parse bridge JSON: {}", e),
    })
}

fn unit_as_reported(changeset: BridgeChangeset) -> RawMigrationUnit {
    RawMigrationUnit {
        id: changeset.changeset_id,
        sql: changeset.sql,
        source_file: PathBuf::from(changeset.xml_file),
        source_line_offset: changeset.xml_line,
        transaction_mode: TransactionMode::from_run_in_transaction(changeset.run_in_transaction),
    }
}

/// The units of a bridge that was given search paths, each with the file on
/// disk as its `source_file`: under the search path the bridge names, or
/// under `changelog_root` when the bridge says that no search path has the
/// file.
fn units_on_disk_under_search_paths(
    changesets: Vec<BridgeChangeset>,
    changelog_root: &Path,
    jar_path: &Path,
) -> Result<Vec<RawMigrationUnit>, LoadError> {
    changesets
        .into_iter()
        .map(|mut changeset| {
            let root = match changeset.search_path.take() {
                Some(Some(found_in)) => PathBuf::from(found_in),
                Some(None) => changelog_root.to_path_buf(),
                None => {
                    return Err(LoadError::OlderBridgeJar {
                        message: format!(
                            "Configuration error: liquibase.search_paths is set, but the bridge \
                             JAR at {} does not report search paths: it is older than this \
                             release of pg-migration-lint and ignored them. Replace it with the \
                             liquibase-bridge.jar of this release",
                            jar_path.display()
                        ),
                    });
                }
            };
            let mut unit = unit_as_reported(changeset);
            if unit.source_file.is_relative() {
                unit.source_file = root.join(&unit.source_file);
            }
            Ok(unit)
        })
        .collect()
}

/// Parse the JSON output from the bridge JAR into `RawMigrationUnit`s.
///
/// The JSON is expected to be an array of changeset objects, each containing
/// the changeset ID, SQL text, source file, line number, and transaction mode.
pub fn parse_bridge_json(json_str: &str) -> Result<Vec<RawMigrationUnit>, LoadError> {
    Ok(parse_bridge_changesets(json_str)?
        .into_iter()
        .map(unit_as_reported)
        .collect())
}

/// Resolve relative `source_file` paths in migration units against a base directory.
///
/// The bridge JAR and `update-sql` strategies return `source_file` paths relative to the
/// changelog's parent directory. This function joins those relative paths with `base_dir`
/// so that downstream code (suppression reading, output) can find the actual files.
/// Absolute paths are left unchanged.
pub fn resolve_source_paths(units: &mut [RawMigrationUnit], base_dir: &Path) {
    for unit in units {
        if unit.source_file.is_relative() {
            unit.source_file = base_dir.join(&unit.source_file);
        }
    }
}

/// Load Liquibase migrations using the configured strategy.
///
/// Strategy selection:
/// - `"bridge"`: Use bridge JAR only, fail if unavailable.
/// - `"update-sql"`: Use `liquibase update-sql` only.
/// - `"auto"` (default): Try bridge -> update-sql in order.
///
/// The `paths` parameter should contain paths to changelog files. With
/// `config.search_paths`, a changelog under none of them is a configuration
/// error before any loader runs, so `auto` does not report it once per loader.
pub fn load_liquibase(
    config: &LiquibaseConfig,
    paths: &[PathBuf],
) -> Result<Vec<RawMigrationUnit>, LoadError> {
    if !config.search_paths.is_empty() {
        for path in paths {
            locate_changelog(path, &config.search_paths)?;
        }
    }

    let strategy = config.strategy.as_str();

    match strategy {
        "bridge" => load_with_bridge(config, paths),
        "update-sql" => load_with_updatesql(config, paths),
        "auto" => load_auto(config, paths),
        other => Err(LoadError::Config {
            message: unknown_value_message("liquibase.strategy", other, &LIQUIBASE_STRATEGIES),
        }),
    }
}

/// Try bridge -> update-sql in order. When neither succeeds, the error
/// carries the reason each one failed, or says that it was not configured.
fn load_auto(
    config: &LiquibaseConfig,
    paths: &[PathBuf],
) -> Result<Vec<RawMigrationUnit>, LoadError> {
    load_auto_with(
        config,
        || load_with_bridge(config, paths),
        || load_with_updatesql(config, paths),
    )
}

/// [`load_auto`] over the two loaders. `update-sql` stands in for a bridge
/// that could not run or could not read the changelogs. It is not tried
/// after a bridge that refused one ([`LoadError::ChangelogRefused`]): the
/// Liquibase CLI would do what the bridge refused to.
fn load_auto_with(
    config: &LiquibaseConfig,
    bridge: impl FnOnce() -> Result<Vec<RawMigrationUnit>, LoadError>,
    updatesql: impl FnOnce() -> Result<Vec<RawMigrationUnit>, LoadError>,
) -> Result<Vec<RawMigrationUnit>, LoadError> {
    let bridge_failure = match attempt_if_configured(&config.bridge_jar_path, bridge) {
        Ok(units) => return Ok(units),
        Err(LoaderFailure::Failed(refusal @ LoadError::ChangelogRefused { .. })) => {
            return Err(refusal);
        }
        Err(failure) => failure,
    };
    let updatesql_failure = match attempt_if_configured(&config.binary_path, updatesql) {
        Ok(units) => {
            if let Some(warning) = fell_back_to_update_sql_warning(&bridge_failure, config) {
                eprintln!("{warning}");
            }
            return Ok(units);
        }
        Err(failure) => failure,
    };

    Err(auto_strategy_error(&bridge_failure, &updatesql_failure))
}

/// The one stderr warning for an `auto` run that `update-sql` completed
/// after the bridge failed, or none when the failure needs no word. A JAR
/// from before search paths existed gets the warning that says so, also when
/// [`BRIDGE_JAR_ENV`] names it: that names the cause and its fix.
fn fell_back_to_update_sql_warning(
    bridge_failure: &LoaderFailure,
    config: &LiquibaseConfig,
) -> Option<String> {
    fell_back_from_an_older_jar_warning(bridge_failure, config)
        .or_else(|| installed_jar_not_used_warning(bridge_failure, config))
}

/// The stderr warning for an `auto` run that `update-sql` completed after
/// the bridge JAR that [`BRIDGE_JAR_ENV`] names failed, so a JAR that was
/// installed for the run is not left unused without a word.
fn installed_jar_not_used_warning(
    bridge_failure: &LoaderFailure,
    config: &LiquibaseConfig,
) -> Option<String> {
    if config.bridge_jar_source != BridgeJarSource::Environment {
        return None;
    }
    let LoaderFailure::Failed(failure) = bridge_failure else {
        return None;
    };
    let jar = config.bridge_jar_path.as_ref()?;
    let jar_is_missing = matches!(
        failure,
        LoadError::BridgeError { message } if message.starts_with(JAR_NOT_FOUND)
    );
    let why = if jar_is_missing {
        "is not there".to_string()
    } else {
        format!(
            "was not used: {}",
            bridge_failure.describe("bridge_jar_path")
        )
    };
    Some(format!(
        "Warning: the bridge JAR that {BRIDGE_JAR_ENV} names, {}, {why}\n\
         The changelogs were loaded with liquibase update-sql instead. Set strategy = \"bridge\" \
         under [liquibase] to make a bridge that fails an error.",
        jar.display(),
    ))
}

/// A missing JAR's error with the environment variable that named its path,
/// as the path is then in no file the reader can look at.
fn naming_the_variable_behind_a_missing_jar(
    error: LoadError,
    source: BridgeJarSource,
) -> LoadError {
    match error {
        LoadError::BridgeError { message }
            if source == BridgeJarSource::Environment && message.starts_with(JAR_NOT_FOUND) =>
        {
            LoadError::BridgeError {
                message: format!("{message} ({source})"),
            }
        }
        other => other,
    }
}

/// Why one loader of the `auto` strategy produced nothing.
#[derive(Debug)]
enum LoaderFailure {
    /// The setting the loader needs is absent, so it was not tried.
    NotConfigured,
    /// The loader was tried and failed.
    Failed(LoadError),
}

impl LoaderFailure {
    /// The failure as lines under the loader's name: a loader's stderr has
    /// many lines, and its trailing newlines are dropped.
    fn describe(&self, setting: &str) -> String {
        let text = match self {
            Self::NotConfigured => format!("not tried, {setting} is not configured"),
            Self::Failed(LoadError::BridgeError { message }) => message.clone(),
            Self::Failed(LoadError::OlderBridgeJar { message }) => message
                .strip_prefix(BRIDGE_FAILED)
                .unwrap_or(message)
                .to_string(),
            Self::Failed(error) => error.to_string(),
        };
        indent_continuation_lines(text.trim_end())
    }

    /// False when the loader's program ran and failed, which a missing JRE
    /// or setting does not explain.
    fn never_started(&self) -> bool {
        const NOT_STARTED: [&str; 3] = [JAR_NOT_FOUND, JAVA_NOT_STARTED, LIQUIBASE_NOT_STARTED];
        match self {
            Self::NotConfigured => true,
            Self::Failed(LoadError::BridgeError { message }) => NOT_STARTED
                .iter()
                .any(|not_started| message.starts_with(not_started)),
            Self::Failed(_) => false,
        }
    }
}

fn indent_continuation_lines(text: &str) -> String {
    let mut lines = text.lines();
    let mut indented = lines.next().unwrap_or_default().to_string();
    for line in lines {
        indented.push('\n');
        if !line.trim().is_empty() {
            indented.push_str("    ");
            indented.push_str(line);
        }
    }
    indented
}

fn attempt_if_configured<T>(
    setting: &Option<T>,
    load: impl FnOnce() -> Result<Vec<RawMigrationUnit>, LoadError>,
) -> Result<Vec<RawMigrationUnit>, LoaderFailure> {
    if setting.is_none() {
        return Err(LoaderFailure::NotConfigured);
    }
    load().map_err(LoaderFailure::Failed)
}

/// A configuration error, with a hint about the JRE and the two settings,
/// only when neither loader's program ran. Once one ran, what it reported
/// is the cause.
fn auto_strategy_error(bridge: &LoaderFailure, updatesql: &LoaderFailure) -> LoadError {
    let message = format!(
        "Liquibase strategy 'auto' failed: neither the bridge JAR nor update-sql succeeded.\n  \
         bridge: {}\n  update-sql: {}",
        bridge.describe("bridge_jar_path"),
        updatesql.describe("binary_path"),
    );

    if bridge.never_started() && updatesql.never_started() {
        LoadError::Config {
            message: format!(
                "{message}\n\
                 Ensure a JRE is available and either bridge_jar_path or binary_path is configured."
            ),
        }
    } else {
        LoadError::BridgeError { message }
    }
}

/// Load using the bridge JAR strategy.
fn load_with_bridge(
    config: &LiquibaseConfig,
    paths: &[PathBuf],
) -> Result<Vec<RawMigrationUnit>, LoadError> {
    let jar_path = config
        .bridge_jar_path
        .as_ref()
        .ok_or_else(|| LoadError::Config {
            message: "bridge_jar_path is required for 'bridge' strategy".to_string(),
        })?;

    let loader = BridgeLoader::with_search_paths(jar_path.clone(), config.search_paths.clone());
    load_each_changelog(paths, |path| {
        let mut units = loader.load(path).map_err(|error| {
            naming_the_variable_behind_a_missing_jar(error, config.bridge_jar_source)
        })?;
        if config.search_paths.is_empty() {
            resolve_source_paths(&mut units, directory_of(path));
        }
        Ok(units)
    })
}

fn directory_of(changelog: &Path) -> &Path {
    changelog.parent().unwrap_or_else(|| Path::new("."))
}

fn load_each_changelog(
    paths: &[PathBuf],
    load: impl Fn(&Path) -> Result<Vec<RawMigrationUnit>, LoadError>,
) -> Result<Vec<RawMigrationUnit>, LoadError> {
    let mut all_units = Vec::new();
    for path in paths {
        all_units.extend(load(path)?);
    }
    Ok(all_units)
}

/// Load using the `liquibase update-sql` strategy.
fn load_with_updatesql(
    config: &LiquibaseConfig,
    paths: &[PathBuf],
) -> Result<Vec<RawMigrationUnit>, LoadError> {
    let binary_path = config
        .binary_path
        .as_ref()
        .ok_or_else(|| LoadError::Config {
            message: "binary_path is required for 'update-sql' strategy".to_string(),
        })?;

    let loader = super::liquibase_updatesql::UpdateSqlLoader {
        binary_path: binary_path.clone(),
        properties_file: config.properties_file.clone(),
        search_paths: config.search_paths.clone(),
    };
    load_each_changelog(paths, |path| {
        let mut units = loader.load(path)?;
        if config.search_paths.is_empty() {
            resolve_source_paths(&mut units, directory_of(path));
        } else {
            let changelog = locate_changelog(path, &config.search_paths)?;
            resolve_source_paths_in_search_paths(&mut units, &config.search_paths, &changelog.root);
        }
        Ok(units)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_valid_bridge_json() {
        let json = r#"[
            {
                "changeset_id": "20240315-1",
                "author": "robert",
                "sql": "CREATE TABLE orders (id integer PRIMARY KEY, status text);",
                "xml_file": "db/changelog/20240315-create-orders.xml",
                "xml_line": 5,
                "run_in_transaction": true
            },
            {
                "changeset_id": "20240316-1",
                "author": "robert",
                "sql": "ALTER TABLE orders ADD COLUMN total numeric(10,2);",
                "xml_file": "db/changelog/20240316-alter-orders.xml",
                "xml_line": 3,
                "run_in_transaction": false
            }
        ]"#;

        let units = parse_bridge_json(json).expect("Should parse valid JSON");
        assert_eq!(units.len(), 2);

        assert_eq!(units[0].id, "20240315-1");
        assert_eq!(
            units[0].sql,
            "CREATE TABLE orders (id integer PRIMARY KEY, status text);"
        );
        assert_eq!(
            units[0].source_file,
            PathBuf::from("db/changelog/20240315-create-orders.xml")
        );
        assert_eq!(units[0].source_line_offset, 5);
        assert_eq!(
            units[0].transaction_mode,
            TransactionMode::OneTransactionPerFile
        );

        assert_eq!(units[1].id, "20240316-1");
        assert_eq!(
            units[1].transaction_mode,
            TransactionMode::OneStatementAtATime
        );
    }

    #[test]
    fn test_parse_malformed_json() {
        let json = r#"{ this is not valid JSON }"#;
        let result = parse_bridge_json(json);
        assert!(result.is_err());
        match result {
            Err(LoadError::BridgeError { message }) => {
                assert!(
                    message.contains("Failed to parse bridge JSON"),
                    "Expected bridge parse error, got: {}",
                    message
                );
            }
            other => panic!("Expected BridgeError, got: {:?}", other),
        }
    }

    #[test]
    fn test_parse_empty_array() {
        let json = "[]";
        let units = parse_bridge_json(json).expect("Should parse empty array");
        assert!(units.is_empty());
    }

    #[test]
    fn test_parse_json_with_defaults() {
        // Missing optional fields should use defaults
        let json = r#"[
            {
                "changeset_id": "1",
                "sql": "SELECT 1;",
                "xml_file": "test.xml"
            }
        ]"#;

        let units = parse_bridge_json(json).expect("Should parse with defaults");
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].source_line_offset, 1); // default xml_line
        assert_eq!(
            units[0].transaction_mode,
            TransactionMode::OneTransactionPerFile
        );
    }

    const TWO_CHANGESETS_ONE_FOUND_ONE_UNDER_NO_SEARCH_PATH: &str = r#"[
        {"changeset_id": "1", "sql": "SELECT 1;", "xml_file": "db/001.sql",
         "search_path": "shared/resources"},
        {"changeset_id": "2", "sql": "SELECT 2;", "xml_file": "logical/name.xml",
         "search_path": null}
    ]"#;

    #[test]
    fn unit_of_a_bridge_given_search_paths_is_under_the_search_path_the_bridge_names() {
        let changesets = parse_bridge_changesets(TWO_CHANGESETS_ONE_FOUND_ONE_UNDER_NO_SEARCH_PATH)
            .expect("bridge json");

        let units = units_on_disk_under_search_paths(
            changesets,
            Path::new("src/main/resources"),
            Path::new("bridge.jar"),
        )
        .expect("every entry names its search path");

        assert_eq!(
            units[0].source_file,
            PathBuf::from("shared/resources/db/001.sql")
        );
    }

    #[test]
    fn unit_whose_file_no_search_path_has_is_placed_under_the_root_of_the_changelog() {
        let changesets = parse_bridge_changesets(TWO_CHANGESETS_ONE_FOUND_ONE_UNDER_NO_SEARCH_PATH)
            .expect("bridge json");

        let units = units_on_disk_under_search_paths(
            changesets,
            Path::new("src/main/resources"),
            Path::new("bridge.jar"),
        )
        .expect("every entry names its search path");

        assert_eq!(
            units[1].source_file,
            PathBuf::from("src/main/resources/logical/name.xml")
        );
    }

    const STDERR_OF_A_BRIDGE_WITHOUT_SEARCH_PATHS: &str = "INFO: Reading resource: master.yaml\n\
         Error processing changelog: db/changelog/001.sql does not exist\n\
         liquibase.exception.ChangeLogParseException: db/changelog/001.sql does not exist\n";
    const STDERR_OF_A_BRIDGE_WITH_SEARCH_PATHS: &str = "INFO: Reading resource: master.yaml\n\
         Search paths: src/main/resources\n\
         Error processing changelog: db/changelog/001.sql does not exist\n";
    const STDERR_OF_A_CORRUPT_JAR: &str =
        "Error: Invalid or corrupt jarfile tools/liquibase-bridge.jar\n";
    const STDERR_OF_AN_UNRECOGNISED_VM_OPTION: &str = "Unrecognized VM option 'NoSuchThing'\n\
         Error: Could not create the Java Virtual Machine.\n\
         Error: A fatal exception has occurred. Program will exit.\n";
    const STDERR_NAMING_THE_SEARCH_PATHS_MID_LINE: &str = "INFO: Reading resource: master.yaml\n\
         Error processing changelog: no file for Search paths: db/changelog/001.sql\n";
    const STDERR_REPORTING_A_BRIDGE_FAILURE_MID_LINE: &str =
        "WARNING: retrying after Error processing changelog: db/changelog/001.sql\n";
    const STDERR_OF_A_JVM_OUT_OF_MEMORY: &str =
        "Exception in thread \"main\" java.lang.OutOfMemoryError: Java heap space\n";

    #[test]
    fn failure_of_a_bridge_that_does_not_name_its_search_paths_is_an_older_jar() {
        let error = bridge_failure(
            "exit status: 1",
            STDERR_OF_A_BRIDGE_WITHOUT_SEARCH_PATHS,
            true,
        );

        assert_eq!(
            error.to_string(),
            format!(
                "Liquibase bridge failed: Bridge JAR exited with status exit status: 1: \
                 {STDERR_OF_A_BRIDGE_WITHOUT_SEARCH_PATHS}\n\
                 liquibase.search_paths is set, but this bridge JAR ignored it: the JAR is older \
                 than this release of pg-migration-lint. Replace it with the \
                 liquibase-bridge.jar of this release."
            )
        );
        assert!(matches!(error, LoadError::OlderBridgeJar { .. }));
    }

    #[rstest::rstest]
    #[case::bridge_that_names_its_search_paths(STDERR_OF_A_BRIDGE_WITH_SEARCH_PATHS, true)]
    #[case::corrupt_jar(STDERR_OF_A_CORRUPT_JAR, true)]
    #[case::unrecognised_vm_option(STDERR_OF_AN_UNRECOGNISED_VM_OPTION, true)]
    #[case::failure_line_start_in_the_middle_of_a_line(
        STDERR_REPORTING_A_BRIDGE_FAILURE_MID_LINE,
        true
    )]
    #[case::jvm_out_of_memory(STDERR_OF_A_JVM_OUT_OF_MEMORY, true)]
    #[case::no_search_paths_configured(STDERR_OF_A_BRIDGE_WITHOUT_SEARCH_PATHS, false)]
    fn other_bridge_failures_are_reported_as_they_are(
        #[case] stderr: &str,
        #[case] search_paths_configured: bool,
    ) {
        let error = bridge_failure("exit status: 1", stderr, search_paths_configured);

        assert_eq!(
            error.to_string(),
            format!(
                "Liquibase bridge failed: Bridge JAR exited with status exit status: 1: {stderr}"
            )
        );
        assert!(matches!(error, LoadError::BridgeError { .. }));
    }

    #[test]
    fn search_paths_named_in_the_middle_of_a_line_do_not_make_the_bridge_one_that_knows_them() {
        let error = bridge_failure(
            "exit status: 1",
            STDERR_NAMING_THE_SEARCH_PATHS_MID_LINE,
            true,
        );

        assert!(matches!(error, LoadError::OlderBridgeJar { .. }));
    }

    #[test]
    fn auto_error_lists_an_older_jar_failure_like_any_other_bridge_failure() {
        let older_jar = LoaderFailure::Failed(bridge_failure(
            "exit status: 1",
            "Error processing changelog: db/changelog/001.sql does not exist\n",
            true,
        ));
        let updatesql = LoaderFailure::NotConfigured;

        let error = auto_strategy_error(&older_jar, &updatesql);

        assert_eq!(
            error.to_string().lines().nth(1),
            Some(
                "  bridge: Bridge JAR exited with status exit status: 1: Error processing \
                 changelog: db/changelog/001.sql does not exist"
            )
        );
    }

    #[test]
    fn changelog_text_about_an_older_release_in_a_failure_is_not_an_older_jar() {
        let stderr = format!(
            "{STDERR_OF_A_BRIDGE_WITH_SEARCH_PATHS}\
             Unexpected text: older than this release of pg-migration-lint\n"
        );

        let error = bridge_failure("exit status: 1", &stderr, true);

        assert!(matches!(error, LoadError::BridgeError { .. }));
    }

    fn config_with_bridge_jar(jar: &str) -> LiquibaseConfig {
        LiquibaseConfig {
            bridge_jar_path: Some(PathBuf::from(jar)),
            bridge_jar_source: BridgeJarSource::default(),
            binary_path: None,
            properties_file: None,
            search_paths: vec![PathBuf::from("src/main/resources")],
            strategy: "auto".to_string(),
        }
    }

    #[test]
    fn auto_falling_back_from_an_older_jar_warns_and_names_the_jar() {
        let older_jar_failure = LoaderFailure::Failed(bridge_failure(
            "exit status: 1",
            STDERR_OF_A_BRIDGE_WITHOUT_SEARCH_PATHS,
            true,
        ));

        let warning = fell_back_from_an_older_jar_warning(
            &older_jar_failure,
            &config_with_bridge_jar("tools/liquibase-bridge.jar"),
        )
        .expect("the failure is an older JAR's");

        assert_eq!(
            warning,
            "Warning: liquibase.search_paths is set and the bridge JAR at \
             tools/liquibase-bridge.jar ignored it: the JAR is older than this release of \
             pg-migration-lint. The changelogs were loaded with liquibase update-sql instead; \
             replace the JAR with the one of this release to use the bridge."
        );
    }

    #[rstest::rstest]
    #[case::corrupt_jar(STDERR_OF_A_CORRUPT_JAR)]
    #[case::unrecognised_vm_option(STDERR_OF_AN_UNRECOGNISED_VM_OPTION)]
    #[case::bridge_that_names_its_search_paths(STDERR_OF_A_BRIDGE_WITH_SEARCH_PATHS)]
    fn auto_falling_back_from_another_bridge_failure_does_not_warn_about_the_jar(
        #[case] stderr: &str,
    ) {
        let other_failure = LoaderFailure::Failed(bridge_failure("exit status: 1", stderr, true));

        assert_eq!(
            fell_back_from_an_older_jar_warning(
                &other_failure,
                &config_with_bridge_jar("tools/liquibase-bridge.jar")
            ),
            None
        );
    }

    #[test]
    fn bridge_output_without_search_paths_is_an_older_jar_error_naming_the_jar() {
        let changesets = parse_bridge_changesets(
            r#"[{"changeset_id": "1", "sql": "SELECT 1;", "xml_file": "db/001.sql"}]"#,
        )
        .expect("bridge json");

        let error = units_on_disk_under_search_paths(
            changesets,
            Path::new("src/main/resources"),
            Path::new("tools/liquibase-bridge.jar"),
        )
        .expect_err("the output names no search path");

        assert_eq!(
            error.to_string(),
            "Configuration error: liquibase.search_paths is set, but the bridge JAR at \
             tools/liquibase-bridge.jar does not report search paths: it is older than this \
             release of pg-migration-lint and ignored them. Replace it with the \
             liquibase-bridge.jar of this release"
        );
        assert!(matches!(error, LoadError::OlderBridgeJar { .. }));
    }

    #[test]
    fn changelog_outside_every_search_path_is_a_config_error_before_any_loader_runs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("src/main/resources");
        std::fs::create_dir_all(&root).expect("create root");
        let master = dir.path().join("master.xml");
        std::fs::write(&master, "<databaseChangeLog/>").expect("write master");

        for strategy in LIQUIBASE_STRATEGIES {
            let config = LiquibaseConfig {
                bridge_jar_path: Some(dir.path().join("no-such-bridge.jar")),
                bridge_jar_source: BridgeJarSource::default(),
                binary_path: Some(dir.path().join("no-such-liquibase")),
                properties_file: None,
                search_paths: vec![root.clone()],
                strategy: strategy.to_string(),
            };

            let error = load_liquibase(&config, std::slice::from_ref(&master))
                .expect_err("the master is outside the search path");

            assert!(
                matches!(
                    &error,
                    LoadError::Config { message }
                        if message.starts_with(&format!("migrations path {}", master.display()))
                            && message.contains("is not under any liquibase.search_paths entry")
                ),
                "strategy {strategy}: {error}"
            );
        }
    }

    #[test]
    fn test_load_liquibase_unknown_strategy() {
        let config = LiquibaseConfig {
            bridge_jar_path: None,
            bridge_jar_source: BridgeJarSource::default(),
            binary_path: None,
            properties_file: None,
            search_paths: Vec::new(),
            strategy: "invalid-strategy".to_string(),
        };

        let error = load_liquibase(&config, &[]).expect_err("an unknown strategy should not load");

        assert_eq!(
            error.to_string(),
            "Configuration error: unknown liquibase.strategy 'invalid-strategy'. \
             Valid values: auto, bridge, update-sql"
        );
    }

    #[test]
    fn every_listed_liquibase_strategy_reaches_a_loader() {
        for strategy in LIQUIBASE_STRATEGIES {
            let config = LiquibaseConfig {
                bridge_jar_path: None,
                bridge_jar_source: BridgeJarSource::default(),
                binary_path: None,
                properties_file: None,
                search_paths: Vec::new(),
                strategy: strategy.to_string(),
            };

            if let Err(error) = load_liquibase(&config, &[]) {
                let unknown_strategy =
                    unknown_value_message("liquibase.strategy", strategy, &LIQUIBASE_STRATEGIES);
                assert!(
                    !error.to_string().contains(&unknown_strategy),
                    "{strategy}: {error}"
                );
            }
        }
    }

    #[test]
    fn java_missing_from_path_is_reported_with_the_fix() {
        let jar = tempfile::NamedTempFile::new().expect("temp file standing in for the JAR");
        let loader = BridgeLoader::new(jar.path().to_path_buf());

        let error = loader
            .load_with_java(
                "no-such-java-program-for-pg-migration-lint-tests",
                Path::new("changelog.xml"),
            )
            .expect_err("a java that is not on PATH should not load anything");

        match error {
            LoadError::BridgeError { message } => assert_eq!(
                message,
                "Failed to execute java: no `java` was found on PATH. The Liquibase bridge JAR \
                 needs a Java runtime: install one, or in GitHub Actions add an \
                 actions/setup-java step before the lint step (GitHub-hosted Ubuntu runners \
                 already have Java)."
            ),
            other => panic!("expected a bridge error, got: {other:?}"),
        }
    }

    #[test]
    fn java_that_exists_but_cannot_be_started_keeps_the_operating_system_error() {
        let error = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "permission denied");

        assert_eq!(
            java_not_started_message(&error),
            "Failed to execute java: permission denied"
        );
    }

    #[test]
    fn test_bridge_loader_missing_jar() {
        let loader = BridgeLoader::new(PathBuf::from("/nonexistent/path/bridge.jar"));
        let result = loader.load(Path::new("changelog.xml"));
        assert!(result.is_err());
        match result {
            Err(LoadError::BridgeError { message }) => {
                assert!(
                    message.contains("Bridge JAR not found"),
                    "Expected missing JAR error, got: {}",
                    message
                );
            }
            other => panic!("Expected BridgeError, got: {:?}", other),
        }
    }

    #[test]
    fn test_resolve_relative_paths() {
        let mut units = vec![
            RawMigrationUnit {
                id: "1".into(),
                sql: "SELECT 1;".into(),
                source_file: PathBuf::from("migrations/foo.xml"),
                source_line_offset: 1,
                transaction_mode: TransactionMode::OneTransactionPerFile,
            },
            RawMigrationUnit {
                id: "2".into(),
                sql: "SELECT 2;".into(),
                source_file: PathBuf::from("/absolute/bar.xml"),
                source_line_offset: 1,
                transaction_mode: TransactionMode::OneTransactionPerFile,
            },
        ];
        resolve_source_paths(&mut units, Path::new("db/changelog"));
        assert_eq!(
            units[0].source_file,
            PathBuf::from("db/changelog/migrations/foo.xml")
        );
        // Absolute path should be unchanged
        assert_eq!(units[1].source_file, PathBuf::from("/absolute/bar.xml"));
    }

    #[test]
    fn test_resolve_paths_empty_base() {
        let mut units = vec![RawMigrationUnit {
            id: "1".into(),
            sql: "SELECT 1;".into(),
            source_file: PathBuf::from("foo.xml"),
            source_line_offset: 1,
            transaction_mode: TransactionMode::OneTransactionPerFile,
        }];
        // Empty base dir (changelog at repo root) should leave path unchanged
        resolve_source_paths(&mut units, Path::new(""));
        assert_eq!(units[0].source_file, PathBuf::from("foo.xml"));
    }

    #[test]
    fn test_resolve_paths_dot_base() {
        let mut units = vec![RawMigrationUnit {
            id: "1".into(),
            sql: "SELECT 1;".into(),
            source_file: PathBuf::from("foo.xml"),
            source_line_offset: 1,
            transaction_mode: TransactionMode::OneTransactionPerFile,
        }];
        resolve_source_paths(&mut units, Path::new("."));
        assert_eq!(units[0].source_file, PathBuf::from("./foo.xml"));
    }

    #[test]
    fn test_parse_json_multiple_sql_statements() {
        let json = r#"[
            {
                "changeset_id": "multi-1",
                "author": "test",
                "sql": "CREATE TABLE a (id int);\nCREATE TABLE b (id int);",
                "xml_file": "multi.xml",
                "xml_line": 1,
                "run_in_transaction": true
            }
        ]"#;

        let units = parse_bridge_json(json).expect("Should parse multi-statement SQL");
        assert_eq!(units.len(), 1);
        assert!(units[0].sql.contains("CREATE TABLE a"));
        assert!(units[0].sql.contains("CREATE TABLE b"));
    }

    const JRE_AND_SETTINGS_HINT: &str =
        "Ensure a JRE is available and either bridge_jar_path or binary_path is configured.";

    fn auto_config(bridge_jar: Option<&str>, binary: Option<&str>) -> LiquibaseConfig {
        LiquibaseConfig {
            bridge_jar_path: bridge_jar.map(PathBuf::from),
            bridge_jar_source: BridgeJarSource::default(),
            binary_path: binary.map(PathBuf::from),
            properties_file: None,
            search_paths: Vec::new(),
            strategy: "auto".to_string(),
        }
    }

    fn bridge_config_with_a_missing_jar(source: BridgeJarSource) -> LiquibaseConfig {
        LiquibaseConfig {
            bridge_jar_path: Some(PathBuf::from("no-such-dir/liquibase-bridge.jar")),
            bridge_jar_source: source,
            strategy: "bridge".to_string(),
            ..LiquibaseConfig::default()
        }
    }

    fn bridge_error_message(config: &LiquibaseConfig) -> String {
        match load_liquibase(config, &[PathBuf::from("changelog.xml")]) {
            Err(LoadError::BridgeError { message }) => message,
            other => panic!("expected a bridge error, got: {other:?}"),
        }
    }

    #[test]
    fn missing_jar_named_by_the_environment_variable_is_reported_with_the_variable() {
        let config = bridge_config_with_a_missing_jar(BridgeJarSource::Environment);

        assert_eq!(
            bridge_error_message(&config),
            "Bridge JAR not found at: no-such-dir/liquibase-bridge.jar \
             (set by the environment variable PG_MIGRATION_LINT_BRIDGE_JAR)"
        );
    }

    #[rstest::rstest]
    fn missing_jar_from_the_config_file_or_the_default_is_reported_by_its_path_alone(
        #[values(BridgeJarSource::ConfigFile, BridgeJarSource::BuiltInDefault)]
        source: BridgeJarSource,
    ) {
        let config = bridge_config_with_a_missing_jar(source);

        assert_eq!(
            bridge_error_message(&config),
            "Bridge JAR not found at: no-such-dir/liquibase-bridge.jar"
        );
    }

    fn java_not_found() -> LoaderFailure {
        LoaderFailure::Failed(LoadError::BridgeError {
            message: java_not_started_message(&std::io::Error::from(std::io::ErrorKind::NotFound)),
        })
    }

    #[test]
    fn fallback_to_update_sql_warns_that_the_installed_jar_was_not_used_and_why() {
        let config = LiquibaseConfig {
            bridge_jar_path: Some(PathBuf::from("/runner/temp/liquibase-bridge.jar")),
            bridge_jar_source: BridgeJarSource::Environment,
            ..LiquibaseConfig::default()
        };

        assert_eq!(
            installed_jar_not_used_warning(&java_not_found(), &config).as_deref(),
            Some(
                "Warning: the bridge JAR that PG_MIGRATION_LINT_BRIDGE_JAR names, \
                 /runner/temp/liquibase-bridge.jar, was not used: Failed to execute java: no \
                 `java` was found on PATH. The Liquibase bridge JAR needs a Java runtime: \
                 install one, or in GitHub Actions add an actions/setup-java step before the \
                 lint step (GitHub-hosted Ubuntu runners already have Java).\n\
                 The changelogs were loaded with liquibase update-sql instead. Set strategy = \
                 \"bridge\" under [liquibase] to make a bridge that fails an error."
            )
        );
    }

    #[test]
    fn fallback_from_a_missing_jar_that_the_variable_names_says_the_path_and_the_variable_once() {
        let config = LiquibaseConfig {
            strategy: "auto".to_string(),
            ..bridge_config_with_a_missing_jar(BridgeJarSource::Environment)
        };
        let missing_jar = LoaderFailure::Failed(
            load_with_bridge(&config, &[PathBuf::from("changelog.xml")])
                .expect_err("a JAR that is not there should not load"),
        );

        assert_eq!(
            installed_jar_not_used_warning(&missing_jar, &config).as_deref(),
            Some(
                "Warning: the bridge JAR that PG_MIGRATION_LINT_BRIDGE_JAR names, \
                 no-such-dir/liquibase-bridge.jar, is not there\n\
                 The changelogs were loaded with liquibase update-sql instead. Set strategy = \
                 \"bridge\" under [liquibase] to make a bridge that fails an error."
            )
        );
    }

    #[test]
    fn fallback_from_an_older_jar_that_the_variable_names_warns_once_about_the_older_jar() {
        let config = LiquibaseConfig {
            bridge_jar_path: Some(PathBuf::from("/runner/temp/liquibase-bridge.jar")),
            bridge_jar_source: BridgeJarSource::Environment,
            search_paths: vec![PathBuf::from("src/main/resources")],
            ..LiquibaseConfig::default()
        };
        let older_jar = LoaderFailure::Failed(LoadError::OlderBridgeJar {
            message: "the JAR ignored the search paths".to_string(),
        });

        let warning = fell_back_to_update_sql_warning(&older_jar, &config)
            .expect("a fallback from an older JAR should warn");

        assert_eq!(
            Some(warning),
            fell_back_from_an_older_jar_warning(&older_jar, &config)
        );
    }

    #[test]
    fn fallback_from_a_bridge_without_java_at_the_jar_the_variable_names_warns_about_that_jar() {
        let config = LiquibaseConfig {
            bridge_jar_path: Some(PathBuf::from("/runner/temp/liquibase-bridge.jar")),
            bridge_jar_source: BridgeJarSource::Environment,
            ..LiquibaseConfig::default()
        };

        assert_eq!(
            fell_back_to_update_sql_warning(&java_not_found(), &config),
            installed_jar_not_used_warning(&java_not_found(), &config)
        );
    }

    #[rstest::rstest]
    fn fallback_to_update_sql_from_a_jar_the_variable_does_not_name_gives_no_such_warning(
        #[values(BridgeJarSource::ConfigFile, BridgeJarSource::BuiltInDefault)]
        source: BridgeJarSource,
    ) {
        let config = LiquibaseConfig {
            bridge_jar_source: source,
            ..LiquibaseConfig::default()
        };

        assert_eq!(
            installed_jar_not_used_warning(&java_not_found(), &config),
            None
        );
    }

    fn auto_failure_message(config: &LiquibaseConfig) -> String {
        let changelog = [PathBuf::from("changelog/master.xml")];
        match load_liquibase(config, &changelog) {
            Err(error) => error.to_string(),
            Ok(units) => panic!("expected the auto strategy to fail, got {units:?}"),
        }
    }

    #[test]
    fn auto_with_a_missing_jar_and_a_missing_binary_reports_both_and_hints_at_the_setup() {
        let message = auto_failure_message(&auto_config(
            Some("no-such-dir/liquibase-bridge.jar"),
            Some("no-such-dir/liquibase"),
        ));

        assert!(
            message.starts_with("Configuration error: Liquibase strategy 'auto' failed"),
            "{message}"
        );
        assert!(
            message.contains(
                "\n  bridge: Bridge JAR not found at: no-such-dir/liquibase-bridge.jar\n"
            ),
            "{message}"
        );
        assert!(
            message.contains(
                "\n  update-sql: Failed to execute liquibase at 'no-such-dir/liquibase': "
            ),
            "{message}"
        );
        assert!(message.ends_with(JRE_AND_SETTINGS_HINT), "{message}");
    }

    #[cfg(unix)]
    #[test]
    fn auto_with_a_liquibase_that_rejects_the_changelog_indents_its_stderr_and_gives_no_setup_hint()
    {
        let liquibase = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/liquibase-bin/rejects-changelog.sh"
        );

        let message = auto_failure_message(&auto_config(
            Some("no-such-dir/liquibase-bridge.jar"),
            Some(liquibase),
        ));

        assert_eq!(
            message,
            "Liquibase bridge failed: Liquibase strategy 'auto' failed: \
             neither the bridge JAR nor update-sql succeeded.\n  \
             bridge: Bridge JAR not found at: no-such-dir/liquibase-bridge.jar\n  \
             update-sql: liquibase update-sql exited with status exit status: 1: \
             Starting Liquibase at 10:00:00 (version 4.29.0)\n\
             \n    \
             Unexpected error running Liquibase: Error parsing line 12 column 40 of master.xml\n\
             \n    \
             For more information, please use the --log-level flag"
        );
    }

    fn units_of_update_sql() -> Vec<RawMigrationUnit> {
        vec![RawMigrationUnit {
            id: "from-update-sql".to_string(),
            sql: "SELECT 1;".to_string(),
            source_file: PathBuf::from("master.xml"),
            source_line_offset: 1,
            transaction_mode: TransactionMode::from_run_in_transaction(true),
        }]
    }

    #[test]
    fn auto_does_not_try_update_sql_on_a_changelog_the_bridge_refused() {
        let config = auto_config(Some("liquibase-bridge.jar"), Some("liquibase"));
        let update_sql_was_tried = std::cell::Cell::new(false);

        let error = load_auto_with(
            &config,
            || {
                Err(changelog_refused(
                    Path::new("master.xml"),
                    "Error processing changelog: why\n",
                ))
            },
            || {
                update_sql_was_tried.set(true);
                Ok(units_of_update_sql())
            },
        )
        .expect_err("a refused changelog should end the run");

        assert!(!update_sql_was_tried.get());
        assert!(matches!(error, LoadError::ChangelogRefused { .. }));
        assert_eq!(
            error.to_string(),
            "The Liquibase bridge refused the changelog master.xml: \
             Error processing changelog: why\n\
             A changelog the bridge refuses is not handed to liquibase update-sql."
        );
    }

    #[rstest::rstest]
    #[case::bridge_that_failed_on_the_changelog(bridge_failure(
        "exit status: 1",
        STDERR_OF_A_BRIDGE_WITH_SEARCH_PATHS,
        true
    ))]
    #[case::older_jar(bridge_failure(
        "exit status: 1",
        STDERR_OF_A_BRIDGE_WITHOUT_SEARCH_PATHS,
        true
    ))]
    #[case::corrupt_jar(bridge_failure("exit status: 1", STDERR_OF_A_CORRUPT_JAR, false))]
    #[case::no_java(LoadError::BridgeError { message: format!("{JAVA_NOT_STARTED}: not found") })]
    #[case::no_jar(LoadError::BridgeError { message: format!("{JAR_NOT_FOUND} at: x.jar") })]
    fn auto_falls_back_to_update_sql_from_every_bridge_failure_that_is_no_refusal(
        #[case] failure: LoadError,
    ) {
        let config = auto_config(Some("liquibase-bridge.jar"), Some("liquibase"));

        let units = load_auto_with(&config, || Err(failure), || Ok(units_of_update_sql()))
            .expect("update-sql should stand in for the bridge");

        assert_eq!(units.len(), 1);
        assert_eq!(units[0].id, "from-update-sql");
    }

    const JVM_NOTE_ABOUT_ITS_OPTIONS: &str =
        "Picked up JAVA_TOOL_OPTIONS: -XX:+ExitOnOutOfMemoryError -Xmx6m\n";

    #[rstest::rstest]
    #[case::jvm_out_of_memory("Terminating due to java.lang.OutOfMemoryError: Java heap space\n")]
    #[case::failure_line_start_in_the_middle_of_a_line(STDERR_REPORTING_A_BRIDGE_FAILURE_MID_LINE)]
    #[case::nothing_printed("")]
    fn refused_status_without_the_failure_line_of_a_bridge_is_an_ordinary_failure_and_falls_back(
        #[case] rest_of_stderr: &str,
    ) {
        let stderr = format!("{JVM_NOTE_ABOUT_ITS_OPTIONS}{rest_of_stderr}");

        let failure = failure_of_exited_bridge(
            Some(BRIDGE_REFUSED_EXIT_STATUS),
            "exit status: 3",
            &stderr,
            Path::new("master.xml"),
            false,
        );

        assert_eq!(
            failure.to_string(),
            format!(
                "Liquibase bridge failed: Bridge JAR exited with status exit status: 3: {stderr}"
            )
        );
        assert!(matches!(failure, LoadError::BridgeError { .. }));
        let config = auto_config(Some("liquibase-bridge.jar"), Some("liquibase"));
        let units = load_auto_with(&config, || Err(failure), || Ok(units_of_update_sql()))
            .expect("update-sql should stand in for the bridge");
        assert_eq!(units[0].id, "from-update-sql");
    }

    #[test]
    fn refusal_after_what_the_jvm_printed_is_reported_without_it() {
        let stderr = format!(
            "{JVM_NOTE_ABOUT_ITS_OPTIONS}Search paths: src/main/resources\n\
             Error processing changelog: master.xml: why\n"
        );

        let failure = failure_of_exited_bridge(
            Some(BRIDGE_REFUSED_EXIT_STATUS),
            "exit status: 3",
            &stderr,
            Path::new("master.xml"),
            true,
        );

        assert!(
            matches!(failure, LoadError::ChangelogRefused { .. }),
            "{failure:?}"
        );
        assert_eq!(
            failure.to_string(),
            "The Liquibase bridge refused the changelog master.xml: \
             Error processing changelog: master.xml: why\n\
             A changelog the bridge refuses is not handed to liquibase update-sql."
        );
    }

    #[test]
    fn failure_line_of_a_bridge_under_another_exit_status_is_not_a_refusal() {
        let failure = failure_of_exited_bridge(
            Some(1),
            "exit status: 1",
            "Error processing changelog: master.xml: why\n",
            Path::new("master.xml"),
            false,
        );

        assert!(
            matches!(failure, LoadError::BridgeError { .. }),
            "{failure:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn bridge_that_exits_with_the_refused_status_is_a_refused_changelog() {
        let jar = tempfile::NamedTempFile::new().expect("temp file standing in for the JAR");
        let loader = BridgeLoader::new(jar.path().to_path_buf());
        let bridge_that_refuses = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/liquibase-bin/bridge-refuses-changelog.sh"
        );

        let error = loader
            .load_with_java(bridge_that_refuses, Path::new("changelog/master.xml"))
            .expect_err("a bridge that refuses the changelog should load nothing");

        assert!(
            matches!(error, LoadError::ChangelogRefused { .. }),
            "{error:?}"
        );
        assert_eq!(
            error.to_string(),
            "The Liquibase bridge refused the changelog changelog/master.xml: \
             Error processing changelog: master.xml: the bridge does not read this changelog\n\
             A changelog the bridge refuses is not handed to liquibase update-sql."
        );
    }

    #[cfg(unix)]
    #[test]
    fn bridge_that_exits_with_another_failure_status_is_not_a_refused_changelog() {
        let jar = tempfile::NamedTempFile::new().expect("temp file standing in for the JAR");
        let loader = BridgeLoader::new(jar.path().to_path_buf());
        let program_that_fails = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/liquibase-bin/rejects-changelog.sh"
        );

        let error = loader
            .load_with_java(program_that_fails, Path::new("changelog/master.xml"))
            .expect_err("a bridge that fails should load nothing");

        assert!(matches!(error, LoadError::BridgeError { .. }), "{error:?}");
    }

    #[test]
    fn auto_with_neither_setting_names_both_settings() {
        let message = auto_failure_message(&auto_config(None, None));

        assert!(
            message.contains("\n  bridge: not tried, bridge_jar_path is not configured\n"),
            "{message}"
        );
        assert!(
            message.contains("\n  update-sql: not tried, binary_path is not configured\n"),
            "{message}"
        );
        assert!(message.ends_with(JRE_AND_SETTINGS_HINT), "{message}");
    }
}
