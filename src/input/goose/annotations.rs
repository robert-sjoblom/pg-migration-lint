//! The `-- +goose` annotations of a SQL migration file, read the way goose
//! reads them when it migrates up: `ParseSQLMigration` with the up
//! direction, in `internal/sqlparser/parser.go` of goose v3.30.2.
//!
//! goose reads the file line by line and has no SQL scanner, so the rules
//! here are about lines: an annotation is a whole line, and a statement ends
//! at a line that ends in a semicolon.

/// goose's `scanBufSize`. Its scanner fails on a line that fills the buffer
/// before the line feed, the carriage return of a CRLF ending included.
const LONGEST_LINE_BYTES: usize = 4 * 1024 * 1024;

const LONGEST_QUOTED_ANNOTATION_CHARS: usize = 40;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct UpMigration {
    /// Lines outside the up section are blanked and not cut, so that each
    /// statement keeps the line and byte offset it has in the file.
    pub(super) sql: String,
    pub(super) runs_in_transaction: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Rejection {
    pub(super) line: usize,
    pub(super) reason: String,
}

impl Rejection {
    fn at(line: usize, reason: impl Into<String>) -> Self {
        Self {
            line,
            reason: reason.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Annotation {
    Up,
    Down,
    StatementBegin,
    StatementEnd,
    NoTransaction,
    EnvsubOn,
    EnvsubOff,
}

impl Annotation {
    const ALL: [(Self, &'static str); 7] = [
        (Self::Up, "Up"),
        (Self::Down, "Down"),
        (Self::StatementBegin, "StatementBegin"),
        (Self::StatementEnd, "StatementEnd"),
        (Self::NoTransaction, "NO TRANSACTION"),
        (Self::EnvsubOn, "ENVSUB ON"),
        (Self::EnvsubOff, "ENVSUB OFF"),
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    BeforeUp,
    Up,
    Down,
}

/// goose's parser states, as the section and where the line is relative to
/// a `StatementBegin` block. `PastEnd` is goose's `gooseStatementEndUp`
/// and `gooseStatementEndDown`: it lasts past the `StatementEnd` line when
/// goose stores no statement there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    Outside,
    Inside { begin_line: usize },
    PastEnd,
}

#[derive(Debug, Default)]
struct UnfinishedStatement {
    first_line: Option<usize>,
    has_text: bool,
}

impl UnfinishedStatement {
    fn holds_a_line(&self) -> bool {
        self.first_line.is_some()
    }

    fn add(&mut self, line_number: usize, line: &str) {
        self.first_line.get_or_insert(line_number);
        self.has_text |= !line.trim().is_empty();
    }

    fn first_line_when_it_has_text(&self) -> Option<usize> {
        self.first_line.filter(|_| self.has_text)
    }

    fn clear(&mut self) {
        *self = Self::default();
    }
}

/// A statement of the down section that has no semicolon is no rejection:
/// the goose CLI finds it only when it migrates down. goose's Provider API
/// parses both directions and fails on it when it migrates up too.
pub(super) fn read_up_migration(source: &str) -> Result<UpMigration, Rejection> {
    let mut section = Section::BeforeUp;
    let mut block = Block::Outside;
    let mut runs_in_transaction = true;
    let mut statement = UnfinishedStatement::default();
    let mut up_line = 0;
    let mut down_line = None;
    let mut lines_goose_drops_in_ascending_order = Vec::new();

    for (index, line_with_carriage_return) in source.split_terminator('\n').enumerate() {
        let line_number = index + 1;
        if line_with_carriage_return.len() >= LONGEST_LINE_BYTES {
            return Err(Rejection::at(
                line_number,
                "a line of 4 MiB or more, which goose does not read",
            ));
        }
        let line = line_with_carriage_return
            .strip_suffix('\r')
            .unwrap_or(line_with_carriage_return);
        if section == Section::BeforeUp && line.trim().is_empty() {
            continue;
        }

        if is_comment(line) && line.contains("+goose") {
            let annotation =
                annotation_of(line).map_err(|reason| Rejection::at(line_number, reason))?;
            match annotation {
                Annotation::Up => {
                    if section != Section::BeforeUp {
                        return Err(Rejection::at(line_number, "a second '-- +goose Up'"));
                    }
                    section = Section::Up;
                    up_line = line_number;
                    continue;
                }
                Annotation::Down => {
                    let reason = match (section, block) {
                        (Section::Up, Block::Outside | Block::PastEnd) => None,
                        (Section::BeforeUp, _) => Some("'-- +goose Down' before '-- +goose Up'"),
                        (Section::Up, Block::Inside { .. }) => {
                            Some("'-- +goose Down' before the '-- +goose StatementEnd' of a block")
                        }
                        (Section::Down, _) => Some("a second '-- +goose Down'"),
                    };
                    if let Some(reason) = reason {
                        return Err(Rejection::at(line_number, reason));
                    }
                    if let Some(first_line) = statement.first_line_when_it_has_text() {
                        return Err(Rejection::at(first_line, STATEMENT_WITHOUT_SEMICOLON));
                    }
                    section = Section::Down;
                    block = Block::Outside;
                    down_line = Some(line_number);
                    continue;
                }
                Annotation::StatementBegin => {
                    let reason = match (section, block) {
                        (Section::BeforeUp, _) => {
                            Some("'-- +goose StatementBegin' before '-- +goose Up'")
                        }
                        (_, Block::Inside { .. }) => Some(
                            "'-- +goose StatementBegin' inside a block that has no \
                             '-- +goose StatementEnd' yet",
                        ),
                        (_, Block::Outside | Block::PastEnd) => None,
                    };
                    if let Some(reason) = reason {
                        return Err(Rejection::at(line_number, reason));
                    }
                    block = Block::Inside {
                        begin_line: line_number,
                    };
                    continue;
                }
                Annotation::StatementEnd => {
                    if !matches!(block, Block::Inside { .. }) {
                        return Err(Rejection::at(
                            line_number,
                            "'-- +goose StatementEnd' without a '-- +goose StatementBegin'",
                        ));
                    }
                    block = Block::PastEnd;
                }
                Annotation::NoTransaction => {
                    runs_in_transaction = false;
                    continue;
                }
                Annotation::EnvsubOn | Annotation::EnvsubOff => continue,
            }
        }

        if !statement.holds_a_line() && (is_comment(line) || line.is_empty()) {
            continue;
        }
        if block != Block::PastEnd {
            statement.add(line_number, line);
        }
        match section {
            Section::BeforeUp => {
                return Err(Rejection::at(line_number, text_before_up(line)));
            }
            Section::Down => {
                statement.clear();
                continue;
            }
            Section::Up => {}
        }
        match block {
            Block::Outside if ends_with_semicolon(line) => statement.clear(),
            Block::PastEnd => {
                // After a block goose stored no statement for, it leaves the
                // next line out of what it sends (the `gooseStatementEndUp`
                // case of its line switch).
                if !is_comment(line) {
                    lines_goose_drops_in_ascending_order.push(line_number);
                }
                statement.clear();
                block = Block::Outside;
            }
            Block::Outside | Block::Inside { .. } => {}
        }
    }

    if section == Section::BeforeUp {
        return Err(Rejection::at(1, "no '-- +goose Up' line"));
    }
    if let Block::Inside { begin_line } = block {
        return Err(Rejection::at(
            begin_line,
            "'-- +goose StatementBegin' without a '-- +goose StatementEnd'",
        ));
    }
    if let Some(first_line) = statement.first_line_when_it_has_text() {
        return Err(Rejection::at(first_line, STATEMENT_WITHOUT_SEMICOLON));
    }

    let up_section = up_line + 1..down_line.unwrap_or(usize::MAX);
    Ok(UpMigration {
        sql: with_lines_blanked_unless(source, |line_number| {
            up_section.contains(&line_number)
                && lines_goose_drops_in_ascending_order
                    .binary_search(&line_number)
                    .is_err()
        }),
        runs_in_transaction,
    })
}

const STATEMENT_WITHOUT_SEMICOLON: &str = "a statement with no semicolon at the end of a line, which is where goose ends a \
     statement";

fn text_before_up(line: &str) -> &'static str {
    if line.starts_with('\u{feff}') {
        "a byte order mark at the start of the file, which goose reads as text before \
         '-- +goose Up'"
    } else {
        "text other than comments before '-- +goose Up'"
    }
}

fn is_comment(line: &str) -> bool {
    line.trim().starts_with("--")
}

/// goose's `extractAnnotation`.
fn annotation_of(line: &str) -> Result<Annotation, String> {
    if line.starts_with([' ', '\t']) {
        return Err("whitespace before a '-- +goose' annotation".to_string());
    }
    let without_dashes = line.replace("--", "");
    let without_marker = without_dashes.replacen("+goose", "", 1);
    if without_marker.contains("+goose") {
        return Err("a comment line that holds '+goose' twice".to_string());
    }
    let written = without_marker.trim();
    if written.is_empty() {
        return Err("'-- +goose' with no annotation after it".to_string());
    }
    Annotation::ALL
        .into_iter()
        .find(|(_, name)| equal_fold(name, written))
        .map(|(annotation, _)| annotation)
        .ok_or_else(|| {
            format!(
                "'{}' after '+goose', which is no goose annotation (goose reads every comment \
                 line that holds '+goose' as one)",
                shortened(written)
            )
        })
}

fn shortened(written: &str) -> String {
    if written.chars().count() <= LONGEST_QUOTED_ANNOTATION_CHARS {
        return written.to_string();
    }
    let start: String = written
        .chars()
        .take(LONGEST_QUOTED_ANNOTATION_CHARS)
        .collect();
    format!("{start}...")
}

/// Go's `strings.EqualFold`, whose simple case folding makes the long s
/// equal to `s`. No annotation name holds another letter with such a fold.
fn equal_fold(name: &str, written: &str) -> bool {
    let folded = |character: char| match character {
        '\u{17f}' => 's',
        other => other.to_ascii_lowercase(),
    };
    name.chars().map(folded).eq(written.chars().map(folded))
}

/// goose's `endsWithSemicolon`.
fn ends_with_semicolon(line: &str) -> bool {
    line.split_whitespace()
        .take_while(|word| !word.starts_with("--"))
        .last()
        .is_some_and(|word| word.ends_with(';'))
}

fn with_lines_blanked_unless(source: &str, is_kept: impl Fn(usize) -> bool) -> String {
    let mut sql = String::with_capacity(source.len());
    for (index, line) in source.split_inclusive('\n').enumerate() {
        if is_kept(index + 1) {
            sql.push_str(line);
        } else {
            let text = line.strip_suffix('\n').unwrap_or(line);
            sql.extend(std::iter::repeat_n(' ', text.len()));
            sql.push_str(&line[text.len()..]);
        }
    }
    sql
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    fn rejection_of(source: &str) -> (usize, String) {
        let rejection = read_up_migration(source).expect_err("goose rejects the file");
        (rejection.line, rejection.reason)
    }

    fn up_sql_of(source: &str) -> String {
        read_up_migration(source)
            .expect("goose accepts the file")
            .sql
    }

    fn runs_in_transaction(source: &str) -> bool {
        read_up_migration(source)
            .expect("goose accepts the file")
            .runs_in_transaction
    }

    #[test]
    fn the_up_section_keeps_its_lines_and_the_rest_is_blanked() {
        let source = "\
-- +goose Up
CREATE TABLE users (id bigint PRIMARY KEY);

-- +goose Down
DROP TABLE users;
";

        assert_eq!(
            up_sql_of(source),
            format!(
                "{}\nCREATE TABLE users (id bigint PRIMARY KEY);\n\n{}\n{}\n",
                " ".repeat("-- +goose Up".len()),
                " ".repeat("-- +goose Down".len()),
                " ".repeat("DROP TABLE users;".len()),
            )
        );
    }

    #[test]
    fn the_blanked_text_is_as_long_as_the_file_and_has_its_line_breaks() {
        let source = "-- åäö\r\n-- +goose Up\r\nSELECT 1;\r\n-- +goose Down\r\nSELECT 'é';";

        let sql = up_sql_of(source);

        assert_eq!(sql.len(), source.len());
        assert_eq!(sql.find("SELECT 1;"), source.find("SELECT 1;"));
        assert_eq!(sql.matches('\n').count(), source.matches('\n').count());
        assert!(!sql.contains('é'), "{sql:?}");
    }

    #[test]
    fn a_file_without_a_down_section_is_all_up_after_the_up_line() {
        assert_eq!(
            up_sql_of("-- +goose Up\nSELECT 1;\nSELECT 2;"),
            format!("{}\nSELECT 1;\nSELECT 2;", " ".repeat("-- +goose Up".len()))
        );
    }

    #[rstest]
    #[case::lower("-- +goose up")]
    #[case::upper("-- +goose UP")]
    #[case::no_space_after_the_dashes("--+goose Up")]
    #[case::no_space_before_the_name("-- +gooseUp")]
    #[case::trailing_whitespace("-- +goose Up  \t")]
    #[case::carriage_return("-- +goose Up\r")]
    #[case::more_dashes("---- +goose Up")]
    #[case::whitespace_goose_does_not_count_as_leading("\u{b}-- +goose Up")]
    fn an_up_line_goose_accepts(#[case] up_line: &str) {
        assert_eq!(
            up_sql_of(&format!("{up_line}\nSELECT 1;\n")).trim(),
            "SELECT 1;"
        );
    }

    #[rstest]
    #[case::down("-- +goose down")]
    #[case::down_upper("-- +goose DOWN")]
    fn a_down_line_in_another_letter_case_ends_the_up_section(#[case] down_line: &str) {
        let sql = up_sql_of(&format!(
            "-- +goose Up\nSELECT 1;\n{down_line}\nSELECT 2;\n"
        ));

        assert_eq!(sql.trim(), "SELECT 1;");
    }

    #[rstest]
    #[case::statement_begin("-- +goose statementbegin", "-- +goose STATEMENTEND")]
    #[case::long_s("-- +goose \u{17f}tatementBegin", "-- +goose \u{17f}tatementEnd")]
    fn block_annotations_are_read_in_any_letter_case(#[case] begin: &str, #[case] end: &str) {
        let source = format!("-- +goose Up\n{begin}\nSELECT 1;\nSELECT 2\n{end}\n-- +goose Down\n");

        assert!(read_up_migration(&source).is_ok());
    }

    #[rstest]
    #[case::space("  -- +goose Up\nSELECT 1;\n", 1)]
    #[case::tab("\t-- +goose Up\nSELECT 1;\n", 1)]
    #[case::indented_down("-- +goose Up\nSELECT 1;\n  -- +goose Down\n", 3)]
    #[case::indented_inside_a_function_body(
        "-- +goose Up\n-- +goose StatementBegin\nSELECT 1;\n    -- +goose ENVSUB OFF\n-- +goose StatementEnd\n",
        4
    )]
    fn an_annotation_after_a_space_or_a_tab_is_rejected(#[case] source: &str, #[case] line: usize) {
        assert_eq!(
            rejection_of(source),
            (
                line,
                "whitespace before a '-- +goose' annotation".to_string()
            )
        );
    }

    #[rstest]
    #[case::marker_in_upper_case("-- +GOOSE Up\nSELECT 1;\n", 2)]
    #[case::marker_in_mixed_case("-- +Goose Up\nSELECT 1;\n", 2)]
    #[case::no_plus("-- goose Up\nSELECT 1;\n", 2)]
    fn a_marker_goose_does_not_recognise_is_a_comment_so_the_statement_after_it_is_before_up(
        #[case] source: &str,
        #[case] line: usize,
    ) {
        assert_eq!(
            rejection_of(source),
            (
                line,
                "text other than comments before '-- +goose Up'".to_string()
            )
        );
    }

    #[test]
    fn comments_and_blank_lines_before_the_up_line_are_allowed() {
        let source = "\n-- Adds the users table.\n   \n-- pgm-lint:suppress PGM101\n-- +goose Up\nSELECT 1;\n";

        assert_eq!(up_sql_of(source).trim(), "SELECT 1;");
    }

    #[rstest]
    #[case::empty("")]
    #[case::blank_lines("\n\n  \n")]
    #[case::comments_only("-- nothing yet\n")]
    fn a_file_without_an_up_line_is_rejected_at_its_first_line(#[case] source: &str) {
        assert_eq!(
            rejection_of(source),
            (1, "no '-- +goose Up' line".to_string())
        );
    }

    #[test]
    fn a_statement_before_the_up_line_is_rejected_where_it_starts() {
        assert_eq!(
            rejection_of("-- setup\n\nSET search_path = app;\n-- +goose Up\nSELECT 1;\n"),
            (
                3,
                "text other than comments before '-- +goose Up'".to_string()
            )
        );
    }

    #[test]
    fn a_byte_order_mark_is_rejected_as_text_before_the_up_line() {
        let (line, reason) = rejection_of("\u{feff}-- +goose Up\nSELECT 1;\n");

        assert_eq!(line, 1);
        assert!(reason.starts_with("a byte order mark"), "{reason}");
    }

    #[rstest]
    #[case::directly("-- +goose Up\n-- +goose Up\nSELECT 1;\n", 2)]
    #[case::after_statements("-- +goose Up\nSELECT 1;\n-- +goose Up\nSELECT 2;\n", 3)]
    #[case::in_the_down_section("-- +goose Up\nSELECT 1;\n-- +goose Down\n-- +goose Up\n", 4)]
    fn a_second_up_line_is_rejected(#[case] source: &str, #[case] line: usize) {
        assert_eq!(
            rejection_of(source),
            (line, "a second '-- +goose Up'".to_string())
        );
    }

    #[test]
    fn a_second_down_line_is_rejected() {
        assert_eq!(
            rejection_of("-- +goose Up\nSELECT 1;\n-- +goose Down\nSELECT 2;\n-- +goose Down\n"),
            (5, "a second '-- +goose Down'".to_string())
        );
    }

    #[test]
    fn a_down_line_before_the_up_line_is_rejected() {
        assert_eq!(
            rejection_of("-- +goose Down\nDROP TABLE users;\n-- +goose Up\nSELECT 1;\n"),
            (1, "'-- +goose Down' before '-- +goose Up'".to_string())
        );
    }

    #[test]
    fn a_block_without_an_end_is_rejected_at_its_begin_line() {
        assert_eq!(
            rejection_of("-- +goose Up\nSELECT 1;\n-- +goose StatementBegin\nSELECT 2;\n"),
            (
                3,
                "'-- +goose StatementBegin' without a '-- +goose StatementEnd'".to_string()
            )
        );
    }

    #[test]
    fn a_block_of_the_down_section_without_an_end_is_rejected_too() {
        assert_eq!(
            rejection_of(
                "-- +goose Up\nSELECT 1;\n-- +goose Down\n-- +goose StatementBegin\nSELECT 2;\n"
            )
            .0,
            4
        );
    }

    #[test]
    fn a_down_line_inside_a_block_is_rejected() {
        assert_eq!(
            rejection_of("-- +goose Up\n-- +goose StatementBegin\nSELECT 1;\n-- +goose Down\n"),
            (
                4,
                "'-- +goose Down' before the '-- +goose StatementEnd' of a block".to_string()
            )
        );
    }

    #[test]
    fn a_block_inside_a_block_is_rejected() {
        assert_eq!(
            rejection_of(
                "-- +goose Up\n-- +goose StatementBegin\n-- +goose StatementBegin\nSELECT 1;\n-- +goose StatementEnd\n"
            ),
            (
                3,
                "'-- +goose StatementBegin' inside a block that has no '-- +goose StatementEnd' yet"
                    .to_string()
            )
        );
    }

    const EMPTY_BLOCK: &str =
        "-- +goose StatementBegin\n-- nothing here yet\n-- +goose StatementEnd\n";

    #[test]
    fn the_line_after_an_empty_block_is_blanked_as_goose_does_not_send_it() {
        let sql = up_sql_of(&format!(
            "-- +goose Up\n{EMPTY_BLOCK}DROP TABLE orders;\nSELECT 2;\n"
        ));

        assert!(!sql.contains("DROP TABLE"), "{sql}");
        assert!(sql.contains("SELECT 2;"), "{sql}");
    }

    #[test]
    fn only_the_first_line_of_a_statement_after_an_empty_block_is_blanked() {
        let sql = up_sql_of(&format!(
            "-- +goose Up\n{EMPTY_BLOCK}\n-- adds x\nALTER TABLE users\n  ADD COLUMN x int;\n"
        ));

        assert!(!sql.contains("ALTER TABLE"), "{sql}");
        assert!(sql.contains("\n  ADD COLUMN x int;\n"), "{sql}");
    }

    #[test]
    fn a_down_line_straight_after_an_empty_block_ends_the_up_section_and_blanks_no_more() {
        let source = format!("-- +goose Up\nSELECT 1;\n{EMPTY_BLOCK}-- +goose Down\nSELECT 2;\n");

        let sql = up_sql_of(&source);

        assert!(sql.contains("SELECT 1;"), "{sql}");
        assert!(!sql.contains("SELECT 2;"), "{sql}");
    }

    #[test]
    fn the_line_after_each_of_many_empty_blocks_is_blanked() {
        const BLOCKS: usize = 3000;
        let source = format!(
            "-- +goose Up\n{}DROP TABLE users;\n",
            "-- +goose StatementBegin\n-- +goose StatementEnd\ndropped;\n".repeat(BLOCKS)
        );

        let sql = up_sql_of(&source);

        assert!(!sql.contains("dropped"), "a dropped line was kept");
        let kept: Vec<(usize, &str)> = sql
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty() && !line.starts_with("--"))
            .collect();
        assert_eq!(kept, [(1 + 3 * BLOCKS, "DROP TABLE users;")]);
        assert_eq!(sql.matches("-- +goose StatementBegin").count(), BLOCKS);
    }

    #[test]
    fn a_second_block_end_straight_after_an_empty_block_is_rejected() {
        assert_eq!(
            rejection_of(
                "-- +goose Up\n-- +goose StatementBegin\n-- +goose StatementEnd\n-- +goose StatementEnd\nSELECT 1;\n"
            ),
            (
                4,
                "'-- +goose StatementEnd' without a '-- +goose StatementBegin'".to_string()
            )
        );
    }

    #[test]
    fn a_block_with_a_statement_drops_no_line_after_it() {
        let sql = up_sql_of(
            "-- +goose Up\n-- +goose StatementBegin\nSELECT 1;\n-- +goose StatementEnd\nSELECT 2;\n",
        );

        assert!(
            sql.contains("SELECT 1;") && sql.contains("SELECT 2;"),
            "{sql}"
        );
    }

    #[test]
    fn a_file_with_crlf_line_endings_is_read_like_one_with_line_feeds() {
        let source = "-- +goose Up\r\nSELECT 1;\r\n\r\n-- done\r\n-- +goose Down\r\nSELECT 2;\r\n";

        let sql = up_sql_of(source);

        assert_eq!(sql.len(), source.len());
        assert_eq!(sql.trim(), "SELECT 1;\r\n\r\n-- done");
    }

    #[test]
    fn a_whitespace_only_line_before_the_down_line_is_no_unfinished_statement() {
        assert!(
            read_up_migration("-- +goose Up\nSELECT 1;\n   \n-- +goose Down\nSELECT 2;\n").is_ok()
        );
    }

    #[rstest]
    #[case::outside_a_block("-- +goose Up\nSELECT 1;\n-- +goose StatementEnd\n", 3)]
    #[case::twice(
        "-- +goose Up\n-- +goose StatementBegin\nSELECT 1;\n-- +goose StatementEnd\n-- +goose StatementEnd\n",
        5
    )]
    #[case::before_up("-- +goose StatementEnd\n-- +goose Up\n", 1)]
    fn a_block_end_without_a_begin_is_rejected(#[case] source: &str, #[case] line: usize) {
        assert_eq!(
            rejection_of(source),
            (
                line,
                "'-- +goose StatementEnd' without a '-- +goose StatementBegin'".to_string()
            )
        );
    }

    #[test]
    fn a_block_begin_before_the_up_line_is_rejected() {
        assert_eq!(
            rejection_of("-- +goose StatementBegin\n-- +goose Up\n"),
            (
                1,
                "'-- +goose StatementBegin' before '-- +goose Up'".to_string()
            )
        );
    }

    #[test]
    fn a_function_body_with_semicolons_inside_a_block_is_accepted() {
        let source = "\
-- +goose Up
-- +goose StatementBegin
CREATE FUNCTION touch() RETURNS trigger AS $$
BEGIN
    NEW.updated_at = now();
    RETURN NEW;
END
$$ LANGUAGE plpgsql
-- +goose StatementEnd
-- +goose Down
DROP FUNCTION touch();
";

        assert!(up_sql_of(source).contains("RETURN NEW;"));
    }

    #[rstest]
    #[case::before_down("-- +goose Up\nSELECT 1;\n\nSELECT 2\n-- +goose Down\nSELECT 3;\n", 4)]
    #[case::at_the_end_of_the_file("-- +goose Up\nSELECT 1\n", 2)]
    #[case::spread_over_lines("-- +goose Up\nSELECT\n  1\n-- +goose Down\n", 2)]
    #[case::semicolon_before_a_block_comment("-- +goose Up\nSELECT 1; /* one */\n", 2)]
    #[case::whitespace_line_then_a_comment("-- +goose Up\n  \n-- note\n-- +goose Down\n", 2)]
    fn an_up_statement_that_no_line_ends_with_a_semicolon_is_rejected_where_it_starts(
        #[case] source: &str,
        #[case] line: usize,
    ) {
        assert_eq!(
            rejection_of(source),
            (line, STATEMENT_WITHOUT_SEMICOLON.to_string())
        );
    }

    #[rstest]
    #[case::semicolon_before_a_line_comment("-- +goose Up\nSELECT 1; -- one\n")]
    #[case::semicolon_and_trailing_whitespace("-- +goose Up\nSELECT 1;  \n")]
    #[case::statement_over_several_lines("-- +goose Up\nSELECT\n  1\n;\n")]
    #[case::comment_after_the_last_statement("-- +goose Up\nSELECT 1;\n-- done\n")]
    #[case::no_statement_at_all("-- +goose Up\n-- +goose Down\n")]
    fn an_up_section_whose_statements_all_end_a_line_is_accepted(#[case] source: &str) {
        assert!(read_up_migration(source).is_ok());
    }

    #[test]
    fn a_down_statement_without_a_semicolon_is_accepted_as_the_goose_cli_migrating_up_accepts_it() {
        assert!(
            read_up_migration("-- +goose Up\nSELECT 1;\n-- +goose Down\nDROP TABLE t\n").is_ok()
        );
    }

    #[rstest]
    #[case::unknown_name("-- +goose Upp", "'Upp' after '+goose', which is no goose annotation")]
    #[case::comment_after_the_name(
        "-- +goose Up -- creates users",
        "'Up  creates users' after '+goose', which is no goose annotation"
    )]
    #[case::prose_that_mentions_the_marker(
        "-- see the +goose docs",
        "'see the  docs' after '+goose', which is no goose annotation"
    )]
    #[case::two_spaces_inside_a_name(
        "-- +goose NO  TRANSACTION",
        "'NO  TRANSACTION' after '+goose', which is no goose annotation"
    )]
    #[case::nothing_after_the_marker("-- +goose", "'-- +goose' with no annotation after it")]
    #[case::the_marker_twice("-- +goose +goose Up", "a comment line that holds '+goose' twice")]
    fn a_comment_line_with_the_marker_that_is_no_annotation_is_rejected(
        #[case] comment: &str,
        #[case] reason_start: &str,
    ) {
        let (line, reason) = rejection_of(&format!("-- +goose Up\nSELECT 1;\n{comment}\n"));

        assert_eq!(line, 3);
        assert!(reason.starts_with(reason_start), "{reason}");
    }

    #[test]
    fn a_long_unknown_annotation_is_quoted_shortened() {
        let (_, reason) = rejection_of(&format!("-- +goose {}\n", "x".repeat(500)));

        assert!(
            reason.starts_with(&format!("'{}...'", "x".repeat(40))),
            "{reason}"
        );
    }

    #[test]
    fn the_marker_after_a_statement_on_the_same_line_is_no_annotation() {
        assert!(read_up_migration("-- +goose Up\nSELECT 1; -- +goose Down\nSELECT 2;\n").is_ok());
    }

    #[test]
    fn a_file_without_no_transaction_runs_in_a_transaction() {
        assert!(runs_in_transaction("-- +goose Up\nSELECT 1;\n"));
    }

    #[rstest]
    #[case::before_up("-- +goose NO TRANSACTION\n-- +goose Up\nSELECT 1;\n")]
    #[case::after_up("-- +goose Up\n-- +goose NO TRANSACTION\nSELECT 1;\n")]
    #[case::lower_case("-- +goose no transaction\n-- +goose Up\nSELECT 1;\n")]
    #[case::in_the_down_section(
        "-- +goose Up\nSELECT 1;\n-- +goose Down\n-- +goose NO TRANSACTION\n"
    )]
    #[case::twice("-- +goose NO TRANSACTION\n-- +goose NO TRANSACTION\n-- +goose Up\n")]
    fn no_transaction_anywhere_in_the_file_takes_the_up_migration_out_of_the_transaction(
        #[case] source: &str,
    ) {
        assert!(!runs_in_transaction(source));
    }

    #[rstest]
    #[case::before_up("-- +goose ENVSUB ON\n-- +goose Up\nSELECT 1;\n")]
    #[case::around_a_statement(
        "-- +goose Up\n-- +goose ENVSUB ON\nGRANT SELECT ON t TO ${ROLE};\n-- +goose ENVSUB OFF\n"
    )]
    #[case::lower_case("-- +goose Up\n-- +goose envsub on\nSELECT 1;\n")]
    fn envsub_lines_are_accepted_anywhere_and_stay_comments(#[case] source: &str) {
        assert!(runs_in_transaction(source));
    }

    #[test]
    fn a_placeholder_of_an_envsub_statement_stays_in_the_sql_as_written() {
        let sql = up_sql_of(
            "-- +goose Up\n-- +goose ENVSUB ON\nGRANT SELECT ON t TO ${ROLE};\n-- +goose ENVSUB OFF\n",
        );

        assert!(sql.contains("TO ${ROLE};"), "{sql}");
    }

    fn file_whose_second_line_is(comment_bytes: usize, line_ending: &str) -> String {
        format!(
            "-- +goose Up{line_ending}--{}{line_ending}SELECT 1;{line_ending}",
            "x".repeat(comment_bytes - 2)
        )
    }

    #[rstest]
    #[case::line_feed(LONGEST_LINE_BYTES - 1, "\n")]
    #[case::crlf_counting_the_carriage_return(LONGEST_LINE_BYTES - 2, "\r\n")]
    fn a_line_one_byte_short_of_four_mebibytes_is_read(
        #[case] comment_bytes: usize,
        #[case] line_ending: &str,
    ) {
        assert!(read_up_migration(&file_whose_second_line_is(comment_bytes, line_ending)).is_ok());
    }

    #[rstest]
    #[case::line_feed(LONGEST_LINE_BYTES, "\n")]
    #[case::crlf_counting_the_carriage_return(LONGEST_LINE_BYTES - 1, "\r\n")]
    fn a_line_of_four_mebibytes_is_rejected(
        #[case] comment_bytes: usize,
        #[case] line_ending: &str,
    ) {
        assert_eq!(
            rejection_of(&file_whose_second_line_is(comment_bytes, line_ending)),
            (
                2,
                "a line of 4 MiB or more, which goose does not read".to_string()
            )
        );
    }

    #[rstest]
    #[case::ends_the_line("SELECT 1;", true)]
    #[case::trailing_whitespace("SELECT 1; \t", true)]
    #[case::before_a_comment("SELECT 1; -- one", true)]
    #[case::comment_glued_to_it("SELECT 1;-- one", false)]
    #[case::inside_a_comment("SELECT 1 -- one;", false)]
    #[case::not_last("SELECT 1; SELECT 2", false)]
    #[case::alone(";", true)]
    #[case::empty("", false)]
    #[case::comment_only("-- ;", false)]
    #[case::before_a_comment_without_a_space_after_the_dashes("SELECT 1; --one", true)]
    #[case::inside_a_comment_without_a_space_after_the_dashes("SELECT 1 --one;", false)]
    fn a_line_ends_a_statement_when_its_last_word_before_a_comment_ends_in_a_semicolon(
        #[case] line: &str,
        #[case] ends: bool,
    ) {
        assert_eq!(ends_with_semicolon(line), ends);
    }
}
