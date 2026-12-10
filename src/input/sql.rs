//! SQL file loading
//!
//! Reads `.sql` migration files from disk, parses them into IR using the
//! pg_query parser, and returns parser-form `MigrationUnit`s, which
//! `normalize::resolve_units` prepares for catalog replay and linting.

use crate::input::{LoadError, MigrationHistory, MigrationUnit};
use crate::parser::ir::QualifiedName;
use crate::parser::pg_query::parse_sql;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Loader for plain SQL migration files.
///
/// Reads `.sql` files from the configured migration directories, sorted
/// lexicographically by filename. Each file becomes one `MigrationUnit`.
///
/// Down migrations are detected by filename suffix: the stem (minus `.sql`)
/// must end with `.down` or `_down`, in any ASCII case. A down migration undoes its up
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
    /// within it are loaded, sorted lexicographically) or a direct path to
    /// a `.sql` file.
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
                        format!("Path does not exist: {}", path.display()),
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
    pub fn load_file(&self, path: &Path) -> Result<MigrationUnit<QualifiedName>, LoadError> {
        let source = std::fs::read_to_string(path).map_err(|e| LoadError::Io {
            path: path.to_path_buf(),
            source: e,
        })?;

        let statements = parse_sql(&source);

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

/// Collect all `.sql` files from a directory (non-recursive).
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
        if path.is_file() && is_sql_file(&path) {
            files.push(path);
        }
    }

    Ok(files)
}

/// Check if a path has a `.sql` extension.
fn is_sql_file(path: &Path) -> bool {
    path.extension()
        .map(|ext| ext.eq_ignore_ascii_case("sql"))
        .unwrap_or(false)
}

/// Sort lexicographically by filename, whatever the directory, so that the
/// order is deterministic.
fn sort_by_file_name(files: &mut [PathBuf]) {
    files.sort_by(|a, b| {
        let a_name = a.file_name().unwrap_or_default();
        let b_name = b.file_name().unwrap_or_default();
        a_name.cmp(b_name)
    });
}

/// Detect down migration by checking that the filename (minus `.sql` extension)
/// ends with `.down` or `_down`, in any ASCII case.
///
/// Matches: `000001_create_users.down.sql`, `V001__drop_table_down.sql`,
/// `V001__DROP_TABLE.DOWN.SQL`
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
        MARKER_SEPARATORS.into_iter().find_map(|separator| {
            let stem = strip_marker(marked_stem, separator, "down")?;
            Some(Self { stem, separator })
        })
    }

    /// The filenames, minus the `.sql` extension, that the up migration of
    /// this down migration can have, the preferred one first: the stem with
    /// an `up` marker written like the `down` one (`X.up` for `X.down`, `X_up`
    /// for `X_down`), then the stem alone (`X`). Each is spelled as
    /// `up_pairing_name` spells the up migration's own name.
    fn up_names(&self) -> [String; 2] {
        [
            format!("{}{}up", self.stem, self.separator),
            up_pairing_name(self.stem),
        ]
    }
}

/// The characters that can start a `down` or `up` marker.
const MARKER_SEPARATORS: [char; 2] = ['.', '_'];

/// `stem` without a trailing `separator` and `marker`, the marker in any
/// ASCII case: `strip_marker("V1.DOWN", '.', "down")` is `Some("V1")`.
fn strip_marker<'a>(stem: &'a str, separator: char, marker: &str) -> Option<&'a str> {
    let marker_start = stem.len().checked_sub(marker.len())?;
    let written_marker = stem.get(marker_start..)?;
    if !written_marker.eq_ignore_ascii_case(marker) {
        return None;
    }
    stem.get(..marker_start)?.strip_suffix(separator)
}

/// The name an up migration is paired by: its filename minus the `.sql`
/// extension, with a trailing `.up` or `_up` marker in lowercase, so that
/// `X.UP.sql` and `X.up.sql` both pair with `X.down.sql` and `X.DOWN.sql`.
/// The rest of the name is kept as written.
fn up_pairing_name(stem: &str) -> String {
    MARKER_SEPARATORS
        .into_iter()
        .find_map(|separator| {
            strip_marker(stem, separator, "up").map(|rest| format!("{rest}{separator}up"))
        })
        .unwrap_or_else(|| stem.to_string())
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
/// The `down` and `up` markers and the `.sql` extension match in any ASCII
/// case; the rest of the name is compared as written.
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
            ups.entry((file.parent(), up_pairing_name(&name.to_string_lossy())))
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
        }
    }

    #[test]
    fn test_is_down_migration_marker_in_any_case() {
        assert!(is_down_migration("V001__drop.DOWN.sql"));
        assert!(is_down_migration("V001__drop_DOWN.sql"));
        assert!(is_down_migration("V001__drop.Down.SQL"));
        assert!(!is_down_migration("V001__SHUTDOWN.sql"));
        assert!(!is_down_migration("DOWN.sql"));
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

    #[test]
    fn a_dot_down_follows_its_dot_up() {
        assert_eq!(
            replay_order_of(&["m/000001_users.down.sql", "m/000001_users.up.sql"]),
            paths(&["m/000001_users.up.sql", "m/000001_users.down.sql"])
        );
    }

    #[test]
    fn an_uppercase_dot_down_follows_its_uppercase_dot_up() {
        assert_eq!(
            replay_order_of(&["m/000001_users.DOWN.sql", "m/000001_users.UP.sql"]),
            paths(&["m/000001_users.UP.sql", "m/000001_users.DOWN.sql"])
        );
    }

    #[test]
    fn down_and_up_markers_pair_across_cases() {
        assert_eq!(
            replay_order_of(&[
                "m/000001_users.DOWN.sql",
                "m/000001_users.up.sql",
                "m/V002__orders_down.sql",
                "m/V002__orders_UP.SQL",
            ]),
            paths(&[
                "m/000001_users.up.sql",
                "m/000001_users.DOWN.sql",
                "m/V002__orders_UP.SQL",
                "m/V002__orders_down.sql",
            ])
        );
    }

    #[test]
    fn an_uppercase_down_follows_the_up_named_by_its_bare_stem() {
        assert_eq!(
            replay_order_of(&["m/V001__users.DOWN.sql", "m/V001__users.sql"]),
            paths(&["m/V001__users.sql", "m/V001__users.DOWN.sql"])
        );
        assert_eq!(
            unpaired_downs_of(&["m/V001__users.DOWN.sql", "m/V001__users.sql"]),
            paths(&[])
        );
    }

    #[test]
    fn the_name_before_the_marker_pairs_as_written() {
        assert_eq!(
            unpaired_downs_of(&["m/V001__USERS.down.sql", "m/V001__users.up.sql"]),
            paths(&["m/V001__USERS.down.sql"])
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
    fn test_loader_directory() {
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

        // Should be sorted lexicographically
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
