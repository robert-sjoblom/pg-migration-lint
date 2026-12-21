//! SQL file loading
//!
//! Reads `.sql` migration files from disk, parses them into IR using the
//! pg_query parser, and returns parser-form `MigrationUnit`s, which
//! `normalize::resolve_units` prepares for catalog replay and linting.

use crate::input::project_files::ProjectFiles;
use crate::input::{
    LoadError, MigrationHistory, MigrationUnit, TransactionMode, without_byte_order_mark,
};
use crate::parser::ir::QualifiedName;
use crate::parser::pg_query::parse_sql;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};

/// Loader for plain SQL migration files.
///
/// Reads `.sql` files from the configured migration directories, sorted by
/// filename with runs of digits compared as numbers (`V2` before `V10`).
/// Each file becomes one `MigrationUnit`.
///
/// Down migrations are ignored: a file whose name ends in `.down.sql`, in
/// any letter case, is never loaded, so nothing after the loader knows it
/// exists.
///
/// Every file is read through [`ProjectFiles`]: a migration file that is a
/// symbolic link to a file outside the project, a file over the size limit
/// or anything that is not a regular file fails the load, so that no
/// migration is left out without a word.
pub struct SqlLoader {
    transaction_mode: TransactionMode,
    files: Option<ProjectFiles>,
}

impl SqlLoader {
    /// Create a new `SqlLoader` whose units all get `transaction_mode`.
    pub fn new(transaction_mode: TransactionMode) -> Self {
        Self {
            transaction_mode,
            files: None,
        }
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
    /// Each path can be either a directory (in which case all `.sql` files
    /// within it are loaded, sorted by filename in natural order) or a direct
    /// path to a `.sql` file.
    ///
    /// Files that fail to read or parse are reported as errors. The loader
    /// collects all SQL files across all paths, leaves out the down
    /// migrations (also one given as a direct path), sorts the rest, and
    /// returns the complete migration history.
    pub fn load(&self, paths: &[PathBuf]) -> Result<MigrationHistory, LoadError> {
        let files = self.files_for(paths)?;
        let mut sql_files: Vec<PathBuf> = Vec::new();

        for path in paths {
            if path.is_dir() {
                files
                    .check_directory(path)
                    .map_err(|error| LoadError::reading(path, error))?;
                let entries = collect_sql_files(path)?;
                sql_files.extend(entries);
            } else if path.is_file() {
                if is_forward_migration_file(path) {
                    sql_files.push(path.clone());
                }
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

        sort_by_file_name(&mut sql_files);

        let mut units = Vec::new();
        for file in &sql_files {
            let unit = self.load_file_reading(file, &files)?;
            units.push(unit);
        }

        Ok(MigrationHistory { units })
    }

    /// Load a single SQL file and parse it into a `MigrationUnit`.
    ///
    /// The file is read entirely into memory, parsed into IR nodes, and
    /// wrapped in a `MigrationUnit` with metadata derived from the filename.
    /// A UTF-8 byte order mark at the start of the file is skipped. The
    /// filename is not inspected: `load` is what leaves down migrations out.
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

        let statements = parse_sql(without_byte_order_mark(&source));

        let filename = path
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string_lossy().to_string());

        Ok(MigrationUnit {
            id: filename,
            statements,
            source_file: path.to_path_buf(),
            source_line_offset: 1,
            changelog_file: None,
            transaction_mode: self.transaction_mode,
            transaction_opt_out: crate::input::TransactionOptOut::ConfigSetting,
        })
    }
}

impl Default for SqlLoader {
    fn default() -> Self {
        Self::new(TransactionMode::DEFAULT_FOR_PLAIN_SQL)
    }
}

/// Collect the `.sql` entries of a directory that are not down migrations
/// (non-recursive). A subdirectory is left out. Everything else is
/// collected, also what is no regular file (a dangling symbolic link, a
/// FIFO), so that reading it fails the load instead of leaving it out.
fn collect_sql_files(dir: &Path) -> Result<Vec<PathBuf>, LoadError> {
    let entries = std::fs::read_dir(dir).map_err(|e| LoadError::Io {
        path: dir.to_path_buf(),
        source: e,
    })?;

    let mut files: Vec<PathBuf> = Vec::new();

    for entry in entries {
        let entry = entry.map_err(|e| LoadError::Io {
            path: dir.to_path_buf(),
            source: e,
        })?;

        let path = entry.path();
        if is_forward_migration_file(&path) && !path.is_dir() {
            files.push(path);
        }
    }

    Ok(files)
}

/// Check if a path has a `.sql` extension.
pub(crate) fn is_sql_file(path: &Path) -> bool {
    path.extension()
        .map(|ext| ext.eq_ignore_ascii_case("sql"))
        .unwrap_or(false)
}

/// Whether `load` loads the file: it has a `.sql` extension and is not named
/// like a down migration.
#[doc(hidden)]
pub fn is_forward_migration_file(path: &Path) -> bool {
    let is_down = path
        .file_name()
        .is_some_and(|name| is_down_migration(&name.to_string_lossy()));
    is_sql_file(path) && !is_down
}

/// Sort by filename in natural order, whatever the directory, so that the
/// order is deterministic. The sort is stable: files with the same name keep
/// the order they were collected in.
fn sort_by_file_name(files: &mut [PathBuf]) {
    files.sort_by(|a, b| {
        let a_name = a.file_name().unwrap_or_default();
        let b_name = b.file_name().unwrap_or_default();
        natural_order(a_name.as_encoded_bytes(), b_name.as_encoded_bytes())
    });
}

/// Compare two filenames byte by byte, except that a run of ASCII digits
/// compares as the number it writes, so `V2__x.sql` comes before `V10__y.sql`.
///
/// Digit runs of equal width compare as they do in a plain byte comparison,
/// so zero-padded versions and timestamps keep their lexicographic order.
/// Names that differ only in leading zeros (`V01` and `V1`) fall back to the
/// byte comparison.
pub(super) fn natural_order(a: &[u8], b: &[u8]) -> Ordering {
    let (mut rest_of_a, mut rest_of_b) = (a, b);
    loop {
        match (rest_of_a.first(), rest_of_b.first()) {
            (Some(byte_of_a), Some(byte_of_b))
                if byte_of_a.is_ascii_digit() && byte_of_b.is_ascii_digit() =>
            {
                let (number_of_a, after_a) = split_leading_digits(rest_of_a);
                let (number_of_b, after_b) = split_leading_digits(rest_of_b);
                let by_number = compare_digit_runs(number_of_a, number_of_b);
                if by_number != Ordering::Equal {
                    return by_number;
                }
                rest_of_a = after_a;
                rest_of_b = after_b;
            }
            (Some(byte_of_a), Some(byte_of_b)) => {
                if byte_of_a != byte_of_b {
                    return byte_of_a.cmp(byte_of_b);
                }
                rest_of_a = &rest_of_a[1..];
                rest_of_b = &rest_of_b[1..];
            }
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
        }
    }
}

fn split_leading_digits(bytes: &[u8]) -> (&[u8], &[u8]) {
    let digit_count = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    bytes.split_at(digit_count)
}

/// Compare two runs of ASCII digits as numbers of any length.
fn compare_digit_runs(a: &[u8], b: &[u8]) -> Ordering {
    let significant_a = without_leading_zeros(a);
    let significant_b = without_leading_zeros(b);
    significant_a
        .len()
        .cmp(&significant_b.len())
        .then_with(|| significant_a.cmp(significant_b))
}

fn without_leading_zeros(digits: &[u8]) -> &[u8] {
    let zero_count = digits.iter().take_while(|digit| **digit == b'0').count();
    &digits[zero_count..]
}

/// Detect a down migration: the filename ends in `.down.sql`, the
/// golang-migrate convention, in any letter case.
///
/// Matches: `000001_create_users.down.sql`, `000001_create_users.DOWN.SQL`
/// Does not match: `downtown_orders.sql`, `000024_closures.down.up.sql`
///
/// A name ending in `_down.sql` does not match either: it cannot be told
/// from a forward migration such as `V012__scale_down.sql`, and a forward
/// migration must never be skipped.
fn is_down_migration(filename: &str) -> bool {
    filename.to_lowercase().ends_with(".down.sql")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn test_is_sql_file() {
        assert!(is_sql_file(Path::new("V001__create_table.sql")));
        assert!(is_sql_file(Path::new("V001__create_table.SQL")));
        assert!(is_sql_file(Path::new("/path/to/migration.sql")));
        assert!(!is_sql_file(Path::new("changelog.xml")));
        assert!(!is_sql_file(Path::new("readme.md")));
        assert!(!is_sql_file(Path::new("noext")));
    }

    #[test]
    fn test_load_file_basic() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let file_path = dir.path().join("V001__create_users.sql");
        fs::write(
            &file_path,
            "CREATE TABLE users (id integer PRIMARY KEY, name text NOT NULL);",
        )
        .expect("Failed to write test file");

        let unit = SqlLoader::default()
            .load_file(&file_path)
            .expect("Failed to load file");
        assert_eq!(unit.id, "V001__create_users.sql");
        assert_eq!(unit.source_file, file_path);
        assert_eq!(unit.source_line_offset, 1);
        assert_eq!(unit.transaction_mode, TransactionMode::OneQueryPerFile);
        assert!(!unit.statements.is_empty());
    }

    #[test]
    fn a_file_with_a_byte_order_mark_parses_with_its_line_numbers() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let file_path = dir.path().join("V001__create_users.sql");
        fs::write(
            &file_path,
            "\u{feff}-- users\nCREATE TABLE users (id integer PRIMARY KEY);\nCREATE INDEX idx ON users (id);\n",
        )
        .expect("Failed to write test file");

        let unit = SqlLoader::default()
            .load_file(&file_path)
            .expect("Failed to load file");

        let lines: Vec<(bool, usize)> = unit
            .statements
            .iter()
            .map(|statement| {
                let is_unparseable = matches!(
                    statement.node,
                    crate::parser::ir::IrNode::Unparseable { .. }
                );
                (is_unparseable, statement.span.start_line)
            })
            .collect();
        assert_eq!(lines, [(false, 2), (false, 3)]);
    }

    #[rstest::rstest]
    #[case::golang_migrate("000001_create_users.down.sql")]
    #[case::versioned("V001__create_users.down.sql")]
    #[case::uppercase_marker("000001_create_users.DOWN.sql")]
    #[case::mixed_case_marker_and_extension("000001_create_users.Down.SQL")]
    #[case::mixed_case_extension("000001_create_users.down.sQl")]
    #[case::down_marker_twice("000024_closures.down.down.sql")]
    #[case::only_the_suffix(".down.sql")]
    fn a_name_ending_in_dot_down_dot_sql_in_any_letter_case_is_a_down_migration(
        #[case] filename: &str,
    ) {
        assert!(is_down_migration(filename));
    }

    #[rstest::rstest]
    #[case::plain("V001__create_users.sql")]
    #[case::up("000001_create_users.up.sql")]
    #[case::underscore_down("V001__create_users_down.sql")]
    #[case::underscore_down_forward_migration("000003_scale_down.sql")]
    #[case::uppercase_underscore_down("V001__create_users_DOWN.sql")]
    #[case::down_before_up("000024_closures.down.up.sql")]
    #[case::uppercase_down_before_up("000024_closures.DOWN.UP.sql")]
    #[case::starts_with_down("downtown_orders.sql")]
    #[case::ends_with_a_word_ending_in_down("V001_shutdown.sql")]
    #[case::contains_down("V003__download_cache.sql")]
    #[case::no_sql_extension("000001_create_users.down")]
    #[case::bare_down("down.sql")]
    fn other_names_are_not_down_migrations(#[case] filename: &str) {
        assert!(!is_down_migration(filename));
    }

    #[rstest::rstest]
    #[case::flyway_unpadded("V2__x.sql", "V10__y.sql")]
    #[case::flyway_unpadded_three_digits("V9__x.sql", "V100__y.sql")]
    #[case::golang_migrate_unpadded("2_x.up.sql", "10_y.up.sql")]
    #[case::padded_against_unpadded("V02__x.sql", "V10__y.sql")]
    #[case::zero_padded("V001__x.sql", "V002__y.sql")]
    #[case::zero_padded_golang_migrate("000009_x.up.sql", "000010_y.up.sql")]
    #[case::timestamp("20240131235959_x.sql", "20240201000000_y.sql")]
    #[case::timestamp_longer_than_u64("99999999999999999998_x.sql", "99999999999999999999_y.sql")]
    #[case::number_inside_the_name("V001__part2.sql", "V001__part10.sql")]
    #[case::same_number_then_text("V1__a.sql", "V1__b.sql")]
    #[case::prefix_is_shorter("V1.sql", "V1.sql.sql")]
    #[case::down_before_up_of_one_version("000002_x.down.sql", "000002_x.up.sql")]
    #[case::text_before_digits_compares_as_bytes("V1.1__x.sql", "V1__y.sql")]
    #[case::leading_zeros_fall_back_to_bytes("V01__x.sql", "V1__x.sql")]
    fn natural_order_puts_the_first_name_before_the_second(
        #[case] first: &str,
        #[case] second: &str,
    ) {
        assert_eq!(
            natural_order(first.as_bytes(), second.as_bytes()),
            Ordering::Less
        );
        assert_eq!(
            natural_order(second.as_bytes(), first.as_bytes()),
            Ordering::Greater
        );
    }

    #[test]
    fn natural_order_of_a_name_with_itself_is_equal() {
        assert_eq!(natural_order(b"V10__y.sql", b"V10__y.sql"), Ordering::Equal);
    }

    #[test]
    fn equal_width_names_sort_as_they_do_lexicographically() {
        let mut names = vec![
            "000001_users.up.sql",
            "000001_users.down.sql",
            "000010_items.up.sql",
            "000002_orders.up.sql",
            "20240101120000_a.sql",
            "20231231235959_b.sql",
            "V001__a.sql",
            "V010__b.sql",
            "V002__c.sql",
        ];
        let mut lexicographic = names.clone();
        lexicographic.sort();

        names.sort_by(|a, b| natural_order(a.as_bytes(), b.as_bytes()));

        assert_eq!(names, lexicographic);
    }

    #[test]
    fn the_loader_replays_unpadded_versions_in_numeric_order() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        for (file, sql) in [
            ("V10__index_orders.sql", "CREATE INDEX idx ON orders (id);"),
            ("V2__create_orders.sql", "CREATE TABLE orders (id int);"),
            ("V1__create_users.sql", "CREATE TABLE users (id int);"),
        ] {
            fs::write(dir.path().join(file), sql).expect("write");
        }

        let history = SqlLoader::default()
            .load(&[dir.path().to_path_buf()])
            .expect("Failed to load migrations");

        let ids: Vec<&str> = history.units.iter().map(|unit| unit.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "V1__create_users.sql",
                "V2__create_orders.sql",
                "V10__index_orders.sql"
            ]
        );
    }

    fn loaded_ids(dir: &Path) -> Vec<String> {
        SqlLoader::default()
            .load(&[dir.to_path_buf()])
            .expect("Failed to load migrations")
            .units
            .into_iter()
            .map(|unit| unit.id)
            .collect()
    }

    #[test]
    fn the_loader_leaves_out_dot_down_files_and_loads_underscore_down_files() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        for (file, sql) in [
            ("000001_users.down.sql", "DROP TABLE users;"),
            ("000001_users.up.sql", "CREATE TABLE users (id int);"),
            ("V002__orders.sql", "CREATE TABLE orders (id int);"),
            ("V002__orders_down.sql", "DROP TABLE orders;"),
        ] {
            fs::write(dir.path().join(file), sql).expect("write");
        }

        assert_eq!(
            loaded_ids(dir.path()),
            [
                "000001_users.up.sql",
                "V002__orders.sql",
                "V002__orders_down.sql"
            ]
        );
    }

    #[rstest::rstest]
    #[case::mixed_case_extension("000001_users.down.Sql")]
    #[case::uppercase_marker("000001_users.DOWN.sql")]
    #[case::mixed_case_marker_and_extension("000001_users.Down.SQL")]
    fn the_loader_leaves_out_a_down_migration_written_in_another_letter_case(#[case] down: &str) {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        fs::write(dir.path().join(down), "DROP TABLE users;").expect("write");

        assert!(loaded_ids(dir.path()).is_empty());
    }

    #[rstest::rstest]
    #[case::uppercase_underscore_down("V001__users_DOWN.sql")]
    #[case::uppercase_down_before_up("000001_users.DOWN.UP.sql")]
    fn the_loader_loads_a_forward_migration_with_an_uppercase_down_in_its_name(
        #[case] forward: &str,
    ) {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        fs::write(dir.path().join(forward), "CREATE TABLE users (id int);").expect("write");

        assert_eq!(loaded_ids(dir.path()), [forward]);
    }

    #[test]
    fn the_loader_leaves_out_a_down_migration_given_as_a_direct_path() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let down = dir.path().join("000001_users.down.sql");
        let up = dir.path().join("000001_users.up.sql");
        fs::write(&down, "DROP TABLE users;").expect("write");
        fs::write(&up, "CREATE TABLE users (id int);").expect("write");

        let history = SqlLoader::default()
            .load(&[down, up])
            .expect("Failed to load migrations");

        let ids: Vec<&str> = history.units.iter().map(|unit| unit.id.as_str()).collect();
        assert_eq!(ids, ["000001_users.up.sql"]);
    }

    #[test]
    fn a_down_migration_that_is_not_valid_utf8_is_never_read() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        fs::write(dir.path().join("000001_users.down.sql"), [0xff, 0xfe]).expect("write");

        assert!(loaded_ids(dir.path()).is_empty());
    }

    #[test]
    fn a_missing_migrations_path_is_named_once_in_the_error_chain() {
        let error = SqlLoader::default()
            .load(&[PathBuf::from("no/such/dir")])
            .expect_err("a missing path is an error");

        assert_eq!(
            format!("{:#}", anyhow::Error::new(error)),
            "IO error reading no/such/dir: path does not exist"
        );
    }

    #[test]
    fn test_load_file_nonexistent() {
        let result = SqlLoader::default().load_file(Path::new("/nonexistent/path/migration.sql"));
        assert!(result.is_err());
        match result {
            Err(LoadError::Io { path, .. }) => {
                assert_eq!(path, PathBuf::from("/nonexistent/path/migration.sql"));
            }
            other => panic!("Expected LoadError::Io, got: {:?}", other),
        }
    }

    #[test]
    fn test_load_file_multi_statement() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let file_path = dir.path().join("V001__multi.sql");
        fs::write(
            &file_path,
            "CREATE TABLE a (id int);\nCREATE TABLE b (id int);\nCREATE INDEX idx ON a (id);",
        )
        .expect("Failed to write test file");

        let unit = SqlLoader::default()
            .load_file(&file_path)
            .expect("Failed to load file");
        assert_eq!(unit.statements.len(), 3);
    }

    #[test]
    fn the_loader_sorts_a_directory_by_filename_and_skips_other_files() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");

        // Create files in non-alphabetical order
        fs::write(
            dir.path().join("V002__add_index.sql"),
            "CREATE INDEX idx ON users (name);",
        )
        .expect("write");
        fs::write(
            dir.path().join("V001__create_table.sql"),
            "CREATE TABLE users (id int, name text);",
        )
        .expect("write");
        fs::write(
            dir.path().join("V003__alter.sql"),
            "ALTER TABLE users ADD COLUMN email text;",
        )
        .expect("write");

        // Also create a non-SQL file that should be ignored
        fs::write(dir.path().join("README.md"), "# Migrations").expect("write");

        let loader = SqlLoader::default();
        let history = loader
            .load(&[dir.path().to_path_buf()])
            .expect("Failed to load migrations");

        assert_eq!(history.units.len(), 3);

        assert_eq!(history.units[0].id, "V001__create_table.sql");
        assert_eq!(history.units[1].id, "V002__add_index.sql");
        assert_eq!(history.units[2].id, "V003__alter.sql");
    }

    #[test]
    fn test_loader_single_file_path() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let file_path = dir.path().join("migration.sql");
        fs::write(&file_path, "CREATE TABLE t (id int);").expect("write");

        let loader = SqlLoader::default();
        let history = loader.load(&[file_path]).expect("Failed to load migration");
        assert_eq!(history.units.len(), 1);
    }

    #[test]
    fn test_loader_nonexistent_path() {
        let loader = SqlLoader::default();
        let result = loader.load(&[PathBuf::from("/nonexistent/path")]);
        assert!(result.is_err());
    }

    #[test]
    fn test_loader_empty_paths() {
        let loader = SqlLoader::default();
        let history = loader.load(&[]).expect("Empty paths should succeed");
        assert!(history.units.is_empty());
    }

    #[test]
    fn test_loader_multiple_directories() {
        let dir1 = tempfile::tempdir().expect("Failed to create temp dir");
        let dir2 = tempfile::tempdir().expect("Failed to create temp dir");

        fs::write(
            dir1.path().join("V001__first.sql"),
            "CREATE TABLE a (id int);",
        )
        .expect("write");
        fs::write(
            dir2.path().join("V002__second.sql"),
            "CREATE TABLE b (id int);",
        )
        .expect("write");

        let loader = SqlLoader::default();
        let history = loader
            .load(&[dir1.path().to_path_buf(), dir2.path().to_path_buf()])
            .expect("Failed to load migrations");

        assert_eq!(history.units.len(), 2);
    }

    #[test]
    fn test_loader_new_false_produces_no_transaction() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let file_path = dir.path().join("V001__create_users.sql");
        fs::write(&file_path, "CREATE TABLE users (id integer PRIMARY KEY);")
            .expect("Failed to write test file");

        let loader = SqlLoader::new(TransactionMode::OneStatementAtATime);
        let unit = loader.load_file(&file_path).expect("Failed to load file");
        assert_eq!(unit.transaction_mode, TransactionMode::OneStatementAtATime);
    }

    #[test]
    fn the_default_loader_sends_one_query_per_file() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let file_path = dir.path().join("V001__create_users.sql");
        fs::write(&file_path, "CREATE TABLE users (id integer PRIMARY KEY);")
            .expect("Failed to write test file");

        let loader = SqlLoader::default();
        let unit = loader.load_file(&file_path).expect("Failed to load file");
        assert_eq!(unit.transaction_mode, TransactionMode::OneQueryPerFile);
    }

    #[test]
    fn test_collect_sql_files_ignores_non_sql() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        fs::write(dir.path().join("migration.sql"), "SELECT 1;").expect("write");
        fs::write(dir.path().join("changelog.xml"), "<xml/>").expect("write");
        fs::write(dir.path().join("notes.txt"), "notes").expect("write");

        let files = collect_sql_files(dir.path()).expect("collect failed");
        assert_eq!(files.len(), 1);
        assert!(files[0].to_string_lossy().contains("migration.sql"));
    }
    #[cfg(unix)]
    #[test]
    fn migration_file_that_is_a_link_to_no_file_fails_the_load() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(dir.path().join("V001__users.sql"), "SELECT 1;").expect("write");
        std::os::unix::fs::symlink("no-such-file.sql", dir.path().join("V002__gone.sql"))
            .expect("symlink");

        let error = SqlLoader::default()
            .load(&[dir.path().to_path_buf()])
            .expect_err("a migration that cannot be read");

        assert_eq!(
            error.to_string(),
            format!(
                "refused to read '{}': it is a symbolic link that leads to no file",
                dir.path().join("V002__gone.sql").display()
            )
        );
    }

    #[cfg(unix)]
    #[test]
    fn migration_file_that_is_a_link_to_a_file_outside_the_project_fails_the_load() {
        let dir = tempfile::tempdir().expect("tempdir");
        let project = dir.path().join("project");
        let outside = dir.path().join("outside");
        fs::create_dir_all(project.join("migrations")).expect("create project");
        fs::create_dir_all(&outside).expect("create outside");
        fs::write(outside.join("secret.sql"), "SELECT 1;").expect("write");
        std::os::unix::fs::symlink(
            outside.join("secret.sql"),
            project.join("migrations/V001__linked.sql"),
        )
        .expect("symlink");

        let error = SqlLoader::default()
            .reading(ProjectFiles::new(&project, None, &[]).expect("roots"))
            .load(&[project.join("migrations")])
            .expect_err("a migration outside the project");

        assert!(matches!(error, LoadError::RefusedFile(_)), "{error:?}");
        assert!(
            error.to_string().contains("which is outside the project"),
            "{error}"
        );
    }

    #[test]
    fn directory_named_like_a_migration_is_left_out() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(dir.path().join("V001__users.sql"), "SELECT 1;").expect("write");
        fs::create_dir(dir.path().join("archive.sql")).expect("create dir");

        let history = SqlLoader::default()
            .load(&[dir.path().to_path_buf()])
            .expect("load");

        assert_eq!(history.units.len(), 1);
    }
}
