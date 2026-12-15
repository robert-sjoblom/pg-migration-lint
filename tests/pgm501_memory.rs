//! The memory PGM501 needs to lint one unit grows in step with the unit,
//! and not with its square.
//!
//! Measured as the bytes the linting thread has allocated and not yet
//! freed, at their highest during the lint, by an allocator that counts per
//! thread. The count depends on the input alone, not on the machine or on
//! what other tests run.

use pg_migration_lint::input::MigrationUnit;
use pg_migration_lint::input::project_files::ProjectFiles;
use pg_migration_lint::input::sql::SqlLoader;
use pg_migration_lint::{LintPipeline, RuleId, normalize};
use rstest::rstest;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static LIVE_BYTES: Cell<usize> = const { Cell::new(0) };
    static PEAK_BYTES: Cell<usize> = const { Cell::new(0) };
}

struct CountingPerThread;

fn count_allocated(bytes: usize) {
    let live = LIVE_BYTES.get().saturating_add(bytes);
    LIVE_BYTES.set(live);
    PEAK_BYTES.set(PEAK_BYTES.get().max(live));
}

fn count_freed(bytes: usize) {
    LIVE_BYTES.set(LIVE_BYTES.get().saturating_sub(bytes));
}

// SAFETY: every call is passed on to `System` unchanged. The counters are
// thread-local `Cell`s without destructors, so reading and writing them
// neither allocates nor fails.
unsafe impl GlobalAlloc for CountingPerThread {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count_allocated(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count_freed(layout.size());
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count_allocated(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let resized = unsafe { System.realloc(ptr, layout, new_size) };
        if !resized.is_null() {
            count_freed(layout.size());
            count_allocated(new_size);
        }
        resized
    }
}

#[global_allocator]
static ALLOCATOR: CountingPerThread = CountingPerThread;

fn peak_bytes_allocated_during<T>(work: impl FnOnce() -> T) -> (usize, T) {
    let live_at_start = LIVE_BYTES.get();
    PEAK_BYTES.set(live_at_start);
    let result = work();
    (PEAK_BYTES.get() - live_at_start, result)
}

struct History {
    earlier_migration: String,
    changed_migration: String,
}

impl History {
    fn units(&self) -> Vec<MigrationUnit> {
        let project = tempfile::tempdir().expect("temporary project");
        let migrations = project.path().join("migrations");
        std::fs::create_dir(&migrations).expect("migrations directory");
        std::fs::write(migrations.join("000001.up.sql"), &self.earlier_migration)
            .expect("earlier migration");
        std::fs::write(migrations.join("000002.up.sql"), &self.changed_migration)
            .expect("changed migration");
        let loader = SqlLoader::default()
            .reading(ProjectFiles::new(project.path(), None, &[]).expect("project files"));
        let history = loader.load(&[migrations]).expect("migration history");
        normalize::resolve_units(history.units, "public")
    }
}

fn long_name(prefix: &str, number: usize) -> String {
    format!("{prefix}_{number:0>45}")
}

fn one_drop_column_taking_the_indexes_that_cover_every_key(keys: usize) -> History {
    let mut earlier_migration = String::from(
        "CREATE TABLE parent (id bigint PRIMARY KEY);
         CREATE TABLE child (id bigint PRIMARY KEY, parent_id bigint, legacy_code int);\n",
    );
    for number in 0..keys {
        let fk = long_name("fk", number);
        let idx = long_name("idx", number);
        earlier_migration.push_str(&format!(
            "ALTER TABLE child ADD CONSTRAINT {fk} FOREIGN KEY (parent_id) REFERENCES parent (id);
             CREATE INDEX {idx} ON child (parent_id, legacy_code);\n"
        ));
    }
    History {
        earlier_migration,
        changed_migration: "ALTER TABLE child DROP COLUMN legacy_code;".to_string(),
    }
}

fn one_drop_index_for_each_key_on_a_table_of_its_own(keys: usize) -> History {
    let mut earlier_migration = String::from("CREATE TABLE parent (id bigint PRIMARY KEY);\n");
    let mut changed_migration = String::new();
    for number in 0..keys {
        let table = long_name("child", number);
        let fk = long_name("fk", number);
        let idx = long_name("idx", number);
        earlier_migration.push_str(&format!(
            "CREATE TABLE {table} (
                 id bigint PRIMARY KEY,
                 parent_id bigint,
                 CONSTRAINT {fk} FOREIGN KEY (parent_id) REFERENCES parent (id)
             );
             CREATE INDEX {idx} ON {table} (parent_id);\n"
        ));
        changed_migration.push_str(&format!("DROP INDEX {idx};\n"));
    }
    History {
        earlier_migration,
        changed_migration,
    }
}

fn one_drop_index_for_each_of_the_indexes_that_cover_every_key(keys: usize) -> History {
    let mut earlier_migration = String::from(
        "CREATE TABLE parent (id bigint PRIMARY KEY);
         CREATE TABLE child (id bigint PRIMARY KEY, parent_id bigint);\n",
    );
    let mut changed_migration = String::new();
    for number in 0..keys {
        let fk = long_name("fk", number);
        let idx = long_name("idx", number);
        earlier_migration.push_str(&format!(
            "ALTER TABLE child ADD CONSTRAINT {fk} FOREIGN KEY (parent_id) REFERENCES parent (id);
             CREATE INDEX {idx} ON child (parent_id);\n"
        ));
        changed_migration.push_str(&format!("DROP INDEX {idx};\n"));
    }
    History {
        earlier_migration,
        changed_migration,
    }
}

struct Pgm501Lint {
    peak_bytes: usize,
    findings: usize,
}

fn lint_changed_migration_with_pgm501(history: &History) -> Pgm501Lint {
    let units = history.units();
    let [earlier, changed] = units.as_slice() else {
        panic!("expected two units, got {}", units.len());
    };
    let mut pipeline = LintPipeline::new();
    pipeline.replay(earlier);
    let (peak_bytes, findings) =
        peak_bytes_allocated_during(|| pipeline.lint(changed, &[], &[RuleId::Pgm501]));
    Pgm501Lint {
        peak_bytes,
        findings: findings.len(),
    }
}

const KEYS: usize = 150;

#[rstest]
#[case::one_drop_column_taking_the_indexes_that_cover_every_key(
    one_drop_column_taking_the_indexes_that_cover_every_key
)]
#[case::one_drop_index_for_each_key_on_a_table_of_its_own(
    one_drop_index_for_each_key_on_a_table_of_its_own
)]
#[case::one_drop_index_for_each_of_the_indexes_that_cover_every_key(
    one_drop_index_for_each_of_the_indexes_that_cover_every_key
)]
fn four_times_the_foreign_keys_losing_coverage_need_far_less_than_sixteen_times_the_memory(
    #[case] history_with: fn(usize) -> History,
) {
    let small = lint_changed_migration_with_pgm501(&history_with(KEYS));
    let large = lint_changed_migration_with_pgm501(&history_with(4 * KEYS));

    assert_eq!(small.findings, KEYS);
    assert_eq!(large.findings, 4 * KEYS);
    assert!(
        large.peak_bytes < 6 * small.peak_bytes,
        "{KEYS} keys needed {} bytes and {} keys needed {} bytes",
        small.peak_bytes,
        4 * KEYS,
        large.peak_bytes,
    );
}
