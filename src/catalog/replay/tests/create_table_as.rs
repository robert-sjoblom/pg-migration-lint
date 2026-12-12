//! `CREATE TABLE ... AS` and `SELECT ... INTO`: replay registers the table,
//! without columns, constraints or indexes
//! (`verify/tests/other/create_table_as.sql`).

use super::*;

const ORDERS: &str = "CREATE TABLE orders (id bigint PRIMARY KEY, total numeric);";

#[rstest]
#[case::create_table_as("CREATE TABLE orders_copy AS SELECT * FROM orders;")]
#[case::with_no_data("CREATE TABLE orders_copy AS SELECT * FROM orders WITH NO DATA;")]
#[case::as_table("CREATE TABLE orders_copy AS TABLE orders;")]
#[case::column_names_and_values("CREATE TABLE orders_copy (id, total) AS VALUES (1, 2.0);")]
#[case::unlogged("CREATE UNLOGGED TABLE orders_copy AS SELECT * FROM orders;")]
#[case::select_into("SELECT * INTO orders_copy FROM orders;")]
#[case::select_into_in_a_union("SELECT id INTO orders_copy FROM orders UNION SELECT 0;")]
#[case::select_into_after_with(
    "WITH o AS (SELECT * FROM orders) SELECT * INTO orders_copy FROM o;"
)]
fn table_made_from_a_query_is_registered_without_columns_or_constraints(#[case] statement: &str) {
    let catalog = replay_sql(&[ORDERS, statement]);

    let copy = catalog.table("orders_copy");
    assert!(copy.columns.is_empty());
    assert!(copy.constraints.is_empty());
    assert!(copy.indexes.is_empty());
    assert!(!copy.has_primary_key);
}

#[rstest]
#[case::plain_select("SELECT * FROM orders;")]
#[case::materialized_view("CREATE MATERIALIZED VIEW orders_copy AS SELECT * FROM orders;")]
#[case::view("CREATE VIEW orders_copy AS SELECT * FROM orders;")]
fn statement_that_makes_no_table_registers_none(#[case] statement: &str) {
    let catalog = replay_sql(&[ORDERS, statement]);

    catalog.assert_same_state_as(&replay_sql(&[ORDERS]));
}

#[test]
fn later_statements_change_the_registered_table() {
    let catalog = replay_sql(&[
        ORDERS,
        "CREATE TABLE orders_copy AS SELECT * FROM orders;",
        "ALTER TABLE orders_copy ADD PRIMARY KEY (id);
         ALTER TABLE orders_copy ADD COLUMN note text;
         CREATE INDEX orders_copy_total_idx ON orders_copy (total);",
    ]);

    let copy = catalog.table("orders_copy");
    assert!(copy.has_primary_key);
    assert!(copy.get_column("note").is_some());
    catalog.assert_index_owner("orders_copy_total_idx", "orders_copy");
    catalog.assert_index_owner("orders_copy_pkey", "orders_copy");
}

#[test]
fn schema_qualified_table_is_registered_in_its_schema() {
    let catalog = replay_sql(&["CREATE TABLE audit.orders_copy AS SELECT 1 AS id;"]);

    catalog.assert_table("audit.orders_copy");
    catalog.assert_no_table("orders_copy");
}

#[test]
fn if_not_exists_keeps_the_table_the_catalog_has() {
    let catalog = replay_sql(&[
        ORDERS,
        "CREATE TABLE IF NOT EXISTS orders AS SELECT 1 AS other;",
    ]);

    catalog.assert_same_state_as(&replay_sql(&[ORDERS]));
}

#[rstest]
#[case::create_table_as("CREATE TABLE orders AS SELECT 1 AS other;")]
#[case::select_into("SELECT 1 AS other INTO orders;")]
fn statement_postgres_rejects_keeps_the_table_the_catalog_has(#[case] statement: &str) {
    let catalog = replay_sql(&[ORDERS, statement]);

    catalog.assert_same_state_as(&replay_sql(&[ORDERS]));
}

#[test]
fn table_renamed_away_is_replaced_by_one_made_from_a_query() {
    let catalog = replay_sql(&[
        ORDERS,
        "ALTER TABLE orders RENAME TO orders_old;
         CREATE TABLE orders AS SELECT * FROM orders_old;",
    ]);

    assert!(catalog.table("orders").columns.is_empty());
    assert!(catalog.table("orders_old").has_primary_key);
}

#[test]
fn dropped_table_leaves_the_catalog() {
    let catalog = replay_sql(&[
        ORDERS,
        "SELECT * INTO orders_copy FROM orders;",
        "DROP TABLE orders_copy;",
    ]);

    catalog.assert_no_table("orders_copy");
}
