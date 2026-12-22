#![doc = include_str!("docs/pgm902.md")]

use crate::message::{Message, finding_message};
use crate::parser::ir::{IrNode, Located, ParseFailure, ParseFailureExtent};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "Statement fails to parse";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm902.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Critical;

fn where_the_causes_are_listed() -> Message {
    finding_message!("The parser is that of PostgreSQL 18; --explain PGM902 lists the causes.")
}

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    statements
        .iter()
        .filter_map(|stmt| match &stmt.node {
            IrNode::Unparseable {
                raw_sql,
                parse_error: Some(failure),
            } => Some(rule.make_finding(message(raw_sql, failure), ctx.file, &stmt.span)),
            _ => None,
        })
        .collect()
}

fn message(raw_sql: &str, failure: &ParseFailure) -> Message {
    let error = &failure.error;
    match (failure.extent, first_placeholder(raw_sql)) {
        (ParseFailureExtent::UnsplitSource, _) => finding_message!(
            "This migration cannot be split into statements: {error}. None of its statements \
             is linted, and the migrations after it are linted as if it changed nothing. \
             {where_the_causes_are_listed}",
            error,
            where_the_causes_are_listed = where_the_causes_are_listed()
        ),
        (ParseFailureExtent::FileRejectedByItsTool, _) => finding_message!(
            "{error}. None of its statements is linted, and the migrations after it are \
             linted as if it changed nothing.",
            error
        ),
        (ParseFailureExtent::Statement, Some(placeholder)) => finding_message!(
            "Statement holds the unresolved placeholder '{placeholder}' and fails to parse: \
             {error}. The linter reads the text before the placeholder is replaced, so it \
             cannot lint the statement, and the statements and migrations after it are linted \
             as if it changed nothing. Define the value where the linter can see it (for \
             Liquibase, a <property> tag in the changelog), or suppress PGM902 on this \
             statement.",
            placeholder,
            error
        ),
        (ParseFailureExtent::Statement, None) => finding_message!(
            "Statement fails to parse: {error}. It is not linted, and the statements and \
             migrations after it are linted as if it changed nothing. \
             {where_the_causes_are_listed}",
            error,
            where_the_causes_are_listed = where_the_causes_are_listed()
        ),
    }
}

/// The first `${name}` or `{{ name }}` placeholder written in `raw_sql`,
/// delimiters included: text that something replaces before the SQL runs.
fn first_placeholder(raw_sql: &str) -> Option<&str> {
    [("${", "}"), ("{{", "}}")]
        .into_iter()
        .filter_map(|(opening, closing)| {
            let start = raw_sql.find(opening)?;
            let rest = &raw_sql[start..];
            let end = rest.find(closing)? + closing.len();
            let placeholder = &rest[..end];
            (!placeholder.contains('\n')).then_some((start, placeholder))
        })
        .min_by_key(|(start, _)| *start)
        .map(|(_, placeholder)| placeholder)
}

#[cfg(test)]
mod tests {
    use crate::catalog::Catalog;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::test_helpers::{lint_ctx, normalized};
    use crate::rules::{Finding, Rule, RuleId};

    fn findings_for(change: &str) -> Vec<Finding> {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");
        RuleId::Pgm902.check(&normalized(parse_sql(change)), &ctx)
    }

    fn lines_reported(change: &str) -> Vec<(usize, usize)> {
        findings_for(change)
            .iter()
            .map(|finding| (finding.start_line, finding.end_line))
            .collect()
    }

    #[test]
    fn a_statement_that_fails_to_parse_is_reported_with_the_parser_error() {
        insta::assert_yaml_snapshot!(findings_for(
            "CREATE TABLE notes (id bigint PRIMARY KEY);\nALTER TABLE notes\n    ADD COLUM body text;\nDROP TABLE notes;"
        ));
    }

    #[test]
    fn each_statement_that_fails_to_parse_is_reported_at_its_own_lines() {
        assert_eq!(
            lines_reported("DROP INDEX;\nDROP TABLE t;\n\nCREATE INDEX ON;\n"),
            [(1, 1), (4, 4)]
        );
    }

    #[test]
    fn a_file_that_cannot_be_split_into_statements_is_reported_once_over_all_its_lines() {
        insta::assert_yaml_snapshot!(findings_for(
            "CREATE TABLE notes (id bigint PRIMARY KEY);\nCOMMENT ON TABLE notes IS 'unterminated;\nDROP TABLE notes;\n"
        ));
    }

    #[test]
    fn a_file_its_tool_rejects_is_reported_with_the_tools_reason_and_no_word_of_a_parser() {
        use crate::parser::ir::{IrNode, Located, ParseFailure, SourceSpan};
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");
        let rejected = Located {
            node: IrNode::Unparseable {
                raw_sql: "SELECT 1;".to_string(),
                parse_error: Some(ParseFailure::of_a_file_its_tool_rejects(
                    "goose fails on this file: no '-- +goose Up' line".to_string(),
                )),
            },
            span: SourceSpan::at(1, 1),
        };

        let findings = RuleId::Pgm902.check(&[rejected], &ctx);

        assert_eq!(
            findings
                .iter()
                .map(|finding| finding.message.as_str())
                .collect::<Vec<_>>(),
            [
                "goose fails on this file: no '-- +goose Up' line. None of its statements is \
                 linted, and the migrations after it are linted as if it changed nothing."
            ]
        );
    }

    fn messages_for(change: &str) -> Vec<String> {
        findings_for(change)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect()
    }

    #[test]
    fn a_statement_with_an_unresolved_liquibase_property_names_it_and_says_how_to_resolve_it() {
        insta::assert_yaml_snapshot!(findings_for(
            "DELETE FROM members WHERE branch_id = ${closedBranchId} AND region = ${region};\nDELETE FROM branches;"
        ));
    }

    #[rstest::rstest]
    #[case::dollar_brace("GRANT SELECT ON notes TO ${APP_ROLE};", "'${APP_ROLE}'")]
    #[case::template_braces("GRANT SELECT ON notes TO {{ app_role }};", "'{{ app_role }}'")]
    #[case::template_before_dollar_brace(
        "GRANT SELECT ON {{ table }} TO ${APP_ROLE};",
        "'{{ table }}'"
    )]
    fn the_first_placeholder_of_a_failed_statement_is_named(
        #[case] change: &str,
        #[case] placeholder: &str,
    ) {
        let messages = messages_for(change);

        let [message] = messages.as_slice() else {
            panic!("{messages:?}");
        };
        assert!(
            message.starts_with(&format!(
                "Statement holds the unresolved placeholder {placeholder} and fails to parse: "
            )),
            "{message}"
        );
    }

    #[rstest::rstest]
    #[case::no_placeholder("ALTER TABLE notes ADD COLUM body text;")]
    #[case::never_closed("GRANT SELECT ON notes TO ${APP_ROLE;")]
    #[case::closed_on_a_later_line("SELEC ${a\n};")]
    #[case::in_another_statement("SELEC 1;\nCOMMENT ON TABLE notes IS '${later}';")]
    fn a_failed_statement_without_a_placeholder_gets_the_plain_message(#[case] change: &str) {
        let messages = messages_for(change);

        assert!(
            matches!(messages.as_slice(), [message] if message.starts_with("Statement fails to parse: ")),
            "{messages:?}"
        );
    }

    #[test]
    fn a_placeholder_in_a_statement_that_parses_is_not_reported() {
        assert_eq!(
            lines_reported("COMMENT ON TABLE notes IS 'for ${team}';"),
            []
        );
    }

    #[test]
    fn a_file_that_cannot_be_split_says_so_even_when_it_holds_a_placeholder() {
        let messages = messages_for(
            "GRANT SELECT ON notes TO ${APP_ROLE};\nCOMMENT ON TABLE notes IS 'oops;\n",
        );

        assert!(
            matches!(messages.as_slice(), [message] if message.starts_with("This migration cannot be split into statements: unterminated quoted string")),
            "{messages:?}"
        );
    }

    #[test]
    fn a_file_whose_statements_all_parse_is_not_reported() {
        assert_eq!(
            lines_reported("CREATE TABLE notes (id bigint PRIMARY KEY);\nDROP TABLE notes;"),
            []
        );
    }

    #[test]
    fn a_do_block_parses_and_is_not_reported() {
        assert_eq!(
            lines_reported("DO $$ BEGIN EXECUTE 'DROP TABLE notes'; END $$;"),
            []
        );
    }
}
