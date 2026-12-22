use super::reconcile::{RESOLVED_MARKER, UNKEYED_INLINE_MARKER, finding_key};
use super::*;
use crate::github::github_path;
use pg_migration_lint::Severity;
use pg_migration_lint::message::finding_message;
use pg_migration_lint::parser::SourceSpan;
use std::path::Path;

fn inline_comment_body(entry: &InlineEntry) -> String {
    reconcile::inline_comment_body(entry, &CommentScope::root())
}

fn plan_inline_comments<'a>(
    existing: &[ExistingComment],
    inline: &'a [InlineEntry],
) -> InlinePlan<'a> {
    reconcile::plan_inline_comments(existing, inline, &CommentScope::root())
}

fn summary_comment_body(
    summary: &[SummaryEntry],
    severity_counts: SeverityCounts,
    rule_ids: &[RuleId],
    inline_failure: Option<InlineFailure<'_>>,
) -> String {
    super::summary_comment_body(
        summary,
        severity_counts,
        rule_ids,
        inline_failure,
        &CommentScope::root(),
    )
}

const SUMMARY_MARKER: &str = "<!-- pg-migration-lint:summary scope=. -->";
const UNSCOPED_SUMMARY_MARKER: &str = "<!-- pg-migration-lint:summary -->";

fn unscoped_and_unkeyed() -> InlineMarker {
    InlineMarker {
        scope: None,
        key: None,
    }
}

fn scope(name: &str) -> CommentScope {
    CommentScope::named(name).expect("a scope name that is not blank")
}

fn finding(rule_id: RuleId, severity: Severity, file: &str, start: usize, end: usize) -> Finding {
    Finding::new(
        rule_id,
        severity,
        finding_message!("{rule_id} test finding", rule_id),
        Path::new(file),
        &SourceSpan::at(start, end),
    )
}

fn grouped_finding(lines: &[usize]) -> Finding {
    let findings = lines
        .iter()
        .map(|&line| finding(RuleId::Pgm401, Severity::Minor, "a.sql", line, line))
        .collect();
    let mut grouped = pg_migration_lint::rules::group_repeated_findings(findings, lines.len());
    grouped.remove(0)
}

/// Builds an [`InlineEntry`] the way [`super::super::filter::split_findings`]
/// would: with the GitHub-spelled `path` and the hunk-clamped
/// `anchor_line` carried explicitly, not re-derived from the finding.
fn inline_entry(finding: Finding, path: &str, anchor_line: usize) -> InlineEntry {
    InlineEntry {
        finding,
        path: path.to_string(),
        anchor_line,
    }
}

fn summary_entry(finding: Finding, reason: SummaryReason) -> SummaryEntry {
    SummaryEntry {
        path: github_path(&finding.file),
        finding,
        reason,
    }
}

fn outside_diff(finding: Finding) -> SummaryEntry {
    summary_entry(finding, SummaryReason::OutsideDiff)
}

fn finding_with_message_of_len(severity: Severity, file: &str, message_len: usize) -> Finding {
    let mut padded = finding(RuleId::Pgm501, severity, file, 1, 1);
    padded.message = finding_message!("{padding}", padding = "x".repeat(message_len));
    padded
}

fn all_rule_ids() -> Vec<RuleId> {
    use strum::IntoEnumIterator as _;
    RuleId::iter().collect()
}

/// The summary body for one short finding followed by one whose message is
/// `padding` bytes long, both for the single rule PGM501.
fn padded_summary_body(padding: usize) -> String {
    let summary = [
        outside_diff(finding(RuleId::Pgm501, Severity::Major, "a.sql", 1, 1)),
        outside_diff(finding_with_message_of_len(
            Severity::Major,
            "b.sql",
            padding,
        )),
    ];
    summary_comment_body(&summary, SeverityCounts::default(), &[RuleId::Pgm501], None)
}

/// The padding that makes [`padded_summary_body`] exactly
/// [`SUMMARY_BODY_MAX_BYTES`] long with the rule explanation embedded.
fn padding_filling_the_cap_with_embedded_explanations() -> usize {
    SUMMARY_BODY_MAX_BYTES - padded_summary_body(0).len()
}

/// The padding that makes [`padded_summary_body`] exactly
/// [`SUMMARY_BODY_MAX_BYTES`] long with the rule explanation replaced by a
/// docs link.
fn padding_filling_the_cap_with_rule_links() -> usize {
    let linked_padding = padding_filling_the_cap_with_embedded_explanations() + 1;
    let linked_len = padded_summary_body(linked_padding).len();
    linked_padding + SUMMARY_BODY_MAX_BYTES - linked_len
}

fn finding_lines(body: &str) -> Vec<&str> {
    body.lines()
        .filter(|line| line.starts_with("- **"))
        .collect()
}

fn create_index_entry(line: usize) -> InlineEntry {
    inline_entry(
        finding(RuleId::Pgm001, Severity::Critical, "a.sql", line, line),
        "a.sql",
        line,
    )
}

fn missing_fk_index_entry(line: usize) -> InlineEntry {
    inline_entry(
        finding(RuleId::Pgm501, Severity::Major, "db/b.sql", line, line),
        "db/b.sql",
        line,
    )
}

fn concurrently_in_block_entry(line: usize, block_opens_on: usize) -> InlineEntry {
    let mut entry = inline_entry(
        finding(RuleId::Pgm003, Severity::Critical, "a.sql", line, line),
        "a.sql",
        line,
    );
    entry.finding.message = finding_message!(
        "CONCURRENTLY cannot run inside a transaction block, and this statement runs in \
         the one the file opens on line {block_opens_on}.",
        block_opens_on
    );
    entry
}

/// A finding on the statement of lines `start..=end` whose message names
/// the line the transaction block opens on, as PGM003's does. Findings
/// that differ only in that line share a key and differ in their body.
fn in_block_statement_entry(
    start: usize,
    end: usize,
    anchor_line: usize,
    block_opens_on: usize,
) -> InlineEntry {
    let mut entry = concurrently_in_block_entry(start, block_opens_on);
    entry.finding.end_line = end;
    entry.anchor_line = anchor_line;
    entry
}

/// Every decision of an [`InlinePlan`](super::reconcile::InlinePlan), by
/// comment id and, for new comments, by anchor line.
#[derive(Debug, Default, PartialEq, Eq)]
struct Planned {
    kept: usize,
    updated: Vec<u64>,
    deleted: Vec<u64>,
    marked_resolved: Vec<u64>,
    posted_on: Vec<usize>,
}

impl Planned {
    fn of(plan: &InlinePlan<'_>) -> Self {
        Self {
            kept: plan.kept,
            updated: plan.update.iter().map(|update| *update.id).collect(),
            deleted: plan.delete.iter().map(|id| **id).collect(),
            marked_resolved: plan.mark_resolved.iter().map(|(id, _)| **id).collect(),
            posted_on: plan.post.iter().map(|entry| entry.anchor_line).collect(),
        }
    }
}

fn planned(existing: &[ExistingComment], inline: &[InlineEntry]) -> Planned {
    Planned::of(&plan_inline_comments(existing, inline))
}

fn partition_index_entry(partition: &str, line: usize) -> InlineEntry {
    let mut entry = create_index_entry(line);
    entry.finding.message =
        finding_message!("CREATE INDEX on existing table '{partition}'", partition);
    entry
}

fn outdated(comment: ExistingComment) -> ExistingComment {
    ExistingComment {
        line: None,
        ..comment
    }
}

fn unkeyed_body_of(entry: &InlineEntry) -> String {
    let body = inline_comment_body(entry);
    let marker_start = body.rfind("<!--").expect("the body ends with its marker");
    format!("{}{UNKEYED_INLINE_MARKER}", &body[..marker_start])
}

fn posted_lines(plan: &super::reconcile::InlinePlan<'_>) -> Vec<usize> {
    plan.post.iter().map(|entry| entry.anchor_line).collect()
}

fn char_column_entry(column: &str) -> InlineEntry {
    let mut entry = inline_entry(
        finding(RuleId::Pgm103, Severity::Minor, "a.sql", 1, 1),
        "a.sql",
        1,
    );
    entry.finding.message = finding_message!("Column '{column}' uses char(10)", column);
    entry
}

fn drop_cascade_entry(table: &str) -> InlineEntry {
    let mut entry = inline_entry(
        finding(RuleId::Pgm201, Severity::Critical, "a.sql", 1, 1),
        "a.sql",
        1,
    );
    entry.finding.message = finding_message!("`DROP TABLE` '{table}' `CASCADE` removes it.", table);
    entry
}

fn statement_entry(start: usize, end: usize, anchor_line: usize) -> InlineEntry {
    inline_entry(
        finding(RuleId::Pgm001, Severity::Critical, "a.sql", start, end),
        "a.sql",
        anchor_line,
    )
}

fn with_replies(comment: ExistingComment) -> ExistingComment {
    ExistingComment {
        has_replies: true,
        ..comment
    }
}

fn unkeyed(comment: ExistingComment, body: String) -> ExistingComment {
    ExistingComment {
        body,
        marker: unscoped_and_unkeyed(),
        ..comment
    }
}

fn existing_comment(id: u64, entry: &InlineEntry, line: u64) -> ExistingComment {
    let body = inline_comment_body(entry);
    ExistingComment {
        id: octocrab::models::CommentId(id),
        path: entry.path.clone(),
        line: Some(line),
        marker: InlineMarker::parse(&body).expect("the tool's own body"),
        body,
        has_replies: false,
    }
}

fn comment_ids(ids: &[u64]) -> Vec<octocrab::models::CommentId> {
    ids.iter()
        .copied()
        .map(octocrab::models::CommentId)
        .collect()
}

mod pure_body_tests {
    use super::*;

    #[test]
    fn inline_comment_body_is_terse_and_carries_the_marker() {
        let f = finding(RuleId::Pgm001, Severity::Critical, "a.sql", 3, 3);
        let entry = inline_entry(f, "a.sql", 3);
        let body = inline_comment_body(&entry);

        assert!(
            body.contains("error"),
            "must carry a SARIF-level severity badge"
        );
        assert!(
            !body.contains("CRITICAL"),
            "must not use the severity names"
        );
        assert!(
            body.contains("PGM001 test finding"),
            "must carry the message"
        );
        assert!(body.contains("PGM001"), "must carry the rule id");
        assert!(
            body.ends_with(&format!(
                "<!-- pg-migration-lint:inline scope=. key={} -->",
                finding_key(&entry)
            )),
            "must end with the keyed inline marker so a later run can find it"
        );
        assert!(
            !body.contains("<details>"),
            "inline bodies are terse -- no rich --explain text"
        );
    }

    #[test]
    fn inline_comment_body_of_a_group_lists_the_other_lines() {
        let body = inline_comment_body(&inline_entry(grouped_finding(&[3, 8, 13]), "a.sql", 3));

        assert!(body.starts_with("**note** PGM401 test finding (PGM401)\n\n"));
        assert!(
            body.contains("Also at lines 8, 13.\n\n<!-- pg-migration-lint:inline scope=. key=")
        );
    }

    #[test]
    fn inline_comment_body_of_a_group_anchored_inside_the_diff_names_the_lines_around_it() {
        use crate::github::files::LineRange;
        use crate::github::filter::{PathNormalizer, split_findings};

        let hunks = std::collections::HashMap::from([(
            std::path::PathBuf::from("a.sql"),
            vec![LineRange { start: 10, end: 16 }],
        )]);
        let paths = PathNormalizer::new(Path::new("/repo"), Path::new("/repo"));

        let (inline, _) = split_findings(&[grouped_finding(&[2, 12, 14])], &hunks, &paths);
        let body = inline_comment_body(&inline[0]);

        assert!(body.contains("Also at lines 2, 14."), "body: {body}");
    }

    #[test]
    fn inline_comment_body_of_an_ungrouped_finding_names_no_other_lines() {
        let f = finding(RuleId::Pgm401, Severity::Minor, "a.sql", 3, 3);

        assert!(!inline_comment_body(&inline_entry(f, "a.sql", 3)).contains("Also at"));
    }

    #[test]
    fn summary_body_entry_of_a_group_lists_the_other_lines() {
        let summary = vec![summary_entry(
            grouped_finding(&[3, 8, 13]),
            SummaryReason::OutsideDiff,
        )];

        let body = summary_comment_body(&summary, SeverityCounts::default(), &[], None);

        assert!(body.contains(
            "- **note** `PGM401` a.sql:3-3 -- PGM401 test finding Also at lines 8, 13. \
             (outside this pull request's diff)"
        ));
    }

    #[test]
    fn summary_body_per_entry_badges_use_sarif_vocabulary_not_severity_names() {
        let summary = vec![
            summary_entry(
                finding(RuleId::Pgm001, Severity::Critical, "a.sql", 1, 1),
                SummaryReason::OutsideDiff,
            ),
            summary_entry(
                finding(RuleId::Pgm501, Severity::Major, "b.sql", 2, 2),
                SummaryReason::OutsideDiff,
            ),
            summary_entry(
                finding(RuleId::Pgm101, Severity::Info, "c.sql", 3, 3),
                SummaryReason::OutsideDiff,
            ),
        ];

        let body = summary_comment_body(&summary, SeverityCounts::default(), &[], None);

        assert!(body.contains("**error**"), "Critical maps to SARIF error");
        assert!(body.contains("**warning**"), "Major maps to SARIF warning");
        assert!(body.contains("**note**"), "Info maps to SARIF note");
        assert!(
            !body.contains("CRITICAL") && !body.contains("MAJOR") && !body.contains("INFO"),
            "must not leak the severity names into the PR comment"
        );
    }

    #[test]
    fn summary_body_reports_zero_severity_counts_correctly() {
        let body = summary_comment_body(&[], SeverityCounts::default(), &[], None);

        assert!(body.contains("| Error | 0 |"));
        assert!(body.contains("| Warning | 0 |"));
        assert!(body.contains("| Note | 0 |"));
        assert!(body.ends_with(&format!("{SUMMARY_MARKER}\n")));
    }

    #[test]
    fn summary_body_names_a_file_by_the_path_of_its_entry_and_not_by_the_path_of_the_finding() {
        let summary = vec![SummaryEntry {
            finding: finding(RuleId::Pgm101, Severity::Minor, "./db/a.sql", 5, 5),
            path: "backend/db/a.sql".to_string(),
            reason: SummaryReason::OutsideDiff,
        }];
        let unposted = inline_entry(
            finding(RuleId::Pgm001, Severity::Critical, "./db/b.sql", 7, 7),
            "backend/db/b.sql",
            7,
        );
        let failure = InlineFailure {
            error: "refused",
            unposted: &[&unposted],
        };

        let body = summary_comment_body(&summary, SeverityCounts::default(), &[], Some(failure));

        assert_eq!(
            finding_lines(&body),
            [
                "- **note** `PGM101` backend/db/a.sql:5-5 -- PGM101 test finding \
                 (outside this pull request's diff)",
                "- **error** `PGM001` backend/db/b.sql:7-7 -- PGM001 test finding \
                 (inline comment could not be posted)",
            ]
        );
    }

    #[test]
    fn summary_body_lists_every_entry_with_its_reason() {
        let summary = vec![
            summary_entry(
                finding(RuleId::Pgm101, Severity::Minor, "a.sql", 5, 5),
                SummaryReason::OutsideDiff,
            ),
            summary_entry(
                finding(RuleId::Pgm201, Severity::Critical, "b.sql", 9, 9),
                SummaryReason::PatchTooLarge,
            ),
        ];

        let body = summary_comment_body(&summary, SeverityCounts::default(), &[], None);

        assert!(body.contains("PGM101"));
        assert!(body.contains("outside this pull request's diff"));
        assert!(body.contains("PGM201"));
        assert!(body.contains("too large"));
    }

    #[test]
    fn summary_body_says_everything_landed_inline_when_summary_is_empty() {
        let body = summary_comment_body(&[], SeverityCounts::default(), &[], None);
        assert!(body.contains("landed inline"));
    }

    #[test]
    fn summary_body_has_one_details_block_per_unique_rule_even_with_duplicate_findings() {
        let summary = vec![
            summary_entry(
                finding(RuleId::Pgm501, Severity::Major, "a.sql", 1, 1),
                SummaryReason::OutsideDiff,
            ),
            summary_entry(
                finding(RuleId::Pgm501, Severity::Major, "b.sql", 2, 2),
                SummaryReason::OutsideDiff,
            ),
            summary_entry(
                finding(RuleId::Pgm501, Severity::Major, "c.sql", 3, 3),
                SummaryReason::OutsideDiff,
            ),
        ];
        let rule_ids = [RuleId::Pgm501];

        let body = summary_comment_body(&summary, SeverityCounts::default(), &rule_ids, None);

        assert_eq!(
            body.matches("<details>").count(),
            1,
            "one <details> block per unique rule, not per finding"
        );
        assert!(body.contains(RuleId::Pgm501.explain()));
    }

    #[test]
    fn summary_body_has_one_details_block_per_distinct_rule() {
        let rule_ids = [RuleId::Pgm001, RuleId::Pgm501];
        let body = summary_comment_body(&[], SeverityCounts::default(), &rule_ids, None);

        assert_eq!(body.matches("<details>").count(), 2);
        assert!(body.contains(RuleId::Pgm001.explain()));
        assert!(body.contains(RuleId::Pgm501.explain()));
    }

    #[test]
    fn small_summary_body_is_rendered_in_full() {
        let summary = [outside_diff(finding(
            RuleId::Pgm501,
            Severity::Major,
            "a.sql",
            4,
            6,
        ))];
        let counts = SeverityCounts {
            error: 0,
            warning: 1,
            note: 0,
        };

        let body = summary_comment_body(&summary, counts, &[RuleId::Pgm501], None);

        assert_eq!(
            body,
            format!(
                "## pg-migration-lint\n\n\
                 | Severity | Count |\n|---|---|\n\
                 | Error | 0 |\n| Warning | 1 |\n| Note | 0 |\n\n\
                 ### Findings not shown inline\n\n\
                 These findings couldn't be anchored to a line in this pull request's diff:\n\n\
                 - **warning** `PGM501` a.sql:4-6 -- PGM501 test finding \
                 (outside this pull request's diff)\n\n\
                 ### Rule explanations\n\n\
                 <details>\n<summary>PGM501 -- {}</summary>\n\n{}\n\n</details>\n\n\
                 {SUMMARY_MARKER}\n",
                RuleId::Pgm501.description(),
                RuleId::Pgm501.explain(),
            )
        );
    }

    #[test]
    fn summary_body_for_every_rule_and_thousands_of_findings_stays_under_the_cap() {
        let summary: Vec<SummaryEntry> = (1..=3000)
            .map(|line| {
                outside_diff(finding(
                    RuleId::Pgm501,
                    Severity::Major,
                    "migrations/V042__a_rather_long_migration_file_name.sql",
                    line,
                    line,
                ))
            })
            .collect();

        let body = summary_comment_body(&summary, SeverityCounts::default(), &all_rule_ids(), None);

        assert!(
            body.len() <= SUMMARY_BODY_MAX_BYTES,
            "body is {} bytes",
            body.len()
        );
        assert!(body.ends_with(&format!("{SUMMARY_MARKER}\n")));
        let shown = finding_lines(&body).len();
        assert!(shown > 0 && shown < 3000, "{shown} findings shown");
        assert!(
            body.contains(&format!(
                "{} more findings are not shown here",
                3000 - shown
            )),
            "tail: {}",
            &body[body.len() - 12_000..body.len() - 11_000]
        );
        assert!(body.contains("the Action log and the SARIF report"));
    }

    #[test]
    fn every_rule_explanation_together_exceeds_the_cap_and_is_replaced_by_docs_links() {
        let rule_ids = all_rule_ids();

        let body = summary_comment_body(&[], SeverityCounts::default(), &rule_ids, None);

        assert!(body.len() <= SUMMARY_BODY_MAX_BYTES);
        assert!(!body.contains("<details>"));
        for rule_id in rule_ids {
            let anchor = rule_id.to_string().to_lowercase();
            assert!(
                body.contains(&format!(
                    "- [{rule_id}](https://robert-sjoblom.github.io/pg-migration-lint/rules#{anchor}) -- {}\n",
                    rule_id.description()
                )),
                "no docs link for {rule_id}"
            );
        }
        assert!(body.ends_with(&format!("{SUMMARY_MARKER}\n")));
    }

    #[test]
    fn summary_body_exactly_at_the_cap_keeps_embedded_rule_explanations() {
        let body = padded_summary_body(padding_filling_the_cap_with_embedded_explanations());

        assert_eq!(body.len(), SUMMARY_BODY_MAX_BYTES);
        assert!(body.contains(RuleId::Pgm501.explain()));
    }

    #[test]
    fn summary_body_one_byte_over_the_cap_links_to_the_rule_docs_instead() {
        let body = padded_summary_body(padding_filling_the_cap_with_embedded_explanations() + 1);

        assert!(body.len() < SUMMARY_BODY_MAX_BYTES);
        assert!(!body.contains("<details>"));
        assert!(body.contains(
            "- [PGM501](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm501) -- "
        ));
        assert_eq!(finding_lines(&body).len(), 2);
        assert!(!body.contains("not shown here"));
    }

    #[test]
    fn summary_body_with_rule_links_exactly_at_the_cap_lists_every_finding() {
        let body = padded_summary_body(padding_filling_the_cap_with_rule_links());

        assert_eq!(body.len(), SUMMARY_BODY_MAX_BYTES);
        assert_eq!(finding_lines(&body).len(), 2);
        assert!(!body.contains("not shown here"));
    }

    #[test]
    fn summary_body_with_rule_links_one_byte_over_the_cap_omits_the_finding_that_does_not_fit() {
        let body = padded_summary_body(padding_filling_the_cap_with_rule_links() + 1);

        assert!(body.len() <= SUMMARY_BODY_MAX_BYTES);
        assert_eq!(
            finding_lines(&body),
            ["- **warning** `PGM501` a.sql:1-1 -- PGM501 test finding \
              (outside this pull request's diff)"]
        );
        assert!(body.contains("1 more finding is not shown here"));
        assert!(body.ends_with(&format!("{SUMMARY_MARKER}\n")));
    }

    #[test]
    fn truncated_summary_body_ends_with_the_omission_notice_the_rule_links_and_the_marker() {
        let body = padded_summary_body(padding_filling_the_cap_with_rule_links() + 1);

        assert!(
            body.ends_with(&format!(
                "(outside this pull request's diff)\n\n\
                 1 more finding is not shown here, because this comment would exceed GitHub's \
                 size limit. The full list is in the Action log and the SARIF report.\n\n\
                 ### Rule explanations\n\n\
                 - [PGM501](https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm501) \
                 -- {}\n\n\
                 {SUMMARY_MARKER}\n",
                RuleId::Pgm501.description()
            )),
            "tail: {}",
            &body[body.len().saturating_sub(600)..]
        );
    }

    #[test]
    fn truncated_summary_body_lists_errors_before_notes() {
        let mut summary: Vec<SummaryEntry> = (1..=3000)
            .map(|line| outside_diff(finding(RuleId::Pgm101, Severity::Info, "a.sql", line, line)))
            .collect();
        summary.push(outside_diff(finding(
            RuleId::Pgm001,
            Severity::Critical,
            "z.sql",
            7,
            7,
        )));

        let body = summary_comment_body(&summary, SeverityCounts::default(), &[], None);

        let lines = finding_lines(&body);
        assert!(lines.len() < 3001);
        assert!(lines[0].starts_with("- **error** `PGM001` z.sql:7-7"));
    }

    #[test]
    fn truncated_summary_body_never_cuts_a_finding_line_short() {
        let summary: Vec<SummaryEntry> = (1..=3000)
            .map(|line| outside_diff(finding(RuleId::Pgm101, Severity::Info, "a.sql", line, line)))
            .collect();

        let body = summary_comment_body(&summary, SeverityCounts::default(), &[], None);

        let lines = finding_lines(&body);
        assert!(lines.len() < 3000);
        for line in lines {
            assert!(
                line.ends_with("-- PGM101 test finding (outside this pull request's diff)"),
                "cut line: {line}"
            );
        }
    }

    #[test]
    fn summary_body_lists_the_unposted_inline_findings_after_a_failed_inline_review() {
        let unposted = [
            inline_entry(
                finding(RuleId::Pgm001, Severity::Critical, "a.sql", 3, 3),
                "a.sql",
                3,
            ),
            inline_entry(grouped_finding(&[3, 8, 13]), "a.sql", 3),
        ];
        let summary = [outside_diff(finding(
            RuleId::Pgm101,
            Severity::Minor,
            "b.sql",
            5,
            5,
        ))];

        let body = summary_comment_body(
            &summary,
            SeverityCounts::default(),
            &[],
            Some(InlineFailure {
                error: "boom",
                unposted: &unposted.iter().collect::<Vec<_>>(),
            }),
        );

        assert_eq!(
            finding_lines(&body),
            [
                "- **note** `PGM101` b.sql:5-5 -- PGM101 test finding \
                 (outside this pull request's diff)",
                "- **error** `PGM001` a.sql:3-3 -- PGM001 test finding \
                 (inline comment could not be posted)",
                "- **note** `PGM401` a.sql:3-3 -- PGM401 test finding Also at lines 8, 13. \
                 (inline comment could not be posted)",
            ]
        );
        assert!(!body.contains("landed inline"));
        assert!(!body.contains("couldn't be anchored"));
    }

    #[test]
    fn summary_body_after_a_failed_inline_review_with_only_inline_findings_lists_them() {
        let unposted = [inline_entry(
            finding(RuleId::Pgm001, Severity::Critical, "a.sql", 3, 3),
            "a.sql",
            3,
        )];

        let body = summary_comment_body(
            &[],
            SeverityCounts::default(),
            &[],
            Some(InlineFailure {
                error: "boom",
                unposted: &unposted.iter().collect::<Vec<_>>(),
            }),
        );

        assert_eq!(finding_lines(&body).len(), 1);
        assert!(!body.contains("landed inline"));
    }

    #[test]
    fn summary_body_after_a_failed_inline_review_with_thousands_of_findings_stays_under_the_cap() {
        let unposted: Vec<InlineEntry> = (1..=3000)
            .map(|line| {
                inline_entry(
                    finding(RuleId::Pgm001, Severity::Critical, "a.sql", line, line),
                    "a.sql",
                    line,
                )
            })
            .collect();
        let error = "E".repeat(100_000);

        let body = summary_comment_body(
            &[],
            SeverityCounts::default(),
            &all_rule_ids(),
            Some(InlineFailure {
                error: &error,
                unposted: &unposted.iter().collect::<Vec<_>>(),
            }),
        );

        assert!(
            body.len() <= SUMMARY_BODY_MAX_BYTES,
            "body is {} bytes",
            body.len()
        );
        assert!(body.contains("Inline review comments could not be posted"));
        let shown = finding_lines(&body).len();
        assert!(shown > 0, "no finding shown");
        assert!(body.contains(&format!(
            "{} more findings are not shown here",
            3000 - shown
        )));
        assert!(body.ends_with(&format!("{SUMMARY_MARKER}\n")));
    }

    #[test]
    fn summary_body_cuts_a_multi_byte_inline_error_on_a_character_boundary() {
        let error = "é".repeat(5_000);

        let body = summary_comment_body(
            &[],
            SeverityCounts::default(),
            &[],
            Some(InlineFailure {
                error: &error,
                unposted: &[],
            }),
        );

        assert!(body.len() < 5_000, "body is {} bytes", body.len());
        assert!(body.contains("é..."));
    }

    #[test]
    fn github_path_normalizes_backslashes() {
        assert_eq!(
            github_path(Path::new(r"migrations\001-init.sql")),
            "migrations/001-init.sql"
        );
    }
}

mod reconcile_tests {
    use super::*;

    fn keyed(key: &str) -> Option<InlineMarker> {
        Some(InlineMarker {
            scope: None,
            key: Some(key.to_string()),
        })
    }

    fn scoped(scope: &str, key: &str) -> Option<InlineMarker> {
        Some(InlineMarker {
            scope: Some(scope.to_string()),
            key: Some(key.to_string()),
        })
    }

    #[test]
    fn two_findings_with_one_key_keep_the_comments_on_their_own_lines() {
        let inline = [create_index_entry(3), create_index_entry(9)];
        let existing = [
            existing_comment(11, &inline[1], 9),
            existing_comment(10, &inline[0], 3),
        ];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(plan.kept, 2);
        assert!(plan.post.is_empty() && plan.delete.is_empty() && plan.update.is_empty());
    }

    #[test]
    fn of_two_comments_with_one_key_the_one_without_a_finding_is_deleted() {
        let inline = [create_index_entry(9)];
        let existing = [
            existing_comment(10, &inline[0], 3),
            existing_comment(11, &inline[0], 9),
        ];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(plan.kept, 1);
        assert_eq!(plan.delete, comment_ids(&[10]));
    }

    #[test]
    fn a_new_finding_above_one_with_the_same_key_does_not_take_its_comment() {
        let inline = [create_index_entry(10), create_index_entry(21)];
        let existing = [existing_comment(10, &inline[1], 21)];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(plan.kept, 1);
        assert_eq!(
            plan.post
                .iter()
                .map(|entry| entry.anchor_line)
                .collect::<Vec<_>>(),
            [10]
        );
        assert!(plan.delete.is_empty() && plan.update.is_empty());
    }

    #[test]
    fn a_new_finding_above_two_with_the_same_key_does_not_take_their_comments() {
        let inline = [
            create_index_entry(10),
            create_index_entry(21),
            create_index_entry(30),
        ];
        let existing = [
            existing_comment(10, &inline[1], 21),
            existing_comment(11, &inline[2], 30),
        ];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(plan.kept, 2);
        assert_eq!(
            plan.post
                .iter()
                .map(|entry| entry.anchor_line)
                .collect::<Vec<_>>(),
            [10]
        );
        assert!(plan.delete.is_empty() && plan.update.is_empty());
    }

    #[test]
    fn a_finding_never_takes_a_comment_with_its_key_from_another_line() {
        let inline = [create_index_entry(12), create_index_entry(25)];
        let existing = [
            existing_comment(11, &inline[1], 21),
            existing_comment(10, &inline[0], 10),
        ];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(plan.kept, 0);
        assert!(plan.update.is_empty());
        assert_eq!(posted_lines(&plan), [12, 25]);
        assert_eq!(plan.delete, comment_ids(&[11, 10]));
    }

    #[test]
    fn objects_whose_names_differ_only_in_digits_have_different_keys() {
        assert_ne!(
            finding_key(&partition_index_entry("orders_2026_01", 10)),
            finding_key(&partition_index_entry("orders_2026_02", 10))
        );
        assert_ne!(
            finding_key(&char_column_entry("addr1")),
            finding_key(&char_column_entry("addr2"))
        );
    }

    #[test]
    fn a_fixed_finding_between_two_with_its_key_loses_its_comment_to_no_new_finding_above() {
        let inline = [
            partition_index_entry("orders_2026_00", 5),
            partition_index_entry("orders_2026_01", 15),
            partition_index_entry("orders_2026_03", 36),
        ];
        let existing = [
            existing_comment(1, &inline[1], 15),
            existing_comment(2, &partition_index_entry("orders_2026_02", 20), 26),
            existing_comment(3, &inline[2], 36),
        ];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(plan.kept, 2);
        assert!(plan.update.is_empty(), "update: {:?}", plan.update);
        assert_eq!(plan.delete, comment_ids(&[2]));
        assert_eq!(posted_lines(&plan), [5]);
    }

    #[test]
    fn a_fixed_findings_comment_is_not_given_to_one_whose_own_comment_is_outdated() {
        let inline = [
            partition_index_entry("orders_2026_01", 10),
            partition_index_entry("orders_2026_03", 31),
        ];
        let existing = [
            existing_comment(1, &inline[0], 10),
            existing_comment(2, &partition_index_entry("orders_2026_02", 20), 21),
            outdated(existing_comment(3, &inline[1], 30)),
        ];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(plan.kept, 1);
        assert!(plan.update.is_empty(), "update: {:?}", plan.update);
        assert_eq!(plan.delete, comment_ids(&[2, 3]));
        assert_eq!(posted_lines(&plan), [31]);
    }

    #[test]
    fn a_comment_of_an_earlier_release_is_taken_only_by_the_finding_on_its_line() {
        let inline = [create_index_entry(20), create_index_entry(30)];
        let unkeyed = |id: u64, line: u64| ExistingComment {
            body: unkeyed_body_of(&inline[0]),
            marker: unscoped_and_unkeyed(),
            ..existing_comment(id, &inline[0], line)
        };
        let existing = [unkeyed(1, 10), unkeyed(2, 30)];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(
            plan.update
                .iter()
                .map(|update| update.id)
                .collect::<Vec<_>>(),
            comment_ids(&[2])
        );
        assert_eq!(plan.delete, comment_ids(&[1]));
        assert_eq!(posted_lines(&plan), [20]);
    }

    #[test]
    fn of_two_comments_with_one_key_on_one_line_the_one_with_the_findings_text_is_kept() {
        let inline = [char_column_entry("addr2")];
        let existing = [
            existing_comment(10, &char_column_entry("addr1"), 1),
            with_replies(existing_comment(11, &inline[0], 1)),
        ];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(plan.kept, 1);
        assert_eq!(plan.delete, comment_ids(&[10]));
        assert!(plan.update.is_empty(), "update: {:?}", plan.update);
        assert!(plan.mark_resolved.is_empty() && plan.post.is_empty());
    }

    #[test]
    fn two_findings_with_one_key_on_one_line_keep_their_comments_whatever_the_listing_order() {
        let inline = [char_column_entry("addr1"), char_column_entry("addr2")];
        let existing = [
            existing_comment(11, &inline[1], 1),
            existing_comment(10, &inline[0], 1),
        ];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(plan.kept, 2);
        assert!(plan.update.is_empty(), "update: {:?}", plan.update);
        assert!(plan.delete.is_empty() && plan.post.is_empty());
    }

    #[test]
    fn a_comment_of_an_earlier_release_with_other_text_on_the_findings_line_is_not_adopted() {
        let inline = [create_index_entry(3)];
        let existing = [unkeyed(
            existing_comment(10, &inline[0], 3),
            format!("**error** another finding (PGM001)\n\n{UNKEYED_INLINE_MARKER}"),
        )];

        let plan = plan_inline_comments(&existing, &inline);

        assert!(plan.update.is_empty(), "update: {:?}", plan.update);
        assert_eq!(plan.delete, comment_ids(&[10]));
        assert_eq!(posted_lines(&plan), [3]);
    }

    #[test]
    fn a_comment_of_an_earlier_release_on_another_path_at_the_same_line_is_not_adopted() {
        let inline = [create_index_entry(3)];
        let existing = [ExistingComment {
            path: "other.sql".to_string(),
            ..unkeyed(
                existing_comment(10, &inline[0], 3),
                unkeyed_body_of(&inline[0]),
            )
        }];

        let plan = plan_inline_comments(&existing, &inline);

        assert!(plan.update.is_empty(), "update: {:?}", plan.update);
        assert_eq!(plan.delete, comment_ids(&[10]));
        assert_eq!(posted_lines(&plan), [3]);
    }

    #[test]
    fn a_comment_elsewhere_in_the_findings_statement_is_kept_when_the_anchor_moves() {
        let inline = [statement_entry(30, 39, 33)];
        let existing = [existing_comment(10, &inline[0], 38)];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(plan.kept, 1);
        assert!(plan.post.is_empty() && plan.delete.is_empty() && plan.update.is_empty());
    }

    #[test]
    fn a_comment_just_outside_the_findings_statement_is_not_taken() {
        let inline = [statement_entry(30, 39, 33)];
        let existing = [
            existing_comment(10, &inline[0], 29),
            existing_comment(11, &inline[0], 40),
        ];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(plan.kept, 0);
        assert_eq!(plan.delete, comment_ids(&[10, 11]));
        assert_eq!(posted_lines(&plan), [33]);
    }

    #[test]
    fn the_findings_text_elsewhere_in_its_statement_wins_over_its_key_on_the_anchor_line() {
        let inline = [in_block_statement_entry(30, 39, 33, 12)];
        let other_digits = in_block_statement_entry(30, 39, 33, 10);
        let existing = [
            existing_comment(10, &other_digits, 33),
            existing_comment(11, &inline[0], 38),
        ];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(plan.kept, 1);
        assert!(plan.update.is_empty(), "update: {:?}", plan.update);
        assert_eq!(plan.delete, comment_ids(&[10]));
    }

    #[test]
    fn of_two_comments_with_the_findings_text_in_its_statement_the_one_on_the_anchor_is_kept() {
        let inline = [statement_entry(30, 39, 33)];
        let existing = [
            existing_comment(10, &inline[0], 38),
            existing_comment(11, &inline[0], 33),
        ];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(plan.kept, 1);
        assert_eq!(plan.delete, comment_ids(&[10]));
    }

    #[test]
    fn a_comment_with_the_key_but_another_text_in_the_statement_is_edited_where_it_is() {
        let inline = [in_block_statement_entry(30, 39, 33, 12)];
        let other_digits = in_block_statement_entry(30, 39, 33, 10);
        let existing = [existing_comment(10, &other_digits, 38)];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(
            plan.update
                .iter()
                .map(|update| update.id)
                .collect::<Vec<_>>(),
            comment_ids(&[10])
        );
        assert!(plan.post.is_empty() && plan.delete.is_empty());
    }

    #[test]
    fn a_comment_of_an_earlier_release_elsewhere_in_the_findings_statement_is_adopted() {
        let inline = [statement_entry(30, 39, 33)];
        let existing = [unkeyed(
            existing_comment(10, &inline[0], 38),
            unkeyed_body_of(&inline[0]),
        )];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(
            plan.update
                .iter()
                .map(|update| update.id)
                .collect::<Vec<_>>(),
            comment_ids(&[10])
        );
        assert!(plan.post.is_empty() && plan.delete.is_empty());
    }

    #[test]
    fn a_new_finding_on_the_line_of_a_fixed_one_does_not_take_over_its_thread() {
        let inline = [char_column_entry("addr2"), char_column_entry("addr3")];
        let existing = [
            with_replies(existing_comment(10, &char_column_entry("addr1"), 1)),
            existing_comment(11, &inline[0], 1),
        ];

        assert_eq!(
            planned(&existing, &inline),
            Planned {
                kept: 1,
                marked_resolved: vec![10],
                posted_on: vec![1],
                ..Planned::default()
            }
        );
    }

    #[test]
    fn of_two_comments_with_the_key_and_another_text_the_one_on_the_anchor_line_is_edited() {
        let inline = [in_block_statement_entry(30, 39, 33, 12)];
        let existing = [
            existing_comment(10, &in_block_statement_entry(30, 39, 33, 10), 38),
            existing_comment(11, &in_block_statement_entry(30, 39, 33, 11), 33),
        ];

        assert_eq!(
            planned(&existing, &inline),
            Planned {
                updated: vec![11],
                deleted: vec![10],
                ..Planned::default()
            }
        );
    }

    #[test]
    fn of_two_comments_of_an_earlier_release_the_one_on_the_anchor_line_is_adopted() {
        let inline = [statement_entry(30, 39, 33)];
        let existing = [
            unkeyed(
                existing_comment(10, &inline[0], 38),
                unkeyed_body_of(&inline[0]),
            ),
            unkeyed(
                existing_comment(11, &inline[0], 33),
                unkeyed_body_of(&inline[0]),
            ),
        ];

        assert_eq!(
            planned(&existing, &inline),
            Planned {
                updated: vec![11],
                deleted: vec![10],
                ..Planned::default()
            }
        );
    }

    #[test]
    fn a_comment_with_the_key_wins_over_one_of_an_earlier_release() {
        let inline = [in_block_statement_entry(30, 39, 33, 12)];
        let existing = [
            unkeyed(
                existing_comment(10, &inline[0], 33),
                unkeyed_body_of(&inline[0]),
            ),
            existing_comment(11, &in_block_statement_entry(30, 39, 33, 10), 38),
        ];

        assert_eq!(
            planned(&existing, &inline),
            Planned {
                updated: vec![11],
                deleted: vec![10],
                ..Planned::default()
            }
        );
    }

    #[test]
    fn a_comment_on_a_line_two_statements_share_goes_to_the_one_anchored_there() {
        let inline = [
            in_block_statement_entry(1, 5, 1, 20),
            in_block_statement_entry(5, 9, 5, 21),
        ];
        let existing = [existing_comment(
            10,
            &in_block_statement_entry(5, 9, 5, 19),
            5,
        )];

        assert_eq!(
            planned(&existing, &inline),
            Planned {
                updated: vec![10],
                posted_on: vec![1],
                ..Planned::default()
            }
        );
    }

    #[test]
    fn of_two_comments_with_the_key_and_another_text_the_one_people_replied_to_is_edited() {
        let inline = [in_block_statement_entry(30, 39, 33, 12)];
        let existing = [
            existing_comment(10, &in_block_statement_entry(30, 39, 33, 10), 33),
            with_replies(existing_comment(
                11,
                &in_block_statement_entry(30, 39, 33, 11),
                33,
            )),
        ];

        assert_eq!(
            planned(&existing, &inline),
            Planned {
                updated: vec![11],
                deleted: vec![10],
                ..Planned::default()
            }
        );
    }

    #[test]
    fn of_two_identical_comments_the_one_people_replied_to_is_kept() {
        let inline = [create_index_entry(3)];
        let existing = [
            existing_comment(10, &inline[0], 3),
            with_replies(existing_comment(11, &inline[0], 3)),
        ];

        assert_eq!(
            planned(&existing, &inline),
            Planned {
                kept: 1,
                deleted: vec![10],
                ..Planned::default()
            }
        );
    }

    #[test]
    fn a_finding_in_a_renamed_file_gets_a_new_comment_and_the_old_one_is_deleted() {
        let mut renamed = create_index_entry(3);
        renamed.path = "renamed.sql".to_string();
        let existing = [existing_comment(10, &create_index_entry(3), 3)];
        let inline = [renamed];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(plan.kept, 0);
        assert_eq!(plan.post.len(), 1);
        assert_eq!(plan.delete, comment_ids(&[10]));
    }

    #[test]
    fn the_finding_key_is_stable_and_depends_on_rule_path_and_message_but_not_on_line_or_severity()
    {
        let key = finding_key(&create_index_entry(3));
        let mut other_severity = create_index_entry(40);
        other_severity.finding.severity = Severity::Info;
        let mut other_message = create_index_entry(3);
        other_message.finding.message =
            finding_message!("{message}!", message = other_message.finding.message);
        let mut other_path = create_index_entry(3);
        other_path.path = "b.sql".to_string();
        let mut other_rule = create_index_entry(3);
        other_rule.finding.rule_id = RuleId::Pgm002;

        assert_eq!(key, "PGM001-db80aa9cb39c4c45");
        assert_eq!(finding_key(&other_severity), key);
        assert_ne!(finding_key(&other_message), key);
        assert_ne!(finding_key(&other_path), key);
        assert_ne!(finding_key(&other_rule), key);
    }

    #[test]
    fn the_finding_key_reads_every_line_number_in_the_message_as_the_same() {
        let key = finding_key(&concurrently_in_block_entry(7, 3));

        assert_eq!(finding_key(&concurrently_in_block_entry(19, 15)), key);
        assert_eq!(finding_key(&concurrently_in_block_entry(7, 1234)), key);
    }

    #[test]
    fn the_finding_key_reads_only_the_digits_after_the_word_line_as_a_line_number() {
        let key_of = |message: &str| {
            let mut entry = create_index_entry(3);
            entry.finding.message = finding_message!("{message}", message);
            finding_key(&entry)
        };

        assert_eq!(
            key_of("the COMMIT on line 12 ends"),
            key_of("the COMMIT on line 7 ends")
        );
        assert_ne!(
            key_of("the COMMIT on line 12 ends"),
            key_of("the COMMIT on line x ends")
        );
        assert_ne!(key_of("index 'outline 12'"), key_of("index 'outline 7'"));
        assert_ne!(key_of("table 'line12'"), key_of("table 'line7'"));
        assert_ne!(
            key_of("column 'order_line 12'"),
            key_of("column 'order_line 7'")
        );
        assert_ne!(key_of("takes 2 parents"), key_of("takes 3 parents"));
    }

    #[test]
    fn a_message_that_differs_only_in_a_line_number_keeps_its_comment_which_is_edited() {
        let before = concurrently_in_block_entry(7, 3);
        let inline = [concurrently_in_block_entry(9, 5)];
        let existing = [existing_comment(10, &before, 9)];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(plan.update.len(), 1);
        assert_eq!(plan.update[0].id, octocrab::models::CommentId(10));
        assert!(plan.update[0].body.contains("opens on line 5."));
        assert!(plan.post.is_empty() && plan.delete.is_empty());
    }

    #[test]
    fn the_markers_this_version_writes_or_an_earlier_one_wrote_are_the_tools_own() {
        assert_eq!(
            InlineMarker::parse(
                "**error** m (PGM001)\n\n<!-- pg-migration-lint:inline key=PGM001-00ff -->"
            ),
            keyed("PGM001-00ff")
        );
        assert_eq!(
            InlineMarker::parse(
                "**note** m (PGM001)\r\n\r\n<!-- pg-migration-lint:inline key=PGM001-00ff -->\r\n"
            ),
            keyed("PGM001-00ff")
        );
        assert_eq!(
            InlineMarker::parse("**warning** m (PGM501)\n\n<!-- pg-migration-lint:inline -->"),
            Some(unscoped_and_unkeyed())
        );
        assert_eq!(
            InlineMarker::parse(
                "**error** m (PGM001)\n\n<!-- pg-migration-lint:inline scope=. key=PGM001-00ff -->"
            ),
            scoped(".", "PGM001-00ff")
        );
        assert_eq!(
            InlineMarker::parse(
                "**error** m (PGM001)\n\n\
                 <!-- pg-migration-lint:inline scope=services/order-api%20v2 key=PGM001-00ff -->"
            ),
            scoped("services/order-api%20v2", "PGM001-00ff")
        );
    }

    #[rstest::rstest]
    #[case::attribute_after_the_key("<!-- pg-migration-lint:inline key=PGM001-00ff v=2 -->")]
    #[case::attribute_before_the_key("<!-- pg-migration-lint:inline v=2 key=PGM001-00ff -->")]
    #[case::attribute_between_scope_and_key(
        "<!-- pg-migration-lint:inline scope=a v=2 key=PGM001-00ff -->"
    )]
    #[case::scope_after_the_key("<!-- pg-migration-lint:inline key=PGM001-00ff scope=a -->")]
    #[case::scope_without_a_key("<!-- pg-migration-lint:inline scope=a -->")]
    #[case::empty_scope("<!-- pg-migration-lint:inline scope= key=PGM001-00ff -->")]
    #[case::scope_with_a_character_no_token_has(
        "<!-- pg-migration-lint:inline scope=a:b key=PGM001-00ff -->"
    )]
    #[case::scope_with_two_hyphens_in_a_row(
        "<!-- pg-migration-lint:inline scope=a--b key=PGM001-00ff -->"
    )]
    #[case::key_of_another_shape("<!-- pg-migration-lint:inline key=v2:PGM001/00ff -->")]
    #[case::text_inside_after_the_key("<!-- pg-migration-lint:inline key=PGM001-00ff anything -->")]
    #[case::empty_key("<!-- pg-migration-lint:inline key= -->")]
    #[case::unterminated("<!-- pg-migration-lint:inline key=PGM001-00ff")]
    #[case::no_space_before_the_end("<!-- pg-migration-lint:inline key=PGM001-00ff-->")]
    #[case::resolved("<!-- pg-migration-lint:inline-resolved -->")]
    #[case::another_kind("<!-- pg-migration-lint:inlinekey=PGM001-00ff -->")]
    fn a_marker_of_an_unknown_form_is_not_the_tools_own(#[case] marker: &str) {
        assert_eq!(
            InlineMarker::parse(&format!("**error** m (PGM001)\n\n{marker}")),
            None
        );
    }

    #[rstest::rstest]
    #[case::quoted_copy(
        "> **error** m (PGM001)\n>\n> <!-- pg-migration-lint:inline key=PGM001-00ff -->"
    )]
    #[case::text_after_the_marker(
        "**error** m (PGM001)\n\n<!-- pg-migration-lint:inline key=PGM001-00ff -->\n\nI disagree"
    )]
    #[case::text_before_the_badge(
        "See this:\n\n**error** m (PGM001)\n\n<!-- pg-migration-lint:inline key=PGM001-00ff -->"
    )]
    #[case::marker_alone("<!-- pg-migration-lint:inline key=PGM001-00ff -->")]
    fn a_comment_without_the_shape_of_the_tools_body_is_not_its_own(#[case] body: &str) {
        assert_eq!(InlineMarker::parse(body), None);
    }

    #[rstest::rstest]
    #[case::quoted_copy(
        "> ## pg-migration-lint\n>\n> | Severity | Count |\n>\n> <!-- pg-migration-lint:summary -->"
    )]
    #[case::text_after_the_marker(
        "## pg-migration-lint\n\ntable\n\n<!-- pg-migration-lint:summary -->\n\nwhy is this here?"
    )]
    #[case::text_before_the_title(
        "FYI\n\n## pg-migration-lint\n\ntable\n\n<!-- pg-migration-lint:summary -->"
    )]
    #[case::marker_alone("<!-- pg-migration-lint:summary -->")]
    #[case::other_text_in_the_title_line(
        "## pg-migration-lint is noisy\n\ntable\n\n<!-- pg-migration-lint:summary -->"
    )]
    #[case::unknown_attribute(
        "## pg-migration-lint\n\ntable\n\n<!-- pg-migration-lint:summary v=2 -->"
    )]
    #[case::attribute_after_the_scope(
        "## pg-migration-lint\n\ntable\n\n<!-- pg-migration-lint:summary scope=a v=2 -->"
    )]
    #[case::empty_scope(
        "## pg-migration-lint\n\ntable\n\n<!-- pg-migration-lint:summary scope= -->"
    )]
    #[case::scope_with_a_character_no_token_has(
        "## pg-migration-lint\n\ntable\n\n<!-- pg-migration-lint:summary scope=a>b -->"
    )]
    fn an_issue_comment_without_the_shape_of_the_summary_is_not_the_tools_own(#[case] body: &str) {
        assert_eq!(summary_comment_scope(body), None);
    }

    #[test]
    fn a_summary_comment_of_a_release_before_scopes_is_the_tools_own_and_has_no_scope() {
        assert_eq!(
            summary_comment_scope(&format!(
                "## pg-migration-lint\n\ntable\n\n{UNSCOPED_SUMMARY_MARKER}\n"
            )),
            Some(SummaryScope::Unscoped)
        );
    }

    #[test]
    fn the_summary_body_the_tool_writes_is_its_own_however_github_stored_it() {
        let body = summary_comment_body(&[], SeverityCounts::default(), &[], None);

        let root = Some(SummaryScope::Scoped(".".to_string()));
        assert_eq!(summary_comment_scope(&body), root);
        assert_eq!(
            summary_comment_scope(&body.trim_end().replace('\n', "\r\n")),
            root
        );
    }
}

mod http_tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn test_clients(base_uri: &str) -> ApiClients {
        crate::github::build_api_clients("test-token", Some(base_uri))
            .expect("clients of the mock server")
    }

    fn pr_ref() -> PullRequestRef<'static> {
        static ROOT: std::sync::LazyLock<CommentScope> =
            std::sync::LazyLock::new(CommentScope::root);
        pr_ref_of(&ROOT)
    }

    fn pr_ref_of(scope: &CommentScope) -> PullRequestRef<'_> {
        PullRequestRef {
            owner: "o",
            repo: "r",
            number: 1,
            scope,
        }
    }

    fn review_comment_json(
        id: u64,
        path: &str,
        line: Option<u64>,
        body: &str,
        in_reply_to_id: Option<u64>,
    ) -> serde_json::Value {
        let mut comment = serde_json::json!({
            "url": "https://example.com/c",
            "pull_request_review_id": null,
            "id": id,
            "node_id": "n",
            "diff_hunk": "",
            "path": path,
            "position": null,
            "original_position": null,
            "commit_id": "c",
            "original_commit_id": "c",
            "user": null,
            "body": body,
            "created_at": "2024-01-01T00:00:00Z",
            "updated_at": "2024-01-01T00:00:00Z",
            "html_url": "https://example.com/c",
            "pull_request_url": "https://example.com/pr",
            "_links": {},
            "line": line,
            "original_line": 3,
        });
        if let Some(parent) = in_reply_to_id {
            comment["in_reply_to_id"] = parent.into();
        }
        comment
    }

    fn issue_comment_json(id: u64, body: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id,
            "node_id": "n",
            "url": "https://example.com/c",
            "html_url": "https://example.com/c",
            "body": body,
            "user": {
                "login": "someone",
                "id": 1,
                "node_id": "n",
                "avatar_url": "https://example.com/a",
                "gravatar_id": "",
                "url": "https://example.com/u",
                "html_url": "https://example.com/u",
                "followers_url": "https://example.com/u/followers",
                "following_url": "https://example.com/u/following",
                "gists_url": "https://example.com/u/gists",
                "starred_url": "https://example.com/u/starred",
                "subscriptions_url": "https://example.com/u/subscriptions",
                "organizations_url": "https://example.com/u/orgs",
                "repos_url": "https://example.com/u/repos",
                "events_url": "https://example.com/u/events",
                "received_events_url": "https://example.com/u/received_events",
                "type": "User",
                "site_admin": false,
                "name": null,
                "patch_url": null,
            },
            "created_at": "2024-01-01T00:00:00Z",
        })
    }

    fn comment_of(id: u64, entry: &InlineEntry, line: Option<u64>) -> serde_json::Value {
        review_comment_json(id, &entry.path, line, &inline_comment_body(entry), None)
    }

    fn reply_to(parent: u64, id: u64, body: &str) -> serde_json::Value {
        review_comment_json(id, "a.sql", Some(3), body, Some(parent))
    }

    /// The summary comment a run with `inline` and no summary-routed
    /// findings leaves behind.
    fn summary_of(inline: &[InlineEntry]) -> serde_json::Value {
        issue_comment_json(
            42,
            &summary_comment_body(&[], severity_counts_of(inline), &rule_ids_of(inline), None),
        )
    }

    fn severity_counts_of(inline: &[InlineEntry]) -> SeverityCounts {
        let findings: Vec<Finding> = inline.iter().map(|entry| entry.finding.clone()).collect();
        crate::github::filter::count_by_severity(&findings)
    }

    fn rule_ids_of(inline: &[InlineEntry]) -> Vec<RuleId> {
        let findings: Vec<Finding> = inline.iter().map(|entry| entry.finding.clone()).collect();
        crate::github::filter::unique_rule_ids(&findings)
    }

    /// Answers every write a run can make with success.
    async fn mount_writes(mock_server: &MockServer) {
        use wiremock::matchers::path_regex;

        Mock::given(method("POST"))
            .and(path("/repos/o/r/pulls/1/reviews"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/repos/o/r/issues/1/comments"))
            .respond_with(
                ResponseTemplate::new(201).set_body_json(issue_comment_json(42, "summary")),
            )
            .mount(mock_server)
            .await;
        for comment_route in [
            "^/repos/o/r/pulls/comments/[0-9]+$",
            "^/repos/o/r/issues/comments/[0-9]+$",
        ] {
            Mock::given(method("PATCH"))
                .and(path_regex(comment_route))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
                .mount(mock_server)
                .await;
            Mock::given(method("DELETE"))
                .and(path_regex(comment_route))
                .respond_with(ResponseTemplate::new(204))
                .mount(mock_server)
                .await;
        }
    }

    /// Every request of the run that is not a `GET`.
    async fn writes(mock_server: &MockServer) -> Vec<wiremock::Request> {
        mock_server
            .received_requests()
            .await
            .expect("request recording should be enabled")
            .into_iter()
            .filter(|request| request.method.as_str() != "GET")
            .collect()
    }

    async fn write_routes(mock_server: &MockServer) -> Vec<String> {
        writes(mock_server)
            .await
            .iter()
            .map(|request| format!("{} {}", request.method, request.url.path()))
            .collect()
    }

    fn sent_body(request: &wiremock::Request) -> serde_json::Value {
        request.body_json().expect("request body should be JSON")
    }

    /// Runs [`post_comments`] for `inline` against a pull request that
    /// already has `review_comments` and `issue_comments`.
    async fn reconcile_against(
        review_comments: serde_json::Value,
        issue_comments: serde_json::Value,
        inline: &[InlineEntry],
    ) -> (MockServer, PostedComments) {
        let mock_server = MockServer::start().await;
        let posted = reconcile_on(&mock_server, review_comments, issue_comments, inline)
            .await
            .expect("reconciling should succeed");
        (mock_server, posted)
    }

    /// [`reconcile_against`] on a server whose answers to some requests the
    /// test has already mounted; every other write succeeds.
    async fn reconcile_on(
        mock_server: &MockServer,
        review_comments: serde_json::Value,
        issue_comments: serde_json::Value,
        inline: &[InlineEntry],
    ) -> Result<PostedComments, PostingError> {
        mount_comment_listings(mock_server, review_comments, issue_comments).await;
        mount_writes(mock_server).await;

        post_comments(
            &test_clients(&mock_server.uri()),
            pr_ref(),
            "deadbeef",
            inline,
            &[],
            severity_counts_of(inline),
            &rule_ids_of(inline),
        )
        .await
    }

    async fn mount_refusal(mock_server: &MockServer, http_method: &str, route: &str, status: u16) {
        Mock::given(method(http_method))
            .and(path(route))
            .respond_with(
                ResponseTemplate::new(status).set_body_json(serde_json::json!({
                    "message": "refused",
                    "documentation_url": "https://docs.github.com/rest",
                })),
            )
            .mount(mock_server)
            .await;
    }

    #[tokio::test]
    async fn an_unchanged_finding_makes_no_write_call() {
        let inline = [create_index_entry(3)];

        let (mock_server, posted) = reconcile_against(
            serde_json::json!([comment_of(10, &inline[0], Some(3))]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        assert_eq!(write_routes(&mock_server).await, [] as [&str; 0]);
        assert_eq!(
            posted,
            PostedComments {
                inline_kept: 1,
                summary: SummaryChange::Unchanged,
                ..PostedComments::default()
            }
        );
        assert!(posted.is_unchanged());
    }

    #[tokio::test]
    async fn an_unchanged_finding_whose_line_shifted_keeps_its_comment() {
        let inline = [create_index_entry(12)];

        let (mock_server, posted) = reconcile_against(
            serde_json::json!([comment_of(10, &create_index_entry(3), Some(12))]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        assert_eq!(write_routes(&mock_server).await, [] as [&str; 0]);
        assert_eq!(posted.inline_kept, 1);
    }

    #[tokio::test]
    async fn an_unchanged_finding_with_a_reply_makes_no_write_call() {
        let inline = [create_index_entry(3)];

        let (mock_server, _) = reconcile_against(
            serde_json::json!([
                comment_of(10, &inline[0], Some(3)),
                reply_to(10, 11, "we accept this one"),
            ]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        assert_eq!(write_routes(&mock_server).await, [] as [&str; 0]);
    }

    #[tokio::test]
    async fn a_new_finding_is_posted_as_one_review_with_one_comment() {
        let inline = [create_index_entry(3), missing_fk_index_entry(8)];

        let (mock_server, posted) = reconcile_against(
            serde_json::json!([comment_of(10, &inline[0], Some(3))]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        let writes = writes(&mock_server).await;
        assert_eq!(
            write_routes(&mock_server).await,
            ["POST /repos/o/r/pulls/1/reviews"]
        );
        assert_eq!(
            sent_body(&writes[0]),
            serde_json::json!({
                "commit_id": "deadbeef",
                "event": "COMMENT",
                "comments": [{
                    "path": "db/b.sql",
                    "line": 8,
                    "side": "RIGHT",
                    "body": inline_comment_body(&inline[1]),
                }],
            })
        );
        assert_eq!((posted.inline_kept, posted.inline_posted), (1, 1));
    }

    #[tokio::test]
    async fn a_fixed_finding_without_replies_is_deleted_and_no_review_is_submitted() {
        let fixed = create_index_entry(3);
        let inline = [missing_fk_index_entry(8)];

        let (mock_server, posted) = reconcile_against(
            serde_json::json!([
                comment_of(10, &fixed, Some(3)),
                comment_of(12, &inline[0], Some(8)),
                review_comment_json(13, "a.sql", Some(3), "a comment of a human", None),
            ]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        assert_eq!(
            write_routes(&mock_server).await,
            ["DELETE /repos/o/r/pulls/comments/10"]
        );
        assert_eq!((posted.inline_kept, posted.inline_removed), (1, 1));
    }

    #[tokio::test]
    async fn a_fixed_finding_with_a_reply_is_marked_resolved_and_not_deleted() {
        let fixed = create_index_entry(3);
        let inline = [missing_fk_index_entry(8)];
        let quoting_reply = format!("> {}\n\nwill fix", inline_comment_body(&fixed));

        let (mock_server, posted) = reconcile_against(
            serde_json::json!([
                comment_of(10, &fixed, Some(3)),
                reply_to(10, 11, &quoting_reply),
                comment_of(12, &inline[0], Some(8)),
            ]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        let writes = writes(&mock_server).await;
        assert_eq!(
            write_routes(&mock_server).await,
            ["PATCH /repos/o/r/pulls/comments/10"]
        );
        assert_eq!(
            sent_body(&writes[0]),
            serde_json::json!({
                "body": format!(
                    "_pg-migration-lint no longer reports this finding here._\n\n\
                     > **error** PGM001 test finding (PGM001)\n\n{RESOLVED_MARKER}"
                ),
            })
        );
        assert_eq!(posted.inline_removed, 1);
    }

    #[tokio::test]
    async fn a_comment_marked_resolved_is_left_alone_by_later_runs() {
        let inline = [missing_fk_index_entry(8)];
        let resolved = format!(
            "_pg-migration-lint no longer reports this finding here._\n\n\
             > **error** PGM001 test finding (PGM001)\n\n{RESOLVED_MARKER}"
        );

        let (mock_server, _) = reconcile_against(
            serde_json::json!([
                review_comment_json(10, "a.sql", Some(3), &resolved, None),
                reply_to(10, 11, "will fix"),
                comment_of(12, &inline[0], Some(8)),
            ]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        assert_eq!(write_routes(&mock_server).await, [] as [&str; 0]);
    }

    #[tokio::test]
    async fn a_finding_whose_comment_is_outdated_gets_a_new_comment_and_the_old_one_is_deleted() {
        let inline = [create_index_entry(3)];

        let (mock_server, _) = reconcile_against(
            serde_json::json!([comment_of(10, &inline[0], None)]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        assert_eq!(
            write_routes(&mock_server).await,
            [
                "DELETE /repos/o/r/pulls/comments/10",
                "POST /repos/o/r/pulls/1/reviews"
            ]
        );
    }

    #[tokio::test]
    async fn a_grouped_finding_whose_other_lines_changed_has_its_comment_edited_in_place() {
        let before = inline_entry(grouped_finding(&[3, 8, 13]), "a.sql", 3);
        let inline = [inline_entry(grouped_finding(&[3, 9, 14]), "a.sql", 3)];

        let (mock_server, posted) = reconcile_against(
            serde_json::json!([comment_of(10, &before, Some(3)), reply_to(10, 11, "on it"),]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        let writes = writes(&mock_server).await;
        assert_eq!(
            write_routes(&mock_server).await,
            ["PATCH /repos/o/r/pulls/comments/10"]
        );
        assert_eq!(
            sent_body(&writes[0]),
            serde_json::json!({ "body": inline_comment_body(&inline[0]) })
        );
        assert!(inline_comment_body(&inline[0]).contains("Also at lines 9, 14."));
        assert_eq!(posted.inline_updated, 1);
    }

    #[tokio::test]
    async fn an_unchanged_grouped_finding_makes_no_write_call() {
        let inline = [inline_entry(grouped_finding(&[3, 8, 13]), "a.sql", 3)];

        let (mock_server, _) = reconcile_against(
            serde_json::json!([comment_of(10, &inline[0], Some(3))]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        assert_eq!(write_routes(&mock_server).await, [] as [&str; 0]);
    }

    #[tokio::test]
    async fn a_comment_of_an_earlier_release_for_the_same_finding_is_given_its_key_in_place() {
        let inline = [create_index_entry(3)];
        let unkeyed = format!("**error** PGM001 test finding (PGM001)\n\n{UNKEYED_INLINE_MARKER}");

        let (mock_server, _) = reconcile_against(
            serde_json::json!([review_comment_json(10, "a.sql", Some(3), &unkeyed, None)]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        let writes = writes(&mock_server).await;
        assert_eq!(
            write_routes(&mock_server).await,
            ["PATCH /repos/o/r/pulls/comments/10"]
        );
        assert_eq!(
            sent_body(&writes[0]),
            serde_json::json!({ "body": inline_comment_body(&inline[0]) })
        );
    }

    #[tokio::test]
    async fn a_comment_of_an_earlier_release_for_a_fixed_finding_is_deleted() {
        let inline = [missing_fk_index_entry(8)];
        let unkeyed = format!("**error** PGM001 test finding (PGM001)\n\n{UNKEYED_INLINE_MARKER}");

        let (mock_server, _) = reconcile_against(
            serde_json::json!([
                review_comment_json(10, "a.sql", Some(3), &unkeyed, None),
                comment_of(12, &inline[0], Some(8)),
            ]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        assert_eq!(
            write_routes(&mock_server).await,
            ["DELETE /repos/o/r/pulls/comments/10"]
        );
    }

    #[tokio::test]
    async fn the_summary_comment_is_edited_in_place_when_the_findings_change() {
        let before = [create_index_entry(3)];
        let inline = [create_index_entry(3), missing_fk_index_entry(8)];

        let (mock_server, posted) = reconcile_against(
            serde_json::json!([
                comment_of(10, &inline[0], Some(3)),
                comment_of(12, &inline[1], Some(8)),
            ]),
            serde_json::json!([
                issue_comment_json(7, "a comment of a human"),
                summary_of(&before),
            ]),
            &inline,
        )
        .await;

        let writes = writes(&mock_server).await;
        assert_eq!(
            write_routes(&mock_server).await,
            ["PATCH /repos/o/r/issues/comments/42"]
        );
        assert_eq!(
            sent_body(&writes[0]),
            serde_json::json!({
                "body": summary_comment_body(
                    &[],
                    severity_counts_of(&inline),
                    &rule_ids_of(&inline),
                    None
                ),
            })
        );
        assert_eq!(posted.summary, SummaryChange::Updated);
    }

    #[tokio::test]
    async fn a_summary_comment_stored_without_its_trailing_newline_is_not_edited() {
        let inline = [create_index_entry(3)];
        let stored = summary_comment_body(
            &[],
            severity_counts_of(&inline),
            &rule_ids_of(&inline),
            None,
        )
        .trim_end()
        .replace('\n', "\r\n");

        let (mock_server, _) = reconcile_against(
            serde_json::json!([comment_of(10, &inline[0], Some(3))]),
            serde_json::json!([issue_comment_json(42, &stored)]),
            &inline,
        )
        .await;

        assert_eq!(write_routes(&mock_server).await, [] as [&str; 0]);
    }

    #[tokio::test]
    async fn a_duplicate_summary_comment_is_deleted_and_the_first_one_kept() {
        let inline = [create_index_entry(3)];
        let mut duplicate = summary_of(&inline);
        duplicate["id"] = 43.into();

        let (mock_server, _) = reconcile_against(
            serde_json::json!([comment_of(10, &inline[0], Some(3))]),
            serde_json::json!([summary_of(&inline), duplicate]),
            &inline,
        )
        .await;

        assert_eq!(
            write_routes(&mock_server).await,
            ["DELETE /repos/o/r/issues/comments/43"]
        );
    }

    #[tokio::test]
    async fn a_fixed_partition_finding_is_deleted_and_the_new_one_above_gets_its_own_comment() {
        let inline = [
            partition_index_entry("orders_2026_00", 5),
            partition_index_entry("orders_2026_01", 15),
            partition_index_entry("orders_2026_03", 36),
        ];
        let fixed = partition_index_entry("orders_2026_02", 20);

        let (mock_server, posted) = reconcile_against(
            serde_json::json!([
                comment_of(1, &inline[1], Some(15)),
                comment_of(2, &fixed, Some(26)),
                comment_of(3, &inline[2], Some(36)),
            ]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        let writes = writes(&mock_server).await;
        assert_eq!(
            write_routes(&mock_server).await,
            [
                "DELETE /repos/o/r/pulls/comments/2",
                "POST /repos/o/r/pulls/1/reviews"
            ]
        );
        assert_eq!(
            sent_body(&writes[1])["comments"],
            serde_json::json!([{
                "path": "a.sql",
                "line": 5,
                "side": "RIGHT",
                "body": inline_comment_body(&inline[0]),
            }])
        );
        assert_eq!(
            (
                posted.inline_kept,
                posted.inline_posted,
                posted.inline_removed
            ),
            (2, 1, 1)
        );
    }

    #[tokio::test]
    async fn a_second_run_after_edits_adoptions_and_resolved_marks_makes_no_write_call() {
        let grouped_before = inline_entry(grouped_finding(&[20, 22, 24]), "a.sql", 20);
        let fixed = missing_fk_index_entry(8);
        let inline = [
            create_index_entry(3),
            inline_entry(grouped_finding(&[20, 23, 25]), "a.sql", 20),
            partition_index_entry("orders_2026_01", 40),
        ];
        let mut comments_by_id = std::collections::BTreeMap::from([
            (
                10,
                review_comment_json(10, "a.sql", Some(3), &unkeyed_body_of(&inline[0]), None),
            ),
            (11, comment_of(11, &grouped_before, Some(20))),
            (12, comment_of(12, &fixed, Some(8))),
            (
                13,
                review_comment_json(13, "db/b.sql", Some(8), "will fix", Some(12)),
            ),
        ]);

        let (first_run, first_posted) = reconcile_against(
            serde_json::json!(comments_by_id.values().collect::<Vec<_>>()),
            serde_json::json!([]),
            &inline,
        )
        .await;

        assert_eq!(
            write_routes(&first_run).await,
            [
                "PATCH /repos/o/r/pulls/comments/10",
                "PATCH /repos/o/r/pulls/comments/11",
                "PATCH /repos/o/r/pulls/comments/12",
                "POST /repos/o/r/pulls/1/reviews",
                "POST /repos/o/r/issues/1/comments"
            ]
        );
        assert_eq!(
            (
                first_posted.inline_updated,
                first_posted.inline_removed,
                first_posted.inline_posted
            ),
            (2, 1, 1)
        );
        let first_writes = writes(&first_run).await;
        for (id, edit) in [10, 11, 12].into_iter().zip(&first_writes) {
            comments_by_id.get_mut(&id).expect("an existing comment")["body"] =
                sent_body(edit)["body"].clone();
        }
        let new_comment = &sent_body(&first_writes[3])["comments"][0];
        comments_by_id.insert(
            100,
            review_comment_json(
                100,
                new_comment["path"].as_str().expect("path"),
                new_comment["line"].as_u64(),
                new_comment["body"].as_str().expect("body"),
                None,
            ),
        );
        let summary = issue_comment_json(
            42,
            sent_body(&first_writes[4])["body"].as_str().expect("body"),
        );

        let (second_run, second_posted) = reconcile_against(
            serde_json::json!(comments_by_id.values().collect::<Vec<_>>()),
            serde_json::json!([summary]),
            &inline,
        )
        .await;

        assert_eq!(write_routes(&second_run).await, [] as [&str; 0]);
        assert!(second_posted.is_unchanged());
        assert_eq!(second_posted.inline_kept, 3);
    }

    #[tokio::test]
    async fn of_two_comments_on_one_line_the_one_of_the_remaining_finding_keeps_its_thread() {
        let inline = [char_column_entry("addr2")];

        let (mock_server, posted) = reconcile_against(
            serde_json::json!([
                comment_of(10, &char_column_entry("addr1"), Some(1)),
                comment_of(11, &inline[0], Some(1)),
                review_comment_json(12, "a.sql", Some(1), "addr2 stays as it is", Some(11)),
            ]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        assert_eq!(
            write_routes(&mock_server).await,
            ["DELETE /repos/o/r/pulls/comments/10"]
        );
        assert_eq!((posted.inline_kept, posted.inline_removed), (1, 1));
    }

    #[tokio::test]
    async fn two_findings_on_one_line_listed_in_the_other_order_make_no_write_call() {
        let inline = [char_column_entry("addr1"), char_column_entry("addr2")];

        let (mock_server, posted) = reconcile_against(
            serde_json::json!([
                comment_of(11, &inline[1], Some(1)),
                comment_of(10, &inline[0], Some(1)),
            ]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        assert_eq!(write_routes(&mock_server).await, [] as [&str; 0]);
        assert_eq!(posted.inline_kept, 2);
    }

    #[tokio::test]
    async fn a_reply_with_the_text_of_one_of_the_tools_comments_is_left_untouched() {
        let fixed = create_index_entry(3);
        let inline = [missing_fk_index_entry(8)];

        let (mock_server, posted) = reconcile_against(
            serde_json::json!([
                review_comment_json(50, "a.sql", Some(3), "what did the linter say?", None),
                review_comment_json(51, "a.sql", Some(3), &inline_comment_body(&fixed), Some(50)),
                comment_of(12, &inline[0], Some(8)),
            ]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        assert_eq!(write_routes(&mock_server).await, [] as [&str; 0]);
        assert_eq!((posted.inline_kept, posted.inline_removed), (1, 0));
    }

    #[tokio::test]
    async fn an_inline_comment_stored_with_crlf_and_trailing_whitespace_is_not_edited() {
        let inline = [inline_entry(grouped_finding(&[3, 8, 13]), "a.sql", 3)];
        let stored = format!("{}  \n", inline_comment_body(&inline[0])).replace('\n', "\r\n");

        let (mock_server, posted) = reconcile_against(
            serde_json::json!([review_comment_json(10, "a.sql", Some(3), &stored, None)]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        assert_eq!(write_routes(&mock_server).await, [] as [&str; 0]);
        assert_eq!(posted.inline_kept, 1);
    }

    #[tokio::test]
    async fn a_comment_inside_a_multi_line_statement_survives_a_moved_anchor_run_after_run() {
        let inline = [statement_entry(30, 39, 33)];
        let listing = serde_json::json!([comment_of(10, &inline[0], Some(38))]);

        for _ in 0..2 {
            let (mock_server, posted) = reconcile_against(
                listing.clone(),
                serde_json::json!([summary_of(&inline)]),
                &inline,
            )
            .await;

            assert_eq!(write_routes(&mock_server).await, [] as [&str; 0]);
            assert_eq!(posted.inline_kept, 1);
        }
    }

    #[tokio::test]
    async fn a_new_column_finding_gets_its_own_comment_and_the_fixed_ones_thread_is_closed() {
        let inline = [char_column_entry("addr2"), char_column_entry("addr3")];

        let (mock_server, posted) = reconcile_against(
            serde_json::json!([
                comment_of(10, &char_column_entry("addr1"), Some(1)),
                review_comment_json(12, "a.sql", Some(1), "addr1 is legacy", Some(10)),
                comment_of(11, &inline[0], Some(1)),
            ]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        let writes = writes(&mock_server).await;
        assert_eq!(
            write_routes(&mock_server).await,
            [
                "PATCH /repos/o/r/pulls/comments/10",
                "POST /repos/o/r/pulls/1/reviews"
            ]
        );
        assert_eq!(
            sent_body(&writes[0]),
            serde_json::json!({
                "body": format!(
                    "_pg-migration-lint no longer reports this finding here._\n\n\
                     > **note** Column 'addr1' uses char(10) (PGM103)\n\n{RESOLVED_MARKER}"
                ),
            })
        );
        assert_eq!(
            sent_body(&writes[1])["comments"],
            serde_json::json!([{
                "path": "a.sql",
                "line": 1,
                "side": "RIGHT",
                "body": inline_comment_body(&inline[1]),
            }])
        );
        assert_eq!(
            (
                posted.inline_kept,
                posted.inline_posted,
                posted.inline_removed
            ),
            (1, 1, 1)
        );
    }

    #[tokio::test]
    async fn a_second_identical_run_makes_no_write_call() {
        let inline = [
            create_index_entry(3),
            missing_fk_index_entry(8),
            inline_entry(grouped_finding(&[20, 22, 24]), "a.sql", 20),
        ];

        let (first_run, first_posted) =
            reconcile_against(serde_json::json!([]), serde_json::json!([]), &inline).await;

        let first_writes = writes(&first_run).await;
        assert_eq!(
            write_routes(&first_run).await,
            [
                "POST /repos/o/r/pulls/1/reviews",
                "POST /repos/o/r/issues/1/comments"
            ]
        );
        assert_eq!(first_posted.inline_posted, 3);
        let review_comments: Vec<serde_json::Value> = sent_body(&first_writes[0])["comments"]
            .as_array()
            .expect("comments array")
            .iter()
            .zip(100..)
            .map(|(comment, id)| {
                review_comment_json(
                    id,
                    comment["path"].as_str().expect("path"),
                    comment["line"].as_u64(),
                    comment["body"].as_str().expect("body"),
                    None,
                )
            })
            .collect();
        let summary = issue_comment_json(
            42,
            sent_body(&first_writes[1])["body"].as_str().expect("body"),
        );

        let (second_run, second_posted) = reconcile_against(
            serde_json::json!(review_comments),
            serde_json::json!([summary]),
            &inline,
        )
        .await;

        assert_eq!(write_routes(&second_run).await, [] as [&str; 0]);
        assert!(second_posted.is_unchanged());
        assert_eq!(second_posted.inline_kept, 3);
    }

    #[tokio::test]
    async fn a_review_github_refuses_without_a_body_is_sent_again_with_one() {
        let mock_server = MockServer::start().await;
        mount_comment_listings(&mock_server, serde_json::json!([]), serde_json::json!([])).await;
        Mock::given(method("POST"))
            .and(path("/repos/o/r/pulls/1/reviews"))
            .and(|request: &wiremock::Request| {
                request
                    .body_json::<serde_json::Value>()
                    .is_ok_and(|body| body.get("body").is_some())
            })
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .expect(1)
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .and(path("/repos/o/r/pulls/1/reviews"))
            .respond_with(ResponseTemplate::new(422).set_body_json(serde_json::json!({
                "message": "Unprocessable Entity",
                "documentation_url": "https://docs.github.com/rest",
            })))
            .expect(1)
            .mount(&mock_server)
            .await;
        mount_writes(&mock_server).await;
        let inline = [create_index_entry(3)];

        let posted = post_comments(
            &test_clients(&mock_server.uri()),
            pr_ref(),
            "deadbeef",
            &inline,
            &[],
            severity_counts_of(&inline),
            &rule_ids_of(&inline),
        )
        .await
        .expect("posting should succeed");

        assert_eq!(posted.inline_posted, 1);
        let summary_request = &writes(&mock_server).await[2];
        assert!(
            !sent_body(summary_request)["body"]
                .as_str()
                .unwrap_or_default()
                .contains("could not be posted")
        );
        assert_eq!(
            write_routes(&mock_server).await,
            [
                "POST /repos/o/r/pulls/1/reviews",
                "POST /repos/o/r/pulls/1/reviews",
                "POST /repos/o/r/issues/1/comments"
            ]
        );
    }

    #[tokio::test]
    async fn a_failed_review_lists_only_the_findings_without_a_comment_in_the_summary() {
        let mock_server = MockServer::start().await;
        let inline = [create_index_entry(3), missing_fk_index_entry(8)];
        mount_comment_listings(
            &mock_server,
            serde_json::json!([comment_of(10, &inline[0], Some(3))]),
            serde_json::json!([]),
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/repos/o/r/pulls/1/reviews"))
            .respond_with(ResponseTemplate::new(422).set_body_json(serde_json::json!({
                "message": "Unprocessable Entity",
                "documentation_url": "https://docs.github.com/rest",
            })))
            .mount(&mock_server)
            .await;
        mount_writes(&mock_server).await;

        let posted = post_comments(
            &test_clients(&mock_server.uri()),
            pr_ref(),
            "deadbeef",
            &inline,
            &[],
            severity_counts_of(&inline),
            &rule_ids_of(&inline),
        )
        .await
        .expect("a failed inline post must not fail the whole run");

        let writes = writes(&mock_server).await;
        let summary_request = writes
            .iter()
            .find(|request| request.url.path().ends_with("/issues/1/comments"))
            .expect("the summary comment must have been posted");
        let body = sent_body(summary_request)["body"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            finding_lines(&body),
            [
                "- **warning** `PGM501` db/b.sql:8-8 -- PGM501 test finding \
              (inline comment could not be posted)"
            ]
        );
        assert_eq!((posted.inline_kept, posted.inline_posted), (1, 0));
        assert_eq!(
            write_routes(&mock_server).await,
            [
                "POST /repos/o/r/pulls/1/reviews",
                "POST /repos/o/r/pulls/1/reviews",
                "POST /repos/o/r/issues/1/comments"
            ]
        );
    }

    #[tokio::test]
    async fn a_clean_run_deletes_the_comments_without_replies_and_the_summary() {
        let fixed = create_index_entry(3);

        let (mock_server, posted) = reconcile_against(
            serde_json::json!([comment_of(10, &fixed, Some(3))]),
            serde_json::json!([summary_of(std::slice::from_ref(&fixed))]),
            &[],
        )
        .await;

        assert_eq!(
            write_routes(&mock_server).await,
            [
                "DELETE /repos/o/r/pulls/comments/10",
                "DELETE /repos/o/r/issues/comments/42"
            ]
        );
        assert_eq!(posted.summary, SummaryChange::Deleted);
        assert!(!posted.is_unchanged());
    }

    #[tokio::test]
    async fn a_comment_to_edit_that_is_already_gone_is_replaced_by_a_new_one() {
        let mock_server = MockServer::start().await;
        mount_refusal(&mock_server, "PATCH", "/repos/o/r/pulls/comments/10", 404).await;
        let before = inline_entry(grouped_finding(&[3, 8, 13]), "a.sql", 3);
        let inline = [inline_entry(grouped_finding(&[3, 9, 14]), "a.sql", 3)];

        let posted = reconcile_on(
            &mock_server,
            serde_json::json!([comment_of(10, &before, Some(3))]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await
        .expect("a comment that is gone is not an error");

        assert_eq!(
            write_routes(&mock_server).await,
            [
                "PATCH /repos/o/r/pulls/comments/10",
                "POST /repos/o/r/pulls/1/reviews"
            ]
        );
        assert_eq!((posted.inline_posted, posted.inline_updated), (1, 0));
        assert!(posted.is_complete());
    }

    #[tokio::test]
    async fn a_comment_to_delete_that_is_already_gone_counts_as_deleted() {
        let mock_server = MockServer::start().await;
        mount_refusal(&mock_server, "DELETE", "/repos/o/r/pulls/comments/10", 404).await;
        let inline = [missing_fk_index_entry(8)];

        let posted = reconcile_on(
            &mock_server,
            serde_json::json!([
                comment_of(10, &create_index_entry(3), Some(3)),
                comment_of(12, &inline[0], Some(8)),
            ]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await
        .expect("a comment that is gone is not an error");

        assert_eq!(
            write_routes(&mock_server).await,
            ["DELETE /repos/o/r/pulls/comments/10"]
        );
        assert_eq!(posted.inline_removed, 1);
        assert!(posted.is_complete());
    }

    #[tokio::test]
    async fn a_comment_to_mark_resolved_that_is_already_gone_counts_as_removed() {
        let mock_server = MockServer::start().await;
        mount_refusal(&mock_server, "PATCH", "/repos/o/r/pulls/comments/10", 404).await;
        let inline = [missing_fk_index_entry(8)];

        let posted = reconcile_on(
            &mock_server,
            serde_json::json!([
                comment_of(10, &create_index_entry(3), Some(3)),
                reply_to(10, 11, "will fix"),
                comment_of(12, &inline[0], Some(8)),
            ]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await
        .expect("a comment that is gone is not an error");

        assert_eq!(posted.inline_removed, 1);
        assert!(posted.is_complete());
        assert_eq!(
            write_routes(&mock_server).await,
            ["PATCH /repos/o/r/pulls/comments/10"]
        );
    }

    #[tokio::test]
    async fn a_summary_comment_to_edit_that_is_already_gone_is_created_again() {
        let mock_server = MockServer::start().await;
        mount_refusal(&mock_server, "PATCH", "/repos/o/r/issues/comments/42", 404).await;
        let inline = [create_index_entry(3), missing_fk_index_entry(8)];

        let posted = reconcile_on(
            &mock_server,
            serde_json::json!([
                comment_of(10, &inline[0], Some(3)),
                comment_of(12, &inline[1], Some(8)),
            ]),
            serde_json::json!([summary_of(&inline[..1])]),
            &inline,
        )
        .await
        .expect("a summary comment that is gone is not an error");

        assert_eq!(
            write_routes(&mock_server).await,
            [
                "PATCH /repos/o/r/issues/comments/42",
                "POST /repos/o/r/issues/1/comments"
            ]
        );
        assert_eq!(posted.summary, SummaryChange::Created);
    }

    #[tokio::test]
    async fn a_summary_comment_to_delete_that_is_already_gone_counts_as_deleted() {
        let mock_server = MockServer::start().await;
        mount_refusal(&mock_server, "DELETE", "/repos/o/r/issues/comments/42", 404).await;

        let posted = reconcile_on(
            &mock_server,
            serde_json::json!([]),
            serde_json::json!([summary_of(&[create_index_entry(3)])]),
            &[],
        )
        .await
        .expect("a summary comment that is gone is not an error");

        assert_eq!(posted.summary, SummaryChange::Deleted);
        assert_eq!(
            write_routes(&mock_server).await,
            ["DELETE /repos/o/r/issues/comments/42"]
        );
    }

    #[tokio::test]
    async fn a_duplicate_summary_comment_that_is_already_gone_counts_as_deleted() {
        let mock_server = MockServer::start().await;
        mount_refusal(&mock_server, "DELETE", "/repos/o/r/issues/comments/43", 404).await;
        let inline = [create_index_entry(3)];
        let mut duplicate = summary_of(&inline);
        duplicate["id"] = 43.into();

        let posted = reconcile_on(
            &mock_server,
            serde_json::json!([comment_of(10, &inline[0], Some(3))]),
            serde_json::json!([summary_of(&inline), duplicate]),
            &inline,
        )
        .await
        .expect("a comment that is gone is not an error");

        assert!(posted.is_complete());
        assert_eq!(
            write_routes(&mock_server).await,
            ["DELETE /repos/o/r/issues/comments/43"]
        );
    }

    #[tokio::test]
    async fn a_refused_write_to_one_comment_does_not_stop_the_review_and_the_summary() {
        let mock_server = MockServer::start().await;
        mount_refusal(&mock_server, "DELETE", "/repos/o/r/pulls/comments/10", 403).await;
        let inline = [missing_fk_index_entry(8)];

        let posted = reconcile_on(
            &mock_server,
            serde_json::json!([comment_of(10, &create_index_entry(3), Some(3))]),
            serde_json::json!([]),
            &inline,
        )
        .await
        .expect("one refused deletion must not fail the run");

        assert_eq!(
            write_routes(&mock_server).await,
            [
                "DELETE /repos/o/r/pulls/comments/10",
                "POST /repos/o/r/pulls/1/reviews",
                "POST /repos/o/r/issues/1/comments"
            ]
        );
        assert_eq!(
            posted,
            PostedComments {
                inline_posted: 1,
                failed_writes: 1,
                summary: SummaryChange::Created,
                ..PostedComments::default()
            }
        );
        assert!(!posted.is_complete());
        assert_eq!(
            posted.to_string(),
            "inline comments: 0 unchanged, 1 new, 0 updated, 0 removed, \
             1 edit(s) or deletion(s) refused; summary comment created"
        );
    }

    #[tokio::test]
    async fn a_refused_edit_and_a_refused_duplicate_deletion_are_counted_and_the_run_goes_on() {
        let mock_server = MockServer::start().await;
        mount_refusal(&mock_server, "PATCH", "/repos/o/r/pulls/comments/10", 422).await;
        mount_refusal(&mock_server, "DELETE", "/repos/o/r/issues/comments/43", 403).await;
        let before = inline_entry(grouped_finding(&[3, 8, 13]), "a.sql", 3);
        let inline = [inline_entry(grouped_finding(&[3, 9, 14]), "a.sql", 3)];
        let mut duplicate = summary_of(&inline);
        duplicate["id"] = 43.into();

        let posted = reconcile_on(
            &mock_server,
            serde_json::json!([comment_of(10, &before, Some(3))]),
            serde_json::json!([summary_of(&inline), duplicate]),
            &inline,
        )
        .await
        .expect("refused writes to existing comments must not fail the run");

        assert_eq!(posted.failed_writes, 2);
        assert_eq!(posted.summary, SummaryChange::Unchanged);
        assert_eq!(
            write_routes(&mock_server).await,
            [
                "PATCH /repos/o/r/pulls/comments/10",
                "DELETE /repos/o/r/issues/comments/43"
            ]
        );
    }

    #[tokio::test]
    async fn a_failed_review_is_counted_as_findings_not_posted() {
        let mock_server = MockServer::start().await;
        mount_refusal(&mock_server, "POST", "/repos/o/r/pulls/1/reviews", 422).await;
        let inline = [create_index_entry(3)];

        let posted = reconcile_on(
            &mock_server,
            serde_json::json!([]),
            serde_json::json!([]),
            &inline,
        )
        .await
        .expect("a failed review must not fail the run");

        assert_eq!((posted.inline_posted, posted.inline_unposted), (0, 1));
        assert!(!posted.is_complete());
        assert_eq!(
            posted.to_string(),
            "inline comments: 0 unchanged, 0 new, 0 updated, 0 removed, \
             1 not posted (listed in the summary comment); summary comment created"
        );
        assert_eq!(
            write_routes(&mock_server).await,
            [
                "POST /repos/o/r/pulls/1/reviews",
                "POST /repos/o/r/pulls/1/reviews",
                "POST /repos/o/r/issues/1/comments"
            ]
        );
    }

    #[tokio::test]
    async fn review_comments_of_others_that_quote_or_copy_the_marker_are_left_untouched() {
        let fixed = create_index_entry(3);
        let inline = [missing_fk_index_entry(8)];
        let quoted: String = inline_comment_body(&fixed)
            .lines()
            .map(|line| format!("> {line}\n"))
            .collect();
        let with_text_after = format!("{}\n\nI do not agree", inline_comment_body(&fixed));
        let of_another_scope = "**error** PGM001 test finding (PGM001)\n\n\
             <!-- pg-migration-lint:inline scope=backend key=PGM001-00ff -->";

        let (mock_server, posted) = reconcile_against(
            serde_json::json!([
                review_comment_json(10, "a.sql", Some(3), &quoted, None),
                review_comment_json(11, "a.sql", Some(3), &with_text_after, None),
                review_comment_json(13, "a.sql", Some(3), of_another_scope, None),
                comment_of(12, &inline[0], Some(8)),
            ]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        assert_eq!(write_routes(&mock_server).await, [] as [&str; 0]);
        assert_eq!(posted.inline_kept, 1);
    }

    #[tokio::test]
    async fn issue_comments_of_others_that_quote_the_summary_marker_are_left_untouched() {
        let before = [create_index_entry(3)];
        let inline = [create_index_entry(3), missing_fk_index_entry(8)];
        let own = summary_comment_body(
            &[],
            severity_counts_of(&before),
            &rule_ids_of(&before),
            None,
        );
        let quoted: String = own.lines().map(|line| format!("> {line}\n")).collect();
        let with_text_after = format!("{own}\nwhat does this table mean?");

        let (mock_server, _) = reconcile_against(
            serde_json::json!([
                comment_of(10, &inline[0], Some(3)),
                comment_of(12, &inline[1], Some(8)),
            ]),
            serde_json::json!([
                issue_comment_json(40, &quoted),
                summary_of(&before),
                issue_comment_json(43, &with_text_after),
            ]),
            &inline,
        )
        .await;

        assert_eq!(
            write_routes(&mock_server).await,
            ["PATCH /repos/o/r/issues/comments/42"]
        );
    }

    #[tokio::test]
    async fn a_clean_run_leaves_the_comments_of_others_that_quote_a_marker() {
        let fixed = create_index_entry(3);
        let own_summary = summary_comment_body(&[], SeverityCounts::default(), &[], None);
        let quoted_summary: String = own_summary
            .lines()
            .map(|line| format!("> {line}\n"))
            .collect();
        let quoted_inline = format!("> {}", inline_comment_body(&fixed));

        let (mock_server, _) = reconcile_against(
            serde_json::json!([review_comment_json(
                10,
                "a.sql",
                Some(3),
                &quoted_inline,
                None
            )]),
            serde_json::json!([issue_comment_json(40, &quoted_summary)]),
            &[],
        )
        .await;

        assert_eq!(write_routes(&mock_server).await, [] as [&str; 0]);
    }

    #[tokio::test]
    async fn a_reply_on_a_later_page_of_the_listing_keeps_a_fixed_findings_comment() {
        let mock_server = MockServer::start().await;
        let next_link = format!(
            "<{}/repos/o/r/pulls/1/comments/page2>; rel=\"next\"",
            mock_server.uri()
        );
        Mock::given(method("GET"))
            .and(path("/repos/o/r/pulls/1/comments"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!([comment_of(
                        10,
                        &create_index_entry(3),
                        Some(3)
                    )]))
                    .append_header("Link", next_link.as_str()),
            )
            .mount(&mock_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/o/r/pulls/1/comments/page2"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!([reply_to(10, 11, "will fix")])),
            )
            .mount(&mock_server)
            .await;
        let inline = [missing_fk_index_entry(8)];

        reconcile_on(
            &mock_server,
            serde_json::json!([]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await
        .expect("reconciling should succeed");

        assert_eq!(
            write_routes(&mock_server).await,
            [
                "PATCH /repos/o/r/pulls/comments/10",
                "POST /repos/o/r/pulls/1/reviews"
            ]
        );
    }

    #[tokio::test]
    async fn a_finding_whose_message_changed_only_in_a_line_number_has_its_comment_edited() {
        let before = concurrently_in_block_entry(7, 3);
        let inline = [concurrently_in_block_entry(9, 5)];

        let (mock_server, posted) = reconcile_against(
            serde_json::json!([comment_of(10, &before, Some(9)), reply_to(10, 11, "on it"),]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        let writes = writes(&mock_server).await;
        assert_eq!(
            write_routes(&mock_server).await,
            ["PATCH /repos/o/r/pulls/comments/10"]
        );
        assert_eq!(
            sent_body(&writes[0]),
            serde_json::json!({ "body": inline_comment_body(&inline[0]) })
        );
        assert_eq!(posted.inline_updated, 1);
    }

    #[tokio::test]
    async fn a_new_finding_above_one_with_the_same_message_leaves_its_comment_alone() {
        let inline = [create_index_entry(10), create_index_entry(21)];

        let (mock_server, posted) = reconcile_against(
            serde_json::json!([comment_of(10, &inline[1], Some(21))]),
            serde_json::json!([summary_of(&inline)]),
            &inline,
        )
        .await;

        let writes = writes(&mock_server).await;
        assert_eq!(
            write_routes(&mock_server).await,
            ["POST /repos/o/r/pulls/1/reviews"]
        );
        assert_eq!(sent_body(&writes[0])["comments"][0]["line"], 10);
        assert_eq!((posted.inline_kept, posted.inline_posted), (1, 1));
    }

    /// Mounts the two `GET` list endpoints [`post_comments`] always
    /// hits first, each returning `comments`.
    async fn mount_comment_listings(
        mock_server: &MockServer,
        review_comments: serde_json::Value,
        issue_comments: serde_json::Value,
    ) {
        Mock::given(method("GET"))
            .and(path("/repos/o/r/pulls/1/comments"))
            .respond_with(ResponseTemplate::new(200).set_body_json(review_comments))
            .mount(mock_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/repos/o/r/issues/1/comments"))
            .respond_with(ResponseTemplate::new(200).set_body_json(issue_comments))
            .mount(mock_server)
            .await;
    }

    #[tokio::test]
    async fn inline_review_failure_still_posts_the_summary_comment() {
        let mock_server = MockServer::start().await;
        mount_comment_listings(&mock_server, serde_json::json!([]), serde_json::json!([])).await;

        Mock::given(method("POST"))
            .and(path("/repos/o/r/pulls/1/reviews"))
            .respond_with(ResponseTemplate::new(422).set_body_json(serde_json::json!({
                "message": "Unprocessable Entity",
                "documentation_url": "https://docs.github.com/rest",
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/repos/o/r/issues/1/comments"))
            .respond_with(
                ResponseTemplate::new(201).set_body_json(issue_comment_json(99, "summary")),
            )
            .expect(1)
            .mount(&mock_server)
            .await;

        let client = test_clients(&mock_server.uri());
        let inline = vec![
            inline_entry(
                finding(RuleId::Pgm001, Severity::Critical, "a.sql", 3, 3),
                "a.sql",
                3,
            ),
            inline_entry(
                finding(RuleId::Pgm501, Severity::Major, "db/b.sql", 8, 9),
                "db/b.sql",
                8,
            ),
        ];

        post_comments(
            &client,
            pr_ref(),
            "deadbeef",
            &inline,
            &[],
            SeverityCounts::default(),
            &[],
        )
        .await
        .expect("a failed inline post must not fail the whole run");

        let requests = mock_server
            .received_requests()
            .await
            .expect("request recording should be enabled");
        let summary_request = requests
            .iter()
            .find(|r| r.method.as_str() == "POST" && r.url.path().ends_with("/issues/1/comments"))
            .expect("the summary comment must still have been posted");
        let sent_body: serde_json::Value = summary_request
            .body_json()
            .expect("request body should be JSON");
        let body = sent_body["body"].as_str().unwrap_or_default();
        assert!(
            body.contains("Inline review comments could not be posted"),
            "the summary must say the inline comments are missing: {body}"
        );
        assert!(
            body.contains(
                "- **error** `PGM001` a.sql:3-3 -- PGM001 test finding \
                 (inline comment could not be posted)\n"
            ),
            "the summary must list the first unposted inline finding: {body}"
        );
        assert!(
            body.contains(
                "- **warning** `PGM501` db/b.sql:8-9 -- PGM501 test finding \
                 (inline comment could not be posted)\n"
            ),
            "the summary must list the second unposted inline finding: {body}"
        );
    }

    #[tokio::test]
    async fn posted_inline_findings_are_not_repeated_in_the_summary_comment() {
        let mock_server = MockServer::start().await;
        mount_comment_listings(&mock_server, serde_json::json!([]), serde_json::json!([])).await;

        Mock::given(method("POST"))
            .and(path("/repos/o/r/pulls/1/reviews"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .expect(1)
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/repos/o/r/issues/1/comments"))
            .respond_with(
                ResponseTemplate::new(201).set_body_json(issue_comment_json(99, "summary")),
            )
            .expect(1)
            .mount(&mock_server)
            .await;

        let client = test_clients(&mock_server.uri());
        let inline = vec![inline_entry(
            finding(RuleId::Pgm001, Severity::Critical, "a.sql", 3, 3),
            "a.sql",
            3,
        )];
        let summary = vec![outside_diff(finding(
            RuleId::Pgm101,
            Severity::Minor,
            "b.sql",
            5,
            5,
        ))];

        post_comments(
            &client,
            pr_ref(),
            "deadbeef",
            &inline,
            &summary,
            SeverityCounts::default(),
            &[],
        )
        .await
        .expect("posting should succeed");

        let requests = mock_server
            .received_requests()
            .await
            .expect("request recording should be enabled");
        let summary_request = requests
            .iter()
            .find(|r| r.method.as_str() == "POST" && r.url.path().ends_with("/issues/1/comments"))
            .expect("the summary comment must have been posted");
        let sent_body: serde_json::Value = summary_request
            .body_json()
            .expect("request body should be JSON");
        let body = sent_body["body"].as_str().unwrap_or_default();
        assert_eq!(
            finding_lines(body),
            ["- **note** `PGM101` b.sql:5-5 -- PGM101 test finding \
              (outside this pull request's diff)"]
        );
        assert!(!body.contains("PGM001"), "body: {body}");
    }

    #[tokio::test]
    async fn clean_run_posts_no_summary_comment() {
        let mock_server = MockServer::start().await;
        mount_comment_listings(
            &mock_server,
            serde_json::json!([]),
            serde_json::json!([issue_comment_json(7, "an unrelated human comment")]),
        )
        .await;
        // Deliberately no POST/PATCH/DELETE mocks -- any write would
        // 404 and surface as an `Err` below.

        let client = test_clients(&mock_server.uri());

        post_comments(
            &client,
            pr_ref(),
            "deadbeef",
            &[],
            &[],
            SeverityCounts::default(),
            &[],
        )
        .await
        .expect("a clean run must not write anything");

        let requests = mock_server
            .received_requests()
            .await
            .expect("request recording should be enabled");
        assert!(
            requests.iter().all(|r| r.method.as_str() == "GET"),
            "a clean run must only read, never write"
        );
    }

    #[tokio::test]
    async fn clean_run_deletes_a_stale_summary_comment() {
        let mock_server = MockServer::start().await;
        mount_comment_listings(
            &mock_server,
            serde_json::json!([]),
            serde_json::json!([issue_comment_json(
                42,
                &format!("## pg-migration-lint\n\nold summary\n\n{SUMMARY_MARKER}")
            )]),
        )
        .await;

        Mock::given(method("DELETE"))
            .and(path("/repos/o/r/issues/comments/42"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&mock_server)
            .await;

        let client = test_clients(&mock_server.uri());

        post_comments(
            &client,
            pr_ref(),
            "deadbeef",
            &[],
            &[],
            SeverityCounts::default(),
            &[],
        )
        .await
        .expect("deleting the stale summary should succeed");
    }

    #[tokio::test]
    async fn a_403_from_comment_posting_is_classified_as_a_permission_error() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/pulls/1/comments"))
            .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
                "message": "Resource not accessible by integration",
                "documentation_url": "https://docs.github.com/rest",
            })))
            .mount(&mock_server)
            .await;

        let client = test_clients(&mock_server.uri());

        let error = post_comments(
            &client,
            pr_ref(),
            "deadbeef",
            &[],
            &[],
            SeverityCounts::default(),
            &[],
        )
        .await
        .expect_err("a 403 must surface as an error")
        .error;

        assert!(
            crate::github::is_permission_error(&error),
            "a 403 must be classified as a permission error: {error:#}"
        );
    }

    async fn error_of_a_comment_listing_answered_with(status: u16, message: &str) -> anyhow::Error {
        let mock_server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/repos/o/r/pulls/1/comments"))
            .respond_with(
                ResponseTemplate::new(status).set_body_json(serde_json::json!({
                    "message": message,
                    "documentation_url": "https://docs.github.com/rest",
                })),
            )
            .mount(&mock_server)
            .await;
        let client = test_clients(&mock_server.uri());

        post_comments(
            &client,
            pr_ref(),
            "deadbeef",
            &[],
            &[],
            SeverityCounts::default(),
            &[],
        )
        .await
        .expect_err("a refused listing must surface as an error")
        .error
    }

    #[rstest::rstest]
    #[case::a_429_that_names_a_rate_limit(429, "You have exceeded a secondary rate limit.")]
    #[case::a_429_that_names_none(429, "Too Many Requests")]
    #[case::a_429_with_an_empty_message(429, "")]
    #[case::a_403_that_names_a_secondary_rate_limit(
        403,
        "You have exceeded a secondary rate limit. Please wait a few minutes before you try again."
    )]
    #[case::a_403_that_names_the_primary_rate_limit(
        403,
        "API rate limit exceeded for installation ID 1."
    )]
    #[tokio::test]
    async fn is_classified_as_a_rate_limit_error(#[case] status: u16, #[case] message: &str) {
        let error = error_of_a_comment_listing_answered_with(status, message).await;

        assert!(crate::github::is_rate_limit_error(&error), "{error:#}");
    }

    #[rstest::rstest]
    #[case::a_403_that_names_no_rate_limit(403, "Resource not accessible by integration")]
    #[case::a_422_that_names_a_rate_limit(422, "You have exceeded a secondary rate limit.")]
    #[case::a_500_that_names_a_rate_limit(500, "You have exceeded a secondary rate limit.")]
    #[case::a_404(404, "Not Found")]
    #[tokio::test]
    async fn is_not_classified_as_a_rate_limit_error(#[case] status: u16, #[case] message: &str) {
        let error = error_of_a_comment_listing_answered_with(status, message).await;

        assert!(!crate::github::is_rate_limit_error(&error), "{error:#}");
    }

    #[tokio::test]
    async fn a_429_is_not_classified_as_a_permission_error() {
        let error = error_of_a_comment_listing_answered_with(429, "Too Many Requests").await;

        assert!(!crate::github::is_permission_error(&error), "{error:#}");
    }

    #[tokio::test]
    async fn a_422_is_not_classified_as_a_permission_error() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/pulls/1/comments"))
            .respond_with(ResponseTemplate::new(422).set_body_json(serde_json::json!({
                "message": "Unprocessable Entity",
                "documentation_url": "https://docs.github.com/rest",
            })))
            .mount(&mock_server)
            .await;

        let client = test_clients(&mock_server.uri());

        let error = post_comments(
            &client,
            pr_ref(),
            "deadbeef",
            &[],
            &[],
            SeverityCounts::default(),
            &[],
        )
        .await
        .expect_err("a 422 must surface as an error")
        .error;

        assert!(!crate::github::is_permission_error(&error));
    }

    #[tokio::test]
    async fn summary_comment_is_patched_when_a_marker_comment_already_exists() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/issues/1/comments"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                issue_comment_json(
                    42,
                    &format!("## pg-migration-lint\n\nold summary\n\n{SUMMARY_MARKER}")
                ),
            ])))
            .mount(&mock_server)
            .await;

        Mock::given(method("PATCH"))
            .and(path("/repos/o/r/issues/comments/42"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(issue_comment_json(42, "new summary")),
            )
            .expect(1)
            .mount(&mock_server)
            .await;
        // Deliberately no mock for POST .../issues/1/comments -- if the
        // code tried to create instead of update, it would 404.

        let client = test_clients(&mock_server.uri());
        upsert_summary_comment(&client, pr_ref(), "new summary")
            .await
            .expect("upsert should PATCH the existing comment");
    }

    #[tokio::test]
    async fn summary_comment_is_created_when_no_marker_comment_exists() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/issues/1/comments"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                issue_comment_json(7, "an unrelated human comment"),
            ])))
            .mount(&mock_server)
            .await;

        Mock::given(method("POST"))
            .and(path("/repos/o/r/issues/1/comments"))
            .respond_with(
                ResponseTemplate::new(201).set_body_json(issue_comment_json(99, "new summary")),
            )
            .expect(1)
            .mount(&mock_server)
            .await;
        // Deliberately no mock for PATCH .../issues/comments/* -- if the
        // code tried to update instead of create, it would 404.

        let client = test_clients(&mock_server.uri());
        upsert_summary_comment(&client, pr_ref(), "new summary")
            .await
            .expect("upsert should POST a fresh comment");
    }

    #[tokio::test]
    async fn find_summary_comments_walks_every_page() {
        let mock_server = MockServer::start().await;

        let next_link = format!(
            "<{}/repos/o/r/issues/1/comments/page2>; rel=\"next\"",
            mock_server.uri()
        );
        Mock::given(method("GET"))
            .and(path("/repos/o/r/issues/1/comments"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!([issue_comment_json(1, "no marker here")]))
                    .append_header("Link", next_link.as_str()),
            )
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/issues/1/comments/page2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                issue_comment_json(
                    2,
                    &format!("## pg-migration-lint\n\nsummary here\n\n{SUMMARY_MARKER}")
                ),
            ])))
            .mount(&mock_server)
            .await;

        let client = test_clients(&mock_server.uri());
        let found = find_summary_comments(client.resending(), pr_ref())
            .await
            .expect("lookup should succeed");

        assert_eq!(
            found,
            [SummaryComment {
                id: octocrab::models::CommentId(2),
                body: format!("## pg-migration-lint\n\nsummary here\n\n{SUMMARY_MARKER}"),
            }],
            "the marker comment on page 2 must be found, proving pagination is walked"
        );
    }

    /// Runs [`post_comments`] as a run with `scope` for `inline` against a
    /// pull request that already has `review_comments` and
    /// `issue_comments`.
    async fn reconcile_as(
        scope: &CommentScope,
        review_comments: &[serde_json::Value],
        issue_comments: &[serde_json::Value],
        inline: &[InlineEntry],
    ) -> (MockServer, PostedComments) {
        let mock_server = MockServer::start().await;
        mount_comment_listings(
            &mock_server,
            serde_json::json!(review_comments),
            serde_json::json!(issue_comments),
        )
        .await;
        mount_writes(&mock_server).await;

        let posted = post_comments(
            &test_clients(&mock_server.uri()),
            pr_ref_of(scope),
            "deadbeef",
            inline,
            &[],
            severity_counts_of(inline),
            &rule_ids_of(inline),
        )
        .await
        .expect("reconciling should succeed");
        (mock_server, posted)
    }

    fn comment_in(
        scope: &CommentScope,
        id: u64,
        entry: &InlineEntry,
        line: u64,
    ) -> serde_json::Value {
        review_comment_json(
            id,
            &entry.path,
            Some(line),
            &reconcile::inline_comment_body(entry, scope),
            None,
        )
    }

    fn summary_in(scope: &CommentScope, id: u64, inline: &[InlineEntry]) -> serde_json::Value {
        issue_comment_json(
            id,
            &super::super::summary_comment_body(
                &[],
                severity_counts_of(inline),
                &rule_ids_of(inline),
                None,
                scope,
            ),
        )
    }

    /// The review comments the review a run sent leaves on the pull
    /// request, with ids counting up from `first_id`.
    fn comments_of_review(review: &wiremock::Request, first_id: u64) -> Vec<serde_json::Value> {
        sent_body(review)["comments"]
            .as_array()
            .expect("comments array")
            .iter()
            .zip(first_id..)
            .map(|(comment, id)| {
                review_comment_json(
                    id,
                    comment["path"].as_str().expect("path"),
                    comment["line"].as_u64(),
                    comment["body"].as_str().expect("body"),
                    None,
                )
            })
            .collect()
    }

    fn comment_with_sent_body(id: u64, request: &wiremock::Request) -> serde_json::Value {
        issue_comment_json(id, sent_body(request)["body"].as_str().expect("body"))
    }

    #[tokio::test]
    async fn a_run_leaves_the_comments_and_the_summary_of_another_scope_untouched() {
        let (billing, orders) = (scope("services/billing"), scope("services/orders"));
        let billing_findings = [create_index_entry(3)];
        let orders_findings = [missing_fk_index_entry(8)];

        let (mock_server, posted) = reconcile_as(
            &billing,
            &[
                comment_in(&billing, 10, &billing_findings[0], 3),
                comment_in(&orders, 20, &orders_findings[0], 8),
            ],
            &[
                summary_in(&orders, 43, &orders_findings),
                summary_in(&billing, 42, &billing_findings),
            ],
            &billing_findings,
        )
        .await;

        assert_eq!(write_routes(&mock_server).await, [] as [&str; 0]);
        assert_eq!(
            posted,
            PostedComments {
                inline_kept: 1,
                summary: SummaryChange::Unchanged,
                ..PostedComments::default()
            }
        );
    }

    #[tokio::test]
    async fn a_fixed_finding_deletes_only_the_comment_of_its_own_scope() {
        let (billing, orders) = (scope("services/billing"), scope("services/orders"));
        let fixed_in_billing = create_index_entry(3);
        let billing_findings = [missing_fk_index_entry(8)];

        let (mock_server, posted) = reconcile_as(
            &billing,
            &[
                comment_in(&billing, 10, &fixed_in_billing, 3),
                comment_in(&orders, 20, &fixed_in_billing, 3),
                comment_in(&billing, 11, &billing_findings[0], 8),
            ],
            &[
                summary_in(&billing, 42, &billing_findings),
                summary_in(&orders, 43, std::slice::from_ref(&fixed_in_billing)),
            ],
            &billing_findings,
        )
        .await;

        assert_eq!(
            write_routes(&mock_server).await,
            ["DELETE /repos/o/r/pulls/comments/10"]
        );
        assert_eq!((posted.inline_kept, posted.inline_removed), (1, 1));
    }

    #[tokio::test]
    async fn a_clean_run_deletes_its_own_comments_and_summary_and_leaves_those_of_another_scope() {
        let (billing, orders) = (scope("services/billing"), scope("services/orders"));
        let fixed_in_billing = create_index_entry(3);
        let orders_findings = [missing_fk_index_entry(8)];

        let (mock_server, posted) = reconcile_as(
            &billing,
            &[
                comment_in(&orders, 20, &orders_findings[0], 8),
                comment_in(&billing, 10, &fixed_in_billing, 3),
            ],
            &[
                summary_in(&orders, 43, &orders_findings),
                summary_in(&billing, 42, std::slice::from_ref(&fixed_in_billing)),
            ],
            &[],
        )
        .await;

        assert_eq!(
            write_routes(&mock_server).await,
            [
                "DELETE /repos/o/r/pulls/comments/10",
                "DELETE /repos/o/r/issues/comments/42"
            ]
        );
        assert_eq!(posted.summary, SummaryChange::Deleted);
    }

    #[tokio::test]
    async fn a_clean_run_on_a_pull_request_with_only_another_scopes_comments_makes_no_write_call() {
        let (billing, orders) = (scope("services/billing"), scope("services/orders"));
        let orders_findings = [missing_fk_index_entry(8)];

        let (mock_server, posted) = reconcile_as(
            &billing,
            &[comment_in(&orders, 20, &orders_findings[0], 8)],
            &[summary_in(&orders, 43, &orders_findings)],
            &[],
        )
        .await;

        assert_eq!(write_routes(&mock_server).await, [] as [&str; 0]);
        assert!(posted.is_unchanged());
        assert_eq!(posted.summary, SummaryChange::Absent);
    }

    #[tokio::test]
    async fn a_finding_another_scope_already_commented_on_gets_this_scopes_own_comment_and_summary()
    {
        let (billing, orders) = (scope("services/billing"), scope("services/orders"));
        let shared = [create_index_entry(3)];

        let (mock_server, posted) = reconcile_as(
            &billing,
            &[comment_in(&orders, 20, &shared[0], 3)],
            &[summary_in(&orders, 43, &shared)],
            &shared,
        )
        .await;

        let writes = writes(&mock_server).await;
        assert_eq!(
            write_routes(&mock_server).await,
            [
                "POST /repos/o/r/pulls/1/reviews",
                "POST /repos/o/r/issues/1/comments"
            ]
        );
        assert_eq!(
            sent_body(&writes[0])["comments"][0]["body"],
            reconcile::inline_comment_body(&shared[0], &billing)
        );
        let summary = sent_body(&writes[1])["body"]
            .as_str()
            .expect("body")
            .to_string();
        assert!(summary.starts_with("## pg-migration-lint (`services/billing`)\n"));
        assert!(summary.ends_with("<!-- pg-migration-lint:summary scope=services/billing -->\n"));
        assert_eq!(
            (posted.inline_posted, posted.summary),
            (1, SummaryChange::Created)
        );
    }

    #[tokio::test]
    async fn the_first_scope_to_run_adopts_the_comments_of_an_earlier_release_and_the_second_posts_its_own()
     {
        let (billing, orders) = (scope("services/billing"), scope("services/orders"));
        let shared = [create_index_entry(3)];
        let of_earlier_release =
            review_comment_json(10, "a.sql", Some(3), &unkeyed_body_of(&shared[0]), None);
        let summary_of_earlier_release = issue_comment_json(
            42,
            &format!("## pg-migration-lint\n\nold summary\n\n{UNSCOPED_SUMMARY_MARKER}"),
        );

        let (billing_run, _) = reconcile_as(
            &billing,
            std::slice::from_ref(&of_earlier_release),
            std::slice::from_ref(&summary_of_earlier_release),
            &shared,
        )
        .await;

        let billing_writes = writes(&billing_run).await;
        assert_eq!(
            write_routes(&billing_run).await,
            [
                "PATCH /repos/o/r/pulls/comments/10",
                "PATCH /repos/o/r/issues/comments/42"
            ]
        );
        assert_eq!(
            sent_body(&billing_writes[0]),
            serde_json::json!({ "body": reconcile::inline_comment_body(&shared[0], &billing) })
        );
        let adopted_comment = comment_in(&billing, 10, &shared[0], 3);
        let adopted_summary = comment_with_sent_body(42, &billing_writes[1]);

        let (orders_run, _) = reconcile_as(
            &orders,
            std::slice::from_ref(&adopted_comment),
            std::slice::from_ref(&adopted_summary),
            &shared,
        )
        .await;

        let orders_writes = writes(&orders_run).await;
        assert_eq!(
            write_routes(&orders_run).await,
            [
                "POST /repos/o/r/pulls/1/reviews",
                "POST /repos/o/r/issues/1/comments"
            ]
        );
        let mut review_comments = comments_of_review(&orders_writes[0], 100);
        review_comments.push(adopted_comment);
        let summaries = [
            adopted_summary,
            comment_with_sent_body(43, &orders_writes[1]),
        ];

        for later_run_of in [&billing, &orders] {
            let (later_run, posted) =
                reconcile_as(later_run_of, &review_comments, &summaries, &shared).await;

            assert_eq!(write_routes(&later_run).await, [] as [&str; 0]);
            assert!(posted.is_unchanged());
        }
    }

    #[tokio::test]
    async fn a_second_run_of_each_of_two_scopes_makes_no_write_call() {
        let (billing, orders) = (scope("services/billing"), CommentScope::root());
        let billing_findings = [create_index_entry(3), missing_fk_index_entry(8)];
        let orders_findings = [
            create_index_entry(3),
            inline_entry(grouped_finding(&[20, 22, 24]), "a.sql", 20),
        ];

        let (billing_run, _) = reconcile_as(&billing, &[], &[], &billing_findings).await;
        let billing_writes = writes(&billing_run).await;
        let mut review_comments = comments_of_review(&billing_writes[0], 100);
        let mut summaries = vec![comment_with_sent_body(42, &billing_writes[1])];

        let (orders_run, orders_posted) =
            reconcile_as(&orders, &review_comments, &summaries, &orders_findings).await;
        let orders_writes = writes(&orders_run).await;
        assert_eq!(
            write_routes(&orders_run).await,
            [
                "POST /repos/o/r/pulls/1/reviews",
                "POST /repos/o/r/issues/1/comments"
            ]
        );
        assert_eq!(orders_posted.inline_posted, 2);
        review_comments.extend(comments_of_review(&orders_writes[0], 200));
        summaries.push(comment_with_sent_body(43, &orders_writes[1]));

        for (later_run_of, findings) in [(&billing, &billing_findings), (&orders, &orders_findings)]
        {
            let (later_run, posted) =
                reconcile_as(later_run_of, &review_comments, &summaries, findings).await;

            assert_eq!(write_routes(&later_run).await, [] as [&str; 0]);
            assert!(posted.is_unchanged());
            assert_eq!(posted.inline_kept, 2);
        }
    }

    #[tokio::test]
    async fn of_a_scoped_summary_and_one_of_an_earlier_release_the_scoped_one_is_kept() {
        let billing = scope("services/billing");
        let inline = [create_index_entry(3)];
        let summary_of_earlier_release = issue_comment_json(
            41,
            &format!("## pg-migration-lint\n\nold summary\n\n{UNSCOPED_SUMMARY_MARKER}"),
        );

        let (mock_server, _) = reconcile_as(
            &billing,
            &[comment_in(&billing, 10, &inline[0], 3)],
            &[
                summary_of_earlier_release,
                summary_in(&billing, 42, &inline),
            ],
            &inline,
        )
        .await;

        assert_eq!(
            write_routes(&mock_server).await,
            ["DELETE /repos/o/r/issues/comments/41"]
        );
    }
}

mod scope_tests {
    use super::*;
    use crate::github::comments::scope::RunScope;
    use crate::github::filter::PathNormalizer;

    fn checkout_with(directories: &[&str]) -> tempfile::TempDir {
        let checkout = tempfile::tempdir().expect("a temporary directory");
        for directory in directories {
            std::fs::create_dir_all(checkout.path().join(directory)).expect("a directory");
        }
        checkout
    }

    fn scope_of_run_in(
        working_directory: &str,
        config: Option<&str>,
        explicit: Option<&str>,
    ) -> String {
        let checkout = checkout_with(&["services/billing/ci", "ci"]);
        let paths = PathNormalizer::new(checkout.path(), &checkout.path().join(working_directory));
        CommentScope::of_run(explicit, config.map(Path::new), &paths)
            .expect("a scope within the limit")
            .scope
            .name()
            .to_string()
    }

    fn derived_scope(paths: &PathNormalizer, config: Option<&Path>) -> RunScope {
        CommentScope::of_run(None, config, paths).expect("a derived scope is never refused")
    }

    #[rstest::rstest]
    #[case::cut_inside_an_escape(" ", "%")]
    #[case::cut_after_a_hyphen("-", "-")]
    fn a_derived_scope_over_the_token_limit_is_recognised_in_its_own_markers_wherever_the_cut_falls(
        #[case] character_at_the_cut: &str,
        #[case] last_kept_byte: &str,
    ) {
        let directory = format!(
            "{}/{}{character_at_the_cut}{}",
            "a".repeat(100),
            "b".repeat(81),
            "c".repeat(30)
        );
        let checkout = checkout_with(&[&directory]);
        let paths = PathNormalizer::new(checkout.path(), &checkout.path().join(&directory));

        let scope = derived_scope(&paths, None).scope;

        let token = scope.token().to_string();
        assert_eq!(token.len(), MAX_TOKEN_BYTES);
        assert!(token[..183].ends_with(last_kept_byte), "{token}");
        let inline = reconcile::inline_comment_body(&create_index_entry(3), &scope);
        assert_eq!(
            InlineMarker::parse(&inline).and_then(|marker| marker.scope),
            Some(token.clone())
        );
        let summary =
            super::super::summary_comment_body(&[], SeverityCounts::default(), &[], None, &scope);
        assert_eq!(
            summary_comment_scope(&summary),
            Some(SummaryScope::Scoped(token))
        );
    }

    #[cfg(unix)]
    #[test]
    fn two_services_whose_config_files_are_symlinks_to_one_shared_file_have_two_scopes() {
        let checkout = checkout_with(&["services/a", "services/b", "shared"]);
        std::fs::write(checkout.path().join("shared/lint.toml"), "").expect("a config file");
        let scope_of_service = |service: &str| {
            let directory = checkout.path().join("services").join(service);
            std::os::unix::fs::symlink("../../shared/lint.toml", directory.join("lint.toml"))
                .expect("a symlink");
            let paths = PathNormalizer::new(checkout.path(), &directory);
            derived_scope(&paths, Some(Path::new("lint.toml")))
                .scope
                .name()
                .to_string()
        };

        assert_eq!(scope_of_service("a"), "services/a/lint.toml");
        assert_eq!(scope_of_service("b"), "services/b/lint.toml");
    }

    #[cfg(unix)]
    #[test]
    fn an_absolute_config_path_through_a_symlink_to_the_repository_is_named_relative_to_its_root() {
        let checkout = checkout_with(&["repository/ci"]);
        let linked_root = checkout.path().join("linked");
        std::os::unix::fs::symlink(checkout.path().join("repository"), &linked_root)
            .expect("a symlink");
        let paths = PathNormalizer::new(&linked_root, &linked_root);

        let run_scope = derived_scope(&paths, Some(&linked_root.join("ci/lint.toml")));

        assert_eq!(run_scope.scope.name(), "ci/lint.toml");
        assert_eq!(run_scope.warning, None);
    }

    #[test]
    fn a_config_file_outside_the_repository_gives_an_absolute_scope_and_a_warning_naming_the_fix() {
        let checkout = checkout_with(&["repository", "runner-temp"]);
        let paths = PathNormalizer::new(
            &checkout.path().join("repository"),
            &checkout.path().join("repository"),
        );
        let config = checkout.path().join("runner-temp/lint.toml");

        let run_scope = derived_scope(&paths, Some(&config));

        let name = crate::github::github_path(&config);
        assert_eq!(run_scope.scope.name(), name);
        assert_eq!(
            run_scope.warning,
            Some(format!(
                "Warning: the comment scope '{name}' is an absolute path, because this run lints \
                 from outside the repository root. A runner with another checkout or temporary \
                 directory gets another scope and does not find this run's comments. Set \
                 --comment-scope (the action's comment-scope input) to a name of your own."
            ))
        );
    }

    #[test]
    fn a_scope_inside_the_repository_and_an_explicit_absolute_one_get_no_warning() {
        let checkout = checkout_with(&["services/billing"]);
        let paths = PathNormalizer::new(checkout.path(), &checkout.path().join("services/billing"));

        assert_eq!(derived_scope(&paths, None).warning, None);
        assert_eq!(
            CommentScope::of_run(Some("/opt/lint"), None, &paths)
                .expect("a short scope")
                .warning,
            None
        );
    }

    #[test]
    fn an_explicit_scope_at_the_token_limit_is_accepted_and_one_byte_over_is_an_error_naming_the_limit()
     {
        let checkout = checkout_with(&[]);
        let paths = PathNormalizer::new(checkout.path(), checkout.path());
        let at_the_limit = "a".repeat(MAX_TOKEN_BYTES);
        let over_the_limit = format!("{} ", "a".repeat(MAX_TOKEN_BYTES - 3)) + "b";

        let accepted =
            CommentScope::of_run(Some(&at_the_limit), None, &paths).expect("a scope at the limit");
        let refused = CommentScope::of_run(Some(&over_the_limit), None, &paths)
            .expect_err("a scope over the limit");

        assert_eq!(accepted.scope.token(), at_the_limit);
        assert_eq!(
            refused.to_string(),
            "--comment-scope is too long: it takes 201 bytes in a comment's marker and the limit \
             is 200. A letter, a digit and each of `.`, `_`, `/` and `-` takes one byte, any \
             other byte of the scope takes three"
        );
    }

    #[test]
    fn a_derived_scope_over_the_token_limit_keeps_a_readable_start_and_ends_in_a_hash() {
        let deep = |last: &str| format!("{}/{last}", ["directory"; 25].join("/"));
        let checkout = checkout_with(&[&deep("billing"), &deep("orders")]);
        let scope_in = |directory: &str| {
            let paths = PathNormalizer::new(checkout.path(), &checkout.path().join(directory));
            derived_scope(&paths, None).scope
        };

        let (billing, orders) = (scope_in(&deep("billing")), scope_in(&deep("orders")));

        assert_eq!(billing.name(), deep("billing"));
        assert_eq!(billing.token().len(), MAX_TOKEN_BYTES);
        assert!(billing.token().starts_with("directory/directory/"));
        assert_ne!(billing.token(), orders.token());
        assert_eq!(billing, scope_in(&deep("billing")));
        let body = reconcile::inline_comment_body(&create_index_entry(3), &billing);
        assert_eq!(
            InlineMarker::parse(&body).and_then(|marker| marker.scope),
            Some(billing.token().to_string())
        );
    }

    #[rstest::rstest]
    #[case::repository_root(".", ".")]
    #[case::service_directory("services/billing", "services/billing")]
    fn the_scope_of_a_run_without_a_config_flag_is_its_working_directory_in_the_repository(
        #[case] working_directory: &str,
        #[case] scope: &str,
    ) {
        assert_eq!(scope_of_run_in(working_directory, None, None), scope);
    }

    #[rstest::rstest]
    #[case::at_the_root(".", "ci/lint.toml", "ci/lint.toml")]
    #[case::written_with_a_leading_dot(".", "./ci/lint.toml", "ci/lint.toml")]
    #[case::in_a_service_directory(
        "services/billing",
        "ci/lint.toml",
        "services/billing/ci/lint.toml"
    )]
    #[case::above_the_working_directory("services/billing", "../../ci/lint.toml", "ci/lint.toml")]
    #[case::another_name_in_the_working_directory(".", "strict.toml", "strict.toml")]
    fn the_scope_of_a_run_with_a_config_flag_is_the_config_file_in_the_repository(
        #[case] working_directory: &str,
        #[case] config: &str,
        #[case] scope: &str,
    ) {
        assert_eq!(
            scope_of_run_in(working_directory, Some(config), None),
            scope
        );
    }

    #[rstest::rstest]
    #[case::at_the_root(".", "pg-migration-lint.toml", ".")]
    #[case::written_with_a_leading_dot(
        "services/billing",
        "./pg-migration-lint.toml",
        "services/billing"
    )]
    fn a_config_flag_that_names_the_default_config_file_does_not_change_the_scope(
        #[case] working_directory: &str,
        #[case] config: &str,
        #[case] scope: &str,
    ) {
        assert_eq!(
            scope_of_run_in(working_directory, Some(config), None),
            scope
        );
    }

    #[test]
    fn the_default_config_file_name_in_another_directory_is_a_scope_of_its_own() {
        assert_eq!(
            scope_of_run_in(".", Some("ci/pg-migration-lint.toml"), None),
            "ci/pg-migration-lint.toml"
        );
    }

    #[test]
    fn an_explicit_scope_wins_over_the_working_directory_and_the_config_file() {
        assert_eq!(
            scope_of_run_in(
                "services/billing",
                Some("ci/lint.toml"),
                Some(" postgres 16 ")
            ),
            "postgres 16"
        );
    }

    #[rstest::rstest]
    #[case::empty("")]
    #[case::whitespace(" \n ")]
    fn a_blank_explicit_scope_is_the_same_as_none(#[case] explicit: &str) {
        assert_eq!(
            scope_of_run_in("services/billing", None, Some(explicit)),
            "services/billing"
        );
    }

    #[test]
    fn a_working_directory_outside_the_repository_is_named_by_its_absolute_path() {
        let checkout = checkout_with(&["repository", "elsewhere"]);
        let elsewhere = checkout.path().join("elsewhere");
        let paths = PathNormalizer::new(&checkout.path().join("repository"), &elsewhere);

        let scope = derived_scope(&paths, None).scope;

        let canonical = std::fs::canonicalize(&elsewhere).expect("an existing directory");
        assert_eq!(scope.name(), crate::github::github_path(&canonical));
    }

    #[test]
    fn the_scope_named_dot_is_the_root_scope() {
        assert_eq!(scope("."), CommentScope::root());
    }

    const AWKWARD_SCOPE_NAMES: [&str; 14] = [
        "a-->b",
        "-->",
        "x -- y",
        "---",
        "trailing-",
        "naïve/ö",
        "a`b",
        "<!-- pg-migration-lint:inline -->",
        "billing key=PGM001-0000000000000000",
        "a b",
        "a%20b",
        "%41",
        "A",
        "services/order-api_v2.1",
    ];

    #[test]
    fn an_inline_marker_with_an_awkward_scope_is_read_back_as_that_scope() {
        let entry = create_index_entry(3);

        for name in AWKWARD_SCOPE_NAMES {
            let scope = scope(name);
            let body = reconcile::inline_comment_body(&entry, &scope);

            assert_eq!(
                InlineMarker::parse(&body),
                Some(InlineMarker {
                    scope: Some(scope.token().to_string()),
                    key: Some(finding_key(&entry)),
                }),
                "{name}"
            );
        }
    }

    #[test]
    fn a_summary_marker_with_an_awkward_scope_is_read_back_as_that_scope() {
        for name in AWKWARD_SCOPE_NAMES {
            let scope = scope(name);
            let body = super::super::summary_comment_body(
                &[],
                SeverityCounts::default(),
                &[],
                None,
                &scope,
            );

            assert_eq!(
                summary_comment_scope(&body),
                Some(SummaryScope::Scoped(scope.token().to_string())),
                "{name}"
            );
        }
    }

    #[test]
    fn a_marker_holds_no_double_hyphen_but_the_ones_that_open_and_close_it() {
        let entry = create_index_entry(3);

        for name in AWKWARD_SCOPE_NAMES {
            let body = reconcile::inline_comment_body(&entry, &scope(name));
            let marker = &body[body.rfind("<!--").expect("a marker")..];
            let inside = marker
                .strip_prefix("<!--")
                .and_then(|rest| rest.strip_suffix("-->"))
                .expect("a whole HTML comment");

            assert!(!inside.contains("--") && !inside.contains('>'), "{marker}");
        }
    }

    #[test]
    fn different_scope_names_have_different_marker_tokens() {
        let tokens: std::collections::HashSet<String> = AWKWARD_SCOPE_NAMES
            .iter()
            .map(|name| scope(name).token().to_string())
            .collect();

        assert_eq!(tokens.len(), AWKWARD_SCOPE_NAMES.len());
    }

    #[test]
    fn a_scope_of_path_characters_is_its_own_marker_token() {
        assert_eq!(
            scope("services/order-api_v2.1").token(),
            "services/order-api_v2.1"
        );
        assert_eq!(scope("a-->b c").token(), "a-%2D%3Eb%20c");
    }

    #[test]
    fn the_summary_title_names_every_scope_but_the_root_one() {
        let title_of = |scope: &CommentScope| {
            let body = super::super::summary_comment_body(
                &[],
                SeverityCounts::default(),
                &[],
                None,
                scope,
            );
            body.lines().next().expect("a title line").to_string()
        };

        assert_eq!(title_of(&CommentScope::root()), "## pg-migration-lint");
        assert_eq!(
            title_of(&scope("services/billing")),
            "## pg-migration-lint (`services/billing`)"
        );
        assert_eq!(title_of(&scope("a`b\nc")), "## pg-migration-lint (`a'b c`)");
    }

    fn comment_in(
        scope: &CommentScope,
        id: u64,
        entry: &InlineEntry,
        line: u64,
    ) -> ExistingComment {
        let body = reconcile::inline_comment_body(entry, scope);
        ExistingComment {
            marker: InlineMarker::parse(&body).expect("the tool's own body"),
            body,
            ..existing_comment(id, entry, line)
        }
    }

    fn planned_as(
        scope: &CommentScope,
        existing: &[ExistingComment],
        inline: &[InlineEntry],
    ) -> Planned {
        Planned::of(&reconcile::plan_inline_comments(existing, inline, scope))
    }

    #[test]
    fn a_comment_of_another_scope_for_the_same_finding_is_not_taken_and_not_deleted() {
        let (billing, orders) = (scope("services/billing"), scope("services/orders"));
        let inline = [create_index_entry(3)];
        let existing = [comment_in(&orders, 20, &inline[0], 3)];

        assert_eq!(
            planned_as(&billing, &existing, &inline),
            Planned {
                posted_on: vec![3],
                ..Planned::default()
            }
        );
    }

    #[test]
    fn a_run_without_findings_plans_nothing_for_the_comments_of_another_scope() {
        let (billing, orders) = (scope("services/billing"), scope("services/orders"));
        let fixed = create_index_entry(3);
        let existing = [
            comment_in(&orders, 20, &fixed, 3),
            with_replies(comment_in(&orders, 21, &fixed, 9)),
            outdated(comment_in(&orders, 22, &fixed, 3)),
            comment_in(&billing, 10, &fixed, 3),
        ];

        assert_eq!(
            planned_as(&billing, &existing, &[]),
            Planned {
                deleted: vec![10],
                ..Planned::default()
            }
        );
    }

    #[test]
    fn the_root_scope_and_a_named_scope_keep_their_comments_apart() {
        let (root, billing) = (CommentScope::root(), scope("services/billing"));
        let inline = [create_index_entry(3)];
        let existing = [
            comment_in(&billing, 20, &inline[0], 3),
            comment_in(&root, 10, &inline[0], 3),
        ];

        for scope in [&root, &billing] {
            assert_eq!(
                planned_as(scope, &existing, &inline),
                Planned {
                    kept: 1,
                    ..Planned::default()
                }
            );
        }
    }

    #[test]
    fn a_keyed_comment_without_a_scope_is_given_the_runs_scope_in_place() {
        let billing = scope("services/billing");
        let inline = [create_index_entry(3)];
        let unscoped_body = format!(
            "**error** PGM001 test finding (PGM001)\n\n<!-- pg-migration-lint:inline key={} -->",
            finding_key(&inline[0])
        );
        let existing = [ExistingComment {
            marker: InlineMarker::parse(&unscoped_body).expect("the tool's own body"),
            body: unscoped_body,
            ..existing_comment(10, &inline[0], 3)
        }];

        let plan = reconcile::plan_inline_comments(&existing, &inline, &billing);

        assert_eq!(
            Planned::of(&plan),
            Planned {
                updated: vec![10],
                ..Planned::default()
            }
        );
        assert_eq!(
            plan.update[0].body,
            reconcile::inline_comment_body(&inline[0], &billing)
        );
    }

    #[test]
    fn of_a_comment_with_the_runs_scope_and_one_without_a_scope_the_scoped_one_is_kept() {
        let billing = scope("services/billing");
        let inline = [concurrently_in_block_entry(3, 1)];
        let earlier_message = concurrently_in_block_entry(3, 2);
        let unscoped_body = unkeyed_body_of(&earlier_message).replace(
            UNKEYED_INLINE_MARKER,
            &format!(
                "<!-- pg-migration-lint:inline key={} -->",
                finding_key(&inline[0])
            ),
        );
        let existing = [
            with_replies(ExistingComment {
                marker: InlineMarker::parse(&unscoped_body).expect("the tool's own body"),
                body: unscoped_body,
                ..existing_comment(10, &inline[0], 3)
            }),
            comment_in(&billing, 11, &earlier_message, 3),
        ];

        assert_eq!(
            planned_as(&billing, &existing, &inline),
            Planned {
                updated: vec![11],
                marked_resolved: vec![10],
                ..Planned::default()
            }
        );
    }

    #[test]
    fn a_comment_of_an_earlier_release_without_a_finding_is_deleted_by_the_scope_that_sees_it() {
        let billing = scope("services/billing");
        let fixed = create_index_entry(3);
        let existing = [unkeyed(
            existing_comment(10, &fixed, 3),
            unkeyed_body_of(&fixed),
        )];

        assert_eq!(
            planned_as(&billing, &existing, &[]),
            Planned {
                deleted: vec![10],
                ..Planned::default()
            }
        );
    }
}

mod names_from_migrations {
    use super::*;

    const COLUMN_NAMED_AS_MARKDOWN: &str = "<img src=x> @octocat `a` [b](c) *d*\n# e";

    #[test]
    fn inline_comment_renders_a_name_that_is_markdown_as_the_text_it_is() {
        let body = inline_comment_body(&char_column_entry(COLUMN_NAMED_AS_MARKDOWN));

        assert!(
            body.starts_with(
                "**note** Column '\\<img src=x> @&#8203;octocat \\`a\\` [b\\](c) \\*d\\*\\\\n# e' \
                 uses char(10) (PGM103)\n\n<!-- pg-migration-lint:inline "
            ),
            "{body}"
        );
    }

    #[test]
    fn inline_comment_renders_the_code_of_a_message_as_code_spans_and_its_names_as_text() {
        let body = inline_comment_body(&drop_cascade_entry("`CASCADE` *x*"));

        assert!(
            body.starts_with(
                "**error** `DROP TABLE` '\\`CASCADE\\` \\*x\\*' `CASCADE` removes it. (PGM201)\n\n\
                 <!-- pg-migration-lint:inline "
            ),
            "{body}"
        );
    }

    #[test]
    fn summary_comment_renders_the_code_of_a_message_as_code_spans() {
        let body = summary_comment_body(
            &[outside_diff(drop_cascade_entry("orders").finding)],
            SeverityCounts::default(),
            &[],
            None,
        );

        assert_eq!(
            finding_lines(&body),
            [
                "- **error** `PGM201` a.sql:1-1 -- `DROP TABLE` 'orders' `CASCADE` removes it. \
                 (outside this pull request's diff)"
            ]
        );
    }

    #[test]
    fn finding_key_of_a_message_with_code_is_the_key_of_its_text() {
        let with_code = drop_cascade_entry("orders");
        let mut as_text = drop_cascade_entry("orders");
        as_text.finding.message = finding_message!("DROP TABLE 'orders' CASCADE removes it.");

        assert_eq!(finding_key(&with_code), finding_key(&as_text));
    }

    #[test]
    fn a_comment_of_a_release_without_keys_is_adopted_by_a_finding_whose_message_has_code() {
        let inline = [drop_cascade_entry("orders")];
        let existing = [unkeyed(
            existing_comment(10, &inline[0], 1),
            format!(
                "**error** DROP TABLE 'orders' CASCADE removes it. (PGM201)\n\n\
                 {UNKEYED_INLINE_MARKER}"
            ),
        )];

        let plan = plan_inline_comments(&existing, &inline);

        assert_eq!(
            plan.update
                .iter()
                .map(|update| update.id)
                .collect::<Vec<_>>(),
            comment_ids(&[10])
        );
        assert!(plan.post.is_empty() && plan.delete.is_empty());
    }

    #[test]
    fn inline_comment_of_a_name_that_is_markdown_is_still_found_as_the_comment_of_its_finding() {
        let entry = char_column_entry(COLUMN_NAMED_AS_MARKDOWN);
        let body = inline_comment_body(&entry);

        assert_eq!(
            InlineMarker::parse(&body).and_then(|marker| marker.key),
            Some(finding_key(&entry))
        );
    }

    #[test]
    fn finding_key_is_of_the_message_as_the_rule_gave_it() {
        let named_as_markdown = char_column_entry("*d*");
        let named_as_its_rendering = char_column_entry("\\*d\\*");

        assert_ne!(
            finding_key(&named_as_markdown),
            finding_key(&named_as_its_rendering)
        );
    }

    #[test]
    fn summary_comment_renders_a_file_name_and_a_message_that_are_markdown_as_text() {
        let mut finding = finding(RuleId::Pgm103, Severity::Minor, "db/_a_ <b>.sql", 1, 1);
        finding.message = finding_message!(
            "Column '{column}' uses char(10)",
            column = COLUMN_NAMED_AS_MARKDOWN
        );

        let body = summary_comment_body(
            &[outside_diff(finding)],
            SeverityCounts::default(),
            &[],
            None,
        );

        assert_eq!(
            finding_lines(&body),
            [
                "- **note** `PGM103` db/\\_a\\_ \\<b>.sql:1-1 -- Column '\\<img src=x> \
              @&#8203;octocat \\`a\\` [b\\](c) \\*d\\*\\\\n# e' uses char(10) \
              (outside this pull request's diff)"
            ]
        );
    }

    #[test]
    fn summary_comment_quotes_an_inline_review_error_that_holds_backticks_in_one_code_span() {
        let unposted = [create_index_entry(3)];

        let body = summary_comment_body(
            &[],
            SeverityCounts::default(),
            &[],
            Some(InlineFailure {
                error: "path `a.sql` <b>@octocat</b>\nis not in the diff",
                unposted: &unposted.iter().collect::<Vec<_>>(),
            }),
        );

        assert!(
            body.contains(
                "missing from the files view: ``path `a.sql` <b>@octocat</b> is not in the \
                 diff``\n"
            ),
            "{body}"
        );
    }
}
