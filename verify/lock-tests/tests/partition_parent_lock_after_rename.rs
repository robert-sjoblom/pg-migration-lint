//! Partition DDL after a table rename: the locks land on the same relations,
//! whatever they are called by then.
//!
//! PGM024 and PGM005 follow a table that an earlier statement of the same
//! migration file renamed. They take the partitioned parent under its new name
//! to be the parent it was before the rename, and a table that took the old
//! name to be another table. `partition_ddl_lock_matrix.rs` measures the lock
//! modes without a rename; this file measures them with one.
//!
//! Claims under test, each after the rename has committed:
//! - `DROP TABLE <child>` holds AccessExclusiveLock on the renamed parent.
//! - `CREATE TABLE <child> PARTITION OF <new parent name>` holds
//!   AccessExclusiveLock on the renamed parent.
//! - `DROP TABLE <new child name>` of a renamed partition holds
//!   AccessExclusiveLock on its parent.
//! - After `RENAME txns TO txns_old; CREATE TABLE txns ...`, dropping a
//!   partition of the old parent locks `txns_old` and takes no lock on the new
//!   `txns`: a read through `txns_old` is blocked and a read through `txns`
//!   proceeds.
//! - After the same swap, `CREATE TABLE <child> PARTITION OF txns` holds
//!   AccessExclusiveLock on the new `txns` and takes no lock on `txns_old`,
//!   whether `txns_old` is a plain table or a partitioned parent, and none on
//!   the old parent's partitions. PGM024 does not report that statement: the
//!   new table has no traffic yet.
//! - `ATTACH PARTITION` to the renamed parent holds ShareUpdateExclusiveLock
//!   on it and AccessExclusiveLock on the table being attached.
//!
//! Claims under test about the rename itself, while it is uncommitted:
//! - Renaming the parent holds AccessExclusiveLock on the parent. A file that
//!   runs in one transaction therefore has the parent locked from the rename
//!   on, before any partition statement runs.
//! - Renaming a partition takes no lock on its parent.
//!
//! Another session sees an uncommitted rename's table under its old name, so
//! the last two claims read `pg_locks` by the old name.

use pg_lock_tests::{TestDb, assert_lock_allows, assert_lock_blocks};
use rstest::rstest;

const SETUP: &str = "
    CREATE TABLE txns(id int, partition_key date) PARTITION BY RANGE (partition_key);
    CREATE TABLE txns_q1 PARTITION OF txns
        FOR VALUES FROM ('2027-01-01') TO ('2027-04-01');
    CREATE TABLE txns_q2 PARTITION OF txns
        FOR VALUES FROM ('2027-04-01') TO ('2027-07-01');
    INSERT INTO txns VALUES (1, '2027-02-01'), (2, '2027-05-01');
    CREATE TABLE txns_q3_standalone(id int, partition_key date);
";

const RENAME_PARENT: &str = "ALTER TABLE txns RENAME TO txns_old";
const RENAME_CHILD: &str = "ALTER TABLE txns_q1 RENAME TO txns_q1_old";

// The new table gets a partition of its own so that a read through it fails
// on a lock or not at all.
const CREATE_NEW_TABLE_UNDER_THE_OLD_NAME: &str = "
    CREATE TABLE txns(id int, partition_key date) PARTITION BY RANGE (partition_key);
    CREATE TABLE txns_new_q1 PARTITION OF txns
        FOR VALUES FROM ('2027-01-01') TO ('2027-04-01');
";

const SETUP_WITH_A_PLAIN_TABLE: &str = "
    CREATE TABLE txns(id int, partition_key date);
    INSERT INTO txns VALUES (1, '2027-02-01'), (2, '2027-05-01');
";

const CREATE_CHILD_OF_THE_NEW_TABLE: &str = "CREATE TABLE txns_new_q4 PARTITION OF txns \
     FOR VALUES FROM ('2027-10-01') TO ('2028-01-01')";

const PARENT: &str = "txns";
const RENAMED_PARENT: &str = "txns_old";
const STANDALONE: &str = "txns_q3_standalone";

const DROP_CHILD: &str = "DROP TABLE txns_q1";
const DROP_RENAMED_CHILD: &str = "DROP TABLE txns_q1_old";
const CREATE_CHILD_OF_RENAMED_PARENT: &str = "CREATE TABLE txns_q4 PARTITION OF txns_old \
     FOR VALUES FROM ('2027-10-01') TO ('2028-01-01')";
const ATTACH_TO_RENAMED_PARENT: &str = "ALTER TABLE txns_old ATTACH PARTITION \
     txns_q3_standalone FOR VALUES FROM ('2027-07-01') TO ('2027-10-01')";

const ACCESS_EXCLUSIVE: &str = "AccessExclusiveLock";
const SHARE_UPDATE_EXCLUSIVE: &str = "ShareUpdateExclusiveLock";

fn lock_modes_while_uncommitted(db: &TestDb, ddl: &str, locked_relation: &str) -> Vec<String> {
    let _ddl_in_flight = db.hold(ddl);
    db.locks_on(locked_relation)
}

#[rstest]
fn drop_child_takes_access_exclusive_on_the_renamed_parent(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, "pplr_drop_child_renamed_parent") else {
        return;
    };
    db.session().run(SETUP);
    db.session().run(RENAME_PARENT);

    let modes = lock_modes_while_uncommitted(&db, DROP_CHILD, RENAMED_PARENT);

    assert_eq!(
        modes,
        [ACCESS_EXCLUSIVE],
        "pg{pg}: `{DROP_CHILD}` must hold exactly {ACCESS_EXCLUSIVE} on the parent, \
         which is `{RENAMED_PARENT}` since `{RENAME_PARENT}` committed"
    );
}

#[rstest]
fn create_child_takes_access_exclusive_on_the_renamed_parent(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, "pplr_create_child_renamed_parent") else {
        return;
    };
    db.session().run(SETUP);
    db.session().run(RENAME_PARENT);

    let modes = lock_modes_while_uncommitted(&db, CREATE_CHILD_OF_RENAMED_PARENT, RENAMED_PARENT);

    assert_eq!(
        modes,
        [ACCESS_EXCLUSIVE],
        "pg{pg}: `CREATE TABLE ... PARTITION OF {RENAMED_PARENT}` must hold exactly \
         {ACCESS_EXCLUSIVE} on the renamed parent"
    );
}

#[rstest]
fn drop_of_a_renamed_child_takes_access_exclusive_on_its_parent(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, "pplr_drop_renamed_child") else {
        return;
    };
    db.session().run(SETUP);
    db.session().run(RENAME_CHILD);

    let modes = lock_modes_while_uncommitted(&db, DROP_RENAMED_CHILD, PARENT);

    assert_eq!(
        modes,
        [ACCESS_EXCLUSIVE],
        "pg{pg}: `{DROP_RENAMED_CHILD}` must hold exactly {ACCESS_EXCLUSIVE} on \
         `{PARENT}`: a renamed partition is still a partition of its parent"
    );
}

#[rstest]
fn after_a_swap_dropping_an_old_partition_locks_the_old_parent_and_not_the_new_table(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, "pplr_swap_drop_old_child_modes") else {
        return;
    };
    db.session().run(SETUP);
    db.session().run(RENAME_PARENT);
    db.session().run(CREATE_NEW_TABLE_UNDER_THE_OLD_NAME);

    let _dropping = db.hold(DROP_CHILD);

    assert_eq!(
        db.locks_on(RENAMED_PARENT),
        [ACCESS_EXCLUSIVE],
        "pg{pg}: `{DROP_CHILD}` must hold exactly {ACCESS_EXCLUSIVE} on \
         `{RENAMED_PARENT}`, the parent the partition belongs to"
    );
    assert_eq!(
        db.locks_on(PARENT),
        Vec::<String>::new(),
        "pg{pg}: `{DROP_CHILD}` must hold no lock on the new `{PARENT}`, which only \
         took the old parent's name"
    );
}

#[rstest]
fn after_a_swap_dropping_an_old_partition_blocks_reads_through_the_old_parent_only(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, "pplr_swap_drop_old_child_traffic") else {
        return;
    };
    db.session().run(SETUP);
    db.session().run(RENAME_PARENT);
    db.session().run(CREATE_NEW_TABLE_UNDER_THE_OLD_NAME);

    assert_lock_blocks(
        &db,
        DROP_CHILD,
        "SELECT count(*) FROM txns_old",
        "an uncommitted DROP TABLE of an old partition holds AccessExclusive on the \
         old parent under its new name",
    );
    assert_lock_allows(
        &db,
        DROP_CHILD,
        "SELECT count(*) FROM txns",
        "the new table under the old name is not the dropped partition's parent, so \
         a read through it proceeds",
    );
}

#[rstest]
fn after_a_swap_of_a_plain_table_creating_a_partition_of_the_new_table_takes_no_lock_on_the_old_table(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, "pplr_swap_plain_create_child_of_new") else {
        return;
    };
    db.session().run(SETUP_WITH_A_PLAIN_TABLE);
    db.session().run(RENAME_PARENT);
    db.session().run(CREATE_NEW_TABLE_UNDER_THE_OLD_NAME);

    let _creating = db.hold(CREATE_CHILD_OF_THE_NEW_TABLE);

    assert_eq!(
        db.locks_on(PARENT),
        [ACCESS_EXCLUSIVE],
        "pg{pg}: `{CREATE_CHILD_OF_THE_NEW_TABLE}` must hold exactly {ACCESS_EXCLUSIVE} \
         on the new `{PARENT}`"
    );
    assert_eq!(
        db.locks_on(RENAMED_PARENT),
        Vec::<String>::new(),
        "pg{pg}: `{CREATE_CHILD_OF_THE_NEW_TABLE}` must hold no lock on \
         `{RENAMED_PARENT}`, the plain table that had the name before"
    );
}

#[rstest]
fn after_a_swap_of_a_partitioned_table_creating_a_partition_of_the_new_table_takes_no_lock_on_the_old_parent_or_its_partitions(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, "pplr_swap_parent_create_child_of_new") else {
        return;
    };
    db.session().run(SETUP);
    db.session().run(RENAME_PARENT);
    db.session().run(CREATE_NEW_TABLE_UNDER_THE_OLD_NAME);

    let _creating = db.hold(CREATE_CHILD_OF_THE_NEW_TABLE);

    assert_eq!(
        db.locks_on(PARENT),
        [ACCESS_EXCLUSIVE],
        "pg{pg}: `{CREATE_CHILD_OF_THE_NEW_TABLE}` must hold exactly {ACCESS_EXCLUSIVE} \
         on the new `{PARENT}`"
    );
    for old_relation in [RENAMED_PARENT, "txns_q1", "txns_q2"] {
        assert_eq!(
            db.locks_on(old_relation),
            Vec::<String>::new(),
            "pg{pg}: `{CREATE_CHILD_OF_THE_NEW_TABLE}` must hold no lock on \
             `{old_relation}`, which belongs to the old parent"
        );
    }
}

#[rstest]
fn attach_to_the_renamed_parent_takes_share_update_exclusive_on_it_and_access_exclusive_on_the_attached_table(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, "pplr_attach_renamed_parent") else {
        return;
    };
    db.session().run(SETUP);
    db.session().run(RENAME_PARENT);

    let _attaching = db.hold(ATTACH_TO_RENAMED_PARENT);

    assert_eq!(
        db.locks_on(RENAMED_PARENT),
        [SHARE_UPDATE_EXCLUSIVE],
        "pg{pg}: ATTACH PARTITION must hold exactly {SHARE_UPDATE_EXCLUSIVE} on the \
         renamed parent `{RENAMED_PARENT}`"
    );
    assert!(
        db.holds_lock(STANDALONE, ACCESS_EXCLUSIVE),
        "pg{pg}: ATTACH PARTITION must hold {ACCESS_EXCLUSIVE} on `{STANDALONE}`, the \
         table being attached. Granted modes: {:?}",
        db.locks_on(STANDALONE)
    );
}

#[rstest]
fn renaming_the_parent_takes_access_exclusive_on_it(#[values(14, 15, 16, 17, 18, 19)] pg: u32) {
    let Some(db) = TestDb::new(pg, "pplr_rename_parent_mode") else {
        return;
    };
    db.session().run(SETUP);

    let modes = lock_modes_while_uncommitted(&db, RENAME_PARENT, PARENT);

    assert_eq!(
        modes,
        [ACCESS_EXCLUSIVE],
        "pg{pg}: `{RENAME_PARENT}` must hold exactly {ACCESS_EXCLUSIVE} on the parent \
         until its transaction ends"
    );
}

#[rstest]
fn renaming_a_partition_takes_no_lock_on_its_parent(#[values(14, 15, 16, 17, 18, 19)] pg: u32) {
    let Some(db) = TestDb::new(pg, "pplr_rename_child_parent_mode") else {
        return;
    };
    db.session().run(SETUP);

    let _renaming = db.hold(RENAME_CHILD);

    assert_eq!(
        db.locks_on(PARENT),
        Vec::<String>::new(),
        "pg{pg}: `{RENAME_CHILD}` must hold no lock on the parent `{PARENT}`"
    );
    assert!(
        db.holds_lock("txns_q1", ACCESS_EXCLUSIVE),
        "pg{pg}: `{RENAME_CHILD}` must hold {ACCESS_EXCLUSIVE} on the partition \
         itself. Granted modes: {:?}",
        db.locks_on("txns_q1")
    );
}
