//! Which files the linter reads when a path comes from changelog content or
//! from walking a migrations directory.
//!
//! The config file, its paths and the working directory are trusted. A
//! changelog, and the entries of a migrations directory, may come from a
//! pull request that is not: a path in a changelog, or a symbolic link
//! among the migration files, can name any file the process may open.
//! [`ProjectFiles`] reads such a path only when, with its symbolic links
//! resolved, it is a regular file of the project that is no larger than
//! [`MAX_FILE_BYTES`].
//!
//! The project is a set of directories, the roots:
//!
//! - the working directory;
//! - the directory of the config file, when it is the working directory or
//!   holds it. A config file kept anywhere else (beside the checkout, in a
//!   temporary directory) does not make its directory readable;
//! - each `[migrations] paths` entry (for a Liquibase changelog, the
//!   directory that holds it) and each `[liquibase] search_paths` entry that
//!   is written as a path outside those directories.
//!
//! A configured path written as one inside the working directory, or inside
//! a config file's directory that is a root, adds no root. Where it resolves, through a
//! symbolic link, to a place outside both, the link is content of the
//! project and not configuration, so the files behind it are refused like
//! any other file outside the project.
//!
//! A configured path written outside both is the configuration's choice,
//! but the directories it passes can still be content of a pull request:
//! with the working directory `repo/svc`, `../shared` is `repo/shared`,
//! which the pull request can replace with a link to any directory. Such a
//! path may therefore pass a symbolic link only where the link is one of the
//! system above the project, through which the working directory is itself
//! reached: the directory the link is in and the directory it leads to both
//! hold the working directory, and the link does not lie in the directory
//! it leads to. `/work -> /mnt/work` is such a link for a project in
//! `/mnt/work/dev/repo`; `repo/shared -> ..` is not, as it lies in the
//! directory it leads to. Any other link is a configuration error
//! ([`RootError`]), and so is a configured path that resolves into a `.git`
//! directory or under `/proc`, `/sys` or `/dev`.
//!
//! Inside the roots a file is still refused when a `.git` directory is
//! anywhere in its path (in any letter case, so that a case-insensitive
//! file system cannot be used to reach it), and everywhere when it is under
//! `/proc`, `/sys` or `/dev`.
//!
//! The bridge JAR applies the same rules to what Liquibase reads
//! (`ProjectFiles.java`); it gets the roots as `--readable-root` arguments.

use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use thiserror::Error;

/// The largest file that is read, in bytes: 64 MiB. A larger file is
/// refused, and no read goes past this many bytes plus one.
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Directories no file is read from, wherever the roots are: the kernel's
/// views of processes (their environment included), of devices and of the
/// system.
const SYSTEM_DIRECTORIES: [&str; 3] = ["/proc", "/sys", "/dev"];

const GIT_DIRECTORY: &str = ".git";

/// Why a file was not read.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Refusal {
    /// The file is under none of the roots.
    #[error(
        "it is {resolved}, which is outside the project: a file is read only under the \
         working directory, the directory of the config file when it holds the working \
         directory, migrations.paths and liquibase.search_paths"
    )]
    OutsideTheProject {
        /// The path with its symbolic links resolved.
        resolved: PathBuf,
    },

    /// A `.git` directory is in the path of the file.
    #[error("it is {resolved}, which is inside a .git directory")]
    InAGitDirectory {
        /// The path with its symbolic links resolved.
        resolved: PathBuf,
    },

    /// The file is under `/proc`, `/sys` or `/dev`.
    #[error("it is {resolved}, which is under {directory}")]
    InASystemDirectory {
        /// The path with its symbolic links resolved.
        resolved: PathBuf,
        /// The one of `/proc`, `/sys` and `/dev` that holds it.
        directory: &'static str,
    },

    /// A directory, a device, a FIFO or a socket.
    #[error("it is not a regular file")]
    NotARegularFile,

    /// A symbolic link that leads to nothing, or to itself.
    #[error("it is a symbolic link that leads to no file")]
    DanglingSymbolicLink,

    /// The file holds more than the limit.
    #[error("it is larger than {} MiB", .limit_bytes / (1024 * 1024))]
    TooLarge {
        /// The limit that was exceeded, in bytes.
        limit_bytes: u64,
    },

    /// The file that was opened is not the file that was checked.
    #[error("it was replaced by another file while it was being opened")]
    ReplacedWhileOpening,
}

/// A file that could not be read: refused by the rules of [`ProjectFiles`],
/// or failed as any read can.
#[derive(Debug, Error)]
pub enum ReadError {
    /// The rules refused the file. The message is one line that names the
    /// path as it was given and the reason.
    #[error("refused to read '{}': {reason}", crate::neutralise::path_on_one_line(.path))]
    Refused {
        /// The path as it was given.
        path: PathBuf,
        /// Why it was refused.
        reason: Refusal,
    },

    /// The file does not exist, may not be opened, or failed while read.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Why a configured path is not accepted as a directory to read from. Each
/// is a configuration error.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RootError {
    /// The path passes a symbolic link that is not one of the system above
    /// the project.
    #[error(
        "configured path '{}' passes the symbolic link '{}', which leads to {}. A configured \
         path outside the working directory may pass a symbolic link only on the way to the \
         working directory: the link is in a directory that holds it, leads to another that \
         holds it, and does not lie in the directory it leads to. Write the path without the \
         link, or name the config file by its real path, or run pg-migration-lint from a \
         directory that holds every configured path",
        .path.display(), .link.display(), .target.display()
    )]
    PassesASymbolicLink {
        /// The path as the configuration wrote it.
        path: PathBuf,
        /// The link, with the symbolic links above it resolved.
        link: PathBuf,
        /// Where the link leads, with every symbolic link resolved.
        target: PathBuf,
    },

    /// The path is, or is in, a `.git` directory.
    #[error(
        "configured path '{}' is {}, which is inside a .git directory. No file is read from one",
        .path.display(), .resolved.display()
    )]
    InAGitDirectory {
        /// The path as the configuration wrote it.
        path: PathBuf,
        /// The path with its symbolic links resolved.
        resolved: PathBuf,
    },

    /// The path is under `/proc`, `/sys` or `/dev`.
    #[error(
        "configured path '{}' is {}, which is under {directory}. No file is read from there",
        .path.display(), .resolved.display()
    )]
    InASystemDirectory {
        /// The path as the configuration wrote it.
        path: PathBuf,
        /// The path with its symbolic links resolved.
        resolved: PathBuf,
        /// The one of `/proc`, `/sys` and `/dev` that holds it.
        directory: &'static str,
    },
}

impl RootError {
    /// The same error, naming the configured path as `as_written` gives it
    /// for the path the error holds.
    pub fn naming_its_path(mut self, as_written: impl FnOnce(&Path) -> PathBuf) -> Self {
        let (Self::PassesASymbolicLink { path, .. }
        | Self::InAGitDirectory { path, .. }
        | Self::InASystemDirectory { path, .. }) = &mut self;
        *path = as_written(path);
        self
    }
}

/// The directories files are read from, and the rules for reading one. See
/// the module documentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectFiles {
    roots: Vec<PathBuf>,
    max_file_bytes: u64,
}

impl ProjectFiles {
    /// The files of a project run from `working_dir` with the config file in
    /// `config_dir` (`None` without a config file) and `configured_paths`:
    /// the directories the configuration names, or files it names.
    ///
    /// A directory that does not exist is no root. Relative paths are taken
    /// as relative to `working_dir`.
    ///
    /// # Errors
    ///
    /// [`RootError`] for a configured path written outside the working
    /// directory, and outside a config file's directory that holds it, that
    /// passes a symbolic link of the project, or that resolves into a `.git` directory or
    /// under `/proc`, `/sys` or `/dev`.
    pub fn new(
        working_dir: &Path,
        config_dir: Option<&Path>,
        configured_paths: &[PathBuf],
    ) -> Result<Self, RootError> {
        Self::with_working_dir(Some(working_dir), config_dir, configured_paths)
    }

    /// [`ProjectFiles::new`] for the working directory of the process. When
    /// that cannot be read, it is no root, and neither is a relative path.
    ///
    /// # Errors
    ///
    /// As [`ProjectFiles::new`].
    pub fn from_working_dir(
        config_dir: Option<&Path>,
        configured_paths: &[PathBuf],
    ) -> Result<Self, RootError> {
        Self::with_working_dir(
            std::env::current_dir().ok().as_deref(),
            config_dir,
            configured_paths,
        )
    }

    /// No roots: every file is refused as outside the project.
    pub fn none() -> Self {
        Self {
            roots: Vec::new(),
            max_file_bytes: MAX_FILE_BYTES,
        }
    }

    fn with_working_dir(
        working_dir: Option<&Path>,
        config_dir: Option<&Path>,
        configured_paths: &[PathBuf],
    ) -> Result<Self, RootError> {
        let absolute = |path: &Path| absolute_from(working_dir, path);
        let resolved = |written: &PathBuf| {
            written
                .is_absolute()
                .then(|| std::fs::canonicalize(written).ok())
                .flatten()
        };
        let trusted_as_written = project_directories_as_written(working_dir, config_dir);

        let mut roots: Vec<PathBuf> = trusted_as_written.iter().filter_map(resolved).collect();
        let resolved_working_dir = working_dir.and_then(|dir| std::fs::canonicalize(dir).ok());
        for configured in configured_paths {
            let written = absolute(configured);
            let is_written_inside_the_project = trusted_as_written
                .iter()
                .any(|directory| written.starts_with(directory));
            if !is_written_inside_the_project && written.is_absolute() {
                roots.extend(root_of_a_path_written_outside(
                    configured,
                    &written,
                    resolved_working_dir.as_deref(),
                )?);
            }
        }

        roots.sort();
        roots.dedup();
        Ok(Self {
            roots,
            max_file_bytes: MAX_FILE_BYTES,
        })
    }

    /// The same roots with another size limit.
    pub fn with_max_file_bytes(mut self, max_file_bytes: u64) -> Self {
        self.max_file_bytes = max_file_bytes;
        self
    }

    /// The roots, each with its symbolic links resolved, sorted.
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// The content of `path`.
    ///
    /// # Errors
    ///
    /// [`ReadError::Refused`] when the rules refuse the file, also when it
    /// holds more than the size limit; [`ReadError::Io`] when it does not
    /// exist or cannot be read.
    pub fn read(&self, path: &Path) -> Result<Vec<u8>, ReadError> {
        let mut content = Vec::new();
        self.open(path)?
            .take(self.max_file_bytes.saturating_add(1))
            .read_to_end(&mut content)?;
        if content.len() as u64 > self.max_file_bytes {
            return Err(refused(
                path,
                Refusal::TooLarge {
                    limit_bytes: self.max_file_bytes,
                },
            ));
        }
        Ok(content)
    }

    /// The content of `path` as text.
    ///
    /// # Errors
    ///
    /// As [`ProjectFiles::read`], and [`ReadError::Io`] with
    /// [`std::io::ErrorKind::InvalidData`] when the content is not UTF-8.
    pub fn read_to_string(&self, path: &Path) -> Result<String, ReadError> {
        String::from_utf8(self.read(path)?).map_err(|_| {
            ReadError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "stream did not contain valid UTF-8",
            ))
        })
    }

    /// The first `byte_count` bytes of `path`, or all of it when it is
    /// shorter. The size limit does not apply, as no more is read.
    ///
    /// # Errors
    ///
    /// As [`ProjectFiles::read`], without the size limit.
    pub fn read_start(&self, path: &Path, byte_count: u64) -> Result<Vec<u8>, ReadError> {
        let mut start = Vec::new();
        self.open(path)?.take(byte_count).read_to_end(&mut start)?;
        Ok(start)
    }

    /// Whether the directory `path` is one files are read from, as far as
    /// its place goes, so that a directory outside the project is not even
    /// listed.
    ///
    /// # Errors
    ///
    /// [`ReadError::Refused`] when the rules refuse its place;
    /// [`ReadError::Io`] when it does not exist.
    pub fn check_directory(&self, path: &Path) -> Result<(), ReadError> {
        let resolved = std::fs::canonicalize(path)?;
        self.check_location(&resolved)
            .map_err(|reason| refused(path, reason))
    }

    /// Opens `path` when the rules allow it.
    fn open(&self, path: &Path) -> Result<File, ReadError> {
        self.open_after(path, || {})
    }

    /// Opens `path` when the rules allow it. The rules are applied to the
    /// path before it is opened and to the opened file after, so that a file
    /// swapped in between the two is not read. `between_check_and_open` runs
    /// between the two, once the path has passed; a test swaps the file
    /// there.
    fn open_after(
        &self,
        path: &Path,
        between_check_and_open: impl FnOnce(),
    ) -> Result<File, ReadError> {
        let link_or_file = std::fs::symlink_metadata(path)?;
        let resolved = match std::fs::canonicalize(path) {
            Ok(resolved) => resolved,
            Err(_) if link_or_file.file_type().is_symlink() => {
                return Err(refused(path, Refusal::DanglingSymbolicLink));
            }
            Err(error) => return Err(error.into()),
        };
        self.check_location(&resolved)
            .map_err(|reason| refused(path, reason))?;

        // Before the open, so that nothing but a regular file is opened:
        // opening a pipe waits for its writer.
        let checked = std::fs::symlink_metadata(&resolved)?;
        if !checked.is_file() {
            return Err(refused(path, Refusal::NotARegularFile));
        }

        between_check_and_open();

        let file = File::open(&resolved)?;
        let opened = file.metadata()?;
        if !opened.is_file() {
            return Err(refused(path, Refusal::NotARegularFile));
        }
        if !is_the_same_file(&checked, &opened) {
            return Err(refused(path, Refusal::ReplacedWhileOpening));
        }
        if let Some(opened_at) = path_of_open_file(&file) {
            self.check_location(&opened_at)
                .map_err(|_| refused(path, Refusal::ReplacedWhileOpening))?;
        }
        Ok(file)
    }

    /// Whether a file at `resolved`, a path without symbolic links, may be
    /// read as far as its place goes.
    fn check_location(&self, resolved: &Path) -> Result<(), Refusal> {
        if let Some(directory) = system_directory_of(resolved) {
            return Err(Refusal::InASystemDirectory {
                resolved: resolved.to_path_buf(),
                directory,
            });
        }
        if !self.roots.iter().any(|root| resolved.starts_with(root)) {
            return Err(Refusal::OutsideTheProject {
                resolved: resolved.to_path_buf(),
            });
        }
        if passes_a_git_directory(resolved) {
            return Err(Refusal::InAGitDirectory {
                resolved: resolved.to_path_buf(),
            });
        }
        Ok(())
    }
}

/// `path` as an absolute path without `.` and `..`, taken as relative to
/// `working_dir`. It stays relative when it is relative and the working
/// directory is not known. No symbolic link is resolved.
pub(crate) fn absolute_from(working_dir: Option<&Path>, path: &Path) -> PathBuf {
    lexically_normalized(&working_dir.map_or_else(|| path.to_path_buf(), |dir| dir.join(path)))
}

/// The directories that are the project whatever the configuration names:
/// the working directory, then the directory of the config file when it is
/// the working directory or holds it. Each is given by [`absolute_from`],
/// with no symbolic link resolved.
pub(crate) fn project_directories_as_written(
    working_dir: Option<&Path>,
    config_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let resolved = |path: &Path| std::fs::canonicalize(absolute_from(working_dir, path)).ok();
    let holds_the_working_dir =
        |config_dir: &&Path| match (working_dir.and_then(resolved), resolved(config_dir)) {
            (Some(working_dir), Some(config_dir)) => working_dir.starts_with(config_dir),
            _ => false,
        };
    working_dir
        .into_iter()
        .chain(config_dir.filter(holds_the_working_dir))
        .map(|directory| absolute_from(working_dir, directory))
        .collect()
}

/// The root that `written`, a configured path outside the working directory
/// and a config file's directory that holds it, adds: itself with its
/// symbolic links resolved, or none when it does not exist. `working_dir`
/// has its links resolved, and is `None` when it is not known.
///
/// The path is resolved one name at a time, so that the place of each link
/// is known without its own links.
fn root_of_a_path_written_outside(
    configured: &Path,
    written: &Path,
    working_dir: Option<&Path>,
) -> Result<Option<PathBuf>, RootError> {
    let mut resolved = PathBuf::new();
    for component in written.components() {
        let place = resolved.clone();
        resolved.push(component);
        let Ok(entry) = std::fs::symlink_metadata(&resolved) else {
            return Ok(None);
        };
        if !entry.file_type().is_symlink() {
            continue;
        }
        let link = resolved;
        let Ok(target) = std::fs::canonicalize(&link) else {
            return Ok(None);
        };
        let is_passed = working_dir.is_some_and(|working_dir| {
            is_a_link_of_the_system_above_the_project(&place, &target, working_dir)
        });
        if !is_passed {
            return Err(RootError::PassesASymbolicLink {
                path: configured.to_path_buf(),
                link,
                target,
            });
        }
        resolved = target;
    }

    if let Some(directory) = system_directory_of(&resolved) {
        return Err(RootError::InASystemDirectory {
            path: configured.to_path_buf(),
            resolved,
            directory,
        });
    }
    if passes_a_git_directory(&resolved) {
        return Err(RootError::InAGitDirectory {
            path: configured.to_path_buf(),
            resolved,
        });
    }
    Ok(Some(resolved))
}

/// Whether a symbolic link in the directory `place` that leads to `target`,
/// both without links of their own, is one that the working directory is
/// itself reached through: `place` and `target` both hold the working
/// directory, so the link lies on the way to it and leads further along
/// that way; and the link does not lie in `target`, as `repo/shared -> ..`
/// does.
///
/// A config file's directory needs no test of its own. One that is a root
/// holds the working directory, so every link on the way to it is on the
/// way to the working directory. One that is no root gives its links no
/// pass: a link in the checkout that leads to the directory above a config
/// file kept elsewhere is refused.
fn is_a_link_of_the_system_above_the_project(
    place: &Path,
    target: &Path,
    working_dir: &Path,
) -> bool {
    let is_on_the_way_to_the_working_dir =
        working_dir.starts_with(place) && working_dir.starts_with(target);
    let lies_in_its_target = place.starts_with(target);
    is_on_the_way_to_the_working_dir && !lies_in_its_target
}

fn system_directory_of(resolved: &Path) -> Option<&'static str> {
    SYSTEM_DIRECTORIES
        .into_iter()
        .find(|directory| resolved.starts_with(directory))
}

fn refused(path: &Path, reason: Refusal) -> ReadError {
    ReadError::Refused {
        path: path.to_path_buf(),
        reason,
    }
}

pub(crate) fn passes_a_git_directory(path: &Path) -> bool {
    path.components().any(|component| {
        component
            .as_os_str()
            .to_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(GIT_DIRECTORY))
    })
}

#[cfg(unix)]
fn is_the_same_file(checked: &std::fs::Metadata, opened: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    checked.dev() == opened.dev() && checked.ino() == opened.ino()
}

#[cfg(not(unix))]
fn is_the_same_file(_checked: &std::fs::Metadata, _opened: &std::fs::Metadata) -> bool {
    true
}

/// Where the kernel says the open file is, on Linux with `/proc` mounted.
/// `None` elsewhere, and for a file that has been deleted or moved out of
/// view since it was opened.
#[cfg(target_os = "linux")]
pub(crate) fn path_of_open_file(file: &File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    let opened_at = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()?;
    (opened_at.is_absolute() && opened_at.exists()).then_some(opened_at)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn path_of_open_file(_file: &File) -> Option<PathBuf> {
    None
}

/// `path` without `.` components and with each `directory/..` pair removed,
/// from the text alone: no symbolic link is resolved.
fn lexically_normalized(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                let climbs_above_the_start = !matches!(
                    normalized.components().next_back(),
                    Some(Component::Normal(_))
                );
                if climbs_above_the_start && !normalized.has_root() {
                    normalized.push(component);
                } else if !climbs_above_the_start {
                    normalized.pop();
                }
            }
            other => normalized.push(other),
        }
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use std::fs;

    const LIMIT: u64 = 1024;

    /// A project directory beside a directory that is not part of it.
    struct Project {
        _temp: tempfile::TempDir,
        root: PathBuf,
        outside: PathBuf,
    }

    impl Project {
        fn new() -> Self {
            let temp = tempfile::tempdir().expect("temp dir");
            let base = fs::canonicalize(temp.path()).expect("canonical temp dir");
            let root = base.join("project");
            let outside = base.join("outside");
            for file in [
                root.join("db/001.sql"),
                root.join("shared/002.sql"),
                outside.join("secret.sql"),
            ] {
                write(&file, "SELECT 1;");
            }
            Self {
                _temp: temp,
                root,
                outside,
            }
        }

        fn files(&self) -> ProjectFiles {
            ProjectFiles::new(&self.root, None, &[])
                .expect("roots")
                .with_max_file_bytes(LIMIT)
        }

        fn refusal_of(&self, path: &Path) -> Refusal {
            refusal_by(&self.files(), path)
        }
    }

    fn write(file: &Path, content: &str) {
        fs::create_dir_all(file.parent().expect("parent")).expect("create dirs");
        fs::write(file, content).expect("write file");
    }

    fn refusal_by(files: &ProjectFiles, path: &Path) -> Refusal {
        match files.read(path) {
            Err(ReadError::Refused { reason, .. }) => reason,
            other => panic!("{} should be refused, got {other:?}", path.display()),
        }
    }

    #[cfg(unix)]
    fn symlink(target: &Path, link: &Path) {
        std::os::unix::fs::symlink(target, link).expect("symlink");
    }

    #[test]
    fn file_in_the_project_is_read() {
        let project = Project::new();

        let content = project
            .files()
            .read_to_string(&project.root.join("db/001.sql"));

        assert_eq!(content.expect("read"), "SELECT 1;");
    }

    #[test]
    fn path_with_parent_components_that_stays_in_the_project_is_read() {
        let project = Project::new();

        let content = project
            .files()
            .read(&project.root.join("db/../shared/002.sql"));

        assert!(content.is_ok(), "{content:?}");
    }

    #[test]
    fn path_with_parent_components_that_leaves_the_project_is_refused() {
        let project = Project::new();

        let refusal = project.refusal_of(&project.root.join("db/../../outside/secret.sql"));

        assert_eq!(
            refusal,
            Refusal::OutsideTheProject {
                resolved: project.outside.join("secret.sql")
            }
        );
    }

    #[test]
    fn absolute_path_outside_the_project_is_refused() {
        let project = Project::new();

        let refusal = project.refusal_of(&project.outside.join("secret.sql"));

        assert!(
            matches!(refusal, Refusal::OutsideTheProject { .. }),
            "{refusal:?}"
        );
    }

    #[test]
    fn relative_path_is_taken_from_the_working_directory_of_the_process() {
        let working_dir = std::env::current_dir()
            .and_then(fs::canonicalize)
            .expect("working dir");
        let temp = tempfile::tempdir().expect("temp dir");
        let base = fs::canonicalize(temp.path()).expect("canonical temp dir");
        let project_root = nested_deeper_than(&working_dir, &base);
        let file = project_root.join("001.sql");
        write(&file, "SELECT 1;");
        let files = ProjectFiles::new(&project_root, None, &[]).expect("roots");

        let content = files.read(&relative_from(&working_dir, &file));

        assert!(content.is_ok(), "{content:?}");
    }

    /// A directory under `base` with more ancestors than `shallower` has, so
    /// that a `..` for each ancestor of `shallower` does not lead from it to
    /// the file system root.
    fn nested_deeper_than(shallower: &Path, base: &Path) -> PathBuf {
        shallower
            .components()
            .fold(base.to_path_buf(), |directory, _| directory.join("d"))
    }

    fn relative_from(working_dir: &Path, absolute: &Path) -> PathBuf {
        let up_to_the_file_system_root = working_dir
            .ancestors()
            .skip(1)
            .map(|_| Component::ParentDir);
        let down_from_the_file_system_root = absolute
            .components()
            .filter(|component| matches!(component, Component::Normal(_)));
        up_to_the_file_system_root
            .chain(down_from_the_file_system_root)
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_link_to_a_file_in_the_project_is_read() {
        let project = Project::new();
        let link = project.root.join("db/003.sql");
        symlink(Path::new("../shared/002.sql"), &link);

        let content = project.files().read(&link);

        assert!(content.is_ok(), "{content:?}");
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_link_to_a_file_outside_the_project_is_refused() {
        let project = Project::new();
        let link = project.root.join("db/003.sql");
        symlink(&project.outside.join("secret.sql"), &link);

        let refusal = project.refusal_of(&link);

        assert_eq!(
            refusal,
            Refusal::OutsideTheProject {
                resolved: project.outside.join("secret.sql")
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn file_behind_a_linked_directory_in_the_project_is_read() {
        let project = Project::new();
        symlink(
            &project.root.join("shared"),
            &project.root.join("db/linked"),
        );

        let content = project
            .files()
            .read(&project.root.join("db/linked/002.sql"));

        assert!(content.is_ok(), "{content:?}");
    }

    #[cfg(unix)]
    #[test]
    fn file_behind_a_linked_directory_outside_the_project_is_refused() {
        let project = Project::new();
        symlink(&project.outside, &project.root.join("db/linked"));

        let refusal = project.refusal_of(&project.root.join("db/linked/secret.sql"));

        assert!(
            matches!(refusal, Refusal::OutsideTheProject { .. }),
            "{refusal:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_link_that_leads_nowhere_is_refused() {
        let project = Project::new();
        let link = project.root.join("db/003.sql");
        symlink(Path::new("no-such-file.sql"), &link);

        assert_eq!(project.refusal_of(&link), Refusal::DanglingSymbolicLink);
    }

    #[rstest]
    #[case::as_git_writes_it(".git/config")]
    #[case::upper_case(".GIT/config")]
    #[case::mixed_case(".Git/config")]
    #[case::deeper("vendor/module/.git/config")]
    #[case::below_the_directory(".git/modules/shared/config")]
    fn file_in_a_git_directory_is_refused_in_any_letter_case(#[case] file: &str) {
        let project = Project::new();
        write(&project.root.join(file), "[credential]");

        let refusal = project.refusal_of(&project.root.join(file));

        assert_eq!(
            refusal,
            Refusal::InAGitDirectory {
                resolved: project.root.join(file)
            }
        );
    }

    #[rstest]
    #[case(".gitignore")]
    #[case(".github/workflows/lint.yml")]
    #[case("db/.gitkeep")]
    #[case("git/config")]
    fn file_whose_name_only_resembles_a_git_directory_is_read(#[case] file: &str) {
        let project = Project::new();
        write(&project.root.join(file), "content");

        let content = project.files().read(&project.root.join(file));

        assert!(content.is_ok(), "{content:?}");
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_link_into_the_git_directory_is_refused() {
        let project = Project::new();
        write(&project.root.join(".git/config"), "[credential]");
        let link = project.root.join("db/credentials.properties");
        symlink(Path::new("../.git/config"), &link);

        let refusal = project.refusal_of(&link);

        assert!(
            matches!(refusal, Refusal::InAGitDirectory { .. }),
            "{refusal:?}"
        );
    }

    #[rstest]
    #[case("/proc/self/environ", "/proc")]
    #[case("/proc/1/environ", "/proc")]
    #[case("/sys/kernel/notes", "/sys")]
    #[case("/dev/stdin", "/dev")]
    fn place_in_a_system_directory_is_refused_even_when_a_root_holds_it(
        #[case] file: &str,
        #[case] directory: &'static str,
    ) {
        let whole_file_system = ProjectFiles {
            roots: vec![PathBuf::from("/")],
            max_file_bytes: LIMIT,
        };

        let location = whole_file_system.check_location(Path::new(file));

        assert_eq!(
            location,
            Err(Refusal::InASystemDirectory {
                resolved: PathBuf::from(file),
                directory
            })
        );
    }

    #[test]
    fn directory_is_refused() {
        let project = Project::new();

        assert_eq!(
            project.refusal_of(&project.root.join("db")),
            Refusal::NotARegularFile
        );
    }

    #[test]
    fn file_of_exactly_the_size_limit_is_read() {
        let project = Project::new();
        let file = project.root.join("db/at-the-limit.sql");
        fs::write(&file, vec![b'-'; LIMIT as usize]).expect("write");

        let content = project.files().read(&file).expect("read");

        assert_eq!(content.len() as u64, LIMIT);
    }

    #[test]
    fn file_one_byte_over_the_size_limit_is_refused() {
        let project = Project::new();
        let file = project.root.join("db/over-the-limit.sql");
        fs::write(&file, vec![b'-'; LIMIT as usize + 1]).expect("write");

        assert_eq!(
            project.refusal_of(&file),
            Refusal::TooLarge { limit_bytes: LIMIT }
        );
    }

    #[test]
    fn start_of_a_file_over_the_size_limit_is_read() {
        let project = Project::new();
        let file = project.root.join("db/over-the-limit.sql");
        fs::write(&file, vec![b'-'; LIMIT as usize + 1]).expect("write");

        let start = project.files().read_start(&file, 16).expect("read");

        assert_eq!(start.len(), 16);
    }

    #[test]
    fn start_of_a_file_outside_the_project_is_refused() {
        let project = Project::new();

        let start = project
            .files()
            .read_start(&project.outside.join("secret.sql"), 16);

        assert!(matches!(start, Err(ReadError::Refused { .. })), "{start:?}");
    }

    #[test]
    fn file_that_does_not_exist_is_an_io_error_and_not_a_refusal() {
        let project = Project::new();

        let content = project.files().read(&project.root.join("db/no-such.sql"));

        assert!(
            matches!(&content, Err(ReadError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound),
            "{content:?}"
        );
    }

    #[test]
    fn refusal_is_one_line_that_names_the_path_as_written_and_the_reason() {
        let project = Project::new();
        let written = project.root.join("db/../../outside/secret.sql");

        let error = project.files().read(&written).expect_err("refused");

        assert_eq!(
            error.to_string(),
            format!(
                "refused to read '{}': it is {}, which is outside the project: a file is read \
                 only under the working directory, the directory of the config file when it \
                 holds the working directory, migrations.paths and liquibase.search_paths",
                written.display(),
                project.outside.join("secret.sql").display()
            )
        );
    }

    #[test]
    fn size_refusal_names_the_limit_in_mebibytes() {
        let refusal = Refusal::TooLarge {
            limit_bytes: MAX_FILE_BYTES,
        };

        assert_eq!(refusal.to_string(), "it is larger than 64 MiB");
    }

    #[test]
    fn directory_of_the_config_file_that_is_the_working_directory_adds_no_second_root() {
        let project = Project::new();

        let files = ProjectFiles::new(&project.root, Some(&project.root), &[]).expect("roots");

        assert_eq!(files.roots(), std::slice::from_ref(&project.root));
    }

    #[test]
    fn directory_of_the_config_file_that_holds_the_working_directory_is_a_root() {
        let project = Project::new();
        let working_dir = project.root.join("db");
        let files = ProjectFiles::new(&working_dir, Some(&project.root), &[]).expect("roots");

        let content = files.read(&project.root.join("shared/002.sql"));

        assert!(content.is_ok(), "{content:?}");
        assert_eq!(files.roots(), [project.root.clone(), working_dir]);
    }

    #[cfg(unix)]
    #[test]
    fn directory_of_the_config_file_that_holds_the_working_directory_under_another_name_is_a_root()
    {
        let project = Project::new();
        let alias = project.outside.join("alias-of-the-project");
        symlink(&project.root, &alias);
        let working_dir = project.root.join("db");

        let files = ProjectFiles::new(&working_dir, Some(&alias), &[]).expect("roots");

        assert_eq!(files.roots(), [project.root.clone(), working_dir]);
    }

    #[rstest]
    #[case::beside_the_working_directory("outside")]
    #[case::below_the_working_directory("project/db")]
    #[case::that_does_not_exist("no-such-directory")]
    fn directory_of_the_config_file_that_does_not_hold_the_working_directory_is_no_root(
        #[case] config_dir: &str,
    ) {
        let project = Project::new();
        let config_dir = project.outside.parent().expect("base").join(config_dir);
        let files = ProjectFiles::new(&project.root, Some(&config_dir), &[]).expect("roots");

        let refusal = files.read(&project.outside.join("secret.sql"));

        assert!(
            matches!(
                refusal,
                Err(ReadError::Refused {
                    reason: Refusal::OutsideTheProject { .. },
                    ..
                })
            ),
            "{refusal:?}"
        );
        assert_eq!(files.roots(), std::slice::from_ref(&project.root));
    }

    #[test]
    fn directory_of_the_config_file_is_no_root_when_the_working_directory_is_not_known() {
        let project = Project::new();

        let files =
            ProjectFiles::with_working_dir(None, Some(&project.outside), &[]).expect("roots");

        assert_eq!(files.roots(), Vec::<PathBuf>::new());
    }

    #[test]
    fn configured_path_in_a_config_directory_that_is_no_root_is_a_root_of_its_own() {
        let project = Project::new();
        let configured = project.outside.join("db");
        fs::create_dir_all(&configured).expect("configured directory");

        let files = ProjectFiles::new(
            &project.root,
            Some(&project.outside),
            std::slice::from_ref(&configured),
        )
        .expect("roots");

        assert_eq!(files.roots(), [configured, project.root.clone()]);
    }

    #[test]
    fn configured_path_in_a_config_directory_that_holds_the_working_directory_adds_no_root() {
        let project = Project::new();
        let working_dir = project.root.join("db");

        let files = ProjectFiles::new(
            &working_dir,
            Some(&project.root),
            &[project.root.join("shared")],
        )
        .expect("roots");

        assert_eq!(files.roots(), [project.root.clone(), working_dir]);
    }

    #[test]
    fn configured_path_written_outside_the_project_is_a_root() {
        let project = Project::new();
        let files =
            ProjectFiles::new(&project.root, None, &[PathBuf::from("../outside")]).expect("roots");

        let content = files.read(&project.outside.join("secret.sql"));

        assert!(content.is_ok(), "{content:?}");
        assert_eq!(
            files.roots(),
            [project.outside.clone(), project.root.clone()]
        );
    }

    #[test]
    fn configured_path_in_the_project_adds_no_root() {
        let project = Project::new();

        let files =
            ProjectFiles::new(&project.root, None, &[project.root.join("db")]).expect("roots");

        assert_eq!(files.roots(), std::slice::from_ref(&project.root));
    }

    #[cfg(unix)]
    #[test]
    fn configured_path_in_the_project_that_a_link_takes_outside_adds_no_root() {
        let project = Project::new();
        symlink(&project.outside, &project.root.join("migrations"));
        let files =
            ProjectFiles::new(&project.root, None, &[PathBuf::from("migrations")]).expect("roots");

        let refusal = refusal_by(&files, &project.root.join("migrations/secret.sql"));

        assert!(
            matches!(refusal, Refusal::OutsideTheProject { .. }),
            "{refusal:?}"
        );
        assert_eq!(files.roots(), std::slice::from_ref(&project.root));
    }

    #[cfg(unix)]
    #[test]
    fn configured_path_that_is_a_link_to_a_directory_in_the_project_is_read_from() {
        let project = Project::new();
        symlink(
            &project.root.join("shared"),
            &project.root.join("migrations"),
        );
        let files =
            ProjectFiles::new(&project.root, None, &[PathBuf::from("migrations")]).expect("roots");

        let content = files.read(&project.root.join("migrations/002.sql"));

        assert!(content.is_ok(), "{content:?}");
    }

    #[test]
    fn file_below_a_working_directory_that_lies_in_a_git_directory_is_refused() {
        let project = Project::new();
        let file = project.root.join(".git/hooks/001.sql");
        write(&file, "SELECT 1;");
        let files = ProjectFiles::new(&project.root.join(".git/hooks"), None, &[]).expect("roots");

        assert_eq!(
            refusal_by(&files, &file),
            Refusal::InAGitDirectory { resolved: file }
        );
    }

    /// A checkout `repo` with the working directory `repo/svc`, beside a
    /// directory that is not part of it. `repo/shared` is what a pull
    /// request makes of it.
    struct Checkout {
        _temp: tempfile::TempDir,
        repo: PathBuf,
        working_dir: PathBuf,
        outside: PathBuf,
    }

    impl Checkout {
        fn new() -> Self {
            let temp = tempfile::tempdir().expect("temp dir");
            let base = fs::canonicalize(temp.path()).expect("canonical temp dir");
            let repo = base.join("repo");
            let outside = base.join("outside");
            write(&repo.join("svc/db/001.sql"), "SELECT 1;");
            write(&repo.join(".git/config"), "[credential]");
            write(&repo.join("other/002.sql"), "SELECT 2;");
            write(&outside.join("db/secret.sql"), "SELECT 3;");
            Self {
                _temp: temp,
                working_dir: repo.join("svc"),
                repo,
                outside,
            }
        }

        fn roots_with(&self, configured: &str) -> Result<ProjectFiles, RootError> {
            ProjectFiles::new(&self.working_dir, None, &[PathBuf::from(configured)])
        }
    }

    #[cfg(unix)]
    #[rstest]
    #[case::to_a_directory_outside("../outside", "../shared")]
    #[case::to_the_git_directory(".git", "../shared")]
    #[case::to_another_directory_of_the_checkout("other", "../shared")]
    #[case::in_a_component_before_the_last("../outside", "../shared/db")]
    fn configured_path_written_outside_that_passes_a_link_of_the_checkout_is_an_error(
        #[case] target_of_the_link: &str,
        #[case] configured: &str,
    ) {
        let checkout = Checkout::new();
        let link = checkout.repo.join("shared");
        symlink(Path::new(target_of_the_link), &link);

        let roots = checkout.roots_with(configured);

        assert_eq!(
            roots,
            Err(RootError::PassesASymbolicLink {
                path: PathBuf::from(configured),
                target: fs::canonicalize(&link).expect("target"),
                link,
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn configured_absolute_path_that_passes_a_link_of_the_checkout_is_an_error() {
        let checkout = Checkout::new();
        let link = checkout.repo.join("shared");
        symlink(&checkout.outside, &link);

        let roots = ProjectFiles::new(&checkout.working_dir, None, std::slice::from_ref(&link));

        assert!(
            matches!(roots, Err(RootError::PassesASymbolicLink { .. })),
            "{roots:?}"
        );
    }

    #[cfg(unix)]
    #[rstest]
    #[case::to_its_own_directory(".")]
    #[case::to_the_directory_above_the_checkout("..")]
    fn link_that_lies_in_the_directory_it_leads_to_is_an_error_though_that_holds_the_working_directory(
        #[case] target_of_the_link: &str,
    ) {
        let checkout = Checkout::new();
        symlink(Path::new(target_of_the_link), &checkout.repo.join("shared"));

        let roots = checkout.roots_with("../shared");

        assert!(
            matches!(roots, Err(RootError::PassesASymbolicLink { .. })),
            "{roots:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn link_above_the_checkout_that_the_working_directory_is_reached_through_is_passed() {
        let checkout = Checkout::new();
        let base = checkout.repo.parent().expect("base");
        symlink(&checkout.repo, &base.join("work"));
        write(&checkout.repo.join("shared/003.sql"), "SELECT 3;");
        let configured = base.join("work/shared");

        let files = ProjectFiles::new(&checkout.working_dir, None, &[configured]).expect("roots");

        assert_eq!(
            files.roots(),
            [checkout.repo.join("shared"), checkout.working_dir.clone()]
        );
    }

    #[cfg(unix)]
    #[test]
    fn link_above_the_checkout_is_passed_when_the_working_directory_is_given_through_it() {
        let checkout = Checkout::new();
        let base = checkout.repo.parent().expect("base");
        symlink(&checkout.repo, &base.join("work"));

        let files = ProjectFiles::new(&base.join("work/svc"), None, &[base.join("work/other")])
            .expect("roots");

        assert_eq!(
            files.roots(),
            [checkout.repo.join("other"), checkout.working_dir.clone()]
        );
    }

    #[cfg(unix)]
    #[test]
    fn link_that_only_a_config_directory_kept_elsewhere_is_reached_through_is_an_error() {
        let checkout = Checkout::new();
        let base = checkout.repo.parent().expect("base");
        let link = base.join("config-home");
        symlink(&checkout.outside, &link);
        let configured = base.join("config-home/db");

        let roots = ProjectFiles::new(
            &checkout.working_dir,
            Some(&configured),
            std::slice::from_ref(&configured),
        );

        assert_eq!(
            roots,
            Err(RootError::PassesASymbolicLink {
                path: configured,
                link,
                target: checkout.outside.clone(),
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn link_above_the_checkout_is_passed_with_a_config_directory_that_holds_the_working_directory()
    {
        let checkout = Checkout::new();
        let base = checkout.repo.parent().expect("base");
        symlink(&checkout.repo, &base.join("work"));

        let files = ProjectFiles::new(
            &checkout.working_dir,
            Some(&checkout.repo),
            &[base.join("work/other")],
        )
        .expect("roots");

        assert_eq!(
            files.roots(),
            [
                checkout.repo.clone(),
                checkout.repo.join("other"),
                checkout.working_dir.clone()
            ]
        );
    }

    #[cfg(unix)]
    #[rstest]
    #[case::written_from_the_working_directory("../shared")]
    #[case::written_as_an_absolute_path("")]
    fn link_of_the_checkout_that_leads_above_a_config_directory_kept_elsewhere_is_an_error(
        #[case] configured: &str,
    ) {
        let checkout = Checkout::new();
        let config_dir = checkout.outside.join("conf");
        fs::create_dir_all(&config_dir).expect("config dir");
        let link = checkout.repo.join("shared");
        symlink(&checkout.outside, &link);
        let configured = if configured.is_empty() {
            link.clone()
        } else {
            PathBuf::from(configured)
        };

        let roots = ProjectFiles::new(
            &checkout.working_dir,
            Some(&config_dir),
            std::slice::from_ref(&configured),
        );

        assert_eq!(
            roots,
            Err(RootError::PassesASymbolicLink {
                path: configured,
                link,
                target: checkout.outside.clone(),
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn link_beside_the_way_to_the_working_directory_that_leads_onto_it_is_an_error() {
        let checkout = Checkout::new();
        let base = checkout.repo.parent().expect("base");
        fs::create_dir_all(base.join("aliases")).expect("aliases");
        symlink(&checkout.repo, &base.join("aliases/work"));

        let roots = ProjectFiles::new(
            &checkout.working_dir,
            None,
            &[base.join("aliases/work/other")],
        );

        assert!(
            matches!(roots, Err(RootError::PassesASymbolicLink { .. })),
            "{roots:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn second_link_on_the_way_to_the_working_directory_is_passed_from_where_the_first_leads() {
        let temp = tempfile::tempdir().expect("temp dir");
        let base = fs::canonicalize(temp.path()).expect("canonical temp dir");
        let working_dir = base.join("disk/volume/repo/svc");
        write(&base.join("disk/volume/repo/shared/001.sql"), "SELECT 1;");
        fs::create_dir_all(&working_dir).expect("working dir");
        symlink(&base.join("disk"), &base.join("mount"));
        symlink(&base.join("disk/volume/repo"), &base.join("disk/checkout"));

        let files = ProjectFiles::new(&working_dir, None, &[base.join("mount/checkout/shared")])
            .expect("roots");

        assert_eq!(
            files.roots(),
            [base.join("disk/volume/repo/shared"), working_dir]
        );
    }

    #[test]
    fn relative_configured_path_is_no_root_when_the_working_directory_is_not_known() {
        let files =
            ProjectFiles::with_working_dir(None, None, &[PathBuf::from("src")]).expect("roots");

        assert_eq!(files.roots(), Vec::<PathBuf>::new());
    }

    #[cfg(unix)]
    #[test]
    fn configured_path_that_passes_a_link_is_an_error_when_the_working_directory_is_not_known() {
        let checkout = Checkout::new();
        let base = checkout.repo.parent().expect("base");
        symlink(&checkout.repo, &base.join("work"));

        let roots = ProjectFiles::with_working_dir(None, None, &[base.join("work/other")]);

        assert!(
            matches!(roots, Err(RootError::PassesASymbolicLink { .. })),
            "{roots:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn root_error_names_its_path_as_it_is_told_to() {
        let checkout = Checkout::new();
        symlink(&checkout.outside, &checkout.repo.join("shared"));
        let error = checkout.roots_with("../shared").expect_err("error");

        let renamed = error.naming_its_path(|path| Path::new("as-written").join(path));

        assert!(
            renamed
                .to_string()
                .starts_with("configured path 'as-written/../shared' passes the symbolic link"),
            "{renamed}"
        );
    }

    #[test]
    fn configured_path_written_outside_without_a_link_is_a_root() {
        let checkout = Checkout::new();

        let files = checkout.roots_with("../other").expect("roots");

        assert_eq!(
            files.roots(),
            [checkout.repo.join("other"), checkout.working_dir.clone()]
        );
    }

    #[test]
    fn configured_path_written_outside_that_does_not_exist_is_no_root() {
        let checkout = Checkout::new();

        let files = checkout.roots_with("../no-such-directory").expect("roots");

        assert_eq!(files.roots(), std::slice::from_ref(&checkout.working_dir));
    }

    #[rstest]
    #[case::the_directory_itself("../.git")]
    #[case::below_it("../.git/hooks")]
    #[case::in_another_letter_case("../vendor/.GIT")]
    fn configured_path_written_outside_in_a_git_directory_is_an_error(#[case] configured: &str) {
        let checkout = Checkout::new();
        write(&checkout.repo.join(".git/hooks/001.sql"), "SELECT 1;");
        write(&checkout.repo.join("vendor/.GIT/001.sql"), "SELECT 1;");

        let roots = checkout.roots_with(configured);

        assert_eq!(
            roots,
            Err(RootError::InAGitDirectory {
                path: PathBuf::from(configured),
                resolved: lexically_normalized(&checkout.working_dir.join(configured)),
            })
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn configured_path_under_a_system_directory_is_an_error() {
        let checkout = Checkout::new();

        let roots = checkout.roots_with("/sys/kernel");

        assert_eq!(
            roots,
            Err(RootError::InASystemDirectory {
                path: PathBuf::from("/sys/kernel"),
                resolved: PathBuf::from("/sys/kernel"),
                directory: "/sys",
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn root_error_is_one_line_that_names_the_path_the_link_and_where_it_leads() {
        let checkout = Checkout::new();
        symlink(&checkout.outside, &checkout.repo.join("shared"));

        let error = checkout.roots_with("../shared").expect_err("error");

        assert_eq!(
            error.to_string(),
            format!(
                "configured path '../shared' passes the symbolic link '{}', which leads to {}. \
                 A configured path outside the working directory may pass a symbolic link \
                 only on the way to the working directory: the link is in a directory that \
                 holds it, leads to another that holds it, and does not lie in the directory \
                 it leads to. Write the path without the link, or name the config file by \
                 its real path, or run pg-migration-lint from a directory that holds every \
                 configured path",
                checkout.repo.join("shared").display(),
                checkout.outside.display()
            )
        );
    }

    #[test]
    fn no_roots_refuse_every_file() {
        let project = Project::new();

        let refusal = refusal_by(&ProjectFiles::none(), &project.root.join("db/001.sql"));

        assert!(
            matches!(refusal, Refusal::OutsideTheProject { .. }),
            "{refusal:?}"
        );
    }

    #[test]
    fn directory_in_the_project_passes_the_directory_check() {
        let project = Project::new();

        let checked = project.files().check_directory(&project.root.join("db"));

        assert!(checked.is_ok(), "{checked:?}");
    }

    #[cfg(unix)]
    #[test]
    fn directory_that_is_a_link_out_of_the_project_fails_the_directory_check() {
        let project = Project::new();
        let link = project.root.join("migrations");
        symlink(&project.outside, &link);

        let checked = project.files().check_directory(&link);

        assert!(
            matches!(
                &checked,
                Err(ReadError::Refused { path, reason: Refusal::OutsideTheProject { resolved } })
                    if *path == link && *resolved == project.outside
            ),
            "{checked:?}"
        );
    }

    fn refusal_of_an_open_after(
        project: &Project,
        path: &Path,
        between_check_and_open: impl FnOnce(),
    ) -> Refusal {
        match project.files().open_after(path, between_check_and_open) {
            Err(ReadError::Refused { reason, .. }) => reason,
            other => panic!("{} should be refused, got {other:?}", path.display()),
        }
    }

    #[test]
    fn directory_is_refused_before_anything_is_opened() {
        let project = Project::new();
        let mut reached_the_open = false;

        let refusal = refusal_of_an_open_after(&project, &project.root.join("db"), || {
            reached_the_open = true;
        });

        assert_eq!(refusal, Refusal::NotARegularFile);
        assert!(!reached_the_open);
    }

    #[test]
    fn file_that_became_a_directory_after_it_was_checked_is_refused_as_not_regular() {
        let project = Project::new();
        let file = project.root.join("db/001.sql");

        let refusal = refusal_of_an_open_after(&project, &file, || {
            fs::rename(&file, project.root.join("db/moved.sql")).expect("move the file away");
            fs::create_dir(&file).expect("directory in its place");
        });

        assert_eq!(refusal, Refusal::NotARegularFile);
    }

    #[cfg(unix)]
    #[test]
    fn file_replaced_by_another_file_of_the_project_after_it_was_checked_is_refused() {
        let project = Project::new();
        let file = project.root.join("db/001.sql");

        let refusal = refusal_of_an_open_after(&project, &file, || {
            fs::rename(project.root.join("shared/002.sql"), &file).expect("replace the file");
        });

        assert_eq!(refusal, Refusal::ReplacedWhileOpening);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn file_whose_directory_became_a_link_out_of_the_project_after_it_was_checked_is_refused() {
        let project = Project::new();
        let directory = project.root.join("db");
        let moved = project.outside.join("db");

        let refusal = refusal_of_an_open_after(&project, &directory.join("001.sql"), || {
            fs::rename(&directory, &moved).expect("move the directory out");
            symlink(&moved, &directory);
        });

        assert_eq!(refusal, Refusal::ReplacedWhileOpening);
    }

    #[rstest]
    #[case("/a/b/../c", "/a/c")]
    #[case("/a/./b", "/a/b")]
    #[case("/../a", "/a")]
    #[case("../a/../b", "../b")]
    #[case("a/../../b", "../b")]
    fn lexical_normalization_resolves_no_link(#[case] path: &str, #[case] normalized: &str) {
        assert_eq!(
            lexically_normalized(Path::new(path)),
            PathBuf::from(normalized)
        );
    }
}
