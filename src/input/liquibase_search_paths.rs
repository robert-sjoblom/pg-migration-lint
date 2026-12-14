//! Resource roots of a Liquibase changelog (`[liquibase] search_paths`).
//!
//! Liquibase finds a changelog, and the files it includes, by a name relative
//! to a resource root: the classpath inside an application, `--search-path`
//! on the command line. Without configured roots the bridge uses the
//! directory of the master changelog as the only root. With them, the master
//! is opened by its path relative to the root that contains it, and the file
//! names Liquibase reports, which are relative to a root, are mapped back to
//! the files on disk.

use crate::input::LoadError;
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
