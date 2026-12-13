//! Path helpers of the binary.
//!
//! [`without_curdir_components`] is shared by every changed-file/path-matching
//! comparison: `main.rs`'s `lint_history` (matching `unit.source_file` against
//! a `--changed-files`/`--changed-files-from` list, or the `github-review`
//! subcommand's PR changed-files list) and `github::filter::PathNormalizer`
//! (routing findings against GitHub's `hunks` map).
//!
//! All of these compare two spellings of what should be the same path, and
//! one side is frequently `./`-prefixed: the default bare-filename config
//! lookup (`Config::resolve_paths` falling back to `Path::new(".")` as
//! `config_dir`) produces `unit.source_file`s like `./migrations/foo.sql`.
//! `Path`'s `Eq`/`Hash`/`ends_with` all treat a leading `./` as a real,
//! significant [`Component::CurDir`] rather than a no-op, so two otherwise-
//! identical paths that differ only by a leading `./` never compare equal,
//! and never satisfy `ends_with` in either direction, without stripping it
//! first.
//!
//! [`report_path`] is the one rule for the path a report names a finding's
//! file by (SPEC §7.4). It runs after the matching above, which never sees
//! its result.

use std::path::{Component, Path, PathBuf};

/// Drops a leading `./` from `path` (a real [`Component::CurDir`], which
/// `Path`'s `Eq`/`Hash`/`ends_with` treat as significant) -- [`Path::components`]
/// already normalizes away interior `.` components, so this only ever
/// matters for a leading one.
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
