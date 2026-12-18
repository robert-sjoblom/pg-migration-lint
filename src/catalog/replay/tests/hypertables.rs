//! TimescaleDB hypertables: `create_hypertable` calls and
//! `CREATE TABLE ... WITH (tsdb.hypertable)`.

use rstest::rstest;

use super::{replay_sql, replayed_on, steps_from_sql};
use crate::catalog::builder::{CatalogAssertions, CatalogBuilder, rel};
use crate::catalog::replay::apply;
use crate::catalog::types::Catalog;

#[test]
fn table_is_no_hypertable_until_a_statement_makes_it_one() {
    let catalog = replay_sql(&["CREATE TABLE metrics (at timestamptz NOT NULL);"]);

    assert!(!catalog.table("metrics").is_hypertable);
}

#[rstest]
#[case::call_in_the_same_file(&[
    "CREATE TABLE metrics (at timestamptz NOT NULL); SELECT create_hypertable('metrics', 'at');",
])]
#[case::call_in_a_later_file(&[
    "CREATE TABLE metrics (at timestamptz NOT NULL);",
    "SELECT create_hypertable('metrics', by_range('at'), migrate_data => true);",
])]
#[case::created_with_the_option(&[
    "CREATE TABLE metrics (at timestamptz NOT NULL) WITH (tsdb.hypertable);",
])]
fn table_made_a_hypertable_is_marked(#[case] history: &[&str]) {
    let catalog = replay_sql(history);

    assert!(catalog.table("metrics").is_hypertable);
}

#[test]
fn create_hypertable_changes_nothing_else_about_the_table() {
    let history = "CREATE TABLE metrics (at timestamptz NOT NULL, device_id bigint);
                   CREATE INDEX metrics_device_id_idx ON metrics (device_id);";
    let mut expected = replay_sql(&[history]);
    expected.update_table(&rel("metrics"), |table| {
        table.is_hypertable = true;
    });

    let catalog = replay_sql(&[history, "SELECT create_hypertable('metrics', 'at');"]);

    catalog.assert_same_state_as(&expected);
}

#[test]
fn unqualified_name_in_the_call_is_resolved_against_the_default_schema() {
    let mut catalog = Catalog::new();
    for unit in steps_from_sql(
        &[
            "CREATE TABLE metrics (at timestamptz NOT NULL);
             CREATE TABLE public.metrics (at timestamptz NOT NULL);",
            "SELECT create_hypertable('metrics', 'at');",
        ],
        "telemetry",
    ) {
        apply(&mut catalog, &unit);
    }

    assert!(catalog.table("telemetry.metrics").is_hypertable);
    assert!(!catalog.table("public.metrics").is_hypertable);
}

#[test]
fn schema_and_case_of_the_name_in_the_call_pick_the_table() {
    let catalog = replay_sql(&[
        "CREATE TABLE metrics (at timestamptz NOT NULL);
         CREATE TABLE \"Metrics\" (at timestamptz NOT NULL);
         CREATE TABLE audit.metrics (at timestamptz NOT NULL);
         CREATE TABLE audit.\"Metrics\" (at timestamptz NOT NULL);",
        "SELECT create_hypertable('audit.\"Metrics\"', 'at'), create_hypertable('METRICS', 'at');",
    ]);

    assert!(catalog.table("metrics").is_hypertable);
    assert!(catalog.table("audit.Metrics").is_hypertable);
    assert!(!catalog.table("Metrics").is_hypertable);
    assert!(!catalog.table("audit.metrics").is_hypertable);
}

#[rstest]
#[case::table_the_catalog_does_not_know("SELECT create_hypertable('readings', 'at');")]
#[case::table_from_a_variable("SELECT create_hypertable(table_name, 'at') FROM to_convert;")]
#[case::drop_chunks("SELECT drop_chunks('metrics', INTERVAL '3 months');")]
#[case::add_dimension("SELECT add_dimension('metrics', by_hash('device_id', 4));")]
#[case::add_retention_policy("SELECT add_retention_policy('metrics', INTERVAL '1 year');")]
fn statement_that_makes_no_known_table_a_hypertable_changes_nothing(#[case] statement: &str) {
    let before = CatalogBuilder::new()
        .table("metrics", |t| {
            t.column("at", "timestamptz", false)
                .column("device_id", "bigint", true);
        })
        .build();

    let after = replayed_on(&before, statement);

    after.assert_same_state_as(&before);
    after.assert_no_table("readings");
}

#[test]
fn create_hypertable_of_a_relation_made_from_a_query_creates_no_table() {
    let catalog = replay_sql(&[
        "CREATE TABLE metrics_copy AS SELECT now() AS at;",
        "SELECT create_hypertable('metrics_copy', 'at', migrate_data => true);",
    ]);

    catalog.assert_no_table("metrics_copy");
}

#[test]
fn renamed_hypertable_stays_one_under_its_new_name() {
    let catalog = replay_sql(&[
        "CREATE TABLE metrics (at timestamptz NOT NULL);",
        "SELECT create_hypertable('metrics', 'at');",
        "ALTER TABLE metrics RENAME TO readings;",
    ]);

    catalog.assert_no_table("metrics");
    assert!(catalog.table("readings").is_hypertable);
}

#[rstest]
#[case::plain_create("CREATE TABLE metrics (at timestamptz NOT NULL);")]
#[case::create_if_not_exists("CREATE TABLE IF NOT EXISTS metrics (at timestamptz NOT NULL);")]
fn table_created_again_after_its_hypertable_was_dropped_is_an_ordinary_table(
    #[case] create_again: &str,
) {
    let catalog = replay_sql(&[
        "CREATE TABLE metrics (at timestamptz NOT NULL);",
        "SELECT create_hypertable('metrics', 'at');",
        "DROP TABLE metrics;",
        create_again,
    ]);

    assert!(!catalog.table("metrics").is_hypertable);
}

#[test]
fn plain_create_table_that_overwrites_a_hypertable_leaves_an_ordinary_table() {
    let catalog = replay_sql(&[
        "CREATE TABLE metrics (at timestamptz NOT NULL);",
        "SELECT create_hypertable('metrics', 'at');",
        "CREATE TABLE metrics (at timestamptz NOT NULL, reading numeric);",
    ]);

    assert!(!catalog.table("metrics").is_hypertable);
    assert_eq!(catalog.table("metrics").columns.len(), 2);
}

#[test]
fn create_table_if_not_exists_of_a_hypertable_leaves_it_one() {
    let catalog = replay_sql(&[
        "CREATE TABLE metrics (at timestamptz NOT NULL);",
        "SELECT create_hypertable('metrics', 'at');",
        "CREATE TABLE IF NOT EXISTS metrics (at timestamptz NOT NULL);",
    ]);

    assert!(catalog.table("metrics").is_hypertable);
}

#[test]
fn dropping_the_schema_of_a_hypertable_removes_it() {
    let catalog = replay_sql(&[
        "CREATE TABLE audit.metrics (at timestamptz NOT NULL);",
        "SELECT create_hypertable('audit.metrics', 'at');",
        "DROP SCHEMA audit CASCADE;",
    ]);

    catalog.assert_no_table("audit.metrics");
}
