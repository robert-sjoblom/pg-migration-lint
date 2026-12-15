//! Liquibase Bridge Jar loader
//!
//! The only Liquibase loader: shell out to `java -jar <bridge_jar_path> --changelog <path>`,
//! with one `--search-path <dir>` per configured resource root and one
//! `--pass-env <NAME>` per `pass_env` entry, and parse the JSON output to
//! produce `RawMigrationUnit`s. Every `java` gets [`JVM_OPTIONS`] before
//! `-jar`, which keep what HotSpot prints by itself off the stdout that is
//! parsed.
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
//!
//! How long a run takes and how much it prints is partly the changelog's to
//! choose, so every `java` is run by [`bounded_child::run`]: stopped after
//! `[liquibase] timeout_seconds`, stopped when its stdout passes
//! [`STDOUT_CAP_BYTES`], and with at most [`STDERR_CAP_BYTES`] of its stderr
//! kept.

use crate::config::{
    BridgeJarSource, DEFAULT_TIMEOUT_SECONDS, LiquibaseConfig, invalid_liquibase_strategy,
    invalid_timeout_seconds,
};
use crate::input::LoadError;
use crate::input::RawMigrationUnit;
use crate::input::TransactionMode;
use crate::input::bounded_child::{self, Limits};
use crate::input::child_environment;
use crate::input::liquibase_search_paths::locate_changelog;
use crate::input::project_files::ProjectFiles;
use crate::neutralise;
use serde::Deserialize;
use std::cell::OnceCell;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The most a bridge may print on stdout in one run. Its stdout is the JSON
/// of every changeset of one master changelog: about 350 bytes a changeset
/// in the fixture repositories (14 KiB for the largest, 42 changesets), so
/// some megabytes for ten thousand changesets, and tens of megabytes when
/// each of them carries kilobytes of SQL. The cap is far above that, and
/// still bounds what the linter holds: the bytes, then the same text parsed.
pub const STDOUT_CAP_BYTES: usize = 128 * 1024 * 1024;

/// The most of a bridge's stderr that is kept from one run: the whole lines
/// in the first half and in the last half of it. A bridge prints a line of
/// a few hundred bytes for a change it skips and a stack trace when it
/// fails; what is kept is shown in the linter's own stderr or in its error,
/// each line marked as the bridge's ([`PRINTED_BY_THE_BRIDGE`]).
pub const STDERR_CAP_BYTES: usize = 1024 * 1024;

/// How long the output of a `java` that has exited may stay open. The exit
/// closes it, so this passes only when a process that `java` started holds
/// it; reading what is left in a pipe takes no time to speak of.
const WAIT_FOR_OUTPUT_AFTER_EXIT: Duration = Duration::from_secs(5);

/// Start of the error for a bridge JAR that is not at the configured path.
const JAR_NOT_FOUND: &str = "Bridge JAR not found";

/// Start of the error for a `java` that could not be started.
const JAVA_NOT_STARTED: &str = "Failed to execute java";

const JAVA_PROGRAM: &str = "java";

/// The options every `java` of the bridge is started with, before `-jar`.
///
/// The bridge's answer is read from the stdout of its JVM, and HotSpot
/// prints there by itself unless it is told otherwise: the warnings of its
/// unified logging, and what flags such as `-XX:+PrintCommandLineFlags`
/// print. One such warning needs no option at all: of two JVMs of one user
/// that start at the same moment, one can find its
/// `/tmp/hsperfdata_<user>/<pid>` file locked, and says so on stdout,
/// ahead of the JSON.
///
/// - `-XX:-UsePerfData`: no hsperfdata file, so nothing to find locked.
/// - `-Xlog:disable -Xlog:all=warning:stderr`: drops the logging configured
///   so far, the default (warnings on stdout) and any `-Xlog` of
///   `JAVA_TOOL_OPTIONS` or `JDK_JAVA_OPTIONS`, and logs warnings and
///   errors on stderr.
/// - `-XX:+DisplayVMOutputToStderr`: what VM flags such as
///   `-XX:+PrintCommandLineFlags` print goes to stderr.
///
/// The JVM reads `_JAVA_OPTIONS` after its command line, so an `-Xlog`
/// there still logs on stdout, and so do `--show-version` in
/// `JDK_JAVA_OPTIONS` and a Java agent that prints there:
/// [`not_the_json_of_changesets`] is the error for those. HotSpot refuses to
/// start on an `-XX` option it does not know, so these two must exist in
/// every HotSpot the bridge runs on (they do in 17 through 25). OpenJ9
/// ignores them, warns on stderr that it does not know the two `-Xlog`
/// options, and runs.
const JVM_OPTIONS: [&str; 4] = [
    "-XX:-UsePerfData",
    "-Xlog:disable",
    "-Xlog:all=warning:stderr",
    "-XX:+DisplayVMOutputToStderr",
];

/// The environment variables a JVM takes options from. Every child gets
/// them ([`child_environment::ALWAYS_PASSED`]).
const VARIABLES_OF_JVM_OPTIONS: [&str; 3] =
    ["JAVA_TOOL_OPTIONS", "JDK_JAVA_OPTIONS", "_JAVA_OPTIONS"];

/// Those of [`VARIABLES_OF_JVM_OPTIONS`] that give the JVM of this run an
/// option.
fn variables_of_jvm_options_that_are_set() -> Vec<&'static str> {
    variables_of_jvm_options_with_a_value(|name| std::env::var_os(name))
}

/// Those of [`VARIABLES_OF_JVM_OPTIONS`] that `value_of` has a value for
/// that holds more than white space: any other gives a JVM no option.
fn variables_of_jvm_options_with_a_value(
    value_of: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Vec<&'static str> {
    VARIABLES_OF_JVM_OPTIONS
        .into_iter()
        .filter(|name| {
            value_of(name).is_some_and(|value| !value.to_string_lossy().trim().is_empty())
        })
        .collect()
}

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
    /// What each `java` is kept within.
    limits: Limits,
}

/// The limits of a loader that is not told its timeout.
const DEFAULT_LIMITS: Limits = Limits {
    timeout: Duration::from_secs(DEFAULT_TIMEOUT_SECONDS),
    stdout_cap: STDOUT_CAP_BYTES,
    stderr_cap: STDERR_CAP_BYTES,
    wait_for_output_after_exit: WAIT_FOR_OUTPUT_AFTER_EXIT,
};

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
            limits: DEFAULT_LIMITS,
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
            limits: DEFAULT_LIMITS,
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

    /// The same loader, which stops a `java` that has not exited `timeout`
    /// after it was started (`[liquibase] timeout_seconds`).
    pub fn stopping_after(mut self, timeout: Duration) -> Self {
        self.limits.timeout = timeout;
        self
    }

    /// Load migration units from a single changelog file using the bridge JAR.
    ///
    /// Shells out to `java -jar <jar_path> --changelog <changelog_path>`, plus
    /// `--search-path <dir>` for each search path, and parses the resulting
    /// JSON array of changeset entries.
    ///
    /// Without search paths each unit's `source_file` is the file the
    /// changeset is written in, relative to the changelog's directory. With
    /// them it is the file on disk: under the search path the bridge found
    /// it in, or, for a file the bridge found in none, under the one that
    /// contains the changelog. It is never the `logicalFilePath` Liquibase
    /// records the changeset under.
    ///
    /// # Errors
    ///
    /// With search paths, [`LoadError::Config`] when the changelog is under
    /// none of them, and [`LoadError::BridgeError`] when the bridge's
    /// output does not name search paths, which the bridge of this release
    /// always does. [`LoadError::ChangelogRefused`] when the bridge refused the
    /// changelog ([`refusal_of_bridge`]). [`LoadError::BridgeJarReadsEnvironment`]
    /// when the JAR does not answer `--bridge-protocol` and exits with its
    /// usage: it is older than this release, and is not given the changelog.
    /// [`LoadError::BridgeError`] also when the bridge was stopped: it ran
    /// longer than the timeout, or printed more than [`STDOUT_CAP_BYTES`].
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

        let mut java = self.java_running_the_jar(java_program);
        java.arg("--changelog")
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
            );
        let output = bounded_child::run(&mut java, &self.limits).map_err(|failure| {
            LoadError::BridgeError {
                message: message_for_a_bridge_without_output(
                    &failure,
                    &self.limits,
                    &StartedTo::ReadTheChangelog(changelog_path),
                ),
            }
        })?;

        let stderr = String::from_utf8_lossy(&output.stderr);

        if !output.status.success() {
            let failure = failure_of_exited_bridge(
                output.status.code(),
                &output.status.to_string(),
                &stderr,
                changelog_path,
            );
            return Err(with_hints_about_unfilled_variables(
                failure,
                &child_environment::unfilled_variable_hints(&stderr, &self.pass_env),
            ));
        }

        if !stderr.is_empty() {
            crate::stderr_lines!("{}", as_printed_by_the_bridge(&stderr));
        }

        let stdout = utf8_of_bridge_stdout(output.stdout, variables_of_jvm_options_that_are_set)?;
        let changesets = changesets_in(&stdout).map_err(|error| {
            not_the_json_of_changesets(&error, &stdout, &variables_of_jvm_options_that_are_set())
        })?;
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
    /// `java_program` with [`JVM_OPTIONS`] and `-jar <jar_path>`, in the
    /// environment of [`child_environment::command`]: the start of every
    /// command line the loader runs.
    fn java_running_the_jar(&self, java_program: &str) -> std::process::Command {
        let mut java = child_environment::command(java_program, &self.pass_env);
        java.args(JVM_OPTIONS).arg("-jar").arg(&self.jar_path);
        java
    }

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
        let mut java = self.java_running_the_jar(java_program);
        java.arg(PROTOCOL_ARGUMENT);
        let output = match bounded_child::run(&mut java, &self.limits) {
            Ok(output) => output,
            Err(failure) => {
                return ProbeAnswer::NotAnswered(message_for_a_bridge_without_output(
                    &failure,
                    &self.limits,
                    &StartedTo::AnswerWithItsProtocol,
                ));
            }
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

/// What a `java` was started for.
enum StartedTo<'a> {
    AnswerWithItsProtocol,
    ReadTheChangelog(&'a Path),
}

/// The error for a `java` that [`bounded_child::run`] has no output of,
/// after "Liquibase bridge failed: ".
fn message_for_a_bridge_without_output(
    failure: &bounded_child::Failure,
    limits: &Limits,
    started_to: &StartedTo,
) -> String {
    let started = match started_to {
        StartedTo::AnswerWithItsProtocol => {
            format!("The bridge was asked for its protocol ({PROTOCOL_ARGUMENT})")
        }
        StartedTo::ReadTheChangelog(changelog) => format!(
            "The bridge was started to read the changelog {}",
            changelog.display()
        ),
    };
    match failure {
        bounded_child::Failure::NotStarted(error) => java_not_started_message(error),
        bounded_child::Failure::TimedOut { stderr } => {
            let timeout = format!(
                "within its timeout (liquibase.timeout_seconds = {}), so it was stopped",
                limits.timeout.as_secs_f64()
            );
            let advice = match started_to {
                StartedTo::AnswerWithItsProtocol => format!(
                    "and had not answered {timeout}. It reads no changelog for that, so the \
                     `java` on PATH hangs or is very slow to start. Raise the setting (default \
                     {DEFAULT_TIMEOUT_SECONDS}) if it really takes that long."
                ),
                StartedTo::ReadTheChangelog(_) => format!(
                    "and had not finished {timeout}. Raise the setting (default \
                     {DEFAULT_TIMEOUT_SECONDS}) if the changelogs really take longer to read. \
                     A changelog that makes Liquibase hang or loop ends here too."
                ),
            };
            format!(
                "{started} {advice}{}",
                what_a_stopped_bridge_printed(stderr)
            )
        }
        bounded_child::Failure::StdoutPassedItsCap { stderr } => {
            let cap = bounded_child::size_in_words(limits.stdout_cap);
            let advice = match started_to {
                StartedTo::AnswerWithItsProtocol => format!(
                    "and printed more than {cap} on stdout, where its answer is one line, so \
                     it was stopped. The limit is not a setting."
                ),
                StartedTo::ReadTheChangelog(_) => format!(
                    "and printed more than {cap} on stdout, so it was stopped. Its stdout is \
                     the JSON of the changesets, which is far smaller for any project; a \
                     changelog that makes the bridge print without end stops here. The limit \
                     is not a setting."
                ),
            };
            format!(
                "{started} {advice}{}",
                what_a_stopped_bridge_printed(stderr)
            )
        }
        bounded_child::Failure::OutputHeldOpen { status, stderr } => format!(
            "{started}, and `java` exited ({status}), but its output was still open {} seconds \
             later, so it has no end to read to. A process that `java` started holds it open: \
             the bridge starts none, so check whether the `java` on PATH is a wrapper that \
             leaves a process running.{}",
            limits.wait_for_output_after_exit.as_secs_f64(),
            what_a_stopped_bridge_printed(stderr)
        ),
        bounded_child::Failure::NotRead(error) => {
            format!("{started}, and its output could not be read: {error}")
        }
    }
}

fn what_a_stopped_bridge_printed(stderr: &[u8]) -> String {
    if stderr.is_empty() {
        String::new()
    } else {
        format!(
            " Before that it printed on stderr:\n{}",
            as_printed_by_the_bridge(&String::from_utf8_lossy(stderr))
        )
    }
}

/// What starts every line of what the bridge printed, wherever the linter
/// shows it: forwarded on stderr or quoted in an error.
///
/// A changelog decides much of what Liquibase prints, so without the mark a
/// changelog could write lines that read as the linter's own (`Hint: ...`,
/// `Error: ...`). A line without the mark is the linter's.
///
/// One line of the linter's own has the mark: the line that stands in a kept
/// stderr for what was left out ([`bounded_child::left_out_line`]). It is
/// part of the stderr the mark is put on, so it cannot be told from a line
/// of the same text that the bridge printed.
pub const PRINTED_BY_THE_BRIDGE: &str = "[bridge]";

/// `printed`, the stdout or stderr of a bridge, as the linter shows it:
/// each line after [`PRINTED_BY_THE_BRIDGE`] and a space, with its control
/// characters written as their escape sequences
/// ([`neutralise::control_characters_escaped`]), so a carriage return
/// cannot overwrite the mark. A tab is kept: the frames of a Java stack
/// trace start with one, and the mark is in front of it. No line break
/// follows the last line.
fn as_printed_by_the_bridge(printed: &str) -> String {
    printed
        .trim_end()
        .lines()
        .map(|line| {
            let shown = neutralise::control_characters_escaped(line, &['\t']);
            format!("{PRINTED_BY_THE_BRIDGE} {shown}")
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The end of a sentence about a `java` that exited: what it printed, as
/// [`as_printed_by_the_bridge`] shows it, or that it printed nothing.
fn and_what_it_printed(stream: &str, printed: &str) -> String {
    if printed.trim().is_empty() {
        format!(" and printed nothing on {stream}")
    } else {
        format!(
            " and printed on {stream}:\n{}",
            as_printed_by_the_bridge(printed)
        )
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
/// with a logging option that [`JVM_OPTIONS`] do not undo (`-Xlog` in
/// `_JAVA_OPTIONS`) prints there too.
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
             read. It exited with {status}{}",
            and_what_it_printed("stdout and stderr", &format!("{stdout}{stderr}"))
        ))
    } else {
        ProbeAnswer::NotAnswered(format!(
            "Bridge JAR exited with {status}{}",
            and_what_it_printed("stderr", stderr)
        ))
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
/// [`LoadError::ChangelogRefused`] when it refused `changelog`, and
/// [`LoadError::BridgeError`] with what it printed otherwise.
fn failure_of_exited_bridge(
    exit_code: Option<i32>,
    status: &str,
    stderr: &str,
    changelog: &Path,
) -> LoadError {
    match refusal_of_bridge(exit_code, stderr) {
        Some(refusal) => changelog_refused(changelog, refusal),
        None => LoadError::BridgeError {
            message: format!(
                "Bridge JAR exited with {status}{}",
                and_what_it_printed("stderr", stderr)
            ),
        },
    }
}

/// The error for a bridge that refused `changelog`, with what it printed
/// about the refusal.
fn changelog_refused(changelog: &Path, refusal: &str) -> LoadError {
    LoadError::ChangelogRefused {
        message: format!(
            "The Liquibase bridge refused the changelog {}:\n{}",
            changelog.display(),
            as_printed_by_the_bridge(refusal)
        ),
    }
}

/// Start of the stderr line a bridge prints when it fails on a changelog.
const BRIDGE_REPORTS_ITS_FAILURE: &str = "Error processing changelog: ";

/// The bridge's stdout as text. The bridge writes UTF-8 whatever the locale
/// of its JVM, so anything else did not come from it, and is an error rather
/// than names with `U+FFFD` in them that no migration holds.
/// `variables_set` gives those of [`VARIABLES_OF_JVM_OPTIONS`] that are
/// set, and is asked only for the error.
fn utf8_of_bridge_stdout(
    stdout: Vec<u8>,
    variables_set: impl FnOnce() -> Vec<&'static str>,
) -> Result<String, LoadError> {
    String::from_utf8(stdout).map_err(|error| LoadError::BridgeError {
        message: format!(
            "The bridge's output is not UTF-8 ({}). The bridge writes UTF-8 under every \
             locale, so something else wrote to its stdout. {}",
            error.utf8_error(),
            what_the_environment_tells_the_jvm(&variables_set())
        ),
    })
}

fn changesets_in(json_str: &str) -> Result<Vec<BridgeChangeset>, serde_json::Error> {
    serde_json::from_str(json_str)
}

/// The most characters the error for a stdout that is not JSON shows of
/// one line of that stdout, and of the parser's error. A line of JSON holds
/// the SQL of every changeset, and the parser quotes the value it did not
/// expect.
const CHARACTERS_SHOWN: usize = 200;

/// What ends a text that is shown up to [`CHARACTERS_SHOWN`].
const REST_LEFT_OUT: &str = " [...]";

/// `text` up to [`CHARACTERS_SHOWN`] characters, with [`REST_LEFT_OUT`]
/// after it when it is longer.
fn start_of(text: &str) -> String {
    match text.char_indices().nth(CHARACTERS_SHOWN) {
        Some((cut, _)) => format!("{}{REST_LEFT_OUT}", &text[..cut]),
        None => text.to_string(),
    }
}

/// The sentence that says the parser did not take `stdout` for the JSON of
/// changesets. The parser's error quotes what it read, so it is cut
/// ([`start_of`]). It needs no escaping: the parser quotes a string as
/// Rust's `Debug` writes it, with every character that
/// [`neutralise::on_one_line`] would escape already escaped.
fn failed_to_parse(error: &serde_json::Error) -> String {
    format!(
        "Failed to parse bridge JSON: {}.",
        start_of(&error.to_string())
    )
}

/// The error for a bridge of this release that exited 0 with `stdout` that
/// is not the JSON of changesets: the parser's error, which of
/// [`VARIABLES_OF_JVM_OPTIONS`] are set (`variables_set`), so that no
/// variable is named as the cause that the JVM never saw, and how `stdout`
/// begins ([`start_of_stdout`]).
fn not_the_json_of_changesets(
    error: &serde_json::Error,
    stdout: &str,
    variables_set: &[&str],
) -> LoadError {
    LoadError::BridgeError {
        message: format!(
            "{} The bridge prints only the JSON of the changesets on stdout, so something \
             else printed there too. {} {}",
            failed_to_parse(error),
            what_the_environment_tells_the_jvm(variables_set),
            start_of_stdout(stdout)
        ),
    }
}

/// What to make of the variables a JVM takes options from, of which
/// `variables_set` are set, when something beside the bridge printed on its
/// stdout. Each example names a variable only when that variable is set:
/// [`JVM_OPTIONS`] undo an `-Xlog` everywhere but in `_JAVA_OPTIONS`, and
/// only the launcher's `JDK_JAVA_OPTIONS` can hold `--show-version`.
fn what_the_environment_tells_the_jvm(variables_set: &[&str]) -> String {
    let Some((last_set, others_set)) = variables_set.split_last() else {
        let [others @ .., last] = &VARIABLES_OF_JVM_OPTIONS;
        return format!(
            "None of {} is set, so no option from the environment made the JVM print there. \
             The `java` on PATH may be a wrapper that prints.",
            listed(others, last, "and")
        );
    };
    let (is, it) = if others_set.is_empty() {
        ("is", "it")
    } else {
        ("are", "them")
    };
    let examples_in_a_variable: Vec<&str> = [
        ("_JAVA_OPTIONS", "-Xlog in _JAVA_OPTIONS"),
        ("JDK_JAVA_OPTIONS", "--show-version in JDK_JAVA_OPTIONS"),
    ]
    .into_iter()
    .filter(|(variable, _)| variables_set.contains(variable))
    .map(|(_, example)| example)
    .collect();
    format!(
        "{} {is} set. Check {it} for an option that makes the JVM print on stdout, such as {}.",
        listed(others_set, last_set, "and"),
        listed(&examples_in_a_variable, "a Java agent", "or")
    )
}

/// `leading` and `last` as a list in a sentence: `A`, `A and B`,
/// `A, B and C`, with `conjunction` for the `and`.
fn listed(leading: &[&str], last: &str, conjunction: &str) -> String {
    if leading.is_empty() {
        last.to_string()
    } else {
        format!("{} {conjunction} {last}", leading.join(", "))
    }
}

/// The most lines of a stdout that is not JSON that the error shows.
const STDOUT_LINES_SHOWN: usize = 5;

/// How a stdout that is not the JSON of changesets begins, as a sentence:
/// its first [`STDOUT_LINES_SHOWN`] lines that are not blank, each cut
/// ([`start_of`]) and shown as [`as_printed_by_the_bridge`] shows what a
/// bridge prints. What printed there ahead of the JSON is in these lines.
fn start_of_stdout(stdout: &str) -> String {
    if stdout.is_empty() {
        return "It printed nothing on stdout.".to_string();
    }
    let first_lines = stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .take(STDOUT_LINES_SHOWN)
        .map(start_of)
        .collect::<Vec<_>>();
    if first_lines.is_empty() {
        return "It printed only blank lines on stdout.".to_string();
    }
    format!(
        "The first lines of its stdout that are not blank:\n{}",
        as_printed_by_the_bridge(&first_lines.join("\n"))
    )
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
                return Err(LoadError::BridgeError {
                    message: format!(
                        "liquibase.search_paths is set, but the bridge JAR at {} does not say \
                         which search path has {}, as the liquibase-bridge.jar of this release \
                         does. Replace it with the liquibase-bridge.jar of this release",
                        jar_path.display(),
                        neutralise::on_one_line(&changeset.xml_file)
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
    Ok(changesets_in(json_str)
        .map_err(|error| LoadError::BridgeError {
            message: failed_to_parse(&error),
        })?
        .into_iter()
        .map(|changeset| unit_as_reported(changeset, &ReportedUnder::TheChangelogDirectory))
        .collect())
}

/// Resolve relative `source_file` and `changelog_file` paths in migration units against a
/// base directory.
///
/// Without search paths the bridge JAR returns paths relative to the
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

/// Load Liquibase migrations with the bridge JAR.
///
/// The `paths` parameter should contain paths to changelog files. With
/// `config.search_paths`, a changelog under none of them is a configuration
/// error before the bridge runs.
///
/// # Errors
///
/// [`LoadError::Config`] when `config.strategy` is not the one value the
/// key takes, or `config.timeout_seconds` is not a timeout. `Config::from_file`
/// rejects both already; this covers a `LiquibaseConfig` built in code.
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
/// changelog names a file ([`ProjectFiles`]).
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

    if let Some(message) = invalid_liquibase_strategy(&config.strategy) {
        return Err(LoadError::Config { message });
    }
    if let Some(message) = invalid_timeout_seconds(config.timeout_seconds) {
        return Err(LoadError::Config { message });
    }

    let units = load_with_bridge(config, paths, files)?;
    child_environment::warn_of_unfilled_variables(&units, &config.pass_env);
    Ok(units)
}

/// The error of a JAR that is missing or older than this release, with what
/// set its path and what the reader does about it. A `bridge_jar_path` line
/// of the config file wins over the JAR the GitHub Action installs, so its
/// writer is told to delete it.
fn saying_what_set_the_jar_path(error: LoadError, config: &LiquibaseConfig) -> LoadError {
    match error {
        LoadError::BridgeError { message } if message.starts_with(JAR_NOT_FOUND) => {
            let source = config.bridge_jar_source;
            let set_by = match source {
                BridgeJarSource::Environment | BridgeJarSource::ConfigFile => {
                    format!(" ({source})")
                }
                BridgeJarSource::BuiltInDefault => String::new(),
            };
            LoadError::BridgeError {
                message: format!("{message}{set_by}\n{}", config.how_to_get_the_bridge_jar()),
            }
        }
        LoadError::BridgeJarReadsEnvironment { message } => LoadError::BridgeJarReadsEnvironment {
            message: match config.advice_for_a_bridge_jar_path_line() {
                Some(advice) => format!("{message}\n{advice}"),
                None => message,
            },
        },
        other => other,
    }
}

/// Load each changelog with the bridge JAR.
fn load_with_bridge(
    config: &LiquibaseConfig,
    paths: &[PathBuf],
    files: &ProjectFiles,
) -> Result<Vec<RawMigrationUnit>, LoadError> {
    let jar_path = config
        .bridge_jar_path
        .as_ref()
        .ok_or_else(|| LoadError::Config {
            message: "liquibase.bridge_jar_path is not set, and the bridge JAR is the only \
                      Liquibase loader"
                .to_string(),
        })?;

    let loader = BridgeLoader::with_search_paths(jar_path.clone(), config.search_paths.clone())
        .passing(config.pass_env.clone())
        .reading(files.clone())
        .stopping_after(Duration::from_secs(config.timeout_seconds));
    load_each_changelog(paths, |path| {
        let mut units = loader
            .load(path)
            .map_err(|error| saying_what_set_the_jar_path(error, config))?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::HOW_TO_GET_THE_BRIDGE_JAR;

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
        {"changeset_id": "2", "sql": "SELECT 2;", "xml_file": "db/002.sql",
         "search_path": null}
    ]"#;

    #[test]
    fn unit_of_a_bridge_given_search_paths_is_under_the_search_path_the_bridge_names() {
        let changesets =
            changesets_in(TWO_CHANGESETS_ONE_FOUND_ONE_UNDER_NO_SEARCH_PATH).expect("bridge json");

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
        let changesets =
            changesets_in(TWO_CHANGESETS_ONE_FOUND_ONE_UNDER_NO_SEARCH_PATH).expect("bridge json");

        let units = units_on_disk_under_search_paths(
            changesets,
            Path::new("src/main/resources"),
            Path::new("bridge.jar"),
        )
        .expect("every entry names its search path");

        assert_eq!(
            units[1].source_file,
            PathBuf::from("src/main/resources/db/002.sql")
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
        let changesets = changesets_in(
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
    const STDERR_REPORTING_A_BRIDGE_FAILURE_MID_LINE: &str =
        "WARNING: retrying after Error processing changelog: db/changelog/001.sql\n";
    const STDERR_OF_A_JVM_OUT_OF_MEMORY: &str =
        "Exception in thread \"main\" java.lang.OutOfMemoryError: Java heap space\n";

    #[rstest::rstest]
    #[case::bridge_that_names_its_search_paths(STDERR_OF_A_BRIDGE_WITH_SEARCH_PATHS)]
    #[case::bridge_that_names_no_search_paths(STDERR_OF_A_BRIDGE_WITHOUT_SEARCH_PATHS)]
    #[case::corrupt_jar(STDERR_OF_A_CORRUPT_JAR)]
    #[case::unrecognised_vm_option(STDERR_OF_AN_UNRECOGNISED_VM_OPTION)]
    #[case::failure_line_start_in_the_middle_of_a_line(STDERR_REPORTING_A_BRIDGE_FAILURE_MID_LINE)]
    #[case::jvm_out_of_memory(STDERR_OF_A_JVM_OUT_OF_MEMORY)]
    fn bridge_failure_that_is_no_refusal_is_reported_as_it_is(#[case] stderr: &str) {
        let error =
            failure_of_exited_bridge(Some(1), "exit status: 1", stderr, Path::new("master.xml"));

        assert_eq!(
            error.to_string(),
            format!(
                "Liquibase bridge failed: Bridge JAR exited with exit status: 1{}",
                and_what_it_printed("stderr", stderr)
            )
        );
        assert!(matches!(error, LoadError::BridgeError { .. }));
    }

    #[test]
    fn bridge_output_that_names_no_search_path_is_an_error_naming_the_jar_and_the_file() {
        let changesets = changesets_in(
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
            "Liquibase bridge failed: liquibase.search_paths is set, but the bridge JAR at \
             tools/liquibase-bridge.jar does not say which search path has db/001.sql, as the \
             liquibase-bridge.jar of this release does. Replace it with the liquibase-bridge.jar \
             of this release"
        );
    }

    #[test]
    fn changelog_outside_every_search_path_is_a_config_error_before_the_bridge_runs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("src/main/resources");
        std::fs::create_dir_all(&root).expect("create root");
        let master = dir.path().join("master.xml");
        std::fs::write(&master, "<databaseChangeLog/>").expect("write master");

        let config = LiquibaseConfig {
            bridge_jar_path: Some(dir.path().join("no-such-bridge.jar")),
            search_paths: vec![root.clone()],
            ..LiquibaseConfig::default()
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
            "{error}"
        );
    }

    fn config_built_in_code_with_strategy(strategy: &str) -> LiquibaseConfig {
        LiquibaseConfig {
            strategy: strategy.to_string(),
            ..LiquibaseConfig::default()
        }
    }

    #[test]
    fn unknown_strategy_in_a_config_built_in_code_is_a_config_error() {
        let error = load_liquibase(&config_built_in_code_with_strategy("invalid-strategy"), &[])
            .expect_err("an unknown strategy should not load");

        assert_eq!(
            error.to_string(),
            "Configuration error: unknown liquibase.strategy 'invalid-strategy'. \
             Valid values: bridge"
        );
    }

    #[rstest::rstest]
    fn strategy_of_a_removed_loader_in_a_config_built_in_code_is_a_config_error(
        #[values("auto", "update-sql")] strategy: &str,
    ) {
        let error = load_liquibase(&config_built_in_code_with_strategy(strategy), &[])
            .expect_err("a removed strategy should not load");

        assert!(
            matches!(
                &error,
                LoadError::Config { message } if message.starts_with(&format!(
                    "liquibase.strategy = \"{strategy}\" was removed in 3.0: the bridge JAR is \
                     the only Liquibase loader"
                ))
            ),
            "{error}"
        );
    }

    #[test]
    fn config_built_in_code_without_a_jar_path_is_a_config_error() {
        let config = LiquibaseConfig {
            bridge_jar_path: None,
            ..LiquibaseConfig::default()
        };

        let error = load_liquibase(&config, &[PathBuf::from("changelog.xml")])
            .expect_err("no JAR path should not load");

        assert_eq!(
            error.to_string(),
            "Configuration error: liquibase.bridge_jar_path is not set, and the bridge JAR is \
             the only Liquibase loader"
        );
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
            format!(
                "Bridge JAR not found at: no-such-dir/liquibase-bridge.jar \
                 (set by the environment variable PG_MIGRATION_LINT_BRIDGE_JAR)\n\
                 {HOW_TO_GET_THE_BRIDGE_JAR}"
            )
        );
    }

    #[test]
    fn missing_jar_at_the_default_path_is_reported_by_its_path_and_how_to_get_it() {
        let config = bridge_config_with_a_missing_jar(BridgeJarSource::BuiltInDefault);

        assert_eq!(
            bridge_error_message(&config),
            format!(
                "Bridge JAR not found at: no-such-dir/liquibase-bridge.jar\n\
                 {HOW_TO_GET_THE_BRIDGE_JAR}"
            )
        );
    }

    const DELETE_THE_BRIDGE_JAR_PATH_LINE: &str = "liquibase.bridge_jar_path in the \
         configuration file sets this path, and it wins over the JAR that `bridge: true` on the \
         GitHub Action installs: with `bridge: true`, delete the bridge_jar_path line.";

    const PUT_THE_JAR_AT_THE_PATH: &str = "Without the Action, put the liquibase-bridge.jar of \
         this release, from the assets of the release on GitHub, at that path. The bridge needs \
         a `java` of version 17 or newer on PATH.";

    #[test]
    fn missing_jar_named_by_the_config_file_says_to_delete_the_line_with_the_action() {
        let config = bridge_config_with_a_missing_jar(BridgeJarSource::ConfigFile);

        assert_eq!(
            bridge_error_message(&config),
            format!(
                "Bridge JAR not found at: no-such-dir/liquibase-bridge.jar \
                 (set by liquibase.bridge_jar_path)\n\
                 {DELETE_THE_BRIDGE_JAR_PATH_LINE} {PUT_THE_JAR_AT_THE_PATH}"
            )
        );
    }

    #[test]
    fn missing_jar_named_by_the_config_file_names_the_installed_jar_the_line_overrides() {
        let dir = tempfile::tempdir().expect("tempdir");
        let installed = dir.path().join("installed-bridge.jar");
        std::fs::write(&installed, "").expect("write the installed JAR");
        let config = LiquibaseConfig {
            overridden_installed_bridge_jar: Some(installed.clone()),
            ..bridge_config_with_a_missing_jar(BridgeJarSource::ConfigFile)
        };

        assert_eq!(
            bridge_error_message(&config),
            format!(
                "Bridge JAR not found at: no-such-dir/liquibase-bridge.jar \
                 (set by liquibase.bridge_jar_path)\n\
                 {DELETE_THE_BRIDGE_JAR_PATH_LINE} The environment variable \
                 PG_MIGRATION_LINT_BRIDGE_JAR names {}, which exists, and the bridge_jar_path \
                 line overrides it. {PUT_THE_JAR_AT_THE_PATH}",
                installed.display()
            )
        );
    }

    #[test]
    fn missing_jar_named_by_the_config_file_does_not_name_an_installed_jar_that_is_not_there() {
        let config = LiquibaseConfig {
            overridden_installed_bridge_jar: Some(PathBuf::from("no-such-dir/installed.jar")),
            ..bridge_config_with_a_missing_jar(BridgeJarSource::ConfigFile)
        };

        let message = bridge_error_message(&config);

        assert!(
            !message.contains("PG_MIGRATION_LINT_BRIDGE_JAR"),
            "{message}"
        );
    }

    #[test]
    fn older_jar_named_by_the_config_file_says_to_delete_the_line_with_the_action() {
        let config = bridge_config_with_a_missing_jar(BridgeJarSource::ConfigFile);

        let error = saying_what_set_the_jar_path(
            jar_reads_the_environment(Path::new("tools/liquibase-bridge.jar")),
            &config,
        );

        assert_eq!(
            error.to_string(),
            format!("{OLDER_JAR_AT_TOOLS}\n{DELETE_THE_BRIDGE_JAR_PATH_LINE}")
        );
    }

    #[rstest::rstest]
    fn older_jar_that_no_line_of_the_config_file_names_gets_no_advice_about_a_line(
        #[values(BridgeJarSource::Environment, BridgeJarSource::BuiltInDefault)]
        source: BridgeJarSource,
    ) {
        let config = bridge_config_with_a_missing_jar(source);

        let error = saying_what_set_the_jar_path(
            jar_reads_the_environment(Path::new("tools/liquibase-bridge.jar")),
            &config,
        );

        assert_eq!(error.to_string(), OLDER_JAR_AT_TOOLS);
    }

    const JVM_NOTE_ABOUT_ITS_OPTIONS: &str =
        "Picked up JAVA_TOOL_OPTIONS: -XX:+ExitOnOutOfMemoryError -Xmx6m\n";

    #[rstest::rstest]
    #[case::jvm_out_of_memory("Terminating due to java.lang.OutOfMemoryError: Java heap space\n")]
    #[case::failure_line_start_in_the_middle_of_a_line(STDERR_REPORTING_A_BRIDGE_FAILURE_MID_LINE)]
    #[case::nothing_printed("")]
    fn refused_status_without_the_failure_line_of_a_bridge_is_an_ordinary_failure(
        #[case] rest_of_stderr: &str,
    ) {
        let stderr = format!("{JVM_NOTE_ABOUT_ITS_OPTIONS}{rest_of_stderr}");

        let failure = failure_of_exited_bridge(
            Some(BRIDGE_REFUSED_EXIT_STATUS),
            "exit status: 3",
            &stderr,
            Path::new("master.xml"),
        );

        assert_eq!(
            failure.to_string(),
            format!(
                "Liquibase bridge failed: Bridge JAR exited with exit status: 3{}",
                and_what_it_printed("stderr", &stderr)
            )
        );
        assert!(matches!(failure, LoadError::BridgeError { .. }));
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
        );

        assert!(
            matches!(failure, LoadError::ChangelogRefused { .. }),
            "{failure:?}"
        );
        assert_eq!(
            failure.to_string(),
            "The Liquibase bridge refused the changelog master.xml:\n\
             [bridge] Error processing changelog: master.xml: why"
        );
    }

    #[test]
    fn failure_line_of_a_bridge_under_another_exit_status_is_not_a_refusal() {
        let failure = failure_of_exited_bridge(
            Some(1),
            "exit status: 1",
            "Error processing changelog: master.xml: why\n",
            Path::new("master.xml"),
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
            "The Liquibase bridge refused the changelog changelog/master.xml:\n\
             [bridge] Error processing changelog: master.xml: the bridge does not read this changelog"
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

    /// Loads `master.xml` with a loader that was already answered with the
    /// protocol, so the stand-in is started once, for the changelog.
    #[cfg(unix)]
    fn load_with_stand_in_for_java_within(script: &str, limits: Limits) -> StandInRun {
        let run = probe_and_load_with_stand_in_for_java_within(script, limits, |loader| {
            let _ = loader.answer_to_the_probe.set(ProbeAnswer::ThisRelease);
        });
        assert!(
            !run.file_beside_the_jar(".asked-for-its-protocol").exists(),
            "{script} was asked for its protocol"
        );
        run
    }

    #[cfg(unix)]
    #[rstest::rstest]
    fn stand_in_that_is_asked_for_its_protocol_notes_that_beside_the_jar(
        #[values(
            "bridge-sleeps-on-the-changelog.sh",
            "bridge-prints-13-kib-that-is-not-a-changeset.sh",
            "bridge-prints-13-kib-of-warnings-and-one-changeset.sh",
            "java-exits-and-leaves-a-process-running.sh"
        )]
        script: &str,
    ) {
        let directory_of_the_jar = tempfile::tempdir().expect("temp dir");
        let jar_path = directory_of_the_jar.path().join("liquibase-bridge.jar");

        BridgeLoader::new(jar_path)
            .java_running_the_jar(&stand_in_for_java(script))
            .arg(PROTOCOL_ARGUMENT)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("the stand-in runs");

        let asked = std::fs::read_to_string(
            directory_of_the_jar
                .path()
                .join("liquibase-bridge.jar.asked-for-its-protocol"),
        );
        assert_eq!(asked.ok().as_deref(), Some("asked\n"));
    }

    #[cfg(unix)]
    fn probe_and_load_with_stand_in_for_java_within(
        script: &str,
        limits: Limits,
        prepare: impl FnOnce(&BridgeLoader),
    ) -> StandInRun {
        let directory_of_the_jar = tempfile::tempdir().expect("temp dir");
        let jar_path = directory_of_the_jar.path().join("liquibase-bridge.jar");
        std::fs::write(&jar_path, "").expect("file standing in for the JAR");
        let mut loader = BridgeLoader::new(jar_path);
        loader.limits = limits;
        prepare(&loader);
        let loaded = loader.load_with_java(&stand_in_for_java(script), Path::new("master.xml"));
        StandInRun {
            directory_of_the_jar,
            loaded,
        }
    }

    #[cfg(unix)]
    const A_FRACTION_OF_A_SECOND: Duration = Duration::from_millis(300);

    #[cfg(unix)]
    const LONG_BEFORE_A_STAND_IN_ENDS_BY_ITSELF: Duration = Duration::from_secs(10);

    #[cfg(unix)]
    const LIMITS_NO_STAND_IN_REACHES: Limits = Limits {
        timeout: Duration::from_secs(120),
        stdout_cap: 64 * 1024,
        stderr_cap: 64 * 1024,
        wait_for_output_after_exit: Duration::from_secs(120),
    };

    #[cfg(unix)]
    fn message_of_a_bridge_error(run: StandInRun) -> String {
        match run.loaded {
            Err(LoadError::BridgeError { message }) => message,
            other => panic!("expected a bridge error, got: {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn bridge_that_hangs_on_its_changelog_is_stopped_at_the_timeout_and_the_setting_is_named() {
        let started = std::time::Instant::now();

        let run = load_with_stand_in_for_java_within(
            "bridge-sleeps-on-the-changelog.sh",
            Limits {
                timeout: A_FRACTION_OF_A_SECOND,
                ..LIMITS_NO_STAND_IN_REACHES
            },
        );

        assert!(started.elapsed() < LONG_BEFORE_A_STAND_IN_ENDS_BY_ITSELF);
        let message = message_of_a_bridge_error(run);
        assert!(
            message.starts_with(
                "The bridge was started to read the changelog master.xml and had not finished \
                 within its timeout (liquibase.timeout_seconds = 0.3), so it was stopped. Raise \
                 the setting (default 300) if the changelogs really take longer to read. A \
                 changelog that makes Liquibase hang or loop ends here too."
            ),
            "{message}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn java_that_hangs_before_it_answers_with_its_protocol_is_stopped_at_the_timeout() {
        let started = std::time::Instant::now();

        let run = probe_and_load_with_stand_in_for_java_within(
            "bridge-sleeps-on-its-protocol.sh",
            Limits {
                timeout: A_FRACTION_OF_A_SECOND,
                ..LIMITS_NO_STAND_IN_REACHES
            },
            |_| {},
        );

        assert!(started.elapsed() < LONG_BEFORE_A_STAND_IN_ENDS_BY_ITSELF);
        assert_eq!(
            message_of_a_bridge_error(run),
            "The bridge was asked for its protocol (--bridge-protocol) and had not answered \
             within its timeout (liquibase.timeout_seconds = 0.3), so it was stopped. It reads \
             no changelog for that, so the `java` on PATH hangs or is very slow to start. Raise \
             the setting (default 300) if it really takes that long."
        );
    }

    #[test]
    fn stderr_a_stopped_bridge_printed_follows_the_message() {
        let message = message_for_a_bridge_without_output(
            &bounded_child::Failure::TimedOut {
                stderr: b"INFO: reading the changelog\n".to_vec(),
            },
            &DEFAULT_LIMITS,
            &StartedTo::ReadTheChangelog(Path::new("master.xml")),
        );

        assert!(
            message.ends_with(
                "(liquibase.timeout_seconds = 300), so it was stopped. Raise the setting \
                 (default 300) if the changelogs really take longer to read. A changelog that \
                 makes Liquibase hang or loop ends here too. Before that it printed on stderr:\n\
                 [bridge] INFO: reading the changelog"
            ),
            "{message}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn bridge_whose_stdout_passes_the_cap_is_stopped_and_the_cap_is_named() {
        let run = load_with_stand_in_for_java_within(
            "bridge-prints-13-kib-that-is-not-a-changeset.sh",
            Limits {
                stdout_cap: 4096,
                ..LIMITS_NO_STAND_IN_REACHES
            },
        );

        assert_eq!(
            message_of_a_bridge_error(run),
            "The bridge was started to read the changelog master.xml and printed more than \
             4 KiB on stdout, so it was stopped. Its stdout is the JSON of the changesets, \
             which is far smaller for any project; a changelog that makes the bridge print \
             without end stops here. The limit is not a setting."
        );
    }

    #[test]
    fn protocol_answer_over_the_stdout_cap_is_not_called_the_json_of_changesets() {
        assert_eq!(
            message_for_a_bridge_without_output(
                &bounded_child::Failure::StdoutPassedItsCap { stderr: Vec::new() },
                &DEFAULT_LIMITS,
                &StartedTo::AnswerWithItsProtocol,
            ),
            "The bridge was asked for its protocol (--bridge-protocol) and printed more than \
             128 MiB on stdout, where its answer is one line, so it was stopped. The limit is \
             not a setting."
        );
    }

    #[cfg(unix)]
    #[test]
    fn java_that_exits_and_leaves_a_process_holding_its_output_is_reported_as_that() {
        let run = load_with_stand_in_for_java_within(
            "java-exits-and-leaves-a-process-running.sh",
            Limits {
                wait_for_output_after_exit: A_FRACTION_OF_A_SECOND,
                ..LIMITS_NO_STAND_IN_REACHES
            },
        );
        let message = message_of_a_bridge_error(run);

        assert!(
            message.starts_with(
                "The bridge was started to read the changelog master.xml, and `java` exited \
                 (exit status: 1), but its output was still open 0.3 seconds later, so it has \
                 no end to read to."
            ),
            "{message}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn stderr_of_a_java_that_left_its_output_held_open_follows_the_message() {
        let exited_with_a_failure = std::process::Command::new("false")
            .status()
            .expect("false runs");

        assert_eq!(
            message_for_a_bridge_without_output(
                &bounded_child::Failure::OutputHeldOpen {
                    status: exited_with_a_failure,
                    stderr: b"wrapper: the JVM was started in the background\n".to_vec(),
                },
                &DEFAULT_LIMITS,
                &StartedTo::ReadTheChangelog(Path::new("master.xml")),
            ),
            "The bridge was started to read the changelog master.xml, and `java` exited (exit \
             status: 1), but its output was still open 5 seconds later, so it has no end to \
             read to. A process that `java` started holds it open: the bridge starts none, so \
             check whether the `java` on PATH is a wrapper that leaves a process running. \
             Before that it printed on stderr:\n\
             [bridge] wrapper: the JVM was started in the background"
        );
    }

    #[cfg(unix)]
    #[test]
    fn java_whose_answer_to_the_protocol_question_passes_the_stdout_cap_is_stopped() {
        let run = probe_and_load_with_stand_in_for_java_within(
            "java-prints-13-kib-whatever-it-is-asked.sh",
            Limits {
                stdout_cap: 4096,
                ..LIMITS_NO_STAND_IN_REACHES
            },
            |_| {},
        );

        assert_eq!(
            message_of_a_bridge_error(run),
            "The bridge was asked for its protocol (--bridge-protocol) and printed more than \
             4 KiB on stdout, where its answer is one line, so it was stopped. The limit is not \
             a setting."
        );
    }

    #[cfg(unix)]
    #[test]
    fn bridge_whose_stderr_passes_the_cap_is_still_read() {
        let run = load_with_stand_in_for_java_within(
            "bridge-prints-13-kib-of-warnings-and-one-changeset.sh",
            Limits {
                stderr_cap: 1024,
                ..LIMITS_NO_STAND_IN_REACHES
            },
        );

        let units = run.loaded.expect("warnings over the cap are no failure");
        assert_eq!(units[0].id, "create-orders");
    }

    #[test]
    fn line_that_says_what_was_left_out_of_stderr_is_not_taken_for_a_refusal() {
        let kept = format!(
            "INFO: first\n{}INFO: last\n",
            bounded_child::left_out_line(600_000, STDERR_CAP_BYTES)
        );

        assert_eq!(
            refusal_of_bridge(Some(BRIDGE_REFUSED_EXIT_STATUS), &kept),
            None
        );
    }

    #[test]
    fn loader_that_is_told_no_timeout_has_the_default_of_the_setting_and_the_caps() {
        let loader = BridgeLoader::new(PathBuf::from("liquibase-bridge.jar"));

        assert_eq!(
            loader.limits,
            Limits {
                timeout: Duration::from_secs(300),
                stdout_cap: 128 * 1024 * 1024,
                stderr_cap: 1024 * 1024,
                wait_for_output_after_exit: Duration::from_secs(5),
            }
        );
    }

    #[test]
    fn timeout_that_is_no_timeout_in_a_config_built_in_code_is_a_config_error() {
        let config = LiquibaseConfig {
            timeout_seconds: 0,
            ..LiquibaseConfig::default()
        };

        let error = load_liquibase(&config, &[]).expect_err("0 seconds is no timeout");

        assert!(
            matches!(
                &error,
                LoadError::Config { message }
                    if message.starts_with("liquibase.timeout_seconds = 0 is not a timeout.")
            ),
            "{error}"
        );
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
                 changelog to read. It exited with exit status: 0 and printed on stdout and stderr:\n\
                 [bridge] pg-migration-lint bridge protocol 20"
            ),
            "{message}"
        );
    }

    const FIRST_LINES_OF_STDOUT: &str = "The first lines of its stdout that are not blank:\n";

    #[cfg(unix)]
    #[test]
    fn jvm_that_logs_on_stdout_is_reported_with_what_it_printed_and_the_jar_is_not_called_older() {
        let run = load_with_stand_in_for_java("bridge-of-a-jvm-that-logs-on-stdout.sh", &[]);

        let error = run.loaded.expect_err("stdout is not JSON");
        assert!(matches!(error, LoadError::BridgeError { .. }), "{error:?}");
        let message = error.to_string();
        assert!(
            message.starts_with("Liquibase bridge failed: Failed to parse bridge JSON: "),
            "{message}"
        );
        assert!(
            message.ends_with(&format!(
                "{FIRST_LINES_OF_STDOUT}\
                 [bridge] [0.002s][info][gc] Using G1\n\
                 [bridge] [{{\"changeset_id\": \"create-orders\", \"sql\": \"CREATE TABLE orders \
                 (id bigint);\", \"xml_file\": \"master.xml\"}}]"
            )),
            "{message}"
        );
        assert!(!message.contains("older"), "{message}");
    }

    #[cfg(unix)]
    #[test]
    fn java_whose_hsperfdata_file_is_locked_is_read_as_any_other() {
        let run = load_with_stand_in_for_java("hotspot-whose-hsperfdata-file-is-locked.sh", &[]);

        let units = run.loaded.expect("the warning is not on stdout");
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].id, "create-orders");
    }

    #[test]
    fn every_java_is_started_with_the_options_that_keep_the_jvm_off_stdout_before_the_jar() {
        let loader = BridgeLoader::new(PathBuf::from("tools/liquibase-bridge.jar"));

        let java = loader.java_running_the_jar("java");

        assert_eq!(
            java.get_args().collect::<Vec<_>>(),
            [
                "-XX:-UsePerfData",
                "-Xlog:disable",
                "-Xlog:all=warning:stderr",
                "-XX:+DisplayVMOutputToStderr",
                "-jar",
                "tools/liquibase-bridge.jar"
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn java_is_started_with_the_options_for_its_protocol_and_for_the_changelog() {
        let run = load_with_stand_in_for_java(
            "bridge-answers-only-a-java-started-with-the-options-of-the-linter.sh",
            &[],
        );

        let units = run.loaded.expect("both starts had the options");
        assert_eq!(units.len(), 1);
    }

    #[cfg(unix)]
    #[rstest::rstest]
    #[case::for_its_protocol(&["-jar", "liquibase-bridge.jar", "--bridge-protocol"])]
    #[case::for_a_changelog(&["-jar", "liquibase-bridge.jar", "--changelog", "master.xml"])]
    #[case::with_the_options_after_the_jar(&[
        "-jar",
        "liquibase-bridge.jar",
        "-XX:-UsePerfData",
        "-Xlog:disable",
        "-Xlog:all=warning:stderr",
        "-XX:+DisplayVMOutputToStderr",
        "--bridge-protocol"
    ])]
    fn stand_in_that_wants_the_options_fails_when_it_is_started_without_them(
        #[case] arguments: &[&str],
    ) {
        let output = std::process::Command::new(stand_in_for_java(
            "bridge-answers-only-a-java-started-with-the-options-of-the-linter.sh",
        ))
        .args(arguments)
        .output()
        .expect("the stand-in runs");

        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "");
    }

    #[cfg(unix)]
    #[test]
    fn options_of_the_jvm_come_before_the_jar_and_the_arguments_of_the_bridge_after_it() {
        let run = load_with_stand_in_for_java("bridge-prints-its-arguments-as-a-changeset.sh", &[]);

        let jar = run.file_beside_the_jar("");
        let units = run.loaded.expect("the stand-in prints one changeset");
        assert!(
            units[0].sql.starts_with(&format!(
                "-XX:-UsePerfData -Xlog:disable -Xlog:all=warning:stderr \
                 -XX:+DisplayVMOutputToStderr -jar {} --changelog changelog/master.xml ",
                jar.display()
            )),
            "{}",
            units[0].sql
        );
    }

    const WARNING_ABOUT_A_LOCKED_HSPERFDATA_FILE: &str = "[0.029s][warning][perf,memops] Cannot \
        use file /tmp/hsperfdata_ci/4711 because it is locked by another process (errno = 11)";

    #[cfg(unix)]
    #[test]
    fn warning_a_java_prints_on_stdout_whatever_its_options_is_shown_in_the_error() {
        let run =
            load_with_stand_in_for_java("java-that-warns-on-stdout-whatever-its-options.sh", &[]);

        let message = message_of_a_bridge_error(run);

        assert!(
            message.starts_with(
                "Failed to parse bridge JSON: invalid type: floating point `0.029`, expected \
                 struct BridgeChangeset at line 1 column 6. The bridge prints only the JSON of \
                 the changesets on stdout, so something else printed there too. "
            ),
            "{message}"
        );
        let json_cut_at_200_characters = format!(
            "[{{\"changeset_id\": \"create-orders\", \"sql\": \"CREATE TABLE orders (id bigint, \
             note text DEFAULT '{} [...]",
            "0".repeat(106)
        );
        assert!(
            message.ends_with(&format!(
                " {FIRST_LINES_OF_STDOUT}[bridge] {WARNING_ABOUT_A_LOCKED_HSPERFDATA_FILE}\n\
                 [bridge] {json_cut_at_200_characters}"
            )),
            "{message}"
        );
    }

    fn message_for_stdout_that_is_not_json(stdout: &str, variables_set: &[&str]) -> String {
        let error = changesets_in(stdout).expect_err("not the JSON of changesets");
        not_the_json_of_changesets(&error, stdout, variables_set).to_string()
    }

    #[test]
    fn error_for_stdout_that_is_not_json_names_no_variable_when_none_is_set() {
        let stdout = format!("{WARNING_ABOUT_A_LOCKED_HSPERFDATA_FILE}\n[]\n");

        assert_eq!(
            message_for_stdout_that_is_not_json(&stdout, &[]),
            format!(
                "Liquibase bridge failed: Failed to parse bridge JSON: invalid type: floating \
                 point `0.029`, expected struct BridgeChangeset at line 1 column 6. The bridge \
                 prints only the JSON of the changesets on stdout, so something else printed \
                 there too. None of JAVA_TOOL_OPTIONS, JDK_JAVA_OPTIONS and _JAVA_OPTIONS is \
                 set, so no option from the environment made the JVM print there. The `java` on \
                 PATH may be a wrapper that prints. {FIRST_LINES_OF_STDOUT}\
                 [bridge] {WARNING_ABOUT_A_LOCKED_HSPERFDATA_FILE}\n\
                 [bridge] []"
            )
        );
    }

    #[rstest::rstest]
    #[case::java_tool_options(
        &["JAVA_TOOL_OPTIONS"],
        "JAVA_TOOL_OPTIONS is set. Check it for an option that makes the JVM print on stdout, \
         such as a Java agent."
    )]
    #[case::jdk_java_options(
        &["JDK_JAVA_OPTIONS"],
        "JDK_JAVA_OPTIONS is set. Check it for an option that makes the JVM print on stdout, \
         such as --show-version in JDK_JAVA_OPTIONS or a Java agent."
    )]
    #[case::underscore_java_options(
        &["_JAVA_OPTIONS"],
        "_JAVA_OPTIONS is set. Check it for an option that makes the JVM print on stdout, such \
         as -Xlog in _JAVA_OPTIONS or a Java agent."
    )]
    #[case::two_without_an_example_of_their_own(
        &["JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS"],
        "JAVA_TOOL_OPTIONS and _JAVA_OPTIONS are set. Check them for an option that makes the \
         JVM print on stdout, such as -Xlog in _JAVA_OPTIONS or a Java agent."
    )]
    #[case::all(
        &["JAVA_TOOL_OPTIONS", "JDK_JAVA_OPTIONS", "_JAVA_OPTIONS"],
        "JAVA_TOOL_OPTIONS, JDK_JAVA_OPTIONS and _JAVA_OPTIONS are set. Check them for an option \
         that makes the JVM print on stdout, such as -Xlog in _JAVA_OPTIONS, --show-version in \
         JDK_JAVA_OPTIONS or a Java agent."
    )]
    fn error_for_stdout_that_is_not_json_names_only_the_variables_that_are_set(
        #[case] variables_set: &[&str],
        #[case] about_the_variables: &str,
    ) {
        let message =
            message_for_stdout_that_is_not_json("[0.002s][info][gc] Using G1\n[]\n", variables_set);

        assert!(
            message.contains(&format!(
                "something else printed there too. {about_the_variables} {FIRST_LINES_OF_STDOUT}"
            )),
            "{message}"
        );
        assert!(!message.contains("None of"), "{message}");
    }

    #[test]
    fn variable_of_jvm_options_with_an_empty_value_or_only_white_space_is_not_set() {
        let set = variables_of_jvm_options_with_a_value(|name| match name {
            "JAVA_TOOL_OPTIONS" => Some(std::ffi::OsString::new()),
            "JDK_JAVA_OPTIONS" => Some(std::ffi::OsString::from(" \t ")),
            "_JAVA_OPTIONS" => Some(std::ffi::OsString::from(" -Xlog:gc")),
            _ => None,
        });

        assert_eq!(set, ["_JAVA_OPTIONS"]);
    }

    #[test]
    fn every_variable_of_jvm_options_is_one_that_every_child_gets() {
        for variable in VARIABLES_OF_JVM_OPTIONS {
            assert!(
                child_environment::ALWAYS_PASSED.contains(&variable),
                "{variable}"
            );
        }
    }

    #[test]
    fn error_for_an_empty_stdout_says_that_nothing_was_printed() {
        let message = message_for_stdout_that_is_not_json("", &[]);

        assert!(
            message.ends_with("may be a wrapper that prints. It printed nothing on stdout."),
            "{message}"
        );
    }

    #[test]
    fn error_for_a_stdout_of_blank_lines_says_that_they_were_blank() {
        let message = message_for_stdout_that_is_not_json("\n \n\t\n\n\n\n", &[]);

        assert!(
            message
                .ends_with("may be a wrapper that prints. It printed only blank lines on stdout."),
            "{message}"
        );
    }

    #[test]
    fn blank_lines_at_the_start_of_stdout_are_not_among_the_lines_shown() {
        let message =
            message_for_stdout_that_is_not_json("\n\n \n\n\n\nwarning of the JVM\n\n[]\n", &[]);

        assert!(
            message.ends_with(&format!(
                "{FIRST_LINES_OF_STDOUT}[bridge] warning of the JVM\n[bridge] []"
            )),
            "{message}"
        );
    }

    #[test]
    fn error_for_stdout_that_is_not_json_shows_its_first_5_lines_only() {
        let message = message_for_stdout_that_is_not_json("1\n2\n3\n4\n5\n6\n7\n", &[]);

        assert!(
            message.ends_with(&format!(
                "{FIRST_LINES_OF_STDOUT}[bridge] 1\n[bridge] 2\n[bridge] 3\n[bridge] 4\n[bridge] 5"
            )),
            "{message}"
        );
    }

    #[test]
    fn line_of_200_characters_is_shown_whole_and_a_longer_one_is_cut_between_characters() {
        let line_of_200 = "å".repeat(200);
        let longer = format!("{line_of_200}ä");

        let message =
            message_for_stdout_that_is_not_json(&format!("{line_of_200}\n{longer}\n"), &[]);

        assert!(
            message.ends_with(&format!(
                "{FIRST_LINES_OF_STDOUT}[bridge] {line_of_200}\n[bridge] {line_of_200} [...]"
            )),
            "{message}"
        );
    }

    #[test]
    fn error_of_the_parser_that_quotes_a_megabyte_of_stdout_is_cut_at_200_characters() {
        let stdout = format!("[\"{}\"]", "0".repeat(1024 * 1024));

        let message = message_for_stdout_that_is_not_json(&stdout, &[]);

        assert!(
            message.starts_with(&format!(
                "Liquibase bridge failed: Failed to parse bridge JSON: invalid type: string \
                 \"{} [...]. The bridge prints only the JSON",
                "0".repeat(200 - "invalid type: string \"".len())
            )),
            "{}",
            start_of(&message)
        );
        assert!(message.len() < 1024, "{} bytes", message.len());
    }

    #[rstest::rstest]
    fn character_the_parser_quotes_from_stdout_is_written_as_its_escape(
        #[values(
            '\n', '\r', '\u{1b}', '\u{7}', '\u{9b}', '\u{2028}', '\u{2029}', '\u{61c}', '\u{ad}',
            '\u{180e}', '\u{200b}', '\u{2060}', '\u{feff}', '\u{200e}', '\u{200f}', '\u{202a}',
            '\u{202e}', '\u{2066}', '\u{2069}'
        )]
        character: char,
    ) {
        let stdout = serde_json::to_string(&[format!("before{character}after")])
            .expect("a string is written as JSON");
        let error = changesets_in(&stdout).expect_err("a string is no changeset");

        let sentence = failed_to_parse(&error);

        assert!(sentence.contains("before"), "{sentence}");
        assert!(!sentence.contains(character), "{sentence:?}");
    }

    #[test]
    fn error_of_the_parser_alone_is_cut_as_well() {
        let stdout = format!("[\"{}\"]", "0".repeat(1024 * 1024));

        let error = parse_bridge_json(&stdout).expect_err("a string is no changeset");

        assert!(
            error.to_string().len() < 512,
            "{}",
            start_of(&error.to_string())
        );
    }

    #[test]
    fn control_characters_in_stdout_that_is_not_json_are_written_as_their_escapes() {
        let message =
            message_for_stdout_that_is_not_json("\u{1b}[2Jwarning\rError: forged\n[]\n", &[]);

        assert!(
            message.ends_with(&format!(
                "{FIRST_LINES_OF_STDOUT}[bridge] \\u{{1b}}[2Jwarning\\rError: forged\n[bridge] []"
            )),
            "{message}"
        );
    }

    #[test]
    fn stdout_that_is_not_utf8_names_only_the_variables_that_are_set() {
        let error =
            utf8_of_bridge_stdout(vec![0xe4], || vec!["JDK_JAVA_OPTIONS"]).expect_err("not UTF-8");

        let message = error.to_string();
        assert!(
            message.ends_with(
                "so something else wrote to its stdout. JDK_JAVA_OPTIONS is set. Check it for \
                 an option that makes the JVM print on stdout, such as --show-version in \
                 JDK_JAVA_OPTIONS or a Java agent."
            ),
            "{message}"
        );
    }

    #[test]
    fn bridge_stdout_that_is_not_utf8_is_an_error_and_no_character_is_replaced() {
        let iso_8859_1 = b"[{\"changeset_id\": \"r\xe4ksm\xf6rg\xe5s\"}]".to_vec();

        let error = utf8_of_bridge_stdout(iso_8859_1, Vec::new).expect_err("not UTF-8");

        assert!(matches!(error, LoadError::BridgeError { .. }), "{error:?}");
        let message = error.to_string();
        assert!(
            message.starts_with(
                "Liquibase bridge failed: The bridge's output is not UTF-8 (invalid utf-8 \
                 sequence of 1 bytes from index 20). The bridge writes UTF-8 under every locale"
            ),
            "{message}"
        );
    }

    #[test]
    fn bridge_stdout_in_utf8_is_taken_as_it_is() {
        let stdout = "[{\"changeset_id\": \"räksmörgås-€-日本\"}]";

        assert_eq!(
            utf8_of_bridge_stdout(stdout.as_bytes().to_vec(), Vec::new).expect("UTF-8"),
            stdout
        );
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
                format!(
                    "Bridge JAR exited with the status{}",
                    and_what_it_printed("stderr", stderr)
                )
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
                 changelog to read. It exited with exit status: 0 and printed on stdout and stderr:\n\
                 [bridge] Usage: java -jar liquibase-bridge.jar --changelog <path>"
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
                format!(
                    "Bridge JAR exited with the status{}",
                    and_what_it_printed("stderr", stderr)
                )
            ),
            _ => panic!("expected no answer"),
        }
    }

    #[test]
    fn hints_about_unfilled_variables_follow_the_failure_of_the_bridge_one_to_a_line() {
        let failure = with_hints_about_unfilled_variables(
            failure_of_exited_bridge(
                Some(1),
                "exit status: 1",
                "Error processing changelog: why\n\n",
                Path::new("master.xml"),
            ),
            &["Hint: first".to_string(), "Hint: second".to_string()],
        );

        assert_eq!(
            failure.to_string(),
            "Liquibase bridge failed: Bridge JAR exited with exit status: 1 and printed \
             on stderr:\n[bridge] Error processing changelog: why\nHint: first\nHint: second"
        );
    }

    #[test]
    fn every_line_the_bridge_printed_is_marked_and_no_line_break_follows_the_last() {
        assert_eq!(
            as_printed_by_the_bridge("INFO: first\r\n\nWARNING: second\n\n"),
            "[bridge] INFO: first\n[bridge]\n[bridge] WARNING: second"
        );
    }

    #[test]
    fn frame_of_a_stack_trace_keeps_its_tab_after_the_mark() {
        assert_eq!(
            as_printed_by_the_bridge(
                "liquibase.exception.ChangeLogParseException: why\n\
                 \tat liquibase.parser.core.xml.XMLChangeLogSAXParser.parseToNode(XMLChangeLogSAXParser.java:131)\n\
                 \t... 12 more\n"
            ),
            "[bridge] liquibase.exception.ChangeLogParseException: why\n\
             [bridge] \tat liquibase.parser.core.xml.XMLChangeLogSAXParser.parseToNode(XMLChangeLogSAXParser.java:131)\n\
             [bridge] \t... 12 more"
        );
    }

    #[test]
    fn line_of_the_bridge_that_reads_as_the_linters_own_is_marked_as_any_other() {
        assert_eq!(
            as_printed_by_the_bridge("Hint: set X\nError: no\nWarning: w\n::error::x\n"),
            "[bridge] Hint: set X\n[bridge] Error: no\n[bridge] Warning: w\n[bridge] ::error::x"
        );
    }

    #[rstest::rstest]
    #[case::carriage_return_that_would_overwrite_the_mark(
        "shown\rHint: forged",
        "[bridge] shown\\rHint: forged"
    )]
    #[case::escape_sequence("a\u{1b}[1A\u{1b}[2Kb", "[bridge] a\\u{1b}[1A\\u{1b}[2Kb")]
    #[case::bell_and_nul("a\u{7}\0b", "[bridge] a\\u{7}\\u{0}b")]
    #[case::character_that_is_no_utf8_and_was_replaced("a\u{fffd}b", "[bridge] a\u{fffd}b")]
    #[case::line_separator("a\u{2028}Hint: forged", "[bridge] a\\u{2028}Hint: forged")]
    fn control_character_the_bridge_printed_is_written_as_its_escape(
        #[case] printed: &str,
        #[case] shown: &str,
    ) {
        assert_eq!(as_printed_by_the_bridge(printed), shown);
    }

    #[test]
    fn refusal_is_still_found_in_stderr_that_holds_control_characters() {
        let failure = failure_of_exited_bridge(
            Some(BRIDGE_REFUSED_EXIT_STATUS),
            "exit status: 3",
            "INFO\u{1b}[2K\nError processing changelog: master.xml: \u{1b}why\nHint: forged\n",
            Path::new("master.xml"),
        );

        assert_eq!(
            failure.to_string(),
            "The Liquibase bridge refused the changelog master.xml:\n\
             [bridge] Error processing changelog: master.xml: \\u{1b}why\n\
             [bridge] Hint: forged"
        );
        assert!(matches!(failure, LoadError::ChangelogRefused { .. }));
    }

    #[test]
    fn failure_of_the_bridge_without_hints_is_reported_as_it_is() {
        let failure = with_hints_about_unfilled_variables(
            failure_of_exited_bridge(
                Some(1),
                "exit status: 1",
                "Error processing changelog: why\n",
                Path::new("master.xml"),
            ),
            &[],
        );

        assert_eq!(
            failure.to_string(),
            "Liquibase bridge failed: Bridge JAR exited with exit status: 1 and printed \
             on stderr:\n[bridge] Error processing changelog: why"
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
    /// Liquibase names, with its line number.
    fn bundled_liquibase_versions_named_in(file: &str, major: &str) -> Vec<(usize, String)> {
        repository_file(file)
            .lines()
            .enumerate()
            .filter(|(_, line)| line.to_lowercase().contains("liquibase"))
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
            "docs/liquibase.md",
            "bridge/README.md",
            "bridge/pom.xml",
            ".github/dependabot.yml",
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
