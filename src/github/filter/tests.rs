use super::*;
use pg_migration_lint::Rule as _;
use pg_migration_lint::Severity;
use pg_migration_lint::message::finding_message;
use pg_migration_lint::parser::SourceSpan;
use std::path::Path;

fn finding_at(rule_id: RuleId, severity: Severity, file: &str, line: usize) -> Finding {
    Finding::new(
        rule_id,
        severity,
        finding_message!("{rule_id} test finding", rule_id),
        Path::new(file),
        &SourceSpan::at(line, line),
    )
}

fn finding_spanning(rule_id: RuleId, file: &str, start: usize, end: usize) -> Finding {
    Finding::new(
        rule_id,
        rule_id.default_severity(),
        finding_message!("{rule_id} test finding", rule_id),
        Path::new(file),
        &SourceSpan::at(start, end),
    )
}

fn hunks_for(file: &str, ranges: Vec<LineRange>) -> HashMap<PathBuf, Vec<LineRange>> {
    let mut hunks = HashMap::new();
    hunks.insert(PathBuf::from(file), ranges);
    hunks
}

fn default_working_directory_paths() -> PathNormalizer {
    PathNormalizer::new(Path::new("/repo"), Path::new("/repo"))
}

#[test]
fn finding_in_file_with_no_hunk_entry_is_outside_diff() {
    let findings = vec![finding_at(RuleId::Pgm001, Severity::Critical, "a.sql", 5)];
    let hunks: HashMap<PathBuf, Vec<LineRange>> = HashMap::new();

    let (inline, summary) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert!(inline.is_empty());
    assert_eq!(summary.len(), 1);
    assert_eq!(summary[0].reason, SummaryReason::OutsideDiff);
}

#[test]
fn finding_in_file_with_empty_hunk_list_is_patch_too_large() {
    let findings = vec![finding_at(RuleId::Pgm001, Severity::Critical, "a.sql", 5)];
    let hunks = hunks_for("a.sql", vec![]);

    let (inline, summary) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert!(inline.is_empty());
    assert_eq!(summary.len(), 1);
    assert_eq!(summary[0].reason, SummaryReason::PatchTooLarge);
}

#[test]
fn single_line_finding_inside_a_hunk_is_inline() {
    let findings = vec![finding_at(RuleId::Pgm001, Severity::Critical, "a.sql", 12)];
    let hunks = hunks_for("a.sql", vec![LineRange { start: 10, end: 16 }]);

    let (inline, summary) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert_eq!(inline.len(), 1);
    assert!(summary.is_empty());
    assert_eq!(inline[0].finding.start_line, 12);
}

#[test]
fn single_line_finding_outside_every_hunk_is_outside_diff() {
    let findings = vec![finding_at(RuleId::Pgm001, Severity::Critical, "a.sql", 50)];
    let hunks = hunks_for("a.sql", vec![LineRange { start: 10, end: 16 }]);

    let (inline, summary) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert!(inline.is_empty());
    assert_eq!(summary.len(), 1);
    assert_eq!(summary[0].reason, SummaryReason::OutsideDiff);
}

#[test]
fn multi_line_finding_whose_end_overlaps_a_hunk_is_inline() {
    let findings = vec![finding_spanning(RuleId::Pgm503, "b.sql", 30, 39)];
    let hunks = hunks_for("b.sql", vec![LineRange { start: 38, end: 45 }]);

    let (inline, summary) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert_eq!(inline.len(), 1, "end-of-span overlap must count as inline");
    assert!(summary.is_empty());
}

#[test]
fn multi_line_finding_whose_start_overlaps_a_hunk_is_inline() {
    let findings = vec![finding_spanning(RuleId::Pgm501, "c.sql", 10, 20)];
    let hunks = hunks_for("c.sql", vec![LineRange { start: 5, end: 12 }]);

    let (inline, summary) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert_eq!(inline.len(), 1);
    assert!(summary.is_empty());
}

#[test]
fn multi_line_finding_fully_containing_a_hunk_is_inline() {
    let findings = vec![finding_spanning(RuleId::Pgm501, "d.sql", 1, 100)];
    let hunks = hunks_for("d.sql", vec![LineRange { start: 40, end: 41 }]);

    let (inline, summary) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert_eq!(inline.len(), 1);
    assert!(summary.is_empty());
}

#[test]
fn multi_line_finding_between_two_hunks_is_outside_diff() {
    let findings = vec![finding_spanning(RuleId::Pgm501, "e.sql", 20, 25)];
    let hunks = hunks_for(
        "e.sql",
        vec![
            LineRange { start: 1, end: 10 },
            LineRange { start: 30, end: 40 },
        ],
    );

    let (inline, summary) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert!(inline.is_empty());
    assert_eq!(summary.len(), 1);
    assert_eq!(summary[0].reason, SummaryReason::OutsideDiff);
}

#[test]
fn pre_existing_findings_go_to_summary_new_finding_in_diff_goes_inline() {
    let file = "changelog/003-same-name-ops.xml";
    let findings = vec![
        finding_at(RuleId::Pgm101, RuleId::Pgm101.default_severity(), file, 12),
        finding_at(RuleId::Pgm108, RuleId::Pgm108.default_severity(), file, 19),
        finding_at(RuleId::Pgm402, RuleId::Pgm402.default_severity(), file, 26),
        finding_at(RuleId::Pgm402, RuleId::Pgm402.default_severity(), file, 33),
    ];
    let hunks = hunks_for(file, vec![LineRange { start: 30, end: 35 }]);

    let (inline, summary) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert_eq!(inline.len(), 1, "only the line-33 finding is in the diff");
    assert_eq!(inline[0].finding.start_line, 33);
    assert_eq!(inline[0].finding.rule_id, RuleId::Pgm402);

    assert_eq!(summary.len(), 3, "the three pre-existing findings");
    let summary_lines: BTreeSet<usize> = summary.iter().map(|s| s.finding.start_line).collect();
    assert_eq!(
        summary_lines,
        BTreeSet::from([12, 19, 26]),
        "pre-existing findings must all be routed to the summary"
    );
    assert!(
        summary
            .iter()
            .all(|s| s.reason == SummaryReason::OutsideDiff),
        "pre-existing findings are outside the diff, not patch-too-large"
    );
}

#[test]
fn dot_slash_prefixed_finding_path_matches_its_github_hunk_entry() {
    let findings = vec![finding_at(
        RuleId::Pgm001,
        Severity::Critical,
        "./db/migrations/001.sql",
        5,
    )];
    let hunks = hunks_for(
        "db/migrations/001.sql",
        vec![LineRange { start: 1, end: 9 }],
    );

    let (inline, summary) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert_eq!(inline.len(), 1, "a './' prefix must not defeat the lookup");
    assert!(summary.is_empty());
    assert_eq!(
        inline[0].path, "db/migrations/001.sql",
        "the posted path must be GitHub's own spelling, not the finding's"
    );
}

#[test]
fn absolute_finding_path_matches_its_repo_relative_github_hunk_entry() {
    let findings = vec![finding_at(
        RuleId::Pgm001,
        Severity::Critical,
        "/repo/db/migrations/001.sql",
        5,
    )];
    let hunks = hunks_for(
        "db/migrations/001.sql",
        vec![LineRange { start: 1, end: 9 }],
    );

    let (inline, summary) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert_eq!(inline.len(), 1);
    assert!(summary.is_empty());
    assert_eq!(inline[0].path, "db/migrations/001.sql");
}

#[test]
fn finding_under_a_non_default_working_directory_matches_its_github_hunk_entry() {
    let paths = PathNormalizer::new(Path::new("/repo"), Path::new("/repo/backend"));
    let findings = vec![finding_at(
        RuleId::Pgm001,
        Severity::Critical,
        "./db/001.sql",
        5,
    )];
    let hunks = hunks_for("backend/db/001.sql", vec![LineRange { start: 1, end: 9 }]);

    let (inline, summary) = split_findings(&findings, &hunks, &paths);

    assert_eq!(inline.len(), 1);
    assert!(summary.is_empty());
    assert_eq!(inline[0].path, "backend/db/001.sql");
}

#[test]
fn normalization_does_not_make_different_files_match() {
    let findings = vec![finding_at(
        RuleId::Pgm001,
        Severity::Critical,
        "./db/migrations/001.sql",
        5,
    )];
    let hunks = hunks_for(
        "db/migrations/002.sql",
        vec![LineRange { start: 1, end: 9 }],
    );

    let (inline, summary) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert!(inline.is_empty());
    assert_eq!(summary.len(), 1);
    assert_eq!(summary[0].reason, SummaryReason::OutsideDiff);
}

#[test]
fn anchor_line_of_a_finding_ending_past_its_hunk_is_inside_the_hunk() {
    let findings = vec![finding_spanning(RuleId::Pgm501, "c.sql", 10, 20)];
    let hunk = LineRange { start: 5, end: 12 };
    let hunks = hunks_for("c.sql", vec![hunk]);

    let (inline, _) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert_eq!(inline.len(), 1);
    let anchor = inline[0].anchor_line;
    assert!(
        anchor >= hunk.start && anchor <= hunk.end,
        "anchor {anchor} must fall inside the matched hunk {hunk:?}"
    );
    assert_eq!(anchor, 10, "the finding's own start line is postable here");
    assert_ne!(
        anchor, inline[0].finding.end_line,
        "the anchor must not be end_line, which is outside the hunk"
    );
}

#[test]
fn anchor_line_of_a_finding_starting_before_its_hunk_is_inside_the_hunk() {
    let findings = vec![finding_spanning(RuleId::Pgm503, "b.sql", 30, 39)];
    let hunk = LineRange { start: 38, end: 45 };
    let hunks = hunks_for("b.sql", vec![hunk]);

    let (inline, _) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert_eq!(inline.len(), 1);
    assert_eq!(inline[0].anchor_line, 38);
}

#[test]
fn anchor_line_of_a_finding_containing_its_hunk_is_inside_the_hunk() {
    let findings = vec![finding_spanning(RuleId::Pgm501, "d.sql", 1, 100)];
    let hunks = hunks_for("d.sql", vec![LineRange { start: 40, end: 41 }]);

    let (inline, _) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert_eq!(inline.len(), 1);
    assert_eq!(inline[0].anchor_line, 40);
}

#[test]
fn anchor_line_of_a_single_line_finding_is_its_own_line() {
    let findings = vec![finding_at(RuleId::Pgm001, Severity::Critical, "a.sql", 12)];
    let hunks = hunks_for("a.sql", vec![LineRange { start: 10, end: 16 }]);

    let (inline, _) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert_eq!(inline[0].anchor_line, 12);
}

#[test]
fn anchor_line_uses_the_first_overlapping_hunk() {
    let findings = vec![finding_spanning(RuleId::Pgm501, "e.sql", 1, 100)];
    let hunks = hunks_for(
        "e.sql",
        vec![
            LineRange { start: 20, end: 25 },
            LineRange { start: 60, end: 70 },
        ],
    );

    let (inline, _) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert_eq!(inline[0].anchor_line, 20);
}

#[test]
fn the_repository_root_of_the_run_is_the_base_of_github_paths() {
    let paths = PathNormalizer::of(&RunDirectories::new(
        Path::new("/repo/backend"),
        Some(Path::new("/repo")),
    ));

    assert_eq!(
        paths.normalize_finding_path(Path::new("./db/001.sql")),
        PathBuf::from("/repo/backend/db/001.sql")
    );
    assert_eq!(
        paths.normalize_github_path(Path::new("backend/db/001.sql")),
        PathBuf::from("/repo/backend/db/001.sql")
    );
}

#[test]
fn a_run_without_a_repository_root_takes_the_working_directory_for_it() {
    let paths = PathNormalizer::of(&RunDirectories::new(Path::new("/repo"), None));

    assert_eq!(
        paths.normalize_finding_path(Path::new("./db/001.sql")),
        paths.normalize_github_path(Path::new("db/001.sql")),
    );
}

#[test]
fn severity_counts_match_sarif_level_mapping() {
    let findings = vec![
        finding_at(RuleId::Pgm001, Severity::Critical, "a.sql", 1),
        finding_at(RuleId::Pgm003, Severity::Critical, "a.sql", 2),
        finding_at(RuleId::Pgm501, Severity::Major, "a.sql", 3),
        finding_at(RuleId::Pgm502, Severity::Minor, "a.sql", 4),
        finding_at(RuleId::Pgm503, Severity::Info, "a.sql", 5),
    ];

    let counts = count_by_severity(&findings);

    assert_eq!(
        counts,
        SeverityCounts {
            error: 2,
            warning: 1,
            note: 2,
        }
    );
}

#[test]
fn severity_counts_of_no_findings_are_all_zero() {
    assert_eq!(count_by_severity(&[]), SeverityCounts::default());
}

#[test]
fn unique_rule_ids_dedups_and_sorts() {
    let findings = vec![
        finding_at(RuleId::Pgm501, Severity::Major, "a.sql", 1),
        finding_at(RuleId::Pgm001, Severity::Critical, "b.sql", 2),
        finding_at(RuleId::Pgm501, Severity::Major, "c.sql", 3),
    ];

    let rule_ids = unique_rule_ids(&findings);

    assert_eq!(rule_ids, vec![RuleId::Pgm001, RuleId::Pgm501]);
}

#[test]
fn unique_rule_ids_of_no_findings_is_empty() {
    assert!(unique_rule_ids(&[]).is_empty());
}

fn grouped_drops(lines: &[usize]) -> Finding {
    let findings = lines
        .iter()
        .map(|&line| {
            Finding::new(
                RuleId::Pgm401,
                Severity::Minor,
                finding_message!("DROP TABLE at line {line}", line),
                Path::new("a.sql"),
                &SourceSpan::at(line, line),
            )
        })
        .collect();
    let mut grouped = pg_migration_lint::rules::group_repeated_findings(findings, lines.len());
    grouped.remove(0)
}

fn other_lines(finding: &Finding) -> Vec<usize> {
    finding
        .additional_locations
        .iter()
        .map(|location| location.start_line)
        .collect()
}

#[test]
fn group_is_one_inline_entry_anchored_at_its_first_statement() {
    let findings = vec![grouped_drops(&[12, 30, 40])];
    let hunks = hunks_for("a.sql", vec![LineRange { start: 10, end: 16 }]);

    let (inline, summary) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert!(summary.is_empty());
    assert_eq!(inline.len(), 1);
    assert_eq!(inline[0].anchor_line, 12);
    assert_eq!(inline[0].finding.start_line, 12);
    assert_eq!(other_lines(&inline[0].finding), vec![30, 40]);
}

#[test]
fn group_whose_first_statement_is_outside_the_diff_is_anchored_at_its_first_statement_inside_it() {
    let findings = vec![grouped_drops(&[2, 12, 14])];
    let hunks = hunks_for("a.sql", vec![LineRange { start: 10, end: 16 }]);

    let (inline, summary) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert!(summary.is_empty());
    assert_eq!(inline.len(), 1);
    let anchored = &inline[0].finding;
    assert_eq!(inline[0].anchor_line, 12);
    assert_eq!((anchored.start_line, anchored.end_line), (12, 12));
    assert_eq!(anchored.message, "DROP TABLE at line 12");
    assert_eq!(other_lines(anchored), vec![2, 14]);
    assert_eq!(
        anchored.additional_locations[0].message,
        "DROP TABLE at line 2"
    );
}

#[test]
fn group_anchor_is_its_lowest_statement_inside_the_diff_whatever_the_hunk_order() {
    let findings = vec![grouped_drops(&[2, 25, 40])];
    let hunks = hunks_for(
        "a.sql",
        vec![
            LineRange { start: 38, end: 45 },
            LineRange { start: 20, end: 30 },
        ],
    );

    let (inline, _) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert_eq!(inline[0].anchor_line, 25);
    assert_eq!(other_lines(&inline[0].finding), vec![2, 40]);
}

#[test]
fn group_with_no_statement_in_the_diff_goes_to_the_summary() {
    let findings = vec![grouped_drops(&[2, 4, 30])];
    let hunks = hunks_for("a.sql", vec![LineRange { start: 10, end: 16 }]);

    let (inline, summary) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert!(inline.is_empty());
    assert_eq!(summary.len(), 1);
    assert_eq!(summary[0].reason, SummaryReason::OutsideDiff);
    assert_eq!(summary[0].finding.start_line, 2);
    assert_eq!(other_lines(&summary[0].finding), vec![4, 30]);
}

#[test]
fn severity_counts_count_a_group_once() {
    let findings = vec![
        grouped_drops(&[1, 2, 3, 4, 5]),
        finding_at(RuleId::Pgm001, Severity::Critical, "a.sql", 9),
    ];

    let counts = count_by_severity(&findings);

    assert_eq!(
        counts,
        SeverityCounts {
            error: 1,
            warning: 0,
            note: 1,
        }
    );
}

#[test]
fn repo_relative_finding_path_is_relative_to_the_repository_root() {
    let paths = PathNormalizer::new(Path::new("/repo"), Path::new("/repo/backend"));

    assert_eq!(
        paths.repo_relative_finding_path(Path::new("./db/001.sql")),
        Some(PathBuf::from("backend/db/001.sql"))
    );
    assert_eq!(
        paths.repo_relative_finding_path(Path::new("/repo/db/002.sql")),
        Some(PathBuf::from("db/002.sql"))
    );
}

#[test]
fn repo_relative_finding_path_of_a_file_outside_the_repository_is_none() {
    let paths = PathNormalizer::new(Path::new("/repo"), Path::new("/repo"));

    assert_eq!(
        paths.repo_relative_finding_path(Path::new("/elsewhere/001.sql")),
        None
    );
}

#[rstest::rstest]
#[case::plain("a/b.sql", "a/b.sql")]
#[case::leading_dot_slash("./a/b.sql", "a/b.sql")]
#[case::repeated_leading_dot_slash("././a/b.sql", "a/b.sql")]
#[case::dot_in_the_middle("a/./b.sql", "a/b.sql")]
#[case::directly_in_the_working_directory("./x.sql", "x.sql")]
#[case::absolute("/repo/a/b.sql", "a/b.sql")]
fn summary_entry_path_is_the_path_of_the_inline_entry_of_the_same_file(
    #[case] finding_file: &str,
    #[case] github_file: &str,
) {
    let findings = vec![
        finding_at(RuleId::Pgm001, Severity::Critical, finding_file, 5),
        finding_at(RuleId::Pgm001, Severity::Critical, finding_file, 50),
    ];
    let hunks = hunks_for(github_file, vec![LineRange { start: 1, end: 9 }]);

    let (inline, summary) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert_eq!(inline.len(), 1);
    assert_eq!(summary.len(), 1);
    assert_eq!(inline[0].path, github_file);
    assert_eq!(summary[0].path, inline[0].path);
}

#[test]
fn summary_entry_path_of_a_file_whose_patch_github_left_out_is_the_path_github_gave() {
    let findings = vec![finding_at(
        RuleId::Pgm001,
        Severity::Critical,
        "./db/001.sql",
        5,
    )];
    let hunks = hunks_for("db/001.sql", vec![]);

    let (_, summary) = split_findings(&findings, &hunks, &default_working_directory_paths());

    assert_eq!(summary[0].reason, SummaryReason::PatchTooLarge);
    assert_eq!(summary[0].path, "db/001.sql");
}

#[rstest::rstest]
#[case::plain("a/b.sql", "a/b.sql")]
#[case::leading_dot_slash("./a/b.sql", "a/b.sql")]
#[case::repeated_leading_dot_slash("././a", "a")]
#[case::dot_in_the_middle("a/./b", "a/b")]
#[case::directly_in_the_working_directory("./x.sql", "x.sql")]
#[case::through_a_parent_directory("ci/../a/b.sql", "a/b.sql")]
#[case::absolute_inside_the_repository("/repo/a/b.sql", "a/b.sql")]
fn summary_entry_path_of_a_file_the_pull_request_does_not_list_is_relative_to_the_repository_root(
    #[case] finding_file: &str,
    #[case] expected: &str,
) {
    let findings = vec![finding_at(
        RuleId::Pgm001,
        Severity::Critical,
        finding_file,
        5,
    )];

    let (_, summary) = split_findings(
        &findings,
        &HashMap::new(),
        &default_working_directory_paths(),
    );

    assert_eq!(summary[0].path, expected);
}

#[rstest::rstest]
#[case::listed_by_the_pull_request(Some("backend/db/001.sql"))]
#[case::not_listed_by_the_pull_request(None)]
fn summary_entry_path_of_a_run_below_the_repository_root_is_relative_to_the_repository_root(
    #[case] listed_as: Option<&str>,
) {
    let paths = PathNormalizer::new(Path::new("/repo"), Path::new("/repo/backend"));
    let findings = vec![finding_at(
        RuleId::Pgm001,
        Severity::Critical,
        "./db/001.sql",
        50,
    )];
    let hunks = listed_as
        .map(|file| hunks_for(file, vec![LineRange { start: 1, end: 9 }]))
        .unwrap_or_default();

    let (_, summary) = split_findings(&findings, &hunks, &paths);

    assert_eq!(summary[0].path, "backend/db/001.sql");
}

#[test]
fn summary_entry_path_of_a_file_outside_the_repository_is_the_path_of_the_finding_without_dot_components()
 {
    let findings = vec![finding_at(
        RuleId::Pgm001,
        Severity::Critical,
        "/elsewhere/./a/b.sql",
        5,
    )];

    let (_, summary) = split_findings(
        &findings,
        &HashMap::new(),
        &default_working_directory_paths(),
    );

    assert_eq!(summary[0].path, "/elsewhere/a/b.sql");
}

#[cfg(unix)]
#[rstest::rstest]
#[case::whose_patch_github_left_out(vec![], SummaryReason::PatchTooLarge)]
#[case::with_no_finding_in_its_diff(vec![LineRange { start: 1, end: 9 }], SummaryReason::OutsideDiff)]
fn summary_entry_path_of_a_listed_symlink_is_the_path_github_gave_and_not_the_path_it_links_to(
    #[case] ranges: Vec<LineRange>,
    #[case] reason: SummaryReason,
) {
    let repository = tempfile::tempdir().expect("tempdir");
    let migrations = repository.path().join("db");
    std::fs::create_dir(&migrations).expect("create directory");
    std::fs::write(migrations.join("real.sql"), "").expect("write file");
    std::os::unix::fs::symlink("real.sql", migrations.join("link.sql")).expect("symlink");
    let paths = PathNormalizer::new(repository.path(), repository.path());
    let findings = vec![finding_at(
        RuleId::Pgm001,
        Severity::Critical,
        "./db/link.sql",
        50,
    )];
    let hunks = hunks_for("db/link.sql", ranges);

    let (_, summary) = split_findings(&findings, &hunks, &paths);

    assert_eq!(summary[0].reason, reason);
    assert_eq!(summary[0].path, "db/link.sql");
}
