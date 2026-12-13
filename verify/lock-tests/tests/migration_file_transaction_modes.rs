//! How PostgreSQL runs a migration file, for the two ways golang-migrate sends one.
//!
//! By default golang-migrate sends the whole file as one simple-protocol query,
//! as one `batch_execute` call does here. With `x-multi-statement=true` it sends
//! the file's statements one query each over the same connection, as one
//! `batch_execute` call per statement does here. It opens no transaction of its
//! own in either mode.
//!
//! `CREATE INDEX CONCURRENTLY` is the probe for "inside a transaction block":
//! PostgreSQL refuses it there with SQLSTATE 25001.
//!
//! Claims under test, for a file sent as one query:
//! - A query of exactly one statement runs outside a transaction block. Comments
//!   and empty statements are not statements.
//! - A query of two or more statements runs every statement, the first included,
//!   in an implicit transaction block. A `SET` is a statement.
//! - No `BEGIN` or `COMMIT` in the query gets a statement out of a transaction
//!   block: a `BEGIN` makes the block a regular one that the statements before it
//!   join, and the statements after a `COMMIT` or a `ROLLBACK` run in a new
//!   implicit block.
//!   `pgm003_concurrently_after_commit.rs` has the `CONCURRENTLY` after a
//!   `COMMIT` that ends a transaction with work in it.
//! - When a statement fails, the statements before it in the same transaction
//!   are rolled back: the whole query, or what follows its last `COMMIT`.
//! - A `BEGIN` that nothing in the query ends leaves its transaction open on the
//!   connection after the query: other sessions do not see its work until a
//!   later `COMMIT` on that connection.
//!
//! Claims under test, for a file sent one statement at a time:
//! - Each statement commits on its own, so a failing statement leaves the earlier
//!   ones committed.
//! - A statement outside the file's own `BEGIN ... COMMIT` runs outside a
//!   transaction block, before the `BEGIN` and after the `COMMIT` alike.
//! - The file's own `BEGIN ... COMMIT` is a real transaction block.
//! - A `BEGIN` that nothing in the file ends leaves its transaction open on the
//!   connection after the last statement, as it does in one query.

use pg_lock_tests::{Session, SqlState, TestDb, expect_sqlstate};
use rstest::rstest;

const SETUP: &str = "CREATE TABLE orders (id bigint, status text);";

const VALID_ORDERS_INDEXES: &str = "SELECT count(*)::bigint FROM pg_index \
     WHERE indrelid = 'orders'::regclass AND indisvalid";

const ORDERS_INDEXES_VALID_OR_NOT: &str =
    "SELECT count(*)::bigint FROM pg_index WHERE indrelid = 'orders'::regclass";

fn table_exists(session: &mut Session, table: &str) -> bool {
    session.scalar_bool(&format!("SELECT to_regclass('{table}') IS NOT NULL"))
}

fn send_one_statement_at_a_time(session: &mut Session, statements: &[&str]) {
    for statement in statements {
        session.run(statement);
    }
}

#[rstest]
#[case::comments_around_it(
    "txmode_one_stmt_comments",
    "-- a leading comment; with a semicolon
     /* a block comment; with a semicolon */
     CREATE INDEX CONCURRENTLY orders_status_idx ON orders (status);
     -- a trailing comment"
)]
#[case::empty_statements_after_it(
    "txmode_one_stmt_empty_after",
    "CREATE INDEX CONCURRENTLY orders_status_idx ON orders (status);;  ;"
)]
#[case::empty_statements_before_it(
    "txmode_one_stmt_empty_before",
    ";  ; CREATE INDEX CONCURRENTLY orders_status_idx ON orders (status);"
)]
fn one_statement_in_one_query_runs_outside_a_transaction_block(
    #[case] label: &str,
    #[case] query: &str,
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, label) else {
        return;
    };
    let mut s = db.session();
    s.run(SETUP);

    s.run(query);

    assert_eq!(
        s.scalar_i64(VALID_ORDERS_INDEXES),
        1,
        "pg{pg}: CREATE INDEX CONCURRENTLY as the only statement of its query built the index"
    );
}

#[rstest]
#[case::concurrently_first(
    "txmode_multi_concurrently_first",
    "CREATE INDEX CONCURRENTLY orders_status_idx ON orders (status);
     SELECT 1;"
)]
#[case::concurrently_last(
    "txmode_multi_concurrently_last",
    "SELECT 1;
     CREATE INDEX CONCURRENTLY orders_status_idx ON orders (status);"
)]
#[case::after_a_set(
    "txmode_multi_after_set",
    "SET lock_timeout = '5s';
     CREATE INDEX CONCURRENTLY orders_status_idx ON orders (status);"
)]
#[case::two_concurrently_statements(
    "txmode_multi_two_concurrently",
    "CREATE INDEX CONCURRENTLY orders_status_idx ON orders (status);
     CREATE INDEX CONCURRENTLY orders_id_idx ON orders (id);"
)]
#[case::between_begin_and_commit(
    "txmode_multi_begin_commit",
    "BEGIN;
     CREATE INDEX CONCURRENTLY orders_status_idx ON orders (status);
     COMMIT;"
)]
#[case::after_a_leading_commit(
    "txmode_multi_leading_commit",
    "COMMIT;
     CREATE INDEX CONCURRENTLY orders_status_idx ON orders (status);"
)]
#[case::after_a_leading_rollback(
    "txmode_multi_leading_rollback",
    "ROLLBACK;
     CREATE INDEX CONCURRENTLY orders_status_idx ON orders (status);"
)]
#[case::after_an_empty_begin_commit(
    "txmode_multi_empty_begin_commit",
    "BEGIN;
     COMMIT;
     CREATE INDEX CONCURRENTLY orders_status_idx ON orders (status);"
)]
fn every_statement_of_a_multi_statement_query_runs_in_a_transaction_block(
    #[case] label: &str,
    #[case] query: &str,
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, label) else {
        return;
    };
    let mut s = db.session();
    s.run(SETUP);

    expect_sqlstate(
        &mut s,
        query,
        &SqlState::ACTIVE_SQL_TRANSACTION,
        "CREATE INDEX CONCURRENTLY in a query of two or more statements is inside a \
         transaction block and is refused",
    );

    // A failed `BEGIN` block leaves `s` in an aborted transaction, so another session looks.
    assert_eq!(
        db.session().scalar_i64(ORDERS_INDEXES_VALID_OR_NOT),
        0,
        "pg{pg}: the refused CREATE INDEX CONCURRENTLY left no index, valid or invalid"
    );
}

#[rstest]
fn a_failing_statement_rolls_back_the_earlier_statements_of_its_query(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, "txmode_multi_failure_rolls_back") else {
        return;
    };
    let mut s = db.session();

    expect_sqlstate(
        &mut s,
        "CREATE TABLE created_before_the_failure (id int);
         SELECT 1/0;",
        &SqlState::DIVISION_BY_ZERO,
        "the second statement of the query fails",
    );

    assert!(
        !table_exists(&mut s, "created_before_the_failure"),
        "pg{pg}: the query was one implicit transaction, so the failure rolled back the \
         CREATE TABLE before it"
    );
}

#[rstest]
fn a_failing_statement_rolls_back_only_what_follows_the_last_commit_of_its_query(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, "txmode_multi_failure_after_commit") else {
        return;
    };
    let mut s = db.session();

    expect_sqlstate(
        &mut s,
        "BEGIN;
         CREATE TABLE created_before_the_commit (id int);
         COMMIT;
         CREATE TABLE created_after_the_commit (id int);
         SELECT 1/0;",
        &SqlState::DIVISION_BY_ZERO,
        "the last statement of the query fails",
    );

    assert!(
        table_exists(&mut s, "created_before_the_commit"),
        "pg{pg}: the COMMIT made the CREATE TABLE before it permanent"
    );
    assert!(
        !table_exists(&mut s, "created_after_the_commit"),
        "pg{pg}: the statements after the COMMIT were one new implicit transaction, so the \
         failure rolled back the CREATE TABLE among them"
    );
}

#[rstest]
fn a_statement_before_begin_in_one_query_joins_the_begin_block(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, "txmode_multi_before_begin_joins") else {
        return;
    };
    let mut s = db.session();

    s.run(
        "CREATE TABLE created_before_begin (id int);
         BEGIN;
         CREATE TABLE created_in_the_block (id int);
         ROLLBACK;",
    );

    assert!(
        !table_exists(&mut s, "created_before_begin"),
        "pg{pg}: the ROLLBACK undid the CREATE TABLE written before the BEGIN"
    );
    assert!(
        !table_exists(&mut s, "created_in_the_block"),
        "pg{pg}: the ROLLBACK undid the CREATE TABLE inside the block"
    );
}

#[rstest]
fn a_begin_that_one_query_never_ends_leaves_its_transaction_open_on_the_connection(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, "txmode_multi_unclosed_begin") else {
        return;
    };
    let mut s = db.session();
    let mut other = db.session();

    s.run(
        "BEGIN;
         CREATE TABLE created_in_the_unclosed_block (id int);",
    );

    assert!(
        !table_exists(&mut other, "created_in_the_unclosed_block"),
        "pg{pg}: the query ended without a COMMIT, so its CREATE TABLE is uncommitted and \
         another session does not see it"
    );

    s.run("COMMIT;");

    assert!(
        table_exists(&mut other, "created_in_the_unclosed_block"),
        "pg{pg}: a COMMIT sent later on the same connection ended the transaction the query \
         left open, so another session sees the table"
    );
}

#[rstest]
fn a_statement_sent_on_its_own_after_others_runs_outside_a_transaction_block(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, "txmode_each_concurrently_ok") else {
        return;
    };
    let mut s = db.session();
    s.run(SETUP);

    send_one_statement_at_a_time(
        &mut s,
        &[
            "SET lock_timeout = '5s';",
            "INSERT INTO orders VALUES (1, 'new');",
            "CREATE INDEX CONCURRENTLY orders_status_idx ON orders (status);",
            "CREATE INDEX CONCURRENTLY orders_id_idx ON orders (id);",
        ],
    );

    assert_eq!(
        s.scalar_i64(VALID_ORDERS_INDEXES),
        2,
        "pg{pg}: each CREATE INDEX CONCURRENTLY sent as its own query built its index"
    );
}

#[rstest]
fn a_failing_statement_sent_on_its_own_leaves_the_earlier_statements_committed(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, "txmode_each_failure_keeps_earlier") else {
        return;
    };
    let mut s = db.session();

    send_one_statement_at_a_time(
        &mut s,
        &["CREATE TABLE created_before_the_failure (id int);"],
    );
    expect_sqlstate(
        &mut s,
        "SELECT 1/0;",
        &SqlState::DIVISION_BY_ZERO,
        "the second statement of the file fails",
    );

    assert!(
        table_exists(&mut s, "created_before_the_failure"),
        "pg{pg}: the CREATE TABLE committed on its own before the next statement failed"
    );
}

#[rstest]
fn concurrently_sent_on_its_own_inside_the_files_begin_block_is_refused(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, "txmode_each_begin_block_refuses") else {
        return;
    };
    let mut s = db.session();
    s.run(SETUP);

    send_one_statement_at_a_time(&mut s, &["BEGIN;"]);
    expect_sqlstate(
        &mut s,
        "CREATE INDEX CONCURRENTLY orders_status_idx ON orders (status);",
        &SqlState::ACTIVE_SQL_TRANSACTION,
        "a BEGIN sent as its own query opens a transaction block that the next query runs in, \
         where CREATE INDEX CONCURRENTLY is refused",
    );
    send_one_statement_at_a_time(&mut s, &["COMMIT;"]);

    assert_eq!(
        s.scalar_i64(ORDERS_INDEXES_VALID_OR_NOT),
        0,
        "pg{pg}: the refused CREATE INDEX CONCURRENTLY left no index, valid or invalid"
    );
}

#[rstest]
fn statements_sent_on_their_own_around_the_files_begin_block_are_not_part_of_it(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, "txmode_each_around_begin_block") else {
        return;
    };
    let mut s = db.session();
    s.run(SETUP);

    send_one_statement_at_a_time(
        &mut s,
        &[
            "CREATE TABLE created_before_begin (id int);",
            "BEGIN;",
            "CREATE TABLE created_in_the_block (id int);",
            "ROLLBACK;",
            "CREATE INDEX CONCURRENTLY orders_status_idx ON orders (status);",
        ],
    );

    assert!(
        table_exists(&mut s, "created_before_begin"),
        "pg{pg}: the CREATE TABLE sent before the BEGIN committed on its own, so the ROLLBACK \
         left it"
    );
    assert!(
        !table_exists(&mut s, "created_in_the_block"),
        "pg{pg}: the ROLLBACK undid the CREATE TABLE inside the block"
    );
    assert_eq!(
        s.scalar_i64(VALID_ORDERS_INDEXES),
        1,
        "pg{pg}: CREATE INDEX CONCURRENTLY sent after the block ended ran outside a \
         transaction block and built the index"
    );
}

#[rstest]
fn a_begin_that_no_statement_sent_on_its_own_ends_leaves_its_transaction_open_on_the_connection(
    #[values(14, 15, 16, 17, 18, 19)] pg: u32,
) {
    let Some(db) = TestDb::new(pg, "txmode_each_unclosed_begin") else {
        return;
    };
    let mut s = db.session();
    let mut other = db.session();

    send_one_statement_at_a_time(
        &mut s,
        &[
            "BEGIN;",
            "CREATE TABLE created_in_the_unclosed_block (id int);",
        ],
    );

    assert!(
        !table_exists(&mut other, "created_in_the_unclosed_block"),
        "pg{pg}: the file ended without a COMMIT, so its CREATE TABLE is uncommitted and \
         another session does not see it"
    );

    s.run("COMMIT;");

    assert!(
        table_exists(&mut other, "created_in_the_unclosed_block"),
        "pg{pg}: a COMMIT sent later on the same connection ended the transaction the file \
         left open, so another session sees the table"
    );
}
