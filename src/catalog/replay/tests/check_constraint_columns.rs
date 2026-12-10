use super::*;

fn check_constraint_names(catalog: &Catalog, table: &str) -> Vec<String> {
    catalog
        .table(table)
        .constraints
        .iter()
        .filter(|c| matches!(c, ConstraintState::Check { .. }))
        .map(|c| c.name().to_string())
        .collect()
}

#[rstest]
#[case::string_literal("active boolean", "active", "status IN ('active', 'closed')")]
#[case::function_name("length int", "length", "length(status) > 0")]
#[case::type_name("date int", "date", "status::date IS NOT NULL")]
#[case::longer_identifier("id int", "id", "status <> 'id' AND id_type IS NOT NULL")]
fn drop_column_keeps_a_check_that_only_spells_the_column_name(
    #[case] column_definition: &str,
    #[case] dropped_column: &str,
    #[case] check_expression: &str,
) {
    let catalog = replay_sql(&[
        &format!(
            "CREATE TABLE accounts (status text, id_type text, {column_definition},
                 CONSTRAINT accounts_status_check CHECK ({check_expression}));"
        ),
        &format!("ALTER TABLE accounts DROP COLUMN {dropped_column};"),
    ]);

    assert_eq!(
        check_constraint_names(&catalog, "accounts"),
        ["accounts_status_check"]
    );
}

#[rstest]
#[case::bare("status IN ('active', 'closed')")]
#[case::table_qualified("accounts.status <> ''")]
#[case::function_argument("length(status) > 0")]
#[case::cast_operand("status::date IS NOT NULL")]
fn drop_column_removes_a_check_that_references_the_column(#[case] check_expression: &str) {
    let catalog = replay_sql(&[
        &format!(
            "CREATE TABLE accounts (id int, status text,
                 CONSTRAINT accounts_status_check CHECK ({check_expression}));"
        ),
        "ALTER TABLE accounts DROP COLUMN status;",
    ]);

    assert!(check_constraint_names(&catalog, "accounts").is_empty());
}

#[test]
fn drop_column_removes_a_check_under_the_name_a_rename_gave_its_column() {
    let catalog = replay_sql(&[
        "CREATE TABLE accounts (id int, status text,
             CONSTRAINT accounts_status_check CHECK (status <> 'state'));",
        "ALTER TABLE accounts RENAME COLUMN status TO state;",
        "ALTER TABLE accounts DROP COLUMN state;",
    ]);

    assert!(check_constraint_names(&catalog, "accounts").is_empty());
}

#[test]
fn drop_column_keeps_a_check_whose_column_was_renamed_away_from_that_name() {
    let catalog = replay_sql(&[
        "CREATE TABLE accounts (id int, status text,
             CONSTRAINT accounts_status_check CHECK (status <> ''));",
        "ALTER TABLE accounts RENAME COLUMN status TO state;
         ALTER TABLE accounts ADD COLUMN status text;",
        "ALTER TABLE accounts DROP COLUMN status;",
    ]);

    assert_eq!(
        check_constraint_names(&catalog, "accounts"),
        ["accounts_status_check"]
    );
}
