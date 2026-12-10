//! Decides which migration files a changed-files list names.
//!
//! A changed entry and a migration file match only when they are the same
//! file. Each entry is resolved to one absolute path first, so that a path
//! which merely ends like a migration's path (another service's file of the
//! same name in a monorepo) never matches.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The files of a `--changed-files` / `--changed-files-from` list, or of a
/// pull request, each resolved to the absolute path it names.
#[derive(Debug, Default)]
pub struct ChangedFiles {
    resolved: HashSet<PathBuf>,
}

impl ChangedFiles {
    /// Resolves the entries of the flat CLI's changed-files list.
    ///
    /// A relative entry names a file in the working directory, as paths on
    /// a command line do. When no such file exists it names a file in the
    /// repository root (`$GITHUB_WORKSPACE`, or else the nearest directory
    /// above the working directory that holds `.git`), since
    /// `git diff --name-only` prints root-relative paths also when it runs
    /// in a subdirectory.
    pub fn from_command_line(files: &[PathBuf]) -> Self {
        let Ok(working_dir) = std::env::current_dir() else {
            return Self::resolved_against(files, &[]);
        };
        let repository_root = std::env::var_os("GITHUB_WORKSPACE")
            .map(PathBuf::from)
            .or_else(|| enclosing_git_repository(&working_dir));

        let mut base_dirs = vec![working_dir];
        base_dirs.extend(repository_root);
        Self::resolved_against(files, &base_dirs)
    }

    /// Resolves each relative entry of `files` against the first of
    /// `base_dirs` that holds a file of that name. An entry no base
    /// directory holds, such as a deleted file, keeps one spelling per base
    /// directory and so only matches a migration file that does not exist
    /// either.
    pub fn resolved_against(files: &[PathBuf], base_dirs: &[PathBuf]) -> Self {
        let mut resolved = HashSet::new();
        for file in files {
            if file.is_absolute() || base_dirs.is_empty() {
                resolved.insert(comparable_path(file));
                continue;
            }
            match base_dirs
                .iter()
                .find_map(|base| std::fs::canonicalize(base.join(file)).ok())
            {
                Some(existing) => {
                    resolved.insert(existing);
                }
                None => resolved.extend(
                    base_dirs
                        .iter()
                        .map(|base| comparable_path(&base.join(file))),
                ),
            }
        }
        Self { resolved }
    }

    /// Whether the list names `migration_file`, a path as a migration unit
    /// carries it: absolute, or relative to the working directory.
    pub fn names(&self, migration_file: &Path) -> bool {
        self.resolved.contains(&comparable_path(migration_file))
    }
}

/// `path` with symlinks, `.` and `..` resolved, or, for a file that does
/// not exist, made absolute against the working directory.
fn comparable_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

fn enclosing_git_repository(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|ancestor| ancestor.join(".git").exists())
        .map(Path::to_path_buf)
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
                "db/migrations/V002__index.sql",
                "services/a/db/migrations/V002__index.sql",
                "services/b/db/migrations/V002__index.sql",
            ] {
                let path = root.path().join(file);
                std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
                std::fs::write(path, "").expect("write");
            }
            Self { root }
        }

        fn path(&self, relative: &str) -> PathBuf {
            self.root.path().join(relative)
        }

        fn changed(&self, entry: &str, base_dirs: &[&str]) -> ChangedFiles {
            let base_dirs: Vec<PathBuf> = base_dirs.iter().map(|dir| self.path(dir)).collect();
            ChangedFiles::resolved_against(&[PathBuf::from(entry)], &base_dirs)
        }
    }

    const SERVICE_A_FILE: &str = "services/a/db/migrations/V002__index.sql";
    const SERVICE_B_FILE: &str = "services/b/db/migrations/V002__index.sql";

    #[test]
    fn a_repository_relative_entry_names_only_that_file() {
        let repo = Monorepo::new();

        let changed = repo.changed(SERVICE_B_FILE, &["services/a", ""]);

        assert!(changed.names(&repo.path(SERVICE_B_FILE)));
        assert!(!changed.names(&repo.path(SERVICE_A_FILE)));
    }

    #[test]
    fn an_entry_found_in_the_first_base_directory_is_not_looked_up_in_the_next() {
        let repo = Monorepo::new();

        let changed = repo.changed("db/migrations/V002__index.sql", &["services/a", ""]);

        assert!(changed.names(&repo.path(SERVICE_A_FILE)));
        assert!(!changed.names(&repo.path("db/migrations/V002__index.sql")));
    }

    #[test]
    fn a_pull_request_path_is_resolved_against_the_repository_root_only() {
        let repo = Monorepo::new();

        let changed = repo.changed("db/migrations/V002__index.sql", &[""]);

        assert!(changed.names(&repo.path("db/migrations/V002__index.sql")));
        assert!(!changed.names(&repo.path(SERVICE_A_FILE)));
    }

    #[test]
    fn an_absolute_entry_names_that_file() {
        let repo = Monorepo::new();
        let absolute = repo.path(SERVICE_A_FILE);

        let changed = ChangedFiles::resolved_against(std::slice::from_ref(&absolute), &[]);

        assert!(changed.names(&absolute));
        assert!(!changed.names(&repo.path(SERVICE_B_FILE)));
    }

    #[test]
    fn a_path_that_only_ends_like_a_migration_names_nothing() {
        let repo = Monorepo::new();

        let changed = repo.changed("a/db/migrations/V002__index.sql", &["services/a", ""]);

        assert!(!changed.names(&repo.path(SERVICE_A_FILE)));
    }

    #[test]
    fn a_bare_filename_names_nothing_outside_the_base_directories() {
        let repo = Monorepo::new();

        let changed = repo.changed("V002__index.sql", &["services/a", ""]);

        assert!(!changed.names(&repo.path(SERVICE_A_FILE)));
    }

    #[test]
    fn dot_components_and_symlink_free_spellings_of_one_file_match() {
        let repo = Monorepo::new();

        let changed = repo.changed("./db/../db/migrations/V002__index.sql", &["services/a"]);

        assert!(changed.names(&repo.path("services/a/./db/migrations/V002__index.sql")));
    }

    #[test]
    fn a_missing_file_matches_a_missing_migration_of_the_same_spelling() {
        let repo = Monorepo::new();

        let changed = repo.changed("changelog/gone.xml", &["services/a", ""]);

        assert!(changed.names(&repo.path("services/a/changelog/gone.xml")));
        assert!(changed.names(&repo.path("changelog/gone.xml")));
        assert!(!changed.names(&repo.path("services/b/changelog/gone.xml")));
    }

    #[test]
    fn the_enclosing_git_repository_is_the_nearest_ancestor_with_a_dot_git() {
        let repo = Monorepo::new();
        std::fs::create_dir(repo.path(".git")).expect("mkdir");

        assert_eq!(
            enclosing_git_repository(&repo.path("services/a")),
            Some(repo.root.path().to_path_buf())
        );
    }
}
