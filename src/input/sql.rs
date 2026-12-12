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
    /// within it and its subdirectories are loaded, sorted lexicographically
    /// by filename) or a direct path to a `.sql` file.
    ///
    /// Files that fail to read or parse are reported as errors. A
    /// subdirectory that cannot be read is skipped with a warning on stderr;
    /// a configured path that cannot be read is an error. A file reached
    /// through more than one path (a directory listed with its parent) is
    /// loaded once.
    ///
    /// The loader collects all SQL files across all paths, sorts them, moves
    /// each down migration to directly follow its up migration, and returns
    /// the complete migration history. A down migration without an up migration
    /// keeps its sort position and is listed in
    /// `MigrationHistory::unpaired_downs`.
    pub fn load(&self, paths: &[PathBuf]) -> Result<MigrationHistory, LoadError> {
        let mut sql_files: Vec<PathBuf> = Vec::new();

        for path in paths {
            if path.is_dir() {
                let collected = collect_sql_files(path)?;
                for unreadable in &collected.unreadable_subdirectories {
                    eprintln!("Warning: {}", unreadable_subdirectory_warning(unreadable));
                }
                sql_files.extend(collected.sql_files);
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

        let mut sql_files = without_repeated_files(sql_files);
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

/// The `.sql` files under a directory, and the subdirectories that were
/// skipped because they could not be read.
struct CollectedFiles {
    sql_files: Vec<PathBuf>,
    unreadable_subdirectories: Vec<UnreadableDirectory>,
}

struct UnreadableDirectory {
    path: PathBuf,
    error: std::io::Error,
}

/// Collect all `.sql` files from a directory and its subdirectories.
///
/// The files of a directory come first, in name order, then those of its
/// subdirectories, in name order. A subdirectory whose name starts with `.`
/// is skipped, and so is a symbolic link to a directory, which could lead
/// back into the tree. A symbolic link to a file is loaded.
///
/// A subdirectory that cannot be read is skipped and returned in
/// `unreadable_subdirectories`. Failing to read `dir` itself is an error.
fn collect_sql_files(dir: &Path) -> Result<CollectedFiles, LoadError> {
    walk_sql_files(dir, list_directory)
}

/// `collect_sql_files` with the reading of one directory passed in as `list`.
fn walk_sql_files(
    dir: &Path,
    list: impl Fn(&Path) -> std::io::Result<DirectoryListing>,
) -> Result<CollectedFiles, LoadError> {
    let root = list(dir).map_err(|source| LoadError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    let mut collected = CollectedFiles {
        sql_files: Vec::new(),
        unreadable_subdirectories: Vec::new(),
    };
    let mut listings_to_add: Vec<DirectoryListing> = vec![root];

    while let Some(DirectoryListing {
        mut sql_files,
        mut subdirectories,
    }) = listings_to_add.pop()
    {
        sql_files.sort();
        collected.sql_files.extend(sql_files);
        subdirectories.sort();
        for subdirectory in subdirectories.into_iter().rev() {
            match list(&subdirectory) {
                Ok(listing) => listings_to_add.push(listing),
                Err(error) => collected
                    .unreadable_subdirectories
                    .push(UnreadableDirectory {
                        path: subdirectory,
                        error,
                    }),
            }
        }
    }

    Ok(collected)
}

fn unreadable_subdirectory_warning(unreadable: &UnreadableDirectory) -> String {
    format!(
        "cannot read directory '{}', skipping it: {}. Migrations in it are neither replayed \
         nor linted.",
        unreadable.path.display(),
        unreadable.error
    )
}

struct DirectoryListing {
    sql_files: Vec<PathBuf>,
    subdirectories: Vec<PathBuf>,
}

fn list_directory(dir: &Path) -> std::io::Result<DirectoryListing> {
    let mut listing = DirectoryListing {
        sql_files: Vec::new(),
        subdirectories: Vec::new(),
    };

    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            if !is_hidden(&path) {
                listing.subdirectories.push(path);
            }
        } else if is_sql_file(&path) && path.is_file() {
            listing.sql_files.push(path);
        }
    }

    Ok(listing)
}

/// Drop every file that an earlier entry already names, so that a directory
/// listed together with its parent contributes each file once. Two paths
/// name the same file when they canonicalize to the same path.
fn without_repeated_files(files: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    files
        .into_iter()
        .filter(|file| seen.insert(std::fs::canonicalize(file).unwrap_or_else(|_| file.clone())))
        .collect()
}

fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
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

    fn write_migration(root: &Path, relative_path: &str) {
        let file = root.join(relative_path);
        fs::create_dir_all(file.parent().expect("a parent directory")).expect("create dirs");
        fs::write(file, "SELECT 1;").expect("write");
    }

    fn collected_relative_to(root: &Path) -> Vec<PathBuf> {
        collect_sql_files(root)
            .expect("collect failed")
            .sql_files
            .into_iter()
            .map(|file| {
                file.strip_prefix(root)
                    .expect("a file under the root")
                    .to_path_buf()
            })
            .collect()
    }

    #[test]
    fn sql_files_in_subdirectories_are_collected_at_any_depth() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        write_migration(dir.path(), "V001__a.sql");
        write_migration(dir.path(), "2024/V002__b.sql");
        write_migration(dir.path(), "2024/q1/V003__c.sql");
        write_migration(dir.path(), "2024/q1/notes.txt");

        assert_eq!(
            collected_relative_to(dir.path()),
            paths(&["V001__a.sql", "2024/V002__b.sql", "2024/q1/V003__c.sql"])
        );
    }

    #[test]
    fn a_directory_is_collected_before_its_subdirectories_each_in_name_order() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        write_migration(dir.path(), "b/V001__same.sql");
        write_migration(dir.path(), "a/z/V001__same.sql");
        write_migration(dir.path(), "a/V001__same.sql");
        write_migration(dir.path(), "V002__top.sql");
        write_migration(dir.path(), "V001__same.sql");

        assert_eq!(
            collected_relative_to(dir.path()),
            paths(&[
                "V001__same.sql",
                "V002__top.sql",
                "a/V001__same.sql",
                "a/z/V001__same.sql",
                "b/V001__same.sql",
            ])
        );
    }

    #[test]
    fn a_hidden_subdirectory_is_not_scanned() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        write_migration(dir.path(), "V001__a.sql");
        write_migration(dir.path(), ".git/V002__b.sql");
        write_migration(dir.path(), "2024/.cache/V003__c.sql");

        assert_eq!(collected_relative_to(dir.path()), paths(&["V001__a.sql"]));
    }

    #[test]
    fn a_directory_named_like_a_sql_file_is_scanned_not_loaded() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        write_migration(dir.path(), "archive.sql/V001__a.sql");

        assert_eq!(
            collected_relative_to(dir.path()),
            paths(&["archive.sql/V001__a.sql"])
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symbolic_link_to_a_directory_is_not_followed_and_one_to_a_file_is_loaded() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        let outside = tempfile::tempdir().expect("Failed to create temp dir");
        write_migration(dir.path(), "V001__a.sql");
        write_migration(outside.path(), "V002__b.sql");
        std::os::unix::fs::symlink(dir.path(), dir.path().join("loop")).expect("symlink");
        std::os::unix::fs::symlink(outside.path(), dir.path().join("linked")).expect("symlink");
        std::os::unix::fs::symlink(
            outside.path().join("V002__b.sql"),
            dir.path().join("V002__b.sql"),
        )
        .expect("symlink");

        assert_eq!(
            collected_relative_to(dir.path()),
            paths(&["V001__a.sql", "V002__b.sql"])
        );
    }

    #[test]
    fn the_loader_orders_the_files_of_all_subdirectories_together_by_filename() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        write_migration(dir.path(), "2025/V003__c.sql");
        write_migration(dir.path(), "2024/V001__a.sql");
        write_migration(dir.path(), "V002__b.sql");
        write_migration(dir.path(), "2024/V004__d.sql");

        let history = SqlLoader::default()
            .load(&[dir.path().to_path_buf()])
            .expect("Failed to load migrations");

        let files: Vec<PathBuf> = history
            .units
            .iter()
            .map(|unit| {
                unit.source_file
                    .strip_prefix(dir.path())
                    .expect("a file under the root")
                    .to_path_buf()
            })
            .collect();
        assert_eq!(
            files,
            paths(&[
                "2024/V001__a.sql",
                "V002__b.sql",
                "2025/V003__c.sql",
                "2024/V004__d.sql",
            ])
        );
    }

    #[test]
    fn the_loader_pairs_a_down_in_a_subdirectory_with_the_up_next_to_it() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        write_migration(dir.path(), "a/000001_users.down.sql");
        write_migration(dir.path(), "a/000001_users.up.sql");
        write_migration(dir.path(), "b/000001_users.down.sql");

        let history = SqlLoader::default()
            .load(&[dir.path().to_path_buf()])
            .expect("Failed to load migrations");

        assert_eq!(
            history.unpaired_downs,
            HashSet::from([dir.path().join("b/000001_users.down.sql")])
        );
    }

    fn loaded_relative_to(root: &Path, configured_paths: &[PathBuf]) -> Vec<PathBuf> {
        SqlLoader::default()
            .load(configured_paths)
            .expect("Failed to load migrations")
            .units
            .iter()
            .map(|unit| {
                unit.source_file
                    .strip_prefix(root)
                    .expect("a file under the root")
                    .to_path_buf()
            })
            .collect()
    }

    #[test]
    fn a_directory_listed_with_its_parent_has_each_file_loaded_once() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        write_migration(dir.path(), "V001__a.sql");
        write_migration(dir.path(), "2024/V002__b.sql");

        let parent_then_child = [dir.path().to_path_buf(), dir.path().join("2024")];
        let child_then_parent = [dir.path().join("2024"), dir.path().to_path_buf()];

        let once = paths(&["V001__a.sql", "2024/V002__b.sql"]);
        assert_eq!(loaded_relative_to(dir.path(), &parent_then_child), once);
        assert_eq!(loaded_relative_to(dir.path(), &child_then_parent), once);
    }

    #[test]
    fn a_file_listed_with_its_directory_spelled_differently_is_loaded_once() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        write_migration(dir.path(), "2024/V002__b.sql");

        let configured = [
            dir.path().to_path_buf(),
            dir.path().join("2024/../2024/V002__b.sql"),
        ];

        assert_eq!(
            loaded_relative_to(dir.path(), &configured),
            paths(&["2024/V002__b.sql"])
        );
    }

    #[test]
    fn files_with_the_same_name_in_two_directories_are_both_loaded() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        write_migration(dir.path(), "a/V001__same.sql");
        write_migration(dir.path(), "b/V001__same.sql");

        assert_eq!(
            loaded_relative_to(dir.path(), &[dir.path().to_path_buf()]),
            paths(&["a/V001__same.sql", "b/V001__same.sql"])
        );
    }

    fn permission_denied() -> std::io::Error {
        std::io::Error::new(std::io::ErrorKind::PermissionDenied, "Permission denied")
    }

    #[test]
    fn a_subdirectory_that_cannot_be_read_is_skipped_and_the_rest_is_collected() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        write_migration(dir.path(), "V001__a.sql");
        write_migration(dir.path(), "pgdata/V002__b.sql");
        write_migration(dir.path(), "z/V003__c.sql");
        let pgdata = dir.path().join("pgdata");

        let collected = walk_sql_files(dir.path(), |directory| {
            if directory == pgdata {
                Err(permission_denied())
            } else {
                list_directory(directory)
            }
        })
        .expect("an unreadable subdirectory is not an error");

        assert_eq!(
            collected.sql_files,
            [
                dir.path().join("V001__a.sql"),
                dir.path().join("z/V003__c.sql")
            ]
        );
        let unreadable: Vec<&Path> = collected
            .unreadable_subdirectories
            .iter()
            .map(|unreadable| unreadable.path.as_path())
            .collect();
        assert_eq!(unreadable, [pgdata.as_path()]);
    }

    #[test]
    fn a_configured_directory_that_cannot_be_read_is_an_error() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");

        let result = walk_sql_files(dir.path(), |_| Err(permission_denied()));

        assert!(
            matches!(result, Err(LoadError::Io { ref path, .. }) if path == dir.path()),
            "expected an IO error naming the configured directory"
        );
    }

    #[test]
    fn the_unreadable_subdirectory_warning_names_the_directory_and_the_error() {
        let warning = unreadable_subdirectory_warning(&UnreadableDirectory {
            path: PathBuf::from("db/migrations/pgdata"),
            error: permission_denied(),
        });

        assert_eq!(
            warning,
            "cannot read directory 'db/migrations/pgdata', skipping it: Permission denied. \
             Migrations in it are neither replayed nor linted."
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_loader_skips_a_subdirectory_without_read_permission() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        write_migration(dir.path(), "V001__a.sql");
        write_migration(dir.path(), "pgdata/V002__b.sql");
        let pgdata = dir.path().join("pgdata");
        fs::set_permissions(&pgdata, fs::Permissions::from_mode(0o000)).expect("chmod");
        let runs_with_permission_checks = fs::read_dir(&pgdata).is_err();

        let loaded = SqlLoader::default().load(&[dir.path().to_path_buf()]);

        fs::set_permissions(&pgdata, fs::Permissions::from_mode(0o755)).expect("chmod");
        let loaded_files: Vec<PathBuf> = loaded
            .expect("an unreadable subdirectory is not an error")
            .units
            .into_iter()
            .map(|unit| unit.source_file)
            .collect();
        if runs_with_permission_checks {
            assert_eq!(loaded_files, [dir.path().join("V001__a.sql")]);
        }
    }

    #[test]
    fn test_collect_sql_files_ignores_non_sql() {
        let dir = tempfile::tempdir().expect("Failed to create temp dir");
        fs::write(dir.path().join("migration.sql"), "SELECT 1;").expect("write");
        fs::write(dir.path().join("changelog.xml"), "<xml/>").expect("write");
        fs::write(dir.path().join("notes.txt"), "notes").expect("write");

        let files = collect_sql_files(dir.path())
            .expect("collect failed")
            .sql_files;
        assert_eq!(files.len(), 1);
        assert!(files[0].to_string_lossy().contains("migration.sql"));
    }
}
