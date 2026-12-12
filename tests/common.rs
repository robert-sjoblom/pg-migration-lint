//! Integration tests for the full lint pipeline.
#![allow(dead_code)]

use pg_migration_lint::input::MigrationHistory;
use pg_migration_lint::input::sql::SqlLoader;
use pg_migration_lint::rules::{Finding, RuleId, dedup_findings};
use pg_migration_lint::{Config, LintPipeline, lint_history, normalize};
use std::path::PathBuf;

pub const APPLY_SUPPRESSIONS: bool = false;
pub const SKIP_SUPPRESSIONS: bool = true;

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

/// Run the full lint pipeline on a fixture repo.
/// If `changed_files` is empty, all files are linted.
pub fn lint_fixture<S: AsRef<str>>(fixture_name: &str, changed_filenames: &[S]) -> Vec<Finding> {
    lint_fixture_inner(
        fixture_name,
        changed_filenames,
        "public",
        &[],
        &[],
        APPLY_SUPPRESSIONS,
    )
}

/// Run the lint pipeline but skip applying suppressions.
/// Returns raw findings before any suppression filtering.
pub fn lint_fixture_no_suppress<S: AsRef<str>>(
    fixture_name: &str,
    changed_filenames: &[S],
) -> Vec<Finding> {
    lint_fixture_inner(
        fixture_name,
        changed_filenames,
        "public",
        &[],
        &[],
        SKIP_SUPPRESSIONS,
    )
}

/// Run the lint pipeline with specifically disabled rules
pub fn lint_fixture_with_disabled(
    fixture_name: &str,
    changed_filenames: &[&str],
    disabled_rules: &[&str],
) -> Vec<Finding> {
    lint_fixture_inner(
        fixture_name,
        changed_filenames,
        "public",
        &[],
        disabled_rules,
        APPLY_SUPPRESSIONS,
    )
}

/// Run the lint pipeline on a fixture repo with only specific rules.
/// If `only_rules` is empty, all rules are run.
pub fn lint_fixture_rules<S: AsRef<str>>(
    fixture_name: &str,
    changed_filenames: &[S],
    only_rules: &[&str],
) -> Vec<Finding> {
    lint_fixture_inner(
        fixture_name,
        changed_filenames,
        "public",
        only_rules,
        &[],
        APPLY_SUPPRESSIONS,
    )
}

/// Shared implementation for all lint_fixture variants: `lint_history` with
/// [`fixture_config`].
pub fn lint_fixture_inner<S: AsRef<str>>(
    fixture_name: &str,
    changed_filenames: &[S],
    default_schema: &str,
    only_rules: &[&str],
    disabled_rules: &[&str],
    skip_suppress: bool,
) -> Vec<Finding> {
    let config = fixture_config(default_schema, only_rules, disabled_rules);

    if skip_suppress {
        let (history, changed) = load_fixture(fixture_name, changed_filenames);
        return findings_before_suppression(history, &config, &changed);
    }
    lint_fixture_with_config(fixture_name, changed_filenames, &config)
}

/// Run `lint_history`, the function the binary runs, on a fixture repo.
/// If `changed_filenames` is empty, all files are linted.
pub fn lint_fixture_with_config<S: AsRef<str>>(
    fixture_name: &str,
    changed_filenames: &[S],
    config: &Config,
) -> Vec<Finding> {
    let (history, changed) = load_fixture(fixture_name, changed_filenames);
    let changed_files = (!changed.is_empty()).then_some(changed.as_slice());
    lint_history(history, config, changed_files)
}

fn load_fixture<S: AsRef<str>>(
    fixture_name: &str,
    changed_filenames: &[S],
) -> (MigrationHistory, Vec<PathBuf>) {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/repos")
        .join(fixture_name)
        .join("migrations");

    let history = SqlLoader::default()
        .load(std::slice::from_ref(&base))
        .expect("Failed to load fixture");

    let changed = changed_filenames
        .iter()
        .map(|f| base.join(f.as_ref()))
        .collect();

    (history, changed)
}

/// The config the fixtures are linted with: the defaults, except that every
/// lint rule runs (the opt-in ones too) unless `only_rules` or
/// `disabled_rules` leaves it out, since the fixtures hold a violation of
/// each rule.
pub fn fixture_config(
    default_schema: &str,
    only_rules: &[&str],
    disabled_rules: &[&str],
) -> Config {
    let runs = |rule: &RuleId| {
        (only_rules.is_empty() || only_rules.contains(&rule.as_str()))
            && !disabled_rules.contains(&rule.as_str())
    };
    let mut config = Config::default();
    config.migrations.default_schema = default_schema.to_string();
    config.rules.enabled = RuleId::lint_rules().filter(runs).collect();
    config.rules.disabled = RuleId::lint_rules().filter(|rule| !runs(rule)).collect();
    config
}

/// What the rules report before suppression comments are applied.
/// `lint_history` always applies them, so this drives the pipeline itself;
/// nothing is grouped.
fn findings_before_suppression(
    history: MigrationHistory,
    config: &Config,
    changed: &[PathBuf],
) -> Vec<Finding> {
    let units = normalize::resolve_units(history.units, &config.migrations.default_schema);
    let active_rules: Vec<RuleId> = RuleId::lint_rules()
        .filter(|rule| config.rules.is_enabled(*rule))
        .collect();

    let mut pipeline = LintPipeline::new();
    let mut all_findings: Vec<Finding> = Vec::new();

    for unit in &units {
        if changed.is_empty() || changed.contains(&unit.source_file) {
            let mut unit_findings = pipeline.lint(unit, &active_rules);
            dedup_findings(&mut unit_findings);
            all_findings.extend(unit_findings);
        } else {
            pipeline.replay(unit);
        }
    }

    all_findings
}

/// Helper: format findings for debug output in assertion messages. A grouped
/// finding lists the line of every location it holds.
pub fn format_findings(findings: &[Finding]) -> String {
    findings
        .iter()
        .map(|f| {
            let lines: Vec<String> = f.locations().map(|l| l.start_line.to_string()).collect();
            let label = if lines.len() == 1 { "line" } else { "lines" };
            format!("{} {} ({label} {})", f.rule_id, f.message, lines.join(", "))
        })
        .collect::<Vec<_>>()
        .join("\n  ")
}

/// How many statements the findings report: a grouped finding counts once
/// per location, so the count does not depend on `output.group_threshold`.
pub fn location_count(findings: &[Finding]) -> usize {
    findings.iter().map(|f| f.locations().count()).sum()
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
