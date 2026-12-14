//! Path helpers of the binary.
//!
//! [`RunDirectories`] holds the two directories a run reads relative paths
//! from: the working directory and the repository root. Changed-file
//! matching (`changed_files::ChangedFiles`) and `github::filter::PathNormalizer`
//! (routing findings against GitHub's `hunks` map) both take them from it,
//! so a run has one answer to where the repository starts.
//!
//! [`without_curdir_components`] exists because `Path`'s `Eq`/`Hash`/`ends_with`
//! all treat a leading `./` as a real, significant [`Component::CurDir`]
//! rather than a no-op, and the default bare-filename config lookup
//! (`Config::resolve_paths` falling back to `Path::new(".")` as
//! `config_dir`) produces `unit.source_file`s like `./migrations/foo.sql`.
//!
//! [`report_path`] is the one rule for the path a report names a finding's
//! file by (SPEC §7.4). It runs after changed-file matching, which never
//! sees its result.

use std::path::{Component, Path, PathBuf};

/// Drops a leading `./` from `path` (a real [`Component::CurDir`], which
/// `Path`'s `Eq`/`Hash`/`ends_with` treat as significant) -- [`Path::components`]
/// already normalizes away interior `.` components, so this only ever
/// matters for a leading one.
///
/// Only `github-review` compares paths this way, so without that feature
/// it is unused.
#[cfg_attr(not(feature = "github-review"), allow(dead_code))]
pub fn without_curdir_components(path: &Path) -> PathBuf {
    let mut cleaned = PathBuf::new();
    for component in path.components() {
        if component != Component::CurDir {
            cleaned.push(component);
        }
    }

    if cleaned.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        cleaned
    }
}

/// `path` without its `.` components and with each `dir/..` pair removed,
/// worked out from the text alone: the filesystem is not read, so a symlink
/// is not resolved. `..` components that climb above the start of a relative
/// path are kept, and those that climb above the root of an absolute path
/// are dropped, as the root is its own parent.
pub fn lexically_normalized(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match normalized.components().next_back() {
                Some(Component::Normal(_)) => {
                    normalized.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                Some(Component::ParentDir | Component::CurDir) | None => {
                    normalized.push(component);
                }
            },
            Component::Normal(_) | Component::RootDir | Component::Prefix(_) => {
                normalized.push(component);
            }
        }
    }

    if normalized.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        normalized
    }
}

/// The file `path` names, in a form two spellings of one file share:
/// resolved by the filesystem when the file exists (symlinks included),
/// and otherwise made absolute against `base` with its `.` components and
/// `dir/..` pairs removed. An absolute `path` ignores `base`.
pub fn comparable_file(path: &Path, base: &Path) -> PathBuf {
    let absolute = base.join(path);
    std::fs::canonicalize(&absolute).unwrap_or_else(|_| lexically_normalized(&absolute))
}

/// The directories a run takes relative paths from: its working directory
/// and, when one is found, the root of the repository it runs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunDirectories {
    working_dir: PathBuf,
    repository_root: Option<PathBuf>,
    /// `$GITHUB_WORKSPACE` when it holds the working directory: no
    /// directory above it is the repository root.
    highest_directory_searched: Option<PathBuf>,
    /// The directory above which nothing is looked at: the one above, or
    /// the one a test gives ([`Self::found_within`]). `None` is the top
    /// of the filesystem.
    search_ends_at: Option<PathBuf>,
}

impl RunDirectories {
    /// The directories of this process. The repository root is the nearest
    /// directory at or above the working directory that holds `.git` (a
    /// directory, or the file of a worktree or submodule). Under GitHub
    /// Actions the search does not climb above `$GITHUB_WORKSPACE`, which
    /// is the root when no `.git` is found, so a checkout made without one
    /// still has a root and a `.git` above the workspace is never taken
    /// for the repository. Without `.git` and without the variable no root
    /// is known.
    pub fn from_env() -> Self {
        let working_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let github_workspace = std::env::var_os("GITHUB_WORKSPACE").map(PathBuf::from);
        Self::found_from(&working_dir, github_workspace.as_deref())
    }

    /// [`Self::from_env`] with the two environment reads passed in.
    fn found_from(working_dir: &Path, github_workspace: Option<&Path>) -> Self {
        Self::found_within(working_dir, github_workspace, None)
    }

    /// [`Self::found_from`] that looks at no directory above
    /// `top_of_the_search`, so that a test's result does not depend on
    /// what lies above its temporary directory. A run passes `None`.
    fn found_within(
        working_dir: &Path,
        github_workspace: Option<&Path>,
        top_of_the_search: Option<&Path>,
    ) -> Self {
        let working_dir = canonicalize_or_keep(working_dir);
        let github_workspace = github_workspace
            .filter(|workspace| !workspace.as_os_str().is_empty())
            .map(canonicalize_or_keep);
        let highest_directory_searched = github_workspace
            .clone()
            .filter(|workspace| working_dir.starts_with(workspace));
        let search_ends_at = highest_directory_searched
            .clone()
            .or(top_of_the_search.map(canonicalize_or_keep));
        let repository_root =
            checkout_at_or_above(&working_dir, search_ends_at.as_deref()).or(github_workspace);
        Self {
            working_dir,
            repository_root,
            highest_directory_searched,
            search_ends_at,
        }
    }

    /// [`Self::from_env`] for a run that lints a pull request, whose
    /// `files` are paths from the repository root, as GitHub gives them.
    ///
    /// The root holds the files, so they say which directory it is where
    /// `.git` alone does not. A path is held by a directory when something
    /// is at that path under it, of any file type, a symbolic link not
    /// followed; a path that is absolute or has a `..` is held by none.
    /// The directories looked at are the working directory and those above
    /// it, no higher than `$GITHUB_WORKSPACE` when it holds the working
    /// directory.
    ///
    /// - When one of them has `.git`, the root is the nearest one with
    ///   `.git` that holds every file, and the nearest one with `.git`
    ///   when none does. A directory without `.git` is never the root
    ///   then, and neither is one whose `.git` is a file (a submodule)
    ///   and that is, or lies under, a path the pull request lists, seen
    ///   from a `.git` directory above it: the pull request made it, and
    ///   a directory the paths name is not the one they start at.
    /// - When none has `.git`, the root is the highest one that holds any
    ///   of the files, provided it holds them all. Otherwise the root is
    ///   that of [`Self::from_env`], and [`PullRequestDirectories`] says
    ///   that the files are not under one directory. Without
    ///   `$GITHUB_WORKSPACE` around the working directory nothing says
    ///   where the tree ends, so only the working directory is looked at:
    ///   the directories above it are not the pull request's, and what
    ///   they hold is nothing a pull request should learn or use.
    ///
    /// So for a run whose working directory is not inside a submodule or
    /// a nested clone, nothing a pull request commits makes a directory
    /// below the root of a checkout with `.git` the root: it can commit no
    /// `.git` directory, and a submodule it adds is a path it lists. A
    /// working directory inside a submodule of the base branch or a
    /// nested clone is the root when it holds every file.
    #[cfg_attr(not(feature = "github-review"), allow(dead_code))]
    pub fn from_env_for_pull_request(files: &[PathBuf]) -> PullRequestDirectories {
        let working_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let github_workspace = std::env::var_os("GITHUB_WORKSPACE").map(PathBuf::from);
        Self::found_from(&working_dir, github_workspace.as_deref()).with_the_root_of(files)
    }

    /// These directories, with the root moved to the directory that holds
    /// the pull request's `files` ([`Self::from_env_for_pull_request`]).
    fn with_the_root_of(self, files: &[PathBuf]) -> PullRequestDirectories {
        let holds_every_file = |dir: &&Path| files.iter().all(|file| is_present_under(dir, file));
        let holds_a_file = |dir: &&Path| files.iter().any(|file| is_present_under(dir, file));
        let searched = self.directories_searched();
        let checkouts: Vec<&Path> = searched
            .iter()
            .copied()
            .filter(|dir| holds_git(dir))
            .collect();

        let mut highest_directory_with_some_of_the_files = None;
        let root_by_files = if checkouts.is_empty() {
            let up_to_the_workspace = if self.highest_directory_searched.is_some() {
                searched.as_slice()
            } else {
                &searched[..searched.len().min(1)]
            };
            let highest_with_a_file = up_to_the_workspace.iter().rev().copied().find(holds_a_file);
            let highest_with_every_file = up_to_the_workspace
                .iter()
                .rev()
                .copied()
                .find(holds_every_file);
            if highest_with_a_file == highest_with_every_file {
                highest_with_a_file
            } else {
                highest_directory_with_some_of_the_files = highest_with_a_file;
                None
            }
        } else {
            let not_made_by_the_pull_request: Vec<&Path> = checkouts
                .iter()
                .copied()
                .filter(|dir| !is_a_submodule_the_files_name(dir, &checkouts, files))
                .collect();
            not_made_by_the_pull_request
                .iter()
                .copied()
                .find(holds_every_file)
                .or(not_made_by_the_pull_request.first().copied())
        }
        .map(Path::to_path_buf);
        let highest_directory_with_some_of_the_files =
            highest_directory_with_some_of_the_files.map(Path::to_path_buf);

        PullRequestDirectories {
            directories: Self {
                repository_root: root_by_files.or_else(|| self.repository_root.clone()),
                ..self
            },
            highest_directory_with_some_of_the_files,
        }
    }

    /// The working directory and the directories above it, nearest first,
    /// up to the highest one a repository root is looked for in.
    fn directories_searched(&self) -> Vec<&Path> {
        let highest = self.search_ends_at.as_deref();
        let mut searched = Vec::new();
        for dir in self.working_dir.ancestors() {
            searched.push(dir);
            if highest == Some(dir) {
                break;
            }
        }
        searched
    }

    /// Directories that are given, not searched for. Each is resolved by
    /// the filesystem when it exists.
    #[cfg(test)]
    pub fn new(working_dir: &Path, repository_root: Option<&Path>) -> Self {
        Self {
            working_dir: canonicalize_or_keep(working_dir),
            repository_root: repository_root.map(canonicalize_or_keep),
            highest_directory_searched: None,
            search_ends_at: None,
        }
    }

    /// A run in `/checkout/service`, a directory of the repository at
    /// `/checkout`. Neither directory exists, so every path is compared as
    /// it is written.
    #[cfg(test)]
    pub fn of_the_service_directory_of_a_checkout() -> Self {
        Self::new(Path::new("/checkout/service"), Some(Path::new("/checkout")))
    }

    /// The working directory of the run.
    pub fn working_dir(&self) -> &Path {
        &self.working_dir
    }

    /// The root of the repository the run is in, when one was found.
    pub fn repository_root(&self) -> Option<&Path> {
        self.repository_root.as_deref()
    }
}

/// The nearest directory from `working_dir` upwards that holds `.git`,
/// looking no higher than `highest`.
fn checkout_at_or_above(working_dir: &Path, highest: Option<&Path>) -> Option<PathBuf> {
    for dir in working_dir.ancestors() {
        if holds_git(dir) {
            return Some(dir.to_path_buf());
        }
        if highest == Some(dir) {
            break;
        }
    }
    None
}

/// The directories of a run that lints a pull request
/// ([`RunDirectories::from_env_for_pull_request`]).
#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "github-review"), allow(dead_code))]
pub struct PullRequestDirectories {
    /// The directories, with the root the files of the pull request gave.
    pub directories: RunDirectories,
    /// Set when no `.git` was found and the files are not under one
    /// directory: the highest directory that holds some of them, which
    /// does not hold them all. The root was not taken from the files then.
    pub highest_directory_with_some_of_the_files: Option<PathBuf>,
}

/// Whether `dir`, one of `checkouts`, is a submodule that the pull request
/// made: its `.git` is a file, and seen from a checkout above it, it is, or
/// lies under, one of the pull request's `files`. A checkout made by a step
/// of the job has a `.git` directory, which a pull request cannot commit.
fn is_a_submodule_the_files_name(dir: &Path, checkouts: &[&Path], files: &[PathBuf]) -> bool {
    let git_is_a_file = dir
        .join(".git")
        .symlink_metadata()
        .is_ok_and(|git| !git.is_dir());
    git_is_a_file
        && checkouts
            .iter()
            .filter(|above| **above != dir)
            .filter_map(|above| dir.strip_prefix(above).ok())
            .any(|from_above| {
                files
                    .iter()
                    .any(|file| is_plain_relative(file) && from_above.starts_with(file))
            })
}

fn holds_git(dir: &Path) -> bool {
    dir.join(".git").symlink_metadata().is_ok()
}

/// Whether something is at `file` under `dir`: a file of any type, and a
/// symbolic link itself, not what it links to. A `file` that is not a plain
/// relative path (absolute, or with `..`) could name a place outside `dir`
/// and is under no directory.
fn is_present_under(dir: &Path, file: &Path) -> bool {
    is_plain_relative(file) && dir.join(file).symlink_metadata().is_ok()
}

/// Whether `file` has a component and all of them are names: it is not
/// empty, not absolute and has no `.` or `..`.
fn is_plain_relative(file: &Path) -> bool {
    file.file_name().is_some()
        && file
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

fn canonicalize_or_keep(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The path a report names a finding's file by.
///
/// It has no `./` components and no `dir/..` pairs (removed lexically, see
/// [`lexically_normalized`]) and is relative to `working_dir` when the file
/// is under it, so an absolute path (from an absolute `--config` path), a
/// `./`-prefixed one (from the default config lookup) and `ci/../db/001.sql`
/// (from a config file in `ci/` with `paths = ["../db"]`) come out as the
/// same `db/001.sql`. A file outside `working_dir` keeps its path, with the
/// leading `..` components of a relative one. `strip_prefix`
/// (`[output] strip_prefix`) is then removed from the front when the path
/// starts with it, compared by whole components. An absolute `strip_prefix`
/// is compared with the path before it was made relative.
pub fn report_path(file: &Path, working_dir: Option<&Path>, strip_prefix: Option<&str>) -> PathBuf {
    let cleaned = lexically_normalized(file);
    let relative = working_dir
        .and_then(|dir| relative_to(&cleaned, dir))
        .unwrap_or_else(|| cleaned.clone());

    let prefix = strip_prefix.map(|prefix| lexically_normalized(Path::new(prefix)));
    let without_prefix = |path: &Path| {
        let stripped = path.strip_prefix(prefix.as_ref()?).ok()?;
        (!stripped.as_os_str().is_empty()).then(|| stripped.to_path_buf())
    };
    without_prefix(&cleaned)
        .or_else(|| without_prefix(&relative))
        .unwrap_or(relative)
}

/// An absolute `path` under `dir`, relative to it. The two are compared as
/// written first, then with symlinks resolved, so a path that reaches `dir`
/// through a symlink still counts as under it.
fn relative_to(path: &Path, dir: &Path) -> Option<PathBuf> {
    if path.is_relative() {
        return None;
    }
    let as_written = path.strip_prefix(dir).ok().map(Path::to_path_buf);
    let resolved = || {
        let path = std::fs::canonicalize(path).ok()?;
        let dir = std::fs::canonicalize(dir).ok()?;
        path.strip_prefix(dir).ok().map(Path::to_path_buf)
    };
    as_written
        .or_else(resolved)
        .filter(|relative| !relative.as_os_str().is_empty())
}

#[cfg(test)]
mod run_directories_tests {
    use super::*;

    struct Tree {
        root: tempfile::TempDir,
    }

    impl Tree {
        fn with_directories(directories: &[&str]) -> Self {
            let root = tempfile::tempdir().expect("tempdir");
            for directory in directories {
                std::fs::create_dir_all(root.path().join(directory)).expect("mkdir");
            }
            Self { root }
        }

        fn path(&self, relative: &str) -> PathBuf {
            std::fs::canonicalize(self.root.path())
                .expect("canonical tempdir")
                .join(relative)
        }

        fn repository_root_found_from(
            &self,
            working_dir: &str,
            github_workspace: Option<&str>,
        ) -> Option<PathBuf> {
            let github_workspace = github_workspace.map(|workspace| self.path(workspace));
            RunDirectories::found_from(&self.path(working_dir), github_workspace.as_deref())
                .repository_root()
                .map(Path::to_path_buf)
        }
    }

    #[test]
    fn the_nearest_directory_with_a_git_directory_above_the_working_directory_is_the_root() {
        let tree = Tree::with_directories(&["repo/.git", "repo/services/a/db"]);

        assert_eq!(
            tree.repository_root_found_from("repo/services/a/db", None),
            Some(tree.path("repo"))
        );
    }

    #[test]
    fn a_working_directory_that_holds_the_git_directory_is_the_root() {
        let tree = Tree::with_directories(&["repo/.git"]);

        assert_eq!(
            tree.repository_root_found_from("repo", None),
            Some(tree.path("repo"))
        );
    }

    #[test]
    fn the_git_file_of_a_worktree_marks_the_root() {
        let tree = Tree::with_directories(&["worktree/services/a"]);
        std::fs::write(tree.path("worktree/.git"), "gitdir: elsewhere\n").expect("write .git");

        assert_eq!(
            tree.repository_root_found_from("worktree/services/a", None),
            Some(tree.path("worktree"))
        );
    }

    #[test]
    fn a_checkout_in_a_directory_of_the_github_workspace_is_the_root() {
        let tree = Tree::with_directories(&["workspace/checkout/.git", "workspace/checkout/a"]);

        assert_eq!(
            tree.repository_root_found_from("workspace/checkout/a", Some("workspace")),
            Some(tree.path("workspace/checkout"))
        );
    }

    #[test]
    fn the_github_workspace_is_the_root_of_a_checkout_without_a_git_directory() {
        let tree = Tree::with_directories(&["workspace/services/a"]);

        assert_eq!(
            tree.repository_root_found_from("workspace/services/a", Some("workspace")),
            Some(tree.path("workspace"))
        );
    }

    #[test]
    fn a_git_directory_above_the_github_workspace_is_not_the_root() {
        let tree = Tree::with_directories(&["home/.git", "home/work/workspace/services/a"]);

        assert_eq!(
            tree.repository_root_found_from(
                "home/work/workspace/services/a",
                Some("home/work/workspace")
            ),
            Some(tree.path("home/work/workspace"))
        );
    }

    #[test]
    fn an_empty_github_workspace_is_no_workspace() {
        let tree = Tree::with_directories(&["repo/.git", "repo/a"]);

        let directories = RunDirectories::found_from(&tree.path("repo/a"), Some(Path::new("")));

        assert_eq!(
            directories.repository_root(),
            Some(tree.path("repo").as_path())
        );
    }

    #[test]
    fn an_empty_github_workspace_in_a_tree_without_git_bounds_no_search_and_is_no_root() {
        let tree = Tree::with_directories(&["export/a"]);

        let directories = RunDirectories::found_from(&tree.path("export/a"), Some(Path::new("")));

        assert_eq!(directories.highest_directory_searched, None);
        assert_ne!(directories.repository_root(), Some(Path::new("")));
    }

    #[test]
    fn a_symlinked_working_directory_is_the_directory_it_links_to() {
        let tree = Tree::with_directories(&["repo/.git", "repo/a"]);
        std::os::unix::fs::symlink(tree.path("repo/a"), tree.path("link")).expect("symlink");

        let directories = RunDirectories::found_from(&tree.path("link"), None);

        assert_eq!(directories.working_dir(), tree.path("repo/a"));
        assert_eq!(
            directories.repository_root(),
            Some(tree.path("repo").as_path())
        );
    }

    impl Tree {
        fn with_files(files: &[&str]) -> Self {
            let tree = Self::with_directories(&[]);
            for file in files {
                let path = tree.path(file);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).expect("mkdir");
                }
                std::fs::write(path, "").expect("write file");
            }
            tree
        }

        fn root_of_a_pull_request_found_from(
            &self,
            working_dir: &str,
            github_workspace: &str,
            files: &[&str],
        ) -> Option<PathBuf> {
            let files: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
            RunDirectories::found_from(&self.path(working_dir), Some(&self.path(github_workspace)))
                .with_the_root_of(&files)
                .directories
                .repository_root()
                .map(Path::to_path_buf)
        }
    }

    #[rstest::rstest]
    #[case::the_working_directory_of_a_checkout_without_git_below_the_workspace(
        &["ws/main/db/001.sql"],
        "ws/main",
        &["db/001.sql"],
        "ws/main"
    )]
    #[case::a_directory_between_the_working_directory_and_the_workspace(
        &["ws/main/services/a/db/001.sql"],
        "ws/main/services/a",
        &["services/a/db/001.sql"],
        "ws/main"
    )]
    #[case::the_highest_directory_without_git_that_holds_every_file(
        &["ws/main/db/001.sql", "ws/main/services/a/db/001.sql"],
        "ws/main/services/a",
        &["db/001.sql"],
        "ws/main"
    )]
    #[case::the_workspace_without_git_though_the_working_directory_holds_every_file_too(
        &["ws/db/001.sql", "ws/services/a/db/001.sql"],
        "ws/services/a",
        &["db/001.sql"],
        "ws"
    )]
    #[case::the_workspace_when_no_directory_holds_every_file(
        &["ws/main/db/001.sql", "ws/main/services/a/db/002.sql"],
        "ws/main/services/a",
        &["db/001.sql", "db/002.sql", "db/003.sql"],
        "ws"
    )]
    #[case::the_workspace_of_a_pull_request_without_files(
        &["ws/main/db/001.sql"],
        "ws/main",
        &[],
        "ws"
    )]
    #[case::the_directory_with_git_above_a_working_directory_that_holds_git_and_not_the_file(
        &["ws/.git/HEAD", "ws/services/a/.git/HEAD", "ws/services/a/db/001.sql"],
        "ws/services/a",
        &["services/a/db/001.sql"],
        "ws"
    )]
    #[case::the_nearest_directory_with_git_that_holds_every_file(
        &["ws/.git/HEAD", "ws/db/001.sql", "ws/pr/.git/HEAD", "ws/pr/db/001.sql"],
        "ws/pr",
        &["db/001.sql"],
        "ws/pr"
    )]
    #[case::the_directory_with_git_though_the_working_directory_holds_every_file_too(
        &["ws/.git/HEAD", "ws/db/001.sql", "ws/services/a/db/001.sql"],
        "ws/services/a",
        &["db/001.sql"],
        "ws"
    )]
    #[case::the_directory_with_git_though_only_a_directory_without_git_holds_every_file(
        &["ws/.git/HEAD", "ws/db/001.sql", "ws/main/db/001.sql", "ws/main/db/002.sql"],
        "ws/main",
        &["db/001.sql", "db/002.sql"],
        "ws"
    )]
    #[case::the_nearest_directory_with_git_when_none_holds_every_file(
        &["ws/.git/HEAD", "ws/services/a/.git/HEAD", "ws/services/a/db/001.sql"],
        "ws/services/a",
        &["db/002.sql"],
        "ws/services/a"
    )]
    #[case::never_a_directory_above_the_workspace(
        &["db/001.sql", "ws/main/placeholder"],
        "ws/main",
        &["db/001.sql"],
        "ws"
    )]
    #[case::the_directory_with_git_that_holds_a_listed_directory_where_the_working_directory_holds_a_file(
        &["ws/.git/HEAD", "ws/tools/README.md", "ws/services/a/tools"],
        "ws/services/a",
        &["tools"],
        "ws"
    )]
    #[case::the_workspace_that_holds_a_listed_directory_where_the_working_directory_holds_a_file(
        &["ws/tools/README.md", "ws/services/a/tools"],
        "ws/services/a",
        &["tools"],
        "ws"
    )]
    fn the_root_of_a_pull_request_is(
        #[case] files_on_disk: &[&str],
        #[case] working_dir: &str,
        #[case] pull_request_files: &[&str],
        #[case] root: &str,
    ) {
        let tree = Tree::with_files(files_on_disk);

        assert_eq!(
            tree.root_of_a_pull_request_found_from(working_dir, "ws", pull_request_files),
            Some(tree.path(root))
        );
    }

    #[test]
    fn a_listed_symlink_that_links_nowhere_is_held_by_the_directory_it_is_in() {
        let tree = Tree::with_files(&["ws/main/db/001.sql"]);
        std::os::unix::fs::symlink("no/such/file", tree.path("ws/main/link")).expect("symlink");

        assert_eq!(
            tree.root_of_a_pull_request_found_from("ws/main", "ws", &["db/001.sql", "link"]),
            Some(tree.path("ws/main"))
        );
    }

    #[rstest::rstest]
    #[case::absolute("/ws/main/db/001.sql")]
    #[case::with_a_parent_directory_component("db/../db/001.sql")]
    #[case::with_a_current_directory_component("./db/001.sql")]
    fn a_listed_path_that_is_not_a_plain_relative_path_is_held_by_no_directory(
        #[case] listed: &str,
    ) {
        let tree = Tree::with_files(&["ws/main/db/001.sql"]);
        let listed = listed.replace("/ws/", &format!("{}/", tree.path("ws").display()));

        assert_eq!(
            tree.root_of_a_pull_request_found_from("ws/main", "ws", &[listed.as_str()]),
            Some(tree.path("ws"))
        );
    }

    #[test]
    fn a_github_workspace_that_does_not_hold_the_working_directory_bounds_no_search() {
        let tree = Tree::with_files(&["repo/.git/HEAD", "repo/a/db/001.sql", "elsewhere/ws/x"]);

        let directories =
            RunDirectories::found_from(&tree.path("repo/a"), Some(&tree.path("elsewhere/ws")));

        assert_eq!(directories.highest_directory_searched, None);
        assert_eq!(
            directories.repository_root(),
            Some(tree.path("repo").as_path())
        );
    }

    #[test]
    fn an_empty_listed_path_is_held_by_no_directory() {
        let tree = Tree::with_files(&["ws/main/db/001.sql"]);

        let by_files = RunDirectories::found_from(&tree.path("ws/main"), Some(&tree.path("ws")))
            .with_the_root_of(&[PathBuf::new(), PathBuf::from("db/001.sql")]);

        assert_eq!(
            by_files.highest_directory_with_some_of_the_files,
            Some(tree.path("ws/main"))
        );
    }

    impl Tree {
        /// The directories of a run in `working_dir` with no
        /// `$GITHUB_WORKSPACE` and no `.git` above the tree, whatever is
        /// above the temporary directory the tree is in.
        fn directories_without_git_or_github_workspace(&self, working_dir: &str) -> RunDirectories {
            RunDirectories::found_within(&self.path(working_dir), None, Some(&self.path("")))
        }
    }

    #[test]
    fn without_git_and_without_a_bound_a_working_directory_that_holds_every_file_is_the_root() {
        let tree = Tree::with_files(&["export/main/db/001.sql"]);

        let by_files = tree
            .directories_without_git_or_github_workspace("export/main")
            .with_the_root_of(&[PathBuf::from("db/001.sql")]);

        assert_eq!(
            by_files.directories.repository_root(),
            Some(tree.path("export/main").as_path())
        );
        assert_eq!(by_files.highest_directory_with_some_of_the_files, None);
    }

    #[test]
    fn without_git_and_without_a_bound_no_directory_above_the_working_directory_is_looked_at() {
        let tree = Tree::with_files(&["export/main/services/a/db/001.sql"]);
        let directories =
            tree.directories_without_git_or_github_workspace("export/main/services/a");
        let marked_root = directories.repository_root().map(Path::to_path_buf);

        let by_files = directories.with_the_root_of(&[PathBuf::from("services/a/db/001.sql")]);

        assert_eq!(
            by_files.directories.repository_root(),
            marked_root.as_deref()
        );
        assert_eq!(by_files.highest_directory_with_some_of_the_files, None);
    }

    #[rstest::rstest]
    #[case::and_the_working_directory_holds_none(
        &["export/main/services/a/db/001.sql"],
        &["services/a/db/001.sql"],
        None
    )]
    #[case::and_the_working_directory_holds_them_too(
        &["export/main/db/001.sql", "export/main/services/db/001.sql"],
        &["db/001.sql"],
        Some("export/main/services")
    )]
    fn without_git_and_without_a_bound_the_parent_of_the_working_directory_is_not_the_root_though_it_holds_every_file(
        #[case] files_on_disk: &[&str],
        #[case] pull_request_files: &[&str],
        #[case] root: Option<&str>,
    ) {
        let tree = Tree::with_files(files_on_disk);
        let files: Vec<PathBuf> = pull_request_files.iter().map(PathBuf::from).collect();

        let by_files = tree
            .directories_without_git_or_github_workspace("export/main/services")
            .with_the_root_of(&files);

        assert_eq!(
            by_files
                .directories
                .repository_root()
                .map(Path::to_path_buf),
            root.map(|root| tree.path(root))
        );
        assert_eq!(by_files.highest_directory_with_some_of_the_files, None);
    }

    #[test]
    fn without_git_and_without_a_bound_a_working_directory_that_holds_only_some_files_is_not_the_root()
     {
        let tree = Tree::with_files(&["export/main/db/001.sql"]);
        let directories = tree.directories_without_git_or_github_workspace("export/main");
        let marked_root = directories.repository_root().map(Path::to_path_buf);

        let by_files = directories
            .with_the_root_of(&[PathBuf::from("db/001.sql"), PathBuf::from("etc/hostname")]);

        assert_eq!(
            by_files.directories.repository_root(),
            marked_root.as_deref()
        );
        assert_eq!(
            by_files.highest_directory_with_some_of_the_files,
            Some(tree.path("export/main"))
        );
    }

    #[rstest::rstest]
    #[case::a_file_missing_at_the_workspace_and_every_file_under_the_working_directory(
        &["ws/db/001.sql", "ws/services/a/db/001.sql", "ws/services/a/ghost"],
        "ws/services/a",
        &["db/001.sql", "ghost"],
        "ws"
    )]
    #[case::a_file_missing_in_a_checkout_below_the_workspace(
        &["ws/main/db/001.sql"],
        "ws/main",
        &["db/001.sql", "db/002.sql"],
        "ws/main"
    )]
    #[case::a_path_that_the_workspace_holds_through_the_checkout_below_it(
        &["ws/main/README.md", "ws/main/main/README.md", "ws/main/db/001.sql"],
        "ws/main",
        &["main/README.md", "db/001.sql"],
        "ws"
    )]
    fn without_git_files_that_are_not_under_one_directory_leave_the_workspace_as_the_root(
        #[case] files_on_disk: &[&str],
        #[case] working_dir: &str,
        #[case] pull_request_files: &[&str],
        #[case] highest_directory_with_some_of_the_files: &str,
    ) {
        let tree = Tree::with_files(files_on_disk);
        let files: Vec<PathBuf> = pull_request_files.iter().map(PathBuf::from).collect();

        let by_files = RunDirectories::found_from(&tree.path(working_dir), Some(&tree.path("ws")))
            .with_the_root_of(&files);

        assert_eq!(
            by_files.directories.repository_root(),
            Some(tree.path("ws").as_path())
        );
        assert_eq!(
            by_files.highest_directory_with_some_of_the_files,
            Some(tree.path(highest_directory_with_some_of_the_files))
        );
    }

    impl Tree {
        fn with_a_submodule_at(self, directories: &[&str]) -> Self {
            for directory in directories {
                std::fs::create_dir_all(self.path(directory)).expect("mkdir");
                std::fs::write(self.path(directory).join(".git"), "gitdir: elsewhere\n")
                    .expect("write .git file");
            }
            self
        }
    }

    #[rstest::rstest]
    #[case::the_checkout_above_a_submodule_that_the_pull_request_lists_and_that_holds_every_file(
        &["ws/.git/HEAD", "ws/db/001.sql", "ws/services/a/db/001.sql", "ws/services/a/services/a/x"],
        &["ws/services/a"],
        "ws/services/a",
        &["services/a", "db/001.sql"],
        "ws"
    )]
    #[case::the_checkout_above_a_listed_submodule_when_a_file_is_missing_in_that_checkout(
        &["ws/.git/HEAD", "ws/services/a/db/001.sql", "ws/services/a/services/a/x"],
        &["ws/services/a"],
        "ws/services/a",
        &["services/a", "db/001.sql"],
        "ws"
    )]
    #[case::the_checkout_above_a_submodule_inside_a_listed_submodule(
        &["ws/.git/HEAD", "ws/db/001.sql", "ws/services/a/x/db/001.sql", "ws/services/a/x/services/a/y"],
        &["ws/services/a", "ws/services/a/x"],
        "ws/services/a/x",
        &["services/a", "db/001.sql"],
        "ws"
    )]
    #[case::the_nested_checkout_above_a_submodule_that_is_listed_from_it_and_not_from_the_highest(
        &["ws/.git/HEAD", "ws/mid/.git/HEAD", "ws/mid/db/001.sql", "ws/mid/sub/db/001.sql", "ws/mid/sub/sub"],
        &["ws/mid/sub"],
        "ws/mid/sub",
        &["sub", "db/001.sql"],
        "ws/mid"
    )]
    #[case::a_submodule_that_holds_every_file_and_that_no_listed_path_names(
        &["ws/.git/HEAD", "ws/db/001.sql", "ws/services/a/db/001.sql"],
        &["ws/services/a"],
        "ws/services/a",
        &["db/001.sql"],
        "ws/services/a"
    )]
    #[case::a_submodule_beside_a_listed_path_that_its_name_only_starts_like(
        &["ws/.git/HEAD", "ws/db/001.sql", "ws/services/a", "ws/services/ab/db/001.sql", "ws/services/ab/services/a"],
        &["ws/services/ab"],
        "ws/services/ab",
        &["services/a", "db/001.sql"],
        "ws/services/ab"
    )]
    #[case::a_checkout_with_a_git_directory_that_a_listed_path_names(
        &["ws/.git/HEAD", "ws/db/001.sql", "ws/pr/.git/HEAD", "ws/pr/db/001.sql", "ws/pr/pr"],
        &[],
        "ws/pr",
        &["pr", "db/001.sql"],
        "ws/pr"
    )]
    fn with_a_git_file_below_a_checkout_the_root_of_a_pull_request_is(
        #[case] files_on_disk: &[&str],
        #[case] submodules: &[&str],
        #[case] working_dir: &str,
        #[case] pull_request_files: &[&str],
        #[case] root: &str,
    ) {
        let tree = Tree::with_files(files_on_disk).with_a_submodule_at(submodules);

        assert_eq!(
            tree.root_of_a_pull_request_found_from(working_dir, "ws", pull_request_files),
            Some(tree.path(root))
        );
    }

    #[test]
    fn a_listed_directory_whose_git_entry_is_a_symlink_is_passed_over_like_a_submodule() {
        let tree = Tree::with_files(&[
            "ws/.git/HEAD",
            "ws/db/001.sql",
            "ws/services/a/db/001.sql",
            "ws/services/a/services/a/x",
        ]);
        std::os::unix::fs::symlink("../../.git", tree.path("ws/services/a/.git")).expect("symlink");

        assert_eq!(
            tree.root_of_a_pull_request_found_from(
                "ws/services/a",
                "ws",
                &["services/a", "db/001.sql"]
            ),
            Some(tree.path("ws"))
        );
    }

    #[test]
    fn no_git_directory_up_to_the_highest_directory_searched_is_no_checkout() {
        let tree = Tree::with_directories(&["export/services/a"]);

        assert_eq!(
            checkout_at_or_above(&tree.path("export/services/a"), Some(&tree.path("export"))),
            None
        );
    }

    #[test]
    fn a_missing_file_is_compared_as_written_against_its_base() {
        assert_eq!(
            comparable_file(Path::new("./db/../db/001.sql"), Path::new("/no/such/dir")),
            PathBuf::from("/no/such/dir/db/001.sql")
        );
    }

    #[test]
    fn an_absolute_file_ignores_the_base() {
        assert_eq!(
            comparable_file(Path::new("/no/such/001.sql"), Path::new("/elsewhere")),
            PathBuf::from("/no/such/001.sql")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_file_reached_through_a_symlinked_directory_is_the_file_itself() {
        let tree = Tree::with_directories(&["real/db"]);
        std::fs::write(tree.path("real/db/001.sql"), "SELECT 1;").expect("write file");
        std::os::unix::fs::symlink(tree.path("real"), tree.path("link")).expect("symlink");

        assert_eq!(
            comparable_file(Path::new("link/db/001.sql"), &tree.path("")),
            tree.path("real/db/001.sql")
        );
    }
}

#[cfg(test)]
mod report_path_tests {
    use super::*;

    #[test]
    fn drops_the_leading_dot_slash_of_the_default_config_lookup() {
        assert_eq!(
            report_path(Path::new("./db/migrations/001.sql"), None, None),
            PathBuf::from("db/migrations/001.sql")
        );
    }

    #[test]
    fn an_absolute_path_under_the_working_directory_becomes_relative() {
        assert_eq!(
            report_path(
                Path::new("/repo/db/migrations/001.sql"),
                Some(Path::new("/repo")),
                None
            ),
            PathBuf::from("db/migrations/001.sql")
        );
    }

    #[test]
    fn an_absolute_path_outside_the_working_directory_is_kept() {
        assert_eq!(
            report_path(
                Path::new("/elsewhere/001.sql"),
                Some(Path::new("/repo")),
                None
            ),
            PathBuf::from("/elsewhere/001.sql")
        );
    }

    #[test]
    fn a_relative_path_is_not_resolved_against_the_working_directory() {
        assert_eq!(
            report_path(
                Path::new("../shared/001.sql"),
                Some(Path::new("/repo")),
                None
            ),
            PathBuf::from("../shared/001.sql")
        );
    }

    #[test]
    fn a_parent_dir_component_removes_the_directory_before_it() {
        assert_eq!(
            report_path(Path::new("ci/../db/migrations/001.sql"), None, None),
            PathBuf::from("db/migrations/001.sql")
        );
    }

    #[test]
    fn a_dot_slash_between_a_directory_and_its_parent_dir_component_is_skipped() {
        assert_eq!(
            report_path(Path::new("./ci/./../db/001.sql"), None, None),
            PathBuf::from("db/001.sql")
        );
    }

    #[test]
    fn parent_dir_components_above_the_start_of_a_relative_path_are_kept() {
        assert_eq!(
            report_path(Path::new("ci/../../shared/sub/../001.sql"), None, None),
            PathBuf::from("../shared/001.sql")
        );
    }

    #[test]
    fn an_absolute_path_with_a_parent_dir_component_becomes_relative() {
        assert_eq!(
            report_path(
                Path::new("/repo/ci/../db/001.sql"),
                Some(Path::new("/repo")),
                None
            ),
            PathBuf::from("db/001.sql")
        );
    }

    #[test]
    fn an_absolute_path_that_leaves_the_working_directory_through_parent_dirs_is_kept_absolute() {
        assert_eq!(
            report_path(
                Path::new("/repo/ci/../../shared/001.sql"),
                Some(Path::new("/repo")),
                None
            ),
            PathBuf::from("/shared/001.sql")
        );
    }

    #[test]
    fn parent_dir_components_above_the_root_are_dropped() {
        assert_eq!(
            report_path(Path::new("/../db/001.sql"), None, None),
            PathBuf::from("/db/001.sql")
        );
    }

    #[test]
    fn strip_prefix_applies_after_parent_dir_components_are_removed() {
        assert_eq!(
            report_path(Path::new("ci/../db/migrations/001.sql"), None, Some("db")),
            PathBuf::from("migrations/001.sql")
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_absolute_path_reached_through_a_symlink_becomes_relative() {
        let real = tempfile::tempdir().expect("tempdir");
        let links = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(real.path().join("db")).expect("create db");
        std::fs::write(real.path().join("db/001.sql"), "SELECT 1;").expect("write file");
        let link = links.path().join("repo");
        std::os::unix::fs::symlink(real.path(), &link).expect("symlink");

        assert_eq!(
            report_path(&link.join("db/001.sql"), Some(real.path()), None),
            PathBuf::from("db/001.sql")
        );
    }

    #[test]
    fn strip_prefix_applies_to_a_dot_slash_path() {
        assert_eq!(
            report_path(Path::new("./db/migrations/001.sql"), None, Some("db/")),
            PathBuf::from("migrations/001.sql")
        );
    }

    #[test]
    fn strip_prefix_applies_to_an_absolute_path_under_the_working_directory() {
        assert_eq!(
            report_path(
                Path::new("/repo/impl/src/001.sql"),
                Some(Path::new("/repo")),
                Some("impl/")
            ),
            PathBuf::from("src/001.sql")
        );
    }

    #[test]
    fn an_absolute_strip_prefix_applies_to_the_absolute_path() {
        assert_eq!(
            report_path(
                Path::new("/repo/modules/impl/src/001.sql"),
                Some(Path::new("/repo")),
                Some("/repo/modules/")
            ),
            PathBuf::from("impl/src/001.sql")
        );
    }

    #[test]
    fn strip_prefix_written_with_a_dot_slash_still_matches() {
        assert_eq!(
            report_path(Path::new("db/001.sql"), None, Some("./db")),
            PathBuf::from("001.sql")
        );
    }

    #[test]
    fn strip_prefix_matches_whole_components_only() {
        assert_eq!(
            report_path(Path::new("database/001.sql"), None, Some("data")),
            PathBuf::from("database/001.sql")
        );
    }

    #[test]
    fn strip_prefix_that_does_not_match_changes_nothing() {
        assert_eq!(
            report_path(Path::new("./db/001.sql"), None, Some("impl/")),
            PathBuf::from("db/001.sql")
        );
    }

    #[test]
    fn strip_prefix_equal_to_the_whole_path_changes_nothing() {
        assert_eq!(
            report_path(Path::new("db/001.sql"), None, Some("db/001.sql")),
            PathBuf::from("db/001.sql")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_a_leading_dot_slash() {
        assert_eq!(
            without_curdir_components(Path::new("./db/001.sql")),
            PathBuf::from("db/001.sql")
        );
    }

    #[test]
    fn leaves_a_plain_relative_path_alone() {
        assert_eq!(
            without_curdir_components(Path::new("db/001.sql")),
            PathBuf::from("db/001.sql")
        );
    }

    #[test]
    fn leaves_an_absolute_path_absolute() {
        assert_eq!(
            without_curdir_components(Path::new("/repo/db/001.sql")),
            PathBuf::from("/repo/db/001.sql")
        );
    }

    #[test]
    fn of_a_bare_dot_stays_a_dot() {
        assert_eq!(
            without_curdir_components(Path::new(".")),
            PathBuf::from(".")
        );
    }

    #[test]
    fn of_a_bare_filename_with_no_prefix_is_unchanged() {
        assert_eq!(
            without_curdir_components(Path::new("foo.sql")),
            PathBuf::from("foo.sql")
        );
    }
}
