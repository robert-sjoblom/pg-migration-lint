use super::*;
use pg_migration_lint::Severity;
use pg_migration_lint::parser::SourceSpan;
use std::path::Path;

fn finding(rule_id: RuleId, severity: Severity, file: &str, start: usize, end: usize) -> Finding {
    Finding::new(
        rule_id,
        severity,
        format!("{rule_id} test finding"),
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

fn outside_diff(finding: Finding) -> SummaryEntry {
    SummaryEntry {
        finding,
        reason: SummaryReason::OutsideDiff,
    }
}

fn finding_with_message_of_len(severity: Severity, file: &str, message_len: usize) -> Finding {
    let mut padded = finding(RuleId::Pgm501, severity, file, 1, 1);
    padded.message = "x".repeat(message_len);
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

mod pure_body_tests {
    use super::*;

    #[test]
    fn inline_comment_body_is_terse_and_carries_the_marker() {
        let f = finding(RuleId::Pgm001, Severity::Critical, "a.sql", 3, 3);
        let body = inline_comment_body(&f);

        assert!(
            body.contains("error"),
            "must carry a SARIF-level severity badge"
        );
        assert!(
            !body.contains("CRITICAL"),
            "must not use SonarQube's severity vocabulary"
        );
        assert!(
            body.contains("PGM001 test finding"),
            "must carry the message"
        );
        assert!(body.contains("PGM001"), "must carry the rule id");
        assert!(
            body.ends_with(INLINE_MARKER),
            "must end with the inline marker so a later run can find it"
        );
        assert!(
            !body.contains("<details>"),
            "inline bodies are terse -- no rich --explain text"
        );
    }

    #[test]
    fn inline_comment_body_of_a_group_lists_the_other_lines() {
        let body = inline_comment_body(&grouped_finding(&[3, 8, 13]));

        assert!(body.starts_with("**note** PGM401 test finding (PGM401)\n\n"));
        assert!(body.contains("Also at lines 8, 13."));
        assert!(body.ends_with(INLINE_MARKER));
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
        let body = inline_comment_body(&inline[0].finding);

        assert!(body.contains("Also at lines 2, 14."), "body: {body}");
    }

    #[test]
    fn inline_comment_body_of_an_ungrouped_finding_names_no_other_lines() {
        let f = finding(RuleId::Pgm401, Severity::Minor, "a.sql", 3, 3);

        assert!(!inline_comment_body(&f).contains("Also at"));
    }

    #[test]
    fn summary_body_entry_of_a_group_lists_the_other_lines() {
        let summary = vec![SummaryEntry {
            finding: grouped_finding(&[3, 8, 13]),
            reason: SummaryReason::OutsideDiff,
        }];

        let body = summary_comment_body(&summary, SeverityCounts::default(), &[], None);

        assert!(body.contains(
            "- **note** `PGM401` a.sql:3-3 -- PGM401 test finding Also at lines 8, 13. \
             (outside this pull request's diff)"
        ));
    }

    #[test]
    fn summary_body_per_entry_badges_use_sarif_vocabulary_not_sonarqube() {
        let summary = vec![
            SummaryEntry {
                finding: finding(RuleId::Pgm001, Severity::Blocker, "a.sql", 1, 1),
                reason: SummaryReason::OutsideDiff,
            },
            SummaryEntry {
                finding: finding(RuleId::Pgm501, Severity::Major, "b.sql", 2, 2),
                reason: SummaryReason::OutsideDiff,
            },
            SummaryEntry {
                finding: finding(RuleId::Pgm101, Severity::Info, "c.sql", 3, 3),
                reason: SummaryReason::OutsideDiff,
            },
        ];

        let body = summary_comment_body(&summary, SeverityCounts::default(), &[], None);

        assert!(body.contains("**error**"), "Blocker maps to SARIF error");
        assert!(body.contains("**warning**"), "Major maps to SARIF warning");
        assert!(body.contains("**note**"), "Info maps to SARIF note");
        assert!(
            !body.contains("BLOCKER") && !body.contains("MAJOR") && !body.contains("INFO"),
            "must not leak SonarQube's severity vocabulary into the PR comment"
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
    fn summary_body_lists_every_entry_with_its_reason() {
        let summary = vec![
            SummaryEntry {
                finding: finding(RuleId::Pgm101, Severity::Minor, "a.sql", 5, 5),
                reason: SummaryReason::OutsideDiff,
            },
            SummaryEntry {
                finding: finding(RuleId::Pgm201, Severity::Blocker, "b.sql", 9, 9),
                reason: SummaryReason::PatchTooLarge,
            },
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
            SummaryEntry {
                finding: finding(RuleId::Pgm501, Severity::Major, "a.sql", 1, 1),
                reason: SummaryReason::OutsideDiff,
            },
            SummaryEntry {
                finding: finding(RuleId::Pgm501, Severity::Major, "b.sql", 2, 2),
                reason: SummaryReason::OutsideDiff,
            },
            SummaryEntry {
                finding: finding(RuleId::Pgm501, Severity::Major, "c.sql", 3, 3),
                reason: SummaryReason::OutsideDiff,
            },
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
                unposted: &unposted,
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
                unposted: &unposted,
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
                unposted: &unposted,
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

mod http_tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn test_client(base_uri: &str) -> Octocrab {
        Octocrab::builder()
            .base_uri(base_uri)
            .expect("mock server URI should be a valid base_uri")
            .build()
            .expect("failed to build a test Octocrab client")
    }

    fn pr_ref() -> PullRequestRef<'static> {
        PullRequestRef {
            owner: "o",
            repo: "r",
            number: 1,
        }
    }

    fn review_comment_json(id: u64, body: &str) -> serde_json::Value {
        serde_json::json!({
            "url": "https://example.com/c",
            "pull_request_review_id": null,
            "id": id,
            "node_id": "n",
            "diff_hunk": "",
            "path": "a.sql",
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
        })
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

    #[tokio::test]
    async fn stale_marker_comments_are_deleted_before_the_new_review_is_posted() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/pulls/1/comments"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                review_comment_json(10, &format!("old finding\n\n{INLINE_MARKER}")),
                review_comment_json(11, "just a human comment"),
            ])))
            .mount(&mock_server)
            .await;

        Mock::given(method("DELETE"))
            .and(path("/repos/o/r/pulls/comments/10"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&mock_server)
            .await;
        // No mock for deleting comment 11 -- if the code tried, it would
        // 404 and the test would fail below.

        Mock::given(method("POST"))
            .and(path("/repos/o/r/pulls/1/reviews"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .expect(1)
            .mount(&mock_server)
            .await;

        let client = test_client(&mock_server.uri());
        let inline = vec![inline_entry(
            finding(RuleId::Pgm001, Severity::Critical, "a.sql", 3, 3),
            "a.sql",
            3,
        )];

        delete_marker_review_comments(&client, pr_ref())
            .await
            .expect("delete should succeed");
        post_inline_review(&client, pr_ref(), "deadbeef", &inline)
            .await
            .expect("post should succeed");

        let requests = mock_server
            .received_requests()
            .await
            .expect("request recording should be enabled");
        let delete_index = requests
            .iter()
            .position(|r| r.method.as_str() == "DELETE")
            .expect("a DELETE request must have been sent");
        let post_review_index = requests
            .iter()
            .position(|r| r.method.as_str() == "POST" && r.url.path().ends_with("/reviews"))
            .expect("a POST .../reviews request must have been sent");

        assert!(
            delete_index < post_review_index,
            "the stale comment must be deleted before the new review is posted"
        );
    }

    #[tokio::test]
    async fn empty_inline_never_calls_create_review() {
        let mock_server = MockServer::start().await;
        // Deliberately no mock mounted for POST .../reviews -- any
        // request to it would get wiremock's default 404, surfacing as
        // an `Err` below.

        let client = test_client(&mock_server.uri());

        post_inline_review(&client, pr_ref(), "deadbeef", &[])
            .await
            .expect("posting zero inline comments must be a no-op, not an HTTP call");

        let requests = mock_server.received_requests().await;
        assert!(
            requests.is_none_or(|r| r.is_empty()),
            "no request should have been sent when inline is empty"
        );
    }

    #[tokio::test]
    async fn multiple_inline_comments_are_sent_in_a_single_batched_review_call() {
        let mock_server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/repos/o/r/pulls/1/reviews"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .expect(1) // exactly one call, however many comments it carries
            .mount(&mock_server)
            .await;

        let client = test_client(&mock_server.uri());
        let inline = vec![
            inline_entry(
                finding(RuleId::Pgm001, Severity::Critical, "a.sql", 3, 3),
                "a.sql",
                3,
            ),
            inline_entry(
                finding(RuleId::Pgm501, Severity::Major, "b.sql", 8, 8),
                "b.sql",
                8,
            ),
            inline_entry(
                finding(RuleId::Pgm201, Severity::Blocker, "c.sql", 1, 1),
                "c.sql",
                1,
            ),
        ];

        post_inline_review(&client, pr_ref(), "deadbeef", &inline)
            .await
            .expect("batched post should succeed");

        let requests = mock_server
            .received_requests()
            .await
            .expect("request recording should be enabled");
        let review_request = requests
            .iter()
            .find(|r| r.url.path().ends_with("/reviews"))
            .expect("a request to .../reviews must have been sent");
        let sent_body: serde_json::Value = review_request
            .body_json()
            .expect("request body should be JSON");
        assert_eq!(
            sent_body["comments"]
                .as_array()
                .expect("comments array")
                .len(),
            3,
            "all three inline comments must ride in the one batched call"
        );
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

        let client = test_client(&mock_server.uri());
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

        let client = test_client(&mock_server.uri());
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

        let client = test_client(&mock_server.uri());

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
                &format!("old summary\n\n{SUMMARY_MARKER}")
            )]),
        )
        .await;

        Mock::given(method("DELETE"))
            .and(path("/repos/o/r/issues/comments/42"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&mock_server)
            .await;

        let client = test_client(&mock_server.uri());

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

        let client = test_client(&mock_server.uri());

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
        .expect_err("a 403 must surface as an error");

        assert!(
            crate::github::is_permission_error(&error),
            "a 403 must be classified as a permission error: {error:#}"
        );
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

        let client = test_client(&mock_server.uri());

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
        .expect_err("a 422 must surface as an error");

        assert!(!crate::github::is_permission_error(&error));
    }

    #[tokio::test]
    async fn summary_comment_is_patched_when_a_marker_comment_already_exists() {
        let mock_server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/repos/o/r/issues/1/comments"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                issue_comment_json(42, &format!("old summary\n\n{SUMMARY_MARKER}")),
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

        let client = test_client(&mock_server.uri());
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

        let client = test_client(&mock_server.uri());
        upsert_summary_comment(&client, pr_ref(), "new summary")
            .await
            .expect("upsert should POST a fresh comment");
    }

    #[tokio::test]
    async fn find_summary_comment_id_walks_every_page() {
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
                issue_comment_json(2, &format!("summary here\n\n{SUMMARY_MARKER}")),
            ])))
            .mount(&mock_server)
            .await;

        let client = test_client(&mock_server.uri());
        let found = find_summary_comment_id(&client, pr_ref())
            .await
            .expect("lookup should succeed");

        assert_eq!(
            found,
            Some(octocrab::models::CommentId(2)),
            "the marker comment on page 2 must be found, proving pagination is walked"
        );
    }
}
