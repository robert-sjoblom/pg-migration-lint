//! The catalog's name index follows every statement that gives, frees or
//! moves a constraint or relation name, so a generated name is chosen
//! against what the tables hold.

use rstest::rstest;

use super::steps_from_sql;
use crate::catalog::builder::{CatalogAssertions, TEST_DEFAULT_SCHEMA, rel};
use crate::catalog::generated_names::{GeneratedName, TakenNames, first_number_not_taken};
use crate::catalog::replay::{apply, apply_statements};
use crate::catalog::types::{Catalog, ConstraintState, Constraints, TableState};
use crate::names::RelationName;
use crate::parser::ir::IndexColumn;

fn replay_sql(sql_steps: &[&str]) -> Catalog {
    let mut catalog = Catalog::new();
    for unit in steps_from_sql(sql_steps, TEST_DEFAULT_SCHEMA) {
        apply(&mut catalog, &unit);
        assert_names_are_chosen_as_from_a_scan_of_the_tables(&catalog);
    }
    catalog
}

fn constraint_taken(catalog: &Catalog, schema: &str, name: &str) -> bool {
    catalog.names_in_schema(schema).constraint_taken(name)
}

fn relation_taken(catalog: &Catalog, schema: &str, name: &str) -> bool {
    catalog.names_in_schema(schema).relation_taken(name)
}

fn first_free_constraint_number(catalog: &Catalog, schema: &str, stem: &str) -> u32 {
    catalog
        .names_in_schema(schema)
        .first_number_no_constraint_has(stem, 1)
}

fn first_free_relation_number(catalog: &Catalog, schema: &str, stem: &str) -> u32 {
    catalog
        .names_in_schema(schema)
        .first_number_no_relation_has(stem, 1)
}

/// The names one schema has taken, read from every table of the catalog
/// each time, with the numbers tried one by one: what the name index
/// answers without the scan.
struct ScanOfTheTables<'a> {
    catalog: &'a Catalog,
    schema: &'a str,
}

impl TakenNames for ScanOfTheTables<'_> {
    fn constraint_taken(&self, name: &str) -> bool {
        self.catalog
            .tables()
            .filter(|table| table.name.schema == self.schema)
            .flat_map(|table| &table.constraints)
            .any(|constraint| constraint.name() == name)
    }

    fn relation_taken(&self, name: &str) -> bool {
        let relation = RelationName::new(self.schema, name);
        self.catalog.has_table(&relation)
            || self
                .catalog
                .table_for_index(&relation)
                .is_some_and(|table| self.catalog.has_table(table))
            || self
                .catalog
                .tables()
                .filter(|table| table.name.schema == self.schema)
                .any(|table| table.constraint_backed_by(name).is_some())
    }

    fn first_number_no_constraint_has(&self, stem: &str, from: u32) -> u32 {
        first_number_not_taken(stem, from, |name| self.constraint_taken(name))
    }

    fn first_number_no_relation_has(&self, stem: &str, from: u32) -> u32 {
        first_number_not_taken(stem, from, |name| self.relation_taken(name))
    }
}

#[track_caller]
fn assert_names_are_chosen_as_from_a_scan_of_the_tables(catalog: &Catalog) {
    catalog.debug_assert_name_index_matches_tables();
    for table in catalog.tables() {
        let schema = table.name.schema.as_str();
        let indexed = catalog.names_in_schema(schema);
        let scanned = ScanOfTheTables { catalog, schema };
        let bare_name = table.name.name.as_str();
        let columns = ["a".to_string()];
        let elements = [IndexColumn::Column("a".to_string())];
        let generated_names = [
            GeneratedName::primary_key(bare_name),
            GeneratedName::unique(bare_name, &columns, &[]),
            GeneratedName::foreign_key(bare_name, &columns),
            GeneratedName::check(bare_name, &columns),
            GeneratedName::check(bare_name, &[]),
            GeneratedName::exclude(bare_name, &elements, &[]),
            GeneratedName::index(bare_name, &elements, &[]),
        ];
        for generated in generated_names {
            assert_eq!(
                generated.choose(&indexed),
                generated.choose(&scanned),
                "{generated:?} in schema {schema}"
            );
        }
    }
}

#[test]
fn create_table_takes_the_names_of_its_constraints_and_their_indexes() {
    let catalog = replay_sql(&["CREATE TABLE t (a int CHECK (a > 0), b int UNIQUE);"]);

    assert!(constraint_taken(&catalog, "public", "t_a_check"));
    assert!(constraint_taken(&catalog, "public", "t_b_key"));
    assert!(relation_taken(&catalog, "public", "t_b_key"));
    assert!(!relation_taken(&catalog, "public", "t_a_check"));
    assert!(!constraint_taken(&catalog, "audit", "t_a_check"));
}

#[test]
fn each_added_constraint_takes_the_next_number() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int);",
        "ALTER TABLE t ADD CHECK (a > 0);",
        "ALTER TABLE t ADD CHECK (a > 0), ADD CHECK (a > 0);",
    ]);

    assert_eq!(
        first_free_constraint_number(&catalog, "public", "t_a_check"),
        3
    );
}

#[test]
fn drop_constraint_frees_its_name_for_the_next_unnamed_constraint() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int);",
        "ALTER TABLE t ADD CHECK (a > 0);",
        "ALTER TABLE t ADD CHECK (a > 1);",
        "ALTER TABLE t ADD CHECK (a > 2);",
        "ALTER TABLE t DROP CONSTRAINT t_a_check1;",
    ]);
    assert!(!constraint_taken(&catalog, "public", "t_a_check1"));
    assert_eq!(
        first_free_constraint_number(&catalog, "public", "t_a_check"),
        1
    );

    let catalog = super::replayed_on(&catalog, "ALTER TABLE t ADD CHECK (a > 3);");

    assert!(catalog.table("t").get_constraint("t_a_check1").is_some());
    assert_eq!(
        first_free_constraint_number(&catalog, "public", "t_a_check"),
        3
    );
}

#[test]
fn drop_constraint_of_a_key_frees_the_name_of_its_index_too() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int);",
        "ALTER TABLE t ADD UNIQUE (a);",
        "ALTER TABLE t ADD UNIQUE (a);",
        "ALTER TABLE t DROP CONSTRAINT t_a_key1;",
    ]);

    assert!(!constraint_taken(&catalog, "public", "t_a_key1"));
    assert!(!relation_taken(&catalog, "public", "t_a_key1"));
    assert_eq!(first_free_relation_number(&catalog, "public", "t_a_key"), 1);
}

#[test]
fn an_exclusion_constraint_takes_a_relation_name_without_a_registered_index() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int);",
        "ALTER TABLE t ADD EXCLUDE USING gist (a WITH =);",
        "ALTER TABLE t ADD EXCLUDE USING gist (a WITH =);",
    ]);
    catalog.assert_index_unregistered("t_a_excl1");
    assert!(relation_taken(&catalog, "public", "t_a_excl1"));
    assert_eq!(
        first_free_relation_number(&catalog, "public", "t_a_excl"),
        2
    );

    let catalog = super::replayed_on(&catalog, "ALTER TABLE t DROP CONSTRAINT t_a_excl1;");

    assert!(!relation_taken(&catalog, "public", "t_a_excl1"));
    assert_eq!(
        first_free_relation_number(&catalog, "public", "t_a_excl"),
        1
    );
}

#[test]
fn drop_column_frees_the_names_of_the_constraints_and_indexes_that_go_with_it() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int, b int);",
        "ALTER TABLE t ADD CHECK (a > 0);",
        "ALTER TABLE t ADD CHECK (a > 1);",
        "ALTER TABLE t ADD UNIQUE (a);",
        "ALTER TABLE t ADD UNIQUE (a);",
        "CREATE INDEX ON t (a);",
        "CREATE INDEX ON t (a);",
        "ALTER TABLE t ADD CHECK (b > 0);",
        "ALTER TABLE t DROP COLUMN a;",
    ]);

    assert!(!constraint_taken(&catalog, "public", "t_a_check"));
    assert_eq!(
        first_free_constraint_number(&catalog, "public", "t_a_check"),
        1
    );
    assert_eq!(
        first_free_constraint_number(&catalog, "public", "t_a_key"),
        1
    );
    assert_eq!(first_free_relation_number(&catalog, "public", "t_a_key"), 1);
    assert_eq!(first_free_relation_number(&catalog, "public", "t_a_idx"), 1);
    assert!(constraint_taken(&catalog, "public", "t_b_check"));
}

#[test]
fn rename_constraint_frees_the_old_name_and_takes_the_new_one() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int);",
        "ALTER TABLE t ADD CHECK (a > 0);",
        "ALTER TABLE t ADD CHECK (a > 1);",
        "ALTER TABLE t RENAME CONSTRAINT t_a_check1 TO t_a_check2;",
    ]);

    assert!(!constraint_taken(&catalog, "public", "t_a_check1"));
    assert!(constraint_taken(&catalog, "public", "t_a_check2"));
    assert_eq!(
        first_free_constraint_number(&catalog, "public", "t_a_check"),
        1
    );
}

#[test]
fn rename_constraint_of_a_key_moves_the_name_of_its_index_too() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int);",
        "ALTER TABLE t ADD UNIQUE (a);",
        "ALTER TABLE t ADD UNIQUE (a);",
        "ALTER TABLE t RENAME CONSTRAINT t_a_key1 TO t_a_key7;",
    ]);

    assert!(!relation_taken(&catalog, "public", "t_a_key1"));
    assert!(relation_taken(&catalog, "public", "t_a_key7"));
    assert_eq!(first_free_relation_number(&catalog, "public", "t_a_key"), 1);
    assert_eq!(
        first_free_constraint_number(&catalog, "public", "t_a_key"),
        1
    );
    catalog.assert_index_owner("t_a_key7", "t");
}

#[test]
fn rename_index_of_a_key_moves_the_name_of_its_constraint_too() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int);",
        "ALTER TABLE t ADD UNIQUE (a);",
        "ALTER TABLE t ADD UNIQUE (a);",
        "ALTER INDEX t_a_key1 RENAME TO t_a_key7;",
    ]);

    assert!(!constraint_taken(&catalog, "public", "t_a_key1"));
    assert!(constraint_taken(&catalog, "public", "t_a_key7"));
    assert_eq!(
        first_free_constraint_number(&catalog, "public", "t_a_key"),
        1
    );
    assert_eq!(first_free_relation_number(&catalog, "public", "t_a_key"), 1);
}

#[test]
fn rename_index_frees_the_old_name_and_takes_the_new_one() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int);",
        "CREATE INDEX ON t (a);",
        "CREATE INDEX ON t (a);",
        "ALTER INDEX t_a_idx1 RENAME TO t_a_idx3;",
    ]);

    assert!(!relation_taken(&catalog, "public", "t_a_idx1"));
    assert!(relation_taken(&catalog, "public", "t_a_idx3"));
    assert_eq!(first_free_relation_number(&catalog, "public", "t_a_idx"), 1);
}

#[test]
fn create_index_takes_the_next_number_and_drop_index_frees_it() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int);",
        "CREATE INDEX ON t (a);",
        "CREATE INDEX ON t (a);",
        "CREATE INDEX ON t (a);",
    ]);
    assert_eq!(first_free_relation_number(&catalog, "public", "t_a_idx"), 3);

    let catalog = super::replayed_on(&catalog, "DROP INDEX t_a_idx1;");

    assert_eq!(first_free_relation_number(&catalog, "public", "t_a_idx"), 1);
    catalog.assert_index_unregistered("t_a_idx1");
}

#[test]
fn drop_table_frees_its_own_name_and_those_of_its_constraints_and_indexes() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int);",
        "CREATE TABLE t1 (a int PRIMARY KEY, b int CHECK (b > 0));",
        "ALTER TABLE t1 ADD CONSTRAINT t_a_check1 CHECK (a > 0);",
        "CREATE INDEX t_a_idx1 ON t1 (a);",
        "DROP TABLE t1;",
    ]);

    assert_eq!(first_free_relation_number(&catalog, "public", "t"), 1);
    assert!(!constraint_taken(&catalog, "public", "t1_pkey"));
    assert!(!relation_taken(&catalog, "public", "t1_pkey"));
    assert!(!constraint_taken(&catalog, "public", "t1_b_check"));
    assert_eq!(
        first_free_constraint_number(&catalog, "public", "t_a_check"),
        1
    );
    assert_eq!(first_free_relation_number(&catalog, "public", "t_a_idx"), 1);
}

#[test]
fn rename_table_moves_its_own_name_and_keeps_those_of_its_constraints_and_indexes() {
    let catalog = replay_sql(&[
        "CREATE TABLE t1 (a int UNIQUE, b int CHECK (b > 0));",
        "CREATE INDEX t1_b_idx1 ON t1 (b);",
        "ALTER TABLE t1 RENAME TO t2;",
    ]);

    assert!(!relation_taken(&catalog, "public", "t1"));
    assert!(relation_taken(&catalog, "public", "t2"));
    assert_eq!(first_free_relation_number(&catalog, "public", "t"), 1);
    assert!(constraint_taken(&catalog, "public", "t1_a_key"));
    assert!(relation_taken(&catalog, "public", "t1_a_key"));
    assert!(constraint_taken(&catalog, "public", "t1_b_check"));
    assert_eq!(
        first_free_relation_number(&catalog, "public", "t1_b_idx"),
        2
    );
    catalog.assert_index_owner("t1_b_idx1", "t2");
}

#[test]
fn drop_of_a_partitioned_parent_frees_the_names_of_its_partitions() {
    let catalog = replay_sql(&[
        "CREATE TABLE events (id bigint, at date) PARTITION BY RANGE (at);",
        "CREATE TABLE events1 PARTITION OF events FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');",
        "ALTER TABLE events1 ADD CONSTRAINT events_id_check1 CHECK (id > 0);",
        "DROP TABLE events;",
    ]);

    catalog.assert_no_table("events1");
    assert_eq!(first_free_relation_number(&catalog, "public", "events"), 1);
    assert!(!constraint_taken(&catalog, "public", "events_id_check1"));
}

#[test]
fn drop_schema_cascade_frees_the_names_of_that_schema_only() {
    let catalog = replay_sql(&[
        "CREATE TABLE t1 (a int CONSTRAINT positive1 CHECK (a > 0));",
        "CREATE TABLE audit.t1 (a int CONSTRAINT positive1 CHECK (a > 0));",
        "CREATE INDEX t_a_idx1 ON t1 (a);",
        "CREATE INDEX t_a_idx1 ON audit.t1 (a);",
        "DROP SCHEMA audit CASCADE;",
    ]);

    assert!(!constraint_taken(&catalog, "audit", "positive1"));
    assert_eq!(
        first_free_constraint_number(&catalog, "audit", "positive"),
        1
    );
    assert_eq!(first_free_relation_number(&catalog, "audit", "t"), 1);
    assert_eq!(first_free_relation_number(&catalog, "audit", "t_a_idx"), 1);
    assert!(constraint_taken(&catalog, "public", "positive1"));
    assert_eq!(
        first_free_constraint_number(&catalog, "public", "positive"),
        2
    );
    assert_eq!(first_free_relation_number(&catalog, "public", "t"), 2);
    assert_eq!(first_free_relation_number(&catalog, "public", "t_a_idx"), 2);
}

#[test]
fn a_constraint_name_two_tables_share_stays_taken_until_both_have_dropped_it() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int CONSTRAINT positive1 CHECK (a > 0));",
        "CREATE TABLE u (a int CONSTRAINT positive1 CHECK (a > 0));",
        "ALTER TABLE t DROP CONSTRAINT positive1;",
    ]);
    assert!(constraint_taken(&catalog, "public", "positive1"));
    assert_eq!(
        first_free_constraint_number(&catalog, "public", "positive"),
        2
    );

    let catalog = super::replayed_on(&catalog, "ALTER TABLE u DROP CONSTRAINT positive1;");

    assert!(!constraint_taken(&catalog, "public", "positive1"));
    assert_eq!(
        first_free_constraint_number(&catalog, "public", "positive"),
        1
    );
}

#[test]
fn the_names_of_a_temporary_table_are_taken_in_pg_temp_until_its_unit_ends() {
    let mut catalog = Catalog::new();
    let units = steps_from_sql(
        &[
            "CREATE TEMP TABLE stage1 (a int UNIQUE, b int CHECK (b > 0));
           ALTER TABLE stage1 ADD CONSTRAINT stage_b_check1 CHECK (b > 1);
           CREATE INDEX stage_a_idx1 ON stage1 (a);",
        ],
        TEST_DEFAULT_SCHEMA,
    );

    apply_statements(&mut catalog, &units[0]);

    assert!(constraint_taken(&catalog, "pg_temp", "stage1_a_key"));
    assert!(relation_taken(&catalog, "pg_temp", "stage1_a_key"));
    assert!(!constraint_taken(&catalog, "public", "stage1_a_key"));
    assert_eq!(first_free_relation_number(&catalog, "pg_temp", "stage"), 2);
    assert_eq!(first_free_relation_number(&catalog, "public", "stage"), 1);
    assert_eq!(
        first_free_constraint_number(&catalog, "pg_temp", "stage_b_check"),
        2
    );
    assert_eq!(
        first_free_relation_number(&catalog, "pg_temp", "stage_a_idx"),
        2
    );

    super::end_session(&mut catalog);

    assert!(!constraint_taken(&catalog, "pg_temp", "stage1_a_key"));
    assert!(!relation_taken(&catalog, "pg_temp", "stage1_a_key"));
    assert_eq!(first_free_relation_number(&catalog, "pg_temp", "stage"), 1);
    assert_eq!(
        first_free_constraint_number(&catalog, "pg_temp", "stage_b_check"),
        1
    );
    assert_eq!(
        first_free_relation_number(&catalog, "pg_temp", "stage_a_idx"),
        1
    );
    catalog.assert_same_state_as(&Catalog::new());
}

#[test]
fn a_table_created_over_one_of_its_name_frees_the_names_of_the_one_it_replaces() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int);",
        "ALTER TABLE t ADD CHECK (a > 0);",
        "ALTER TABLE t ADD CHECK (a > 1);",
        "ALTER TABLE t ADD UNIQUE (a);",
        "CREATE TABLE t (b int);",
    ]);

    assert!(!constraint_taken(&catalog, "public", "t_a_check"));
    assert_eq!(
        first_free_constraint_number(&catalog, "public", "t_a_check"),
        1
    );
    assert!(!relation_taken(&catalog, "public", "t_a_key"));
    assert!(relation_taken(&catalog, "public", "t"));
}

#[test]
fn a_key_over_an_existing_index_moves_the_name_of_the_index_to_the_constraints() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int);",
        "CREATE UNIQUE INDEX ON t (a);",
        "CREATE UNIQUE INDEX ON t (a);",
        "ALTER TABLE t ADD CONSTRAINT t_a_key1 UNIQUE USING INDEX t_a_idx1;",
    ]);

    assert!(!relation_taken(&catalog, "public", "t_a_idx1"));
    assert_eq!(first_free_relation_number(&catalog, "public", "t_a_idx"), 1);
    assert!(constraint_taken(&catalog, "public", "t_a_key1"));
    assert_eq!(first_free_relation_number(&catalog, "public", "t_a_key"), 2);
    assert_eq!(
        first_free_constraint_number(&catalog, "public", "t_a_key"),
        2
    );
}

#[test]
fn a_copy_of_the_catalog_keeps_the_names_it_was_made_with() {
    let before = replay_sql(&[
        "CREATE TABLE t (a int);",
        "ALTER TABLE t ADD CHECK (a > 0);",
    ]);

    let after = super::replayed_on(
        &before,
        "ALTER TABLE t ADD CHECK (a > 1);
         ALTER TABLE t DROP CONSTRAINT t_a_check;
         CREATE INDEX ON t (a);",
    );

    assert!(constraint_taken(&before, "public", "t_a_check"));
    assert!(!constraint_taken(&before, "public", "t_a_check1"));
    assert!(!relation_taken(&before, "public", "t_a_idx"));
    assert!(!constraint_taken(&after, "public", "t_a_check"));
    assert!(constraint_taken(&after, "public", "t_a_check1"));
    before.debug_assert_name_index_matches_tables();
    after.debug_assert_name_index_matches_tables();
}

#[test]
fn inserting_a_table_over_one_of_its_name_indexes_only_the_new_tables_names() {
    let mut catalog = replay_sql(&["CREATE TABLE t (a int UNIQUE, CHECK (a > 0));"]);
    let replacement = replay_sql(&["CREATE TABLE t (b int PRIMARY KEY);"])
        .remove_table(&rel("t"))
        .expect("the replacement was just created");

    catalog.insert_table(replacement);

    assert!(!constraint_taken(&catalog, "public", "t_a_check"));
    assert!(!constraint_taken(&catalog, "public", "t_a_key"));
    assert!(constraint_taken(&catalog, "public", "t_pkey"));
    assert!(relation_taken(&catalog, "public", "t_pkey"));
}

#[test]
fn a_table_changed_outside_the_catalog_is_indexed_as_it_is_when_inserted() {
    let mut catalog = replay_sql(&[
        "CREATE TABLE t (a int);",
        "ALTER TABLE t ADD CHECK (a > 0);",
        "ALTER TABLE t ADD CHECK (a > 1);",
    ]);
    let mut table = catalog.remove_table(&rel("t")).expect("t was just created");
    table
        .constraints
        .retain(|constraint| constraint.name() != "t_a_check");

    catalog.insert_table(table);

    assert!(!constraint_taken(&catalog, "public", "t_a_check"));
    assert!(constraint_taken(&catalog, "public", "t_a_check1"));
    catalog.debug_assert_name_index_matches_tables();
}

fn name_of_the_only_index(catalog: &Catalog, table: &str) -> String {
    match catalog.table(table).indexes.as_slice() {
        [index] => index.name.clone(),
        indexes => panic!("{table} has {} indexes, not one", indexes.len()),
    }
}

const A_KEY_CREATED_AND_RENAMED_BY_ONE_ALTER_TABLE: &str = "CREATE TABLE t (a int, z int);
     CREATE TABLE u (a int, b int);
     CREATE TABLE u_pkey (a int);
     ALTER TABLE t ADD CONSTRAINT u_pkey1 UNIQUE (z),
         ADD CONSTRAINT y UNIQUE USING INDEX u_pkey1;";

#[test]
fn a_name_an_index_had_only_within_one_alter_table_is_free_once_its_table_is_dropped() {
    let catalog = replay_sql(&[
        A_KEY_CREATED_AND_RENAMED_BY_ONE_ALTER_TABLE,
        "DROP TABLE t;",
        "ALTER TABLE u ADD PRIMARY KEY (a);",
    ]);

    assert_eq!(name_of_the_only_index(&catalog, "u"), "u_pkey1");
    assert!(!relation_taken(&catalog, "public", "y"));
    catalog.assert_index_owner("u_pkey1", "u");
}

#[rstest]
#[case::drop_table("DROP TABLE t;")]
#[case::drop_table_twice("DROP TABLE t; DROP TABLE IF EXISTS t;")]
#[case::drop_schema_cascade("DROP SCHEMA public CASCADE;")]
#[case::replaced_by_a_table_of_its_name("DROP TABLE t; CREATE TABLE t (a int);")]
#[case::renamed_then_dropped("ALTER TABLE t RENAME TO t2; DROP TABLE t2;")]
fn no_index_stays_registered_for_a_table_that_is_gone(#[case] removal: &str) {
    let catalog = replay_sql(&[A_KEY_CREATED_AND_RENAMED_BY_ONE_ALTER_TABLE, removal]);

    assert!(!relation_taken(&catalog, "public", "u_pkey1"));
    assert!(!relation_taken(&catalog, "public", "y"));
    catalog.assert_index_unregistered("u_pkey1");
    catalog.assert_index_unregistered("y");
}

#[rstest]
#[case::key_created_and_dropped("ALTER TABLE t ADD CONSTRAINT k UNIQUE (z), DROP CONSTRAINT k;")]
#[case::key_dropped_and_added_over_an_index(
    "CREATE UNIQUE INDEX i ON t (z);
     ALTER TABLE t ADD CONSTRAINT k UNIQUE (a);
     ALTER TABLE t DROP CONSTRAINT k, ADD CONSTRAINT k UNIQUE USING INDEX i;"
)]
#[case::key_created_renamed_and_dropped(
    "ALTER TABLE t ADD CONSTRAINT k UNIQUE (z),
         ADD CONSTRAINT k2 UNIQUE USING INDEX k,
         DROP CONSTRAINT k2;"
)]
#[case::column_of_a_key_created_and_renamed_is_dropped(
    "ALTER TABLE t ADD CONSTRAINT k UNIQUE (z),
         ADD CONSTRAINT k2 UNIQUE USING INDEX k,
         DROP COLUMN z;"
)]
#[case::index_renamed_then_dropped(
    "CREATE INDEX i ON t (z); ALTER INDEX i RENAME TO j; DROP INDEX j;"
)]
#[case::index_renamed_then_its_table_renamed(
    "CREATE INDEX i ON t (z); ALTER INDEX i RENAME TO j; ALTER TABLE t RENAME TO t2;"
)]
fn the_names_follow_one_statement_that_gives_and_takes_the_name_of_an_index(
    #[case] statements: &str,
) {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int, z int);",
        statements,
        "DROP TABLE IF EXISTS t, t2;",
    ]);

    assert_eq!(catalog.tables().count(), 0);
    assert!(!catalog.has_names_in_schema("public"));
    for index in ["i", "j", "k", "k2"] {
        catalog.assert_index_unregistered(index);
    }
}

#[test]
fn the_indexes_of_a_temporary_table_are_unregistered_when_its_unit_ends() {
    let catalog = replay_sql(&["CREATE TABLE u_pkey (a int);
         CREATE TEMPORARY TABLE t (a int, z int);
         ALTER TABLE t ADD CONSTRAINT k UNIQUE (z), ADD CONSTRAINT y UNIQUE USING INDEX k;
         CREATE INDEX i ON t (a);"]);

    assert!(!relation_taken(&catalog, "pg_temp", "k"));
    assert!(!relation_taken(&catalog, "pg_temp", "y"));
    assert!(!relation_taken(&catalog, "pg_temp", "i"));
    assert!(!catalog.has_names_in_schema("pg_temp"));
    for index in ["pg_temp.k", "pg_temp.y", "pg_temp.i"] {
        catalog.assert_index_unregistered(index);
    }
}

#[test]
fn a_table_put_in_place_of_one_of_its_name_keeps_only_its_own_constraint_names() {
    let mut catalog = replay_sql(&[
        "CREATE TABLE t (a int UNIQUE, CHECK (a > 0));",
        "CREATE TABLE other (a int, CONSTRAINT t_a_check CHECK (a > 0));",
    ]);
    let replacement = replay_sql(&["CREATE TABLE t (b int);"])
        .remove_table(&rel("t"))
        .expect("the replacement was just created");

    catalog.insert_table(replacement);

    assert!(constraint_taken(&catalog, "public", "t_a_check"));
    assert_eq!(
        first_free_constraint_number(&catalog, "public", "t_a_check"),
        1
    );
    assert!(!constraint_taken(&catalog, "public", "t_a_key"));
    catalog.debug_assert_name_index_matches_tables();
}

#[rstest]
#[case::another_list_in_its_place(|table: &mut TableState| table.constraints = Constraints::default())]
#[case::the_list_taken_out(|table: &mut TableState| drop(std::mem::take(&mut table.constraints)))]
#[case::a_copy_changed_and_put_back(|table: &mut TableState| {
    let mut copy = table.constraints.clone();
    copy.retain(|constraint| constraint.name() == "t_a_key");
    table.constraints = copy;
})]
#[case::another_table_in_its_place(|table: &mut TableState| {
    let mut other = table.clone();
    other.constraints.retain(|constraint| constraint.name() == "t_a_key");
    *table = other;
})]
#[case::a_name_changed_through_update_each(|table: &mut TableState| {
    table.constraints.update_each(|constraint| {
        if constraint.name() == "t_a_check" {
            constraint.rename("renamed");
        }
    });
})]
fn the_names_follow_constraints_that_an_update_replaces_whole(
    #[case] replace: fn(&mut TableState),
) {
    let mut catalog = replay_sql(&["CREATE TABLE t (a int UNIQUE, CHECK (a > 0));"]);

    catalog.update_table(&rel("t"), replace);

    assert!(!constraint_taken(&catalog, "public", "t_a_check"));
    catalog.debug_assert_name_index_matches_tables();
    assert_names_are_chosen_as_from_a_scan_of_the_tables(&catalog);
}

#[test]
fn a_key_turned_into_a_check_through_update_each_is_no_relation_any_more() {
    let mut catalog = replay_sql(&["CREATE TABLE t (a int, EXCLUDE USING gist (a WITH =));"]);

    catalog.update_table(&rel("t"), |table| {
        table.constraints.update_each(|constraint| {
            *constraint = ConstraintState::Check {
                name: constraint.name().to_string(),
                expression: "a > 0".to_string(),
                not_valid: false,
            };
        });
    });

    assert!(constraint_taken(&catalog, "public", "t_a_excl"));
    assert!(!relation_taken(&catalog, "public", "t_a_excl"));
    catalog.debug_assert_name_index_matches_tables();
    assert_names_are_chosen_as_from_a_scan_of_the_tables(&catalog);
}

#[test]
fn the_list_taken_out_changed_and_put_back_is_followed_name_by_name() {
    let mut catalog = replay_sql(&["CREATE TABLE t (a int UNIQUE, CHECK (a > 0));"]);

    catalog.update_table(&rel("t"), |table| {
        let mut constraints = std::mem::take(&mut table.constraints);
        constraints.retain(|constraint| constraint.name() == "t_a_key");
        table.constraints = constraints;
    });

    assert!(!constraint_taken(&catalog, "public", "t_a_check"));
    assert!(constraint_taken(&catalog, "public", "t_a_key"));
    catalog.debug_assert_name_index_matches_tables();
}

#[test]
fn removing_a_constraint_no_index_backs_leaves_a_relation_of_its_name_alone() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int, CONSTRAINT shared CHECK (a > 0));",
        "CREATE TABLE shared (a int);",
        "CREATE INDEX shared1 ON t (a);",
        "ALTER TABLE t ADD CONSTRAINT shared1 CHECK (a > 1);",
        "ALTER TABLE t DROP CONSTRAINT shared, DROP CONSTRAINT shared1;",
    ]);

    assert!(relation_taken(&catalog, "public", "shared"));
    assert!(relation_taken(&catalog, "public", "shared1"));
    assert_eq!(first_free_relation_number(&catalog, "public", "shared"), 2);
    assert_eq!(
        first_free_constraint_number(&catalog, "public", "shared"),
        1
    );
}

#[test]
fn a_name_that_ends_in_a_number_with_a_leading_zero_takes_no_number() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (
             a int,
             CONSTRAINT t_a_check CHECK (a > 0),
             CONSTRAINT t_a_check01 CHECK (a > 1),
             CONSTRAINT t_a_check0 CHECK (a > 2)
         );",
        "CREATE INDEX t_a_idx ON t (a);",
        "CREATE INDEX t_a_idx01 ON t (a);",
        "ALTER TABLE t ADD CHECK (a > 3);",
        "CREATE INDEX ON t (a);",
    ]);

    assert!(constraint_taken(&catalog, "public", "t_a_check1"));
    assert_eq!(
        first_free_constraint_number(&catalog, "public", "t_a_check"),
        2
    );
    assert!(relation_taken(&catalog, "public", "t_a_idx1"));
    assert_eq!(first_free_relation_number(&catalog, "public", "t_a_idx"), 2);
}

#[test]
fn a_key_takes_the_first_number_neither_a_constraint_nor_a_relation_has() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int, CONSTRAINT t_a_key CHECK (a > 0));",
        "CREATE TABLE t_a_key1 (a int);",
        "ALTER TABLE t ADD UNIQUE (a);",
    ]);

    assert_eq!(name_of_the_only_index(&catalog, "t"), "t_a_key2");
}

#[test]
fn a_check_steps_over_constraint_names_only_and_an_index_over_relation_names_only() {
    let catalog = replay_sql(&[
        "CREATE TABLE t_a_check (a int);",
        "CREATE TABLE other (a int, CONSTRAINT t_a_idx CHECK (a > 0));",
        "CREATE TABLE t (a int);",
        "ALTER TABLE t ADD CHECK (a > 0);",
        "CREATE INDEX ON t (a);",
    ]);

    assert!(constraint_taken(&catalog, "public", "t_a_check"));
    assert_eq!(name_of_the_only_index(&catalog, "t"), "t_a_idx");
}

#[test]
fn dropping_an_exclusion_constraint_frees_the_relation_name_no_index_was_registered_for() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int, EXCLUDE USING gist (a WITH =));",
        "ALTER TABLE t DROP CONSTRAINT t_a_excl;",
    ]);

    assert!(!relation_taken(&catalog, "public", "t_a_excl"));
    assert!(!constraint_taken(&catalog, "public", "t_a_excl"));
}

const NAME_OF_60_BYTES: &str = "a_table_whose_name_is_cut_differently_for_each_number_length";

#[rstest]
#[case::checks("ALTER TABLE {table} ADD CHECK (a > 0);")]
#[case::keys("ALTER TABLE {table} ADD UNIQUE (a);")]
#[case::foreign_keys("ALTER TABLE {table} ADD FOREIGN KEY (a) REFERENCES {table} (a);")]
#[case::indexes("CREATE INDEX ON {table} (a);")]
#[case::several_in_one_statement(
    "ALTER TABLE {table} ADD CHECK (a > 0), ADD UNIQUE (a), ADD CHECK (a > 1), ADD UNIQUE (a);"
)]
fn more_names_than_one_digit_counts_are_chosen_as_from_a_scan_of_the_tables(
    #[case] statement: &str,
    #[values("t", NAME_OF_60_BYTES)] table: &str,
) {
    let mut steps = vec![format!("CREATE TABLE {table} (a int);")];
    steps.extend(std::iter::repeat_n(statement.replace("{table}", table), 12));
    steps.push(format!(
        "ALTER TABLE {table} DROP CONSTRAINT IF EXISTS {table}_a_check3;
         DROP INDEX IF EXISTS {table}_a_idx3;"
    ));
    steps.push(statement.replace("{table}", table));
    let steps: Vec<&str> = steps.iter().map(String::as_str).collect();

    replay_sql(&steps);
}

#[test]
fn names_that_hold_a_stem_between_constraints_and_relations_are_stepped_over() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int, b int);",
        "ALTER TABLE t ADD UNIQUE (a);",
        "CREATE INDEX t_a_key1 ON t (b);",
        "ALTER TABLE t ADD CONSTRAINT t_a_key2 CHECK (a > 0);",
        "CREATE INDEX t_a_key3 ON t (b);",
        "ALTER TABLE t ADD UNIQUE (a);",
    ]);

    assert!(catalog.table("t").get_constraint("t_a_key4").is_some());
}

fn numbered(stem: &str, count: usize) -> Vec<String> {
    std::iter::once(stem.to_string())
        .chain((1..count).map(|number| format!("{stem}{number}")))
        .collect()
}

#[rstest]
#[case::create_table("CREATE TABLE t (a int, {constraints});", "{constraint}")]
#[case::alter_table(
    "CREATE TABLE t (a int); ALTER TABLE t {constraints};",
    "ADD {constraint}"
)]
fn one_statement_numbers_more_unnamed_constraints_than_one_digit_counts(
    #[case] statement: &str,
    #[case] written: &str,
) {
    let constraints: Vec<String> = ["CHECK (a > 0)", "UNIQUE (a)"]
        .iter()
        .flat_map(|constraint| std::iter::repeat_n(written.replace("{constraint}", constraint), 12))
        .collect();

    let catalog = replay_sql(&[&statement.replace("{constraints}", &constraints.join(", "))]);

    let mut expected = numbered("t_a_check", 12);
    expected.extend(numbered("t_a_key", 12));
    let names: Vec<&str> = catalog
        .table("t")
        .constraints
        .iter()
        .map(|constraint| constraint.name())
        .collect();
    assert_eq!(names, expected);
}

#[test]
fn one_statement_steps_over_the_numbers_the_schema_and_the_statement_have_taken() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (a int);",
        "ALTER TABLE t ADD CONSTRAINT t_a_check1 CHECK (a > 0);",
        "ALTER TABLE t ADD CONSTRAINT t_a_check3 CHECK (a > 0);",
        "ALTER TABLE t ADD CHECK (a > 1), ADD CHECK (a > 2), ADD CHECK (a > 3), ADD CHECK (a > 4);",
    ]);

    let names: Vec<&str> = catalog
        .table("t")
        .constraints
        .iter()
        .map(|constraint| constraint.name())
        .collect();
    assert_eq!(
        names,
        [
            "t_a_check1",
            "t_a_check3",
            "t_a_check",
            "t_a_check2",
            "t_a_check4",
            "t_a_check5"
        ]
    );
}
