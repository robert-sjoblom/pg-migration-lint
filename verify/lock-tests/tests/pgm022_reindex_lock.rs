//! PGM022: a plain REINDEX takes SHARE on the table and ACCESS EXCLUSIVE on each
//! index it rebuilds.
//!
//! Writes block on the table lock. A read blocks when it is planned, because the
//! planner locks every index of the table, and when a cached plan scans the index.
//! A cached plan that is a sequential scan gets through only when REINDEX leaves the
//! table's counts in pg_class unchanged. It writes them in place, so other sessions
//! see them before it commits. From PG 18 it does not write them for a table with
//! `autovacuum_enabled = off`, and the cached plan gets through even though the table
//! changed.
//!
//! `REINDEX SCHEMA`, `DATABASE` and `SYSTEM` refuse to run in a transaction block, so
//! their locks cannot be held open and read from `pg_locks`. For `REINDEX SCHEMA` the
//! locks are narrowed down from which held locks make it wait, and read from `pg_locks`
//! while it waits for one table. `REINDEX DATABASE` and `REINDEX SYSTEM` are never run
//! to completion here: they rebuild the indexes of shared catalogs, which every other
//! database on the server uses.

use pg_lock_tests::{
    Session, SqlState, TestDb, assert_lock_allows, assert_lock_blocks, detail, expect_lock_timeout,
    expect_sqlstate,
};
use rstest::rstest;

const SETUP: &str = "
    CREATE TABLE test_ri(id int, val text, other int);
    INSERT INTO test_ri SELECT g, md5(g::text), g FROM generate_series(1, 1000) g;
    CREATE INDEX idx_ri_val ON test_ri(val);
    CREATE INDEX idx_ri_other ON test_ri(other);
";

const TABLE: &str = "test_ri";
const REBUILT_INDEX: &str = "idx_ri_val";
const OTHER_INDEX: &str = "idx_ri_other";

const REINDEX_INDEX: &str = "REINDEX INDEX idx_ri_val";
const REINDEX_TABLE: &str = "REINDEX TABLE test_ri";
const REINDEX_SCHEMA: &str = "REINDEX SCHEMA public";

const SELECT_BY_REBUILT_INDEX_COLUMN: &str =
    "SELECT count(*) FROM test_ri WHERE val = 'c4ca4238a0b923820dcc509a6f75849b'";
const SELECT_BY_UNINDEXED_COLUMN: &str = "SELECT count(*) FROM test_ri WHERE id = 1";
const INSERT: &str = "INSERT INTO test_ri VALUES (999999, 'probe', 999999)";

const ROWS_AT_INDEX_BUILD: i64 = 1000;
const ROWS_AFTER_ADDING: i64 = 1500;
const ADD_ROWS: &str =
    "INSERT INTO test_ri SELECT g, md5(g::text), g FROM generate_series(1001, 1500) g";
const AUTOVACUUM_OFF: &str = "ALTER TABLE test_ri SET (autovacuum_enabled = off)";
const TOAST_AUTOVACUUM_OFF: &str = "ALTER TABLE test_ri SET (toast.autovacuum_enabled = off)";

const FIRST_PG_WHERE_REINDEX_KEEPS_THE_COUNTS_OF_A_TABLE_WITH_AUTOVACUUM_OFF: u32 = 18;

const READER_LOCK_TIMEOUT: &str = "250ms";

const SHARE: &str = "ShareLock";
const ACCESS_EXCLUSIVE: &str = "AccessExclusiveLock";

fn database(pg: u32, label: &str) -> Option<TestDb> {
    let db = TestDb::new(pg, label)?;
    db.session().run(SETUP);
    Some(db)
}

#[rstest]
fn reindex_index_locks_the_table_share_and_only_that_index_access_exclusive(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = database(pg, "pgm022_index_lock_modes") else {
        return;
    };

    let _reindexing = db.hold(REINDEX_INDEX);

    assert_eq!(db.locks_on(TABLE), [SHARE], "pg{pg}: table");
    assert_eq!(
        db.locks_on(REBUILT_INDEX),
        [ACCESS_EXCLUSIVE],
        "pg{pg}: rebuilt index"
    );
    assert_eq!(
        db.locks_on(OTHER_INDEX),
        [] as [&str; 0],
        "pg{pg}: other index"
    );
}

#[rstest]
fn reindex_table_locks_the_table_share_and_every_index_access_exclusive(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = database(pg, "pgm022_table_lock_modes") else {
        return;
    };

    let _reindexing = db.hold(REINDEX_TABLE);

    assert_eq!(db.locks_on(TABLE), [SHARE], "pg{pg}: table");
    for index in [REBUILT_INDEX, OTHER_INDEX] {
        assert_eq!(db.locks_on(index), [ACCESS_EXCLUSIVE], "pg{pg}: {index}");
    }
}

#[rstest]
#[case::index("index", REINDEX_INDEX)]
#[case::table("table", REINDEX_TABLE)]
fn reindex_blocks_insert(
    #[case] target: &str,
    #[case] reindex: &str,
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = database(pg, &format!("pgm022_{target}_blocks_insert")) else {
        return;
    };

    assert_lock_blocks(
        &db,
        reindex,
        INSERT,
        "REINDEX blocks INSERT (Share on the table vs RowExclusive)",
    );
}

#[rstest]
#[case::index("index", REINDEX_INDEX)]
#[case::table("table", REINDEX_TABLE)]
fn reindex_blocks_select_that_could_use_the_index(
    #[case] target: &str,
    #[case] reindex: &str,
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = database(pg, &format!("pgm022_{target}_blocks_index_select")) else {
        return;
    };

    assert_lock_blocks(
        &db,
        reindex,
        SELECT_BY_REBUILT_INDEX_COLUMN,
        "REINDEX blocks a SELECT on the indexed column (AccessExclusive on the index)",
    );
}

#[rstest]
#[case::index("index", REINDEX_INDEX)]
#[case::table("table", REINDEX_TABLE)]
fn reindex_blocks_newly_planned_select_that_cannot_use_the_index(
    #[case] target: &str,
    #[case] reindex: &str,
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = database(pg, &format!("pgm022_{target}_blocks_planned_select")) else {
        return;
    };

    assert_lock_blocks(
        &db,
        reindex,
        SELECT_BY_UNINDEXED_COLUMN,
        "REINDEX blocks a SELECT on a column without an index: \
         the planner locks every index of the table",
    );
}

fn reader_with_a_cached_sequential_scan(db: &TestDb) -> Session {
    let mut reader = db.session();
    reader.run(&format!(
        "SET plan_cache_mode = force_generic_plan;
         PREPARE by_unindexed_column AS {SELECT_BY_UNINDEXED_COLUMN};
         EXECUTE by_unindexed_column;"
    ));
    reader.set_lock_timeout(READER_LOCK_TIMEOUT);
    reader
}

#[rstest]
#[case::index("index", REINDEX_INDEX)]
#[case::table("table", REINDEX_TABLE)]
fn reindex_blocks_cached_sequential_scan_when_the_table_changed_since_its_statistics(
    #[case] target: &str,
    #[case] reindex: &str,
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = database(pg, &format!("pgm022_{target}_cached_seqscan_stale_stats")) else {
        return;
    };
    db.session()
        .run("INSERT INTO test_ri SELECT g, md5(g::text), g FROM generate_series(1001, 1500) g");
    let mut reader = reader_with_a_cached_sequential_scan(&db);

    let _reindexing = db.hold(reindex);

    expect_lock_timeout(
        &mut reader,
        "EXECUTE by_unindexed_column",
        "REINDEX updates the table's counts in pg_class, the cached plan is discarded, \
         and planning it again waits on the index",
    );
}

#[rstest]
#[case::index("index", REINDEX_INDEX)]
#[case::table("table", REINDEX_TABLE)]
fn reindex_blocks_cached_sequential_scan_when_only_the_toast_table_has_autovacuum_off(
    #[case] target: &str,
    #[case] reindex: &str,
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = database(pg, &format!("pgm022_{target}_cached_seqscan_toast_av_off")) else {
        return;
    };
    db.session().run(TOAST_AUTOVACUUM_OFF);
    let mut reader = reader_with_a_cached_sequential_scan(&db);

    let _reindexing = db.hold(&format!("{ADD_ROWS}; {reindex}"));

    expect_lock_timeout(
        &mut reader,
        "EXECUTE by_unindexed_column",
        "toast.autovacuum_enabled = off does not stop REINDEX from updating the table's counts",
    );
}

#[rstest]
#[case::index("index", REINDEX_INDEX)]
#[case::table("table", REINDEX_TABLE)]
fn cached_sequential_scan_of_a_changed_table_with_autovacuum_off_passes_reindex_from_pg18(
    #[case] target: &str,
    #[case] reindex: &str,
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = database(pg, &format!("pgm022_{target}_cached_seqscan_av_off")) else {
        return;
    };
    db.session().run(&format!("{AUTOVACUUM_OFF}; {ADD_ROWS}"));
    let mut reader = reader_with_a_cached_sequential_scan(&db);

    let _reindexing = db.hold(reindex);

    if pg < FIRST_PG_WHERE_REINDEX_KEEPS_THE_COUNTS_OF_A_TABLE_WITH_AUTOVACUUM_OFF {
        expect_lock_timeout(
            &mut reader,
            "EXECUTE by_unindexed_column",
            "REINDEX updates the table's counts in pg_class whatever its autovacuum setting",
        );
    } else if let Err(e) = reader.try_run("EXECUTE by_unindexed_column") {
        panic!(
            "pg{pg}: `{reindex}` should leave the counts of a table with autovacuum off, \
             and the cached sequential scan should not wait: {}",
            detail(&e)
        );
    }
    let mut newly_planning_reader = db.session();
    newly_planning_reader.set_lock_timeout(READER_LOCK_TIMEOUT);
    expect_lock_timeout(
        &mut newly_planning_reader,
        SELECT_BY_UNINDEXED_COLUMN,
        "a newly planned SELECT still waits for the REINDEX the cached plan passed",
    );
}

fn row_count_in_pg_class(db: &TestDb) -> i64 {
    db.session()
        .scalar_i64("SELECT reltuples::bigint FROM pg_class WHERE relname = 'test_ri'")
}

#[rstest]
#[case::index("index", REINDEX_INDEX)]
#[case::table("table", REINDEX_TABLE)]
fn reindex_writes_the_table_row_count_where_other_sessions_see_it_before_it_commits(
    #[case] target: &str,
    #[case] reindex: &str,
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = database(pg, &format!("pgm022_{target}_writes_row_count")) else {
        return;
    };
    assert_eq!(
        row_count_in_pg_class(&db),
        ROWS_AT_INDEX_BUILD,
        "pg{pg}: before"
    );

    let _reindexing = db.hold(&format!("{ADD_ROWS}; {reindex}"));

    assert_eq!(
        row_count_in_pg_class(&db),
        ROWS_AFTER_ADDING,
        "pg{pg}: while `{reindex}` is uncommitted"
    );
}

#[rstest]
#[case::index("index", REINDEX_INDEX)]
#[case::table("table", REINDEX_TABLE)]
fn reindex_keeps_the_row_count_of_a_table_with_autovacuum_off_from_pg18(
    #[case] target: &str,
    #[case] reindex: &str,
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = database(pg, &format!("pgm022_{target}_row_count_av_off")) else {
        return;
    };
    db.session().run(&format!("{ADD_ROWS}; {AUTOVACUUM_OFF}"));

    let _reindexing = db.hold(reindex);

    let expected = if pg < FIRST_PG_WHERE_REINDEX_KEEPS_THE_COUNTS_OF_A_TABLE_WITH_AUTOVACUUM_OFF {
        ROWS_AFTER_ADDING
    } else {
        ROWS_AT_INDEX_BUILD
    };
    assert_eq!(row_count_in_pg_class(&db), expected, "pg{pg}");
}

#[rstest]
#[case::index("index", REINDEX_INDEX)]
#[case::table("table", REINDEX_TABLE)]
fn cached_sequential_scan_passes_reindex_when_the_table_statistics_are_unchanged(
    #[case] target: &str,
    #[case] reindex: &str,
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = database(pg, &format!("pgm022_{target}_cached_seqscan_fresh_stats")) else {
        return;
    };
    db.session().run("VACUUM (FREEZE, ANALYZE) test_ri");
    let mut reader = reader_with_a_cached_sequential_scan(&db);

    let _reindexing = db.hold(reindex);

    if let Err(e) = reader.try_run("EXECUTE by_unindexed_column") {
        panic!(
            "pg{pg}: a cached sequential scan should not wait for `{reindex}`: {}",
            detail(&e)
        );
    }
}

#[rstest]
#[case::index("index", REINDEX_INDEX)]
#[case::table("table", REINDEX_TABLE)]
fn reindex_blocks_select_whose_cached_plan_scans_the_index(
    #[case] target: &str,
    #[case] reindex: &str,
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = database(pg, &format!("pgm022_{target}_blocks_cached_indexscan")) else {
        return;
    };
    let mut reader = db.session();
    reader.run(&format!(
        "SET plan_cache_mode = force_generic_plan;
         SET enable_seqscan = off;
         PREPARE by_indexed_column AS {SELECT_BY_REBUILT_INDEX_COLUMN};
         EXECUTE by_indexed_column;"
    ));
    reader.set_lock_timeout(READER_LOCK_TIMEOUT);

    let _reindexing = db.hold(reindex);

    expect_lock_timeout(
        &mut reader,
        "EXECUTE by_indexed_column",
        "REINDEX blocks a cached plan that scans the index it rebuilds",
    );
}

#[rstest]
#[case::schema("schema")]
#[case::database("database")]
#[case::system("system")]
fn reindex_of_many_tables_fails_in_a_transaction_block(
    #[case] target: &str,
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let label = format!("pgm022_{target}_in_transaction");
    let Some(db) = database(pg, &label) else {
        return;
    };
    let statement = match target {
        "schema" => REINDEX_SCHEMA.to_string(),
        // PG 14 and 15 need the database name.
        _ => format!("REINDEX {} {}", target.to_uppercase(), db.name()),
    };
    let mut session = db.session();
    session.run("BEGIN");

    expect_sqlstate(
        &mut session,
        &statement,
        &SqlState::ACTIVE_SQL_TRANSACTION,
        "REINDEX SCHEMA, DATABASE and SYSTEM cannot run in a transaction block",
    );
}

#[rstest]
fn reindex_schema_waits_for_a_writer_on_a_table(#[values(14, 15, 16, 17, 18, 19)] pg: u32) {
    let Some(db) = database(pg, "pgm022_schema_waits_for_writer") else {
        return;
    };

    assert_lock_blocks(
        &db,
        "LOCK TABLE test_ri IN ROW EXCLUSIVE MODE",
        REINDEX_SCHEMA,
        "REINDEX SCHEMA needs a table lock that conflicts with RowExclusive (Share or stronger)",
    );
}

#[rstest]
fn reindex_schema_does_not_wait_for_a_share_lock_on_a_table(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = database(pg, "pgm022_schema_passes_share") else {
        return;
    };

    assert_lock_allows(
        &db,
        "LOCK TABLE test_ri IN SHARE MODE",
        REINDEX_SCHEMA,
        "REINDEX SCHEMA takes no more than Share on the table",
    );
}

#[rstest]
fn reindex_schema_waits_for_a_reader_that_holds_the_indexes(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = database(pg, "pgm022_schema_waits_for_reader") else {
        return;
    };

    assert_lock_blocks(
        &db,
        SELECT_BY_UNINDEXED_COLUMN,
        REINDEX_SCHEMA,
        "REINDEX SCHEMA needs AccessExclusive on the indexes: a finished SELECT in an open \
         transaction holds only AccessShare, and on the table that does not conflict with Share",
    );
}

#[rstest]
#[case::first_table_held("aaa", "zzz")]
#[case::last_table_held("zzz", "aaa")]
fn reindex_schema_waiting_for_one_table_holds_no_lock_on_another(
    #[case] held: &str,
    #[case] other: &str,
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, &format!("pgm022_schema_one_table_at_a_time_{held}")) else {
        return;
    };
    db.session().run(
        "CREATE TABLE aaa(id int);
         CREATE INDEX aaa_idx ON aaa(id);
         CREATE TABLE zzz(id int);
         CREATE INDEX zzz_idx ON zzz(id);",
    );
    let _writer = db.hold(&format!("LOCK TABLE {held} IN ROW EXCLUSIVE MODE"));

    let _reindexing = db.spawn_blocked(REINDEX_SCHEMA);

    for relation in [other.to_string(), format!("{other}_idx")] {
        assert_eq!(
            db.locks_on(&relation),
            [] as [&str; 0],
            "pg{pg}: {relation} while REINDEX SCHEMA waits for {held}"
        );
    }
    let mut writer_to_other = db.session();
    writer_to_other.set_lock_timeout(READER_LOCK_TIMEOUT);
    if let Err(e) = writer_to_other.try_run(&format!("INSERT INTO {other} VALUES (1)")) {
        panic!(
            "pg{pg}: INSERT INTO {other} should not wait while REINDEX SCHEMA waits for {held}: {}",
            detail(&e)
        );
    }
}
