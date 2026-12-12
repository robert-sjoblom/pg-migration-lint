//! A temporary table lives in its session's `pg_temp` schema, so it takes
//! no name from a permanent relation, and it is gone when the unit that
//! created it ends.

use rstest::rstest;

use super::{replay_sql, steps_from_sql};
use crate::catalog::builder::{CatalogAssertions, TEST_DEFAULT_SCHEMA};
use crate::catalog::replay::{apply, apply_statements};
use crate::catalog::types::Catalog;

const ORDERS_WITH_AN_INDEX: &str = "
    CREATE TABLE orders (id bigint PRIMARY KEY, a int);
    CREATE INDEX orders_a_idx ON orders (a);";

fn index_names(catalog: &Catalog, table: &str) -> Vec<String> {
    let mut names: Vec<String> = catalog
        .table(table)
        .indexes
        .iter()
        .map(|idx| idx.name.clone())
        .collect();
    names.sort_unstable();
    names
}

#[rstest]
#[case::temp("CREATE TEMP TABLE stage (id bigint PRIMARY KEY);")]
#[case::temporary_on_commit_drop("CREATE TEMPORARY TABLE stage (id bigint) ON COMMIT DROP;")]
#[case::with_an_index(
    "CREATE TEMP TABLE stage (id bigint);
     CREATE INDEX stage_idx ON stage (id);"
)]
#[case::renamed(
    "CREATE TEMP TABLE staging (id bigint);
     ALTER TABLE staging RENAME TO stage;"
)]
#[case::written_in_pg_temp("CREATE TABLE pg_temp.stage (id bigint);")]
fn temporary_table_is_gone_after_the_unit_that_created_it(#[case] unit: &str) {
    let expected = replay_sql(&[ORDERS_WITH_AN_INDEX]);

    let catalog = replay_sql(&[ORDERS_WITH_AN_INDEX, unit]);

    catalog.assert_same_state_as(&expected);
}

#[test]
fn temporary_table_is_in_the_catalog_until_its_unit_ends() {
    let mut catalog = Catalog::new();
    let units = steps_from_sql(
        &["CREATE TEMP TABLE stage (id bigint);
           CREATE INDEX stage_idx ON stage (id);"],
        TEST_DEFAULT_SCHEMA,
    );

    apply_statements(&mut catalog, &units[0]);

    catalog.assert_table("pg_temp.stage");
    catalog.assert_no_table("stage");
    catalog.assert_index_owner("pg_temp.stage_idx", "pg_temp.stage");
    catalog.assert_index_unregistered("stage_idx");

    apply(&mut catalog, &units[0]);

    catalog.assert_same_state_as(&Catalog::new());
}

#[test]
fn unlogged_table_stays_after_the_unit_that_created_it() {
    let catalog = replay_sql(&["CREATE UNLOGGED TABLE spool (id bigint);
          CREATE INDEX spool_idx ON spool (id);"]);

    catalog.assert_table("spool");
    catalog.assert_index_owner("spool_idx", "spool");
}

#[test]
fn temporary_table_named_as_a_permanent_table_leaves_it_as_it_was() {
    let expected = replay_sql(&[ORDERS_WITH_AN_INDEX]);

    let catalog = replay_sql(&[
        ORDERS_WITH_AN_INDEX,
        "CREATE TEMP TABLE orders (ref text);
         CREATE INDEX orders_a_idx ON orders (ref);
         ALTER TABLE orders ADD COLUMN b int;
         ALTER TABLE orders RENAME COLUMN ref TO reference;
         DROP INDEX orders_a_idx;
         DROP TABLE orders;",
    ]);

    catalog.assert_same_state_as(&expected);
}

#[test]
fn statement_after_the_temporary_table_is_dropped_reaches_the_permanent_table_again() {
    let catalog = replay_sql(&[
        ORDERS_WITH_AN_INDEX,
        "CREATE TEMP TABLE orders (ref text);
         DROP TABLE orders;
         ALTER TABLE orders ADD COLUMN b int;",
    ]);

    assert!(catalog.table("orders").get_column("b").is_some());
}

#[test]
fn statement_in_a_later_unit_reaches_the_permanent_table_the_temporary_one_shadowed() {
    let catalog = replay_sql(&[
        ORDERS_WITH_AN_INDEX,
        "CREATE TEMP TABLE orders (ref text);",
        "ALTER TABLE orders ADD COLUMN b int;
         CREATE INDEX orders_b_idx ON orders (b);",
    ]);

    assert!(catalog.table("orders").get_column("b").is_some());
    assert_eq!(
        index_names(&catalog, "orders"),
        ["orders_a_idx", "orders_b_idx", "orders_pkey"]
    );
}

#[test]
fn permanent_table_created_while_a_temporary_table_has_its_name_is_kept() {
    let catalog = replay_sql(&["CREATE TEMP TABLE orders (ref text);
          CREATE TABLE public.orders (id bigint PRIMARY KEY);"]);

    assert!(catalog.table("orders").get_column("id").is_some());
    catalog.assert_no_table("pg_temp.orders");
}

#[test]
fn temporary_index_named_as_a_permanent_index_leaves_it_registered() {
    let catalog = replay_sql(&[
        ORDERS_WITH_AN_INDEX,
        "CREATE TEMP TABLE stage (a int);
         CREATE INDEX orders_a_idx ON stage (a);",
    ]);

    catalog.assert_index_owner("orders_a_idx", "orders");
}

#[test]
fn permanent_index_named_as_an_earlier_units_temporary_index_is_created() {
    let catalog = replay_sql(&[
        ORDERS_WITH_AN_INDEX,
        "CREATE TEMP TABLE stage (a int);
         CREATE INDEX stage_idx ON stage (a);",
        "CREATE INDEX stage_idx ON orders (a);",
    ]);

    catalog.assert_index_owner("stage_idx", "orders");
}

#[test]
fn generated_index_name_on_a_temporary_table_ignores_permanent_names() {
    let mut catalog = replay_sql(&["CREATE TABLE stage_a_idx (id bigint);"]);
    let units = steps_from_sql(
        &["CREATE TEMP TABLE stage (a int);
           CREATE INDEX ON stage (a);"],
        TEST_DEFAULT_SCHEMA,
    );

    apply_statements(&mut catalog, &units[0]);

    assert_eq!(index_names(&catalog, "pg_temp.stage"), ["stage_a_idx"]);
}

fn open_session_after(history: &str, unit: &str) -> Catalog {
    let mut catalog = replay_sql(&[history]);
    let units = steps_from_sql(&[unit], TEST_DEFAULT_SCHEMA);
    apply_statements(&mut catalog, &units[0]);
    catalog
}

#[test]
fn temporary_table_renamed_onto_a_permanent_tables_name_is_renamed_and_leaves_that_table_as_it_was()
{
    let catalog = open_session_after(
        ORDERS_WITH_AN_INDEX,
        "CREATE TEMP TABLE stage (ref text);
         ALTER TABLE stage RENAME TO orders;",
    );

    catalog.assert_no_table("pg_temp.stage");
    assert!(catalog.table("pg_temp.orders").get_column("ref").is_some());
    assert!(catalog.table("orders").get_column("ref").is_none());
    assert_eq!(
        index_names(&catalog, "orders"),
        ["orders_a_idx", "orders_pkey"]
    );
}

#[test]
fn second_temporary_table_of_a_name_in_one_unit_replaces_the_first() {
    let catalog = open_session_after(
        ORDERS_WITH_AN_INDEX,
        "CREATE TEMP TABLE stage (id bigint);
         CREATE INDEX stage_idx ON stage (id);
         CREATE TEMP TABLE stage (ref text);",
    );

    let stage = catalog.table("pg_temp.stage");
    assert!(stage.get_column("ref").is_some());
    assert!(stage.get_column("id").is_none());
    assert_eq!(index_names(&catalog, "pg_temp.stage"), Vec::<String>::new());
    catalog.assert_index_unregistered("pg_temp.stage_idx");
}

#[test]
fn drop_index_of_a_temporary_index_named_as_a_permanent_constraints_index_drops_the_temporary_one()
{
    let catalog = open_session_after(
        ORDERS_WITH_AN_INDEX,
        "CREATE TEMP TABLE stage (a int);
         CREATE INDEX orders_pkey ON stage (a);
         DROP INDEX orders_pkey;",
    );

    assert_eq!(index_names(&catalog, "pg_temp.stage"), Vec::<String>::new());
    catalog.assert_index_unregistered("pg_temp.orders_pkey");
    catalog.assert_index_owner("orders_pkey", "orders");
    assert!(catalog.table("orders").has_primary_key);
}
