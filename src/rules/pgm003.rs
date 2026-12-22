#![doc = include_str!("docs/pgm003.md")]

use crate::input::TransactionOptOut;
use crate::message::{Code, Message, code, finding_message};
use crate::parser::ir::{
    AlterTableAction, DetachPartitionMode, IrNode, Located, TransactionControl,
};
use crate::rules::{
    Finding, LintContext, Rule, Severity, TransactionWindow, TransactionWindowKind,
};

pub(super) const DESCRIPTION: &str = "CONCURRENTLY inside transaction";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm003.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Critical;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let windows = ctx.transaction_windows(statements);

    statements
        .iter()
        .enumerate()
        .filter(|(_, stmt)| runs_concurrently(&stmt.node))
        .filter_map(|(index, stmt)| {
            let message = windows.window_of(index).and_then(|window| {
                transaction_block_message(window, statements, ctx.transaction_opt_out)
            })?;
            Some(rule.make_finding(message, ctx.file, &stmt.span))
        })
        .collect()
}

fn runs_concurrently(node: &IrNode) -> bool {
    match node {
        IrNode::CreateIndex(ci) => ci.concurrent,
        IrNode::DropIndex(di) => di.concurrent,
        IrNode::AlterTable(at) => at.actions.iter().any(|action| {
            matches!(
                action,
                AlterTableAction::DetachPartition {
                    mode: DetachPartitionMode::Concurrently,
                    ..
                }
            )
        }),
        IrNode::Reindex(r) => r.concurrent,
        _ => false,
    }
}

/// The message for a `CONCURRENTLY` statement in `window`, saying which
/// transaction it runs in, or `None` when the window is no transaction block.
fn transaction_block_message(
    window: &TransactionWindow,
    statements: &[Located<IrNode>],
    opt_out: TransactionOptOut,
) -> Option<Message> {
    match window.kind() {
        TransactionWindowKind::Autocommit => None,
        TransactionWindowKind::ToolTransaction => {
            let previous_end = end_of_the_previous_tool_transaction(window, statements);
            Some(match opt_out {
                TransactionOptOut::FileAnnotation { tool, annotation } => {
                    annotated_file_message(tool, annotation, previous_end)
                }
                TransactionOptOut::ChangesetAttribute | TransactionOptOut::ConfigSetting => {
                    tool_transaction_message(previous_end)
                }
            })
        }
        TransactionWindowKind::ImplicitTransaction => Some(implicit_transaction_message()),
        TransactionWindowKind::BeginBlock => window
            .statements_in(statements)
            .first()
            .map(|begin| begin_block_message(begin.span.start_line)),
    }
}

fn tool_transaction_message(previous_end: Option<ToolTransactionEnd>) -> Message {
    match previous_end {
        None => finding_message!(
            "`CONCURRENTLY` cannot run inside a transaction. Run this migration outside one. \
             Liquibase: `runInTransaction=\"false\"` on the changeset. Plain SQL: \
             `transaction_mode = \"one_transaction_per_file\"` in the config says the migration \
             tool runs every file in a transaction. If the tool runs this file outside one, \
             acknowledge it with `-- pgm-lint:suppress-file PGM003`. If it opens no transaction \
             around any file, change the setting: `\"one_query_per_file\"` for golang-migrate, \
             `\"one_statement_at_a_time\"` for golang-migrate with `x-multi-statement=true`."
        ),
        Some(ToolTransactionEnd { keyword, line }) => finding_message!(
            "`CONCURRENTLY` cannot run inside a transaction. The `{keyword}` on line {line} ends \
             the migration tool's transaction, but the tool runs the statements after it in a new \
             one. Move this statement to a migration of its own that runs outside a transaction \
             (`runInTransaction=\"false\"` in Liquibase; for plain SQL see `--explain PGM003`).",
            keyword,
            line
        ),
    }
}

/// After a `COMMIT` in the file the message does not say which transaction
/// the statement runs in: a tool that sends each statement through one
/// transaction handle, as goose does, opens no new transaction there.
fn annotated_file_message(
    tool: &str,
    annotation: Code,
    previous_end: Option<ToolTransactionEnd>,
) -> Message {
    match previous_end {
        None => finding_message!(
            "`CONCURRENTLY` cannot run inside a transaction. {tool} runs this file in one. Add \
             `{annotation}` to the file, and {tool} runs each statement on its own.",
            tool,
            annotation
        ),
        Some(ToolTransactionEnd { keyword, line }) => finding_message!(
            "This `CONCURRENTLY` statement follows the `{keyword}` on line {line}, which ends the \
             transaction {tool} runs this file in. Do not end that transaction in the file. Take \
             the `{keyword}` out and add `{annotation}` to the file, and {tool} runs each \
             statement on its own, outside a transaction.",
            keyword,
            line,
            tool,
            annotation
        ),
    }
}

fn implicit_transaction_message() -> Message {
    finding_message!(
        "`CONCURRENTLY` cannot run inside a transaction block. This file is linted as sent to \
         PostgreSQL in one query, as golang-migrate sends it by default (`transaction_mode = \
         \"one_query_per_file\"`, the default), and PostgreSQL runs every statement of a query of \
         several statements in a transaction block. Move this statement to a file of its own that \
         holds nothing else. If the migration tool sends one statement at a time (golang-migrate \
         with `x-multi-statement=true`), say so under `[migrations]` in the config: \
         `transaction_mode = \"one_statement_at_a_time\"`. If it runs each file in a transaction: \
         `transaction_mode = \"one_transaction_per_file\"`."
    )
}

fn begin_block_message(opening_line: usize) -> Message {
    finding_message!(
        "`CONCURRENTLY` cannot run inside a transaction block, and this statement runs in the one \
         the file opens on line {opening_line}. Move it out of the `BEGIN ... COMMIT` block.",
        opening_line
    )
}

/// A `COMMIT` or `ROLLBACK` in the file that ends a tool transaction.
struct ToolTransactionEnd {
    keyword: Code,
    line: usize,
}

/// The `COMMIT` or `ROLLBACK` just before `window`, a tool transaction,
/// which ended the tool's previous transaction; `None` when `window` starts
/// the unit.
fn end_of_the_previous_tool_transaction(
    window: &TransactionWindow,
    statements: &[Located<IrNode>],
) -> Option<ToolTransactionEnd> {
    let end = statements.get(window.statement_range().start.checked_sub(1)?)?;
    let keyword = match end.node {
        IrNode::TransactionControl(TransactionControl::Commit) => code!("COMMIT"),
        IrNode::TransactionControl(TransactionControl::Rollback) => code!("ROLLBACK"),
        _ => return None,
    };
    Some(ToolTransactionEnd {
        keyword,
        line: end.span.start_line,
    })
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;
    use crate::catalog::Catalog;
    use crate::input::TransactionMode;
    use crate::parser::ir::*;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{catalog_from_sql, lint_ctx, located, normalized};

    const ORDERS: &str = "\
        CREATE TABLE orders (id bigint PRIMARY KEY, code text UNIQUE, status text);
        CREATE INDEX orders_status_idx ON orders (status);";

    fn findings_for_change(change: &str, in_tool_transaction: bool) -> Vec<Finding> {
        let before = catalog_from_sql(ORDERS);
        let after = catalog_from_sql(&format!("{ORDERS}\n{change}"));
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", txn: in_tool_transaction);
        RuleId::Pgm003.check(&normalized(parse_sql(change)), &ctx)
    }

    fn finding_lines(findings: &[Finding]) -> Vec<usize> {
        findings.iter().map(|finding| finding.start_line).collect()
    }

    const GOOSE_FILE: TransactionOptOut = TransactionOptOut::FileAnnotation {
        tool: "goose",
        annotation: code!("-- +goose NO TRANSACTION"),
    };

    fn messages_in_a_tool_transaction(change: &str, opt_out: TransactionOptOut) -> Vec<String> {
        let before = catalog_from_sql(ORDERS);
        let after = catalog_from_sql(ORDERS);
        let file = std::path::PathBuf::from("migrations/002.sql");
        let created = std::collections::HashSet::new();
        let mut ctx = crate::rules::test_helpers::make_ctx_with_mode(
            &before,
            &after,
            &file,
            &created,
            TransactionMode::OneTransactionPerFile,
        );
        ctx.transaction_opt_out = opt_out;
        RuleId::Pgm003
            .check(&normalized(parse_sql(change)), &ctx)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect()
    }

    #[test]
    fn a_file_whose_tool_reads_an_annotation_is_told_to_add_the_annotation() {
        assert_eq!(
            messages_in_a_tool_transaction(
                "CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);",
                GOOSE_FILE
            ),
            [
                "CONCURRENTLY cannot run inside a transaction. goose runs this file in one. Add \
                 -- +goose NO TRANSACTION to the file, and goose runs each statement on its own."
            ]
        );
    }

    #[rstest]
    #[case::commit("COMMIT")]
    #[case::rollback("ROLLBACK")]
    fn after_the_end_of_the_tools_transaction_such_a_file_is_told_to_take_the_end_out(
        #[case] keyword: &str,
    ) {
        let change = format!(
            "ALTER TABLE orders ADD COLUMN note text;\n{keyword};\nCREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);"
        );

        assert_eq!(
            messages_in_a_tool_transaction(&change, GOOSE_FILE),
            [format!(
                "This CONCURRENTLY statement follows the {keyword} on line 2, which ends the \
                 transaction goose runs this file in. Do not end that transaction in the file. \
                 Take the {keyword} out and add -- +goose NO TRANSACTION to the file, and goose \
                 runs each statement on its own, outside a transaction."
            )]
        );
    }

    #[rstest]
    #[case::first_transaction("CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);")]
    #[case::after_a_commit("COMMIT;\nCREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);")]
    fn a_changeset_and_a_file_under_the_config_setting_get_the_same_message(#[case] change: &str) {
        let of_a_changeset =
            messages_in_a_tool_transaction(change, TransactionOptOut::ChangesetAttribute);

        assert_eq!(of_a_changeset.len(), 1);
        assert!(
            of_a_changeset[0].contains("runInTransaction"),
            "{of_a_changeset:?}"
        );
        assert_eq!(
            of_a_changeset,
            messages_in_a_tool_transaction(change, TransactionOptOut::ConfigSetting)
        );
    }

    #[test]
    fn concurrently_in_a_begin_block_under_one_statement_at_a_time_fires() {
        let change = "BEGIN;
                      CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);
                      COMMIT;";

        let findings = findings_for_change(change, false);
        insta::assert_yaml_snapshot!(findings);
    }

    #[rstest]
    #[case::create_index("CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);")]
    #[case::drop_index("DROP INDEX CONCURRENTLY orders_status_idx;")]
    #[case::detach_partition("ALTER TABLE orders DETACH PARTITION orders_2024 CONCURRENTLY;")]
    #[case::reindex("REINDEX TABLE CONCURRENTLY orders;")]
    fn each_concurrently_form_in_a_begin_block_under_one_statement_at_a_time_fires(
        #[case] concurrently: &str,
    ) {
        let change = format!(
            "BEGIN;
             {concurrently}
             COMMIT;"
        );

        let findings = findings_for_change(&change, false);
        assert_eq!(finding_lines(&findings), [2], "{findings:?}");
    }

    #[rstest]
    fn detach_partition_finalize_in_a_transaction_block_is_not_reported(
        #[values(true, false)] in_tool_transaction: bool,
    ) {
        let change = "BEGIN;
                      ALTER TABLE orders DETACH PARTITION orders_2024 FINALIZE;
                      COMMIT;";

        let findings = findings_for_change(change, in_tool_transaction);
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[rstest]
    #[case::start_transaction("START TRANSACTION;", 1)]
    #[case::commit_and_chain(
        "BEGIN;\nALTER TABLE orders ADD COLUMN note text;\nCOMMIT AND CHAIN;",
        3
    )]
    fn begin_block_message_names_the_line_that_opens_the_block(
        #[case] opening: &str,
        #[case] opening_line: usize,
    ) {
        let change =
            format!("{opening}\nCREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);");

        let findings = findings_for_change(&change, false);
        let [finding] = findings.as_slice() else {
            panic!("expected one finding, got {findings:?}");
        };
        assert!(
            finding
                .message
                .as_str()
                .contains(&format!("the one the file opens on line {opening_line}.")),
            "{}",
            finding.message.as_str()
        );
    }

    #[test]
    fn concurrently_after_a_commit_under_one_transaction_per_file_fires() {
        let change = "ALTER TABLE orders ADD COLUMN note text;
                      COMMIT;
                      CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);";

        let findings = findings_for_change(change, true);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn concurrently_after_a_rollback_under_one_transaction_per_file_names_the_rollback() {
        let change = "ALTER TABLE orders ADD COLUMN note text;
                      ROLLBACK;
                      DROP INDEX CONCURRENTLY orders_status_idx;";

        let findings = findings_for_change(change, true);
        let [finding] = findings.as_slice() else {
            panic!("expected one finding, got {findings:?}");
        };
        assert_eq!(finding.start_line, 3);
        assert!(
            finding
                .message
                .as_str()
                .contains("The ROLLBACK on line 2 ends"),
            "{}",
            finding.message.as_str()
        );
    }

    #[test]
    fn concurrently_in_a_begin_block_after_a_commit_under_one_transaction_per_file_fires() {
        let change = "ALTER TABLE orders ADD COLUMN note text;
                      COMMIT;
                      BEGIN;
                      CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);
                      COMMIT;
                      REINDEX TABLE CONCURRENTLY orders;";

        let findings = findings_for_change(change, true);
        let lines_and_ends: Vec<(usize, bool, bool)> = findings
            .iter()
            .map(|finding| {
                (
                    finding.start_line,
                    finding
                        .message
                        .as_str()
                        .contains("The COMMIT on line 2 ends"),
                    finding
                        .message
                        .as_str()
                        .contains("The COMMIT on line 5 ends"),
                )
            })
            .collect();
        assert_eq!(lines_and_ends, [(4, true, false), (6, false, true)]);
    }

    #[test]
    fn begin_block_wrapping_the_unit_under_one_transaction_per_file_reports_the_tool_transaction() {
        let change = "BEGIN;
                      CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);
                      COMMIT;";
        let tool_transaction_only = "CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);";

        let messages = |change: &str| -> Vec<String> {
            findings_for_change(change, true)
                .into_iter()
                .map(|finding| finding.message.as_str().to_string())
                .collect()
        };
        let wrapped_in_begin = messages(change);
        assert_eq!(wrapped_in_begin.len(), 1, "{wrapped_in_begin:?}");
        assert_eq!(wrapped_in_begin, messages(tool_transaction_only));
    }

    #[rstest]
    #[case::commit("COMMIT;")]
    #[case::rollback("ROLLBACK;")]
    fn concurrently_after_a_begin_block_under_one_statement_at_a_time_no_finding(
        #[case] end: &str,
    ) {
        let change = format!(
            "BEGIN;
             ALTER TABLE orders ADD COLUMN note text;
             {end}
             CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);"
        );

        let findings = findings_for_change(&change, false);
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn concurrently_in_a_second_begin_block_under_one_statement_at_a_time_fires() {
        let change = "BEGIN;
                      ALTER TABLE orders ADD COLUMN note text;
                      COMMIT;
                      BEGIN;
                      CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);
                      COMMIT;";

        let findings = findings_for_change(change, false);
        assert_eq!(finding_lines(&findings), [5], "{findings:?}");
    }

    #[test]
    fn concurrently_statements_outside_a_begin_block_under_one_statement_at_a_time_no_finding() {
        let change = "ALTER TABLE orders ADD COLUMN note text;
                      CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);
                      DROP INDEX CONCURRENTLY orders_status_idx;
                      REINDEX TABLE CONCURRENTLY orders;";

        let findings = findings_for_change(change, false);
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn only_the_concurrently_statement_inside_the_begin_block_fires() {
        let change = "CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);
                      BEGIN;
                      CREATE INDEX CONCURRENTLY orders_note_idx ON orders (status, code);
                      COMMIT;
                      DROP INDEX CONCURRENTLY orders_status_idx;";

        let findings = findings_for_change(change, false);
        assert_eq!(finding_lines(&findings), [3], "{findings:?}");
    }

    #[test]
    fn every_concurrently_statement_in_a_tool_transaction_fires() {
        let change = "CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);
                      DROP INDEX CONCURRENTLY orders_status_idx;
                      ALTER TABLE orders ADD COLUMN note text;
                      REINDEX TABLE CONCURRENTLY orders;";

        let findings = findings_for_change(change, true);
        assert_eq!(finding_lines(&findings), [1, 2, 4], "{findings:?}");
    }

    #[rstest]
    #[case::tool_transaction(true, "DROP INDEX CONCURRENTLY orders_code_key;", 1)]
    #[case::begin_block(false, "BEGIN;\nDROP INDEX CONCURRENTLY orders_code_key;\nCOMMIT;", 2)]
    fn drop_index_concurrently_of_a_constraint_index_in_a_transaction_fires(
        #[case] in_tool_transaction: bool,
        #[case] change: &str,
        #[case] expected_line: usize,
    ) {
        let findings = findings_for_change(change, in_tool_transaction);
        assert_eq!(finding_lines(&findings), [expected_line], "{findings:?}");
    }

    fn findings_for_change_sent_as_one_query(change: &str) -> Vec<Finding> {
        let before = catalog_from_sql(ORDERS);
        let after = catalog_from_sql(&format!("{ORDERS}\n{change}"));
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", mode: TransactionMode::OneQueryPerFile);
        RuleId::Pgm003.check(&normalized(parse_sql(change)), &ctx)
    }

    #[rstest]
    #[case::create_index("CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);")]
    #[case::drop_index("DROP INDEX CONCURRENTLY orders_status_idx;")]
    #[case::reindex("-- rebuilds every index\nREINDEX TABLE CONCURRENTLY orders;")]
    fn concurrently_statement_alone_in_one_query_no_finding(#[case] change: &str) {
        let findings = findings_for_change_sent_as_one_query(change);
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[test]
    fn detach_partition_finalize_in_a_file_of_several_statements_sent_as_one_query_is_not_reported()
    {
        let findings = findings_for_change_sent_as_one_query(
            "SET lock_timeout = '5s';
             ALTER TABLE orders DETACH PARTITION orders_2024 FINALIZE;",
        );
        assert!(findings.is_empty(), "{findings:?}");
    }

    #[rstest]
    #[case::after_a_set(
        "SET lock_timeout = '5s';
         CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);",
        &[2]
    )]
    #[case::in_a_begin_block(
        "BEGIN;
         CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);
         COMMIT;",
        &[2]
    )]
    #[case::alone_after_a_commit(
        "ALTER TABLE orders ADD COLUMN note text;
         COMMIT;
         CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);",
        &[3]
    )]
    #[case::two_concurrently_statements(
        "CREATE INDEX CONCURRENTLY orders_code_idx ON orders (code);
         DROP INDEX CONCURRENTLY orders_status_idx;",
        &[1, 2]
    )]
    fn every_concurrently_statement_in_one_query_of_several_statements_fires(
        #[case] change: &str,
        #[case] expected_lines: &[usize],
    ) {
        let findings = findings_for_change_sent_as_one_query(change);

        assert_eq!(finding_lines(&findings), expected_lines, "{findings:?}");
        for finding in &findings {
            assert_eq!(
                finding.message,
                "CONCURRENTLY cannot run inside a transaction block. This file is linted as \
                 sent to PostgreSQL in one query, as golang-migrate sends it by default \
                 (transaction_mode = \"one_query_per_file\", the default), and PostgreSQL \
                 runs every statement of a query of several statements in a transaction \
                 block. Move this statement to a file of its own that holds nothing else. \
                 If the migration tool sends one statement at a time (golang-migrate with \
                 x-multi-statement=true), say so under [migrations] in the config: \
                 transaction_mode = \"one_statement_at_a_time\". If it runs each file in a \
                 transaction: transaction_mode = \"one_transaction_per_file\"."
            );
        }
    }

    #[test]
    fn test_concurrent_in_transaction_fires() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", txn: true);

        let stmts = vec![located(IrNode::CreateIndex(
            CreateIndex::test(
                Some("idx_foo".to_string()),
                QualifiedName::unqualified("bar"),
            )
            .with_columns(vec![IndexColumn::Column("col".to_string())])
            .with_concurrent(true),
        ))];

        let findings = RuleId::Pgm003.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_concurrent_no_transaction_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", txn: false);

        let stmts = vec![located(IrNode::CreateIndex(
            CreateIndex::test(
                Some("idx_foo".to_string()),
                QualifiedName::unqualified("bar"),
            )
            .with_columns(vec![IndexColumn::Column("col".to_string())])
            .with_concurrent(true),
        ))];

        let findings = RuleId::Pgm003.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_no_concurrent_in_transaction_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", txn: true);

        let stmts = vec![located(IrNode::CreateIndex(
            CreateIndex::test(
                Some("idx_foo".to_string()),
                QualifiedName::unqualified("bar"),
            )
            .with_columns(vec![IndexColumn::Column("col".to_string())]),
        ))];

        let findings = RuleId::Pgm003.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_drop_index_concurrent_in_transaction_fires() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", txn: true);

        let stmts = vec![located(IrNode::DropIndex(
            DropIndex::test(QualifiedName::unqualified("idx_foo"))
                .with_concurrent(true)
                .with_if_exists(false),
        ))];

        let findings = RuleId::Pgm003.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_detach_partition_concurrent_in_transaction_fires() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", txn: true);

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("measurements"),
            actions: vec![AlterTableAction::DetachPartition {
                child: QualifiedName::unqualified("measurements_2023"),
                mode: DetachPartitionMode::Concurrently,
            }],
        }))];

        let findings = RuleId::Pgm003.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_detach_partition_no_concurrent_in_transaction_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", txn: true);

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("measurements"),
            actions: vec![AlterTableAction::DetachPartition {
                child: QualifiedName::unqualified("measurements_2023"),
                mode: DetachPartitionMode::Plain,
            }],
        }))];

        let findings = RuleId::Pgm003.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_reindex_concurrent_in_transaction_fires() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", txn: true);

        let stmts = vec![located(IrNode::Reindex(
            Reindex::test_table(QualifiedName::unqualified("orders")).with_concurrent(),
        ))];

        let findings = RuleId::Pgm003.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_reindex_no_concurrent_in_transaction_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", txn: true);

        let stmts = vec![located(IrNode::Reindex(Reindex::test_table(
            QualifiedName::unqualified("orders"),
        )))];

        let findings = RuleId::Pgm003.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }
}
