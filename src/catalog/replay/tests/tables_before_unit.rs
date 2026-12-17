//! What `apply_statements_tracing` records about the names of a unit's
//! tables, read back per statement through `TablesBeforeUnit::table_before`.

use std::collections::HashSet;

use rstest::rstest;

use super::{replay_sql, steps_from_sql};
use crate::catalog::builder::{TEST_DEFAULT_SCHEMA, test_relation};
use crate::catalog::replay::{
    NamedTable, TablesBeforeUnit, apply_statements, apply_statements_tracing,
};
use crate::names::RelationName;

const HISTORY: &[&str] = &[
    "CREATE TABLE a (id bigint);",
    "CREATE TABLE t (id bigint);",
    "CREATE TABLE taken (id bigint);",
    "CREATE TABLE events (id bigint, at date) PARTITION BY RANGE (at);",
    "CREATE TABLE events_2024 PARTITION OF events FOR VALUES FROM ('2024-01-01') TO ('2025-01-01');",
    "CREATE TABLE audit.log (id bigint);",
    "CREATE TABLE audit.trail (id bigint);",
];

/// What `unit` records on top of [`HISTORY`], with the tables in
/// `created_before_unit` created by earlier changed units. The record is
/// checked against a replay of the unit before it is returned.
fn traced_with_created(unit: &str, created_before_unit: &[&str]) -> TablesBeforeUnit {
    let before = replay_sql(HISTORY);
    let unit = steps_from_sql(&[unit], TEST_DEFAULT_SCHEMA).remove(0);
    let created: HashSet<RelationName> = created_before_unit
        .iter()
        .map(|name| test_relation(name))
        .collect();
    let mut after = before.clone();
    let (traced, _warnings) = apply_statements_tracing(&mut after, &unit, &created);
    traced.assert_agrees_with_replay(&before, &unit.statements);
    traced
}

fn traced(unit: &str) -> TablesBeforeUnit {
    traced_with_created(unit, &[])
}

/// What `name` means before each of the first `statements` statements, and
/// after the last of them: `"history:x"` for the table `catalog_before`
/// holds as `x`, `"changed:x"` for one of those an earlier changed unit
/// created, `"created"`, `"created without state"`, `"-"` for no table, and
/// `"not followed"`.
fn meanings(traced: &TablesBeforeUnit, name: &str, statements: usize) -> Vec<String> {
    (0..=statements)
        .map(
            |index| match traced.table_before(index, &test_relation(name)) {
                None => "not followed".to_string(),
                Some(NamedTable::FromBeforeUnit {
                    name_before_unit,
                    created_in_change: false,
                }) => format!("history:{}", name_before_unit.name),
                Some(NamedTable::FromBeforeUnit {
                    name_before_unit,
                    created_in_change: true,
                }) => format!("changed:{}", name_before_unit.name),
                Some(NamedTable::CreatedByUnit) => "created".to_string(),
                Some(NamedTable::CreatedByUnitWithoutState) => "created without state".to_string(),
                Some(NamedTable::NoTable) => "-".to_string(),
            },
        )
        .collect()
}

#[test]
fn a_renamed_table_is_the_table_from_before_the_unit_under_its_new_name() {
    let traced = traced("ALTER TABLE a RENAME TO b;");

    assert_eq!(meanings(&traced, "a", 1), ["history:a", "-"]);
    assert_eq!(meanings(&traced, "b", 1), ["-", "history:a"]);
}

#[test]
fn each_name_of_a_rename_chain_means_the_first_table_only_while_it_has_it() {
    let traced = traced(
        "ALTER TABLE a RENAME TO b;
         ALTER TABLE b RENAME TO c;",
    );

    assert_eq!(meanings(&traced, "a", 2), ["history:a", "-", "-"]);
    assert_eq!(meanings(&traced, "b", 2), ["-", "history:a", "-"]);
    assert_eq!(meanings(&traced, "c", 2), ["-", "-", "history:a"]);
}

#[test]
fn a_swap_gives_the_old_name_to_the_new_table_and_keeps_the_old_table_under_its_new_name() {
    let traced = traced(
        "CREATE TABLE t_new (id bigint);
         ALTER TABLE t RENAME TO t_old;
         ALTER TABLE t_new RENAME TO t;",
    );

    assert_eq!(
        meanings(&traced, "t", 3),
        ["history:t", "history:t", "-", "created"]
    );
    assert_eq!(
        meanings(&traced, "t_old", 3),
        ["-", "-", "history:t", "history:t"]
    );
    assert_eq!(
        meanings(&traced, "t_new", 3),
        ["-", "created", "created", "-"]
    );
}

#[test]
fn a_table_created_and_then_renamed_stays_a_created_table() {
    let traced = traced(
        "CREATE TABLE fresh (id bigint);
         ALTER TABLE fresh RENAME TO fresher;",
    );

    assert_eq!(meanings(&traced, "fresh", 2), ["-", "created", "-"]);
    assert_eq!(meanings(&traced, "fresher", 2), ["-", "-", "created"]);
}

#[test]
fn a_table_created_under_a_name_renamed_away_is_a_created_table_from_the_create_on() {
    let traced = traced(
        "ALTER TABLE t RENAME TO t_old;
         CREATE TABLE t (id bigint);",
    );

    assert_eq!(meanings(&traced, "t", 2), ["history:t", "-", "created"]);
    assert_eq!(
        meanings(&traced, "t_old", 2),
        ["-", "history:t", "history:t"]
    );
}

#[test]
fn a_relation_made_from_a_query_under_a_name_renamed_away_has_no_state() {
    let traced = traced(
        "ALTER TABLE t RENAME TO t_old;
         CREATE TABLE t AS SELECT 1 AS id;",
    );

    assert_eq!(
        meanings(&traced, "t", 2),
        ["history:t", "-", "created without state"]
    );
}

#[test]
fn create_table_if_not_exists_of_a_renamed_table_changes_nothing() {
    let traced = traced(
        "ALTER TABLE a RENAME TO b;
         CREATE TABLE IF NOT EXISTS b (id bigint);",
    );

    assert_eq!(meanings(&traced, "b", 2), ["-", "history:a", "history:a"]);
}

#[rstest]
#[case::new_name_is_a_table("ALTER TABLE a RENAME TO taken;", "taken")]
#[case::new_name_is_the_table_itself("ALTER TABLE a RENAME TO a;", "a")]
#[case::no_table_of_the_old_name("ALTER TABLE never_created RENAME TO fresh_name;", "fresh_name")]
fn a_rename_that_replay_does_not_do_records_nothing(#[case] unit: &str, #[case] new_name: &str) {
    let traced = traced(unit);

    assert!(traced.is_empty(), "{traced:?}");
    assert_eq!(meanings(&traced, new_name, 1), ["not followed"; 2]);
}

#[test]
fn a_rejected_rename_beside_an_accepted_one_leaves_both_of_its_names_alone() {
    let traced = traced(
        "ALTER TABLE a RENAME TO b;
         ALTER TABLE t RENAME TO taken;",
    );

    assert_eq!(meanings(&traced, "t", 2), ["not followed"; 3]);
    assert_eq!(meanings(&traced, "taken", 2), ["not followed"; 3]);
    assert_eq!(meanings(&traced, "b", 2), ["-", "history:a", "history:a"]);
}

#[test]
fn a_name_no_rename_takes_or_gives_is_not_followed_in_a_unit_with_a_rename() {
    let traced = traced(
        "ALTER TABLE a RENAME TO b;
         DROP TABLE t;
         CREATE TABLE t (id bigint);
         CREATE TABLE fresh (id bigint);",
    );

    assert_eq!(meanings(&traced, "t", 4), ["not followed"; 5]);
    assert_eq!(meanings(&traced, "fresh", 4), ["not followed"; 5]);
}

#[test]
fn a_unit_without_a_rename_records_nothing() {
    let traced = traced(
        "DROP TABLE t;
         CREATE TABLE t (id bigint);
         DROP SCHEMA audit CASCADE;",
    );

    assert_eq!(traced, TablesBeforeUnit::unchanged());
}

#[rstest]
#[case::rename_rolled_back("BEGIN; ALTER TABLE a RENAME TO b; ROLLBACK;")]
#[case::rename_after_the_rollback("BEGIN; DROP TABLE t; ROLLBACK; ALTER TABLE a RENAME TO b;")]
#[case::abort("BEGIN; ALTER TABLE a RENAME TO b; ABORT;")]
#[case::rollback_without_a_begin("ALTER TABLE a RENAME TO b; ROLLBACK;")]
#[case::rollback_to_savepoint(
    "BEGIN; SAVEPOINT sp; ALTER TABLE a RENAME TO b; ROLLBACK TO SAVEPOINT sp; COMMIT;"
)]
#[case::rollback_to_without_the_savepoint_keyword(
    "BEGIN; SAVEPOINT sp; ALTER TABLE a RENAME TO b; rollback to sp; COMMIT;"
)]
#[case::rollback_prepared(
    "BEGIN; ALTER TABLE a RENAME TO b; PREPARE TRANSACTION 'p1'; ROLLBACK PREPARED 'p1';"
)]
#[case::lower_case("begin; alter table a rename to b; rollback;")]
#[case::rollback_that_fails_to_parse("ALTER TABLE a RENAME TO b; ROLLBACK TO TO TO;")]
#[case::rollback_to_after_a_line_comment(
    "BEGIN; SAVEPOINT sp; ALTER TABLE a RENAME TO b;
     -- undo the rename
     ROLLBACK TO sp; COMMIT;"
)]
#[case::rollback_to_after_a_nested_block_comment(
    "BEGIN; SAVEPOINT sp; ALTER TABLE a RENAME TO b;
     /* undo /* the */ rename */ RoLLbacK TO sp; COMMIT;"
)]
fn a_unit_that_rolls_something_back_records_nothing(#[case] unit: &str) {
    assert_eq!(traced(unit), TablesBeforeUnit::unchanged());
}

#[rstest]
#[case::word_in_a_string("COMMENT ON TABLE a IS 'rollback plan'; ALTER TABLE a RENAME TO b;", 2)]
#[case::word_in_a_comment(
    "/* rollback: rename it back */ GRANT SELECT ON a TO PUBLIC; ALTER TABLE a RENAME TO b;",
    2
)]
#[case::savepoint_released(
    "BEGIN; SAVEPOINT rollback_point; ALTER TABLE a RENAME TO b; RELEASE rollback_point; COMMIT;",
    5
)]
#[case::word_starting_with_the_keyword(
    "ALTER TABLE a RENAME TO b; CREATE VIEW rollbacks AS SELECT 1; GRANT SELECT ON rollbacks TO PUBLIC;",
    3
)]
fn a_statement_that_only_mentions_a_rollback_does_not_stop_the_rename_from_being_recorded(
    #[case] unit: &str,
    #[case] statements: usize,
) {
    let traced = traced(unit);

    assert_eq!(
        meanings(&traced, "b", statements)
            .last()
            .map(String::as_str),
        Some("history:a")
    );
}

#[rstest]
#[case::upper_case("ROLLBACK TO SAVEPOINT sp", true)]
#[case::lower_case("rollback to sp", true)]
#[case::mixed_case("RollBack Prepared 'p1'", true)]
#[case::bare("rollback", true)]
#[case::followed_by_a_semicolon("ROLLBACK;", true)]
#[case::after_whitespace("\n\t  ROLLBACK TO sp", true)]
#[case::after_a_line_comment("-- undo\nROLLBACK TO sp", true)]
#[case::after_two_comments("-- undo\n  /* now */ ROLLBACK TO sp", true)]
#[case::after_a_nested_block_comment("/* undo /* the */ rename */ROLLBACK TO sp", true)]
#[case::only_in_a_line_comment("-- ROLLBACK", false)]
#[case::only_in_a_block_comment_that_never_ends("/* ROLLBACK TO sp", false)]
#[case::inside_a_nested_block_comment("/* a /* b */ ROLLBACK */ COMMIT", false)]
#[case::in_a_string("COMMENT ON TABLE a IS 'rollback plan'", false)]
#[case::longer_word("rollbacks", false)]
#[case::longer_identifier("rollback_point", false)]
#[case::later_word("RELEASE rollback", false)]
#[case::after_a_stray_comment_end("*/ ROLLBACK", false)]
#[case::unterminated_nest("/* a /* b */ ROLLBACK", false)]
#[case::after_a_comment_with_multibyte_text("/* \u{e5}ngra \u{2192} */ ROLLBACK TO sp", true)]
#[case::after_a_line_comment_with_multibyte_text("-- \u{e5}ngra\nROLLBACK", true)]
#[case::multibyte_letter_directly_after("ROLLBACK\u{e9}", false)]
#[case::multibyte_text_first("\u{e9} ROLLBACK", false)]
#[case::empty("", false)]
fn only_a_statement_whose_first_keyword_is_rollback_starts_with_it(
    #[case] sql: &str,
    #[case] expected: bool,
) {
    assert_eq!(super::super::starts_with_keyword_rollback(sql), expected);
}

#[test]
fn the_keyword_is_found_after_a_hundred_thousand_nested_comments() {
    const DEPTH: usize = 100_000;
    let nested = format!("{}{}rollback", "/* ".repeat(DEPTH), "*/ ".repeat(DEPTH));
    let never_closed = format!("{}{}rollback", "/* ".repeat(DEPTH), "*/ ".repeat(DEPTH - 1));

    assert!(super::super::starts_with_keyword_rollback(&nested));
    assert!(!super::super::starts_with_keyword_rollback(&never_closed));
}

#[test]
fn a_committed_rename_is_recorded() {
    let traced = traced("BEGIN; ALTER TABLE a RENAME TO b; COMMIT;");

    assert_eq!(
        meanings(&traced, "b", 3),
        ["-", "-", "history:a", "history:a"]
    );
}

#[test]
fn dropping_a_renamed_table_leaves_its_new_name_without_a_table() {
    let traced = traced(
        "ALTER TABLE a RENAME TO b;
         DROP TABLE b;",
    );

    assert_eq!(meanings(&traced, "b", 2), ["-", "history:a", "-"]);
}

#[test]
fn dropping_a_partitioned_parent_takes_the_name_of_its_renamed_partition() {
    let traced = traced(
        "ALTER TABLE events_2024 RENAME TO events_old;
         ALTER TABLE events RENAME TO happenings;
         DROP TABLE happenings;",
    );

    assert_eq!(
        meanings(&traced, "events_old", 3),
        ["-", "history:events_2024", "history:events_2024", "-"]
    );
    assert_eq!(
        meanings(&traced, "happenings", 3),
        ["-", "-", "history:events", "-"]
    );
}

#[test]
fn drop_schema_cascade_takes_the_names_of_the_schemas_renamed_tables() {
    let traced = traced(
        "ALTER TABLE audit.log RENAME TO journal;
         DROP SCHEMA audit CASCADE;",
    );

    assert_eq!(
        meanings(&traced, "audit.journal", 2),
        ["-", "history:log", "-"]
    );
    assert_eq!(meanings(&traced, "audit.trail", 2), ["not followed"; 3]);
}

#[test]
fn drop_schema_without_cascade_takes_no_name() {
    let traced = traced(
        "ALTER TABLE audit.log RENAME TO journal;
         DROP SCHEMA audit;",
    );

    assert_eq!(
        meanings(&traced, "audit.journal", 2),
        ["-", "history:log", "history:log"]
    );
}

#[test]
fn a_renamed_table_of_an_earlier_changed_unit_is_marked_as_created_in_the_change() {
    let traced = traced_with_created("ALTER TABLE a RENAME TO b;", &["a"]);

    assert_eq!(meanings(&traced, "a", 1), ["changed:a", "-"]);
    assert_eq!(meanings(&traced, "b", 1), ["-", "changed:a"]);
}

#[test]
fn a_temporary_table_renamed_in_its_unit_is_followed_under_its_temporary_names() {
    let traced = traced(
        "CREATE TEMPORARY TABLE staging (id bigint);
         ALTER TABLE staging RENAME TO staged;",
    );

    assert_eq!(
        meanings(&traced, "pg_temp.staged", 2),
        ["-", "-", "created"]
    );
}

#[rstest]
#[case::chain("ALTER TABLE a RENAME TO b; ALTER TABLE b RENAME TO c;")]
#[case::swap(
    "CREATE TABLE t_new (id bigint); ALTER TABLE t RENAME TO t_old; ALTER TABLE t_new RENAME TO t;"
)]
#[case::rejected("ALTER TABLE a RENAME TO taken; ALTER TABLE t RENAME TO t2;")]
#[case::drop_of_a_partitioned_parent(
    "ALTER TABLE events_2024 RENAME TO events_old; DROP TABLE events;"
)]
#[case::drop_schema("ALTER TABLE audit.log RENAME TO journal; DROP SCHEMA audit CASCADE;")]
#[case::unit_without_a_rename("DROP TABLE t; CREATE TABLE t (id bigint);")]
#[case::unit_with_a_rollback("BEGIN; ALTER TABLE a RENAME TO b; ROLLBACK;")]
#[case::unit_with_a_rollback_to(
    "BEGIN; SAVEPOINT sp; ALTER TABLE a RENAME TO b; ROLLBACK TO sp; COMMIT;"
)]
fn tracing_leaves_the_catalog_as_a_plain_replay_does(#[case] unit: &str) {
    let before = replay_sql(HISTORY);
    let unit = steps_from_sql(&[unit], TEST_DEFAULT_SCHEMA).remove(0);
    let mut plain = before.clone();
    apply_statements(&mut plain, &unit);

    let mut traced = before.clone();
    apply_statements_tracing(&mut traced, &unit, &HashSet::new());

    use crate::catalog::builder::CatalogAssertions;
    traced.assert_same_state_as(&plain);
}
