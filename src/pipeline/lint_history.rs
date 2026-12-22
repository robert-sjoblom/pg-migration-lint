//! The lint run over a loaded migration history: [`lint_history`].
//!
//! The command line, `github-review` and the fixture tests all call it, so
//! what a test sees is what a run reports.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::changed_files::{ChangedFiles, UnmatchedChangedFile, unmatched_changed_file};
use crate::input::project_files::{ProjectFiles, ReadError};
use crate::input::{MigrationHistory, MigrationUnit};
use crate::normalize;
use crate::paths::{RunDirectories, report_path};
use crate::pipeline::ReplayWarningOfFile;
use crate::rules::{RuleId, dedup_findings, group_repeated_findings};
use crate::suppress::{SuppressionScope, parse_suppressions_of_file};
use crate::{Config, Finding, LintPipeline};

/// What [`lint_history`] returns.
#[derive(Debug)]
pub struct LintRun {
    /// The findings of the changed units, with suppressions applied and
    /// repeated findings grouped. Each `file` is the path its unit was
    /// loaded from.
    pub findings: Vec<Finding>,
    /// How many of the loaded migration files were linted.
    pub linted_files: LintedFiles,
    /// The changed files that were warned about because they matched no
    /// migration, in the order of the changed-files list.
    pub unmatched_changed_files: Vec<UnmatchedChangedFile>,
}

/// Drives the single-pass replay+lint loop over `history`'s units: resolves
/// their names against the default schema, replays every unit into the
/// catalog, lints only units in `changed_files` (or every unit when
/// `changed_files` is `None`) with the rules `config.rules` enables, applies
/// suppression comments and per-unit dedup, and groups repeated findings per
/// file (`config.output.group_threshold`, see [`group_repeated_findings`]).
///
/// A unit is in `changed_files` when an entry names the very file it was
/// loaded from ([`ChangedFiles`]), never a file whose path only ends alike.
/// `directories` are those `changed_files` was resolved with; a unit's
/// relative file is taken from their working directory.
/// A down migration file has no unit in `history`, as the loader leaves it
/// out, so one named in `changed_files` matches nothing and is not linted.
///
/// Each warning of the run is handed to `warn` as one line without its line
/// break, in the order a run prints them: a configured path that is not
/// accepted as a directory to read from, so that no suppression comment is
/// read, a source file that cannot be read for suppression comments or
/// that the run refuses to read, a unit with a statement that fails to
/// parse when the unit is only replayed or PGM902 is disabled, a statement
/// that contradicts the replayed catalog (a `CREATE TABLE` or
/// `CREATE INDEX` of a name the catalog already has), a catalog
/// whose kept names differ from its tables, a changed file that names two
/// files, a changed file that matches no unit
/// and plausibly is a migration ([`LintRun::unmatched_changed_files`]), and
/// a single file that contributes many changed changesets. The command line
/// writes them to
/// stderr. The suppression parser still writes its own warnings to stderr
/// directly, which is why the warnings are handed over as they arise instead
/// of being returned: a run's stderr keeps its order.
///
/// Deliberately does **not** apply `config.output.strip_prefix`: every
/// returned finding's `file` is the same raw path `unit.source_file` had.
/// [`report_path`] is applied by each caller where it writes its reports.
pub fn lint_history(
    history: MigrationHistory,
    config: &Config,
    directories: &RunDirectories,
    changed_files: Option<&ChangedFiles>,
    warn: &mut dyn FnMut(&str),
) -> LintRun {
    let units = normalize::resolve_units(history.units, &config.migrations.default_schema);

    let lint_all = changed_files.is_none();
    let project_files = match config.project_files() {
        Ok(project_files) => project_files,
        Err(error) => {
            warn(&format!("Warning: {error}; no suppression comment is read"));
            ProjectFiles::none()
        }
    };

    let mut pipeline = LintPipeline::new();

    let active_rules: Vec<RuleId> = RuleId::lint_rules()
        .filter(|r| config.rules.is_enabled(*r))
        .collect();

    let mut all_findings: Vec<Finding> = Vec::new();
    let mut changed_units_per_file: HashMap<PathBuf, usize> = HashMap::new();
    let migration_files: HashSet<&PathBuf> = units.iter().map(|unit| &unit.source_file).collect();

    // A unit whose SQL is in a file of its own (a Liquibase `sqlFile`) is
    // changed when that file is, and when the changelog that names it is: a
    // new changeset may run a file that was there before.
    let mut changed_file_matches = changed_files.map(|changed| changed.matches(directories));
    let units_in_a_changed_file: Vec<bool> = units
        .iter()
        .map(|unit| match &mut changed_file_matches {
            None => true,
            Some(matches) => {
                let source_file_is_changed = matches.record_entries_naming(&unit.source_file);
                let changelog_is_changed = unit
                    .changelog_file
                    .as_deref()
                    .is_some_and(|changelog| matches.record_entries_naming(changelog));
                source_file_is_changed || changelog_is_changed
            }
        })
        .collect();
    let changed_units = changed_with_the_rest_of_their_changeset(&units, &units_in_a_changed_file);

    let parse_failures_are_findings = active_rules.contains(&RuleId::Pgm902);
    let displayed_file_of = |source_file: &Path| {
        report_path(
            source_file,
            Some(directories.working_dir()),
            config.output.strip_prefix.as_deref(),
        )
    };

    let hand_over_replay_warnings = |pipeline: &mut LintPipeline, warn: &mut dyn FnMut(&str)| {
        for warning in pipeline.take_replay_warnings() {
            warn(&replay_warning_line(
                &displayed_file_of(warning.source_file()),
                &warning,
            ));
        }
    };

    for (index, unit) in units.iter().enumerate() {
        let is_changed = changed_units[index];

        if is_changed {
            *changed_units_per_file
                .entry(unit.source_file.clone())
                .or_insert(0) += 1;

            if !parse_failures_are_findings
                && let Some(warning) = unit
                    .parse_failure_warning_of_a_changed_unit(&displayed_file_of(&unit.source_file))
            {
                warn(&warning);
            }

            let mut unit_findings = pipeline.lint(unit, &units[index + 1..], &active_rules);
            hand_over_replay_warnings(&mut pipeline, warn);

            let source = match project_files.read_to_string(&unit.source_file) {
                Ok(s) => s,
                Err(ReadError::Io(e)) => {
                    warn(&format!(
                        "Warning: could not read '{}' for suppression comments: {}",
                        unit.source_file.display(),
                        e
                    ));
                    String::new()
                }
                Err(refusal @ ReadError::Refused { .. }) => {
                    warn(&format!(
                        "Warning: {refusal}; its suppression comments are not applied"
                    ));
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
            if let Some(warning) = unit.parse_failure_warning(&displayed_file_of(&unit.source_file))
            {
                warn(&warning);
            }
            pipeline.replay(unit);
            hand_over_replay_warnings(&mut pipeline, warn);
        }
    }
    if let Some(drift) = pipeline.name_index_drift() {
        warn(&name_index_drift_warning(&drift));
    }

    let mut unmatched_changed_files: Vec<UnmatchedChangedFile> = Vec::new();
    if let (Some(changed_files), Some(matches)) = (changed_files, &changed_file_matches) {
        for warning in matches.ambiguity_warnings() {
            warn(&warning);
        }
        let mut entries_that_end_like_a_migration = 0;
        for entry in matches.unmatched_entries() {
            let under_the_migrations = unmatched_changed_file(
                entry,
                &config.migrations,
                &config.liquibase.search_paths,
                &project_files,
            );
            if let Some(unmatched) = under_the_migrations {
                warn(&unmatched.stderr_warning());
                unmatched_changed_files.push(unmatched);
                continue;
            }
            let ends_like_a_migration = changed_files.entry_that_ends_like_a_migration(
                entry,
                units.iter().map(|unit| &unit.source_file),
                directories,
            );
            if let Some(unmatched) = ends_like_a_migration {
                entries_that_end_like_a_migration += 1;
                if entries_that_end_like_a_migration <= MAX_WARNINGS_OF_ENTRIES_NAMING_NO_FILE {
                    warn(&unmatched.stderr_warning());
                }
                unmatched_changed_files.push(unmatched);
            }
        }
        if let Some(warning) =
            warning_of_more_entries_naming_no_file(entries_that_end_like_a_migration)
        {
            warn(&warning);
        }
    }

    const CHANGESETS_OF_A_LIKELY_SINGLE_FILE_CHANGELOG: usize = 20;
    if !lint_all {
        for (file, count) in &changed_units_per_file {
            if *count >= CHANGESETS_OF_A_LIKELY_SINGLE_FILE_CHANGELOG {
                warn(&format!(
                    "Warning: {} changesets from '{}' matched as changed. \
                     If this is a single-file changelog, findings may include \
                     historical changesets. Consider using <include> with one \
                     changeset per file for accurate changed-file detection.",
                    count,
                    file.display()
                ));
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

fn replay_warning_line(displayed_file: &Path, warning: &ReplayWarningOfFile) -> String {
    format!(
        "Warning: {}:{}: {}",
        crate::output::normalize_path(displayed_file),
        warning.line(),
        warning.message()
    )
}

/// The warning for a catalog whose kept names no longer match its
/// tables ([`LintPipeline::name_index_drift`]): a fault of the linter that
/// no migration should be able to cause, said aloud so that it is never
/// carried silently into the findings.
fn name_index_drift_warning(drift: &str) -> String {
    let first_line = drift.lines().next().unwrap_or_default();
    format!(
        "Warning: internal error: {first_line}. Names the linter generated for unnamed \
         constraints and indexes may be wrong in this run. Please report this as a bug in \
         pg-migration-lint."
    )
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
pub struct LintedFiles {
    linted: usize,
    loaded: usize,
}

impl LintedFiles {
    /// The stderr line that reports the counts, so a run that linted no file
    /// is not mistaken for a clean one.
    pub fn summary(&self) -> String {
        format!(
            "pg-migration-lint: linted {} of {} migration file(s)",
            self.linted, self.loaded
        )
    }
}

/// How many changed files that name no file and end like a migration's path
/// get a warning line of their own
/// ([`ChangedFiles::entry_that_ends_like_a_migration`]). A list written
/// against the wrong directory has every entry warned about, and the list
/// may be a pull request's.
const MAX_WARNINGS_OF_ENTRIES_NAMING_NO_FILE: usize = 5;

/// The line that stands for the warnings beyond
/// [`MAX_WARNINGS_OF_ENTRIES_NAMING_NO_FILE`], or `None` when every one of
/// the `entries` got its own.
fn warning_of_more_entries_naming_no_file(entries: usize) -> Option<String> {
    let more = entries.checked_sub(MAX_WARNINGS_OF_ENTRIES_NAMING_NO_FILE)?;
    (more > 0).then(|| {
        format!(
            "Warning: {more} more changed file(s) match no migration in the same way and \
             were not linted."
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::MigrationHistory;

    fn lint_ignoring_warnings(
        history: MigrationHistory,
        config: &Config,
        directories: &RunDirectories,
        changed_files: Option<&ChangedFiles>,
    ) -> LintRun {
        lint_history(history, config, directories, changed_files, &mut |_| {})
    }

    fn findings_ignoring_warnings(
        history: MigrationHistory,
        config: &Config,
        directories: &RunDirectories,
        changed_files: Option<&ChangedFiles>,
    ) -> Vec<Finding> {
        lint_ignoring_warnings(history, config, directories, changed_files).findings
    }

    mod name_index_drift_warning_tests {
        use super::*;

        #[test]
        fn the_warning_gives_the_first_line_of_the_drift_and_asks_for_a_bug_report() {
            assert_eq!(
                name_index_drift_warning("the name index differs from the tables\nkept:\n{}"),
                "Warning: internal error: the name index differs from the tables. Names the linter \
                 generated for unnamed constraints and indexes may be wrong in this run. Please \
                 report this as a bug in pg-migration-lint."
            );
        }
    }

    mod repeated_findings_tests {
        use super::*;
        use crate::Severity;
        use crate::input::{MigrationUnit, TransactionMode};
        use crate::parser::{
            ColumnDef, CreateTable, DeleteFrom, QualifiedName, SourceSpan, TablePersistence,
            TypeName, UpdateTable,
        };
        use crate::{IrNode, Located};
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
                    is_hypertable: false,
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
                transaction_opt_out: crate::input::TransactionOptOut::ConfigSetting,
            }
        }

        fn timestamp_findings(history: MigrationHistory) -> Vec<Finding> {
            findings_ignoring_warnings(
                history,
                &Config::default(),
                &RunDirectories::from_env(),
                None,
            )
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
                        transaction_opt_out: crate::input::TransactionOptOut::ConfigSetting,
                    },
                ],
            };
            let changed_files =
                ChangedFiles::given_in_the_service_directory_of_a_checkout(&["V002.sql"]);

            let findings = findings_ignoring_warnings(
                history,
                &Config::default(),
                &RunDirectories::of_the_service_directory_of_a_checkout(),
                Some(&changed_files),
            );

            let row_changes: Vec<&Finding> = findings
                .iter()
                .filter(|f| f.rule_id == RuleId::Pgm302)
                .collect();
            assert_eq!(row_changes.len(), 1, "{row_changes:?}");
            let group = row_changes[0];
            assert_eq!(group.severity, Severity::Major);
            assert!(
                group
                    .message
                    .as_str()
                    .starts_with("UPDATE without a WHERE clause")
            );
            let first_words_of_the_other_messages: Vec<(usize, &str)> = group
                .additional_locations
                .iter()
                .map(|location| {
                    let first_word = location
                        .message
                        .as_str()
                        .split(' ')
                        .next()
                        .unwrap_or_default();
                    (location.start_line, first_word)
                })
                .collect();
            assert_eq!(
                first_words_of_the_other_messages,
                [(2, "DELETE"), (3, "UPDATE"), (4, "DELETE"), (5, "UPDATE")]
            );
        }
    }

    mod liquibase_changelog_tests {
        use super::*;
        use crate::input::liquibase_bridge::{parse_bridge_json, resolve_source_paths};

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
            findings_ignoring_warnings(history, &config, &RunDirectories::from_env(), None)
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

    mod changed_unit_tests {
        use super::*;
        use crate::input::{MigrationUnit, TransactionMode};
        use crate::parser::{ColumnDef, CreateTable, QualifiedName, TablePersistence, TypeName};
        use crate::{IrNode, Located};
        use std::path::Path;

        /// Builds a single-unit `MigrationHistory` at `source_file` containing
        /// one brand-new `CREATE TABLE` with a `timestamp` column -- reliably
        /// fires PGM101 ("timestamp without time zone") regardless of catalog
        /// history, since the check runs directly against the statement's own
        /// columns (see `column_type_check::check_column_types`), not against
        /// pre-existing catalog state.
        pub(super) fn history_with_a_finding(source_file: &str) -> MigrationHistory {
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
                span: crate::parser::SourceSpan::at(1, 1),
            };

            MigrationHistory {
                units: vec![MigrationUnit {
                    id: "001-create-events".to_string(),
                    statements: vec![statement],
                    source_file: PathBuf::from(source_file),
                    source_line_offset: 1,
                    changelog_file: None,
                    transaction_mode: TransactionMode::OneTransactionPerFile,
                    transaction_opt_out: crate::input::TransactionOptOut::ConfigSetting,
                }],
            }
        }

        pub(super) fn history_of_units_from(source_files: &[&str]) -> MigrationHistory {
            MigrationHistory {
                units: source_files
                    .iter()
                    .flat_map(|source_file| history_with_a_finding(source_file).units)
                    .collect(),
            }
        }

        pub(super) fn files_with_a_timestamp_finding(findings: &[Finding]) -> Vec<&str> {
            let mut files: Vec<&str> = findings
                .iter()
                .filter(|finding| finding.rule_id == RuleId::Pgm101)
                .filter_map(|finding| finding.file.to_str())
                .collect();
            files.sort_unstable();
            files
        }

        fn history_of_a_sql_file_named_by_a_changelog() -> MigrationHistory {
            let mut history = history_of_units_from(&[
                "db/changelog/001-create.xml",
                "db/changelog/sql/events.sql",
            ]);
            history.units[1].changelog_file = Some(PathBuf::from("db/changelog/002-events.xml"));
            history
        }

        #[rstest::rstest]
        #[case::the_sql_file("db/changelog/sql/events.sql")]
        #[case::the_changelog_that_names_it("db/changelog/002-events.xml")]
        #[case::the_changelog_from_the_repository_root("service/db/changelog/002-events.xml")]
        fn a_unit_of_a_sql_file_is_linted_when_that_file_or_its_changelog_is_changed(
            #[case] changed: &str,
        ) {
            let changed_files =
                ChangedFiles::given_in_the_service_directory_of_a_checkout(&[changed]);

            let run = lint_ignoring_warnings(
                history_of_a_sql_file_named_by_a_changelog(),
                &Config::default(),
                &RunDirectories::of_the_service_directory_of_a_checkout(),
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
            let changed_files = ChangedFiles::given_in_the_service_directory_of_a_checkout(&[
                "db/changelog/001-create.xml",
            ]);

            let run = lint_ignoring_warnings(
                history_of_a_sql_file_named_by_a_changelog(),
                &Config::default(),
                &RunDirectories::of_the_service_directory_of_a_checkout(),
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
            history.units[2].statements[0].span = crate::parser::SourceSpan::at(9, 9);
            let changed_files = ChangedFiles::given_in_the_service_directory_of_a_checkout(&[
                "db/changelog/sql/events.sql",
            ]);

            let run = lint_ignoring_warnings(
                history,
                &Config::default(),
                &RunDirectories::of_the_service_directory_of_a_checkout(),
                Some(&changed_files),
            );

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
            history.units[2].statements[0].span = crate::parser::SourceSpan::at(9, 9);
            let changed_files = ChangedFiles::given_in_the_service_directory_of_a_checkout(&[
                "db/changelog/002-events.xml",
            ]);

            let run = lint_ignoring_warnings(
                history,
                &Config::default(),
                &RunDirectories::of_the_service_directory_of_a_checkout(),
                Some(&changed_files),
            );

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
        fn a_changed_sql_file_does_not_have_a_changeset_of_the_same_id_in_another_changelog_linted()
        {
            let mut history = history_of_units_from(&[
                "db/changelog/001-create.xml",
                "db/changelog/sql/events.sql",
            ]);
            history.units[1].changelog_file = Some(PathBuf::from("db/changelog/002-events.xml"));
            let changed_files = ChangedFiles::given_in_the_service_directory_of_a_checkout(&[
                "db/changelog/sql/events.sql",
            ]);

            let run = lint_ignoring_warnings(
                history,
                &Config::default(),
                &RunDirectories::of_the_service_directory_of_a_checkout(),
                Some(&changed_files),
            );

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
            let changed_files = ChangedFiles::given_in_the_service_directory_of_a_checkout(&[
                "services/a/db/changelog/orders.xml",
                "./services/a/db/changelog/orders.xml",
                "service/services/a/db/changelog/orders.xml",
                "/checkout/service/services/a/db/changelog/orders.xml",
            ]);

            let run = lint_ignoring_warnings(
                history,
                &Config::default(),
                &RunDirectories::of_the_service_directory_of_a_checkout(),
                Some(&changed_files),
            );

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
            let changed_files = ChangedFiles::given_in_the_service_directory_of_a_checkout(&[
                "db/changelog/orders.xml",
            ]);

            let linted_files = lint_ignoring_warnings(
                history,
                &Config::default(),
                &RunDirectories::of_the_service_directory_of_a_checkout(),
                Some(&changed_files),
            )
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

            let findings =
                findings_ignoring_warnings(history, &config, &RunDirectories::from_env(), None);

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
    }

    mod changed_file_selection_tests {
        use super::changed_unit_tests::{files_with_a_timestamp_finding, history_of_units_from};
        use super::*;

        fn history_of_two_services_and_a_nested_one_with_an_orders_changelog_each()
        -> MigrationHistory {
            history_of_units_from(&[
                "db/changelog/orders.xml",
                "nested/db/changelog/orders.xml",
                "../sibling/db/changelog/orders.xml",
            ])
        }

        #[rstest::rstest]
        #[case::from_the_working_directory("db/changelog/orders.xml", "db/changelog/orders.xml")]
        #[case::from_the_repository_root(
            "service/db/changelog/orders.xml",
            "db/changelog/orders.xml"
        )]
        #[case::of_the_nested_service(
            "nested/db/changelog/orders.xml",
            "nested/db/changelog/orders.xml"
        )]
        #[case::of_the_nested_service_from_the_repository_root(
            "service/nested/db/changelog/orders.xml",
            "nested/db/changelog/orders.xml"
        )]
        #[case::of_the_sibling_service_from_the_repository_root(
            "sibling/db/changelog/orders.xml",
            "../sibling/db/changelog/orders.xml"
        )]
        #[case::of_the_sibling_service_through_the_parent_directory(
            "../sibling/db/changelog/orders.xml",
            "../sibling/db/changelog/orders.xml"
        )]
        #[case::of_the_sibling_service_as_an_absolute_path(
            "/checkout/sibling/db/changelog/orders.xml",
            "../sibling/db/changelog/orders.xml"
        )]
        #[case::with_dot_and_parent_directory_components(
            "./nested/../db/./changelog/orders.xml",
            "db/changelog/orders.xml"
        )]
        fn a_changed_entry_lints_only_the_file_it_names_among_files_whose_paths_end_alike(
            #[case] changed: &str,
            #[case] linted: &str,
        ) {
            let changed_files =
                ChangedFiles::given_in_the_service_directory_of_a_checkout(&[changed]);

            let run = lint_ignoring_warnings(
                history_of_two_services_and_a_nested_one_with_an_orders_changelog_each(),
                &Config::default(),
                &RunDirectories::of_the_service_directory_of_a_checkout(),
                Some(&changed_files),
            );

            assert_eq!(files_with_a_timestamp_finding(&run.findings), [linted]);
            assert_eq!(
                run.linted_files,
                LintedFiles {
                    linted: 1,
                    loaded: 3
                }
            );
        }

        #[rstest::rstest]
        #[case::the_end_of_two_migration_paths("changelog/orders.xml")]
        #[case::a_service_that_is_not_loaded("unloaded/db/changelog/orders.xml")]
        #[case::a_longer_path_that_ends_like_a_migration(
            "elsewhere/service/db/changelog/orders.xml"
        )]
        #[case::another_letter_case("db/changelog/Orders.xml")]
        #[case::a_bare_file_name("orders.xml")]
        #[case::from_the_repository_root_but_starting_with_dot_slash(
            "./service/db/changelog/orders.xml"
        )]
        #[case::outside_the_repository("../../elsewhere/db/changelog/orders.xml")]
        fn a_changed_entry_that_names_no_migration_file_lints_nothing(#[case] changed: &str) {
            let changed_files =
                ChangedFiles::given_in_the_service_directory_of_a_checkout(&[changed]);

            let run = lint_ignoring_warnings(
                history_of_two_services_and_a_nested_one_with_an_orders_changelog_each(),
                &Config::default(),
                &RunDirectories::of_the_service_directory_of_a_checkout(),
                Some(&changed_files),
            );

            assert_eq!(
                files_with_a_timestamp_finding(&run.findings),
                Vec::<&str>::new()
            );
            assert_eq!(
                run.linted_files,
                LintedFiles {
                    linted: 0,
                    loaded: 3
                }
            );
        }

        #[rstest::rstest]
        #[case::relative_names_one_from_each_directory(
            "db/changelog/orders.xml",
            &["/checkout/db/changelog/orders.xml", "db/changelog/orders.xml"]
        )]
        #[case::dot_slash_names_the_one_under_the_working_directory(
            "./db/changelog/orders.xml",
            &["db/changelog/orders.xml"]
        )]
        #[case::absolute_names_itself(
            "/checkout/db/changelog/orders.xml",
            &["/checkout/db/changelog/orders.xml"]
        )]
        fn with_a_migration_of_the_same_path_under_the_working_directory_and_the_repository_root(
            #[case] changed: &str,
            #[case] linted: &[&str],
        ) {
            let history = history_of_units_from(&[
                "db/changelog/orders.xml",
                "/checkout/db/changelog/orders.xml",
            ]);
            let changed_files =
                ChangedFiles::given_in_the_service_directory_of_a_checkout(&[changed]);

            let run = lint_ignoring_warnings(
                history,
                &Config::default(),
                &RunDirectories::of_the_service_directory_of_a_checkout(),
                Some(&changed_files),
            );

            assert_eq!(files_with_a_timestamp_finding(&run.findings), linted);
        }

        #[test]
        fn a_changed_entry_cut_short_of_a_migration_files_path_is_warned_about_and_not_linted() {
            let changed_files = ChangedFiles::given_in_the_service_directory_of_a_checkout(&[
                "changelog/orders.xml",
            ]);

            let run = lint_ignoring_warnings(
                history_of_two_services_and_a_nested_one_with_an_orders_changelog_each(),
                &Config::default(),
                &RunDirectories::of_the_service_directory_of_a_checkout(),
                Some(&changed_files),
            );

            let warnings: Vec<&str> = run
                .unmatched_changed_files
                .iter()
                .map(UnmatchedChangedFile::message)
                .collect();
            assert_eq!(
                warnings,
                [
                    "changed file 'changelog/orders.xml' matches no migration, so it was not \
                     linted. No file is at that path from the working directory \
                     '/checkout/service' or the repository root '/checkout'. The migration \
                     'db/changelog/orders.xml' ends the same way. If you meant it, write \
                     'db/changelog/orders.xml' or its absolute path. A deleted file needs no \
                     linting."
                ]
            );
        }
    }

    mod warning_tests {
        use super::changed_unit_tests::history_of_units_from;
        use super::*;
        use crate::input::{RawMigrationUnit, TransactionMode};

        fn history_of_a_file_with_a_typo_then_an_orders_changelog() -> MigrationHistory {
            let with_a_typo = RawMigrationUnit {
                id: "V001__notes.sql".to_string(),
                sql: "ALTER TABLE notes ADD COLUM b text;".to_string(),
                source_file: PathBuf::from("migrations/V001__notes.sql"),
                source_line_offset: 1,
                changelog_file: None,
                transaction_mode: TransactionMode::OneTransactionPerFile,
            }
            .into_migration_unit();
            let mut history = history_of_units_from(&["db/changelog/orders.xml"]);
            history.units.insert(0, with_a_typo);
            history
        }

        #[test]
        fn warnings_are_handed_over_in_the_order_they_arise_and_the_unmatched_file_is_returned() {
            let changed_files = ChangedFiles::given_in_the_service_directory_of_a_checkout(&[
                "changelog/orders.xml",
            ]);
            let mut warnings: Vec<String> = Vec::new();

            let run = lint_history(
                history_of_a_file_with_a_typo_then_an_orders_changelog(),
                &Config::default(),
                &RunDirectories::of_the_service_directory_of_a_checkout(),
                Some(&changed_files),
                &mut |warning| warnings.push(warning.to_string()),
            );

            let of_the_unmatched_file: Vec<String> = run
                .unmatched_changed_files
                .iter()
                .map(UnmatchedChangedFile::stderr_warning)
                .collect();
            assert_eq!(of_the_unmatched_file.len(), 1, "{warnings:?}");
            assert_eq!(warnings.len(), 2, "{warnings:?}");
            assert!(
                warnings[0].starts_with(
                    "Warning: 'migrations/V001__notes.sql' line 1: statement fails to parse"
                ),
                "{warnings:?}"
            );
            assert_eq!(warnings[1], of_the_unmatched_file[0]);
        }

        #[test]
        fn the_warning_for_a_replayed_file_names_it_without_the_configured_strip_prefix() {
            let changed_files = ChangedFiles::given_in_the_service_directory_of_a_checkout(&[
                "db/changelog/orders.xml",
            ]);
            let mut config = Config::default();
            config.output.strip_prefix = Some("migrations/".to_string());
            let mut warnings: Vec<String> = Vec::new();

            lint_history(
                history_of_a_file_with_a_typo_then_an_orders_changelog(),
                &config,
                &RunDirectories::of_the_service_directory_of_a_checkout(),
                Some(&changed_files),
                &mut |warning| warnings.push(warning.to_string()),
            );

            let about_the_replayed_file: Vec<&String> = warnings
                .iter()
                .filter(|warning| warning.contains("statement fails to parse"))
                .collect();
            assert_eq!(about_the_replayed_file.len(), 1, "{warnings:?}");
            assert!(
                about_the_replayed_file[0].starts_with("Warning: 'V001__notes.sql' line 1: "),
                "{warnings:?}"
            );
        }

        fn warnings_of_linting_the_file_with_a_typo(config: &Config) -> Vec<String> {
            let mut history = history_of_a_file_with_a_typo_then_an_orders_changelog();
            history.units.truncate(1);
            let changed_files = ChangedFiles::given_in_the_service_directory_of_a_checkout(&[
                "migrations/V001__notes.sql",
            ]);
            let mut warnings: Vec<String> = Vec::new();

            lint_history(
                history,
                config,
                &RunDirectories::of_the_service_directory_of_a_checkout(),
                Some(&changed_files),
                &mut |warning| warnings.push(warning.to_string()),
            );

            warnings
                .into_iter()
                .filter(|warning| warning.contains("fails to parse"))
                .collect()
        }

        #[test]
        fn a_changed_file_with_a_statement_that_fails_to_parse_is_warned_about_when_pgm902_is_disabled()
         {
            let mut config = Config::default();
            config.rules.disabled = vec![RuleId::Pgm902];
            config.output.strip_prefix = Some("migrations/".to_string());

            assert_eq!(
                warnings_of_linting_the_file_with_a_typo(&config),
                [
                    "Warning: 'V001__notes.sql' line 1: statement fails to parse (syntax error \
                     at or near \"text\"). It is not linted and not replayed, so the statements \
                     and migrations after it are linted as if it changed nothing. PGM902 is \
                     disabled, so this is not a finding."
                ]
            );
        }

        #[test]
        fn a_changed_file_with_a_statement_that_fails_to_parse_is_not_warned_about_when_pgm902_runs()
         {
            assert_eq!(
                warnings_of_linting_the_file_with_a_typo(&Config::default()),
                Vec::<String>::new()
            );
        }

        fn sql_file(file: &str, sql: &str) -> MigrationUnit<crate::parser::QualifiedName> {
            RawMigrationUnit {
                id: file.to_string(),
                sql: sql.to_string(),
                source_file: PathBuf::from(file),
                source_line_offset: 1,
                changelog_file: None,
                transaction_mode: TransactionMode::OneTransactionPerFile,
            }
            .into_migration_unit()
        }

        fn history_creating_orders_twice() -> MigrationHistory {
            MigrationHistory {
                units: vec![
                    sql_file(
                        "migrations/V001__orders.sql",
                        "CREATE TABLE orders (id bigint PRIMARY KEY);",
                    ),
                    sql_file(
                        "migrations/V002__orders_again.sql",
                        "-- Orders, again.\n\nCREATE TABLE IF NOT EXISTS orders (\n    id bigint PRIMARY KEY,\n    placed_at timestamp\n);\n",
                    ),
                ],
            }
        }

        const ORDERS_CREATED_AGAIN_ON_LINE_3: &str = "Warning: V002__orders_again.sql:3: CREATE \
             TABLE IF NOT EXISTS `orders` skipped: table already exists in catalog. The \
             migration chain may be inconsistent.";

        fn config_stripping_the_migrations_directory() -> Config {
            let mut config = Config::default();
            config.output.strip_prefix = Some("migrations/".to_string());
            config
        }

        fn replay_warnings(warnings: &[String]) -> Vec<&str> {
            warnings
                .iter()
                .map(String::as_str)
                .filter(|warning| warning.contains(": CREATE "))
                .collect()
        }

        #[test]
        fn a_replay_warning_of_a_linted_file_starts_with_the_file_and_line_its_finding_is_reported_at()
         {
            let config = config_stripping_the_migrations_directory();
            let directories = RunDirectories::of_the_service_directory_of_a_checkout();
            let mut warnings: Vec<String> = Vec::new();

            let run = lint_history(
                history_creating_orders_twice(),
                &config,
                &directories,
                None,
                &mut |warning| warnings.push(warning.to_string()),
            );

            assert_eq!(replay_warnings(&warnings), [ORDERS_CREATED_AGAIN_ON_LINE_3]);
            let timestamp_findings: Vec<String> = run
                .findings
                .iter()
                .filter(|finding| finding.rule_id == RuleId::Pgm101)
                .map(|finding| {
                    let file = report_path(
                        &finding.file,
                        Some(directories.working_dir()),
                        config.output.strip_prefix.as_deref(),
                    );
                    format!("{}:{}", file.display(), finding.start_line)
                })
                .collect();
            assert_eq!(timestamp_findings, ["V002__orders_again.sql:3"]);
        }

        #[test]
        fn a_replay_warning_of_a_file_that_is_only_replayed_names_its_file_and_line_too() {
            let changed_files = ChangedFiles::given_in_the_service_directory_of_a_checkout(&[
                "migrations/V001__orders.sql",
            ]);
            let mut warnings: Vec<String> = Vec::new();

            lint_history(
                history_creating_orders_twice(),
                &config_stripping_the_migrations_directory(),
                &RunDirectories::of_the_service_directory_of_a_checkout(),
                Some(&changed_files),
                &mut |warning| warnings.push(warning.to_string()),
            );

            assert_eq!(replay_warnings(&warnings), [ORDERS_CREATED_AGAIN_ON_LINE_3]);
        }

        const BRIDGE_OUTPUT_OF_A_CHANGESET_AT_LINE_9_AND_A_SQL_FILE: &str = r#"[
            {"changeset_id": "orders", "xml_file": "db/changelog.xml", "xml_line": 9,
             "sql": "CREATE TABLE orders (id bigint PRIMARY KEY);\nCREATE TABLE orders (id bigint PRIMARY KEY, placed_at timestamp);"},
            {"changeset_id": "index", "xml_file": "db/changelog.xml", "xml_line": 14,
             "sql_file": "db/sql/index.sql",
             "sql": "\n\nCREATE INDEX orders_pkey\n    ON orders (id);"}
        ]"#;

        #[test]
        fn a_replay_warning_of_a_liquibase_unit_names_the_line_of_the_changelog_or_of_the_sql_file_as_findings_do()
         {
            let history = MigrationHistory {
                units: crate::input::liquibase_bridge::parse_bridge_json(
                    BRIDGE_OUTPUT_OF_A_CHANGESET_AT_LINE_9_AND_A_SQL_FILE,
                )
                .expect("bridge json")
                .into_iter()
                .map(RawMigrationUnit::into_migration_unit)
                .collect(),
            };
            let mut warnings: Vec<String> = Vec::new();

            let run = lint_history(
                history,
                &Config::default(),
                &RunDirectories::of_the_service_directory_of_a_checkout(),
                None,
                &mut |warning| warnings.push(warning.to_string()),
            );

            assert_eq!(
                replay_warnings(&warnings),
                [
                    "Warning: db/changelog.xml:10: CREATE TABLE `orders` overwrites existing \
                     table in catalog. The table may have been dropped outside tracked \
                     migrations, or this is a duplicate definition.",
                    "Warning: db/sql/index.sql:3: CREATE INDEX `orders_pkey` skipped: a relation \
                     of that name already exists in catalog. The migration chain may be \
                     inconsistent."
                ]
            );
            let timestamp_findings: Vec<(&std::path::Path, usize)> = run
                .findings
                .iter()
                .filter(|finding| finding.rule_id == RuleId::Pgm101)
                .map(|finding| (finding.file.as_path(), finding.start_line))
                .collect();
            assert_eq!(
                timestamp_findings,
                [(std::path::Path::new("db/changelog.xml"), 10)]
            );
        }

        #[test]
        fn a_configured_path_that_is_not_read_from_is_warned_about_before_any_other_warning() {
            let mut config = Config::default();
            config.migrations.paths = vec![PathBuf::from("/proc")];
            let mut warnings: Vec<String> = Vec::new();

            lint_history(
                history_of_units_from(&["db/changelog/orders.xml"]),
                &config,
                &RunDirectories::of_the_service_directory_of_a_checkout(),
                None,
                &mut |warning| warnings.push(warning.to_string()),
            );

            let first = warnings.first().map(String::as_str).unwrap_or_default();
            assert!(
                first.starts_with("Warning: ") && first.contains("/proc"),
                "{warnings:?}"
            );
            assert!(
                first.ends_with("; no suppression comment is read"),
                "{warnings:?}"
            );
        }

        #[test]
        fn a_changed_file_that_cannot_be_read_for_suppression_comments_is_warned_about() {
            let mut warnings: Vec<String> = Vec::new();

            lint_history(
                history_of_units_from(&["db/changelog/orders.xml"]),
                &Config::default(),
                &RunDirectories::of_the_service_directory_of_a_checkout(),
                None,
                &mut |warning| warnings.push(warning.to_string()),
            );

            assert_eq!(
                warnings,
                [
                    "Warning: could not read 'db/changelog/orders.xml' for suppression comments: \
                  No such file or directory (os error 2)"
                ]
            );
        }
    }
}
