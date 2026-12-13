mod common;

#[cfg(feature = "bridge-tests")]
mod tests {
    use std::collections::HashSet;
    use std::path::PathBuf;

    use pg_migration_lint::input::RawMigrationUnit;
    use pg_migration_lint::input::liquibase_bridge::{BridgeLoader, resolve_source_paths};
    use pg_migration_lint::input::liquibase_updatesql::UpdateSqlLoader;
    use pg_migration_lint::suppress::{SuppressionScope, parse_suppressions};
    use pg_migration_lint::{Finding, IrNode, LintPipeline, RuleId, normalize};

    use super::common;

    fn bridge_jar_path() -> PathBuf {
        if let Ok(path) = std::env::var("BRIDGE_JAR_PATH") {
            PathBuf::from(path)
        } else {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("bridge/target/liquibase-bridge-1.0.0.jar")
        }
    }

    /// Shared replay+lint logic for Liquibase loaders (bridge and update-sql).
    ///
    /// Converts raw migration units into `MigrationUnit`s, resolves relation
    /// names against the `public` schema, replays catalog history, and runs the
    /// full rule engine on changed units.
    /// The only difference between bridge and update-sql is HOW they produce
    /// `raw_units`; everything after that is identical.
    fn lint_loaded_units(raw_units: Vec<RawMigrationUnit>, changed_ids: &[&str]) -> Vec<Finding> {
        let units = normalize::resolve_units(
            raw_units
                .into_iter()
                .map(|r| r.into_migration_unit())
                .collect(),
            "public",
        );

        let changed_set: HashSet<String> = changed_ids.iter().map(|s| s.to_string()).collect();

        let all_rules: Vec<RuleId> = RuleId::lint_rules().collect();

        let mut pipeline = LintPipeline::new();
        let mut all_findings: Vec<Finding> = Vec::new();

        for (index, unit) in units.iter().enumerate() {
            let is_changed = changed_set.is_empty() || changed_set.contains(&unit.id);

            if is_changed {
                let mut unit_findings = pipeline.lint(unit, &units[index + 1..], &all_rules);

                let source = std::fs::read_to_string(&unit.source_file).unwrap_or_default();
                let suppressions = parse_suppressions(&source);
                let scope = SuppressionScope::of_unit(&source, unit.source_line_offset);
                unit_findings
                    .retain(|f| !suppressions.is_suppressed_in(f.rule_id, f.start_line, &scope));

                all_findings.extend(unit_findings);
            } else {
                pipeline.replay(unit);
            }
        }

        all_findings
    }

    fn lint_via_bridge(changed_ids: &[&str]) -> Vec<Finding> {
        let master_xml = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/repos/liquibase-xml/changelog/master.xml");
        let base_dir = master_xml.parent().unwrap();

        let loader = BridgeLoader::new(bridge_jar_path());
        let mut raw_units = loader.load(&master_xml).expect("Failed to load via bridge");
        resolve_source_paths(&mut raw_units, base_dir);

        lint_loaded_units(raw_units, changed_ids)
    }

    fn sort_findings(findings: &mut [Finding]) {
        findings.sort_by(|a, b| {
            a.rule_id
                .cmp(&b.rule_id)
                .then_with(|| a.file.cmp(&b.file))
                .then_with(|| a.start_line.cmp(&b.start_line))
        });
    }

    #[test]
    fn test_bridge_parses_all_changesets() {
        let master_xml = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/repos/liquibase-xml/changelog/master.xml");

        let loader = BridgeLoader::new(bridge_jar_path());
        let raw_units = loader.load(&master_xml).expect("Failed to load via bridge");

        assert!(
            !raw_units.is_empty(),
            "Bridge should produce at least one changeset"
        );

        // The fixture contains 39 changesets. The bridge may produce fewer if
        // some changesets generate no SQL. Assert a reasonable range.
        assert!(
            raw_units.len() >= 30 && raw_units.len() <= 45,
            "Expected 30-45 changesets from bridge, got {}",
            raw_units.len()
        );
    }

    #[test]
    fn test_bridge_lint_all_findings() {
        let mut findings = lint_via_bridge(&[]);
        sort_findings(&mut findings);

        insta::assert_yaml_snapshot!(findings, {
            "[].file" => insta::dynamic_redaction(|value, _path| {
                let s = value.as_str().unwrap();
                let filename = std::path::Path::new(s).file_name().unwrap().to_str().unwrap();
                filename.to_string()
            })
        });
    }

    #[test]
    fn test_bridge_lint_004_only() {
        let mut findings = lint_via_bridge(&[
            "004-add-users-email-index",
            "004-add-subscriptions-account-index",
            "004-add-products-composite-index",
        ]);
        sort_findings(&mut findings);

        insta::assert_yaml_snapshot!(findings, {
            "[].file" => insta::dynamic_redaction(|value, _path| {
                let s = value.as_str().unwrap();
                let filename = std::path::Path::new(s).file_name().unwrap().to_str().unwrap();
                filename.to_string()
            })
        });
    }

    #[test]
    fn test_bridge_lint_005_only() {
        let mut findings = lint_via_bridge(&[
            "005-add-fk-orders-user",
            "005-add-fk-subscriptions-account",
            "005-add-fk-orders-account",
        ]);
        sort_findings(&mut findings);

        insta::assert_yaml_snapshot!(findings, {
            "[].file" => insta::dynamic_redaction(|value, _path| {
                let s = value.as_str().unwrap();
                let filename = std::path::Path::new(s).file_name().unwrap().to_str().unwrap();
                filename.to_string()
            })
        });
    }

    #[test]
    fn test_bridge_lint_006_only() {
        let mut findings =
            lint_via_bridge(&["006-create-event-log", "006-create-subscription-invoices"]);
        sort_findings(&mut findings);

        insta::assert_yaml_snapshot!(findings, {
            "[].file" => insta::dynamic_redaction(|value, _path| {
                let s = value.as_str().unwrap();
                let filename = std::path::Path::new(s).file_name().unwrap().to_str().unwrap();
                filename.to_string()
            })
        });
    }

    #[test]
    fn test_bridge_lint_008_only() {
        let mut findings = lint_via_bridge(&[
            "008-add-region-to-accounts",
            "008-add-priority-to-orders",
            "008-add-category-to-products",
        ]);
        sort_findings(&mut findings);

        insta::assert_yaml_snapshot!(findings, {
            "[].file" => insta::dynamic_redaction(|value, _path| {
                let s = value.as_str().unwrap();
                let filename = std::path::Path::new(s).file_name().unwrap().to_str().unwrap();
                filename.to_string()
            })
        });
    }

    #[test]
    fn test_bridge_lint_010_only() {
        let mut findings = lint_via_bridge(&[
            "010-truncate-event-log",
            "010-drop-unused-indexes",
            "010-drop-event-log",
            "010-drop-index-if-exists",
            "010-drop-table-if-exists",
        ]);
        sort_findings(&mut findings);

        // The plain DROP INDEX / DROP TABLE should trigger PGM401
        let pgm401: Vec<_> = findings
            .iter()
            .filter(|f| f.rule_id.as_str() == "PGM401")
            .collect();
        assert_eq!(
            pgm401.len(),
            2,
            "Expected exactly 2 PGM401 findings (DROP INDEX + DROP TABLE without IF EXISTS).\n\
         The IF EXISTS variants must NOT fire.\nAll findings: {:?}",
            findings
                .iter()
                .map(|f| format!("{}: {}", f.rule_id, f.message))
                .collect::<Vec<_>>()
        );

        // TRUNCATE TABLE event_log CASCADE should trigger PGM203 + PGM204
        let pgm203_bridge: Vec<_> = findings
            .iter()
            .filter(|f| f.rule_id.as_str() == "PGM203")
            .collect();
        assert_eq!(
            pgm203_bridge.len(),
            1,
            "Expected exactly 1 PGM203 finding (TRUNCATE TABLE on existing table).\nAll findings: {:?}",
            findings
                .iter()
                .map(|f| format!("{}: {}", f.rule_id, f.message))
                .collect::<Vec<_>>()
        );
        let pgm204_bridge: Vec<_> = findings
            .iter()
            .filter(|f| f.rule_id.as_str() == "PGM204")
            .collect();
        assert_eq!(
            pgm204_bridge.len(),
            1,
            "Expected exactly 1 PGM204 finding (TRUNCATE TABLE CASCADE on existing table).\nAll findings: {:?}",
            findings
                .iter()
                .map(|f| format!("{}: {}", f.rule_id, f.message))
                .collect::<Vec<_>>()
        );

        insta::assert_yaml_snapshot!(findings, {
            "[].file" => insta::dynamic_redaction(|value, _path| {
                let s = value.as_str().unwrap();
                let filename = std::path::Path::new(s).file_name().unwrap().to_str().unwrap();
                filename.to_string()
            })
        });
    }

    fn liquibase_binary_path() -> PathBuf {
        PathBuf::from(
            std::env::var("PG_LINT_LIQUIBASE_PATH").unwrap_or_else(|_| "liquibase".to_string()),
        )
    }

    fn lint_via_updatesql(changed_ids: &[&str]) -> Vec<Finding> {
        let master_xml = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/repos/liquibase-xml/changelog/master.xml");
        let base_dir = master_xml.parent().unwrap();

        let loader = UpdateSqlLoader::new(liquibase_binary_path());
        let mut raw_units = loader
            .load(&master_xml)
            .expect("Failed to load via update-sql");
        resolve_source_paths(&mut raw_units, base_dir);

        lint_loaded_units(raw_units, changed_ids)
    }

    #[test]
    fn test_updatesql_parses_all_changesets() {
        let master_xml = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/repos/liquibase-xml/changelog/master.xml");

        let loader = UpdateSqlLoader::new(liquibase_binary_path());
        let raw_units = loader
            .load(&master_xml)
            .expect("Failed to load via update-sql");

        assert!(
            !raw_units.is_empty(),
            "Update-sql should produce at least one changeset"
        );

        // The fixture contains 39 changesets. update-sql may produce fewer if
        // some changesets generate no SQL. Assert a reasonable range.
        assert!(
            raw_units.len() >= 30 && raw_units.len() <= 45,
            "Expected 30-45 changesets from update-sql, got {}",
            raw_units.len()
        );
    }

    #[test]
    fn test_updatesql_lint_all_findings() {
        let mut findings = lint_via_updatesql(&[]);
        sort_findings(&mut findings);

        // NOTE: The update-sql path produces 2 extra PGM003 findings compared to
        // the bridge snapshot. This is because update-sql cannot detect
        // `runInTransaction="false"` from the XML -- it always assumes
        // a changeset runs in a transaction. As a result, CONCURRENTLY-in-transaction
        // warnings (PGM003) fire for changesets 009 and 010 that the bridge
        // correctly suppresses (since it knows those changesets run outside a
        // transaction).
        insta::assert_yaml_snapshot!(findings, {
            "[].file" => insta::dynamic_redaction(|value, _path| {
                let s = value.as_str().unwrap();
                let filename = std::path::Path::new(s).file_name().unwrap().to_str().unwrap();
                filename.to_string()
            })
        });
    }

    #[test]
    fn test_updatesql_lint_004_only() {
        let mut findings = lint_via_updatesql(&[
            "004-add-users-email-index",
            "004-add-subscriptions-account-index",
            "004-add-products-composite-index",
        ]);
        sort_findings(&mut findings);

        insta::assert_yaml_snapshot!(findings, {
            "[].file" => insta::dynamic_redaction(|value, _path| {
                let s = value.as_str().unwrap();
                let filename = std::path::Path::new(s).file_name().unwrap().to_str().unwrap();
                filename.to_string()
            })
        });
    }

    #[test]
    fn test_updatesql_lint_005_only() {
        let mut findings = lint_via_updatesql(&[
            "005-add-fk-orders-user",
            "005-add-fk-subscriptions-account",
            "005-add-fk-orders-account",
        ]);
        sort_findings(&mut findings);

        insta::assert_yaml_snapshot!(findings, {
            "[].file" => insta::dynamic_redaction(|value, _path| {
                let s = value.as_str().unwrap();
                let filename = std::path::Path::new(s).file_name().unwrap().to_str().unwrap();
                filename.to_string()
            })
        });
    }

    #[test]
    fn test_updatesql_lint_006_only() {
        let mut findings =
            lint_via_updatesql(&["006-create-event-log", "006-create-subscription-invoices"]);
        sort_findings(&mut findings);

        insta::assert_yaml_snapshot!(findings, {
            "[].file" => insta::dynamic_redaction(|value, _path| {
                let s = value.as_str().unwrap();
                let filename = std::path::Path::new(s).file_name().unwrap().to_str().unwrap();
                filename.to_string()
            })
        });
    }

    #[test]
    fn test_updatesql_lint_010_only() {
        let mut findings = lint_via_updatesql(&[
            "010-truncate-event-log",
            "010-drop-unused-indexes",
            "010-drop-event-log",
            "010-drop-index-if-exists",
            "010-drop-table-if-exists",
        ]);
        sort_findings(&mut findings);

        // The plain DROP INDEX / DROP TABLE should trigger PGM401
        let pgm401_usql: Vec<_> = findings
            .iter()
            .filter(|f| f.rule_id.as_str() == "PGM401")
            .collect();
        assert_eq!(
            pgm401_usql.len(),
            2,
            "Expected exactly 2 PGM401 findings (DROP INDEX + DROP TABLE without IF EXISTS).\n\
         The IF EXISTS variants must NOT fire.\nAll findings: {:?}",
            findings
                .iter()
                .map(|f| format!("{}: {}", f.rule_id, f.message))
                .collect::<Vec<_>>()
        );

        // TRUNCATE TABLE event_log CASCADE should trigger PGM203 + PGM204
        let pgm203_usql: Vec<_> = findings
            .iter()
            .filter(|f| f.rule_id.as_str() == "PGM203")
            .collect();
        assert_eq!(
            pgm203_usql.len(),
            1,
            "Expected exactly 1 PGM203 finding (TRUNCATE TABLE on existing table).\nAll findings: {:?}",
            findings
                .iter()
                .map(|f| format!("{}: {}", f.rule_id, f.message))
                .collect::<Vec<_>>()
        );
        let pgm204_usql: Vec<_> = findings
            .iter()
            .filter(|f| f.rule_id.as_str() == "PGM204")
            .collect();
        assert_eq!(
            pgm204_usql.len(),
            1,
            "Expected exactly 1 PGM204 finding (TRUNCATE TABLE CASCADE on existing table).\nAll findings: {:?}",
            findings
                .iter()
                .map(|f| format!("{}: {}", f.rule_id, f.message))
                .collect::<Vec<_>>()
        );

        insta::assert_yaml_snapshot!(findings, {
            "[].file" => insta::dynamic_redaction(|value, _path| {
                let s = value.as_str().unwrap();
                let filename = std::path::Path::new(s).file_name().unwrap().to_str().unwrap();
                filename.to_string()
            })
        });
    }

    fn lint_bridge_multi_schema(changed_ids: &[&str]) -> Vec<Finding> {
        let master_xml = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/repos/liquibase-multi-schema/changelog/master.xml");
        let base_dir = master_xml.parent().unwrap();

        let loader = BridgeLoader::new(bridge_jar_path());
        let mut raw_units = loader
            .load(&master_xml)
            .expect("Failed to load multi-schema via bridge");
        resolve_source_paths(&mut raw_units, base_dir);

        lint_loaded_units(raw_units, changed_ids)
    }

    #[test]
    fn test_bridge_multi_schema_all_findings() {
        let mut findings = lint_bridge_multi_schema(&[]);
        sort_findings(&mut findings);
        let findings = common::normalize_findings(findings, "liquibase-multi-schema");
        insta::assert_yaml_snapshot!(findings);
    }

    fn lint_updatesql_multi_schema(changed_ids: &[&str]) -> Vec<Finding> {
        let master_xml = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/repos/liquibase-multi-schema/changelog/master.xml");
        let base_dir = master_xml.parent().unwrap();

        let loader = UpdateSqlLoader::new(liquibase_binary_path());
        let mut raw_units = loader
            .load(&master_xml)
            .expect("Failed to load multi-schema via update-sql");
        resolve_source_paths(&mut raw_units, base_dir);

        lint_loaded_units(raw_units, changed_ids)
    }

    #[test]
    fn test_updatesql_multi_schema_all_findings() {
        let mut findings = lint_updatesql_multi_schema(&[]);
        sort_findings(&mut findings);
        let findings = common::normalize_findings(findings, "liquibase-multi-schema");
        insta::assert_yaml_snapshot!(findings);
    }

    // --- Fresh repo tests (all changesets changed, no prior history) ---

    /// Like [`lint_loaded_units`] but matches on `source_file` path (suffix match)
    /// instead of changeset ID, mirroring how `main.rs` determines changed files.
    fn lint_loaded_units_by_file(
        raw_units: Vec<RawMigrationUnit>,
        changed_files: &[&str],
    ) -> Vec<Finding> {
        let units = normalize::resolve_units(
            raw_units
                .into_iter()
                .map(|r| r.into_migration_unit())
                .collect(),
            "public",
        );

        let all_rules: Vec<RuleId> = RuleId::lint_rules().collect();

        let mut pipeline = LintPipeline::new();
        let mut all_findings: Vec<Finding> = Vec::new();

        for (index, unit) in units.iter().enumerate() {
            let is_changed = changed_files.is_empty()
                || changed_files
                    .iter()
                    .any(|cf| unit.source_file.ends_with(cf));

            if is_changed {
                let mut unit_findings = pipeline.lint(unit, &units[index + 1..], &all_rules);

                let source = std::fs::read_to_string(&unit.source_file).unwrap_or_default();
                let suppressions = parse_suppressions(&source);
                let scope = SuppressionScope::of_unit(&source, unit.source_line_offset);
                unit_findings
                    .retain(|f| !suppressions.is_suppressed_in(f.rule_id, f.start_line, &scope));

                all_findings.extend(unit_findings);
            } else {
                pipeline.replay(unit);
            }
        }

        all_findings
    }

    fn load_bridge_fresh() -> Vec<RawMigrationUnit> {
        let master_xml = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/repos/liquibase-fresh/changelog/master.xml");
        let base_dir = master_xml.parent().unwrap();

        let loader = BridgeLoader::new(bridge_jar_path());
        let mut raw_units = loader
            .load(&master_xml)
            .expect("Failed to load fresh repo via bridge");
        resolve_source_paths(&mut raw_units, base_dir);
        raw_units
    }

    fn lint_bridge_fresh(changed_ids: &[&str]) -> Vec<Finding> {
        lint_loaded_units(load_bridge_fresh(), changed_ids)
    }

    /// Fresh Liquibase repo where every changeset is "changed" (first PR).
    /// The pipeline starts with an empty catalog. DDL-safety rules like PGM001
    /// must not fire because every table is brand new.
    ///
    /// PGM402 (missing IF NOT EXISTS) is expected because Liquibase-generated
    /// SQL does not include IF NOT EXISTS guards.
    #[test]
    fn test_bridge_fresh_repo_all_changesets_changed() {
        let findings = lint_bridge_fresh(&["001-create-users", "001-create-orders"]);

        let rule_ids: HashSet<&str> = findings.iter().map(|f| f.rule_id.as_str()).collect();

        // DDL-safety rules must NOT fire — all tables are brand new.
        assert!(
            !rule_ids.contains("PGM001"),
            "PGM001 should not fire on a fresh repo. Got:\n  {}",
            common::format_findings(&findings)
        );
        assert!(
            !rule_ids.contains("PGM002"),
            "PGM002 should not fire on a fresh repo. Got:\n  {}",
            common::format_findings(&findings)
        );

        // Only PGM402 (missing IF NOT EXISTS) should fire — expected for
        // Liquibase-generated SQL.
        let non_402: Vec<_> = findings
            .iter()
            .filter(|f| f.rule_id.as_str() != "PGM402")
            .collect();
        assert!(
            non_402.is_empty(),
            "Only PGM402 should fire on a clean fresh repo, but also got:\n  {}",
            non_402
                .iter()
                .map(|f| format!("{} {} (line {})", f.rule_id, f.message, f.start_line))
                .collect::<Vec<_>>()
                .join("\n  ")
        );
    }

    #[test]
    fn test_bridge_suppress_comment_above_a_wrapped_changeset_covers_all_its_statements() {
        let findings = lint_bridge_fresh(&[]);

        let pgm402_messages: Vec<&str> = findings
            .iter()
            .filter(|f| f.rule_id == RuleId::Pgm402)
            .map(|f| f.message.as_str())
            .collect();

        assert!(
            pgm402_messages.iter().any(|m| m.contains("users")),
            "PGM402 should fire for the users changeset, which has no suppress comment. Got:\n  {}",
            common::format_findings(&findings)
        );
        assert!(
            !pgm402_messages.iter().any(|m| m.contains("orders")),
            "PGM402 should be suppressed for both statements of the orders changeset. Got:\n  {}",
            common::format_findings(&findings)
        );
    }

    /// master.xml in --changed-files should be a no-op: the bridge maps
    /// every changeset to its actual XML file, not the master changelog.
    /// Including master.xml must not cause extra findings or panics.
    #[test]
    fn test_bridge_fresh_repo_master_xml_in_changed_files_is_noop() {
        let raw_units = load_bridge_fresh();

        // Sanity: no unit should have master.xml as its source file.
        assert!(
            raw_units
                .iter()
                .all(|u| !u.source_file.ends_with("master.xml")),
            "No changeset should map to master.xml, but found: {:?}",
            raw_units
                .iter()
                .map(|u| u.source_file.display().to_string())
                .collect::<Vec<_>>()
        );

        // With only master.xml as "changed", nothing should be linted.
        let findings = lint_loaded_units_by_file(raw_units, &["master.xml"]);
        assert!(
            findings.is_empty(),
            "master.xml in changed files should produce 0 findings, got:\n  {}",
            findings
                .iter()
                .map(|f| format!("{} {} (line {})", f.rule_id, f.message, f.start_line))
                .collect::<Vec<_>>()
                .join("\n  ")
        );
    }

    fn rollback_fixture_changelog() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/repos/liquibase-rollback/changelog/master.xml")
    }

    // 001-rollback-without-changes holds only a <rollback>, so it has no unit.
    const FORWARD_KEYWORDS_BY_ROLLBACK_FIXTURE_CHANGESET: [(&str, &str); 6] = [
        ("001-create-widgets", "CREATE TABLE"),
        ("001-index-widgets-name", "CREATE INDEX"),
        ("001-add-widgets-note", "ALTER TABLE"),
        ("001-add-widgets-price", "ALTER TABLE"),
        ("001-create-gadgets", "CREATE TABLE"),
        ("001-drop-gadgets", "DROP TABLE"),
    ];

    fn assert_units_hold_only_forward_sql(raw_units: Vec<RawMigrationUnit>) {
        let ids: Vec<&str> = raw_units.iter().map(|u| u.id.as_str()).collect();
        let forward_ids: Vec<&str> = FORWARD_KEYWORDS_BY_ROLLBACK_FIXTURE_CHANGESET
            .iter()
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(ids, forward_ids);

        for (unit, (id, forward_keywords)) in raw_units
            .into_iter()
            .zip(FORWARD_KEYWORDS_BY_ROLLBACK_FIXTURE_CHANGESET)
        {
            let sql = unit.sql.clone();
            assert!(
                !sql.contains("rollback_only"),
                "{id} holds rollback SQL:\n{sql}"
            );
            assert!(
                sql.starts_with(forward_keywords),
                "{id} should start with {forward_keywords}:\n{sql}"
            );
            let statements = unit.into_migration_unit().statements;
            assert_eq!(
                statements.len(),
                1,
                "{id} should hold only its forward statement:\n{sql}"
            );
            assert!(
                !matches!(statements[0].node, IrNode::Unparseable { .. }),
                "{id} should parse:\n{sql}"
            );
        }
    }

    #[test]
    fn test_bridge_units_hold_no_rollback_sql() {
        let raw_units = BridgeLoader::new(bridge_jar_path())
            .load(&rollback_fixture_changelog())
            .expect("Failed to load rollback fixture via bridge");

        assert_units_hold_only_forward_sql(raw_units);
    }

    #[test]
    fn test_updatesql_units_hold_no_rollback_sql() {
        let raw_units = UpdateSqlLoader::new(liquibase_binary_path())
            .load(&rollback_fixture_changelog())
            .expect("Failed to load rollback fixture via update-sql");

        assert_units_hold_only_forward_sql(raw_units);
    }
}
