//! `CREATE TABLE x (LIKE y ...)` copies the source's columns, and with
//! `INCLUDING INDEXES` or `INCLUDING ALL` its indexes and the PRIMARY KEY and
//! UNIQUE constraints behind them, under the names PostgreSQL generates
//! (`verify/tests/naming/like_including_indexes.sql`).

use rstest::rstest;

use super::replay_sql;
use crate::catalog::builder::CatalogAssertions;
use crate::catalog::types::{Catalog, TableState};

const SOURCE: &str = "CREATE TABLE customers (id bigint PRIMARY KEY);
    CREATE TABLE orders (
        id bigint,
        code text NOT NULL,
        status text DEFAULT 'new',
        customer_id bigint REFERENCES customers (id),
        CONSTRAINT orders_primary PRIMARY KEY (id),
        CONSTRAINT orders_code_unique UNIQUE (code)
    );
    CREATE INDEX orders_by_status ON orders (status DESC);";

fn copy_made_with(like_clause: &str) -> Catalog {
    replay_sql(&[
        SOURCE,
        &format!("CREATE TABLE orders_copy ({like_clause});"),
    ])
}

fn sorted_index_names(table: &TableState) -> Vec<&str> {
    let mut names: Vec<&str> = table.indexes.iter().map(|idx| idx.name.as_str()).collect();
    names.sort_unstable();
    names
}

fn sorted_constraint_names(table: &TableState) -> Vec<&str> {
    let mut names: Vec<&str> = table.constraints.iter().map(|c| c.name()).collect();
    names.sort_unstable();
    names
}

#[rstest]
#[case::no_options("LIKE orders")]
#[case::including_defaults("LIKE orders INCLUDING DEFAULTS")]
#[case::including_all_excluding_indexes("LIKE orders INCLUDING ALL EXCLUDING INDEXES")]
fn like_without_indexes_copies_columns_and_not_null_only(#[case] like_clause: &str) {
    let catalog = copy_made_with(like_clause);
    let copy = catalog.table("orders_copy");

    let columns: Vec<&str> = copy.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(columns, ["id", "code", "status", "customer_id"]);
    assert!(!copy.columns[1].nullable);
    assert!(copy.columns[2].nullable);
    assert!(!copy.has_primary_key);
    assert!(copy.indexes.is_empty(), "got {:?}", copy.indexes);
    assert!(copy.constraints.is_empty(), "got {:?}", copy.constraints);
}

#[rstest]
#[case::including_indexes("LIKE orders INCLUDING INDEXES")]
#[case::including_all("LIKE orders INCLUDING ALL")]
fn like_including_indexes_copies_them_under_generated_names(#[case] like_clause: &str) {
    let catalog = copy_made_with(like_clause);
    let copy = catalog.table("orders_copy");

    assert!(copy.has_primary_key);
    assert_eq!(
        sorted_constraint_names(copy),
        ["orders_copy_code_key", "orders_copy_pkey"]
    );
    assert_eq!(
        sorted_index_names(copy),
        [
            "orders_copy_code_key",
            "orders_copy_pkey",
            "orders_copy_status_idx"
        ]
    );
    catalog.assert_index_owner("orders_copy_pkey", "orders_copy");
    catalog.assert_index_owner("orders_copy_status_idx", "orders_copy");
    catalog.assert_index_owner("orders_primary", "orders");

    let by_status = copy
        .indexes
        .iter()
        .find(|idx| idx.name == "orders_copy_status_idx");
    assert!(by_status.is_some_and(|idx| idx.key_options_at(0).descending));
}

#[rstest]
#[case::no_options("LIKE orders", false)]
#[case::including_indexes("LIKE orders INCLUDING INDEXES", false)]
#[case::including_defaults("LIKE orders INCLUDING DEFAULTS", true)]
#[case::including_all("LIKE orders INCLUDING ALL", true)]
fn like_copies_defaults_only_when_asked(#[case] like_clause: &str, #[case] has_default: bool) {
    let catalog = copy_made_with(like_clause);
    let status = &catalog.table("orders_copy").columns[2];

    assert_eq!(status.has_default, has_default);
    assert_eq!(status.default_expr.is_some(), has_default);
}

#[test]
fn like_of_a_table_the_catalog_does_not_have_gives_only_the_written_columns() {
    let catalog = replay_sql(&["CREATE TABLE copy (extra int, LIKE elsewhere INCLUDING ALL);"]);
    let copy = catalog.table("copy");

    let columns: Vec<&str> = copy.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(columns, ["extra"]);
    assert!(!copy.has_primary_key);
}

#[test]
fn like_leaves_the_source_table_as_it_was() {
    let catalog = copy_made_with("LIKE orders INCLUDING ALL");
    let expected = replay_sql(&[SOURCE]);

    assert_eq!(
        sorted_index_names(catalog.table("orders")),
        sorted_index_names(expected.table("orders"))
    );
    assert_eq!(
        sorted_constraint_names(catalog.table("orders")),
        sorted_constraint_names(expected.table("orders"))
    );
}
