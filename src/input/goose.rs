//! goose migration loading
//!
//! Reads the SQL migration files of [goose](https://github.com/pressly/goose),
//! which keep the up and the down migration in one file, split by
//! `-- +goose Up` and `-- +goose Down`. Which files are migrations, their
//! order and the annotations follow goose v3.30.2.

use crate::input::project_files::ProjectFiles;
use crate::input::sql::natural_order;
use crate::input::{
    LoadError, MigrationHistory, MigrationUnit, TransactionMode, TransactionOptOut,
};
use crate::message::code;
use crate::parser::ir::{IrNode, Located, ParseFailure, QualifiedName, SourceSpan};
use crate::parser::pg_query::parse_sql;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};

mod annotations;

/// Loader for goose SQL migration files.
///
/// A migration is a file directly in a migration directory whose name is a
/// version number of 1 or more, an underscore, anything, and `.sql`:
/// `00003_add_orders.sql`, `20240131120000_add_orders.sql`. The files of all
/// paths are ordered by that number. Go migrations (`.go`) are not read.
/// Another `.sql` file in the directory is left out and listed in
/// [`GooseHistory::sql_files_without_a_version`]: goose's Provider API
/// skips such a file, and the goose CLI fails on it (`collectMigrationsFS`).
///
/// Each file becomes one `MigrationUnit` that holds the statements between
/// `-- +goose Up` and `-- +goose Down`. The down section is ignored, like
/// every other down migration. The unit's transaction mode is the file's
/// own: goose runs the statements in one transaction, or one at a time
/// outside a transaction when the file holds `-- +goose NO TRANSACTION`.
///
/// A file goose fails on (no `-- +goose Up`, a second one, a
/// `StatementBegin` without its end, a statement that no line ends with a
/// semicolon) becomes a unit of one statement that fails to parse, at the
/// line goose fails on, so it is reported like any other parse failure and
/// nothing of it is replayed.
///
/// Every file is read through [`ProjectFiles`], as
/// [`SqlLoader`](crate::input::sql::SqlLoader) reads them.
#[derive(Default)]
pub struct GooseLoader {
    files: Option<ProjectFiles>,
}

impl GooseLoader {
    /// Create a new `GooseLoader`.
    pub fn new() -> Self {
        Self::default()
    }

    /// The loader reading only what `files` allows. Without this the roots
    /// are the working directory and the paths given to
    /// [`load`](Self::load).
    pub fn reading(mut self, files: ProjectFiles) -> Self {
        self.files = Some(files);
        self
    }

    fn files_for(&self, paths: &[PathBuf]) -> Result<ProjectFiles, LoadError> {
        match &self.files {
            Some(files) => Ok(files.clone()),
            None => Ok(ProjectFiles::from_working_dir(None, paths)?),
        }
    }

    /// Load migrations from the given paths.
    ///
    /// Each path is a directory, whose goose migrations are loaded
    /// (subdirectories are not read), or one migration file.
    ///
    /// # Errors
    ///
    /// As [`load_listing_skipped_files`](Self::load_listing_skipped_files).
    pub fn load(&self, paths: &[PathBuf]) -> Result<MigrationHistory, LoadError> {
        Ok(self.load_listing_skipped_files(paths)?.history)
    }

    /// [`load`](Self::load), with the `.sql` files of the directories that
    /// were left out for their names.
    ///
    /// # Errors
    ///
    /// [`LoadError::DuplicateGooseVersion`] when two files of one directory
    /// have the same version, a Go migration counted, on which goose stops
    /// before it runs anything. [`LoadError::NotAGooseMigration`] when a
    /// path is a file whose name is not a goose migration's.
    /// [`LoadError::RefusedFile`] and [`LoadError::Io`] as
    /// [`SqlLoader::load`](crate::input::sql::SqlLoader::load).
    pub fn load_listing_skipped_files(&self, paths: &[PathBuf]) -> Result<GooseHistory, LoadError> {
        let files = self.files_for(paths)?;
        let mut migrations: Vec<VersionedFile> = Vec::new();
        let mut sql_files_without_a_version = Vec::new();

        for path in paths {
            if path.is_dir() {
                files
                    .check_directory(path)
                    .map_err(|error| LoadError::reading(path, error))?;
                let directory = MigrationDirectory::read(path)?;
                directory.reject_duplicate_versions()?;
                migrations.extend(directory.sql_migrations);
                sql_files_without_a_version.extend(directory.sql_files_without_a_version);
            } else if path.is_file() {
                let migration = VersionedFile::of(path, SQL_EXTENSION)
                    .ok_or_else(|| LoadError::NotAGooseMigration { path: path.clone() })?;
                migrations.push(migration);
            } else {
                return Err(LoadError::Io {
                    path: path.clone(),
                    source: std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "path does not exist",
                    ),
                });
            }
        }

        migrations.sort_by(VersionedFile::in_goose_order);
        sql_files_without_a_version.sort();

        let units = migrations
            .iter()
            .map(|migration| self.load_file_reading(&migration.path, &files))
            .collect::<Result<_, _>>()?;
        Ok(GooseHistory {
            history: MigrationHistory { units },
            sql_files_without_a_version,
        })
    }

    /// Load a single goose migration file into a `MigrationUnit`. The
    /// filename is not inspected.
    ///
    /// # Errors
    ///
    /// [`LoadError::RefusedFile`] when [`ProjectFiles`] refuses the file,
    /// [`LoadError::Io`] when it cannot be read.
    pub fn load_file(&self, path: &Path) -> Result<MigrationUnit<QualifiedName>, LoadError> {
        self.load_file_reading(path, &self.files_for(&[path.to_path_buf()])?)
    }

    fn load_file_reading(
        &self,
        path: &Path,
        files: &ProjectFiles,
    ) -> Result<MigrationUnit<QualifiedName>, LoadError> {
        let source = files
            .read_to_string(path)
            .map_err(|error| LoadError::reading(path, error))?;

        let (statements, transaction_mode) = match annotations::read_up_migration(&source) {
            Ok(up) => (
                parse_sql(&up.sql),
                transaction_mode_of(up.runs_in_transaction),
            ),
            Err(rejection) => (
                vec![rejected_file(source, &rejection)],
                transaction_mode_of(true),
            ),
        };

        let filename = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string_lossy().to_string());

        Ok(MigrationUnit {
            id: filename,
            statements,
            source_file: path.to_path_buf(),
            source_line_offset: 1,
            changelog_file: None,
            transaction_mode,
            transaction_opt_out: TransactionOptOut::FileAnnotation {
                tool: "goose",
                annotation: code!("-- +goose NO TRANSACTION"),
            },
        })
    }
}

/// `runSQLMigration` in goose's `migration_sql.go`.
fn transaction_mode_of(runs_in_transaction: bool) -> TransactionMode {
    if runs_in_transaction {
        TransactionMode::OneTransactionPerFile
    } else {
        TransactionMode::OneStatementAtATime
    }
}

fn rejected_file(
    source: String,
    rejection: &annotations::Rejection,
) -> Located<IrNode<QualifiedName>> {
    let (start_offset, end_offset) = source
        .split_inclusive('\n')
        .scan(0, |line_start, line| {
            let start = *line_start;
            *line_start += line.len();
            Some((start, *line_start))
        })
        .nth(rejection.line - 1)
        .unwrap_or((0, source.len()));
    Located {
        node: IrNode::Unparseable {
            raw_sql: source,
            parse_error: Some(ParseFailure::of_a_file_its_tool_rejects(format!(
                "goose fails on this file: {}",
                rejection.reason
            ))),
        },
        span: SourceSpan {
            start_line: rejection.line,
            end_line: rejection.line,
            start_offset,
            end_offset,
        },
    }
}

/// What [`GooseLoader::load_listing_skipped_files`] found.
#[derive(Debug)]
pub struct GooseHistory {
    /// The migrations, in the order goose runs them.
    pub history: MigrationHistory,
    /// The `.sql` files directly in the migration directories whose names
    /// are no goose migration's, sorted. They are not in `history`. The
    /// goose CLI fails while its directory holds one.
    pub sql_files_without_a_version: Vec<PathBuf>,
}

const SQL_EXTENSION: &str = ".sql";
const GO_EXTENSION: &str = ".go";

struct VersionedFile {
    version: i64,
    path: PathBuf,
}

impl VersionedFile {
    fn of(path: &Path, extension: &str) -> Option<Self> {
        let name = path.file_name()?.to_string_lossy();
        Some(Self {
            version: goose_version(&name, extension)?,
            path: path.to_path_buf(),
        })
    }

    fn name_bytes(&self) -> &[u8] {
        self.path.file_name().unwrap_or_default().as_encoded_bytes()
    }

    fn in_goose_order(&self, other: &Self) -> Ordering {
        self.version
            .cmp(&other.version)
            .then_with(|| natural_order(self.name_bytes(), other.name_bytes()))
    }
}

/// `NumericComponent` in goose's `migration.go`. The extension is compared
/// in lower case only, as goose finds the files with `*.sql` and `*.go`.
fn goose_version(file_name: &str, extension: &str) -> Option<i64> {
    let (before_underscore, _) = file_name.strip_suffix(extension)?.split_once('_')?;
    before_underscore
        .parse::<i64>()
        .ok()
        .filter(|version| *version >= 1)
}

struct MigrationDirectory {
    sql_migrations: Vec<VersionedFile>,
    /// Never opened: goose counts a Go migration's version among the SQL
    /// ones, and the file name has it.
    go_migrations: Vec<VersionedFile>,
    sql_files_without_a_version: Vec<PathBuf>,
}

impl MigrationDirectory {
    fn read(dir: &Path) -> Result<Self, LoadError> {
        let read_error = |source| LoadError::Io {
            path: dir.to_path_buf(),
            source,
        };
        let mut directory = Self {
            sql_migrations: Vec::new(),
            go_migrations: Vec::new(),
            sql_files_without_a_version: Vec::new(),
        };
        for entry in std::fs::read_dir(dir).map_err(read_error)? {
            let path = entry.map_err(read_error)?.path();
            if path.is_dir() {
                continue;
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if let Some(migration) = VersionedFile::of(&path, SQL_EXTENSION) {
                directory.sql_migrations.push(migration);
            } else if name.ends_with(SQL_EXTENSION) {
                directory.sql_files_without_a_version.push(path);
            } else if !name.ends_with("_test.go") {
                directory
                    .go_migrations
                    .extend(VersionedFile::of(&path, GO_EXTENSION));
            }
        }
        Ok(directory)
    }

    fn reject_duplicate_versions(&self) -> Result<(), LoadError> {
        let mut in_goose_order: Vec<&VersionedFile> = self
            .sql_migrations
            .iter()
            .chain(&self.go_migrations)
            .collect();
        in_goose_order.sort_by(|a, b| a.in_goose_order(b));
        match in_goose_order
            .windows(2)
            .find(|pair| pair[0].version == pair[1].version)
        {
            Some(pair) => Err(LoadError::DuplicateGooseVersion {
                version: pair[0].version,
                first: pair[0].path.clone(),
                second: pair[1].path.clone(),
            }),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::ir::ParseFailureExtent;
    use rstest::rstest;
    use std::fs;

    const ANY_MIGRATION: &str = "-- +goose Up\nSELECT 1;\n";

    fn directory_with(files: &[(&str, &str)]) -> tempfile::TempDir {
        let directory = tempfile::tempdir().expect("tempdir");
        for (name, contents) in files {
            fs::write(directory.path().join(name), contents).expect("write migration");
        }
        directory
    }

    fn ids_in_load_order(directory: &tempfile::TempDir) -> Vec<String> {
        GooseLoader::new()
            .load(&[directory.path().to_path_buf()])
            .expect("load migrations")
            .units
            .into_iter()
            .map(|unit| unit.id)
            .collect()
    }

    fn unit_of(contents: &str) -> MigrationUnit<QualifiedName> {
        let directory = directory_with(&[("00001_users.sql", contents)]);
        GooseLoader::new()
            .load_file(&directory.path().join("00001_users.sql"))
            .expect("load the file")
    }

    #[rstest]
    #[case::zero_padded("00012_add_orders.sql", Some(12))]
    #[case::unpadded("7_add_orders.sql", Some(7))]
    #[case::timestamp("20240131120000_add_orders.sql", Some(20240131120000))]
    #[case::plus_sign("+5_add_orders.sql", Some(5))]
    #[case::underscores_in_the_name("3_add_orders_and_items.sql", Some(3))]
    #[case::nothing_after_the_underscore("3_.sql", Some(3))]
    #[case::largest_64_bit_version("9223372036854775807_x.sql", Some(i64::MAX))]
    #[case::named_like_a_golang_migrate_down("3_add_orders.down.sql", Some(3))]
    #[case::version_zero("0_init.sql", None)]
    #[case::negative_version("-3_init.sql", None)]
    #[case::version_over_64_bits("9223372036854775808_x.sql", None)]
    #[case::no_version("schema.sql", None)]
    #[case::letter_before_the_version("V3__add_orders.sql", None)]
    #[case::no_underscore("3-add-orders.sql", None)]
    #[case::dot_after_the_version("3.1_add_orders.sql", None)]
    #[case::starts_with_an_underscore("_3_add_orders.sql", None)]
    #[case::upper_case_extension("3_add_orders.SQL", None)]
    #[case::go_migration("3_backfill.go", None)]
    #[case::no_extension("3_add_orders", None)]
    fn the_version_is_the_integer_before_the_first_underscore_of_a_dot_sql_name(
        #[case] file_name: &str,
        #[case] version: Option<i64>,
    ) {
        assert_eq!(goose_version(file_name, SQL_EXTENSION), version);
    }

    #[test]
    fn migrations_are_loaded_in_the_order_of_their_versions_whatever_their_width() {
        let directory = directory_with(&[
            ("20240131120000_e.sql", ANY_MIGRATION),
            ("100_d.sql", ANY_MIGRATION),
            ("00011_c.sql", ANY_MIGRATION),
            ("9_b.sql", ANY_MIGRATION),
            ("010_a.sql", ANY_MIGRATION),
        ]);

        assert_eq!(
            ids_in_load_order(&directory),
            [
                "9_b.sql",
                "010_a.sql",
                "00011_c.sql",
                "100_d.sql",
                "20240131120000_e.sql"
            ]
        );
    }

    #[test]
    fn files_that_are_no_goose_migration_are_left_out() {
        let directory = directory_with(&[
            ("00001_users.sql", ANY_MIGRATION),
            ("schema.sql", "CREATE TABLE dumped (id int);"),
            ("0_init.sql", ANY_MIGRATION),
            ("00002_orders.SQL", ANY_MIGRATION),
            ("00003_backfill.go", "package migrations\n"),
            ("README.md", "# Migrations\n"),
        ]);
        fs::create_dir(directory.path().join("00004_seeds.sql")).expect("create directory");
        fs::create_dir(directory.path().join("seeds")).expect("create directory");
        fs::write(
            directory.path().join("seeds/00005_countries.sql"),
            ANY_MIGRATION,
        )
        .expect("write migration");

        assert_eq!(ids_in_load_order(&directory), ["00001_users.sql"]);
    }

    #[test]
    fn a_file_named_like_a_golang_migrate_down_is_a_goose_migration() {
        let directory = directory_with(&[("00001_users.down.sql", ANY_MIGRATION)]);

        assert_eq!(ids_in_load_order(&directory), ["00001_users.down.sql"]);
    }

    #[test]
    fn two_files_of_one_directory_with_the_same_version_fail_the_load() {
        let directory = directory_with(&[
            ("00002_orders.sql", ANY_MIGRATION),
            ("2_invoices.sql", ANY_MIGRATION),
        ]);

        let error = GooseLoader::new()
            .load(&[directory.path().to_path_buf()])
            .expect_err("goose stops on a duplicate version");

        let LoadError::DuplicateGooseVersion {
            version,
            first,
            second,
        } = error
        else {
            panic!("another error: {error}");
        };
        assert_eq!(version, 2);
        assert_eq!(first, directory.path().join("2_invoices.sql"));
        assert_eq!(second, directory.path().join("00002_orders.sql"));
    }

    #[rstest]
    #[case::go_before_sql("00002_backfill.go", "00002_orders.sql")]
    #[case::sql_before_go("00002_archive.sql", "2_backfill.go")]
    fn a_go_and_an_sql_migration_with_the_same_version_fail_the_load(
        #[case] first_in_order: &str,
        #[case] second_in_order: &str,
    ) {
        let directory = directory_with(&[
            (first_in_order, ANY_MIGRATION),
            (second_in_order, ANY_MIGRATION),
        ]);

        let error = GooseLoader::new()
            .load(&[directory.path().to_path_buf()])
            .expect_err("goose stops on a duplicate version");

        assert!(
            matches!(
                &error,
                LoadError::DuplicateGooseVersion { version: 2, first, second }
                    if first.ends_with(first_in_order) && second.ends_with(second_in_order)
            ),
            "{error}"
        );
    }

    #[test]
    fn a_go_test_file_and_a_go_file_without_a_version_share_no_version_with_a_migration() {
        let directory = directory_with(&[
            ("00002_orders.sql", ANY_MIGRATION),
            ("00002_orders_test.go", "package migrations\n"),
            ("helpers.go", "package migrations\n"),
        ]);

        assert_eq!(ids_in_load_order(&directory), ["00002_orders.sql"]);
    }

    #[test]
    fn a_go_migration_that_is_not_utf8_is_never_read() {
        let directory = directory_with(&[("00001_users.sql", ANY_MIGRATION)]);
        fs::write(directory.path().join("00002_backfill.go"), [0xff, 0xfe]).expect("write");

        assert_eq!(ids_in_load_order(&directory), ["00001_users.sql"]);
    }

    #[test]
    fn the_sql_files_of_a_directory_without_a_version_are_listed_and_not_loaded() {
        let directory = directory_with(&[
            ("00001_users.sql", ANY_MIGRATION),
            ("schema.sql", "CREATE TABLE dumped (id int);"),
            ("0_init.sql", ANY_MIGRATION),
            ("00002_orders.SQL", ANY_MIGRATION),
            ("README.md", "# Migrations\n"),
        ]);

        let loaded = GooseLoader::new()
            .load_listing_skipped_files(&[directory.path().to_path_buf()])
            .expect("load migrations");

        assert_eq!(
            loaded.sql_files_without_a_version,
            [
                directory.path().join("0_init.sql"),
                directory.path().join("schema.sql")
            ]
        );
        assert_eq!(loaded.history.units.len(), 1);
    }

    #[test]
    fn the_sql_files_without_a_version_are_listed_sorted_whatever_the_order_of_the_paths() {
        let project = tempfile::tempdir().expect("tempdir");
        for (directory, name) in [("c", "views.sql"), ("b", "schema.sql"), ("a", "seed.sql")] {
            fs::create_dir(project.path().join(directory)).expect("create directory");
            fs::write(project.path().join(directory).join(name), "SELECT 1;\n").expect("write");
        }
        let paths: Vec<PathBuf> = ["c", "b", "a"]
            .iter()
            .map(|directory| project.path().join(directory))
            .collect();

        let loaded = GooseLoader::new()
            .load_listing_skipped_files(&paths)
            .expect("load migrations");

        assert_eq!(
            loaded.sql_files_without_a_version,
            [
                project.path().join("a/seed.sql"),
                project.path().join("b/schema.sql"),
                project.path().join("c/views.sql"),
            ]
        );
    }

    #[test]
    fn a_version_written_with_a_plus_sign_is_ordered_by_its_number_and_not_by_its_name() {
        let directory = directory_with(&[
            ("+10_orders.sql", ANY_MIGRATION),
            ("9_users.sql", ANY_MIGRATION),
        ]);

        assert_eq!(
            ids_in_load_order(&directory),
            ["9_users.sql", "+10_orders.sql"]
        );
    }

    #[rstest]
    #[case::no_version("schema.sql")]
    #[case::version_zero("0_init.sql")]
    #[case::upper_case_extension("00002_orders.SQL")]
    #[case::go_migration("00003_backfill.go")]
    fn a_path_that_is_a_file_goose_takes_for_no_sql_migration_fails_the_load(#[case] name: &str) {
        let directory = directory_with(&[(name, ANY_MIGRATION)]);
        let file = directory.path().join(name);

        let error = GooseLoader::new()
            .load(std::slice::from_ref(&file))
            .expect_err("the file is no goose migration");

        assert!(
            matches!(&error, LoadError::NotAGooseMigration { path } if *path == file),
            "{error}"
        );
    }

    #[test]
    fn the_same_version_in_two_directories_is_loaded_from_both() {
        let billing = directory_with(&[("00001_invoices.sql", ANY_MIGRATION)]);
        let shop = directory_with(&[("00001_orders.sql", ANY_MIGRATION)]);

        let history = GooseLoader::new()
            .load(&[shop.path().to_path_buf(), billing.path().to_path_buf()])
            .expect("load migrations");

        let ids: Vec<&str> = history.units.iter().map(|unit| unit.id.as_str()).collect();
        assert_eq!(ids, ["00001_invoices.sql", "00001_orders.sql"]);
    }

    #[test]
    fn a_path_that_is_a_migration_file_is_loaded() {
        let directory = directory_with(&[
            ("00001_users.sql", ANY_MIGRATION),
            ("00002_orders.sql", ANY_MIGRATION),
        ]);

        let history = GooseLoader::new()
            .load(&[directory.path().join("00002_orders.sql")])
            .expect("load migrations");

        assert_eq!(history.units.len(), 1);
        assert_eq!(history.units[0].id, "00002_orders.sql");
    }

    #[test]
    fn a_path_that_does_not_exist_fails_the_load() {
        let directory = directory_with(&[]);

        let error = GooseLoader::new()
            .load(&[directory.path().join("missing")])
            .expect_err("the path does not exist");

        assert!(matches!(error, LoadError::Io { .. }), "{error}");
    }

    #[test]
    fn the_unit_holds_the_up_statements_at_their_lines_in_the_file() {
        let unit = unit_of(
            "-- Adds users.\n\n-- +goose Up\nCREATE TABLE users (\n    id bigint PRIMARY KEY\n);\n\nCREATE INDEX idx ON users (id);\n\n-- +goose Down\nDROP TABLE users;\n",
        );

        let statements: Vec<(&str, usize, usize)> = unit
            .statements
            .iter()
            .map(|statement| {
                let kind = match statement.node {
                    IrNode::CreateTable(_) => "CreateTable",
                    IrNode::CreateIndex(_) => "CreateIndex",
                    _ => "other",
                };
                (kind, statement.span.start_line, statement.span.end_line)
            })
            .collect();
        assert_eq!(statements, [("CreateTable", 4, 6), ("CreateIndex", 8, 8)]);
        assert_eq!(unit.source_line_offset, 1);
        assert_eq!(unit.id, "00001_users.sql");
    }

    #[test]
    fn the_byte_offsets_of_a_statement_are_those_of_the_file() {
        let contents = "-- +goose Up\nSELECT 1;\nCREATE TABLE users (id bigint);\n-- +goose Down\n";

        let unit = unit_of(contents);

        let span = &unit.statements[1].span;
        assert_eq!(
            &contents[span.start_offset..span.end_offset],
            "CREATE TABLE users (id bigint)"
        );
    }

    #[test]
    fn a_file_runs_in_one_transaction() {
        assert_eq!(
            unit_of(ANY_MIGRATION).transaction_mode,
            TransactionMode::OneTransactionPerFile
        );
    }

    #[test]
    fn a_file_with_no_transaction_runs_one_statement_at_a_time() {
        assert_eq!(
            unit_of("-- +goose NO TRANSACTION\n-- +goose Up\nSELECT 1;\n").transaction_mode,
            TransactionMode::OneStatementAtATime
        );
    }

    #[test]
    fn an_unterminated_string_in_the_down_section_does_not_reach_the_up_statements() {
        let unit = unit_of("-- +goose Up\nSELECT 1;\n-- +goose Down\nSELECT 'oops;\n");

        assert_eq!(unit.statements.len(), 1);
        assert!(
            !matches!(unit.statements[0].node, IrNode::Unparseable { .. }),
            "{:?}",
            unit.statements[0].node
        );
    }

    #[test]
    fn a_file_goose_rejects_is_one_parse_failure_at_the_line_goose_fails_on() {
        let contents =
            "-- +goose Up\nCREATE TABLE users (id bigint);\n-- +goose Up\nDROP TABLE users;\n";

        let unit = unit_of(contents);

        let [statement] = unit.statements.as_slice() else {
            panic!("{:?}", unit.statements);
        };
        let IrNode::Unparseable {
            parse_error: Some(failure),
            ..
        } = &statement.node
        else {
            panic!("{:?}", statement.node);
        };
        assert_eq!(failure.extent, ParseFailureExtent::FileRejectedByItsTool);
        assert_eq!(
            failure.error,
            "goose fails on this file: a second '-- +goose Up'"
        );
        assert_eq!((statement.span.start_line, statement.span.end_line), (3, 3));
        assert_eq!(
            &contents[statement.span.start_offset..statement.span.end_offset],
            "-- +goose Up\n"
        );
    }

    #[test]
    fn a_file_with_a_byte_order_mark_is_rejected_as_goose_rejects_it() {
        let unit = unit_of("\u{feff}-- +goose Up\nSELECT 1;\n");

        assert!(
            matches!(
                &unit.statements[0].node,
                IrNode::Unparseable { parse_error: Some(failure), .. }
                    if failure.error.starts_with("goose fails on this file: a byte order mark")
            ),
            "{:?}",
            unit.statements[0].node
        );
    }

    #[test]
    fn a_file_that_is_not_utf8_fails_the_load() {
        let directory = directory_with(&[]);
        fs::write(directory.path().join("00001_users.sql"), [0xff, 0xfe]).expect("write");

        let result = GooseLoader::new().load(&[directory.path().to_path_buf()]);

        assert!(result.is_err());
    }
}
