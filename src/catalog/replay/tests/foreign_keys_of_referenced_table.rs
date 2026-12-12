//! Foreign keys whose referenced table is renamed or dropped. PostgreSQL
//! keeps the key on a renamed table and removes it with a dropped one
//! (`verify/tests/fk/referenced_table_renamed_or_dropped.sql`).

use super::*;

fn foreign_keys(catalog: &Catalog, table: &str) -> Vec<String> {
    catalog
        .table(table)
        .constraints
        .iter()
        .filter_map(|c| match c {
            ConstraintState::ForeignKey {
                name,
                ref_table,
                ref_table_display,
                ..
            } => Some(format!(
                "{name} -> {}.{} shown as {ref_table_display}",
                ref_table.schema, ref_table.name
            )),
            _ => None,
        })
        .collect()
}

const CUSTOMERS_AND_ORDERS: &str = "CREATE TABLE customers (id int PRIMARY KEY);
     CREATE TABLE orders (id int PRIMARY KEY, customer_id int REFERENCES customers (id));";

#[test]
fn rename_of_the_referenced_table_moves_the_foreign_key_to_the_new_name() {
    let catalog = replay_sql(&[
        CUSTOMERS_AND_ORDERS,
        "ALTER TABLE customers RENAME TO clients;",
    ]);

    assert_eq!(
        foreign_keys(&catalog, "orders"),
        ["orders_customer_id_fkey -> public.clients shown as clients"]
    );
}

#[test]
fn rename_keeps_the_schema_a_reference_was_written_with() {
    let catalog = replay_sql(&[
        "CREATE SCHEMA crm;
         CREATE TABLE crm.customers (id int PRIMARY KEY);
         CREATE TABLE orders (id int PRIMARY KEY, customer_id int REFERENCES crm.customers (id));",
        "ALTER TABLE crm.customers RENAME TO clients;",
    ]);

    assert_eq!(
        foreign_keys(&catalog, "orders"),
        ["orders_customer_id_fkey -> crm.clients shown as crm.clients"]
    );
}

#[test]
fn rename_leaves_a_foreign_key_on_a_table_of_that_name_in_another_schema() {
    let catalog = replay_sql(&[
        "CREATE SCHEMA crm;
         CREATE TABLE crm.customers (id int PRIMARY KEY);
         CREATE TABLE customers (id int PRIMARY KEY);
         CREATE TABLE orders (id int PRIMARY KEY, customer_id int REFERENCES crm.customers (id));",
        "ALTER TABLE customers RENAME TO clients;",
    ]);

    assert_eq!(
        foreign_keys(&catalog, "orders"),
        ["orders_customer_id_fkey -> crm.customers shown as crm.customers"]
    );
}

#[test]
fn rename_moves_the_tables_own_self_reference() {
    let catalog = replay_sql(&[
        "CREATE TABLE categories (id int PRIMARY KEY, parent_id int REFERENCES categories (id));",
        "ALTER TABLE categories RENAME TO topics;",
    ]);

    assert_eq!(
        foreign_keys(&catalog, "topics"),
        ["categories_parent_id_fkey -> public.topics shown as topics"]
    );
}

#[test]
fn rejected_rename_leaves_the_foreign_key_on_the_old_name() {
    let catalog = replay_sql(&[
        CUSTOMERS_AND_ORDERS,
        "CREATE TABLE clients (id int);",
        "ALTER TABLE customers RENAME TO clients;",
    ]);

    assert_eq!(
        foreign_keys(&catalog, "orders"),
        ["orders_customer_id_fkey -> public.customers shown as customers"]
    );
}

#[rstest]
#[case::cascade("DROP TABLE customers CASCADE;")]
#[case::without_cascade("DROP TABLE customers;")]
#[case::after_a_rename("ALTER TABLE customers RENAME TO clients; DROP TABLE clients CASCADE;")]
fn drop_of_the_referenced_table_removes_the_foreign_key_and_keeps_its_table(#[case] drop: &str) {
    let catalog = replay_sql(&[CUSTOMERS_AND_ORDERS, drop]);

    let orders = catalog.table("orders");
    assert!(foreign_keys(&catalog, "orders").is_empty());
    assert!(orders.get_column("customer_id").is_some());
    assert!(orders.has_primary_key);
}

#[test]
fn drop_keeps_foreign_keys_on_other_tables() {
    let catalog = replay_sql(&[
        CUSTOMERS_AND_ORDERS,
        "CREATE TABLE regions (id int PRIMARY KEY);
         ALTER TABLE orders ADD COLUMN region_id int REFERENCES regions (id);",
        "DROP TABLE customers CASCADE;",
    ]);

    assert_eq!(
        foreign_keys(&catalog, "orders"),
        ["orders_region_id_fkey -> public.regions shown as regions"]
    );
}

#[test]
fn drop_of_a_table_missing_from_the_catalog_removes_no_foreign_key() {
    let catalog = replay_sql(&[
        CUSTOMERS_AND_ORDERS,
        "DROP TABLE IF EXISTS clients CASCADE;",
    ]);

    assert_eq!(foreign_keys(&catalog, "orders").len(), 1);
}

#[test]
fn drop_of_a_partitioned_parent_removes_the_foreign_keys_on_its_partitions() {
    let catalog = replay_sql(&[
        "CREATE TABLE events (id int, PRIMARY KEY (id)) PARTITION BY RANGE (id);
         CREATE TABLE events_1 PARTITION OF events FOR VALUES FROM (0) TO (100);
         CREATE TABLE notes (id int, event_id int REFERENCES events_1 (id));",
        "DROP TABLE events;",
    ]);

    assert!(foreign_keys(&catalog, "notes").is_empty());
}

#[test]
fn drop_schema_cascade_removes_the_foreign_keys_other_schemas_have_on_its_tables() {
    let catalog = replay_sql(&[
        "CREATE SCHEMA crm;
         CREATE TABLE crm.accounts (id int PRIMARY KEY);
         CREATE TABLE invoices (id int PRIMARY KEY, account_id int REFERENCES crm.accounts (id));",
        "DROP SCHEMA crm CASCADE;",
    ]);

    assert!(foreign_keys(&catalog, "invoices").is_empty());
    assert!(catalog.table("invoices").get_column("account_id").is_some());
}

#[test]
fn freed_foreign_key_name_is_generated_again() {
    let catalog = replay_sql(&[
        CUSTOMERS_AND_ORDERS,
        "DROP TABLE customers CASCADE;",
        "CREATE TABLE customers (id int PRIMARY KEY);
         ALTER TABLE orders ADD FOREIGN KEY (customer_id) REFERENCES customers (id);",
    ]);

    assert_eq!(
        foreign_keys(&catalog, "orders"),
        ["orders_customer_id_fkey -> public.customers shown as customers"]
    );
}
