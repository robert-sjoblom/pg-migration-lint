//! pg-migration-lint CLI
//!
//! Entry point for the command-line tool.
//!
//! Exit codes:
//! - 0: No findings at or above the configured severity threshold
//! - 1: One or more findings at or above the threshold
//! - 2: Tool error (config error, missing files, I/O error, etc.)
//!
//! A SQL statement that cannot be parsed is not a tool error: the file that
//! contains it is skipped without a warning, neither linted nor replayed
//! (<https://github.com/robert-sjoblom/pg-migration-lint/issues/352>).

use anyhow::{Context, Result, bail};
use clap::Parser;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

mod changed_files;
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
mod paths;

use changed_files::UnmatchedChangedFile;
use pg_migration_lint::config::{
    FailOn, MIGRATION_STRATEGIES, OutputFormat, unknown_value_message,
};
use pg_migration_lint::input::LoadError;
use pg_migration_lint::input::MigrationHistory;
use pg_migration_lint::input::MigrationUnit;
use pg_migration_lint::input::liquibase_bridge::load_liquibase_reading;
use pg_migration_lint::input::liquibase_search_paths::{
    locate_changelog, unusable_by_update_sql, unusable_search_path,
};
use pg_migration_lint::input::project_files::{ProjectFiles, ReadError};
use pg_migration_lint::input::sql::SqlLoader;
use pg_migration_lint::normalize;
use pg_migration_lint::output::{Reporter, SarifReporter, TextReporter, report_written_notice};
use pg_migration_lint::rules::{Rule, RuleId, WrittenRuleId};
use pg_migration_lint::rules::{dedup_findings, group_repeated_findings};
use pg_migration_lint::suppress::{SuppressionScope, parse_suppressions_of_file};
use pg_migration_lint::{Config, Finding, LintPipeline};

/// Default config file name used when --config is not explicitly provided.
const DEFAULT_CONFIG_FILE: &str = "pg-migration-lint.toml";

#[derive(Parser, Debug)]
#[command(name = "pg-migration-lint")]
#[command(about = "Static analyzer for PostgreSQL migration files", long_about = None, version)]
struct Args {
    /// Path to configuration file
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Comma-separated list of changed files to lint
    #[arg(long)]
    changed_files: Option<String>,

    /// Path to file containing changed file paths (one per line)
    #[arg(long)]
    changed_files_from: Option<PathBuf>,

    /// Explain a specific rule (e.g., --explain PGM001). Rule IDs are not case-sensitive
    #[arg(long)]
    explain: Option<String>,

    /// Override output format with one of sarif, text (in any letter case).
    /// Takes one format; list several under [output] formats in the config
    /// file
    #[arg(long)]
    format: Option<String>,

    /// Show configuration reference. Optionally specify a section name.
    #[arg(long, num_args = 0..=1, default_missing_value = "all")]
    explain_config: Option<String>,

    /// List all rules with severity and enabled-by-default status.
    /// Optionally filter to "enabled" or "disabled" only.
    #[arg(long, value_enum, num_args = 0..=1, default_missing_value = "all")]
    list_rules: Option<RuleListFilter>,

    /// Override exit code threshold (critical, major, minor, info, none)
    #[arg(long)]
    fail_on: Option<String>,

    /// Validate configuration and check that the migration paths and, for the
    /// Liquibase strategy, its tools exist, then exit
    #[arg(long)]
    validate_config: bool,

    /// Subcommand to run instead of the default lint flow. Absent entirely
    /// preserves every existing flat-flag invocation unchanged.
    #[cfg(feature = "github-review")]
    #[command(subcommand)]
    command: Option<Commands>,
}

/// Filter for `--list-rules`.
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum RuleListFilter {
    /// Every rule.
    All,
    /// Only rules whose `default_enabled()` is `true`.
    Enabled,
    /// Only rules whose `default_enabled()` is `false`.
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
/// variable when omitted -- see [`ResolvedGithubReviewArgs::resolve`] for
/// the exact fallback chain.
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

    /// Path to configuration file. Identical semantics to the flat CLI
    /// mode's `--config` (see `load_config`): reused, not reimplemented.
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Override exit code threshold (critical, major, minor, info, none).
    /// Identical semantics to the flat CLI mode's `--fail-on`.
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
    let args = Args::parse();

    #[cfg(feature = "github-review")]
    if let Some(Commands::GithubReview(gh_args)) = &args.command {
        let exit_code = match run_github_review(gh_args) {
            Ok(code) => code,
            Err(err) => {
                eprintln!("Error: {}", format!("{err:#}").trim_end());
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
            eprintln!("Error: {}", format!("{err:#}").trim_end());
            std::process::exit(2);
        }
    }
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

    // Parse changed files
    let changed_files = parse_changed_files(&args)?;

    // --- Step 1: Load migration files ---
    let history = load_migrations(&config)?;

    // Selective mode: if the user passed --changed-files or --changed-files-from,
    // we only lint the files they named even if the resulting set is empty.
    // An empty set in selective mode means "lint nothing, but still write the
    // reports asked for" so that CI consumers always find the expected report file.
    let selective_mode = args.changed_files.is_some() || args.changed_files_from.is_some();
    let changed_files_arg: Option<&[PathBuf]> = if selective_mode {
        Some(&changed_files)
    } else {
        None
    };

    let mut all_findings = lint_history(history, &config, changed_files_arg);
    normalize_report_paths(&mut all_findings, &config);

    for format in formats {
        let reporter: Box<dyn Reporter> = match format {
            OutputFormat::Text => Box::new(TextReporter::new(true)),
            OutputFormat::Sarif => Box::new(SarifReporter::new()),
        };

        let written = reporter
            .emit(&all_findings, &config.output.dir)
            .context(format!("Failed to write {} report", format.name()))?;
        if let Some(path) = written {
            eprintln!("{}", report_written_notice(&path));
        }
    }

    eprintln!("pg-migration-lint: {} finding(s)", all_findings.len());

    Ok(fail_on.is_reached_by(&all_findings))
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

/// Drives the single-pass replay+lint loop over `history`'s units: resolves
/// their names against the default schema, replays every unit into the
/// catalog, lints only units in `changed_files` (or every unit when
/// `changed_files` is `None`), applies suppression comments and per-unit
/// dedup, groups repeated findings per file (`config.output.group_threshold`,
/// see [`group_repeated_findings`]), and warns about single-file changelogs
/// that look suspiciously large. Prints [`LintedFiles::summary`] to stderr.
///
/// A down migration file has no unit in `history`, as the loader leaves it
/// out, so one named in `changed_files` matches nothing and is not linted.
/// A changed file that matches no unit and plausibly is a migration gets a
/// warning on stderr ([`changed_files::unmatched_changed_file`]).
///
/// Deliberately does **not** apply `config.output.strip_prefix` -- every
/// returned finding's `file` is the same raw path `unit.source_file` had.
/// See [`normalize_report_paths`] for why that step lives at each caller's
/// report-writing site instead of here.
///
/// Shared between the flat CLI mode (above) and the `github-review`
/// subcommand ([`github::run`]) so the two lint flows never drift: the only
/// difference between them is which files count as "changed" -- a CLI flag
/// here, the PR's changed-files list there.
fn lint_history(
    history: MigrationHistory,
    config: &Config,
    changed_files: Option<&[PathBuf]>,
) -> Vec<Finding> {
    lint_history_listing_unmatched_files(history, config, changed_files).0
}

/// [`lint_history`], which also returns the changed files it warned about on
/// stderr because they matched no migration, in the order of `changed_files`,
/// for a caller that reports them elsewhere too (`github-review` annotates
/// them).
fn lint_history_listing_unmatched_files(
    history: MigrationHistory,
    config: &Config,
    changed_files: Option<&[PathBuf]>,
) -> (Vec<Finding>, Vec<UnmatchedChangedFile>) {
    let run = lint_history_counting_files(history, config, changed_files);
    eprintln!("{}", run.linted_files.summary());
    (run.findings, run.unmatched_changed_files)
}

/// What [`lint_history_counting_files`] returns.
struct LintRun {
    findings: Vec<Finding>,
    /// How many of the loaded migration files were linted.
    linted_files: LintedFiles,
    /// The changed files that were warned about on stderr.
    unmatched_changed_files: Vec<UnmatchedChangedFile>,
}

/// [`lint_history`] without its summary line.
fn lint_history_counting_files(
    history: MigrationHistory,
    config: &Config,
    changed_files: Option<&[PathBuf]>,
) -> LintRun {
    let units = normalize::resolve_units(history.units, &config.migrations.default_schema);

    // Build changed files set for O(1) lookup. Canonicalize paths where
    // possible for reliable matching, and strip any leading `./` -- a
    // canonicalization failure (the common case for `github-review`, whose
    // changed-files list is repo-root-relative while the process's CWD may
    // be a `working-directory`-selected subdirectory) leaves the raw path
    // in place, and a raw path can itself be `./`-prefixed. Without this,
    // `Path`'s `Eq`/`ends_with` (both used below) treat that leading `./`
    // as a real, significant component and silently refuse to match an
    // otherwise-identical path -- see `paths::without_curdir_components`.
    let comparable_changed_file = |p: &PathBuf| {
        paths::without_curdir_components(&std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()))
    };
    let changed_files_set: HashSet<PathBuf> = changed_files
        .unwrap_or(&[])
        .iter()
        .map(comparable_changed_file)
        .collect();
    let mut matched_changed_files: HashSet<&PathBuf> = HashSet::new();

    let lint_all = changed_files.is_none();
    let working_dir = std::env::current_dir().ok();
    let project_files = config.project_files().unwrap_or_else(|error| {
        eprintln!("Warning: {error}; no suppression comment is read");
        ProjectFiles::none()
    });

    let mut pipeline = LintPipeline::new();

    // Build active rules list, applying the same disabled/enabled/
    // `default_enabled()` precedence `--list-rules --config` reports.
    let active_rules: Vec<RuleId> = RuleId::lint_rules()
        .filter(|r| config.rules.is_enabled(*r))
        .collect();

    let mut all_findings: Vec<Finding> = Vec::new();
    let mut changed_units_per_file: HashMap<PathBuf, usize> = HashMap::new();
    let migration_files: HashSet<&PathBuf> = units.iter().map(|unit| &unit.source_file).collect();

    // Normalize both the canonicalized and raw forms of a unit's file the
    // same way `changed_files_set` was built above -- a leading `./` (e.g.
    // from the default bare-filename config lookup) must never be the reason
    // a real match is missed, in either the exact-match or suffix-match
    // branches.
    //
    // A unit whose SQL is in a file of its own (a Liquibase `sqlFile`) is
    // changed when that file is, and when the changelog that names it is: a
    // new changeset may run a file that was there before.
    let changed_files_matching = |unit: &MigrationUnit| -> Vec<&PathBuf> {
        std::iter::once(&unit.source_file)
            .chain(&unit.changelog_file)
            .flat_map(|file_of_unit| {
                let canonical = paths::without_curdir_components(
                    &std::fs::canonicalize(file_of_unit).unwrap_or_else(|_| file_of_unit.clone()),
                );
                let raw = paths::without_curdir_components(file_of_unit);
                changed_files_set.iter().filter(move |cf| {
                    **cf == canonical
                        || **cf == raw
                        // Only allow suffix matching when the shorter path includes a directory
                        // component, to prevent bare filenames from matching across directories.
                        || (cf.ends_with(&raw) && raw.components().count() > 1)
                        || (raw.ends_with(cf) && cf.components().count() > 1)
                })
            })
            .collect()
    };
    let units_in_a_changed_file: Vec<bool> = units
        .iter()
        .map(|unit| {
            lint_all || {
                let matching_changed_files = changed_files_matching(unit);
                let is_changed = !matching_changed_files.is_empty();
                matched_changed_files.extend(matching_changed_files);
                is_changed
            }
        })
        .collect();
    let changed_units = changed_with_the_rest_of_their_changeset(&units, &units_in_a_changed_file);

    for (index, unit) in units.iter().enumerate() {
        let is_changed = changed_units[index];

        if is_changed {
            *changed_units_per_file
                .entry(unit.source_file.clone())
                .or_insert(0) += 1;

            let mut unit_findings = pipeline.lint(unit, &units[index + 1..], &active_rules);

            // Parse suppressions from source file and filter findings.
            // Read the raw SQL source for suppression comments.
            let source = match project_files.read_to_string(&unit.source_file) {
                Ok(s) => s,
                Err(ReadError::Io(e)) => {
                    eprintln!(
                        "Warning: could not read '{}' for suppression comments: {}",
                        unit.source_file.display(),
                        e
                    );
                    String::new()
                }
                Err(refusal @ ReadError::Refused { .. }) => {
                    eprintln!("Warning: {refusal}; its suppression comments are not applied");
                    String::new()
                }
            };
            let suppressions = parse_suppressions_of_file(&source, &unit.source_file);

            let suppression_scope = SuppressionScope::of_unit(&source, unit.source_line_offset);
            unit_findings.retain(|f| {
                !suppressions.is_suppressed_in(f.rule_id, f.start_line, &suppression_scope)
            });
            dedup_findings(&mut unit_findings);

            all_findings.append(&mut unit_findings);
        } else {
            // Not a changed file -- just replay to build catalog
            let displayed_file = paths::report_path(
                &unit.source_file,
                working_dir.as_deref(),
                config.output.strip_prefix.as_deref(),
            );
            if let Some(warning) = unit.parse_failure_warning(&displayed_file) {
                eprintln!("{warning}");
            }
            pipeline.replay(unit);
        }
    }

    let mut seen_unmatched_files: HashSet<PathBuf> = HashSet::new();
    let mut unmatched_changed_files: Vec<UnmatchedChangedFile> = Vec::new();
    for changed_file in changed_files.unwrap_or(&[]) {
        let comparable = comparable_changed_file(changed_file);
        if !matched_changed_files.contains(&comparable)
            && seen_unmatched_files.insert(comparable)
            && let Some(unmatched) = changed_files::unmatched_changed_file(
                changed_file,
                &config.migrations,
                &config.liquibase.search_paths,
                &project_files,
            )
        {
            eprintln!("{}", unmatched.stderr_warning());
            unmatched_changed_files.push(unmatched);
        }
    }

    // Warn when a single file contributes many changesets (likely a single-file changelog)
    const MULTI_CHANGESET_THRESHOLD: usize = 20;
    if !lint_all {
        for (file, count) in &changed_units_per_file {
            if *count >= MULTI_CHANGESET_THRESHOLD {
                eprintln!(
                    "Warning: {} changesets from '{}' matched as changed. \
                     If this is a single-file changelog, findings may include \
                     historical changesets. Consider using <include> with one \
                     changeset per file for accurate changed-file detection.",
                    count,
                    file.display()
                );
            }
        }
    }

    let linted_files = LintedFiles {
        linted: changed_units_per_file.len(),
        loaded: migration_files.len(),
    };

    LintRun {
        findings: group_repeated_findings(all_findings, config.output.group_threshold),
        linted_files,
        unmatched_changed_files,
    }
}

/// Which units are linted: every unit that is in a changed file
/// (`in_a_changed_file`, one flag per unit), and every other part of a
/// Liquibase changeset that has such a unit
/// ([`MigrationUnit::is_part_of_the_changeset_of`]).
///
/// A changeset is one transaction and is edited as a whole, but the bridge
/// gives it one unit per file its SQL is written in. Were only the part in
/// the changed SQL file linted, a table the changeset creates in the changelog
/// would not count as created in the change, and an index the SQL file builds
/// on it would be reported as one on an existing table.
fn changed_with_the_rest_of_their_changeset(
    units: &[MigrationUnit],
    in_a_changed_file: &[bool],
) -> Vec<bool> {
    let mut changed = Vec::with_capacity(units.len());
    for changeset in units.chunk_by(|unit, next| unit.is_part_of_the_changeset_of(next)) {
        let flags_of_changeset = changed.len()..changed.len() + changeset.len();
        let any_part_is_changed = in_a_changed_file
            .get(flags_of_changeset)
            .is_some_and(|flags| flags.contains(&true));
        changed.extend(std::iter::repeat_n(any_part_is_changed, changeset.len()));
    }
    changed
}

/// How many migration files a run linted, out of those it loaded. Files are
/// counted, not units: a Liquibase changelog file with many changesets is one.
#[derive(Debug, PartialEq, Eq)]
struct LintedFiles {
    linted: usize,
    loaded: usize,
}

impl LintedFiles {
    /// The stderr line that reports the counts, so a run that linted no file
    /// is not mistaken for a clean one.
    fn summary(&self) -> String {
        format!(
            "pg-migration-lint: linted {} of {} migration file(s)",
            self.linted, self.loaded
        )
    }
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
fn normalize_report_paths(findings: &mut [Finding], config: &Config) {
    let working_dir = std::env::current_dir().ok();
    for finding in findings {
        finding.file = paths::report_path(
            &finding.file,
            working_dir.as_deref(),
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
                eprintln!(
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
        eprintln!("{}", removed.warning());
    }
    Ok(config)
}

fn explain_rule(rule_id: &str) -> Result<()> {
    let parsed = match rule_id.parse::<WrittenRuleId>() {
        Ok(WrittenRuleId::Existing(rule)) => rule,
        Ok(WrittenRuleId::Removed(removed)) => anyhow::bail!("{}", removed.notice()),
        Err(_) => anyhow::bail!("Unknown rule: {}", rule_id),
    };

    println!("Rule: {}", parsed);
    println!("Severity: {}", parsed.default_severity());
    println!("Enabled by default: {}", parsed.default_enabled());
    println!("Description: {}", parsed.description());
    println!();
    print!("{}", parsed.explain());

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
        println!(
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
/// - `"liquibase"`: Use the Liquibase two-tier fallback (bridge JAR -> update-sql).
///
/// For the Liquibase strategy, the sub-strategy is controlled by `config.liquibase.strategy`
/// (`"auto"`, `"bridge"`, `"update-sql"`).
///
/// # Errors
///
/// Returns an error when loading fails, or when the strategy is none of the
/// above. `Config::from_file` rejects such a value already; this covers a
/// `Config` built in code.
fn load_migrations(config: &Config) -> Result<MigrationHistory> {
    match config.migrations.strategy.as_str() {
        "liquibase" => {
            eprintln!(
                "pg-migration-lint: using liquibase strategy (sub-strategy: {})",
                config.liquibase.strategy
            );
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
            eprintln!("pg-migration-lint: using filename_lexicographic strategy");
            let loader = SqlLoader::new(config.migrations.plain_sql_transaction_mode()?)
                .reading(project_files_of(config)?);
            let history = loader
                .load(&config.migrations.paths)
                .context("Failed to load migrations")?;
            Ok(history)
        }
        other => anyhow::bail!(unknown_value_message(
            "migrations.strategy",
            other,
            &MIGRATION_STRATEGIES
        )),
    }
}

/// The files the run may read, or the configuration error that a configured
/// path is not accepted as a directory to read from.
fn project_files_of(config: &Config) -> Result<ProjectFiles> {
    config
        .project_files()
        .map_err(|error| anyhow::anyhow!("Configuration error: {error}"))
}

/// Runs `--validate-config`: prints whether each `migrations.paths` entry
/// exists and, for the Liquibase strategy, whether its tools can be found.
/// The Liquibase loaders hand each entry to Liquibase as the changelog file,
/// so a directory is an error there.
///
/// # Errors
///
/// Returns an error (exit 2) when a migrations path or a required tool is
/// missing.
fn print_config_validation(config: &Config) -> Result<bool> {
    println!("pg-migration-lint: configuration validation");
    println!("  strategy: {}", config.migrations.strategy);
    let mut errors = Vec::new();

    if config.migrations.paths.is_empty() {
        println!("  migrations paths: none configured");
    }
    let needs_changelog_files = config.migrations.strategy == "liquibase";
    for path in &config.migrations.paths {
        if !path.exists() {
            println!("  migrations path: NOT found ({})", path.display());
            errors.push(format!("migrations path not found: {}", path.display()));
        } else if needs_changelog_files && path.is_dir() {
            println!(
                "  migrations path: NOT a changelog file ({})",
                path.display()
            );
            errors.push(format!(
                "migrations path is a directory, but the liquibase strategy takes each path as a changelog file: {}",
                path.display()
            ));
        } else {
            println!("  migrations path: found ({})", path.display());
        }
    }
    if needs_changelog_files {
        check_liquibase_search_paths(config, &mut errors);
    }
    if let Err(error) = config.project_files() {
        println!("  configured paths: NOT accepted as directories to read from");
        errors.push(error.to_string());
    }

    if config.migrations.strategy == "liquibase" {
        check_liquibase_tools(&config.liquibase, &mut errors);
    } else {
        println!(
            "\n  No Liquibase checks needed for strategy \"{}\".",
            config.migrations.strategy
        );
    }

    println!();
    if errors.is_empty() {
        println!("Validation passed.");
        return Ok(false);
    }

    for err in &errors {
        eprintln!("Error: {err}");
    }
    anyhow::bail!(
        "configuration validation failed with {} error(s)",
        errors.len()
    );
}

/// Prints whether each `liquibase.search_paths` entry is a directory, and
/// adds to `errors` each one that is not and each changelog file of
/// `migrations.paths` that none of them contains. An entry with a comma in
/// its path is an error under `strategy = "update-sql"`, where the run fails
/// on it, and a printed note under `"auto"`, where the run fails on it only
/// when the bridge does not load the changelog.
fn check_liquibase_search_paths(config: &Config, errors: &mut Vec<String>) {
    let search_paths = &config.liquibase.search_paths;
    if search_paths.is_empty() {
        return;
    }

    let mut every_root_is_usable = true;
    for root in search_paths {
        if let Some(message) = unusable_by_update_sql(root) {
            match config.liquibase.strategy.as_str() {
                "update-sql" => errors.push(message),
                "auto" => println!(
                    "  liquibase search path: usable by the bridge only, a comma separates \
                     search paths for update-sql ({})",
                    root.display()
                ),
                _ => {}
            }
        }
        match unusable_search_path(root) {
            None => println!("  liquibase search path: found ({})", root.display()),
            Some(message) => {
                println!("  liquibase search path: NOT usable ({})", root.display());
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
            println!(
                "  migrations path: NOT under a liquibase search path ({})",
                changelog.display()
            );
            errors.push(message);
        }
    }
}

/// Prints whether the bridge JAR, the Liquibase binary and the properties
/// file can be found, and adds to `errors` each one the configured
/// sub-strategy cannot do without.
fn check_liquibase_tools(
    lb: &pg_migration_lint::config::LiquibaseConfig,
    errors: &mut Vec<String>,
) {
    let jar_source = lb.bridge_jar_source;

    println!("  liquibase sub-strategy: {}", lb.strategy);

    // Bridge JAR
    match lb.bridge_jar_path {
        Some(ref path) if path.exists() => {
            println!("  bridge JAR: found ({}; {jar_source})", path.display());
        }
        Some(ref path) => {
            let msg = format!("bridge JAR not found: {} ({jar_source})", path.display());
            println!("  bridge JAR: NOT found ({}; {jar_source})", path.display());
            if lb.strategy == "bridge" {
                errors.push(msg);
            }
        }
        None if lb.strategy == "bridge" => {
            let msg = "bridge_jar_path not configured but strategy is \"bridge\"".to_string();
            println!("  bridge JAR: not configured");
            errors.push(msg);
        }
        None => {
            println!("  bridge JAR: not configured");
        }
    }

    // Liquibase binary
    match lb.binary_path {
        Some(ref path) => {
            let reachable = if path.components().count() == 1 {
                pg_migration_lint::input::child_environment::command(path, &lb.pass_env)
                    .arg("--version")
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .is_ok()
            } else {
                path.exists()
            };

            if reachable {
                println!("  liquibase binary: reachable ({})", path.display());
            } else {
                let msg = format!("liquibase binary not reachable: {}", path.display());
                println!("  liquibase binary: NOT reachable ({})", path.display());
                if lb.strategy == "update-sql" {
                    errors.push(msg);
                }
            }
        }
        None if lb.strategy == "update-sql" => {
            let msg = "binary_path not configured but strategy is \"update-sql\"".to_string();
            println!("  liquibase binary: not configured");
            errors.push(msg);
        }
        None => {
            println!("  liquibase binary: not configured");
        }
    }

    // Properties file
    if let Some(ref path) = lb.properties_file {
        if path.exists() {
            println!("  properties file: found ({})", path.display());
        } else {
            let msg = format!("properties file not found: {}", path.display());
            println!("  properties file: NOT found ({})", path.display());
            errors.push(msg);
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
            "unknown migrations.strategy 'flyway'. Valid values: filename_lexicographic, liquibase"
        );
    }

    #[test]
    fn every_listed_migration_strategy_reaches_a_loader() {
        for strategy in MIGRATION_STRATEGIES {
            let mut config = Config::default();
            config.migrations.strategy = strategy.to_string();
            config.migrations.paths = Vec::new();
            config.liquibase.bridge_jar_path = None;
            config.liquibase.binary_path = None;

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

#[cfg(test)]
mod repeated_findings_tests {
    use super::*;
    use pg_migration_lint::Severity;
    use pg_migration_lint::input::{MigrationUnit, TransactionMode};
    use pg_migration_lint::parser::{
        ColumnDef, CreateTable, DeleteFrom, QualifiedName, SourceSpan, TablePersistence, TypeName,
        UpdateTable,
    };
    use pg_migration_lint::{IrNode, Located};
    use std::path::Path;

    fn create_table_with_timestamps(
        table: &str,
        timestamp_columns: usize,
        line: usize,
    ) -> Located<IrNode<QualifiedName>> {
        let columns = (1..=timestamp_columns)
            .map(|n| ColumnDef {
                name: format!("happened_at_{n}"),
                type_name: TypeName::simple("timestamp"),
                nullable: true,
                default_expr: None,
                is_inline_pk: false,
                is_serial: false,
                generated: None,
            })
            .collect();
        Located {
            node: IrNode::CreateTable(CreateTable {
                name: QualifiedName::unqualified(table),
                columns,
                constraints: vec![],
                persistence: TablePersistence::Permanent,
                if_not_exists: false,
                partition_by: None,
                partition_of: None,
            }),
            span: SourceSpan::at(line, line),
        }
    }

    fn unit(
        source_file: &str,
        statement: Located<IrNode<QualifiedName>>,
    ) -> MigrationUnit<QualifiedName> {
        MigrationUnit {
            id: format!("{source_file}:{}", statement.span.start_line),
            statements: vec![statement],
            source_file: PathBuf::from(source_file),
            source_line_offset: 1,
            changelog_file: None,
            transaction_mode: TransactionMode::OneTransactionPerFile,
        }
    }

    fn timestamp_findings(history: MigrationHistory) -> Vec<Finding> {
        lint_history(history, &Config::default(), None)
            .into_iter()
            .filter(|f| f.rule_id == RuleId::Pgm101)
            .collect()
    }

    #[test]
    fn findings_from_several_units_of_one_file_form_one_group() {
        let history = MigrationHistory {
            units: vec![
                unit(
                    "changelog.xml",
                    create_table_with_timestamps("events", 3, 3),
                ),
                unit(
                    "changelog.xml",
                    create_table_with_timestamps("audits", 3, 10),
                ),
            ],
        };

        let findings = timestamp_findings(history);

        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].locations().count(), 6);
        assert_eq!(findings[0].file, Path::new("changelog.xml"));
    }

    fn at_line(line: usize, node: IrNode<QualifiedName>) -> Located<IrNode<QualifiedName>> {
        Located {
            node,
            span: SourceSpan::at(line, line),
        }
    }

    fn update_orders_without_where(line: usize) -> Located<IrNode<QualifiedName>> {
        at_line(
            line,
            IrNode::UpdateTable(UpdateTable {
                table_name: QualifiedName::unqualified("orders"),
                has_where_clause: false,
            }),
        )
    }

    fn delete_from_orders_without_where(line: usize) -> Located<IrNode<QualifiedName>> {
        at_line(
            line,
            IrNode::DeleteFrom(DeleteFrom {
                table_name: QualifiedName::unqualified("orders"),
                has_where_clause: false,
            }),
        )
    }

    #[test]
    fn updates_and_deletes_without_where_in_one_file_form_one_major_group_that_keeps_each_message()
    {
        let history = MigrationHistory {
            units: vec![
                unit("V001.sql", create_table_with_timestamps("orders", 0, 1)),
                MigrationUnit {
                    id: "V002.sql".to_string(),
                    statements: vec![
                        update_orders_without_where(1),
                        delete_from_orders_without_where(2),
                        update_orders_without_where(3),
                        delete_from_orders_without_where(4),
                        update_orders_without_where(5),
                    ],
                    source_file: PathBuf::from("V002.sql"),
                    source_line_offset: 1,
                    changelog_file: None,
                    transaction_mode: TransactionMode::OneTransactionPerFile,
                },
            ],
        };
        let changed_files = [PathBuf::from("V002.sql")];

        let findings = lint_history(history, &Config::default(), Some(&changed_files));

        let row_changes: Vec<&Finding> = findings
            .iter()
            .filter(|f| f.rule_id == RuleId::Pgm302)
            .collect();
        assert_eq!(row_changes.len(), 1, "{row_changes:?}");
        let group = row_changes[0];
        assert_eq!(group.severity, Severity::Major);
        assert!(group.message.starts_with("UPDATE without a WHERE clause"));
        let first_words_of_the_other_messages: Vec<(usize, &str)> = group
            .additional_locations
            .iter()
            .map(|location| {
                let first_word = location.message.split(' ').next().unwrap_or_default();
                (location.start_line, first_word)
            })
            .collect();
        assert_eq!(
            first_words_of_the_other_messages,
            [(2, "DELETE"), (3, "UPDATE"), (4, "DELETE"), (5, "UPDATE")]
        );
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

        lint_history(history, &config, Some(&[changed_file]))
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

#[cfg(test)]
mod liquibase_changelog_tests {
    use super::*;
    use pg_migration_lint::input::liquibase_bridge::{parse_bridge_json, resolve_source_paths};

    const CHANGELOG: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<databaseChangeLog>
    <!-- pgm-lint:suppress PGM502 -->
    <changeSet id="1" author="dev"><sqlFile path="three_tables.sql"/></changeSet>
    <!-- pgm-lint:suppress PGM101 -->
    <changeSet id="2" author="dev"><sqlFile path="two_tables.sql"/></changeSet>
</databaseChangeLog>
"#;

    const BRIDGE_OUTPUT: &str = r#"[
        {
            "changeset_id": "1",
            "sql": "CREATE TABLE a1 (at timestamp);\nCREATE TABLE a2 (at timestamp);\nCREATE TABLE a3 (at timestamp);",
            "xml_file": "changelog.xml",
            "xml_line": 4
        },
        {
            "changeset_id": "2",
            "sql": "CREATE TABLE b1 (at timestamp);\nCREATE TABLE b2 (at timestamp);",
            "xml_file": "changelog.xml",
            "xml_line": 6
        }
    ]"#;

    fn lines_reported(findings: &[Finding], rule: RuleId) -> Vec<usize> {
        let mut lines: Vec<usize> = findings
            .iter()
            .filter(|finding| finding.rule_id == rule)
            .map(|finding| finding.start_line)
            .collect();
        lines.sort_unstable();
        lines
    }

    fn lint_changelog(changelog: &str, bridge_output: &str) -> Vec<Finding> {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("changelog.xml"), changelog).expect("write changelog");
        let mut raw_units = parse_bridge_json(bridge_output).expect("bridge json");
        resolve_source_paths(&mut raw_units, dir.path());
        let history = MigrationHistory {
            units: raw_units
                .into_iter()
                .map(|raw| raw.into_migration_unit())
                .collect(),
        };

        let mut config = Config::default();
        config.migrations.strategy = "liquibase".to_string();
        config.migrations.paths = vec![dir.path().join("changelog.xml")];
        lint_history(history, &config, None)
    }

    #[test]
    fn a_suppress_comment_covers_its_whole_changeset_and_no_other() {
        let findings = lint_changelog(CHANGELOG, BRIDGE_OUTPUT);

        assert_eq!(
            lines_reported(&findings, RuleId::Pgm502),
            vec![6, 7],
            "PGM502 is suppressed for changeset 1 only: {findings:?}"
        );
        assert_eq!(
            lines_reported(&findings, RuleId::Pgm101),
            vec![4, 5, 6],
            "PGM101 is suppressed for changeset 2 only: {findings:?}"
        );
    }

    const CHANGELOG_INDEXING_A_FOREIGN_KEY_IN_A_LATER_CHANGESET: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<databaseChangeLog>
    <changeSet id="tables" author="dev">
        <sqlFile path="tables.sql"/>
    </changeSet>
    <changeSet id="foreign-keys" author="dev">
        <sqlFile path="foreign_keys.sql"/>
    </changeSet>
    <changeSet id="index" author="dev">
        <sqlFile path="index.sql"/>
    </changeSet>
</databaseChangeLog>
"#;

    fn bridge_output_adding_a_foreign_key_on_customer_id_then_indexing(
        indexed_column: &str,
    ) -> String {
        format!(
            r#"[
        {{
            "changeset_id": "tables",
            "sql": "CREATE TABLE customers (id bigint PRIMARY KEY);\nCREATE TABLE orders (id bigint PRIMARY KEY, customer_id bigint, billed_to bigint);",
            "xml_file": "changelog.xml",
            "xml_line": 3
        }},
        {{
            "changeset_id": "foreign-keys",
            "sql": "ALTER TABLE orders ADD CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id);",
            "xml_file": "changelog.xml",
            "xml_line": 6
        }},
        {{
            "changeset_id": "index",
            "sql": "CREATE INDEX idx_orders_{indexed_column} ON orders ({indexed_column});",
            "xml_file": "changelog.xml",
            "xml_line": 9
        }}
    ]"#
        )
    }

    #[test]
    fn a_foreign_key_indexed_by_a_later_changeset_of_its_changelog_is_not_reported() {
        let findings = lint_changelog(
            CHANGELOG_INDEXING_A_FOREIGN_KEY_IN_A_LATER_CHANGESET,
            &bridge_output_adding_a_foreign_key_on_customer_id_then_indexing("customer_id"),
        );

        assert_eq!(
            lines_reported(&findings, RuleId::Pgm501),
            Vec::<usize>::new(),
            "{findings:?}"
        );
    }

    #[test]
    fn a_foreign_key_no_later_changeset_of_its_changelog_indexes_is_reported() {
        let findings = lint_changelog(
            CHANGELOG_INDEXING_A_FOREIGN_KEY_IN_A_LATER_CHANGESET,
            &bridge_output_adding_a_foreign_key_on_customer_id_then_indexing("billed_to"),
        );

        assert_eq!(
            lines_reported(&findings, RuleId::Pgm501),
            vec![6],
            "{findings:?}"
        );
    }

    const CHANGELOG_REPLACING_THE_INDEX_OF_A_FOREIGN_KEY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<databaseChangeLog>
    <changeSet id="tables" author="dev">
        <sqlFile path="tables.sql"/>
    </changeSet>
    <changeSet id="drop-index" author="dev">
        <sqlFile path="drop_index.sql"/>
    </changeSet>
    <changeSet id="new-index" author="dev">
        <sqlFile path="new_index.sql"/>
    </changeSet>
</databaseChangeLog>
"#;

    fn bridge_output_dropping_the_index_of_the_foreign_key_on_customer_id_then_indexing(
        indexed_column: &str,
    ) -> String {
        format!(
            r#"[
        {{
            "changeset_id": "tables",
            "sql": "CREATE TABLE customers (id bigint PRIMARY KEY);\nCREATE TABLE orders (id bigint PRIMARY KEY, customer_id bigint REFERENCES customers (id), billed_to bigint);\nCREATE INDEX idx_orders_customer ON orders (customer_id);",
            "xml_file": "changelog.xml",
            "xml_line": 3
        }},
        {{
            "changeset_id": "drop-index",
            "sql": "DROP INDEX idx_orders_customer;",
            "xml_file": "changelog.xml",
            "xml_line": 6
        }},
        {{
            "changeset_id": "new-index",
            "sql": "CREATE INDEX idx_orders_{indexed_column} ON orders ({indexed_column});",
            "xml_file": "changelog.xml",
            "xml_line": 9
        }}
    ]"#
        )
    }

    #[test]
    fn a_dropped_covering_index_a_later_changeset_of_its_changelog_replaces_is_not_reported() {
        let findings = lint_changelog(
            CHANGELOG_REPLACING_THE_INDEX_OF_A_FOREIGN_KEY,
            &bridge_output_dropping_the_index_of_the_foreign_key_on_customer_id_then_indexing(
                "customer_id",
            ),
        );

        assert_eq!(
            lines_reported(&findings, RuleId::Pgm501),
            Vec::<usize>::new(),
            "{findings:?}"
        );
    }

    #[test]
    fn a_dropped_covering_index_no_later_changeset_of_its_changelog_replaces_is_reported() {
        let findings = lint_changelog(
            CHANGELOG_REPLACING_THE_INDEX_OF_A_FOREIGN_KEY,
            &bridge_output_dropping_the_index_of_the_foreign_key_on_customer_id_then_indexing(
                "billed_to",
            ),
        );

        assert_eq!(
            lines_reported(&findings, RuleId::Pgm501),
            vec![6],
            "{findings:?}"
        );
    }

    const CHANGELOG_WITH_WRAPPED_CHANGESET_TAGS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<databaseChangeLog>
    <!-- pgm-lint:suppress PGM101 -->
    <!--
        Two small tables.
    -->
    <changeSet
        author="dev"
        id="suppressed">
        <sqlFile path="two_tables.sql"/>
    </changeSet>
    <changeSet
        id="reported"
        author="dev">
        <sqlFile path="one_table.sql"/>
    </changeSet>
</databaseChangeLog>
"#;

    /// `xml_line` is the line of the `id` attribute, as the bridge reports it.
    const BRIDGE_OUTPUT_FOR_WRAPPED_CHANGESET_TAGS: &str = r#"[
        {
            "changeset_id": "suppressed",
            "sql": "CREATE TABLE a1 (id int PRIMARY KEY, at timestamp);\nCREATE TABLE a2 (id int PRIMARY KEY, at timestamp);",
            "xml_file": "changelog.xml",
            "xml_line": 9
        },
        {
            "changeset_id": "reported",
            "sql": "CREATE TABLE b1 (id int PRIMARY KEY, at timestamp);",
            "xml_file": "changelog.xml",
            "xml_line": 13
        }
    ]"#;

    #[test]
    fn a_suppress_comment_covers_a_changeset_whose_id_is_not_on_the_changeset_line() {
        let findings = lint_changelog(
            CHANGELOG_WITH_WRAPPED_CHANGESET_TAGS,
            BRIDGE_OUTPUT_FOR_WRAPPED_CHANGESET_TAGS,
        );

        assert_eq!(
            lines_reported(&findings, RuleId::Pgm101),
            vec![13],
            "PGM101 is suppressed for the first changeset only: {findings:?}"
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
            }],
        }
    }

    fn history_of_units_from(source_files: &[&str]) -> MigrationHistory {
        MigrationHistory {
            units: source_files
                .iter()
                .flat_map(|source_file| history_with_a_finding(source_file).units)
                .collect(),
        }
    }

    fn files_with_a_timestamp_finding(findings: &[Finding]) -> Vec<&str> {
        let mut files: Vec<&str> = findings
            .iter()
            .filter(|finding| finding.rule_id == RuleId::Pgm101)
            .filter_map(|finding| finding.file.to_str())
            .collect();
        files.sort_unstable();
        files
    }

    #[test]
    fn one_changed_entry_that_is_the_suffix_of_several_migration_files_lints_each_of_them() {
        let history = history_of_units_from(&[
            "services/a/db/changelog/orders.xml",
            "services/b/db/changelog/orders.xml",
            "services/b/db/changelog/customers.xml",
        ]);
        let changed_files = vec![PathBuf::from("db/changelog/orders.xml")];

        let run = lint_history_counting_files(history, &Config::default(), Some(&changed_files));

        assert_eq!(
            files_with_a_timestamp_finding(&run.findings),
            [
                "services/a/db/changelog/orders.xml",
                "services/b/db/changelog/orders.xml"
            ]
        );
        assert_eq!(run.unmatched_changed_files, []);
    }

    fn history_of_a_sql_file_named_by_a_changelog() -> MigrationHistory {
        let mut history =
            history_of_units_from(&["db/changelog/001-create.xml", "db/changelog/sql/events.sql"]);
        history.units[1].changelog_file = Some(PathBuf::from("db/changelog/002-events.xml"));
        history
    }

    #[rstest::rstest]
    #[case::the_sql_file("db/changelog/sql/events.sql")]
    #[case::the_changelog_that_names_it("db/changelog/002-events.xml")]
    #[case::the_changelog_from_a_directory_above("repo/db/changelog/002-events.xml")]
    fn a_unit_of_a_sql_file_is_linted_when_that_file_or_its_changelog_is_changed(
        #[case] changed: &str,
    ) {
        let changed_files = vec![PathBuf::from(changed)];

        let run = lint_history_counting_files(
            history_of_a_sql_file_named_by_a_changelog(),
            &Config::default(),
            Some(&changed_files),
        );

        assert_eq!(
            files_with_a_timestamp_finding(&run.findings),
            ["db/changelog/sql/events.sql"]
        );
        assert_eq!(run.unmatched_changed_files, []);
        assert_eq!(
            run.linted_files,
            LintedFiles {
                linted: 1,
                loaded: 2
            }
        );
    }

    #[test]
    fn a_unit_of_a_sql_file_is_not_linted_when_another_changelog_is_changed() {
        let changed_files = vec![PathBuf::from("db/changelog/001-create.xml")];

        let run = lint_history_counting_files(
            history_of_a_sql_file_named_by_a_changelog(),
            &Config::default(),
            Some(&changed_files),
        );

        assert_eq!(
            files_with_a_timestamp_finding(&run.findings),
            ["db/changelog/001-create.xml"]
        );
    }

    fn history_of_a_changeset_written_in_its_changelog_and_a_sql_file_then_a_second_changeset()
    -> MigrationHistory {
        let mut history = history_of_units_from(&[
            "db/changelog/002-events.xml",
            "db/changelog/sql/events.sql",
            "db/changelog/002-events.xml",
        ]);
        history.units[1].changelog_file = Some(PathBuf::from("db/changelog/002-events.xml"));
        history.units[2].id = "002-later-changeset".to_string();
        history
    }

    fn lines_with_a_timestamp_finding(findings: &[Finding]) -> Vec<(&str, usize)> {
        let mut places: Vec<(&str, usize)> = findings
            .iter()
            .filter(|finding| finding.rule_id == RuleId::Pgm101)
            .filter_map(|finding| Some((finding.file.to_str()?, finding.start_line)))
            .collect();
        places.sort_unstable();
        places
    }

    #[test]
    fn a_changed_sql_file_has_every_part_of_the_changeset_that_runs_it_linted_and_no_other_changeset()
     {
        let mut history =
            history_of_a_changeset_written_in_its_changelog_and_a_sql_file_then_a_second_changeset(
            );
        history.units[2].statements[0].span = pg_migration_lint::parser::SourceSpan::at(9, 9);
        let changed_files = vec![PathBuf::from("db/changelog/sql/events.sql")];

        let run = lint_history_counting_files(history, &Config::default(), Some(&changed_files));

        assert_eq!(
            lines_with_a_timestamp_finding(&run.findings),
            [
                ("db/changelog/002-events.xml", 1),
                ("db/changelog/sql/events.sql", 1)
            ]
        );
        assert_eq!(run.unmatched_changed_files, []);
    }

    #[test]
    fn a_changed_changelog_has_all_its_changesets_linted_with_the_sql_files_they_run() {
        let mut history =
            history_of_a_changeset_written_in_its_changelog_and_a_sql_file_then_a_second_changeset(
            );
        history.units[2].statements[0].span = pg_migration_lint::parser::SourceSpan::at(9, 9);
        let changed_files = vec![PathBuf::from("db/changelog/002-events.xml")];

        let run = lint_history_counting_files(history, &Config::default(), Some(&changed_files));

        assert_eq!(
            lines_with_a_timestamp_finding(&run.findings),
            [
                ("db/changelog/002-events.xml", 1),
                ("db/changelog/002-events.xml", 9),
                ("db/changelog/sql/events.sql", 1)
            ]
        );
    }

    #[test]
    fn a_changed_sql_file_does_not_have_a_changeset_of_the_same_id_in_another_changelog_linted() {
        let mut history =
            history_of_units_from(&["db/changelog/001-create.xml", "db/changelog/sql/events.sql"]);
        history.units[1].changelog_file = Some(PathBuf::from("db/changelog/002-events.xml"));
        let changed_files = vec![PathBuf::from("db/changelog/sql/events.sql")];

        let run = lint_history_counting_files(history, &Config::default(), Some(&changed_files));

        assert_eq!(
            files_with_a_timestamp_finding(&run.findings),
            ["db/changelog/sql/events.sql"]
        );
    }

    #[test]
    fn a_migration_file_named_by_two_changed_entries_is_linted_once() {
        let history = history_of_units_from(&[
            "services/a/db/changelog/orders.xml",
            "services/a/db/changelog/customers.xml",
        ]);
        let changed_files = vec![
            PathBuf::from("services/a/db/changelog/orders.xml"),
            PathBuf::from("./services/a/db/changelog/orders.xml"),
            PathBuf::from("a/db/changelog/orders.xml"),
        ];

        let run = lint_history_counting_files(history, &Config::default(), Some(&changed_files));

        assert_eq!(
            files_with_a_timestamp_finding(&run.findings),
            ["services/a/db/changelog/orders.xml"]
        );
        assert_eq!(
            run.linted_files,
            LintedFiles {
                linted: 1,
                loaded: 2
            }
        );
        assert_eq!(run.unmatched_changed_files, []);
    }

    #[test]
    fn a_changelog_file_with_several_changesets_counts_as_one_file() {
        let history = history_of_units_from(&[
            "db/changelog/orders.xml",
            "db/changelog/orders.xml",
            "db/changelog/orders.xml",
            "db/changelog/customers.xml",
        ]);
        let changed_files = vec![PathBuf::from("db/changelog/orders.xml")];

        let linted_files =
            lint_history_counting_files(history, &Config::default(), Some(&changed_files))
                .linted_files;

        assert_eq!(
            linted_files,
            LintedFiles {
                linted: 1,
                loaded: 2
            }
        );
        assert_eq!(
            linted_files.summary(),
            "pg-migration-lint: linted 1 of 2 migration file(s)"
        );
    }

    #[test]
    fn lint_history_never_strips_paths_even_when_configured() {
        let history = history_with_a_finding("impl/migrations/001-create-events.sql");
        let mut config = Config::default();
        config.output.strip_prefix = Some("impl/".to_string());

        let findings = lint_history(history, &config, None);

        assert!(
            !findings.is_empty(),
            "the fixture unit should produce at least one finding"
        );
        assert!(
            findings
                .iter()
                .all(|f| f.file == Path::new("impl/migrations/001-create-events.sql")),
            "lint_history must never strip config.output.strip_prefix itself: {findings:?}"
        );
        assert!(findings.iter().any(|f| f.rule_id == RuleId::Pgm101));
    }

    #[test]
    fn strip_prefix_configured_does_not_break_hunk_routing() {
        let history = history_with_a_finding("impl/migrations/001-create-events.sql");
        let mut config = Config::default();
        config.output.strip_prefix = Some("impl/".to_string());

        let mut all_findings = lint_history(history, &config, None);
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

        normalize_report_paths(&mut all_findings, &config);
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
        let findings = lint_history(history, &config, None);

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
        let findings = lint_history(history, &config, None);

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
        let findings = lint_history(history, &config, None);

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

    /// Regression test for the confirmed live bug: `github-review`'s
    /// changed-files list is repo-root-relative (GitHub's own `filename`
    /// spelling), while a `working-directory` that `cd`s into a
    /// subdirectory of the repo combined with the default bare-filename
    /// config lookup makes `unit.source_file` come out `./`-prefixed
    /// (`Config::resolve_paths` falling back to `config_dir =
    /// Path::new(".")`). Before the fix, `lint_history`'s `is_changed`
    /// check compared these two shapes directly: the exact-match checks
    /// never agreed (one side canonicalizes to an absolute path that
    /// doesn't exist under the other's base; the raw forms differ by the
    /// `backend/` prefix), and the suffix `ends_with` fallback -- meant to
    /// handle exactly this kind of base mismatch -- silently failed too,
    /// because `Path::ends_with` treats a leading `./` as a real
    /// `Component::CurDir` that never lines up with `backend`. The result
    /// was `is_changed == false` for every unit, so `lint_history` reported
    /// zero findings despite the file genuinely being changed.
    #[test]
    fn changed_files_matching_survives_leading_dot_slash_after_working_directory_cd() {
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

        // What `github-review` passes as its changed-files list: GitHub's
        // own repo-root-relative spelling, which includes the
        // `working-directory` segment (`backend/`) the process's CWD is
        // already inside of -- so it neither canonicalizes (the joined
        // path doesn't exist under the CWD) nor exact- or suffix-matches
        // `unit.source_file` without stripping the leading `./` first.
        let changed_files = vec![PathBuf::from(format!("backend/{GITHUB_FILENAME}"))];

        let findings = lint_history(history, &config, Some(&changed_files));

        assert!(
            !findings.is_empty(),
            "the fixture migration is in the changed-files list and should \
             produce findings; got zero, meaning is_changed matching failed"
        );
        assert!(findings.iter().any(|f| f.rule_id == RuleId::Pgm101));
    }
}
