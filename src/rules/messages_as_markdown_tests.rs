//! What a review comment shows of the messages the `all-rules` fixture does
//! not reach: each message as Markdown, with the code the linter wrote in
//! code spans. The fixture's own are in the snapshot of
//! `tests/github_review.rs`.

use crate::catalog::builder::CatalogBuilder;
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

/// PG builds no unique hash index, so no SQL gives the catalog one.
fn findings_using_a_unique_hash_index(rule: RuleId, change: &str) -> Vec<Finding> {
    let catalog = CatalogBuilder::new()
        .table("notes", |t| {
            t.column("a", "bigint", false)
                .index_with_method("notes_a_hash", &["a"], true, "hash");
        })
        .build();
    let file = std::path::PathBuf::from("migrations/002.sql");
    let created = std::collections::HashSet::new();
    let ctx = make_ctx_with_mode(
        &catalog,
        &catalog,
        &file,
        &created,
        TransactionMode::OneStatementAtATime,
    );
    rule.check(&normalized(parse_sql(change)), &ctx)
}

#[test]
fn messages_the_all_rules_fixture_does_not_reach_as_markdown() {
    let goose_file = TransactionOptOut::FileAnnotation {
        tool: "goose",
        annotation: code!("-- +goose NO TRANSACTION"),
    };
    let after_a_rollback =
        format!("ALTER TABLE orders ADD COLUMN note text;\nROLLBACK;\n{CREATE_INDEX_CONCURRENTLY}");
    let after_a_commit =
        format!("ALTER TABLE orders ADD COLUMN note text;\nCOMMIT;\n{CREATE_INDEX_CONCURRENTLY}");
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
            "PGM003 after a COMMIT that ends the tool's transaction",
            pgm003_findings(
                &after_a_commit,
                TransactionMode::OneTransactionPerFile,
                TransactionOptOut::ConfigSetting,
            ),
        ),
        (
            "PGM003 after a COMMIT that ends the transaction of a tool with an annotation",
            pgm003_findings(
                &after_a_commit,
                TransactionMode::OneTransactionPerFile,
                goose_file,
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

    let cases: [(&str, RuleId, &str, &str); 42] = [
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
            "PGM007 on a column of a type the linter does not know",
            RuleId::Pgm007,
            ORDERS,
            "ALTER TABLE unseen ALTER COLUMN code TYPE bigint;",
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
            "ALTER TABLE measurements ADD CONSTRAINT measurements_pkey \
             PRIMARY KEY USING INDEX measurements_taken_idx;",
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
            "ALTER TABLE measurements ADD CONSTRAINT measurements_key \
             UNIQUE USING INDEX measurements_taken_idx;",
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
            "PGM022 of a database",
            RuleId::Pgm022,
            ORDERS,
            "REINDEX DATABASE shop;",
        ),
        (
            "PGM022 of the system catalogs",
            RuleId::Pgm022,
            ORDERS,
            "REINDEX SYSTEM shop;",
        ),
        (
            "PGM024 CREATE TABLE PARTITION OF",
            RuleId::Pgm024,
            MEASUREMENTS,
            "CREATE TABLE measurements_2025 PARTITION OF measurements \
             FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');",
        ),
        (
            "PGM105 ADD COLUMN serial",
            RuleId::Pgm105,
            ORDERS,
            "ALTER TABLE orders ADD COLUMN number serial;",
        ),
        (
            "PGM205 of a schema with no table the linter knows",
            RuleId::Pgm205,
            ORDERS,
            "DROP SCHEMA reporting CASCADE;",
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

    let on_a_hash_index = [
        (
            "PGM016 USING INDEX of a hash index",
            findings_using_a_unique_hash_index(
                RuleId::Pgm016,
                "ALTER TABLE notes ADD CONSTRAINT notes_pkey PRIMARY KEY USING INDEX notes_a_hash;",
            ),
        ),
        (
            "PGM017 USING INDEX of a hash index",
            findings_using_a_unique_hash_index(
                RuleId::Pgm017,
                "ALTER TABLE notes ADD CONSTRAINT notes_key UNIQUE USING INDEX notes_a_hash;",
            ),
        ),
    ];

    let rendered: Vec<String> = pgm003
        .iter()
        .chain(&on_a_hash_index)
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

const RENDERED_UNIT_CASES: &str = include_str!(concat!(
    "snapshots/pg_migration_lint__rules__messages_as_markdown_tests__",
    "messages_the_all_rules_fixture_does_not_reach_as_markdown.snap"
));
const RENDERED_ALL_RULES_COMMENTS: &str = include_str!(concat!(
    "../../tests/snapshots/github_review__",
    "the_inline_comments_of_the_all_rules_fixture_show_what_the_linter_wrote_as_code.snap"
));

struct WrittenTemplate {
    place: String,
    text_between_placeholders: Vec<String>,
    text: String,
}

impl WrittenTemplate {
    fn marks_code(&self) -> bool {
        self.text.contains('`')
    }

    fn is_written_in_order_in(&self, line: &str) -> bool {
        let mut rest = line;
        self.text_between_placeholders.iter().all(|text| {
            rest.find(text.as_str())
                .map(|at| rest = &rest[at + text.len()..])
                .is_some()
        })
    }
}

fn templates_of_every_rule() -> Vec<WrittenTemplate> {
    let rules = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/rules");
    let mut rule_files: Vec<_> = std::fs::read_dir(&rules)
        .expect("read src/rules")
        .map(|entry| entry.expect("a directory entry").path())
        .filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            name.ends_with(".rs") && !name.ends_with("_tests.rs") && name != "test_helpers.rs"
        })
        .collect();
    rule_files.sort();
    rule_files
        .iter()
        .flat_map(|file| {
            let source = std::fs::read_to_string(file).expect("read a rule file");
            let name = file
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            templates_written_in(&name, &source)
        })
        .collect()
}

/// # Panics
///
/// When the first argument of a `finding_message!` is no plain string
/// literal, a raw string included: a template this reader skipped would
/// need no rendered case.
fn templates_written_in(file_name: &str, source: &str) -> Vec<WrittenTemplate> {
    const INVOCATION: &str = "finding_message!(";
    let rule_code = without_its_tests_module(source);
    let rule_code = rule_code.as_str();
    rule_code
        .match_indices(INVOCATION)
        .filter(|(at, _)| !is_in_a_comment(rule_code, *at))
        .map(|(at, _)| {
            let place = format!("{file_name}:{}", rule_code[..at].matches('\n').count() + 1);
            let first_argument = rule_code[at + INVOCATION.len()..].trim_start();
            let Some(literal) = first_argument.strip_prefix('"') else {
                panic!(
                    "{place}: the template is not a plain string literal, so the test cannot \
                     read it. Write it as one, without `r\"..\"`."
                );
            };
            let text = value_of_the_string_literal_opened_before(literal, &place);
            WrittenTemplate {
                place,
                text_between_placeholders: text_between_placeholders(&text),
                text,
            }
        })
        .collect()
}

/// Code below the module is kept: a template there needs a case too.
fn without_its_tests_module(source: &str) -> String {
    const MODULE_START: &str = "\n#[cfg(test)]\nmod tests {";
    const MODULE_END: &str = "\n}\n";
    let Some((above, tests_and_below)) = source.split_once(MODULE_START) else {
        return source.to_string();
    };
    let below = tests_and_below
        .split_once(MODULE_END)
        .map_or("", |(_, below)| below);
    let lines_of_the_module = tests_and_below.len() - below.len();
    let kept_line_numbers =
        "\n".repeat(tests_and_below[..lines_of_the_module].matches('\n').count());
    format!("{above}{kept_line_numbers}{below}")
}

fn is_in_a_comment(source: &str, at: usize) -> bool {
    let line_start = source[..at].rfind('\n').map_or(0, |newline| newline + 1);
    source[line_start..at].trim_start().starts_with("//")
}

/// # Panics
///
/// On an escape other than the ones the rule files use.
fn value_of_the_string_literal_opened_before(literal: &str, place: &str) -> String {
    let mut value = String::new();
    let mut chars = literal.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => return value,
            '\\' => match chars.next() {
                Some('\n') => while chars.next_if(|next| next.is_whitespace()).is_some() {},
                Some('u') => {
                    let hex: String = chars
                        .by_ref()
                        .skip(1)
                        .take_while(|digit| *digit != '}')
                        .collect();
                    let code_point = u32::from_str_radix(&hex, 16).expect("a hex escape");
                    value.push(char::from_u32(code_point).expect("a character"));
                }
                Some(escaped @ ('"' | '\\')) => value.push(escaped),
                other => panic!("{place}: an escape the test does not read: {other:?}"),
            },
            other => value.push(other),
        }
    }
    panic!("{place}: a string literal that does not end");
}

fn text_between_placeholders(template: &str) -> Vec<String> {
    let mut texts = vec![String::new()];
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' | '}' if chars.next_if_eq(&c).is_some() => texts.last_mut().expect("one").push(c),
            '{' => {
                while chars.next_if(|next| *next != '}').is_some() {}
                chars.next();
                texts.push(String::new());
            }
            other => texts.last_mut().expect("one").push(other),
        }
    }
    texts
}

#[test]
fn every_template_that_marks_code_has_a_rendered_case_in_a_snapshot() {
    let rendered: Vec<&str> = RENDERED_UNIT_CASES
        .lines()
        .chain(RENDERED_ALL_RULES_COMMENTS.lines())
        .collect();

    let without_a_case: Vec<String> = templates_of_every_rule()
        .into_iter()
        .filter(WrittenTemplate::marks_code)
        .filter(|template| {
            !rendered
                .iter()
                .any(|line| template.is_written_in_order_in(line))
        })
        .map(|template| format!("{} {}", template.place, template.text))
        .collect();

    assert_eq!(
        without_a_case,
        Vec::<String>::new(),
        "add a case to this file, or a violation to the all-rules fixture"
    );
}

/// [`every_template_that_marks_code_has_a_rendered_case_in_a_snapshot`]
/// finds a template by its text, so a template whose text another one
/// holds would pass on the other's case.
#[test]
fn no_template_that_marks_code_is_written_inside_another_template() {
    let templates = templates_of_every_rule();

    let inside_another: Vec<String> = templates
        .iter()
        .filter(|template| template.marks_code())
        .flat_map(|template| {
            templates
                .iter()
                .filter(move |other| {
                    other.place != template.place && template.is_written_in_order_in(&other.text)
                })
                .map(move |other| format!("{} is inside {}", template.place, other.place))
        })
        .collect();

    assert_eq!(
        inside_another,
        Vec::<String>::new(),
        "write the shared text once and put it in the other template through a placeholder"
    );
}
