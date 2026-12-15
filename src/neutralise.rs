//! Makes text that comes from migrations harmless where it is written.
//!
//! Table, column, index and constraint names, file names, SQL, changeset
//! ids and what the Liquibase bridge prints are chosen by whoever wrote the
//! migrations, on a pull request by its author. Each place such text is
//! written to reads some of it as more than text: a terminal obeys control
//! characters, a GitHub Actions runner runs a line that is a workflow
//! command, GitHub renders Markdown. The functions here are applied where
//! the text is written, one per sink, and never to a finding before it is
//! deduplicated and grouped, so rules build their messages from the names
//! as they are.
//!
//! What is neutralised stays visible. A control character is written as the
//! escape sequence Rust's `char::escape_default` gives it (`\u{1b}`, `\n`,
//! `\t`), and so are the Unicode characters that reorder or break lines
//! and those that are not shown at all ([`is_written_as_its_escape`]). A character that would start a workflow
//! command is written the same way (`\u{3a}` for `:`, `\u{23}` for `#`).
//! Text without any of these comes out as it went in, non-ASCII letters
//! included. A backslash is not escaped, so a name that holds the six
//! characters `\u{1b}` reads like one that holds an escape character; both
//! are harmless.

/// Whether `character` is never written as it is: a control character (C0,
/// DEL and C1, so ESC, BEL, NUL, CR, LF, tab and backspace among them), the
/// line and paragraph separators U+2028 and U+2029, a character that
/// changes the direction text is shown in (the bidirectional marks,
/// embeddings, overrides and isolates), or a character that is not shown at
/// all, with which two names could look the same: the soft hyphen U+00AD,
/// the Mongolian vowel separator U+180E, the zero-width space U+200B, the
/// word joiner U+2060 and the byte order mark U+FEFF. The zero-width
/// joiner and non-joiner (U+200D, U+200C) are written as they are: emoji
/// and several scripts are spelled with them.
fn is_written_as_its_escape(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{2028}'
                | '\u{2029}'
                | '\u{061c}'
                | '\u{00ad}'
                | '\u{180e}'
                | '\u{200b}'
                | '\u{2060}'
                | '\u{feff}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
        )
}

/// `text` with each character of [`is_written_as_its_escape`] written as
/// its escape sequence (`\n`, `\u{1b}`), but for those in `kept`, which the
/// caller writes in another way.
pub fn control_characters_escaped(text: &str, kept: &[char]) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if is_written_as_its_escape(character) && !kept.contains(&character) {
            escaped.extend(character.escape_default());
        } else {
            escaped.push(character);
        }
    }
    escaped
}

/// `text` on one line: [`control_characters_escaped`] with nothing kept, so
/// a line break is `\n` and a tab is `\t`.
pub fn on_one_line(text: &str) -> String {
    control_characters_escaped(text, &[])
}

/// `path` as [`on_one_line`] writes it. A file name may hold a line break,
/// and the name of a pull request's file is chosen by its author.
pub fn path_on_one_line(path: &std::path::Path) -> String {
    on_one_line(&path.display().to_string())
}

/// Text for a terminal or a CI job log: the text report on stdout and
/// everything on stderr.
#[allow(
    clippy::disallowed_methods,
    reason = "the functions that write to stdout and stderr for everything else"
)]
pub mod terminal {
    use std::io::Write as _;

    /// `text` as one line that holds no control character and is no GitHub
    /// Actions workflow command: [`super::on_one_line`], then
    /// [`not_a_workflow_command`]. For a line that holds one message, such
    /// as a warning or a line of the text report.
    pub fn line(text: &str) -> String {
        not_a_workflow_command(&super::on_one_line(text))
    }

    /// `text` with each of its lines made harmless as [`line`] does, the
    /// line breaks and tabs kept. For text whose line breaks the linter
    /// wrote itself, such as an error followed by hints: a value in it that
    /// may hold a line break has to be put on one line before it is placed
    /// there.
    pub fn lines(text: &str) -> String {
        text.split('\n')
            .map(|line| not_a_workflow_command(&super::control_characters_escaped(line, &['\t'])))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// `line` so that a GitHub Actions runner does not read it as a
    /// workflow command. The runner reads `::name::` at the start of a
    /// line, after any whitespace, and the older `##[name]` anywhere in
    /// one. The first colon of such a start is written `\u{3a}`, and the
    /// second `#` of `##[` is written `\u{23}`.
    fn not_a_workflow_command(line: &str) -> String {
        let mut harmless = line.replace("##[", "#\\u{23}[");
        let indent = harmless.len() - harmless.trim_start().len();
        if harmless[indent..].starts_with("::") {
            harmless.replace_range(indent..=indent, "\\u{3a}");
        }
        harmless
    }

    /// Writes [`line`] of `text` and a line break on stderr.
    pub fn write_line_to_stderr(text: &str) {
        let _ = writeln!(std::io::stderr().lock(), "{}", line(text));
    }

    /// Writes [`lines`] of `text` on stderr, with nothing added.
    pub fn write_to_stderr(text: &str) {
        let _ = write!(std::io::stderr().lock(), "{}", lines(text));
    }

    /// Writes [`lines`] of `text` on stdout, with nothing added.
    pub fn write_to_stdout(text: &str) {
        let mut stdout = std::io::stdout().lock();
        let _ = write!(stdout, "{}", lines(text));
        let _ = stdout.flush();
    }
}

/// Writes one line on stderr through [`terminal::line`]: the formatted text
/// is one message, and a line break inside it is written `\n`.
#[macro_export]
macro_rules! stderr_line {
    ($($argument:tt)*) => {
        $crate::neutralise::terminal::write_line_to_stderr(&format!($($argument)*))
    };
}

/// Writes text and a line break on stderr through [`terminal::lines`],
/// which keeps the line breaks inside the text.
#[macro_export]
macro_rules! stderr_lines {
    ($($argument:tt)*) => {
        $crate::neutralise::terminal::write_to_stderr(&format!(
            "{}\n",
            format_args!($($argument)*)
        ))
    };
}

/// Writes text and a line break on stdout through [`terminal::lines`],
/// which keeps the line breaks inside the text.
#[macro_export]
macro_rules! stdout_lines {
    () => {
        $crate::neutralise::terminal::write_to_stdout("\n")
    };
    ($($argument:tt)*) => {
        $crate::neutralise::terminal::write_to_stdout(&format!(
            "{}\n",
            format_args!($($argument)*)
        ))
    };
}

/// Text inside a GitHub Actions workflow command (`::warning file=a::b`).
///
/// The runner decodes `%25`, `%0D` and `%0A`, and in a property value also
/// `%3A` and `%2C`, so those characters are percent-encoded and a line
/// break in a message is shown as one. Every other control character is
/// written as its escape sequence first, since the command is a line of
/// the job log.
pub mod workflow_command {
    fn percent_encoded(text: &str) -> String {
        super::control_characters_escaped(text, &['\r', '\n'])
            .replace('%', "%25")
            .replace('\r', "%0D")
            .replace('\n', "%0A")
    }

    /// `text` as the message of a command, after its closing `::`.
    pub fn message(text: &str) -> String {
        percent_encoded(text)
    }

    /// `text` as a `key=value` property value, such as `file` or `title`,
    /// which a `:` or a `,` would end.
    pub fn property(text: &str) -> String {
        percent_encoded(text)
            .replace(':', "%3A")
            .replace(',', "%2C")
    }
}

/// Text inside the Markdown of a pull request comment.
pub mod markdown {
    /// What keeps GitHub from linking the text around it: a zero-width
    /// space, written as a character reference. GitHub turns `@name` into a
    /// mention that notifies, `#1` into a reference to an issue and a bare
    /// URL into a link after it has rendered the Markdown, so a backslash
    /// does not stop it.
    const NOT_LINKED: &str = "&#8203;";

    /// `text` as Markdown that renders as the same text on one line,
    /// wherever it stands inside a paragraph or a list item (never at the
    /// start of a line).
    ///
    /// Control characters are written as in every other sink
    /// ([`super::on_one_line`]). A backslash goes before each character
    /// that opens Markdown or HTML: `\`, a backtick, `*`, `~`, `<`, `&`, a
    /// `_` that is not inside a word, and a `]` before `(`, `[` or `:`,
    /// without which no link or image can be written. [`NOT_LINKED`]
    /// follows each `@` and each `#` before a digit, and splits `://` and
    /// a leading `www.`.
    ///
    /// Left as they are, since they do nothing inside a line: `_` between
    /// letters or digits (`created_at`), brackets that no `(` follows
    /// (`[id]`), `|`, `>`, `!`, quotes and parentheses.
    ///
    /// Also left as they are, though GitHub renders or links them: an emoji
    /// shortcode (`:warning:`), `$...$` math, a commit hash and a reference
    /// such as `GH-123`.
    pub fn text(text: &str) -> String {
        let characters: Vec<char> = super::on_one_line(text).chars().collect();
        let mut rendered = String::with_capacity(characters.len());
        for (index, &character) in characters.iter().enumerate() {
            let next = characters.get(index + 1).copied();
            match character {
                '\\' | '`' | '*' | '~' | '<' | '&' => {
                    rendered.push('\\');
                    rendered.push(character);
                }
                '_' if !is_inside_a_word(&characters, index) => rendered.push_str("\\_"),
                ']' if matches!(next, Some('(' | '[' | ':')) => rendered.push_str("\\]"),
                '@' => {
                    rendered.push('@');
                    rendered.push_str(NOT_LINKED);
                }
                '#' if next.is_some_and(|next| next.is_ascii_digit()) => {
                    rendered.push('#');
                    rendered.push_str(NOT_LINKED);
                }
                ':' if characters[index + 1..].starts_with(&['/', '/']) => {
                    rendered.push(':');
                    rendered.push_str(NOT_LINKED);
                }
                '.' if follows_www(&characters, index) => {
                    rendered.push_str(NOT_LINKED);
                    rendered.push('.');
                }
                other => rendered.push(other),
            }
        }
        rendered
    }

    /// Whether the run of underscores that holds `characters[index]` has a
    /// letter or digit directly before it and directly after it. Such a
    /// run neither opens nor closes emphasis.
    fn is_inside_a_word(characters: &[char], index: usize) -> bool {
        let before = characters[..index]
            .iter()
            .rev()
            .find(|&&character| character != '_');
        let after = characters[index + 1..]
            .iter()
            .find(|&&character| character != '_');
        matches!(
            (before, after),
            (Some(before), Some(after)) if before.is_alphanumeric() && after.is_alphanumeric()
        )
    }

    /// Whether `characters[index]` is the dot of a `www.` that starts a
    /// word, which GitHub links without a scheme.
    fn follows_www(characters: &[char], index: usize) -> bool {
        let Some(start) = index.checked_sub(3) else {
            return false;
        };
        let is_www = characters[start..index]
            .iter()
            .all(|character| character.eq_ignore_ascii_case(&'w'));
        let starts_a_word = start
            .checked_sub(1)
            .and_then(|before| characters.get(before))
            .is_none_or(|before| !before.is_alphanumeric());
        is_www && starts_a_word
    }

    /// `text` as a Markdown code span, on one line, in which nothing is
    /// rendered. The span is fenced by one backtick more than the longest
    /// run of backticks in `text`, and padded with a space on each side
    /// when `text` starts or ends with a backtick or a space, as CommonMark
    /// strips one such space from each side.
    pub fn code_span(text: &str) -> String {
        let content = super::on_one_line(text);
        let longest_run = content
            .split(|character| character != '`')
            .map(str::len)
            .max()
            .unwrap_or(0);
        let fence = "`".repeat(longest_run + 1);
        let touches_the_fence = |end: Option<char>| end.is_none_or(|end| end == '`' || end == ' ');
        let padding = if touches_the_fence(content.chars().next())
            || touches_the_fence(content.chars().next_back())
        {
            " "
        } else {
            ""
        };
        format!("{fence}{padding}{content}{padding}{fence}")
    }
}

/// Text for a SARIF `message.text`.
pub mod sarif {
    /// `text` as a SARIF plain text message, on one line. A consumer shows
    /// `[text](target)` in such a message as a link (SARIF 2.1.0, 3.11.6),
    /// so the `(` of a `](` is written `\u{28}`. JSON escaping is the
    /// serializer's; control characters are still written as in every
    /// other sink, for the viewer that shows the message.
    pub fn message_text(text: &str) -> String {
        super::on_one_line(text).replace("](", "]\\u{28}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    const ORDINARY: &str = "CREATE INDEX idx_orders_created_at ON 'orders' (id); x::int [id] { a | b } räksmörgås 注文 100% \"q\" a -> b";

    #[rstest]
    #[case::escape('\u{1b}', "\\u{1b}")]
    #[case::bell('\u{7}', "\\u{7}")]
    #[case::nul('\0', "\\u{0}")]
    #[case::backspace('\u{8}', "\\u{8}")]
    #[case::carriage_return('\r', "\\r")]
    #[case::line_feed('\n', "\\n")]
    #[case::tab('\t', "\\t")]
    #[case::delete('\u{7f}', "\\u{7f}")]
    #[case::c1_control_sequence_introducer('\u{9b}', "\\u{9b}")]
    #[case::line_separator('\u{2028}', "\\u{2028}")]
    #[case::paragraph_separator('\u{2029}', "\\u{2029}")]
    #[case::right_to_left_override('\u{202e}', "\\u{202e}")]
    #[case::left_to_right_embedding('\u{202a}', "\\u{202a}")]
    #[case::right_to_left_isolate('\u{2067}', "\\u{2067}")]
    #[case::pop_directional_isolate('\u{2069}', "\\u{2069}")]
    #[case::right_to_left_mark('\u{200f}', "\\u{200f}")]
    #[case::arabic_letter_mark('\u{61c}', "\\u{61c}")]
    #[case::zero_width_space('\u{200b}', "\\u{200b}")]
    #[case::byte_order_mark('\u{feff}', "\\u{feff}")]
    #[case::soft_hyphen('\u{ad}', "\\u{ad}")]
    #[case::word_joiner('\u{2060}', "\\u{2060}")]
    #[case::mongolian_vowel_separator('\u{180e}', "\\u{180e}")]
    fn a_character_a_terminal_obeys_is_written_as_its_escape(
        #[case] character: char,
        #[case] written: &str,
    ) {
        assert_eq!(
            on_one_line(&format!("a{character}b")),
            format!("a{written}b")
        );
    }

    #[test]
    fn ordinary_text_is_the_same_in_every_sink_but_for_what_the_sink_encodes() {
        assert_eq!(on_one_line(ORDINARY), ORDINARY);
        assert_eq!(terminal::line(ORDINARY), ORDINARY);
        assert_eq!(terminal::lines(ORDINARY), ORDINARY);
        assert_eq!(markdown::text(ORDINARY), ORDINARY);
        assert_eq!(sarif::message_text(ORDINARY), ORDINARY);
        assert_eq!(
            workflow_command::message(ORDINARY),
            ORDINARY.replace('%', "%25")
        );
    }

    #[rstest]
    #[case::zero_width_joiner_of_an_emoji("\u{1f469}\u{200d}\u{1f4bb}")]
    #[case::zero_width_non_joiner_of_a_script("\u{645}\u{6cc}\u{200c}\u{62e}")]
    fn a_joiner_that_spells_an_emoji_or_a_word_is_written_as_it_is(#[case] text: &str) {
        assert_eq!(on_one_line(text), text);
        assert_eq!(markdown::text(text), text);
    }

    #[test]
    fn a_zero_width_space_of_a_name_is_shown_in_markdown_and_is_not_the_one_added_after_a_mention()
    {
        assert_eq!(
            markdown::text("a\u{200b}b @octocat"),
            "a\\\\u{200b}b @&#8203;octocat"
        );
    }

    #[test]
    fn an_invisible_character_is_written_out_in_a_workflow_command_and_a_sarif_message() {
        assert_eq!(workflow_command::message("a\u{200b}b"), "a\\u{200b}b");
        assert_eq!(workflow_command::property("a\u{feff}b"), "a\\u{feff}b");
        assert_eq!(sarif::message_text("a\u{ad}b"), "a\\u{ad}b");
    }

    #[test]
    fn kept_characters_are_left_to_the_caller() {
        assert_eq!(
            control_characters_escaped("a\r\n\u{1b}b", &['\r', '\n']),
            "a\r\n\\u{1b}b"
        );
    }

    #[test]
    fn a_terminal_line_has_its_line_breaks_and_tabs_written_out() {
        assert_eq!(
            terminal::line("orders\nError: forged\tline\r"),
            "orders\\nError: forged\\tline\\r"
        );
    }

    #[test]
    fn terminal_lines_keep_line_breaks_and_tabs_and_nothing_else() {
        assert_eq!(
            terminal::lines("first\u{1b}[2K\n\tsecond\r\nthird\u{7}\n"),
            "first\\u{1b}[2K\n\tsecond\\r\nthird\\u{7}\n"
        );
    }

    #[rstest]
    #[case::at_the_start("::warning::x", "\\u{3a}:warning::x")]
    #[case::after_spaces("  ::error file=a::x", "  \\u{3a}:error file=a::x")]
    #[case::after_a_tab_that_is_kept("\t::add-mask::x", "\t\\u{3a}:add-mask::x")]
    #[case::older_form_at_the_start("##[error]x", "#\\u{23}[error]x")]
    #[case::older_form_inside_a_line("table '##[warning]x'", "table '#\\u{23}[warning]x'")]
    #[case::older_form_after_more_hashes("###[group]x", "##\\u{23}[group]x")]
    #[case::both_forms("::a::##[b]", "\\u{3a}:a::#\\u{23}[b]")]
    fn a_line_that_a_runner_would_run_is_no_command(#[case] line: &str, #[case] written: &str) {
        assert_eq!(terminal::lines(line), written);
    }

    #[rstest]
    #[case::cast("SELECT x::int")]
    #[case::command_inside_a_line("table '::warning::x'")]
    #[case::one_colon(": x")]
    #[case::one_hash_before_a_bracket("#[derive]")]
    #[case::two_hashes_without_a_bracket("## heading")]
    fn a_line_that_is_no_command_is_left_alone(#[case] line: &str) {
        assert_eq!(terminal::line(line), line);
        assert_eq!(terminal::lines(line), line);
    }

    #[test]
    fn a_command_on_a_later_line_is_no_command_either() {
        assert_eq!(
            terminal::lines("Error: why\n::stop-commands::x\n  ::set-output name=a::b"),
            "Error: why\n\\u{3a}:stop-commands::x\n  \\u{3a}:set-output name=a::b"
        );
    }

    #[test]
    fn a_command_after_a_line_break_in_one_message_stays_on_its_line() {
        assert_eq!(
            terminal::line("orders\n::warning::x"),
            "orders\\n::warning::x"
        );
    }

    #[test]
    fn a_workflow_command_message_encodes_percent_and_line_breaks_only() {
        assert_eq!(
            workflow_command::message("50% of rows: a, b\r\nnext"),
            "50%25 of rows: a, b%0D%0Anext"
        );
    }

    #[test]
    fn a_workflow_command_property_also_encodes_colons_and_commas() {
        assert_eq!(
            workflow_command::property("db/a,b:c%.sql\n"),
            "db/a%2Cb%3Ac%25.sql%0A"
        );
    }

    #[test]
    fn a_workflow_command_has_other_control_characters_written_out() {
        assert_eq!(
            workflow_command::message("a\u{1b}[31mb\u{7}"),
            "a\\u{1b}[31mb\\u{7}"
        );
        assert_eq!(
            workflow_command::property("a\u{1b}\u{202e}b"),
            "a\\u{1b}\\u{202e}b"
        );
    }

    #[rstest]
    #[case::link("[here](https://example.com)", "[here\\](https:&#8203;//example.com)")]
    #[case::image(
        "![x](http://example.com/p.png)",
        "![x\\](http:&#8203;//example.com/p.png)"
    )]
    #[case::reference_link("[a][b]", "[a\\][b]")]
    #[case::link_definition("[a]: b", "[a\\]: b")]
    #[case::html("<img src=x>", "\\<img src=x>")]
    #[case::html_comment("<!-- x -->", "\\<!-- x -->")]
    #[case::autolink("<https://example.com>", "\\<https:&#8203;//example.com>")]
    #[case::bare_url("see https://example.com", "see https:&#8203;//example.com")]
    #[case::www("WWW.example.com", "WWW&#8203;.example.com")]
    #[case::mention("@octocat", "@&#8203;octocat")]
    #[case::team_mention("cc @org/team", "cc @&#8203;org/team")]
    #[case::issue_reference("#1", "#&#8203;1")]
    #[case::issue_of_another_repository("o/r#12", "o/r#&#8203;12")]
    #[case::code_span("`x`", "\\`x\\`")]
    #[case::code_fence("```", "\\`\\`\\`")]
    #[case::emphasis("*a* **b**", "\\*a\\* \\*\\*b\\*\\*")]
    #[case::underscore_emphasis("_a_ __b__", "\\_a\\_ \\_\\_b\\_\\_")]
    #[case::underscore_after_punctuation("'_a'", "'\\_a'")]
    #[case::strikethrough("~~a~~", "\\~\\~a\\~\\~")]
    #[case::character_reference("&#64;octocat &lt;", "\\&#&#8203;64;octocat \\&lt;")]
    #[case::backslash("a\\*b", "a\\\\\\*b")]
    #[case::line_break("a\n\n# b", "a\\\\n\\\\n# b")]
    #[case::escape_character("a\u{1b}b", "a\\\\u{1b}b")]
    fn markdown_text_renders_as_the_text_it_was(#[case] text: &str, #[case] rendered: &str) {
        assert_eq!(markdown::text(text), rendered);
    }

    #[rstest]
    #[case::snake_case("idx_orders_created_at")]
    #[case::double_underscore_in_a_file_name("V001__init.sql")]
    #[case::underscores_between_other_letters("räksmörgås_注文")]
    #[case::brackets_around_columns("column(s) [id, name] are")]
    #[case::hash_before_a_letter("C# #tag")]
    #[case::www_inside_a_word("awww.sql")]
    #[case::colon_and_slashes_apart("a: //b")]
    #[case::braces_and_bar("{ ALWAYS | BY DEFAULT }")]
    #[case::placeholder("'${closedBranchId}'")]
    fn markdown_text_leaves_what_does_nothing_inside_a_line(#[case] text: &str) {
        assert_eq!(markdown::text(text), text);
    }

    #[rstest]
    #[case::plain("HTTP 422: nope", "`HTTP 422: nope`")]
    #[case::one_backtick_inside("a`b", "``a`b``")]
    #[case::longer_run_inside("a```b`c", "````a```b`c````")]
    #[case::backtick_first("`a", "`` `a ``")]
    #[case::backtick_last("a`", "`` a` ``")]
    #[case::space_at_both_ends(" a ", "`  a  `")]
    #[case::empty("", "`  `")]
    #[case::line_break("a\nb", "`a\\nb`")]
    #[case::markdown_inside("<b>@x</b> [a](b)", "`<b>@x</b> [a](b)`")]
    fn a_code_span_holds_any_text(#[case] text: &str, #[case] span: &str) {
        assert_eq!(markdown::code_span(text), span);
    }

    #[test]
    fn a_sarif_message_holds_no_link_and_no_control_character() {
        assert_eq!(
            sarif::message_text("table '[x](https://example.com)'\u{1b}\n"),
            "table '[x]\\u{28}https://example.com)'\\u{1b}\\n"
        );
    }
}
