//! A primary key makes its columns NOT NULL however it is written, and they
//! stay NOT NULL when the key is dropped
//! (`verify/tests/other/implicit_not_null.sql`).

use rstest::rstest;

use super::replay_sql;
use crate::catalog::Catalog;
use crate::catalog::builder::CatalogAssertions;

fn nullable_columns(catalog: &Catalog, table: &str) -> Vec<String> {
    catalog
        .table(table)
        .columns
        .iter()
        .filter(|column| column.nullable)
        .map(|column| column.name.clone())
        .collect()
}

#[rstest]
#[case::table_level_key_in_create_table(&["CREATE TABLE t (a int, b int, v text, PRIMARY KEY (a, b));"])]
#[case::named_table_level_key_in_create_table(&[
    "CREATE TABLE t (a int, b int, v text, CONSTRAINT t_pk PRIMARY KEY (a, b));",
])]
#[case::add_primary_key(&[
    "CREATE TABLE t (a int, b int, v text);",
    "ALTER TABLE t ADD PRIMARY KEY (a, b);",
])]
#[case::add_named_primary_key(&[
    "CREATE TABLE t (a int, b int, v text);",
    "ALTER TABLE t ADD CONSTRAINT t_pk PRIMARY KEY (a, b);",
])]
#[case::add_primary_key_using_index(&[
    "CREATE TABLE t (a int, b int, v text);",
    "CREATE UNIQUE INDEX t_a_b_idx ON t (a, b);",
    "ALTER TABLE t ADD CONSTRAINT t_pk PRIMARY KEY USING INDEX t_a_b_idx;",
])]
#[case::add_primary_key_using_index_with_an_included_column(&[
    "CREATE TABLE t (a int, b int, v text);",
    "CREATE UNIQUE INDEX t_a_b_idx ON t (a, b) INCLUDE (v);",
    "ALTER TABLE t ADD PRIMARY KEY USING INDEX t_a_b_idx;",
])]
#[case::table_level_key_with_an_included_column(&[
    "CREATE TABLE t (a int, b int, v text, PRIMARY KEY (a, b) INCLUDE (v));",
])]
#[case::primary_key_dropped_again(&[
    "CREATE TABLE t (a int, b int, v text, PRIMARY KEY (a, b));",
    "ALTER TABLE t DROP CONSTRAINT t_pkey;",
])]
#[case::added_primary_key_dropped_again(&[
    "CREATE TABLE t (a int, b int, v text);",
    "ALTER TABLE t ADD PRIMARY KEY (a, b);",
    "ALTER TABLE t DROP CONSTRAINT t_pkey;",
])]
#[case::drop_not_null_on_a_primary_key_column(&[
    "CREATE TABLE t (a int, b int, v text, PRIMARY KEY (a, b));",
    "ALTER TABLE t ALTER COLUMN a DROP NOT NULL;",
    "ALTER TABLE t ALTER COLUMN b DROP NOT NULL;",
])]
#[case::drop_not_null_on_a_column_of_a_key_added_using_index(&[
    "CREATE TABLE t (a int, b int, v text);",
    "CREATE UNIQUE INDEX t_a_b_idx ON t (a, b);",
    "ALTER TABLE t ADD PRIMARY KEY USING INDEX t_a_b_idx;",
    "ALTER TABLE t ALTER COLUMN b DROP NOT NULL;",
])]
#[case::drop_not_null_on_a_renamed_primary_key_column(&[
    "CREATE TABLE t (x int, b int, v text, PRIMARY KEY (x, b));",
    "ALTER TABLE t RENAME COLUMN x TO a;",
    "ALTER TABLE t ALTER COLUMN a DROP NOT NULL;",
])]
#[case::key_swapped_onto_a_new_index(&[
    "CREATE TABLE t (a int, b int, v text, PRIMARY KEY (a, b));",
    "CREATE UNIQUE INDEX t_pkey_new ON t (a, b);",
    "ALTER TABLE t DROP CONSTRAINT t_pkey, ADD CONSTRAINT t_pkey PRIMARY KEY USING INDEX t_pkey_new;",
])]
#[case::drop_not_null_in_the_statement_that_adds_the_key(&[
    "CREATE TABLE t (a int NOT NULL, b int NOT NULL, v text);",
    "ALTER TABLE t ALTER COLUMN a DROP NOT NULL, ADD PRIMARY KEY (a, b);",
])]
fn primary_key_columns_are_not_null(#[case] migrations: &[&str]) {
    let catalog = replay_sql(migrations);

    assert_eq!(nullable_columns(&catalog, "t"), ["v"]);
}

#[rstest]
#[case::in_a_later_statement(&[
    "CREATE TABLE t (a int, b int, PRIMARY KEY (a, b));",
    "ALTER TABLE t DROP CONSTRAINT t_pkey;",
    "ALTER TABLE t ALTER COLUMN a DROP NOT NULL;",
])]
#[case::in_the_statement_that_drops_the_key(&[
    "CREATE TABLE t (a int, b int, PRIMARY KEY (a, b));",
    "ALTER TABLE t DROP CONSTRAINT t_pkey, ALTER COLUMN a DROP NOT NULL;",
])]
fn drop_not_null_makes_a_column_of_a_dropped_primary_key_nullable(#[case] migrations: &[&str]) {
    let catalog = replay_sql(migrations);

    assert_eq!(nullable_columns(&catalog, "t"), ["a"]);
}

#[test]
fn drop_not_null_on_a_column_outside_the_primary_key_makes_it_nullable() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int, b int NOT NULL, PRIMARY KEY (a));",
        "ALTER TABLE t ALTER COLUMN b DROP NOT NULL;",
    ]);

    assert_eq!(nullable_columns(&catalog, "t"), ["b"]);
}

#[test]
fn using_index_the_catalog_does_not_have_marks_no_column() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int, b int);",
        "ALTER TABLE t ADD PRIMARY KEY USING INDEX made_outside_migrations_idx;",
    ]);

    assert_eq!(nullable_columns(&catalog, "t"), ["a", "b"]);
}

#[rstest]
#[case::key_on_the_parent(&[
    "CREATE TABLE p (a int, v text, PRIMARY KEY (a)) PARTITION BY RANGE (a);",
    "CREATE TABLE p1 PARTITION OF p FOR VALUES FROM (0) TO (10);",
])]
#[case::key_added_to_the_parent_before_the_partition(&[
    "CREATE TABLE p (a int, v text) PARTITION BY RANGE (a);",
    "ALTER TABLE p ADD PRIMARY KEY (a);",
    "CREATE TABLE p1 PARTITION OF p FOR VALUES FROM (0) TO (10);",
])]
#[case::key_of_the_partition_itself(&[
    "CREATE TABLE p (a int, v text) PARTITION BY RANGE (a);",
    "CREATE TABLE p1 PARTITION OF p (PRIMARY KEY (a)) FOR VALUES FROM (0) TO (10);",
])]
fn partition_has_its_primary_key_columns_not_null(#[case] migrations: &[&str]) {
    let catalog = replay_sql(migrations);

    assert_eq!(nullable_columns(&catalog, "p1"), ["v"]);
}
