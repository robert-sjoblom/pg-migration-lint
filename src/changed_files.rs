//! The changed files of a run: which migration files they name, and the
//! warnings for the entries that need one.
//!
//! [`ChangedFiles`] turns each entry of a changed-files list into the file or
//! files it names, and a migration file is changed only when an entry names
//! that very file. No entry matches by the end of its path: in a monorepo
//! that linted another service's unchanged file of the same name.
//!
//! An entry that matched no migration gets a warning, so that a typo, the
//! wrong letter case or a changelog nobody included does not end in a run
//! that lints nothing and looks clean. The list may hold every file of a
//! pull request (`github-review` passes them all), so only an entry that
//! plausibly is a migration is warned about: see `unmatched_changed_file`
//! and `ChangedFiles::entry_that_ends_like_a_migration`.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use crate::paths::{RunDirectories, comparable_file, lexically_normalized, report_path};

use crate::config::MigrationsConfig;
use crate::input::project_files::ProjectFiles;
use crate::input::sql::{is_forward_migration_file, is_sql_file};

const LIQUIBASE_CHANGELOG_EXTENSIONS: [&str; 5] = ["xml", "yaml", "yml", "json", "sql"];

/// How much of a changelog file is read to look for a changeset.
const CHANGESET_SEARCH_BYTES: u64 = 1024 * 1024;

/// How a changelog file of each format opens a changeset, in lower case. A
/// changelog without any of them only includes other files or is the target
/// of a `sqlFile`, and has no changeset to lint.
const CHANGESET_MARKERS: [&str; 5] = [
    "<changeset",
    "changeset:",
    "\"changeset\"",
    "--changeset",
    "-- changeset",
];

/// Where the entries of a changed-files list come from, which decides the
/// directories a relative entry is taken from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListedBy {
    /// `--changed-files` and `--changed-files-from`: relative to the working
    /// directory, as a path typed in a shell is, or to the repository root,
    /// as the paths of `git diff --name-only` are.
    CommandLine,
    /// The files of a pull request as GitHub names them: always relative to
    /// the repository root.
    PullRequest,
}

/// One entry of a changed-files list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChangedFile {
    as_given: PathBuf,
    /// The files the entry may name: the one under the working directory
    /// first, then the one under the repository root. One file, unless a
    /// relative entry of the command line names different files from the
    /// two directories.
    names: Vec<NamedFile>,
    /// The directories a relative entry was taken from, in the order of
    /// `names` but with a directory kept when its file is the same as an
    /// earlier one. Empty for an absolute entry.
    taken_from: Vec<TakenFrom>,
}

/// A directory a relative changed-files entry is taken from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TakenFrom {
    WorkingDir(PathBuf),
    RepositoryRoot(PathBuf),
}

/// A file that a changed-files entry may name.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NamedFile {
    /// The file as [`comparable_file`] gives it, which is what a migration
    /// file is compared with.
    comparable: PathBuf,
    /// The entry made absolute, without `.` and `..` components and with no
    /// symbolic link resolved: where the entry is written to be, which for a
    /// link is not where its content is.
    as_written: PathBuf,
}

impl ChangedFile {
    /// The entry as it was given.
    pub(crate) fn as_given(&self) -> &Path {
        &self.as_given
    }

    /// The warning for an entry that names one existing file from the
    /// working directory and another from the repository root, or `None`
    /// when at most one of the files it may name exists.
    fn ambiguity_warning(&self) -> Option<String> {
        let [from_working_dir, from_repository_root] = self.names.as_slice() else {
            return None;
        };
        let (from_working_dir, from_repository_root) = (
            &from_working_dir.comparable,
            &from_repository_root.comparable,
        );
        (from_working_dir.is_file() && from_repository_root.is_file()).then(|| {
            format!(
                "Warning: changed file '{}' names two files: '{}' from the working directory \
                 and '{}' from the repository root. Each of them that is a loaded migration \
                 was linted. To name one, write its absolute path, or start the path with \
                 './' for the file under the working directory.",
                on_one_line(&self.as_given),
                on_one_line(from_working_dir),
                on_one_line(from_repository_root),
            )
        })
    }
}

/// The changed files of a run, each resolved to the file or files it names.
///
/// A relative entry of the command line is taken from the working directory
/// and, when a repository root is known, from that root too; one that starts
/// with `./` or `../` only from the working directory. A pull request's
/// entry is taken from the repository root alone and names no file when no
/// root is known: its path starts at the root, so it cannot be placed. An
/// absolute entry names itself.
#[derive(Debug, Clone)]
pub struct ChangedFiles {
    entries: Vec<ChangedFile>,
    entries_by_named_file: HashMap<PathBuf, Vec<usize>>,
    listed_by: ListedBy,
}

impl ChangedFiles {
    /// The entries of `--changed-files` and `--changed-files-from`.
    pub fn given_on_the_command_line(entries: &[PathBuf], directories: &RunDirectories) -> Self {
        Self::resolved(entries, ListedBy::CommandLine, directories)
    }

    /// The files of a pull request, as GitHub names them. Only
    /// `github-review` has such a list.
    pub fn of_pull_request(entries: &[PathBuf], directories: &RunDirectories) -> Self {
        Self::resolved(entries, ListedBy::PullRequest, directories)
    }

    fn resolved(entries: &[PathBuf], listed_by: ListedBy, directories: &RunDirectories) -> Self {
        let working_dir = || TakenFrom::WorkingDir(directories.working_dir().to_path_buf());
        let repository_root = |root: &Path| TakenFrom::RepositoryRoot(root.to_path_buf());
        let entries: Vec<ChangedFile> = entries
            .iter()
            .map(|entry| {
                let taken_from = if entry.is_absolute() {
                    vec![]
                } else {
                    match (listed_by, directories.repository_root()) {
                        (ListedBy::PullRequest, Some(root)) => vec![repository_root(root)],
                        (ListedBy::PullRequest, None) => vec![],
                        (ListedBy::CommandLine, Some(root))
                            if starts_at_the_working_dir(entry)
                                || root == directories.working_dir() =>
                        {
                            vec![working_dir()]
                        }
                        (ListedBy::CommandLine, Some(root)) => {
                            vec![working_dir(), repository_root(root)]
                        }
                        (ListedBy::CommandLine, None) => vec![working_dir()],
                    }
                };
                let bases: Vec<&Path> = if entry.is_absolute() {
                    vec![Path::new("/")]
                } else {
                    taken_from.iter().map(TakenFrom::directory).collect()
                };
                let mut names: Vec<NamedFile> = Vec::with_capacity(bases.len());
                for base in bases {
                    let comparable = comparable_file(entry, base);
                    if names.iter().all(|name| name.comparable != comparable) {
                        names.push(NamedFile {
                            comparable,
                            as_written: lexically_normalized(&base.join(entry)),
                        });
                    }
                }
                ChangedFile {
                    as_given: entry.clone(),
                    names,
                    taken_from,
                }
            })
            .collect();

        let mut entries_by_named_file: HashMap<PathBuf, Vec<usize>> = HashMap::new();
        for (index, entry) in entries.iter().enumerate() {
            for name in &entry.names {
                entries_by_named_file
                    .entry(name.comparable.clone())
                    .or_default()
                    .push(index);
            }
        }

        Self {
            entries,
            entries_by_named_file,
            listed_by,
        }
    }

    /// A record of which entries name a migration file, to fill while the
    /// migration files of a run are looked up. `directories` are those the
    /// list was resolved with.
    pub(crate) fn matches<'a>(&'a self, directories: &'a RunDirectories) -> ChangedFileMatches<'a> {
        ChangedFileMatches {
            changed_files: self,
            working_dir: directories.working_dir(),
            is_matched: vec![false; self.entries.len()],
        }
    }

    /// What to warn about for `entry`, which matched no migration and is
    /// none that [`unmatched_changed_file`] warns about: no file exists
    /// where the entry may name one, and its path and the path of one of
    /// `migration_files`, taken from the working directory, end alike (one
    /// is the end of the other, or they are equal).
    ///
    /// Such an entry most likely means that migration from another
    /// directory than the linter takes it from: a list relative to a
    /// directory the linter does not know, a repository root found in the
    /// wrong place, a path from another machine, a misspelt directory, a
    /// bare file name. A file of another service exists, so the list of a
    /// monorepo gets no warning for it. A file the change deleted does not
    /// exist either, and gets the warning when a loaded migration has its
    /// name and the end of its path.
    pub(crate) fn entry_that_ends_like_a_migration<'a>(
        &self,
        entry: &ChangedFile,
        migration_files: impl IntoIterator<Item = &'a PathBuf>,
        directories: &RunDirectories,
    ) -> Option<UnmatchedChangedFile> {
        if entry.names.iter().any(|name| name.comparable.exists()) {
            return None;
        }
        let entry_path = lexically_normalized(&entry.as_given);
        let migration = migration_files
            .into_iter()
            .filter(|migration_file| migration_file.file_name() == entry_path.file_name())
            .map(|migration_file| {
                report_path(migration_file, Some(directories.working_dir()), None)
            })
            .find(|migration| {
                entry_path.ends_with(migration) || migration.ends_with(&entry_path)
            })?;

        let no_file_is_there = match entry.taken_from.as_slice() {
            [] if self.listed_by == ListedBy::PullRequest && entry.as_given.is_relative() => {
                "No repository root is known to take that path from.".to_string()
            }
            [] => "No file is at that path.".to_string(),
            [only] => format!("No file is at that path from {}.", only.described()),
            [first, second, ..] => format!(
                "No file is at that path from {} or {}.",
                first.described(),
                second.described()
            ),
        };
        let migration_as_written = on_one_line(&migration);
        let what_to_do = match self.listed_by {
            ListedBy::CommandLine if migration.is_relative() => format!(
                "If you meant it, write '{migration_as_written}' or its absolute path. A \
                 deleted file needs no linting."
            ),
            ListedBy::CommandLine => format!(
                "If you meant it, write '{migration_as_written}'. A deleted file needs no \
                 linting."
            ),
            ListedBy::PullRequest => "If that is the file, the linter did not find the pull \
                                      request's files on disk. Run github-review in a checkout \
                                      of the pull request."
                .to_string(),
        };
        Some(UnmatchedChangedFile::new(&entry.as_given, |entry| {
            format!(
                "changed file '{entry}' matches no migration, so it was not linted. \
                 {no_file_is_there} The migration '{migration_as_written}' ends the same \
                 way. {what_to_do}"
            )
        }))
    }
}

impl TakenFrom {
    fn directory(&self) -> &Path {
        match self {
            Self::WorkingDir(directory) | Self::RepositoryRoot(directory) => directory,
        }
    }

    fn described(&self) -> String {
        match self {
            Self::WorkingDir(directory) => {
                format!("the working directory '{}'", on_one_line(directory))
            }
            Self::RepositoryRoot(directory) => {
                format!("the repository root '{}'", on_one_line(directory))
            }
        }
    }
}

#[cfg(test)]
impl ChangedFile {
    /// `entry` as a pull request names a file of the repository at `root`.
    pub(crate) fn of_a_pull_request_in(root: &Path, entry: &Path) -> Self {
        let directories = RunDirectories::new(root, Some(root));
        ChangedFiles::of_pull_request(&[entry.to_path_buf()], &directories)
            .entries
            .remove(0)
    }
}

#[cfg(test)]
impl ChangedFiles {
    /// `entries` as given on the command line of a run in `/checkout/service`,
    /// a directory of the repository at `/checkout`. Neither directory
    /// exists, so every path is compared as it is written.
    pub(crate) fn given_in_the_service_directory_of_a_checkout(entries: &[&str]) -> Self {
        let entries: Vec<PathBuf> = entries.iter().map(PathBuf::from).collect();
        Self::given_on_the_command_line(
            &entries,
            &RunDirectories::of_the_service_directory_of_a_checkout(),
        )
    }
}

/// Whether a relative `entry` says that it starts at the working directory,
/// with `./` or `../`. The paths of a pull request and of
/// `git diff --name-only` never do.
fn starts_at_the_working_dir(entry: &Path) -> bool {
    matches!(
        entry.components().next(),
        Some(Component::CurDir | Component::ParentDir)
    )
}

/// Which entries of a [`ChangedFiles`] list named a migration file so far.
#[derive(Debug)]
pub(crate) struct ChangedFileMatches<'a> {
    changed_files: &'a ChangedFiles,
    working_dir: &'a Path,
    is_matched: Vec<bool>,
}

impl<'a> ChangedFileMatches<'a> {
    /// Whether an entry names `migration_file`, a file a migration unit was
    /// loaded from, as the loader gives it (relative to the working
    /// directory, or absolute). Records every entry that does.
    pub(crate) fn record_entries_naming(&mut self, migration_file: &Path) -> bool {
        let file = comparable_file(migration_file, self.working_dir);
        let Some(entries) = self.changed_files.entries_by_named_file.get(&file) else {
            return false;
        };
        for &entry in entries {
            self.is_matched[entry] = true;
        }
        true
    }

    /// The entries that named no migration file, in the order of the list.
    /// Of several entries that name the same file only the first is
    /// returned, so `x.sql` and `./x.sql` get one warning.
    pub(crate) fn unmatched_entries(&self) -> Vec<&'a ChangedFile> {
        let mut seen: HashSet<&Path> = HashSet::new();
        let mut unmatched = Vec::new();
        for (entry, _) in self
            .entries_and_whether_matched()
            .filter(|(_, is_matched)| !is_matched)
        {
            let names = || entry.names.iter().map(|name| name.comparable.as_path());
            let is_new = !names().any(|name| seen.contains(name));
            seen.extend(names());
            if is_new {
                unmatched.push(entry);
            }
        }
        unmatched
    }

    /// One warning for each entry that named a migration file and names two
    /// existing files, in the order of the list.
    pub(crate) fn ambiguity_warnings(&self) -> Vec<String> {
        self.entries_and_whether_matched()
            .filter(|(_, is_matched)| *is_matched)
            .filter_map(|(entry, _)| entry.ambiguity_warning())
            .collect()
    }

    fn entries_and_whether_matched(&self) -> impl Iterator<Item = (&'a ChangedFile, bool)> + '_ {
        self.changed_files
            .entries
            .iter()
            .zip(self.is_matched.iter().copied())
    }
}

/// A changed file that matched no migration unit and plausibly is a
/// migration: what `unmatched_changed_file` found to warn about.
///
/// Only `github-review` reads the file and the bare message, for its
/// annotations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnmatchedChangedFile {
    file: PathBuf,
    message: String,
}

impl UnmatchedChangedFile {
    fn new(file: &Path, message: impl FnOnce(&str) -> String) -> Self {
        Self {
            file: file.to_path_buf(),
            message: message(&on_one_line(file)),
        }
    }

    /// The changed-files entry, as it was given.
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// Why the file was not linted and what to do about it, on one line
    /// whatever the file is named.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The line printed on stderr.
    pub fn stderr_warning(&self) -> String {
        format!("Warning: {}", self.message)
    }
}

/// `file` with each control character written as its escape sequence (a line
/// break as `\n`). A file name may hold a line break, and the name of a pull
/// request's file is chosen by its author: printed as it is, what follows the
/// break would start a line of the log, where a GitHub Actions runner reads
/// `::command::` as a workflow command.
fn on_one_line(file: &Path) -> String {
    crate::neutralise::on_one_line(&file.display().to_string())
}

/// What to warn about for `entry`, a changed file that matched no migration
/// unit, or `None` when it is not plausibly a migration.
///
/// With a plain SQL strategy the entry is warned about when a file it may
/// name lies inside a `migrations.paths` directory, at any depth, and the
/// loader reads such a name: `.sql`, and not a down migration. With goose a
/// name ending in `.down.sql` is warned about too, as goose has no such
/// files.
///
/// With Liquibase it is warned about when it lies in the directory tree of a
/// `migrations.paths` changelog or, when `liquibase_search_paths` are
/// configured, in one of them (a changelog may include files from anywhere in
/// its resource roots), has a changelog extension and opens a changeset
/// ([`opens_a_changeset`]). A changelog that only includes other files
/// (usually the master changelog) is therefore left alone, and so is a file
/// that does not exist: nothing tells a deleted `package.json` beside a master
/// changelog at the repository root from a changelog. A file with another
/// extension is never opened.
pub(crate) fn unmatched_changed_file(
    entry: &ChangedFile,
    migrations: &MigrationsConfig,
    liquibase_search_paths: &[PathBuf],
    files: &ProjectFiles,
) -> Option<UnmatchedChangedFile> {
    let liquibase = migrations.strategy == "liquibase";
    let under_search_paths = liquibase && !liquibase_search_paths.is_empty();
    let scopes = if under_search_paths {
        liquibase_search_paths
    } else {
        &migrations.paths
    };
    let file = scopes.iter().find_map(|path| {
        let path = std::fs::canonicalize(path).ok()?;
        let dir = if liquibase && !under_search_paths {
            path.parent()?
        } else {
            path.as_path()
        };
        entry
            .names
            .iter()
            .find_map(|name| file_inside(dir, &name.as_written))
    })?;
    let entry = entry.as_given();

    if migrations.strategy == "goose" {
        return is_sql_file(entry).then(|| {
            UnmatchedChangedFile::new(entry, |entry| {
                format!(
                    "changed file '{entry}' is under migrations.paths but is not a loaded goose \
                     migration, so it was not linted. goose reads the .sql files directly in \
                     its directory whose names start with a version number and an underscore, \
                     like 00012_add_orders.sql. A deleted file needs no linting."
                )
            })
        });
    }
    if !liquibase {
        return is_forward_migration_file(entry).then(|| {
            UnmatchedChangedFile::new(entry, |entry| {
                format!(
                    "changed file '{entry}' is under migrations.paths but is not a loaded \
                     migration, so it was not linted. Check the spelling and letter case of \
                     its path; only .sql files directly in a migrations.paths directory are \
                     loaded. A deleted file needs no linting."
                )
            })
        });
    }

    let has_changelog_extension = entry.extension().is_some_and(|extension| {
        LIQUIBASE_CHANGELOG_EXTENSIONS
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    });
    (has_changelog_extension && opens_a_changeset(&file, files)).then(|| {
        let scope = if under_search_paths {
            "liquibase.search_paths"
        } else {
            "the changelog directory"
        };
        UnmatchedChangedFile::new(entry, |entry| {
            format!(
                "changed file '{entry}' is under {scope} but no changeset was loaded from \
                 it, so it was not linted. Either no changelog includes it, or none of its \
                 changesets has SQL for PostgreSQL."
            )
        })
    })
}

/// Whether one of [`CHANGESET_MARKERS`] is in the first
/// [`CHANGESET_SEARCH_BYTES`] of `file`. Only a file that `files` allows is
/// opened: a regular file of the project, a symlink to one included. A
/// directory, FIFO or device, a link to a file outside the project and a
/// file that cannot be read open no changeset.
fn opens_a_changeset(file: &Path, files: &ProjectFiles) -> bool {
    files
        .read_start(file, CHANGESET_SEARCH_BYTES)
        .is_ok_and(|start| {
            let start = String::from_utf8_lossy(&start).to_lowercase();
            CHANGESET_MARKERS
                .iter()
                .any(|marker| start.contains(marker))
        })
}

/// Where `file`, an absolute path without `.` and `..` components, is inside
/// `dir`, an absolute canonical directory, or `None` when it is not inside
/// it. `file` need not exist: its directories are resolved, so one that is
/// reached through a symbolic link is found, and a misspelled directory is
/// another directory.
fn file_inside(dir: &Path, file: &Path) -> Option<PathBuf> {
    file.ancestors().skip(1).find_map(|ancestor| {
        let is_dir = std::fs::canonicalize(ancestor).is_ok_and(|canonical| canonical == dir);
        let below_dir = file.strip_prefix(ancestor).ok()?;
        is_dir.then(|| dir.join(below_dir))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    struct Listed {
        changed_files: ChangedFiles,
        directories: RunDirectories,
    }

    fn command_line_entries(
        entries: &[&str],
        working_dir: &str,
        repository_root: Option<&str>,
    ) -> Listed {
        let entries: Vec<PathBuf> = entries.iter().map(PathBuf::from).collect();
        let directories =
            RunDirectories::new(Path::new(working_dir), repository_root.map(Path::new));
        Listed {
            changed_files: ChangedFiles::given_on_the_command_line(&entries, &directories),
            directories,
        }
    }

    fn pull_request_entries(
        entries: &[&str],
        working_dir: &str,
        repository_root: Option<&str>,
    ) -> Listed {
        let entries: Vec<PathBuf> = entries.iter().map(PathBuf::from).collect();
        let directories =
            RunDirectories::new(Path::new(working_dir), repository_root.map(Path::new));
        Listed {
            changed_files: ChangedFiles::of_pull_request(&entries, &directories),
            directories,
        }
    }

    impl Listed {
        fn names_the_migration(&self, migration_file: &str) -> bool {
            self.changed_files
                .matches(&self.directories)
                .record_entries_naming(Path::new(migration_file))
        }

        fn warning_that_the_first_entry_ends_like_a_migration(&self) -> Option<String> {
            let entry = self.changed_files.entries.first().expect("one entry");
            self.changed_files
                .entry_that_ends_like_a_migration(entry, &migration_files(), &self.directories)
                .map(|unmatched| unmatched.message().to_string())
        }
    }

    fn migration_files() -> Vec<PathBuf> {
        vec![
            PathBuf::from("./db/migrations/V001__orders.sql"),
            PathBuf::from("./db/migrations/V002__index.sql"),
        ]
    }

    const MIGRATION_OF_SERVICE_A: &str = "db/migrations/V002__index.sql";

    #[rstest]
    #[case::from_the_working_directory("db/migrations/V002__index.sql")]
    #[case::from_the_repository_root("services/a/db/migrations/V002__index.sql")]
    #[case::absolute("/repo/services/a/db/migrations/V002__index.sql")]
    #[case::dot_slash("./db/migrations/V002__index.sql")]
    #[case::through_the_parent_directory("../a/db/migrations/V002__index.sql")]
    #[case::dot_and_parent_directory_components_inside(
        "services/./a/db/../db/migrations/V002__index.sql"
    )]
    fn a_command_line_entry_names_the_migration_of_the_service_the_run_is_in(#[case] entry: &str) {
        let listed = command_line_entries(&[entry], "/repo/services/a", Some("/repo"));

        assert!(listed.names_the_migration(MIGRATION_OF_SERVICE_A));
        assert!(listed.names_the_migration("./db/migrations/V002__index.sql"));
        assert!(listed.names_the_migration("/repo/services/a/db/migrations/V002__index.sql"));
    }

    #[rstest]
    #[case::sibling_service_from_the_repository_root("services/b/db/migrations/V002__index.sql")]
    #[case::sibling_service_through_the_parent_directory("../b/db/migrations/V002__index.sql")]
    #[case::sibling_service_absolute("/repo/services/b/db/migrations/V002__index.sql")]
    #[case::nested_service("nested/db/migrations/V002__index.sql")]
    #[case::service_the_run_is_nested_in("services/db/migrations/V002__index.sql")]
    #[case::the_end_of_the_migrations_path("migrations/V002__index.sql")]
    #[case::bare_file_name("V002__index.sql")]
    #[case::another_letter_case("db/migrations/v002__INDEX.sql")]
    #[case::another_letter_case_of_a_directory("DB/migrations/V002__index.sql")]
    #[case::from_the_repository_root_behind_a_dot_slash(
        "./services/a/db/migrations/V002__index.sql"
    )]
    #[case::outside_the_repository("../../../elsewhere/db/migrations/V002__index.sql")]
    #[case::from_a_directory_above_the_repository_root(
        "repo/services/a/db/migrations/V002__index.sql"
    )]
    fn a_command_line_entry_for_another_file_does_not_name_the_migration(#[case] entry: &str) {
        let listed = command_line_entries(&[entry], "/repo/services/a", Some("/repo"));

        assert!(!listed.names_the_migration(MIGRATION_OF_SERVICE_A));
    }

    #[test]
    fn without_a_repository_root_a_command_line_entry_is_taken_from_the_working_directory_alone() {
        let listed = command_line_entries(
            &["services/a/db/migrations/V002__index.sql"],
            "/repo/services/a",
            None,
        );

        assert!(!listed.names_the_migration(MIGRATION_OF_SERVICE_A));
        assert!(listed.names_the_migration("services/a/db/migrations/V002__index.sql"));
    }

    #[rstest]
    #[case::the_services_own_file("services/a/db/migrations/V002__index.sql", true)]
    #[case::a_sibling_services_file("services/b/db/migrations/V002__index.sql", false)]
    #[case::a_file_of_the_root_with_the_migrations_path_from_the_working_directory(
        "db/migrations/V002__index.sql",
        false
    )]
    fn a_pull_request_entry_is_taken_from_the_repository_root_alone(
        #[case] entry: &str,
        #[case] names_it: bool,
    ) {
        let listed = pull_request_entries(&[entry], "/repo/services/a", Some("/repo"));

        assert_eq!(listed.names_the_migration(MIGRATION_OF_SERVICE_A), names_it);
    }

    #[test]
    fn without_a_repository_root_a_pull_request_entry_names_no_file() {
        let listed = pull_request_entries(&[MIGRATION_OF_SERVICE_A], "/repo", None);

        assert!(!listed.names_the_migration(MIGRATION_OF_SERVICE_A));
    }

    #[test]
    fn entries_that_named_no_migration_are_listed_once_per_file_in_the_order_given() {
        let listed = command_line_entries(
            &[
                "README.md",
                "db/migrations/V002__index.sql",
                "./README.md",
                "/repo/services/a/README.md",
                "docs/guide.md",
            ],
            "/repo/services/a",
            Some("/repo"),
        );
        let mut matches = listed.changed_files.matches(&listed.directories);
        matches.record_entries_naming(Path::new(MIGRATION_OF_SERVICE_A));

        let unmatched: Vec<&Path> = matches
            .unmatched_entries()
            .into_iter()
            .map(ChangedFile::as_given)
            .collect();

        assert_eq!(
            unmatched,
            [Path::new("README.md"), Path::new("docs/guide.md")]
        );
    }

    const WRITE_THE_PATH_FROM_THE_WORKING_DIRECTORY: &str = "The migration 'db/migrations/V002__index.sql' ends the same way. If you meant it, write \
         'db/migrations/V002__index.sql' or its absolute path. A deleted file needs no linting.";

    #[rstest]
    #[case::from_the_root_of_a_repository_whose_root_is_not_known(
        "services/a/db/migrations/V002__index.sql",
        None,
        "No file is at that path from the working directory '/repo/services/a'."
    )]
    #[case::from_the_root_behind_a_dot_slash(
        "./services/a/db/migrations/V002__index.sql",
        Some("/repo"),
        "No file is at that path from the working directory '/repo/services/a'."
    )]
    #[case::with_a_misspelt_directory(
        "services/A/db/migrations/V002__index.sql",
        Some("/repo"),
        "No file is at that path from the working directory '/repo/services/a' or the \
         repository root '/repo'."
    )]
    #[case::from_a_root_found_too_high(
        "services/a/db/migrations/V002__index.sql",
        Some("/"),
        "No file is at that path from the working directory '/repo/services/a' or the \
         repository root '/'."
    )]
    #[case::absolute_on_another_machine(
        "/builds/ci/repo/services/a/db/migrations/V002__index.sql",
        Some("/repo"),
        "No file is at that path."
    )]
    #[case::a_bare_file_name(
        "V002__index.sql",
        Some("/repo"),
        "No file is at that path from the working directory '/repo/services/a' or the \
         repository root '/repo'."
    )]
    #[case::cut_short_of_the_migrations_path(
        "migrations/V002__index.sql",
        None,
        "No file is at that path from the working directory '/repo/services/a'."
    )]
    fn a_command_line_entry_where_no_file_is_and_that_ends_like_a_migration_is_told_what_to_write(
        #[case] entry: &str,
        #[case] repository_root: Option<&str>,
        #[case] where_no_file_is: &str,
    ) {
        let listed = command_line_entries(&[entry], "/repo/services/a", repository_root);

        assert_eq!(
            listed.warning_that_the_first_entry_ends_like_a_migration(),
            Some(format!(
                "changed file '{entry}' matches no migration, so it was not linted. \
                 {where_no_file_is} {WRITE_THE_PATH_FROM_THE_WORKING_DIRECTORY}"
            ))
        );
    }

    const RUN_IN_A_CHECKOUT: &str = "The migration 'db/migrations/V002__index.sql' ends the same way. If that is the file, the \
         linter did not find the pull request's files on disk. Run github-review in a checkout \
         of the pull request.";

    #[rstest]
    #[case::longer_without_a_root(
        "services/a/db/migrations/V002__index.sql",
        None,
        "No repository root is known to take that path from."
    )]
    #[case::shorter_without_a_root(
        "migrations/V002__index.sql",
        None,
        "No repository root is known to take that path from."
    )]
    #[case::equal_without_a_root(
        "db/migrations/V002__index.sql",
        None,
        "No repository root is known to take that path from."
    )]
    #[case::equal_with_a_root_above(
        "db/migrations/V002__index.sql",
        Some("/repo"),
        "No file is at that path from the repository root '/repo'."
    )]
    #[case::longer_with_a_root_that_is_too_low(
        "services/a/db/migrations/V002__index.sql",
        Some("/repo/services/a"),
        "No file is at that path from the repository root '/repo/services/a'."
    )]
    fn a_pull_request_entry_where_no_file_is_and_that_ends_like_a_migration_is_told_to_run_in_a_checkout(
        #[case] entry: &str,
        #[case] repository_root: Option<&str>,
        #[case] no_file_is_there: &str,
    ) {
        let listed = pull_request_entries(&[entry], "/repo/services/a", repository_root);

        assert_eq!(
            listed.warning_that_the_first_entry_ends_like_a_migration(),
            Some(format!(
                "changed file '{entry}' matches no migration, so it was not linted. \
                 {no_file_is_there} {RUN_IN_A_CHECKOUT}"
            ))
        );
    }

    fn warning_for(listed: &Listed, migration_file: &str) -> Option<String> {
        let entry = listed.changed_files.entries.first().expect("one entry");
        listed
            .changed_files
            .entry_that_ends_like_a_migration(
                entry,
                &[PathBuf::from(migration_file)],
                &listed.directories,
            )
            .map(|unmatched| unmatched.message().to_string())
    }

    #[test]
    fn the_warning_names_a_migration_given_by_its_absolute_path_by_its_path_from_the_working_directory()
     {
        let listed = command_line_entries(&["V002__index.sql"], "/repo/services/a", None);

        assert_eq!(
            warning_for(&listed, "/repo/services/a/db/migrations/V002__index.sql"),
            Some(format!(
                "changed file 'V002__index.sql' matches no migration, so it was not linted. \
                 No file is at that path from the working directory '/repo/services/a'. \
                 {WRITE_THE_PATH_FROM_THE_WORKING_DIRECTORY}"
            ))
        );
    }

    #[test]
    fn the_warning_names_a_migration_outside_the_working_directory_by_its_absolute_path() {
        let listed =
            command_line_entries(&["migrations/V002__index.sql"], "/repo/services/a", None);

        assert_eq!(
            warning_for(&listed, "/shared/db/migrations/V002__index.sql"),
            Some(
                "changed file 'migrations/V002__index.sql' matches no migration, so it was not \
                 linted. No file is at that path from the working directory \
                 '/repo/services/a'. The migration '/shared/db/migrations/V002__index.sql' \
                 ends the same way. If you meant it, write \
                 '/shared/db/migrations/V002__index.sql'. A deleted file needs no linting."
                    .to_string()
            )
        );
    }

    #[rstest]
    #[case::another_file_name("services/a/db/migrations/V009__other.sql")]
    #[case::the_same_name_in_other_directories("db/seeds/V002__index.sql")]
    #[case::a_longer_path_with_other_directories("services/a/db/seeds/V002__index.sql")]
    fn an_entry_where_no_file_is_and_that_ends_like_no_migration_gets_no_warning(
        #[case] entry: &str,
    ) {
        let listed = command_line_entries(&[entry], "/repo/services/a", Some("/repo"));

        assert_eq!(
            listed.warning_that_the_first_entry_ends_like_a_migration(),
            None
        );
    }

    #[rstest]
    #[case::from_the_repository_root("services/b/db/migrations/V002__index.sql")]
    #[case::through_the_parent_directory("../b/db/migrations/V002__index.sql")]
    fn an_entry_for_a_sibling_services_file_that_exists_gets_no_warning(#[case] entry: &str) {
        let repo = Repo::with_files(&[
            ("services/a/db/migrations/V002__index.sql", ""),
            ("services/b/db/migrations/V002__index.sql", ""),
        ]);
        let directories =
            RunDirectories::new(&repo.root.path().join("services/a"), Some(repo.root.path()));
        let changed_files =
            ChangedFiles::given_on_the_command_line(&[PathBuf::from(entry)], &directories);

        let warning = changed_files.entry_that_ends_like_a_migration(
            &changed_files.entries[0],
            &migration_files(),
            &directories,
        );

        assert_eq!(warning, None);
    }

    #[test]
    fn a_pull_request_entry_for_a_sibling_services_file_that_exists_gets_no_warning() {
        let repo = Repo::with_files(&[
            ("services/a/db/migrations/V002__index.sql", ""),
            ("services/b/db/migrations/V002__index.sql", ""),
        ]);
        let directories =
            RunDirectories::new(&repo.root.path().join("services/a"), Some(repo.root.path()));
        let changed_files = ChangedFiles::of_pull_request(
            &[PathBuf::from("services/b/db/migrations/V002__index.sql")],
            &directories,
        );

        let warning = changed_files.entry_that_ends_like_a_migration(
            &changed_files.entries[0],
            &migration_files(),
            &directories,
        );

        assert_eq!(warning, None);
    }

    #[cfg(unix)]
    #[test]
    fn an_entry_that_names_an_existing_file_from_each_directory_is_ambiguous_and_one_that_says_which_is_not()
     {
        let repo = Repo::with_files(&[
            ("db/migrations/V002__index.sql", ""),
            ("services/a/db/migrations/V002__index.sql", ""),
            ("services/a/db/migrations/V003__only_here.sql", ""),
        ]);
        let directories =
            RunDirectories::new(&repo.root.path().join("services/a"), Some(repo.root.path()));
        let entries: Vec<PathBuf> = [
            "db/migrations/V002__index.sql",
            "./db/migrations/V002__index.sql",
            "db/migrations/V003__only_here.sql",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        let changed_files = ChangedFiles::given_on_the_command_line(&entries, &directories);
        let mut matches = changed_files.matches(&directories);
        matches.record_entries_naming(Path::new("db/migrations/V002__index.sql"));
        matches.record_entries_naming(Path::new("db/migrations/V003__only_here.sql"));

        let warnings = matches.ambiguity_warnings();

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with(
                "Warning: changed file 'db/migrations/V002__index.sql' names two files: "
            ),
            "{warnings:?}"
        );
    }

    struct Repo {
        root: tempfile::TempDir,
    }

    fn files_under(root: &Path) -> ProjectFiles {
        ProjectFiles::from_working_dir(None, &[root.to_path_buf()]).expect("roots")
    }

    impl Repo {
        fn with_files(files: &[(&str, &str)]) -> Self {
            let root = tempfile::tempdir().expect("tempdir");
            for (file, content) in files {
                let path = root.path().join(file);
                std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
                std::fs::write(path, content).expect("write");
            }
            Self { root }
        }

        fn sql() -> Self {
            Self::with_files(&[
                ("services/a/db/migrations/V001__orders.sql", ""),
                ("services/a/db/migrations/V001__orders.down.sql", ""),
                ("services/a/db/migrations/README.md", ""),
                ("services/a/db/migrations/seeds/countries.sql", ""),
                ("services/a/src/report.sql", ""),
                ("services/b/db/migrations/V001__orders.sql", ""),
            ])
        }

        fn liquibase() -> Self {
            Self::with_files(&[
                (
                    "db/changelog/master.xml",
                    "<databaseChangeLog><include file=\"changesets/001.xml\"/></databaseChangeLog>",
                ),
                (
                    "db/changelog/changesets/001.xml",
                    "<databaseChangeLog><changeSet id=\"1\" author=\"a\"/></databaseChangeLog>",
                ),
                (
                    "db/changelog/changesets/002.yaml",
                    "databaseChangeLog:\n  - changeSet:\n      id: 2\n",
                ),
                (
                    "db/changelog/changesets/003.sql",
                    "--changeset a:3\nSELECT 1;\n",
                ),
                ("db/changelog/sql/view.sql", "CREATE VIEW v AS SELECT 1;\n"),
                ("db/changelog/notes.md", "changeSet: notes\n"),
                ("db/queries/report.sql", "--changeset a:4\n"),
            ])
        }

        fn warning(&self, strategy: &str, path: &str, entry: &Path) -> Option<String> {
            let mut migrations = crate::Config::default().migrations;
            migrations.strategy = strategy.to_string();
            migrations.paths = vec![self.root.path().join(path)];
            unmatched_changed_file(
                &ChangedFile::of_a_pull_request_in(self.root.path(), entry),
                &migrations,
                &[],
                &files_under(self.root.path()),
            )
            .map(|unmatched| unmatched.stderr_warning())
        }

        fn sql_warning(&self, entry: &str) -> Option<String> {
            self.warning(
                "filename_lexicographic",
                "services/a/db/migrations",
                Path::new(entry),
            )
        }

        fn liquibase_warning(&self, entry: &str) -> Option<String> {
            self.warning("liquibase", "db/changelog/master.xml", Path::new(entry))
        }
    }

    fn spring_boot_layout_warning(search_paths: &[&str], entry: &str) -> Option<String> {
        let repo = Repo::with_files(&[
            (
                "src/main/resources/db/changelog/master.yaml",
                "databaseChangeLog:\n  - includeAll:\n      path: db/migration/\n",
            ),
            (
                "src/main/resources/db/migration/001.sql",
                "--changeset a:1\nSELECT 1;\n",
            ),
            ("src/test/resources/db/fixture.sql", "--changeset a:2\n"),
        ]);
        let mut migrations = crate::Config::default().migrations;
        migrations.strategy = "liquibase".to_string();
        migrations.paths = vec![
            repo.root
                .path()
                .join("src/main/resources/db/changelog/master.yaml"),
        ];
        let search_paths: Vec<PathBuf> = search_paths
            .iter()
            .map(|root| repo.root.path().join(root))
            .collect();
        unmatched_changed_file(
            &ChangedFile::of_a_pull_request_in(repo.root.path(), Path::new(entry)),
            &migrations,
            &search_paths,
            &files_under(repo.root.path()),
        )
        .map(|unmatched| unmatched.stderr_warning())
    }

    #[test]
    fn a_changelog_under_a_search_path_but_beside_the_masters_directory_is_warned_about() {
        let warning = spring_boot_layout_warning(
            &["src/main/resources"],
            "src/main/resources/db/migration/001.sql",
        )
        .expect("the file is under a search path");

        assert!(
            warning.contains("is under liquibase.search_paths but no changeset was loaded"),
            "{warning}"
        );
    }

    #[test]
    fn without_search_paths_a_changelog_beside_the_masters_directory_gets_no_warning() {
        assert_eq!(
            spring_boot_layout_warning(&[], "src/main/resources/db/migration/001.sql"),
            None
        );
    }

    #[test]
    fn a_changelog_outside_every_search_path_gets_no_warning() {
        assert_eq!(
            spring_boot_layout_warning(
                &["src/main/resources"],
                "src/test/resources/db/fixture.sql"
            ),
            None
        );
    }

    #[rstest]
    #[case::misspelled("services/a/db/migrations/V001__ordres.sql")]
    #[case::wrong_letter_case("services/a/db/migrations/v001__orders.sql")]
    #[case::in_a_subdirectory("services/a/db/migrations/seeds/countries.sql")]
    #[case::dot_slash("./services/a/db/migrations/V001__ordres.sql")]
    fn an_sql_file_under_the_migrations_path_is_warned_about(#[case] entry: &str) {
        let warning = Repo::sql().sql_warning(entry).expect("a warning");

        assert!(
            warning.starts_with(&format!(
                "Warning: changed file '{entry}' is under migrations.paths but is not a loaded \
                 migration, so it was not linted."
            )),
            "{warning}"
        );
    }

    #[test]
    fn an_absolute_entry_under_the_migrations_path_is_warned_about() {
        let repo = Repo::sql();
        let entry = repo
            .root
            .path()
            .join("services/a/db/migrations/V001__ordres.sql");

        let warning = repo.warning("filename_lexicographic", "services/a/db/migrations", &entry);

        assert!(warning.is_some());
    }

    #[rstest]
    #[case::down_migration("services/a/db/migrations/V001__orders.down.sql")]
    #[case::not_sql("services/a/db/migrations/README.md")]
    #[case::outside_the_migrations_path("services/a/src/report.sql")]
    #[case::another_services_migrations("services/b/db/migrations/V001__orders.sql")]
    #[case::leaves_the_migrations_path_through_a_parent_dir(
        "services/a/db/migrations/../../src/report.sql"
    )]
    #[case::bare_filename("V001__ordres.sql")]
    #[case::only_the_last_directory_in_common("migrations/V001__ordres.sql")]
    fn other_files_get_no_warning_with_a_plain_sql_strategy(#[case] entry: &str) {
        assert_eq!(Repo::sql().sql_warning(entry), None);
    }

    #[rstest]
    #[case::no_version("services/a/db/migrations/schema.sql")]
    #[case::version_zero("services/a/db/migrations/0_init.sql")]
    #[case::no_underscore_after_the_version("services/a/db/migrations/00002-orders.sql")]
    #[case::upper_case_extension("services/a/db/migrations/00002_orders.SQL")]
    #[case::named_like_a_golang_migrate_down("services/a/db/migrations/orders.down.sql")]
    #[case::in_a_subdirectory("services/a/db/migrations/seeds/00001_countries.sql")]
    fn an_sql_file_under_the_migrations_path_that_goose_does_not_load_is_warned_about(
        #[case] entry: &str,
    ) {
        let warning = Repo::sql()
            .warning("goose", "services/a/db/migrations", Path::new(entry))
            .expect("a warning");

        assert!(
            warning.starts_with(&format!(
                "Warning: changed file '{entry}' is under migrations.paths but is not a loaded \
                 goose migration, so it was not linted."
            )),
            "{warning}"
        );
    }

    #[test]
    fn a_file_that_is_no_sql_file_gets_no_warning_with_the_goose_strategy() {
        let warning = Repo::sql().warning(
            "goose",
            "services/a/db/migrations",
            Path::new("services/a/db/migrations/00003_backfill.go"),
        );

        assert_eq!(warning, None);
    }

    #[test]
    fn an_sql_migrations_path_that_is_a_file_gives_its_neighbours_no_warning() {
        let repo = Repo::sql();

        let warning = repo.warning(
            "filename_lexicographic",
            "services/a/db/migrations/V001__orders.sql",
            Path::new("services/a/db/migrations/V002__typo.sql"),
        );

        assert_eq!(warning, None);
    }

    #[rstest]
    #[case::xml("db/changelog/changesets/001.xml")]
    #[case::yaml("db/changelog/changesets/002.yaml")]
    #[case::formatted_sql("db/changelog/changesets/003.sql")]
    fn a_changelog_with_changesets_under_the_masters_directory_is_warned_about(
        #[case] entry: &str,
    ) {
        let warning = Repo::liquibase()
            .liquibase_warning(entry)
            .expect("a warning");

        assert_eq!(
            warning,
            format!(
                "Warning: changed file '{entry}' is under the changelog directory but no \
                 changeset was loaded from it, so it was not linted. Either no changelog \
                 includes it, or none of its changesets has SQL for PostgreSQL."
            )
        );
    }

    #[rstest]
    #[case::changelog_named_file("db/changelog/changesets/009.xml")]
    #[case::deleted_package_json("db/changelog/package.json")]
    #[case::deleted_workflow("db/changelog/.github/workflows/ci.yml")]
    fn a_file_that_does_not_exist_gets_no_warning_with_liquibase(#[case] entry: &str) {
        assert_eq!(Repo::liquibase().liquibase_warning(entry), None);
    }

    #[rstest]
    #[case::line_separator("V002__x\u{2028}.sql", "V002__x\\u{2028}.sql")]
    #[case::paragraph_separator("V002__x\u{2029}.sql", "V002__x\\u{2029}.sql")]
    #[case::next_line("V002__x\u{85}.sql", "V002__x\\u{85}.sql")]
    fn a_unicode_line_break_in_the_file_name_is_escaped_in_the_stderr_warning(
        #[case] name: &str,
        #[case] escaped_name: &str,
    ) {
        let warning = Repo::sql()
            .sql_warning(&format!("services/a/db/migrations/{name}"))
            .expect("a warning");

        assert!(
            warning.starts_with(&format!(
                "Warning: changed file 'services/a/db/migrations/{escaped_name}' is under \
                 migrations.paths"
            )),
            "{warning:?}"
        );
    }

    #[test]
    fn a_line_break_in_the_file_name_does_not_break_the_warning_into_lines() {
        let repo = Repo::sql();
        let entry = "services/a/db/migrations/V002__x\r\n::error::made up.sql";

        let unmatched = unmatched_changed_file(
            &ChangedFile::of_a_pull_request_in(repo.root.path(), Path::new(entry)),
            &{
                let mut migrations = crate::Config::default().migrations;
                migrations.paths = vec![repo.root.path().join("services/a/db/migrations")];
                migrations
            },
            &[],
            &files_under(repo.root.path()),
        )
        .expect("an .sql file under the migrations path");

        assert_eq!(unmatched.file(), Path::new(entry));
        assert!(
            unmatched.stderr_warning().starts_with(
                "Warning: changed file 'services/a/db/migrations/V002__x\\r\\n::error::made up.sql' \
                 is under migrations.paths"
            ),
            "{}",
            unmatched.stderr_warning()
        );
        assert_eq!(unmatched.stderr_warning().lines().count(), 1);
    }

    #[test]
    fn a_changeset_beyond_the_first_mebibyte_of_a_changelog_is_not_looked_for() {
        let repo = Repo::liquibase();
        let padding = " ".repeat(3 * 1024 * 1024);
        std::fs::write(
            repo.root.path().join("db/changelog/changesets/large.sql"),
            format!("{padding}--changeset a:5\n"),
        )
        .expect("write");

        let warning = repo.liquibase_warning("db/changelog/changesets/large.sql");

        assert_eq!(warning, None);
    }

    #[rstest]
    #[case::other_extension("db/changelog/x.txt")]
    #[case::changelog_extension("db/changelog/x.xml")]
    fn a_directory_named_like_a_file_gets_no_warning(#[case] entry: &str) {
        let repo = Repo::liquibase();
        std::fs::create_dir(repo.root.path().join(entry)).expect("mkdir");

        assert_eq!(repo.liquibase_warning(entry), None);
    }

    #[rstest]
    #[case::master_that_only_includes("db/changelog/master.xml")]
    #[case::sql_without_a_changeset("db/changelog/sql/view.sql")]
    #[case::not_a_changelog_extension("db/changelog/notes.md")]
    #[case::outside_the_masters_directory("db/queries/report.sql")]
    fn other_files_get_no_warning_with_liquibase(#[case] entry: &str) {
        assert_eq!(Repo::liquibase().liquibase_warning(entry), None);
    }
    #[cfg(unix)]
    #[rstest]
    #[case::project_is_the_repository("repo", None)]
    #[case::project_holds_the_linked_file(
        "",
        Some("under the changelog directory but no changeset was loaded from it")
    )]
    fn a_link_to_a_changelog_is_opened_only_when_the_changelog_is_in_the_project(
        #[case] project: &str,
        #[case] warning: Option<&str>,
    ) {
        let directory = tempfile::tempdir().expect("tempdir");
        let base = std::fs::canonicalize(directory.path()).expect("canonical tempdir");
        let changesets = base.join("repo/db/changelog/changesets");
        std::fs::create_dir_all(&changesets).expect("mkdir");
        std::fs::create_dir_all(base.join("outside")).expect("mkdir");
        std::fs::write(
            base.join("repo/db/changelog/master.xml"),
            "<databaseChangeLog/>",
        )
        .expect("write");
        std::fs::write(base.join("outside/other.sql"), "--changeset a:9\n").expect("write");
        std::os::unix::fs::symlink(
            base.join("outside/other.sql"),
            changesets.join("linked.sql"),
        )
        .expect("symlink");
        let mut migrations = crate::Config::default().migrations;
        migrations.strategy = "liquibase".to_string();
        migrations.paths = vec![base.join("repo/db/changelog/master.xml")];

        let unmatched = unmatched_changed_file(
            &ChangedFile::of_a_pull_request_in(&base, &changesets.join("linked.sql")),
            &migrations,
            &[],
            &ProjectFiles::new(&base.join(project), None, &[]).expect("roots"),
        )
        .map(|unmatched| unmatched.stderr_warning());

        match warning {
            None => assert_eq!(unmatched, None),
            Some(part) => assert!(
                unmatched.as_deref().is_some_and(|text| text.contains(part)),
                "{unmatched:?}"
            ),
        }
    }
}
