//! Human-readable text output reporter
//!
//! Produces plain text output suitable for terminal display during local development.
//! Format:
//! ```text
//! CRITICAL PGM001 db/migrations/V042__add_order_index.sql:3
//!   CREATE INDEX on existing table 'orders' should use CONCURRENTLY.
//! ```

use crate::neutralise::terminal;
use crate::output::{ReportDirectory, ReportError, Reporter, TextReporter};
use crate::rules::Finding;
use std::fmt::Write as _;
use std::io::Write;
use std::path::PathBuf;

/// Format a single finding as a text block.
///
/// Returns a string of the form:
/// ```text
/// SEVERITY RULE_ID file:line
///   message
/// ```
/// A grouped finding adds a line naming its other locations:
/// ```text
///   Also at lines 5, 7, 9.
/// ```
///
/// Each line goes through [`terminal::line`], so the file name and the
/// message, which hold names from the migrations, stay on their line and
/// carry no control character and no workflow command.
fn format_finding(finding: &Finding) -> String {
    let file_str = super::normalize_path(&finding.file);
    let location = format!(
        "{} {} {}:{}",
        finding.severity, finding.rule_id, file_str, finding.start_line
    );
    let mut buf = String::new();
    // Using write! on String is infallible, but we handle the result properly.
    let _ = writeln!(buf, "{}", terminal::line(&location));
    let _ = writeln!(
        buf,
        "{}",
        terminal::line(&format!("  {}", finding.message.as_str()))
    );
    if let Some(also_at) = super::also_at_lines(finding.start_line, &finding.additional_locations) {
        let _ = writeln!(buf, "  {also_at}");
    }
    buf
}

/// Format all findings into a single text string.
///
/// Each finding is separated by a blank line for readability.
fn format_all(findings: &[Finding]) -> String {
    let mut output = String::new();
    for (i, finding) in findings.iter().enumerate() {
        output.push_str(&format_finding(finding));
        if i < findings.len() - 1 {
            output.push('\n');
        }
    }
    output
}

impl Reporter for TextReporter {
    fn render(&self, findings: &[Finding]) -> Result<String, ReportError> {
        Ok(format_all(findings))
    }

    fn filename(&self) -> &str {
        "findings.txt"
    }

    /// Emit findings as human-readable text.
    ///
    /// If `use_stdout` is true, writes to stdout and returns `None`. The
    /// binary always sets it. Otherwise writes `findings.txt` to the given
    /// `output_dir`, creating the directory if it does not exist, and returns
    /// the path of that file; only tests and library callers take that
    /// branch.
    fn emit(
        &self,
        findings: &[Finding],
        report_directory: &ReportDirectory,
    ) -> Result<Option<PathBuf>, ReportError> {
        if self.use_stdout {
            let text = self.render(findings)?;
            #[allow(
                clippy::disallowed_methods,
                reason = "render writes the two lines of each finding through neutralise::terminal; the `Also at lines` line holds fixed text and line numbers only"
            )]
            let stdout = std::io::stdout();
            let mut handle = stdout.lock();
            handle.write_all(text.as_bytes())?;
            handle.flush()?;
            Ok(None)
        } else {
            super::emit_to_file(self, findings, report_directory).map(Some)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::plain_message_for_tests;
    use crate::output::test_helpers::{
        grouped_test_finding, grouped_test_finding_at, test_finding,
    };
    use crate::parser::SourceSpan;
    use crate::rules::{Finding, RuleId, Severity};
    use std::path::Path;

    #[test]
    fn single_finding_correct_format() {
        let reporter = TextReporter { use_stdout: false };
        let findings = vec![test_finding()];
        let content = reporter.render(&findings).expect("render");
        insta::assert_snapshot!(content);
    }

    #[test]
    fn multiple_findings_separated_by_blank_line() {
        let reporter = TextReporter { use_stdout: false };

        let findings = vec![
            Finding::new(
                RuleId::Pgm001,
                Severity::Critical,
                plain_message_for_tests("first finding"),
                Path::new("a.sql"),
                &SourceSpan::at(1, 1),
            ),
            Finding::new(
                RuleId::Pgm501,
                Severity::Major,
                plain_message_for_tests("second finding"),
                Path::new("b.sql"),
                &SourceSpan::at(7, 7),
            ),
        ];

        let content = reporter.render(&findings).expect("render");
        insta::assert_snapshot!(content);
    }

    #[test]
    fn grouped_finding_lists_the_other_lines_under_its_message() {
        let reporter = TextReporter { use_stdout: false };
        let findings = vec![test_finding(), grouped_test_finding(5)];

        let content = reporter.render(&findings).expect("render");

        insta::assert_snapshot!(content);
    }

    #[test]
    fn grouped_finding_reports_its_first_line() {
        let content = format_finding(&grouped_test_finding(3));

        assert!(
            content.starts_with("MINOR PGM401 db/migrations/V043__drop_legacy_reports.sql:1\n")
        );
        assert!(content.ends_with("\n  Also at lines 2, 3.\n"));
    }

    #[test]
    fn grouped_findings_on_one_statement_name_each_line_once() {
        let content = format_finding(&grouped_test_finding_at(&[3, 3, 15, 22, 22]));

        assert!(content.ends_with("\n  Also at lines 15, 22 (4 more findings).\n"));
    }

    fn finding_in(file: &str, message: &str) -> Finding {
        Finding::new(
            RuleId::Pgm001,
            Severity::Critical,
            plain_message_for_tests(message),
            Path::new(file),
            &SourceSpan::at(1, 1),
        )
    }

    #[test]
    fn a_message_with_line_breaks_and_control_characters_is_one_line_of_text() {
        let formatted = format_finding(&finding_in(
            "a.sql",
            "table 'o\nMINOR PGM401 b.sql:1\r\u{1b}[2K\u{7}' is locked",
        ));

        assert_eq!(
            formatted,
            "CRITICAL PGM001 a.sql:1\n  \
             table 'o\\nMINOR PGM401 b.sql:1\\r\\u{1b}[2K\\u{7}' is locked\n"
        );
    }

    #[test]
    fn a_message_that_starts_as_a_workflow_command_is_no_command() {
        let formatted = format_finding(&finding_in("a.sql", "::error::x ##[warning]y"));

        assert_eq!(
            formatted,
            "CRITICAL PGM001 a.sql:1\n  \\u{3a}:error::x #\\u{23}[warning]y\n"
        );
    }

    #[test]
    fn a_file_name_with_a_line_break_stays_on_the_line_of_its_finding() {
        let formatted = format_finding(&finding_in("db/a\n::error::b.sql", "test"));

        assert_eq!(
            formatted,
            "CRITICAL PGM001 db/a\\n::error::b.sql:1\n  test\n"
        );
    }

    #[test]
    fn a_name_in_another_script_is_written_as_it_is() {
        let formatted = format_finding(&finding_in("db/注文.sql", "table 'räksmörgås_注文'"));

        assert_eq!(
            formatted,
            "CRITICAL PGM001 db/注文.sql:1\n  table 'räksmörgås_注文'\n"
        );
    }

    #[test]
    fn no_findings_produces_empty_output() {
        let reporter = TextReporter { use_stdout: false };
        let findings: Vec<Finding> = vec![];
        let content = reporter.render(&findings).expect("render");
        assert!(content.is_empty());
    }

    #[test]
    fn format_finding_uses_forward_slashes() {
        let finding = Finding::new(
            RuleId::Pgm001,
            Severity::Critical,
            plain_message_for_tests("test"),
            Path::new("db/migrations/V042__add_index.sql"),
            &SourceSpan::at(1, 1),
        );

        let formatted = format_finding(&finding);
        assert!(formatted.contains("db/migrations/V042__add_index.sql"));
        assert!(!formatted.contains('\\'));
    }
}
