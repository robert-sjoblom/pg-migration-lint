//! Suppression directive parsing
//!
//! Parses inline comments for suppression directives in both SQL and XML formats:
//! - SQL: `-- pgm-lint:suppress PGM001` - suppress next statement
//! - SQL: `-- pgm-lint:suppress-file PGM001,PGM501` - suppress entire file
//! - XML: `<!-- pgm-lint:suppress PGM001 -->` - suppress next statement
//! - XML: `<!-- pgm-lint:suppress-file PGM001,PGM501 -->` - suppress entire file

use std::{
    collections::{HashMap, HashSet},
    ops::RangeInclusive,
    str::FromStr,
};

use crate::rules::RuleId;

/// Parsed suppression directives from a single file.
#[derive(Debug, Default)]
pub struct Suppressions {
    /// Rules suppressed for the entire file.
    file_level: HashSet<RuleId>,

    /// Rules suppressed for a specific line (the statement after the comment).
    /// Key: line number of the statement (not the comment).
    line_level: HashMap<usize, HashSet<RuleId>>,
}

impl Suppressions {
    /// Return all distinct rule IDs referenced by any suppression directive.
    pub fn rule_ids(&self) -> HashSet<RuleId> {
        let mut ids: HashSet<RuleId> = self.file_level.iter().cloned().collect();
        for rules in self.line_level.values() {
            ids.extend(rules.iter());
        }
        ids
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
    pub fn is_suppressed_in(
        &self,
        rule_id: RuleId,
        finding_line: usize,
        scope: &SuppressionScope,
    ) -> bool {
        match scope {
            SuppressionScope::Statement => self.is_suppressed(rule_id, finding_line),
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
}

impl SuppressionScope {
    /// The scope for a unit of `source` whose first line is `unit_first_line`
    /// (1-based, `MigrationUnit::source_line_offset`).
    ///
    /// It is [`SuppressionScope::Changeset`] when that line opens a Liquibase
    /// XML `<changeSet>` element: from that line through the line that closes
    /// the element, or to the line before the next `<changeSet>` when no
    /// closing tag comes first. Anything else is
    /// [`SuppressionScope::Statement`]: a plain SQL file, or a Liquibase unit
    /// whose changeset line is not known.
    pub fn of_unit(source: &str, unit_first_line: usize) -> Self {
        const CHANGESET_OPEN: &str = "<changeSet";
        const CHANGESET_CLOSE: &str = "</changeSet>";

        let Some(lines_before_unit) = unit_first_line.checked_sub(1) else {
            return Self::Statement;
        };
        let mut lines = source.lines().enumerate().skip(lines_before_unit);
        let Some((_, opening_line)) = lines.next() else {
            return Self::Statement;
        };
        if !opening_line.contains(CHANGESET_OPEN) {
            return Self::Statement;
        }
        if opening_line.contains(CHANGESET_CLOSE) {
            return Self::Changeset(unit_first_line..=unit_first_line);
        }

        let mut last_line = unit_first_line;
        for (index, line) in lines {
            if line.contains(CHANGESET_OPEN) {
                break;
            }
            last_line = index + 1;
            if line.contains(CHANGESET_CLOSE) {
                break;
            }
        }
        Self::Changeset(unit_first_line..=last_line)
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

/// Parse suppression comments from source text.
///
/// Supports both SQL-style (`-- pgm-lint:...`) and XML-style
/// (`<!-- pgm-lint:... -->`) single-line comments. Must be called before
/// IR parsing (operates on raw text).
pub fn parse_suppressions(source: &str) -> Suppressions {
    let mut suppressions = Suppressions::default();
    let lines: Vec<&str> = source.lines().collect();

    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();

        if let Some(directive) = extract_directive(trimmed) {
            match directive {
                Directive::File(rules_str) => {
                    for rule_id in rules_str.split(',') {
                        let rule_id = rule_id.trim();
                        if let Ok(rule_id) = RuleId::from_str(rule_id) {
                            suppressions.file_level.insert(rule_id);
                        } else {
                            eprintln!("WARNING: unknown rule '{rule_id}' in config file, ignoring");
                        }
                    }
                }
                Directive::NextStatement(rules_str) => {
                    // Find the next non-comment, non-empty line
                    for (next_idx, next_line_raw) in lines.iter().enumerate().skip(idx + 1) {
                        let next_line = next_line_raw.trim();
                        if !next_line.is_empty() && !is_comment_line(next_line) {
                            // Statement line is 1-based
                            let statement_line = next_idx + 1;
                            let rule_set =
                                suppressions.line_level.entry(statement_line).or_default();

                            for rule_id in rules_str.split(',') {
                                let rule_id = rule_id.trim();
                                if let Ok(rule_id) = RuleId::from_str(rule_id) {
                                    rule_set.insert(rule_id);
                                } else {
                                    eprintln!(
                                        "WARNING: unknown rule '{rule_id}' in suppression comment, ignoring"
                                    );
                                }
                            }
                            break;
                        }
                    }
                }
            }
        }
    }

    suppressions
}

#[cfg(test)]
mod tests {
    use crate::rules::RuleId;

    use super::*;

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
    const TWO_CHANGESETS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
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
            SuppressionScope::of_unit(TWO_CHANGESETS, 4),
            SuppressionScope::Changeset(4..=8)
        );
        assert_eq!(
            SuppressionScope::of_unit(TWO_CHANGESETS, 10),
            SuppressionScope::Changeset(10..=12)
        );
    }

    #[test]
    fn a_changeset_on_one_line_is_its_own_scope() {
        assert_eq!(
            SuppressionScope::of_unit(TWO_CHANGESETS, 13),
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
            SuppressionScope::of_unit(TWO_CHANGESETS, 1),
            SuppressionScope::Statement
        );
        assert_eq!(
            SuppressionScope::of_unit(TWO_CHANGESETS, 5),
            SuppressionScope::Statement
        );
        assert_eq!(
            SuppressionScope::of_unit("CREATE TABLE t (id int);\n", 1),
            SuppressionScope::Statement
        );
        assert_eq!(
            SuppressionScope::of_unit(TWO_CHANGESETS, 0),
            SuppressionScope::Statement
        );
        assert_eq!(
            SuppressionScope::of_unit(TWO_CHANGESETS, 99),
            SuppressionScope::Statement
        );
    }

    #[test]
    fn a_comment_above_a_changeset_covers_every_generated_line_of_it() {
        let suppressions = parse_suppressions(TWO_CHANGESETS);
        let first_changeset = SuppressionScope::of_unit(TWO_CHANGESETS, 4);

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
        let suppressions = parse_suppressions(TWO_CHANGESETS);
        let first_changeset = SuppressionScope::of_unit(TWO_CHANGESETS, 4);

        assert!(suppressions.is_suppressed_in(RuleId::Pgm502, 4, &first_changeset));
        assert!(suppressions.is_suppressed_in(RuleId::Pgm502, 5, &first_changeset));
    }

    #[test]
    fn a_comment_for_one_changeset_does_not_cover_another() {
        let suppressions = parse_suppressions(TWO_CHANGESETS);
        let second_changeset = SuppressionScope::of_unit(TWO_CHANGESETS, 10);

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
        let source = format!("<!-- pgm-lint:suppress-file PGM003 -->\n{TWO_CHANGESETS}");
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
}
