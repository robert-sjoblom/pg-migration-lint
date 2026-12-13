//! The warning for a changed-files entry that matched no migration, so that a
//! typo, the wrong letter case or a changelog nobody included does not end in
//! a run that lints nothing and looks clean.
//!
//! The list may hold every file of a pull request (`github-review` passes
//! them all), so only an entry that plausibly is a migration is warned
//! about: see [`unmatched_changed_file_warning`].

use std::io::Read;
use std::path::{Path, PathBuf};

use pg_migration_lint::config::MigrationsConfig;
use pg_migration_lint::input::sql::is_forward_migration_file;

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

/// The stderr warning for `entry`, a changed file that matched no migration
/// unit, or `None` when it is not plausibly a migration.
///
/// With a plain SQL strategy the entry is warned about when it lies inside a
/// `migrations.paths` directory, at any depth, and the loader reads such a
/// name: `.sql`, and not a down migration.
///
/// With Liquibase it is warned about when it lies in the directory tree of a
/// `migrations.paths` changelog or, when `liquibase_search_paths` are
/// configured, in one of them (a changelog may include files from anywhere in
/// its resource roots), has a changelog extension, and either does
/// not exist or opens a changeset ([`opens_a_changeset`]). A changelog that
/// only includes other files (usually the master changelog) is therefore
/// left alone. A file with another extension is never opened.
pub fn unmatched_changed_file_warning(
    entry: &Path,
    migrations: &MigrationsConfig,
    liquibase_search_paths: &[PathBuf],
) -> Option<String> {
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
        file_inside(dir, entry)
    })?;

    if !liquibase {
        return is_forward_migration_file(entry).then(|| {
            format!(
                "Warning: changed file '{}' is under migrations.paths but is not a loaded \
                 migration, so it was not linted. Check the spelling and letter case of its \
                 path; only .sql files directly in a migrations.paths directory are loaded. \
                 A deleted file needs no linting.",
                entry.display()
            )
        });
    }

    let has_changelog_extension = entry.extension().is_some_and(|extension| {
        LIQUIBASE_CHANGELOG_EXTENSIONS
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    });
    (has_changelog_extension && (!file.exists() || opens_a_changeset(&file))).then(|| {
        format!(
            "Warning: changed file '{}' is under {} but no changeset \
             was loaded from it, so it was not linted. Either no changelog includes it, or \
             its changesets are recorded under another path (logicalFilePath). \
             A deleted file needs no linting.",
            entry.display(),
            if under_search_paths {
                "liquibase.search_paths"
            } else {
                "the changelog directory"
            }
        )
    })
}

/// Whether one of [`CHANGESET_MARKERS`] is in the first
/// [`CHANGESET_SEARCH_BYTES`] of `file`. Only a regular file is opened, a
/// symlink to one included; a directory, FIFO or device, and a file that
/// cannot be read, opens no changeset.
fn opens_a_changeset(file: &Path) -> bool {
    if !std::fs::metadata(file).is_ok_and(|metadata| metadata.is_file()) {
        return false;
    }
    let mut start = Vec::new();
    let read = std::fs::File::open(file)
        .and_then(|opened| opened.take(CHANGESET_SEARCH_BYTES).read_to_end(&mut start));
    read.is_ok() && {
        let start = String::from_utf8_lossy(&start).to_lowercase();
        CHANGESET_MARKERS
            .iter()
            .any(|marker| start.contains(marker))
    }
}

/// Where `entry` is inside `dir`, an absolute canonical directory, or `None`
/// when it is not inside it. A relative entry is taken as relative to the
/// working directory or, as the paths of a pull request are, to a directory
/// above it; the second needs more than one directory component to match, as
/// changed-file matching does.
fn file_inside(dir: &Path, entry: &Path) -> Option<PathBuf> {
    let entry = crate::paths::lexically_normalized(entry);
    entry.ancestors().skip(1).find_map(|ancestor| {
        let is_dir = std::fs::canonicalize(Path::new(".").join(ancestor))
            .is_ok_and(|canonical| canonical == dir)
            || (ancestor.components().count() > 1 && dir.ends_with(ancestor));
        let below_dir = entry.strip_prefix(ancestor).ok()?;
        is_dir.then(|| dir.join(below_dir))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    struct Repo {
        root: tempfile::TempDir,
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
            let mut migrations = pg_migration_lint::Config::default().migrations;
            migrations.strategy = strategy.to_string();
            migrations.paths = vec![self.root.path().join(path)];
            unmatched_changed_file_warning(entry, &migrations, &[])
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
        let mut migrations = pg_migration_lint::Config::default().migrations;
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
        unmatched_changed_file_warning(&repo.root.path().join(entry), &migrations, &search_paths)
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
    #[case::missing_file("db/changelog/changesets/009.xml")]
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
                 includes it, or its changesets are recorded under another path \
                 (logicalFilePath). A deleted file needs no linting."
            )
        );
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
}
