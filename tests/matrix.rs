//! Matrix interaction tests
//!
//! These tests verify that rules behave correctly in combination — when
//! multiple rules could potentially fire on the same SQL, the correct
//! subset actually fires.

use pg_migration_lint::catalog::Catalog;
use pg_migration_lint::catalog::builder::{CatalogBuilder, rel};
use pg_migration_lint::parser::ir::*;
use pg_migration_lint::{RelationName, rules::*};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

fn make_ctx<'a>(
    before: &'a Catalog,
    after: &'a Catalog,
    file: &'a std::path::Path,
    created: &'a HashSet<RelationName>,
) -> LintContext<'a> {
    LintContext {
        catalog_before: before,
        catalog_after: after,
        tables_created_in_change: created,
        run_in_transaction: true,
        is_down: false,
        pgm027_enabled: true,
        file,
    }
}

fn located(node: IrNode) -> Located<IrNode> {
    Located {
        node,
        span: SourceSpan {
            start_line: 1,
            end_line: 1,
            start_offset: 0,
            end_offset: 0,
        },
    }
}

/// Run selected rules by ID and return findings sorted by rule_id.
fn run_selected_rules(
    stmts: &[Located<IrNode>],
    ctx: &LintContext<'_>,
    rule_ids: &[&str],
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for id in RuleId::lint_rules() {
        if rule_ids.contains(&id.as_str()) {
            findings.extend(id.check(stmts, ctx));
        }
    }
    findings.sort_by_key(|a| a.rule_id);
    findings
}

#[test]
fn test_matrix_add_column_not_null_with_volatile_default() {
    let before = CatalogBuilder::new()
        .table("orders", |t| {
            t.column("id", "integer", false).pk(&["id"]);
        })
        .build();
    let after = before.clone();
    let file = PathBuf::from("migrations/002.sql");
    let created = HashSet::new();
    let ctx = make_ctx(&before, &after, &file, &created);

    // Use gen_random_uuid() which is truly volatile (not now() which is STABLE)
    let stmts = vec![located(IrNode::AlterTable(AlterTable {
        name: QualifiedName::unqualified("orders").resolve("public"),
        actions: vec![AlterTableAction::AddColumn(ColumnDef {
            name: "token".to_string(),
            type_name: TypeName::simple("uuid"),
            nullable: false,
            default_expr: Some(DefaultExpr::FunctionCall {
                name: "gen_random_uuid".to_string(),
                args: vec![],
            }),
            is_inline_pk: false,
            is_serial: false,
            generated: None,
        })],
    }))];

    let findings = run_selected_rules(&stmts, &ctx, &["PGM006", "PGM008"]);
    insta::assert_yaml_snapshot!(findings);
}

#[test]
fn test_matrix_add_column_not_null_without_default() {
    let before = CatalogBuilder::new()
        .table("orders", |t| {
            t.column("id", "integer", false).pk(&["id"]);
        })
        .build();
    let after = before.clone();
    let file = PathBuf::from("migrations/002.sql");
    let created = HashSet::new();
    let ctx = make_ctx(&before, &after, &file, &created);

    let stmts = vec![located(IrNode::AlterTable(AlterTable {
        name: QualifiedName::unqualified("orders").resolve("public"),
        actions: vec![AlterTableAction::AddColumn(ColumnDef {
            name: "status".to_string(),
            type_name: TypeName::simple("text"),
            nullable: false,
            default_expr: None,
            is_inline_pk: false,
            is_serial: false,
            generated: None,
        })],
    }))];

    let findings = run_selected_rules(&stmts, &ctx, &["PGM006", "PGM008"]);
    insta::assert_yaml_snapshot!(findings);
}

#[test]
fn test_matrix_create_index_concurrent_in_transaction() {
    let before = CatalogBuilder::new()
        .table("orders", |t| {
            t.column("id", "integer", false).pk(&["id"]);
        })
        .build();
    let after = before.clone();
    let file = PathBuf::from("migrations/002.sql");
    let created = HashSet::new();
    // run_in_transaction = true (default from make_ctx)
    let ctx = make_ctx(&before, &after, &file, &created);

    let stmts = vec![located(IrNode::CreateIndex(CreateIndex {
        index_name: Some("idx_orders_status".to_string()),
        table_name: QualifiedName::unqualified("orders").resolve("public"),
        columns: vec![IndexColumn::Column("status".to_string())],
        include_columns: vec![],
        unique: false,
        concurrent: true,
        if_not_exists: false,
        where_clause: None,
        only: false,
        access_method: pg_migration_lint::catalog::types::IndexState::DEFAULT_ACCESS_METHOD
            .to_string(),
    }))];

    let findings = run_selected_rules(&stmts, &ctx, &["PGM001", "PGM003"]);
    insta::assert_yaml_snapshot!(findings);
}

#[test]
fn test_matrix_create_index_non_concurrent_in_transaction() {
    let before = CatalogBuilder::new()
        .table("orders", |t| {
            t.column("id", "integer", false).pk(&["id"]);
        })
        .build();
    let after = before.clone();
    let file = PathBuf::from("migrations/002.sql");
    let created = HashSet::new();
    let ctx = make_ctx(&before, &after, &file, &created);

    let stmts = vec![located(IrNode::CreateIndex(CreateIndex {
        index_name: Some("idx_orders_status".to_string()),
        table_name: QualifiedName::unqualified("orders").resolve("public"),
        columns: vec![IndexColumn::Column("status".to_string())],
        include_columns: vec![],
        unique: false,
        concurrent: false,
        if_not_exists: false,
        where_clause: None,
        only: false,
        access_method: pg_migration_lint::catalog::types::IndexState::DEFAULT_ACCESS_METHOD
            .to_string(),
    }))];

    let findings = run_selected_rules(&stmts, &ctx, &["PGM001", "PGM003"]);
    insta::assert_yaml_snapshot!(findings);
}

#[test]
fn test_matrix_create_table_no_pk_with_fk_no_index() {
    let before = Catalog::new();
    // catalog_after: table exists with FK but no PK and no covering index
    let after = CatalogBuilder::new()
        .table("customers", |t| {
            t.column("id", "integer", false).pk(&["id"]);
        })
        .table("orders", |t| {
            t.column("order_id", "integer", false)
                .column("customer_id", "integer", false)
                .fk("fk_customer", &["customer_id"], "customers", &["id"]);
            // No pk, no index on customer_id
        })
        .build();
    let file = PathBuf::from("migrations/001.sql");
    let mut created = HashSet::new();
    created.insert(rel("orders"));
    let ctx = make_ctx(&before, &after, &file, &created);

    let stmts = vec![located(IrNode::CreateTable(CreateTable {
        name: QualifiedName::unqualified("orders").resolve("public"),
        columns: vec![
            ColumnDef {
                name: "order_id".to_string(),
                type_name: TypeName::simple("integer"),
                nullable: false,
                default_expr: None,
                is_inline_pk: false,
                is_serial: false,
                generated: None,
            },
            ColumnDef {
                name: "customer_id".to_string(),
                type_name: TypeName::simple("integer"),
                nullable: false,
                default_expr: None,
                is_inline_pk: false,
                is_serial: false,
                generated: None,
            },
        ],
        constraints: vec![TableConstraint::ForeignKey {
            name: Some("fk_customer".to_string()),
            columns: vec!["customer_id".to_string()],
            ref_table: QualifiedName::unqualified("customers").resolve("public"),
            ref_columns: vec!["id".to_string()],
            not_valid: false,
        }],
        persistence: TablePersistence::Permanent,
        if_not_exists: false,
        partition_by: None,
        partition_of: None,
    }))];

    let findings = run_selected_rules(&stmts, &ctx, &["PGM501", "PGM502"]);
    insta::assert_yaml_snapshot!(findings);
}

#[test]
fn test_matrix_create_table_no_pk_but_unique_not_null() {
    let before = Catalog::new();
    let after = CatalogBuilder::new()
        .table("users", |t| {
            t.column("email", "text", false)
                .column("name", "text", true)
                .unique("uk_email", &["email"]);
        })
        .build();
    let file = PathBuf::from("migrations/001.sql");
    let mut created = HashSet::new();
    created.insert(rel("users"));
    let ctx = make_ctx(&before, &after, &file, &created);

    let stmts = vec![located(IrNode::CreateTable(CreateTable {
        name: QualifiedName::unqualified("users").resolve("public"),
        columns: vec![
            ColumnDef {
                name: "email".to_string(),
                type_name: TypeName::simple("text"),
                nullable: false,
                default_expr: None,
                is_inline_pk: false,
                is_serial: false,
                generated: None,
            },
            ColumnDef {
                name: "name".to_string(),
                type_name: TypeName::simple("text"),
                nullable: true,
                default_expr: None,
                is_inline_pk: false,
                is_serial: false,
                generated: None,
            },
        ],
        constraints: vec![TableConstraint::Unique {
            name: Some("uk_email".to_string()),
            columns: vec!["email".to_string()],
            include_columns: vec![],
            using_index: None,
        }],
        persistence: TablePersistence::Permanent,
        if_not_exists: false,
        partition_by: None,
        partition_of: None,
    }))];

    let findings = run_selected_rules(&stmts, &ctx, &["PGM502", "PGM503"]);
    insta::assert_yaml_snapshot!(findings);
}

#[test]
fn test_matrix_add_fk_without_not_valid_no_index() {
    let before = CatalogBuilder::new()
        .table("customers", |t| {
            t.column("id", "integer", false).pk(&["id"]);
        })
        .table("orders", |t| {
            t.column("id", "integer", false)
                .column("customer_id", "integer", false)
                .pk(&["id"]);
        })
        .build();
    // After: FK added but no covering index
    let after = CatalogBuilder::new()
        .table("customers", |t| {
            t.column("id", "integer", false).pk(&["id"]);
        })
        .table("orders", |t| {
            t.column("id", "integer", false)
                .column("customer_id", "integer", false)
                .pk(&["id"])
                .fk("fk_customer", &["customer_id"], "customers", &["id"]);
        })
        .build();
    let file = PathBuf::from("migrations/002.sql");
    let created = HashSet::new();
    let ctx = make_ctx(&before, &after, &file, &created);

    let stmts = vec![located(IrNode::AlterTable(AlterTable {
        name: QualifiedName::unqualified("orders").resolve("public"),
        actions: vec![AlterTableAction::add_constraint(
            TableConstraint::ForeignKey {
                name: Some("fk_customer".to_string()),
                columns: vec!["customer_id".to_string()],
                ref_table: QualifiedName::unqualified("customers").resolve("public"),
                ref_columns: vec!["id".to_string()],
                not_valid: false,
            },
        )],
    }))];

    let findings = run_selected_rules(&stmts, &ctx, &["PGM501", "PGM014"]);
    insta::assert_yaml_snapshot!(findings);
}

#[test]
fn test_matrix_add_fk_not_valid_no_index() {
    let before = CatalogBuilder::new()
        .table("customers", |t| {
            t.column("id", "integer", false).pk(&["id"]);
        })
        .table("orders", |t| {
            t.column("id", "integer", false)
                .column("customer_id", "integer", false)
                .pk(&["id"]);
        })
        .build();
    // After: FK added (NOT VALID) but no covering index
    let after = CatalogBuilder::new()
        .table("customers", |t| {
            t.column("id", "integer", false).pk(&["id"]);
        })
        .table("orders", |t| {
            t.column("id", "integer", false)
                .column("customer_id", "integer", false)
                .pk(&["id"])
                .fk("fk_customer", &["customer_id"], "customers", &["id"]);
        })
        .build();
    let file = PathBuf::from("migrations/002.sql");
    let created = HashSet::new();
    let ctx = make_ctx(&before, &after, &file, &created);

    let stmts = vec![located(IrNode::AlterTable(AlterTable {
        name: QualifiedName::unqualified("orders").resolve("public"),
        actions: vec![AlterTableAction::add_constraint(
            TableConstraint::ForeignKey {
                name: Some("fk_customer".to_string()),
                columns: vec!["customer_id".to_string()],
                ref_table: QualifiedName::unqualified("customers").resolve("public"),
                ref_columns: vec!["id".to_string()],
                not_valid: true,
            },
        )],
    }))];

    let findings = run_selected_rules(&stmts, &ctx, &["PGM501", "PGM014"]);
    insta::assert_yaml_snapshot!(findings);
}

#[test]
fn test_matrix_add_check_without_not_valid() {
    let before = CatalogBuilder::new()
        .table("orders", |t| {
            t.column("id", "integer", false)
                .column("status", "text", true)
                .pk(&["id"]);
        })
        .build();
    let after = before.clone();
    let file = PathBuf::from("migrations/002.sql");
    let created = HashSet::new();
    let ctx = make_ctx(&before, &after, &file, &created);

    let stmts = vec![located(IrNode::AlterTable(AlterTable {
        name: QualifiedName::unqualified("orders").resolve("public"),
        actions: vec![AlterTableAction::add_constraint(TableConstraint::Check {
            name: Some("orders_status_check".to_string()),
            expression: "status IN ('pending', 'shipped', 'delivered')".to_string(),
            referenced_columns: vec!["status".to_string()],
            not_valid: false,
        })],
    }))];

    let findings = run_selected_rules(&stmts, &ctx, &["PGM015"]);
    insta::assert_yaml_snapshot!(findings);
}

#[test]
fn test_matrix_set_not_null_on_existing() {
    let before = CatalogBuilder::new()
        .table("orders", |t| {
            t.column("id", "integer", false)
                .column("status", "text", true)
                .pk(&["id"]);
        })
        .build();
    let after = before.clone();
    let file = PathBuf::from("migrations/002.sql");
    let created = HashSet::new();
    let ctx = make_ctx(&before, &after, &file, &created);

    let stmts = vec![located(IrNode::AlterTable(AlterTable {
        name: QualifiedName::unqualified("orders").resolve("public"),
        actions: vec![AlterTableAction::SetNotNull {
            column_name: "status".to_string(),
        }],
    }))];

    let findings = run_selected_rules(&stmts, &ctx, &["PGM013"]);
    insta::assert_yaml_snapshot!(findings);
}

#[test]
fn test_matrix_down_migration_caps_severity() {
    let mut findings = vec![
        Finding::new(
            RuleId::Pgm001,
            Severity::Critical,
            "Missing CONCURRENTLY on CREATE INDEX".to_string(),
            Path::new("migrations/002.down.sql"),
            &SourceSpan::at(1, 1),
        ),
        Finding::new(
            RuleId::Pgm501,
            Severity::Major,
            "FK without covering index".to_string(),
            Path::new("migrations/002.down.sql"),
            &SourceSpan::at(3, 3),
        ),
        Finding::new(
            RuleId::Pgm006,
            Severity::Minor,
            "Volatile default on column".to_string(),
            Path::new("migrations/002.down.sql"),
            &SourceSpan::at(5, 5),
        ),
    ];

    cap_for_down_migration(&mut findings);

    // Sort by rule_id for stable snapshot
    findings.sort_by_key(|a| a.rule_id);
    insta::assert_yaml_snapshot!(findings);
}

#[test]
fn test_matrix_create_table_with_bad_types() {
    let before = Catalog::new();
    let after = Catalog::new();
    let file = PathBuf::from("migrations/001.sql");
    let created = HashSet::new();
    let ctx = make_ctx(&before, &after, &file, &created);

    let stmts = vec![located(IrNode::CreateTable(CreateTable {
        name: QualifiedName::unqualified("bad_types").resolve("public"),
        columns: vec![
            // PGM105: serial column
            ColumnDef {
                name: "id".to_string(),
                type_name: TypeName::simple("int4"),
                nullable: false,
                default_expr: Some(DefaultExpr::FunctionCall {
                    name: "nextval".to_string(),
                    args: vec![],
                }),
                is_inline_pk: true,
                is_serial: true,
                generated: None,
            },
            // PGM101: timestamp without time zone
            ColumnDef {
                name: "created_at".to_string(),
                type_name: TypeName::simple("timestamp"),
                nullable: true,
                default_expr: None,
                is_inline_pk: false,
                is_serial: false,
                generated: None,
            },
            // PGM103: char(10)
            ColumnDef {
                name: "code".to_string(),
                type_name: TypeName::with_modifiers("bpchar", vec![10]),
                nullable: false,
                default_expr: None,
                is_inline_pk: false,
                is_serial: false,
                generated: None,
            },
            // PGM104: money
            ColumnDef {
                name: "price".to_string(),
                type_name: TypeName::simple("money"),
                nullable: false,
                default_expr: None,
                is_inline_pk: false,
                is_serial: false,
                generated: None,
            },
        ],
        constraints: vec![],
        persistence: TablePersistence::Permanent,
        if_not_exists: false,
        partition_by: None,
        partition_of: None,
    }))];

    let findings = run_selected_rules(&stmts, &ctx, &["PGM101", "PGM103", "PGM104", "PGM105"]);
    insta::assert_yaml_snapshot!(findings);
}

#[test]
fn test_matrix_add_pk_fires_pgm016_not_pgm017() {
    let before = CatalogBuilder::new()
        .table("orders", |t| {
            t.column("id", "bigint", false)
                .column("email", "text", false);
        })
        .build();
    let after = before.clone();
    let file = PathBuf::from("migrations/002.sql");
    let created = HashSet::new();
    let ctx = make_ctx(&before, &after, &file, &created);

    let stmts = vec![located(IrNode::AlterTable(AlterTable {
        name: QualifiedName::unqualified("orders").resolve("public"),
        actions: vec![AlterTableAction::add_constraint(
            TableConstraint::PrimaryKey {
                name: None,
                columns: vec!["id".to_string()],
                include_columns: vec![],
                using_index: None,
            },
        )],
    }))];

    let findings = run_selected_rules(&stmts, &ctx, &["PGM016", "PGM017"]);
    insta::assert_yaml_snapshot!(findings);
}

#[test]
fn test_matrix_add_pk_and_add_unique_both_fire() {
    let before = CatalogBuilder::new()
        .table("orders", |t| {
            t.column("id", "bigint", false)
                .column("email", "text", false);
        })
        .build();
    let after = before.clone();
    let file = PathBuf::from("migrations/002.sql");
    let created = HashSet::new();
    let ctx = make_ctx(&before, &after, &file, &created);

    let stmts = vec![located(IrNode::AlterTable(AlterTable {
        name: QualifiedName::unqualified("orders").resolve("public"),
        actions: vec![
            AlterTableAction::add_constraint(TableConstraint::PrimaryKey {
                name: None,
                columns: vec!["id".to_string()],
                include_columns: vec![],
                using_index: None,
            }),
            AlterTableAction::add_constraint(TableConstraint::Unique {
                name: Some("uq_orders_email".to_string()),
                columns: vec!["email".to_string()],
                include_columns: vec![],
                using_index: None,
            }),
        ],
    }))];

    let findings = run_selected_rules(&stmts, &ctx, &["PGM016", "PGM017"]);
    insta::assert_yaml_snapshot!(findings);
}
