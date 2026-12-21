//! pg-migration-lint CLI
//!
//! Entry point for the command-line tool.
//!
//! Exit codes:
//! - 0: No findings at or above the configured severity threshold
//! - 1: One or more findings at or above the threshold
//! - 2: Tool error (config error, missing files, I/O error, etc.)
//!
//! A SQL statement that cannot be parsed is not a tool error: in a changed
//! file it is a PGM902 finding, in an unchanged file a warning on stderr. A
//! changed file gets that warning too when PGM902 is disabled.

#![cfg_attr(not(test), deny(clippy::print_stdout, clippy::print_stderr))]

use anyhow::{Context, Result, bail};
use clap::{CommandFactory, FromArgMatches, Parser};
use std::path::{Path, PathBuf};

/// The `github-review` subcommand, behind the default-on `github-review`
/// Cargo feature. Gating it here (rather than compiling it unconditionally)
/// is what lets a library consumer of the `pg_migration_lint` lib target
/// build with `default-features = false` and avoid octocrab, tokio, hyper,
/// rustls and aws-lc-sys entirely -- Cargo has no bin-only dependencies
/// within a package, so a feature is the only lever available. The binary's
/// own `cargo build`/`cargo install` are unaffected: the feature is in
/// `default`.
#[cfg(feature = "github-review")]
mod github;

use pg_migration_lint::changed_files::ChangedFiles;
use pg_migration_lint::config::{
    FailOn, HOW_TO_GET_THE_BRIDGE_JAR, MIGRATION_STRATEGIES, OutputFormat, unknown_value_message,
};
use pg_migration_lint::input::LoadError;
use pg_migration_lint::input::MigrationHistory;
use pg_migration_lint::input::goose::GooseLoader;
use pg_migration_lint::input::liquibase_bridge::load_liquibase_reading;
use pg_migration_lint::input::liquibase_search_paths::{locate_changelog, unusable_search_path};
use pg_migration_lint::input::project_files::ProjectFiles;
use pg_migration_lint::input::sql::SqlLoader;
use pg_migration_lint::output::{
    ReportError, Reporter, SarifReporter, TextReporter, report_written_notice,
};
use pg_migration_lint::paths::{self, RunDirectories};
use pg_migration_lint::pipeline::{LintRun, lint_history};
use pg_migration_lint::rules::{Rule, RuleId, WrittenRuleId};
use pg_migration_lint::{Config, Finding};
use pg_migration_lint::{stderr_line, stderr_lines, stdout_lines};

/// Default config file name used when --config is not explicitly provided.
const DEFAULT_CONFIG_FILE: &str = "pg-migration-lint.toml";

#[derive(Parser, Debug)]
#[command(name = "pg-migration-lint")]
#[command(about = "Static analyzer for PostgreSQL migration files", long_about = None, version)]
struct Args {
    /// Path to configuration file
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Comma-separated list of changed files to lint, added to those of
    /// --changed-files-from
    #[arg(long)]
    changed_files: Option<String>,

    /// Path to file containing changed file paths (one per line), added to
    /// those of --changed-files
    #[arg(long)]
    changed_files_from: Option<PathBuf>,

    /// Explain a specific rule (e.g., --explain PGM001). Rule IDs are not case-sensitive
    #[arg(long)]
    explain: Option<String>,

    /// Override output format with one of sarif, text (in any letter case).
    /// Takes one format; list several under [output] formats in the config
    /// file
    // clap prints this doc comment as the help text, so `[output]` cannot be escaped.
    #[allow(rustdoc::broken_intra_doc_links)]
    #[arg(long)]
    format: Option<String>,

    /// Show configuration reference. Optionally specify a section name.
    #[arg(long, num_args = 0..=1, default_missing_value = "all")]
    explain_config: Option<String>,

    /// List all rules with severity and whether each is enabled, and exit.
    /// With --config, enabled means enabled under that file. Without it the
    /// defaults are listed, and ./pg-migration-lint.toml is not read.
    /// Optionally filter to "enabled" or "disabled" only.
    #[arg(long, value_enum, num_args = 0..=1, default_missing_value = "all")]
    list_rules: Option<RuleListFilter>,

    /// Override exit code threshold (critical, major, minor, info, none)
    #[arg(long)]
    fail_on: Option<String>,

    /// Validate configuration and check that the migration paths and, for the
    /// Liquibase strategy, the bridge JAR exist, then exit
    #[arg(long)]
    validate_config: bool,

    /// Subcommand to run instead of the default lint flow. A flag above
    /// that is written before it is a usage error (#858).
    #[cfg(feature = "github-review")]
    #[command(subcommand)]
    command: Option<Commands>,
}

/// Filter for `--list-rules`.
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum RuleListFilter {
    /// Every rule.
    All,
    /// Only rules that are enabled, under --config or by default.
    Enabled,
    /// Only rules that are not enabled, under --config or by default.
    Disabled,
}

/// Subcommands available alongside the default flat-flag lint flow.
#[cfg(feature = "github-review")]
#[derive(clap::Subcommand, Debug)]
enum Commands {
    /// Run the GitHub Action PR-review workflow: fetch a pull request's
    /// changed files, lint them, and post findings back as PR comments.
    ///
    /// The REST API base URL is read from `$GITHUB_API_URL` and has no
    /// flag: set it to `https://<host>/api/v3` for GitHub Enterprise
    /// Server. When it is unset or empty the API is
    /// `https://api.github.com`.
    GithubReview(GithubReviewArgs),
}

/// Arguments for `pg-migration-lint github-review`.
///
/// This subcommand is driven by the `pg-migration-lint` GitHub Action
/// (`action.yml` at the repo root). Every field below can be given
/// explicitly, or falls back to a GitHub Actions-provided environment
/// variable when omitted -- see
/// [`ResolvedGithubReviewArgs::resolve`](github::ResolvedGithubReviewArgs::resolve)
/// for the exact fallback chain.
///
/// Note: there is deliberately no `--working-directory` flag here.
/// `action.yml` instead `cd`s into `working-directory` before invoking
/// this subcommand, so `--config` and migration paths resolve relative to
/// CWD exactly like the flat CLI mode already does.
#[cfg(feature = "github-review")]
#[derive(clap::Args, Debug)]
struct GithubReviewArgs {
    /// Pull request number. Defaults to `.pull_request.number` read from
    /// the JSON file at `$GITHUB_EVENT_PATH` (the standard GitHub Actions
    /// event payload for a `pull_request`-triggered workflow).
    #[arg(long)]
    pr: Option<u64>,

    /// Repository in `owner/repo` form. Defaults to `$GITHUB_REPOSITORY`.
    #[arg(long)]
    repo: Option<String>,

    /// GitHub token used to call the REST API. Defaults to `$GITHUB_TOKEN`,
    /// then `$GH_TOKEN`.
    #[arg(long)]
    github_token: Option<String>,

    /// Path to configuration file. Works like `--config` of the main
    /// command.
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Override exit code threshold (critical, major, minor, info, none).
    /// Works like `--fail-on` of the main command.
    #[arg(long)]
    fail_on: Option<String>,

    /// Names the comments this run owns on the pull request. A run edits
    /// and deletes only comments of its own scope, so several runs can
    /// lint one pull request. Defaults to where the run lints, relative to
    /// the repository root: the `--config` file when one is given, the
    /// working directory otherwise. Set it when two runs on one pull
    /// request would get the same default.
    #[arg(long)]
    comment_scope: Option<String>,
}

fn main() {
    let mut command = Args::command();
    let matches = command.get_matches_mut();

    #[cfg(feature = "github-review")]
    if let Some(usage_errors) = flags_written_before_the_subcommand(
        &command,
        &matches,
        &std::env::args_os().collect::<Vec<_>>(),
    ) {
        stderr_lines!(
            "{}\n\n{}\n\nFor more information, try '--help'.",
            usage_errors.join("\n"),
            command.render_usage()
        );
        std::process::exit(2);
    }

    let args = Args::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());

    #[cfg(feature = "github-review")]
    if let Some(Commands::GithubReview(gh_args)) = &args.command {
        let exit_code = match run_github_review(gh_args) {
            Ok(code) => code,
            Err(err) => {
                stderr_lines!("Error: {}", format!("{err:#}").trim_end());
                2
            }
        };
        std::process::exit(exit_code);
    }

    match run(args) {
        Ok(has_findings_above_threshold) => {
            if has_findings_above_threshold {
                std::process::exit(1);
            }
            // exit 0 is implicit
        }
        Err(err) => {
            stderr_lines!("Error: {}", format!("{err:#}").trim_end());
            std::process::exit(2);
        }
    }
}

// A subcommand reads only the flags after its name, so clap accepts a flag
// of the plain lint run in front of it and the subcommand never sees it:
// `--config ci.toml github-review` linted with the default config (#858).
#[cfg(feature = "github-review")]
fn flags_written_before_the_subcommand(
    command: &clap::Command,
    matches: &clap::ArgMatches,
    command_line: &[std::ffi::OsString],
) -> Option<Vec<String>> {
    let subcommand = command.find_subcommand(matches.subcommand_name()?)?;
    let subcommand_name = subcommand.get_name();

    let mut flags_in_written_order: Vec<_> = command
        .get_arguments()
        .filter(|flag| {
            matches.value_source(flag.get_id().as_str())
                == Some(clap::parser::ValueSource::CommandLine)
        })
        .collect();
    flags_in_written_order.sort_by_key(|flag| matches.index_of(flag.get_id().as_str()));

    // No value of these flags starts with a hyphen unless it is attached
    // with `=`, so the next argument spelled like the flag is the flag.
    let mut arguments_not_yet_matched = command_line
        .iter()
        .skip(1)
        .map(|argument| argument.to_string_lossy());
    let usage_errors: Vec<String> = flags_in_written_order
        .into_iter()
        .filter_map(|flag| {
            let long = format!("--{}", flag.get_long()?);
            let long_with_value = format!("{long}=");
            let short = flag.get_short().map(|short| format!("-{short}"));
            let as_written = arguments_not_yet_matched
                .by_ref()
                .find_map(|argument| {
                    if argument == long.as_str() || argument.starts_with(&long_with_value) {
                        return Some(long.clone());
                    }
                    short.clone().filter(|short| argument.starts_with(short))
                })
                .unwrap_or(long);
            let subcommand_has_it = subcommand
                .get_arguments()
                .any(|own| own.get_long() == flag.get_long());
            Some(if subcommand_has_it {
                format!(
                    "error: '{as_written}' is written before '{subcommand_name}', which reads \
                     only the flags written after it. Write it after '{subcommand_name}'."
                )
            } else {
                format!(
                    "error: '{as_written}' cannot be used with '{subcommand_name}'. Remove it, \
                     or run without '{subcommand_name}'."
                )
            })
        })
        .collect();

    (!usage_errors.is_empty()).then_some(usage_errors)
}

/// Runs the `github-review` subcommand by handing `args` off to
/// [`github::run`] inside a dedicated `tokio` runtime -- the only place in
/// this binary an async runtime is constructed; everything else stays
/// synchronous.
///
/// Returns the process exit code (0/1/2, matching the flat CLI mode's
/// contract) on success.
#[cfg(feature = "github-review")]
fn run_github_review(args: &GithubReviewArgs) -> Result<i32> {
    let runtime = tokio::runtime::Runtime::new().context("Failed to start async runtime")?;
    runtime.block_on(github::run(args))
}

/// Run the main lint pipeline.
///
/// Returns `Ok(true)` if findings at or above the severity threshold were found,
/// `Ok(false)` if no findings met the threshold, or `Err` on tool errors.
fn run(args: Args) -> Result<bool> {
    // Handle --explain early exit
    if let Some(rule_id) = args.explain {
        explain_rule(&rule_id)?;
        return Ok(false);
    }

    // Handle --explain-config early exit
    if let Some(ref section) = args.explain_config {
        pg_migration_lint::config::explain_config(section)?;
        return Ok(false);
    }

    // Handle --list-rules early exit. Config is only loaded here when
    // --config was actually passed, so the no-config path behaves exactly
    // as it always has (bare `default_enabled()`), and a missing/invalid
    // --config file is a hard error (exit 2) rather than a silent fallback
    // to defaults.
    if let Some(filter) = args.list_rules {
        let config = match &args.config {
            Some(_) => Some(load_config(&args.config)?),
            None => None,
        };
        list_rules(filter, config.as_ref());
        return Ok(false);
    }

    // Load configuration.
    // If --config is explicitly provided and the file doesn't exist, that's a tool error.
    // If using the default path and it doesn't exist, warn and use defaults.
    let config = load_config(&args.config)?;
    let formats = output_formats(args.format.as_deref(), &config)?;
    let fail_on = fail_on_threshold(args.fail_on.as_deref(), &config)?;

    // Handle --validate-config early exit
    if args.validate_config {
        return print_config_validation(&config);
    }

    let report_directory = config.report_directory();
    if formats.contains(&OutputFormat::Sarif) {
        report_directory
            .check(&[SarifReporter::new().filename()])
            .map_err(|error| report_failure(error, "Failed to check the report directory"))?;
    }

    let directories = RunDirectories::from_env();
    let changed_files =
        ChangedFiles::given_on_the_command_line(&parse_changed_files(&args)?, &directories);

    // --- Step 1: Load migration files ---
    let history = load_migrations(&config)?;

    // Selective mode: if the user passed --changed-files or --changed-files-from,
    // we only lint the files they named even if the resulting set is empty.
    // An empty set in selective mode means "lint nothing, but still write the
    // reports asked for" so that CI consumers always find the expected report file.
    let selective_mode = args.changed_files.is_some() || args.changed_files_from.is_some();
    let changed_files_arg = selective_mode.then_some(&changed_files);

    let mut all_findings =
        lint_history_reporting_on_stderr(history, &config, &directories, changed_files_arg)
            .findings;
    normalize_report_paths(&mut all_findings, &config, &directories);

    for format in formats {
        let reporter: Box<dyn Reporter> = match format {
            OutputFormat::Text => Box::new(TextReporter::new(true)),
            OutputFormat::Sarif => Box::new(SarifReporter::new()),
        };

        let written = reporter
            .emit(&all_findings, &report_directory)
            .map_err(|error| {
                report_failure(error, &format!("Failed to write {} report", format.name()))
            })?;
        if let Some(path) = written {
            stderr_line!("{}", report_written_notice(&path));
        }
    }

    stderr_line!("pg-migration-lint: {} finding(s)", all_findings.len());

    Ok(fail_on.is_reached_by(&all_findings))
}

/// The error of a run whose report could not be written. A report
/// directory or file that is refused (outside the project, or reached
/// through a symbolic link) is a configuration error; `while_doing` names
/// what failed for any other cause.
fn report_failure(error: ReportError, while_doing: &str) -> anyhow::Error {
    match error {
        ReportError::Refused(refusal) => anyhow::anyhow!("Configuration error: {refusal}"),
        other => anyhow::Error::new(other).context(while_doing.to_string()),
    }
}

const FOR_THE_FAIL_ON_FLAG: &str = "for --fail-on";

/// The exit code threshold of this run: the one `--fail-on` names, or else
/// `config.cli.fail_on`.
///
/// # Errors
///
/// Returns an error when `--fail-on` names no threshold, or one that was
/// removed. The value in the config is checked by
/// `CliConfig::fail_on_threshold`.
fn fail_on_threshold(fail_on_arg: Option<&str>, config: &Config) -> Result<FailOn> {
    let Some(value) = fail_on_arg else {
        return Ok(config.cli.fail_on_threshold()?);
    };
    FailOn::parse(value).map_err(|unknown| anyhow::anyhow!(unknown.message(FOR_THE_FAIL_ON_FLAG)))
}

const FOR_THE_FORMAT_FLAG: &str = "for --format";

/// The report formats of this run: the one `--format` names, or else
/// `config.output.formats`.
///
/// # Errors
///
/// Returns an error when `--format` names no format, or one that was
/// removed. It takes a single name, so a comma-separated list is an unknown
/// format too, and only its message says where several formats go. The names
/// in the config are checked by `OutputConfig::report_formats`.
fn output_formats(format_arg: Option<&str>, config: &Config) -> Result<Vec<OutputFormat>> {
    let Some(name) = format_arg else {
        return Ok(config.output.report_formats()?);
    };
    match OutputFormat::parse(name) {
        Ok(format) => Ok(vec![format]),
        Err(unknown) if name.contains(',') => bail!(
            "{}. --format takes one format; to write several reports, \
             list them under [output] formats in the config file",
            unknown.message(FOR_THE_FORMAT_FLAG)
        ),
        Err(unknown) => bail!(unknown.message(FOR_THE_FORMAT_FLAG)),
    }
}

/// Runs [`lint_history`] the way every run of the binary does: its warnings
/// go to stderr as they arise, followed by [`LintedFiles::summary`].
///
/// Shared between the flat CLI mode (above) and the `github-review`
/// subcommand ([`github::run`]) so the two lint flows never drift: the only
/// difference between them is which files count as "changed" -- a CLI flag
/// here, the PR's changed-files list there.
///
/// [`LintedFiles::summary`]: pg_migration_lint::pipeline::LintedFiles::summary
fn lint_history_reporting_on_stderr(
    history: MigrationHistory,
    config: &Config,
    directories: &RunDirectories,
    changed_files: Option<&ChangedFiles>,
) -> LintRun {
    let run = lint_history(
        history,
        config,
        directories,
        changed_files,
        &mut |warning| stderr_line!("{warning}"),
    );
    stderr_line!("{}", run.linted_files.summary());
    run
}

/// Rewrites every finding's `file` to the path the reports name it by
/// ([`paths::report_path`]): relative to the working directory, without a
/// leading `./`, and with `config.output.strip_prefix` (if configured)
/// removed.
///
/// This is purely a report-display concern, so it must only run at the
/// point reports are actually written (the flat CLI mode's report-emission
/// step, and `github::run`'s optional SARIF write), never before.
/// `github::run` in particular must call this only after matching findings
/// against its `hunks` map and posting PR comments: both need the path as
/// `lint_history` returned it.
fn normalize_report_paths(findings: &mut [Finding], config: &Config, directories: &RunDirectories) {
    for finding in findings {
        finding.file = paths::report_path(
            &finding.file,
            Some(directories.working_dir()),
            config.output.strip_prefix.as_deref(),
        );
    }
}

/// Load configuration from file.
///
/// If `config_path` is `Some`, the user explicitly passed `--config` and the file
/// must exist (error if not found). If `None`, the default config path is used;
/// a missing default config file is not an error (falls back to defaults with a warning).
fn load_config(config_path: &Option<PathBuf>) -> Result<pg_migration_lint::Config> {
    match config_path {
        Some(path) => {
            // User explicitly provided --config; file must exist.
            if !path.exists() {
                anyhow::bail!("Config file not found: {}", path.display());
            }
            read_config_file(path)
        }
        None => {
            // Using default config path; missing file is OK.
            let default_path = PathBuf::from(DEFAULT_CONFIG_FILE);
            if default_path.exists() {
                read_config_file(&default_path)
            } else {
                stderr_line!(
                    "Warning: Config file {} not found, using defaults",
                    default_path.display()
                );
                Ok(pg_migration_lint::Config::without_file())
            }
        }
    }
}

fn read_config_file(path: &PathBuf) -> Result<pg_migration_lint::Config> {
    let config = pg_migration_lint::Config::from_file(path)
        .with_context(|| format!("Failed to load configuration from {}", path.display()))?;
    for removed in &config.rules.removed {
        stderr_line!("{}", removed.warning());
    }
    Ok(config)
}

fn explain_rule(rule_id: &str) -> Result<()> {
    let parsed = match rule_id.parse::<WrittenRuleId>() {
        Ok(WrittenRuleId::Existing(rule)) => rule,
        Ok(WrittenRuleId::Removed(removed)) => anyhow::bail!("{}", removed.notice()),
        Err(_) => anyhow::bail!("Unknown rule: {}", rule_id),
    };

    stdout_lines!("Rule: {}", parsed);
    stdout_lines!("Severity: {}", parsed.default_severity());
    stdout_lines!("Enabled by default: {}", parsed.default_enabled());
    stdout_lines!("Description: {}", parsed.description());
    stdout_lines!();
    pg_migration_lint::neutralise::terminal::write_to_stdout(parsed.explain());

    Ok(())
}

/// List all rules with their ID, default severity, and
/// enabled/disabled status, narrowed by `filter`.
///
/// When `config` is `None`, the enabled/disabled column shows each rule's
/// bare `default_enabled()`. When `Some`, it shows the effective state after
/// applying that config's `rules.enabled`/`rules.disabled` (see
/// `RulesConfig::is_enabled`), i.e. what would actually run against it.
fn list_rules(filter: RuleListFilter, config: Option<&pg_migration_lint::Config>) {
    for id in RuleId::lint_rules() {
        let enabled = match config {
            Some(cfg) => cfg.rules.is_enabled(id),
            None => id.default_enabled(),
        };
        let included = match filter {
            RuleListFilter::All => true,
            RuleListFilter::Enabled => enabled,
            RuleListFilter::Disabled => !enabled,
        };
        if !included {
            continue;
        }
        stdout_lines!(
            "{:<6}  {:<8}  {:<8}  {}",
            id.as_str(),
            id.default_severity(),
            if enabled { "enabled" } else { "disabled" },
            id.description()
        );
    }
}

fn parse_changed_files(args: &Args) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();

    if let Some(ref file_list) = args.changed_files {
        for path_str in file_list.split(',') {
            let path_str = path_str.trim();
            if !path_str.is_empty() {
                files.push(PathBuf::from(path_str));
            }
        }
    }

    if let Some(ref file_path) = args.changed_files_from {
        let contents =
            std::fs::read_to_string(file_path).context("Failed to read changed-files-from file")?;
        for line in contents.lines() {
            let line = line.trim();
            if !line.is_empty() {
                files.push(PathBuf::from(line));
            }
        }
    }

    Ok(files)
}

/// Load migration files using the strategy configured in `config.migrations.strategy`.
///
/// - `"filename_lexicographic"` (default): Load `.sql` files sorted by filename, digit runs as numbers.
/// - `"liquibase"`: Load the changelogs with the Liquibase bridge JAR.
/// - `"goose"`: Load the up section of each goose `.sql` file, sorted by version.
///
/// # Errors
///
/// Returns an error when loading fails, or when the strategy is none of the
/// above. `Config::from_file` rejects such a value already; this covers a
/// `Config` built in code.
fn load_migrations(config: &Config) -> Result<MigrationHistory> {
    match config.migrations.strategy.as_str() {
        "liquibase" => {
            stderr_line!("pg-migration-lint: using liquibase strategy (bridge JAR)");
            let raw_units = load_liquibase_reading(
                &config.liquibase,
                &config.migrations.paths,
                &project_files_of(config)?,
            )
            .context("Failed to load Liquibase migrations")?;

            let units = raw_units
                .into_iter()
                .map(|r| r.into_migration_unit())
                .collect();

            Ok(MigrationHistory { units })
        }
        "filename_lexicographic" => {
            stderr_line!("pg-migration-lint: using filename_lexicographic strategy");
            let loader = SqlLoader::new(config.migrations.plain_sql_transaction_mode()?)
                .reading(project_files_of(config)?);
            let history = loader
                .load(&config.migrations.paths)
                .context("Failed to load migrations")?;
            Ok(history)
        }
        "goose" => {
            stderr_line!("pg-migration-lint: using goose strategy");
            let loaded = GooseLoader::new()
                .reading(project_files_of(config)?)
                .load_listing_skipped_files(&config.migrations.paths)
                .context("Failed to load migrations")?;
            let working_dir = RunDirectories::from_env();
            for file in &loaded.sql_files_without_a_version {
                let displayed = paths::report_path(
                    file,
                    Some(working_dir.working_dir()),
                    config.output.strip_prefix.as_deref(),
                );
                stderr_line!("{}", goose_cli_failure_warning(&displayed));
            }
            Ok(loaded.history)
        }
        other => anyhow::bail!(unknown_value_message(
            "migrations.strategy",
            other,
            &MIGRATION_STRATEGIES
        )),
    }
}

/// The stderr warning for a `.sql` file in a goose migration directory whose
/// name is no goose migration's. `displayed_file` is the file as the reports
/// write it.
fn goose_cli_failure_warning(displayed_file: &Path) -> String {
    format!(
        "Warning: '{}' is not read: its name does not start with a version number of 1 or \
         more and an underscore, so it is no goose migration. The goose CLI fails while its \
         migration directory holds such a .sql file, and runs no migration.",
        displayed_file.display()
    )
}

/// The files the run may read, or the configuration error that a configured
/// path is not accepted as a directory to read from.
fn project_files_of(config: &Config) -> Result<ProjectFiles> {
    config
        .project_files()
        .map_err(|error| anyhow::anyhow!("Configuration error: {error}"))
}

/// Runs `--validate-config`: prints whether each `migrations.paths` entry
/// exists and, for the Liquibase strategy, whether the bridge JAR is there.
/// The bridge hands each entry to Liquibase as the changelog file, so a
/// directory is an error there. No program is started.
///
/// # Errors
///
/// Returns an error (exit 2) when a migrations path or the bridge JAR is
/// missing.
fn print_config_validation(config: &Config) -> Result<bool> {
    stdout_lines!("pg-migration-lint: configuration validation");
    stdout_lines!("  strategy: {}", config.migrations.strategy);
    let mut errors = Vec::new();

    if config.migrations.paths.is_empty() {
        stdout_lines!("  migrations paths: none configured");
    }
    let needs_changelog_files = config.migrations.strategy == "liquibase";
    for path in &config.migrations.paths {
        if !path.exists() {
            stdout_lines!("  migrations path: NOT found ({})", path.display());
            errors.push(format!("migrations path not found: {}", path.display()));
        } else if needs_changelog_files && path.is_dir() {
            stdout_lines!(
                "  migrations path: NOT a changelog file ({})",
                path.display()
            );
            errors.push(format!(
                "migrations path is a directory, but the liquibase strategy takes each path as a changelog file: {}",
                path.display()
            ));
        } else {
            stdout_lines!("  migrations path: found ({})", path.display());
        }
    }
    if needs_changelog_files {
        check_liquibase_search_paths(config, &mut errors);
    }
    if let Err(error) = config.project_files() {
        stdout_lines!("  configured paths: NOT accepted as directories to read from");
        errors.push(error.to_string());
    }

    if config.migrations.strategy == "liquibase" {
        check_bridge_jar(&config.liquibase, &mut errors);
    } else {
        stdout_lines!(
            "\n  No Liquibase checks needed for strategy \"{}\".",
            config.migrations.strategy
        );
    }

    stdout_lines!();
    if errors.is_empty() {
        stdout_lines!("Validation passed.");
        return Ok(false);
    }

    for err in &errors {
        stderr_lines!("Error: {err}");
    }
    anyhow::bail!(
        "configuration validation failed with {} error(s)",
        errors.len()
    );
}

/// Prints whether each `liquibase.search_paths` entry is a directory, and
/// adds to `errors` each one that is not and each changelog file of
/// `migrations.paths` that none of them contains.
fn check_liquibase_search_paths(config: &Config, errors: &mut Vec<String>) {
    let search_paths = &config.liquibase.search_paths;
    if search_paths.is_empty() {
        return;
    }

    let mut every_root_is_usable = true;
    for root in search_paths {
        match unusable_search_path(root) {
            None => stdout_lines!("  liquibase search path: found ({})", root.display()),
            Some(message) => {
                stdout_lines!("  liquibase search path: NOT usable ({})", root.display());
                errors.push(message);
                every_root_is_usable = false;
            }
        }
    }
    if !every_root_is_usable {
        return;
    }

    for changelog in config.migrations.paths.iter().filter(|path| path.is_file()) {
        if let Err(LoadError::Config { message }) = locate_changelog(changelog, search_paths) {
            stdout_lines!(
                "  migrations path: NOT under a liquibase search path ({})",
                changelog.display()
            );
            errors.push(message);
        }
    }
}

/// Prints whether the bridge JAR is at its path and what set the path, and
/// adds to `errors` a JAR that is not there. `java` is not started: whether
/// it runs the JAR shows on the first lint run.
fn check_bridge_jar(lb: &pg_migration_lint::config::LiquibaseConfig, errors: &mut Vec<String>) {
    let jar_source = lb.bridge_jar_source;

    match lb.bridge_jar_path {
        Some(ref path) if path.exists() => {
            stdout_lines!("  bridge JAR: found ({}; {jar_source})", path.display());
        }
        Some(ref path) => {
            stdout_lines!("  bridge JAR: NOT found ({}; {jar_source})", path.display());
            errors.push(format!(
                "bridge JAR not found: {} ({jar_source}). {}",
                path.display(),
                lb.how_to_get_the_bridge_jar()
            ));
        }
        None => {
            stdout_lines!("  bridge JAR: not configured");
            errors.push(format!(
                "liquibase.bridge_jar_path is not set, and the bridge JAR is the only Liquibase \
                 loader. {HOW_TO_GET_THE_BRIDGE_JAR}"
            ));
        }
    }
}

#[cfg(test)]
mod load_migrations_tests {
    use super::*;

    #[test]
    fn unknown_strategy_in_a_config_built_in_code_is_an_error() {
        let mut config = Config::default();
        config.migrations.strategy = "flyway".to_string();

        let error = load_migrations(&config).expect_err("an unknown strategy should not load");

        assert_eq!(
            error.to_string(),
            "unknown migrations.strategy 'flyway'. Valid values: filename_lexicographic, liquibase, \
             goose"
        );
    }

    #[test]
    fn every_listed_migration_strategy_reaches_a_loader() {
        for strategy in MIGRATION_STRATEGIES {
            let mut config = Config::default();
            config.migrations.strategy = strategy.to_string();
            config.migrations.paths = Vec::new();
            config.liquibase.bridge_jar_path = None;

            if let Err(error) = load_migrations(&config) {
                let unknown_strategy =
                    unknown_value_message("migrations.strategy", strategy, &MIGRATION_STRATEGIES);
                assert!(
                    !format!("{error:#}").contains(&unknown_strategy),
                    "{strategy}: {error:#}"
                );
            }
        }
    }
}

#[cfg(all(test, feature = "github-review"))]
mod flags_written_before_the_subcommand_tests {
    use super::*;

    fn usage_error_of(command_line: &[String]) -> Option<Vec<String>> {
        let command = Args::command();
        let matches = command
            .clone()
            .try_get_matches_from(command_line)
            .unwrap_or_else(|error| panic!("{command_line:?} should parse: {error}"));
        let command_line: Vec<_> = command_line.iter().map(Into::into).collect();
        flags_written_before_the_subcommand(&command, &matches, &command_line)
    }

    fn written_with_a_value_it_accepts(flag: &clap::Arg) -> String {
        let long = flag.get_long().expect("every flag has a long form");
        if !flag.get_action().takes_values() {
            return format!("--{long}");
        }
        let value = flag
            .get_possible_values()
            .first()
            .map_or("x".to_string(), |value| value.get_name().to_string());
        format!("--{long}={value}")
    }

    #[test]
    fn every_flag_of_the_plain_lint_run_is_a_usage_error_before_every_subcommand() {
        let command = Args::command();
        let flags: Vec<_> = command
            .get_arguments()
            .filter(|flag| !matches!(flag.get_id().as_str(), "help" | "version"))
            .collect();
        assert!(flags.len() >= 9, "{flags:?}");

        for subcommand in command.get_subcommands() {
            for flag in &flags {
                let command_line = [
                    "pg-migration-lint".to_string(),
                    written_with_a_value_it_accepts(flag),
                    subcommand.get_name().to_string(),
                ];
                let usage_error = usage_error_of(&command_line)
                    .unwrap_or_else(|| panic!("{command_line:?} is not a usage error"));
                let long = flag.get_long().expect("every flag has a long form");
                assert_eq!(usage_error.len(), 1, "{command_line:?}: {usage_error:?}");
                assert!(
                    usage_error[0].starts_with(&format!("error: '--{long}' ")),
                    "{command_line:?}: {usage_error:?}"
                );
            }
        }
    }

    fn flags_named_for(command_line: &[&str]) -> Vec<String> {
        let command_line: Vec<String> = command_line.iter().map(|&a| a.into()).collect();
        usage_error_of(&command_line)
            .unwrap_or_else(|| panic!("{command_line:?} is not a usage error"))
            .iter()
            .map(|line| {
                let flag = line.split('\'').nth(1);
                flag.unwrap_or_else(|| panic!("no quoted flag in: {line}"))
                    .to_string()
            })
            .collect()
    }

    #[rstest::rstest]
    #[case::short_before_and_long_after(&["-c", "x", "github-review", "--config", "y"], &["-c"])]
    #[case::long_before_and_short_after(&["--config", "x", "github-review", "-c", "y"], &["--config"])]
    #[case::short_with_its_value_attached(&["-cx", "github-review"], &["-c"])]
    #[case::short_with_an_equals_sign(&["-c=x", "github-review"], &["-c"])]
    #[case::the_subcommands_name_as_a_value_before_the_long_form(
        &["--explain", "github-review", "--config", "ci.toml", "github-review"],
        &["--explain", "--config"]
    )]
    #[case::the_long_form_as_an_attached_value_before_the_short_form(
        &["--changed-files=--config", "-c", "x", "github-review"],
        &["--changed-files", "-c"]
    )]
    #[case::in_the_order_written_not_the_order_declared(
        &["--validate-config", "--list-rules", "--fail-on", "none", "--explain-config", "-c", "x", "github-review"],
        &["--validate-config", "--list-rules", "--fail-on", "--explain-config", "-c"]
    )]
    fn each_flag_before_the_subcommand_is_named_once_as_written_in_the_order_written(
        #[case] arguments: &[&str],
        #[case] flags_named: &[&str],
    ) {
        assert_eq!(
            flags_named_for(&[&["pg-migration-lint"], arguments].concat()),
            flags_named
        );
    }

    #[test]
    fn a_command_line_without_a_subcommand_or_with_flags_only_after_it_is_no_usage_error() {
        for command_line in [
            vec!["pg-migration-lint", "--config", "x", "--fail-on", "none"],
            vec!["pg-migration-lint", "github-review"],
            vec![
                "pg-migration-lint",
                "github-review",
                "-c",
                "x",
                "--fail-on",
                "none",
            ],
        ] {
            let command_line: Vec<String> = command_line.into_iter().map(Into::into).collect();
            assert_eq!(usage_error_of(&command_line), None, "{command_line:?}");
        }
    }
}

#[cfg(test)]
mod parse_changed_files_tests {
    use super::*;
    use rstest::rstest;

    fn paths(expected: &[&str]) -> Vec<PathBuf> {
        expected.iter().map(PathBuf::from).collect()
    }

    fn entries_of_the_comma_list(list: &str) -> Vec<PathBuf> {
        let args = Args::try_parse_from(["pg-migration-lint", "--changed-files", list])
            .expect("the arguments should parse");
        parse_changed_files(&args).expect("the list should parse")
    }

    fn entries_of_the_list_file(contents: &str) -> Vec<PathBuf> {
        let dir = tempfile::tempdir().expect("tempdir");
        let list = dir.path().join("changed.txt");
        std::fs::write(&list, contents).expect("write list");
        let args = Args::try_parse_from([
            "pg-migration-lint".as_ref(),
            "--changed-files-from".as_ref(),
            list.as_os_str(),
        ])
        .expect("the arguments should parse");
        parse_changed_files(&args).expect("the list should parse")
    }

    #[rstest]
    #[case::no_whitespace("db/a.sql,db/b.sql", &["db/a.sql", "db/b.sql"])]
    #[case::a_space_after_each_comma("db/a.sql, db/b.sql, db/c.sql", &["db/a.sql", "db/b.sql", "db/c.sql"])]
    #[case::a_space_before_each_comma("db/a.sql ,db/b.sql", &["db/a.sql", "db/b.sql"])]
    #[case::a_line_break_after_each_comma("db/a.sql,\n  db/b.sql\n", &["db/a.sql", "db/b.sql"])]
    #[case::a_carriage_return_and_line_break_at_the_end("db/a.sql,db/b.sql\r\n", &["db/a.sql", "db/b.sql"])]
    #[case::a_tab_after_each_comma("db/a.sql,\tdb/b.sql", &["db/a.sql", "db/b.sql"])]
    #[case::a_comma_at_the_end("db/a.sql,db/b.sql,", &["db/a.sql", "db/b.sql"])]
    #[case::a_space_inside_a_path("db/my migrations/a.sql, db/b.sql", &["db/my migrations/a.sql", "db/b.sql"])]
    #[case::only_whitespace_and_commas(" , ,\n", &[])]
    fn the_comma_list_gives_its_entries_without_the_whitespace_around_them_and_no_empty_entry(
        #[case] list: &str,
        #[case] expected: &[&str],
    ) {
        assert_eq!(entries_of_the_comma_list(list), paths(expected));
    }

    #[rstest]
    #[case::a_line_break_after_each_path("db/a.sql\ndb/b.sql\n", &["db/a.sql", "db/b.sql"])]
    #[case::carriage_return_and_line_break_line_ends("db/a.sql\r\ndb/b.sql\r\n", &["db/a.sql", "db/b.sql"])]
    #[case::a_tab_at_the_end_of_a_line("db/a.sql\t\ndb/b.sql\n", &["db/a.sql", "db/b.sql"])]
    #[case::spaces_at_the_start_of_a_line("  db/a.sql\n  db/b.sql\n", &["db/a.sql", "db/b.sql"])]
    #[case::spaces_before_a_carriage_return("db/a.sql \r\ndb/b.sql \r\n", &["db/a.sql", "db/b.sql"])]
    #[case::a_line_of_only_spaces_and_tabs("db/a.sql\n \t \ndb/b.sql\n", &["db/a.sql", "db/b.sql"])]
    #[case::a_space_inside_a_path("db/my migrations/a.sql\n", &["db/my migrations/a.sql"])]
    #[case::a_comma_inside_a_file_name("db/a,b.sql\n", &["db/a,b.sql"])]
    #[case::only_blank_lines("\n\r\n  \n", &[])]
    fn the_list_file_gives_one_entry_per_line_that_is_not_blank_without_the_whitespace_around_it(
        #[case] contents: &str,
        #[case] expected: &[&str],
    ) {
        assert_eq!(entries_of_the_list_file(contents), paths(expected));
    }
}

#[cfg(test)]
mod suppression_before_dedup_tests {
    use super::*;
    use pg_migration_lint::Severity;

    const PARTITIONED_PARENTS_SQL: &str = "\
CREATE TABLE measurements (id bigint NOT NULL) PARTITION BY RANGE (id);
CREATE TABLE readings (id bigint NOT NULL) PARTITION BY RANGE (id);
";

    const MEASUREMENTS_LOCKED_ALONE_THEN_WITH_READINGS_SQL: &str = "\
CREATE TABLE measurements_2025 PARTITION OF measurements FOR VALUES FROM (0) TO (10);
COMMIT;
BEGIN;
CREATE TABLE measurements_2026 PARTITION OF measurements FOR VALUES FROM (10) TO (20);
CREATE TABLE readings_2025 PARTITION OF readings FOR VALUES FROM (0) TO (10);
COMMIT;
";

    const SHARED_TRANSACTION_LOCK_ON_MEASUREMENTS_SUPPRESSED_SQL: &str = "\
CREATE TABLE measurements_2025 PARTITION OF measurements FOR VALUES FROM (0) TO (10);
COMMIT;
BEGIN;
-- pgm-lint:suppress PGM024
CREATE TABLE measurements_2026 PARTITION OF measurements FOR VALUES FROM (10) TO (20);
CREATE TABLE readings_2025 PARTITION OF readings FOR VALUES FROM (0) TO (10);
COMMIT;
";

    fn partition_parent_lock_findings(changed_migration_sql: &str) -> Vec<(usize, Severity)> {
        let migrations = tempfile::tempdir().expect("tempdir");
        let changed_file = migrations.path().join("V002__add_partitions.sql");
        std::fs::write(
            migrations.path().join("V001__init.sql"),
            PARTITIONED_PARENTS_SQL,
        )
        .expect("baseline migration should be writable");
        std::fs::write(&changed_file, changed_migration_sql)
            .expect("changed migration should be writable");

        let mut config = Config::default();
        config.migrations.paths = vec![migrations.path().to_path_buf()];
        let history = load_migrations(&config).expect("migrations should load");

        let directories = RunDirectories::from_env();
        let changed_files = ChangedFiles::given_on_the_command_line(&[changed_file], &directories);

        lint_history_reporting_on_stderr(history, &config, &directories, Some(&changed_files))
            .findings
            .iter()
            .filter(|finding| finding.rule_id == RuleId::Pgm024)
            .map(|finding| (finding.start_line, finding.severity))
            .collect()
    }

    #[test]
    fn each_parent_is_reported_at_critical_in_the_transaction_that_locks_both() {
        assert_eq!(
            partition_parent_lock_findings(MEASUREMENTS_LOCKED_ALONE_THEN_WITH_READINGS_SQL),
            [(4, Severity::Critical), (5, Severity::Critical)]
        );
    }

    #[test]
    fn suppressing_a_parents_critical_statement_reports_its_earlier_major_finding() {
        assert_eq!(
            partition_parent_lock_findings(SHARED_TRANSACTION_LOCK_ON_MEASUREMENTS_SUPPRESSED_SQL),
            [(1, Severity::Major), (6, Severity::Critical)]
        );
    }
}

/// Regression coverage for the strip_prefix/hunk-routing bug caught in
/// Task 4's review: `lint_history` must never apply
/// `config.output.strip_prefix` itself, because `github::run` needs the
/// same raw, GitHub-comparable path every finding started with to look it
/// up in Task 3's `hunks` map (keyed by GitHub's own repo-root-relative
/// `filename`s, never stripped). Stripping only happens afterward, at each
/// caller's report-writing site (see [`normalize_report_paths`]).
#[cfg(all(test, feature = "github-review"))]
mod strip_prefix_hunk_routing_tests {
    use super::*;
    use crate::github::files::LineRange;
    use crate::github::filter;
    use pg_migration_lint::input::{MigrationUnit, TransactionMode};
    use pg_migration_lint::parser::{
        ColumnDef, CreateTable, QualifiedName, TablePersistence, TypeName,
    };
    use pg_migration_lint::{IrNode, Located};
    use std::collections::HashMap;
    use std::path::Path;

    /// Builds a single-unit `MigrationHistory` at `source_file` containing
    /// one brand-new `CREATE TABLE` with a `timestamp` column -- reliably
    /// fires PGM101 ("timestamp without time zone") regardless of catalog
    /// history, since the check runs directly against the statement's own
    /// columns (see `column_type_check::check_column_types`), not against
    /// pre-existing catalog state.
    fn history_with_a_finding(source_file: &str) -> MigrationHistory {
        let create_table = CreateTable {
            name: QualifiedName::unqualified("events"),
            columns: vec![ColumnDef {
                name: "created_at".to_string(),
                type_name: TypeName::simple("timestamp"),
                nullable: true,
                default_expr: None,
                is_inline_pk: false,
                is_serial: false,
                generated: None,
            }],
            constraints: vec![],
            persistence: TablePersistence::Permanent,
            if_not_exists: false,
            partition_by: None,
            partition_of: None,
            is_hypertable: false,
        };

        let statement = Located {
            node: IrNode::CreateTable(create_table),
            span: pg_migration_lint::parser::SourceSpan::at(1, 1),
        };

        MigrationHistory {
            units: vec![MigrationUnit {
                id: "001-create-events".to_string(),
                statements: vec![statement],
                source_file: PathBuf::from(source_file),
                source_line_offset: 1,
                changelog_file: None,
                transaction_mode: TransactionMode::OneTransactionPerFile,
                transaction_opt_out: pg_migration_lint::input::TransactionOptOut::ConfigSetting,
            }],
        }
    }

    #[test]
    fn strip_prefix_configured_does_not_break_hunk_routing() {
        let history = history_with_a_finding("impl/migrations/001-create-events.sql");
        let mut config = Config::default();
        config.output.strip_prefix = Some("impl/".to_string());

        let mut all_findings =
            lint_history_reporting_on_stderr(history, &config, &RunDirectories::from_env(), None)
                .findings;
        assert!(!all_findings.is_empty());
        assert!(all_findings.iter().any(|f| f.rule_id == RuleId::Pgm101));

        let mut hunks = HashMap::new();
        hunks.insert(
            PathBuf::from("impl/migrations/001-create-events.sql"),
            vec![LineRange { start: 1, end: 1 }],
        );

        let paths = filter::PathNormalizer::new(Path::new("/workspace"), Path::new("/workspace"));
        let (inline, summary) = filter::split_findings(&all_findings, &hunks, &paths);

        assert_eq!(
            inline.len(),
            all_findings.len(),
            "every finding on this single-line statement must route inline \
             against the raw path, not fall through to OutsideDiff"
        );
        assert!(summary.is_empty());
        assert!(
            inline
                .iter()
                .any(|entry| entry.finding.rule_id == RuleId::Pgm101),
            "the PGM101 finding specifically must be among the inline entries"
        );

        normalize_report_paths(&mut all_findings, &config, &RunDirectories::from_env());
        assert!(
            all_findings
                .iter()
                .all(|f| f.file == Path::new("migrations/001-create-events.sql")),
            "normalize_report_paths should still strip for report-writing purposes: {all_findings:?}"
        );
    }
}

/// Regression coverage for a path-shape mismatch: `github::filter::split_findings`
/// looks findings up in a hunk map keyed by GitHub's own repo-root-relative
/// filenames, but a `Finding`'s own path is whatever `Config::from_file`'s
/// path resolution produced -- `./`-prefixed for the default bare-filename
/// config lookup, absolute for an absolute `--config`. Neither shape can
/// ever be `Eq` to a plain GitHub path, so before `PathNormalizer` existed
/// every finding silently routed to `OutsideDiff` for the single most
/// common real-world setup (a config file at the repository root,
/// `config-path` omitted).
///
/// These tests deliberately run the *real* config-loading path
/// (`load_config` -> `Config::from_file` -> `Config::resolve_paths`) against
/// an on-disk config file and real migration SQL, rather than hand-building
/// a `MigrationHistory` -- hand-built histories are exactly why the bug went
/// undetected.
#[cfg(all(test, feature = "github-review"))]
mod config_path_hunk_routing_tests {
    use super::*;
    use crate::github::files::LineRange;
    use crate::github::filter::{self, PathNormalizer};
    use std::collections::HashMap;
    use std::path::Path;
    use std::sync::{Mutex, MutexGuard};

    /// A config whose `migrations.paths` is a plain relative directory --
    /// the shape every consumer's config has, and the one
    /// `Config::resolve_paths` rewrites.
    const CONFIG_TOML: &str = "[migrations]\npaths = [\"subdir\"]\n";

    /// Reliably produces findings (PGM101 for `timestamp` without time
    /// zone, PGM502 for the missing primary key) without depending on any
    /// catalog history.
    const MIGRATION_SQL: &str =
        "CREATE TABLE events (\n    id integer,\n    created_at timestamp\n);\n";

    /// The path GitHub's Files API would report for the migration below:
    /// repository-root-relative, forward slashes, no `./` prefix.
    const GITHUB_FILENAME: &str = "subdir/001-create-events.sql";

    /// Serializes the tests that have to point the process's working
    /// directory at a fixture repository. Cargo runs a binary's tests in
    /// parallel threads of one process, so the current directory is shared
    /// mutable state; every test that touches it takes this lock.
    static WORKING_DIRECTORY_LOCK: Mutex<()> = Mutex::new(());

    /// Sets the process's working directory for the duration of a test and
    /// restores it on drop, holding [`WORKING_DIRECTORY_LOCK`] throughout.
    struct WorkingDirectoryGuard {
        previous: PathBuf,
        _lock: MutexGuard<'static, ()>,
    }

    impl WorkingDirectoryGuard {
        fn enter(dir: &Path) -> Self {
            let lock = WORKING_DIRECTORY_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let previous = std::env::current_dir().expect("a readable current directory");
            std::env::set_current_dir(dir).expect("fixture directory should be enterable");

            Self {
                previous,
                _lock: lock,
            }
        }
    }

    impl Drop for WorkingDirectoryGuard {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.previous);
        }
    }

    /// Writes a minimal but *real* consumer repository into `root`: a
    /// config file at its root plus one migration in the subdirectory that
    /// config points at.
    fn write_fixture_repo(root: &Path) {
        std::fs::write(root.join(DEFAULT_CONFIG_FILE), CONFIG_TOML)
            .expect("config file should be writable");
        std::fs::create_dir_all(root.join("subdir")).expect("subdir should be creatable");
        std::fs::write(root.join(GITHUB_FILENAME), MIGRATION_SQL)
            .expect("migration file should be writable");
    }

    /// The hunk map exactly as `github::files` builds it from GitHub's
    /// response: keyed by the API's own `filename`, covering the whole
    /// migration.
    fn hunks_as_github_returns_them() -> HashMap<PathBuf, Vec<LineRange>> {
        let mut hunks = HashMap::new();
        hunks.insert(
            PathBuf::from(GITHUB_FILENAME),
            vec![LineRange { start: 1, end: 4 }],
        );
        hunks
    }

    #[test]
    fn default_config_lookup_findings_route_inline_against_github_paths() {
        let repo = tempfile::tempdir().expect("tempdir");
        write_fixture_repo(repo.path());
        let _cwd = WorkingDirectoryGuard::enter(repo.path());

        let config = load_config(&None).expect("config should load");
        let history = load_migrations(&config).expect("migrations should load");
        let findings =
            lint_history_reporting_on_stderr(history, &config, &RunDirectories::from_env(), None)
                .findings;

        assert!(
            !findings.is_empty(),
            "the fixture migration should produce findings"
        );
        assert!(
            findings
                .iter()
                .all(|f| f.file.starts_with(".") && f.file != Path::new(".")),
            "precondition: the default config lookup really does produce \
             './'-prefixed finding paths: {:?}",
            findings.iter().map(|f| &f.file).collect::<Vec<_>>()
        );

        let paths = PathNormalizer::new(repo.path(), repo.path());
        let (inline, summary) =
            filter::split_findings(&findings, &hunks_as_github_returns_them(), &paths);

        assert_eq!(
            inline.len(),
            findings.len(),
            "every finding must route inline; summary buckets: {:?}",
            summary.iter().map(|s| s.reason).collect::<Vec<_>>()
        );
        assert!(
            inline.iter().all(|entry| entry.path == GITHUB_FILENAME),
            "each inline comment must be posted against GitHub's own spelling of the path"
        );
    }

    #[test]
    fn absolute_config_path_findings_route_inline_against_github_paths() {
        let repo = tempfile::tempdir().expect("tempdir");
        write_fixture_repo(repo.path());

        let config_path = repo.path().join(DEFAULT_CONFIG_FILE);
        let config = load_config(&Some(config_path)).expect("config should load");
        let history = load_migrations(&config).expect("migrations should load");
        let findings =
            lint_history_reporting_on_stderr(history, &config, &RunDirectories::from_env(), None)
                .findings;

        assert!(!findings.is_empty());
        assert!(
            findings.iter().all(|f| f.file.is_absolute()),
            "precondition: an absolute --config really does produce absolute \
             finding paths: {:?}",
            findings.iter().map(|f| &f.file).collect::<Vec<_>>()
        );

        let paths = PathNormalizer::new(repo.path(), repo.path());
        let (inline, summary) =
            filter::split_findings(&findings, &hunks_as_github_returns_them(), &paths);

        assert_eq!(
            inline.len(),
            findings.len(),
            "every finding must route inline; summary buckets: {:?}",
            summary.iter().map(|s| s.reason).collect::<Vec<_>>()
        );
        assert!(inline.iter().all(|entry| entry.path == GITHUB_FILENAME));
    }

    #[test]
    fn non_default_working_directory_findings_route_inline_against_github_paths() {
        let repo = tempfile::tempdir().expect("tempdir");
        let project = repo.path().join("backend");
        std::fs::create_dir_all(&project).expect("project dir should be creatable");
        write_fixture_repo(&project);
        let _cwd = WorkingDirectoryGuard::enter(&project);

        let config = load_config(&None).expect("config should load");
        let history = load_migrations(&config).expect("migrations should load");
        let findings =
            lint_history_reporting_on_stderr(history, &config, &RunDirectories::from_env(), None)
                .findings;

        assert!(!findings.is_empty());

        let mut hunks = HashMap::new();
        hunks.insert(
            PathBuf::from(format!("backend/{GITHUB_FILENAME}")),
            vec![LineRange { start: 1, end: 4 }],
        );

        let paths = PathNormalizer::new(repo.path(), &project);
        let (inline, summary) = filter::split_findings(&findings, &hunks, &paths);

        assert_eq!(
            inline.len(),
            findings.len(),
            "every finding must route inline; summary buckets: {:?}",
            summary.iter().map(|s| s.reason).collect::<Vec<_>>()
        );
        assert!(
            inline
                .iter()
                .all(|entry| entry.path == format!("backend/{GITHUB_FILENAME}"))
        );
    }

    /// `github-review` gets GitHub's repository-root-relative file names,
    /// while a `working-directory` below the root combined with the default
    /// bare-filename config lookup makes `unit.source_file` come out
    /// `./`-prefixed and relative to that directory.
    #[test]
    fn a_pull_request_path_names_the_dot_slash_prefixed_migration_of_a_working_directory_below_the_root()
     {
        let repo = tempfile::tempdir().expect("tempdir");
        let project = repo.path().join("backend");
        std::fs::create_dir_all(&project).expect("project dir should be creatable");
        write_fixture_repo(&project);
        let _cwd = WorkingDirectoryGuard::enter(&project);

        let config = load_config(&None).expect("config should load");
        let history = load_migrations(&config).expect("migrations should load");

        assert!(
            history
                .units
                .iter()
                .all(|u| u.source_file.starts_with(".") && u.source_file != Path::new(".")),
            "precondition: the default config lookup really does produce \
             './'-prefixed unit.source_file values: {:?}",
            history
                .units
                .iter()
                .map(|u| &u.source_file)
                .collect::<Vec<_>>()
        );

        let directories = RunDirectories::new(&project, Some(repo.path()));
        let changed_files = ChangedFiles::of_pull_request(
            &[PathBuf::from(format!("backend/{GITHUB_FILENAME}"))],
            &directories,
        );

        let findings =
            lint_history_reporting_on_stderr(history, &config, &directories, Some(&changed_files))
                .findings;

        assert!(
            !findings.is_empty(),
            "the fixture migration is in the changed-files list and should \
             produce findings; got zero, meaning is_changed matching failed"
        );
        assert!(findings.iter().any(|f| f.rule_id == RuleId::Pgm101));
    }
}
