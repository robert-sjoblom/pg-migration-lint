//! SARIF 2.1.0 output reporter
//!
//! Generates SARIF (Static Analysis Results Interchange Format) JSON files
//! compatible with GitHub Code Scanning. Upload via `github/codeql-action/upload-sarif@v4`.

use crate::neutralise::sarif::message_text;
use crate::output::{ReportError, Reporter, SarifReporter};
use crate::rules::{DOCS_BASE_URL, Finding, FindingLocation, Rule, RuleId, Severity};
use serde::Serialize;
use std::collections::BTreeSet;

/// GitHub Code Scanning rejects a whole SARIF upload when one result has
/// more locations than this, so a larger group is split across several
/// results.
const MAX_LOCATIONS_PER_RESULT: usize = 1000;

/// GitHub Code Scanning documents a 1024 character limit for a rule's
/// `shortDescription.text` and `fullDescription.text`.
const MAX_DESCRIPTION_CHARS: usize = 1024;

/// Top-level SARIF envelope.
#[derive(Serialize)]
struct SarifLog {
    #[serde(rename = "$schema")]
    schema: &'static str,
    version: &'static str,
    runs: Vec<SarifRun>,
}

/// A single SARIF run.
#[derive(Serialize)]
struct SarifRun {
    tool: SarifTool,
    results: Vec<SarifResult>,
}

/// SARIF tool descriptor.
#[derive(Serialize)]
struct SarifTool {
    driver: SarifDriver,
}

/// SARIF driver (tool metadata + rule definitions).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifDriver {
    name: &'static str,
    version: &'static str,
    information_uri: &'static str,
    rules: Vec<SarifRuleDescriptor>,
}

/// A SARIF rule descriptor appearing in the tool driver.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifRuleDescriptor {
    id: String,
    name: String,
    short_description: SarifMessage,
    full_description: SarifMessage,
    help_uri: String,
    help: SarifHelp,
    default_configuration: SarifDefaultConfiguration,
}

/// A rule's documentation, as plain text and as markdown. GitHub shows the
/// markdown when both are present.
#[derive(Serialize)]
struct SarifHelp {
    text: &'static str,
    markdown: &'static str,
}

/// A rule's default level, from its default severity. A result carries its
/// own level, which differs from it where a rule reports at several
/// severities.
#[derive(Serialize)]
struct SarifDefaultConfiguration {
    level: &'static str,
}

/// A SARIF result (one finding).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifResult {
    rule_id: String,
    level: &'static str,
    message: SarifMessage,
    locations: Vec<SarifLocation>,
}

/// SARIF message wrapper.
#[derive(Serialize)]
struct SarifMessage {
    text: String,
}

/// A SARIF location. Only a grouped finding's locations carry a message,
/// each the one the rule gave that statement.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifLocation {
    physical_location: SarifPhysicalLocation,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<SarifMessage>,
}

/// SARIF physical location (file + region).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifPhysicalLocation {
    artifact_location: SarifArtifactLocation,
    region: SarifRegion,
}

/// SARIF artifact location (relative file path).
#[derive(Serialize)]
struct SarifArtifactLocation {
    uri: String,
}

/// SARIF region (line range).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SarifRegion {
    start_line: usize,
    end_line: usize,
}

/// Maps a finding severity to a SARIF `level` string.
pub fn sarif_level(severity: &Severity) -> &'static str {
    match severity {
        Severity::Critical => "error",
        Severity::Major => "warning",
        Severity::Minor | Severity::Info => "note",
    }
}

/// A file path as a SARIF `artifactLocation.uri`, which must be a valid URI
/// reference (RFC 3986): forward slashes, and every character that is not
/// allowed in a path segment percent-encoded as UTF-8, so a space is `%20`
/// and a `#` does not start a fragment.
///
/// A relative path becomes a relative reference, which a consumer resolves
/// against the repository root. An absolute path, a file outside the working
/// directory, becomes a `file:` URI.
fn path_to_uri(path: &std::path::Path) -> String {
    let normalized = super::normalize_path(path);
    let is_absolute = path.is_absolute() || normalized.starts_with('/');
    let encoded = normalized
        .split('/')
        .map(|segment| percent_encode_segment(segment, is_absolute))
        .collect::<Vec<_>>()
        .join("/");

    match (is_absolute, encoded.starts_with('/')) {
        (true, true) => format!("file://{encoded}"),
        (true, false) => format!("file:///{encoded}"),
        (false, _) => encoded,
    }
}

/// Percent-encodes what RFC 3986 does not allow in a path segment. A colon
/// is allowed there, but in the first segment of a relative reference it
/// would read as a scheme. The caller sets `keep_colon` for a `file:` URI
/// only, so a relative reference has the colon encoded in every segment,
/// which is as valid.
fn percent_encode_segment(segment: &str, keep_colon: bool) -> String {
    const ALLOWED_PUNCTUATION: &[u8] = b"-._~!$&'()*+,;=@";

    let mut encoded = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        let allowed = byte.is_ascii_alphanumeric()
            || ALLOWED_PUNCTUATION.contains(&byte)
            || (byte == b':' && keep_colon);
        if allowed {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// The descriptor of every rule that has a finding, in rule ID order.
///
/// A descriptor is built from the rule alone, never from its findings, so
/// it is the same in every run: GitHub Code Scanning titles an alert with
/// the rule's short description.
fn collect_rule_descriptors(findings: &[Finding]) -> Vec<SarifRuleDescriptor> {
    let fired: BTreeSet<RuleId> = findings.iter().map(|f| f.rule_id).collect();
    fired.into_iter().map(rule_descriptor).collect()
}

fn rule_descriptor(rule: RuleId) -> SarifRuleDescriptor {
    let explain = rule.explain();
    SarifRuleDescriptor {
        id: rule.to_string(),
        name: rule_name(rule.description()),
        short_description: SarifMessage {
            text: rule.description().to_string(),
        },
        full_description: SarifMessage {
            text: full_description(explain),
        },
        help_uri: format!("{DOCS_BASE_URL}#{}", rule.to_string().to_lowercase()),
        help: SarifHelp {
            text: explain,
            markdown: explain,
        },
        default_configuration: SarifDefaultConfiguration {
            level: sarif_level(&rule.default_severity()),
        },
    }
}

/// A rule's title as a PascalCase identifier, the form SARIF suggests for
/// `name`: "Table without primary key" becomes `TableWithoutPrimaryKey`.
fn rule_name(description: &str) -> String {
    description
        .split(|c: char| !c.is_ascii_alphanumeric())
        .flat_map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|first| first.to_ascii_uppercase())
                .into_iter()
                .chain(chars.map(|c| c.to_ascii_lowercase()))
        })
        .collect()
}

/// The first paragraph of a rule's markdown on one line, cut at a word to
/// fit [`MAX_DESCRIPTION_CHARS`].
fn full_description(explain: &str) -> String {
    let paragraph = explain
        .lines()
        .map(str::trim)
        .take_while(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if paragraph.chars().count() <= MAX_DESCRIPTION_CHARS {
        return paragraph;
    }

    const ELLIPSIS: &str = "...";
    let budget = MAX_DESCRIPTION_CHARS - ELLIPSIS.len();
    let through_next_char: String = paragraph.chars().take(budget + 1).collect();
    let cut = match through_next_char.rfind(char::is_whitespace) {
        Some(last_space) => through_next_char[..last_space].trim_end().to_string(),
        None => through_next_char.chars().take(budget).collect(),
    };
    format!("{cut}{ELLIPSIS}")
}

/// The SARIF results for one finding: one result whose `locations` hold
/// every location of the finding, primary first, or for a group of more
/// than [`MAX_LOCATIONS_PER_RESULT`] locations, one result per chunk of
/// that many.
///
/// GitHub shows only a result's first location, so the result message of a
/// group ends by naming the lines of the result's other locations.
fn results_for(finding: &Finding) -> Vec<SarifResult> {
    let is_group = !finding.additional_locations.is_empty();
    let uri = path_to_uri(&finding.file);
    let locations: Vec<FindingLocation> = finding.locations().collect();

    locations
        .chunks(MAX_LOCATIONS_PER_RESULT)
        .filter_map(|chunk| {
            let (first, others) = chunk.split_first()?;
            let text = match super::also_at_lines(first.start_line, others) {
                Some(also_at) => format!("{} {also_at}", message_text(first.message.as_str())),
                None => message_text(first.message.as_str()),
            };
            Some(SarifResult {
                rule_id: finding.rule_id.to_string(),
                level: sarif_level(&finding.severity),
                message: SarifMessage { text },
                locations: chunk
                    .iter()
                    .map(|location| SarifLocation {
                        physical_location: SarifPhysicalLocation {
                            artifact_location: SarifArtifactLocation { uri: uri.clone() },
                            region: SarifRegion {
                                start_line: location.start_line,
                                end_line: location.end_line,
                            },
                        },
                        message: is_group.then(|| SarifMessage {
                            text: message_text(location.message.as_str()),
                        }),
                    })
                    .collect(),
            })
        })
        .collect()
}

impl Reporter for SarifReporter {
    /// Render findings as a SARIF 2.1.0 JSON string.
    fn render(&self, findings: &[Finding]) -> Result<String, ReportError> {
        let rules = collect_rule_descriptors(findings);

        let results: Vec<SarifResult> = findings.iter().flat_map(results_for).collect();

        let log = SarifLog {
            schema: "https://raw.githubusercontent.com/oasis-tcs/sarif-spec/main/sarif-2.1/schema/sarif-schema-2.1.0.json",
            version: "2.1.0",
            runs: vec![SarifRun {
                tool: SarifTool {
                    driver: SarifDriver {
                        name: "pg-migration-lint",
                        version: env!("CARGO_PKG_VERSION"),
                        information_uri: "https://github.com/robert-sjoblom/pg-migration-lint",
                        rules,
                    },
                },
                results,
            }],
        };

        serde_json::to_string_pretty(&log).map_err(|e| ReportError::Serialization(e.to_string()))
    }

    /// The output filename for SARIF reports.
    fn filename(&self) -> &str {
        "findings.sarif"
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
    use crate::rules::{Finding, Severity};
    use std::path::Path;
    use strum::IntoEnumIterator;

    /// Helper: render findings via SarifReporter and parse the resulting JSON.
    fn emit_and_parse(findings: &[Finding]) -> serde_json::Value {
        let reporter = SarifReporter;
        let json = reporter.render(findings).expect("render");
        serde_json::from_str(&json).expect("parse json")
    }

    #[test]
    fn single_finding_produces_valid_sarif() {
        let parsed = emit_and_parse(&[test_finding()]);

        insta::assert_json_snapshot!(parsed, {
            ".runs[0].tool.driver.version" => "[version]",
        });
    }

    fn uri_of_finding_in(file: &str) -> String {
        let finding = Finding::new(
            RuleId::Pgm502,
            Severity::Major,
            plain_message_for_tests("Table 'events' has no primary key."),
            Path::new(file),
            &SourceSpan::at(1, 1),
        );
        let parsed = emit_and_parse(&[finding]);
        parsed["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"]
            ["uri"]
            .as_str()
            .expect("uri")
            .to_string()
    }

    #[test]
    fn message_text_holds_no_link_and_no_control_character_of_a_name() {
        let finding = Finding::new(
            RuleId::Pgm001,
            Severity::Critical,
            plain_message_for_tests("table '[a](https://example.com)\u{1b}[2K\u{202e}' is locked"),
            std::path::Path::new("a.sql"),
            &crate::parser::SourceSpan::at(1, 1),
        );

        let sarif = emit_and_parse(&[finding]);

        assert_eq!(
            sarif["runs"][0]["results"][0]["message"]["text"],
            "table '[a]\\u{28}https://example.com)\\u{1b}[2K\\u{202e}' is locked"
        );
    }

    #[rstest::rstest]
    #[case::scheme("javascript:alert(1).sql", "javascript%3Aalert(1).sql")]
    #[case::scheme_and_authority("https://example.com/a.sql", "https%3A//example.com/a.sql")]
    #[case::query_and_fragment("a?b=c#d.sql", "a%3Fb=c%23d.sql")]
    #[case::control_characters("a\u{1b}\n\0.sql", "a%1B%0A%00.sql")]
    #[case::percent("a%2e%2e.sql", "a%252e%252e.sql")]
    #[case::backslash_on_unix_is_a_separator_in_the_uri("a\\b.sql", "a/b.sql")]
    fn uri_of_a_relative_path_is_a_relative_reference_whatever_the_file_is_named(
        #[case] file: &str,
        #[case] uri: &str,
    ) {
        assert_eq!(uri_of_finding_in(file), uri);
    }

    #[test]
    fn uri_of_a_plain_relative_path_is_the_path() {
        assert_eq!(
            uri_of_finding_in("db/migrations/V044__create_tables.sql"),
            "db/migrations/V044__create_tables.sql"
        );
    }

    #[test]
    fn uri_percent_encodes_spaces_and_reserved_characters() {
        assert_eq!(
            uri_of_finding_in("db/my migrations/003 no#pk?[1]%.sql"),
            "db/my%20migrations/003%20no%23pk%3F%5B1%5D%25.sql"
        );
    }

    #[test]
    fn uri_percent_encodes_non_ascii_as_utf8() {
        assert_eq!(uri_of_finding_in("db/åäö.sql"), "db/%C3%A5%C3%A4%C3%B6.sql");
    }

    #[test]
    fn uri_of_a_relative_path_encodes_a_colon() {
        assert_eq!(uri_of_finding_in("a:b/001.sql"), "a%3Ab/001.sql");
    }

    #[test]
    fn uri_uses_forward_slashes() {
        assert_eq!(
            uri_of_finding_in("db\\migrations\\001.sql"),
            "db/migrations/001.sql"
        );
    }

    #[test]
    fn uri_of_an_absolute_path_is_a_file_uri() {
        assert_eq!(
            uri_of_finding_in("/srv/shared migrations/001.sql"),
            "file:///srv/shared%20migrations/001.sql"
        );
    }

    #[test]
    fn uri_of_a_grouped_finding_is_encoded_in_every_location() {
        let mut finding = grouped_test_finding(3);
        finding.file = Path::new("db/my migrations/001.sql").to_path_buf();
        let parsed = emit_and_parse(&[finding]);

        let locations = parsed["runs"][0]["results"][0]["locations"]
            .as_array()
            .expect("locations");
        assert_eq!(locations.len(), 3);
        for location in locations {
            assert_eq!(
                location["physicalLocation"]["artifactLocation"]["uri"],
                "db/my%20migrations/001.sql"
            );
        }
    }

    fn no_primary_key_finding(table: &str, severity: Severity) -> Finding {
        Finding::new(
            RuleId::Pgm502,
            severity,
            plain_message_for_tests(format!("Table '{table}' has no primary key.")),
            Path::new("db/migrations/V044__create_tables.sql"),
            &SourceSpan::at(1, 1),
        )
    }

    fn rule_descriptors(parsed: &serde_json::Value) -> &Vec<serde_json::Value> {
        parsed["runs"][0]["tool"]["driver"]["rules"]
            .as_array()
            .expect("rules array")
    }

    #[test]
    fn rule_descriptor_does_not_depend_on_which_finding_comes_first() {
        let events = no_primary_key_finding("events", Severity::Major);
        let audit_log = no_primary_key_finding("audit_log", Severity::Major);

        let events_first = emit_and_parse(&[events.clone(), audit_log.clone()]);
        let audit_log_first = emit_and_parse(&[audit_log, events]);

        let descriptors = rule_descriptors(&events_first);
        assert_eq!(descriptors, rule_descriptors(&audit_log_first));
        assert_eq!(descriptors.len(), 1);
        assert_eq!(
            descriptors[0]["shortDescription"]["text"],
            RuleId::Pgm502.description()
        );
    }

    #[test]
    fn rule_whose_only_finding_is_capped_to_info_keeps_its_default_level() {
        assert_eq!(RuleId::Pgm502.default_severity(), Severity::Major);

        let parsed = emit_and_parse(&[no_primary_key_finding("events", Severity::Info)]);

        assert_eq!(
            rule_descriptors(&parsed)[0]["defaultConfiguration"]["level"],
            "warning"
        );
        assert_eq!(parsed["runs"][0]["results"][0]["level"], "note");
    }

    #[test]
    fn rule_descriptor_links_and_documents_the_rule() {
        let parsed = emit_and_parse(&[no_primary_key_finding("events", Severity::Major)]);

        let descriptor = &rule_descriptors(&parsed)[0];
        assert_eq!(descriptor["id"], "PGM502");
        assert_eq!(descriptor["name"], "TableWithoutPrimaryKey");
        assert_eq!(
            descriptor["fullDescription"]["text"],
            "Detects `CREATE TABLE` (non-temporary) that results in a table without a primary key \
             after the entire file is processed."
        );
        assert_eq!(
            descriptor["helpUri"],
            "https://robert-sjoblom.github.io/pg-migration-lint/rules#pgm502"
        );
        assert_eq!(descriptor["help"]["text"], RuleId::Pgm502.explain());
        assert_eq!(descriptor["help"]["markdown"], RuleId::Pgm502.explain());
    }

    fn one_finding_per_rule() -> Vec<Finding> {
        RuleId::iter()
            .map(|rule| {
                Finding::new(
                    rule,
                    rule.default_severity(),
                    plain_message_for_tests(format!("{rule} finding")),
                    Path::new("a.sql"),
                    &SourceSpan::at(1, 1),
                )
            })
            .collect()
    }

    fn text_of<'a>(descriptor: &'a serde_json::Value, pointer: &str) -> &'a str {
        descriptor
            .pointer(pointer)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("{} has no string at {pointer}", descriptor["id"]))
    }

    #[test]
    fn every_rule_gets_a_descriptor_within_github_size_limits() {
        let parsed = emit_and_parse(&one_finding_per_rule());

        let descriptors = rule_descriptors(&parsed);
        assert_eq!(descriptors.len(), RuleId::iter().count());
        for descriptor in descriptors {
            assert!(text_of(descriptor, "/name").chars().count() <= 255);
            for pointer in ["/shortDescription/text", "/fullDescription/text"] {
                let text = text_of(descriptor, pointer);
                assert!(!text.is_empty());
                assert!(text.chars().count() <= 1024, "{pointer} of {descriptor}");
            }
            assert!(!text_of(descriptor, "/help/text").is_empty());
        }
    }

    #[test]
    fn rule_names_are_distinct_pascal_case_identifiers() {
        let parsed = emit_and_parse(&one_finding_per_rule());

        let names: Vec<&str> = rule_descriptors(&parsed)
            .iter()
            .map(|descriptor| text_of(descriptor, "/name"))
            .collect();
        for name in &names {
            assert!(name.starts_with(|c: char| c.is_ascii_uppercase()), "{name}");
            assert!(name.chars().all(|c| c.is_ascii_alphanumeric()), "{name}");
        }
        let distinct: std::collections::HashSet<&str> = names.iter().copied().collect();
        assert_eq!(distinct.len(), names.len());
    }

    #[test]
    fn full_description_longer_than_github_limit_is_cut_at_a_word() {
        let paragraph = "word ".repeat(300);

        let cut = full_description(&paragraph);

        assert_eq!(cut.chars().count(), 1022);
        assert!(cut.ends_with("word..."));
    }

    #[test]
    fn full_description_is_the_first_paragraph() {
        assert_eq!(
            full_description("Detects a thing.\nStill the same paragraph.\n\n**Example**:\n"),
            "Detects a thing. Still the same paragraph."
        );
    }

    #[test]
    fn every_result_rule_id_has_a_descriptor() {
        let parsed = emit_and_parse(&one_finding_per_rule());

        let described: std::collections::HashSet<&str> = rule_descriptors(&parsed)
            .iter()
            .map(|descriptor| text_of(descriptor, "/id"))
            .collect();
        for result in parsed["runs"][0]["results"].as_array().expect("results") {
            let rule_id = result["ruleId"].as_str().expect("ruleId");
            assert!(described.contains(rule_id), "{rule_id}");
        }
    }

    #[test]
    fn grouped_finding_is_one_result_with_every_location() {
        let parsed = emit_and_parse(&[grouped_test_finding(5)]);

        insta::assert_json_snapshot!(parsed, {
            ".runs[0].tool.driver.version" => "[version]",
        });
    }

    #[test]
    fn grouped_result_message_names_the_other_lines() {
        let parsed = emit_and_parse(&[grouped_test_finding(4)]);

        assert_eq!(
            parsed["runs"][0]["results"][0]["message"]["text"],
            "DROP TABLE 'legacy_report_01' without IF EXISTS will fail if the table does not exist. \
             Also at lines 2, 3, 4."
        );
    }

    #[test]
    fn grouped_result_message_names_each_other_line_once() {
        let parsed = emit_and_parse(&[grouped_test_finding_at(&[3, 3, 15, 15])]);

        let results = &parsed["runs"][0]["results"];
        assert_eq!(results[0]["locations"].as_array().map(Vec::len), Some(4));
        assert!(
            results[0]["message"]["text"]
                .as_str()
                .expect("text")
                .ends_with(" Also at line 15 (3 more findings).")
        );
    }

    #[test]
    fn ungrouped_location_has_no_message() {
        let parsed = emit_and_parse(&[test_finding()]);

        let location = &parsed["runs"][0]["results"][0]["locations"][0];
        assert!(location.get("message").is_none());
    }

    fn start_line(location: &serde_json::Value) -> u64 {
        location["physicalLocation"]["region"]["startLine"]
            .as_u64()
            .expect("startLine")
    }

    #[test]
    fn group_beyond_github_location_limit_splits_into_results_of_at_most_1000_locations() {
        let parsed = emit_and_parse(&[grouped_test_finding(2500)]);

        let results = parsed["runs"][0]["results"]
            .as_array()
            .expect("results array");
        let location_counts: Vec<usize> = results
            .iter()
            .map(|r| r["locations"].as_array().expect("locations").len())
            .collect();
        assert_eq!(location_counts, vec![1000, 1000, 500]);
        let first_lines: Vec<u64> = results
            .iter()
            .map(|r| start_line(&r["locations"][0]))
            .collect();
        assert_eq!(first_lines, vec![1, 1001, 2001]);

        let last_result_message = results[2]["message"]["text"].as_str().expect("text");
        assert!(last_result_message.starts_with("DROP TABLE 'legacy_report_2001'"));
        assert!(last_result_message.contains("Also at lines 2002, 2003,"));
        assert!(last_result_message.ends_with(", 2500."));
        assert!(!last_result_message.contains(" 2000,"));
    }

    #[test]
    fn group_at_github_location_limit_stays_one_result() {
        let parsed = emit_and_parse(&[grouped_test_finding(1000)]);

        let results = parsed["runs"][0]["results"]
            .as_array()
            .expect("results array");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["locations"].as_array().map(Vec::len), Some(1000));
    }

    #[test]
    fn no_findings_produces_empty_results() {
        let findings: Vec<Finding> = vec![];
        let parsed = emit_and_parse(&findings);

        assert_eq!(parsed["version"], "2.1.0");
        let results = parsed["runs"][0]["results"]
            .as_array()
            .expect("results array");
        assert!(results.is_empty());
        let rules = parsed["runs"][0]["tool"]["driver"]["rules"]
            .as_array()
            .expect("rules array");
        assert!(rules.is_empty());
    }

    #[test]
    fn severity_mapping_produces_correct_levels() {
        let findings = vec![
            Finding::new(
                RuleId::Pgm003,
                Severity::Critical,
                plain_message_for_tests("critical finding"),
                Path::new("b.sql"),
                &SourceSpan::at(2, 2),
            ),
            Finding::new(
                RuleId::Pgm501,
                Severity::Major,
                plain_message_for_tests("major finding"),
                Path::new("c.sql"),
                &SourceSpan::at(3, 3),
            ),
            Finding::new(
                RuleId::Pgm502,
                Severity::Minor,
                plain_message_for_tests("minor finding"),
                Path::new("d.sql"),
                &SourceSpan::at(4, 4),
            ),
            Finding::new(
                RuleId::Pgm503,
                Severity::Info,
                plain_message_for_tests("info finding"),
                Path::new("e.sql"),
                &SourceSpan::at(5, 5),
            ),
        ];

        let parsed = emit_and_parse(&findings);

        insta::assert_json_snapshot!(parsed, {
            ".runs[0].tool.driver.version" => "[version]",
        });
    }

    #[test]
    fn file_paths_use_forward_slashes() {
        let findings = vec![Finding::new(
            RuleId::Pgm001,
            Severity::Critical,
            plain_message_for_tests("test"),
            Path::new("db/migrations/V042__add_index.sql"),
            &SourceSpan::at(1, 1),
        )];

        let parsed = emit_and_parse(&findings);

        let uri =
            parsed["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"]
                ["uri"]
                .as_str()
                .expect("uri string");
        assert!(!uri.contains('\\'));
        assert!(uri.contains('/'));
    }

    #[test]
    fn unique_rules_appear_in_driver_rules() {
        let findings = vec![
            Finding::new(
                RuleId::Pgm001,
                Severity::Critical,
                plain_message_for_tests("first"),
                Path::new("a.sql"),
                &SourceSpan::at(1, 1),
            ),
            Finding::new(
                RuleId::Pgm001,
                Severity::Critical,
                plain_message_for_tests("second"),
                Path::new("b.sql"),
                &SourceSpan::at(2, 2),
            ),
            Finding::new(
                RuleId::Pgm501,
                Severity::Major,
                plain_message_for_tests("third"),
                Path::new("c.sql"),
                &SourceSpan::at(3, 3),
            ),
        ];

        let parsed = emit_and_parse(&findings);

        insta::assert_json_snapshot!(parsed, {
            ".runs[0].tool.driver.version" => "[version]",
        });
    }

    #[test]
    fn multi_file_findings_reference_correct_paths() {
        let findings = vec![
            Finding::new(
                RuleId::Pgm001,
                Severity::Critical,
                plain_message_for_tests("index issue in file A"),
                Path::new("db/migrations/V001__create_tables.sql"),
                &SourceSpan::at(5, 5),
            ),
            Finding::new(
                RuleId::Pgm501,
                Severity::Major,
                plain_message_for_tests("missing FK index in file B"),
                Path::new("db/migrations/V002__add_fk.sql"),
                &SourceSpan::at(10, 12),
            ),
            Finding::new(
                RuleId::Pgm502,
                Severity::Major,
                plain_message_for_tests("no primary key in file C"),
                Path::new("db/changelog/003_audit.sql"),
                &SourceSpan::at(1, 1),
            ),
        ];

        let parsed = emit_and_parse(&findings);

        insta::assert_json_snapshot!(parsed, {
            ".runs[0].tool.driver.version" => "[version]",
        });
    }

    #[test]
    fn rule_metadata_has_correct_fields() {
        let findings = vec![
            Finding::new(
                RuleId::Pgm001,
                Severity::Critical,
                plain_message_for_tests("critical finding"),
                Path::new("a.sql"),
                &SourceSpan::at(1, 1),
            ),
            Finding::new(
                RuleId::Pgm501,
                Severity::Major,
                plain_message_for_tests("major finding"),
                Path::new("b.sql"),
                &SourceSpan::at(2, 2),
            ),
            Finding::new(
                RuleId::Pgm503,
                Severity::Info,
                plain_message_for_tests("info finding"),
                Path::new("c.sql"),
                &SourceSpan::at(3, 3),
            ),
        ];

        let parsed = emit_and_parse(&findings);

        insta::assert_json_snapshot!(parsed, {
            ".runs[0].tool.driver.version" => "[version]",
        });
    }

    #[test]
    fn line_numbers_are_correct() {
        let findings = vec![
            Finding::new(
                RuleId::Pgm001,
                Severity::Critical,
                plain_message_for_tests("single line"),
                Path::new("a.sql"),
                &SourceSpan::at(7, 7),
            ),
            Finding::new(
                RuleId::Pgm501,
                Severity::Major,
                plain_message_for_tests("multi line"),
                Path::new("b.sql"),
                &SourceSpan::at(15, 20),
            ),
            Finding::new(
                RuleId::Pgm502,
                Severity::Major,
                plain_message_for_tests("line 1"),
                Path::new("c.sql"),
                &SourceSpan::at(1, 1),
            ),
        ];

        let parsed = emit_and_parse(&findings);

        insta::assert_json_snapshot!(parsed, {
            ".runs[0].tool.driver.version" => "[version]",
        });
    }

    #[test]
    fn round_trip_sarif_all_fields_verified() {
        let findings = vec![
            Finding::new(
                RuleId::Pgm001,
                Severity::Critical,
                plain_message_for_tests("CREATE INDEX on 'orders' should use CONCURRENTLY."),
                Path::new("db/migrations/V042__add_index.sql"),
                &SourceSpan::at(3, 3),
            ),
            Finding::new(
                RuleId::Pgm501,
                Severity::Major,
                plain_message_for_tests("FK on 'orders.customer_id' has no covering index."),
                Path::new("db/migrations/V043__add_fk.sql"),
                &SourceSpan::at(10, 12),
            ),
            Finding::new(
                RuleId::Pgm503,
                Severity::Info,
                plain_message_for_tests("Table 'events' has UNIQUE NOT NULL but no PRIMARY KEY."),
                Path::new("db/migrations/V042__add_index.sql"),
                &SourceSpan::at(20, 20),
            ),
        ];

        let parsed = emit_and_parse(&findings);

        insta::assert_json_snapshot!(parsed, {
            ".runs[0].tool.driver.version" => "[version]",
        });
    }
}
