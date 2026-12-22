//! Migration loading from different input formats
//!
//! Supports SQL files, goose SQL files and Liquibase XML changesets.

use crate::message::Code;
use crate::names::ResolvedName;
use crate::neutralise::{on_one_line, path_on_one_line};
use crate::parser::ir::{IrNode, Located, ParseFailureExtent, QualifiedName};
use std::path::{Path, PathBuf};
use strum::VariantArray;
use strum_macros::{IntoStaticStr, VariantArray};
use thiserror::Error;

pub mod bounded_child;
pub mod child_environment;
pub mod goose;
pub mod liquibase_bridge;
pub mod liquibase_search_paths;
pub mod project_files;
pub mod sql;

/// The text of a source file without the UTF-8 byte order mark that some
/// editors write at its start, which the SQL parser rejects. The mark holds
/// no line break, so line numbers in the returned text are those of the file.
pub fn without_byte_order_mark(source: &str) -> &str {
    source.strip_prefix('\u{feff}').unwrap_or(source)
}

/// How a migration unit's statements reach PostgreSQL, which decides the
/// transaction each of them runs in.
///
/// `TransactionWindows` (`src/rules/transaction_window.rs`) turns a unit's
/// mode into the transactions its statements share.
///
/// The variants are the only list of the values `[migrations]
/// transaction_mode` accepts: each is written there by its
/// [`config_value`](Self::config_value).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, VariantArray, IntoStaticStr)]
#[strum(serialize_all = "snake_case")]
pub enum TransactionMode {
    /// The runner opens no transaction and sends the whole file as one
    /// simple-protocol query, as golang-migrate does by default.
    ///
    /// PostgreSQL runs a query of one statement outside a transaction block.
    /// It runs a query of two or more statements in an implicit transaction
    /// block, the first statement included, whatever `BEGIN` the file holds.
    /// A `COMMIT` or `ROLLBACK` in the file ends that block, and the
    /// statements after it run in a new one, also when only one follows
    /// (`verify/lock-tests/tests/migration_file_transaction_modes.rs`;
    /// `verify/lock-tests/tests/pgm003_concurrently_after_commit.rs` has the
    /// `COMMIT` that ends a transaction with work in it).
    OneQueryPerFile,

    /// The runner opens no transaction and sends each statement as a query of
    /// its own, as golang-migrate does with `x-multi-statement=true`,
    /// Liquibase does for a changeset with `runInTransaction="false"` and
    /// goose does for a file with `-- +goose NO TRANSACTION`.
    ///
    /// PostgreSQL runs each statement in a transaction of its own, unless the
    /// file opens a transaction block with `BEGIN`: the statements from there
    /// through the `COMMIT` or `ROLLBACK` that ends it share that block
    /// (`verify/lock-tests/tests/migration_file_transaction_modes.rs`).
    OneStatementAtATime,

    /// The runner opens a transaction and runs the unit's statements in it:
    /// a plain SQL file under a runner that wraps each file, a Liquibase
    /// changeset without `runInTransaction="false"`, or a goose file without
    /// `-- +goose NO TRANSACTION`.
    ///
    /// No statement runs outside a transaction block, a unit of one statement
    /// included. A `BEGIN` in the unit does nothing, as a transaction is
    /// already open. A `COMMIT` or `ROLLBACK` in the unit ends the runner's
    /// transaction, and the statements after it run in a new one.
    OneTransactionPerFile,
}

impl TransactionMode {
    /// The mode plain SQL files get when the config has no `[migrations]
    /// transaction_mode`: golang-migrate as it ships. Where it is wrong for
    /// the runner, PGM003 reports a `CONCURRENTLY` statement in a file of
    /// several statements, and its message names the setting to write. The
    /// exception is a file holding one `CONCURRENTLY` statement, which is not
    /// reported: that is wrong for a runner that wraps each file in a
    /// transaction, where the statement fails.
    pub const DEFAULT_FOR_PLAIN_SQL: Self = Self::OneQueryPerFile;

    /// The mode as `[migrations] transaction_mode` writes it, such as
    /// `one_query_per_file`.
    pub fn config_value(self) -> &'static str {
        self.into()
    }

    /// The mode `[migrations] transaction_mode = "<value>"` names, or `None`
    /// when `value` is none of the [`config_values`](Self::config_values).
    pub fn from_config_value(value: &str) -> Option<Self> {
        Self::VARIANTS
            .iter()
            .copied()
            .find(|mode| mode.config_value() == value)
    }

    /// Every value `[migrations] transaction_mode` accepts.
    pub fn config_values() -> Vec<&'static str> {
        Self::VARIANTS
            .iter()
            .map(|mode| mode.config_value())
            .collect()
    }

    /// The mode a `run_in_transaction` boolean stands for, as the Liquibase
    /// bridge reports it per changeset and as tests write the two modes 2.x
    /// had: `true` is
    /// [`OneTransactionPerFile`](Self::OneTransactionPerFile), `false` is
    /// [`OneStatementAtATime`](Self::OneStatementAtATime).
    pub fn from_run_in_transaction(run_in_transaction: bool) -> Self {
        if run_in_transaction {
            Self::OneTransactionPerFile
        } else {
            Self::OneStatementAtATime
        }
    }
}

/// How the author of a migration unit tells the migration tool to run it
/// outside a transaction. PGM003 picks its advice by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransactionOptOut {
    /// An attribute of the unit's changeset: Liquibase's
    /// `runInTransaction="false"`.
    ChangesetAttribute,
    /// A setting for the whole run: `[migrations] transaction_mode`, for
    /// plain SQL files.
    ConfigSetting,
    /// A line in the unit's own file, such as goose's
    /// `-- +goose NO TRANSACTION`.
    FileAnnotation {
        /// The migration tool's name, as messages write it.
        tool: &'static str,
        /// The line to add to the file, which messages show as code.
        annotation: Code,
    },
}

/// A single migration unit: one changeset (Liquibase) or one file (go-migrate).
///
/// Generic over the IR's name type like [`IrNode`]: loaders produce
/// `MigrationUnit<QualifiedName>`, and `normalize::resolve_units` turns those
/// into the default resolved form that replay and the rules consume.
#[derive(Debug, Clone)]
pub struct MigrationUnit<N = ResolvedName> {
    /// Identifier for ordering/logging. Changeset ID or filename.
    pub id: String,

    /// The SQL statements as IR nodes with source locations.
    pub statements: Vec<Located<IrNode<N>>>,

    /// The source file to report findings against.
    pub source_file: PathBuf,

    /// Line offset in the source file where this unit starts.
    /// For raw SQL files this is 1. For Liquibase XML, it's the `<changeSet>` line.
    pub source_line_offset: usize,

    /// The Liquibase changelog file whose changeset names `source_file`,
    /// when the unit's SQL is in a file of its own: the file of a `sqlFile`
    /// change, or of a `createProcedure` or `createView` written with
    /// `path` (bridge only). The unit is linted when either file is a
    /// changed file, and it counts as a unit of the changelog wherever units
    /// of one file are judged together ([`MigrationUnit::migration_file`]).
    /// `None` for every other unit, whose changeset, if it has one, is
    /// written in `source_file`.
    pub changelog_file: Option<PathBuf>,

    /// How this unit's statements reach PostgreSQL.
    /// Liquibase: derived from the changeset's runInTransaction attribute.
    /// Plain SQL files: `[migrations] transaction_mode`.
    /// goose files: whether the file holds `-- +goose NO TRANSACTION`.
    pub transaction_mode: TransactionMode,

    /// How the unit's author gets it run outside a transaction.
    pub transaction_opt_out: TransactionOptOut,
}

impl<N> MigrationUnit<N> {
    /// The file of the migration history the unit is part of: the changelog
    /// that names its SQL file (`changelog_file`), else `source_file`.
    ///
    /// Units are "of the same file" when this is the same, which is what
    /// decides where a file's history ends (PGM501 judges a foreign key
    /// there) and which units make up one changeset. Findings are still
    /// reported in `source_file`.
    pub fn migration_file(&self) -> &Path {
        self.changelog_file.as_deref().unwrap_or(&self.source_file)
    }

    /// Whether `self` and `other`, units that follow one another in the
    /// history, are parts of one Liquibase changeset: the bridge gives each
    /// part the changeset's id, and both are of the same changelog. A
    /// changeset has several parts when it runs SQL from a file of its own
    /// (`changelog_file`) next to other changes.
    ///
    /// The author is not compared, as a unit does not keep it. Two
    /// changesets written one after the other in one changelog with the same
    /// id and different authors count as one.
    pub fn is_part_of_the_changeset_of(&self, other: &Self) -> bool {
        self.id == other.id && self.migration_file() == other.migration_file()
    }

    /// The stderr warning for a unit that is replayed without being linted
    /// and holds a statement that fails to parse, or `None` when every
    /// statement parsed. `displayed_file` is the unit's source file as the
    /// reports write it.
    ///
    /// A changed unit gets a PGM902 finding per such statement instead, or
    /// [`Self::parse_failure_warning_of_a_changed_unit`] when PGM902 is
    /// disabled. A unit of the history gets no finding, so that a file
    /// merged long ago does not fail every later run.
    pub fn parse_failure_warning(&self, displayed_file: &Path) -> Option<String> {
        self.parse_failure_warning_saying(
            displayed_file,
            "It is not replayed, so later migrations are linted as if it changed nothing.",
            "None of it is replayed, so later migrations are linted as if it changed nothing.",
            "",
        )
    }

    /// The stderr warning for a changed unit that holds a statement that
    /// fails to parse while PGM902 is disabled, or `None` when every
    /// statement parsed. `displayed_file` is the unit's source file as the
    /// reports write it.
    ///
    /// It says what the PGM902 finding would have said: the statement is
    /// not linted either, and the statements after it in the unit are
    /// linted without it too.
    pub fn parse_failure_warning_of_a_changed_unit(&self, displayed_file: &Path) -> Option<String> {
        self.parse_failure_warning_saying(
            displayed_file,
            "It is not linted and not replayed, so the statements and migrations after it are \
             linted as if it changed nothing.",
            "None of it is linted or replayed, so later migrations are linted as if it changed \
             nothing.",
            " PGM902 is disabled, so this is not a finding.",
        )
    }

    fn parse_failure_warning_saying(
        &self,
        displayed_file: &Path,
        effect_of_a_statement: &str,
        effect_of_an_unsplit_source: &str,
        ending: &str,
    ) -> Option<String> {
        let mut failures = self.statements.iter().filter_map(|stmt| match &stmt.node {
            IrNode::Unparseable {
                parse_error: Some(failure),
                ..
            } => Some((stmt.span.start_line, failure)),
            _ => None,
        });
        let (line, failure) = failures.next()?;
        let file = displayed_file.display();
        let error = &failure.error;
        Some(match failure.extent {
            ParseFailureExtent::UnsplitSource => format!(
                "Warning: '{file}' line {line}: migration cannot be split into statements \
                 ({error}). {effect_of_an_unsplit_source}{ending}"
            ),
            ParseFailureExtent::FileRejectedByItsTool => format!(
                "Warning: '{file}' line {line}: {error}. {effect_of_an_unsplit_source}{ending}"
            ),
            ParseFailureExtent::Statement => {
                let others = match failures.count() {
                    0 => String::new(),
                    1 => " 1 more statement of it fails to parse.".to_string(),
                    more => format!(" {more} more statements of it fail to parse."),
                };
                format!(
                    "Warning: '{file}' line {line}: statement fails to parse ({error}). \
                     {effect_of_a_statement}{others}{ending}"
                )
            }
        })
    }
}

/// An ordered sequence of migration units representing the full history,
/// as the loaders produce it: parsed, not yet normalized.
///
/// It holds forward migrations only. `sql::SqlLoader::load` leaves out down
/// migration files, `goose::GooseLoader` the down section of each file, and
/// the Liquibase loader reads no rollback SQL.
#[derive(Debug)]
pub struct MigrationHistory {
    pub units: Vec<MigrationUnit<QualifiedName>>,
}

/// Raw migration unit with unparsed SQL text. Used by the Liquibase loader
/// as an intermediate step before SQL parsing.
#[derive(Debug, Clone)]
pub struct RawMigrationUnit {
    /// Changeset identifier (e.g., "20240315-1").
    pub id: String,

    /// The raw SQL text extracted from or generated by the changeset.
    pub sql: String,

    /// The source file this unit came from.
    pub source_file: PathBuf,

    /// Line offset in the source file where this unit starts.
    pub source_line_offset: usize,

    /// The Liquibase changelog file whose changeset names `source_file`,
    /// when the unit's SQL is in a file of its own: the file of a `sqlFile`
    /// change, or of a `createProcedure` or `createView` written with
    /// `path` (bridge only). The unit is linted when either file is a
    /// changed file. `None` for every other unit, whose changeset, if it has
    /// one, is written in `source_file`.
    pub changelog_file: Option<PathBuf>,

    /// How this unit's statements reach PostgreSQL.
    pub transaction_mode: TransactionMode,
}

impl RawMigrationUnit {
    /// Parse the raw SQL into IR and produce a `MigrationUnit`.
    ///
    /// Uses the pg_query parser to convert the SQL text into IR nodes.
    /// Adjusts statement line numbers by `source_line_offset` so that
    /// findings point to the correct line in the original file (e.g., the
    /// XML line for Liquibase changesets). For raw SQL files the offset
    /// is 1, making this a no-op.
    pub fn into_migration_unit(self) -> MigrationUnit<QualifiedName> {
        let mut statements = crate::parser::pg_query::parse_sql(&self.sql);

        // Shift line numbers so they are absolute within the source file.
        // The parser returns 1-based lines relative to the SQL snippet;
        // source_line_offset is the 1-based line where the snippet starts.
        if self.source_line_offset > 1 {
            let delta = self.source_line_offset - 1;
            for stmt in &mut statements {
                stmt.span.start_line += delta;
                stmt.span.end_line += delta;
            }
        }

        MigrationUnit {
            id: self.id,
            statements,
            source_file: self.source_file,
            source_line_offset: self.source_line_offset,
            changelog_file: self.changelog_file,
            transaction_mode: self.transaction_mode,
            transaction_opt_out: TransactionOptOut::ChangesetAttribute,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sql_file_unit(sql: &str) -> MigrationUnit<QualifiedName> {
        RawMigrationUnit {
            id: "V002__notes.sql".to_string(),
            sql: sql.to_string(),
            source_file: PathBuf::from("migrations/V002__notes.sql"),
            source_line_offset: 1,
            changelog_file: None,
            transaction_mode: TransactionMode::OneQueryPerFile,
        }
        .into_migration_unit()
    }

    #[test]
    fn a_unit_whose_statements_all_parse_has_no_parse_failure_warning() {
        let unit = sql_file_unit("CREATE TABLE notes (id bigint);\nDO $$ BEGIN NULL; END $$;");

        assert_eq!(unit.parse_failure_warning(&unit.source_file), None);
    }

    #[test]
    fn the_parse_failure_warning_names_the_file_the_line_and_the_parser_error() {
        let unit =
            sql_file_unit("CREATE TABLE notes (id bigint);\nALTER TABLE notes ADD COLUM b text;");

        assert_eq!(
            unit.parse_failure_warning(&unit.source_file).as_deref(),
            Some(
                "Warning: 'migrations/V002__notes.sql' line 2: statement fails to parse \
                 (syntax error at or near \"text\"). It is not replayed, so later migrations \
                 are linted as if it changed nothing."
            )
        );
    }

    #[rstest::rstest]
    #[case::two(
        "SELEC 1;\nDROP TABLE a;\nSELEC 2;",
        " 1 more statement of it fails to parse."
    )]
    #[case::three(
        "SELEC 1;\nSELEC 2;\nSELEC 3;",
        " 2 more statements of it fail to parse."
    )]
    fn the_parse_failure_warning_is_for_the_first_failure_and_counts_the_others(
        #[case] sql: &str,
        #[case] expected_ending: &str,
    ) {
        let warning = sql_file_unit(sql)
            .parse_failure_warning(Path::new("db/V002__notes.sql"))
            .expect("the unit has statements that fail to parse");

        assert!(
            warning.starts_with("Warning: 'db/V002__notes.sql' line 1: "),
            "{warning}"
        );
        assert!(warning.ends_with(expected_ending), "{warning}");
    }

    #[test]
    fn the_parse_failure_warning_of_an_unsplittable_file_says_none_of_it_is_replayed() {
        let unit = sql_file_unit(
            "-- notes\nCREATE TABLE notes (id bigint);\nCOMMENT ON TABLE notes IS 'oops;\n",
        );

        assert_eq!(
            unit.parse_failure_warning(&unit.source_file).as_deref(),
            Some(
                "Warning: 'migrations/V002__notes.sql' line 2: migration cannot be split into \
                 statements (unterminated quoted string at or near \"'oops; \"). None of it is \
                 replayed, so later migrations are linted as if it changed nothing."
            )
        );
    }

    #[test]
    fn a_liquibase_changeset_that_fails_to_parse_is_located_from_its_changeset_line() {
        let unit = raw_unit(
            "DELETE FROM members WHERE branch_id = ${closedBranchId};\nDELETE FROM branches WHERE id = ${closedBranchId};",
            6,
        )
        .into_migration_unit();

        let failures: Vec<(usize, Option<&str>)> = unit
            .statements
            .iter()
            .map(|stmt| match &stmt.node {
                IrNode::Unparseable { parse_error, .. } => (
                    stmt.span.start_line,
                    parse_error.as_ref().map(|failure| failure.error.as_str()),
                ),
                other => panic!("expected a statement that fails to parse, got {other:?}"),
            })
            .collect();
        assert_eq!(
            failures,
            [
                (6, Some("syntax error at or near \"$\"")),
                (7, Some("syntax error at or near \"$\"")),
            ]
        );
    }

    /// Helper: build a `RawMigrationUnit` with the given SQL and line offset.
    fn raw_unit(sql: &str, offset: usize) -> RawMigrationUnit {
        RawMigrationUnit {
            id: "test".to_string(),
            sql: sql.to_string(),
            source_file: PathBuf::from("test.sql"),
            source_line_offset: offset,
            changelog_file: None,
            transaction_mode: TransactionMode::OneTransactionPerFile,
        }
    }

    #[test]
    fn a_leading_byte_order_mark_is_removed() {
        assert_eq!(without_byte_order_mark("\u{feff}SELECT 1;"), "SELECT 1;");
    }

    #[test]
    fn text_without_a_byte_order_mark_is_returned_unchanged() {
        assert_eq!(without_byte_order_mark("SELECT 1;"), "SELECT 1;");
        assert_eq!(without_byte_order_mark(""), "");
    }

    #[test]
    fn a_byte_order_mark_after_the_start_is_kept() {
        assert_eq!(
            without_byte_order_mark("SELECT '\u{feff}';"),
            "SELECT '\u{feff}';"
        );
    }

    /// With offset == 1 the parser's 1-based lines are already absolute,
    /// so no adjustment must happen.
    /// Kills the `>=` mutant (which would adjust at offset=1) and the `<`
    /// mutant (which would also adjust at offset=1).
    #[test]
    fn test_offset_one_no_adjustment() {
        let unit = raw_unit("CREATE TABLE t (id int);\n", 1).into_migration_unit();
        assert!(
            !unit.statements.is_empty(),
            "parser should produce at least one statement"
        );
        let span = &unit.statements[0].span;
        assert_eq!(
            span.start_line, 1,
            "start_line must stay 1 when offset is 1"
        );
        assert_eq!(span.end_line, 1, "end_line must stay 1 when offset is 1");
    }

    /// With offset > 1 (here 10), lines must shift by offset - 1 = 9.
    /// A statement originally on line 1 becomes line 10.
    /// Kills arithmetic mutants: `-` vs `+` in `offset - 1`,
    /// `+=` vs `-=`/`*=` in the delta application.
    #[test]
    fn test_offset_greater_than_one() {
        let unit = raw_unit("CREATE TABLE t (id int);\n", 10).into_migration_unit();
        assert!(!unit.statements.is_empty());
        let span = &unit.statements[0].span;
        // Parser returns line 1; delta = 10 - 1 = 9; result = 1 + 9 = 10
        assert_eq!(span.start_line, 10, "start_line should be shifted by 9");
        assert_eq!(span.end_line, 10, "end_line should be shifted by 9");
    }

    /// With offset == 2, delta = 1. A statement on line 1 becomes line 2.
    /// This kills the `==` mutant for `self.source_line_offset > 1`:
    /// if the condition were `== 1` it would NOT fire for offset=2,
    /// leaving lines unadjusted.
    #[test]
    fn test_offset_two_boundary() {
        let unit = raw_unit("CREATE TABLE t (id int);\n", 2).into_migration_unit();
        assert!(!unit.statements.is_empty());
        let span = &unit.statements[0].span;
        assert_eq!(span.start_line, 2, "start_line should be shifted by 1");
        assert_eq!(span.end_line, 2, "end_line should be shifted by 1");
    }

    /// With offset == 0, the condition `> 1` is false, so no adjustment.
    /// This confirms the guard works for offset < 1 as well.
    #[test]
    fn test_offset_zero_no_adjustment() {
        let unit = raw_unit("CREATE TABLE t (id int);\n", 0).into_migration_unit();
        assert!(!unit.statements.is_empty());
        let span = &unit.statements[0].span;
        assert_eq!(
            span.start_line, 1,
            "start_line must stay 1 when offset is 0"
        );
        assert_eq!(span.end_line, 1, "end_line must stay 1 when offset is 0");
    }

    /// Multi-line SQL: verify both start_line and end_line are adjusted
    /// independently. A CREATE TABLE spanning lines 1-3 with offset=5
    /// should become lines 5-7.
    #[test]
    fn test_offset_multiline_statement() {
        let sql = "CREATE TABLE t (\n  id int,\n  name text\n);\n";
        let unit = raw_unit(sql, 5).into_migration_unit();
        assert!(!unit.statements.is_empty());
        let span = &unit.statements[0].span;
        // The CREATE TABLE spans lines 1..=4 in the snippet (4 lines),
        // but pg_query may report different end_line. Regardless:
        // start_line should be original + 4, end_line should be original + 4.
        let delta: usize = 4; // 5 - 1
        assert!(
            span.start_line > 1,
            "start_line should have been shifted from 1"
        );
        assert_eq!(
            span.start_line,
            1 + delta,
            "start_line should be shifted by delta={delta}"
        );
        // end_line must also be shifted by the same delta
        assert!(span.end_line >= span.start_line, "end_line >= start_line");
        // The statement spans multiple lines, so end_line > start_line
        // after the shift. We verify the delta was applied correctly:
        // If original end_line was E, shifted should be E + delta.
        // Parse the same SQL with offset=1 to get the original end_line.
        let baseline = raw_unit(sql, 1).into_migration_unit();
        let original_end = baseline.statements[0].span.end_line;
        assert_eq!(
            span.end_line,
            original_end + delta,
            "end_line should be shifted by the same delta as start_line"
        );
    }

    /// Verify that metadata fields are passed through correctly.
    #[test]
    fn test_metadata_passthrough() {
        let raw = RawMigrationUnit {
            id: "cs-42".to_string(),
            sql: "SELECT 1;".to_string(),
            source_file: PathBuf::from("db/changelog.xml"),
            source_line_offset: 7,
            changelog_file: None,
            transaction_mode: TransactionMode::OneStatementAtATime,
        };
        let unit = raw.into_migration_unit();
        assert_eq!(unit.id, "cs-42");
        assert_eq!(unit.source_file, PathBuf::from("db/changelog.xml"));
        assert_eq!(unit.source_line_offset, 7);
        assert_eq!(unit.transaction_mode, TransactionMode::OneStatementAtATime);
    }
}

/// Why migrations could not be loaded.
///
/// `Io` returns the wrapped error from `source()` and leaves it out of its
/// own message, so printing the whole chain shows the cause once.
#[derive(Debug, Error)]
pub enum LoadError {
    #[error("IO error reading {}", path_on_one_line(path))]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// The rules for which files are read refused the file
    /// ([`project_files::ProjectFiles`]). The message is the refusal's one
    /// line, which names the path and the reason.
    #[error("{0}")]
    RefusedFile(project_files::ReadError),

    #[error("Parse error in {}: {}", path_on_one_line(path), on_one_line(message))]
    Parse { path: PathBuf, message: String },

    /// Two goose migration files of one directory have the same version.
    /// goose stops on that before it runs a migration.
    #[error(
        "goose migrations {} and {} both have version {version}. goose runs nothing while two \
         files of a directory have the same version, so give one of them another number",
        path_on_one_line(first),
        path_on_one_line(second)
    )]
    DuplicateGooseVersion {
        version: i64,
        first: PathBuf,
        second: PathBuf,
    },

    /// A `migrations.paths` entry is a file whose name goose takes for no
    /// SQL migration.
    #[error(
        "migrations.paths names {}, which is not a goose SQL migration. goose reads a file \
         whose name is a version number of 1 or more, an underscore, anything, and .sql, like \
         00012_add_orders.sql. Name such a file, or the directory the migrations are in",
        path_on_one_line(path)
    )]
    NotAGooseMigration { path: PathBuf },

    #[error("Liquibase bridge failed: {message}")]
    BridgeError { message: String },

    #[error("Configuration error: {message}")]
    Config { message: String },

    /// The bridge JAR is from before the bridge kept the environment out of
    /// changelogs: it fills every environment variable and Java system
    /// property it has into `${...}`, so it is given no changelog to read.
    /// `message` is the whole error.
    #[error("{message}")]
    BridgeJarReadsEnvironment { message: String },

    /// The bridge refused the changelog: it holds something the bridge will
    /// not do, such as a value Liquibase would construct a class from.
    /// `message` is the whole error.
    #[error("{message}")]
    ChangelogRefused { message: String },
}

impl From<project_files::RootError> for LoadError {
    fn from(error: project_files::RootError) -> Self {
        Self::Config {
            message: error.to_string(),
        }
    }
}

impl LoadError {
    /// The load error for `path` that [`project_files::ProjectFiles`] did
    /// not read: [`LoadError::RefusedFile`] for a refusal,
    /// [`LoadError::Io`] for a failed read.
    pub fn reading(path: &Path, error: project_files::ReadError) -> Self {
        match error {
            project_files::ReadError::Io(source) => Self::Io {
                path: path.to_path_buf(),
                source,
            },
            refusal @ project_files::ReadError::Refused { .. } => Self::RefusedFile(refusal),
        }
    }
}
