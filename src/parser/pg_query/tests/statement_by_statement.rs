use super::*;
use crate::parser::ir::ParseFailureExtent;

type Outline = (&'static str, usize, usize, Option<String>);

fn outline(source: &str) -> Vec<Outline> {
    parse_sql(source)
        .into_iter()
        .map(|statement| {
            let (kind, parse_error) = match statement.node {
                IrNode::CreateTable(_) => ("CreateTable", None),
                IrNode::AlterTable(_) => ("AlterTable", None),
                IrNode::CreateIndex(_) => ("CreateIndex", None),
                IrNode::DropIndex(_) => ("DropIndex", None),
                IrNode::DropTable(_) => ("DropTable", None),
                IrNode::TransactionControl(_) => ("TransactionControl", None),
                IrNode::Ignored { .. } => ("Ignored", None),
                IrNode::Unparseable {
                    parse_error: Some(failure),
                    ..
                } => (
                    match failure.extent {
                        ParseFailureExtent::Statement => "Unparseable",
                        ParseFailureExtent::UnsplitSource => "UnsplitSource",
                        ParseFailureExtent::FileRejectedByItsTool => "FileRejectedByItsTool",
                    },
                    Some(failure.error),
                ),
                IrNode::Unparseable {
                    parse_error: None, ..
                } => ("Opaque", None),
                _ => ("other", None),
            };
            (
                kind,
                statement.span.start_line,
                statement.span.end_line,
                parse_error,
            )
        })
        .collect()
}

fn parsed(kind: &'static str, start_line: usize, end_line: usize) -> Outline {
    (kind, start_line, end_line, None)
}

fn failed(start_line: usize, end_line: usize, parse_error: &str) -> Outline {
    (
        "Unparseable",
        start_line,
        end_line,
        Some(parse_error.to_string()),
    )
}

fn unsplit(start_line: usize, end_line: usize, scan_error: &str) -> Outline {
    (
        "UnsplitSource",
        start_line,
        end_line,
        Some(scan_error.to_string()),
    )
}

fn raw_sql_of_failed_statements(source: &str) -> Vec<String> {
    parse_sql(source)
        .into_iter()
        .filter_map(|statement| match statement.node {
            IrNode::Unparseable {
                raw_sql,
                parse_error: Some(_),
            } => Some(raw_sql),
            _ => None,
        })
        .collect()
}

#[test]
fn a_statement_that_fails_first_in_the_file_leaves_the_later_ones_parsed() {
    assert_eq!(
        outline("DROP INDEX;\nDROP TABLE t;\nCREATE INDEX t_a2 ON t (a);\n"),
        [
            failed(1, 1, "syntax error at end of input"),
            parsed("DropTable", 2, 2),
            parsed("CreateIndex", 3, 3),
        ]
    );
}

#[test]
fn a_statement_that_fails_in_the_middle_is_reported_at_its_first_keyword() {
    let source = "CREATE TABLE a (id int);
-- adds b; see the ticket
/* and c */
ALTER TABLE a
    ADD COLUM b int;

DROP TABLE a;";

    assert_eq!(
        outline(source),
        [
            parsed("CreateTable", 1, 1),
            failed(4, 5, "syntax error at or near \"int\""),
            parsed("DropTable", 7, 7),
        ]
    );
    assert_eq!(
        raw_sql_of_failed_statements(source),
        ["ALTER TABLE a\n    ADD COLUM b int"]
    );
}

#[test]
fn every_statement_that_fails_is_its_own_node() {
    assert_eq!(
        outline("SELEC 1;\nCREATE TABLE a (id int);\nSELEC 2;\nSELEC 3"),
        [
            failed(1, 1, "syntax error at or near \"SELEC\""),
            parsed("CreateTable", 2, 2),
            failed(3, 3, "syntax error at or near \"SELEC\""),
            failed(4, 4, "syntax error at or near \"SELEC\""),
        ]
    );
}

#[test]
fn a_last_statement_cut_short_fails_and_the_ones_before_it_parse() {
    assert_eq!(
        outline("CREATE TABLE a (id int);\nCREATE TABLE b (id int"),
        [
            parsed("CreateTable", 1, 1),
            failed(2, 2, "syntax error at end of input"),
        ]
    );
}

#[test]
fn a_missing_closing_parenthesis_loses_only_its_own_statement() {
    assert_eq!(
        outline("CREATE TABLE b (id int;\nCREATE TABLE c (id int);"),
        [
            failed(1, 1, "syntax error at end of input"),
            parsed("CreateTable", 2, 2),
        ]
    );
}

#[test]
fn semicolons_in_strings_comments_and_dollar_quotes_do_not_end_a_statement() {
    let source = "SELEC 1;
CREATE FUNCTION f() RETURNS int AS $$ BEGIN; RETURN 1; END; $$ LANGUAGE plpgsql;
COMMENT ON TABLE a IS 'one; two'; -- three; four
/* five; six */ DROP TABLE a;
DO $do$ BEGIN PERFORM 1; END $do$;";

    assert_eq!(
        outline(source),
        [
            failed(1, 1, "syntax error at or near \"SELEC\""),
            parsed("Ignored", 2, 2),
            parsed("Ignored", 3, 3),
            parsed("DropTable", 4, 4),
            parsed("Opaque", 5, 5),
        ]
    );
}

#[test]
fn empty_statements_between_semicolons_are_no_statements() {
    assert_eq!(
        outline(";;SELEC 1;;\n;\nDROP TABLE a;;\n-- done;\n"),
        [
            failed(1, 1, "syntax error at or near \"SELEC\""),
            parsed("DropTable", 3, 3),
        ]
    );
}

#[test]
fn a_rule_action_list_with_semicolons_stays_one_statement() {
    assert_eq!(
        outline(
            "SELEC 1;\nCREATE RULE r AS ON INSERT TO t DO (\n  SELECT 1;\n  SELECT 2\n);\nDROP TABLE a;"
        ),
        [
            failed(1, 1, "syntax error at or near \"SELEC\""),
            parsed("Ignored", 2, 5),
            parsed("DropTable", 6, 6),
        ]
    );
}

#[test]
fn a_begin_atomic_function_body_stays_one_statement() {
    assert_eq!(
        outline(
            "SELEC 1;\nCREATE FUNCTION f() RETURNS int LANGUAGE sql\nBEGIN ATOMIC\n  SELECT 1;\n  SELECT 2;\nEND;\nDROP TABLE a;"
        ),
        [
            failed(1, 1, "syntax error at or near \"SELEC\""),
            parsed("Ignored", 2, 6),
            parsed("DropTable", 7, 7),
        ]
    );
}

#[test]
fn a_psql_meta_command_fails_together_with_the_statement_that_follows_it() {
    let source = "\\set ON_ERROR_STOP on\nCREATE TABLE a (id int);\nDROP TABLE a;\n";

    assert_eq!(
        outline(source),
        [
            failed(1, 2, "syntax error at or near \"\\\""),
            parsed("DropTable", 3, 3),
        ]
    );
}

#[rstest]
#[case::string(
    "CREATE TABLE a (id int);\nCOMMENT ON TABLE a IS 'oops;\nDROP TABLE a;\n",
    "unterminated quoted string at or near \"'oops; DROP TABLE a; \""
)]
#[case::block_comment(
    "CREATE TABLE a (id int);\n/* oops;\nDROP TABLE a;\n",
    "unterminated /* comment at or near \"/* oops; DROP TABLE a; \""
)]
#[case::dollar_quote(
    "CREATE TABLE a (id int);\nDO $$ BEGIN;\nDROP TABLE a;\n",
    "unterminated dollar-quoted string at or near \"$$ BEGIN; DROP TABLE a; \""
)]
fn a_source_the_scanner_rejects_is_one_failed_statement_over_all_its_lines(
    #[case] source: &str,
    #[case] parse_error: &str,
) {
    assert_eq!(outline(source), [unsplit(1, 3, parse_error)]);
    assert_eq!(raw_sql_of_failed_statements(source), [source]);
}

#[test]
fn a_source_the_scanner_rejects_reports_the_scanner_error_not_the_first_syntax_error() {
    assert_eq!(
        outline("SELEC 1;\nCREATE INDEX i ON t (a);\nCOMMENT ON TABLE t IS 'oops;\n"),
        [unsplit(
            1,
            3,
            "unterminated quoted string at or near \"'oops; \""
        )]
    );
}

#[test]
fn copy_from_stdin_data_holding_a_quote_makes_the_source_unsplittable() {
    assert_eq!(
        outline("COPY a (id, b) FROM stdin;\n1\tfoo\n2\tit's\n\\.\nDROP TABLE a;\n"),
        [unsplit(
            1,
            5,
            "unterminated quoted string at or near \"'s \\. DROP TABLE a; \""
        )]
    );
}

#[rstest]
#[case::line_comment("-- pgm-lint:suppress PGM902\nCOMMENT ON TABLE a IS 'oops;\n", 2)]
#[case::blank_lines_and_comments(
    "\n-- one\n\n/* two\n   three */\n  -- four\nCOMMENT ON TABLE a IS 'oops;\n",
    7
)]
#[case::block_comment_on_the_statement_line("/* one */ COMMENT ON TABLE a IS 'oops;\n", 1)]
#[case::unterminated_block_comment("-- one\n/* two\nCOMMENT ON TABLE a IS 'oops';\n", 2)]
#[case::only_comments_and_a_nul_byte("-- one\n\0", 2)]
fn an_unsplittable_source_starts_at_its_first_line_that_is_not_blank_or_a_comment(
    #[case] source: &str,
    #[case] start_line: usize,
) {
    let statements = outline(source);

    let [("UnsplitSource", reported_start, _, _)] = statements.as_slice() else {
        panic!("{statements:?}");
    };
    assert_eq!(*reported_start, start_line);
}

#[test]
fn a_construct_never_closed_is_reported_once_and_the_statements_after_it_are_parsed() {
    let pieces_after = MAX_PIECES_OF_ONE_STATEMENT + 50;
    let source = format!(
        "CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1;\n{}DROP TABLE a;\n",
        "SELECT 2;\n".repeat(pieces_after)
    );

    let statements = outline(&source);

    assert_eq!(statements.len(), pieces_after + 2);
    assert_eq!(statements[0], failed(1, 1, "syntax error at end of input"));
    assert!(
        statements[1..=pieces_after]
            .iter()
            .all(|statement| statement.0 == "Ignored"),
        "{statements:?}"
    );
    assert_eq!(
        statements[pieces_after + 1],
        parsed("DropTable", pieces_after + 2, pieces_after + 2)
    );
}

#[test]
fn a_statement_of_as_many_pieces_as_the_bound_allows_stays_one_statement() {
    let source = format!(
        "SELEC 1;\nCREATE RULE r AS ON INSERT TO t DO ({}SELECT 2);\nDROP TABLE a;",
        "SELECT 1; ".repeat(MAX_PIECES_OF_ONE_STATEMENT - 1)
    );

    assert_eq!(
        outline(&source),
        [
            failed(1, 1, "syntax error at or near \"SELEC\""),
            parsed("Ignored", 2, 2),
            parsed("DropTable", 3, 3),
        ]
    );
}

#[test]
fn crlf_line_endings_keep_the_lines_of_failed_and_parsed_statements() {
    assert_eq!(
        outline(
            "CREATE TABLE a (id int);\r\n-- typo\r\nALTER TABLE a\r\n  ADD COLUM b int;\r\n\r\nDROP TABLE a;\r\n"
        ),
        [
            parsed("CreateTable", 1, 1),
            failed(3, 4, "syntax error at or near \"int\""),
            parsed("DropTable", 6, 6),
        ]
    );
}

#[test]
fn a_source_with_a_nul_byte_is_one_failed_statement() {
    let statements = outline("CREATE TABLE a (id int);\0\nDROP TABLE a;");

    assert!(
        matches!(statements.as_slice(), [("UnsplitSource", 1, 2, Some(_))]),
        "{statements:?}"
    );
}

#[test]
fn a_long_parser_message_is_cut_to_one_short_line() {
    let source = format!("SELECT '{}", "x\n".repeat(500));

    let statements = outline(&source);

    let [("UnsplitSource", 1, 500, Some(parse_error))] = statements.as_slice() else {
        panic!("{statements:?}");
    };
    assert!(
        parse_error.starts_with("unterminated quoted string at or near \"'x x x "),
        "{parse_error}"
    );
    assert!(parse_error.ends_with(" x x..."), "{parse_error}");
    assert_eq!(parse_error.chars().count(), 162);
}

#[test]
fn multibyte_text_before_and_in_a_failed_statement_keeps_the_offsets_right() {
    let source = "COMMENT ON TABLE a IS 'åäö';\nSELEC 'ö';\nDROP TABLE \"tåg\";";

    assert_eq!(
        outline(source),
        [
            parsed("Ignored", 1, 1),
            failed(2, 2, "syntax error at or near \"SELEC\""),
            parsed("DropTable", 3, 3),
        ]
    );
    assert_eq!(raw_sql_of_failed_statements(source), ["SELEC 'ö'"]);
}

#[test]
fn drop_table_of_two_tables_after_a_failed_statement_is_two_nodes_with_one_span() {
    let statements = parse_sql("SELEC 1;\nDROP TABLE a, b;");

    let spans: Vec<(usize, usize)> = statements
        .iter()
        .map(|statement| (statement.span.start_offset, statement.span.end_offset))
        .collect();
    assert_eq!(spans, [(0, 7), (9, 24), (9, 24)]);
}

const SOURCES_THAT_PARSE: &[&str] = &[
    "CREATE TABLE a (id int);",
    "CREATE TABLE a (id int)",
    "-- first\n\nCREATE TABLE a (id int);\n-- between; statements\n  DROP TABLE a, b;  \n/* last */ COMMIT AND CHAIN -- no semicolon\n",
    "/* block */ CREATE TABLE a (id int) /* before the semicolon */ ;\n\n;;\nDROP TABLE a;;",
    "\n\n  BEGIN;\n  CREATE INDEX CONCURRENTLY i ON a (id);\nCOMMIT;\n",
    "CREATE RULE r AS ON INSERT TO t DO (SELECT 1; SELECT 2);\nDO $$ BEGIN PERFORM 1; END $$;",
    "CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; SELECT 2; END;\nSELECT 'å;';\nTRUNCATE a, b;",
    "-- only a comment\n",
    "",
];

#[test]
fn statement_by_statement_parsing_gives_what_parsing_the_whole_source_gives() {
    for source in SOURCES_THAT_PARSE {
        let whole = parse_sql(source);
        assert!(
            !whole.iter().any(|statement| matches!(
                statement.node,
                IrNode::Unparseable {
                    parse_error: Some(_),
                    ..
                }
            )),
            "{source}"
        );

        assert_eq!(
            format!("{:#?}", parse_statement_by_statement(source)),
            format!("{whole:#?}"),
            "{source}"
        );
    }
}

#[test]
fn statement_by_statement_parsing_of_every_fixture_file_gives_what_parsing_it_whole_gives() {
    fn sql_files_under(directory: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(directory).expect("readable fixture directory") {
            let path = entry.expect("readable directory entry").path();
            if path.is_dir() {
                sql_files_under(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "sql") {
                found.push(path);
            }
        }
    }
    let mut files = Vec::new();
    sql_files_under(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"),
        &mut files,
    );
    assert!(files.len() > 100, "found {} fixture files", files.len());

    let mut compared = 0;
    for file in files {
        let source = std::fs::read_to_string(&file).expect("readable fixture file");
        if pg_query::parse(&source, pg_query::ParserOptions::DEFAULT).is_err() {
            continue;
        }
        compared += 1;

        assert_eq!(
            format!("{:#?}", parse_statement_by_statement(&source)),
            format!("{:#?}", parse_sql(&source)),
            "{}",
            file.display()
        );
    }
    assert!(compared > 100, "compared {compared} fixture files");
}
