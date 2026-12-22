#![doc = include_str!("docs/pgm022.md")]

use crate::message::{Code, code, finding_message};
use crate::parser::ir::{IrNode, Located, ReindexObjectKind, ReindexTarget};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "Missing CONCURRENTLY on REINDEX";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm022.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Critical;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let mut findings = Vec::new();

    for stmt in statements {
        if let IrNode::Reindex(ref r) = stmt.node {
            if r.concurrent {
                continue;
            }

            let target_display = match &r.target {
                ReindexTarget::Relation(name) => name.display_name().to_string(),
                ReindexTarget::Named(name) => name.clone(),
            };

            let blocked = match r.kind {
                ReindexObjectKind::Index => {
                    "writes and nearly all reads on its table until its transaction ends"
                }
                ReindexObjectKind::Table => {
                    "writes and nearly all reads on the table until its transaction ends"
                }
                ReindexObjectKind::Schema
                | ReindexObjectKind::Database
                | ReindexObjectKind::System => {
                    "writes and nearly all reads on each table while it rebuilds that table's indexes"
                }
            };

            findings.push(rule.make_finding(
                finding_message!(
                    "`REINDEX {kind}` '{target_display}' blocks {blocked}. Use `REINDEX {kind} \
                     CONCURRENTLY` '{target_display}'.",
                    kind = keyword_of(r.kind),
                    target_display,
                    blocked
                ),
                ctx.file,
                &stmt.span,
            ));
        }
    }

    findings
}

/// The keyword of `kind`, as `REINDEX` takes it and as its `Display` writes it.
fn keyword_of(kind: ReindexObjectKind) -> Code {
    match kind {
        ReindexObjectKind::Table => code!("TABLE"),
        ReindexObjectKind::Index => code!("INDEX"),
        ReindexObjectKind::Schema => code!("SCHEMA"),
        ReindexObjectKind::Database => code!("DATABASE"),
        ReindexObjectKind::System => code!("SYSTEM"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::parser::ir::*;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{lint_ctx, located};

    #[rstest::rstest]
    #[case(ReindexObjectKind::Table)]
    #[case(ReindexObjectKind::Index)]
    #[case(ReindexObjectKind::Schema)]
    #[case(ReindexObjectKind::Database)]
    #[case(ReindexObjectKind::System)]
    fn the_keyword_of_a_kind_is_what_the_kind_is_displayed_as(#[case] kind: ReindexObjectKind) {
        let keyword = finding_message!("`{keyword}`", keyword = keyword_of(kind));

        assert_eq!(keyword, kind.to_string());
    }

    #[test]
    fn reindex_table_without_concurrently_fires() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/010.sql");

        let stmts = vec![located(
            Reindex::test_table(QualifiedName::unqualified("orders")).into(),
        )];

        let findings = RuleId::Pgm022.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn reindex_concurrently_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/010.sql");

        let stmts = vec![located(
            Reindex::test_table(QualifiedName::unqualified("orders"))
                .with_concurrent()
                .into(),
        )];

        let findings = RuleId::Pgm022.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn all_reindex_kinds_fire_without_concurrently() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/010.sql");

        let cases: Vec<(&str, IrNode<_>)> = vec![
            (
                "INDEX",
                Reindex::test_index(QualifiedName::unqualified("idx_foo")).into(),
            ),
            ("SCHEMA", Reindex::test_schema("public").into()),
            ("DATABASE", Reindex::test_database("mydb").into()),
        ];

        for (kind_label, node) in cases {
            let stmts = vec![located(node)];
            let findings = RuleId::Pgm022.check(&stmts, &ctx);
            assert_eq!(
                findings.len(),
                1,
                "REINDEX {kind_label} should produce exactly one finding",
            );
            assert!(
                findings[0]
                    .message
                    .as_str()
                    .contains(&format!("REINDEX {kind_label}")),
                "message should mention REINDEX {kind_label}, got: {}",
                findings[0].message.as_str(),
            );
        }
    }

    #[test]
    fn message_names_what_each_reindex_kind_blocks() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/010.sql");

        let stmts = vec![
            located(Reindex::test_index(QualifiedName::unqualified("idx_foo")).into()),
            located(Reindex::test_table(QualifiedName::unqualified("orders")).into()),
            located(Reindex::test_schema("public").into()),
        ];

        let messages: Vec<String> = RuleId::Pgm022
            .check(&stmts, &ctx)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect();
        insta::assert_yaml_snapshot!(messages);
    }

    #[test]
    fn reindex_schema_qualified_fires() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/010.sql");

        let stmts = vec![located(
            Reindex::test_table(QualifiedName::qualified("myschema", "orders")).into(),
        )];

        let findings = RuleId::Pgm022.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert!(
            findings[0].message.as_str().contains("myschema.orders"),
            "message should include schema-qualified name, got: {}",
            findings[0].message.as_str(),
        );
    }
}
