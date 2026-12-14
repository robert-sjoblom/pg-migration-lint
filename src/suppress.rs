//! Suppression directive parsing
//!
//! Parses inline comments for suppression directives in both SQL and XML formats:
//! - SQL: `-- pgm-lint:suppress PGM001` - suppress next statement
//! - SQL: `-- pgm-lint:suppress-file PGM001,PGM501` - suppress entire file
//! - XML: `<!-- pgm-lint:suppress PGM001 -->` - suppress the changeset it stands above or in
//! - XML: `<!-- pgm-lint:suppress-file PGM001,PGM501 -->` - suppress entire file
//! - YAML: `# pgm-lint:suppress PGM001` - suppress the changeset or the change it stands above
//! - YAML: `# pgm-lint:suppress-file PGM001,PGM501` - suppress entire file

use crate::input::without_byte_order_mark;
use std::{
    collections::{HashMap, HashSet},
    ops::RangeInclusive,
    path::Path,
    str::FromStr,
};

use crate::rules::{RuleId, WrittenRuleId};

/// Parsed suppression directives from a single file.
#[derive(Debug, Default)]
pub struct Suppressions {
    /// Rules suppressed for the entire file.
    file_level: HashSet<RuleId>,

    /// Rules suppressed for a specific line (the statement after the comment).
    /// Key: line number of the statement (not the comment).
    line_level: HashMap<usize, HashSet<RuleId>>,

    /// Rules suppressed for a line that only a unit placed on its changeset's
    /// line reads ([`SuppressionScope::StatementOrChangeset`]): a
    /// `--changeset` line of a formatted SQL changelog, and the lines of the
    /// YAML node under a `#` directive. A unit whose loader does not know
    /// the changeset's line has finding lines counted from the changeset,
    /// which would meet these lines by accident.
    changelog_line_level: HashMap<usize, HashSet<RuleId>>,
}

impl Suppressions {
    /// Return all distinct rule IDs referenced by any suppression directive.
    pub fn rule_ids(&self) -> HashSet<RuleId> {
        let mut ids: HashSet<RuleId> = self.file_level.iter().cloned().collect();
        for rules in self
            .line_level
            .values()
            .chain(self.changelog_line_level.values())
        {
            ids.extend(rules.iter());
        }
        ids
    }

    fn is_suppressed_on_a_changelog_line(&self, rule_id: RuleId, line: usize) -> bool {
        self.changelog_line_level
            .get(&line)
            .is_some_and(|rules| rules.contains(&rule_id))
    }

    /// Check if a rule is suppressed at a given line.
    pub fn is_suppressed(&self, rule_id: crate::rules::RuleId, statement_line: usize) -> bool {
        // Check file-level suppressions
        if self.file_level.contains(&rule_id) {
            return true;
        }

        // Check line-level suppressions
        if let Some(rules) = self.line_level.get(&statement_line)
            && rules.contains(&rule_id)
        {
            return true;
        }

        false
    }

    /// Check if a rule is suppressed for a finding at `finding_line` of a
    /// unit with the given `scope`.
    ///
    /// In a [`SuppressionScope::Changeset`] the finding's own line is not
    /// looked at: a next-statement directive that targets any line of the
    /// changeset covers every finding of the changeset.
    /// In a [`SuppressionScope::StatementOrChangeset`] a directive covers the
    /// finding on the line it targets, and every finding of the changeset
    /// when it targets the line that opens the changeset.
    pub fn is_suppressed_in(
        &self,
        rule_id: RuleId,
        finding_line: usize,
        scope: &SuppressionScope,
    ) -> bool {
        match scope {
            SuppressionScope::Statement => self.is_suppressed(rule_id, finding_line),
            SuppressionScope::StatementOrChangeset { changeset_line } => {
                self.is_suppressed(rule_id, finding_line)
                    || self.is_suppressed_on_a_changelog_line(rule_id, finding_line)
                    || self.is_suppressed_on_a_changelog_line(rule_id, *changeset_line)
            }
            SuppressionScope::Changeset(lines) => {
                self.file_level.contains(&rule_id)
                    || self.line_level.iter().any(|(target_line, rules)| {
                        lines.contains(target_line) && rules.contains(&rule_id)
                    })
            }
        }
    }
}

/// What a next-statement suppression directive covers in one migration unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuppressionScope {
    /// The statement on the line the directive targets. A finding's line is
    /// a line of the source file, as in a plain SQL migration.
    Statement,
    /// Every finding of the Liquibase XML changeset on these lines of the
    /// source file. The lines of such a unit's findings count the SQL
    /// statements Liquibase generated, not lines of the XML, so they cannot
    /// be matched against the line a directive targets.
    Changeset(RangeInclusive<usize>),
    /// The statement on the line the directive targets, as in
    /// [`Statement`](Self::Statement), or every finding of the Liquibase
    /// formatted SQL, YAML or JSON changeset that opens on `changeset_line`
    /// when the directive targets that line. The lines of such a unit's
    /// findings are lines of the source file.
    StatementOrChangeset {
        /// The `--changeset` line, or the line of the `changeSet` key.
        changeset_line: usize,
    },
}

impl SuppressionScope {
    /// The scope for a unit of `source` that the loader places on line
    /// `unit_line` (1-based, `MigrationUnit::source_line_offset`).
    ///
    /// It is [`SuppressionScope::Changeset`] when that line is in the opening
    /// tag of a Liquibase XML `<changeSet>` element: the `<changeSet` line
    /// itself, or a later line of a tag whose attributes are wrapped over
    /// several lines (the bridge reports the line of the `id` attribute). The
    /// scope runs from the `<changeSet` line through the line that closes the
    /// element, or to the line before the next `<changeSet>` when no closing
    /// tag comes first.
    ///
    /// It is [`SuppressionScope::StatementOrChangeset`] when that line opens
    /// a changeset of another Liquibase format: a `--changeset` line of a
    /// formatted SQL changelog, or the line of a `changeSet` key in YAML or
    /// JSON.
    ///
    /// Anything else is [`SuppressionScope::Statement`]: a plain SQL file, or
    /// a Liquibase unit whose changeset line is not known.
    pub fn of_unit(source: &str, unit_line: usize) -> Self {
        let lines: Vec<&str> = without_byte_order_mark(source).lines().collect();
        let Some(opening_index) = changeset_opening_tag_index(&lines, unit_line) else {
            let unit_text = unit_line
                .checked_sub(1)
                .and_then(|index| lines.get(index))
                .map_or("", |line| line.trim());
            let opens_a_changeset = (is_formatted_sql_changelog(&lines)
                && opens_a_formatted_sql_changeset(unit_text))
                || names_a_yaml_change_set(unit_text);
            return if opens_a_changeset {
                Self::StatementOrChangeset {
                    changeset_line: unit_line,
                }
            } else {
                Self::Statement
            };
        };
        let opening_line = opening_index + 1;
        if lines[opening_index].contains(CHANGESET_CLOSE) {
            return Self::Changeset(opening_line..=opening_line);
        }

        let mut last_line = opening_line;
        for (index, line) in lines.iter().enumerate().skip(opening_line) {
            if line.contains(CHANGESET_OPEN) {
                break;
            }
            last_line = index + 1;
            if line.contains(CHANGESET_CLOSE) {
                break;
            }
        }
        Self::Changeset(opening_line..=last_line)
    }
}

const CHANGESET_OPEN: &str = "<changeSet";
const CHANGESET_CLOSE: &str = "</changeSet>";

/// The 0-based index of the `<changeSet` line whose opening tag holds line
/// `unit_line` (1-based), if that line is in such a tag.
fn changeset_opening_tag_index(lines: &[&str], unit_line: usize) -> Option<usize> {
    let unit_index = unit_line.checked_sub(1)?;
    if lines.get(unit_index)?.contains(CHANGESET_OPEN) {
        return Some(unit_index);
    }
    for index in (0..unit_index).rev() {
        let line = lines[index];
        if let Some((_, after_tag_name)) = line.rsplit_once(CHANGESET_OPEN) {
            return (!after_tag_name.contains('>')).then_some(index);
        }
        if line.contains(['<', '>']) {
            return None;
        }
    }
    None
}

/// Whether the lines are those of a Liquibase formatted SQL changelog: the
/// first line that is not blank is the `--liquibase formatted sql` header.
fn is_formatted_sql_changelog(lines: &[&str]) -> bool {
    lines
        .iter()
        .map(|line| line.trim())
        .find(|line| !line.is_empty())
        .and_then(|header| header.strip_prefix("--"))
        .map(|header| header.trim_start().to_ascii_lowercase())
        .and_then(|header| {
            header
                .strip_prefix("liquibase")
                .map(|rest| rest.trim_start().starts_with("formatted"))
        })
        .unwrap_or(false)
}

/// Whether a trimmed line of a formatted SQL changelog opens a changeset:
/// `--changeset author:id`, in any letter case.
fn opens_a_formatted_sql_changeset(trimmed: &str) -> bool {
    let Some(after_dashes) = trimmed.strip_prefix("--") else {
        return false;
    };
    let after_dashes = after_dashes.trim_start();
    const KEYWORD: &str = "changeset";
    after_dashes
        .get(..KEYWORD.len())
        .is_some_and(|keyword| keyword.eq_ignore_ascii_case(KEYWORD))
        && after_dashes[KEYWORD.len()..].starts_with(char::is_whitespace)
}

/// Whether a trimmed line holds the `changeSet` key of a YAML or JSON
/// changelog: `- changeSet:`, `changeSet:` or `"changeSet": {`.
fn names_a_yaml_change_set(trimmed: &str) -> bool {
    let key = trimmed
        .strip_prefix('-')
        .map_or(trimmed, |after_dash| after_dash.trim_start());
    ["changeSet", "\"changeSet\"", "'changeSet'"]
        .iter()
        .filter_map(|written| key.strip_prefix(written))
        .any(|after_key| after_key.trim_start().starts_with(':'))
}

/// The comments a file's suppression directives are written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommentSyntax {
    /// `-- ...` and single-line `<!-- ... -->`: SQL files and XML changelogs.
    SqlAndXml,
    /// `# ...` as well: a YAML changelog, whose `sql` changes can hold SQL
    /// comments too.
    Yaml,
}

impl CommentSyntax {
    fn of_file(file: &Path) -> Self {
        let is_yaml = file
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("yaml") || extension.eq_ignore_ascii_case("yml")
            });
        if is_yaml { Self::Yaml } else { Self::SqlAndXml }
    }

    fn is_comment_line(self, trimmed: &str) -> bool {
        is_comment_line(trimmed) || (self == Self::Yaml && trimmed.starts_with('#'))
    }

    fn directive_in(self, trimmed: &str) -> Option<Directive<'_>> {
        extract_directive(trimmed).or_else(|| {
            (self == Self::Yaml)
                .then(|| trimmed.strip_prefix('#'))
                .flatten()
                .and_then(|body| parse_directive_body(body.trim()))
        })
    }
}

/// The kind of suppression directive found in a comment.
enum Directive<'a> {
    /// `pgm-lint:suppress-file RULES` — file-level suppression.
    File(&'a str),
    /// `pgm-lint:suppress RULES` — next-statement suppression.
    NextStatement(&'a str),
}

/// Try to extract a suppression directive from a single line of source text.
///
/// Recognises both SQL-style (`-- pgm-lint:suppress ...`) and XML-style
/// (`<!-- pgm-lint:suppress ... -->`) single-line comments. Multi-line XML
/// comments are intentionally not supported.
///
/// Returns `Some(Directive)` with the trailing rules string if a directive
/// was found, or `None` otherwise.
fn extract_directive(trimmed: &str) -> Option<Directive<'_>> {
    // Try SQL-style comment first: "-- pgm-lint:suppress..."
    if let Some(rest) = trimmed.strip_prefix("--").map(|s| s.trim()) {
        return parse_directive_body(rest);
    }

    // Try XML-style comment: "<!-- pgm-lint:suppress... -->"
    // Must be a single-line comment: starts with "<!--" and ends with "-->".
    if let Some(inner) = trimmed.strip_prefix("<!--")
        && let Some(body) = inner.strip_suffix("-->")
    {
        let body = body.trim();
        return parse_directive_body(body);
    }

    None
}

/// Parse the body of a comment (after stripping the comment delimiters) for
/// a suppression directive.
fn parse_directive_body(body: &str) -> Option<Directive<'_>> {
    // Check file-level first (more specific prefix).
    if let Some(rules_str) = body.strip_prefix("pgm-lint:suppress-file") {
        return Some(Directive::File(rules_str.trim()));
    }
    if let Some(rules_str) = body.strip_prefix("pgm-lint:suppress") {
        return Some(Directive::NextStatement(rules_str.trim()));
    }
    None
}

/// Check whether a line is a comment (SQL or XML style).
///
/// Used when scanning forward to find the next non-comment, non-empty line
/// for next-statement suppression.
fn is_comment_line(trimmed: &str) -> bool {
    if trimmed.starts_with("--") {
        return true;
    }
    // Single-line XML comment
    if trimmed.starts_with("<!--") && trimmed.ends_with("-->") {
        return true;
    }
    false
}

/// The index of the line that ends the multi-line XML comment opening on
/// line `index`: that line starts with `<!--`, does not close the comment,
/// and a later line ends with `-->`. `None` for any other line, also for a
/// `<!--` that nothing closes.
fn multi_line_xml_comment_end(lines: &[&str], index: usize) -> Option<usize> {
    let opening = lines.get(index)?.trim();
    if !opening.starts_with("<!--") || opening.contains("-->") {
        return None;
    }
    lines
        .iter()
        .enumerate()
        .skip(index + 1)
        .find(|(_, line)| line.contains("-->"))
        .filter(|(_, line)| line.trim().ends_with("-->"))
        .map(|(end, _)| end)
}

/// Parse suppression comments from source text.
///
/// Supports both SQL-style (`-- pgm-lint:...`) and XML-style
/// (`<!-- pgm-lint:... -->`) single-line comments. A next-statement
/// directive targets the next line that is not empty and not in a comment;
/// a multi-line XML comment is skipped like a single-line one. In a
/// Liquibase formatted SQL changelog a `--changeset` line is not passed over
/// as a comment: a directive directly above it targets it, which
/// [`SuppressionScope::StatementOrChangeset`] reads as the whole changeset.
/// Must be called before IR parsing (operates on raw text). A UTF-8 byte
/// order mark at the start of the text is skipped, so a directive on the
/// first line is read.
pub fn parse_suppressions(source: &str) -> Suppressions {
    parse_suppressions_written_as(source, CommentSyntax::SqlAndXml)
}

/// Parse the suppression comments of the migration file `file`, whose text
/// is `source`, as [`parse_suppressions`] does. In a YAML file (`.yaml`,
/// `.yml`) a directive may also be a `#` comment
/// (`# pgm-lint:suppress PGM001`), and `#` comments are passed over on the
/// way to the line a directive targets.
pub fn parse_suppressions_of_file(source: &str, file: &Path) -> Suppressions {
    parse_suppressions_written_as(source, CommentSyntax::of_file(file))
}

fn parse_suppressions_written_as(source: &str, syntax: CommentSyntax) -> Suppressions {
    let mut suppressions = Suppressions::default();
    let lines: Vec<&str> = without_byte_order_mark(source).lines().collect();
    let is_formatted_sql = is_formatted_sql_changelog(&lines);

    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        let Some(directive) = syntax.directive_in(trimmed) else {
            continue;
        };
        match directive {
            Directive::File(rules_str) => {
                let rules = rules_written_in(rules_str, "suppress-file comment");
                suppressions.file_level.extend(rules);
            }
            Directive::NextStatement(rules_str) => {
                let rules = rules_written_in(rules_str, "suppression comment");
                let is_yaml_comment = syntax == CommentSyntax::Yaml && trimmed.starts_with('#');
                let targets = targets_of_the_directive(&lines, idx, syntax, is_formatted_sql);
                let (statement_index, changelog_indexes) = if is_yaml_comment {
                    (None, targets.yaml_node_indexes(&lines, syntax))
                } else {
                    (
                        targets.next_line_index,
                        targets.changeset_line_index.into_iter().collect(),
                    )
                };
                if let Some(target_index) = statement_index {
                    suppressions
                        .line_level
                        .entry(target_index + 1)
                        .or_default()
                        .extend(rules.iter().copied());
                }
                for target_index in changelog_indexes {
                    suppressions
                        .changelog_line_level
                        .entry(target_index + 1)
                        .or_default()
                        .extend(rules.iter().copied());
                }
            }
        }
    }

    suppressions
}

/// The rules a directive lists. A removed rule is left out silently, an
/// unknown one with a warning on stderr that names the kind of comment.
fn rules_written_in(rules_str: &str, comment_kind: &str) -> Vec<RuleId> {
    rules_str
        .split(',')
        .filter_map(|rule_id| {
            let rule_id = rule_id.trim();
            match WrittenRuleId::from_str(rule_id) {
                Ok(WrittenRuleId::Existing(rule_id)) => Some(rule_id),
                Ok(WrittenRuleId::Removed(_)) => None,
                Err(_) => {
                    crate::stderr_line!(
                        "Warning: unknown rule '{rule_id}' in {comment_kind}, ignoring"
                    );
                    None
                }
            }
        })
        .collect()
}

/// The lines that the next-statement directive on one line targets, as
/// 0-based indexes.
#[derive(Debug, Default)]
struct DirectiveTargets {
    /// The next line that is not empty and not in a comment.
    next_line_index: Option<usize>,
    /// In a formatted SQL changelog, the first `--changeset` line passed
    /// over on the way to that line.
    changeset_line_index: Option<usize>,
}

impl DirectiveTargets {
    /// Every line of the YAML node that starts on the next line, which is
    /// what a `#` directive covers: a change's statements are reported on
    /// several of them.
    fn yaml_node_indexes(&self, lines: &[&str], syntax: CommentSyntax) -> Vec<usize> {
        self.next_line_index
            .into_iter()
            .flat_map(|first_index| {
                std::iter::once(first_index).chain(later_line_indexes_of_the_yaml_node(
                    lines,
                    first_index,
                    syntax,
                ))
            })
            .collect()
    }
}

fn targets_of_the_directive(
    lines: &[&str],
    directive_index: usize,
    syntax: CommentSyntax,
    is_formatted_sql: bool,
) -> DirectiveTargets {
    let mut targets = DirectiveTargets::default();
    let mut multi_line_comment_end = None;
    for (next_idx, next_line_raw) in lines.iter().enumerate().skip(directive_index + 1) {
        if multi_line_comment_end.is_some_and(|end| next_idx <= end) {
            continue;
        }
        let next_line = next_line_raw.trim();
        multi_line_comment_end = multi_line_xml_comment_end(lines, next_idx);
        if multi_line_comment_end.is_some() || next_line.is_empty() {
            continue;
        }
        if syntax.is_comment_line(next_line) {
            if is_formatted_sql
                && targets.changeset_line_index.is_none()
                && opens_a_formatted_sql_changeset(next_line)
            {
                targets.changeset_line_index = Some(next_idx);
            }
            continue;
        }
        targets.next_line_index = Some(next_idx);
        break;
    }
    targets
}

/// The 0-based indexes of the lines after `first_index` that belong to the
/// YAML node starting there: those before the next line that is indented no
/// deeper than it. Blank lines and comment lines do not end the node, and
/// neither do the items of a sequence written at the indentation of its key
/// (`changes:` followed by `- createIndex:` in the same column).
fn later_line_indexes_of_the_yaml_node(
    lines: &[&str],
    first_index: usize,
    syntax: CommentSyntax,
) -> Vec<usize> {
    let indentation = |line: &str| line.len() - line.trim_start().len();
    let is_sequence_item = |trimmed: &str| trimmed == "-" || trimmed.starts_with("- ");
    let node_indentation = indentation(lines[first_index]);
    let node_is_a_key = !is_sequence_item(lines[first_index].trim());
    lines
        .iter()
        .enumerate()
        .skip(first_index + 1)
        .take_while(|(_, line)| {
            let trimmed = line.trim();
            trimmed.is_empty()
                || syntax.is_comment_line(trimmed)
                || indentation(line) > node_indentation
                || (node_is_a_key
                    && indentation(line) == node_indentation
                    && is_sequence_item(trimmed))
        })
        .map(|(index, _)| index)
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::rules::RuleId;

    use super::*;

    #[test]
    fn a_file_directive_on_the_first_line_after_a_byte_order_mark_is_read() {
        let source = "\u{feff}-- pgm-lint:suppress-file PGM502\nCREATE TABLE foo (id int);\n";

        let suppressions = parse_suppressions(source);

        assert!(suppressions.is_suppressed(RuleId::Pgm502, 2));
    }

    #[test]
    fn a_statement_directive_on_the_first_line_after_a_byte_order_mark_is_read() {
        let source = "\u{feff}-- pgm-lint:suppress PGM502\nCREATE TABLE foo (id int);\n";

        let suppressions = parse_suppressions(source);

        assert!(suppressions.is_suppressed(RuleId::Pgm502, 2));
        assert!(!suppressions.is_suppressed(RuleId::Pgm502, 3));
    }

    #[test]
    fn lower_case_rule_ids_suppress_like_upper_case_ones() {
        let source = "-- pgm-lint:suppress-file pgm001\n-- pgm-lint:suppress pgm501\nCREATE INDEX idx_foo ON foo(id);\n";

        let suppressions = parse_suppressions(source);
        assert!(suppressions.is_suppressed(RuleId::Pgm001, 3));
        assert!(suppressions.is_suppressed(RuleId::Pgm501, 3));
    }

    #[test]
    fn lower_case_rule_ids_in_xml_comments_suppress_like_upper_case_ones() {
        let source = "<!-- pgm-lint:suppress-file pgm001 -->\n<!-- pgm-lint:suppress Pgm501 -->\n<changeSet id=\"1\" author=\"a\">\n";

        let suppressions = parse_suppressions(source);
        assert!(suppressions.is_suppressed(RuleId::Pgm001, 3));
        assert!(suppressions.is_suppressed(RuleId::Pgm501, 3));
        assert!(!suppressions.is_suppressed(RuleId::Pgm501, 4));
    }

    #[test]
    fn a_lower_case_removed_rule_leaves_the_other_rules_of_the_comment_suppressed() {
        let source = "-- pgm-lint:suppress-file pgm023,pgm001\n-- pgm-lint:suppress pgm023,pgm501\nCREATE INDEX idx_foo ON foo(id);\n";

        let suppressions = parse_suppressions(source);
        assert!(suppressions.is_suppressed(RuleId::Pgm001, 3));
        assert!(suppressions.is_suppressed(RuleId::Pgm501, 3));
    }

    #[test]
    fn test_file_level_suppression() {
        let source = r#"
-- pgm-lint:suppress-file PGM001,PGM501

CREATE TABLE foo (id int);
CREATE INDEX idx_foo ON foo(id);
"#;

        let suppressions = parse_suppressions(source);
        assert!(suppressions.is_suppressed(RuleId::Pgm001, 5));
        assert!(suppressions.is_suppressed(RuleId::Pgm501, 5));
        assert!(!suppressions.is_suppressed(RuleId::Pgm002, 5));
    }

    #[test]
    fn test_next_statement_suppression() {
        let source = r#"
CREATE TABLE foo (id int);

-- pgm-lint:suppress PGM001
CREATE INDEX idx_foo ON foo(id);
"#;

        let suppressions = parse_suppressions(source);
        assert!(suppressions.is_suppressed(RuleId::Pgm001, 5));
        assert!(!suppressions.is_suppressed(RuleId::Pgm001, 2));
    }

    #[test]
    fn test_multiple_rules_next_statement() {
        let source = r#"
-- pgm-lint:suppress PGM001, PGM002
CREATE INDEX idx_foo ON foo(id);
"#;

        let suppressions = parse_suppressions(source);
        assert!(suppressions.is_suppressed(RuleId::Pgm001, 3));
        assert!(suppressions.is_suppressed(RuleId::Pgm002, 3));
    }

    #[test]
    fn test_xml_comment_suppress() {
        let source = r#"<?xml version="1.0" encoding="UTF-8"?>
<databaseChangeLog>
    <!-- pgm-lint:suppress PGM001 -->
    <changeSet id="1" author="dev">
        <createIndex indexName="idx_foo" tableName="foo">
            <column name="bar"/>
        </createIndex>
    </changeSet>
</databaseChangeLog>"#;

        let suppressions = parse_suppressions(source);
        // The next non-comment, non-empty line after line 3 is line 4 (<changeSet>)
        assert!(
            suppressions.is_suppressed(RuleId::Pgm001, 4),
            "PGM001 should be suppressed on line 4"
        );
        assert!(
            !suppressions.is_suppressed(RuleId::Pgm002, 4),
            "PGM002 should NOT be suppressed"
        );
    }

    #[test]
    fn test_xml_comment_suppress_multiple() {
        let source = r#"<?xml version="1.0" encoding="UTF-8"?>
<databaseChangeLog>
    <!-- pgm-lint:suppress PGM001,PGM501 -->
    <changeSet id="1" author="dev">
        <sql>CREATE INDEX idx_foo ON foo(bar);</sql>
    </changeSet>
</databaseChangeLog>"#;

        let suppressions = parse_suppressions(source);
        assert!(suppressions.is_suppressed(RuleId::Pgm001, 4));
        assert!(suppressions.is_suppressed(RuleId::Pgm501, 4));
        assert!(!suppressions.is_suppressed(RuleId::Pgm002, 4));
    }

    #[test]
    fn test_xml_comment_suppress_file() {
        let source = r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- pgm-lint:suppress-file PGM001,PGM501 -->
<databaseChangeLog>
    <changeSet id="1" author="dev">
        <sql>CREATE INDEX idx_foo ON foo(bar);</sql>
    </changeSet>
</databaseChangeLog>"#;

        let suppressions = parse_suppressions(source);
        assert!(suppressions.is_suppressed(RuleId::Pgm001, 5));
        assert!(suppressions.is_suppressed(RuleId::Pgm501, 5));
        assert!(suppressions.is_suppressed(RuleId::Pgm001, 99));
        assert!(!suppressions.is_suppressed(RuleId::Pgm002, 5));
    }

    #[test]
    fn test_xml_comment_whitespace_variants() {
        // No space after <!--
        let source1 = "<!--pgm-lint:suppress PGM001-->\n<changeSet id=\"1\" author=\"dev\">";
        let s1 = parse_suppressions(source1);
        assert!(
            s1.is_suppressed(RuleId::Pgm001, 2),
            "No-space variant should parse"
        );

        // Extra spaces around directive
        let source2 = "<!--  pgm-lint:suppress PGM001  -->\n<changeSet id=\"1\" author=\"dev\">";
        let s2 = parse_suppressions(source2);
        assert!(
            s2.is_suppressed(RuleId::Pgm001, 2),
            "Extra-space variant should parse"
        );

        // Indented XML comment
        let source3 =
            "    <!-- pgm-lint:suppress PGM001 -->\n    <changeSet id=\"1\" author=\"dev\">";
        let s3 = parse_suppressions(source3);
        assert!(
            s3.is_suppressed(RuleId::Pgm001, 2),
            "Indented variant should parse"
        );

        // File-level with no space
        let source4 = "<!--pgm-lint:suppress-file PGM001-->\n<something>";
        let s4 = parse_suppressions(source4);
        assert!(
            s4.is_suppressed(RuleId::Pgm001, 2),
            "File-level no-space variant should parse"
        );
    }

    #[test]
    fn test_mixed_sql_and_xml_comments() {
        // A file with both SQL and XML comment styles
        let source = r#"-- pgm-lint:suppress-file PGM501
<!-- pgm-lint:suppress PGM001 -->
CREATE INDEX idx_foo ON foo(bar);
<!-- pgm-lint:suppress PGM002 -->
ALTER TABLE foo ADD COLUMN baz int;
"#;

        let suppressions = parse_suppressions(source);
        // File-level from SQL comment
        assert!(
            suppressions.is_suppressed(RuleId::Pgm501, 3),
            "PGM501 file-level from SQL comment"
        );
        assert!(
            suppressions.is_suppressed(RuleId::Pgm501, 5),
            "PGM501 file-level applies everywhere"
        );
        // Line-level from XML comment on line 2 -> targets line 3
        assert!(
            suppressions.is_suppressed(RuleId::Pgm001, 3),
            "PGM001 from XML comment targets line 3"
        );
        assert!(
            !suppressions.is_suppressed(RuleId::Pgm001, 5),
            "PGM001 should NOT apply to line 5"
        );
        // Line-level from XML comment on line 4 -> targets line 5
        assert!(
            suppressions.is_suppressed(RuleId::Pgm002, 5),
            "PGM002 from XML comment targets line 5"
        );
    }

    #[test]
    fn test_xml_comment_skips_other_xml_comments_to_find_statement() {
        // XML suppress comment followed by another XML comment before the statement
        let source = r#"<!-- pgm-lint:suppress PGM001 -->
<!-- This is just a regular XML comment -->
<changeSet id="1" author="dev">"#;

        let suppressions = parse_suppressions(source);
        // Should skip the regular XML comment (line 2) and target line 3
        assert!(
            suppressions.is_suppressed(RuleId::Pgm001, 3),
            "Should skip XML comment lines to find the next statement"
        );
        assert!(
            !suppressions.is_suppressed(RuleId::Pgm001, 2),
            "Should not target the intermediate comment line"
        );
    }

    #[test]
    fn test_multiline_xml_comment_not_matched() {
        // Multi-line XML comments should NOT be matched as suppressions.
        // Only single-line <!-- ... --> on one line should be parsed.
        let source = "<!--\npgm-lint:suppress PGM001\n-->\n<changeSet id=\"1\" author=\"dev\">";

        let suppressions = parse_suppressions(source);
        assert!(
            !suppressions.is_suppressed(RuleId::Pgm001, 4),
            "Multi-line XML comment should NOT match"
        );
    }

    #[test]
    fn test_rule_ids_returns_line_level_rules() {
        // Kills mutants on rule_ids(): ensures line-level rules are included
        // in the returned set (not just file-level ones).
        let source = "-- pgm-lint:suppress PGM002\nCREATE INDEX idx ON foo(bar);";
        let suppressions = parse_suppressions(source);
        let ids = suppressions.rule_ids();

        assert_eq!(ids.len(), 1, "should contain exactly 1 rule ID");
        assert!(ids.contains(&RuleId::Pgm002), "should contain PGM002");
    }

    #[test]
    fn test_rule_ids_combines_file_and_line_level() {
        // Kills mutants on rule_ids(): ensures both file-level and line-level
        // sources are merged into the result.
        let source = "-- pgm-lint:suppress-file PGM001\n-- pgm-lint:suppress PGM002\nCREATE INDEX idx ON foo(bar);";
        let suppressions = parse_suppressions(source);
        let ids = suppressions.rule_ids();

        assert_eq!(ids.len(), 2, "should contain 2 distinct rule IDs");
        assert!(
            ids.contains(&RuleId::Pgm001),
            "should contain file-level PGM001"
        );
        assert!(
            ids.contains(&RuleId::Pgm002),
            "should contain line-level PGM002"
        );
    }

    #[test]
    fn a_removed_rule_in_sql_directives_leaves_their_other_rules_suppressed() {
        let source = "-- pgm-lint:suppress-file PGM023,PGM001\n\
                      -- pgm-lint:suppress PGM002,PGM023\n\
                      DROP INDEX idx;";
        let suppressions = parse_suppressions(source);

        assert_eq!(
            suppressions.rule_ids(),
            HashSet::from([RuleId::Pgm001, RuleId::Pgm002])
        );
        assert!(suppressions.is_suppressed(RuleId::Pgm001, 3));
        assert!(suppressions.is_suppressed(RuleId::Pgm002, 3));
    }

    #[test]
    fn a_removed_rule_in_xml_directives_leaves_their_other_rules_suppressed() {
        let source = "<!-- pgm-lint:suppress-file PGM023,PGM001 -->\n\
                      <!-- pgm-lint:suppress PGM002,PGM023 -->\n\
                      <changeSet id=\"1\" author=\"dev\">";
        let suppressions = parse_suppressions(source);

        assert_eq!(
            suppressions.rule_ids(),
            HashSet::from([RuleId::Pgm001, RuleId::Pgm002])
        );
        assert!(suppressions.is_suppressed(RuleId::Pgm001, 3));
        assert!(suppressions.is_suppressed(RuleId::Pgm002, 3));
    }

    #[test]
    fn a_directive_that_names_only_a_removed_rule_suppresses_nothing() {
        let sql = parse_suppressions("-- pgm-lint:suppress PGM023\nDROP INDEX idx;");
        let xml = parse_suppressions("<!-- pgm-lint:suppress-file PGM023 -->\n<changeSet/>");

        assert!(sql.rule_ids().is_empty());
        assert!(xml.rule_ids().is_empty());
    }

    #[test]
    fn test_is_comment_line_requires_both_start_and_end_for_xml() {
        // Kills mutant: replace && with || in is_comment_line (line 106).
        //
        // A line starting with "<!--" but NOT ending with "-->" should NOT
        // be considered a comment line. With the correct &&, such a line is
        // not a comment and becomes the target of a preceding suppress
        // directive. With ||, it would be wrongly treated as a comment and
        // skipped, leaving the suppress directive with no target.
        let source = "-- pgm-lint:suppress PGM001\n<!-- unclosed xml tag";
        let suppressions = parse_suppressions(source);

        assert!(
            suppressions.is_suppressed(RuleId::Pgm001, 2),
            "Line starting with <!-- but not ending with --> is NOT a comment; \
             it should be the target of the suppress directive"
        );
    }

    #[test]
    fn test_is_comment_line_xml_open_only_followed_by_real_statement() {
        // Kills mutant: replace && with || in is_comment_line (line 106).
        //
        // With ||, a line ending with "-->" (but not starting with "<!--")
        // would also be wrongly treated as a comment. Verify it is not.
        let source = "-- pgm-lint:suppress PGM001\nsome content -->";
        let suppressions = parse_suppressions(source);
        assert!(
            suppressions.is_suppressed(RuleId::Pgm001, 2),
            "Line ending with --> but not starting with <!-- is NOT a comment; \
             it should be the target of the suppress directive"
        );
    }

    #[test]
    fn test_is_comment_line_and_vs_or_with_intervening_unclosed_xml() {
        // Kills mutant: replace && with || in is_comment_line (line 106).
        //
        // Suppress directive followed by an unclosed XML tag, then the real
        // statement. With &&, the unclosed tag is NOT a comment, so the
        // directive targets it (line 2). With ||, the unclosed tag IS
        // wrongly treated as a comment and the directive would skip to
        // line 3 instead.
        let source = "-- pgm-lint:suppress PGM001\n<!-- not closed\nCREATE TABLE foo (id int);";
        let suppressions = parse_suppressions(source);

        assert!(
            suppressions.is_suppressed(RuleId::Pgm001, 2),
            "Unclosed XML tag (line 2) is not a comment; directive should target it"
        );
        assert!(
            !suppressions.is_suppressed(RuleId::Pgm001, 3),
            "Directive should NOT skip past unclosed XML to target line 3"
        );
    }

    #[test]
    fn test_skip_arithmetic_equivalent_mutant_coverage() {
        // Targets mutant: replace + with * in skip(idx + 1) (line 136).
        //
        // Analysis: skip(idx + 1) vs skip(idx * 1) = skip(idx). The
        // directive line at index idx is always a comment (detected by
        // is_comment_line), so re-examining it via skip(idx) has no
        // observable effect -- the comment is simply skipped again.
        // This mutation is equivalent and cannot be killed by any test.
        // This test documents the equivalence and verifies the basic
        // arithmetic is correct for various directive positions.

        // Directive on first line (idx=0):
        // skip(0+1)=skip(1) vs skip(0*1)=skip(0): both find line 2
        let s1 = parse_suppressions("-- pgm-lint:suppress PGM001\nCREATE TABLE t(id int);");
        assert!(s1.is_suppressed(RuleId::Pgm001, 2));
        assert!(!s1.is_suppressed(RuleId::Pgm001, 1));

        // Directive on third line (idx=2):
        // skip(2+1)=skip(3) vs skip(2*1)=skip(2): both find line 4
        let s2 = parse_suppressions(
            "CREATE TABLE t(id int);\n\n-- pgm-lint:suppress PGM001\nCREATE INDEX i ON t(id);",
        );
        assert!(s2.is_suppressed(RuleId::Pgm001, 4));
        assert!(!s2.is_suppressed(RuleId::Pgm001, 3));
    }

    const FOUR_CHANGESETS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<databaseChangeLog>
    <!-- pgm-lint:suppress PGM001 -->
    <changeSet id="1" author="dev">
        <createIndex indexName="idx_a" tableName="orders"><column name="a"/></createIndex>
        <!-- pgm-lint:suppress PGM502 -->
        <createTable tableName="audit"><column name="event" type="text"/></createTable>
    </changeSet>

    <changeSet id="2" author="dev">
        <createIndex indexName="idx_c" tableName="orders"><column name="c"/></createIndex>
    </changeSet>
    <changeSet id="3" author="dev"><sql>CREATE INDEX idx_d ON orders (d);</sql></changeSet>
    <changeSet id="4" author="dev" runInTransaction="false"/>
</databaseChangeLog>"#;

    #[test]
    fn a_changeset_scope_runs_from_the_opening_line_through_the_closing_line() {
        assert_eq!(
            SuppressionScope::of_unit(FOUR_CHANGESETS, 4),
            SuppressionScope::Changeset(4..=8)
        );
        assert_eq!(
            SuppressionScope::of_unit(FOUR_CHANGESETS, 10),
            SuppressionScope::Changeset(10..=12)
        );
    }

    #[test]
    fn a_changeset_on_one_line_is_its_own_scope() {
        assert_eq!(
            SuppressionScope::of_unit(FOUR_CHANGESETS, 13),
            SuppressionScope::Changeset(13..=13)
        );
    }

    #[test]
    fn a_changeset_without_a_closing_tag_ends_before_the_next_changeset() {
        let source = "<changeSet id=\"1\" author=\"dev\"\n  runInTransaction=\"false\"/>\n<changeSet id=\"2\" author=\"dev\">\n</changeSet>";
        assert_eq!(
            SuppressionScope::of_unit(source, 1),
            SuppressionScope::Changeset(1..=2)
        );
    }

    #[test]
    fn a_unit_that_does_not_start_on_a_changeset_line_has_statement_scope() {
        assert_eq!(
            SuppressionScope::of_unit(FOUR_CHANGESETS, 1),
            SuppressionScope::Statement
        );
        assert_eq!(
            SuppressionScope::of_unit(FOUR_CHANGESETS, 5),
            SuppressionScope::Statement
        );
        assert_eq!(
            SuppressionScope::of_unit("CREATE TABLE t (id int);\n", 1),
            SuppressionScope::Statement
        );
        assert_eq!(
            SuppressionScope::of_unit(FOUR_CHANGESETS, 0),
            SuppressionScope::Statement
        );
        assert_eq!(
            SuppressionScope::of_unit(FOUR_CHANGESETS, 99),
            SuppressionScope::Statement
        );
    }

    const CHANGESET_WITH_WRAPPED_ATTRIBUTES: &str = r#"<databaseChangeLog>
    <!-- pgm-lint:suppress PGM001 -->
    <changeSet
        author="dev"
        id="add-indexes"
        runInTransaction="false">
        <createIndex indexName="idx_a" tableName="orders"><column name="a"/></createIndex>
    </changeSet>
    <changeSet id="next" author="dev">
        <sql
            id="not-a-changeset-attribute">SELECT 1</sql>
    </changeSet>
</databaseChangeLog>"#;

    #[test]
    fn a_unit_on_a_later_line_of_a_wrapped_changeset_tag_has_the_scope_of_that_changeset() {
        for line_in_opening_tag in [3, 4, 5, 6] {
            assert_eq!(
                SuppressionScope::of_unit(CHANGESET_WITH_WRAPPED_ATTRIBUTES, line_in_opening_tag),
                SuppressionScope::Changeset(3..=8),
                "line {line_in_opening_tag}"
            );
        }
    }

    #[test]
    fn a_comment_above_a_wrapped_changeset_tag_covers_the_changeset() {
        let suppressions = parse_suppressions(CHANGESET_WITH_WRAPPED_ATTRIBUTES);
        let id_attribute_line = 5;
        let scope = SuppressionScope::of_unit(CHANGESET_WITH_WRAPPED_ATTRIBUTES, id_attribute_line);

        assert!(suppressions.is_suppressed_in(RuleId::Pgm001, 5, &scope));
        assert!(suppressions.is_suppressed_in(RuleId::Pgm001, 6, &scope));
    }

    #[test]
    fn a_unit_on_a_line_past_the_changeset_opening_tag_has_statement_scope() {
        for line_outside_an_opening_tag in [7, 8, 11] {
            assert_eq!(
                SuppressionScope::of_unit(
                    CHANGESET_WITH_WRAPPED_ATTRIBUTES,
                    line_outside_an_opening_tag
                ),
                SuppressionScope::Statement,
                "line {line_outside_an_opening_tag}"
            );
        }
    }

    #[test]
    fn a_directive_above_a_multi_line_xml_comment_targets_the_line_after_the_comment() {
        let source = "<!-- pgm-lint:suppress PGM001 -->\n<!--\n  small table\n-->\n\n<!--\n  second block -->\n<changeSet id=\"1\" author=\"dev\">\n</changeSet>";
        let suppressions = parse_suppressions(source);

        assert!(suppressions.is_suppressed(RuleId::Pgm001, 8));
        for comment_line in 2..=7 {
            assert!(
                !suppressions.is_suppressed(RuleId::Pgm001, comment_line),
                "line {comment_line}"
            );
        }
        assert!(suppressions.is_suppressed_in(
            RuleId::Pgm001,
            9,
            &SuppressionScope::of_unit(source, 8)
        ));
    }

    #[test]
    fn a_multi_line_xml_comment_that_ends_before_other_text_is_not_skipped() {
        let source =
            "-- pgm-lint:suppress PGM001\n<!-- note\n--> <changeSet id=\"1\" author=\"dev\">";
        let suppressions = parse_suppressions(source);

        assert!(suppressions.is_suppressed(RuleId::Pgm001, 2));
    }

    #[test]
    fn a_comment_above_a_changeset_covers_every_generated_line_of_it() {
        let suppressions = parse_suppressions(FOUR_CHANGESETS);
        let first_changeset = SuppressionScope::of_unit(FOUR_CHANGESETS, 4);

        for generated_line in [4, 5, 6, 40] {
            assert!(
                suppressions.is_suppressed_in(RuleId::Pgm001, generated_line, &first_changeset),
                "line {generated_line}"
            );
        }
        assert!(!suppressions.is_suppressed_in(RuleId::Pgm002, 4, &first_changeset));
    }

    #[test]
    fn a_comment_inside_a_changeset_covers_the_changeset() {
        let suppressions = parse_suppressions(FOUR_CHANGESETS);
        let first_changeset = SuppressionScope::of_unit(FOUR_CHANGESETS, 4);

        assert!(suppressions.is_suppressed_in(RuleId::Pgm502, 4, &first_changeset));
        assert!(suppressions.is_suppressed_in(RuleId::Pgm502, 5, &first_changeset));
    }

    #[test]
    fn a_comment_for_one_changeset_does_not_cover_another() {
        let suppressions = parse_suppressions(FOUR_CHANGESETS);
        let second_changeset = SuppressionScope::of_unit(FOUR_CHANGESETS, 10);

        for generated_line in [4, 7, 10, 11] {
            assert!(
                !suppressions.is_suppressed_in(RuleId::Pgm001, generated_line, &second_changeset),
                "line {generated_line}"
            );
            assert!(
                !suppressions.is_suppressed_in(RuleId::Pgm502, generated_line, &second_changeset),
                "line {generated_line}"
            );
        }
    }

    #[test]
    fn a_file_level_comment_covers_every_changeset() {
        let source = format!("<!-- pgm-lint:suppress-file PGM003 -->\n{FOUR_CHANGESETS}");
        let suppressions = parse_suppressions(&source);

        assert!(suppressions.is_suppressed_in(
            RuleId::Pgm003,
            11,
            &SuppressionScope::of_unit(&source, 11)
        ));
    }

    #[test]
    fn statement_scope_matches_the_finding_line_only() {
        let source =
            "-- pgm-lint:suppress PGM001\nCREATE INDEX a ON t (a);\nCREATE INDEX b ON t (b);\n";
        let suppressions = parse_suppressions(source);
        let scope = SuppressionScope::of_unit(source, 1);

        assert!(suppressions.is_suppressed_in(RuleId::Pgm001, 2, &scope));
        assert!(!suppressions.is_suppressed_in(RuleId::Pgm001, 3, &scope));
    }

    const FORMATTED_SQL_CHANGELOG: &str = "\
--liquibase formatted sql

-- pgm-lint:suppress PGM101
--changeset dev:create-accounts
--comment: the accounts table
CREATE TABLE accounts (id bigint PRIMARY KEY, opened_at timestamp);
CREATE TABLE notes (id bigint PRIMARY KEY, written_at timestamp);

--changeset dev:index-accounts
CREATE INDEX accounts_idx ON accounts (id);
-- pgm-lint:suppress PGM001
--comment: small table
CREATE INDEX accounts_opened_idx ON accounts (opened_at);
";

    #[test]
    fn a_unit_on_a_formatted_sql_changeset_line_has_statement_or_changeset_scope() {
        assert_eq!(
            SuppressionScope::of_unit(FORMATTED_SQL_CHANGELOG, 4),
            SuppressionScope::StatementOrChangeset { changeset_line: 4 }
        );
        assert_eq!(
            SuppressionScope::of_unit("--LIQUIBASE FORMATTED SQL\n-- ChangeSet dev:1\n", 2),
            SuppressionScope::StatementOrChangeset { changeset_line: 2 }
        );
    }

    #[rstest::rstest]
    #[case::statement_line(6)]
    #[case::comment_line(5)]
    #[case::header_line(1)]
    fn a_unit_on_another_line_of_a_formatted_sql_changelog_has_statement_scope(
        #[case] unit_line: usize,
    ) {
        assert_eq!(
            SuppressionScope::of_unit(FORMATTED_SQL_CHANGELOG, unit_line),
            SuppressionScope::Statement
        );
    }

    #[test]
    fn a_changeset_comment_in_a_file_without_the_formatted_sql_header_is_a_comment() {
        let source = "-- pgm-lint:suppress PGM001\n--changeset dev:1\nCREATE INDEX a ON t (a);\n";

        assert_eq!(
            SuppressionScope::of_unit(source, 2),
            SuppressionScope::Statement
        );
        assert!(parse_suppressions(source).is_suppressed(RuleId::Pgm001, 3));
    }

    #[test]
    fn a_comment_above_a_formatted_sql_changeset_line_covers_every_statement_of_it() {
        let suppressions = parse_suppressions(FORMATTED_SQL_CHANGELOG);
        let first_changeset = SuppressionScope::of_unit(FORMATTED_SQL_CHANGELOG, 4);

        assert!(suppressions.is_suppressed_in(RuleId::Pgm101, 6, &first_changeset));
        assert!(suppressions.is_suppressed_in(RuleId::Pgm101, 7, &first_changeset));
        assert!(!suppressions.is_suppressed_in(RuleId::Pgm502, 6, &first_changeset));
    }

    #[test]
    fn a_comment_above_a_formatted_sql_changeset_line_does_not_cover_the_next_changeset() {
        let suppressions = parse_suppressions(FORMATTED_SQL_CHANGELOG);
        let second_changeset = SuppressionScope::of_unit(FORMATTED_SQL_CHANGELOG, 9);

        assert!(!suppressions.is_suppressed_in(RuleId::Pgm101, 10, &second_changeset));
    }

    #[test]
    fn a_comment_above_a_statement_of_a_formatted_sql_changeset_covers_that_statement_only() {
        let suppressions = parse_suppressions(FORMATTED_SQL_CHANGELOG);
        let second_changeset = SuppressionScope::of_unit(FORMATTED_SQL_CHANGELOG, 9);

        assert!(suppressions.is_suppressed_in(RuleId::Pgm001, 13, &second_changeset));
        assert!(!suppressions.is_suppressed_in(RuleId::Pgm001, 10, &second_changeset));
    }

    const YAML_CHANGELOG: &str = "\
databaseChangeLog:
  # pgm-lint:suppress PGM101
  # the accounts table
  - changeSet:
      id: create-accounts
      author: dev
      changes:
        - createTable:
            tableName: accounts
        - createTable:
            tableName: notes
  - changeSet:
      id: index-accounts
      author: dev
      changes:
        - createIndex:
            indexName: accounts_idx
        # pgm-lint:suppress PGM001

        - createIndex:
            indexName: accounts_opened_idx
        - sql:
            sql: |
              -- pgm-lint:suppress PGM001
              CREATE INDEX accounts_id_idx ON accounts (id);
";

    fn yaml_suppressions() -> Suppressions {
        parse_suppressions_of_file(YAML_CHANGELOG, Path::new("db/changelog/001-accounts.yaml"))
    }

    #[rstest::rstest]
    #[case::yaml("  - changeSet:", 1)]
    #[case::yaml_without_a_dash("    changeSet :", 1)]
    #[case::json("    {\n      \"changeSet\": {", 2)]
    fn a_unit_on_the_line_of_a_change_set_key_has_statement_or_changeset_scope(
        #[case] source: &str,
        #[case] unit_line: usize,
    ) {
        assert_eq!(
            SuppressionScope::of_unit(source, unit_line),
            SuppressionScope::StatementOrChangeset {
                changeset_line: unit_line
            }
        );
    }

    #[rstest::rstest]
    #[case::another_key("  - changeSetId: 4")]
    #[case::a_value("      id: changeSet")]
    #[case::a_change("        - createTable:")]
    fn a_unit_on_another_yaml_line_has_statement_scope(#[case] source: &str) {
        assert_eq!(
            SuppressionScope::of_unit(source, 1),
            SuppressionScope::Statement
        );
    }

    #[test]
    fn a_yaml_comment_above_a_change_set_covers_every_change_of_it() {
        let suppressions = yaml_suppressions();
        let first_changeset = SuppressionScope::of_unit(YAML_CHANGELOG, 4);

        assert!(suppressions.is_suppressed_in(RuleId::Pgm101, 8, &first_changeset));
        assert!(suppressions.is_suppressed_in(RuleId::Pgm101, 10, &first_changeset));
    }

    #[test]
    fn a_yaml_comment_above_a_change_set_does_not_cover_the_next_change_set() {
        let suppressions = yaml_suppressions();
        let second_changeset = SuppressionScope::of_unit(YAML_CHANGELOG, 12);

        assert!(!suppressions.is_suppressed_in(RuleId::Pgm101, 16, &second_changeset));
    }

    #[test]
    fn a_yaml_comment_above_a_change_covers_that_change_only() {
        let suppressions = yaml_suppressions();
        let second_changeset = SuppressionScope::of_unit(YAML_CHANGELOG, 12);

        assert!(suppressions.is_suppressed_in(RuleId::Pgm001, 20, &second_changeset));
        assert!(!suppressions.is_suppressed_in(RuleId::Pgm001, 16, &second_changeset));
    }

    #[test]
    fn a_sql_comment_above_a_statement_of_a_yaml_sql_change_covers_that_statement() {
        let suppressions = yaml_suppressions();
        let second_changeset = SuppressionScope::of_unit(YAML_CHANGELOG, 12);

        assert!(suppressions.is_suppressed_in(RuleId::Pgm001, 25, &second_changeset));
    }

    #[test]
    fn a_yaml_file_level_comment_covers_the_file() {
        let source = format!("# pgm-lint:suppress-file PGM502\n{YAML_CHANGELOG}");
        let suppressions = parse_suppressions_of_file(&source, Path::new("changes.YML"));

        assert!(suppressions.is_suppressed(RuleId::Pgm502, 9));
    }

    #[rstest::rstest]
    #[case::sql("db/001.sql")]
    #[case::xml("db/001.xml")]
    #[case::json("db/001.json")]
    #[case::no_extension("db/001")]
    fn a_hash_comment_is_a_directive_in_a_yaml_file_only(#[case] file: &str) {
        let source = "# pgm-lint:suppress-file PGM502\n# pgm-lint:suppress PGM001\nCREATE INDEX a ON t (a);\n";

        let suppressions = parse_suppressions_of_file(source, Path::new(file));

        assert!(!suppressions.is_suppressed(RuleId::Pgm502, 3));
        assert!(!suppressions.is_suppressed(RuleId::Pgm001, 3));
    }

    #[test]
    fn a_comment_above_a_changeset_line_covers_the_next_statement_of_a_unit_with_statement_scope() {
        let suppressions = parse_suppressions(FORMATTED_SQL_CHANGELOG);
        let unit_of_a_loader_without_changeset_lines =
            SuppressionScope::of_unit(FORMATTED_SQL_CHANGELOG, 1);

        assert_eq!(
            unit_of_a_loader_without_changeset_lines,
            SuppressionScope::Statement
        );
        assert!(suppressions.is_suppressed_in(
            RuleId::Pgm101,
            6,
            &unit_of_a_loader_without_changeset_lines
        ));
        assert!(!suppressions.is_suppressed_in(
            RuleId::Pgm101,
            7,
            &unit_of_a_loader_without_changeset_lines
        ));
    }

    const YAML_SQL_CHANGES: &str = "\
databaseChangeLog:
  - changeSet:
      id: index-accounts
      author: dev
      changes:
        # pgm-lint:suppress PGM001
        - sql:
            sql: CREATE INDEX accounts_a_idx ON accounts (a)
        - sql:
            sql: CREATE INDEX accounts_b_idx ON accounts (b)
        # pgm-lint:suppress PGM001
        - sql:
            stripComments: true
            sql: |
              CREATE INDEX accounts_c_idx ON accounts (c);

              CREATE INDEX accounts_d_idx ON accounts (d);
        - sql:
            # pgm-lint:suppress PGM001
            sql: CREATE INDEX accounts_e_idx ON accounts (e)
            comment: looked up by e
        - createIndex:
            indexName: accounts_f_idx
        # pgm-lint:suppress PGM001

  # the next changeset
  - changeSet:
      id: index-notes
      author: dev
      changes:
        - createIndex:
            indexName: notes_idx
        - createIndex:
            indexName: notes_other_idx
  - changeSet:
      id: index-drafts
      author: dev
      changes:
        - createIndex:
            indexName: drafts_idx
";

    fn lines_of_yaml_sql_changes_suppressed_for_pgm001() -> Vec<usize> {
        let suppressions =
            parse_suppressions_of_file(YAML_SQL_CHANGES, Path::new("db/changelog/changes.yaml"));
        let a_change_set_no_comment_stands_above =
            SuppressionScope::StatementOrChangeset { changeset_line: 2 };
        (1..=YAML_SQL_CHANGES.lines().count())
            .filter(|line| {
                suppressions.is_suppressed_in(
                    RuleId::Pgm001,
                    *line,
                    &a_change_set_no_comment_stands_above,
                )
            })
            .collect()
    }

    #[test]
    fn a_yaml_comment_above_a_change_covers_every_line_of_that_change_and_no_other() {
        let suppressed = lines_of_yaml_sql_changes_suppressed_for_pgm001();

        for line_of_a_change_under_a_comment in [7, 8, 12, 13, 14, 15, 16, 17] {
            assert!(
                suppressed.contains(&line_of_a_change_under_a_comment),
                "line {line_of_a_change_under_a_comment}: {suppressed:?}"
            );
        }
        for line_of_a_change_without_a_comment in [9, 10, 22, 23] {
            assert!(
                !suppressed.contains(&line_of_a_change_without_a_comment),
                "line {line_of_a_change_without_a_comment}: {suppressed:?}"
            );
        }
    }

    #[test]
    fn a_yaml_comment_above_a_key_of_a_change_covers_that_key_only() {
        let suppressed = lines_of_yaml_sql_changes_suppressed_for_pgm001();

        assert!(suppressed.contains(&20), "{suppressed:?}");
        assert!(!suppressed.contains(&18), "{suppressed:?}");
        assert!(!suppressed.contains(&21), "{suppressed:?}");
    }

    #[test]
    fn a_yaml_comment_left_at_the_end_of_a_change_set_covers_the_next_change_set_whole() {
        let suppressed = lines_of_yaml_sql_changes_suppressed_for_pgm001();

        for line_of_the_next_change_set in 27..=34 {
            assert!(
                suppressed.contains(&line_of_the_next_change_set),
                "line {line_of_the_next_change_set}: {suppressed:?}"
            );
        }
        for line_of_the_change_set_after_it in 35..=40 {
            assert!(
                !suppressed.contains(&line_of_the_change_set_after_it),
                "line {line_of_the_change_set_after_it}: {suppressed:?}"
            );
        }
    }

    #[test]
    fn a_sql_comment_in_a_yaml_file_covers_the_next_line_only() {
        let source = "\
        - sql:
            sql: |
              -- pgm-lint:suppress PGM001
              CREATE INDEX accounts_a_idx
                  ON accounts (a);
              CREATE INDEX accounts_b_idx ON accounts (b);
";
        let suppressions = parse_suppressions_of_file(source, Path::new("changes.yaml"));

        assert!(suppressions.is_suppressed(RuleId::Pgm001, 4));
        assert!(!suppressions.is_suppressed(RuleId::Pgm001, 5));
        assert!(!suppressions.is_suppressed(RuleId::Pgm001, 6));
    }

    #[test]
    fn a_changeset_line_under_a_comment_is_no_target_for_a_unit_without_a_changeset_line() {
        let suppressions = parse_suppressions(FORMATTED_SQL_CHANGELOG);
        let unit_numbered_from_its_changeset =
            SuppressionScope::of_unit(FORMATTED_SQL_CHANGELOG, 1);

        assert_eq!(
            unit_numbered_from_its_changeset,
            SuppressionScope::Statement
        );
        assert!(!suppressions.is_suppressed_in(
            RuleId::Pgm101,
            4,
            &unit_numbered_from_its_changeset
        ));
    }

    #[test]
    fn a_yaml_hash_comment_covers_no_line_for_a_unit_without_a_changeset_line() {
        let suppressions =
            parse_suppressions_of_file(YAML_SQL_CHANGES, Path::new("db/changelog/changes.yaml"));

        let suppressed: Vec<usize> = (1..=YAML_SQL_CHANGES.lines().count())
            .filter(|line| {
                suppressions.is_suppressed_in(RuleId::Pgm001, *line, &SuppressionScope::Statement)
            })
            .collect();

        assert_eq!(suppressed, Vec::<usize>::new());
    }

    #[test]
    fn a_sql_comment_in_a_yaml_sql_change_covers_the_next_line_for_a_unit_without_a_changeset_line()
    {
        let suppressions = yaml_suppressions();

        assert!(suppressions.is_suppressed_in(RuleId::Pgm001, 25, &SuppressionScope::Statement));
    }

    const YAML_WITH_SEQUENCES_AT_THE_INDENTATION_OF_THEIR_KEYS: &str = "\
databaseChangeLog:
# pgm-lint:suppress PGM101
- changeSet:
    id: index-accounts
    author: dev
    # pgm-lint:suppress PGM001
    changes:
    - createIndex:
        indexName: accounts_a_idx
    - createIndex:
        indexName: accounts_b_idx
    rollback:
    - dropIndex:
        indexName: accounts_a_idx
- changeSet:
    id: index-notes
    author: dev
    changes:
    - createIndex:
        indexName: notes_a_idx
    # pgm-lint:suppress PGM001
    - createIndex:
        indexName: notes_b_idx
    - createIndex:
        indexName: notes_c_idx
";

    fn lines_with_sequences_at_the_indentation_of_their_keys_suppressed(
        rule: RuleId,
    ) -> Vec<usize> {
        let source = YAML_WITH_SEQUENCES_AT_THE_INDENTATION_OF_THEIR_KEYS;
        let suppressions = parse_suppressions_of_file(source, Path::new("changes.yaml"));
        let no_line_of_the_file = SuppressionScope::StatementOrChangeset { changeset_line: 0 };
        (1..=source.lines().count())
            .filter(|line| suppressions.is_suppressed_in(rule, *line, &no_line_of_the_file))
            .collect()
    }

    #[test]
    fn a_yaml_comment_above_a_key_covers_the_sequence_written_at_the_indentation_of_the_key() {
        assert_eq!(
            lines_with_sequences_at_the_indentation_of_their_keys_suppressed(RuleId::Pgm001),
            vec![7, 8, 9, 10, 11, 22, 23]
        );
    }

    #[test]
    fn a_yaml_comment_above_a_change_set_at_the_indentation_of_its_parent_covers_that_one_only() {
        assert_eq!(
            lines_with_sequences_at_the_indentation_of_their_keys_suppressed(RuleId::Pgm101),
            (3..=14).collect::<Vec<usize>>()
        );
    }
}
