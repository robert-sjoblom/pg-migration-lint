use std::collections::HashSet;

use pg_migration_lint::{
    Rule, RuleId,
    output::{ReportDirectory, Reporter, SarifReporter, sarif_level},
};

use crate::common::{changed_files_for, every_rule, lint_fixture};

mod common;

#[test]
fn test_sarif_output_valid_structure() {
    // Run the all-rules fixture through the full pipeline, emit SARIF, and
    // verify the output is valid SARIF 2.1.0 with correct structure.
    let changed = changed_files_for("all-rules");
    let findings = lint_fixture("all-rules", &changed, &every_rule());
    assert!(
        !findings.is_empty(),
        "All-rules fixture should produce findings"
    );

    let dir = tempfile::tempdir().expect("tempdir");
    let reporter = SarifReporter::new();
    reporter
        .emit(
            &findings,
            &ReportDirectory::new(dir.path(), Some(dir.path()), None),
        )
        .expect("emit SARIF");

    let content =
        std::fs::read_to_string(dir.path().join("findings.sarif")).expect("read SARIF file");
    let parsed: serde_json::Value = serde_json::from_str(&content).expect("parse SARIF JSON");

    // Verify it's valid SARIF 2.1.0
    assert_eq!(
        parsed["$schema"],
        "https://raw.githubusercontent.com/oasis-tcs/sarif-spec/main/sarif-2.1/schema/sarif-schema-2.1.0.json",
        "SARIF $schema field must be the 2.1.0 schema URL"
    );
    assert_eq!(parsed["version"], "2.1.0", "SARIF version must be 2.1.0");

    // Verify runs array
    let runs = parsed["runs"].as_array().expect("runs should be an array");
    assert_eq!(runs.len(), 1, "Should have exactly 1 run");

    // Verify tool driver
    let driver = &runs[0]["tool"]["driver"];
    assert_eq!(driver["name"], "pg-migration-lint");
    assert!(driver["version"].is_string(), "driver should have version");
    assert!(
        driver["informationUri"].is_string(),
        "driver should have informationUri"
    );

    // Verify results count matches findings
    let results = runs[0]["results"]
        .as_array()
        .expect("results should be an array");
    assert_eq!(
        results.len(),
        findings.len(),
        "SARIF results count should match findings count"
    );

    // Verify all results have correct ruleIds from our rule set
    let known_rules: HashSet<&str> = RuleId::lint_rules().map(|r| r.as_str()).collect();
    for result in results {
        let rule_id = result["ruleId"]
            .as_str()
            .expect("ruleId should be a string");
        assert!(
            known_rules.contains(rule_id),
            "SARIF result ruleId '{}' should be a known rule",
            rule_id
        );
    }

    // Verify file paths in results are not empty and reference SQL files
    for result in results {
        let uri = result["locations"][0]["physicalLocation"]["artifactLocation"]["uri"]
            .as_str()
            .expect("artifactLocation.uri should be a string");
        assert!(
            !uri.is_empty(),
            "SARIF artifactLocation.uri should not be empty"
        );
        assert!(
            uri.contains(".sql"),
            "SARIF file paths should reference SQL files, got: {}",
            uri
        );
    }

    // Verify rules array has entries for distinct rule IDs in findings
    let rules = driver["rules"]
        .as_array()
        .expect("rules should be an array");
    let finding_rule_ids: HashSet<&str> = findings.iter().map(|f| f.rule_id.as_str()).collect();
    assert_eq!(
        rules.len(),
        finding_rule_ids.len(),
        "SARIF rules array should have one entry per distinct rule ID"
    );
    for rule in rules {
        let id = rule["id"].as_str().expect("Each rule must have an id");
        let rule_id: RuleId = id.parse().expect("descriptor id should be a rule ID");
        assert_eq!(
            rule["shortDescription"]["text"],
            rule_id.description(),
            "shortDescription.text of {id} should be the rule's title"
        );
        assert_eq!(
            rule["defaultConfiguration"]["level"],
            sarif_level(&rule_id.default_severity()),
            "defaultConfiguration.level of {id} should come from the rule's default severity"
        );
        for pointer in ["/name", "/fullDescription/text", "/helpUri", "/help/text"] {
            assert!(
                rule.pointer(pointer).is_some_and(|v| v.is_string()),
                "{id} must have a string at {pointer}"
            );
        }
        assert_eq!(rule["help"]["markdown"], rule_id.explain());
    }
    let described: HashSet<&str> = rules.iter().filter_map(|r| r["id"].as_str()).collect();
    for result in results {
        let rule_id = result["ruleId"].as_str().expect("ruleId");
        assert!(
            described.contains(rule_id),
            "result ruleId {rule_id} should have a descriptor"
        );
    }

    // Verify line numbers are positive and endLine >= startLine
    for result in results {
        let region = &result["locations"][0]["physicalLocation"]["region"];
        let start_line = region["startLine"]
            .as_u64()
            .expect("startLine should be a number");
        let end_line = region["endLine"]
            .as_u64()
            .expect("endLine should be a number");
        assert!(start_line >= 1, "startLine should be >= 1");
        assert!(end_line >= start_line, "endLine should be >= startLine");
    }

    // Verify SARIF levels map correctly to known values
    for result in results {
        let level = result["level"].as_str().expect("level should be a string");
        assert!(
            ["error", "warning", "note"].contains(&level),
            "Result level must be error, warning, or note; got: {}",
            level
        );
    }
}

#[test]
fn test_sarif_output_round_trip_from_fixture() {
    // A focused round-trip test: emit SARIF from a small changed-file set,
    // parse it back, and verify specific finding data survives serialization.
    let findings = lint_fixture("all-rules", &["V002__violations.sql"], &every_rule());
    assert!(!findings.is_empty(), "V002 should produce findings");

    let dir = tempfile::tempdir().expect("tempdir");
    let reporter = SarifReporter::new();
    reporter
        .emit(
            &findings,
            &ReportDirectory::new(dir.path(), Some(dir.path()), None),
        )
        .expect("emit SARIF");

    let content =
        std::fs::read_to_string(dir.path().join("findings.sarif")).expect("read SARIF file");
    let parsed: serde_json::Value = serde_json::from_str(&content).expect("parse SARIF JSON");

    let results = parsed["runs"][0]["results"]
        .as_array()
        .expect("results array");

    // For each original finding, verify it appears in the SARIF output
    for finding in &findings {
        let matching = results.iter().find(|r| {
            r["ruleId"].as_str() == Some(finding.rule_id.as_str())
                && r["message"]["text"].as_str() == Some(finding.message.as_str())
        });
        assert!(
            matching.is_some(),
            "Finding {} with message '{}' should appear in SARIF output",
            finding.rule_id,
            finding.message.as_str()
        );

        let matched = matching.unwrap();
        let loc = &matched["locations"][0]["physicalLocation"];
        assert_eq!(
            loc["region"]["startLine"].as_u64().unwrap() as usize,
            finding.start_line,
            "startLine mismatch for {}",
            finding.rule_id
        );
        assert_eq!(
            loc["region"]["endLine"].as_u64().unwrap() as usize,
            finding.end_line,
            "endLine mismatch for {}",
            finding.rule_id
        );
    }
}
