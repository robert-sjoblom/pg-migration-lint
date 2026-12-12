//! Configuration file parsing
//!
//! Reads pg-migration-lint.toml configuration files.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("IO error reading config file: {0}")]
    Io(#[from] std::io::Error),

    #[error("TOML parse error: {0}")]
    Parse(#[from] toml::de::Error),

    #[error("Invalid configuration: {0}")]
    Validation(String),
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
#[serde(deny_unknown_fields)]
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
#[serde(deny_unknown_fields)]
pub struct OutputConfig {
    /// Output formats: "sarif", "sonarqube", "text"
    #[serde(default = "default_formats")]
    pub formats: Vec<String>,

    /// Output directory for report files
    #[serde(default = "default_output_dir")]
    pub dir: PathBuf,

    /// Optional prefix to strip from finding file paths before emitting reports.
    /// Useful when running from a project root but SonarQube expects module-relative paths.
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
#[serde(deny_unknown_fields)]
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
#[serde(deny_unknown_fields)]
pub struct RulesConfig {
    /// Rule IDs to disable globally (e.g., `["PGM006", "PGM101"]`).
    /// Findings from disabled rules are not emitted.
    /// Invalid rule IDs cause a config-load error (exit 2).
    #[serde(default)]
    pub disabled: Vec<crate::rules::RuleId>,

    /// Rule IDs to force-enable, overriding a rule's `default_enabled()`.
    /// Some rules default to disabled because they fire often enough in
    /// practice to drown out other findings -- run `--list-rules disabled`
    /// to see which ones. Listing a rule here that is already enabled by
    /// default has no effect.
    /// Invalid rule IDs cause a config-load error (exit 2), as does listing
    /// the same rule in both `enabled` and `disabled`.
    #[serde(default)]
    pub enabled: Vec<crate::rules::RuleId>,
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
        keys: &[
            "paths",
            "strategy",
            "include",
            "exclude",
            "default_schema",
            "run_in_transaction",
        ],
        reference: SECTION_MIGRATIONS,
    },
    ConfigSection {
        name: "liquibase",
        keys: &[
            "bridge_jar_path",
            "binary_path",
            "properties_file",
            "strategy",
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

fn section_names() -> impl Iterator<Item = &'static str> {
    CONFIG_SECTIONS.iter().map(|section| section.name)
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
    for (section, value) in document {
        let name = section.get_ref();
        let Some(known) = CONFIG_SECTIONS.iter().find(|known| known.name == name) else {
            let message = match value.get_ref() {
                toml::de::DeValue::Table(_) => format!(
                    "unknown section [{name}]. Valid sections: {}",
                    valid_sections()
                ),
                _ => format!(
                    "unknown key '{name}' outside any section. Every key belongs to one of {}",
                    valid_sections()
                ),
            };
            unknown.push((section.span().start, message));
            continue;
        };
        let toml::de::DeValue::Table(keys) = value.get_ref() else {
            continue;
        };
        for key in keys
            .keys()
            .filter(|key| !known.keys.contains(&key.get_ref().as_ref()))
        {
            unknown.push((
                key.span().start,
                format!(
                    "unknown key '{}' in [{name}]. Valid keys: {}",
                    key.get_ref(),
                    known.keys.join(", ")
                ),
            ));
        }
    }
    unknown.sort_by_key(|(offset, _)| *offset);
    unknown
        .into_iter()
        .map(|(offset, message)| {
            let line = contents[..offset].matches('\n').count() + 1;
            format!("line {line}: {message}")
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
    Migration ordering strategy.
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
    Type: string
    Values: \"auto\", \"bridge\", \"update-sql\"
    Default: \"auto\" (tries bridge -> update-sql)
";

const SECTION_OUTPUT: &str = "\
[output]

  formats = [\"sarif\"]
    Output report formats to generate.
    Type: list of strings
    Values: \"sarif\", \"sonarqube\", \"text\"
    Default: [\"sarif\"]

  dir = \"build/reports/migration-lint\"
    Directory where report files are written.
    Type: path
    Default: \"build/reports/migration-lint\"

  strip_prefix = \"impl/\"
    Optional prefix to strip from finding file paths before emitting reports.
    Useful when running from a project root but the report consumer (e.g.
    SonarQube) expects module-relative paths.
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
                println!();
            }
            print!("{}", known.reference);
        }
    } else if let Some(known) = CONFIG_SECTIONS.iter().find(|known| known.name == section) {
        print!("{}", known.reference);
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
    pub fn from_file(path: &PathBuf) -> Result<Self, ConfigError> {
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

        Ok(config)
    }

    /// Reads a config file's text and validates it. Paths stay as written.
    fn parse(contents: &str) -> Result<Self, ConfigError> {
        let document = toml::de::DeTable::parse(contents)?;
        let unknown = unknown_keys(contents, document.get_ref());
        if !unknown.is_empty() {
            return Err(ConfigError::Validation(unknown.join("\n")));
        }
        let config: Config = toml::from_str(contents)?;
        config.validate()?;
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
        Config::parse(toml_str)
    }

    fn validation_message(toml_str: &str) -> String {
        match parse_and_validate(toml_str) {
            Err(ConfigError::Validation(message)) => message,
            other => panic!("expected a validation error, got {other:?}"),
        }
    }

    #[test]
    fn unknown_key_is_rejected_with_its_section_and_the_valid_keys() {
        assert_eq!(
            validation_message("[rules]\ndisable = [\"PGM101\"]\n"),
            "line 2: unknown key 'disable' in [rules]. Valid keys: disabled, enabled"
        );
    }

    #[test]
    fn unknown_section_is_rejected_with_the_valid_sections() {
        assert_eq!(
            validation_message("[rule]\ndisabled = [\"PGM101\"]\n"),
            "line 1: unknown section [rule]. \
             Valid sections: [migrations], [liquibase], [output], [cli], [rules]"
        );
    }

    #[test]
    fn key_before_the_first_section_is_rejected() {
        assert_eq!(
            validation_message("fail_on = \"major\"\n"),
            "line 1: unknown key 'fail_on' outside any section. Every key belongs to one of \
             [migrations], [liquibase], [output], [cli], [rules]"
        );
    }

    #[test]
    fn every_unknown_key_is_reported_in_file_order_with_its_line() {
        let message = validation_message(
            "[migrations]\npath = [\"db\"]\n[output]\nformat = [\"text\"]\n[cli]\nfailon = \"major\"\n",
        );
        assert_eq!(
            message.lines().collect::<Vec<_>>(),
            [
                "line 2: unknown key 'path' in [migrations]. Valid keys: paths, strategy, \
                 include, exclude, default_schema, run_in_transaction",
                "line 4: unknown key 'format' in [output]. Valid keys: formats, dir, \
                 strip_prefix, group_threshold",
                "line 6: unknown key 'failon' in [cli]. Valid keys: fail_on",
            ]
        );
    }

    #[test]
    fn a_sub_table_of_a_section_is_an_unknown_key_of_that_section() {
        assert_eq!(
            validation_message("[rules.severity]\nPGM001 = \"major\"\n"),
            "line 1: unknown key 'severity' in [rules]. Valid keys: disabled, enabled"
        );
    }

    #[test]
    fn the_section_key_table_lists_exactly_the_fields_of_the_config_structs() {
        let every_field_set = Config {
            migrations: MigrationsConfig {
                paths: default_paths(),
                strategy: default_strategy(),
                include: default_include(),
                exclude: vec![],
                default_schema: default_schema(),
                run_in_transaction: Some(true),
            },
            liquibase: LiquibaseConfig {
                bridge_jar_path: default_bridge_jar_path(),
                binary_path: default_liquibase_binary_path(),
                properties_file: Some(PathBuf::from("liquibase.properties")),
                strategy: default_liquibase_strategy(),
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
            },
        };
        let serialized = toml::Table::try_from(&every_field_set).unwrap();

        let sorted = |mut names: Vec<String>| {
            names.sort();
            names
        };
        assert_eq!(
            sorted(section_names().map(str::to_string).collect()),
            sorted(serialized.keys().cloned().collect())
        );
        for section in CONFIG_SECTIONS {
            let fields = serialized[section.name].as_table().unwrap().keys().cloned();
            assert_eq!(
                sorted(section.keys.iter().map(|key| key.to_string()).collect()),
                sorted(fields.collect()),
                "[{}]",
                section.name
            );
        }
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
        let toml = "\
            [migrations]\n\
            paths = [\"db\"]\n\
            strategy = \"liquibase\"\n\
            include = [\"*.sql\"]\n\
            exclude = []\n\
            default_schema = \"app\"\n\
            run_in_transaction = false\n\
            [liquibase]\n\
            bridge_jar_path = \"bridge.jar\"\n\
            binary_path = \"liquibase\"\n\
            properties_file = \"liquibase.properties\"\n\
            strategy = \"bridge\"\n\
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
        assert!(parse_and_validate(toml).is_ok());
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
    fn test_default_fail_on_is_valid() {
        let config = Config::default();
        assert!(config.validate().is_ok());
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
