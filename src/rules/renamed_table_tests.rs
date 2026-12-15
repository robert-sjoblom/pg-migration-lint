//! Statements on a table that an earlier statement of the same file
//! renamed. The rules behind `alter_table_check::check_alter_actions` judge
//! the table the name means when the statement runs: the renamed table
//! under its new name, and whatever took its old name under the old one.
//! A name no rename of the file touches is judged as in a file without a
//! rename.

use rstest::rstest;

use crate::input::TransactionMode;
use crate::rules::test_helpers::{ChangedMigration, findings_per_changed_migration};
use crate::rules::{Finding, RuleId, Severity};

/// The rules that judge the altered table through
/// `alter_table_check::check_alter_actions`.
const ALTER_TABLE_RULES: [RuleId; 7] = [
    RuleId::Pgm004,
    RuleId::Pgm007,
    RuleId::Pgm008,
    RuleId::Pgm009,
    RuleId::Pgm014,
    RuleId::Pgm015,
    RuleId::Pgm019,
];

const HISTORY: &[&str] = &[
    "CREATE TABLE owners (id bigint PRIMARY KEY);",
    "CREATE TABLE orders (id bigint NOT NULL, note varchar(10), owner_id bigint, period tsrange);",
    "CREATE TABLE bookings (id bigint NOT NULL, room text);",
    "CREATE TABLE t (id bigint NOT NULL, room text);",
    "CREATE TABLE x (id bigint NOT NULL, room text);",
    "CREATE TABLE y (id bigint NOT NULL);",
    "CREATE TABLE taken (id bigint NOT NULL, room text);",
];

fn findings(rules: &[RuleId], history: &[&str], changes: &[&str]) -> Vec<Finding> {
    let changes: Vec<ChangedMigration<'_>> = changes
        .iter()
        .map(|sql| ChangedMigration {
            sql,
            transaction_mode: TransactionMode::OneTransactionPerFile,
        })
        .collect();
    findings_per_changed_migration(rules, history, &changes)
        .into_iter()
        .flatten()
        .collect()
}

/// The line of each finding the seven rules give for `change`, one changed
/// file on top of [`HISTORY`], with its rule.
fn reported_lines(change: &str) -> Vec<(usize, RuleId)> {
    let mut lines: Vec<(usize, RuleId)> = findings(&ALTER_TABLE_RULES, HISTORY, &[change])
        .iter()
        .map(|finding| (finding.start_line, finding.rule_id))
        .collect();
    lines.sort();
    lines
}

#[rstest]
#[case::pgm004(RuleId::Pgm004, "ALTER TABLE purchases DETACH PARTITION orders_2020;")]
#[case::pgm007(RuleId::Pgm007, "ALTER TABLE purchases ALTER COLUMN id TYPE int;")]
#[case::pgm008(
    RuleId::Pgm008,
    "ALTER TABLE purchases ADD COLUMN flag boolean NOT NULL;"
)]
#[case::pgm009(RuleId::Pgm009, "ALTER TABLE purchases DROP COLUMN note;")]
#[case::pgm014(
    RuleId::Pgm014,
    "ALTER TABLE purchases ADD CONSTRAINT purchases_owner_fk FOREIGN KEY (owner_id) REFERENCES owners (id);"
)]
#[case::pgm015(
    RuleId::Pgm015,
    "ALTER TABLE purchases ADD CONSTRAINT purchases_note_check CHECK (note <> '');"
)]
#[case::pgm019(
    RuleId::Pgm019,
    "ALTER TABLE purchases ADD CONSTRAINT purchases_period_excl EXCLUDE USING gist (period WITH &&);"
)]
fn every_alter_table_rule_reports_a_statement_on_a_table_renamed_earlier_in_the_file(
    #[case] rule: RuleId,
    #[case] statement: &str,
) {
    let renamed_then_altered = format!("ALTER TABLE orders RENAME TO purchases;\n{statement}");
    let created_renamed_then_altered = format!(
        "CREATE TABLE fresh (id bigint NOT NULL, note varchar(10), owner_id bigint, period tsrange);
         ALTER TABLE fresh RENAME TO purchases;\n{statement}"
    );

    let on_the_renamed_table = findings(&ALTER_TABLE_RULES, HISTORY, &[&renamed_then_altered]);
    let on_the_new_table = findings(
        &ALTER_TABLE_RULES,
        HISTORY,
        &[&created_renamed_then_altered],
    );

    let reported: Vec<(RuleId, usize)> = on_the_renamed_table
        .iter()
        .map(|finding| (finding.rule_id, finding.start_line))
        .collect();
    assert_eq!(reported, [(rule, 2)], "{on_the_renamed_table:?}");
    let message = &on_the_renamed_table[0].message;
    assert!(message.contains("'purchases'"), "{message}");
    assert!(!message.contains("has not seen"), "{message}");
    assert!(on_the_new_table.is_empty(), "{on_the_new_table:?}");
}

#[test]
fn a_type_change_on_a_renamed_table_is_critical_and_knows_the_columns_old_type() {
    let findings = findings(
        &[RuleId::Pgm007],
        HISTORY,
        &["ALTER TABLE orders RENAME TO purchases;
           ALTER TABLE purchases ALTER COLUMN id TYPE int;"],
    );

    let [finding] = findings.as_slice() else {
        panic!("expected one finding, got {findings:?}");
    };
    assert_eq!(finding.severity, Severity::Critical);
    assert!(
        finding.message.starts_with(
            "Changing column type on existing table 'purchases' ('id': int8 \u{2192} int4) \
             rewrites the entire table"
        ),
        "{}",
        finding.message
    );
}

#[test]
fn a_type_change_on_a_renamed_table_reads_the_column_as_the_files_earlier_statements_left_it() {
    let findings = findings(
        &[RuleId::Pgm007],
        HISTORY,
        &["ALTER TABLE orders RENAME TO purchases;
           ALTER TABLE purchases ALTER COLUMN note TYPE varchar(20);
           ALTER TABLE purchases ALTER COLUMN note TYPE varchar(15);"],
    );

    let reported: Vec<(usize, bool)> = findings
        .iter()
        .map(|finding| {
            (
                finding.start_line,
                finding
                    .message
                    .contains("('note': varchar(20) \u{2192} varchar(15))"),
            )
        })
        .collect();
    assert_eq!(reported, [(3, true)], "{findings:?}");
}

#[test]
fn dropping_a_column_of_a_renamed_table_is_reported_under_the_new_name() {
    let findings = findings(
        &[RuleId::Pgm009],
        HISTORY,
        &["ALTER TABLE bookings RENAME TO reservations;
           ALTER TABLE reservations DROP COLUMN room;"],
    );

    let messages: Vec<&str> = findings.iter().map(|f| f.message.as_str()).collect();
    assert_eq!(
        messages,
        [
            "Dropping column 'room' from existing table 'reservations'. \
             The DDL is cheap but ensure no application code references this column."
        ]
    );
}

#[test]
fn only_the_last_name_of_a_rename_chain_is_the_existing_table_after_the_chain() {
    assert_eq!(
        reported_lines(
            "ALTER TABLE orders RENAME TO b;
             ALTER TABLE b DROP COLUMN note;
             ALTER TABLE b RENAME TO c;
             ALTER TABLE c DROP COLUMN owner_id;
             ALTER TABLE b DROP COLUMN id;
             ALTER TABLE orders DROP COLUMN id;"
        ),
        [(2, RuleId::Pgm009), (4, RuleId::Pgm009)]
    );
}

#[test]
fn after_a_swap_the_old_name_is_the_new_table_and_the_old_table_has_its_new_name() {
    assert_eq!(
        reported_lines(
            "CREATE TABLE t_new (id bigint NOT NULL, room text);
             ALTER TABLE t RENAME TO t_old;
             ALTER TABLE t_new RENAME TO t;
             ALTER TABLE t DROP COLUMN room;
             ALTER TABLE t_old DROP COLUMN room;
             ALTER TABLE t_new DROP COLUMN room;"
        ),
        [(5, RuleId::Pgm009)]
    );
}

#[test]
fn a_table_created_in_the_file_stays_new_under_the_name_it_is_renamed_to() {
    assert_eq!(
        reported_lines(
            "CREATE TABLE a (id bigint NOT NULL, room text);
             ALTER TABLE a RENAME TO b;
             ALTER TABLE b DROP COLUMN room;
             ALTER TABLE b ALTER COLUMN id TYPE int;"
        ),
        []
    );
}

#[test]
fn a_table_created_under_a_name_renamed_away_is_new_only_from_its_create_on() {
    assert_eq!(
        reported_lines(
            "ALTER TABLE t ADD COLUMN early boolean NOT NULL;
             ALTER TABLE t RENAME TO t_old;
             CREATE TABLE t (id bigint NOT NULL, room text);
             ALTER TABLE t_old DROP COLUMN room;
             ALTER TABLE t DROP COLUMN room;"
        ),
        [(1, RuleId::Pgm008), (4, RuleId::Pgm009)]
    );
}

#[test]
fn a_rename_onto_a_taken_name_leaves_both_names_with_their_own_tables() {
    let findings = findings(
        &[RuleId::Pgm007],
        &[
            "CREATE TABLE orders (id bigint NOT NULL);",
            "CREATE TABLE taken (id integer NOT NULL);",
        ],
        &["ALTER TABLE orders RENAME TO taken;
           ALTER TABLE taken ALTER COLUMN id TYPE smallint;
           ALTER TABLE orders ALTER COLUMN id TYPE smallint;"],
    );

    let reported: Vec<(usize, bool, bool)> = findings
        .iter()
        .map(|finding| {
            (
                finding.start_line,
                finding
                    .message
                    .contains("'taken' ('id': int4 \u{2192} int2)"),
                finding
                    .message
                    .contains("'orders' ('id': int8 \u{2192} int2)"),
            )
        })
        .collect();
    assert_eq!(
        reported,
        [(2, true, false), (3, false, true)],
        "{findings:?}"
    );
}

#[test]
fn a_statement_on_the_new_name_of_a_renamed_unseen_table_is_reported_with_the_unseen_note() {
    let findings = findings(
        &ALTER_TABLE_RULES,
        HISTORY,
        &["ALTER TABLE legacy RENAME TO legacy_labels;
           ALTER TABLE legacy_labels DROP COLUMN note;"],
    );

    let messages: Vec<&str> = findings.iter().map(|f| f.message.as_str()).collect();
    assert_eq!(
        messages,
        [
            "Dropping column 'note' from existing table 'legacy_labels'. \
             The DDL is cheap but ensure no application code references this column. \
             The linter has not seen 'legacy_labels' created in the migration history: \
             it assumes the table exists and knows nothing else about it."
        ]
    );
}

#[test]
fn an_idempotent_swap_onto_a_name_never_seen_reports_nothing_on_that_name() {
    assert_eq!(
        reported_lines(
            "ALTER TABLE t_old DROP COLUMN IF EXISTS room;
             DROP TABLE IF EXISTS t_old;
             ALTER TABLE t RENAME TO t_old;"
        ),
        []
    );
}

#[rstest]
#[case::dropped_and_created_again(
    "DROP TABLE x;
     CREATE TABLE x (id bigint NOT NULL, room text);
     ALTER TABLE x DROP COLUMN room;"
)]
#[case::altered_before_it_is_dropped_and_created_again(
    "ALTER TABLE x DROP COLUMN room;
     DROP TABLE x;
     CREATE TABLE x (id bigint NOT NULL, room text);"
)]
#[case::altered_after_it_is_dropped(
    "DROP TABLE x;
     ALTER TABLE x DROP COLUMN room;"
)]
#[case::existing_table_altered(
    "ALTER TABLE x DROP COLUMN room;
     ALTER TABLE x ALTER COLUMN id TYPE int;"
)]
#[case::created_and_altered(
    "ALTER TABLE fresh DROP COLUMN room;
     CREATE TABLE fresh (id bigint NOT NULL, room text);
     ALTER TABLE fresh DROP COLUMN room;"
)]
#[case::unseen_table_altered(
    "ALTER TABLE legacy DROP COLUMN room;
     ALTER TABLE legacy ADD COLUMN flag boolean NOT NULL;"
)]
fn a_rename_of_another_table_in_the_file_changes_no_finding(#[case] statements_on_x: &str) {
    let with_a_rename_first = format!("ALTER TABLE y RENAME TO z;\n{statements_on_x}");
    let with_a_rename_last = format!("{statements_on_x}\nALTER TABLE y RENAME TO z;");

    let without = findings(&ALTER_TABLE_RULES, HISTORY, &[statements_on_x]);
    let rename_first = findings(&ALTER_TABLE_RULES, HISTORY, &[&with_a_rename_first]);
    let rename_last = findings(&ALTER_TABLE_RULES, HISTORY, &[&with_a_rename_last]);

    let messages = |findings: &[Finding], line_offset: usize| -> Vec<(usize, RuleId, String)> {
        findings
            .iter()
            .map(|f| (f.start_line - line_offset, f.rule_id, f.message.clone()))
            .collect()
    };
    assert_eq!(messages(&rename_first, 1), messages(&without, 0));
    assert_eq!(messages(&rename_last, 0), messages(&without, 0));
}

#[test]
fn dropping_and_creating_a_table_again_beside_an_unrelated_rename_keeps_the_table_new() {
    assert_eq!(
        reported_lines(
            "ALTER TABLE y RENAME TO z;
             DROP TABLE x;
             CREATE TABLE x (id bigint NOT NULL, room text);
             ALTER TABLE x DROP COLUMN room;"
        ),
        []
    );
}

#[test]
fn a_table_renamed_in_an_earlier_changed_file_is_judged_by_its_new_name_alone() {
    let existing_renamed = findings(
        &ALTER_TABLE_RULES,
        HISTORY,
        &[
            "ALTER TABLE bookings RENAME TO reservations;",
            "ALTER TABLE reservations DROP COLUMN room;",
        ],
    );
    let created_renamed = findings(
        &ALTER_TABLE_RULES,
        HISTORY,
        &[
            "CREATE TABLE fresh (id bigint NOT NULL, room text);
             ALTER TABLE fresh RENAME TO fresher;",
            "ALTER TABLE fresher DROP COLUMN room;",
        ],
    );

    let reported: Vec<(RuleId, &str)> = existing_renamed
        .iter()
        .map(|f| (f.rule_id, f.file.to_str().unwrap_or_default()))
        .collect();
    assert_eq!(reported, [(RuleId::Pgm009, "migrations/009.sql")]);
    assert!(created_renamed.is_empty(), "{created_renamed:?}");
}

#[test]
fn a_table_of_an_earlier_changed_file_renamed_in_this_file_stays_new_under_its_new_name() {
    let findings = findings(
        &ALTER_TABLE_RULES,
        HISTORY,
        &[
            "CREATE TABLE fresh (id bigint NOT NULL, room text);",
            "ALTER TABLE fresh RENAME TO fresher;
             ALTER TABLE fresher DROP COLUMN room;
             ALTER TABLE fresher ALTER COLUMN id TYPE int;
             ALTER TABLE fresher ADD COLUMN flag boolean NOT NULL;",
        ],
    );

    assert!(findings.is_empty(), "{findings:?}");
}

/// Line, rule and message of each finding the seven rules give for
/// `change`, one changed file on top of [`HISTORY`].
fn reported(change: &str) -> Vec<(usize, RuleId, String)> {
    findings(&ALTER_TABLE_RULES, HISTORY, &[change])
        .into_iter()
        .map(|finding| (finding.start_line, finding.rule_id, finding.message))
        .collect()
}

#[rstest]
#[case::rollback(
    "BEGIN;
     ALTER TABLE orders RENAME TO purchases;
     ROLLBACK;
     ALTER TABLE orders DROP COLUMN note;
     ALTER TABLE purchases DROP COLUMN note;",
    4
)]
#[case::rollback_without_a_begin(
    "ALTER TABLE orders RENAME TO purchases;
     ROLLBACK;
     ALTER TABLE orders DROP COLUMN note;
     ALTER TABLE purchases DROP COLUMN note;",
    3
)]
#[case::rollback_to_savepoint(
    "BEGIN;
     SAVEPOINT sp;
     ALTER TABLE orders RENAME TO purchases;
     ROLLBACK TO SAVEPOINT sp;
     COMMIT;
     ALTER TABLE orders DROP COLUMN note;
     ALTER TABLE purchases DROP COLUMN note;",
    6
)]
#[case::rollback_prepared(
    "BEGIN;
     ALTER TABLE orders RENAME TO purchases;
     PREPARE TRANSACTION 'p1';
     ROLLBACK PREPARED 'p1';
     ALTER TABLE orders DROP COLUMN note;
     ALTER TABLE purchases DROP COLUMN note;",
    5
)]
#[case::rollback_that_fails_to_parse(
    "ALTER TABLE orders RENAME TO purchases;
     ROLLBACK TO TO TO;
     ALTER TABLE orders DROP COLUMN note;
     ALTER TABLE purchases DROP COLUMN note;",
    3
)]
fn a_rename_in_a_file_that_rolls_something_back_is_not_followed(
    #[case] change: &str,
    #[case] line_of_the_statement_on_the_old_name: usize,
) {
    assert_eq!(
        reported_lines(change),
        [(line_of_the_statement_on_the_old_name, RuleId::Pgm009)]
    );
}

#[test]
fn a_statement_that_only_mentions_a_rollback_leaves_the_rename_followed() {
    assert_eq!(
        reported_lines(
            "COMMENT ON TABLE orders IS 'rollback plan';
             ALTER TABLE orders RENAME TO purchases;
             ALTER TABLE orders DROP COLUMN note;
             ALTER TABLE purchases DROP COLUMN note;"
        ),
        [(4, RuleId::Pgm009)]
    );
}

#[test]
fn a_rename_in_a_committed_transaction_is_followed() {
    assert_eq!(
        reported_lines(
            "BEGIN;
             ALTER TABLE orders RENAME TO purchases;
             COMMIT;
             ALTER TABLE orders DROP COLUMN note;
             ALTER TABLE purchases DROP COLUMN note;"
        ),
        [(5, RuleId::Pgm009)]
    );
}

#[test]
fn a_rollback_in_a_file_without_a_rename_changes_no_finding() {
    let statements = "ALTER TABLE x DROP COLUMN room;
                      DROP TABLE t;
                      CREATE TABLE t (id bigint NOT NULL, room text);
                      ALTER TABLE t DROP COLUMN room;
                      ALTER TABLE orders ALTER COLUMN id TYPE int;";
    let with_a_rollback =
        format!("{statements}\nBEGIN;\nALTER TABLE y ADD COLUMN c int;\nROLLBACK;");

    assert_eq!(reported(&with_a_rollback), reported(statements));
    assert_eq!(reported(statements).len(), 2);
}

#[test]
fn attach_partition_to_a_renamed_parent_is_still_judged_by_the_names_before_the_file() {
    let findings = findings(
        &[RuleId::Pgm005],
        &[
            "CREATE TABLE events (id bigint, at date) PARTITION BY RANGE (at);",
            "CREATE TABLE events_2024 (id bigint, at date);",
        ],
        &[
            "ALTER TABLE events RENAME TO happenings;
             ALTER TABLE happenings ATTACH PARTITION events_2024 FOR VALUES FROM ('2024-01-01') TO ('2025-01-01');",
        ],
    );

    assert!(findings.is_empty(), "{findings:?}");
}
