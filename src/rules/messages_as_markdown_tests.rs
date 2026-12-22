//! What a review comment shows of the messages the `all-rules` fixture does
//! not reach: each message as Markdown, with the code the linter wrote in
//! code spans. The fixture's own are in the snapshot of
//! `tests/github_review.rs`.

use crate::input::{TransactionMode, TransactionOptOut};
use crate::message::code;
use crate::neutralise::markdown;
use crate::parser::pg_query::parse_sql;
use crate::rules::test_helpers::{
    catalog_from_sql, findings_for_change, make_ctx_with_mode, normalized,
};
use crate::rules::{Finding, Rule, RuleId};

const ORDERS: &str = "\
    CREATE TABLE orders (id bigint PRIMARY KEY, code text, status text, created timestamp);
    CREATE INDEX orders_status_idx ON orders (status);
    CREATE TABLE notes (a bigint, b bigint NOT NULL, created timestamp);
    CREATE INDEX notes_a_idx ON notes (a);
    CREATE UNIQUE INDEX notes_a_key ON notes (a);
    CREATE INDEX notes_created_idx ON notes (created);
    CREATE TABLE totals (id bigint, doubled bigint GENERATED ALWAYS AS (id * 2) STORED);";

const MEASUREMENTS: &str = "\
    CREATE TABLE measurements (id bigint NOT NULL, taken timestamptz NOT NULL,
        doubled bigint GENERATED ALWAYS AS (id * 2) STORED) PARTITION BY RANGE (taken);
    CREATE TABLE measurements_2024 PARTITION OF measurements
        FOR VALUES FROM ('2024-01-01') TO ('2025-01-01');
    CREATE INDEX measurements_taken_idx ON measurements (taken);
    CREATE INDEX measurements_doubled_idx ON measurements (doubled);";

const CREATE_INDEX_CONCURRENTLY: &str =
    "CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);";

fn as_markdown(findings: &[Finding]) -> String {
    assert!(!findings.is_empty(), "the case reports nothing");
    findings
        .iter()
        .map(|finding| markdown::text_with_code(finding.message.runs()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn pgm003_findings(
    change: &str,
    transaction_mode: TransactionMode,
    opt_out: TransactionOptOut,
) -> Vec<Finding> {
    let catalog = catalog_from_sql(ORDERS);
    let file = std::path::PathBuf::from("migrations/002.sql");
    let created = std::collections::HashSet::new();
    let mut ctx = make_ctx_with_mode(&catalog, &catalog, &file, &created, transaction_mode);
    ctx.transaction_opt_out = opt_out;
    RuleId::Pgm003.check(&normalized(parse_sql(change)), &ctx)
}

#[test]
fn messages_the_all_rules_fixture_does_not_reach_as_markdown() {
    let goose_file = TransactionOptOut::FileAnnotation {
        tool: "goose",
        annotation: code!("-- +goose NO TRANSACTION"),
    };
    let after_a_rollback =
        format!("ALTER TABLE orders ADD COLUMN note text;\nROLLBACK;\n{CREATE_INDEX_CONCURRENTLY}");
    let pgm003 = [
        (
            "PGM003 in the tool's transaction",
            pgm003_findings(
                CREATE_INDEX_CONCURRENTLY,
                TransactionMode::OneTransactionPerFile,
                TransactionOptOut::ConfigSetting,
            ),
        ),
        (
            "PGM003 after the end of the tool's transaction",
            pgm003_findings(
                &after_a_rollback,
                TransactionMode::OneTransactionPerFile,
                TransactionOptOut::ConfigSetting,
            ),
        ),
        (
            "PGM003 in a file with a tool annotation",
            pgm003_findings(
                CREATE_INDEX_CONCURRENTLY,
                TransactionMode::OneTransactionPerFile,
                goose_file,
            ),
        ),
        (
            "PGM003 after the end of the transaction of a tool with an annotation",
            pgm003_findings(
                &after_a_rollback,
                TransactionMode::OneTransactionPerFile,
                goose_file,
            ),
        ),
        (
            "PGM003 in a block the file opens",
            pgm003_findings(
                &format!("BEGIN;\n{CREATE_INDEX_CONCURRENTLY}\nCOMMIT;"),
                TransactionMode::OneStatementAtATime,
                TransactionOptOut::ConfigSetting,
            ),
        ),
    ];

    let cases: [(&str, RuleId, &str, &str); 37] = [
        (
            "PGM001 on a partitioned table",
            RuleId::Pgm001,
            MEASUREMENTS,
            "CREATE INDEX measurements_id_idx ON measurements (id);",
        ),
        (
            "PGM002 on a partitioned table",
            RuleId::Pgm002,
            MEASUREMENTS,
            "DROP INDEX measurements_taken_idx;",
        ),
        (
            "PGM006 SET EXPRESSION with ONLY on a partitioned table",
            RuleId::Pgm006,
            MEASUREMENTS,
            "ALTER TABLE ONLY measurements ALTER COLUMN doubled SET EXPRESSION AS (id * 3);",
        ),
        (
            "PGM006 SET EXPRESSION on a stored column",
            RuleId::Pgm006,
            ORDERS,
            "ALTER TABLE totals ALTER COLUMN doubled SET EXPRESSION AS (id * 3);",
        ),
        (
            "PGM006 SET EXPRESSION on a column the linter has not seen",
            RuleId::Pgm006,
            ORDERS,
            "ALTER TABLE unseen ALTER COLUMN doubled SET EXPRESSION AS (id * 3);",
        ),
        (
            "PGM006 identity column",
            RuleId::Pgm006,
            ORDERS,
            "ALTER TABLE orders ADD COLUMN number bigint GENERATED ALWAYS AS IDENTITY;",
        ),
        (
            "PGM006 stored generated column",
            RuleId::Pgm006,
            ORDERS,
            "ALTER TABLE orders ADD COLUMN doubled bigint GENERATED ALWAYS AS (id * 2) STORED;",
        ),
        (
            "PGM006 serial column",
            RuleId::Pgm006,
            ORDERS,
            "ALTER TABLE orders ADD COLUMN number bigserial;",
        ),
        (
            "PGM006 SET DEFAULT nextval",
            RuleId::Pgm006,
            ORDERS,
            "ALTER TABLE orders ALTER COLUMN id SET DEFAULT nextval('orders_id_seq');",
        ),
        (
            "PGM006 SET DEFAULT of a volatile function",
            RuleId::Pgm006,
            ORDERS,
            "ALTER TABLE orders ALTER COLUMN code SET DEFAULT gen_random_uuid();",
        ),
        (
            "PGM006 SET DEFAULT of a function of unknown volatility",
            RuleId::Pgm006,
            ORDERS,
            "ALTER TABLE orders ALTER COLUMN code SET DEFAULT next_code();",
        ),
        (
            "PGM006 SET DEFAULT that calls a function of unknown volatility",
            RuleId::Pgm006,
            ORDERS,
            "ALTER TABLE orders ALTER COLUMN code SET DEFAULT 'c' || next_code();",
        ),
        (
            "PGM006 SET DEFAULT that calls two functions of unknown volatility",
            RuleId::Pgm006,
            ORDERS,
            "ALTER TABLE orders ALTER COLUMN code SET DEFAULT next_code() || next_suffix();",
        ),
        (
            "PGM007 with a USING expression",
            RuleId::Pgm007,
            ORDERS,
            "ALTER TABLE orders ALTER COLUMN code TYPE int USING length(code);",
        ),
        (
            "PGM007 to a timestamptz of a low precision",
            RuleId::Pgm007,
            ORDERS,
            "ALTER TABLE orders ALTER COLUMN created TYPE timestamptz(3);",
        ),
        (
            "PGM007 to timestamptz without an index",
            RuleId::Pgm007,
            ORDERS,
            "ALTER TABLE orders ALTER COLUMN created TYPE timestamptz;",
        ),
        (
            "PGM007 to timestamptz with an index",
            RuleId::Pgm007,
            ORDERS,
            "ALTER TABLE notes ALTER COLUMN created TYPE timestamptz;",
        ),
        (
            "PGM015 ADD COLUMN with a CHECK",
            RuleId::Pgm015,
            ORDERS,
            "ALTER TABLE orders ADD COLUMN quantity int CHECK (quantity > 0);",
        ),
        (
            "PGM016 on a partitioned table",
            RuleId::Pgm016,
            MEASUREMENTS,
            "ALTER TABLE measurements ADD PRIMARY KEY (id, taken);",
        ),
        (
            "PGM016 USING INDEX on a partitioned table",
            RuleId::Pgm016,
            MEASUREMENTS,
            "ALTER TABLE measurements ADD CONSTRAINT measurements_pkey PRIMARY KEY USING INDEX measurements_taken_idx;",
        ),
        (
            "PGM016 USING INDEX of no index",
            RuleId::Pgm016,
            ORDERS,
            "ALTER TABLE notes ADD CONSTRAINT notes_pkey PRIMARY KEY USING INDEX notes_none;",
        ),
        (
            "PGM016 USING INDEX of an index that is not unique",
            RuleId::Pgm016,
            ORDERS,
            "ALTER TABLE notes ADD CONSTRAINT notes_pkey PRIMARY KEY USING INDEX notes_a_idx;",
        ),
        (
            "PGM016 USING INDEX on a nullable column",
            RuleId::Pgm016,
            ORDERS,
            "ALTER TABLE notes ADD CONSTRAINT notes_pkey PRIMARY KEY USING INDEX notes_a_key;",
        ),
        (
            "PGM017 ADD COLUMN UNIQUE",
            RuleId::Pgm017,
            ORDERS,
            "ALTER TABLE orders ADD COLUMN reference text UNIQUE;",
        ),
        (
            "PGM017 on a partitioned table",
            RuleId::Pgm017,
            MEASUREMENTS,
            "ALTER TABLE measurements ADD UNIQUE (id, taken);",
        ),
        (
            "PGM017 USING INDEX on a partitioned table",
            RuleId::Pgm017,
            MEASUREMENTS,
            "ALTER TABLE measurements ADD CONSTRAINT measurements_key UNIQUE USING INDEX measurements_taken_idx;",
        ),
        (
            "PGM017 USING INDEX of no index",
            RuleId::Pgm017,
            ORDERS,
            "ALTER TABLE notes ADD CONSTRAINT notes_key UNIQUE USING INDEX notes_none;",
        ),
        (
            "PGM017 USING INDEX of an index that is not unique",
            RuleId::Pgm017,
            ORDERS,
            "ALTER TABLE notes ADD CONSTRAINT notes_key UNIQUE USING INDEX notes_a_idx;",
        ),
        (
            "PGM020 of user triggers",
            RuleId::Pgm020,
            ORDERS,
            "ALTER TABLE orders DISABLE TRIGGER USER;",
        ),
        (
            "PGM020 of a named trigger",
            RuleId::Pgm020,
            ORDERS,
            "ALTER TABLE orders DISABLE TRIGGER orders_audit;",
        ),
        (
            "PGM021 without a table",
            RuleId::Pgm021,
            ORDERS,
            "VACUUM FULL;",
        ),
        (
            "PGM022 of an index",
            RuleId::Pgm022,
            ORDERS,
            "REINDEX INDEX orders_status_idx;",
        ),
        (
            "PGM022 of a schema",
            RuleId::Pgm022,
            ORDERS,
            "REINDEX SCHEMA public;",
        ),
        (
            "PGM024 CREATE TABLE PARTITION OF",
            RuleId::Pgm024,
            MEASUREMENTS,
            "CREATE TABLE measurements_2025 PARTITION OF measurements FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');",
        ),
        (
            "PGM302 DELETE with a WHERE",
            RuleId::Pgm302,
            ORDERS,
            "DELETE FROM orders WHERE id = 1;",
        ),
        (
            "PGM302 UPDATE without a WHERE",
            RuleId::Pgm302,
            ORDERS,
            "UPDATE orders SET status = 'done';",
        ),
        (
            "PGM902 with a placeholder",
            RuleId::Pgm902,
            ORDERS,
            "CREATE TABLE ${schema}.invoices (id bigint PRIMARY KEY);",
        ),
    ];

    let rendered: Vec<String> = pgm003
        .iter()
        .map(|(name, findings)| (*name, as_markdown(findings)))
        .chain(cases.iter().map(|(name, rule, history, change)| {
            (
                *name,
                as_markdown(&findings_for_change(*rule, history, change)),
            )
        }))
        .map(|(name, markdown)| format!("{name}\n{markdown}\n"))
        .collect();

    insta::assert_snapshot!(rendered.join("\n"));
}
