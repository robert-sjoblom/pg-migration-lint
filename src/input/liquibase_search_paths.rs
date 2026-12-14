//! Resource roots of a Liquibase changelog (`[liquibase] search_paths`).
//!
//! Liquibase finds a changelog, and the files it includes, by a name relative
//! to a resource root: the classpath inside an application, `--search-path`
//! on the command line. Without configured roots the loaders use the
//! directory of the master changelog as the only root. With them, the master
//! is opened by its path relative to the root that contains it, and the file
//! names Liquibase reports, which are relative to a root, are mapped back to
//! the files on disk.

use crate::input::{LoadError, RawMigrationUnit};
use std::path::{Path, PathBuf};

/// A master changelog located under one of the configured search paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangelogInSearchPath {
    /// The search path that contains the changelog, as configured.
    pub root: PathBuf,
    /// The changelog's path relative to `root`: the name Liquibase opens it by.
    pub relative_path: PathBuf,
}

/// Why `root` cannot be a search path, or `None` when it is a directory. A
/// lint run and `--validate-config` both report it in these words.
pub fn unusable_search_path(root: &Path) -> Option<String> {
    if root.is_dir() {
        None
    } else if root.exists() {
        Some(format!(
            "liquibase.search_paths entry is not a directory: {}",
            root.display()
        ))
    } else {
        Some(format!(
            "liquibase.search_paths entry not found: {}",
            root.display()
        ))
    }
}

/// Why `liquibase update-sql` cannot take `root`, or `None` when it can: it
/// reads a comma in `--search-path` as a separator between search paths.
pub fn unusable_by_update_sql(root: &Path) -> Option<String> {
    root.as_os_str().to_string_lossy().contains(',').then(|| {
        format!(
            "liquibase.search_paths entry contains a comma, which liquibase update-sql reads as \
             a separator between search paths: {}. Use the bridge JAR, or a directory without a \
             comma in its path",
            root.display()
        )
    })
}

/// Finds the first of `search_paths` that contains `changelog_path`.
///
/// Both sides are canonicalized, so a root written `./src/main/resources` or
/// reached through a symlink still matches; a path that cannot be
/// canonicalized is compared as written.
///
/// # Errors
///
/// Returns [`LoadError::Config`] when a search path is not a directory or
/// when no search path contains the changelog.
pub fn locate_changelog(
    changelog_path: &Path,
    search_paths: &[PathBuf],
) -> Result<ChangelogInSearchPath, LoadError> {
    if let Some(message) = search_paths
        .iter()
        .find_map(|root| unusable_search_path(root))
    {
        return Err(LoadError::Config { message });
    }

    let canonical_changelog = canonical_or_as_written(changelog_path);
    search_paths
        .iter()
        .find_map(|root| {
            canonical_changelog
                .strip_prefix(canonical_or_as_written(root))
                .ok()
                .map(|relative_path| ChangelogInSearchPath {
                    root: root.clone(),
                    relative_path: relative_path.to_path_buf(),
                })
        })
        .ok_or_else(|| LoadError::Config {
            message: format!(
                "migrations path {} is not under any liquibase.search_paths entry ({}). \
                 Add the resource root that contains it to search_paths, or remove \
                 search_paths to resolve includes relative to the changelog's directory",
                changelog_path.display(),
                search_paths
                    .iter()
                    .map(|root| root.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        })
}

fn canonical_or_as_written(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Maps the root-relative `source_file` of each unit to the file on disk:
/// under the first search path that has it, as configured, so the result is
/// relative to the working directory when the search path is.
///
/// A file no search path has (a changelog's `logicalFilePath`, for one) is
/// placed under `changelog_root`, the root of the master changelog. Absolute
/// paths are left unchanged.
pub fn resolve_source_paths_in_search_paths(
    units: &mut [RawMigrationUnit],
    search_paths: &[PathBuf],
    changelog_root: &Path,
) {
    for unit in units {
        if unit.source_file.is_absolute() {
            continue;
        }
        let on_disk = search_paths
            .iter()
            .map(|root| root.join(&unit.source_file))
            .find(|candidate| candidate.exists())
            .unwrap_or_else(|| changelog_root.join(&unit.source_file));
        unit.source_file = on_disk;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::TransactionMode;

    fn unit_reported_as(source_file: &str) -> RawMigrationUnit {
        RawMigrationUnit {
            id: "1".to_string(),
            sql: "SELECT 1;".to_string(),
            source_file: PathBuf::from(source_file),
            source_line_offset: 1,
            changelog_file: None,
            transaction_mode: TransactionMode::OneTransactionPerFile,
        }
    }

    fn write_file(path: &Path) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dirs");
        std::fs::write(path, "").expect("write file");
    }

    #[test]
    fn changelog_is_located_relative_to_the_root_that_contains_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let test_resources = dir.path().join("src/test/resources");
        let main_resources = dir.path().join("src/main/resources");
        std::fs::create_dir_all(&test_resources).expect("create dirs");
        let master = main_resources.join("db/changelog/master.yaml");
        write_file(&master);

        let located = locate_changelog(&master, &[test_resources, main_resources.clone()])
            .expect("the second root contains the master");

        assert_eq!(
            located,
            ChangelogInSearchPath {
                root: main_resources,
                relative_path: PathBuf::from("db/changelog/master.yaml"),
            }
        );
    }

    #[test]
    fn root_written_with_dot_components_still_contains_the_changelog() {
        let dir = tempfile::tempdir().expect("tempdir");
        let master = dir.path().join("resources/db/master.yaml");
        write_file(&master);
        let root_with_dots = dir.path().join("resources/db/../../resources");

        let located =
            locate_changelog(&master, &[root_with_dots]).expect("the root contains the master");

        assert_eq!(located.relative_path, PathBuf::from("db/master.yaml"));
    }

    #[test]
    fn changelog_outside_every_root_is_a_config_error_naming_both() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("src/main/resources");
        std::fs::create_dir_all(&root).expect("create dirs");
        let master = dir.path().join("db/master.yaml");
        write_file(&master);

        let error = locate_changelog(&master, std::slice::from_ref(&root))
            .expect_err("the master is outside the root");

        assert_eq!(
            error.to_string(),
            format!(
                "Configuration error: migrations path {} is not under any liquibase.search_paths \
                 entry ({}). Add the resource root that contains it to search_paths, or remove \
                 search_paths to resolve includes relative to the changelog's directory",
                master.display(),
                root.display()
            )
        );
    }

    #[test]
    fn root_that_does_not_exist_is_a_config_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let master = dir.path().join("master.yaml");
        write_file(&master);
        let missing_root = dir.path().join("no-such-root");

        let error = locate_changelog(&master, std::slice::from_ref(&missing_root))
            .expect_err("the root does not exist");

        assert_eq!(
            error.to_string(),
            format!(
                "Configuration error: liquibase.search_paths entry not found: {}",
                missing_root.display()
            )
        );
    }

    #[test]
    fn root_that_is_a_file_is_a_config_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let master = dir.path().join("master.yaml");
        write_file(&master);

        let error = locate_changelog(&master, std::slice::from_ref(&master))
            .expect_err("the root is a file");

        assert_eq!(
            error.to_string(),
            format!(
                "Configuration error: liquibase.search_paths entry is not a directory: {}",
                master.display()
            )
        );
    }

    #[test]
    fn reported_file_maps_to_the_first_root_that_has_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let first_root = dir.path().join("first");
        let second_root = dir.path().join("second");
        std::fs::create_dir_all(&first_root).expect("create dirs");
        write_file(&second_root.join("db/changelog/001.sql"));
        let mut units = vec![unit_reported_as("db/changelog/001.sql")];

        resolve_source_paths_in_search_paths(
            &mut units,
            &[first_root.clone(), second_root.clone()],
            &first_root,
        );

        assert_eq!(
            units[0].source_file,
            second_root.join("db/changelog/001.sql")
        );
    }

    #[test]
    fn reported_file_that_no_root_has_is_placed_under_the_changelog_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("resources");
        std::fs::create_dir_all(&root).expect("create dirs");
        let mut units = vec![unit_reported_as("logical/name.xml")];

        resolve_source_paths_in_search_paths(&mut units, std::slice::from_ref(&root), &root);

        assert_eq!(units[0].source_file, root.join("logical/name.xml"));
    }
}
