//! Statements on a table the linter has not seen created: one that was
//! there before the migration history starts. The rules that report a
//! statement on an existing table report it on such a table too, and say
//! that the table is unseen. A table the changed files create stays new,
//! and a table the history has created or dropped is not unseen.

use std::collections::BTreeSet;

use rstest::rstest;

use crate::input::TransactionMode;
use crate::rules::test_helpers::{ChangedMigration, findings_per_changed_migration};
use crate::rules::{Finding, RuleId};

const UNSEEN_TABLE_NOTE_ENDING: &str =
    "it assumes the table exists and knows nothing else about it.";

/// The rules that report a statement because its table is an existing one.
const EXISTING_TABLE_RULES: [RuleId; 25] = [
    RuleId::Pgm001,
    RuleId::Pgm004,
    RuleId::Pgm005,
    RuleId::Pgm006,
    RuleId::Pgm007,
    RuleId::Pgm008,
    RuleId::Pgm009,
    RuleId::Pgm013,
    RuleId::Pgm014,
    RuleId::Pgm015,
    RuleId::Pgm016,
    RuleId::Pgm017,
    RuleId::Pgm018,
    RuleId::Pgm019,
    RuleId::Pgm020,
    RuleId::Pgm021,
    RuleId::Pgm024,
    RuleId::Pgm201,
    RuleId::Pgm202,
    RuleId::Pgm203,
    RuleId::Pgm204,
    RuleId::Pgm302,
    RuleId::Pgm501,
    RuleId::Pgm504,
    RuleId::Pgm505,
];

/// The rules that report what the catalog shows a statement breaks or
/// duplicates, which it cannot show for a table it holds nothing about.
const RULES_THAT_READ_THE_TABLE: [RuleId; 8] = [
    RuleId::Pgm002,
    RuleId::Pgm010,
    RuleId::Pgm011,
    RuleId::Pgm016,
    RuleId::Pgm017,
    RuleId::Pgm024,
    RuleId::Pgm107,
    RuleId::Pgm508,
];

const ONE_STATEMENT_PER_EXISTING_TABLE_RULE: &str = "\
CREATE INDEX legacy_note_idx ON legacy (note);
ALTER TABLE legacy_parent DETACH PARTITION legacy_2020;
ALTER TABLE legacy_parent ATTACH PARTITION legacy_2021 FOR VALUES FROM (1) TO (2);
ALTER TABLE legacy ADD COLUMN token uuid DEFAULT gen_random_uuid();
ALTER TABLE legacy ALTER COLUMN note TYPE varchar(200);
ALTER TABLE legacy ADD COLUMN flag boolean NOT NULL;
ALTER TABLE legacy DROP COLUMN obsolete;
ALTER TABLE legacy ALTER COLUMN note SET NOT NULL;
ALTER TABLE legacy ADD CONSTRAINT legacy_owner_fk FOREIGN KEY (owner_id) REFERENCES owners (id);
ALTER TABLE legacy ADD CONSTRAINT legacy_note_check CHECK (note <> '');
ALTER TABLE legacy ADD PRIMARY KEY (id);
ALTER TABLE legacy ADD CONSTRAINT legacy_code_key UNIQUE (code);
CLUSTER legacy USING legacy_pkey;
ALTER TABLE legacy ADD CONSTRAINT legacy_period_excl EXCLUDE USING gist (period WITH &&);
ALTER TABLE legacy DISABLE TRIGGER ALL;
VACUUM FULL legacy;
CREATE TABLE legacy_2022 PARTITION OF legacy_parent FOR VALUES FROM (2) TO (3);
DROP TABLE legacy_old;
DROP TABLE legacy_older CASCADE;
TRUNCATE legacy_log;
TRUNCATE legacy_audit CASCADE;
UPDATE legacy SET note = '' WHERE note IS NULL;
DELETE FROM legacy;
ALTER TABLE legacy_names RENAME TO legacy_labels;
ALTER TABLE legacy RENAME COLUMN note TO remark;
";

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

#[test]
fn every_existing_table_rule_reports_a_table_the_history_never_creates() {
    let findings = findings(
        &EXISTING_TABLE_RULES,
        &[],
        &[ONE_STATEMENT_PER_EXISTING_TABLE_RULE],
    );

    let reporting: BTreeSet<RuleId> = findings.iter().map(|finding| finding.rule_id).collect();
    assert_eq!(reporting, BTreeSet::from(EXISTING_TABLE_RULES));
    for finding in &findings {
        assert!(
            finding.message.ends_with(UNSEEN_TABLE_NOTE_ENDING),
            "{}: {}",
            finding.rule_id,
            finding.message
        );
    }
    insta::assert_yaml_snapshot!(findings);
}

#[test]
fn a_finding_on_a_table_the_history_creates_has_no_unseen_table_note() {
    let findings = findings(
        &[RuleId::Pgm001],
        &["CREATE TABLE orders (id bigint PRIMARY KEY, note text);"],
        &["CREATE INDEX orders_note_idx ON orders (note);"],
    );

    let messages: Vec<&str> = findings.iter().map(|f| f.message.as_str()).collect();
    assert_eq!(
        messages,
        [
            "CREATE INDEX on existing table 'orders' should use CONCURRENTLY \
          to avoid holding a SHARE lock that blocks writes."
        ]
    );
}

#[test]
fn rules_that_read_the_tables_state_report_nothing_on_an_unseen_table() {
    let findings = findings(
        &RULES_THAT_READ_THE_TABLE,
        &[],
        &["DROP INDEX legacy_note_idx;
           ALTER TABLE legacy DROP COLUMN id;
           ALTER TABLE legacy ADD CONSTRAINT legacy_pkey PRIMARY KEY USING INDEX legacy_id_idx;
           ALTER TABLE legacy ADD CONSTRAINT legacy_code_key UNIQUE USING INDEX legacy_code_idx;
           DROP TABLE legacy_2020;
           CREATE INDEX CONCURRENTLY legacy_a_idx ON legacy (a);
           CREATE INDEX CONCURRENTLY legacy_a_b_idx ON legacy (a, b);"],
    );

    assert!(findings.is_empty(), "{findings:?}");
}

#[rstest]
#[case::in_the_same_file(&[
    "CREATE TABLE fresh (id bigint PRIMARY KEY, note text);
     CREATE TABLE copied AS SELECT * FROM fresh;
     SELECT * INTO selected FROM fresh;
     CREATE MATERIALIZED VIEW summary AS SELECT note, count(*) AS n FROM fresh GROUP BY note;
     CREATE INDEX fresh_note_idx ON fresh (note);
     CREATE INDEX copied_note_idx ON copied (note);
     CREATE INDEX selected_note_idx ON selected (note);
     CREATE UNIQUE INDEX summary_note_idx ON summary (note);
     ALTER TABLE copied ADD COLUMN flag boolean NOT NULL;
     ALTER TABLE copied ADD PRIMARY KEY (id);
     DROP TABLE selected;",
])]
#[case::in_an_earlier_changed_file(&[
    "CREATE TABLE fresh (id bigint PRIMARY KEY, note text);
     CREATE TABLE copied AS SELECT * FROM fresh;
     SELECT * INTO selected FROM fresh;
     CREATE MATERIALIZED VIEW summary AS SELECT note, count(*) AS n FROM fresh GROUP BY note;",
    "CREATE INDEX fresh_note_idx ON fresh (note);
     CREATE INDEX copied_note_idx ON copied (note);
     CREATE INDEX selected_note_idx ON selected (note);
     CREATE UNIQUE INDEX summary_note_idx ON summary (note);
     ALTER TABLE copied ADD COLUMN flag boolean NOT NULL;
     ALTER TABLE copied ADD PRIMARY KEY (id);
     DROP TABLE selected;",
])]
fn a_table_the_changed_files_create_stays_new(#[case] changes: &[&str]) {
    let findings = findings(&EXISTING_TABLE_RULES, &[], changes);

    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn a_table_the_history_created_and_no_longer_holds_is_not_unseen() {
    let findings = findings(
        &EXISTING_TABLE_RULES,
        &["CREATE TABLE dropped (id bigint);
           DROP TABLE dropped;
           CREATE TABLE old_name (id bigint);
           ALTER TABLE old_name RENAME TO new_name;
           CREATE TABLE copied AS SELECT id FROM new_name;"],
        &["DROP TABLE IF EXISTS dropped;
           CREATE INDEX old_name_id_idx ON old_name (id);
           CREATE INDEX copied_id_idx ON copied (id);"],
    );

    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn an_unseen_table_renamed_in_the_file_is_unseen_under_its_new_name() {
    let findings = findings(
        &[RuleId::Pgm001, RuleId::Pgm504],
        &[],
        &["ALTER TABLE legacy RENAME TO legacy_v2;
           CREATE INDEX legacy_v2_note_idx ON legacy_v2 (note);"],
    );

    insta::assert_yaml_snapshot!(findings);
}

fn located_messages(findings: &[Finding]) -> Vec<(RuleId, usize, &str)> {
    findings
        .iter()
        .map(|finding| {
            (
                finding.rule_id,
                finding.start_line,
                finding.message.as_str(),
            )
        })
        .collect()
}

#[test]
fn a_statement_written_for_a_relation_that_is_not_a_table_is_not_reported() {
    let findings = findings(
        &EXISTING_TABLE_RULES,
        &[],
        &["ALTER TYPE address ALTER ATTRIBUTE zip TYPE varchar(10);
           ALTER TYPE address DROP ATTRIBUTE street;
           ALTER TYPE address ADD ATTRIBUTE country text;
           ALTER TYPE address RENAME ATTRIBUTE zip TO postcode;
           ALTER FOREIGN TABLE remote_orders ALTER COLUMN id TYPE numeric;
           ALTER FOREIGN TABLE remote_orders ADD COLUMN n text NOT NULL;
           ALTER FOREIGN TABLE remote_orders RENAME COLUMN n TO note;
           ALTER FOREIGN TABLE remote_orders RENAME TO remote_purchases;
           ALTER VIEW order_names RENAME COLUMN name TO order_name;
           ALTER VIEW order_names ALTER COLUMN order_name SET DEFAULT 'x';
           ALTER VIEW order_names RENAME TO order_labels;
           ALTER MATERIALIZED VIEW order_totals RENAME COLUMN n TO total;
           ALTER MATERIALIZED VIEW order_totals RENAME TO totals;
           ALTER SEQUENCE order_no OWNED BY NONE;
           ALTER SEQUENCE order_no RENAME TO order_number;"],
    );

    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn alter_table_on_a_relation_the_history_creates_that_is_not_a_table_is_not_reported() {
    let findings = findings(
        &EXISTING_TABLE_RULES,
        &["CREATE TABLE orders (id bigint PRIMARY KEY, name text);
           CREATE INDEX orders_name_idx ON orders (name);
           CREATE VIEW order_names AS SELECT name FROM orders;
           CREATE OR REPLACE VIEW audit.order_ids AS SELECT id FROM orders;
           CREATE SEQUENCE order_no;
           CREATE FOREIGN TABLE remote_orders (id bigint) SERVER remote;
           CREATE TYPE address AS (street text, zip text);"],
        &["ALTER TABLE order_names RENAME TO order_names_v1;
           ALTER TABLE order_names_v1 RENAME COLUMN name TO order_name;
           ALTER TABLE audit.order_ids RENAME TO order_keys;
           ALTER TABLE order_no RENAME TO order_number;
           ALTER TABLE remote_orders ADD COLUMN n text NOT NULL;
           ALTER TABLE remote_orders RENAME TO remote_purchases;
           ALTER TABLE orders_name_idx RENAME TO orders_by_name;
           ALTER TABLE orders_pkey RENAME TO orders_primary;"],
    );

    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn renaming_an_unseen_table_away_before_a_new_table_takes_its_name_is_reported() {
    let findings = findings(
        &EXISTING_TABLE_RULES,
        &[],
        &["CREATE TABLE orders_new (id bigint PRIMARY KEY);
           ALTER TABLE orders RENAME TO orders_old;
           ALTER TABLE orders_new RENAME TO orders;
           DROP TABLE orders_old;"],
    );

    assert_eq!(
        located_messages(&findings),
        [
            (
                RuleId::Pgm201,
                4,
                "DROP TABLE 'orders_old' removes an existing table. \
                 This is irreversible and all data will be lost. \
                 The linter has not seen 'orders_old' created in the migration history: \
                 it assumes the table exists and knows nothing else about it."
            ),
            (
                RuleId::Pgm504,
                2,
                "Renaming existing table 'orders' to 'orders_old' will break all \
                 queries, views, and functions referencing the old name. \
                 The linter has not seen 'orders' created in the migration history: \
                 it assumes the table exists and knows nothing else about it."
            ),
        ]
    );
}

#[test]
fn renaming_a_table_in_the_history_away_before_a_new_table_takes_its_name_is_reported() {
    let findings = findings(
        &EXISTING_TABLE_RULES,
        &["CREATE TABLE orders (id bigint PRIMARY KEY);"],
        &["CREATE TABLE orders_new (id bigint PRIMARY KEY);
           ALTER TABLE orders RENAME TO orders_old;
           ALTER TABLE orders_new RENAME TO orders;"],
    );

    assert_eq!(
        located_messages(&findings),
        [(
            RuleId::Pgm504,
            2,
            "Renaming existing table 'orders' to 'orders_old' will break all \
             queries, views, and functions referencing the old name."
        )]
    );
}

#[test]
fn a_table_made_from_a_query_and_renamed_onto_an_unseen_tables_name_stays_new() {
    let findings = findings(
        &EXISTING_TABLE_RULES,
        &[],
        &["CREATE TABLE legacy_new AS SELECT * FROM legacy;
           ALTER TABLE legacy RENAME TO legacy_old;
           ALTER TABLE legacy_new RENAME TO legacy;
           CREATE INDEX legacy_a ON legacy (a);
           ALTER TABLE legacy ADD PRIMARY KEY (id);"],
    );

    assert_eq!(
        located_messages(&findings),
        [(
            RuleId::Pgm504,
            2,
            "Renaming existing table 'legacy' to 'legacy_old' will break all \
             queries, views, and functions referencing the old name. \
             The linter has not seen 'legacy' created in the migration history: \
             it assumes the table exists and knows nothing else about it."
        )]
    );
}

#[rstest]
#[case::onto_an_unseen_tables_name(&[])]
#[case::onto_the_name_of_a_table_in_the_history(&["CREATE TABLE orders (id bigint PRIMARY KEY);"])]
fn a_new_table_renamed_onto_a_name_is_new_under_it_in_later_changed_files(
    #[case] history: &[&str],
) {
    let findings = findings(
        &[RuleId::Pgm001, RuleId::Pgm008],
        history,
        &[
            "CREATE TABLE orders_new (id bigint PRIMARY KEY, note text);
             ALTER TABLE orders RENAME TO orders_old;
             ALTER TABLE orders_new RENAME TO orders;",
            "CREATE INDEX orders_note_idx ON orders (note);
             ALTER TABLE orders ADD COLUMN flag boolean NOT NULL;",
        ],
    );

    assert!(findings.is_empty(), "{findings:?}");
}

#[rstest]
#[case::made_from_a_query_in_the_same_file(
    &[],
    &["CREATE TEMP TABLE staging AS SELECT 1 AS id;
       UPDATE pg_temp.staging SET id = 2;
       DELETE FROM pg_temp.staging;
       CREATE INDEX staging_id_idx ON pg_temp.staging (id);"]
)]
#[case::created_by_an_earlier_migration(
    &["CREATE TEMP TABLE staging (id bigint);"],
    &["UPDATE pg_temp.staging SET id = 2;
       DROP TABLE pg_temp.staging;"]
)]
fn a_temporary_table_the_catalog_does_not_hold_is_not_an_unseen_table(
    #[case] history: &[&str],
    #[case] changes: &[&str],
) {
    let findings = findings(&EXISTING_TABLE_RULES, history, changes);

    assert!(findings.is_empty(), "{findings:?}");
}

#[rstest]
#[case::dropped_if_exists_before_the_create(
    "DROP TABLE IF EXISTS tmp_ids;
     CREATE TEMP TABLE tmp_ids (id bigint);"
)]
#[case::dropped_before_the_create(
    "DROP TABLE tmp_ids;
     CREATE TEMP TABLE tmp_ids (id bigint);"
)]
#[case::truncated_before_the_create(
    "TRUNCATE tmp_ids;
     CREATE TEMP TABLE tmp_ids (id bigint);"
)]
#[case::deleted_from_before_the_create(
    "DELETE FROM tmp_ids;
     CREATE TEMP TABLE tmp_ids (id bigint);"
)]
#[case::dropped_again_after_the_temporary_table_is_gone(
    "CREATE TEMP TABLE tmp_ids (id bigint);
     DROP TABLE tmp_ids;
     DROP TABLE IF EXISTS tmp_ids;"
)]
fn an_unqualified_name_the_unit_creates_a_temporary_table_under_is_not_an_unseen_table(
    #[case] change: &str,
) {
    let findings = findings(&EXISTING_TABLE_RULES, &[], &[change]);

    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn dropping_a_table_in_the_history_before_creating_a_temporary_table_of_its_name_is_reported() {
    let findings = findings(
        &EXISTING_TABLE_RULES,
        &["CREATE TABLE tmp_ids (id bigint);"],
        &["DROP TABLE IF EXISTS tmp_ids;
           CREATE TEMP TABLE tmp_ids (id bigint);"],
    );

    assert_eq!(
        located_messages(&findings),
        [(
            RuleId::Pgm201,
            1,
            "DROP TABLE 'tmp_ids' removes an existing table. This is irreversible and all \
             data will be lost."
        )]
    );
}

#[test]
fn a_schema_qualified_name_is_unseen_whatever_temporary_table_the_unit_creates() {
    let findings = findings(
        &EXISTING_TABLE_RULES,
        &[],
        &["DROP TABLE public.tmp_ids;
           CREATE TEMP TABLE tmp_ids (id bigint);"],
    );

    assert_eq!(
        located_messages(&findings),
        [(
            RuleId::Pgm201,
            1,
            "DROP TABLE 'public.tmp_ids' removes an existing table. This is irreversible and \
             all data will be lost. The linter has not seen 'public.tmp_ids' created in the \
             migration history: it assumes the table exists and knows nothing else about it."
        )]
    );
}

#[rstest]
#[case::create_table_as("CREATE TABLE IF NOT EXISTS orders AS SELECT 1 AS id;")]
#[case::create_materialized_view(
    "CREATE MATERIALIZED VIEW IF NOT EXISTS orders AS SELECT 1 AS id;"
)]
fn making_a_table_in_the_history_from_a_query_if_not_exists_leaves_it_an_existing_table(
    #[case] no_op: &str,
) {
    let change = format!("{no_op}\nCREATE INDEX orders_note_idx ON orders (note);");
    let findings = findings(
        &[RuleId::Pgm001],
        &["CREATE TABLE orders (id bigint PRIMARY KEY, note text);"],
        &[&change],
    );

    assert_eq!(
        located_messages(&findings),
        [(
            RuleId::Pgm001,
            2,
            "CREATE INDEX on existing table 'orders' should use CONCURRENTLY \
             to avoid holding a SHARE lock that blocks writes."
        )]
    );
}
