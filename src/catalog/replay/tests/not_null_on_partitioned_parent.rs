//! `DROP NOT NULL` and `SET NOT NULL` on a partitioned table change the
//! column in every partition under it, unless the statement says `ONLY`
//! (`verify/tests/other/drop_not_null_on_partitioned_parent.sql`).

use rstest::rstest;

use super::replay_sql;
use crate::catalog::Catalog;
use crate::catalog::builder::CatalogAssertions;

const PARENT_WITH_TWO_LEVELS: &str = "
    CREATE TABLE parent (id int NOT NULL, v text NOT NULL, w text NOT NULL) PARTITION BY RANGE (id);
    CREATE TABLE child PARTITION OF parent FOR VALUES FROM (0) TO (10);
    CREATE TABLE sub_parent PARTITION OF parent FOR VALUES FROM (10) TO (20) PARTITION BY RANGE (id);
    CREATE TABLE grandchild PARTITION OF sub_parent FOR VALUES FROM (10) TO (20);";

fn tables_with_nullable_v(catalog: &Catalog) -> Vec<&'static str> {
    ["parent", "child", "sub_parent", "grandchild", "other"]
        .into_iter()
        .filter(|table| {
            catalog
                .get_table(&crate::catalog::builder::rel(table))
                .and_then(|state| state.get_column("v"))
                .is_some_and(|column| column.nullable)
        })
        .collect()
}

#[test]
fn drop_not_null_on_a_partitioned_table_makes_the_column_nullable_in_its_partition() {
    let catalog = replay_sql(&[
        "CREATE TABLE parent (id int NOT NULL, v text NOT NULL) PARTITION BY RANGE (id);
         CREATE TABLE child PARTITION OF parent FOR VALUES FROM (0) TO (10);",
        "ALTER TABLE parent ALTER COLUMN v DROP NOT NULL;",
    ]);

    catalog.assert_partition_children("parent", &["child"]);
    assert_eq!(tables_with_nullable_v(&catalog), ["parent", "child"]);
    assert!(!catalog.table("child").columns[0].nullable);
}

#[test]
fn drop_not_null_on_a_partitioned_table_reaches_the_partitions_two_levels_down() {
    let catalog = replay_sql(&[
        PARENT_WITH_TWO_LEVELS,
        "ALTER TABLE parent ALTER COLUMN v DROP NOT NULL;",
    ]);

    assert_eq!(
        tables_with_nullable_v(&catalog),
        ["parent", "child", "sub_parent", "grandchild"]
    );
    for table in ["parent", "child", "sub_parent", "grandchild"] {
        let w = catalog.table(table).get_column("w").map(|w| w.nullable);
        assert_eq!(w, Some(false), "column w of {table}");
    }
}

#[test]
fn drop_not_null_on_a_partitioned_partition_leaves_the_tables_above_and_beside_it() {
    let catalog = replay_sql(&[
        PARENT_WITH_TWO_LEVELS,
        "ALTER TABLE sub_parent ALTER COLUMN v DROP NOT NULL;",
    ]);

    assert_eq!(
        tables_with_nullable_v(&catalog),
        ["sub_parent", "grandchild"]
    );
}

#[test]
fn drop_not_null_with_only_changes_the_partitioned_table_alone() {
    let catalog = replay_sql(&[
        PARENT_WITH_TWO_LEVELS,
        "ALTER TABLE ONLY parent ALTER COLUMN v DROP NOT NULL;",
    ]);

    assert_eq!(tables_with_nullable_v(&catalog), ["parent"]);
}

#[test]
fn drop_not_null_on_a_partitioned_table_leaves_a_partition_detached_before() {
    let catalog = replay_sql(&[
        PARENT_WITH_TWO_LEVELS,
        "ALTER TABLE parent DETACH PARTITION child;",
        "ALTER TABLE parent ALTER COLUMN v DROP NOT NULL;",
    ]);

    assert_eq!(
        tables_with_nullable_v(&catalog),
        ["parent", "sub_parent", "grandchild"]
    );
}

#[test]
fn drop_not_null_on_a_partitioned_table_leaves_a_table_attached_afterwards() {
    let catalog = replay_sql(&[
        PARENT_WITH_TWO_LEVELS,
        "ALTER TABLE parent ALTER COLUMN v DROP NOT NULL;",
        "CREATE TABLE other (id int NOT NULL, v text NOT NULL, w text NOT NULL);
         ALTER TABLE parent ATTACH PARTITION other FOR VALUES FROM (20) TO (30);",
    ]);

    catalog.assert_partition_children("parent", &["child", "sub_parent", "other"]);
    assert_eq!(
        tables_with_nullable_v(&catalog),
        ["parent", "child", "sub_parent", "grandchild"]
    );
}

#[test]
fn drop_not_null_on_a_key_column_of_a_partitioned_table_changes_no_partition() {
    let catalog = replay_sql(&[
        "CREATE TABLE parent (v int, PRIMARY KEY (v)) PARTITION BY RANGE (v);
         CREATE TABLE child PARTITION OF parent FOR VALUES FROM (0) TO (10);",
        "ALTER TABLE parent ALTER COLUMN v DROP NOT NULL;",
    ]);

    assert_eq!(tables_with_nullable_v(&catalog), Vec::<&str>::new());
}

#[rstest]
#[case::set_not_null("ALTER TABLE parent ALTER COLUMN v SET NOT NULL;")]
#[case::add_not_null("ALTER TABLE parent ADD NOT NULL v;")]
fn set_not_null_on_a_partitioned_table_makes_the_column_not_null_in_every_partition(
    #[case] set_not_null: &str,
) {
    let catalog = replay_sql(&[
        PARENT_WITH_TWO_LEVELS,
        "ALTER TABLE parent ALTER COLUMN v DROP NOT NULL;",
        set_not_null,
    ]);

    assert_eq!(tables_with_nullable_v(&catalog), Vec::<&str>::new());
}

#[test]
fn set_not_null_with_only_changes_the_partitioned_table_alone() {
    let catalog = replay_sql(&[
        PARENT_WITH_TWO_LEVELS,
        "ALTER TABLE parent ALTER COLUMN v DROP NOT NULL;",
        "ALTER TABLE ONLY parent ALTER COLUMN v SET NOT NULL;",
    ]);

    assert_eq!(
        tables_with_nullable_v(&catalog),
        ["child", "sub_parent", "grandchild"]
    );
}

#[rstest]
#[case::drop_written_first(
    "ALTER TABLE parent ALTER COLUMN v DROP NOT NULL, ALTER COLUMN v SET NOT NULL;"
)]
#[case::set_written_first(
    "ALTER TABLE parent ALTER COLUMN v SET NOT NULL, ALTER COLUMN v DROP NOT NULL;"
)]
fn drop_and_set_not_null_in_one_statement_leave_the_partitions_nullable_as_postgresql_14_to_17_do(
    #[case] statement: &str,
) {
    let catalog = replay_sql(&[PARENT_WITH_TWO_LEVELS, statement]);

    let partitions: Vec<&str> = tables_with_nullable_v(&catalog)
        .into_iter()
        .filter(|table| *table != "parent")
        .collect();
    assert_eq!(partitions, ["child", "sub_parent", "grandchild"]);
}
