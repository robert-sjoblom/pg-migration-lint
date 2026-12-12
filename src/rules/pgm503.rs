#![doc = include_str!("docs/pgm503.md")]

use crate::parser::ir::{IrNode, Located, TablePersistence};
use crate::rules::tables_after_unit::TablesAfterUnit;
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "UNIQUE NOT NULL used instead of PRIMARY KEY";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm503.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Info;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    let tables_after_unit = TablesAfterUnit::new(ctx, statements);

    for (statement_index, stmt) in statements.iter().enumerate() {
        if let IrNode::CreateTable(ref ct) = stmt.node {
            // Skip temporary tables.
            if ct.persistence == TablePersistence::Temporary {
                continue;
            }

            let name_after_unit =
                tables_after_unit.name_after_unit(statement_index, ct.name.relation());
            let table_key = name_after_unit.as_ref().unwrap_or(ct.name.relation());

            // Partition children inherit PK from their parent.
            if ctx.partition_child_inherits_pk(ct.partition_of.as_ref(), table_key) {
                continue;
            }
            let table_state = name_after_unit
                .as_ref()
                .and_then(|table| ctx.catalog_after.get_table(table));

            let has_pk = table_state.map(|t| t.has_primary_key).unwrap_or(false);

            if !has_pk {
                let has_unique_not_null = table_state
                    .map(|t| t.has_unique_not_null())
                    .unwrap_or(false);

                if has_unique_not_null {
                    findings.push(rule.make_finding(
                        format!(
                            "Table '{}' uses UNIQUE NOT NULL instead of PRIMARY KEY. \
                                 Functionally equivalent but PRIMARY KEY is conventional \
                                 and more explicit.",
                            ct.name.display_name()
                        ),
                        ctx.file,
                        &stmt.span,
                    ));
                }
            }
        }
    }

    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::catalog::builder::CatalogBuilder;
    use crate::parser::ir::*;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::*;
    use rstest::rstest;

    #[rstest]
    #[case::table_level_not_null(
        "CREATE TABLE users (email text, UNIQUE (email), NOT NULL email);",
        &["Table 'users' uses UNIQUE NOT NULL instead of PRIMARY KEY. Functionally equivalent \
           but PRIMARY KEY is conventional and more explicit."]
    )]
    #[case::nullable("CREATE TABLE users (email text, UNIQUE (email));", &[])]
    fn table_level_not_null_counts_as_not_null(#[case] sql: &str, #[case] expected: &[&str]) {
        let before = Catalog::new();
        let stmts = normalized(parse_sql(sql));
        let after = replayed(&before, &stmts);
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["users"]);

        let messages: Vec<String> = RuleId::Pgm503
            .check(&stmts, &ctx)
            .into_iter()
            .map(|finding| finding.message)
            .collect();
        assert_eq!(messages, expected);
    }

    #[test]
    fn test_unique_not_null_no_pk_fires() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("users", |t| {
                t.column("email", "text", false)
                    .column("name", "text", true)
                    .unique("uk_email", &["email"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("users"))
                .with_columns(vec![
                    ColumnDef::test("email", "text").with_nullable(false),
                    ColumnDef::test("name", "text"),
                ])
                .with_constraints(vec![TableConstraint::Unique {
                    name: Some("uk_email".to_string()),
                    columns: vec!["email".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }]),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_unique_index_not_null_no_pk_fires() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("users", |t| {
                t.column("email", "text", false)
                    .column("name", "text", true)
                    .index("idx_email_unique", &["email"], true);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("users")).with_columns(vec![
                ColumnDef::test("email", "text").with_nullable(false),
                ColumnDef::test("name", "text"),
            ]),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_with_pk_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("users", |t| {
                t.column("id", "integer", false)
                    .column("email", "text", false)
                    .pk(&["id"])
                    .unique("uk_email", &["email"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("users"))
                .with_columns(vec![
                    ColumnDef::test("id", "integer")
                        .with_nullable(false)
                        .with_inline_pk(),
                    ColumnDef::test("email", "text").with_nullable(false),
                ])
                .with_constraints(vec![
                    TableConstraint::PrimaryKey {
                        name: None,
                        columns: vec!["id".to_string()],
                        include_columns: vec![],
                        using_index: None,
                    },
                    TableConstraint::Unique {
                        name: Some("uk_email".to_string()),
                        columns: vec!["email".to_string()],
                        include_columns: vec![],
                        using_index: None,
                    },
                ]),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_partition_child_parent_has_pk_suppressed() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("parent", |t| {
                t.column("email", "text", false)
                    .pk(&["email"])
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["email"]);
            })
            .table("child", |t| {
                t.column("email", "text", false)
                    .unique("uk_email", &["email"])
                    .partition_of("parent");
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("child"))
                .with_columns(vec![ColumnDef::test("email", "text").with_nullable(false)])
                .with_constraints(vec![TableConstraint::Unique {
                    name: Some("uk_email".to_string()),
                    columns: vec!["email".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }])
                .with_partition_of(QualifiedName::unqualified("parent")),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_partition_child_parent_no_pk_fires() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("parent", |t| {
                t.column("email", "text", false)
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["email"]);
            })
            .table("child", |t| {
                t.column("email", "text", false)
                    .unique("uk_email", &["email"])
                    .partition_of("parent");
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("child"))
                .with_columns(vec![ColumnDef::test("email", "text").with_nullable(false)])
                .with_constraints(vec![TableConstraint::Unique {
                    name: Some("uk_email".to_string()),
                    columns: vec!["email".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }])
                .with_partition_of(QualifiedName::unqualified("parent")),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "Should fire when parent lacks PK");
    }

    #[test]
    fn test_partition_child_parent_not_in_catalog_suppressed() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("child", |t| {
                t.column("email", "text", false)
                    .unique("uk_email", &["email"])
                    .partition_of("unknown_parent");
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("child"))
                .with_columns(vec![ColumnDef::test("email", "text").with_nullable(false)])
                .with_constraints(vec![TableConstraint::Unique {
                    name: Some("uk_email".to_string()),
                    columns: vec!["email".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }])
                .with_partition_of(QualifiedName::unqualified("unknown_parent")),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_attach_partition_parent_has_pk_suppressed() {
        // Table created without PARTITION OF, but ATTACHed as partition.
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("parent", |t| {
                t.column("email", "text", false)
                    .pk(&["email"])
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["email"]);
            })
            .table("child", |t| {
                t.column("email", "text", false)
                    .unique("uk_email", &["email"])
                    .partition_of("parent");
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        // IR has no partition_of — the table was ATTACHed, not created with PARTITION OF.
        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("child"))
                .with_columns(vec![ColumnDef::test("email", "text").with_nullable(false)])
                .with_constraints(vec![TableConstraint::Unique {
                    name: Some("uk_email".to_string()),
                    columns: vec!["email".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }]),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "ATTACH PARTITION child with parent PK should be suppressed"
        );
    }

    #[test]
    fn test_partitioned_parent_unique_not_null_no_pk_fires() {
        // Partitioned parent with UNIQUE NOT NULL but no PK — PGM503 fires.
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("parent", |t| {
                t.column("email", "text", false)
                    .unique("uk_email", &["email"])
                    .partitioned_by(crate::parser::ir::PartitionStrategy::Range, &["email"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("parent"))
                .with_columns(vec![ColumnDef::test("email", "text").with_nullable(false)])
                .with_constraints(vec![TableConstraint::Unique {
                    name: Some("uk_email".to_string()),
                    columns: vec!["email".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }])
                .with_partition_by(
                    crate::parser::ir::PartitionStrategy::Range,
                    vec!["email".to_string()],
                ),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "Partitioned parent with UNIQUE NOT NULL but no PK should fire PGM503"
        );
    }

    #[test]
    fn test_drop_not_null_disqualifies_unique_not_null() {
        // CREATE TABLE has UNIQUE NOT NULL in IR, but a subsequent DROP NOT NULL
        // made the column nullable. catalog_after reflects nullable column,
        // so has_unique_not_null() returns false and PGM503 should NOT fire.
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("settings", |t| {
                t.column("key", "text", true) // nullable after DROP NOT NULL
                    .column("value", "text", true)
                    .unique("uq_key", &["key"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("settings"))
                .with_columns(vec![
                    ColumnDef::test("key", "text").with_nullable(false),
                    ColumnDef::test("value", "text"),
                ])
                .with_constraints(vec![TableConstraint::Unique {
                    name: Some("uq_key".to_string()),
                    columns: vec!["key".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }]),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "PGM503 should NOT fire after DROP NOT NULL made the UNIQUE column nullable"
        );
    }

    #[test]
    fn test_partial_unique_not_null_does_not_trigger_pgm503() {
        let before = Catalog::new();
        // Table has partial unique index on NOT NULL column — should NOT trigger PGM503
        // because partial indexes don't count as PK substitutes.
        let after = CatalogBuilder::new()
            .table("users", |t| {
                t.column("email", "text", false)
                    .column("name", "text", true)
                    .partial_index("idx_email_unique", &["email"], true, "deleted_at IS NULL");
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("users")).with_columns(vec![
                ColumnDef::test("email", "text").with_nullable(false),
                ColumnDef::test("name", "text"),
            ]),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "Partial unique index should NOT trigger PGM503"
        );
    }

    #[test]
    fn test_non_btree_unique_index_not_null_no_finding() {
        // A non-btree (hash) unique index on a NOT NULL column should NOT
        // trigger PGM503, because only btree unique indexes count as PK substitutes.
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("users", |t| {
                t.column("email", "text", false).index_with_method(
                    "idx_email_hash",
                    &["email"],
                    true,
                    "hash",
                );
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("users"))
                .with_columns(vec![ColumnDef::test("email", "text").with_nullable(false)]),
        ))];

        let findings = RuleId::Pgm503.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "Non-btree unique index should NOT trigger PGM503"
        );
    }
}
