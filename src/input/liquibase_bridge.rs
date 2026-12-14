//! Liquibase Bridge Jar loader
//!
//! Strategy 1: Shell out to `java -jar <bridge_jar_path> --changelog <path>`,
//! with one `--search-path <dir>` per configured resource root and one
//! `--pass-env <NAME>` per `pass_env` entry, and parse the JSON output to
//! produce `RawMigrationUnit`s.
//!
//! `java` is started with the cut-down environment of
//! [`child_environment::command`], and the bridge fills into `${...}` only
//! the variables `--pass-env` names. A JAR from before that fills in all of
//! its environment, so no JAR is given a changelog before it has answered
//! `--bridge-protocol` ([`BridgeLoader::require_the_protocol`]): nothing a
//! JAR prints once it reads a changelog can prove which JAR it is.
//!
//! The bridge jar is a small Java program that embeds Liquibase and produces
//! JSON with exact changeset-to-SQL-to-line mapping.

use crate::config::{
    BRIDGE_JAR_ENV, BridgeJarSource, LIQUIBASE_STRATEGIES, LiquibaseConfig, unknown_value_message,
};
use crate::input::LoadError;
use crate::input::RawMigrationUnit;
use crate::input::TransactionMode;
use crate::input::child_environment;
use crate::input::liquibase_search_paths::{
    locate_changelog, resolve_source_paths_in_search_paths,
};
use crate::input::liquibase_updatesql::LIQUIBASE_NOT_STARTED;
use crate::input::project_files::ProjectFiles;
use serde::Deserialize;
use std::cell::OnceCell;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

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
    jar_path: PathBuf,
    /// Resource roots the bridge resolves the changelog and its includes
    /// against. Empty: the directory of the changelog is the only root.
    pub search_paths: Vec<PathBuf>,
    /// The environment variables the bridge gets beside those every child
    /// gets, and the only ones it fills into `${...}` in a changelog.
    pub pass_env: Vec<String>,
    /// The files the bridge may read when a changelog names them. `None`:
    /// those under the working directory and the resource roots.
    files: Option<ProjectFiles>,
    /// What the JAR answered to `--bridge-protocol`, once it has been asked.
    answer_to_the_probe: OnceCell<ProbeAnswer>,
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
    /// The file Liquibase read `sql` from, when that is not the changelog:
    /// the file of a `sqlFile` change, or of a `createProcedure` or
    /// `createView` written with `path`. A path under a resource root, as
    /// `xml_file` is, or an absolute path when no root holds the file. Line
    /// N of `sql` is then line N of this file, and `xml_file` and `xml_line`
    /// only say where the changeset is.
    #[serde(default)]
    sql_file: Option<String>,
    /// The search path `sql_file` was found in, read as `search_path` is.
    #[serde(default, deserialize_with = "present")]
    sql_file_search_path: Option<Option<String>>,
}

/// Where [`unit_as_reported`] finds the files a bridge entry names.
enum ReportedUnder<'a> {
    /// No search paths: every path is as the bridge reports it, for
    /// [`resolve_source_paths`] to place under the changelog's directory.
    TheChangelogDirectory,
    /// Search paths: each file is under the one the bridge names for it, or
    /// under `changelog_root` when it says that none has the file.
    SearchPaths { changelog_root: &'a Path },
}

fn under_its_root(
    file: String,
    search_path: Option<Option<String>>,
    roots: &ReportedUnder,
) -> PathBuf {
    let file = PathBuf::from(file);
    match roots {
        ReportedUnder::SearchPaths { changelog_root } if file.is_relative() => search_path
            .flatten()
            .map_or_else(|| changelog_root.to_path_buf(), PathBuf::from)
            .join(file),
        _ => file,
    }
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
            pass_env: Vec::new(),
            files: None,
            answer_to_the_probe: OnceCell::new(),
        }
    }

    /// Create a new BridgeLoader that resolves changelogs against `search_paths`.
    pub fn with_search_paths(jar_path: PathBuf, search_paths: Vec<PathBuf>) -> Self {
        Self {
            jar_path,
            search_paths,
            pass_env: Vec::new(),
            files: None,
            answer_to_the_probe: OnceCell::new(),
        }
    }

    /// The same loader, whose bridge reads only what `files` allows when a
    /// changelog names a file: the roots are passed as `--readable-root`.
    pub fn reading(mut self, files: ProjectFiles) -> Self {
        self.files = Some(files);
        self
    }

    /// The roots the bridge is given for `changelog_path`: those of
    /// [`reading`](Self::reading), or the working directory with the
    /// resource roots.
    ///
    /// No root at all is an error: a bridge that is given none chooses its
    /// own, which no check of the roots has seen.
    fn readable_roots(&self, changelog_path: &Path) -> Result<Vec<PathBuf>, LoadError> {
        let roots = match &self.files {
            Some(files) => files.roots().to_vec(),
            None => {
                let resource_roots = if self.search_paths.is_empty() {
                    vec![directory_of(changelog_path).to_path_buf()]
                } else {
                    self.search_paths.clone()
                };
                ProjectFiles::from_working_dir(None, &resource_roots)?
                    .roots()
                    .to_vec()
            }
        };
        if roots.is_empty() {
            return Err(LoadError::Config {
                message: NO_READABLE_ROOT.to_string(),
            });
        }
        Ok(roots)
    }

    /// The same loader, whose bridge fills the variables `pass_env` names
    /// into `${...}` in a changelog.
    pub fn passing(mut self, pass_env: Vec<String>) -> Self {
        self.pass_env = pass_env;
        self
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
    /// changelog ([`refusal_of_bridge`]). [`LoadError::BridgeJarReadsEnvironment`]
    /// when the JAR does not answer `--bridge-protocol` and exits with its
    /// usage: it is older than this release, and is not given the changelog.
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

        let readable_roots = self.readable_roots(changelog_path)?;

        self.require_the_protocol(java_program)?;

        let output = child_environment::command(java_program, &self.pass_env)
            .arg("-jar")
            .arg(&self.jar_path)
            .arg("--changelog")
            .arg(changelog_path)
            .args(
                self.search_paths
                    .iter()
                    .flat_map(|root| [OsStr::new("--search-path"), root.as_os_str()]),
            )
            .args(
                self.pass_env
                    .iter()
                    .flat_map(|name| [OsStr::new("--pass-env"), OsStr::new(name)]),
            )
            .args(
                readable_roots
                    .iter()
                    .flat_map(|root| [OsStr::new("--readable-root"), root.as_os_str()]),
            )
            .output()
            .map_err(|error| LoadError::BridgeError {
                message: java_not_started_message(&error),
            })?;

        let stderr = String::from_utf8_lossy(&output.stderr);

        if !output.status.success() {
            let failure = failure_of_exited_bridge(
                output.status.code(),
                &output.status.to_string(),
                &stderr,
                changelog_path,
                !self.search_paths.is_empty(),
            );
            return Err(with_hints_about_unfilled_variables(
                failure,
                &child_environment::unfilled_variable_hints(&stderr, &self.pass_env),
            ));
        }

        // Forward any bridge warnings (e.g., skipped changesets) to stderr
        if !stderr.is_empty() {
            eprint!("{}", stderr);
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let changesets = parse_bridge_changesets(&stdout)?;
        match changelog_root {
            None => Ok(changesets
                .into_iter()
                .map(|changeset| unit_as_reported(changeset, &ReportedUnder::TheChangelogDirectory))
                .collect()),
            Some(changelog_root) => {
                units_on_disk_under_search_paths(changesets, &changelog_root, &self.jar_path)
            }
        }
    }
}

impl BridgeLoader {
    /// Asks the JAR for its protocol, the first time, and fails unless it
    /// answered as the bridge of this release does.
    ///
    /// A JAR is given a changelog only after this. A bridge from before
    /// `--pass-env` fills all of its environment into the changelog, and
    /// what it prints while it reads one, on stdout or stderr, is partly the
    /// changelog's to choose: that can neither prove which JAR ran nor be
    /// shown. The probe reads no changelog, so its answer is the JAR's own.
    /// The JAR file itself is trusted: it is the one the configuration
    /// names, for the probe and for every run after it.
    ///
    /// # Errors
    ///
    /// [`LoadError::BridgeJarReadsEnvironment`] for a JAR that exits with
    /// its usage, and [`LoadError::BridgeError`] for a `java` that did not
    /// start or a JAR that did not answer in another way.
    fn require_the_protocol(&self, java_program: &str) -> Result<(), LoadError> {
        match self
            .answer_to_the_probe
            .get_or_init(|| self.probe(java_program))
        {
            ProbeAnswer::ThisRelease => Ok(()),
            ProbeAnswer::OlderJar => Err(jar_reads_the_environment(&self.jar_path)),
            ProbeAnswer::NotAnswered(message) => Err(LoadError::BridgeError {
                message: message.clone(),
            }),
        }
    }

    fn probe(&self, java_program: &str) -> ProbeAnswer {
        let output = match child_environment::command(java_program, &self.pass_env)
            .arg("-jar")
            .arg(&self.jar_path)
            .arg(PROTOCOL_ARGUMENT)
            .output()
        {
            Ok(output) => output,
            Err(error) => return ProbeAnswer::NotAnswered(java_not_started_message(&error)),
        };
        match answer_to_the_probe(
            output.status.success(),
            output.status.code(),
            &output.status.to_string(),
            &String::from_utf8_lossy(&output.stdout),
            &String::from_utf8_lossy(&output.stderr),
        ) {
            ProbeAnswer::NotAnswered(message) if output.status.success() => {
                ProbeAnswer::NotAnswered(format!(
                    "The bridge JAR at {} {message}",
                    self.jar_path.display()
                ))
            }
            answer => answer,
        }
    }
}

/// The argument a bridge answers with [`PROTOCOL_LINE`], reading no
/// changelog (`PROTOCOL_ARGUMENT` in the bridge).
const PROTOCOL_ARGUMENT: &str = "--bridge-protocol";

/// The line on stdout a bridge of this release answers [`PROTOCOL_ARGUMENT`]
/// with, exiting 0 (`PROTOCOL_LINE` in the bridge). Protocol 3 is: a
/// `${name}` in a changelog is filled in only from the changelogs and from
/// the variables `--pass-env` names (protocol 2, which no release had), and
/// a file a changelog names is read only under the directories
/// `--readable-root` names.
const PROTOCOL_LINE: &str = "pg-migration-lint bridge protocol 3";

/// The error of a run whose project has no directory to read from: the
/// working directory cannot be read, and no config file or configured path
/// names another.
const NO_READABLE_ROOT: &str = "the working directory cannot be read and no configured path names \
     a directory, so there is no directory a changelog may be read from. The bridge is not \
     started without one";

/// Start of the stderr line a bridge prints with its exit status 2 when its
/// arguments are not ones it can run with.
const BRIDGE_PRINTS_ITS_USAGE: &str = "Usage: java -jar liquibase-bridge.jar";

const USAGE_EXIT_STATUS: i32 = 2;

/// What a JAR made of [`PROTOCOL_ARGUMENT`].
enum ProbeAnswer {
    /// It printed [`PROTOCOL_LINE`] and exited 0.
    ThisRelease,
    /// It exited with its usage, as every bridge from before the protocol
    /// does: the released ones ignore the argument and miss `--changelog`,
    /// later ones reject the argument.
    OlderJar,
    /// Anything else, with the message for it: a JVM that did not run the
    /// bridge, or a JAR that is no bridge of this release.
    NotAnswered(String),
}

/// The answer in what a probe exited with and printed.
///
/// [`PROTOCOL_LINE`] may stand among other lines of stdout: a JVM started
/// with a logging option (`-Xlog` in `JAVA_TOOL_OPTIONS`) prints there too.
/// No changelog was read, so no line of it is a changelog's.
fn answer_to_the_probe(
    success: bool,
    exit_code: Option<i32>,
    status: &str,
    stdout: &str,
    stderr: &str,
) -> ProbeAnswer {
    if success && stdout.lines().any(|line| line == PROTOCOL_LINE) {
        ProbeAnswer::ThisRelease
    } else if exit_code == Some(USAGE_EXIT_STATUS)
        && stderr
            .lines()
            .any(|line| line.starts_with(BRIDGE_PRINTS_ITS_USAGE))
    {
        ProbeAnswer::OlderJar
    } else if success {
        ProbeAnswer::NotAnswered(format!(
            "did not answer {PROTOCOL_ARGUMENT} with `{PROTOCOL_LINE}`, as the \
             liquibase-bridge.jar of this release does, so it was not given a changelog to \
             read. It exited with {status} and printed: {stdout}{stderr}"
        ))
    } else {
        ProbeAnswer::NotAnswered(format!("Bridge JAR exited with status {status}: {stderr}"))
    }
}

/// What is wrong with a JAR that is older than this release, after the
/// words that name the JAR.
const JAR_READS_THE_ENVIRONMENT: &str = "is older than this release of pg-migration-lint: it \
     fills every environment variable and Java system property it is started with into ${...} \
     in a changelog, where this release fills in only what liquibase.pass_env lists. It was \
     not given a changelog to read. Replace it with the liquibase-bridge.jar of this release: \
     download it from the assets of the release on GitHub, or set `bridge: true` on the GitHub \
     Action, which installs it.";

/// The error for a bridge JAR that is older than this release
/// ([`ProbeAnswer::OlderJar`]).
fn jar_reads_the_environment(jar_path: &Path) -> LoadError {
    LoadError::BridgeJarReadsEnvironment {
        message: format!(
            "The bridge JAR at {} {JAR_READS_THE_ENVIRONMENT}",
            jar_path.display()
        ),
    }
}

/// A bridge failure with `hints` after it, one to a line.
fn with_hints_about_unfilled_variables(failure: LoadError, hints: &[String]) -> LoadError {
    match failure {
        LoadError::BridgeError { message } if !hints.is_empty() => LoadError::BridgeError {
            message: format!("{}\n{}", message.trim_end(), hints.join("\n")),
        },
        other => other,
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
        message: format!(
            "Failed to parse bridge JSON: {e}. The bridge prints only JSON on stdout. A JVM \
             that logs there breaks it: check JAVA_TOOL_OPTIONS, JDK_JAVA_OPTIONS and \
             _JAVA_OPTIONS for an option such as -Xlog."
        ),
    })
}

/// The unit of one bridge entry. An entry whose SQL is in a file of its own
/// (`sql_file`) is reported against that file, whose lines the lines of its
/// `sql` are, and keeps the changelog that names the file in
/// `changelog_file`.
fn unit_as_reported(changeset: BridgeChangeset, roots: &ReportedUnder) -> RawMigrationUnit {
    let changelog = under_its_root(changeset.xml_file, changeset.search_path, roots);
    let transaction_mode = TransactionMode::from_run_in_transaction(changeset.run_in_transaction);
    match changeset.sql_file {
        Some(sql_file) => RawMigrationUnit {
            id: changeset.changeset_id,
            sql: changeset.sql,
            source_file: under_its_root(sql_file, changeset.sql_file_search_path, roots),
            source_line_offset: 1,
            changelog_file: Some(changelog),
            transaction_mode,
        },
        None => RawMigrationUnit {
            id: changeset.changeset_id,
            sql: changeset.sql,
            source_file: changelog,
            source_line_offset: changeset.xml_line,
            changelog_file: None,
            transaction_mode,
        },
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
        .map(|changeset| {
            if changeset.search_path.is_none() {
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
            Ok(unit_as_reported(
                changeset,
                &ReportedUnder::SearchPaths { changelog_root },
            ))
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
        .map(|changeset| unit_as_reported(changeset, &ReportedUnder::TheChangelogDirectory))
        .collect())
}

/// Resolve relative `source_file` and `changelog_file` paths in migration units against a
/// base directory.
///
/// The bridge JAR and `update-sql` strategies return paths relative to the
/// changelog's parent directory. This function joins those relative paths with `base_dir`
/// so that downstream code (suppression reading, output) can find the actual files.
/// Absolute paths are left unchanged.
pub fn resolve_source_paths(units: &mut [RawMigrationUnit], base_dir: &Path) {
    for unit in units {
        if unit.source_file.is_relative() {
            unit.source_file = base_dir.join(&unit.source_file);
        }
        if let Some(changelog) = &mut unit.changelog_file
            && changelog.is_relative()
        {
            *changelog = base_dir.join(&*changelog);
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
    let resource_roots: Vec<PathBuf> = paths
        .iter()
        .map(|path| directory_of(path).to_path_buf())
        .chain(config.search_paths.iter().cloned())
        .collect();
    load_liquibase_reading(
        config,
        paths,
        &ProjectFiles::from_working_dir(None, &resource_roots)?,
    )
}

/// [`load_liquibase`] whose bridge reads only what `files` allows when a
/// changelog names a file ([`ProjectFiles`]). `liquibase update-sql` does
/// not take the limit: the Liquibase CLI reads what a changelog names.
pub fn load_liquibase_reading(
    config: &LiquibaseConfig,
    paths: &[PathBuf],
    files: &ProjectFiles,
) -> Result<Vec<RawMigrationUnit>, LoadError> {
    if !config.search_paths.is_empty() {
        for path in paths {
            locate_changelog(path, &config.search_paths)?;
        }
    }

    let strategy = config.strategy.as_str();

    let units = match strategy {
        "bridge" => load_with_bridge(config, paths, files),
        "update-sql" => load_with_updatesql(config, paths),
        "auto" => load_auto(config, paths, files),
        other => Err(LoadError::Config {
            message: unknown_value_message("liquibase.strategy", other, &LIQUIBASE_STRATEGIES),
        }),
    }?;
    child_environment::warn_of_unfilled_variables(&units, &config.pass_env);
    Ok(units)
}

/// Try bridge -> update-sql in order. When neither succeeds, the error
/// carries the reason each one failed, or says that it was not configured.
fn load_auto(
    config: &LiquibaseConfig,
    paths: &[PathBuf],
    files: &ProjectFiles,
) -> Result<Vec<RawMigrationUnit>, LoadError> {
    load_auto_with(
        config,
        || load_with_bridge(config, paths, files),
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
/// older than this release gets the warning that says so, also when
/// [`BRIDGE_JAR_ENV`] names it: that names the cause and its fix.
fn fell_back_to_update_sql_warning(
    bridge_failure: &LoaderFailure,
    config: &LiquibaseConfig,
) -> Option<String> {
    fell_back_from_a_jar_that_reads_the_environment_warning(bridge_failure, config)
        .or_else(|| fell_back_from_an_older_jar_warning(bridge_failure, config))
        .or_else(|| installed_jar_not_used_warning(bridge_failure, config))
}

/// The stderr warning for an `auto` run that `update-sql` completed after
/// the bridge JAR turned out to be one that reads the environment
/// ([`LoadError::BridgeJarReadsEnvironment`]), so the fallback and its cause
/// do not pass unseen.
fn fell_back_from_a_jar_that_reads_the_environment_warning(
    bridge_failure: &LoaderFailure,
    config: &LiquibaseConfig,
) -> Option<String> {
    let LoaderFailure::Failed(LoadError::BridgeJarReadsEnvironment { .. }) = bridge_failure else {
        return None;
    };
    let jar = config.bridge_jar_path.as_ref()?;
    Some(format!(
        "Warning: the bridge JAR at {} {JAR_READS_THE_ENVIRONMENT}\n\
         The changelogs were loaded with liquibase update-sql instead.",
        jar.display()
    ))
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
    files: &ProjectFiles,
) -> Result<Vec<RawMigrationUnit>, LoadError> {
    let jar_path = config
        .bridge_jar_path
        .as_ref()
        .ok_or_else(|| LoadError::Config {
            message: "bridge_jar_path is required for 'bridge' strategy".to_string(),
        })?;

    let loader = BridgeLoader::with_search_paths(jar_path.clone(), config.search_paths.clone())
        .passing(config.pass_env.clone())
        .reading(files.clone());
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
        pass_env: config.pass_env.clone(),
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

    const ENTRY_OF_A_SQL_FILE: &str = r#"[
        {"sql_file": "sql/index.sql", "changeset_id": "index", "author": "dev",
         "sql": "\n\nCREATE INDEX i ON t (c);", "xml_file": "changes/002.xml", "xml_line": 7,
         "run_in_transaction": false}
    ]"#;

    #[test]
    fn unit_of_a_sql_file_reports_that_file_from_its_first_line_and_keeps_the_changelog() {
        let units = parse_bridge_json(ENTRY_OF_A_SQL_FILE).expect("bridge json");

        assert_eq!(units[0].source_file, PathBuf::from("sql/index.sql"));
        assert_eq!(units[0].source_line_offset, 1);
        assert_eq!(
            units[0].changelog_file,
            Some(PathBuf::from("changes/002.xml"))
        );
        assert_eq!(
            units[0].transaction_mode,
            TransactionMode::OneStatementAtATime
        );
    }

    #[test]
    fn statement_of_a_sql_file_is_on_its_line_of_that_file_whatever_the_line_of_the_changeset() {
        let unit = parse_bridge_json(ENTRY_OF_A_SQL_FILE)
            .expect("bridge json")
            .remove(0)
            .into_migration_unit();

        assert_eq!(unit.statements[0].span.start_line, 3);
    }

    #[test]
    fn unit_of_a_changelog_names_no_changelog_file() {
        let units = parse_bridge_json(
            r#"[{"changeset_id": "1", "sql": "SELECT 1;", "xml_file": "changes/001.xml"}]"#,
        )
        .expect("bridge json");

        assert_eq!(units[0].changelog_file, None);
    }

    #[test]
    fn sql_file_and_its_changelog_are_both_placed_under_the_directory_of_the_master_changelog() {
        let mut units = parse_bridge_json(ENTRY_OF_A_SQL_FILE).expect("bridge json");

        resolve_source_paths(&mut units, Path::new("db/changelog"));

        assert_eq!(
            units[0].source_file,
            PathBuf::from("db/changelog/sql/index.sql")
        );
        assert_eq!(
            units[0].changelog_file,
            Some(PathBuf::from("db/changelog/changes/002.xml"))
        );
    }

    #[test]
    fn sql_file_and_its_changelog_are_each_under_the_search_path_the_bridge_names_for_it() {
        let changesets = parse_bridge_changesets(
            r#"[
            {"sql_file": "db/sql/index.sql", "sql_file_search_path": "shared",
             "changeset_id": "1", "sql": "SELECT 1;", "xml_file": "db/changelog/002.xml",
             "search_path": "src/main/resources"},
            {"sql_file": "/work/repo/sql/index.sql", "sql_file_search_path": null,
             "changeset_id": "2", "sql": "SELECT 2;", "xml_file": "db/changelog/002.xml",
             "search_path": "src/main/resources"}
        ]"#,
        )
        .expect("bridge json");

        let units = units_on_disk_under_search_paths(
            changesets,
            Path::new("src/main/resources"),
            Path::new("bridge.jar"),
        )
        .expect("every entry names its search path");

        let files: Vec<(&Path, Option<&Path>)> = units
            .iter()
            .map(|unit| (unit.source_file.as_path(), unit.changelog_file.as_deref()))
            .collect();
        let changelog = Path::new("src/main/resources/db/changelog/002.xml");
        assert_eq!(
            files,
            [
                (Path::new("shared/db/sql/index.sql"), Some(changelog)),
                (Path::new("/work/repo/sql/index.sql"), Some(changelog)),
            ]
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
            pass_env: Vec::new(),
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
                pass_env: Vec::new(),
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
            pass_env: Vec::new(),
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
                pass_env: Vec::new(),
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
                changelog_file: None,
                transaction_mode: TransactionMode::OneTransactionPerFile,
            },
            RawMigrationUnit {
                id: "2".into(),
                sql: "SELECT 2;".into(),
                source_file: PathBuf::from("/absolute/bar.xml"),
                source_line_offset: 1,
                changelog_file: None,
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
            changelog_file: None,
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
            changelog_file: None,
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
            pass_env: Vec::new(),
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
            load_with_bridge(
                &config,
                &[PathBuf::from("changelog.xml")],
                &ProjectFiles::from_working_dir(None, &[]).expect("roots"),
            )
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
            changelog_file: None,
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
    fn stand_in_for_java(script: &str) -> String {
        format!(
            "{}/tests/fixtures/liquibase-bin/{script}",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    #[cfg(unix)]
    struct StandInRun {
        directory_of_the_jar: tempfile::TempDir,
        loaded: Result<Vec<RawMigrationUnit>, LoadError>,
    }

    #[cfg(unix)]
    impl StandInRun {
        fn file_beside_the_jar(&self, suffix: &str) -> PathBuf {
            self.directory_of_the_jar
                .path()
                .join(format!("liquibase-bridge.jar{suffix}"))
        }
    }

    #[cfg(unix)]
    fn load_each_with_stand_in_for_java(
        script: &str,
        pass_env: &[&str],
        changelogs: &[&str],
    ) -> StandInRun {
        let directory_of_the_jar = tempfile::tempdir().expect("temp dir");
        let jar_path = directory_of_the_jar.path().join("liquibase-bridge.jar");
        std::fs::write(&jar_path, "").expect("file standing in for the JAR");
        let mut loader = BridgeLoader::new(jar_path);
        loader.pass_env = pass_env.iter().map(|name| name.to_string()).collect();
        let program = stand_in_for_java(script);
        let loaded = changelogs
            .iter()
            .map(|changelog| loader.load_with_java(&program, Path::new(changelog)))
            .collect::<Result<Vec<_>, _>>()
            .map(|units| units.into_iter().flatten().collect());
        StandInRun {
            directory_of_the_jar,
            loaded,
        }
    }

    #[cfg(unix)]
    fn load_with_stand_in_for_java(script: &str, pass_env: &[&str]) -> StandInRun {
        load_each_with_stand_in_for_java(script, pass_env, &["changelog/master.xml"])
    }

    const OLDER_JAR_AT_TOOLS: &str = "The bridge JAR at tools/liquibase-bridge.jar is older \
        than this release of pg-migration-lint: it fills every environment variable and Java \
        system property it is started with into ${...} in a changelog, where this release fills \
        in only what liquibase.pass_env lists. It was not given a changelog to read. Replace it \
        with the liquibase-bridge.jar of this release: download it from the assets of the \
        release on GitHub, or set `bridge: true` on the GitHub Action, which installs it.";

    #[test]
    fn error_for_an_older_jar_names_the_jar_and_where_the_matching_one_comes_from() {
        assert_eq!(
            jar_reads_the_environment(Path::new("tools/liquibase-bridge.jar")).to_string(),
            OLDER_JAR_AT_TOOLS
        );
    }

    #[cfg(unix)]
    #[rstest::rstest]
    #[case::that_reads_its_changelog_without_a_failure("older-bridge-prints-changesets.sh")]
    #[case::whose_changelog_makes_it_print_the_protocol_line(
        "older-bridge-prints-a-forged-say-so.sh"
    )]
    #[case::that_exits_on_an_argument_it_does_not_know("older-bridge-rejects-unknown-arguments.sh")]
    #[case::that_fails_on_its_changelog("older-bridge-fails-on-the-changelog.sh")]
    #[case::that_ends_with_a_stack_overflow_after_logging_what_it_filled_in(
        "older-bridge-overflows-its-stack.sh"
    )]
    #[case::that_its_changelog_kills_after_printing_what_it_filled_in("older-bridge-is-killed.sh")]
    #[case::whose_changelog_prints_a_json_object_before_it_fails(
        "older-bridge-prints-a-forged-object-and-fails.sh"
    )]
    fn older_jar_is_given_no_changelog_to_read(#[case] stand_in: &str) {
        let run = load_with_stand_in_for_java(stand_in, &["DEPLOY_REGION"]);

        let error = run
            .loaded
            .as_ref()
            .expect_err("an older JAR should load nothing");
        assert!(
            matches!(error, LoadError::BridgeJarReadsEnvironment { .. }),
            "{error:?}"
        );
        let message = error.to_string();
        assert!(message.starts_with("The bridge JAR at "), "{message}");
        assert!(
            message.ends_with(
                OLDER_JAR_AT_TOOLS
                    .split_once(" is older ")
                    .expect("split")
                    .1
            ),
            "{message}"
        );
        assert!(
            !message.contains("value-an-older-bridge-filled-in"),
            "{message}"
        );
        assert!(
            !run.file_beside_the_jar(".read-a-changelog").exists(),
            "the older JAR was run on the changelog"
        );
    }

    #[cfg(unix)]
    #[test]
    fn bridge_that_answers_with_its_protocol_is_read() {
        let run = load_with_stand_in_for_java("bridge-prints-one-changeset.sh", &[]);

        let units = run.loaded.expect("a bridge of this release should load");
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].id, "create-orders");
    }

    #[cfg(unix)]
    #[test]
    fn bridge_is_asked_for_its_protocol_once_for_all_changelogs() {
        let run = load_each_with_stand_in_for_java(
            "bridge-prints-one-changeset.sh",
            &[],
            &["first/master.xml", "second/master.xml", "third/master.xml"],
        );

        assert_eq!(run.loaded.as_ref().map(Vec::len).ok(), Some(3));
        let asked = std::fs::read_to_string(run.file_beside_the_jar(".asked-for-its-protocol"))
            .expect("the stand-in notes each time it is asked");
        assert_eq!(asked, "asked\n");
    }

    #[cfg(unix)]
    #[test]
    fn bridge_is_given_one_pass_env_argument_for_each_listed_variable() {
        let run = load_with_stand_in_for_java(
            "bridge-prints-its-arguments-as-a-changeset.sh",
            &["DEPLOY_REGION", "TENANT"],
        );

        let units = run.loaded.expect("the stand-in prints one changeset");
        assert!(
            units[0]
                .sql
                .contains(" --pass-env DEPLOY_REGION --pass-env TENANT --readable-root "),
            "{}",
            units[0].sql
        );
    }

    #[cfg(unix)]
    #[test]
    fn bridge_is_given_one_readable_root_argument_for_each_root_of_the_project() {
        let directory = tempfile::tempdir().expect("temp dir");
        let project = std::fs::canonicalize(directory.path()).expect("canonical temp dir");
        let shared = project.join("shared");
        let repository = project.join("repository");
        std::fs::create_dir_all(&shared).expect("create shared");
        std::fs::create_dir_all(&repository).expect("create repository");
        let jar_path = project.join("liquibase-bridge.jar");
        std::fs::write(&jar_path, "").expect("file standing in for the JAR");
        let loader = BridgeLoader::new(jar_path).reading(
            ProjectFiles::new(&repository, None, std::slice::from_ref(&shared)).expect("roots"),
        );

        let units = loader
            .load_with_java(
                &stand_in_for_java("bridge-prints-its-arguments-as-a-changeset.sh"),
                Path::new("changelog/master.xml"),
            )
            .expect("the stand-in prints one changeset");

        assert!(
            units[0].sql.ends_with(&format!(
                " --changelog changelog/master.xml --readable-root {} --readable-root {}",
                repository.display(),
                shared.display()
            )),
            "{}",
            units[0].sql
        );
    }

    #[cfg(unix)]
    #[test]
    fn bridge_is_not_started_for_a_project_without_any_readable_root() {
        let directory = tempfile::tempdir().expect("temp dir");
        let jar_path = directory.path().join("liquibase-bridge.jar");
        std::fs::write(&jar_path, "").expect("file standing in for the JAR");
        let loader = BridgeLoader::new(jar_path).reading(ProjectFiles::none());

        let loaded = loader.load_with_java(
            &stand_in_for_java("bridge-prints-its-arguments-as-a-changeset.sh"),
            Path::new("changelog/master.xml"),
        );

        assert!(
            matches!(&loaded, Err(LoadError::Config { message }) if message == NO_READABLE_ROOT),
            "{loaded:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn bridge_of_a_loader_without_project_files_reads_under_the_working_directory_and_the_changelog()
     {
        let run = load_with_stand_in_for_java("bridge-prints-its-arguments-as-a-changeset.sh", &[]);

        let units = run.loaded.expect("the stand-in prints one changeset");
        let working_dir = std::env::current_dir()
            .and_then(std::fs::canonicalize)
            .expect("working directory");
        assert!(
            units[0].sql.ends_with(&format!(
                " --changelog changelog/master.xml --readable-root {}",
                working_dir.display()
            )),
            "{}",
            units[0].sql
        );
    }

    #[cfg(unix)]
    #[test]
    fn bridge_that_answers_with_another_protocol_is_given_no_changelog_and_is_not_called_older() {
        let run = load_with_stand_in_for_java("bridge-answers-with-another-protocol.sh", &[]);

        let error = run
            .loaded
            .expect_err("the protocol is not the one asked for");
        assert!(matches!(error, LoadError::BridgeError { .. }), "{error:?}");
        let message = error.to_string();
        assert!(
            message.ends_with(
                "did not answer --bridge-protocol with `pg-migration-lint bridge protocol 3`, \
                 as the liquibase-bridge.jar of this release does, so it was not given a \
                 changelog to read. It exited with exit status: 0 and printed: \
                 pg-migration-lint bridge protocol 20\n"
            ),
            "{message}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn jvm_that_logs_on_stdout_is_named_as_the_likely_cause_and_the_jar_is_not_called_older() {
        let run = load_with_stand_in_for_java("bridge-of-a-jvm-that-logs-on-stdout.sh", &[]);

        let error = run.loaded.expect_err("stdout is not JSON");
        assert!(matches!(error, LoadError::BridgeError { .. }), "{error:?}");
        let message = error.to_string();
        assert!(
            message.starts_with("Liquibase bridge failed: Failed to parse bridge JSON: "),
            "{message}"
        );
        assert!(
            message.ends_with(
                "The bridge prints only JSON on stdout. A JVM that logs there breaks it: \
                 check JAVA_TOOL_OPTIONS, JDK_JAVA_OPTIONS and _JAVA_OPTIONS for an option \
                 such as -Xlog."
            ),
            "{message}"
        );
        assert!(!message.contains("older"), "{message}");
    }

    #[rstest::rstest]
    #[case::alone("pg-migration-lint bridge protocol 3\n")]
    #[case::after_a_line_the_jvm_logged(
        "[0.002s][info][gc] Using G1\npg-migration-lint bridge protocol 3\n"
    )]
    #[case::with_a_carriage_return("pg-migration-lint bridge protocol 3\r\n")]
    fn protocol_line_on_stdout_of_a_run_that_succeeded_is_the_answer(#[case] stdout: &str) {
        assert!(matches!(
            answer_to_the_probe(true, Some(0), "exit status: 0", stdout, ""),
            ProbeAnswer::ThisRelease
        ));
    }

    #[rstest::rstest]
    #[case::failed_run(false, Some(1), "pg-migration-lint bridge protocol 3\n")]
    #[case::another_protocol(true, Some(0), "pg-migration-lint bridge protocol 20\n")]
    #[case::line_inside_a_longer_one(true, Some(0), "x pg-migration-lint bridge protocol 3\n")]
    #[case::nothing(true, Some(0), "")]
    fn anything_else_is_not_the_answer(
        #[case] success: bool,
        #[case] exit_code: Option<i32>,
        #[case] stdout: &str,
    ) {
        assert!(matches!(
            answer_to_the_probe(success, exit_code, "status", stdout, ""),
            ProbeAnswer::NotAnswered(_)
        ));
    }

    #[rstest::rstest]
    #[case::jar_of_v2_17_0("Usage: java -jar liquibase-bridge.jar --changelog <path>\n")]
    #[case::jar_that_rejects_unknown_arguments(
        "Error: unknown argument '--bridge-protocol'\nUsage: java -jar liquibase-bridge.jar --changelog <path> [--search-path <dir>]...\n"
    )]
    #[case::after_a_line_the_jvm_printed(
        "Picked up JAVA_TOOL_OPTIONS: -Dfile.encoding=UTF-8\nUsage: java -jar liquibase-bridge.jar --changelog <path>\n"
    )]
    fn bridge_that_exits_with_its_usage_is_an_older_jar(#[case] stderr: &str) {
        assert!(matches!(
            answer_to_the_probe(false, Some(2), "exit status: 2", "", stderr),
            ProbeAnswer::OlderJar
        ));
    }

    const USAGE_OF_AN_OLDER_BRIDGE: &str =
        "Usage: java -jar liquibase-bridge.jar --changelog <path>\n";

    #[rstest::rstest]
    #[case::usage_with_exit_1(Some(1), USAGE_OF_AN_OLDER_BRIDGE)]
    #[case::usage_with_exit_3(Some(3), USAGE_OF_AN_OLDER_BRIDGE)]
    #[case::exit_2_without_a_usage_line(Some(2), "Error: Unable to access jarfile x.jar\n")]
    #[case::exit_2_with_the_usage_inside_a_line(
        Some(2),
        "Error: Usage: java -jar liquibase-bridge.jar --changelog <path>\n"
    )]
    fn failed_exit_that_is_not_the_usage_exit_of_a_bridge_is_a_failure_and_not_an_older_jar(
        #[case] exit_code: Option<i32>,
        #[case] stderr: &str,
    ) {
        match answer_to_the_probe(false, exit_code, "the status", "", stderr) {
            ProbeAnswer::NotAnswered(message) => assert_eq!(
                message,
                format!("Bridge JAR exited with status the status: {stderr}")
            ),
            _ => panic!("expected no answer"),
        }
    }

    #[test]
    fn usage_with_exit_0_is_no_answer_and_not_an_older_jar() {
        match answer_to_the_probe(
            true,
            Some(0),
            "exit status: 0",
            "",
            USAGE_OF_AN_OLDER_BRIDGE,
        ) {
            ProbeAnswer::NotAnswered(message) => assert_eq!(
                message,
                "did not answer --bridge-protocol with `pg-migration-lint bridge protocol 3`, \
                 as the liquibase-bridge.jar of this release does, so it was not given a \
                 changelog to read. It exited with exit status: 0 and printed: \
                 Usage: java -jar liquibase-bridge.jar --changelog <path>\n"
            ),
            _ => panic!("expected no answer"),
        }
    }

    #[test]
    fn protocol_line_on_stderr_only_is_not_the_answer() {
        assert!(matches!(
            answer_to_the_probe(
                true,
                Some(0),
                "exit status: 0",
                "",
                "pg-migration-lint bridge protocol 3\n"
            ),
            ProbeAnswer::NotAnswered(_)
        ));
    }

    #[rstest::rstest]
    #[case::corrupt_jar(Some(1), STDERR_OF_A_CORRUPT_JAR)]
    #[case::unrecognised_vm_option(Some(1), STDERR_OF_AN_UNRECOGNISED_VM_OPTION)]
    #[case::jvm_out_of_memory(Some(1), STDERR_OF_A_JVM_OUT_OF_MEMORY)]
    #[case::killed(None, "")]
    fn jvm_that_never_ran_the_bridge_is_not_taken_for_an_older_jar(
        #[case] exit_code: Option<i32>,
        #[case] stderr: &str,
    ) {
        match answer_to_the_probe(false, exit_code, "the status", "", stderr) {
            ProbeAnswer::NotAnswered(message) => assert_eq!(
                message,
                format!("Bridge JAR exited with status the status: {stderr}")
            ),
            _ => panic!("expected no answer"),
        }
    }

    #[test]
    fn hints_about_unfilled_variables_follow_the_failure_of_the_bridge_one_to_a_line() {
        let failure = with_hints_about_unfilled_variables(
            bridge_failure(
                "exit status: 1",
                "Error processing changelog: why\n\n",
                false,
            ),
            &["Hint: first".to_string(), "Hint: second".to_string()],
        );

        assert_eq!(
            failure.to_string(),
            "Liquibase bridge failed: Bridge JAR exited with status exit status: 1: \
             Error processing changelog: why\nHint: first\nHint: second"
        );
    }

    #[test]
    fn failure_of_the_bridge_without_hints_is_reported_as_it_is() {
        let failure = with_hints_about_unfilled_variables(
            bridge_failure("exit status: 1", "Error processing changelog: why\n", false),
            &[],
        );

        assert_eq!(
            failure.to_string(),
            "Liquibase bridge failed: Bridge JAR exited with status exit status: 1: \
             Error processing changelog: why\n"
        );
    }

    #[test]
    fn auto_falling_back_from_a_jar_that_reads_the_environment_warns_and_names_the_jar() {
        let failure = LoaderFailure::Failed(jar_reads_the_environment(Path::new(
            "tools/liquibase-bridge.jar",
        )));

        let warning = fell_back_to_update_sql_warning(
            &failure,
            &auto_config(Some("tools/liquibase-bridge.jar"), Some("liquibase")),
        )
        .expect("a fallback from an older JAR should warn");

        assert_eq!(
            warning,
            format!(
                "Warning: t{}\nThe changelogs were loaded with liquibase update-sql instead.",
                &OLDER_JAR_AT_TOOLS[1..]
            )
        );
    }

    #[cfg(unix)]
    #[test]
    fn bridge_that_exits_with_another_failure_status_is_not_a_refused_changelog() {
        let jar = tempfile::NamedTempFile::new().expect("temp file standing in for the JAR");
        let loader = BridgeLoader::new(jar.path().to_path_buf());
        let program_that_fails = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/liquibase-bin/bridge-fails-on-the-changelog.sh"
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

    fn repository_file(path: &str) -> String {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join(path);
        std::fs::read_to_string(&file)
            .unwrap_or_else(|error| panic!("{} should be readable: {error}", file.display()))
    }

    /// The versions written `major.minor.patch` on the line, where `major`
    /// is the given one: `4.33.0` and not the `4.33` of a schema name.
    fn versions_of_major<'a>(line: &'a str, major: &str) -> Vec<&'a str> {
        line.split(|c: char| !(c.is_ascii_digit() || c == '.'))
            .map(|token| token.trim_matches('.'))
            .filter(|token| {
                let parts: Vec<&str> = token.split('.').collect();
                parts.len() == 3 && parts[0] == major && parts.iter().all(|part| !part.is_empty())
            })
            .collect()
    }

    /// Every version of the bundled Liquibase's major that a line about
    /// Liquibase names, with its line number. A row of the revision history
    /// of `SPEC.md` is left out: it says what a release bundled.
    fn bundled_liquibase_versions_named_in(file: &str, major: &str) -> Vec<(usize, String)> {
        repository_file(file)
            .lines()
            .enumerate()
            .filter(|(_, line)| line.to_lowercase().contains("liquibase"))
            .filter(|(_, line)| !(file == "SPEC.md" && line.starts_with('|')))
            .flat_map(|(index, line)| {
                versions_of_major(line, major)
                    .into_iter()
                    .map(move |version| (index + 1, version.to_string()))
            })
            .collect()
    }

    #[test]
    fn versions_of_a_major_are_found_and_schema_names_and_other_majors_are_not() {
        assert_eq!(
            versions_of_major(
                "Liquibase 4.33.0 (was 5.0.1), `liquibase-version: [\"4.31.1\", \"5.0.1\"]`, \
                 dbchangelog-4.33.xsd, commons-lang3 3.17.0, (4.33.0).",
                "4"
            ),
            ["4.33.0", "4.31.1", "4.33.0"]
        );
    }

    #[test]
    fn every_mention_of_the_liquibase_in_the_bridge_names_the_version_of_the_pom() {
        let pom = repository_file("bridge/pom.xml");
        let version = pom
            .split_once("<liquibase.version>")
            .and_then(|(_, rest)| rest.split_once("</liquibase.version>"))
            .map(|(version, _)| version)
            .expect("bridge/pom.xml should set liquibase.version");
        let major = version
            .split('.')
            .next()
            .expect("a version should have a major");

        let mut disagreements = Vec::new();
        for file in [
            "README.md",
            "SPEC.md",
            "docs/liquibase.md",
            "bridge/README.md",
            "bridge/pom.xml",
            ".github/dependabot.yml",
            ".github/workflows/ci.yml",
        ] {
            let named = bundled_liquibase_versions_named_in(file, major);
            if named.is_empty() {
                disagreements.push(format!("{file}: names no Liquibase {major}.x.y"));
            }
            disagreements.extend(
                named
                    .into_iter()
                    .filter(|(_, named_version)| named_version != version)
                    .map(|(line, named_version)| format!("{file}:{line}: {named_version}")),
            );
        }

        assert!(
            disagreements.is_empty(),
            "bridge/pom.xml bundles Liquibase {version}; these disagree: {disagreements:#?}"
        );
    }
}
