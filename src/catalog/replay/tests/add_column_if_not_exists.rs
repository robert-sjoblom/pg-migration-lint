//! `ALTER TABLE ... ADD COLUMN IF NOT EXISTS` of a column the table has.
//! PostgreSQL skips the subcommand, inline constraints included
//! (`verify/tests/other/add_column_if_not_exists.sql`), so replay adds
//! nothing.

use super::*;

const TABLES: &str = "CREATE TABLE customers (id bigint PRIMARY KEY);
     CREATE TABLE orders (id bigint, customer_id bigint, code text);";

fn column_types(catalog: &Catalog, table: &str) -> Vec<String> {
    catalog
        .table(table)
        .columns
        .iter()
        .map(|c| format!("{} {}", c.name, c.type_name.name))
        .collect()
}

fn constraint_names(catalog: &Catalog, table: &str) -> Vec<String> {
    catalog
        .table(table)
        .constraints
        .iter()
        .map(|c| c.name().to_string())
        .collect()
}

#[rstest]
#[case::foreign_key("customer_id int NOT NULL DEFAULT 0 REFERENCES customers (id)")]
#[case::unique_and_check("code varchar(10) UNIQUE CHECK (code <> '')")]
#[case::primary_key("id int PRIMARY KEY")]
fn existing_column_keeps_its_definition_and_gains_no_constraint(#[case] column: &str) {
    let before = replay_sql(&[TABLES]);

    let after = replay_sql(&[
        TABLES,
        &format!("ALTER TABLE orders ADD COLUMN IF NOT EXISTS {column};"),
    ]);

    after.assert_same_state_as(&before);
}

#[test]
fn other_subcommands_of_the_statement_are_applied() {
    let catalog = replay_sql(&[
        TABLES,
        "ALTER TABLE orders
             ADD COLUMN IF NOT EXISTS code varchar(10) UNIQUE,
             ADD COLUMN note text,
             ADD CONSTRAINT orders_id_check CHECK (id > 0);",
    ]);

    assert_eq!(
        column_types(&catalog, "orders"),
        ["id int8", "customer_id int8", "code text", "note text"]
    );
    assert_eq!(constraint_names(&catalog, "orders"), ["orders_id_check"]);
    catalog.assert_index_unregistered("orders_code_key");
}

#[test]
fn missing_column_is_added_with_its_constraints() {
    let catalog = replay_sql(&[
        TABLES,
        "ALTER TABLE orders ADD COLUMN IF NOT EXISTS region_id bigint REFERENCES customers (id);",
    ]);

    assert_eq!(
        column_types(&catalog, "orders"),
        ["id int8", "customer_id int8", "code text", "region_id int8"]
    );
    assert_eq!(
        constraint_names(&catalog, "orders"),
        ["orders_region_id_fkey"]
    );
}

#[test]
fn column_dropped_in_the_same_statement_is_added_again() {
    let catalog = replay_sql(&[
        TABLES,
        "ALTER TABLE orders DROP COLUMN code, ADD COLUMN IF NOT EXISTS code varchar(10) UNIQUE;",
    ]);

    assert_eq!(
        column_types(&catalog, "orders"),
        ["id int8", "customer_id int8", "code varchar"]
    );
    assert_eq!(constraint_names(&catalog, "orders"), ["orders_code_key"]);
    catalog.assert_index_owner("orders_code_key", "orders");
}

#[test]
fn second_add_of_one_new_column_in_a_statement_is_skipped() {
    let catalog = replay_sql(&[
        TABLES,
        "ALTER TABLE orders
             ADD COLUMN IF NOT EXISTS region int,
             ADD COLUMN IF NOT EXISTS region text REFERENCES customers (id);",
    ]);

    assert_eq!(
        column_types(&catalog, "orders"),
        ["id int8", "customer_id int8", "code text", "region int4"]
    );
    assert!(constraint_names(&catalog, "orders").is_empty());
}

#[test]
fn skipped_inline_constraint_leaves_its_generated_name_free() {
    let catalog = replay_sql(&[
        TABLES,
        "ALTER TABLE orders ADD COLUMN IF NOT EXISTS code text CHECK (code <> '');",
        "ALTER TABLE orders ADD CHECK (code <> 'none');",
    ]);

    assert_eq!(constraint_names(&catalog, "orders"), ["orders_code_check"]);
}
