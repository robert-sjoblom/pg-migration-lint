//! The lint run: replays a migration history and lints its changed units.
//!
//! [`lint_history`] is the one loop behind the flat CLI, the `github-review`
//! subcommand and the fixture tests.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::input::MigrationHistory;
use crate::input::sql::unpaired_down_warning;
use crate::normalize;
use crate::rules::{RuleId, dedup_findings, group_repeated_findings};
use crate::suppress::parse_suppressions;
use crate::{Config, Finding, LintPipeline};

/// Drives the single-pass replay+lint loop over `history`'s units: resolves
/// their names against the default schema, replays every unit into the
/// catalog, lints only units in `changed_files` (or every unit when
/// `changed_files` is `None`), applies suppression comments and per-unit
/// dedup, groups repeated findings per file (`config.output.group_threshold`,
/// see [`group_repeated_findings`]), and warns about single-file changelogs
/// that look suspiciously large.
///
/// The units are taken in `history`'s order, in which the loader has put each
/// down unit right after its up unit, so a linted down unit sees the schema
/// right after its up migration even when only the down file is changed. A
/// linted down unit in `history.unpaired_downs` gets a warning on stderr.
///
/// Deliberately does **not** apply `config.output.strip_prefix` -- every
/// returned finding's `file` is the same raw path `unit.source_file` had.
/// Stripping is a report-display step that each caller does where it writes
/// its reports (`strip_output_prefix` in the binary).
///
/// Shared between the flat CLI mode and the `github-review` subcommand so
/// the two lint flows never drift: the only difference between them is which
/// files count as "changed" -- a CLI flag in one, the PR's changed-files list
/// in the other. The fixture tests under `tests/` call it too.
pub fn lint_history(
    history: MigrationHistory,
    config: &Config,
    changed_files: Option<&[PathBuf]>,
) -> Vec<Finding> {
    let MigrationHistory {
        units,
        unpaired_downs,
    } = history;
    let units = normalize::resolve_units(units, &config.migrations.default_schema);

    // Build changed files set for O(1) lookup. Canonicalize paths where
    // possible for reliable matching, and strip any leading `./` -- a
    // canonicalization failure (the common case for `github-review`, whose
    // changed-files list is repo-root-relative while the process's CWD may
    // be a `working-directory`-selected subdirectory) leaves the raw path
    // in place, and a raw path can itself be `./`-prefixed. Without this,
    // `Path`'s `Eq`/`ends_with` (both used below) treat that leading `./`
    // as a real, significant component and silently refuse to match an
    // otherwise-identical path -- see `crate::paths::without_curdir_components`.
    let changed_files_set: HashSet<PathBuf> = changed_files
        .unwrap_or(&[])
        .iter()
        .map(|p| {
            crate::paths::without_curdir_components(
                &std::fs::canonicalize(p).unwrap_or_else(|_| p.clone()),
            )
        })
        .collect();

    let lint_all = changed_files.is_none();

    let mut pipeline = LintPipeline::new();

    // Build active rules list, applying the same disabled/enabled/
    // `default_enabled()` precedence `--list-rules --config` reports.
    let active_rules: Vec<RuleId> = RuleId::lint_rules()
        .filter(|r| config.rules.is_enabled(*r))
        .collect();

    let mut all_findings: Vec<Finding> = Vec::new();
    let mut changed_units_per_file: HashMap<PathBuf, usize> = HashMap::new();

    for unit in &units {
        // Determine if this unit is in the changed set.
        // Try canonicalized comparison first, then fall back to direct and ends_with matching.
        let is_changed = if lint_all {
            true
        } else {
            // Normalize both the canonicalized and raw forms of
            // `unit.source_file` the same way `changed_files_set` was built
            // above -- a leading `./` (e.g. from the default bare-filename
            // config lookup) must never be the reason a real match is
            // missed, in either the exact-match or suffix-match branches.
            let canonical = crate::paths::without_curdir_components(
                &std::fs::canonicalize(&unit.source_file)
                    .unwrap_or_else(|_| unit.source_file.clone()),
            );
            let raw = crate::paths::without_curdir_components(&unit.source_file);
            changed_files_set.contains(&canonical)
                || changed_files_set.contains(&raw)
                || changed_files_set.iter().any(|cf| {
                    // Only allow suffix matching when the shorter path includes a directory
                    // component, to prevent bare filenames from matching across directories.
                    (cf.ends_with(&raw) && raw.components().count() > 1)
                        || (raw.ends_with(cf) && cf.components().count() > 1)
                })
        };

        if is_changed {
            *changed_units_per_file
                .entry(unit.source_file.clone())
                .or_insert(0) += 1;

            if unit.is_down && unpaired_downs.contains(&unit.source_file) {
                eprintln!("Warning: {}", unpaired_down_warning(&unit.source_file));
            }

            let mut unit_findings = pipeline.lint(unit, &active_rules);

            // Parse suppressions from source file and filter findings.
            // Read the raw SQL source for suppression comments.
            let source = match std::fs::read_to_string(&unit.source_file) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!(
                        "Warning: could not read '{}' for suppression comments: {}",
                        unit.source_file.display(),
                        e
                    );
                    String::new()
                }
            };
            let suppressions = parse_suppressions(&source);

            for id in suppressions.rule_ids() {
                if id.is_meta() {
                    eprintln!(
                        "WARNING: meta rule '{}' in suppression comment in {} (meta rules cannot be suppressed)",
                        id,
                        unit.source_file.display()
                    );
                }
            }

            unit_findings.retain(|f| !suppressions.is_suppressed(f.rule_id, f.start_line));
            dedup_findings(&mut unit_findings);

            all_findings.append(&mut unit_findings);
        } else {
            // Not a changed file -- just replay to build catalog
            pipeline.replay(unit);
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

    group_repeated_findings(all_findings, config.output.group_threshold)
}
