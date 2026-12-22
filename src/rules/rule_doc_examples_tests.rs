//! Lints the SQL examples of the rule docs in `src/rules/docs/` with the
//! rules they document, so a doc cannot recommend what the linter rejects.
//!
//! The docs carry everything but the schema an example runs against:
//!
//! - A `sql` block belongs to the label that opens the paragraph above it:
//!   `**Example**` (the rule reports it), `**Fix**` (the rule does not, or
//!   only below MAJOR where [`FINDINGS_A_FIX_KEEPS`] lists it, and no rule
//!   reports it at MAJOR or above) or `**Still reported**` (the rule
//!   reports it all the same, and the block shows the suppression comment
//!   that acknowledges the finding). A `sql` block with only blank lines
//!   between it and the block above is the next migration of the same fix.
//! - In an `**Example**` block, a `-- V001` style comment line starts a
//!   migration. The last one is the changed migration; the ones before it
//!   are history, which the fixes that follow run against too.
//! - A migration whose label, or whose first comment line, says
//!   `outside a transaction` is linted as one statement at a time, and so
//!   is one whose label names `transaction_mode = "one_statement_at_a_time"`.
//!   One whose label names only `transaction_mode = "one_query_per_file"` is
//!   linted as one query. In a transaction of the migration tool it has to
//!   be reported by PGM003, or the remark is stale.
//! - Any other migration is linted in a transaction of the migration tool
//!   (`transaction_mode = "one_transaction_per_file"`, or a Liquibase
//!   changeset), where PGM003 reports the most: what a doc recommends without
//!   naming a mode has to hold there too. Its own rule has to judge it the
//!   same under the default mode, `one_query_per_file`, or the label has to
//!   name the mode: a reader who sets no `transaction_mode` gets the default.
//!
//! The rules are the default set plus the documented rule, which matters
//! for the opt-in ones. [`SCHEMAS_BEFORE`] holds the schema the docs do not
//! show, [`FINDINGS_A_FIX_KEEPS`] the findings a fix is documented to keep,
//! and [`BLOCKS_NOT_LINTED`] the fenced blocks that are not SQL.

use std::collections::HashSet;

use strum::IntoEnumIterator;

use crate::input::TransactionMode;
use crate::parser::ir::IrNode;
use crate::parser::pg_query::parse_sql;
use crate::rules::test_helpers::{ChangedMigration, fenced_blocks, findings_per_changed_migration};
use crate::rules::{Finding, Rule, RuleId, Severity};
use crate::suppress::parse_suppressions;

const OUTSIDE_A_TRANSACTION: &str = "outside a transaction";
const ONE_STATEMENT_AT_A_TIME: &str = "`transaction_mode = \"one_statement_at_a_time\"`";
const ONE_QUERY_PER_FILE: &str = "`transaction_mode = \"one_query_per_file\"`";
const ONE_TRANSACTION_PER_FILE: &str = "`transaction_mode = \"one_transaction_per_file\"`";
const MODE_OF_A_MIGRATION_THAT_NAMES_NONE: TransactionMode = TransactionMode::OneTransactionPerFile;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExampleKind {
    Flagged,
    Fix,
    StillReported,
}

impl ExampleKind {
    fn of_label(label: &str) -> Option<Self> {
        [
            ("**Example**", Self::Flagged),
            ("**Fix**", Self::Fix),
            ("**Still reported**", Self::StillReported),
        ]
        .into_iter()
        .find_map(|(opening, kind)| label.starts_with(opening).then_some(kind))
    }
}

#[derive(Debug)]
struct DocExample<'a> {
    kind: ExampleKind,
    label: &'a str,
    blocks: Vec<&'a str>,
}

impl DocExample<'_> {
    fn title(&self) -> &str {
        self.label.lines().next().unwrap_or_default()
    }

    fn documented_transaction_mode(&self, block: &str) -> Option<TransactionMode> {
        let first_line = block.lines().next().unwrap_or_default();
        if self.label.contains(OUTSIDE_A_TRANSACTION)
            || self.label.contains(ONE_STATEMENT_AT_A_TIME)
            || (first_line.starts_with("--") && first_line.contains(OUTSIDE_A_TRANSACTION))
        {
            Some(TransactionMode::OneStatementAtATime)
        } else if self.label.contains(ONE_QUERY_PER_FILE) {
            Some(TransactionMode::OneQueryPerFile)
        } else if self.label.contains(ONE_TRANSACTION_PER_FILE) {
            Some(TransactionMode::OneTransactionPerFile)
        } else {
            None
        }
    }
}

#[derive(Debug, Default)]
struct ParsedDoc<'a> {
    examples: Vec<DocExample<'a>>,
    unlabelled_sql_blocks: Vec<&'a str>,
    other_languages: Vec<&'a str>,
}

fn parse_doc(rule_doc: &str) -> ParsedDoc<'_> {
    let mut parsed = ParsedDoc::default();
    let mut previous_block_continues = false;
    for (text_above, language, body) in fenced_blocks(rule_doc) {
        if language != "sql" {
            parsed.other_languages.push(language);
            previous_block_continues = false;
            continue;
        }
        let label = text_above.trim().rsplit("\n\n").next().unwrap_or_default();
        if label.is_empty() && previous_block_continues {
            if let Some(example) = parsed.examples.last_mut() {
                example.blocks.push(body);
            }
        } else if let Some(kind) = ExampleKind::of_label(label) {
            parsed.examples.push(DocExample {
                kind,
                label,
                blocks: vec![body],
            });
            previous_block_continues = true;
        } else {
            parsed.unlabelled_sql_blocks.push(body);
            previous_block_continues = false;
        }
    }
    parsed
}

fn starts_a_migration(line: &str) -> bool {
    line.strip_prefix("-- V")
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
}

/// The migrations of an `**Example**` block: one per `-- V001` style
/// comment line, or the whole block when it has none.
fn migrations_of(block: &str) -> Vec<String> {
    let mut migrations: Vec<String> = Vec::new();
    for line in block.lines() {
        if starts_a_migration(line) || migrations.is_empty() {
            migrations.push(String::new());
        }
        if let Some(migration) = migrations.last_mut() {
            migration.push_str(line);
            migration.push('\n');
        }
    }
    migrations
}

struct SchemaBefore {
    rule: RuleId,
    /// How the label of the one example it is for begins, or `None` for
    /// every example of the doc that has no entry of its own.
    example: Option<&'static str>,
    sql: &'static str,
}

const fn schema(rule: RuleId, sql: &'static str) -> SchemaBefore {
    SchemaBefore {
        rule,
        example: None,
        sql,
    }
}

const fn schema_for_example(
    rule: RuleId,
    example: &'static str,
    sql: &'static str,
) -> SchemaBefore {
    SchemaBefore {
        rule,
        example: Some(example),
        sql,
    }
}

const SHOP: &str = "
    CREATE TABLE customers (id bigint PRIMARY KEY, email text);
    CREATE TABLE orders (
        id bigint PRIMARY KEY, status text, amount integer, customer_id bigint,
        email text, legacy_status text, created_at timestamptz
    );
    CREATE TABLE staging (
        id bigint PRIMARY KEY, status text, amount integer, customer_id bigint,
        email text, legacy_status text, created_at timestamptz
    );
    CREATE TABLE legacy_orders (id bigint PRIMARY KEY);";

const SHOP_WITH_INDEXES: &str = "
    CREATE TABLE customers (id bigint PRIMARY KEY, email text);
    CREATE TABLE orders (
        id bigint PRIMARY KEY, status text, customer_id bigint, created_at timestamptz
    );
    CREATE TABLE legacy_orders (id bigint PRIMARY KEY);
    CREATE INDEX idx_orders_status ON orders (status);
    CREATE INDEX idx_orders_created_at ON orders (created_at);
    CREATE INDEX idx_orders_customer ON orders (customer_id);";

const PARTITIONED_EVENTS: &str = "
    CREATE TABLE events (
        id bigint NOT NULL, at timestamptz NOT NULL, email text
    ) PARTITION BY RANGE (at);
    CREATE TABLE events_2025 PARTITION OF events
        FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');";

const PARTITIONED: &str = "
    CREATE TABLE measurements (
        id bigint, ts timestamptz NOT NULL, v numeric, PRIMARY KEY (id, ts)
    ) PARTITION BY RANGE (ts);
    CREATE TABLE measurements_2023 PARTITION OF measurements
        FOR VALUES FROM ('2023-01-01') TO ('2024-01-01');
    CREATE TABLE measurements_2024 (id bigint, ts timestamptz NOT NULL, v numeric);
    CREATE TABLE readings (
        id bigint, ts timestamptz NOT NULL, v numeric, PRIMARY KEY (id, ts)
    ) PARTITION BY RANGE (ts);
    CREATE TABLE readings_2025 PARTITION OF readings
        FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');";

const ORDER_ITEMS: &str = "
    CREATE TABLE orders (id bigint PRIMARY KEY);
    CREATE TABLE order_items (id bigint PRIMARY KEY, order_id bigint);";

/// The schema an example runs against, where the doc does not show it. An
/// example of a doc without an entry runs against an empty schema.
const SCHEMAS_BEFORE: &[SchemaBefore] = &[
    schema(RuleId::Pgm001, SHOP),
    schema(RuleId::Pgm002, SHOP_WITH_INDEXES),
    schema(
        RuleId::Pgm003,
        "CREATE TABLE bar (id bigint PRIMARY KEY, col text);",
    ),
    schema(RuleId::Pgm004, PARTITIONED),
    schema(RuleId::Pgm005, PARTITIONED),
    schema(RuleId::Pgm006, SHOP),
    schema(RuleId::Pgm007, SHOP),
    schema(
        RuleId::Pgm008,
        "CREATE TABLE orders (id bigint PRIMARY KEY);",
    ),
    schema(RuleId::Pgm009, SHOP),
    schema(
        RuleId::Pgm010,
        "CREATE TABLE users (id bigint PRIMARY KEY, tenant_id bigint, email text, UNIQUE (tenant_id, email));",
    ),
    schema(RuleId::Pgm011, SHOP),
    schema(RuleId::Pgm013, SHOP),
    schema(RuleId::Pgm014, SHOP_WITH_INDEXES),
    schema(RuleId::Pgm015, SHOP),
    schema(
        RuleId::Pgm016,
        "CREATE TABLE orders (id bigint NOT NULL, status text);",
    ),
    schema_for_example(
        RuleId::Pgm016,
        "**Fix** when the primary key columns are nullable",
        "CREATE TABLE orders (id bigint, status text);",
    ),
    schema_for_example(
        RuleId::Pgm016,
        "**Example** (bad, partitioned table)",
        PARTITIONED_EVENTS,
    ),
    schema_for_example(
        RuleId::Pgm016,
        "**Fix** on a partitioned table",
        PARTITIONED_EVENTS,
    ),
    schema(RuleId::Pgm017, SHOP),
    schema_for_example(
        RuleId::Pgm017,
        "**Example** (bad, partitioned table)",
        PARTITIONED_EVENTS,
    ),
    schema_for_example(
        RuleId::Pgm017,
        "**Fix** on a partitioned table",
        PARTITIONED_EVENTS,
    ),
    schema(RuleId::Pgm018, SHOP_WITH_INDEXES),
    schema(
        RuleId::Pgm019,
        "CREATE TABLE reservations (id bigint PRIMARY KEY, room int, period tsrange);",
    ),
    schema(RuleId::Pgm020, SHOP),
    schema(RuleId::Pgm021, SHOP),
    schema(RuleId::Pgm022, SHOP_WITH_INDEXES),
    schema(RuleId::Pgm024, PARTITIONED),
    schema(RuleId::Pgm201, SHOP),
    schema(
        RuleId::Pgm203,
        "CREATE TABLE audit_trail (id bigint PRIMARY KEY);
         CREATE TABLE customers (id bigint PRIMARY KEY);",
    ),
    schema(
        RuleId::Pgm205,
        "CREATE TABLE myschema.events (id bigint PRIMARY KEY);",
    ),
    schema(RuleId::Pgm302, SHOP),
    schema(RuleId::Pgm401, SHOP_WITH_INDEXES),
    schema(RuleId::Pgm501, ORDER_ITEMS),
    schema_for_example(
        RuleId::Pgm501,
        "**Example** (bad, dropping the covering index)",
        "CREATE TABLE orders (id bigint PRIMARY KEY);
         CREATE TABLE order_items (
             id bigint PRIMARY KEY, order_id bigint REFERENCES orders (id)
         );
         CREATE INDEX idx_order_items_order_id ON order_items (order_id);",
    ),
    schema_for_example(
        RuleId::Pgm501,
        "**Fix** (bridge table, an index that leads with `y_id` avoids the scan)",
        "CREATE TABLE x (id bigint PRIMARY KEY);
         CREATE TABLE y (id bigint PRIMARY KEY);",
    ),
    schema(
        RuleId::Pgm504,
        "CREATE TABLE orders (id bigint PRIMARY KEY, status text);
         CREATE TABLE orders_new (id bigint PRIMARY KEY, status text);",
    ),
    schema(RuleId::Pgm505, SHOP),
    schema(
        RuleId::Pgm508,
        "CREATE TABLE orders (
             id bigint PRIMARY KEY, customer_id bigint, created_at timestamptz
         );
         CREATE INDEX idx_orders_cust ON orders (customer_id);
         CREATE INDEX idx_orders_cust_date ON orders (customer_id, created_at);",
    ),
    schema_for_example(
        RuleId::Pgm508,
        "**Fix**",
        "CREATE TABLE orders (
             id bigint PRIMARY KEY, customer_id bigint, created_at timestamptz
         );
         CREATE INDEX idx_orders_cust_date ON orders (customer_id, created_at);
         CREATE INDEX idx_orders_cust_short ON orders (customer_id);",
    ),
];

struct KeptFinding {
    doc: RuleId,
    /// How the label of the fix begins.
    fix: &'static str,
    keeps: RuleId,
    because: &'static str,
}

/// The findings that a `**Fix**` is documented to keep: another rule's at
/// MAJOR or above, or the doc's own rule's below MAJOR. The doc has to say
/// so next to the fix; `because` says why the fix is shown all the same.
const FINDINGS_A_FIX_KEEPS: &[KeptFinding] = &[
    KeptFinding {
        doc: RuleId::Pgm006,
        fix: "**Fix**",
        keeps: RuleId::Pgm006,
        because: "the fix sets the volatile default with SET DEFAULT, which PGM006 reports at \
                  INFO: it rewrites nothing, and the fix backfills the rows the finding says it \
                  leaves",
    },
    KeptFinding {
        doc: RuleId::Pgm007,
        fix: "**Fix** (the swap ends in a column rename",
        keeps: RuleId::Pgm505,
        because: "the swap avoids the table rewrite PGM007 is about, and the new column can only \
                  take the old name through a rename; the doc says PGM505 reports it",
    },
];

struct BlockNotLinted {
    doc: RuleId,
    language: &'static str,
    because: &'static str,
}

/// The fenced blocks that are not SQL, which this test cannot lint.
const BLOCKS_NOT_LINTED: &[BlockNotLinted] = &[
    BlockNotLinted {
        doc: RuleId::Pgm003,
        language: "xml",
        because: "a Liquibase changeset, which only the Java bridge reads",
    },
    BlockNotLinted {
        doc: RuleId::Pgm003,
        language: "xml",
        because: "a Liquibase changeset, which only the Java bridge reads",
    },
    BlockNotLinted {
        doc: RuleId::Pgm021,
        language: "text",
        because: "a pg_repack command line, not SQL",
    },
];

fn schema_before<'a>(
    schemas: &'a [SchemaBefore],
    rule: RuleId,
    example: &DocExample<'_>,
) -> Option<&'a SchemaBefore> {
    let of_rule = || schemas.iter().filter(move |schema| schema.rule == rule);
    of_rule()
        .find(|schema| {
            schema
                .example
                .is_some_and(|opening| example.label.starts_with(opening))
        })
        .or_else(|| of_rule().find(|schema| schema.example.is_none()))
}

fn is_serious(finding: &Finding) -> bool {
    finding.severity >= Severity::Major
}

fn describe(findings: &[Finding]) -> String {
    findings
        .iter()
        .map(|finding| {
            format!(
                "{} {} line {}: {}",
                finding.rule_id,
                finding.severity,
                finding.start_line,
                finding.message.as_str()
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// What is wrong with the examples of one rule doc, and the entries of the
/// tables above that its examples used.
#[derive(Default)]
struct DocCheck {
    problems: Vec<String>,
    used_schemas: Vec<*const SchemaBefore>,
    used_kept_findings: Vec<*const KeptFinding>,
}

struct Tables<'a> {
    schemas: &'a [SchemaBefore],
    kept_findings: &'a [KeptFinding],
    blocks_not_linted: &'a [BlockNotLinted],
}

const TABLES: Tables<'static> = Tables {
    schemas: SCHEMAS_BEFORE,
    kept_findings: FINDINGS_A_FIX_KEEPS,
    blocks_not_linted: BLOCKS_NOT_LINTED,
};

fn check_doc(rule: RuleId, rule_doc: &str, tables: &Tables<'_>) -> DocCheck {
    let mut check = DocCheck::default();
    let parsed = parse_doc(rule_doc);
    let rules: Vec<RuleId> = RuleId::lint_rules()
        .filter(|id| id.default_enabled() || *id == rule)
        .collect();

    for block in &parsed.unlabelled_sql_blocks {
        check.problems.push(format!(
            "sql block without an **Example**, **Fix** or **Still reported** label above it:\n{block}"
        ));
    }
    let mut expected_languages: Vec<&str> = tables
        .blocks_not_linted
        .iter()
        .filter(|block| block.doc == rule)
        .map(|block| block.language)
        .collect();
    let mut other_languages = parsed.other_languages.clone();
    expected_languages.sort_unstable();
    other_languages.sort_unstable();
    if other_languages != expected_languages {
        check.problems.push(format!(
            "blocks that are not sql: {other_languages:?}, but BLOCKS_NOT_LINTED lists {expected_languages:?}"
        ));
    }
    if !parsed
        .examples
        .iter()
        .any(|example| example.kind == ExampleKind::Flagged)
    {
        check
            .problems
            .push("no **Example** sql block that the rule reports".to_string());
    }

    let mut history: Option<Vec<String>> = None;
    for example in &parsed.examples {
        let title = example.title();
        let own_schema = schema_before(tables.schemas, rule, example);
        check
            .used_schemas
            .extend(own_schema.map(std::ptr::from_ref));

        let migrations: Vec<String> = match example.kind {
            ExampleKind::Flagged => {
                let mut migrations: Vec<String> = own_schema
                    .map(|schema| schema.sql.to_string())
                    .into_iter()
                    .collect();
                if example.blocks.len() != 1 {
                    check.problems.push(format!(
                        "{title}: an **Example** is one sql block; mark its earlier migrations with `-- V001` style comment lines"
                    ));
                }
                migrations.extend(example.blocks.iter().flat_map(|block| migrations_of(block)));
                let changed = migrations.pop().unwrap_or_default();
                history = Some(migrations);
                vec![changed]
            }
            ExampleKind::Fix | ExampleKind::StillReported => {
                if own_schema.is_some_and(|schema| schema.example.is_some()) {
                    history = own_schema.map(|schema| vec![schema.sql.to_string()]);
                }
                if history.is_none() {
                    check
                        .problems
                        .push(format!("{title}: no **Example** above it to fix"));
                }
                if example
                    .blocks
                    .iter()
                    .any(|block| block.lines().any(starts_a_migration))
                {
                    check.problems.push(format!(
                        "{title}: write each migration of a fix as a sql block of its own, not under `-- V001` style comment lines"
                    ));
                }
                example
                    .blocks
                    .iter()
                    .map(|block| block.to_string())
                    .collect()
            }
        };
        let history: Vec<&str> = history.iter().flatten().map(String::as_str).collect();

        for migration in history
            .iter()
            .copied()
            .chain(migrations.iter().map(String::as_str))
        {
            let shows_a_statement_that_fails_to_parse =
                rule == RuleId::Pgm902 && example.kind != ExampleKind::Fix;
            if !shows_a_statement_that_fails_to_parse
                && parse_sql(migration)
                    .iter()
                    .any(|statement| matches!(statement.node, IrNode::Unparseable { .. }))
            {
                check.problems.push(format!(
                    "{title}: a statement does not parse in:\n{migration}"
                ));
            }
        }

        let named_modes: Vec<Option<TransactionMode>> = migrations
            .iter()
            .map(|migration| example.documented_transaction_mode(migration))
            .collect();
        let documented_modes: Vec<TransactionMode> = named_modes
            .iter()
            .map(|named| named.unwrap_or(MODE_OF_A_MIGRATION_THAT_NAMES_NONE))
            .collect();
        let lint = |modes: &[TransactionMode]| -> Vec<Vec<Finding>> {
            let changes: Vec<ChangedMigration<'_>> = migrations
                .iter()
                .zip(modes)
                .map(|(sql, mode)| ChangedMigration {
                    sql,
                    transaction_mode: *mode,
                })
                .collect();
            findings_per_changed_migration(&rules, &history, &changes)
        };
        let findings_per_migration = lint(&documented_modes);
        let findings: Vec<Finding> = findings_per_migration.iter().flatten().cloned().collect();
        let own_fired = findings.iter().any(|finding| finding.rule_id == rule);

        if named_modes.contains(&None) {
            let modes_of_a_reader_with_no_setting: Vec<TransactionMode> = named_modes
                .iter()
                .map(|named| named.unwrap_or(TransactionMode::DEFAULT_FOR_PLAIN_SQL))
                .collect();
            let own_fired_by_default = lint(&modes_of_a_reader_with_no_setting)
                .iter()
                .flatten()
                .any(|finding| finding.rule_id == rule);
            if own_fired_by_default != own_fired {
                check.problems.push(format!(
                    "{title}: {rule} judges it differently under the default transaction_mode; name the mode in the label"
                ));
            }
        }
        let kept: Vec<&KeptFinding> = tables
            .kept_findings
            .iter()
            .filter(|kept| kept.doc == rule && example.label.starts_with(kept.fix))
            .collect();

        match example.kind {
            ExampleKind::Flagged => {
                if !own_fired {
                    check.problems.push(format!(
                        "{title}: {rule} does not report the example; it gets: [{}]",
                        describe(&findings)
                    ));
                }
                continue;
            }
            ExampleKind::Fix => {
                let own_kept = kept.iter().any(|kept| kept.keeps == rule)
                    && !findings
                        .iter()
                        .any(|finding| finding.rule_id == rule && is_serious(finding));
                if own_fired && !own_kept {
                    check.problems.push(format!(
                        "{title}: {rule} still reports the fix: [{}]",
                        describe(&findings)
                    ));
                }
            }
            ExampleKind::StillReported => {
                if !own_fired {
                    check.problems.push(format!(
                        "{title}: {rule} does not report the block, so it is a **Fix**"
                    ));
                }
                let acknowledged =
                    migrations
                        .iter()
                        .zip(&findings_per_migration)
                        .all(|(migration, findings)| {
                            let suppressions = parse_suppressions(migration);
                            findings.iter().all(|finding| {
                                finding.rule_id != rule
                                    || suppressions.is_suppressed(rule, finding.start_line)
                            })
                        });
                if !acknowledged {
                    check.problems.push(format!(
                        "{title}: the block has no `-- pgm-lint:suppress {rule}` comment that acknowledges the finding"
                    ));
                }
            }
        }

        for kept in &kept {
            if findings.iter().any(|finding| {
                finding.rule_id == kept.keeps && (is_serious(finding) || kept.keeps == rule)
            }) {
                check.used_kept_findings.push(std::ptr::from_ref(*kept));
            }
        }
        let rejected: Vec<Finding> = findings
            .iter()
            .filter(|finding| {
                is_serious(finding)
                    && finding.rule_id != rule
                    && !kept.iter().any(|kept| kept.keeps == finding.rule_id)
            })
            .cloned()
            .collect();
        if !rejected.is_empty() {
            check.problems.push(format!(
                "{title}: the linter rejects what the doc recommends: [{}]",
                describe(&rejected)
            ));
        }

        let runs_outside_a_tool_transaction =
            |mode: &TransactionMode| *mode != TransactionMode::OneTransactionPerFile;
        if documented_modes.iter().any(runs_outside_a_tool_transaction) {
            let in_a_transaction = lint(&vec![
                TransactionMode::OneTransactionPerFile;
                migrations.len()
            ]);
            for ((migration, documented), findings) in migrations
                .iter()
                .zip(&documented_modes)
                .zip(&in_a_transaction)
            {
                let reported = findings
                    .iter()
                    .any(|finding| finding.rule_id == RuleId::Pgm003);
                if runs_outside_a_tool_transaction(documented) && !reported {
                    check.problems.push(format!(
                        "{title}: said to run with no transaction opened by the runner, but PGM003 accepts it inside one:\n{migration}"
                    ));
                }
            }
        }
    }
    check
}

#[test]
fn every_rule_doc_example_is_judged_as_its_label_says() {
    let mut failures = Vec::new();
    let mut used_schemas = HashSet::new();
    let mut used_kept_findings = HashSet::new();
    for rule in RuleId::iter() {
        let check = check_doc(rule, rule.explain(), &TABLES);
        failures.extend(
            check
                .problems
                .into_iter()
                .map(|problem| format!("{rule}: {problem}")),
        );
        used_schemas.extend(check.used_schemas);
        used_kept_findings.extend(check.used_kept_findings);
    }
    for schema in SCHEMAS_BEFORE {
        if !used_schemas.contains(&std::ptr::from_ref(schema)) {
            failures.push(format!(
                "{}: SCHEMAS_BEFORE entry {:?} matches no example of the doc",
                schema.rule, schema.example
            ));
        }
    }
    for kept in FINDINGS_A_FIX_KEEPS {
        if !used_kept_findings.contains(&std::ptr::from_ref(kept)) {
            failures.push(format!(
                "{}: FINDINGS_A_FIX_KEEPS says `{}` keeps {} ({}), but it does not",
                kept.doc, kept.fix, kept.keeps, kept.because
            ));
        }
    }
    for block in BLOCKS_NOT_LINTED {
        assert!(!block.because.is_empty(), "{}: say why", block.doc);
    }
    assert!(
        failures.is_empty(),
        "{} problem(s) with the examples in src/rules/docs/:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

const FLAGGED_BY_PGM001: &str =
    "**Example** (bad):\n```sql\nCREATE INDEX idx_orders_email ON orders (email);\n```\n\n";

fn problems_of_pgm001_doc(
    examples_after_the_flagged_one: &str,
    tables: &Tables<'_>,
) -> Vec<String> {
    let rule_doc = format!("{FLAGGED_BY_PGM001}{examples_after_the_flagged_one}");
    check_doc(RuleId::Pgm001, &rule_doc, tables).problems
}

const SHOP_ONLY: Tables<'static> = Tables {
    schemas: &[schema(RuleId::Pgm001, SHOP)],
    kept_findings: &[],
    blocks_not_linted: &[],
};

#[rstest::rstest]
#[case::fix_outside_a_transaction(
    "**Fix** (outside a transaction):\n```sql\nCREATE INDEX CONCURRENTLY idx_orders_email ON orders (email);\n```\n"
)]
#[case::second_migration_of_a_fix_marked_in_its_first_comment_line(
    "**Fix**:\n```sql\nALTER TABLE orders ADD COLUMN note text;\n```\n\n```sql\n-- Migration 2, outside a transaction\nCREATE INDEX CONCURRENTLY idx_orders_note ON orders (note);\n```\n"
)]
#[case::still_reported_with_its_suppression_comment(
    "**Still reported** (accepted):\n```sql\n-- pgm-lint:suppress PGM001\nCREATE INDEX idx_orders_email ON orders (email);\n```\n"
)]
#[case::prose_between_examples("Prose that no sql block follows.\n")]
fn checker_accepts(#[case] examples: &str) {
    assert_eq!(
        problems_of_pgm001_doc(examples, &SHOP_ONLY),
        Vec::<String>::new()
    );
}

#[rstest::rstest]
#[case::fix_its_own_rule_reports(
    "**Fix**:\n```sql\nCREATE INDEX idx_orders_email ON orders (email);\n```\n",
    "PGM001 still reports the fix"
)]
#[case::fix_another_rule_reports_at_critical(
    "**Fix**:\n```sql\nCREATE INDEX CONCURRENTLY idx_orders_email ON orders (email);\n```\n",
    "the linter rejects what the doc recommends: [PGM003 CRITICAL"
)]
#[case::fix_another_rule_reports_at_major(
    "**Fix**:\n```sql\nCREATE TABLE notes (body text);\n```\n",
    "the linter rejects what the doc recommends: [PGM502 MAJOR"
)]
#[case::fix_said_to_run_outside_a_transaction_that_needs_none(
    "**Fix** (outside a transaction):\n```sql\nALTER TABLE orders ADD COLUMN note text;\n```\n",
    "PGM003 accepts it inside one"
)]
#[case::fix_with_migrations_under_version_comments(
    "**Fix**:\n```sql\n-- V002\nALTER TABLE orders ADD COLUMN note text;\n```\n",
    "write each migration of a fix as a sql block of its own"
)]
#[case::example_the_rule_does_not_report(
    "**Example** (bad):\n```sql\nALTER TABLE orders ADD COLUMN note text;\n```\n",
    "PGM001 does not report the example"
)]
#[case::still_reported_block_the_rule_does_not_report(
    "**Still reported**:\n```sql\nALTER TABLE orders ADD COLUMN note text;\n```\n",
    "so it is a **Fix**"
)]
#[case::still_reported_block_without_a_suppression_comment(
    "**Still reported**:\n```sql\nCREATE INDEX idx_orders_email ON orders (email);\n```\n",
    "no `-- pgm-lint:suppress PGM001` comment"
)]
#[case::still_reported_block_another_rule_reports_at_critical(
    "**Still reported**:\n```sql\n-- pgm-lint:suppress PGM001\nCREATE INDEX idx_orders_email ON orders (email);\nALTER TABLE orders ALTER COLUMN status SET NOT NULL;\n```\n",
    "the linter rejects what the doc recommends: [PGM013 CRITICAL"
)]
#[case::sql_block_without_a_label(
    "Some prose:\n\n```sql\nALTER TABLE orders ADD COLUMN note text;\n```\n",
    "sql block without an **Example**, **Fix** or **Still reported** label"
)]
#[case::statement_that_does_not_parse(
    "**Fix**:\n```sql\nCREATE INDEX CONCURENTLY idx_orders_email ON orders (email);\n```\n",
    "a statement does not parse"
)]
#[case::block_in_another_language_that_is_not_listed(
    "```toml\n[rules]\n```\n",
    "blocks that are not sql: [\"toml\"]"
)]
fn checker_flags(#[case] examples: &str, #[case] problem: &str) {
    let problems = problems_of_pgm001_doc(examples, &SHOP_ONLY);

    assert!(
        problems.iter().any(|found| found.contains(problem)),
        "got {problems:?}"
    );
}

#[test]
fn checker_flags_a_fix_with_no_example_above_it() {
    let rule_doc = "**Fix**:\n```sql\nALTER TABLE orders ADD COLUMN note text;\n```\n";

    let problems = check_doc(RuleId::Pgm001, rule_doc, &SHOP_ONLY).problems;

    assert!(
        problems
            .iter()
            .any(|found| found.contains("no **Example** above it to fix")),
        "got {problems:?}"
    );
}

#[test]
fn checker_flags_a_doc_without_an_example_the_rule_reports() {
    let problems = check_doc(RuleId::Pgm001, "Prose only.\n", &SHOP_ONLY).problems;

    assert_eq!(
        problems,
        vec!["no **Example** sql block that the rule reports".to_string()]
    );
}

#[test]
fn checker_lets_a_fix_keep_a_listed_finding_and_reports_the_entry_used() {
    let tables = Tables {
        kept_findings: &[KeptFinding {
            doc: RuleId::Pgm001,
            fix: "**Fix** where no primary key is wanted",
            keeps: RuleId::Pgm502,
            because: "a test entry",
        }],
        ..SHOP_ONLY
    };
    let fix =
        "**Fix** where no primary key is wanted:\n```sql\nCREATE TABLE notes (body text);\n```\n";
    let rule_doc = format!("{FLAGGED_BY_PGM001}{fix}");

    let check = check_doc(RuleId::Pgm001, &rule_doc, &tables);

    assert_eq!(check.problems, Vec::<String>::new());
    assert_eq!(
        check.used_kept_findings,
        vec![std::ptr::from_ref(&tables.kept_findings[0])]
    );
}

const FLAGGED_BY_PGM006: &str = "**Example** (flagged):\n```sql\nALTER TABLE orders ADD COLUMN token uuid DEFAULT gen_random_uuid();\n```\n\n";

static PGM006_KEEPS_ITS_OWN: Tables<'static> = Tables {
    schemas: &[schema(RuleId::Pgm006, SHOP)],
    kept_findings: &[KeptFinding {
        doc: RuleId::Pgm006,
        fix: "**Fix**",
        keeps: RuleId::Pgm006,
        because: "a test entry",
    }],
    blocks_not_linted: &[],
};

#[test]
fn checker_lets_a_fix_keep_a_listed_finding_of_its_own_rule_below_major() {
    let fix = "**Fix**:\n```sql\nALTER TABLE orders ALTER COLUMN status SET DEFAULT gen_random_uuid();\n```\n";
    let rule_doc = format!("{FLAGGED_BY_PGM006}{fix}");

    let check = check_doc(RuleId::Pgm006, &rule_doc, &PGM006_KEEPS_ITS_OWN);

    assert_eq!(check.problems, Vec::<String>::new());
    assert_eq!(
        check.used_kept_findings,
        vec![std::ptr::from_ref(&PGM006_KEEPS_ITS_OWN.kept_findings[0])]
    );
}

#[test]
fn checker_flags_a_fix_its_own_rule_reports_at_major_or_above_though_listed() {
    let fix = "**Fix**:\n```sql\nALTER TABLE orders ADD COLUMN token uuid DEFAULT gen_random_uuid();\n```\n";
    let rule_doc = format!("{FLAGGED_BY_PGM006}{fix}");

    let problems = check_doc(RuleId::Pgm006, &rule_doc, &PGM006_KEEPS_ITS_OWN).problems;

    assert!(
        problems
            .iter()
            .any(|found| found.contains("PGM006 still reports the fix")),
        "got {problems:?}"
    );
}

#[test]
fn checker_runs_a_fix_against_the_history_its_example_shows() {
    let rule_doc = "**Example** (bad):\n```sql\n-- V001\nCREATE TABLE notes (id bigint PRIMARY KEY, body text);\n\n-- V002\nCREATE INDEX idx_notes_body ON notes (body);\n```\n\n**Fix**:\n```sql\nCREATE INDEX idx_notes_body ON notes (body);\n```\n";

    let problems = check_doc(RuleId::Pgm001, rule_doc, &SHOP_ONLY).problems;

    assert!(
        problems
            .iter()
            .any(|found| found.contains("PGM001 still reports the fix")),
        "got {problems:?}"
    );
}

const SHOP_FOR_PGM003: Tables<'static> = Tables {
    schemas: &[schema(RuleId::Pgm003, SHOP)],
    kept_findings: &[],
    blocks_not_linted: &[],
};

#[rstest::rstest]
#[case::no_mode_named("**Example** (bad):", &["PGM003 judges it differently under the default transaction_mode"])]
#[case::one_transaction_per_file_named(
    "**Example** (bad, under `transaction_mode = \"one_transaction_per_file\"`):",
    &[]
)]
fn an_example_reported_only_in_a_tool_transaction_has_to_name_that_mode(
    #[case] label: &str,
    #[case] expected_problems: &[&str],
) {
    let rule_doc = format!(
        "{label}\n```sql\nCREATE INDEX CONCURRENTLY idx_orders_email ON orders (email);\n```\n"
    );

    let problems = check_doc(RuleId::Pgm003, &rule_doc, &SHOP_FOR_PGM003).problems;

    assert_eq!(problems.len(), expected_problems.len(), "got {problems:?}");
    for (found, expected) in problems.iter().zip(expected_problems) {
        assert!(found.contains(expected), "got {problems:?}");
    }
}
