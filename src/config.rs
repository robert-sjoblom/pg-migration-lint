//! Configuration file parsing
//!
//! Reads pg-migration-lint.toml configuration files.

use crate::input::TransactionMode;
use crate::input::project_files::{ProjectFiles, RootError};
use crate::output::ReportDirectory;
use crate::rules::{
    Finding, RemovedRule, RulesList, Severity, SuccessorInRulesDisabled, WrittenRuleId,
};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use strum::VariantArray;
use strum_macros::{IntoStaticStr, VariantArray};
use thiserror::Error;

/// Why a config file could not be loaded.
///
/// Printing the whole chain (as `main` does with `{:#}`) shows each cause
/// once. `Io` leaves the wrapped error out of its own message and returns it
/// from `source()`. `Parse` is transparent: its message is the `toml` error's
/// message, and it adds no link of its own to the chain.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("IO error reading config file")]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Parse(#[from] toml::de::Error),

    #[error("Invalid configuration: {0}")]
    Validation(String),

    /// The sections and keys of the file that the format does not have, one
    /// message each. A single message follows the header on its line; several
    /// are printed one to a line below it.
    #[error("Invalid configuration:{}", below_header_when_several(.0))]
    UnknownKeys(Vec<String>),
}

fn below_header_when_several(messages: &[String]) -> String {
    let separator = if messages.len() > 1 { "\n" } else { " " };
    messages
        .iter()
        .map(|message| format!("{separator}{message}"))
        .collect()
}

/// A report format, as named by `--format` and `[output] formats`.
///
/// The variants are the only list of formats: the names the tool accepts and
/// the reporters `main` selects both come from them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, VariantArray, IntoStaticStr)]
#[strum(serialize_all = "lowercase")]
pub enum OutputFormat {
    /// SARIF 2.1.0, for GitHub Code Scanning.
    Sarif,
    /// Human-readable text on stdout.
    Text,
}

const REMOVED_SONARQUBE_FORMAT: &str = "sonarqube";

impl OutputFormat {
    /// Reads a format name, ignoring ASCII case. Whitespace and separators
    /// are not trimmed, so `"text,sarif"` is no format.
    ///
    /// # Errors
    ///
    /// Returns [`UnknownOutputFormat`] for any other name, telling a format
    /// that was removed from one that never existed.
    pub fn parse(name: &str) -> Result<Self, UnknownOutputFormat> {
        if let Some(format) = Self::VARIANTS
            .iter()
            .find(|format| name.eq_ignore_ascii_case(format.name()))
        {
            return Ok(*format);
        }
        if name.eq_ignore_ascii_case(REMOVED_SONARQUBE_FORMAT) {
            return Err(UnknownOutputFormat::Removed(name.to_string()));
        }
        Err(UnknownOutputFormat::NeverExisted(name.to_string()))
    }

    /// The lower-case name of the format.
    pub fn name(self) -> &'static str {
        self.into()
    }

    /// The names of all formats, comma-separated, for messages.
    pub fn valid_names() -> String {
        Self::VARIANTS
            .iter()
            .map(|format| format.name())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// A name that [`OutputFormat::parse`] does not accept, as it was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnknownOutputFormat {
    /// A format an earlier version had.
    Removed(String),
    /// A name no version had.
    NeverExisted(String),
}

impl UnknownOutputFormat {
    /// The error message, naming the valid formats. `written` says where the
    /// name stands, such as `in output.formats` or `for --format`.
    pub fn message(&self, written: &str) -> String {
        let valid = OutputFormat::valid_names();
        match self {
            Self::Removed(name) => {
                format!(
                    "the output format '{name}' {written} was removed in 3.0. \
                     Remaining formats: {valid}"
                )
            }
            Self::NeverExisted(name) => {
                format!("unknown output format '{name}' {written}. Valid values: {valid}")
            }
        }
    }
}

/// The exit code threshold: what `cli.fail_on` and `--fail-on` name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailOn {
    /// `none`: findings never change the exit code.
    Never,
    /// A finding at this severity or a higher one makes the run exit 1.
    AtOrAbove(Severity),
}

/// The severity 2.x accepted as a threshold although no finding ever had it.
const REMOVED_BLOCKER_SEVERITY: &str = "blocker";

impl FailOn {
    /// Every value [`FailOn::parse`] accepts, highest threshold first.
    pub const VALID_VALUES: [&'static str; 5] = ["critical", "major", "minor", "info", "none"];

    /// Reads a threshold, ignoring ASCII case.
    ///
    /// # Errors
    ///
    /// Returns [`UnknownFailOn`] for any other value, telling a value that
    /// was removed from one that never existed.
    pub fn parse(value: &str) -> Result<Self, UnknownFailOn> {
        if value.eq_ignore_ascii_case("none") {
            return Ok(Self::Never);
        }
        if let Some(severity) = Severity::parse(value) {
            return Ok(Self::AtOrAbove(severity));
        }
        if value.eq_ignore_ascii_case(REMOVED_BLOCKER_SEVERITY) {
            return Err(UnknownFailOn::Removed(value.to_string()));
        }
        Err(UnknownFailOn::NeverExisted(value.to_string()))
    }

    /// Whether any of `findings` reaches the threshold.
    pub fn is_reached_by(self, findings: &[Finding]) -> bool {
        match self {
            Self::Never => false,
            Self::AtOrAbove(threshold) => {
                findings.iter().any(|finding| finding.severity >= threshold)
            }
        }
    }
}

/// A value that [`FailOn::parse`] does not accept, as it was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnknownFailOn {
    /// A value an earlier version had.
    Removed(String),
    /// A value no version had.
    NeverExisted(String),
}

impl UnknownFailOn {
    /// The error message, naming the valid values. `written` says where the
    /// value stands, such as `in cli.fail_on` or `for --fail-on`.
    pub fn message(&self, written: &str) -> String {
        let valid = FailOn::VALID_VALUES.join(", ");
        match self {
            Self::Removed(value) => {
                format!(
                    "the severity '{value}' {written} was removed in 3.0. No finding ever had \
                     it, so it never failed a run; write none to keep that. \
                     Valid values: {valid}"
                )
            }
            Self::NeverExisted(value) => {
                format!("unknown severity '{value}' {written}. Valid values: {valid}")
            }
        }
    }
}

/// Environment variable that names a bridge JAR installed for the linter.
/// The GitHub Action sets it with `bridge: true`. It is the default of
/// `liquibase.bridge_jar_path` when it is set and not empty.
pub const BRIDGE_JAR_ENV: &str = "PG_MIGRATION_LINT_BRIDGE_JAR";

/// What set `liquibase.bridge_jar_path`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BridgeJarSource {
    /// Nothing did: the path is the built-in default.
    #[default]
    BuiltInDefault,
    /// The environment variable [`BRIDGE_JAR_ENV`].
    Environment,
    /// The `bridge_jar_path` key of the config file.
    ConfigFile,
}

impl std::fmt::Display for BridgeJarSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BuiltInDefault => f.write_str("the default"),
            Self::Environment => write!(f, "set by the environment variable {BRIDGE_JAR_ENV}"),
            Self::ConfigFile => f.write_str("set by liquibase.bridge_jar_path"),
        }
    }
}

/// Main configuration structure
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub migrations: MigrationsConfig,

    #[serde(default)]
    pub liquibase: LiquibaseConfig,

    #[serde(default)]
    pub output: OutputConfig,

    #[serde(default)]
    pub cli: CliConfig,

    #[serde(default)]
    pub rules: RulesConfig,

    /// The directory of the config file this was loaded from, as the path
    /// of the file was given. `None` for a configuration without a file.
    #[serde(skip)]
    pub config_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MigrationsConfig {
    /// Paths to migration directories or changelog files
    #[serde(default = "default_paths")]
    pub paths: Vec<PathBuf>,

    /// Migration ordering strategy
    #[serde(default = "default_strategy")]
    pub strategy: String,

    /// Default schema for unqualified table names (default: "public").
    /// Used to normalize unqualified references so that `orders` and
    /// `public.orders` resolve to the same catalog entry.
    #[serde(default = "default_schema")]
    pub default_schema: String,

    /// How the migration runner sends a plain SQL file to PostgreSQL: one of
    /// [`TransactionMode::config_values`]. The Liquibase strategy does not
    /// read it, as each changeset carries its own setting, and neither does
    /// the goose strategy, where each file does.
    #[serde(
        default = "default_transaction_mode",
        deserialize_with = "transaction_mode_as_written"
    )]
    pub transaction_mode: String,
}

impl MigrationsConfig {
    /// The transaction mode that `transaction_mode` names, which every plain
    /// SQL file gets.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Validation`] listing the valid values when
    /// `transaction_mode` is none of them.
    pub fn plain_sql_transaction_mode(&self) -> Result<TransactionMode, ConfigError> {
        TransactionMode::from_config_value(&self.transaction_mode).ok_or_else(|| {
            ConfigError::Validation(unknown_value_message(
                "migrations.transaction_mode",
                &self.transaction_mode,
                &TransactionMode::config_values(),
            ))
        })
    }
}

impl Default for MigrationsConfig {
    fn default() -> Self {
        Self {
            paths: default_paths(),
            strategy: default_strategy(),
            default_schema: default_schema(),
            transaction_mode: default_transaction_mode(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LiquibaseConfig {
    /// Path to liquibase-bridge.jar
    #[serde(default = "default_bridge_jar_path")]
    pub bridge_jar_path: Option<PathBuf>,

    /// What set `bridge_jar_path`. Not a key of the config file.
    #[serde(skip)]
    pub bridge_jar_source: BridgeJarSource,

    /// The path in [`BRIDGE_JAR_ENV`] when `bridge_jar_path` of the config
    /// file wins over it. Not a key of the config file.
    #[serde(skip)]
    pub overridden_installed_bridge_jar: Option<PathBuf>,

    /// Resource roots that changelog includes are relative to, such as
    /// `src/main/resources`. Empty: the directory of each master changelog.
    #[serde(default)]
    pub search_paths: Vec<PathBuf>,

    /// Exact names of the environment variables that the Liquibase child
    /// processes get beside those a JVM needs, and that a changelog may
    /// read as `${NAME}`. Empty: a changelog reads none.
    #[serde(default)]
    pub pass_env: Vec<String>,

    /// The Liquibase loader: [`LIQUIBASE_STRATEGY`], the only one there is.
    #[serde(default = "default_liquibase_strategy")]
    pub strategy: String,

    /// How many seconds one run of the bridge may take before the linter
    /// stops it: [`TIMEOUT_SECONDS_RANGE`].
    #[serde(default = "default_timeout_seconds")]
    pub timeout_seconds: u64,
}

impl Default for LiquibaseConfig {
    fn default() -> Self {
        Self {
            bridge_jar_path: default_bridge_jar_path(),
            bridge_jar_source: BridgeJarSource::default(),
            overridden_installed_bridge_jar: None,
            search_paths: Vec::new(),
            pass_env: Vec::new(),
            strategy: default_liquibase_strategy(),
            timeout_seconds: default_timeout_seconds(),
        }
    }
}

impl LiquibaseConfig {
    /// What the writer of a `bridge_jar_path` line does when the JAR at that
    /// path cannot be used: the line wins over the JAR the GitHub Action
    /// installs, so with the Action it has to go. `None` when no line of the
    /// config file set the path.
    pub fn advice_for_a_bridge_jar_path_line(&self) -> Option<String> {
        if self.bridge_jar_source != BridgeJarSource::ConfigFile {
            return None;
        }
        let overridden = self
            .overridden_installed_bridge_jar
            .as_ref()
            .filter(|installed| installed.is_file())
            .map(|installed| {
                format!(
                    " The environment variable {BRIDGE_JAR_ENV} names {}, which exists, and the \
                     bridge_jar_path line overrides it.",
                    installed.display()
                )
            })
            .unwrap_or_default();
        Some(format!(
            "liquibase.bridge_jar_path in the configuration file sets this path, and it wins \
             over the JAR that `bridge: true` on the GitHub Action installs: with `bridge: true`, \
             delete the bridge_jar_path line.{overridden}"
        ))
    }

    /// What to do about a bridge JAR that is not at its path, by what set
    /// the path.
    pub fn how_to_get_the_bridge_jar(&self) -> String {
        match self.advice_for_a_bridge_jar_path_line() {
            Some(advice) => format!(
                "{advice} Without the Action, put the liquibase-bridge.jar of this release, \
                 from the assets of the release on GitHub, at that path. The bridge needs a \
                 `java` of version 17 or newer on PATH."
            ),
            None => HOW_TO_GET_THE_BRIDGE_JAR.to_string(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OutputConfig {
    /// Output formats: "sarif", "text". Text goes to stdout; SARIF is the
    /// only format that writes a file, so the default, text alone, writes
    /// none.
    #[serde(default = "default_formats")]
    pub formats: Vec<String>,

    /// Output directory for the report file of a format that writes one.
    /// A report is written to it only through [`Config::report_directory`].
    #[serde(default = "default_output_dir")]
    pub dir: PathBuf,

    /// Optional prefix to strip from finding file paths before emitting reports.
    /// It is matched by whole path components against the report path, which
    /// is relative to the working directory and has no leading `./`.
    /// Useful when running from a project root but the report consumer expects module-relative paths.
    /// Example: `strip_prefix = "impl/"` turns `impl/src/main/...` into `src/main/...`.
    #[serde(default)]
    pub strip_prefix: Option<String>,

    /// Once one rule reports at least this many findings at one severity in
    /// one file, report them as a single finding that lists every location
    /// (see `rules::group_repeated_findings`). 1 makes one finding per rule,
    /// severity and file; 0 turns grouping off.
    #[serde(default = "default_group_threshold")]
    pub group_threshold: usize,
}

impl OutputConfig {
    /// The report formats that `formats` names, each once, in the order
    /// first written.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Validation`] for an empty list, and naming the
    /// first entry that is not a format.
    pub fn report_formats(&self) -> Result<Vec<OutputFormat>, ConfigError> {
        if self.formats.is_empty() {
            return Err(ConfigError::Validation(format!(
                "output.formats is empty. List at least one format. Valid values: {}",
                OutputFormat::valid_names()
            )));
        }
        let mut formats = Vec::with_capacity(self.formats.len());
        for name in &self.formats {
            let format = OutputFormat::parse(name)
                .map_err(|unknown| ConfigError::Validation(unknown.message("in output.formats")))?;
            if !formats.contains(&format) {
                formats.push(format);
            }
        }
        Ok(formats)
    }
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            formats: default_formats(),
            dir: default_output_dir(),
            strip_prefix: None,
            group_threshold: default_group_threshold(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CliConfig {
    /// Exit non-zero if findings meet or exceed this severity
    #[serde(default = "default_fail_on")]
    pub fail_on: String,
}

impl CliConfig {
    /// The exit code threshold that `fail_on` names.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError::Validation`] when `fail_on` is not a threshold.
    pub fn fail_on_threshold(&self) -> Result<FailOn, ConfigError> {
        FailOn::parse(&self.fail_on)
            .map_err(|unknown| ConfigError::Validation(unknown.message("in cli.fail_on")))
    }
}

impl Default for CliConfig {
    fn default() -> Self {
        Self {
            fail_on: default_fail_on(),
        }
    }
}

/// Configuration for rule selection.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(from = "WrittenRulesConfig")]
pub struct RulesConfig {
    /// Rule IDs to disable globally (e.g., `["PGM006", "PGM101"]`).
    /// Findings from disabled rules are not emitted.
    /// Invalid rule IDs cause a config-load error (exit 2). The ID of a
    /// removed rule is left out and recorded in `removed`.
    pub disabled: Vec<crate::rules::RuleId>,

    /// Rule IDs to force-enable, overriding a rule's `default_enabled()`.
    /// Some rules default to disabled because they fire often enough in
    /// practice to drown out other findings -- run `--list-rules disabled`
    /// to see which ones. Listing a rule here that is already enabled by
    /// default has no effect.
    /// Invalid rule IDs cause a config-load error (exit 2), as does listing
    /// the same rule in both `enabled` and `disabled`. The ID of a removed
    /// rule is left out and recorded in `removed`.
    pub enabled: Vec<crate::rules::RuleId>,

    /// The removed rules that `disabled` and `enabled` named, one entry per
    /// list and rule, `disabled` first.
    #[serde(skip)]
    pub removed: Vec<RemovedRuleSetting>,
}

/// A removed rule that a `[rules]` list names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemovedRuleSetting {
    /// The list that names the rule.
    pub list: RulesList,
    /// The rule it names.
    pub rule: &'static RemovedRule,
    /// Whether `rules.disabled` lists the rule that `rule` was merged into.
    pub successor: SuccessorInRulesDisabled,
}

impl RemovedRuleSetting {
    /// The warning that tells the user the setting names a removed rule.
    pub fn warning(&self) -> String {
        self.rule.warning(self.list, self.successor)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenRulesConfig {
    #[serde(default)]
    disabled: Vec<WrittenRuleId>,
    #[serde(default)]
    enabled: Vec<WrittenRuleId>,
}

impl From<WrittenRulesConfig> for RulesConfig {
    fn from(written: WrittenRulesConfig) -> Self {
        let (disabled, removed_in_disabled) = existing_and_removed_rules(written.disabled);
        let (enabled, removed_in_enabled) = existing_and_removed_rules(written.enabled);
        let successor_of = |rule: &RemovedRule| match rule.merged_into() {
            Some(successor) if disabled.contains(&successor) => SuccessorInRulesDisabled::Listed,
            _ => SuccessorInRulesDisabled::NotListed,
        };
        let mention = |list, rule| RemovedRuleSetting {
            list,
            rule,
            successor: successor_of(rule),
        };
        let removed = removed_in_disabled
            .into_iter()
            .map(|rule| mention(RulesList::Disabled, rule))
            .chain(
                removed_in_enabled
                    .into_iter()
                    .map(|rule| mention(RulesList::Enabled, rule)),
            )
            .collect();
        Self {
            disabled,
            enabled,
            removed,
        }
    }
}

fn existing_and_removed_rules(
    written: Vec<WrittenRuleId>,
) -> (Vec<crate::rules::RuleId>, Vec<&'static RemovedRule>) {
    let mut existing = Vec::with_capacity(written.len());
    let mut removed = Vec::new();
    for id in written {
        match id {
            WrittenRuleId::Existing(id) => existing.push(id),
            WrittenRuleId::Removed(rule) => {
                if !removed.contains(&rule) {
                    removed.push(rule);
                }
            }
        }
    }
    (existing, removed)
}

impl RulesConfig {
    /// Whether `id` is active under this configuration.
    ///
    /// Applies the same disabled/enabled/`default_enabled()` precedence used
    /// by the main lint flow's `active_rules` computation, so `--list-rules
    /// --config` reports the same effective state a real lint run would use.
    /// `Config::validate` rejects a rule listed in both `enabled` and
    /// `disabled`, so the two checks below never conflict.
    pub fn is_enabled(&self, id: crate::rules::RuleId) -> bool {
        !self.disabled.contains(&id) && (id.default_enabled() || self.enabled.contains(&id))
    }
}

fn default_paths() -> Vec<PathBuf> {
    vec![PathBuf::from("db/migrations")]
}

fn default_schema() -> String {
    "public".to_string()
}

fn default_strategy() -> String {
    "filename_lexicographic".to_string()
}

fn default_transaction_mode() -> String {
    TransactionMode::DEFAULT_FOR_PLAIN_SQL
        .config_value()
        .to_string()
}

/// The `transaction_mode` value as the file has it, whatever its TOML type,
/// so that `transaction_mode = true` is rejected with the valid values like
/// any other unknown value.
fn transaction_mode_as_written<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(match toml::Value::deserialize(deserializer)? {
        toml::Value::String(value) => value,
        not_a_string => not_a_string.to_string(),
    })
}

fn default_bridge_jar_path() -> Option<PathBuf> {
    Some(PathBuf::from("tools/liquibase-bridge.jar"))
}

fn default_liquibase_strategy() -> String {
    LIQUIBASE_STRATEGY.to_string()
}

fn default_timeout_seconds() -> u64 {
    DEFAULT_TIMEOUT_SECONDS
}

fn default_formats() -> Vec<String> {
    vec![OutputFormat::Text.name().to_string()]
}

fn default_output_dir() -> PathBuf {
    PathBuf::from("build/reports/migration-lint")
}

fn default_group_threshold() -> usize {
    5
}

fn default_fail_on() -> String {
    "critical".to_string()
}

/// The values `[migrations] strategy` accepts.
pub const MIGRATION_STRATEGIES: [&str; 3] = ["filename_lexicographic", "liquibase", "goose"];

/// The one value `[liquibase] strategy` accepts: the bridge JAR is the only
/// Liquibase loader.
pub const LIQUIBASE_STRATEGY: &str = "bridge";

/// The values `[liquibase] strategy` had in 2.x for the loaders that started
/// the Liquibase CLI.
const LIQUIBASE_STRATEGIES_REMOVED_IN_3_0: [&str; 2] = ["auto", "update-sql"];

/// The default of `[liquibase] timeout_seconds`.
pub const DEFAULT_TIMEOUT_SECONDS: u64 = 300;

/// The values `[liquibase] timeout_seconds` accepts: from a second to a day.
pub const TIMEOUT_SECONDS_RANGE: std::ops::RangeInclusive<u64> = 1..=86_400;

/// What is wrong with `seconds` as `[liquibase] timeout_seconds`, or `None`
/// when it is in [`TIMEOUT_SECONDS_RANGE`]. The key has no value that
/// stands for "no timeout".
pub fn invalid_timeout_seconds(seconds: u64) -> Option<String> {
    if TIMEOUT_SECONDS_RANGE.contains(&seconds) {
        return None;
    }
    Some(format!(
        "liquibase.timeout_seconds = {seconds} is not a timeout. Write the number of seconds \
         one run of the bridge may take, from {} to {} (a day). There is no value for \
         \"no timeout\"; the default is {DEFAULT_TIMEOUT_SECONDS}",
        TIMEOUT_SECONDS_RANGE.start(),
        TIMEOUT_SECONDS_RANGE.end()
    ))
}

/// What the bridge JAR needs and where to get it, for a reader whose setup
/// has none.
pub const HOW_TO_GET_THE_BRIDGE_JAR: &str = "The bridge needs a `java` of version 17 or newer on \
     PATH and the liquibase-bridge.jar of this release: set `bridge: true` on the GitHub Action, \
     which installs it, or download it from the assets of the release on GitHub and set \
     liquibase.bridge_jar_path to it.";

/// What is wrong with `value` as `[liquibase] strategy`, or `None` when it
/// is [`LIQUIBASE_STRATEGY`]. A value 2.x had gets what to do in its place.
/// How to get the bridge JAR is not part of it: `unknown_keys` adds that
/// once for a config file of a Liquibase project.
pub fn invalid_liquibase_strategy(value: &str) -> Option<String> {
    if value == LIQUIBASE_STRATEGY {
        None
    } else if LIQUIBASE_STRATEGIES_REMOVED_IN_3_0.contains(&value) {
        Some(format!(
            "liquibase.strategy = \"{value}\" was removed in 3.0: the bridge JAR is the only \
             Liquibase loader, and `liquibase update-sql` is no longer run. Delete the line, or \
             write strategy = \"{LIQUIBASE_STRATEGY}\""
        ))
    } else {
        Some(unknown_value_message(
            "liquibase.strategy",
            value,
            &[LIQUIBASE_STRATEGY],
        ))
    }
}

/// The message for a `key` whose `value` is none of the `valid` ones.
pub fn unknown_value_message(key: &str, value: &str, valid: &[&str]) -> String {
    format!(
        "unknown {key} '{value}'. Valid values: {}",
        valid.join(", ")
    )
}

/// One section of the config file.
struct ConfigSection {
    name: &'static str,
    /// The keys the section accepts. The structs reject unknown fields too
    /// (`deny_unknown_fields`); this list is what lets [`unknown_keys`] say
    /// what a section takes.
    keys: &'static [&'static str],
    /// The section's `--explain-config` text.
    reference: &'static str,
}

/// Every section of the config file: the only list of them.
const CONFIG_SECTIONS: &[ConfigSection] = &[
    ConfigSection {
        name: "migrations",
        keys: &["paths", "strategy", "default_schema", "transaction_mode"],
        reference: SECTION_MIGRATIONS,
    },
    ConfigSection {
        name: "liquibase",
        keys: &[
            "bridge_jar_path",
            "search_paths",
            "pass_env",
            "strategy",
            "timeout_seconds",
        ],
        reference: SECTION_LIQUIBASE,
    },
    ConfigSection {
        name: "output",
        keys: &["formats", "dir", "strip_prefix", "group_threshold"],
        reference: SECTION_OUTPUT,
    },
    ConfigSection {
        name: "cli",
        keys: &["fail_on"],
        reference: SECTION_CLI,
    },
    ConfigSection {
        name: "rules",
        keys: &["disabled", "enabled"],
        reference: SECTION_RULES,
    },
];

/// A key 2.x had that is no key of its section any more.
struct RemovedKey {
    section: &'static str,
    key: &'static str,
    /// What the writer of the key does now, given the value written and the
    /// keys of the section it is written in. It follows
    /// "{section}.{key} was removed in 3.0. " in the message.
    advice: fn(&toml::de::DeValue<'_>, &toml::de::DeTable<'_>) -> String,
}

/// Every key removed in 3.0.
const KEYS_REMOVED_IN_3_0: &[RemovedKey] = &[
    RemovedKey {
        section: "migrations",
        key: "include",
        advice: advice_for_a_key_that_never_had_an_effect,
    },
    RemovedKey {
        section: "migrations",
        key: "exclude",
        advice: advice_for_a_key_that_never_had_an_effect,
    },
    RemovedKey {
        section: "migrations",
        key: "run_in_transaction",
        advice: advice_for_run_in_transaction,
    },
    RemovedKey {
        section: "liquibase",
        key: "binary_path",
        advice: advice_for_binary_path,
    },
    RemovedKey {
        section: "liquibase",
        key: "properties_file",
        advice: advice_for_properties_file,
    },
];

fn advice_for_a_key_that_never_had_an_effect(
    _written: &toml::de::DeValue<'_>,
    _section: &toml::de::DeTable<'_>,
) -> String {
    "It never had any effect; delete it from the configuration file".to_string()
}

fn advice_for_binary_path(
    _written: &toml::de::DeValue<'_>,
    _section: &toml::de::DeTable<'_>,
) -> String {
    "It named the Liquibase CLI for `liquibase update-sql`, which is no longer run: the bridge \
     JAR is the only Liquibase loader. Delete this line"
        .to_string()
}

fn advice_for_properties_file(
    _written: &toml::de::DeValue<'_>,
    _section: &toml::de::DeTable<'_>,
) -> String {
    "Only `liquibase update-sql` read it, as --defaults-file, and that loader is no longer run. \
     The bridge JAR, the only Liquibase loader, never read it; delete this line"
        .to_string()
}

/// What to do about a `run_in_transaction` line that has the value `written`
/// in the `[migrations]` section `migrations`. The Liquibase strategy never
/// read the key. For plain SQL, `true` was written both for a runner that
/// wraps each file in a transaction and for golang-migrate, which does not,
/// so it has no single successor.
fn advice_for_run_in_transaction(
    written: &toml::de::DeValue<'_>,
    migrations: &toml::de::DeTable<'_>,
) -> String {
    let written_in_section = |key: &str| {
        migrations
            .iter()
            .find(|(name, _)| name.get_ref() == key)
            .map(|(_, value)| value.get_ref())
    };
    if written_in_section("strategy").and_then(|strategy| strategy.as_str()) == Some("liquibase") {
        return "It was never read under strategy = \"liquibase\", where the bridge gives the \
                setting per changeset; delete this line"
            .to_string();
    }
    if written_in_section("transaction_mode").is_some() {
        return "Delete this line; transaction_mode is already set".to_string();
    }
    match written.as_bool() {
        Some(true) => "If the runner really wraps each file in a transaction, write \
             transaction_mode = \"one_transaction_per_file\" in its place. \
             golang-migrate does not: for it delete this line, as the default, \
             transaction_mode = \"one_query_per_file\", is what it does unless \
             x-multi-statement is on, or write \
             transaction_mode = \"one_statement_at_a_time\" in its place with \
             x-multi-statement=true"
            .to_string(),
        Some(false) => "With golang-migrate and x-multi-statement=true, or any runner that \
             sends each statement on its own, write \
             transaction_mode = \"one_statement_at_a_time\" in its place, which is the same \
             behaviour. With golang-migrate without it, delete this line: the default, \
             transaction_mode = \"one_query_per_file\", accepts a CONCURRENTLY statement in \
             a file of its own"
            .to_string(),
        None => format!(
            "Write transaction_mode in its place, with one of: {}",
            TransactionMode::config_values().join(", ")
        ),
    }
}

/// What to tell the writer of `key` in `[section]`, who gave it the value
/// `written` next to the other keys of `section_as_written`.
fn message_for_key_not_in_section(
    section: &ConfigSection,
    key: &str,
    written: &toml::de::DeValue<'_>,
    section_as_written: &toml::de::DeTable<'_>,
) -> String {
    if let Some(removed) = KEYS_REMOVED_IN_3_0
        .iter()
        .find(|removed| removed.section == section.name && removed.key == key)
    {
        return format!(
            "{}.{key} was removed in 3.0. {}",
            section.name,
            (removed.advice)(written, section_as_written)
        );
    }
    format!(
        "unknown key '{key}' in [{}]. Valid keys: {}{}",
        section.name,
        section.keys.join(", "),
        pointer_to_sections_with_key(key)
    )
}

/// What to tell the writer of `[liquibase] strategy` when the value `written`
/// is not the one there is, so that it is reported with its line and in the
/// same run as the removed keys beside it. `None` for the valid value, for
/// any other key, and for a value that is no string, which serde rejects.
fn message_for_liquibase_strategy(
    section: &ConfigSection,
    key: &str,
    written: &toml::de::DeValue<'_>,
) -> Option<String> {
    if section.name != "liquibase" || key != "strategy" {
        return None;
    }
    invalid_liquibase_strategy(written.as_str()?)
}

/// Whether `[section] key = written` is a line of the removed loader whose
/// writer now needs the bridge JAR: a strategy 2.x had, or `binary_path`.
fn is_left_from_the_removed_loader(
    section: &ConfigSection,
    key: &str,
    written: &toml::de::DeValue<'_>,
) -> bool {
    section.name == "liquibase"
        && (key == "binary_path"
            || key == "strategy"
                && written
                    .as_str()
                    .is_some_and(|value| LIQUIBASE_STRATEGIES_REMOVED_IN_3_0.contains(&value)))
}

fn is_a_liquibase_project(document: &toml::de::DeTable<'_>) -> bool {
    document.iter().any(|(section, value)| {
        section.get_ref() == "migrations"
            && matches!(
                value.get_ref(),
                toml::de::DeValue::Table(keys)
                    if keys.iter().any(|(key, written)| {
                        key.get_ref() == "strategy"
                            && written.get_ref().as_str() == Some("liquibase")
                    })
            )
    })
}

fn section_names() -> impl Iterator<Item = &'static str> {
    CONFIG_SECTIONS.iter().map(|section| section.name)
}

/// `". 'key' is a key of [section]"` for the sections that have `key`, or
/// nothing when no section has it.
fn pointer_to_sections_with_key(key: &str) -> String {
    let sections_with_key: Vec<String> = CONFIG_SECTIONS
        .iter()
        .filter(|section| section.keys.contains(&key))
        .map(|section| format!("[{}]", section.name))
        .collect();
    if sections_with_key.is_empty() {
        return String::new();
    }
    format!(". '{key}' is a key of {}", sections_with_key.join(" and "))
}

/// Whether the name at `name_offset` of `contents` is written as `[[name]]`.
fn is_array_of_tables_header(contents: &str, name_offset: usize) -> bool {
    contents[..name_offset]
        .trim_end_matches([' ', '\t'])
        .ends_with("[[")
}

fn sets_bridge_jar_path(document: &toml::de::DeTable<'_>) -> bool {
    document.iter().any(|(section, value)| {
        section.get_ref() == "liquibase"
            && matches!(
                value.get_ref(),
                toml::de::DeValue::Table(keys)
                    if keys.iter().any(|(key, _)| key.get_ref() == "bridge_jar_path")
            )
    })
}

/// One message for each section or key of the config file `contents` that the
/// format does not have, in file order, each with its line, its section and
/// what is valid there. `document` is `contents` parsed.
fn unknown_keys(contents: &str, document: &toml::de::DeTable<'_>) -> Vec<String> {
    let valid_sections = || {
        section_names()
            .map(|section| format!("[{section}]"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut unknown: Vec<(usize, String)> = Vec::new();
    let mut last_line_of_the_removed_loader: Option<usize> = None;
    for (section, value) in document {
        let name = section.get_ref();
        let offset = section.span().start;
        let Some(known) = CONFIG_SECTIONS.iter().find(|known| known.name == name) else {
            let message = match value.get_ref() {
                toml::de::DeValue::Table(_) => format!(
                    "unknown section [{name}]. Valid sections: {}",
                    valid_sections()
                ),
                toml::de::DeValue::Array(_) if is_array_of_tables_header(contents, offset) => {
                    format!(
                        "unknown section [[{name}]]. Valid sections: {}",
                        valid_sections()
                    )
                }
                _ => format!(
                    "unknown key '{name}' outside any section. Every key belongs to one of {}{}",
                    valid_sections(),
                    pointer_to_sections_with_key(name)
                ),
            };
            unknown.push((offset, message));
            continue;
        };
        let toml::de::DeValue::Table(keys) = value.get_ref() else {
            continue;
        };
        for (key, written) in keys {
            let message = if known.keys.contains(&key.get_ref().as_ref()) {
                message_for_liquibase_strategy(known, key.get_ref(), written.get_ref())
            } else {
                Some(message_for_key_not_in_section(
                    known,
                    key.get_ref(),
                    written.get_ref(),
                    keys,
                ))
            };
            if let Some(message) = message {
                let offset = key.span().start;
                if is_left_from_the_removed_loader(known, key.get_ref(), written.get_ref()) {
                    last_line_of_the_removed_loader =
                        last_line_of_the_removed_loader.max(Some(offset));
                }
                unknown.push((offset, message));
            }
        }
    }
    let says_how_to_get_the_bridge_jar =
        last_line_of_the_removed_loader.filter(|_| is_a_liquibase_project(document));
    unknown.sort_by_key(|(offset, _)| *offset);
    unknown
        .into_iter()
        .map(|(offset, message)| {
            let line = contents[..offset].matches('\n').count() + 1;
            if says_how_to_get_the_bridge_jar == Some(offset) {
                format!("line {line}: {message}. {HOW_TO_GET_THE_BRIDGE_JAR}")
            } else {
                format!("line {line}: {message}")
            }
        })
        .collect()
}

const SECTION_MIGRATIONS: &str = "\
[migrations]

  Note: relative paths in the config file are resolved relative to the
  config file's directory, not the current working directory. This allows
  running the tool from any directory with --config pointing at the file.

  paths = [\"db/migrations\"]
    Paths to migration directories or changelog files.
    Type: list of paths
    Default: [\"db/migrations\"]

  strategy = \"filename_lexicographic\"
    Migration ordering strategy. \"filename_lexicographic\" sorts by
    filename, comparing a run of digits as a number (V2 before V10).
    \"goose\" reads goose SQL migrations: the statements between
    \"-- +goose Up\" and \"-- +goose Down\" of each file, ordered by
    the version number the filename starts with.
    Any other value is a config error.
    Type: string
    Values: \"filename_lexicographic\", \"liquibase\", \"goose\"
    Default: \"filename_lexicographic\"

  default_schema = \"public\"
    Schema applied to unqualified table names so that `orders` and
    `public.orders` resolve to the same catalog entry.
    Type: string
    Default: \"public\"

  transaction_mode = \"one_query_per_file\"
    How the migration runner sends a plain SQL file to PostgreSQL, which
    decides the transaction each statement runs in. PGM003 and PGM024
    read it. The \"liquibase\" strategy ignores it: each changeset carries
    its own runInTransaction. The \"goose\" strategy ignores it too: a
    file runs in one transaction unless it holds
    \"-- +goose NO TRANSACTION\".
      \"one_query_per_file\": the runner opens no transaction and sends
        the file as one query. golang-migrate does this unless
        x-multi-statement is on. PostgreSQL runs a file of one statement
        outside a transaction block, and a file of several statements
        inside one.
      \"one_statement_at_a_time\": the runner opens no transaction and
        sends each statement on its own. golang-migrate does this with
        x-multi-statement=true. Each statement is a transaction of its
        own unless the file opens one with BEGIN.
      \"one_transaction_per_file\": the runner opens a transaction and
        runs the file in it. golang-migrate never does.
    Type: string
    Values: \"one_query_per_file\", \"one_statement_at_a_time\",
      \"one_transaction_per_file\"
    Any other value is a config error.
    Default: \"one_query_per_file\"
";

const SECTION_LIQUIBASE: &str = "\
[liquibase]

  bridge_jar_path = \"tools/liquibase-bridge.jar\"
    Path to the liquibase-bridge.jar, which reads the changelogs and is
    the only Liquibase loader. Running the JAR needs a java of version
    17 or newer on PATH.
    Type: path (optional)
    Default: the path in the environment variable
      PG_MIGRATION_LINT_BRIDGE_JAR when it is set and not empty, used as
      it is written. The GitHub Action sets it with `bridge: true`, to
      the JAR it installed. Otherwise \"tools/liquibase-bridge.jar\".
      A bridge_jar_path written here always wins over the variable.

  search_paths = [\"src/main/resources\"]
    Resource roots of the changelogs, for includes written relative to
    the classpath (the Spring Boot layout): a master at
    src/main/resources/db/changelog/master.yaml that includes
    \"db/changelog/001.sql\". Each migrations.paths entry must be under one
    of them; it is opened by its path relative to that root, and its
    includes resolve against all of them. Findings and --changed-files
    keep using the paths of the files on disk. An empty entry is a
    config error.
    Leave it out when includes are relative to the master changelog's
    directory.
    Type: array of paths (directories)
    Default: [] (the directory of each master changelog)

  pass_env = [\"DEPLOY_REGION\"]
    Environment variables a changelog may read as ${NAME}. The java
    the linter starts for the bridge JAR gets only the variables a JVM
    needs to run (PATH, JAVA_HOME, JAVA_TOOL_OPTIONS, JDK_JAVA_OPTIONS,
    _JAVA_OPTIONS, LANG, LANGUAGE, LC_*, TZ, TMPDIR, TEMP, TMP, HOME)
    and the ones listed here. No LIQUIBASE_* variable is passed unless
    it is listed. The bridge fills into ${...} only the listed
    variables, after the changelog's own properties, and no Java
    system property. An entry is the exact name of one variable
    (letters, digits and '_'); a pattern is a config error, and so
    are two entries that differ only in letter case.
    Type: array of strings
    Default: [] (no environment variable is filled into ${NAME})

  strategy = \"bridge\"
    The Liquibase loader. The bridge JAR is the only one, so the key
    has one value and can be left out. Any other value is a config
    error, whatever [migrations] strategy is; \"auto\" and
    \"update-sql\", which 2.x had, are rejected with what to do instead.
    Type: string
    Values: \"bridge\"
    Default: \"bridge\"

  timeout_seconds = 300
    How many seconds one run of the bridge may take: the java that
    reads one migrations.paths entry, and the one that is asked for
    its protocol first. A run that takes longer is stopped and the
    lint fails (exit 2), so a changelog that makes Liquibase hang or
    loop holds the bridge no longer than this. Raise it when the
    changelogs really take longer to read. There is no value for
    \"no timeout\": 0, a negative number and more than 86400 (a day)
    are config errors.
    The output of a run is bounded too, by limits that are not
    settings: a bridge that prints more than 128 MiB on stdout is
    stopped and the lint fails, and of more than 1 MiB on stderr only
    the whole lines of the first and of the last half are kept, around
    a line that says how much was left out.
    Type: integer (seconds)
    Default: 300
";

const SECTION_OUTPUT: &str = "\
[output]

  formats = [\"text\"]
    Output formats to produce. \"text\" prints the findings on stdout.
    \"sarif\" writes findings.sarif to dir. With the default no report
    file is written. Names are read in any letter case. A name listed
    more than once counts once. An unknown name is a config error, and
    so is an empty list.
    Type: list of strings
    Values: \"sarif\", \"text\"
    Default: [\"text\"]

  dir = \"build/reports/migration-lint\"
    Directory where the SARIF report is written. A plain lint run uses
    it only when formats names \"sarif\"; github-review always writes
    its report here. It must be inside the project (under the working
    directory, or under the directory of the config file when that holds
    the working directory) and reached through no symbolic link; anything
    else is a config error (exit 2).
    Type: path
    Default: \"build/reports/migration-lint\"

  strip_prefix = \"impl/\"
    Optional prefix to strip from finding file paths before emitting reports.
    Report paths are relative to the working directory, without a leading
    \"./\"; the prefix is matched against that path by whole components.
    Useful when running from a project root but the report consumer expects
    module-relative paths.
    Type: string (optional)
    Default: none

  group_threshold = 5
    Once one rule reports at least this many findings in one file, they are
    reported as a single finding at the lowest line that names the lines of
    the others. Findings at different severities are grouped separately.
    The group counts as one finding for the finding count. A single-file
    changelog may want 0, since a new violation can join an existing group
    instead of showing up as a new alert.
    1 makes one finding per rule, severity and file; 0 turns grouping off.
    Type: integer
    Default: 5
";

const SECTION_CLI: &str = "\
[cli]

  fail_on = \"critical\"
    Exit non-zero if any finding meets or exceeds this severity.
    Set to \"none\" to always exit 0.
    Type: string
    Values: \"critical\", \"major\", \"minor\", \"info\", \"none\"
    Default: \"critical\"
";

const SECTION_RULES: &str = "\
[rules]

  disabled = []
    Rule IDs to disable globally. Findings from disabled rules are not emitted.
    Example: [\"PGM006\", \"PGM101\"]
    Rule IDs are read in any letter case, here and in enabled.
    The ID of a removed rule is ignored, here and in enabled, with one
    warning on stderr per list that names it.
    Type: list of strings
    Default: []

  enabled = []
    Rule IDs to force-enable. Some rules are opt-in and only run when
    listed here -- run `--list-rules disabled` to see which ones. Listing
    an already-default-on rule has no effect. Listing the same rule in
    both enabled and disabled is a config error.
    Type: list of strings (same syntax as disabled above)
    Default: []
";

/// Print configuration reference for a specific section, or all sections.
///
/// Pass `"all"` to print everything, or a section name like `"migrations"`.
/// Returns an error for unknown section names.
pub fn explain_config(section: &str) -> Result<(), ConfigError> {
    if section == "all" {
        for (i, known) in CONFIG_SECTIONS.iter().enumerate() {
            if i > 0 {
                crate::stdout_lines!();
            }
            crate::neutralise::terminal::write_to_stdout(known.reference);
        }
    } else if let Some(known) = CONFIG_SECTIONS.iter().find(|known| known.name == section) {
        crate::neutralise::terminal::write_to_stdout(known.reference);
    } else {
        return Err(ConfigError::Validation(format!(
            "unknown config section '{}'. Valid sections: {}",
            section,
            section_names().collect::<Vec<_>>().join(", ")
        )));
    }

    Ok(())
}

impl Config {
    /// Load configuration from a file.
    ///
    /// Relative paths in the config are resolved relative to the config file's
    /// parent directory, so running from any CWD works as long as `--config`
    /// points at the right file.
    ///
    /// # Errors
    ///
    /// Returns an error when the file cannot be read, is not valid TOML, has
    /// a section or key the format does not have, or has an invalid value.
    ///
    /// When the file does not set `liquibase.bridge_jar_path`, the path in
    /// the environment variable [`BRIDGE_JAR_ENV`] takes the place of the
    /// built-in default.
    pub fn from_file(path: &PathBuf) -> Result<Self, ConfigError> {
        Self::from_file_with_installed_bridge_jar(path, std::env::var_os(BRIDGE_JAR_ENV))
    }

    /// The files a run with this configuration reads when a changelog or a
    /// migrations directory names them (see [`ProjectFiles`]): those under
    /// the working directory, the directory of the config file when it
    /// holds the working directory, and the configured paths that are
    /// written outside both. The configured paths
    /// are `migrations.paths` (with the Liquibase strategy, the directory
    /// of each changelog, which Liquibase resolves includes against) and
    /// `liquibase.search_paths`.
    ///
    /// # Errors
    ///
    /// [`RootError`] for a configured path that is not accepted as a
    /// directory to read from: one written outside the working directory,
    /// and outside a config file's directory that holds it, that passes a
    /// symbolic link of the project, or that is in a `.git` directory or under `/proc`, `/sys`
    /// or `/dev`.
    pub fn project_files(&self) -> Result<ProjectFiles, RootError> {
        ProjectFiles::from_working_dir(self.config_dir.as_deref(), &self.configured_paths())
            .map_err(|error| self.naming_the_path_as_the_config_file_writes_it(error))
    }

    /// [`Config::project_files`] of a run from `working_dir`.
    ///
    /// # Errors
    ///
    /// As [`Config::project_files`].
    pub fn project_files_from(&self, working_dir: &Path) -> Result<ProjectFiles, RootError> {
        ProjectFiles::new(
            working_dir,
            self.config_dir.as_deref(),
            &self.configured_paths(),
        )
        .map_err(|error| self.naming_the_path_as_the_config_file_writes_it(error))
    }

    /// Where a run with this configuration writes its report files:
    /// `output.dir`, which must lie in the project and be reached through
    /// no symbolic link (see [`ReportDirectory`]). The project is the
    /// working directory and the directory of the config file when it holds
    /// the working directory, as for [`Config::project_files`], without the
    /// configured paths.
    pub fn report_directory(&self) -> ReportDirectory {
        self.report_directory_in(std::env::current_dir().ok().as_deref())
    }

    /// [`Config::report_directory`] of a run from `working_dir`.
    pub fn report_directory_from(&self, working_dir: &Path) -> ReportDirectory {
        self.report_directory_in(Some(working_dir))
    }

    fn report_directory_in(&self, working_dir: Option<&Path>) -> ReportDirectory {
        let dir = &self.output.dir;
        ReportDirectory::new(dir, working_dir, self.config_dir.as_deref())
            .named(self.as_the_config_file_writes_it(dir))
    }

    /// A relative path of the config file is held joined to the directory
    /// of the file ([`Config::resolve_paths`]); the error names it without.
    fn naming_the_path_as_the_config_file_writes_it(&self, error: RootError) -> RootError {
        error.naming_its_path(|path| self.as_the_config_file_writes_it(path).to_path_buf())
    }

    fn as_the_config_file_writes_it<'a>(&self, path: &'a Path) -> &'a Path {
        self.config_dir
            .as_deref()
            .and_then(|config_dir| path.strip_prefix(config_dir).ok())
            .unwrap_or(path)
    }

    fn configured_paths(&self) -> Vec<PathBuf> {
        let liquibase = self.migrations.strategy == "liquibase";
        self.migrations
            .paths
            .iter()
            .map(|path| match path.parent() {
                Some(directory) if liquibase => directory.to_path_buf(),
                _ => path.clone(),
            })
            .chain(
                liquibase
                    .then_some(&self.liquibase.search_paths)
                    .into_iter()
                    .flatten()
                    .cloned(),
            )
            .collect()
    }

    /// The configuration of a run without a config file: the defaults, with
    /// the path in the environment variable [`BRIDGE_JAR_ENV`], when it is
    /// set, as `liquibase.bridge_jar_path`.
    pub fn without_file() -> Self {
        let mut config = Self::default();
        config.use_installed_bridge_jar(std::env::var_os(BRIDGE_JAR_ENV));
        config
    }

    fn from_file_with_installed_bridge_jar(
        path: &PathBuf,
        installed_bridge_jar: Option<OsString>,
    ) -> Result<Self, ConfigError> {
        let contents = std::fs::read_to_string(path)?;
        let mut config = Self::parse(&contents)?;

        // Resolve relative paths against the config file's directory.
        // Note: Path::parent() on a bare filename returns Some(""), not None,
        // so we also check for empty to fall back to ".".
        let config_dir = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        config.resolve_paths(config_dir);
        config.config_dir = Some(config_dir.to_path_buf());
        config.use_installed_bridge_jar(installed_bridge_jar);

        Ok(config)
    }

    /// Makes the given value of [`BRIDGE_JAR_ENV`] the bridge JAR path,
    /// as it is written, unless it is empty or the config file set the path.
    fn use_installed_bridge_jar(&mut self, installed_bridge_jar: Option<OsString>) {
        let installed = installed_bridge_jar.filter(|path| !path.is_empty());
        if self.liquibase.bridge_jar_source == BridgeJarSource::ConfigFile {
            self.liquibase.overridden_installed_bridge_jar = installed.map(PathBuf::from);
            return;
        }
        if let Some(path) = installed {
            self.liquibase.bridge_jar_path = Some(PathBuf::from(path));
            self.liquibase.bridge_jar_source = BridgeJarSource::Environment;
        }
    }

    /// Reads a config file's text and validates it. Paths stay as written.
    fn parse(contents: &str) -> Result<Self, ConfigError> {
        let document = toml::de::DeTable::parse(contents)?;
        let unknown = unknown_keys(contents, document.get_ref());
        if !unknown.is_empty() {
            return Err(ConfigError::UnknownKeys(unknown));
        }
        let mut config: Config = toml::from_str(contents)?;
        config.validate()?;
        if sets_bridge_jar_path(document.get_ref()) {
            config.liquibase.bridge_jar_source = BridgeJarSource::ConfigFile;
        }
        Ok(config)
    }

    /// Prepend `config_dir` to every relative `PathBuf` field so that config
    /// paths resolve correctly regardless of the current working directory.
    ///
    /// Absolute paths are left unchanged.
    pub fn resolve_paths(&mut self, config_dir: &Path) {
        // migrations.paths
        for p in &mut self.migrations.paths {
            if p.is_relative() {
                *p = config_dir.join(&*p);
            }
        }

        // liquibase.bridge_jar_path
        if let Some(ref mut p) = self.liquibase.bridge_jar_path
            && p.is_relative()
        {
            *p = config_dir.join(&*p);
        }

        for p in &mut self.liquibase.search_paths {
            if p.is_relative() {
                *p = config_dir.join(&*p);
            }
        }

        // output.dir
        if self.output.dir.is_relative() {
            self.output.dir = config_dir.join(&self.output.dir);
        }
    }

    fn require_one_of(key: &str, value: &str, valid: &[&str]) -> Result<(), ConfigError> {
        if valid.contains(&value) {
            return Ok(());
        }
        Err(ConfigError::Validation(unknown_value_message(
            key, value, valid,
        )))
    }

    /// Validate configuration values.
    fn validate(&self) -> Result<(), ConfigError> {
        self.cli.fail_on_threshold()?;

        self.output.report_formats()?;

        Self::require_one_of(
            "migrations.strategy",
            &self.migrations.strategy,
            &MIGRATION_STRATEGIES,
        )?;
        if let Some(message) = invalid_liquibase_strategy(&self.liquibase.strategy) {
            return Err(ConfigError::Validation(message));
        }
        self.migrations.plain_sql_transaction_mode()?;
        if self
            .liquibase
            .search_paths
            .iter()
            .any(|root| root.as_os_str().is_empty())
        {
            return Err(ConfigError::Validation(
                "liquibase.search_paths has an empty entry (\"\"). Name a directory, or \".\" \
                 for the directory of the config file"
                    .to_string(),
            ));
        }
        if let Some(message) =
            crate::input::child_environment::invalid_pass_env(&self.liquibase.pass_env)
        {
            return Err(ConfigError::Validation(message));
        }
        if let Some(message) = invalid_timeout_seconds(self.liquibase.timeout_seconds) {
            return Err(ConfigError::Validation(message));
        }

        let enabled: std::collections::HashSet<_> = self.rules.enabled.iter().collect();
        let mut conflicting: Vec<String> = self
            .rules
            .disabled
            .iter()
            .filter(|r| enabled.contains(r))
            .map(|r| r.to_string())
            .collect();
        if !conflicting.is_empty() {
            conflicting.sort();
            return Err(ConfigError::Validation(format!(
                "rule(s) {} appear in both rules.enabled and rules.disabled -- \
                 remove each from one of the two lists",
                conflicting.join(", ")
            )));
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::plain_message_for_tests;

    /// Helper: parse TOML into Config and run validation.
    fn parse_and_validate(toml_str: &str) -> Result<Config, ConfigError> {
        Config::parse(toml_str)
    }

    fn unknown_key_messages(toml_str: &str) -> Vec<String> {
        match parse_and_validate(toml_str) {
            Err(ConfigError::UnknownKeys(messages)) => messages,
            other => panic!("expected unknown keys, got {other:?}"),
        }
    }

    fn only_unknown_key_message(toml_str: &str) -> String {
        let messages = unknown_key_messages(toml_str);
        assert_eq!(messages.len(), 1, "{messages:?}");
        messages[0].clone()
    }

    #[test]
    fn unknown_key_is_rejected_with_its_section_and_the_valid_keys() {
        assert_eq!(
            only_unknown_key_message("[rules]\ndisable = [\"PGM101\"]\n"),
            "line 2: unknown key 'disable' in [rules]. Valid keys: disabled, enabled"
        );
    }

    #[test]
    fn unknown_section_is_rejected_with_the_valid_sections() {
        assert_eq!(
            only_unknown_key_message("[rule]\ndisabled = [\"PGM101\"]\n"),
            "line 1: unknown section [rule]. \
             Valid sections: [migrations], [liquibase], [output], [cli], [rules]"
        );
    }

    #[test]
    fn key_before_the_first_section_is_rejected() {
        assert_eq!(
            only_unknown_key_message("fail_on = \"major\"\n"),
            "line 1: unknown key 'fail_on' outside any section. Every key belongs to one of \
             [migrations], [liquibase], [output], [cli], [rules]. 'fail_on' is a key of [cli]"
        );
    }

    #[test]
    fn key_no_section_has_written_before_the_first_section_gets_no_pointer() {
        assert_eq!(
            only_unknown_key_message("failon = \"major\"\n"),
            "line 1: unknown key 'failon' outside any section. Every key belongs to one of \
             [migrations], [liquibase], [output], [cli], [rules]"
        );
    }

    #[test]
    fn key_of_another_section_is_rejected_with_a_pointer_to_that_section() {
        assert_eq!(
            only_unknown_key_message("[output]\nfail_on = \"major\"\n"),
            "line 2: unknown key 'fail_on' in [output]. Valid keys: formats, dir, \
             strip_prefix, group_threshold. 'fail_on' is a key of [cli]"
        );
    }

    #[test]
    fn key_of_two_other_sections_is_rejected_with_a_pointer_to_both() {
        assert_eq!(
            only_unknown_key_message("[cli]\nstrategy = \"bridge\"\n"),
            "line 2: unknown key 'strategy' in [cli]. Valid keys: fail_on. \
             'strategy' is a key of [migrations] and [liquibase]"
        );
    }

    #[test]
    fn unknown_array_of_tables_is_rejected_as_an_unknown_section() {
        assert_eq!(
            only_unknown_key_message(
                "[cli]\nfail_on = \"major\"\n\n[[bogus]]\nkey = 1\n\n[[bogus]]\nkey = 2\n"
            ),
            "line 4: unknown section [[bogus]]. \
             Valid sections: [migrations], [liquibase], [output], [cli], [rules]"
        );
    }

    #[test]
    fn unknown_array_value_outside_any_section_is_an_unknown_key() {
        assert_eq!(
            only_unknown_key_message("bogus = [[1], [2]]\n"),
            "line 1: unknown key 'bogus' outside any section. Every key belongs to one of \
             [migrations], [liquibase], [output], [cli], [rules]"
        );
    }

    #[test]
    fn one_unknown_key_is_printed_on_the_line_of_the_header() {
        let error = parse_and_validate("[rules]\ndisable = []\n").unwrap_err();
        assert_eq!(
            error.to_string(),
            "Invalid configuration: line 2: unknown key 'disable' in [rules]. \
             Valid keys: disabled, enabled"
        );
    }

    #[test]
    fn several_unknown_keys_are_printed_one_to_a_line_below_the_header() {
        let error = parse_and_validate("[rules]\ndisable = []\nenable = []\n").unwrap_err();
        assert_eq!(
            error.to_string(),
            "Invalid configuration:\n\
             line 2: unknown key 'disable' in [rules]. Valid keys: disabled, enabled\n\
             line 3: unknown key 'enable' in [rules]. Valid keys: disabled, enabled"
        );
    }

    #[test]
    fn every_unknown_key_is_reported_in_file_order_with_its_line() {
        assert_eq!(
            unknown_key_messages(
                "[migrations]\npath = [\"db\"]\n[output]\nformat = [\"text\"]\n[cli]\nfailon = \"major\"\n",
            ),
            [
                "line 2: unknown key 'path' in [migrations]. Valid keys: paths, strategy, \
                 default_schema, transaction_mode",
                "line 4: unknown key 'format' in [output]. Valid keys: formats, dir, \
                 strip_prefix, group_threshold",
                "line 6: unknown key 'failon' in [cli]. Valid keys: fail_on",
            ]
        );
    }

    #[test]
    fn a_sub_table_of_a_section_is_an_unknown_key_of_that_section() {
        assert_eq!(
            only_unknown_key_message("[rules.severity]\nPGM001 = \"major\"\n"),
            "line 1: unknown key 'severity' in [rules]. Valid keys: disabled, enabled"
        );
    }

    #[test]
    fn the_removed_rule_record_is_not_a_key_of_the_rules_section() {
        assert_eq!(
            only_unknown_key_message("[rules]\nremoved = []\n"),
            "line 2: unknown key 'removed' in [rules]. Valid keys: disabled, enabled"
        );
    }

    const INCLUDE_WAS_REMOVED: &str = "migrations.include was removed in 3.0. \
        It never had any effect; delete it from the configuration file";
    const EXCLUDE_WAS_REMOVED: &str = "migrations.exclude was removed in 3.0. \
        It never had any effect; delete it from the configuration file";

    #[rstest::rstest]
    #[case::include("[migrations]\ninclude = [\"*.sql\"]\n", 2, INCLUDE_WAS_REMOVED)]
    #[case::exclude(
        "[migrations]\npaths = [\"db\"]\nexclude = [\"**/test/**\"]\n",
        3,
        EXCLUDE_WAS_REMOVED
    )]
    #[case::dotted_key("migrations.exclude = []\n", 1, EXCLUDE_WAS_REMOVED)]
    #[case::inline_table("migrations = { include = [\"*.sql\"] }\n", 1, INCLUDE_WAS_REMOVED)]
    fn a_removed_migrations_key_is_rejected_as_never_having_had_an_effect(
        #[case] toml_str: &str,
        #[case] line: usize,
        #[case] removed: &str,
    ) {
        let error = parse_and_validate(toml_str).unwrap_err();

        assert_eq!(
            error.to_string(),
            format!("Invalid configuration: line {line}: {removed}")
        );
    }

    #[test]
    fn both_removed_migrations_keys_are_reported_each_on_its_line() {
        assert_eq!(
            unknown_key_messages(
                "[migrations]\npaths = [\"db\"]\nexclude = [\"**/test/**\"]\ninclude = [\"*.sql\"]\n"
            ),
            [
                format!("line 3: {EXCLUDE_WAS_REMOVED}"),
                format!("line 4: {INCLUDE_WAS_REMOVED}"),
            ]
        );
    }

    #[test]
    fn a_removed_key_and_an_unknown_key_are_reported_in_the_same_run() {
        assert_eq!(
            unknown_key_messages(
                "[migrations]\npaths = [\"db\"]\n\ninclude = [\"*.sql\"]\n\n[output]\nformats = [\"text\"]\n\ngroup_treshold = 3\n"
            ),
            [
                format!("line 4: {INCLUDE_WAS_REMOVED}"),
                "line 9: unknown key 'group_treshold' in [output]. Valid keys: formats, dir, \
                 strip_prefix, group_threshold"
                    .to_string(),
            ]
        );
    }

    #[rstest::rstest]
    #[case::include_in_another_section(
        "[output]\ninclude = []\n",
        "line 2: unknown key 'include' in [output]. Valid keys: formats, dir, strip_prefix, \
         group_threshold"
    )]
    #[case::exclude_in_another_section(
        "[rules]\nexclude = []\n",
        "line 2: unknown key 'exclude' in [rules]. Valid keys: disabled, enabled"
    )]
    #[case::outside_any_section(
        "exclude = []\n",
        "line 1: unknown key 'exclude' outside any section. Every key belongs to one of \
         [migrations], [liquibase], [output], [cli], [rules]"
    )]
    fn include_and_exclude_outside_migrations_are_ordinary_unknown_keys(
        #[case] toml_str: &str,
        #[case] expected: &str,
    ) {
        assert_eq!(only_unknown_key_message(toml_str), expected);
    }

    #[test]
    fn no_removed_key_is_a_key_of_its_section() {
        for removed in KEYS_REMOVED_IN_3_0 {
            let section = CONFIG_SECTIONS
                .iter()
                .find(|section| section.name == removed.section)
                .unwrap_or_else(|| panic!("[{}] is not a section", removed.section));
            assert!(
                !section.keys.contains(&removed.key),
                "{}.{}",
                removed.section,
                removed.key
            );
        }
    }

    const RUN_IN_TRANSACTION_TRUE_WAS_REMOVED: &str = "migrations.run_in_transaction was removed \
        in 3.0. If the runner really wraps each file in a transaction, write \
        transaction_mode = \"one_transaction_per_file\" in its place. golang-migrate does not: \
        for it delete this line, as the default, transaction_mode = \"one_query_per_file\", is \
        what it does unless x-multi-statement is on, or write \
        transaction_mode = \"one_statement_at_a_time\" in its place with x-multi-statement=true";
    const RUN_IN_TRANSACTION_FALSE_WAS_REMOVED: &str = "migrations.run_in_transaction was removed \
        in 3.0. With golang-migrate and x-multi-statement=true, or any runner that sends each \
        statement on its own, write transaction_mode = \"one_statement_at_a_time\" in its \
        place, which is the same behaviour. With golang-migrate without it, delete this line: \
        the default, transaction_mode = \"one_query_per_file\", accepts a CONCURRENTLY \
        statement in a file of its own";
    const RUN_IN_TRANSACTION_WAS_REMOVED_UNDER_LIQUIBASE: &str = "migrations.run_in_transaction \
        was removed in 3.0. It was never read under strategy = \"liquibase\", where the bridge \
        gives the setting per changeset; delete this line";

    #[rstest::rstest]
    #[case::written_true(
        "[migrations]\nrun_in_transaction = true\n",
        2,
        RUN_IN_TRANSACTION_TRUE_WAS_REMOVED
    )]
    #[case::written_false(
        "[migrations]\npaths = [\"db\"]\nrun_in_transaction = false\n",
        3,
        RUN_IN_TRANSACTION_FALSE_WAS_REMOVED
    )]
    #[case::dotted_key(
        "migrations.run_in_transaction = false\n",
        1,
        RUN_IN_TRANSACTION_FALSE_WAS_REMOVED
    )]
    #[case::inline_table(
        "migrations = { run_in_transaction = true }\n",
        1,
        RUN_IN_TRANSACTION_TRUE_WAS_REMOVED
    )]
    #[case::not_a_boolean(
        "[migrations]\nrun_in_transaction = \"no\"\n",
        2,
        "migrations.run_in_transaction was removed in 3.0. Write transaction_mode in its \
         place, with one of: one_query_per_file, one_statement_at_a_time, \
         one_transaction_per_file"
    )]
    fn run_in_transaction_is_rejected_with_the_transaction_mode_for_the_value_written(
        #[case] toml_str: &str,
        #[case] line: usize,
        #[case] removed: &str,
    ) {
        let error = parse_and_validate(toml_str).unwrap_err();

        assert_eq!(
            error.to_string(),
            format!("Invalid configuration: line {line}: {removed}")
        );
    }

    #[rstest::rstest]
    #[case::old_key_last(
        "[migrations]\ntransaction_mode = \"one_statement_at_a_time\"\nrun_in_transaction = false\n",
        3
    )]
    #[case::old_key_first(
        "[migrations]\nrun_in_transaction = true\ntransaction_mode = \"one_query_per_file\"\n",
        2
    )]
    fn run_in_transaction_next_to_transaction_mode_is_rejected_as_a_line_to_delete(
        #[case] toml_str: &str,
        #[case] line: usize,
    ) {
        assert_eq!(
            unknown_key_messages(toml_str),
            [format!(
                "line {line}: migrations.run_in_transaction was removed in 3.0. \
                 Delete this line; transaction_mode is already set"
            )]
        );
    }

    #[rstest::rstest]
    #[case::written_true(
        "[migrations]\nstrategy = \"liquibase\"\nrun_in_transaction = true\n",
        3
    )]
    #[case::written_false(
        "[migrations]\nrun_in_transaction = false\nstrategy = \"liquibase\"\n",
        2
    )]
    #[case::not_a_boolean(
        "[migrations]\nstrategy = \"liquibase\"\nrun_in_transaction = \"no\"\n",
        3
    )]
    #[case::next_to_transaction_mode(
        "[migrations]\nstrategy = \"liquibase\"\ntransaction_mode = \"one_query_per_file\"\nrun_in_transaction = true\n",
        4
    )]
    fn run_in_transaction_under_the_liquibase_strategy_is_rejected_as_never_read(
        #[case] toml_str: &str,
        #[case] line: usize,
    ) {
        assert_eq!(
            unknown_key_messages(toml_str),
            [format!(
                "line {line}: {RUN_IN_TRANSACTION_WAS_REMOVED_UNDER_LIQUIBASE}"
            )]
        );
    }

    #[rstest::rstest]
    #[case::outside_any_section("bogus_key = 1\n")]
    #[case::migrations("[migrations]\nbogus_key = 1\n")]
    #[case::liquibase("[liquibase]\nbogus_key = 1\n")]
    #[case::output("[output]\nbogus_key = 1\n")]
    #[case::cli("[cli]\nbogus_key = 1\n")]
    #[case::rules("[rules]\nbogus_key = 1\n")]
    fn the_config_structs_reject_an_unknown_key_without_the_section_key_table(
        #[case] toml_str: &str,
    ) {
        let error = toml::from_str::<Config>(toml_str).unwrap_err();
        assert!(error.message().contains("bogus_key"), "{error}");
    }

    fn assert_sections_and_keys_are_exactly_the_section_key_table(file: &toml::Table) {
        let sorted = |mut names: Vec<String>| {
            names.sort();
            names
        };
        assert_eq!(
            sorted(section_names().map(str::to_string).collect()),
            sorted(file.keys().cloned().collect())
        );
        for section in CONFIG_SECTIONS {
            let keys = file[section.name].as_table().unwrap().keys().cloned();
            assert_eq!(
                sorted(section.keys.iter().map(|key| key.to_string()).collect()),
                sorted(keys.collect()),
                "[{}]",
                section.name
            );
        }
    }

    fn toml_samples(document: &str) -> Vec<&str> {
        document
            .split("```toml\n")
            .skip(1)
            .map(|after_fence| after_fence.split("```").next().unwrap_or(after_fence))
            .collect()
    }

    #[rstest::rstest]
    #[case::readme(include_str!("../README.md"))]
    #[case::docs_configuration(include_str!("../docs/configuration.md"))]
    #[case::docs_liquibase(include_str!("../docs/liquibase.md"))]
    #[case::docs_rules(include_str!("../docs/rules.md"))]
    #[case::bridge_readme(include_str!("../bridge/README.md"))]
    fn every_documented_config_sample_loads(#[case] document: &str) {
        let samples = toml_samples(document);
        assert!(!samples.is_empty(), "found no toml samples in the document");
        for sample in samples {
            if let Err(error) = parse_and_validate(sample) {
                panic!("{error}\nin sample:\n{sample}");
            }
        }
    }

    #[test]
    fn the_whole_file_sample_of_the_configuration_page_is_the_defaults() {
        let page = include_str!("../docs/configuration.md");
        let (_, section) = page
            .split_once("\n## The whole file\n")
            .expect("docs/configuration.md should have the section 'The whole file'");
        let samples = toml_samples(section);
        assert_eq!(samples.len(), 1, "the section should hold one toml sample");

        let written = toml::Table::try_from(parse_and_validate(samples[0]).unwrap()).unwrap();
        let defaults = toml::Table::try_from(Config::default()).unwrap();

        for key in CONFIG_SECTIONS.iter().flat_map(|section| section.keys) {
            assert!(
                samples[0].lines().any(|line| line
                    .trim_start_matches("# ")
                    .starts_with(&format!("{key} = "))),
                "the sample should show {key}"
            );
        }
        assert_eq!(defaults, written);
    }

    #[test]
    fn the_example_config_file_loads() {
        let example = include_str!("../examples/pg-migration-lint.liquibase.toml");
        if let Err(error) = parse_and_validate(example) {
            panic!("{error}");
        }
    }

    #[test]
    fn the_section_key_table_lists_exactly_the_fields_of_the_config_structs() {
        let every_field_set = Config {
            migrations: MigrationsConfig {
                paths: default_paths(),
                strategy: default_strategy(),
                default_schema: default_schema(),
                transaction_mode: default_transaction_mode(),
            },
            liquibase: LiquibaseConfig {
                bridge_jar_path: default_bridge_jar_path(),
                bridge_jar_source: BridgeJarSource::default(),
                overridden_installed_bridge_jar: None,
                search_paths: vec![PathBuf::from("src/main/resources")],
                pass_env: vec!["DEPLOY_REGION".to_string()],
                strategy: default_liquibase_strategy(),
                timeout_seconds: default_timeout_seconds(),
            },
            output: OutputConfig {
                formats: default_formats(),
                dir: default_output_dir(),
                strip_prefix: Some("impl/".to_string()),
                group_threshold: default_group_threshold(),
            },
            cli: CliConfig {
                fail_on: default_fail_on(),
            },
            rules: RulesConfig {
                disabled: vec![],
                enabled: vec![],
                removed: vec![],
            },
            config_dir: None,
        };
        let serialized = toml::Table::try_from(&every_field_set).unwrap();

        assert_sections_and_keys_are_exactly_the_section_key_table(&serialized);
    }

    #[test]
    fn explain_config_text_of_a_section_documents_exactly_its_keys() {
        for section in CONFIG_SECTIONS {
            let lines: Vec<&str> = section.reference.lines().collect();
            assert_eq!(lines[0], format!("[{}]", section.name));
            let documented_keys: Vec<&str> = lines
                .windows(2)
                .filter(|pair| !pair[0].starts_with("   ") && pair[1].starts_with("    "))
                .filter_map(|pair| pair[0].split_whitespace().next())
                .collect();
            assert_eq!(documented_keys, section.keys, "[{}]", section.name);
        }
    }

    #[test]
    fn a_file_with_every_key_of_every_section_loads() {
        let every_key_written = "\
            [migrations]\n\
            paths = [\"db\"]\n\
            strategy = \"liquibase\"\n\
            default_schema = \"app\"\n\
            transaction_mode = \"one_statement_at_a_time\"\n\
            [liquibase]\n\
            bridge_jar_path = \"bridge.jar\"\n\
            search_paths = [\"src/main/resources\"]\n\
            pass_env = [\"DEPLOY_REGION\"]\n\
            strategy = \"bridge\"\n\
            timeout_seconds = 600\n\
            [output]\n\
            formats = [\"text\"]\n\
            dir = \"out\"\n\
            strip_prefix = \"impl/\"\n\
            group_threshold = 3\n\
            [cli]\n\
            fail_on = \"major\"\n\
            [rules]\n\
            disabled = [\"PGM101\"]\n\
            enabled = [\"PGM401\"]\n";
        let written: toml::Table = toml::from_str(every_key_written).unwrap();
        assert_sections_and_keys_are_exactly_the_section_key_table(&written);
        assert!(parse_and_validate(every_key_written).is_ok());
    }

    #[test]
    fn migrations_section_without_paths_gets_the_default_paths() {
        let config =
            parse_and_validate("[migrations]\ntransaction_mode = \"one_statement_at_a_time\"\n")
                .unwrap();
        assert_eq!(
            config.migrations.paths,
            vec![PathBuf::from("db/migrations")]
        );
        assert_eq!(
            config.migrations.plain_sql_transaction_mode().unwrap(),
            TransactionMode::OneStatementAtATime
        );
    }

    #[test]
    fn explicitly_empty_migrations_paths_stay_empty() {
        let config = parse_and_validate("[migrations]\npaths = []\n").unwrap();
        assert!(config.migrations.paths.is_empty());
    }

    #[rstest::rstest]
    #[case::migrations("[migrations]\n")]
    #[case::liquibase("[liquibase]\n")]
    #[case::output("[output]\n")]
    #[case::cli("[cli]\n")]
    #[case::rules("[rules]\n")]
    fn empty_section_equals_the_default_config(#[case] toml: &str) {
        let config = parse_and_validate(toml).unwrap();
        assert_eq!(format!("{config:?}"), format!("{:?}", Config::default()));
    }

    #[rstest::rstest]
    #[case("sarif", OutputFormat::Sarif)]
    #[case("SARIF", OutputFormat::Sarif)]
    #[case("Text", OutputFormat::Text)]
    fn output_format_names_are_read_in_any_letter_case(
        #[case] name: &str,
        #[case] expected: OutputFormat,
    ) {
        assert_eq!(OutputFormat::parse(name), Ok(expected));
    }

    #[test]
    fn every_listed_output_format_name_parses_to_the_format_with_that_name() {
        for name in OutputFormat::valid_names().split(", ") {
            assert_eq!(OutputFormat::parse(name).map(OutputFormat::name), Ok(name));
        }
    }

    #[rstest::rstest]
    #[case::comma_list("text,sarif")]
    #[case::padded(" sarif")]
    #[case::empty("")]
    #[case::unknown("junit")]
    fn other_output_format_names_are_no_format(#[case] name: &str) {
        assert_eq!(
            OutputFormat::parse(name),
            Err(UnknownOutputFormat::NeverExisted(name.to_string()))
        );
    }

    #[test]
    fn config_output_formats_are_accepted_in_any_letter_case() {
        let config = parse_and_validate("[output]\nformats = [\"SARIF\", \"text\"]").unwrap();
        assert_eq!(
            config.output.report_formats().unwrap(),
            [OutputFormat::Sarif, OutputFormat::Text]
        );
    }

    #[test]
    fn an_unknown_config_output_format_is_a_validation_error_naming_it() {
        let error = parse_and_validate("[output]\nformats = [\"sarif\", \"junit\"]").unwrap_err();
        assert_eq!(
            error.to_string(),
            "Invalid configuration: unknown output format 'junit' in output.formats. \
             Valid values: sarif, text"
        );
    }

    #[test]
    fn an_empty_config_output_formats_list_is_a_validation_error_naming_the_formats() {
        let error = parse_and_validate("[output]\nformats = []").unwrap_err();
        assert_eq!(
            error.to_string(),
            "Invalid configuration: output.formats is empty. List at least one format. \
             Valid values: sarif, text"
        );
    }

    #[test]
    fn a_config_without_output_formats_keeps_the_default_format() {
        let config = parse_and_validate("[output]\ndir = \"reports\"").unwrap();
        assert_eq!(
            config.output.report_formats().unwrap(),
            [OutputFormat::Text]
        );
    }

    #[rstest::rstest]
    #[case::the_same_name_twice(&["text", "text"], &[OutputFormat::Text])]
    #[case::in_another_letter_case(&["sarif", "SARIF", "Sarif"], &[OutputFormat::Sarif])]
    #[case::keeping_the_order_first_written(
        &["text", "sarif", "TEXT", "sarif"],
        &[OutputFormat::Text, OutputFormat::Sarif]
    )]
    #[case::sarif_first(
        &["SARIF", "text", "sarif", "Text"],
        &[OutputFormat::Sarif, OutputFormat::Text]
    )]
    #[case::a_name_repeated_after_another_keeps_its_first_position(
        &["text", "sarif", "TEXT"],
        &[OutputFormat::Text, OutputFormat::Sarif]
    )]
    fn a_repeated_config_output_format_counts_once(
        #[case] written: &[&str],
        #[case] formats: &[OutputFormat],
    ) {
        let toml = format!("[output]\nformats = {written:?}");
        let config = parse_and_validate(&toml).unwrap();
        assert_eq!(config.output.report_formats().unwrap(), formats);
    }

    #[test]
    fn an_unknown_name_after_a_repeated_config_output_format_is_still_a_validation_error() {
        let error =
            parse_and_validate("[output]\nformats = [\"text\", \"text\", \"junit\"]").unwrap_err();
        assert_eq!(
            error.to_string(),
            "Invalid configuration: unknown output format 'junit' in output.formats. \
             Valid values: sarif, text"
        );
    }

    #[rstest::rstest]
    #[case::a_second(1)]
    #[case::ten_minutes(600)]
    #[case::a_day(86_400)]
    fn timeout_seconds_from_a_second_to_a_day_is_read(#[case] seconds: u64) {
        let config =
            parse_and_validate(&format!("[liquibase]\ntimeout_seconds = {seconds}")).unwrap();

        assert_eq!(config.liquibase.timeout_seconds, seconds);
    }

    #[rstest::rstest]
    #[case::zero(0)]
    #[case::a_second_more_than_a_day(86_401)]
    #[case::the_largest_toml_integer(i64::MAX)]
    fn timeout_seconds_outside_a_second_to_a_day_is_rejected(#[case] seconds: i64) {
        let error =
            parse_and_validate(&format!("[liquibase]\ntimeout_seconds = {seconds}")).unwrap_err();

        assert_eq!(
            error.to_string(),
            format!(
                "Invalid configuration: liquibase.timeout_seconds = {seconds} is not a timeout. \
                 Write the number of seconds one run of the bridge may take, from 1 to 86400 \
                 (a day). There is no value for \"no timeout\"; the default is 300"
            )
        );
    }

    #[rstest::rstest]
    #[case::negative("-1")]
    #[case::fraction("0.5")]
    #[case::text("\"5m\"")]
    #[case::switch("false")]
    fn timeout_seconds_that_is_no_count_of_seconds_is_rejected_where_it_is_written(
        #[case] written: &str,
    ) {
        let error =
            parse_and_validate(&format!("[liquibase]\ntimeout_seconds = {written}")).unwrap_err();

        assert!(matches!(error, ConfigError::Parse(_)), "{error:?}");
        let message = format!("{:#}", anyhow::Error::new(error));
        assert!(message.contains("timeout_seconds"), "{message}");
    }

    #[test]
    fn pass_env_lists_the_variables_a_changelog_may_read() {
        let config =
            parse_and_validate("[liquibase]\npass_env = [\"DEPLOY_REGION\", \"TENANT\"]").unwrap();

        assert_eq!(config.liquibase.pass_env, ["DEPLOY_REGION", "TENANT"]);
    }

    #[rstest::rstest]
    #[case::pattern("LIQUIBASE_*")]
    #[case::empty("")]
    #[case::assignment("DEPLOY_REGION=north")]
    fn pass_env_entry_that_is_not_an_exact_variable_name_is_rejected(#[case] entry: &str) {
        let toml = format!("[liquibase]\npass_env = [\"DEPLOY_REGION\", \"{entry}\"]");

        let error = parse_and_validate(&toml).unwrap_err();

        assert_eq!(
            error.to_string(),
            format!(
                "Invalid configuration: liquibase.pass_env entry '{entry}' is not the name of an \
                 environment variable. An entry is the exact name of one variable: letters, \
                 digits and '_', not starting with a digit. Patterns such as 'LIQUIBASE_*' are \
                 not read"
            )
        );
    }

    #[test]
    fn pass_env_entries_that_differ_only_in_letter_case_are_rejected() {
        let error =
            parse_and_validate("[liquibase]\npass_env = [\"region\", \"REGION\"]").unwrap_err();

        assert_eq!(
            error.to_string(),
            "Invalid configuration: liquibase.pass_env lists 'region' and 'REGION', which \
             differ only in letter case. A changelog reads a variable by its name in any letter \
             case, so the two would be one name to it. List one of them"
        );
    }

    #[test]
    fn the_default_config_passes_validation() {
        assert!(Config::default().validate().is_ok());
    }

    #[rstest::rstest]
    #[case::other_tool("flyway")]
    #[case::typo("liquibse")]
    #[case::other_letter_case("Liquibase")]
    #[case::empty("")]
    fn unknown_migrations_strategy_is_rejected_with_the_valid_values(#[case] strategy: &str) {
        let toml = format!("[migrations]\nstrategy = \"{strategy}\"");
        let error = parse_and_validate(&toml).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "Invalid configuration: unknown migrations.strategy '{strategy}'. \
                 Valid values: filename_lexicographic, liquibase, goose"
            )
        );
    }

    #[test]
    fn empty_liquibase_search_path_is_rejected() {
        let error = parse_and_validate("[liquibase]\nsearch_paths = [\"src\", \"\"]").unwrap_err();
        assert_eq!(
            error.to_string(),
            "Invalid configuration: liquibase.search_paths has an empty entry (\"\"). Name a \
             directory, or \".\" for the directory of the config file"
        );
    }

    #[test]
    fn unknown_liquibase_strategy_is_rejected_with_the_one_valid_value() {
        let error = parse_and_validate("[liquibase]\nstrategy = \"brige\"").unwrap_err();
        assert_eq!(
            error.to_string(),
            "Invalid configuration: line 2: unknown liquibase.strategy 'brige'. Valid values: \
             bridge"
        );
    }

    #[rstest::rstest]
    #[case::other_letter_case("AUTO")]
    #[case::empty("")]
    #[case::underscore("update_sql")]
    fn liquibase_strategy_that_only_resembles_a_removed_one_is_an_unknown_value_with_its_line(
        #[case] strategy: &str,
    ) {
        assert_eq!(
            only_unknown_key_message(&format!(
                "[migrations]\nstrategy = \"liquibase\"\n[liquibase]\nstrategy = \"{strategy}\"\n"
            )),
            format!("line 4: unknown liquibase.strategy '{strategy}'. Valid values: bridge")
        );
    }

    const LIQUIBASE_PROJECT: &str = "[migrations]\nstrategy = \"liquibase\"\n";

    #[rstest::rstest]
    fn liquibase_strategy_of_a_removed_loader_is_rejected_with_what_to_do_instead(
        #[values("auto", "update-sql")] strategy: &str,
    ) {
        let error = parse_and_validate(&format!(
            "{LIQUIBASE_PROJECT}[liquibase]\nstrategy = \"{strategy}\"\n"
        ))
        .unwrap_err();

        assert_eq!(
            error.to_string(),
            format!(
                "Invalid configuration: line 4: liquibase.strategy = \"{strategy}\" was removed in 3.0: \
                 the bridge JAR is the only Liquibase loader, and `liquibase update-sql` is no \
                 longer run. Delete the line, or write strategy = \"bridge\". The bridge needs a \
                 `java` of version 17 or newer on PATH and the liquibase-bridge.jar of this \
                 release: set `bridge: true` on the GitHub Action, which installs it, or \
                 download it from the assets of the release on GitHub and set \
                 liquibase.bridge_jar_path to it."
            )
        );
    }

    #[rstest::rstest]
    #[case::written("[liquibase]\nstrategy = \"bridge\"\n")]
    #[case::left_out("[liquibase]\n")]
    fn the_bridge_is_the_liquibase_strategy_written_or_not(#[case] toml_str: &str) {
        let config = parse_and_validate(toml_str).unwrap();

        assert_eq!(config.liquibase.strategy, "bridge");
    }

    #[test]
    fn binary_path_is_rejected_as_naming_a_loader_that_is_no_longer_run() {
        assert_eq!(
            only_unknown_key_message(&format!(
                "{LIQUIBASE_PROJECT}[liquibase]\nbinary_path = \"/usr/local/bin/liquibase\"\n"
            )),
            "line 4: liquibase.binary_path was removed in 3.0. It named the Liquibase CLI for \
             `liquibase update-sql`, which is no longer run: the bridge JAR is the only Liquibase \
             loader. Delete this line. The bridge needs a `java` of version 17 or newer on PATH \
             and the liquibase-bridge.jar of this release: set `bridge: true` on the GitHub \
             Action, which installs it, or download it from the assets of the release on GitHub \
             and set liquibase.bridge_jar_path to it."
        );
    }

    #[test]
    fn properties_file_is_rejected_as_read_only_by_a_loader_that_is_no_longer_run() {
        assert_eq!(
            only_unknown_key_message("[liquibase]\nproperties_file = \"liquibase.properties\"\n"),
            "line 2: liquibase.properties_file was removed in 3.0. Only `liquibase update-sql` \
             read it, as --defaults-file, and that loader is no longer run. The bridge JAR, the \
             only Liquibase loader, never read it; delete this line"
        );
    }

    #[test]
    fn how_to_get_the_bridge_jar_is_said_once_for_a_removed_strategy_and_binary_path() {
        let messages = unknown_key_messages(&format!(
            "{LIQUIBASE_PROJECT}[liquibase]\nstrategy = \"auto\"\nbinary_path = \"liquibase\"\n\
             properties_file = \"liquibase.properties\"\n"
        ));

        let says_how: Vec<bool> = messages
            .iter()
            .map(|message| message.contains(HOW_TO_GET_THE_BRIDGE_JAR))
            .collect();
        assert_eq!(says_how, [false, true, false], "{messages:?}");
        assert_eq!(
            messages[0],
            "line 4: liquibase.strategy = \"auto\" was removed in 3.0: the bridge JAR is the \
             only Liquibase loader, and `liquibase update-sql` is no longer run. Delete the line, \
             or write strategy = \"bridge\""
        );
    }

    #[rstest::rstest]
    #[case::plain_sql_strategy("[migrations]\nstrategy = \"filename_lexicographic\"\n")]
    #[case::no_migrations_section("")]
    fn lines_of_the_removed_loader_in_a_plain_sql_project_get_no_advice_about_the_bridge_jar(
        #[case] migrations: &str,
    ) {
        let messages = unknown_key_messages(&format!(
            "{migrations}[liquibase]\nstrategy = \"auto\"\nbinary_path = \"liquibase\"\n"
        ));

        let about: Vec<&str> = messages
            .iter()
            .map(|message| message.split_once(": ").map_or("", |(_, rest)| rest))
            .collect();
        assert_eq!(
            about,
            [
                "liquibase.strategy = \"auto\" was removed in 3.0: the bridge JAR is the only \
                 Liquibase loader, and `liquibase update-sql` is no longer run. Delete the \
                 line, or write strategy = \"bridge\"",
                "liquibase.binary_path was removed in 3.0. It named the Liquibase CLI for \
                 `liquibase update-sql`, which is no longer run: the bridge JAR is the only \
                 Liquibase loader. Delete this line",
            ]
        );
    }

    #[test]
    fn a_removed_strategy_and_the_removed_keys_beside_it_are_reported_in_the_same_run() {
        let messages = unknown_key_messages(
            "[liquibase]\nstrategy = \"update-sql\"\nbinary_path = \"liquibase\"\n\
             properties_file = \"liquibase.properties\"\n",
        );

        let starts: Vec<&str> = messages
            .iter()
            .map(|message| {
                message
                    .split_once(" was removed in 3.0")
                    .map_or("", |(start, _)| start)
            })
            .collect();
        assert_eq!(
            starts,
            [
                "line 2: liquibase.strategy = \"update-sql\"",
                "line 3: liquibase.binary_path",
                "line 4: liquibase.properties_file",
            ]
        );
    }

    #[test]
    fn every_valid_fail_on_value_is_accepted_in_any_letter_case() {
        for value in FailOn::VALID_VALUES {
            let mixed_case = format!("{}{}", value[..1].to_uppercase(), &value[1..]);
            for written in [value.to_string(), value.to_uppercase(), mixed_case] {
                let toml = format!("[cli]\nfail_on = \"{written}\"");
                assert!(
                    parse_and_validate(&toml).is_ok(),
                    "fail_on = '{written}' should be valid"
                );
            }
        }
    }

    #[test]
    fn every_severity_is_a_valid_fail_on_value() {
        for severity in [
            Severity::Info,
            Severity::Minor,
            Severity::Major,
            Severity::Critical,
        ] {
            let value = severity.to_string().to_lowercase();
            assert!(FailOn::VALID_VALUES.contains(&value.as_str()), "{value}");
            assert_eq!(FailOn::parse(&value), Ok(FailOn::AtOrAbove(severity)));
        }
        assert_eq!(FailOn::parse("none"), Ok(FailOn::Never));
    }

    #[test]
    fn unknown_fail_on_is_rejected_with_the_valid_values() {
        let error = parse_and_validate("[cli]\nfail_on = \"garbage\"").unwrap_err();
        assert_eq!(
            error.to_string(),
            "Invalid configuration: unknown severity 'garbage' in cli.fail_on. \
             Valid values: critical, major, minor, info, none"
        );
    }

    #[test]
    fn fail_on_blocker_is_rejected_as_removed_in_3_0() {
        for written in ["blocker", "BLOCKER"] {
            let error = parse_and_validate(&format!("[cli]\nfail_on = \"{written}\"")).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!(
                    "Invalid configuration: the severity '{written}' in cli.fail_on was removed \
                     in 3.0. No finding ever had it, so it never failed a run; write none to \
                     keep that. Valid values: critical, major, minor, info, none"
                )
            );
        }
    }

    #[test]
    fn the_cli_config_reference_lists_exactly_the_valid_fail_on_values() {
        let values_line = SECTION_CLI
            .lines()
            .find(|line| line.trim_start().starts_with("Values:"))
            .expect("the fail_on entry lists its values");
        let listed = FailOn::VALID_VALUES
            .map(|value| format!("\"{value}\""))
            .join(", ");
        assert_eq!(values_line.trim(), format!("Values: {listed}"));
    }

    #[test]
    fn fail_on_none_is_reached_by_no_finding_and_a_severity_by_findings_at_or_above_it() {
        let finding = |severity| {
            Finding::new(
                crate::rules::RuleId::Pgm001,
                severity,
                plain_message_for_tests("m"),
                Path::new("a.sql"),
                &crate::parser::ir::SourceSpan {
                    start_line: 1,
                    end_line: 1,
                    start_offset: 0,
                    end_offset: 0,
                },
            )
        };
        let findings = [finding(Severity::Minor), finding(Severity::Major)];

        assert!(!FailOn::Never.is_reached_by(&findings));
        assert!(!FailOn::AtOrAbove(Severity::Critical).is_reached_by(&findings));
        assert!(FailOn::AtOrAbove(Severity::Major).is_reached_by(&findings));
        assert!(FailOn::AtOrAbove(Severity::Info).is_reached_by(&findings));
    }

    #[test]
    fn test_rule_in_both_enabled_and_disabled_rejected() {
        let toml = "[rules]\nenabled = [\"PGM401\"]\ndisabled = [\"PGM401\"]";
        let err = parse_and_validate(toml).unwrap_err();
        assert!(
            err.to_string().contains("PGM401"),
            "Expected error naming the conflicting rule, got: {}",
            err
        );
    }

    #[test]
    fn rule_ids_in_the_rules_lists_are_read_in_any_letter_case() {
        let config =
            parse_and_validate("[rules]\nenabled = [\"pgm401\"]\ndisabled = [\"Pgm501\"]").unwrap();
        assert_eq!(config.rules.enabled, vec![crate::rules::RuleId::Pgm401]);
        assert_eq!(config.rules.disabled, vec![crate::rules::RuleId::Pgm501]);
    }

    #[test]
    fn a_rule_listed_twice_in_different_letter_case_in_one_list_is_disabled() {
        let config = parse_and_validate("[rules]\ndisabled = [\"PGM501\", \"pgm501\"]").unwrap();

        assert!(!config.rules.is_enabled(crate::rules::RuleId::Pgm501));
    }

    #[test]
    fn an_unknown_rule_id_is_a_config_error_that_names_it_as_written() {
        let err = parse_and_validate("[rules]\ndisabled = [\"PGM001\", \"pgm999\"]").unwrap_err();

        assert_eq!(
            err.to_string(),
            "TOML parse error at line 2, column 12\n  |\n2 | disabled = [\"PGM001\", \"pgm999\"]\n  |            ^^^^^^^^^^^^^^^^^^^^\nunknown rule ID 'pgm999'\n"
        );
    }

    #[test]
    fn the_same_rule_in_enabled_and_disabled_is_rejected_across_letter_case() {
        let toml = "[rules]\nenabled = [\"pgm401\"]\ndisabled = [\"PGM401\"]";
        let err = parse_and_validate(toml).unwrap_err();
        assert!(
            err.to_string()
                .contains("PGM401 appear in both rules.enabled and rules.disabled"),
            "Expected the enabled/disabled overlap error, got: {}",
            err
        );
    }

    #[test]
    fn test_disjoint_enabled_and_disabled_is_valid() {
        let toml = "[rules]\nenabled = [\"PGM401\"]\ndisabled = [\"PGM501\"]";
        assert!(parse_and_validate(toml).is_ok());
    }

    #[test]
    fn test_is_enabled_true_for_default_enabled_rule() {
        let config = Config::default();
        assert!(config.rules.is_enabled("PGM001".parse().unwrap()));
    }

    #[test]
    fn test_is_enabled_false_for_default_disabled_rule() {
        let config = Config::default();
        assert!(!config.rules.is_enabled("PGM401".parse().unwrap()));
    }

    #[test]
    fn pgm108_runs_when_listed_in_rules_enabled() {
        let config = parse_and_validate("[rules]\nenabled = [\"PGM108\"]").unwrap();
        assert!(config.rules.is_enabled(crate::rules::RuleId::Pgm108));
    }

    #[test]
    fn test_is_enabled_true_when_explicitly_enabled() {
        let toml = "[rules]\nenabled = [\"PGM401\"]";
        let config = parse_and_validate(toml).unwrap();
        assert!(config.rules.is_enabled("PGM401".parse().unwrap()));
    }

    #[test]
    fn test_is_enabled_false_when_explicitly_disabled() {
        let toml = "[rules]\ndisabled = [\"PGM001\"]";
        let config = parse_and_validate(toml).unwrap();
        assert!(!config.rules.is_enabled("PGM001".parse().unwrap()));
    }

    #[test]
    fn test_rules_disabled_deserialization() {
        let toml = "[rules]\ndisabled = [\"PGM006\", \"PGM101\"]";
        let config = parse_and_validate(toml).unwrap();
        assert_eq!(
            config.rules.disabled,
            vec![
                "PGM006".parse::<crate::rules::RuleId>().unwrap(),
                "PGM101".parse::<crate::rules::RuleId>().unwrap(),
            ]
        );
    }

    #[test]
    fn test_rules_section_defaults_to_empty() {
        let config = Config::default();
        assert!(config.rules.disabled.is_empty());
        assert!(config.rules.enabled.is_empty());
    }

    #[test]
    fn test_no_rules_section_uses_defaults() {
        let toml = "[cli]\nfail_on = \"critical\"";
        let config = parse_and_validate(toml).unwrap();
        assert!(config.rules.disabled.is_empty());
        assert!(config.rules.enabled.is_empty());
    }

    #[test]
    fn test_rules_enabled_deserialization() {
        let toml = "[rules]\nenabled = [\"PGM401\", \"PGM402\"]";
        let config = parse_and_validate(toml).unwrap();
        assert_eq!(
            config.rules.enabled,
            vec![
                "PGM401".parse::<crate::rules::RuleId>().unwrap(),
                "PGM402".parse::<crate::rules::RuleId>().unwrap(),
            ]
        );
    }

    #[test]
    fn a_removed_rule_is_dropped_from_disabled_and_enabled() {
        let toml =
            "[rules]\ndisabled = [\"PGM023\", \"PGM101\"]\nenabled = [\"PGM401\", \"PGM023\"]";
        let config = parse_and_validate(toml).unwrap();
        assert_eq!(config.rules.disabled, [crate::rules::RuleId::Pgm101]);
        assert_eq!(config.rules.enabled, [crate::rules::RuleId::Pgm401]);
    }

    fn removed_rule_warnings(config: &Config) -> Vec<String> {
        config
            .rules
            .removed
            .iter()
            .map(RemovedRuleSetting::warning)
            .collect()
    }

    #[test]
    fn a_removed_rule_in_disabled_and_enabled_is_recorded_once_per_list() {
        let toml = "[rules]\nenabled = [\"PGM023\"]\ndisabled = [\"PGM023\", \"PGM023\"]";
        let config = parse_and_validate(toml).unwrap();
        assert_eq!(
            removed_rule_warnings(&config),
            [
                "Warning: rule 'PGM023' in rules.disabled was removed in 3.0 and is ignored",
                "Warning: rule 'PGM023' in rules.enabled was removed in 3.0 and is ignored",
            ]
        );
    }

    #[rstest::rstest]
    #[case::successor_after_the_merged_rule("disabled = [\"PGM303\", \"PGM302\"]")]
    #[case::successor_before_the_merged_rule("disabled = [\"PGM302\", \"PGM303\"]")]
    #[case::successor_in_lower_case("disabled = [\"PGM303\", \"pgm302\"]")]
    #[case::successor_after_another_rule("disabled = [\"PGM101\", \"PGM303\", \"PGM302\"]")]
    fn a_merged_rule_in_disabled_next_to_its_successor_is_told_to_delete_the_entry(
        #[case] disabled: &str,
    ) {
        let config = parse_and_validate(&format!("[rules]\n{disabled}")).unwrap();
        assert_eq!(
            removed_rule_warnings(&config),
            [
                "Warning: rule 'PGM303' in rules.disabled was merged into PGM302 in 3.0 and is \
                 ignored. PGM302 is already disabled, so delete the entry."
            ]
        );
    }

    #[test]
    fn a_merged_rule_in_enabled_whose_successor_is_disabled_keeps_the_rules_enabled_warning() {
        let toml = "[rules]\nenabled = [\"PGM303\"]\ndisabled = [\"PGM302\"]";
        let config = parse_and_validate(toml).unwrap();
        assert_eq!(
            removed_rule_warnings(&config),
            [
                "Warning: rule 'PGM303' in rules.enabled was merged into PGM302 in 3.0 and is \
                 ignored. PGM302 is on by default, so delete the entry."
            ]
        );
    }

    #[test]
    fn a_merged_rule_in_disabled_whose_successor_is_only_in_enabled_is_told_to_disable_it() {
        let toml = "[rules]\ndisabled = [\"PGM303\"]\nenabled = [\"PGM302\"]";
        let config = parse_and_validate(toml).unwrap();
        assert_eq!(
            removed_rule_warnings(&config),
            [
                "Warning: rule 'PGM303' in rules.disabled was merged into PGM302 in 3.0 and is \
                 ignored. To keep its findings off, disable PGM302. That turns off everything \
                 else PGM302 reports too."
            ]
        );
    }

    #[test]
    fn pgm026_in_disabled_is_told_to_delete_the_entry_and_not_to_disable_pgm024() {
        let config = parse_and_validate("[rules]\ndisabled = [\"PGM026\"]").unwrap();
        assert_eq!(
            removed_rule_warnings(&config),
            [
                "Warning: rule 'PGM026' in rules.disabled was merged into PGM024 in 3.0 and is \
                 ignored. It adds no finding to PGM024, so delete the entry."
            ]
        );
    }

    #[test]
    fn pgm026_in_disabled_next_to_pgm024_is_told_that_pgm024_is_already_disabled() {
        let config = parse_and_validate("[rules]\ndisabled = [\"PGM026\", \"PGM024\"]").unwrap();
        assert_eq!(
            removed_rule_warnings(&config),
            [
                "Warning: rule 'PGM026' in rules.disabled was merged into PGM024 in 3.0 and is \
                 ignored. PGM024 is already disabled, so delete the entry."
            ]
        );
    }

    #[test]
    fn pgm026_in_enabled_is_told_that_pgm024_is_on_by_default() {
        let config = parse_and_validate("[rules]\nenabled = [\"PGM026\"]").unwrap();
        assert_eq!(
            removed_rule_warnings(&config),
            [
                "Warning: rule 'PGM026' in rules.enabled was merged into PGM024 in 3.0 and is \
                 ignored. PGM024 is on by default, so delete the entry."
            ]
        );
    }

    #[test]
    fn a_merged_rule_in_disabled_next_to_another_rule_is_told_to_disable_its_successor() {
        let config = parse_and_validate("[rules]\ndisabled = [\"PGM101\", \"PGM303\"]").unwrap();
        assert_eq!(
            removed_rule_warnings(&config),
            [
                "Warning: rule 'PGM303' in rules.disabled was merged into PGM302 in 3.0 and is \
                 ignored. To keep its findings off, disable PGM302. That turns off everything \
                 else PGM302 reports too."
            ]
        );
    }

    #[test]
    fn a_config_without_removed_rules_records_none() {
        let config = parse_and_validate("[rules]\ndisabled = [\"PGM101\"]").unwrap();
        assert!(config.rules.removed.is_empty());
    }

    #[test]
    fn an_unknown_rule_next_to_a_removed_one_is_still_a_parse_error() {
        let toml = "[rules]\ndisabled = [\"PGM023\", \"PGM999\"]";
        assert!(matches!(
            parse_and_validate(toml),
            Err(ConfigError::Parse(_))
        ));
    }

    #[rstest::rstest]
    #[case("one_query_per_file", TransactionMode::OneQueryPerFile)]
    #[case("one_statement_at_a_time", TransactionMode::OneStatementAtATime)]
    #[case("one_transaction_per_file", TransactionMode::OneTransactionPerFile)]
    fn each_transaction_mode_value_names_its_mode(
        #[case] value: &str,
        #[case] expected: TransactionMode,
    ) {
        let toml = format!("[migrations]\ntransaction_mode = \"{value}\"");
        let config = parse_and_validate(&toml).unwrap();
        assert_eq!(
            config.migrations.plain_sql_transaction_mode().unwrap(),
            expected
        );
    }

    #[rstest::rstest]
    #[case::no_file_content("")]
    #[case::empty_migrations_section("[migrations]\n")]
    #[case::migrations_section_without_the_key(
        "[migrations]\nstrategy = \"filename_lexicographic\""
    )]
    fn absent_transaction_mode_is_one_query_per_file(#[case] toml: &str) {
        let config = parse_and_validate(toml).unwrap();
        assert_eq!(config.migrations.transaction_mode, "one_query_per_file");
        assert_eq!(
            config.migrations.plain_sql_transaction_mode().unwrap(),
            TransactionMode::OneQueryPerFile
        );
    }

    #[test]
    fn config_without_a_file_has_transaction_mode_one_query_per_file() {
        assert_eq!(
            Config::default()
                .migrations
                .plain_sql_transaction_mode()
                .unwrap(),
            TransactionMode::OneQueryPerFile
        );
    }

    #[rstest::rstest]
    #[case::old_value("true")]
    #[case::hyphenated("one-query-per-file")]
    #[case::other_letter_case("One_Query_Per_File")]
    #[case::empty("")]
    fn unknown_transaction_mode_is_rejected_with_the_valid_values(#[case] value: &str) {
        let toml = format!("[migrations]\ntransaction_mode = \"{value}\"");
        let error = parse_and_validate(&toml).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "Invalid configuration: unknown migrations.transaction_mode '{value}'. \
                 Valid values: one_query_per_file, one_statement_at_a_time, \
                 one_transaction_per_file"
            )
        );
    }

    #[rstest::rstest]
    #[case::boolean("true", "true")]
    #[case::integer("1", "1")]
    #[case::array("[\"one_query_per_file\"]", "[\"one_query_per_file\"]")]
    fn transaction_mode_that_is_not_a_string_is_rejected_with_the_valid_values(
        #[case] written: &str,
        #[case] reported: &str,
    ) {
        let error = parse_and_validate(&format!("[migrations]\ntransaction_mode = {written}\n"))
            .unwrap_err();

        assert_eq!(
            error.to_string(),
            format!(
                "Invalid configuration: unknown migrations.transaction_mode '{reported}'. \
                 Valid values: one_query_per_file, one_statement_at_a_time, \
                 one_transaction_per_file"
            )
        );
    }

    #[test]
    fn transaction_mode_is_accepted_under_the_liquibase_strategy() {
        let toml =
            "[migrations]\nstrategy = \"liquibase\"\ntransaction_mode = \"one_query_per_file\"";
        assert!(parse_and_validate(toml).is_ok());
    }

    fn config_file_in(dir: &Path, contents: &str) -> PathBuf {
        let path = dir.join("pg-migration-lint.toml");
        std::fs::write(&path, contents).expect("write config");
        path
    }

    #[test]
    fn bridge_jar_path_written_in_the_config_file_wins_over_the_installed_jar() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = config_file_in(
            dir.path(),
            "[liquibase]\nbridge_jar_path = \"own/bridge.jar\"\n",
        );

        let config = Config::from_file_with_installed_bridge_jar(
            &path,
            Some(OsString::from("/runner/temp/liquibase-bridge.jar")),
        )
        .expect("load config");

        assert_eq!(
            config.liquibase.bridge_jar_path,
            Some(dir.path().join("own/bridge.jar"))
        );
        assert_eq!(
            config.liquibase.bridge_jar_source,
            BridgeJarSource::ConfigFile
        );
        assert_eq!(
            config.liquibase.overridden_installed_bridge_jar,
            Some(PathBuf::from("/runner/temp/liquibase-bridge.jar"))
        );
    }

    #[rstest::rstest]
    #[case::unset(None)]
    #[case::empty(Some(OsString::new()))]
    fn bridge_jar_path_written_in_the_config_file_overrides_no_jar_when_none_is_installed(
        #[case] installed_bridge_jar: Option<OsString>,
    ) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = config_file_in(
            dir.path(),
            "[liquibase]\nbridge_jar_path = \"own/bridge.jar\"\n",
        );

        let config = Config::from_file_with_installed_bridge_jar(&path, installed_bridge_jar)
            .expect("load config");

        assert_eq!(config.liquibase.overridden_installed_bridge_jar, None);
    }

    #[test]
    fn bridge_jar_path_written_as_the_default_value_still_wins_over_the_installed_jar() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = config_file_in(
            dir.path(),
            "[liquibase]\nbridge_jar_path = \"tools/liquibase-bridge.jar\"\n",
        );

        let config = Config::from_file_with_installed_bridge_jar(
            &path,
            Some(OsString::from("/runner/temp/liquibase-bridge.jar")),
        )
        .expect("load config");

        assert_eq!(
            config.liquibase.bridge_jar_path,
            Some(dir.path().join("tools/liquibase-bridge.jar"))
        );
        assert_eq!(
            config.liquibase.bridge_jar_source,
            BridgeJarSource::ConfigFile
        );
    }

    #[rstest::rstest]
    #[case::no_liquibase_section("[migrations]\nstrategy = \"liquibase\"\n")]
    #[case::liquibase_section_without_the_key("[liquibase]\nstrategy = \"bridge\"\n")]
    #[case::empty_file("")]
    fn config_file_without_bridge_jar_path_uses_the_installed_jar_as_written(
        #[case] contents: &str,
    ) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = config_file_in(dir.path(), contents);

        let config = Config::from_file_with_installed_bridge_jar(
            &path,
            Some(OsString::from("runner-temp/liquibase-bridge.jar")),
        )
        .expect("load config");

        assert_eq!(
            config.liquibase.bridge_jar_path,
            Some(PathBuf::from("runner-temp/liquibase-bridge.jar"))
        );
        assert_eq!(
            config.liquibase.bridge_jar_source,
            BridgeJarSource::Environment
        );
    }

    #[rstest::rstest]
    #[case::unset(None)]
    #[case::empty(Some(OsString::new()))]
    fn config_file_without_bridge_jar_path_keeps_the_default_when_no_jar_is_installed(
        #[case] installed_bridge_jar: Option<OsString>,
    ) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = config_file_in(dir.path(), "[liquibase]\nstrategy = \"bridge\"\n");

        let config = Config::from_file_with_installed_bridge_jar(&path, installed_bridge_jar)
            .expect("load config");

        assert_eq!(
            config.liquibase.bridge_jar_path,
            Some(dir.path().join("tools/liquibase-bridge.jar"))
        );
        assert_eq!(
            config.liquibase.bridge_jar_source,
            BridgeJarSource::BuiltInDefault
        );
    }

    #[test]
    fn defaults_without_a_config_file_use_the_installed_jar() {
        let mut config = Config::default();

        config.use_installed_bridge_jar(Some(OsString::from("/runner/temp/liquibase-bridge.jar")));

        assert_eq!(
            config.liquibase.bridge_jar_path,
            Some(PathBuf::from("/runner/temp/liquibase-bridge.jar"))
        );
        assert_eq!(
            config.liquibase.bridge_jar_source,
            BridgeJarSource::Environment
        );
    }

    // --- resolve_paths tests ---

    #[test]
    fn test_resolve_paths_prepends_config_dir() {
        let mut config = Config::default();
        config.migrations.paths = vec![PathBuf::from("db/migrations")];
        config.liquibase.bridge_jar_path = Some(PathBuf::from("tools/bridge.jar"));
        config.liquibase.search_paths = vec![
            PathBuf::from("src/main/resources"),
            PathBuf::from("/abs/resources"),
        ];
        config.output.dir = PathBuf::from("build/reports");

        config.resolve_paths(Path::new("/project/impl"));

        assert_eq!(
            config.liquibase.search_paths,
            vec![
                PathBuf::from("/project/impl/src/main/resources"),
                PathBuf::from("/abs/resources"),
            ]
        );

        assert_eq!(
            config.migrations.paths,
            vec![PathBuf::from("/project/impl/db/migrations")]
        );
        assert_eq!(
            config.liquibase.bridge_jar_path,
            Some(PathBuf::from("/project/impl/tools/bridge.jar"))
        );
        assert_eq!(
            config.output.dir,
            PathBuf::from("/project/impl/build/reports")
        );
    }

    #[test]
    fn test_resolve_paths_leaves_absolute_paths_unchanged() {
        let mut config = Config::default();
        config.migrations.paths = vec![PathBuf::from("/abs/db/migrations")];
        config.liquibase.bridge_jar_path = Some(PathBuf::from("/abs/tools/bridge.jar"));
        config.output.dir = PathBuf::from("/abs/build/reports");

        config.resolve_paths(Path::new("/project/impl"));

        assert_eq!(
            config.migrations.paths,
            vec![PathBuf::from("/abs/db/migrations")]
        );
        assert_eq!(
            config.liquibase.bridge_jar_path,
            Some(PathBuf::from("/abs/tools/bridge.jar"))
        );
        assert_eq!(config.output.dir, PathBuf::from("/abs/build/reports"));
    }

    #[test]
    fn test_resolve_paths_dot_config_dir_is_identity() {
        let mut config = Config::default();
        config.migrations.paths = vec![PathBuf::from("db/migrations")];
        config.output.dir = PathBuf::from("build/reports");

        config.resolve_paths(Path::new("."));

        assert_eq!(
            config.migrations.paths,
            vec![PathBuf::from("./db/migrations")]
        );
        assert_eq!(config.output.dir, PathBuf::from("./build/reports"));
    }

    // --- strip_prefix tests ---

    #[test]
    fn test_strip_prefix_deserialization() {
        let toml = "[output]\nstrip_prefix = \"impl/\"";
        let config = parse_and_validate(toml).unwrap();
        assert_eq!(config.output.strip_prefix, Some("impl/".to_string()));
    }

    #[test]
    fn the_removed_sonarqube_format_is_rejected_naming_the_remaining_formats() {
        let error =
            parse_and_validate("[output]\nformats = [\"sarif\", \"sonarqube\"]").unwrap_err();

        assert_eq!(
            error.to_string(),
            "Invalid configuration: the output format 'sonarqube' in output.formats \
             was removed in 3.0. Remaining formats: sarif, text"
        );
    }

    #[test]
    fn the_remaining_output_formats_are_accepted() {
        let config = parse_and_validate("[output]\nformats = [\"sarif\", \"text\"]").unwrap();

        assert_eq!(
            config.output.report_formats().unwrap(),
            OutputFormat::VARIANTS
        );
    }

    #[test]
    fn test_strip_prefix_defaults_to_none() {
        let config = Config::default();
        assert_eq!(config.output.strip_prefix, None);
    }

    #[test]
    fn test_strip_prefix_absent_is_none() {
        let toml = "[output]\nformats = [\"sarif\"]";
        let config = parse_and_validate(toml).unwrap();
        assert_eq!(config.output.strip_prefix, None);
    }

    #[test]
    fn test_group_threshold_defaults_to_five() {
        let config = Config::default();
        assert_eq!(config.output.group_threshold, 5);
    }

    #[test]
    fn test_group_threshold_absent_uses_default() {
        let toml = "[output]\nformats = [\"sarif\"]";
        let config = parse_and_validate(toml).unwrap();
        assert_eq!(config.output.group_threshold, 5);
    }

    #[test]
    fn test_group_threshold_deserialization() {
        let toml = "[output]\ngroup_threshold = 12";
        let config = parse_and_validate(toml).unwrap();
        assert_eq!(config.output.group_threshold, 12);
    }

    #[test]
    fn test_group_threshold_zero_is_valid() {
        let toml = "[output]\ngroup_threshold = 0";
        let config = parse_and_validate(toml).unwrap();
        assert_eq!(config.output.group_threshold, 0);
    }

    #[test]
    fn test_group_threshold_negative_rejected() {
        let toml = "[output]\ngroup_threshold = -1";
        assert!(matches!(
            parse_and_validate(toml),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn a_toml_syntax_error_is_printed_once_in_the_error_chain() {
        let error = parse_and_validate("[migrations").unwrap_err();

        let chain = format!("{:#}", anyhow::Error::new(error));
        assert_eq!(chain.matches("TOML parse error").count(), 1, "{chain}");
        assert_eq!(chain.matches("unclosed table").count(), 1, "{chain}");
    }

    #[test]
    fn test_group_threshold_non_integer_rejected() {
        let toml = "[output]\ngroup_threshold = \"off\"";
        assert!(matches!(
            parse_and_validate(toml),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn test_explain_config_output_documents_group_threshold() {
        assert!(SECTION_OUTPUT.contains("group_threshold"));
    }

    // --- config defaults tests ---

    /// Assert that every field in the config has its expected default value.
    /// Used by multiple tests to avoid duplicating the list of defaults.
    fn assert_defaults_sane(config: &Config) {
        // migrations
        assert_eq!(
            config.migrations.paths,
            vec![PathBuf::from("db/migrations")],
            "migrations.paths"
        );
        assert_eq!(
            config.migrations.strategy, "filename_lexicographic",
            "migrations.strategy"
        );
        assert_eq!(
            config.migrations.default_schema, "public",
            "migrations.default_schema"
        );
        assert_eq!(
            config.migrations.transaction_mode, "one_query_per_file",
            "migrations.transaction_mode"
        );

        // liquibase
        assert_eq!(
            config.liquibase.bridge_jar_path,
            Some(PathBuf::from("tools/liquibase-bridge.jar")),
            "liquibase.bridge_jar_path"
        );
        assert_eq!(
            config.liquibase.search_paths,
            Vec::<PathBuf>::new(),
            "liquibase.search_paths"
        );
        assert_eq!(
            config.liquibase.pass_env,
            Vec::<String>::new(),
            "liquibase.pass_env"
        );
        assert_eq!(config.liquibase.strategy, "bridge", "liquibase.strategy");
        assert_eq!(
            config.liquibase.timeout_seconds, 300,
            "liquibase.timeout_seconds"
        );

        // output
        assert_eq!(
            config.output.formats,
            vec!["text".to_string()],
            "output.formats"
        );
        assert_eq!(
            config.output.dir,
            PathBuf::from("build/reports/migration-lint"),
            "output.dir"
        );
        assert_eq!(config.output.strip_prefix, None, "output.strip_prefix");
        assert_eq!(config.output.group_threshold, 5, "output.group_threshold");

        // cli
        assert_eq!(config.cli.fail_on, "critical", "cli.fail_on");

        // rules
        assert!(
            config.rules.disabled.is_empty(),
            "rules.disabled should be empty"
        );
        assert!(
            config.rules.enabled.is_empty(),
            "rules.enabled should be empty"
        );
    }

    #[test]
    fn test_config_default_values() {
        assert_defaults_sane(&Config::default());
    }

    #[test]
    fn test_empty_toml_matches_default() {
        let config: Config = toml::from_str("").unwrap();
        assert_defaults_sane(&config);
    }

    #[test]
    fn test_default_config_round_trips() {
        let original = Config::default();
        let toml_str = toml::to_string(&original).unwrap();
        let round_tripped: Config = toml::from_str(&toml_str).unwrap();
        assert_defaults_sane(&round_tripped);
    }

    #[test]
    fn test_explain_config_known_section() {
        assert!(explain_config("migrations").is_ok());
    }

    #[test]
    fn test_explain_config_all_sections() {
        assert!(explain_config("all").is_ok());
    }

    #[test]
    fn test_explain_config_unknown_section() {
        let err = explain_config("garbage").unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("unknown config section"),
            "expected error to contain 'unknown config section', got: {msg}",
        );
    }

    #[test]
    fn test_explain_config_each_section_ok() {
        for section in &["migrations", "liquibase", "output", "cli", "rules"] {
            assert!(
                explain_config(section).is_ok(),
                "explain_config({section:?}) should return Ok",
            );
        }
    }

    /// A working directory, a directory for the config file and a
    /// directory that neither holds, side by side.
    struct DirectoriesSideBySide {
        _temp: tempfile::TempDir,
        working_dir: PathBuf,
        config_dir: PathBuf,
        elsewhere: PathBuf,
    }

    impl DirectoriesSideBySide {
        fn new() -> Self {
            let temp = tempfile::tempdir().expect("temp dir");
            let base = std::fs::canonicalize(temp.path()).expect("canonical temp dir");
            let directories = Self {
                _temp: temp,
                working_dir: base.join("work"),
                config_dir: base.join("conf"),
                elsewhere: base.join("elsewhere"),
            };
            for directory in [
                &directories.working_dir,
                &directories.config_dir,
                &directories.elsewhere,
            ] {
                std::fs::create_dir_all(directory.join("db")).expect("create directory");
            }
            directories
        }
    }

    #[test]
    fn project_files_have_no_root_in_the_directory_of_a_config_file_beside_the_working_directory() {
        let directories = DirectoriesSideBySide::new();
        let config = Config {
            config_dir: Some(directories.config_dir.clone()),
            ..Config::default()
        };

        let files = config
            .project_files_from(&directories.working_dir)
            .expect("roots");

        assert_eq!(files.roots(), [directories.working_dir]);
    }

    #[test]
    fn project_files_have_the_directory_of_a_config_file_above_the_working_directory_as_a_root() {
        let directories = DirectoriesSideBySide::new();
        let working_dir = directories.config_dir.join("db");
        let config = Config {
            config_dir: Some(directories.config_dir.clone()),
            ..Config::default()
        };

        let files = config.project_files_from(&working_dir).expect("roots");

        assert_eq!(files.roots(), [directories.config_dir, working_dir]);
    }

    #[test]
    fn project_files_have_a_migrations_path_beside_a_config_file_kept_elsewhere_as_a_root() {
        let directories = DirectoriesSideBySide::new();
        let mut config = Config {
            config_dir: Some(directories.config_dir.clone()),
            ..Config::default()
        };
        config.migrations.paths = vec![directories.config_dir.join("db")];

        let files = config
            .project_files_from(&directories.working_dir)
            .expect("roots");

        assert_eq!(
            files.roots(),
            [directories.config_dir.join("db"), directories.working_dir]
        );
    }

    #[test]
    fn project_files_have_a_plain_sql_migrations_path_written_elsewhere_as_a_root() {
        let directories = DirectoriesSideBySide::new();
        let mut config = Config::default();
        config.migrations.paths = vec![directories.elsewhere.join("db")];
        config.liquibase.search_paths = vec![directories.config_dir.clone()];

        let files = config
            .project_files_from(&directories.working_dir)
            .expect("roots");

        assert_eq!(
            files.roots(),
            [directories.elsewhere.join("db"), directories.working_dir]
        );
    }

    #[test]
    fn project_files_have_the_directory_of_a_changelog_and_the_search_paths_written_elsewhere_as_roots()
     {
        let directories = DirectoriesSideBySide::new();
        let mut config = Config::default();
        config.migrations.strategy = "liquibase".to_string();
        config.migrations.paths = vec![directories.elsewhere.join("db/master.xml")];
        config.liquibase.search_paths = vec![directories.config_dir.join("db")];

        let files = config
            .project_files_from(&directories.working_dir)
            .expect("roots");

        assert_eq!(
            files.roots(),
            [
                directories.config_dir.join("db"),
                directories.elsewhere.join("db"),
                directories.working_dir
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn project_files_error_names_a_relative_path_as_the_config_file_writes_it() {
        let directories = DirectoriesSideBySide::new();
        std::os::unix::fs::symlink(
            &directories.elsewhere,
            directories.working_dir.join("linked"),
        )
        .expect("symlink");
        let mut config = Config {
            config_dir: Some(directories.config_dir.clone()),
            ..Config::default()
        };
        config.migrations.paths = vec![PathBuf::from("../work/linked/db")];
        config.resolve_paths(&directories.config_dir);

        let error = config
            .project_files_from(&directories.working_dir.join("db"))
            .expect_err("a link in a configured path");

        assert!(
            error
                .to_string()
                .starts_with("configured path '../work/linked/db' passes the symbolic link"),
            "{error}"
        );
    }
}
