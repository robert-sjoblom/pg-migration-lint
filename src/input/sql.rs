//! SQL file loading
//!
//! Reads `.sql` migration files from disk, parses them into IR using the
//! pg_query parser, and returns parser-form `MigrationUnit`s, which
//! `normalize::resolve_units` prepares for catalog replay and linting.

use crate::input::{LoadError, MigrationHistory, MigrationUnit, without_byte_order_mark};
use crate::parser::ir::QualifiedName;
use crate::parser::pg_query::parse_sql;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Loader for plain SQL migration files.
///
/// Reads `.sql` files from the configured migration directories, sorted by
/// filename with runs of digits compared as numbers (`V2` before `V10`).
/// Each file becomes one `MigrationUnit`.
///
/// Down migrations are detected by filename suffix: the stem (minus `.sql`)
/// must end with `.down` or `_down`. A down migration undoes its up
/// migration, the file of the same directory and name stem, so it is moved
/// to directly follow that file instead of keeping its sort position.
pub struct SqlLoader {
    run_in_transaction: bool,
}

impl SqlLoader {
    /// Create a new `SqlLoader` with the given default `run_in_transaction` value.
    pub fn new(run_in_transaction: bool) -> Self {
        Self { run_in_transaction }
    }

    /// Load migrations from the given paths.
    ///
    /// Each path can be either a directory (in which case all `.sql` files
    /// within it are loaded, sorted by filename in natural order) or a direct
    /// path to a `.sql` file.
    ///
    /// Files that fail to read or parse are reported as errors. The loader
    /// collects all SQL files across all paths, sorts them, moves each down
    /// migration to directly follow its up migration, and returns the
    /// complete migration history. A down migration without an up migration
    /// keeps its sort position and is listed in
    /// `MigrationHistory::unpaired_downs`.
    pub fn load(&self, paths: &[PathBuf]) -> Result<MigrationHistory, LoadError> {
        let mut sql_files: Vec<PathBuf> = Vec::new();

        for path in paths {
            if path.is_dir() {
                let entries = collect_sql_files(path)?;
                sql_files.extend(entries);
            } else if path.is_file() {
                if is_sql_file(path) {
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
        let ReplayOrder {
            files,
            unpaired_downs,
        } = order_downs_after_their_ups(sql_files);

        let mut units = Vec::new();
        for file in &files {
            let unit = self.load_file(file)?;
            units.push(unit);
        }

        Ok(MigrationHistory {
            units,
            unpaired_downs,
        })
    }

    /// Load a single SQL file and parse it into a `MigrationUnit`.
    ///
    /// The file is read entirely into memory, parsed into IR nodes, and
    /// wrapped in a `MigrationUnit` with metadata derived from the filename.
    /// A UTF-8 byte order mark at the start of the file is skipped.
    pub fn load_file(&self, path: &Path) -> Result<MigrationUnit<QualifiedName>, LoadError> {
        let source = std::fs::read_to_string(path).map_err(|e| LoadError::Io {
            path: path.to_path_buf(),
            source: e,
        })?;

        let statements = parse_sql(without_byte_order_mark(&source));

        let filename = path
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string_lossy().to_string());

        let is_down = is_down_migration(&filename);

        Ok(MigrationUnit {
            id: filename,
            statements,
            source_file: path.to_path_buf(),
            source_line_offset: 1,
            run_in_transaction: self.run_in_transaction,
            is_down,
        })
    }
}

impl Default for SqlLoader {
    fn default() -> Self {
        Self {
            run_in_transaction: true,
        }
    }
}

/// Collect all `.sql` files from a directory and its subdirectories.
///
/// Symbolic links to directories are not followed, so a link cycle cannot
/// make the walk loop. A subdirectory that cannot be read is skipped with a
/// warning on stderr; only the configured directory itself is fatal. The
/// result is sorted by path, which only fixes the order of files with the
/// same name; the caller sorts by filename.
fn collect_sql_files(dir: &Path) -> Result<Vec<PathBuf>, LoadError> {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut pending: Vec<PathBuf> = vec![dir.to_path_buf()];

    while let Some(current) = pending.pop() {
        let entries = match std::fs::read_dir(&current) {
            Ok(entries) => entries,
            Err(e) if current != dir => {
                eprintln!(
                    "pg-migration-lint: skipping unreadable directory {}: {e}",
                    current.display()
                );
                continue;
            }
            Err(e) => {
                return Err(LoadError::Io {
                    path: current.clone(),
                    source: e,
                });
            }
        };

        for entry in entries {
            let entry = entry.map_err(|e| LoadError::Io {
                path: current.clone(),
                source: e,
            })?;

            let path = entry.path();
            let file_type = entry.file_type().map_err(|e| LoadError::Io {
                path: path.clone(),
                source: e,
            })?;

            if file_type.is_dir() {
                pending.push(path);
            } else if path.is_file() && is_sql_file(&path) {
                files.push(path);
            }
        }
    }

    files.sort();
    Ok(files)
}

/// Check if a path has a `.sql` extension.
fn is_sql_file(path: &Path) -> bool {
    path.extension()
        .map(|ext| ext.eq_ignore_ascii_case("sql"))
        .unwrap_or(false)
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
fn natural_order(a: &[u8], b: &[u8]) -> Ordering {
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

/// Detect down migration by checking that the filename (minus `.sql` extension)
/// ends with `.down` or `_down`.
///
/// Matches: `000001_create_users.down.sql`, `V001__drop_table_down.sql`
/// Does not match: `downtown_orders.sql`, `V001_shutdown.sql`
fn is_down_migration(filename: &str) -> bool {
    DownName::parse(filename).is_some()
}

/// The name of a down migration file, split at its `.down` or `_down` marker.
struct DownName<'a> {
    /// The filename up to the marker: `000001_create_users` for
    /// `000001_create_users.down.sql`.
    stem: &'a str,
    /// The character that starts the marker, `.` or `_`.
    separator: char,
}

impl<'a> DownName<'a> {
    fn parse(filename: &'a str) -> Option<Self> {
        let marked_stem = match filename.rsplit_once('.') {
            Some((stem, extension)) if extension.eq_ignore_ascii_case("sql") => stem,
            _ => filename,
        };
        ['.', '_'].into_iter().find_map(|separator| {
            let stem = marked_stem.strip_suffix("down")?.strip_suffix(separator)?;
            Some(Self { stem, separator })
        })
    }

    /// The filenames, minus the `.sql` extension, that the up migration of
    /// this down migration can have, the preferred one first: the stem with
    /// an `up` marker written like the `down` one (`X.up` for `X.down`, `X_up`
    /// for `X_down`), then the stem alone (`X`).
    fn up_names(&self) -> [String; 2] {
        [
            format!("{}{}up", self.stem, self.separator),
            self.stem.to_string(),
        ]
    }
}

/// The order `SqlLoader::load` loads files in, and the down migrations in it
/// that have no up migration.
struct ReplayOrder {
    files: Vec<PathBuf>,
    unpaired_downs: HashSet<PathBuf>,
}

/// Move each down migration in `sorted_files` to directly follow its up
/// migration, so that it is linted against the schema it undoes.
///
/// The up migration of a down migration is the file in the same directory
/// that is not itself a down migration and is named by `DownName::up_names`.
/// Names are compared as written, so the pairing is as case-sensitive as the
/// detection of the `down` marker; the `.sql` extension matches in any case.
/// Several down migrations of one up migration follow it in their sorted
/// order. A down migration without an up migration keeps its place and is
/// returned in `unpaired_downs`, and so does every other file.
fn order_downs_after_their_ups(sorted_files: Vec<PathBuf>) -> ReplayOrder {
    let names: Vec<String> = sorted_files
        .iter()
        .map(|file| {
            file.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .collect();

    let mut ups: HashMap<(Option<&Path>, String), usize> = HashMap::new();
    for (index, file) in sorted_files.iter().enumerate() {
        if is_down_migration(&names[index]) {
            continue;
        }
        if let Some(name) = file.file_stem() {
            ups.entry((file.parent(), name.to_string_lossy().into_owned()))
                .or_insert(index);
        }
    }

    let mut downs_of_up: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut moved_downs: HashSet<usize> = HashSet::new();
    let mut unpaired_downs: HashSet<PathBuf> = HashSet::new();
    for (index, file) in sorted_files.iter().enumerate() {
        let Some(down) = DownName::parse(&names[index]) else {
            continue;
        };
        let up = down
            .up_names()
            .into_iter()
            .find_map(|name| ups.get(&(file.parent(), name)));
        match up {
            Some(up) => {
                downs_of_up.entry(*up).or_default().push(index);
                moved_downs.insert(index);
            }
            None => {
                unpaired_downs.insert(file.clone());
            }
        }
    }

    let order: Vec<usize> = (0..sorted_files.len())
        .filter(|index| !moved_downs.contains(index))
        .flat_map(|index| {
            let downs = downs_of_up.remove(&index).unwrap_or_default();
            std::iter::once(index).chain(downs)
        })
        .collect();

    let mut files: Vec<Option<PathBuf>> = sorted_files.into_iter().map(Some).collect();
    ReplayOrder {
        files: order
            .into_iter()
            .filter_map(|index| files[index].take())
            .collect(),
        unpaired_downs,
    }
}

/// The warning for a linted down migration that has no up migration (see
/// `MigrationHistory::unpaired_downs`). It is how a forward migration that is
/// only named like a down migration (`V012__scale_down.sql`) gets noticed.
pub fn unpaired_down_warning(file: &Path) -> String {
    format!(
        "'{}' is treated as a down migration, but no up migration with the matching name was \
         found in its directory. Its findings are capped to INFO, it is linted against the \
         schema at its place in the filename order, and its changes are not applied to the \
         schema later migrations are linted against. If it is a forward migration, rename it \
         so that its name does not end in `_down` or `.down` before the `.sql` extension.",
        file.display()
    )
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
        assert!(unit.run_in_transaction);
        assert!(!unit.is_down);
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

    #[test]
    fn test_is_down_migration_dot_suffix() {
        assert!(is_down_migration("V001__create_users.down.sql"));
        assert!(is_down_migration("000001_create_users.down.sql"));
    }

    #[test]
    fn test_is_down_migration_underscore_suffix() {
        assert!(is_down_migration("V001__create_users_down.sql"));
        assert!(is_down_migration("000001_create_users_down.sql"));
    }

    #[test]
    fn test_is_down_migration_case_insensitive_extension() {
        for ext in ["sql", "sqL", "sQl", "sQL", "Sql", "SqL", "SQl", "SQL"] {
            assert!(is_down_migration(&format!("V001__drop.down.{ext}")));
            assert!(is_down_migration(&format!("V001__drop_down.{ext}")));
            assert!(!is_down_migration(&format!("V001__create_users.{ext}")));
            assert!(!is_down_migration(&format!("V001__drop.DOWN.{ext}")));
            assert!(!is_down_migration(&format!("V001__drop_DOWN.{ext}")));
        }
    }

    #[test]
    fn test_is_not_down_migration_regular_files() {
        assert!(!is_down_migration("V001__create_users.sql"));
        assert!(!is_down_migration("000001_create_users.sql"));
    }

    #[test]
    fn test_is_not_down_false_positive_contains_down() {
        // "down" appears in the name but is not a suffix — must NOT match
        assert!(!is_down_migration("downtown_orders.sql"));
        assert!(!is_down_migration("V001_shutdown.sql"));
        assert!(!is_down_migration("markdown_notes.sql"));
        assert!(!is_down_migration("V002__breakdown_tables.sql"));
        assert!(!is_down_migration("V003__download_cache.sql"));
    }

    #[test]
    fn test_load_file_down_migration_dot() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let file_path = dir.path().join("V001__create_users.down.sql");
        fs::write(&file_path, "DROP TABLE users;").expect("Failed to write test file");

        let unit = SqlLoader::default()
            .load_file(&file_path)
            .expect("Failed to load file");
        assert!(unit.is_down);
    }

    #[test]
    fn test_load_file_down_migration_underscore() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let file_path = dir.path().join("V001__create_users_down.sql");
        fs::write(&file_path, "DROP TABLE users;").expect("Failed to write test file");

        let unit = SqlLoader::default()
            .load_file(&file_path)
            .expect("Failed to load file");
        assert!(unit.is_down);
    }

    #[test]
    fn test_load_file_not_down_migration() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let file_path = dir.path().join("V001__create_users.sql");
        fs::write(&file_path, "CREATE TABLE users (id int);").expect("Failed to write test file");

        let unit = SqlLoader::default()
            .load_file(&file_path)
            .expect("Failed to load file");
        assert!(!unit.is_down);
    }

    fn paths(files: &[&str]) -> Vec<PathBuf> {
        files.iter().map(PathBuf::from).collect()
    }

    fn replay_order_of(files: &[&str]) -> Vec<PathBuf> {
        let mut files = paths(files);
        sort_by_file_name(&mut files);
        order_downs_after_their_ups(files).files
    }

    fn unpaired_downs_of(files: &[&str]) -> Vec<PathBuf> {
        let mut files = paths(files);
        sort_by_file_name(&mut files);
        let mut unpaired: Vec<PathBuf> = order_downs_after_their_ups(files)
            .unpaired_downs
            .into_iter()
            .collect();
        unpaired.sort();
        unpaired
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
    fn an_unpadded_down_follows_its_up_in_numeric_order() {
        assert_eq!(
            replay_order_of(&[
                "m/10_items.down.sql",
                "m/10_items.up.sql",
                "m/2_orders.down.sql",
                "m/2_orders.up.sql",
            ]),
            paths(&[
                "m/2_orders.up.sql",
                "m/2_orders.down.sql",
                "m/10_items.up.sql",
                "m/10_items.down.sql",
            ])
        );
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

    #[test]
    fn a_dot_down_follows_its_dot_up() {
        assert_eq!(
            replay_order_of(&["m/000001_users.down.sql", "m/000001_users.up.sql"]),
            paths(&["m/000001_users.up.sql", "m/000001_users.down.sql"])
        );
    }

    #[test]
    fn an_underscore_down_follows_its_underscore_up() {
        assert_eq!(
            replay_order_of(&["m/V001__users_down.sql", "m/V001__users_up.sql"]),
            paths(&["m/V001__users_up.sql", "m/V001__users_down.sql"])
        );
    }

    #[test]
    fn an_underscore_down_follows_the_up_named_by_its_bare_stem() {
        assert_eq!(
            replay_order_of(&[
                "m/V001__users.sql",
                "m/V001__users_archive.sql",
                "m/V001__users_down.sql",
            ]),
            paths(&[
                "m/V001__users.sql",
                "m/V001__users_down.sql",
                "m/V001__users_archive.sql",
            ])
        );
    }

    #[test]
    fn a_dot_down_follows_the_up_named_by_its_bare_stem() {
        assert_eq!(
            replay_order_of(&[
                "m/V001__users-archive.sql",
                "m/V001__users.down.sql",
                "m/V001__users.sql"
            ]),
            paths(&[
                "m/V001__users-archive.sql",
                "m/V001__users.sql",
                "m/V001__users.down.sql"
            ])
        );
    }

    #[test]
    fn a_paired_down_is_not_reported_as_unpaired() {
        assert!(
            unpaired_downs_of(&[
                "m/000001_users.down.sql",
                "m/000001_users.up.sql",
                "m/V002__orders.sql",
                "m/V002__orders_down.sql",
            ])
            .is_empty()
        );
    }

    #[test]
    fn a_down_without_an_up_keeps_its_sort_position_and_is_unpaired() {
        let files = [
            "m/V011__orders.sql",
            "m/V012__scale_down.sql",
            "m/V013__items.sql",
        ];

        assert_eq!(replay_order_of(&files), paths(&files));
        assert_eq!(
            unpaired_downs_of(&files),
            paths(&["m/V012__scale_down.sql"])
        );
    }

    #[test]
    fn files_that_are_not_moved_keep_their_sort_order() {
        assert_eq!(
            replay_order_of(&[
                "m/000001_a.down.sql",
                "m/000001_a.up.sql",
                "m/000002_b.up.sql",
                "m/000003_c.down.sql",
                "m/000003_c.up.sql",
                "m/000004_d_down.sql",
                "m/000005_e.up.sql",
            ]),
            paths(&[
                "m/000001_a.up.sql",
                "m/000001_a.down.sql",
                "m/000002_b.up.sql",
                "m/000003_c.up.sql",
                "m/000003_c.down.sql",
                "m/000004_d_down.sql",
                "m/000005_e.up.sql",
            ])
        );
    }

    #[test]
    fn two_downs_of_one_up_both_follow_it_in_sort_order() {
        let files = [
            "m/V001__users.down.sql",
            "m/V001__users.sql",
            "m/V001__users_down.sql",
        ];

        assert_eq!(
            replay_order_of(&files),
            paths(&[
                "m/V001__users.sql",
                "m/V001__users.down.sql",
                "m/V001__users_down.sql"
            ])
        );
        assert!(unpaired_downs_of(&files).is_empty());
    }

    #[test]
    fn a_dot_down_prefers_the_dot_up_over_the_bare_stem() {
        assert_eq!(
            replay_order_of(&[
                "m/V001__users.down.sql",
                "m/V001__users.sql",
                "m/V001__users.up.sql"
            ]),
            paths(&[
                "m/V001__users.sql",
                "m/V001__users.up.sql",
                "m/V001__users.down.sql"
            ])
        );
    }

    #[test]
    fn an_underscore_down_prefers_the_underscore_up_over_the_bare_stem() {
        assert_eq!(
            replay_order_of(&[
                "m/V001__users.sql",
                "m/V001__users_down.sql",
                "m/V001__users_up.sql"
            ]),
            paths(&[
                "m/V001__users.sql",
                "m/V001__users_up.sql",
                "m/V001__users_down.sql"
            ])
        );
    }

    #[test]
    fn a_down_does_not_pair_with_an_up_marked_with_the_other_separator() {
        let dot_down = ["m/V001__users.down.sql", "m/V001__users_up.sql"];
        let underscore_down = ["m/V002__orders.up.sql", "m/V002__orders_down.sql"];

        assert_eq!(replay_order_of(&dot_down), paths(&dot_down));
        assert_eq!(
            unpaired_downs_of(&dot_down),
            paths(&["m/V001__users.down.sql"])
        );
        assert_eq!(replay_order_of(&underscore_down), paths(&underscore_down));
        assert_eq!(
            unpaired_downs_of(&underscore_down),
            paths(&["m/V002__orders_down.sql"])
        );
    }

    #[test]
    fn a_down_does_not_pair_with_an_up_in_another_directory() {
        let files = ["b/000001_users.down.sql", "a/000001_users.up.sql"];

        assert_eq!(replay_order_of(&files), paths(&files));
        assert_eq!(
            unpaired_downs_of(&files),
            paths(&["b/000001_users.down.sql"])
        );
    }

    #[test]
    fn a_down_pairs_with_the_up_of_its_own_directory_when_two_directories_share_a_stem() {
        assert_eq!(
            replay_order_of(&[
                "a/000001_users.down.sql",
                "b/000001_users.down.sql",
                "a/000001_users.up.sql",
                "b/000001_users.up.sql",
            ]),
            paths(&[
                "a/000001_users.up.sql",
                "a/000001_users.down.sql",
                "b/000001_users.up.sql",
                "b/000001_users.down.sql",
            ])
        );
    }

    #[test]
    fn a_down_does_not_pair_with_a_file_that_is_itself_a_down() {
        let files = ["m/V001__scale_down.sql", "m/V001__scale_down_down.sql"];

        assert_eq!(replay_order_of(&files), paths(&files));
        assert_eq!(unpaired_downs_of(&files), paths(&files));
    }

    #[test]
    fn a_down_does_not_pair_with_an_up_whose_stem_differs_in_case() {
        let files = ["m/V001__Users.sql", "m/V001__users_down.sql"];

        assert_eq!(replay_order_of(&files), paths(&files));
        assert_eq!(
            unpaired_downs_of(&files),
            paths(&["m/V001__users_down.sql"])
        );
    }

    #[test]
    fn a_down_pairs_with_an_up_whose_sql_extension_differs_in_case() {
        assert_eq!(
            replay_order_of(&["m/000001_users.down.sql", "m/000001_users.up.SQL"]),
            paths(&["m/000001_users.up.SQL", "m/000001_users.down.sql"])
        );
    }

    #[rstest::rstest]
    #[case::dot_down("m/000001_users.down.Sql", "m/000001_users.up.sQL")]
    #[case::underscore_down("m/V001__users_down.sqL", "m/V001__users_up.sql")]
    #[case::bare_up("m/V001__users_down.Sql", "m/V001__users.SQl")]
    fn a_down_with_a_mixed_case_sql_extension_follows_its_up(#[case] down: &str, #[case] up: &str) {
        assert_eq!(replay_order_of(&[down, up]), paths(&[up, down]));
        assert!(unpaired_downs_of(&[down, up]).is_empty());
    }

    #[test]
    fn a_file_with_an_uppercase_down_marker_is_an_up_and_is_not_moved() {
        let files = ["m/V001__users.sql", "m/V001__users_DOWN.sql"];

        assert_eq!(replay_order_of(&files), paths(&files));
        assert!(unpaired_downs_of(&files).is_empty());
    }

    #[test]
    fn the_unpaired_down_warning_names_the_file_and_the_rename() {
        assert_eq!(
            unpaired_down_warning(Path::new("migrations/V012__scale_down.sql")),
            "'migrations/V012__scale_down.sql' is treated as a down migration, but no up \
             migration with the matching name was found in its directory. Its findings are \
             capped to INFO, it is linted against the schema at its place in the filename \
             order, and its changes are not applied to the schema later migrations are linted \
             against. If it is a forward migration, rename it so that its name does not end \
             in `_down` or `.down` before the `.sql` extension."
        );
    }

    #[test]
    fn the_loader_orders_a_down_after_its_up_and_reports_only_the_unpaired_down() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        for (file, sql) in [
            ("000001_users.down.sql", "DROP TABLE users;"),
            ("000001_users.up.sql", "CREATE TABLE users (id int);"),
            (
                "000002_scale_down.sql",
                "ALTER TABLE users ADD COLUMN plan text;",
            ),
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
                "000001_users.up.sql",
                "000001_users.down.sql",
                "000002_scale_down.sql"
            ]
        );
        assert_eq!(
            history.unpaired_downs,
            HashSet::from([dir.path().join("000002_scale_down.sql")])
        );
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

        let loader = SqlLoader::new(false);
        let unit = loader.load_file(&file_path).expect("Failed to load file");
        assert!(!unit.run_in_transaction);
    }

    #[test]
    fn test_loader_default_produces_transaction_true() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let file_path = dir.path().join("V001__create_users.sql");
        fs::write(&file_path, "CREATE TABLE users (id integer PRIMARY KEY);")
            .expect("Failed to write test file");

        let loader = SqlLoader::default();
        let unit = loader.load_file(&file_path).expect("Failed to load file");
        assert!(unit.run_in_transaction);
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
}
