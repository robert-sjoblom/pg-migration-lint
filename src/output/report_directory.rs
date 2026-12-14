//! Where a report file is written.
//!
//! `[output] dir` comes from the config file, and in CI the config file and
//! every directory of the checkout can come from a pull request. A report
//! is therefore written only inside the project, and never through a
//! symbolic link:
//!
//! - the directory must be written as a path under the working directory,
//!   or under the directory of the config file when that is the working
//!   directory or holds it. These are the directories
//!   [`ProjectFiles`](crate::input::project_files::ProjectFiles) reads from
//!   whatever the configuration names; a path the configuration adds for
//!   reading is not one a report is written to;
//! - no directory between that root and the report file may be a symbolic
//!   link, and neither may the report file. A link that leads nowhere is
//!   refused like any other;
//! - no report is written into a `.git` directory.
//!
//! The root itself is trusted with whatever links lead to it: it is the
//! working directory, or named on the command line with `--config`.
//!
//! Each directory below the root is looked at, and created when missing,
//! one name at a time, and the report file is opened without following a
//! link (`O_NOFOLLOW` on Unix). The directories are checked before they are
//! used and not held open, which is sound while nothing replaces them
//! during the run: a pull request decides what the checkout holds before
//! the run, not while it runs. An existing report file is emptied only once
//! the opened file is known to be a regular file with no other name (a hard
//! link would be a second name of a file that may lie anywhere) and, on
//! Linux, to lie at the path that was checked.
//!
//! The working directory is trusted as it is. Where a workflow names a path
//! inside the checkout as the working directory, a pull request can make
//! that path a symbolic link and so choose the root; this module cannot
//! tell.

use crate::input::project_files::{
    absolute_from, passes_a_git_directory, path_of_open_file, project_directories_as_written,
};
use crate::neutralise::path_on_one_line;
use crate::output::ReportError;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use thiserror::Error;

/// Why a report was not written where the configuration asked. Each but
/// [`ReplacedWhileOpening`](Self::ReplacedWhileOpening) is a configuration
/// error, and each message is one line.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ReportPathRefusal {
    /// `output.dir` is under none of the directories of the project.
    #[error(
        "output.dir '{}' is {}, which is outside the project: a report is written only under \
         the working directory, or under the directory of the config file when it holds the \
         working directory. Set [output] dir to a directory there, such as \
         build/reports/migration-lint, and copy the report from it if another place needs it",
        path_on_one_line(.dir), path_on_one_line(.written)
    )]
    OutsideTheProject {
        /// The directory as the configuration names it.
        dir: PathBuf,
        /// The directory as an absolute path, no symbolic link resolved.
        written: PathBuf,
    },

    /// `output.dir` is, or is in, a `.git` directory.
    #[error(
        "output.dir '{}' is {}, which is inside a .git directory. No report is written there: \
         set [output] dir to another directory of the project",
        path_on_one_line(.dir), path_on_one_line(.resolved)
    )]
    InAGitDirectory {
        /// The directory as the configuration names it.
        dir: PathBuf,
        /// The directory below the root with its symbolic links resolved.
        resolved: PathBuf,
    },

    /// `output.dir`, or a directory on the way to it from the root, is a
    /// symbolic link.
    #[error(
        "output.dir '{}' passes the symbolic link {}, and a report is not written through a \
         symbolic link. Replace the link with a directory, or set [output] dir to a directory \
         of the project that passes no link",
        path_on_one_line(.dir), path_on_one_line(.link)
    )]
    PassesASymbolicLink {
        /// The directory as the configuration names it.
        dir: PathBuf,
        /// The link.
        link: PathBuf,
    },

    /// A name on the way to `output.dir`, or `output.dir` itself, exists
    /// and is not a directory.
    #[error(
        "output.dir '{}' passes {}, which is not a directory. Delete or rename it, or set \
         [output] dir to another directory of the project",
        path_on_one_line(.dir), path_on_one_line(.entry)
    )]
    PassesWhatIsNotADirectory {
        /// The directory as the configuration names it.
        dir: PathBuf,
        /// The file, device, FIFO or socket.
        entry: PathBuf,
    },

    /// The report file is a symbolic link, to a file or to nothing.
    #[error(
        "the report file '{}' is a symbolic link, and a report is not written through a \
         symbolic link. Delete the link, or set [output] dir to another directory of the project",
        path_on_one_line(.file)
    )]
    ReportFileIsASymbolicLink {
        /// The report file, in `output.dir` as the configuration holds it.
        file: PathBuf,
    },

    /// The report file is a directory, a device, a FIFO or a socket.
    #[error(
        "the report file '{}' exists and is not a regular file. Delete it, or set [output] dir \
         to another directory of the project",
        path_on_one_line(.file)
    )]
    ReportFileIsNotRegular {
        /// The report file, in `output.dir` as the configuration holds it.
        file: PathBuf,
    },

    /// The report file is a hard link: the file has other names, which may
    /// lie anywhere on the file system.
    #[error(
        "the report file '{}' is a hard link: the file has other names, and writing the report \
         would change it under each of them. Delete it, or set [output] dir to another \
         directory of the project",
        path_on_one_line(.file)
    )]
    ReportFileHasOtherNames {
        /// The report file, in `output.dir` as the configuration holds it.
        file: PathBuf,
    },

    /// The file that was opened is not at the path that was checked.
    #[error(
        "the report file '{}' or a directory above it was replaced while the report was being \
         written. Run the linter again once nothing else changes the directory",
        path_on_one_line(.file)
    )]
    ReplacedWhileOpening {
        /// The report file, in `output.dir` as the configuration holds it.
        file: PathBuf,
    },
}

/// The directory report files are written to, and the rules for writing
/// one. See the module documentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportDirectory {
    dir: PathBuf,
    named: PathBuf,
    working_dir: Option<PathBuf>,
    config_dir: Option<PathBuf>,
}

/// What becomes of a directory on the way to the report that does not exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MissingDirectories {
    Created,
    LeftMissing,
}

impl ReportDirectory {
    /// The report directory `dir` of a run from `working_dir` (`None` when
    /// it is not known, which leaves no place to write to) with the config
    /// file in `config_dir` (`None` without a config file). A relative
    /// `dir` is taken as relative to `working_dir`.
    ///
    /// Nothing is checked here: [`ReportDirectory::check`] and the write do.
    pub fn new(dir: &Path, working_dir: Option<&Path>, config_dir: Option<&Path>) -> Self {
        Self {
            dir: dir.to_path_buf(),
            named: dir.to_path_buf(),
            working_dir: working_dir.map(Path::to_path_buf),
            config_dir: config_dir.map(Path::to_path_buf),
        }
    }

    /// The same directory, named `named` in a refusal: the path as the
    /// configuration writes it.
    pub fn named(mut self, named: &Path) -> Self {
        self.named = named.to_path_buf();
        self
    }

    /// Whether the files `report_files` may be written to this directory
    /// as the project stands. Creates nothing; a directory or a file that
    /// does not exist yet passes.
    ///
    /// # Errors
    ///
    /// [`ReportError::Refused`] when the directory is outside the project,
    /// in a `.git` directory, or reached through a symbolic link or
    /// something that is no directory, and when one of the files exists and
    /// is a symbolic link, a hard link or not a regular file;
    /// [`ReportError::At`] when one of them cannot be looked at.
    pub fn check(&self, report_files: &[&str]) -> Result<(), ReportError> {
        let directory = self.directory(MissingDirectories::LeftMissing)?;
        report_files.iter().try_for_each(|filename| {
            self.check_report_file(&directory.join(filename), &self.dir.join(filename))
        })
    }

    /// Writes `content` to the file `filename` of this directory, creating
    /// the directory and replacing the content of an existing regular file.
    /// Returns the path of the file, in the directory as it was given.
    ///
    /// A directory this creates stays when a later step fails.
    ///
    /// # Errors
    ///
    /// As [`ReportDirectory::check`], and [`ReportError::At`] when a
    /// directory or the file cannot be created or written.
    pub fn write(&self, filename: &str, content: &str) -> Result<PathBuf, ReportError> {
        let file = self.directory(MissingDirectories::Created)?.join(filename);
        let named = self.dir.join(filename);
        self.check_report_file(&file, &named)?;

        let mut opened = open_without_following_a_link(&file).map_err(at("open", &file))?;
        let opened_entry = opened.metadata().map_err(at("look at", &file))?;
        if !opened_entry.is_file() {
            return Err(ReportPathRefusal::ReportFileIsNotRegular { file: named }.into());
        }
        if has_other_names(&opened_entry) {
            return Err(ReportPathRefusal::ReportFileHasOtherNames { file: named }.into());
        }
        if path_of_open_file(&opened).is_some_and(|opened_at| opened_at != file) {
            return Err(ReportPathRefusal::ReplacedWhileOpening { file: named }.into());
        }
        opened.set_len(0).map_err(at("empty", &file))?;
        opened
            .write_all(content.as_bytes())
            .map_err(at("write to", &file))?;
        Ok(named)
    }

    /// Refuses what is at `file`, a path without symbolic links above its
    /// last name, unless it is a regular file with one name or nothing.
    /// `named` is the file as a refusal names it.
    fn check_report_file(&self, file: &Path, named: &Path) -> Result<(), ReportError> {
        let entry = match fs::symlink_metadata(file) {
            Ok(entry) => entry,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(at("look at", file)(error)),
        };
        let file = named.to_path_buf();
        if entry.file_type().is_symlink() {
            return Err(ReportPathRefusal::ReportFileIsASymbolicLink { file }.into());
        }
        if !entry.is_file() {
            return Err(ReportPathRefusal::ReportFileIsNotRegular { file }.into());
        }
        if has_other_names(&entry) {
            return Err(ReportPathRefusal::ReportFileHasOtherNames { file }.into());
        }
        Ok(())
    }

    /// The directory as a path without symbolic links: the root it is
    /// written under, with the links that lead to the root resolved, and
    /// the names below it, none of which is a link. With
    /// [`MissingDirectories::LeftMissing`] the names from the first missing
    /// one on are not looked at.
    fn directory(&self, missing: MissingDirectories) -> Result<PathBuf, ReportError> {
        let (root, below) = self.root_and_names_below()?;
        let whole = root.join(&below);
        if passes_a_git_directory(&whole) {
            return Err(ReportPathRefusal::InAGitDirectory {
                dir: self.named.clone(),
                resolved: whole,
            }
            .into());
        }

        let mut directory = root;
        for name in below.components() {
            directory.push(name);
            let entry = match fs::symlink_metadata(&directory) {
                Err(error) if error.kind() == ErrorKind::NotFound => match missing {
                    MissingDirectories::LeftMissing => return Ok(whole),
                    MissingDirectories::Created => match fs::create_dir(&directory) {
                        Ok(()) => continue,
                        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                            fs::symlink_metadata(&directory).map_err(at("look at", &directory))?
                        }
                        Err(error) => {
                            return Err(at("create the directory", &directory)(error));
                        }
                    },
                },
                entry => entry.map_err(at("look at", &directory))?,
            };
            if entry.file_type().is_symlink() {
                return Err(ReportPathRefusal::PassesASymbolicLink {
                    dir: self.named.clone(),
                    link: directory,
                }
                .into());
            }
            if !entry.is_dir() {
                return Err(ReportPathRefusal::PassesWhatIsNotADirectory {
                    dir: self.named.clone(),
                    entry: directory,
                }
                .into());
            }
        }
        Ok(directory)
    }

    /// The directory of the project this one is written under, with its
    /// symbolic links resolved, and the path from there to this one.
    fn root_and_names_below(&self) -> Result<(PathBuf, PathBuf), ReportPathRefusal> {
        let working_dir = self.working_dir.as_deref();
        let written = absolute_from(working_dir, &self.dir);
        project_directories_as_written(working_dir, self.config_dir.as_deref())
            .into_iter()
            .filter(|directory| directory.is_absolute())
            .find_map(|directory| {
                let root = fs::canonicalize(&directory).ok()?;
                let below = written
                    .strip_prefix(&directory)
                    .or_else(|_| written.strip_prefix(&root))
                    .ok()?
                    .to_path_buf();
                Some((root, below))
            })
            .ok_or_else(|| ReportPathRefusal::OutsideTheProject {
                dir: self.named.clone(),
                written,
            })
    }
}

/// The error of the step `action` (`"create the directory"`) on `path`.
fn at(action: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> ReportError {
    let path = path.to_path_buf();
    move |source| ReportError::At {
        action,
        path,
        source,
    }
}

/// Whether the file is a hard link: it has a name besides the one it was
/// reached by.
#[cfg(unix)]
fn has_other_names(entry: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    entry.nlink() > 1
}

#[cfg(not(unix))]
fn has_other_names(_entry: &fs::Metadata) -> bool {
    false
}

/// Opens `file` for writing, creating it when it does not exist and leaving
/// its content as it is. On Unix a symbolic link at `file` is an error.
fn open_without_following_a_link(file: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    const REPORT: &str = "findings.sarif";

    /// A project directory beside a directory that is not part of it, which
    /// holds a file a report must never reach.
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
            fs::create_dir_all(&root).expect("project dir");
            fs::create_dir_all(&outside).expect("outside dir");
            fs::write(outside.join(REPORT), "kept").expect("file outside");
            Self {
                _temp: temp,
                root,
                outside,
            }
        }

        fn report_directory(&self, dir: impl AsRef<Path>) -> ReportDirectory {
            ReportDirectory::new(dir.as_ref(), Some(&self.root), None)
        }

        fn assert_nothing_outside_was_touched(&self) {
            assert_eq!(entries_of(&self.outside), [REPORT]);
            assert_eq!(
                fs::read_to_string(self.outside.join(REPORT)).expect("file outside"),
                "kept"
            );
        }
    }

    fn entries_of(dir: &Path) -> Vec<String> {
        let mut entries: Vec<String> = fs::read_dir(dir)
            .expect("read dir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        entries.sort();
        entries
    }

    fn refusal_of(written: Result<PathBuf, ReportError>) -> ReportPathRefusal {
        match written {
            Err(ReportError::Refused(refusal)) => refusal,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[cfg(unix)]
    fn symlink(target: &Path, link: &Path) {
        std::os::unix::fs::symlink(target, link).expect("symlink");
    }

    #[test]
    fn report_is_written_to_a_nested_directory_that_does_not_exist_yet() {
        let project = Project::new();

        let written = project
            .report_directory("build/reports/lint")
            .write(REPORT, "report")
            .expect("write");

        assert_eq!(written, Path::new("build/reports/lint").join(REPORT));
        assert_eq!(
            fs::read_to_string(project.root.join("build/reports/lint").join(REPORT))
                .expect("report"),
            "report"
        );
    }

    #[test]
    fn report_replaces_the_whole_content_of_an_existing_report_file() {
        let project = Project::new();
        fs::write(
            project.root.join(REPORT),
            "a longer report of an earlier run",
        )
        .expect("seed");

        project
            .report_directory(".")
            .write(REPORT, "short")
            .expect("write");

        assert_eq!(
            fs::read_to_string(project.root.join(REPORT)).expect("report"),
            "short"
        );
    }

    #[test]
    fn report_is_written_to_an_absolute_directory_in_the_project() {
        let project = Project::new();
        let dir = project.root.join("out");

        let written = project
            .report_directory(&dir)
            .write(REPORT, "report")
            .expect("write");

        assert_eq!(written, dir.join(REPORT));
        assert!(dir.join(REPORT).is_file());
    }

    #[test]
    fn directory_with_parent_components_that_stays_in_the_project_is_written_to() {
        let project = Project::new();

        project
            .report_directory("build/../out")
            .write(REPORT, "report")
            .expect("write");

        assert_eq!(entries_of(&project.root), ["out"]);
    }

    #[test]
    fn absolute_directory_outside_the_project_is_refused() {
        let project = Project::new();
        let dir = project.outside.join("reports");

        let refusal = refusal_of(project.report_directory(&dir).write(REPORT, "report"));

        assert_eq!(
            refusal,
            ReportPathRefusal::OutsideTheProject {
                dir: dir.clone(),
                written: dir,
            }
        );
        project.assert_nothing_outside_was_touched();
    }

    #[rstest]
    #[case::beside_the_project("../outside")]
    #[case::beside_the_project_from_a_directory_below("build/../../outside")]
    #[case::the_directory_above("..")]
    fn directory_that_parent_components_take_out_of_the_project_is_refused(#[case] dir: &str) {
        let project = Project::new();

        let refusal = refusal_of(project.report_directory(dir).write(REPORT, "report"));

        assert!(
            matches!(refusal, ReportPathRefusal::OutsideTheProject { .. }),
            "{refusal:?}"
        );
        project.assert_nothing_outside_was_touched();
        assert_eq!(entries_of(&project.root), [] as [&str; 0]);
    }

    #[test]
    fn directory_is_refused_when_the_working_directory_is_not_known() {
        let project = Project::new();
        let dir = project.root.join("out");

        let refusal = refusal_of(ReportDirectory::new(&dir, None, None).write(REPORT, "report"));

        assert!(
            matches!(refusal, ReportPathRefusal::OutsideTheProject { .. }),
            "{refusal:?}"
        );
        assert!(!dir.exists());
    }

    #[test]
    fn directory_under_a_config_directory_that_holds_the_working_directory_is_written_to() {
        let project = Project::new();
        let working_dir = project.root.join("service");
        fs::create_dir_all(&working_dir).expect("working dir");
        let dir = project.root.join("build");

        ReportDirectory::new(&dir, Some(&working_dir), Some(&project.root))
            .write(REPORT, "report")
            .expect("write");

        assert!(dir.join(REPORT).is_file());
    }

    #[test]
    fn directory_of_the_working_directory_named_from_a_config_directory_beside_it_is_written_to() {
        let project = Project::new();
        let held_for_a_relative_dir = project.outside.join("../project/out");

        ReportDirectory::new(
            &held_for_a_relative_dir,
            Some(&project.root),
            Some(&project.outside),
        )
        .write(REPORT, "report")
        .expect("write");

        assert!(project.root.join("out").join(REPORT).is_file());
        project.assert_nothing_outside_was_touched();
    }

    #[test]
    fn directory_under_a_config_directory_beside_the_working_directory_is_refused() {
        let project = Project::new();
        let dir = project.outside.join("reports");

        let refusal = refusal_of(
            ReportDirectory::new(&dir, Some(&project.root), Some(&project.outside))
                .write(REPORT, "report"),
        );

        assert!(
            matches!(refusal, ReportPathRefusal::OutsideTheProject { .. }),
            "{refusal:?}"
        );
        project.assert_nothing_outside_was_touched();
    }

    #[cfg(unix)]
    #[rstest]
    #[case::to_a_directory_outside_the_project("../outside")]
    #[case::to_a_directory_of_the_project("real")]
    #[case::to_nothing("missing")]
    fn directory_that_is_a_symbolic_link_is_refused(#[case] target: &str) {
        let project = Project::new();
        fs::create_dir_all(project.root.join("real")).expect("dir");
        symlink(Path::new(target), &project.root.join("reports"));

        let refusal = refusal_of(project.report_directory("reports").write(REPORT, "report"));

        assert_eq!(
            refusal,
            ReportPathRefusal::PassesASymbolicLink {
                dir: PathBuf::from("reports"),
                link: project.root.join("reports"),
            }
        );
        project.assert_nothing_outside_was_touched();
        assert_eq!(entries_of(&project.root.join("real")), [] as [&str; 0]);
        assert!(!project.root.join("missing").exists());
    }

    #[cfg(unix)]
    #[test]
    fn directory_below_a_symbolic_link_is_refused_and_not_created_behind_the_link() {
        let project = Project::new();
        symlink(&project.outside, &project.root.join("build"));

        let refusal = refusal_of(
            project
                .report_directory("build/reports/lint")
                .write(REPORT, "report"),
        );

        assert_eq!(
            refusal,
            ReportPathRefusal::PassesASymbolicLink {
                dir: PathBuf::from("build/reports/lint"),
                link: project.root.join("build"),
            }
        );
        project.assert_nothing_outside_was_touched();
    }

    #[cfg(unix)]
    #[test]
    fn report_file_that_is_a_symbolic_link_is_refused_and_its_target_keeps_its_content() {
        let project = Project::new();
        symlink(&project.outside.join(REPORT), &project.root.join(REPORT));

        let refusal = refusal_of(project.report_directory(".").write(REPORT, "report"));

        assert_eq!(
            refusal,
            ReportPathRefusal::ReportFileIsASymbolicLink {
                file: Path::new(".").join(REPORT),
            }
        );
        project.assert_nothing_outside_was_touched();
    }

    #[cfg(unix)]
    #[test]
    fn report_file_that_is_a_symbolic_link_to_nothing_is_refused_and_its_target_not_created() {
        let project = Project::new();
        symlink(&project.outside.join("created"), &project.root.join(REPORT));

        let refusal = refusal_of(project.report_directory(".").write(REPORT, "report"));

        assert!(
            matches!(refusal, ReportPathRefusal::ReportFileIsASymbolicLink { .. }),
            "{refusal:?}"
        );
        project.assert_nothing_outside_was_touched();
    }

    #[cfg(unix)]
    #[test]
    fn opening_the_report_file_does_not_follow_a_link_that_the_check_did_not_see() {
        let project = Project::new();
        let link = project.root.join(REPORT);
        symlink(&project.outside.join(REPORT), &link);

        let error = open_without_following_a_link(&link).expect_err("a link is not opened");

        assert_eq!(error.raw_os_error(), Some(libc::ELOOP), "{error}");
        project.assert_nothing_outside_was_touched();
    }

    #[test]
    fn report_file_that_is_a_directory_is_refused() {
        let project = Project::new();
        fs::create_dir_all(project.root.join(REPORT)).expect("dir");

        let refusal = refusal_of(project.report_directory(".").write(REPORT, "report"));

        assert_eq!(
            refusal,
            ReportPathRefusal::ReportFileIsNotRegular {
                file: Path::new(".").join(REPORT),
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn report_file_that_is_a_hard_link_is_refused_and_the_file_keeps_its_content() {
        let project = Project::new();
        fs::hard_link(project.outside.join(REPORT), project.root.join(REPORT)).expect("link");

        let refusal = refusal_of(project.report_directory(".").write(REPORT, "report"));

        assert_eq!(
            refusal,
            ReportPathRefusal::ReportFileHasOtherNames {
                file: Path::new(".").join(REPORT),
            }
        );
        project.assert_nothing_outside_was_touched();
    }

    #[cfg(unix)]
    #[test]
    fn file_opened_under_a_second_name_is_told_from_a_file_with_one_name() {
        let project = Project::new();
        let one_name = project.root.join("one");
        fs::write(&one_name, "").expect("file");
        let two_names = project.root.join(REPORT);
        fs::hard_link(project.outside.join(REPORT), &two_names).expect("link");

        let entry_of = |file: &Path| {
            open_without_following_a_link(file)
                .expect("open")
                .metadata()
                .expect("metadata")
        };

        assert!(!has_other_names(&entry_of(&one_name)));
        assert!(has_other_names(&entry_of(&two_names)));
    }

    #[rstest]
    #[case::the_directory_itself("out", "out")]
    #[case::a_directory_above_it("out/reports/lint", "out")]
    fn directory_that_passes_a_file_is_refused_naming_the_file(
        #[case] dir: &str,
        #[case] file: &str,
    ) {
        let project = Project::new();
        fs::write(project.root.join(file), "").expect("file");

        let refusal = refusal_of(project.report_directory(dir).write(REPORT, "report"));

        assert_eq!(
            refusal,
            ReportPathRefusal::PassesWhatIsNotADirectory {
                dir: PathBuf::from(dir),
                entry: project.root.join(file),
            }
        );
        assert_eq!(
            refusal.to_string(),
            format!(
                "output.dir '{dir}' passes {}, which is not a directory. Delete or rename it, \
                 or set [output] dir to another directory of the project",
                project.root.join(file).display()
            )
        );
    }

    #[test]
    fn directory_that_cannot_be_looked_at_is_an_error_that_names_it_and_the_step() {
        let project = Project::new();
        let name_over_the_limit_of_a_file_system = "n".repeat(300);

        let error = project
            .report_directory(&name_over_the_limit_of_a_file_system)
            .write(REPORT, "report")
            .expect_err("no directory of that name");

        assert_eq!(
            error.to_string(),
            format!(
                "cannot look at '{}'",
                project
                    .root
                    .join(&name_over_the_limit_of_a_file_system)
                    .display()
            )
        );
        assert!(std::error::Error::source(&error).is_some());
    }

    #[cfg(unix)]
    #[rstest]
    #[case::a_symbolic_link(
        |project: &Project| symlink(&project.outside.join(REPORT), &project.root.join(REPORT)),
        ReportPathRefusal::ReportFileIsASymbolicLink { file: PathBuf::from("./findings.sarif") }
    )]
    #[case::a_hard_link(
        |project: &Project| fs::hard_link(project.outside.join(REPORT), project.root.join(REPORT)).expect("link"),
        ReportPathRefusal::ReportFileHasOtherNames { file: PathBuf::from("./findings.sarif") }
    )]
    #[case::a_directory(
        |project: &Project| fs::create_dir(project.root.join(REPORT)).expect("dir"),
        ReportPathRefusal::ReportFileIsNotRegular { file: PathBuf::from("./findings.sarif") }
    )]
    fn check_refuses_a_report_file_that_the_write_would_refuse(
        #[case] put_in_place: fn(&Project),
        #[case] refusal: ReportPathRefusal,
    ) {
        let project = Project::new();
        put_in_place(&project);

        let checked = project.report_directory(".").check(&[REPORT]);

        assert_eq!(refusal_of(checked.map(|()| PathBuf::new())), refusal);
        project.assert_nothing_outside_was_touched();
    }

    #[test]
    fn check_passes_an_existing_report_file_and_leaves_its_content() {
        let project = Project::new();
        fs::write(project.root.join(REPORT), "earlier").expect("seed");

        project
            .report_directory(".")
            .check(&[REPORT])
            .expect("check");

        assert_eq!(
            fs::read_to_string(project.root.join(REPORT)).expect("report"),
            "earlier"
        );
    }

    #[rstest]
    #[case::the_git_directory(".git")]
    #[case::a_directory_in_it(".git/hooks")]
    #[case::in_another_letter_case(".GIT/reports")]
    #[case::of_a_nested_repository("vendor/lib/.git")]
    fn directory_in_a_git_directory_is_refused(#[case] dir: &str) {
        let project = Project::new();

        let refusal = refusal_of(project.report_directory(dir).write(REPORT, "report"));

        assert!(
            matches!(refusal, ReportPathRefusal::InAGitDirectory { .. }),
            "{refusal:?}"
        );
        assert_eq!(entries_of(&project.root), [] as [&str; 0]);
    }

    #[cfg(unix)]
    #[test]
    fn working_directory_given_through_a_symbolic_link_is_written_to() {
        let project = Project::new();
        let alias = project.outside.join("alias");
        symlink(&project.root, &alias);

        ReportDirectory::new(Path::new("build"), Some(&alias), None)
            .write(REPORT, "report")
            .expect("write");

        assert!(project.root.join("build").join(REPORT).is_file());
    }

    #[test]
    fn check_passes_a_directory_that_does_not_exist_and_creates_nothing() {
        let project = Project::new();

        project
            .report_directory("build/reports")
            .check(&[REPORT])
            .expect("check");

        assert_eq!(entries_of(&project.root), [] as [&str; 0]);
    }

    #[test]
    fn check_refuses_a_directory_outside_the_project() {
        let project = Project::new();

        let checked = project.report_directory("../outside").check(&[REPORT]);

        assert!(
            matches!(
                checked,
                Err(ReportError::Refused(
                    ReportPathRefusal::OutsideTheProject { .. }
                ))
            ),
            "{checked:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn check_refuses_a_directory_below_a_symbolic_link() {
        let project = Project::new();
        symlink(&project.outside, &project.root.join("build"));

        let checked = project.report_directory("build/reports").check(&[REPORT]);

        assert!(
            matches!(
                checked,
                Err(ReportError::Refused(
                    ReportPathRefusal::PassesASymbolicLink { .. }
                ))
            ),
            "{checked:?}"
        );
    }

    #[test]
    fn refusal_names_the_directory_as_the_configuration_writes_it_and_what_to_do() {
        let project = Project::new();
        let held = project.root.join("../outside/reports");

        let refusal = refusal_of(
            project
                .report_directory(&held)
                .named(Path::new("../outside/reports"))
                .write(REPORT, "report"),
        );

        assert_eq!(
            refusal.to_string(),
            format!(
                "output.dir '../outside/reports' is {}, which is outside the project: a report \
                 is written only under the working directory, or under the directory of the \
                 config file when it holds the working directory. Set [output] dir to a \
                 directory there, such as build/reports/migration-lint, and copy the report \
                 from it if another place needs it",
                project.outside.join("reports").display()
            )
        );
    }

    #[cfg(unix)]
    #[test]
    fn refusal_puts_a_directory_name_with_a_line_break_on_one_line() {
        let project = Project::new();
        symlink(&project.outside, &project.root.join("re\nports"));

        let refusal = refusal_of(
            project
                .report_directory("re\nports")
                .write(REPORT, "report"),
        );

        let message = refusal.to_string();
        assert_eq!(message.lines().count(), 1, "{message}");
        assert!(message.contains("re\\nports"), "{message}");
    }
}
