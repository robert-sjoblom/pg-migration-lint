use proptest::prelude::*;
use rstest::rstest;

use super::*;
use crate::neutralise::markdown::Run::{Code as CodeRun, Text};

const COMMIT: Code = code!("COMMIT");
const NO_TRANSACTION: Code = code!("-- +goose NO TRANSACTION");

fn runs(message: &Message) -> Vec<Run<'_>> {
    message.runs().collect()
}

#[rstest]
#[case::no_backtick(
    finding_message!("Table '{table}' has no primary key.", table = "orders"),
    &[Text("Table 'orders' has no primary key.")]
)]
#[case::code_written_in_the_template(
    finding_message!("`DROP TABLE` '{table}' `CASCADE` removes it.", table = "orders"),
    &[CodeRun("DROP TABLE"), Text(" 'orders' "), CodeRun("CASCADE"), Text(" removes it.")]
)]
#[case::code_argument(
    finding_message!("Take the `{keyword}` out.", keyword = COMMIT),
    &[Text("Take the "), CodeRun("COMMIT"), Text(" out.")]
)]
#[case::code_argument_beside_template_code(
    finding_message!("Add `{annotation};` here.", annotation = NO_TRANSACTION),
    &[Text("Add "), CodeRun("-- +goose NO TRANSACTION;"), Text(" here.")]
)]
#[case::code_argument_twice(
    finding_message!("`{word}` on line {line}: take `{word}` out.", word = COMMIT, line = 2),
    &[CodeRun("COMMIT"), Text(" on line 2: take "), CodeRun("COMMIT"), Text(" out.")]
)]
#[case::braces_in_code_and_in_text(
    finding_message!("Prefer `GENERATED {{ ALWAYS }}` over {{serial}}."),
    &[Text("Prefer "), CodeRun("GENERATED { ALWAYS }"), Text(" over {serial}.")]
)]
#[case::doubled_backtick_in_text_and_in_code(
    finding_message!("A `` in text, `a``b` in code."),
    &[Text("A ` in text, "), CodeRun("a`b"), Text(" in code.")]
)]
#[case::whole_template_is_code(finding_message!("`COMMIT`"), &[CodeRun("COMMIT")])]
#[case::name_with_backticks_stays_text(
    finding_message!("`DROP TABLE` '{table}'", table = "`CASCADE` {x} ``"),
    &[CodeRun("DROP TABLE"), Text(" '`CASCADE` {x} ``'")]
)]
#[case::name_equal_to_code_of_the_template_stays_text(
    finding_message!("`CASCADE` drops '{table}'", table = "CASCADE"),
    &[CodeRun("CASCADE"), Text(" drops 'CASCADE'")]
)]
#[case::empty_name_between_code(
    finding_message!("`DROP TABLE`{table}`CASCADE`", table = ""),
    &[CodeRun("DROP TABLECASCADE")]
)]
#[case::empty_template(finding_message!(""), &[])]
fn a_template_gives_its_backticked_parts_as_code(
    #[case] message: Message,
    #[case] expected: &[Run<'_>],
) {
    assert_eq!(runs(&message), expected);
}

#[test]
fn a_message_in_a_placeholder_keeps_its_code() {
    let dropped = finding_message!("`DROP TABLE` '{table}' removes it.", table = "a`b");

    let with_more = finding_message!(
        "{dropped} Known from: {tables}. `{keyword}`",
        dropped,
        tables = "x",
        keyword = COMMIT
    );

    assert_eq!(
        runs(&with_more),
        [
            CodeRun("DROP TABLE"),
            Text(" 'a`b' removes it. Known from: x. "),
            CodeRun("COMMIT"),
        ]
    );
    assert_eq!(
        with_more,
        "DROP TABLE 'a`b' removes it. Known from: x. COMMIT"
    );
}

#[test]
fn code_that_ends_one_message_and_code_that_follows_it_are_one_run() {
    let first = finding_message!("Use `NOT`");

    let both = finding_message!("{first}` VALID`", first);

    assert_eq!(runs(&both), [Text("Use "), CodeRun("NOT VALID")]);
}

#[test]
fn a_plain_message_for_tests_has_no_code() {
    let message = plain_message_for_tests("`DROP TABLE` 'orders'");

    assert_eq!(runs(&message), [Text("`DROP TABLE` 'orders'")]);
}

#[test]
fn a_message_equals_a_string_of_its_text() {
    let message = finding_message!("`DROP TABLE` '{table}'", table = "orders");

    assert_eq!(message.as_str(), "DROP TABLE 'orders'");
    assert_eq!(message, "DROP TABLE 'orders'");
    assert_eq!(message, *"DROP TABLE 'orders'");
    assert_eq!(message, "DROP TABLE 'orders'".to_string());
}

#[test]
fn a_message_differs_from_a_string_of_another_text() {
    let message = finding_message!("`DROP TABLE` '{table}'", table = "orders");

    assert_ne!(message, "DROP TABLE 'users'");
    assert_ne!(message, *"DROP TABLE 'users'");
    assert_ne!(message, "DROP TABLE 'users'".to_string());
}

#[test]
fn a_message_with_code_differs_from_one_of_the_same_text_without() {
    let message = finding_message!("`DROP TABLE` '{table}'", table = "orders");

    assert_ne!(message, plain_message_for_tests("DROP TABLE 'orders'"));
}

#[test]
fn an_argument_may_name_a_constant_called_as_anything_inside_the_macro() {
    const TEMPLATE: &str = "orders";

    let message = finding_message!("Table '{table}'", table = TEMPLATE);

    assert_eq!(message, "Table 'orders'");
}

#[test]
fn a_message_serialises_as_its_text() {
    let message = finding_message!("`DROP TABLE` '{table}'", table = "orders");

    assert_eq!(
        serde_json::to_value(&message).expect("json"),
        serde_json::json!("DROP TABLE 'orders'")
    );
}

macro_rules! assert_fills_as_format_does {
    ($template:literal $(, $name:ident = $value:expr)* $(,)?) => {{
        let formatted = format!($template $(, $name = $value)*);
        let message = finding_message!($template $(, $name = $value)*);
        assert_eq!(message.as_str(), formatted);
        let expected_runs: Vec<Run<'_>> =
            if formatted.is_empty() { vec![] } else { vec![Text(&formatted)] };
        assert_eq!(runs(&message), expected_runs);
    }};
}

#[test]
fn a_template_without_backticks_fills_as_format_does() {
    assert_fills_as_format_does!("");
    assert_fills_as_format_does!("No placeholder at all.");
    assert_fills_as_format_does!("Table '{table}' has no primary key.", table = "orders");
    assert_fills_as_format_does!(
        "Prefer GENERATED {{ ALWAYS | BY DEFAULT }} AS IDENTITY on '{table}'. {{}} {{{table}}}",
        table = "orders"
    );
    assert_fills_as_format_does!(
        "('{column}': {old} \u{2192} {new}) r\u{e4}ksm\u{f6}rg\u{e5}s \u{6ce8}\u{6587} \u{2014}",
        column = "n\u{e4}me",
        old = "int4",
        new = &crate::Severity::Critical
    );
    assert_fills_as_format_does!(
        "REINDEX {kind} '{target}' blocks. Use REINDEX {kind} CONCURRENTLY '{target}'.",
        kind = "TABLE",
        target = String::from("orders")
    );
    assert_fills_as_format_does!(
        "{count} parents on line {line}{nothing}{count}",
        count = 5usize,
        line = 12u32,
        nothing = ""
    );
    assert_fills_as_format_does!(
        "A line that continues \
         on the next, with runInTransaction=\"false\" and a\ttab in '{name}'.",
        name = "{braces} `backticks` {{doubled}} \\ \n"
    );
    assert_fills_as_format_does!("{only}", only = 'x');
}

#[rstest]
#[case::positional("Table '{}'", &[], TemplateError::PlaceholderIsNotAName)]
#[case::format_spec("{table:?}", &["table"], TemplateError::PlaceholderIsNotAName)]
#[case::padded_name("{ table }", &["table"], TemplateError::PlaceholderIsNotAName)]
#[case::numbered("{0}", &[], TemplateError::PlaceholderWithoutArgument)]
#[case::placeholder_not_closed("Table '{table", &["table"], TemplateError::PlaceholderNotClosed)]
#[case::lone_closing_brace("a } b", &[], TemplateError::LoneClosingBrace)]
#[case::backtick_not_closed("`DROP '{table}'", &["table"], TemplateError::BacktickNotClosed)]
#[case::backtick_not_closed_without_arguments("`DROP", &[], TemplateError::BacktickNotClosed)]
#[case::code_of_one_space("Add ` ` here", &[], TemplateError::BlankCode)]
#[case::code_of_a_tab("Add `\t` here", &[], TemplateError::BlankCode)]
#[case::code_of_a_line_break_and_a_space("Add `\n ` here", &[], TemplateError::BlankCode)]
#[case::code_of_spaces_before_other_code("`  ` `DROP`", &[], TemplateError::BlankCode)]
#[case::code_of_spaces_after_other_code("`DROP` '{t}' `  `", &["t"], TemplateError::BlankCode)]
#[case::placeholder_without_argument("{a} {b}", &["a"], TemplateError::PlaceholderWithoutArgument)]
#[case::argument_without_placeholder("{a}", &["a", "b"], TemplateError::ArgumentWithoutPlaceholder)]
#[case::argument_in_escaped_braces_only("{{a}}", &["a"], TemplateError::ArgumentWithoutPlaceholder)]
#[case::argument_inside_and_outside_backticks(
    "`{keyword}` and {keyword}",
    &["keyword"],
    TemplateError::ArgumentInsideAndOutsideBackticks
)]
#[case::argument_listed_twice("{table}", &["table", "table"], TemplateError::ArgumentListedTwice)]
fn a_template_that_does_not_fit_its_arguments_is_rejected(
    #[case] template: &str,
    #[case] arguments: &[&str],
    #[case] error: TemplateError,
) {
    assert_eq!(check(template, arguments), Err(error));
}

#[rstest]
#[case::no_placeholder("CONCURRENTLY cannot run inside a transaction.", &[])]
#[case::escaped_braces_and_backticks("`{{` `` }} `a``b`", &[])]
#[case::code_of_a_space_and_a_placeholder("` {keyword}`", &["keyword"])]
#[case::code_of_a_backtick_between_spaces("` `` `", &[])]
#[case::spaces_between_code("`DROP`   `CASCADE`", &[])]
#[case::placeholder_twice_outside_backticks("{tool} and {tool}", &["tool"])]
#[case::placeholder_twice_inside_backticks("`{keyword}` and `{keyword}`", &["keyword"])]
#[case::arguments_in_another_order("{b} `{a}`", &["a", "b"])]
#[case::name_that_starts_like_another("{table} {table_name}", &["table_name", "table"])]
fn a_template_that_fits_its_arguments_is_accepted(
    #[case] template: &str,
    #[case] arguments: &[&str],
) {
    assert_eq!(check(template, arguments), Ok(()));
}

#[test]
fn a_rejected_template_is_a_problem_that_says_what_is_wrong_with_it() {
    assert_eq!(
        Template::problem_with("{table}", &[]),
        Some("a placeholder in the template has no argument")
    );
}

#[test]
fn a_template_that_matches_its_arguments_is_no_problem() {
    assert_eq!(
        Template::problem_with("`DROP TABLE` '{table}'", &["table"]),
        None
    );
}

#[test]
fn the_placeholder_of_an_argument_is_in_code_only_inside_backticks() {
    const TEMPLATE: Template = Template("`{keyword}` '{table}' `x` {tool}");

    assert!(TEMPLATE.places_in_code("keyword"));
    assert!(!TEMPLATE.places_in_code("table"));
    assert!(!TEMPLATE.places_in_code("tool"));
    assert!(!TEMPLATE.places_in_code("x"));
}

#[test]
fn a_template_filled_without_its_macro_shows_code_only_where_it_or_the_argument_is_code() {
    const TEMPLATE: Template = Template("`{keyword}` {table} `{name}`");

    let message = TEMPLATE.filled(&[
        ("keyword", Argument::Code(COMMIT)),
        ("name", Argument::Text("orders".to_string())),
    ]);

    assert_eq!(runs(&message), [CodeRun("COMMIT"), Text(" {table} orders")]);
}

#[rstest]
#[case::empty("")]
#[case::spaces("  ")]
#[case::a_tab("\t")]
#[case::a_line_break("\n")]
#[case::every_ascii_whitespace(" \t\n\r\x0C")]
fn code_that_is_not_shown_is_a_problem(#[case] blank: &str) {
    assert_eq!(
        Code::problem_with(blank),
        Some("code is empty or only whitespace")
    );
}

#[rstest]
#[case::a_keyword("COMMIT")]
#[case::spaces_around_a_keyword(" COMMIT ")]
fn code_that_is_shown_is_no_problem(#[case] shown: &str) {
    assert_eq!(Code::problem_with(shown), None);
}

proptest! {
    #[test]
    fn the_code_of_a_message_does_not_depend_on_its_names(
        table in "[`\\\\a *_{}'\\[\\]()<&@#:\n\u{e4}]{0,12}",
        column in "[`\\\\a *_{}'\\[\\]()<&@#:\n\u{e4}]{0,12}",
    ) {
        let message = finding_message!(
            "`ALTER TABLE` '{table}' `ADD COLUMN` '{column}' ``{table}`` `{keyword}`{column}",
            table = table.as_str(),
            column = column.as_str(),
            keyword = COMMIT
        );

        let code: Vec<&str> = message
            .runs()
            .filter_map(|run| match run {
                CodeRun(code) => Some(code),
                Text(_) => None,
            })
            .collect();
        prop_assert_eq!(code, ["ALTER TABLE", "ADD COLUMN", "COMMIT"]);
        prop_assert_eq!(
            message.as_str(),
            format!("ALTER TABLE '{table}' ADD COLUMN '{column}' `{table}` COMMIT{column}")
        );
        let all_runs: String = message
            .runs()
            .map(|run| match run {
                CodeRun(piece) | Text(piece) => piece,
            })
            .collect();
        prop_assert_eq!(all_runs, message.as_str());
    }
}
