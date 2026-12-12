#![doc = include_str!("docs/pgm403.md")]

use crate::catalog::replay::map_with_state_before_if_needed;
use crate::parser::ir::{CreateTable, IrNode, Located};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str =
    "CREATE TABLE IF NOT EXISTS for already-existing table is a misleading no-op";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm403.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Minor;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    map_with_state_before_if_needed(
        ctx.catalog_before,
        statements,
        |node| guarded_create_table(node).is_some(),
        |state, stmt| {
            let ct = guarded_create_table(&stmt.node)?;
            state.has_table(ct.name.relation()).then(|| {
                rule.make_finding(
                    format!(
                        "CREATE TABLE IF NOT EXISTS '{}' is a no-op \u{2014} the table already \
                         exists in the migration history. The definition in this statement is \
                         silently ignored by PostgreSQL. If the column definitions differ from \
                         the actual table state, this migration is misleading.",
                        ct.name.display_name()
                    ),
                    ctx.file,
                    &stmt.span,
                )
            })
        },
    )
    .into_iter()
    .flatten()
    .collect()
}

fn guarded_create_table(node: &IrNode) -> Option<&CreateTable> {
    match node {
        IrNode::CreateTable(ct) if ct.if_not_exists => Some(ct),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::catalog::builder::CatalogBuilder;
    use crate::parser::ir::*;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{lint_ctx, located};

    #[test]
    fn fires_when_table_exists_in_catalog_before() {
        let before = CatalogBuilder::new()
            .table("public.customers", |t| {
                t.column("id", "bigint", false).pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/010.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::qualified("public", "customers"))
                .with_if_not_exists(true),
        ))];

        let findings = RuleId::Pgm403.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn no_finding_when_table_does_not_exist() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("orders")).with_if_not_exists(true),
        ))];

        let findings = RuleId::Pgm403.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn no_finding_without_if_not_exists() {
        let before = CatalogBuilder::new()
            .table("public.customers", |t| {
                t.column("id", "bigint", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/010.sql");

        // CREATE TABLE without IF NOT EXISTS — PGM403 should not fire
        // (this would be caught by PGM402 instead)
        let stmts = vec![located(IrNode::CreateTable(CreateTable::test(
            QualifiedName::qualified("public", "customers"),
        )))];

        let findings = RuleId::Pgm403.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[rstest::rstest]
    #[case::dropped_earlier_in_the_file(
        "DROP TABLE old_cache;
         CREATE TABLE IF NOT EXISTS old_cache (id bigint PRIMARY KEY, v text);",
        0
    )]
    #[case::renamed_away_earlier_in_the_file(
        "ALTER TABLE old_cache RENAME TO older_cache;
         CREATE TABLE IF NOT EXISTS old_cache (id bigint PRIMARY KEY, v text);",
        0
    )]
    #[case::dropped_later_in_the_file(
        "CREATE TABLE IF NOT EXISTS old_cache (id bigint PRIMARY KEY, v text);
         DROP TABLE old_cache;",
        1
    )]
    #[case::created_earlier_in_the_file(
        "CREATE TABLE sessions (id bigint PRIMARY KEY);
         CREATE TABLE IF NOT EXISTS sessions (id bigint PRIMARY KEY, v text);",
        1
    )]
    #[case::created_twice_with_the_guard(
        "CREATE TABLE IF NOT EXISTS sessions (id bigint PRIMARY KEY);
         CREATE TABLE IF NOT EXISTS sessions (id bigint PRIMARY KEY, v text);",
        1
    )]
    fn judges_against_the_schema_just_before_the_statement(
        #[case] change: &str,
        #[case] expected_findings: usize,
    ) {
        let findings = crate::rules::test_helpers::findings_for_change(
            RuleId::Pgm403,
            "CREATE TABLE old_cache (id bigint PRIMARY KEY);",
            change,
        );
        assert_eq!(findings.len(), expected_findings, "got {findings:?}");
    }
}
