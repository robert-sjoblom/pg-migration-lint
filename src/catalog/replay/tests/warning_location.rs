//! Where a replay warning says its statement is: the first line of the
//! statement, which is the line a finding on it names.

use std::collections::HashSet;

use rstest::rstest;

use super::*;

const ORDERS_WITH_A_STATUS_INDEX: &str = "CREATE TABLE orders (id bigint PRIMARY KEY, status text);\n\
     CREATE INDEX orders_status_idx ON orders (status);";

fn lines_and_messages(warnings: &[ReplayWarning]) -> Vec<(usize, &str)> {
    warnings
        .iter()
        .map(|warning| (warning.line(), warning.message()))
        .collect()
}

fn warnings_of_the_last_step(sql_steps: &[&str]) -> Vec<ReplayWarning> {
    let mut catalog = Catalog::new();
    let mut warnings_of_last_step = Vec::new();
    for unit in steps_from_sql(sql_steps, TEST_DEFAULT_SCHEMA) {
        warnings_of_last_step = apply(&mut catalog, &unit);
    }
    warnings_of_last_step
}

#[rstest]
#[case::create_table_if_not_exists_of_an_existing_table(
    "-- Orders, again.\n\nCREATE TABLE IF NOT EXISTS orders (\n    id bigint PRIMARY KEY\n);\n",
    3,
    "CREATE TABLE IF NOT EXISTS `orders` skipped: table already exists in catalog. The \
     migration chain may be inconsistent."
)]
#[case::create_table_of_an_existing_table(
    "SELECT 1;\nCREATE TABLE orders\n(\n    id bigint PRIMARY KEY\n);\n",
    2,
    "CREATE TABLE `orders` overwrites existing table in catalog. The table may have been \
     dropped outside tracked migrations, or this is a duplicate definition."
)]
#[case::create_index_onto_a_taken_name(
    "SELECT 1;\n\n\nCREATE INDEX orders_status_idx\n    ON orders (id);\n",
    4,
    "CREATE INDEX `orders_status_idx` skipped: a relation of that name already exists in \
     catalog. The migration chain may be inconsistent."
)]
#[case::create_index_if_not_exists_onto_a_taken_name(
    "SELECT 1;\nCREATE INDEX IF NOT EXISTS orders_status_idx\n    ON orders (id);\n",
    2,
    "CREATE INDEX IF NOT EXISTS `orders_status_idx` skipped: a relation of that name already \
     exists in catalog. The migration chain may be inconsistent."
)]
fn a_warning_has_the_first_line_of_its_statement_and_says_what_it_contradicts(
    #[case] sql: &str,
    #[case] line: usize,
    #[case] message: &str,
) {
    assert_eq!(
        lines_and_messages(&warnings_of_the_last_step(&[
            ORDERS_WITH_A_STATUS_INDEX,
            sql
        ])),
        [(line, message)]
    );
}

#[test]
fn a_statement_on_the_first_line_is_warned_about_at_line_1() {
    let warnings = warnings_of_the_last_step(&[
        ORDERS_WITH_A_STATUS_INDEX,
        "CREATE TABLE IF NOT EXISTS orders (id bigint);",
    ]);

    let lines: Vec<usize> = warnings.iter().map(ReplayWarning::line).collect();
    assert_eq!(lines, [1]);
}

#[test]
fn each_statement_of_a_unit_is_warned_about_once_in_statement_order() {
    let warnings = warnings_of_the_last_step(&[
        ORDERS_WITH_A_STATUS_INDEX,
        "CREATE TABLE IF NOT EXISTS orders (id bigint);\n\
         CREATE TABLE customers (id bigint);\n\
         CREATE INDEX orders_status_idx ON customers (id);\n\
         CREATE TABLE customers (id bigint, email text);\n",
    ]);

    let lines: Vec<usize> = warnings.iter().map(ReplayWarning::line).collect();
    assert_eq!(lines, [1, 3, 4]);
}

#[test]
fn a_unit_that_renames_a_table_is_warned_about_at_the_line_of_its_statement() {
    let units = steps_from_sql(
        &[
            ORDERS_WITH_A_STATUS_INDEX,
            "ALTER TABLE orders RENAME TO purchases;\n\
             CREATE TABLE orders (id bigint);\n\
             CREATE INDEX orders_status_idx\n    ON orders (id);\n",
        ],
        TEST_DEFAULT_SCHEMA,
    );
    let mut catalog = Catalog::new();
    apply(&mut catalog, &units[0]);

    let (_tables_before_unit, warnings) =
        apply_statements_tracing(&mut catalog, &units[1], &HashSet::new());

    assert_eq!(
        lines_and_messages(&warnings),
        [(
            3,
            "CREATE INDEX `orders_status_idx` skipped: a relation of that name already exists \
             in catalog. The migration chain may be inconsistent."
        )]
    );
}

#[test]
fn a_unit_without_a_contradicting_statement_has_no_warning() {
    assert_eq!(
        warnings_of_the_last_step(&[
            ORDERS_WITH_A_STATUS_INDEX,
            "CREATE TABLE IF NOT EXISTS customers (id bigint);"
        ]),
        []
    );
}
