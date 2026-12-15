//! The linter reads the committed golden files of the Java bridge tests, so
//! that the JSON the bridge prints and the JSON the linter reads are held
//! together by one file, in a test run that has no Java.
//!
//! `GoldenFileTest` in `bridge/src/test/java` fails when the bridge prints
//! something else than a golden file holds. These tests fail when the linter
//! does not read a golden file as the file has it. A key the linter reads
//! with a default (`xml_line`, `run_in_transaction`) parses without the key
//! too, so each entry's keys are checked by name and type as well, and what
//! the linter read is compared with the file value by value.

use std::path::{Path, PathBuf};

use pg_migration_lint::input::liquibase_bridge::{parse_bridge_json, resolve_source_paths};
use pg_migration_lint::input::{RawMigrationUnit, TransactionMode};
use serde_json::Value;

const GOLDEN_FILE_SUFFIX: &str = ".expected.json";

const WHICH_SIDE_TO_FIX: &str = "The golden files hold what the bridge prints: the Java \
     GoldenFileTest fails when they do not. If the bridge's output was changed on purpose, the \
     linter is the side to fix: make BridgeChangeset in src/input/liquibase_bridge.rs read what \
     the bridge prints now, then change this test to match. If a golden file was changed and \
     the bridge was not, the golden file is the side to fix: regenerate it as \"Tests and \
     golden files\" in bridge/README.md says. If neither the bridge nor a golden file was \
     changed, a change of the linter broke how it reads the bridge's output: fix that change.";

#[derive(Clone, Copy, Debug)]
enum JsonType {
    String,
    UnsignedInteger,
    Boolean,
}

impl JsonType {
    fn is_the_type_of(self, value: &Value) -> bool {
        match self {
            JsonType::String => value.is_string(),
            JsonType::UnsignedInteger => value.is_u64(),
            JsonType::Boolean => value.is_boolean(),
        }
    }
}

const KEYS_THE_LINTER_READS: [(&str, JsonType); 5] = [
    ("changeset_id", JsonType::String),
    ("sql", JsonType::String),
    ("xml_file", JsonType::String),
    ("xml_line", JsonType::UnsignedInteger),
    ("run_in_transaction", JsonType::Boolean),
];

const KEYS_THE_LINTER_HAS_NO_USE_FOR: [&str; 1] = ["author"];

const KEYS_THE_LINTER_READS_THAT_NO_GOLDEN_FILE_HAS: [&str; 3] =
    ["search_path", "sql_file", "sql_file_search_path"];

struct GoldenFile {
    name: String,
    json: String,
}

impl GoldenFile {
    fn named(name: &str) -> Self {
        let path = golden_directory().join(format!("{name}{GOLDEN_FILE_SUFFIX}"));
        let json = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
        Self {
            name: name.to_string(),
            json,
        }
    }

    fn file_name(&self) -> String {
        format!("{}{GOLDEN_FILE_SUFFIX}", self.name)
    }

    fn entries(&self) -> Vec<serde_json::Map<String, Value>> {
        let parsed: Value = serde_json::from_str(&self.json)
            .unwrap_or_else(|error| panic!("{} is not JSON: {error}", self.file_name()));
        let Value::Array(entries) = parsed else {
            panic!(
                "{} is not a JSON array of changesets. {WHICH_SIDE_TO_FIX}",
                self.file_name()
            );
        };
        entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| match entry {
                Value::Object(keys) => keys,
                other => panic!(
                    "entry {index} of {} is not a JSON object: {other}. {WHICH_SIDE_TO_FIX}",
                    self.file_name()
                ),
            })
            .collect()
    }

    fn units_the_linter_reads(&self) -> Vec<RawMigrationUnit> {
        parse_bridge_json(&self.json).unwrap_or_else(|error| {
            panic!(
                "the linter cannot read {}: {error}\n{WHICH_SIDE_TO_FIX}",
                self.file_name()
            )
        })
    }

    fn changelog_directory(&self) -> PathBuf {
        let repository = Path::new(env!("CARGO_MANIFEST_DIR"));
        match self.name.as_str() {
            "full-changelog" => repository.join("tests/fixtures/repos/liquibase-xml/changelog"),
            "rollback-changelog" => {
                repository.join("tests/fixtures/repos/liquibase-rollback/changelog")
            }
            _ => golden_directory(),
        }
    }
}

fn golden_directory() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("bridge/src/test/resources/fixtures")
}

fn every_golden_file() -> Vec<GoldenFile> {
    let directory = golden_directory();
    let mut names: Vec<String> = std::fs::read_dir(&directory)
        .unwrap_or_else(|error| panic!("cannot list {}: {error}", directory.display()))
        .map(|entry| {
            entry
                .expect("directory entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter_map(|file_name| {
            file_name
                .strip_suffix(GOLDEN_FILE_SUFFIX)
                .map(str::to_string)
        })
        .collect();
    names.sort();
    names.iter().map(|name| GoldenFile::named(name)).collect()
}

fn value_the_linter_reads<'entry>(
    golden: &GoldenFile,
    index: usize,
    entry: &'entry serde_json::Map<String, Value>,
    key: &str,
) -> &'entry Value {
    let Some((_, json_type)) = KEYS_THE_LINTER_READS.iter().find(|(read, _)| *read == key) else {
        panic!("`{key}` is not in KEYS_THE_LINTER_READS");
    };
    let Some(value) = entry.get(key) else {
        panic!(
            "entry {index} of {} has no key `{key}`, which the linter reads (a missing \
             `xml_line` is read as 1 and a missing `run_in_transaction` as true, without an \
             error). Its keys: {:?}. {WHICH_SIDE_TO_FIX}",
            golden.file_name(),
            entry.keys().collect::<Vec<_>>()
        );
    };
    assert!(
        json_type.is_the_type_of(value),
        "`{key}` of entry {index} of {} is {value}, and the linter reads it as {json_type:?}. \
         {WHICH_SIDE_TO_FIX}",
        golden.file_name()
    );
    value
}

fn as_the_file_has_it(
    golden: &GoldenFile,
    index: usize,
    entry: &serde_json::Map<String, Value>,
) -> String {
    let value = |key| value_the_linter_reads(golden, index, entry, key);
    let text = |key| value(key).as_str().unwrap_or_default();
    let run_in_transaction = value("run_in_transaction").as_bool().unwrap_or_default();
    format!(
        "id {:?}, file {:?}, line {}, {:?}, sql {:?}",
        text("changeset_id"),
        text("xml_file"),
        value("xml_line"),
        TransactionMode::from_run_in_transaction(run_in_transaction),
        text("sql"),
    )
}

fn as_the_linter_read_it(unit: &RawMigrationUnit) -> String {
    format!(
        "id {:?}, file {:?}, line {}, {:?}, sql {:?}",
        unit.id,
        unit.source_file.to_string_lossy(),
        unit.source_line_offset,
        unit.transaction_mode,
        unit.sql,
    )
}

#[test]
fn golden_files_of_the_java_tests_are_found() {
    assert!(
        !every_golden_file().is_empty(),
        "no *{GOLDEN_FILE_SUFFIX} in {}, where the Java GoldenFileTest reads its golden files",
        golden_directory().display()
    );
}

#[test]
fn every_golden_file_has_an_entry_and_every_entry_each_key_the_linter_reads_with_its_type() {
    for golden in every_golden_file() {
        let entries = golden.entries();
        assert!(
            !entries.is_empty(),
            "{} has no entry, so it shows nothing of what the bridge prints for a changeset. \
             {WHICH_SIDE_TO_FIX}",
            golden.file_name()
        );
        for (index, entry) in entries.iter().enumerate() {
            for (key, _) in KEYS_THE_LINTER_READS {
                value_the_linter_reads(&golden, index, entry, key);
            }
        }
    }
}

#[test]
fn no_entry_of_a_golden_file_has_a_key_the_linter_ignores_without_these_tests_saying_so() {
    for golden in every_golden_file() {
        for (index, entry) in golden.entries().iter().enumerate() {
            for key in entry.keys() {
                assert!(
                    KEYS_THE_LINTER_READS.iter().any(|(read, _)| read == key)
                        || KEYS_THE_LINTER_READS_THAT_NO_GOLDEN_FILE_HAS.contains(&key.as_str())
                        || KEYS_THE_LINTER_HAS_NO_USE_FOR.contains(&key.as_str()),
                    "entry {index} of {} has the key `{key}`, which the linter ignores without \
                     an error. If the linter needs it (a renamed key, or a new one that changes \
                     what the others mean), read it in BridgeChangeset in \
                     src/input/liquibase_bridge.rs and check it here. If it does not, add it to \
                     KEYS_THE_LINTER_HAS_NO_USE_FOR. {WHICH_SIDE_TO_FIX}",
                    golden.file_name()
                );
            }
        }
    }
}

#[test]
fn no_entry_of_a_golden_file_has_a_search_path_or_sql_file_key_which_these_tests_do_not_check() {
    for golden in every_golden_file() {
        for (index, entry) in golden.entries().iter().enumerate() {
            for key in KEYS_THE_LINTER_READS_THAT_NO_GOLDEN_FILE_HAS {
                assert!(
                    !entry.contains_key(key),
                    "entry {index} of {} has the key `{key}`. The linter reads it, but no \
                     golden file had it when these tests were written, so they do not check \
                     what the linter makes of it: extend them",
                    golden.file_name()
                );
            }
        }
    }
}

#[test]
fn linter_reads_every_entry_of_every_golden_file_in_order_as_the_file_has_it() {
    for golden in every_golden_file() {
        let read_by_the_linter: Vec<String> = golden
            .units_the_linter_reads()
            .iter()
            .map(as_the_linter_read_it)
            .collect();
        let in_the_file: Vec<String> = golden
            .entries()
            .iter()
            .enumerate()
            .map(|(index, entry)| as_the_file_has_it(&golden, index, entry))
            .collect();

        assert_eq!(
            read_by_the_linter,
            in_the_file,
            "the linter does not read {} as the file has it. {WHICH_SIDE_TO_FIX}",
            golden.file_name()
        );
    }
}

#[test]
fn no_unit_of_a_golden_file_has_its_sql_in_another_file_than_its_changelog() {
    for golden in every_golden_file() {
        for unit in golden.units_the_linter_reads() {
            assert_eq!(
                unit.changelog_file,
                None,
                "changeset {} of {}",
                unit.id,
                golden.file_name()
            );
        }
    }
}

#[test]
fn changesets_of_the_run_in_transaction_golden_file_keep_their_order_lines_and_modes() {
    let units = GoldenFile::named("run-in-transaction").units_the_linter_reads();

    let read: Vec<(&str, &Path, usize, TransactionMode)> = units
        .iter()
        .map(|unit| {
            (
                unit.id.as_str(),
                unit.source_file.as_path(),
                unit.source_line_offset,
                unit.transaction_mode,
            )
        })
        .collect();
    assert_eq!(
        read,
        [
            (
                "txn-default",
                Path::new("run-in-transaction.xml"),
                7,
                TransactionMode::OneTransactionPerFile
            ),
            (
                "txn-false",
                Path::new("run-in-transaction.xml"),
                15,
                TransactionMode::OneStatementAtATime
            ),
        ],
        "{WHICH_SIDE_TO_FIX}"
    );
}

#[test]
fn two_changesets_of_the_full_changelog_golden_file_run_outside_a_transaction() {
    let units = GoldenFile::named("full-changelog").units_the_linter_reads();

    let outside_a_transaction: Vec<&str> = units
        .iter()
        .filter(|unit| unit.transaction_mode == TransactionMode::OneStatementAtATime)
        .map(|unit| unit.id.as_str())
        .collect();
    assert_eq!(
        outside_a_transaction,
        ["009-add-concurrent-index", "010-add-missing-fk-index"],
        "{WHICH_SIDE_TO_FIX}"
    );
}

#[test]
fn every_unit_of_every_golden_file_starts_on_the_line_of_its_change_set_in_a_file_on_disk() {
    for golden in every_golden_file() {
        let mut units = golden.units_the_linter_reads();
        resolve_source_paths(&mut units, &golden.changelog_directory());

        for unit in units {
            let changelog = std::fs::read_to_string(&unit.source_file).unwrap_or_else(|error| {
                panic!(
                    "changeset {} of {} is in {}, which the linter would compare with the \
                     changed files, and that file cannot be read: {error}. {WHICH_SIDE_TO_FIX}",
                    unit.id,
                    golden.file_name(),
                    unit.source_file.display()
                )
            });
            let line_of_the_unit = unit
                .source_line_offset
                .checked_sub(1)
                .and_then(|lines_before| changelog.lines().nth(lines_before))
                .unwrap_or("no line of the file");
            let id_attribute = format!("id=\"{}\"", unit.id);
            assert!(
                line_of_the_unit.contains(&id_attribute),
                "changeset {} of {} is on line {} of {}, which is `{line_of_the_unit}` and has \
                 no {id_attribute}. Lines count from 1, and this check knows only XML \
                 changelogs, where the line of a changeset is the one with its id attribute: \
                 change it when a golden file is for a changelog in another format. \
                 {WHICH_SIDE_TO_FIX}",
                unit.id,
                golden.file_name(),
                unit.source_line_offset,
                unit.source_file.display()
            );
        }
    }
}
