//! Warnings for the entries of a changed-files list that named no loaded
//! migration, so that a typo, a bare filename or the wrong letter case does
//! not end in a silent run that lints nothing.
//!
//! The list may hold every file of a pull request (the GitHub Action passes
//! them all), so only an entry that looks like a migration is reported:
//! see [`unmatched_changed_file_warnings`].

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The directories a relative changed-files entry may be relative to: the
/// working directory, then the repository root when it is known and differs.
/// `git diff --name-only` and GitHub's API give paths relative to the
/// repository root also when the tool runs in a subdirectory.
pub fn changed_file_base_dirs() -> Vec<PathBuf> {
    let Ok(working_dir) = std::env::current_dir() else {
        return Vec::new();
    };
    let repository_root = std::env::var_os("GITHUB_WORKSPACE")
        .map(PathBuf::from)
        .or_else(|| enclosing_git_repository(&working_dir));

    base_dirs(working_dir, repository_root)
}

fn base_dirs(working_dir: PathBuf, repository_root: Option<PathBuf>) -> Vec<PathBuf> {
    let mut dirs = vec![working_dir];
    if let Some(root) = repository_root
        && !dirs.contains(&root)
    {
        dirs.push(root);
    }
    dirs
}

fn enclosing_git_repository(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|ancestor| ancestor.join(".git").exists())
        .map(Path::to_path_buf)
}

/// One warning for each entry of `unmatched` (changed-files entries that
/// matched no migration) that looks like a migration that should have been
/// linted.
///
/// An entry is reported when its extension is the extension of a loaded
/// migration file (compared without letter case) and either
/// - no file of that name exists under any of `base_dirs`, or
/// - the file exists inside one of `migration_paths` (for a path that is a
///   file, such as a Liquibase changelog, inside its directory).
///
/// Every other entry is left alone: a README, source code, or a `.sql` file
/// that exists somewhere else, such as another service's migration in a
/// monorepo.
pub fn unmatched_changed_file_warnings<'a>(
    unmatched: &[&Path],
    migration_files: impl IntoIterator<Item = &'a Path>,
    migration_paths: &[PathBuf],
    base_dirs: &[PathBuf],
) -> Vec<String> {
    let migration_extensions: HashSet<OsString> = migration_files
        .into_iter()
        .filter_map(lowercase_extension)
        .collect();
    let migration_dirs: Vec<PathBuf> = migration_paths
        .iter()
        .filter_map(|path| std::fs::canonicalize(path).ok())
        .map(|path| {
            if path.is_dir() {
                path
            } else {
                path.parent().map(Path::to_path_buf).unwrap_or(path)
            }
        })
        .collect();

    unmatched
        .iter()
        .filter(|entry| {
            lowercase_extension(entry)
                .is_some_and(|extension| migration_extensions.contains(&extension))
        })
        .filter_map(|entry| match existing_file(entry, base_dirs) {
            None => Some(format!(
                "Warning: changed file '{}' was not linted: no such file. \
                 Check the spelling, letter case and directory; \
                 a file the change deleted needs no linting.",
                entry.display()
            )),
            Some(file) => migration_dirs
                .iter()
                .any(|dir| file.starts_with(dir))
                .then(|| {
                    format!(
                        "Warning: changed file '{}' was not linted: it is inside a \
                         configured migrations path but was not loaded as a migration.",
                        entry.display()
                    )
                }),
        })
        .collect()
}

fn lowercase_extension(path: impl AsRef<Path>) -> Option<OsString> {
    path.as_ref()
        .extension()
        .map(|extension| extension.to_ascii_lowercase())
}

fn existing_file(entry: &Path, base_dirs: &[PathBuf]) -> Option<PathBuf> {
    if entry.is_absolute() {
        return std::fs::canonicalize(entry).ok();
    }
    base_dirs
        .iter()
        .find_map(|base| std::fs::canonicalize(base.join(entry)).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Monorepo {
        root: tempfile::TempDir,
    }

    impl Monorepo {
        fn new() -> Self {
            let root = tempfile::tempdir().expect("tempdir");
            for file in [
                "services/a/db/migrations/V001__orders.sql",
                "services/a/db/migrations/nested/V002__skipped.sql",
                "services/a/db/migrations/README.md",
                "services/a/src/queries/report.sql",
                "services/b/db/migrations/V001__orders.sql",
                "README.md",
            ] {
                let path = root.path().join(file);
                std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
                std::fs::write(path, "").expect("write");
            }
            Self { root }
        }

        fn service_a(&self) -> PathBuf {
            self.root.path().join("services/a")
        }

        fn warnings_for(&self, entry: &str) -> Vec<String> {
            let loaded = self.service_a().join("db/migrations/V001__orders.sql");
            unmatched_changed_file_warnings(
                &[Path::new(entry)],
                [loaded.as_path()],
                &[self.service_a().join("db/migrations")],
                &[self.service_a(), self.root.path().to_path_buf()],
            )
        }
    }

    #[test]
    fn a_misspelled_migration_is_reported_as_no_such_file() {
        let warnings = Monorepo::new().warnings_for("db/migrations/V001__ordres.sql");

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with(
                "Warning: changed file 'db/migrations/V001__ordres.sql' was not linted: no such file."
            ),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_bare_filename_is_reported_as_no_such_file() {
        let warnings = Monorepo::new().warnings_for("V001__orders.sql");

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("no such file"), "{warnings:?}");
    }

    #[test]
    fn a_missing_file_with_an_uppercase_migration_extension_is_reported() {
        let warnings = Monorepo::new().warnings_for("db/migrations/V009__GONE.SQL");

        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }

    #[test]
    fn a_file_inside_the_migrations_path_that_was_not_loaded_is_reported() {
        let warnings = Monorepo::new().warnings_for("db/migrations/nested/V002__skipped.sql");

        assert_eq!(
            warnings,
            [
                "Warning: changed file 'db/migrations/nested/V002__skipped.sql' was not linted: \
                 it is inside a configured migrations path but was not loaded as a migration."
            ]
        );
    }

    #[test]
    fn a_repository_relative_entry_inside_the_migrations_path_is_reported() {
        let warnings =
            Monorepo::new().warnings_for("services/a/db/migrations/nested/V002__skipped.sql");

        assert_eq!(warnings.len(), 1, "{warnings:?}");
    }

    #[test]
    fn another_services_migration_is_not_reported() {
        let warnings = Monorepo::new().warnings_for("services/b/db/migrations/V001__orders.sql");

        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn an_sql_file_outside_the_migrations_path_is_not_reported() {
        let warnings = Monorepo::new().warnings_for("src/queries/report.sql");

        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn a_file_without_a_migration_extension_is_not_reported() {
        let repo = Monorepo::new();

        for entry in [
            "README.md",
            "db/migrations/README.md",
            "src/main.rs",
            "Makefile",
        ] {
            let warnings = repo.warnings_for(entry);
            assert!(warnings.is_empty(), "{entry}: {warnings:?}");
        }
    }

    #[test]
    fn nothing_is_reported_when_no_migration_was_loaded() {
        let repo = Monorepo::new();

        let warnings = unmatched_changed_file_warnings(
            &[Path::new("db/migrations/V001__ordres.sql")],
            [],
            &[repo.service_a().join("db/migrations")],
            &[repo.service_a()],
        );

        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn the_repository_root_follows_the_working_directory() {
        let dirs = base_dirs(PathBuf::from("/repo/services/a"), Some("/repo".into()));

        assert_eq!(
            dirs,
            [PathBuf::from("/repo/services/a"), PathBuf::from("/repo")]
        );
    }

    #[test]
    fn a_repository_root_equal_to_the_working_directory_is_listed_once() {
        let dirs = base_dirs(PathBuf::from("/repo"), Some("/repo".into()));

        assert_eq!(dirs, [PathBuf::from("/repo")]);
    }

    #[test]
    fn the_enclosing_git_repository_is_the_nearest_ancestor_with_a_dot_git() {
        let repo = Monorepo::new();
        std::fs::create_dir(repo.root.path().join(".git")).expect("mkdir");

        assert_eq!(
            enclosing_git_repository(&repo.service_a()),
            Some(repo.root.path().to_path_buf())
        );
    }
}
