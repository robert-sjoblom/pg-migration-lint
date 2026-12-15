mod common;

use pg_migration_lint::{Config, RuleId};

#[test]
fn test_disabled_rules_suppresses_findings() {
    let changed = &["V002__violations.sql"];

    // Baseline: PGM501 should fire
    let findings_all = common::lint_fixture("all-rules", changed, &common::every_rule());
    let pgm501_all = findings_all
        .iter()
        .filter(|f| f.rule_id.as_str() == "PGM501")
        .count();
    assert!(pgm501_all > 0, "PGM501 should fire without suppression");

    // With PGM501 disabled: no PGM501 findings
    let findings_disabled = common::lint_fixture(
        "all-rules",
        changed,
        &common::every_rule_except(&["PGM501"]),
    );
    let pgm501_disabled = findings_disabled
        .iter()
        .filter(|f| f.rule_id.as_str() == "PGM501")
        .count();
    assert_eq!(pgm501_disabled, 0, "PGM501 should not fire when disabled");

    // Other rules should be unaffected
    let other_all = findings_all
        .iter()
        .filter(|f| f.rule_id.as_str() != "PGM501")
        .count();
    let other_disabled = findings_disabled
        .iter()
        .filter(|f| f.rule_id.as_str() != "PGM501")
        .count();
    assert_eq!(
        other_all, other_disabled,
        "Non-disabled rules should produce identical findings"
    );
}

fn rules_reported(findings: &[pg_migration_lint::Finding]) -> std::collections::BTreeSet<&str> {
    findings.iter().map(|f| f.rule_id.as_str()).collect()
}

#[test]
fn the_default_configuration_leaves_out_the_rules_that_are_off_by_default() {
    let changed = common::changed_files_for("all-rules");
    let off_by_default: Vec<&str> = RuleId::lint_rules()
        .filter(|rule| !rule.default_enabled())
        .map(|rule| rule.as_str())
        .collect();
    assert!(off_by_default.contains(&"PGM402"), "{off_by_default:?}");

    let with_defaults = common::lint_fixture("all-rules", &changed, &Config::default());
    let with_every_rule = common::lint_fixture("all-rules", &changed, &common::every_rule());

    let mut expected = rules_reported(&with_every_rule);
    for rule in off_by_default {
        assert!(
            expected.remove(rule),
            "{rule} fires with every rule enabled"
        );
    }
    assert_eq!(rules_reported(&with_defaults), expected);
}

#[test]
fn a_replayed_file_with_a_statement_that_fails_to_parse_is_warned_about_and_has_no_finding() {
    let run = common::lint_fixture_run(
        "parse-failures",
        &["V009__grant_to_placeholder_role.sql"],
        &common::every_rule(),
    );

    let about_the_first_failure: Vec<&String> = run
        .warnings
        .iter()
        .filter(|warning| warning.contains("V002__create_notes.sql' line 2"))
        .collect();
    assert_eq!(about_the_first_failure.len(), 1, "{:?}", run.warnings);
    assert!(
        run.findings.iter().all(|finding| finding
            .file
            .ends_with("V009__grant_to_placeholder_role.sql")),
        "{}",
        common::format_findings(&run.findings)
    );
}
