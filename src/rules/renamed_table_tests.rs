//! Statements on a table that an earlier statement of the same file
//! renamed. The rules behind `alter_table_check::check_alter_actions`, and
//! PGM005, PGM024, PGM201 and PGM203, judge the table the name means when
//! the statement runs: the renamed table under its new name, and whatever
//! took its old name under the old one. A name no rename of the file
//! touches is judged as in a file without a rename.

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

const DROP_AND_TRUNCATE_RULES: [RuleId; 2] = [RuleId::Pgm201, RuleId::Pgm203];

const HISTORY_WITH_FOREIGN_KEYS: &[&str] = &[
    "CREATE TABLE orders (id bigint PRIMARY KEY);",
    "CREATE TABLE order_lines (id bigint PRIMARY KEY, order_id bigint REFERENCES orders);",
    "CREATE TABLE t (id bigint PRIMARY KEY);",
    "CREATE TABLE t_refs (id bigint PRIMARY KEY, t_id bigint REFERENCES t);",
    "CREATE TABLE x (id bigint PRIMARY KEY);",
    "CREATE TABLE x_refs (id bigint PRIMARY KEY, x_id bigint REFERENCES x);",
    "CREATE TABLE y (id bigint PRIMARY KEY);",
    "CREATE TABLE taken (id bigint PRIMARY KEY);",
];

/// `DROP TABLE` or `TRUNCATE`, with the rule that reports it. A change
/// written with `DESTROY` is linted once with each.
#[derive(Debug, Clone, Copy)]
struct Destroy {
    keyword: &'static str,
    rule: RuleId,
}

const DROP_TABLE: Destroy = Destroy {
    keyword: "DROP TABLE",
    rule: RuleId::Pgm201,
};

const TRUNCATE: Destroy = Destroy {
    keyword: "TRUNCATE",
    rule: RuleId::Pgm203,
};

impl Destroy {
    fn findings(self, change: &str) -> Vec<Finding> {
        findings(
            &DROP_AND_TRUNCATE_RULES,
            HISTORY_WITH_FOREIGN_KEYS,
            &[&change.replace("DESTROY", self.keyword)],
        )
    }

    /// Line, rule and the table the message names, per finding.
    fn reported(self, change: &str) -> Vec<(usize, RuleId, String)> {
        self.findings(change)
            .iter()
            .map(|finding| {
                let named = finding.message.split('\'').nth(1).unwrap_or_default();
                (finding.start_line, finding.rule_id, named.to_string())
            })
            .collect()
    }

    fn on(self, line: usize, table: &str) -> (usize, RuleId, String) {
        (line, self.rule, table.to_string())
    }
}

#[test]
fn dropping_a_table_renamed_earlier_in_the_file_is_reported_under_the_new_name() {
    let findings = DROP_TABLE.findings(
        "ALTER TABLE orders RENAME TO purchases;
         DESTROY purchases;",
    );

    let reported: Vec<(usize, RuleId, Severity, &str)> = findings
        .iter()
        .map(|f| (f.start_line, f.rule_id, f.severity, f.message.as_str()))
        .collect();
    assert_eq!(
        reported,
        [(
            2,
            RuleId::Pgm201,
            Severity::Minor,
            "DROP TABLE 'purchases' removes an existing table. \
             This is irreversible and all data will be lost."
        )]
    );
}

#[test]
fn truncating_a_table_renamed_earlier_in_the_file_is_reported_under_the_new_name() {
    let findings = TRUNCATE.findings(
        "ALTER TABLE orders RENAME TO purchases;
         DESTROY purchases;",
    );

    let reported: Vec<(usize, RuleId, Severity, &str)> = findings
        .iter()
        .map(|f| (f.start_line, f.rule_id, f.severity, f.message.as_str()))
        .collect();
    assert_eq!(
        reported,
        [(
            2,
            RuleId::Pgm203,
            Severity::Minor,
            "TRUNCATE TABLE 'purchases' removes all rows from an existing table. \
             This is irreversible and does not fire ON DELETE triggers."
        )]
    );
}

#[rstest]
fn after_a_swap_the_old_table_is_reported_under_its_new_name_and_the_new_table_is_not(
    #[values(DROP_TABLE, TRUNCATE)] destroy: Destroy,
) {
    let swap = "CREATE TABLE t_new (id bigint PRIMARY KEY);
                ALTER TABLE t RENAME TO t_old;
                ALTER TABLE t_new RENAME TO t;";

    assert_eq!(
        destroy.reported(&format!("{swap}\nDESTROY t_old;")),
        [destroy.on(4, "t_old")]
    );
    assert_eq!(destroy.reported(&format!("{swap}\nDESTROY t;")), []);
    assert_eq!(destroy.reported(&format!("{swap}\nDESTROY t CASCADE;")), []);
}

#[rstest]
fn cascade_on_a_renamed_table_lists_the_tables_with_a_foreign_key_to_it_from_before_the_file(
    #[values(DROP_TABLE, TRUNCATE)] destroy: Destroy,
) {
    let findings = destroy.findings(
        "CREATE TABLE t_new (id bigint PRIMARY KEY);
         ALTER TABLE t RENAME TO t_old;
         ALTER TABLE t_new RENAME TO t;
         DESTROY t_old CASCADE;",
    );

    let [finding] = findings.as_slice() else {
        panic!("expected one finding, got {findings:?}");
    };
    assert_eq!(
        (finding.start_line, finding.rule_id, finding.severity),
        (4, destroy.rule, Severity::Major)
    );
    assert!(finding.message.contains("'t_old' CASCADE"), "{finding:?}");
    assert!(
        finding
            .message
            .ends_with("Known FK dependencies from: t_refs."),
        "{finding:?}"
    );
}

#[rstest]
fn cascade_lists_a_referencing_table_renamed_in_the_file_under_its_name_from_before_the_file(
    #[values(DROP_TABLE, TRUNCATE)] destroy: Destroy,
) {
    let findings = destroy.findings(
        "ALTER TABLE order_lines RENAME TO purchase_lines;
         ALTER TABLE orders RENAME TO purchases;
         DESTROY purchases CASCADE;",
    );

    let [finding] = findings.as_slice() else {
        panic!("expected one finding, got {findings:?}");
    };
    assert!(
        finding.message.contains("'purchases' CASCADE"),
        "{finding:?}"
    );
    assert!(
        finding
            .message
            .ends_with("Known FK dependencies from: order_lines."),
        "{finding:?}"
    );
}

#[rstest]
fn a_table_created_and_renamed_in_the_file_is_not_reported_when_dropped_or_truncated(
    #[values(DROP_TABLE, TRUNCATE)] destroy: Destroy,
) {
    assert_eq!(
        destroy.reported(
            "CREATE TABLE a (id bigint PRIMARY KEY);
             ALTER TABLE a RENAME TO b;
             DESTROY b;"
        ),
        []
    );
}

#[rstest]
fn only_the_last_name_of_a_rename_chain_is_reported_when_dropped_or_truncated(
    #[values(DROP_TABLE, TRUNCATE)] destroy: Destroy,
    #[values(("c", true), ("b", false), ("orders", false))] name_and_reported: (&str, bool),
) {
    let (name, is_reported) = name_and_reported;
    let change = format!(
        "ALTER TABLE orders RENAME TO b;
         ALTER TABLE b RENAME TO c;
         DESTROY {name};"
    );

    let expected = if is_reported {
        vec![destroy.on(3, name)]
    } else {
        Vec::new()
    };
    assert_eq!(destroy.reported(&change), expected);
}

#[rstest]
fn the_old_table_is_reported_under_its_new_name_when_the_file_creates_a_table_under_the_old_one(
    #[values(DROP_TABLE, TRUNCATE)] destroy: Destroy,
) {
    assert_eq!(
        destroy.reported(
            "ALTER TABLE t RENAME TO t_old;
             CREATE TABLE t (id bigint PRIMARY KEY);
             DESTROY t_old;"
        ),
        [destroy.on(3, "t_old")]
    );
    assert_eq!(
        destroy.reported(
            "ALTER TABLE t RENAME TO t_old;
             CREATE TABLE t (id bigint PRIMARY KEY);
             DESTROY t;"
        ),
        []
    );
}

#[test]
fn truncating_a_table_before_it_is_renamed_away_and_created_again_is_reported() {
    assert_eq!(
        TRUNCATE.reported(
            "DESTROY t;
             ALTER TABLE t RENAME TO t_old;
             CREATE TABLE t (id bigint PRIMARY KEY);
             DESTROY t;"
        ),
        [TRUNCATE.on(1, "t")]
    );
}

#[test]
fn dropping_a_table_whose_name_a_later_accepted_rename_takes_is_reported() {
    assert_eq!(
        DROP_TABLE.reported(
            "DESTROY t;
             CREATE TABLE t (id bigint PRIMARY KEY);
             ALTER TABLE t RENAME TO t_old;
             CREATE TABLE t (id bigint PRIMARY KEY);
             DESTROY t;
             DESTROY t_old;"
        ),
        [DROP_TABLE.on(1, "t")]
    );
}

#[test]
fn a_rename_of_a_table_the_file_already_dropped_is_rejected_and_leaves_the_drop_unreported() {
    assert_eq!(
        DROP_TABLE.reported(
            "DESTROY t;
             ALTER TABLE t RENAME TO t_old;
             CREATE TABLE t (id bigint PRIMARY KEY);"
        ),
        []
    );
}

#[rstest]
fn after_a_rename_onto_a_taken_name_both_names_are_reported_as_their_own_tables(
    #[values(DROP_TABLE, TRUNCATE)] destroy: Destroy,
) {
    assert_eq!(
        destroy.reported(
            "ALTER TABLE orders RENAME TO taken;
             DESTROY taken;
             DESTROY orders CASCADE;"
        ),
        [destroy.on(2, "taken"), destroy.on(3, "orders")]
    );
    let findings = destroy.findings(
        "ALTER TABLE orders RENAME TO taken;
         DESTROY orders CASCADE;",
    );
    assert!(
        findings[0]
            .message
            .ends_with("Known FK dependencies from: order_lines."),
        "{findings:?}"
    );
}

#[rstest]
fn the_new_name_of_a_renamed_unseen_table_is_reported_with_the_unseen_note(
    #[values(DROP_TABLE, TRUNCATE)] destroy: Destroy,
) {
    let findings = destroy.findings(
        "ALTER TABLE legacy RENAME TO legacy_labels;
         DESTROY legacy_labels;",
    );

    let reported: Vec<(usize, RuleId, bool)> = findings
        .iter()
        .map(|f| {
            (
                f.start_line,
                f.rule_id,
                f.message.ends_with(
                    "The linter has not seen 'legacy_labels' created in the migration \
                     history: it assumes the table exists and knows nothing else about it.",
                ),
            )
        })
        .collect();
    assert_eq!(reported, [(2, destroy.rule, true)], "{findings:?}");
}

#[test]
fn an_idempotent_swap_that_first_drops_a_name_never_seen_reports_no_drop() {
    assert_eq!(
        DROP_TABLE.reported(
            "DESTROY IF EXISTS t_old;
             ALTER TABLE t RENAME TO t_old;"
        ),
        []
    );
}

#[rstest]
#[case::rollback(
    "BEGIN;
     ALTER TABLE orders RENAME TO purchases;
     ROLLBACK;
     DESTROY purchases;
     DESTROY orders;",
    5
)]
#[case::rollback_to_savepoint(
    "BEGIN;
     SAVEPOINT sp;
     ALTER TABLE orders RENAME TO purchases;
     ROLLBACK TO SAVEPOINT sp;
     COMMIT;
     DESTROY purchases;
     DESTROY orders;",
    7
)]
fn drop_and_truncate_do_not_follow_a_rename_in_a_file_that_rolls_something_back(
    #[case] change: &str,
    #[case] line_of_the_statement_on_the_old_name: usize,
    #[values(DROP_TABLE, TRUNCATE)] destroy: Destroy,
) {
    assert_eq!(
        destroy.reported(change),
        [destroy.on(line_of_the_statement_on_the_old_name, "orders")]
    );
}

#[rstest]
fn each_table_of_one_statement_is_judged_as_the_table_its_name_means_there(
    #[values(DROP_TABLE, TRUNCATE)] destroy: Destroy,
) {
    assert_eq!(
        destroy.reported(
            "CREATE TABLE fresh (id bigint PRIMARY KEY);
             ALTER TABLE orders RENAME TO purchases;
             DESTROY fresh, purchases, orders, x;"
        ),
        [destroy.on(3, "purchases"), destroy.on(3, "x")]
    );
    assert_eq!(
        destroy.reported(
            "CREATE TABLE t_new (id bigint PRIMARY KEY);
             ALTER TABLE t RENAME TO t_old;
             ALTER TABLE t_new RENAME TO t;
             DESTROY t, t_old;"
        ),
        [destroy.on(4, "t_old")]
    );
}

#[rstest]
fn a_table_of_an_earlier_changed_file_renamed_in_this_file_is_not_reported_when_dropped_or_truncated(
    #[values(DROP_TABLE, TRUNCATE)] destroy: Destroy,
) {
    let findings = findings(
        &DROP_AND_TRUNCATE_RULES,
        HISTORY_WITH_FOREIGN_KEYS,
        &[
            "CREATE TABLE fresh (id bigint PRIMARY KEY);",
            &"ALTER TABLE fresh RENAME TO fresher;
              DESTROY fresher;"
                .replace("DESTROY", destroy.keyword),
        ],
    );

    assert!(findings.is_empty(), "{findings:?}");
}

#[rstest]
#[case::dropped_and_created_again(
    "DROP TABLE x;
     CREATE TABLE x (id bigint PRIMARY KEY);"
)]
#[case::dropped_if_exists_and_created_again(
    "DROP TABLE IF EXISTS x;
     CREATE TABLE x (id bigint PRIMARY KEY);"
)]
#[case::truncated_then_dropped_and_created_again(
    "TRUNCATE x;
     DROP TABLE x CASCADE;
     CREATE TABLE x (id bigint PRIMARY KEY);
     TRUNCATE x CASCADE;"
)]
#[case::existing_table_truncated_and_dropped(
    "TRUNCATE x CASCADE;
     TRUNCATE x;
     DROP TABLE x;
     DROP TABLE x CASCADE;"
)]
#[case::created_then_truncated_and_dropped(
    "TRUNCATE fresh;
     CREATE TABLE fresh (id bigint PRIMARY KEY);
     TRUNCATE fresh;
     DROP TABLE fresh CASCADE;"
)]
#[case::unseen_table_truncated_and_dropped(
    "TRUNCATE legacy CASCADE;
     DROP TABLE IF EXISTS legacy;"
)]
#[case::several_tables_in_one_statement("DROP TABLE x, legacy, taken CASCADE;")]
fn a_rename_of_another_table_in_the_file_changes_no_drop_or_truncate_finding(
    #[case] statements_on_other_tables: &str,
) {
    let with_a_rename_first = format!("ALTER TABLE y RENAME TO z;\n{statements_on_other_tables}");
    let with_a_rename_last = format!("{statements_on_other_tables}\nALTER TABLE y RENAME TO z;");
    let lint = |change: &str, line_offset: usize| -> Vec<_> {
        findings(
            &DROP_AND_TRUNCATE_RULES,
            HISTORY_WITH_FOREIGN_KEYS,
            &[change],
        )
        .into_iter()
        .map(|f| {
            (
                f.start_line - line_offset,
                f.rule_id,
                f.severity,
                f.message,
                f.dedup_key,
                f.has_unseen_table_note,
            )
        })
        .collect()
    };

    let without = lint(statements_on_other_tables, 0);

    assert_eq!(lint(&with_a_rename_first, 1), without);
    assert_eq!(lint(&with_a_rename_last, 0), without);
}

#[test]
fn findings_on_one_table_under_two_names_share_a_dedup_key_and_two_tables_under_one_name_do_not() {
    let findings = TRUNCATE.findings(
        "DESTROY orders;
         ALTER TABLE orders RENAME TO purchases;
         DESTROY purchases;
         ALTER TABLE t RENAME TO orders;
         DESTROY orders;",
    );

    let named_and_key: Vec<(&str, Option<&str>)> = findings
        .iter()
        .map(|finding| {
            (
                finding.message.split('\'').nth(1).unwrap_or_default(),
                finding.dedup_key.as_ref().map(|key| key.name.as_str()),
            )
        })
        .collect();
    assert_eq!(
        named_and_key,
        [
            ("orders", Some("orders")),
            ("purchases", Some("orders")),
            ("orders", Some("t")),
        ]
    );
}

#[test]
fn two_history_tables_dropped_under_one_name_in_one_file_are_both_reported_after_dedup() {
    let mut findings = findings(
        &[RuleId::Pgm201],
        &[
            "CREATE TABLE z (id bigint PRIMARY KEY);",
            "CREATE TABLE orders (id bigint PRIMARY KEY);",
        ],
        &["DROP TABLE z;
           ALTER TABLE orders RENAME TO z;
           DROP TABLE z;"],
    );

    crate::rules::dedup_findings(&mut findings);

    let reported: Vec<(usize, RuleId, &str)> = findings
        .iter()
        .map(|f| (f.start_line, f.rule_id, f.message.as_str()))
        .collect();
    let message = "DROP TABLE 'z' removes an existing table. \
                   This is irreversible and all data will be lost.";
    assert_eq!(
        reported,
        [(1, RuleId::Pgm201, message), (3, RuleId::Pgm201, message)]
    );
}

const PARTITION_RULES: [RuleId; 2] = [RuleId::Pgm005, RuleId::Pgm024];

const PARTITIONED_HISTORY: &[&str] = &[
    "CREATE TABLE events (id bigint, at date) PARTITION BY RANGE (at);",
    "CREATE TABLE events_2023 PARTITION OF events FOR VALUES FROM ('2023-01-01') TO ('2024-01-01');",
    "CREATE TABLE events_2024 PARTITION OF events FOR VALUES FROM ('2024-01-01') TO ('2025-01-01');",
    "CREATE TABLE readings (id bigint, at date) PARTITION BY RANGE (at);",
    "CREATE TABLE readings_2023 PARTITION OF readings FOR VALUES FROM ('2023-01-01') TO ('2024-01-01');",
    "CREATE TABLE loose (id bigint, at date);",
    "CREATE TABLE checked (id bigint, at date, CONSTRAINT checked_at CHECK (at >= '2025-01-01' AND at < '2026-01-01'));",
    "CREATE TABLE y (id bigint);",
    "CREATE SCHEMA audit;",
    "CREATE TABLE audit.trail (id bigint, at date) PARTITION BY RANGE (at);",
    "CREATE TABLE audit.trail_2023 PARTITION OF audit.trail FOR VALUES FROM ('2023-01-01') TO ('2024-01-01');",
    "CREATE TABLE audit.other (id bigint);",
];

fn partition_findings(change: &str) -> Vec<Finding> {
    findings(&PARTITION_RULES, PARTITIONED_HISTORY, &[change])
}

fn partition_findings_one_statement_at_a_time(change: &str) -> Vec<Finding> {
    let change = ChangedMigration {
        sql: change,
        transaction_mode: TransactionMode::OneStatementAtATime,
    };
    findings_per_changed_migration(&PARTITION_RULES, PARTITIONED_HISTORY, &[change])
        .into_iter()
        .flatten()
        .collect()
}

fn lines_and_rules(findings: &[Finding]) -> Vec<(usize, RuleId)> {
    findings
        .iter()
        .map(|finding| (finding.start_line, finding.rule_id))
        .collect()
}

#[test]
fn dropping_a_partition_of_a_parent_renamed_earlier_in_the_file_names_the_parent_as_renamed() {
    let findings = partition_findings(
        "ALTER TABLE events RENAME TO happenings;
         DROP TABLE events_2023;",
    );

    let reported: Vec<(usize, RuleId, Severity, &str)> = findings
        .iter()
        .map(|f| (f.start_line, f.rule_id, f.severity, f.message.as_str()))
        .collect();
    assert_eq!(
        reported,
        [(
            2,
            RuleId::Pgm024,
            Severity::Major,
            "DROP TABLE 'events_2023' is a partition of 'happenings': this acquires ACCESS \
             EXCLUSIVE on 'happenings' for the duration, blocking all reads and writes \
             routed through it until commit \u{2014} and the data is permanently lost. \
             DETACH PARTITION 'events_2023' CONCURRENTLY first, then drop the \
             now-standalone table."
        )]
    );
}

#[test]
fn dropping_a_partition_before_its_parent_is_renamed_names_the_parent_as_it_was() {
    let findings = partition_findings(
        "DROP TABLE events_2023;
         ALTER TABLE events RENAME TO happenings;
         DROP TABLE events_2024;",
    );

    let parents: Vec<(usize, bool, bool)> = findings
        .iter()
        .map(|f| {
            (
                f.start_line,
                f.message.contains("is a partition of 'events'"),
                f.message.contains("is a partition of 'happenings'"),
            )
        })
        .collect();
    assert_eq!(
        parents,
        [(1, true, false), (3, false, true)],
        "{findings:?}"
    );
}

#[test]
fn a_parent_renamed_twice_is_named_by_its_last_name_before_the_statement() {
    let findings = partition_findings(
        "ALTER TABLE events RENAME TO happenings;
         ALTER TABLE happenings RENAME TO occurrences;
         DROP TABLE events_2023;
         ALTER TABLE occurrences RENAME TO events;
         DROP TABLE events_2024;",
    );

    let parents: Vec<(usize, &str)> = findings
        .iter()
        .map(|f| (f.start_line, parent_named_by(f)))
        .collect();
    assert_eq!(parents, [(3, "occurrences"), (5, "events")], "{findings:?}");
}

#[test]
fn a_parent_in_a_written_schema_is_named_by_its_bare_new_name_after_a_rename() {
    let findings = partition_findings(
        "DROP TABLE audit.trail_2023;
         ALTER TABLE audit.trail RENAME TO log;
         DROP TABLE audit.trail_2023;",
    );

    let parents: Vec<(usize, &str)> = findings
        .iter()
        .map(|f| (f.start_line, parent_named_by(f)))
        .collect();
    assert_eq!(parents, [(1, "audit.trail"), (3, "log")], "{findings:?}");
}

fn parent_named_by(finding: &Finding) -> &str {
    finding.message.split('\'').nth(3).unwrap_or_default()
}

#[test]
fn a_rejected_rename_onto_the_parents_name_leaves_the_parent_named_as_before_the_file() {
    let findings = partition_findings(
        "ALTER TABLE audit.other RENAME TO trail;
         DROP TABLE audit.trail_2023;",
    );

    let parents: Vec<(usize, &str)> = findings
        .iter()
        .map(|f| (f.start_line, parent_named_by(f)))
        .collect();
    assert_eq!(parents, [(2, "audit.trail")], "{findings:?}");
}

#[test]
fn a_parent_renamed_away_and_back_is_named_as_before_the_file() {
    let findings = partition_findings(
        "ALTER TABLE audit.trail RENAME TO log;
         ALTER TABLE audit.log RENAME TO trail;
         DROP TABLE audit.trail_2023;",
    );

    let parents: Vec<(usize, &str)> = findings
        .iter()
        .map(|f| (f.start_line, parent_named_by(f)))
        .collect();
    assert_eq!(parents, [(3, "audit.trail")], "{findings:?}");
}

#[test]
fn dropping_a_renamed_partition_that_an_earlier_changed_file_created_is_reported() {
    let findings = findings(
        &PARTITION_RULES,
        PARTITIONED_HISTORY,
        &[
            "CREATE TABLE events_2026 PARTITION OF events FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');",
            "ALTER TABLE events_2026 RENAME TO e26;
             DROP TABLE e26;",
        ],
    );

    let reported: Vec<(&str, usize, RuleId, &str)> = findings
        .iter()
        .map(|f| {
            (
                f.file.to_str().unwrap_or_default(),
                f.start_line,
                f.rule_id,
                parent_named_by(f),
            )
        })
        .collect();
    assert_eq!(
        reported,
        [
            ("migrations/013.sql", 1, RuleId::Pgm024, "events"),
            ("migrations/014.sql", 2, RuleId::Pgm024, "events"),
        ],
        "{findings:?}"
    );
}

#[test]
fn dropping_a_partition_renamed_earlier_in_the_file_is_reported_under_its_new_name() {
    let findings = partition_findings(
        "ALTER TABLE events_2023 RENAME TO events_2023_old;
         DROP TABLE events_2023_old;
         DROP TABLE events_2023;",
    );

    assert_eq!(lines_and_rules(&findings), [(2, RuleId::Pgm024)]);
    assert!(
        findings[0]
            .message
            .starts_with("DROP TABLE 'events_2023_old' is a partition of 'events':"),
        "{findings:?}"
    );
}

#[test]
fn creating_a_partition_of_a_parent_renamed_earlier_in_the_file_is_reported() {
    let findings = partition_findings(
        "ALTER TABLE events RENAME TO happenings;
         CREATE TABLE happenings_2025 PARTITION OF happenings FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');
         CREATE TABLE events_2026 PARTITION OF events FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');",
    );

    assert_eq!(lines_and_rules(&findings), [(2, RuleId::Pgm024)]);
    assert!(
        findings[0].message.starts_with(
            "CREATE TABLE 'happenings_2025' PARTITION OF 'happenings' acquires ACCESS EXCLUSIVE"
        ),
        "{findings:?}"
    );
    assert!(
        !findings[0].message.contains("has not seen"),
        "{findings:?}"
    );
}

#[test]
fn one_parent_locked_under_two_names_in_one_transaction_is_one_parent() {
    let findings = partition_findings(
        "DROP TABLE events_2023;
         ALTER TABLE events RENAME TO happenings;
         CREATE TABLE happenings_2025 PARTITION OF happenings FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');",
    );

    let reported: Vec<(usize, Severity, Option<&str>)> = findings
        .iter()
        .map(|f| {
            (
                f.start_line,
                f.severity,
                f.dedup_key.as_ref().map(|key| key.name.as_str()),
            )
        })
        .collect();
    assert_eq!(
        reported,
        [
            (1, Severity::Major, Some("events")),
            (3, Severity::Major, Some("events"))
        ],
        "{findings:?}"
    );
}

#[test]
fn two_parents_locked_in_one_transaction_are_listed_by_their_names_as_of_each_first_lock() {
    let findings = partition_findings(
        "ALTER TABLE events RENAME TO happenings;
         DROP TABLE events_2023;
         DROP TABLE readings_2023;",
    );

    let reported: Vec<(usize, Severity, bool)> = findings
        .iter()
        .map(|f| {
            (
                f.start_line,
                f.severity,
                f.message
                    .contains("on 2 partitioned parents ('happenings', 'readings')"),
            )
        })
        .collect();
    assert_eq!(
        reported,
        [(2, Severity::Critical, true), (3, Severity::Critical, true)],
        "{findings:?}"
    );
}

#[rstest]
#[case::under_its_new_name(
    "ALTER TABLE events RENAME TO happenings;
     DROP TABLE events_2023;
     DROP TABLE happenings;"
)]
#[case::under_its_new_name_before_the_partition(
    "ALTER TABLE events RENAME TO happenings;
     DROP TABLE happenings;
     DROP TABLE IF EXISTS events_2023;"
)]
#[case::after_a_swap(
    "CREATE TABLE events_new (id bigint, at date) PARTITION BY RANGE (at);
     ALTER TABLE events RENAME TO events_old;
     ALTER TABLE events_new RENAME TO events;
     DROP TABLE events_2023;
     DROP TABLE events_old;"
)]
#[case::created_into_then_dropped(
    "ALTER TABLE events RENAME TO happenings;
     CREATE TABLE happenings_2025 PARTITION OF happenings FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');
     DROP TABLE happenings;"
)]
fn no_parent_lock_is_reported_when_the_file_drops_the_renamed_parent(#[case] change: &str) {
    let findings = partition_findings(change);

    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn dropping_the_new_table_under_a_parents_old_name_leaves_the_lock_on_the_old_parent_reported() {
    let findings = partition_findings(
        "CREATE TABLE events_new (id bigint, at date) PARTITION BY RANGE (at);
         ALTER TABLE events RENAME TO events_old;
         ALTER TABLE events_new RENAME TO events;
         DROP TABLE events_2023;
         DROP TABLE events;",
    );

    assert_eq!(lines_and_rules(&findings), [(4, RuleId::Pgm024)]);
    assert!(
        findings[0]
            .message
            .contains("is a partition of 'events_old'"),
        "{findings:?}"
    );
}

#[test]
fn after_a_swap_a_partition_of_the_new_table_locks_no_existing_parent() {
    let findings = partition_findings(
        "CREATE TABLE events_new (id bigint, at date) PARTITION BY RANGE (at);
         ALTER TABLE events RENAME TO events_old;
         ALTER TABLE events_new RENAME TO events;
         CREATE TABLE events_2025 PARTITION OF events FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');
         CREATE TABLE events_old_2025 PARTITION OF events_old FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');",
    );

    assert_eq!(lines_and_rules(&findings), [(5, RuleId::Pgm024)]);
}

#[test]
fn a_partition_of_a_parent_renamed_away_and_created_again_still_locks_the_old_parent() {
    let findings = partition_findings(
        "ALTER TABLE events RENAME TO events_old;
         CREATE TABLE events (id bigint, at date) PARTITION BY RANGE (at);
         DROP TABLE events_2023;
         CREATE TABLE events_2025 PARTITION OF events FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');",
    );

    assert_eq!(lines_and_rules(&findings), [(3, RuleId::Pgm024)]);
    assert!(
        findings[0]
            .message
            .contains("is a partition of 'events_old'"),
        "{findings:?}"
    );
}

#[rstest]
#[case::detached_under_its_new_name(
    "ALTER TABLE events_2023 RENAME TO events_2023_old;
     ALTER TABLE events DETACH PARTITION events_2023_old CONCURRENTLY;
     DROP TABLE events_2023_old;"
)]
#[case::detached_then_renamed(
    "ALTER TABLE events DETACH PARTITION events_2023 CONCURRENTLY;
     ALTER TABLE events_2023 RENAME TO events_2023_old;
     DROP TABLE events_2023_old;"
)]
#[case::detached_from_the_renamed_parent(
    "ALTER TABLE events RENAME TO happenings;
     ALTER TABLE happenings DETACH PARTITION events_2023 CONCURRENTLY;
     DROP TABLE events_2023;"
)]
fn dropping_a_partition_the_file_detached_first_is_not_reported_whatever_was_renamed(
    #[case] change: &str,
) {
    let findings = partition_findings_one_statement_at_a_time(change);

    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn detaching_another_table_under_a_partitions_old_name_does_not_excuse_the_partitions_drop() {
    let findings = partition_findings_one_statement_at_a_time(
        "ALTER TABLE events_2023 RENAME TO events_2023_old;
         ALTER TABLE events_2024 RENAME TO events_2023;
         ALTER TABLE events DETACH PARTITION events_2023 CONCURRENTLY;
         DROP TABLE events_2023_old;
         DROP TABLE events_2023;",
    );

    assert_eq!(lines_and_rules(&findings), [(4, RuleId::Pgm024)]);
}

#[test]
fn attaching_to_a_parent_renamed_earlier_in_the_file_is_reported_under_the_new_name() {
    let findings = partition_findings(
        "ALTER TABLE events RENAME TO happenings;
         ALTER TABLE happenings ATTACH PARTITION loose FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');",
    );

    let reported: Vec<(usize, RuleId, Severity)> = findings
        .iter()
        .map(|f| (f.start_line, f.rule_id, f.severity))
        .collect();
    assert_eq!(reported, [(2, RuleId::Pgm005, Severity::Major)]);
    assert!(
        findings[0]
            .message
            .starts_with("ATTACH PARTITION of existing table 'loose' to 'happenings' will scan"),
        "{findings:?}"
    );
    assert!(
        !findings[0].message.contains("has not seen"),
        "{findings:?}"
    );
}

#[test]
fn attaching_a_table_renamed_earlier_in_the_file_is_reported_under_its_new_name() {
    let findings = partition_findings(
        "ALTER TABLE loose RENAME TO events_2025;
         ALTER TABLE events ATTACH PARTITION events_2025 FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');",
    );

    assert_eq!(lines_and_rules(&findings), [(2, RuleId::Pgm005)]);
    assert!(
        findings[0]
            .message
            .starts_with("ATTACH PARTITION of existing table 'events_2025' to 'events' will scan"),
        "{findings:?}"
    );
}

#[rstest]
#[case::child_renamed(
    "ALTER TABLE checked RENAME TO events_2025;
     ALTER TABLE events ATTACH PARTITION events_2025 FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');"
)]
#[case::parent_renamed(
    "ALTER TABLE events RENAME TO happenings;
     ALTER TABLE happenings ATTACH PARTITION checked FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');"
)]
#[case::both_renamed(
    "ALTER TABLE events RENAME TO happenings;
     ALTER TABLE checked RENAME TO happenings_2025;
     ALTER TABLE happenings ATTACH PARTITION happenings_2025 FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');"
)]
fn attaching_a_table_with_a_validated_check_on_the_partition_key_is_not_reported_after_a_rename(
    #[case] change: &str,
) {
    let findings = partition_findings(change);

    assert!(findings.is_empty(), "{findings:?}");
}

#[rstest]
#[case::child_created_and_renamed(
    "CREATE TABLE fresh (id bigint, at date);
     ALTER TABLE fresh RENAME TO events_2025;
     ALTER TABLE events ATTACH PARTITION events_2025 FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');"
)]
#[case::parent_created_and_renamed(
    "CREATE TABLE fresh (id bigint, at date) PARTITION BY RANGE (at);
     ALTER TABLE fresh RENAME TO fresher;
     ALTER TABLE fresher ATTACH PARTITION loose FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');"
)]
#[case::new_table_under_an_existing_tables_old_name(
    "ALTER TABLE loose RENAME TO loose_old;
     CREATE TABLE loose (id bigint, at date);
     ALTER TABLE events ATTACH PARTITION loose FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');"
)]
#[case::new_parent_under_an_existing_parents_old_name(
    "CREATE TABLE events_new (id bigint, at date) PARTITION BY RANGE (at);
     ALTER TABLE events RENAME TO events_old;
     ALTER TABLE events_new RENAME TO events;
     ALTER TABLE events ATTACH PARTITION loose FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');"
)]
fn attaching_a_new_table_or_to_a_new_parent_is_not_reported_after_a_rename(#[case] change: &str) {
    let findings = partition_findings(change);

    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn attaching_under_a_name_the_table_no_longer_has_is_not_reported() {
    let findings = partition_findings(
        "ALTER TABLE events RENAME TO happenings;
         ALTER TABLE loose RENAME TO looser;
         ALTER TABLE events ATTACH PARTITION looser FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');
         ALTER TABLE happenings ATTACH PARTITION loose FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');",
    );

    assert!(findings.is_empty(), "{findings:?}");
}

#[rstest]
#[case::rollback(
    "BEGIN;
     ALTER TABLE events RENAME TO happenings;
     ROLLBACK;
     DROP TABLE events_2023;
     ALTER TABLE happenings ATTACH PARTITION loose FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');
     ALTER TABLE events ATTACH PARTITION loose FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');"
)]
fn the_partition_rules_do_not_follow_a_rename_in_a_file_that_rolls_something_back(
    #[case] change: &str,
) {
    let findings = partition_findings(change);

    assert_eq!(
        lines_and_rules(&findings),
        [(6, RuleId::Pgm005), (4, RuleId::Pgm024)]
    );
    assert!(
        findings[1].message.contains("is a partition of 'events'"),
        "{findings:?}"
    );
}

#[rstest]
#[case::partition_dropped("DROP TABLE events_2023;")]
#[case::partitions_of_two_parents_dropped(
    "DROP TABLE events_2023;
     DROP TABLE readings_2023, audit.trail_2023;"
)]
#[case::parent_dropped_after_its_partition(
    "DROP TABLE events_2023;
     DROP TABLE events;"
)]
#[case::partition_detached_then_dropped(
    "ALTER TABLE events DETACH PARTITION events_2023;
     DROP TABLE events_2023;"
)]
#[case::partition_created_and_dropped_again(
    "CREATE TABLE events_2025 PARTITION OF events FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');
     DROP TABLE events_2025;
     CREATE TABLE legacy_2025 PARTITION OF legacy FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');"
)]
#[case::schema_dropped(
    "DROP TABLE audit.trail_2023;
     DROP SCHEMA audit CASCADE;"
)]
#[case::attached(
    "ALTER TABLE events ATTACH PARTITION loose FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');
     ALTER TABLE readings ATTACH PARTITION checked FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');
     ALTER TABLE legacy ATTACH PARTITION legacy_2025 FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');
     CREATE TABLE fresh (id bigint, at date);
     ALTER TABLE events ATTACH PARTITION fresh FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');"
)]
fn a_rename_of_another_table_in_the_file_changes_no_partition_finding(
    #[case] partition_statements: &str,
) {
    let with_a_rename_first = format!("ALTER TABLE y RENAME TO z;\n{partition_statements}");
    let with_a_rename_last = format!("{partition_statements}\nALTER TABLE y RENAME TO z;");
    let lint = |change: &str, line_offset: usize| -> Vec<_> {
        partition_findings(change)
            .into_iter()
            .map(|f| {
                (
                    f.start_line - line_offset,
                    f.rule_id,
                    f.severity,
                    f.message,
                    f.dedup_key,
                    f.has_unseen_table_note,
                )
            })
            .collect()
    };

    let without = lint(partition_statements, 0);

    assert_eq!(lint(&with_a_rename_first, 1), without);
    assert_eq!(lint(&with_a_rename_last, 0), without);
}
