#![doc = include_str!("docs/pgm301.md")]

use crate::parser::ir::{InsertSource, IrNode, Located};
use crate::rules::{Finding, LintContext, Rule, Severity, existing_table_check};

pub(super) const DESCRIPTION: &str = "INSERT INTO existing table in migration";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm301.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Info;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    existing_table_check::check_existing_table(statements, ctx, rule, |node| {
        let IrNode::InsertInto(ii) = node else {
            return None;
        };
        let statement = match ii.source {
            InsertSource::Insert => "INSERT INTO",
            InsertSource::Merge => "MERGE with an INSERT action on",
            InsertSource::CopyFrom => "COPY ... FROM into",
        };
        Some((
            &ii.table_name,
            format!(
                "{statement} existing table '{}' in a migration. \
                 Ensure this is intentional seed data and that row volume is bounded.",
                ii.table_name.display_name()
            ),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::catalog::builder::CatalogBuilder;
    use crate::parser::ir::*;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{lint_ctx, located};

    fn rule_id() -> RuleId {
        RuleId::Pgm301
    }

    #[test]
    fn test_insert_existing_table_fires() {
        let before = CatalogBuilder::new()
            .table("config", |t| {
                t.column("key", "text", false)
                    .column("value", "text", true)
                    .pk(&["key"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/005.sql");

        let stmts = vec![located(
            InsertInto::test(QualifiedName::unqualified("config")).into(),
        )];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_insert_new_table_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("config", |t| {
                t.column("key", "text", false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["config"]);

        let stmts = vec![located(
            InsertInto::test(QualifiedName::unqualified("config")).into(),
        )];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_insert_nonexistent_table_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(
            InsertInto::test(QualifiedName::unqualified("config")).into(),
        )];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[rstest::rstest]
    #[case::merge_insert_action(
        "MERGE INTO orders o USING staged s ON o.id = s.id WHEN NOT MATCHED THEN INSERT (id) VALUES (s.id);",
        &["MERGE with an INSERT action on existing table 'orders' in a migration. Ensure this is intentional seed data and that row volume is bounded."]
    )]
    #[case::merge_without_insert_action(
        "MERGE INTO orders o USING staged s ON o.id = s.id WHEN MATCHED THEN DELETE;",
        &[]
    )]
    #[case::copy_from(
        "COPY orders FROM '/data/orders.csv';",
        &["COPY ... FROM into existing table 'orders' in a migration. Ensure this is intentional seed data and that row volume is bounded."]
    )]
    #[case::copy_to("COPY orders TO '/data/orders.csv';", &[])]
    #[case::insert_in_with(
        "WITH logged AS (INSERT INTO orders (id) VALUES (1) RETURNING id) SELECT * FROM logged;",
        &["INSERT INTO existing table 'orders' in a migration. Ensure this is intentional seed data and that row volume is bounded."]
    )]
    #[case::copy_into_a_table_the_change_creates(
        "CREATE TABLE imported (id bigint PRIMARY KEY); COPY imported FROM '/data/imported.csv';",
        &[]
    )]
    fn test_other_statements_that_insert_rows(#[case] change: &str, #[case] expected: &[&str]) {
        let messages = crate::rules::test_helpers::messages_for_change(
            RuleId::Pgm301,
            "CREATE TABLE orders (id bigint PRIMARY KEY, status text);
             CREATE TABLE staged (id bigint PRIMARY KEY, status text);",
            change,
        );
        assert_eq!(messages, expected);
    }
}
