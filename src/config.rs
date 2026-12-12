//! Configuration file parsing
//!
//! Reads pg-migration-lint.toml configuration files.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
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
}

/// The output formats `output.formats` and `--format` accept.
pub const OUTPUT_FORMATS: [&str; 2] = ["sarif", "text"];

const REMOVED_SONARQUBE_FORMAT: &str = "sonarqube";

/// Rejects an output format that was removed, naming the ones that remain.
///
/// A format that never existed is not rejected here: `main` warns and skips it.
pub fn reject_removed_output_format(format: &str) -> Result<(), ConfigError> {
    if format.eq_ignore_ascii_case(REMOVED_SONARQUBE_FORMAT) {
        return Err(ConfigError::Validation(format!(
            "the output format '{format}' was removed in 3.0. Remaining formats: {}",
            OUTPUT_FORMATS.join(", ")
        )));
    }
    Ok(())
}

/// Main configuration structure
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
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
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MigrationsConfig {
    /// Paths to migration directories or changelog files
    #[serde(default = "default_paths")]
    pub paths: Vec<PathBuf>,

    /// Migration ordering strategy
    #[serde(default = "default_strategy")]
    pub strategy: String,

    /// File patterns to include
    #[serde(default = "default_include")]
    pub include: Vec<String>,

    /// File patterns to exclude
    #[serde(default)]
    pub exclude: Vec<String>,

    /// Default schema for unqualified table names (default: "public").
    /// Used to normalize unqualified references so that `orders` and
    /// `public.orders` resolve to the same catalog entry.
    #[serde(default = "default_schema")]
    pub default_schema: String,

    /// Default `run_in_transaction` for plain SQL files: whether they run
    /// inside a transaction by default.
    /// When `None`, defaults to `true` (backward compatible).
    #[serde(default)]
    pub run_in_transaction: Option<bool>,
}

impl Default for MigrationsConfig {
    fn default() -> Self {
        Self {
            paths: default_paths(),
            strategy: default_strategy(),
            include: default_include(),
            exclude: vec![],
            default_schema: default_schema(),
            run_in_transaction: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LiquibaseConfig {
    /// Path to liquibase-bridge.jar
    #[serde(default = "default_bridge_jar_path")]
    pub bridge_jar_path: Option<PathBuf>,

    /// Path to liquibase binary
    #[serde(default = "default_liquibase_binary_path")]
    pub binary_path: Option<PathBuf>,

    /// Path to liquibase properties file (passed as --defaults-file to liquibase CLI)
    pub properties_file: Option<PathBuf>,

    /// Strategy: "auto", "bridge", "update-sql"
    #[serde(default = "default_liquibase_strategy")]
    pub strategy: String,
}

impl Default for LiquibaseConfig {
    fn default() -> Self {
        Self {
            bridge_jar_path: default_bridge_jar_path(),
            binary_path: default_liquibase_binary_path(),
            properties_file: None,
            strategy: default_liquibase_strategy(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct OutputConfig {
    /// Output formats: "sarif", "text"
    #[serde(default = "default_formats")]
    pub formats: Vec<String>,

    /// Output directory for report files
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
pub struct CliConfig {
    /// Exit non-zero if findings meet or exceed this severity
    #[serde(default = "default_fail_on")]
    pub fail_on: String,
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
    /// The list that names the rule: `rules.disabled` or `rules.enabled`.
    pub setting: &'static str,
    /// The rule it names.
    pub rule: &'static crate::rules::RemovedRule,
}

impl RemovedRuleSetting {
    /// The warning that tells the user the setting names a removed rule.
    pub fn warning(&self) -> String {
        self.rule.warning(self.setting)
    }
}

#[derive(Deserialize)]
struct WrittenRulesConfig {
    #[serde(default)]
    disabled: Vec<WrittenRuleId>,
    #[serde(default)]
    enabled: Vec<WrittenRuleId>,
}

enum WrittenRuleId {
    Existing(crate::rules::RuleId),
    Removed(&'static crate::rules::RemovedRule),
}

impl<'de> Deserialize<'de> for WrittenRuleId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let id: String = Deserialize::deserialize(deserializer)?;
        match crate::rules::RemovedRule::find(&id) {
            Some(removed) => Ok(Self::Removed(removed)),
            None => id
                .parse()
                .map(Self::Existing)
                .map_err(serde::de::Error::custom),
        }
    }
}

impl From<WrittenRulesConfig> for RulesConfig {
    fn from(written: WrittenRulesConfig) -> Self {
        let mut removed = Vec::new();
        let disabled = existing_rule_ids(written.disabled, "rules.disabled", &mut removed);
        let enabled = existing_rule_ids(written.enabled, "rules.enabled", &mut removed);
        Self {
            disabled,
            enabled,
            removed,
        }
    }
}

fn existing_rule_ids(
    written: Vec<WrittenRuleId>,
    setting: &'static str,
    removed: &mut Vec<RemovedRuleSetting>,
) -> Vec<crate::rules::RuleId> {
    let mut existing = Vec::with_capacity(written.len());
    for id in written {
        match id {
            WrittenRuleId::Existing(id) => existing.push(id),
            WrittenRuleId::Removed(rule) => {
                let mention = RemovedRuleSetting { setting, rule };
                if !removed.contains(&mention) {
                    removed.push(mention);
                }
            }
        }
    }
    existing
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

fn default_include() -> Vec<String> {
    vec!["*.sql".to_string(), "*.xml".to_string()]
}

fn default_bridge_jar_path() -> Option<PathBuf> {
    Some(PathBuf::from("tools/liquibase-bridge.jar"))
}

fn default_liquibase_binary_path() -> Option<PathBuf> {
    Some(PathBuf::from("liquibase"))
}

fn default_liquibase_strategy() -> String {
    "auto".to_string()
}

fn default_formats() -> Vec<String> {
    vec!["sarif".to_string()]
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
pub const MIGRATION_STRATEGIES: [&str; 2] = ["filename_lexicographic", "liquibase"];

/// The values `[liquibase] strategy` accepts.
pub const LIQUIBASE_STRATEGIES: [&str; 3] = ["auto", "bridge", "update-sql"];

/// The message for a `key` whose `value` is none of the `valid` ones.
pub fn unknown_value_message(key: &str, value: &str, valid: &[&str]) -> String {
    format!(
        "unknown {key} '{value}'. Valid values: {}",
        valid.join(", ")
    )
}

/// Valid section names for `--explain-config`.
const VALID_SECTIONS: &[&str] = &["migrations", "liquibase", "output", "cli", "rules"];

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
    Any other value is a config error.
    Type: string
    Values: \"filename_lexicographic\", \"liquibase\"
    Default: \"filename_lexicographic\"

  include = [\"*.sql\", \"*.xml\"]
    Glob patterns for files to include.
    Type: list of strings
    Default: [\"*.sql\", \"*.xml\"]

  exclude = []
    Glob patterns for files to exclude.
    Type: list of strings
    Default: []

  default_schema = \"public\"
    Schema applied to unqualified table names so that `orders` and
    `public.orders` resolve to the same catalog entry.
    Type: string
    Default: \"public\"

  run_in_transaction = true
    Whether plain SQL files run inside a transaction by default.
    Type: boolean (optional)
    Default: true (when absent)
";

const SECTION_LIQUIBASE: &str = "\
[liquibase]

  bridge_jar_path = \"tools/liquibase-bridge.jar\"
    Path to the liquibase-bridge.jar for structured SQL extraction.
    Type: path (optional)
    Default: \"tools/liquibase-bridge.jar\"

  binary_path = \"liquibase\"
    Path to the liquibase binary for update-sql fallback.
    Type: path (optional)
    Default: \"liquibase\"

  properties_file
    Path to liquibase properties file (passed as --defaults-file).
    Type: path (optional)
    Default: none

  strategy = \"auto\"
    Liquibase sub-strategy: which method to use for SQL extraction.
    Any other value is a config error, whatever [migrations] strategy is.
    Type: string
    Values: \"auto\", \"bridge\", \"update-sql\"
    Default: \"auto\" (tries bridge -> update-sql)
";

const SECTION_OUTPUT: &str = "\
[output]

  formats = [\"sarif\"]
    Output report formats to generate.
    Type: list of strings
    Values: \"sarif\", \"text\"
    Default: [\"sarif\"]

  dir = \"build/reports/migration-lint\"
    Directory where report files are written.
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
    instead of showing up as a new alert or issue.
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
    Values: \"blocker\", \"critical\", \"major\", \"minor\", \"info\", \"none\"
    Default: \"critical\"
";

const SECTION_RULES: &str = "\
[rules]

  disabled = []
    Rule IDs to disable globally. Findings from disabled rules are not emitted.
    Example: [\"PGM006\", \"PGM101\"]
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
    let sections: &[(&str, &str)] = &[
        ("migrations", SECTION_MIGRATIONS),
        ("liquibase", SECTION_LIQUIBASE),
        ("output", SECTION_OUTPUT),
        ("cli", SECTION_CLI),
        ("rules", SECTION_RULES),
    ];

    if section == "all" {
        for (i, (_, text)) in sections.iter().enumerate() {
            if i > 0 {
                println!();
            }
            print!("{text}");
        }
    } else if let Some((_, text)) = sections.iter().find(|(name, _)| *name == section) {
        print!("{text}");
    } else {
        return Err(ConfigError::Validation(format!(
            "unknown config section '{}'. Valid sections: {}",
            section,
            VALID_SECTIONS.join(", ")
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
    pub fn from_file(path: &PathBuf) -> Result<Self, ConfigError> {
        let contents = std::fs::read_to_string(path)?;
        let mut config: Config = toml::from_str(&contents)?;
        config.validate()?;

        // Resolve relative paths against the config file's directory.
        // Note: Path::parent() on a bare filename returns Some(""), not None,
        // so we also check for empty to fall back to ".".
        let config_dir = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        config.resolve_paths(config_dir);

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

        // liquibase.binary_path — skip if it looks like a bare command name
        // (no path separators), since those are resolved via $PATH.
        if let Some(ref mut p) = self.liquibase.binary_path
            && p.is_relative()
            && p.components().count() > 1
        {
            *p = config_dir.join(&*p);
        }

        // liquibase.properties_file
        if let Some(ref mut p) = self.liquibase.properties_file
            && p.is_relative()
        {
            *p = config_dir.join(&*p);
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
        let fail_on = &self.cli.fail_on;
        if !fail_on.eq_ignore_ascii_case("none") && crate::rules::Severity::parse(fail_on).is_none()
        {
            return Err(ConfigError::Validation(format!(
                "invalid fail_on value '{}'. Valid values: blocker, critical, major, minor, info, none",
                fail_on
            )));
        }

        for format in &self.output.formats {
            reject_removed_output_format(format)?;
        }

        Self::require_one_of(
            "migrations.strategy",
            &self.migrations.strategy,
            &MIGRATION_STRATEGIES,
        )?;
        Self::require_one_of(
            "liquibase.strategy",
            &self.liquibase.strategy,
            &LIQUIBASE_STRATEGIES,
        )?;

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

    /// Helper: parse TOML into Config and run validation.
    fn parse_and_validate(toml_str: &str) -> Result<Config, ConfigError> {
        let config: Config = toml::from_str(toml_str)?;
        config.validate()?;
        Ok(config)
    }

    #[test]
    fn migrations_section_without_paths_gets_the_default_paths() {
        let config = parse_and_validate("[migrations]\nrun_in_transaction = false\n").unwrap();
        assert_eq!(
            config.migrations.paths,
            vec![PathBuf::from("db/migrations")]
        );
        assert_eq!(config.migrations.run_in_transaction, Some(false));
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
                 Valid values: filename_lexicographic, liquibase"
            )
        );
    }

    #[test]
    fn unknown_liquibase_strategy_is_rejected_with_the_valid_values() {
        let error = parse_and_validate("[liquibase]\nstrategy = \"brige\"").unwrap_err();
        assert_eq!(
            error.to_string(),
            "Invalid configuration: unknown liquibase.strategy 'brige'. \
             Valid values: auto, bridge, update-sql"
        );
    }

    #[test]
    fn test_valid_fail_on_values() {
        for value in &["blocker", "critical", "major", "minor", "info", "none"] {
            let toml = format!("[cli]\nfail_on = \"{}\"", value);
            assert!(
                parse_and_validate(&toml).is_ok(),
                "fail_on = '{}' should be valid",
                value
            );
        }
    }

    #[test]
    fn test_invalid_fail_on_rejected() {
        let toml = "[cli]\nfail_on = \"garbage\"";
        let err = parse_and_validate(toml).unwrap_err();
        assert!(
            err.to_string().contains("invalid fail_on"),
            "Expected validation error, got: {}",
            err
        );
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

    #[test]
    fn test_run_in_transaction_defaults_to_none() {
        let config = Config::default();
        assert_eq!(config.migrations.run_in_transaction, None);
    }

    #[test]
    fn test_run_in_transaction_parses_true() {
        let toml = "[migrations]\nrun_in_transaction = true";
        let config = parse_and_validate(toml).unwrap();
        assert_eq!(config.migrations.run_in_transaction, Some(true));
    }

    #[test]
    fn test_run_in_transaction_parses_false() {
        let toml = "[migrations]\nrun_in_transaction = false";
        let config = parse_and_validate(toml).unwrap();
        assert_eq!(config.migrations.run_in_transaction, Some(false));
    }

    #[test]
    fn test_run_in_transaction_absent_is_none() {
        let toml = "[migrations]\nstrategy = \"filename_lexicographic\"";
        let config = parse_and_validate(toml).unwrap();
        assert_eq!(config.migrations.run_in_transaction, None);
    }

    // --- resolve_paths tests ---

    #[test]
    fn test_resolve_paths_prepends_config_dir() {
        let mut config = Config::default();
        config.migrations.paths = vec![PathBuf::from("db/migrations")];
        config.liquibase.bridge_jar_path = Some(PathBuf::from("tools/bridge.jar"));
        config.liquibase.properties_file = Some(PathBuf::from("liquibase.properties"));
        config.output.dir = PathBuf::from("build/reports");

        config.resolve_paths(Path::new("/project/impl"));

        assert_eq!(
            config.migrations.paths,
            vec![PathBuf::from("/project/impl/db/migrations")]
        );
        assert_eq!(
            config.liquibase.bridge_jar_path,
            Some(PathBuf::from("/project/impl/tools/bridge.jar"))
        );
        assert_eq!(
            config.liquibase.properties_file,
            Some(PathBuf::from("/project/impl/liquibase.properties"))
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
    fn test_resolve_paths_bare_binary_name_unchanged() {
        let mut config = Config::default();
        // A bare command name like "liquibase" should not be prefixed
        config.liquibase.binary_path = Some(PathBuf::from("liquibase"));

        config.resolve_paths(Path::new("/project"));

        assert_eq!(
            config.liquibase.binary_path,
            Some(PathBuf::from("liquibase"))
        );
    }

    #[test]
    fn test_resolve_paths_relative_binary_path_resolved() {
        let mut config = Config::default();
        // A relative path with directory components should be resolved
        config.liquibase.binary_path = Some(PathBuf::from("bin/liquibase"));

        config.resolve_paths(Path::new("/project"));

        assert_eq!(
            config.liquibase.binary_path,
            Some(PathBuf::from("/project/bin/liquibase"))
        );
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
            "Invalid configuration: the output format 'sonarqube' was removed in 3.0. \
             Remaining formats: sarif, text"
        );
    }

    #[test]
    fn the_remaining_output_formats_are_accepted() {
        let config = parse_and_validate("[output]\nformats = [\"sarif\", \"text\"]").unwrap();

        assert_eq!(config.output.formats, OUTPUT_FORMATS);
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
            config.migrations.include,
            vec!["*.sql".to_string(), "*.xml".to_string()],
            "migrations.include"
        );
        assert!(
            config.migrations.exclude.is_empty(),
            "migrations.exclude should be empty"
        );
        assert_eq!(
            config.migrations.default_schema, "public",
            "migrations.default_schema"
        );
        assert_eq!(
            config.migrations.run_in_transaction, None,
            "migrations.run_in_transaction"
        );

        // liquibase
        assert_eq!(
            config.liquibase.bridge_jar_path,
            Some(PathBuf::from("tools/liquibase-bridge.jar")),
            "liquibase.bridge_jar_path"
        );
        assert_eq!(
            config.liquibase.binary_path,
            Some(PathBuf::from("liquibase")),
            "liquibase.binary_path"
        );
        assert_eq!(
            config.liquibase.properties_file, None,
            "liquibase.properties_file"
        );
        assert_eq!(config.liquibase.strategy, "auto", "liquibase.strategy");

        // output
        assert_eq!(
            config.output.formats,
            vec!["sarif".to_string()],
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
}
