use super::*;
use crate::catalog::builder::{CatalogAssertions, CatalogBuilder, TEST_DEFAULT_SCHEMA, rel};
use crate::input::TransactionMode;
use crate::normalize::{resolve_node, resolve_units};
use rstest::rstest;
use std::path::PathBuf;

/// Helper to create a MigrationUnit from a list of parser-form IR nodes,
/// resolved with `public` as the default schema, as the pipeline would.
fn make_unit(nodes: Vec<IrNode<QualifiedName>>) -> MigrationUnit {
    MigrationUnit {
        id: "test".to_string(),
        statements: nodes
            .into_iter()
            .map(|node| Located {
                node: resolve_node(node, TEST_DEFAULT_SCHEMA),
                span: SourceSpan {
                    start_line: 1,
                    end_line: 1,
                    start_offset: 0,
                    end_offset: 0,
                },
            })
            .collect(),
        source_file: PathBuf::from("test.sql"),
        source_line_offset: 1,
        changelog_file: None,
        transaction_mode: TransactionMode::OneTransactionPerFile,
        transaction_opt_out: crate::input::TransactionOptOut::ConfigSetting,
    }
}

/// Parse each SQL string into its own `MigrationUnit` (mirrors one migration file each),
/// then normalize the whole batch, matching the real pipeline's load-then-normalize order.
fn steps_from_sql(sql_steps: &[&str], default_schema: &str) -> Vec<MigrationUnit> {
    let units: Vec<MigrationUnit<QualifiedName>> = sql_steps
        .iter()
        .enumerate()
        .map(|(i, sql)| MigrationUnit {
            id: format!("step_{i}"),
            statements: crate::parser::pg_query::parse_sql(sql),
            source_file: PathBuf::from(format!("step_{i}.sql")),
            source_line_offset: 1,
            changelog_file: None,
            transaction_mode: TransactionMode::OneTransactionPerFile,
            transaction_opt_out: crate::input::TransactionOptOut::ConfigSetting,
        })
        .collect();
    resolve_units(units, default_schema)
}

/// Replay each SQL string as its own migration file, with `public` as the
/// default schema, into an empty catalog.
fn replay_sql(sql_steps: &[&str]) -> Catalog {
    let mut catalog = Catalog::new();
    for unit in steps_from_sql(sql_steps, TEST_DEFAULT_SCHEMA) {
        apply(&mut catalog, &unit);
    }
    catalog
}

/// `before` with `sql` replayed on top as one migration file.
fn replayed_on(before: &Catalog, sql: &str) -> Catalog {
    let mut after = before.clone();
    for unit in steps_from_sql(&[sql], TEST_DEFAULT_SCHEMA) {
        apply(&mut after, &unit);
    }
    after
}

/// Helper: shorthand for creating a QualifiedName with just a table name.
fn qname(name: &str) -> QualifiedName {
    QualifiedName::unqualified(name)
}

/// Helper: shorthand for creating a TypeName with no modifiers.
fn simple_type(name: &str) -> TypeName {
    TypeName::simple(name)
}

/// Helper: create a basic ColumnDef.
fn col(name: &str, type_name: &str, nullable: bool) -> ColumnDef {
    ColumnDef::test(name, type_name).with_nullable(nullable)
}

/// Helper: create a ColumnDef with inline PK. The parser also promotes the
/// key to the table's constraints; see [`inline_primary_key`].
fn col_pk(name: &str, type_name: &str) -> ColumnDef {
    ColumnDef::test(name, type_name).with_inline_pk()
}

/// The unnamed PRIMARY KEY the parser promotes an inline `PRIMARY KEY` on
/// `column` to.
fn inline_primary_key(column: &str) -> TableConstraint<QualifiedName> {
    TableConstraint::PrimaryKey {
        name: None,
        columns: vec![column.to_string()],
        include_columns: vec![],
        using_index: None,
    }
}

/// `CREATE TABLE name (id integer PRIMARY KEY)` as the parser hands it over.
fn create_table_with_inline_pk(name: QualifiedName) -> CreateTable<QualifiedName> {
    CreateTable::test(name)
        .with_columns(vec![col_pk("id", "integer")])
        .with_constraints(vec![inline_primary_key("id")])
}

/// Helper: builds catalog with a constraint on a column, returns
/// (catalog, table_key, column_to_drop, checks_has_primary_key).
fn drop_col_constraint_setup_pk() -> (Catalog, &'static str, &'static str, bool) {
    let mut catalog = Catalog::new();
    let unit = make_unit(vec![create_table_with_inline_pk(qname("t")).into()]);
    apply(&mut catalog, &unit);
    (catalog, "t", "id", true)
}

fn drop_col_constraint_setup_multi_pk() -> (Catalog, &'static str, &'static str, bool) {
    let mut catalog = Catalog::new();
    let unit = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![col("a", "integer", false), col("b", "integer", false)])
            .with_constraints(vec![TableConstraint::PrimaryKey {
                name: None,
                columns: vec!["a".to_string(), "b".to_string()],
                include_columns: vec![],
                using_index: None,
            }])
            .into(),
    ]);
    apply(&mut catalog, &unit);
    (catalog, "t", "a", true)
}

#[test]
fn test_create_then_drop() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        create_table_with_inline_pk(qname("t")).into(),
        CreateIndex::test(Some("idx_id".to_string()), qname("t"))
            .with_columns(vec![IndexColumn::Column("id".to_string())])
            .into(),
        DropTable::test(qname("t")).with_if_exists(false).into(),
    ]);

    apply(&mut catalog, &unit);

    catalog.assert_no_table("t");
    catalog.assert_index_unregistered("t_pkey");
    catalog.assert_index_unregistered("idx_id");
}

#[test]
fn test_create_alter_add_index() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![col("id", "integer", false)])
            .into(),
        AlterTable {
            only: false,
            name: qname("t"),
            actions: vec![AlterTableAction::AddColumn(col("name", "text", true))],
        }
        .into(),
        CreateIndex::test(Some("idx_name".to_string()), qname("t"))
            .with_columns(vec![IndexColumn::Column("name".to_string())])
            .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("t");
    assert_eq!(table.columns.len(), 2, "Should have 2 columns after ALTER");
    assert_eq!(table.columns[0].name, "id");
    assert_eq!(table.columns[1].name, "name");
    assert_eq!(table.indexes.len(), 1, "Should have 1 index");
    assert_eq!(table.indexes[0].name, "idx_name");
    assert_eq!(
        table.indexes[0].column_names().collect::<Vec<_>>(),
        vec!["name"]
    );
}

#[test]
fn test_fk_tracks_referencing_columns() {
    let mut catalog = Catalog::new();

    // Create parent table with PK
    let unit1 = make_unit(vec![create_table_with_inline_pk(qname("parent")).into()]);
    apply(&mut catalog, &unit1);

    // Create child table with FK to parent
    let unit2 = make_unit(vec![
        CreateTable::test(qname("child"))
            .with_columns(vec![col("pid", "integer", false)])
            .with_constraints(vec![TableConstraint::ForeignKey {
                name: Some("fk_parent".to_string()),
                columns: vec!["pid".to_string()],
                ref_table: qname("parent"),
                ref_columns: vec!["id".to_string()],
                not_valid: false,
            }])
            .into(),
    ]);

    apply(&mut catalog, &unit2);

    let child = catalog.table("child");
    assert_eq!(child.constraints.len(), 1);
    match &child.constraints[0] {
        ConstraintState::ForeignKey {
            name,
            columns,
            ref_table,
            ref_columns,
            ..
        } => {
            assert_eq!(name, "fk_parent");
            assert_eq!(columns, &["pid".to_string()]);
            assert_eq!(*ref_table, rel("parent"));
            assert_eq!(ref_columns, &["id".to_string()]);
        }
        other => panic!("Expected ForeignKey constraint, got {:?}", other),
    }
}

#[test]
fn test_index_removal() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![col("a", "integer", false)])
            .into(),
        CreateIndex::test(Some("idx_a".to_string()), qname("t"))
            .with_columns(vec![IndexColumn::Column("a".to_string())])
            .into(),
        DropIndex::test(qname("idx_a")).with_if_exists(false).into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("t");
    assert!(
        table.indexes.is_empty(),
        "Indexes should be empty after DROP INDEX"
    );
    catalog.assert_index_unregistered("idx_a");
}

#[test]
fn test_column_type_change() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![col("x", "integer", false)])
            .into(),
        AlterTable {
            only: false,
            name: qname("t"),
            actions: vec![AlterTableAction::AlterColumnType {
                column_name: "x".to_string(),
                new_type: simple_type("bigint"),
                old_type: Some(simple_type("integer")),
                using: None,
            }],
        }
        .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("t");
    let column = table.get_column("x").expect("column x should exist");
    assert_eq!(column.type_name.name, "bigint");
}

#[test]
fn array_column_types_are_kept_by_create_table_add_column_alter_type_and_partition_of() {
    let catalog = replay_sql(&[
        "CREATE TABLE events (id bigint, tags varchar(10)[], kind text) PARTITION BY RANGE (id);",
        "ALTER TABLE events ADD COLUMN amounts numeric(10,2) ARRAY;",
        "ALTER TABLE events ALTER COLUMN kind TYPE text[] USING ARRAY[kind];",
        "ALTER TABLE events ALTER COLUMN tags TYPE text;",
        "CREATE TABLE events_1 PARTITION OF events FOR VALUES FROM (1) TO (10);",
    ]);

    let type_of = |table: &str, column: &str| {
        catalog
            .table(table)
            .get_column(column)
            .map(|column| column.type_name.to_string())
    };
    assert_eq!(
        type_of("events", "amounts").as_deref(),
        Some("numeric(10,2)[]")
    );
    assert_eq!(type_of("events", "kind").as_deref(), Some("text[]"));
    assert_eq!(type_of("events", "tags").as_deref(), Some("text"));
    assert_eq!(
        type_of("events_1", "amounts").as_deref(),
        Some("numeric(10,2)[]")
    );
    assert_eq!(type_of("events_1", "kind").as_deref(), Some("text[]"));
    assert_eq!(type_of("events_1", "tags").as_deref(), Some("text"));
}

#[test]
fn test_drop_column_removes_indexes() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![col("a", "integer", false), col("b", "text", true)])
            .into(),
        CreateIndex::test(Some("idx_ab".to_string()), qname("t"))
            .with_columns(vec![
                IndexColumn::Column("a".to_string()),
                IndexColumn::Column("b".to_string()),
            ])
            .into(),
        AlterTable {
            only: false,
            name: qname("t"),
            actions: vec![AlterTableAction::DropColumn {
                name: "b".to_string(),
            }],
        }
        .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("t");
    assert_eq!(table.columns.len(), 1, "Only column 'a' should remain");
    assert_eq!(table.columns[0].name, "a");
    assert!(
        table.indexes.is_empty(),
        "Index referencing dropped column should be removed"
    );
    catalog.assert_index_unregistered("idx_ab");
}

#[test]
fn test_recreate_after_drop() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![col("id", "integer", false)])
            .into(),
        DropTable::test(qname("t")).with_if_exists(false).into(),
        CreateTable::test(qname("t"))
            .with_columns(vec![col("id", "bigint", false)])
            .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("t");
    assert_eq!(table.columns.len(), 1);
    assert_eq!(table.columns[0].type_name.name, "bigint");
}

#[test]
fn test_composite_index_column_order() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![
                col("a", "integer", false),
                col("b", "integer", false),
                col("c", "integer", false),
            ])
            .into(),
        CreateIndex::test(Some("idx_abc".to_string()), qname("t"))
            .with_columns(vec![
                IndexColumn::Column("a".to_string()),
                IndexColumn::Column("b".to_string()),
                IndexColumn::Column("c".to_string()),
            ])
            .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("t");
    assert_eq!(table.indexes.len(), 1);
    assert_eq!(
        table.indexes[0].column_names().collect::<Vec<_>>(),
        vec!["a", "b", "c"]
    );
}

#[rstest]
#[case::inline_pk(create_table_with_inline_pk(qname("t")))]
#[case::table_level_pk(
    CreateTable::test(qname("t"))
        .with_columns(vec![col("id", "integer", false)])
        .with_constraints(vec![TableConstraint::PrimaryKey {
            name: None,
            columns: vec!["id".to_string()],
            include_columns: vec![],
            using_index: None,
        }])
)]
fn test_pk_normalizes(#[case] create_table: CreateTable<QualifiedName>) {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![create_table.into()]);
    apply(&mut catalog, &unit);

    let table = catalog.table("t");
    assert!(table.has_primary_key, "has_primary_key should be true");
    assert!(
        table.constraints.iter().any(|c| matches!(
            c,
            ConstraintState::PrimaryKey { columns, .. } if columns == &["id".to_string()]
        )),
        "Should have a PrimaryKey constraint for 'id'"
    );
}

#[test]
fn test_inline_fk_normalizes() {
    let mut catalog = Catalog::new();

    // Create parent first
    let unit1 = make_unit(vec![create_table_with_inline_pk(qname("parent")).into()]);
    apply(&mut catalog, &unit1);

    // The parser normalizes inline FK (REFERENCES) into a TableConstraint.
    // So this simulates: CREATE TABLE child(pid int REFERENCES parent(id))
    let unit2 = make_unit(vec![
        CreateTable::test(qname("child"))
            .with_columns(vec![col("pid", "integer", false)])
            .with_constraints(vec![TableConstraint::ForeignKey {
                name: None,
                columns: vec!["pid".to_string()],
                ref_table: qname("parent"),
                ref_columns: vec!["id".to_string()],
                not_valid: false,
            }])
            .into(),
    ]);

    apply(&mut catalog, &unit2);

    let child = catalog.table("child");
    assert!(
        child.constraints.iter().any(|c| matches!(
            c,
            ConstraintState::ForeignKey {
                columns, ref_table, ref_columns, ..
            } if columns == &["pid".to_string()]
                && ref_table == &rel("parent")
                && ref_columns == &["id".to_string()]
        )),
        "Should have FK constraint with correct columns"
    );
}

#[test]
fn test_table_level_fk_normalizes() {
    let mut catalog = Catalog::new();

    // Create parent
    let unit1 = make_unit(vec![create_table_with_inline_pk(qname("parent")).into()]);
    apply(&mut catalog, &unit1);

    // Table-level FK: FOREIGN KEY (pid) REFERENCES parent(id)
    let unit2 = make_unit(vec![
        CreateTable::test(qname("child"))
            .with_columns(vec![col("pid", "integer", false)])
            .with_constraints(vec![TableConstraint::ForeignKey {
                name: Some("fk_parent".to_string()),
                columns: vec!["pid".to_string()],
                ref_table: qname("parent"),
                ref_columns: vec!["id".to_string()],
                not_valid: false,
            }])
            .into(),
    ]);

    apply(&mut catalog, &unit2);

    let child = catalog.table("child");
    assert!(
        child.constraints.iter().any(|c| matches!(
            c,
            ConstraintState::ForeignKey {
                name,
                columns,
                ref_table,
                ref_columns,
                ..
            } if name == "fk_parent"
                && columns == &["pid".to_string()]
                && ref_table == &rel("parent")
                && ref_columns == &["id".to_string()]
        )),
        "Should have named FK constraint with correct columns"
    );
}

#[test]
fn test_alter_nonexistent_table_silently_skips() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        AlterTable {
            only: false,
            name: qname("nonexistent"),
            actions: vec![AlterTableAction::AddColumn(col("x", "integer", false))],
        }
        .into(),
    ]);

    apply(&mut catalog, &unit);

    catalog.assert_no_table("nonexistent");
}

#[test]
fn test_create_index_on_nonexistent_table_silently_skips() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateIndex::test(Some("idx_x".to_string()), qname("nonexistent"))
            .with_columns(vec![IndexColumn::Column("x".to_string())])
            .into(),
    ]);

    apply(&mut catalog, &unit);

    catalog.assert_no_table("nonexistent");
}

#[test]
fn test_drop_index_nonexistent_silently_skips() {
    let mut catalog = Catalog::new();

    // Create a table with an index, then drop a different (nonexistent) index
    let unit = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![col("a", "integer", false)])
            .into(),
        CreateIndex::test(Some("idx_a".to_string()), qname("t"))
            .with_columns(vec![IndexColumn::Column("a".to_string())])
            .into(),
        DropIndex::test(qname("idx_nonexistent"))
            .with_if_exists(false)
            .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("t");
    assert_eq!(
        table.indexes.len(),
        1,
        "Original index should still be present"
    );
}

#[test]
fn test_unparseable_changes_nothing() {
    let create_table: IrNode<QualifiedName> = CreateTable::test(qname("t"))
        .with_columns(vec![col("id", "integer", false)])
        .into();
    let mut expected = Catalog::new();
    apply(&mut expected, &make_unit(vec![create_table.clone()]));

    let mut catalog = Catalog::new();
    apply(
        &mut catalog,
        &make_unit(vec![
            create_table,
            IrNode::Unparseable {
                raw_sql: "DO $$ BEGIN ALTER TABLE t ADD COLUMN x int; END $$".to_string(),
                parse_error: None,
            },
        ]),
    );

    catalog.assert_same_state_as(&expected);
}

#[test]
fn test_ignored_node_is_noop() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![col("id", "integer", false)])
            .into(),
        IrNode::Ignored {
            raw_sql: "COMMENT ON TABLE t IS 'A table'".to_string(),
        },
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("t");
    assert_eq!(
        table.columns.len(),
        1,
        "Ignored node should not alter catalog"
    );
}

#[test]
fn test_transaction_control_is_noop_so_rollback_undoes_nothing() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        IrNode::TransactionControl(TransactionControl::Begin),
        CreateTable::test(qname("t"))
            .with_columns(vec![col("id", "integer", false)])
            .into(),
        IrNode::TransactionControl(TransactionControl::Rollback),
        IrNode::TransactionControl(TransactionControl::Begin),
        AlterTable {
            only: false,
            name: qname("t"),
            actions: vec![AlterTableAction::AddColumn(col("name", "text", true))],
        }
        .into(),
        IrNode::TransactionControl(TransactionControl::Commit),
    ]);

    apply(&mut catalog, &unit);

    let columns: Vec<&str> = catalog
        .table("t")
        .columns
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(columns, ["id", "name"]);
}

#[test]
fn test_column_with_default_expr() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![
                ColumnDef::test("created_at", "timestamptz")
                    .with_nullable(false)
                    .with_default(DefaultExpr::FunctionCall {
                        name: "now".to_string(),
                        args: vec![],
                        calls_in_args: vec![],
                    }),
            ])
            .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("t");
    let col = table.get_column("created_at").expect("column should exist");
    assert!(col.has_default, "Column should have default");
    assert!(
        matches!(&col.default_expr, Some(DefaultExpr::FunctionCall { name, .. }) if name == "now"),
        "Default should be now() function call"
    );
}

#[test]
fn test_unique_index_flag() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![col("email", "text", false)])
            .into(),
        CreateIndex::test(Some("idx_email_unique".to_string()), qname("t"))
            .with_columns(vec![IndexColumn::Column("email".to_string())])
            .with_unique(true)
            .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("t");
    assert_eq!(table.indexes.len(), 1);
    assert!(table.indexes[0].unique, "Index should be marked as unique");
}

#[test]
fn test_add_constraint_via_alter_table() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![
                col("id", "integer", false),
                col("email", "text", false),
            ])
            .into(),
        AlterTable {
            only: false,
            name: qname("t"),
            actions: vec![
                AlterTableAction::add_constraint(TableConstraint::PrimaryKey {
                    name: None,
                    columns: vec!["id".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }),
                AlterTableAction::add_constraint(TableConstraint::Unique {
                    name: Some("uk_email".to_string()),
                    columns: vec!["email".to_string()],
                    include_columns: vec![],
                    using_index: None,
                }),
                AlterTableAction::add_constraint(TableConstraint::Check {
                    name: Some("ck_email".to_string()),
                    expression: "email <> ''".to_string(),
                    referenced_columns: vec!["email".to_string()],
                    not_valid: false,
                }),
                AlterTableAction::add_constraint(TableConstraint::Exclude {
                    name: Some("excl_email".to_string()),
                    elements: vec![],
                    include_columns: vec![],
                }),
            ],
        }
        .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("t");
    assert!(table.has_primary_key, "PK should be set via ALTER TABLE");
    assert_eq!(
        table.constraints.len(),
        4,
        "Should have PK, Unique, Check, and Exclude constraints"
    );
    assert!(
        table
            .constraints
            .iter()
            .any(|c| matches!(c, ConstraintState::Exclude { name, .. } if name == "excl_email")),
        "Exclude constraint should be present with correct name"
    );
    catalog.assert_index_owner("t_pkey", "t");
}

#[test]
fn test_multiple_units_build_catalog_incrementally() {
    let mut catalog = Catalog::new();

    // Unit 1: Create table
    let unit1 = make_unit(vec![create_table_with_inline_pk(qname("users")).into()]);
    apply(&mut catalog, &unit1);

    // Unit 2: Add column
    let unit2 = make_unit(vec![
        AlterTable {
            only: false,
            name: qname("users"),
            actions: vec![AlterTableAction::AddColumn(col("name", "text", true))],
        }
        .into(),
    ]);
    apply(&mut catalog, &unit2);

    // Unit 3: Add index
    let unit3 = make_unit(vec![
        CreateIndex::test(Some("idx_users_name".to_string()), qname("users"))
            .with_columns(vec![IndexColumn::Column("name".to_string())])
            .with_concurrent(true)
            .into(),
    ]);
    apply(&mut catalog, &unit3);

    let table = catalog.table("users");
    assert_eq!(table.columns.len(), 2);
    assert!(table.has_primary_key);
    assert_eq!(table.indexes.len(), 2);
    assert_eq!(table.indexes[0].name, "users_pkey");
    assert_eq!(table.indexes[1].name, "idx_users_name");
}

#[test]
fn test_alter_other_action_is_noop() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![col("id", "integer", false)])
            .into(),
        AlterTable {
            only: false,
            name: qname("t"),
            actions: vec![AlterTableAction::Other {
                description: "SET TABLESPACE fast_ssd".to_string(),
            }],
        }
        .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("t");
    assert_eq!(
        table.columns.len(),
        1,
        "Other action should not modify columns"
    );
}

#[test]
fn test_different_schemas_stored_separately() {
    let mut catalog = Catalog::new();

    // Create "public.orders"
    let unit1 = make_unit(vec![
        create_table_with_inline_pk(QualifiedName::qualified("public", "orders")).into(),
    ]);
    apply(&mut catalog, &unit1);

    // Create "audit.orders" — same table name, different schema
    let unit2 = make_unit(vec![
        CreateTable::test(QualifiedName::qualified("audit", "orders"))
            .with_columns(vec![
                col("log_id", "integer", false),
                col("data", "text", true),
            ])
            .into(),
    ]);
    apply(&mut catalog, &unit2);

    // Both should exist as separate entries
    catalog.assert_table("public.orders");
    catalog.assert_table("audit.orders");

    // Verify they have different column structures
    let public_orders = catalog.table("public.orders");
    assert_eq!(public_orders.columns.len(), 1);
    assert_eq!(public_orders.columns[0].name, "id");
    assert!(public_orders.has_primary_key);

    let audit_orders = catalog.table("audit.orders");
    assert_eq!(audit_orders.columns.len(), 2);
    assert_eq!(audit_orders.columns[0].name, "log_id");
    assert!(!audit_orders.has_primary_key);
}

#[test]
fn test_create_index_without_name_gets_generated_name() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![col("a", "integer", false)])
            .into(),
        CreateIndex::test(None, qname("t"))
            .with_columns(vec![IndexColumn::Column("a".to_string())])
            .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("t");
    assert_eq!(table.indexes.len(), 1);
    assert_eq!(table.indexes[0].name, "t_a_idx");
    catalog.assert_index_owner("t_a_idx", "t");
}

fn drop_col_constraint_setup_fk() -> (Catalog, &'static str, &'static str, bool) {
    let mut catalog = Catalog::new();
    let unit1 = make_unit(vec![create_table_with_inline_pk(qname("parent")).into()]);
    apply(&mut catalog, &unit1);
    let unit2 = make_unit(vec![
        CreateTable::test(qname("child"))
            .with_columns(vec![
                col("id", "integer", false),
                col("customer_id", "integer", true),
            ])
            .with_constraints(vec![TableConstraint::ForeignKey {
                name: Some("fk_customer".to_string()),
                columns: vec!["customer_id".to_string()],
                ref_table: qname("parent"),
                ref_columns: vec!["id".to_string()],
                not_valid: false,
            }])
            .into(),
    ]);
    apply(&mut catalog, &unit2);
    (catalog, "child", "customer_id", false)
}

fn drop_col_constraint_setup_unique() -> (Catalog, &'static str, &'static str, bool) {
    let mut catalog = Catalog::new();
    let unit = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![
                col("id", "integer", false),
                col("email", "text", false),
            ])
            .with_constraints(vec![TableConstraint::Unique {
                name: Some("uk_email".to_string()),
                columns: vec!["email".to_string()],
                include_columns: vec![],
                using_index: None,
            }])
            .into(),
    ]);
    apply(&mut catalog, &unit);
    (catalog, "t", "email", false)
}

#[rstest]
#[case::pk_single(drop_col_constraint_setup_pk())]
#[case::pk_multi_column(drop_col_constraint_setup_multi_pk())]
#[case::fk(drop_col_constraint_setup_fk())]
#[case::unique(drop_col_constraint_setup_unique())]
fn test_drop_column_removes_associated_constraint(
    #[case] setup: (Catalog, &'static str, &'static str, bool),
) {
    let (mut catalog, table_key, column_to_drop, checks_pk) = setup;

    // Verify constraint exists before drop.
    let table = catalog.table(table_key);
    assert!(
        !table.constraints.is_empty(),
        "Constraint should exist before DROP COLUMN"
    );

    // Drop the column.
    let unit = make_unit(vec![
        AlterTable {
            only: false,
            name: qname(table_key),
            actions: vec![AlterTableAction::DropColumn {
                name: column_to_drop.to_string(),
            }],
        }
        .into(),
    ]);
    apply(&mut catalog, &unit);

    let table = catalog.table(table_key);
    assert!(
        table.constraints.is_empty(),
        "Constraint should be removed after dropping column '{column_to_drop}', found: {:?}",
        table.constraints,
    );
    if checks_pk {
        assert!(
            !table.has_primary_key,
            "has_primary_key should be false after dropping PK column"
        );
    }
}

#[test]
fn test_drop_column_preserves_unrelated_constraints() {
    let mut catalog = Catalog::new();

    // Create referenced table
    let unit1 = make_unit(vec![create_table_with_inline_pk(qname("parent")).into()]);
    apply(&mut catalog, &unit1);

    // Create table with PK on (id) and FK on (customer_id), then drop customer_id
    let unit2 = make_unit(vec![
        CreateTable::test(qname("orders"))
            .with_columns(vec![
                col_pk("id", "integer"),
                col("customer_id", "integer", true),
            ])
            .with_constraints(vec![
                inline_primary_key("id"),
                TableConstraint::ForeignKey {
                    name: Some("fk_customer".to_string()),
                    columns: vec!["customer_id".to_string()],
                    ref_table: qname("parent"),
                    ref_columns: vec!["id".to_string()],
                    not_valid: false,
                },
            ])
            .into(),
        AlterTable {
            only: false,
            name: qname("orders"),
            actions: vec![AlterTableAction::DropColumn {
                name: "customer_id".to_string(),
            }],
        }
        .into(),
    ]);
    apply(&mut catalog, &unit2);

    let table = catalog.table("orders");
    assert!(
        !table
            .constraints
            .iter()
            .any(|c| matches!(c, ConstraintState::ForeignKey { .. })),
        "FK constraint should be removed"
    );
    assert!(
        table
            .constraints
            .iter()
            .any(|c| matches!(c, ConstraintState::PrimaryKey { .. })),
        "PK constraint should be preserved (unrelated to dropped column)"
    );
    assert!(
        table.has_primary_key,
        "has_primary_key should still be true"
    );
}

#[test]
fn test_drop_column_preserves_check_constraint() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![
                col("id", "integer", false),
                col("amount", "integer", false),
                col("extra", "text", true),
            ])
            .with_constraints(vec![TableConstraint::Check {
                name: Some("chk_positive".to_string()),
                expression: "amount > 0".to_string(),
                referenced_columns: vec!["amount".to_string()],
                not_valid: false,
            }])
            .into(),
        AlterTable {
            only: false,
            name: qname("t"),
            actions: vec![AlterTableAction::DropColumn {
                name: "extra".to_string(),
            }],
        }
        .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("t");
    assert!(
        table
            .constraints
            .iter()
            .any(|c| matches!(c, ConstraintState::Check { name, .. } if name == "chk_positive")),
        "Check constraint should be preserved when dropping an unrelated column"
    );
}

#[test]
fn test_apply_set_not_null() {
    let mut catalog = CatalogBuilder::new()
        .table("public.orders", |t| {
            t.column("id", "integer", false)
                .column("status", "text", true);
        })
        .build();

    let unit = make_unit(vec![
        AlterTable {
            only: false,
            name: QualifiedName::qualified("public", "orders"),
            actions: vec![AlterTableAction::SetNotNull {
                column_name: "status".to_string(),
            }],
        }
        .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("public.orders");
    let col = table.get_column("status").expect("column should exist");
    assert!(
        !col.nullable,
        "Column 'status' should be NOT NULL after SET NOT NULL"
    );
}

#[test]
fn test_apply_rename_table() {
    let mut catalog = CatalogBuilder::new()
        .table("public.orders", |t| {
            t.column("id", "integer", false)
                .column("status", "text", true)
                .index("idx_orders_status", &["status"], false);
        })
        .build();

    let unit = make_unit(vec![IrNode::RenameTable {
        name: QualifiedName::qualified("public", "orders"),
        new_name: "orders_archive".to_string(),
        if_exists: false,
    }]);

    apply(&mut catalog, &unit);

    catalog.assert_no_table("public.orders");
    catalog.assert_table("public.orders_archive");

    let table = catalog.table("public.orders_archive");
    assert_eq!(table.columns.len(), 2, "Renamed table should keep columns");
    assert_eq!(table.columns[0].name, "id");
    assert_eq!(table.columns[1].name, "status");
    assert_eq!(
        table.indexes.len(),
        1,
        "Renamed table should keep its indexes"
    );
    assert_eq!(table.indexes[0].name, "idx_orders_status");
}

#[test]
fn test_apply_rename_column() {
    let mut catalog = CatalogBuilder::new()
        .table("public.orders", |t| {
            t.column("id", "integer", false)
                .column("status", "text", true)
                .index("idx_orders_status", &["status"], false);
        })
        .build();

    let unit = make_unit(vec![IrNode::RenameColumn {
        table: QualifiedName::qualified("public", "orders"),
        old_name: "status".to_string(),
        new_name: "order_status".to_string(),
    }]);

    apply(&mut catalog, &unit);

    let table = catalog.table("public.orders");

    // Column should be renamed
    assert!(
        table.get_column("status").is_none(),
        "Old column name should not exist"
    );
    let col = table
        .get_column("order_status")
        .expect("renamed column should exist");
    assert_eq!(col.name, "order_status");

    // Index should reference the new column name
    assert_eq!(
        table.indexes[0].column_names().collect::<Vec<_>>(),
        vec!["order_status"],
        "Index should reference the new column name"
    );
}

#[test]
fn test_apply_rename_column_updates_constraints() {
    let mut catalog = CatalogBuilder::new()
        .table("public.customers", |t| {
            t.column("id", "integer", false).pk(&["id"]);
        })
        .table("public.orders", |t| {
            t.column("id", "integer", false)
                .column("customer_id", "integer", false)
                .fk("fk_customer", &["customer_id"], "public.customers", &["id"]);
        })
        .build();

    let unit = make_unit(vec![IrNode::RenameColumn {
        table: QualifiedName::qualified("public", "orders"),
        old_name: "customer_id".to_string(),
        new_name: "cust_id".to_string(),
    }]);

    apply(&mut catalog, &unit);

    let table = catalog.table("public.orders");

    // Find the FK constraint and check that its columns were updated
    let fk = table
        .constraints
        .iter()
        .find(|c| matches!(c, ConstraintState::ForeignKey { .. }))
        .expect("FK constraint should exist");

    match fk {
        ConstraintState::ForeignKey { columns, .. } => {
            assert_eq!(
                columns,
                &["cust_id".to_string()],
                "FK constraint columns should reference 'cust_id' instead of 'customer_id'"
            );
        }
        other => panic!("Expected ForeignKey constraint, got {:?}", other),
    }
}

#[test]
fn test_apply_rename_column_updates_exclude_elements() {
    let mut catalog = CatalogBuilder::new()
        .table("public.rooms", |t| {
            t.column("id", "integer", false)
                .column("room", "int4range", false)
                .column("period", "tsrange", false)
                .exclude_constraint(Some("excl_rooms"), &["room", "period"]);
        })
        .build();

    let unit = make_unit(vec![IrNode::RenameColumn {
        table: QualifiedName::qualified("public", "rooms"),
        old_name: "room".to_string(),
        new_name: "occupied_room".to_string(),
    }]);

    apply(&mut catalog, &unit);

    let table = catalog.table("public.rooms");

    let exclude = table
        .constraints
        .iter()
        .find(|c| matches!(c, ConstraintState::Exclude { .. }))
        .expect("EXCLUDE constraint should exist");

    match exclude {
        ConstraintState::Exclude { elements, .. } => {
            assert_eq!(
                elements,
                &[
                    IndexColumn::Column("occupied_room".to_string()),
                    IndexColumn::Column("period".to_string()),
                ],
                "EXCLUDE elements should reference the renamed column"
            );
        }
        other => panic!("Expected Exclude constraint, got {:?}", other),
    }
}

#[test]
fn test_apply_rename_column_updates_self_referencing_fk_ref_columns() {
    let mut catalog = CatalogBuilder::new()
        .table("public.employees", |t| {
            t.column("id", "bigint", false)
                .column("manager_id", "bigint", true)
                .pk(&["id"])
                .fk("fk_manager", &["manager_id"], "public.employees", &["id"]);
        })
        .build();

    let unit = make_unit(vec![IrNode::RenameColumn {
        table: QualifiedName::qualified("public", "employees"),
        old_name: "id".to_string(),
        new_name: "employee_id".to_string(),
    }]);

    apply(&mut catalog, &unit);

    let table = catalog.table("public.employees");

    // The column should be renamed
    assert!(
        table.get_column("id").is_none(),
        "Old column name 'id' should not exist"
    );
    assert!(
        table.get_column("employee_id").is_some(),
        "New column name 'employee_id' should exist"
    );

    // The PK constraint should reference the new column name
    let pk = table
        .constraints
        .iter()
        .find(|c| matches!(c, ConstraintState::PrimaryKey { .. }))
        .expect("PK constraint should exist");
    match pk {
        ConstraintState::PrimaryKey { columns, .. } => {
            assert_eq!(
                columns,
                &["employee_id".to_string()],
                "PK constraint should reference 'employee_id' (not 'id')"
            );
        }
        other => panic!("Expected PrimaryKey constraint, got {:?}", other),
    }

    // The FK constraint columns should be unchanged (we renamed "id", not "manager_id")
    let fk = table
        .constraints
        .iter()
        .find(|c| matches!(c, ConstraintState::ForeignKey { .. }))
        .expect("FK constraint should exist");
    match fk {
        ConstraintState::ForeignKey {
            columns,
            ref_columns,
            ..
        } => {
            assert_eq!(
                columns,
                &["manager_id".to_string()],
                "FK columns should still be 'manager_id' (unchanged)"
            );
            assert_eq!(
                ref_columns,
                &["employee_id".to_string()],
                "FK ref_columns should be 'employee_id' (not 'id') for self-referencing FK"
            );
        }
        other => panic!("Expected ForeignKey constraint, got {:?}", other),
    }
}

#[test]
fn test_add_pk_using_index_resolves_columns_from_index() {
    let mut catalog = CatalogBuilder::new()
        .table("public.orders", |t| {
            t.column("id", "bigint", false)
                .index("idx_orders_pk", &["id"], true);
        })
        .build();

    let unit = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: QualifiedName::qualified("public", "orders"),
        actions: vec![AlterTableAction::add_constraint(
            TableConstraint::PrimaryKey {
                name: None,
                columns: vec![], // empty with USING INDEX
                using_index: Some("idx_orders_pk".to_string()),
                include_columns: vec![],
            },
        )],
    })]);

    apply(&mut catalog, &unit);

    let table = catalog.table("public.orders");
    let pk = table
        .constraints
        .iter()
        .find(|c| matches!(c, ConstraintState::PrimaryKey { .. }))
        .expect("PK constraint should exist");
    match pk {
        ConstraintState::PrimaryKey { columns, .. } => {
            assert_eq!(
                columns,
                &["id".to_string()],
                "PK columns should be resolved from the index"
            );
        }
        other => panic!("Expected PrimaryKey, got {:?}", other),
    }
}

#[test]
fn test_add_unique_using_index_resolves_columns_from_index() {
    let mut catalog = CatalogBuilder::new()
        .table("public.orders", |t| {
            t.column("email", "text", false)
                .index("idx_orders_email", &["email"], true);
        })
        .build();

    let unit = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: QualifiedName::qualified("public", "orders"),
        actions: vec![AlterTableAction::add_constraint(TableConstraint::Unique {
            name: Some("uq_orders_email".to_string()),
            columns: vec![], // empty with USING INDEX
            using_index: Some("idx_orders_email".to_string()),
            include_columns: vec![],
        })],
    })]);

    apply(&mut catalog, &unit);

    let table = catalog.table("public.orders");
    let uq = table
        .constraints
        .iter()
        .find(|c| matches!(c, ConstraintState::Unique { .. }))
        .expect("Unique constraint should exist");
    match uq {
        ConstraintState::Unique { columns, .. } => {
            assert_eq!(
                columns,
                &["email".to_string()],
                "Unique columns should be resolved from the index"
            );
        }
        other => panic!("Expected Unique, got {:?}", other),
    }
}

#[test]
fn test_add_unique_constraint_creates_named_backing_index() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("users"))
            .with_columns(vec![col("email", "text", false)])
            .into(),
        AlterTable {
            only: false,
            name: qname("users"),
            actions: vec![AlterTableAction::add_constraint(TableConstraint::Unique {
                name: Some("uq_users_email".to_string()),
                columns: vec!["email".to_string()],
                include_columns: vec![],
                using_index: None,
            })],
        }
        .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("users");
    let idx = table
        .indexes
        .iter()
        .find(|i| i.name == "uq_users_email")
        .expect("backing index for named UNIQUE constraint should exist");
    assert_eq!(idx.column_names().collect::<Vec<_>>(), vec!["email"]);
    assert!(idx.unique, "backing index should be unique");
    assert_eq!(idx.where_clause, None);
    assert_eq!(idx.access_method, IndexState::DEFAULT_ACCESS_METHOD);
    catalog.assert_index_owner("uq_users_email", "users");
}

#[test]
fn test_add_unique_constraint_unnamed_uses_default_index_name() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("orders"))
            .with_columns(vec![
                col("customer_id", "integer", false),
                col("external_ref", "text", false),
            ])
            .into(),
        AlterTable {
            only: false,
            name: qname("orders"),
            actions: vec![AlterTableAction::add_constraint(TableConstraint::Unique {
                name: None,
                columns: vec!["customer_id".to_string(), "external_ref".to_string()],
                include_columns: vec![],
                using_index: None,
            })],
        }
        .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("orders");
    assert!(
        table
            .indexes
            .iter()
            .any(|i| i.name == "orders_customer_id_external_ref_key"),
        "unnamed UNIQUE constraint should get PostgreSQL's default index name, got {:?}",
        table.indexes.iter().map(|i| &i.name).collect::<Vec<_>>()
    );
}

#[test]
fn test_add_unique_using_index_does_not_create_second_index() {
    let mut catalog = CatalogBuilder::new()
        .table("orders", |t| {
            t.column("email", "text", false)
                .index("idx_orders_email", &["email"], true);
        })
        .build();

    let unit = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: qname("orders"),
        actions: vec![AlterTableAction::add_constraint(TableConstraint::Unique {
            name: Some("uq_orders_email".to_string()),
            columns: vec![],
            include_columns: vec![],
            using_index: Some("idx_orders_email".to_string()),
        })],
    })]);

    apply(&mut catalog, &unit);

    let table = catalog.table("orders");
    assert_eq!(
        table.indexes.len(),
        1,
        "USING INDEX must not create a second backing index, got {:?}",
        table.indexes.iter().map(|i| &i.name).collect::<Vec<_>>()
    );
}

#[test]
fn test_drop_unique_constraint_added_without_using_index_removes_backing_index() {
    let mut catalog = Catalog::new();

    let unit1 = make_unit(vec![
        CreateTable::test(qname("users"))
            .with_columns(vec![col("email", "text", false)])
            .with_constraints(vec![TableConstraint::Unique {
                name: Some("uq_users_email".to_string()),
                columns: vec!["email".to_string()],
                include_columns: vec![],
                using_index: None,
            }])
            .into(),
    ]);
    apply(&mut catalog, &unit1);

    assert!(
        catalog
            .table("users")
            .indexes
            .iter()
            .any(|i| i.name == "uq_users_email"),
        "backing index should exist before drop"
    );

    let unit2 = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: qname("users"),
        actions: vec![AlterTableAction::DropConstraint {
            constraint_name: "uq_users_email".to_string(),
        }],
    })]);
    apply(&mut catalog, &unit2);

    let table = catalog.table("users");
    assert!(
        !table.indexes.iter().any(|i| i.name == "uq_users_email"),
        "backing index should be removed after DROP CONSTRAINT"
    );
    catalog.assert_index_unregistered("uq_users_email");
}

#[test]
fn test_create_table_unique_constraint_registers_backing_index_in_reverse_map() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("users"))
            .with_columns(vec![col("email", "text", false)])
            .with_constraints(vec![TableConstraint::Unique {
                name: Some("uq_users_email".to_string()),
                columns: vec!["email".to_string()],
                include_columns: vec![],
                using_index: None,
            }])
            .into(),
    ]);
    apply(&mut catalog, &unit);

    catalog.assert_index_owner("uq_users_email", "users");
}

#[test]
fn test_drop_unique_using_index_removes_backing_index() {
    let mut catalog = CatalogBuilder::new()
        .table("public.orders", |t| {
            t.column("email", "text", false)
                .index("idx_orders_email", &["email"], true);
        })
        .build();

    // Add UNIQUE constraint referencing the existing index.
    let add_unit = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: QualifiedName::qualified("public", "orders"),
        actions: vec![AlterTableAction::add_constraint(TableConstraint::Unique {
            name: Some("uq_orders_email".to_string()),
            columns: vec![],
            include_columns: vec![],
            using_index: Some("idx_orders_email".to_string()),
        })],
    })]);
    apply(&mut catalog, &add_unit);

    // The named constraint renames the index it adopts.
    let table = catalog.table("public.orders");
    assert!(
        table.constraints.iter().any(
            |c| matches!(c, ConstraintState::Unique { name, .. } if name == "uq_orders_email")
        )
    );
    assert_eq!(
        table
            .indexes
            .iter()
            .map(|i| i.name.as_str())
            .collect::<Vec<_>>(),
        ["uq_orders_email"]
    );

    // Drop the constraint — the backing index should also be removed.
    let drop_unit = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: QualifiedName::qualified("public", "orders"),
        actions: vec![AlterTableAction::DropConstraint {
            constraint_name: "uq_orders_email".to_string(),
        }],
    })]);
    apply(&mut catalog, &drop_unit);

    let table = catalog.table("public.orders");
    assert!(
        !table
            .constraints
            .iter()
            .any(|c| matches!(c, ConstraintState::Unique { .. })),
        "Constraint should be removed"
    );
    assert!(
        table.indexes.is_empty(),
        "Backing index should be removed when constraint is dropped"
    );
    catalog.assert_index_unregistered("uq_orders_email");
}

#[rstest]
#[case::table_skips_when_exists(true)]
#[case::index_skips_when_exists(false)]
fn test_if_not_exists_skips_when_target_exists(#[case] is_table: bool) {
    let mut catalog = Catalog::new();

    // Create table with 2 columns and an index.
    let unit1 = make_unit(vec![
        CreateTable::test(qname("orders"))
            .with_columns(vec![col("id", "integer", false), col("name", "text", true)])
            .into(),
        CreateIndex::test(Some("idx_orders_name".to_string()), qname("orders"))
            .with_columns(vec![IndexColumn::Column("name".to_string())])
            .into(),
    ]);
    apply(&mut catalog, &unit1);

    if is_table {
        // CREATE TABLE IF NOT EXISTS with different column set -> no-op.
        let unit2 = make_unit(vec![
            CreateTable::test(qname("orders"))
                .with_columns(vec![col("id", "integer", false)])
                .with_if_not_exists(true)
                .into(),
        ]);
        apply(&mut catalog, &unit2);

        let after = catalog.table("orders");
        assert_eq!(
            after.columns.len(),
            2,
            "Original columns should be preserved"
        );
        assert_eq!(after.indexes.len(), 1, "Original index should be preserved");
    } else {
        // CREATE INDEX IF NOT EXISTS with same name but different properties -> no-op.
        let unit2 = make_unit(vec![
            CreateIndex::test(Some("idx_orders_name".to_string()), qname("orders"))
                .with_columns(vec![IndexColumn::Column("id".to_string())])
                .with_unique(true)
                .with_if_not_exists(true)
                .into(),
        ]);
        apply(&mut catalog, &unit2);

        let after = catalog.table("orders");
        assert_eq!(after.indexes.len(), 1, "Should still have 1 index");
        assert_eq!(
            after.indexes[0].column_names().collect::<Vec<_>>(),
            vec!["name"],
            "Original index columns should be preserved"
        );
        assert!(
            !after.indexes[0].unique,
            "Original index uniqueness should be preserved"
        );
    }
}

#[rstest]
#[case::table_creates_when_new(true)]
#[case::index_creates_when_new(false)]
fn test_if_not_exists_creates_when_new(#[case] is_table: bool) {
    let mut catalog = Catalog::new();

    if is_table {
        let unit = make_unit(vec![
            CreateTable::test(qname("orders"))
                .with_columns(vec![col("id", "integer", false)])
                .with_if_not_exists(true)
                .into(),
        ]);
        apply(&mut catalog, &unit);

        let table = catalog.table("orders");
        assert_eq!(table.columns.len(), 1);
        assert_eq!(table.columns[0].name, "id");
    } else {
        let unit = make_unit(vec![
            CreateTable::test(qname("orders"))
                .with_columns(vec![col("id", "integer", false)])
                .into(),
            CreateIndex::test(Some("idx_orders_id".to_string()), qname("orders"))
                .with_columns(vec![IndexColumn::Column("id".to_string())])
                .with_if_not_exists(true)
                .into(),
        ]);
        apply(&mut catalog, &unit);

        let table = catalog.table("orders");
        assert_eq!(table.indexes.len(), 1);
        assert_eq!(table.indexes[0].name, "idx_orders_id");
    }
}

#[rstest]
#[case::table_in_the_same_schema("CREATE TABLE idx_orders_a (id int);", false)]
#[case::index_of_another_table_in_the_same_schema(
    "CREATE TABLE refunds (a int); CREATE INDEX idx_orders_a ON refunds (a);",
    false
)]
#[case::unique_constraint_in_the_same_schema(
    "CREATE TABLE refunds (a int CONSTRAINT idx_orders_a UNIQUE);",
    false
)]
#[case::table_in_another_schema("CREATE TABLE archive.idx_orders_a (id int);", true)]
fn create_index_if_not_exists_is_skipped_when_any_relation_in_its_schema_has_the_name(
    #[case] holder_of_the_name: &str,
    #[case] creates_the_index: bool,
) {
    let catalog = replay_sql(&[
        "CREATE TABLE orders (a int);",
        holder_of_the_name,
        "CREATE INDEX IF NOT EXISTS idx_orders_a ON orders (a);",
    ]);

    let orders_has_the_index = catalog
        .table("orders")
        .indexes
        .iter()
        .any(|idx| idx.name == "idx_orders_a");
    assert_eq!(orders_has_the_index, creates_the_index);
}

#[test]
fn test_add_pk_using_index_missing_index_stays_empty() {
    let mut catalog = CatalogBuilder::new()
        .table("public.orders", |t| {
            t.column("id", "bigint", false);
        })
        .build();

    let unit = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: QualifiedName::qualified("public", "orders"),
        actions: vec![AlterTableAction::add_constraint(
            TableConstraint::PrimaryKey {
                name: None,
                columns: vec![],
                include_columns: vec![],
                using_index: Some("idx_nonexistent".to_string()),
            },
        )],
    })]);

    apply(&mut catalog, &unit);

    let table = catalog.table("public.orders");
    let pk = table
        .constraints
        .iter()
        .find(|c| matches!(c, ConstraintState::PrimaryKey { .. }))
        .expect("PK constraint should exist");
    match pk {
        ConstraintState::PrimaryKey { columns, .. } => {
            assert!(
                columns.is_empty(),
                "Columns should be empty when referenced index doesn't exist"
            );
        }
        other => panic!("Expected PrimaryKey, got {:?}", other),
    }
}

#[test]
fn test_create_partial_index_stored_in_catalog() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("orders"))
            .with_columns(vec![
                col("status", "text", false),
                col("active", "boolean", false),
            ])
            .into(),
        CreateIndex::test(Some("idx_status_active".to_string()), qname("orders"))
            .with_columns(vec![IndexColumn::Column("status".to_string())])
            .with_where_clause("(active = true)")
            .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("orders");
    assert_eq!(table.indexes.len(), 1);
    let idx = &table.indexes[0];
    assert_eq!(idx.name, "idx_status_active");
    assert!(idx.is_partial(), "Index should be partial");
    assert_eq!(idx.where_clause.as_deref(), Some("(active = true)"));
    assert_eq!(idx.column_names().collect::<Vec<_>>(), vec!["status"]);
}

#[test]
fn test_create_expression_index_stored_in_catalog() {
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("users"))
            .with_columns(vec![col("email", "text", false)])
            .into(),
        CreateIndex::test(Some("idx_email_lower".to_string()), qname("users"))
            .with_columns(vec![IndexColumn::Expression {
                text: "lower(email)".to_string(),
                referenced_columns: vec!["email".to_string()],
                generated_name_part: "lower".to_string(),
            }])
            .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("users");
    assert_eq!(table.indexes.len(), 1);
    let idx = &table.indexes[0];
    assert_eq!(idx.name, "idx_email_lower");
    assert!(!idx.is_partial(), "Index should not be partial");
    assert!(idx.has_expressions(), "Index should have expressions");
    assert_eq!(idx.column_names().count(), 0, "No plain column names");
}

#[test]
fn test_rename_column_updates_index_entries() {
    let mut catalog = CatalogBuilder::new()
        .table("public.orders", |t| {
            t.column("status", "text", true)
                .column("active", "boolean", false)
                .expression_index("idx_mixed", &["status", "expr:lower(active::text)"], false);
        })
        .build();

    let unit = make_unit(vec![IrNode::RenameColumn {
        table: QualifiedName::qualified("public", "orders"),
        old_name: "status".to_string(),
        new_name: "order_status".to_string(),
    }]);

    apply(&mut catalog, &unit);

    let table = catalog.table("public.orders");
    let idx = &table.indexes[0];
    // Column entry should be renamed; expression text should be unchanged,
    // but referenced_columns should stay current.
    assert_eq!(
        idx.entries,
        vec![
            IndexColumn::Column("order_status".to_string()),
            IndexColumn::Expression {
                text: "lower(active::text)".to_string(),
                referenced_columns: vec!["active".to_string()],
                generated_name_part: IndexColumn::UNNAMED_EXPRESSION_NAME_PART.to_string(),
            },
        ]
    );
}

#[test]
fn test_drop_column_removes_expression_index_referencing_column() {
    // Expression indexes that reference a dropped column are now removed,
    // matching PostgreSQL behavior. The catalog tracks referenced_columns
    // extracted at parse time.
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("users"))
            .with_columns(vec![
                col("id", "integer", false),
                col("email", "text", false),
            ])
            .into(),
        CreateIndex::test(Some("idx_email_lower".to_string()), qname("users"))
            .with_columns(vec![IndexColumn::Expression {
                text: "lower(email)".to_string(),
                referenced_columns: vec!["email".to_string()],
                generated_name_part: "lower".to_string(),
            }])
            .into(),
        AlterTable {
            only: false,
            name: qname("users"),
            actions: vec![AlterTableAction::DropColumn {
                name: "email".to_string(),
            }],
        }
        .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("users");
    assert_eq!(table.columns.len(), 1, "Only 'id' should remain");
    assert_eq!(
        table.indexes.len(),
        0,
        "Expression index referencing dropped column should be removed"
    );
}

#[test]
fn test_rename_column_updates_expression_referenced_columns() {
    // Renaming a column that is referenced inside an expression should
    // update referenced_columns while leaving the expression text unchanged.
    let mut catalog = CatalogBuilder::new()
        .table("public.users", |t| {
            t.column("email", "text", false).expression_index(
                "idx_email_lower",
                &["expr:lower(email)"],
                false,
            );
        })
        .build();

    let unit = make_unit(vec![IrNode::RenameColumn {
        table: QualifiedName::qualified("public", "users"),
        old_name: "email".to_string(),
        new_name: "mail".to_string(),
    }]);

    apply(&mut catalog, &unit);

    let table = catalog.table("public.users");
    let idx = &table.indexes[0];
    assert_eq!(
        idx.entries,
        vec![IndexColumn::Expression {
            text: "lower(email)".to_string(),
            referenced_columns: vec!["mail".to_string()],
            generated_name_part: IndexColumn::UNNAMED_EXPRESSION_NAME_PART.to_string(),
        }],
        "referenced_columns should be updated, text should stay stale"
    );
}

#[test]
fn test_drop_plain_column_from_mixed_index_removes_index() {
    // Dropping a plain column from a mixed index (tenant_id, lower(email))
    // should remove the entire index, matching PostgreSQL behavior.
    let mut catalog = Catalog::new();

    let unit = make_unit(vec![
        CreateTable::test(qname("users"))
            .with_columns(vec![
                col("tenant_id", "integer", false),
                col("email", "text", false),
            ])
            .into(),
        CreateIndex::test(Some("idx_tenant_email".to_string()), qname("users"))
            .with_columns(vec![
                IndexColumn::Column("tenant_id".to_string()),
                IndexColumn::Expression {
                    text: "lower(email)".to_string(),
                    referenced_columns: vec!["email".to_string()],
                    generated_name_part: "lower".to_string(),
                },
            ])
            .into(),
        AlterTable {
            only: false,
            name: qname("users"),
            actions: vec![AlterTableAction::DropColumn {
                name: "tenant_id".to_string(),
            }],
        }
        .into(),
    ]);

    apply(&mut catalog, &unit);

    let table = catalog.table("users");
    assert_eq!(table.columns.len(), 1, "Only 'email' should remain");
    assert_eq!(
        table.indexes.len(),
        0,
        "Mixed index should be removed when plain column is dropped"
    );
}

const USERS_WITH_EXPRESSION_INDEX_INPUTS: &str = "CREATE TABLE users (a int, b int, i int, \
     email text, flag bool, arr int[], p pair, doc text);";

#[rstest]
#[case::collated_column("(email COLLATE \"C\")", "email")]
#[case::collated_function_call("(lower(email) COLLATE \"C\")", "email")]
#[case::subscripted_array("(arr[1])", "arr")]
#[case::subscript_column("(arr[i])", "i")]
#[case::array_constructor("(ARRAY[a, b])", "b")]
#[case::in_list("(a IN (b, 1))", "b")]
#[case::between_bound("(a BETWEEN 0 AND b)", "b")]
#[case::is_true("(flag IS TRUE)", "flag")]
#[case::named_argument("make_interval(days => a)", "a")]
#[case::row_constructor("(ROW(a, b)::pair)", "b")]
#[case::is_json("(doc IS JSON)", "doc")]
#[case::xmlelement_content("(XMLELEMENT(name e, email)::text)", "email")]
#[case::json_value_context_item("(JSON_VALUE(doc::jsonb, '$.region'))", "doc")]
#[case::json_object_value("(JSON_OBJECT('k': a RETURNING jsonb))", "a")]
#[case::field_selection("((p).x)", "p")]
fn drop_column_removes_the_expression_index_that_references_it(
    #[case] element: &str,
    #[case] dropped: &str,
) {
    let catalog = replay_sql(&[
        USERS_WITH_EXPRESSION_INDEX_INPUTS,
        &format!("CREATE INDEX idx_users_expr ON users ({element});"),
        &format!("ALTER TABLE users DROP COLUMN {dropped};"),
    ]);

    assert!(
        catalog.table("users").indexes.is_empty(),
        "{element}: {:?}",
        catalog.table("users").indexes
    );
    catalog.assert_index_unregistered("idx_users_expr");
}

#[test]
fn drop_column_keeps_the_expression_index_that_does_not_reference_it() {
    let catalog = replay_sql(&[
        USERS_WITH_EXPRESSION_INDEX_INPUTS,
        "CREATE INDEX idx_users_expr ON users ((arr[i]));",
        "ALTER TABLE users DROP COLUMN a;",
    ]);

    catalog.assert_index_owner("idx_users_expr", "users");
}

#[rstest]
#[case::collated_function_call("(lower(email) COLLATE \"C\")", "email", "mail", &["mail"])]
#[case::subscript_column("(arr[i])", "i", "pos", &["arr", "pos"])]
#[case::array_constructor("(ARRAY[a, b])", "b", "c", &["a", "c"])]
#[case::between_bound("(a BETWEEN 0 AND b)", "b", "hi", &["a", "hi"])]
#[case::named_argument("make_interval(days => a)", "a", "d", &["d"])]
#[case::row_constructor("(ROW(a, b)::pair)", "a", "z", &["z", "b"])]
fn rename_column_renames_it_among_the_expression_index_columns(
    #[case] element: &str,
    #[case] old_name: &str,
    #[case] new_name: &str,
    #[case] expected: &[&str],
) {
    let catalog = replay_sql(&[
        USERS_WITH_EXPRESSION_INDEX_INPUTS,
        &format!("CREATE INDEX idx_users_expr ON users ({element});"),
        &format!("ALTER TABLE users RENAME COLUMN {old_name} TO {new_name};"),
    ]);

    match &catalog.table("users").indexes[..] {
        [index] => match &index.entries[..] {
            [
                IndexColumn::Expression {
                    referenced_columns, ..
                },
            ] => assert_eq!(referenced_columns, expected),
            other => panic!("Expected one Expression entry, got: {other:?}"),
        },
        other => panic!("Expected one index, got: {other:?}"),
    }
}

#[test]
fn rename_column_renames_it_in_a_subscripted_partition_key() {
    let catalog = replay_sql(&[
        "CREATE TABLE readings (arr int[], ts timestamptz) PARTITION BY RANGE ((arr[1]));",
        "ALTER TABLE readings RENAME COLUMN arr TO samples;",
    ]);

    let partition_by = catalog
        .table("readings")
        .partition_by
        .as_ref()
        .expect("readings is partitioned");
    assert_eq!(partition_by.columns, ["samples"]);
}

#[test]
fn test_create_partitioned_table() {
    let mut catalog = Catalog::new();
    let unit = make_unit(vec![
        CreateTable::test(qname("measurements"))
            .with_columns(vec![
                col("id", "integer", false),
                col("ts", "timestamptz", false),
            ])
            .with_partition_by(PartitionStrategy::Range, vec!["ts".to_string()])
            .into(),
    ]);
    apply(&mut catalog, &unit);

    let table = catalog.table("measurements");
    assert!(table.is_partitioned);
    let pb = table
        .partition_by
        .as_ref()
        .expect("partition_by should be set");
    assert!(matches!(pb.strategy, PartitionStrategy::Range));
    assert_eq!(pb.columns, vec!["ts".to_string()]);
    assert!(table.parent_table.is_none());
}

#[test]
fn test_create_partition_of_with_parent_in_catalog() {
    let mut catalog = Catalog::new();

    // Create parent
    let unit1 = make_unit(vec![
        CreateTable::test(qname("parent"))
            .with_columns(vec![
                col("id", "integer", false),
                col("ts", "timestamptz", false),
            ])
            .with_partition_by(PartitionStrategy::Range, vec!["ts".to_string()])
            .into(),
    ]);
    apply(&mut catalog, &unit1);

    // Create child PARTITION OF parent
    let unit2 = make_unit(vec![
        CreateTable::test(qname("child"))
            .with_partition_of(qname("parent"))
            .into(),
    ]);
    apply(&mut catalog, &unit2);

    let child = catalog.table("child");
    assert_eq!(child.parent_table, Some(rel("parent")));
    // Child inherits parent's columns
    assert_eq!(child.columns.len(), 2);
    assert_eq!(child.columns[0].name, "id");
    assert_eq!(child.columns[1].name, "ts");

    catalog.assert_partition_children("parent", &["child"]);
}

#[test]
fn test_create_partition_of_without_parent_in_catalog() {
    let mut catalog = Catalog::new();

    // Create child PARTITION OF non-existent parent
    let unit = make_unit(vec![
        CreateTable::test(qname("child"))
            .with_partition_of(qname("unknown_parent"))
            .into(),
    ]);
    apply(&mut catalog, &unit);

    let child = catalog.table("child");
    assert_eq!(child.parent_table, Some(rel("unknown_parent")));
    // No inherited columns since parent doesn't exist
    assert_eq!(child.columns.len(), 0);
    // parent_table is set, so get_partition_children finds the child via table scan.
    catalog.assert_partition_children("unknown_parent", &["child"]);
}

#[rstest]
#[case::attach_existing_child(true, true)]
#[case::attach_missing_child(true, false)]
#[case::detach_existing_child(false, true)]
#[case::detach_missing_child(false, false)]
fn test_partition_attach_detach(#[case] is_attach: bool, #[case] child_exists: bool) {
    let mut catalog = Catalog::new();

    // Create parent table (always present).
    let mut setup_nodes: Vec<IrNode<_>> = vec![
        CreateTable::test(qname("parent"))
            .with_columns(vec![col("id", "integer", false)])
            .with_partition_by(PartitionStrategy::Range, vec!["id".to_string()])
            .into(),
    ];

    if is_attach && child_exists {
        // Attach existing: create child as a standalone table, then attach.
        setup_nodes.push(
            CreateTable::test(qname("child"))
                .with_columns(vec![col("id", "integer", false)])
                .into(),
        );
    }

    if !is_attach {
        // Detach cases: build via CatalogBuilder for pre-attached child.
        let mut builder = CatalogBuilder::new().table("parent", |t| {
            t.column("id", "integer", false)
                .partitioned_by(PartitionStrategy::Range, &["id"]);
        });
        if child_exists {
            builder = builder.table("child", |t| {
                t.column("id", "integer", false).partition_of("parent");
            });
        }
        catalog = builder.build();
    } else {
        let unit = make_unit(setup_nodes);
        apply(&mut catalog, &unit);
    }

    let child_name = if child_exists {
        "child"
    } else if is_attach {
        "missing"
    } else {
        "ghost"
    };

    // Apply the attach or detach action.
    let action = if is_attach {
        AlterTableAction::AttachPartition {
            child: qname(child_name),
        }
    } else {
        AlterTableAction::DetachPartition {
            child: qname(child_name),
            mode: DetachPartitionMode::Plain,
        }
    };

    let unit = make_unit(vec![
        AlterTable {
            only: false,
            name: qname("parent"),
            actions: vec![action],
        }
        .into(),
    ]);
    apply(&mut catalog, &unit);

    // Assertions based on action and child existence.
    if is_attach && child_exists {
        let child = catalog.table("child");
        assert_eq!(child.parent_table, Some(rel("parent")));
        catalog.assert_partition_children("parent", &["child"]);
    } else if is_attach && !child_exists {
        catalog.assert_partition_children("parent", &[]);
    } else if !is_attach && child_exists {
        let child = catalog.table("child");
        assert!(
            child.parent_table.is_none(),
            "parent_table should be cleared"
        );
        catalog.assert_partition_children("parent", &[]);
    } else {
        // detach + missing child
        catalog.assert_table("parent");
        catalog.assert_partition_children("parent", &[]);
    }
}

#[rstest]
#[case::plain("")]
#[case::concurrently(" CONCURRENTLY")]
#[case::finalize(" FINALIZE")]
fn every_form_of_detach_partition_clears_the_childs_parent_table(#[case] option: &str) {
    let before = CatalogBuilder::new()
        .table("parent", |t| {
            t.column("id", "integer", false)
                .partitioned_by(PartitionStrategy::Range, &["id"]);
        })
        .table("child", |t| {
            t.column("id", "integer", false).partition_of("parent");
        })
        .table("sibling", |t| {
            t.column("id", "integer", false).partition_of("parent");
        })
        .build();

    let after = replayed_on(
        &before,
        &format!("ALTER TABLE parent DETACH PARTITION child{option};"),
    );

    assert_eq!(after.table("child").parent_table, None);
    after.assert_partition_children("parent", &["sibling"]);
}

#[test]
fn test_drop_parent_cascade_removes_children() {
    let mut catalog = CatalogBuilder::new()
        .table("parent", |t| {
            t.column("id", "integer", false)
                .partitioned_by(PartitionStrategy::Range, &["id"]);
        })
        .table("child", |t| {
            t.column("id", "integer", false).partition_of("parent");
        })
        .build();

    let unit = make_unit(vec![
        DropTable::test(qname("parent"))
            .with_cascade(true)
            .with_if_exists(false)
            .into(),
    ]);
    apply(&mut catalog, &unit);

    catalog.assert_no_table("parent");
    catalog.assert_no_table("child");
    catalog.assert_partition_children("parent", &[]);
}

#[test]
fn test_drop_parent_cascade_recursive() {
    let mut catalog = CatalogBuilder::new()
        .table("grandparent", |t| {
            t.column("id", "integer", false)
                .partitioned_by(PartitionStrategy::Range, &["id"]);
        })
        .table("parent", |t| {
            t.column("id", "integer", false)
                .partitioned_by(PartitionStrategy::Range, &["id"])
                .partition_of("grandparent");
        })
        .table("child", |t| {
            t.column("id", "integer", false).partition_of("parent");
        })
        .build();

    let unit = make_unit(vec![
        DropTable::test(qname("grandparent"))
            .with_cascade(true)
            .with_if_exists(false)
            .into(),
    ]);
    apply(&mut catalog, &unit);

    catalog.assert_no_table("grandparent");
    catalog.assert_no_table("parent");
    catalog.assert_no_table("child");
    catalog.assert_partition_children("grandparent", &[]);
    catalog.assert_partition_children("parent", &[]);
}

#[test]
fn test_drop_parent_no_cascade_removes_children() {
    let mut catalog = CatalogBuilder::new()
        .table("parent", |t| {
            t.column("id", "integer", false)
                .partitioned_by(PartitionStrategy::Range, &["id"]);
        })
        .table("child", |t| {
            t.column("id", "integer", false).partition_of("parent");
        })
        .build();

    let unit = make_unit(vec![
        DropTable::test(qname("parent"))
            .with_cascade(false)
            .with_if_exists(false)
            .into(),
    ]);
    apply(&mut catalog, &unit);

    catalog.assert_no_table("parent");
    catalog.assert_no_table("child");
    catalog.assert_partition_children("parent", &[]);
}

#[test]
fn test_drop_parent_no_cascade_recursive() {
    let mut catalog = CatalogBuilder::new()
        .table("grandparent", |t| {
            t.column("id", "integer", false)
                .partitioned_by(PartitionStrategy::Range, &["id"]);
        })
        .table("parent", |t| {
            t.column("id", "integer", false)
                .partitioned_by(PartitionStrategy::Range, &["id"])
                .partition_of("grandparent");
        })
        .table("child", |t| {
            t.column("id", "integer", false).partition_of("parent");
        })
        .build();

    let unit = make_unit(vec![
        DropTable::test(qname("grandparent"))
            .with_cascade(false)
            .with_if_exists(false)
            .into(),
    ]);
    apply(&mut catalog, &unit);

    catalog.assert_no_table("grandparent");
    catalog.assert_no_table("parent");
    catalog.assert_no_table("child");
    catalog.assert_partition_children("grandparent", &[]);
    catalog.assert_partition_children("parent", &[]);
}

#[test]
fn test_drop_child_updates_parent_children() {
    let mut catalog = CatalogBuilder::new()
        .table("parent", |t| {
            t.column("id", "integer", false)
                .partitioned_by(PartitionStrategy::Range, &["id"]);
        })
        .table("child", |t| {
            t.column("id", "integer", false).partition_of("parent");
        })
        .build();

    let unit = make_unit(vec![
        DropTable::test(qname("child")).with_if_exists(false).into(),
    ]);
    apply(&mut catalog, &unit);

    catalog.assert_table("parent");
    catalog.assert_no_table("child");
    catalog.assert_partition_children("parent", &[]);
}

#[test]
fn test_drop_table_unknown_parent_key_does_not_affect_unrelated_child() {
    // "child" has `parent_table` set to "unknown_parent", a key that was
    // never itself created in the catalog (mirrors
    // test_create_partition_of_without_parent_in_catalog). DROP TABLE on
    // that same never-created key must be a no-op: it must not remove or
    // otherwise affect "child", even though "child"'s parent_table string
    // coincidentally matches the dropped name.
    let mut catalog = CatalogBuilder::new()
        .table("child", |t| {
            t.column("id", "integer", false)
                .partition_of("unknown_parent");
        })
        .build();

    catalog.assert_no_table("unknown_parent");

    let unit = make_unit(vec![
        DropTable::test(qname("unknown_parent"))
            .with_if_exists(true)
            .into(),
    ]);
    apply(&mut catalog, &unit);

    catalog.assert_table("child");
    let child = catalog.table("child");
    assert_eq!(
        child.parent_table,
        Some(rel("unknown_parent")),
        "Child's parent_table should be untouched"
    );
    catalog.assert_partition_children("unknown_parent", &["child"]);
}

#[test]
fn test_drop_parent_cascade_multiple_siblings() {
    let mut catalog = CatalogBuilder::new()
        .table("parent", |t| {
            t.column("id", "integer", false)
                .partitioned_by(PartitionStrategy::Range, &["id"]);
        })
        .table("child_a", |t| {
            t.column("id", "integer", false).partition_of("parent");
        })
        .table("child_b", |t| {
            t.column("id", "integer", false).partition_of("parent");
        })
        .table("child_c", |t| {
            t.column("id", "integer", false).partition_of("parent");
        })
        .build();

    catalog.assert_partition_children("parent", &["child_a", "child_b", "child_c"]);

    let unit = make_unit(vec![
        DropTable::test(qname("parent"))
            .with_cascade(true)
            .with_if_exists(false)
            .into(),
    ]);
    apply(&mut catalog, &unit);

    catalog.assert_no_table("parent");
    catalog.assert_no_table("child_a");
    catalog.assert_no_table("child_b");
    catalog.assert_no_table("child_c");
    catalog.assert_partition_children("parent", &[]);
}

#[rstest]
#[case::cascade_removes_matching(
    "myschema",
    true,
    &["myschema.orders", "myschema.customers", "other.products"],
    &["other.products"],  // tables that should survive
)]
#[case::no_cascade_is_noop(
    "myschema",
    false,
    &["myschema.orders"],
    &["myschema.orders"],  // all survive without CASCADE
)]
#[case::cascade_prefix_no_false_match(
    "foo",
    true,
    &["foo.t1", "foobar.t2"],
    &["foobar.t2"],  // foobar.t2 should NOT be matched by "foo."
)]
#[case::cascade_empty_schema_noop(
    "empty_schema",
    true,
    &["other.orders"],
    &["other.orders"],  // unrelated tables unaffected
)]
fn test_drop_schema(
    #[case] schema: &str,
    #[case] cascade: bool,
    #[case] initial_tables: &[&str],
    #[case] surviving_tables: &[&str],
) {
    let mut builder = CatalogBuilder::new();
    for &table_key in initial_tables {
        builder = builder.table(table_key, |t| {
            t.column("id", "integer", false).pk(&["id"]);
        });
    }
    let mut catalog = builder.build();

    let drop_schema = if cascade {
        DropSchema::test(schema).with_cascade(true)
    } else {
        DropSchema::test(schema)
    };
    let unit = make_unit(vec![drop_schema.into()]);
    apply(&mut catalog, &unit);

    for &table_key in initial_tables {
        if surviving_tables.contains(&table_key) {
            catalog.assert_table(table_key);
        } else {
            catalog.assert_no_table(table_key);
        }
    }
}

#[test]
fn test_rename_partitioned_parent() {
    let mut catalog = CatalogBuilder::new()
        .table("parent", |t| {
            t.column("id", "integer", false)
                .partitioned_by(PartitionStrategy::Range, &["id"]);
        })
        .table("child_a", |t| {
            t.column("id", "integer", false).partition_of("parent");
        })
        .table("child_b", |t| {
            t.column("id", "integer", false).partition_of("parent");
        })
        .build();

    catalog.assert_partition_children("parent", &["child_a", "child_b"]);

    let unit = make_unit(vec![IrNode::RenameTable {
        name: qname("parent"),
        new_name: "parent_v2".to_string(),
        if_exists: false,
    }]);
    apply(&mut catalog, &unit);

    // Old key gone, new key exists
    catalog.assert_no_table("parent");
    catalog.assert_table("parent_v2");

    // partition_children migrated to new key
    catalog.assert_partition_children("parent", &[]);
    catalog.assert_partition_children("parent_v2", &["child_a", "child_b"]);

    // Children's parent_table updated to new key
    let child_a = catalog.table("child_a");
    assert_eq!(child_a.parent_table, Some(rel("parent_v2")));
    let child_b = catalog.table("child_b");
    assert_eq!(child_b.parent_table, Some(rel("parent_v2")));

    // Renamed table retains its partition properties
    let parent = catalog.table("parent_v2");
    assert!(parent.is_partitioned);
    assert_eq!(parent.display_name, "parent_v2");
}

#[test]
fn test_rename_partition_child() {
    let mut catalog = CatalogBuilder::new()
        .table("parent", |t| {
            t.column("id", "integer", false)
                .partitioned_by(PartitionStrategy::Range, &["id"]);
        })
        .table("child", |t| {
            t.column("id", "integer", false).partition_of("parent");
        })
        .build();

    catalog.assert_partition_children("parent", &["child"]);

    let unit = make_unit(vec![IrNode::RenameTable {
        name: qname("child"),
        new_name: "child_v2".to_string(),
        if_exists: false,
    }]);
    apply(&mut catalog, &unit);

    // Old key gone, new key exists
    catalog.assert_no_table("child");
    catalog.assert_table("child_v2");

    // Parent's children updated: old child removed, new child registered
    catalog.assert_partition_children("parent", &["child_v2"]);

    // Renamed child retains parent_table
    let child = catalog.table("child_v2");
    assert_eq!(child.parent_table, Some(rel("parent")));
    assert_eq!(child.display_name, "child_v2");
}

#[test]
fn test_alter_index_attach_partition_flips_only() {
    let mut catalog = Catalog::new();

    // Create a partitioned table with an ON ONLY index
    let unit1 = make_unit(vec![
        CreateTable::test(qname("parent"))
            .with_columns(vec![col("id", "integer", false)])
            .with_partition_by(PartitionStrategy::Range, vec!["id".to_string()])
            .into(),
        IrNode::CreateIndex(
            CreateIndex::test(Some("idx_parent".to_string()), qname("parent"))
                .with_columns(vec![IndexColumn::Column("id".to_string())])
                .with_only(true),
        ),
    ]);
    apply(&mut catalog, &unit1);

    // Verify the index starts as only=true
    let table = catalog.table("parent");
    let idx = table
        .indexes
        .iter()
        .find(|i| i.name == "idx_parent")
        .unwrap();
    assert!(idx.only, "Index should start as ON ONLY");

    // ALTER INDEX ATTACH PARTITION flips only to false
    let unit2 = make_unit(vec![IrNode::AlterIndexAttachPartition {
        parent_index_name: QualifiedName::unqualified("idx_parent"),
        child_index_name: QualifiedName::unqualified("idx_child"),
    }]);
    apply(&mut catalog, &unit2);

    let table = catalog.table("parent");
    let idx = table
        .indexes
        .iter()
        .find(|i| i.name == "idx_parent")
        .unwrap();
    assert!(!idx.only, "ATTACH should flip only to false");
}

#[test]
fn test_alter_index_attach_partition_missing_index_is_noop() {
    let mut catalog = Catalog::new();

    let unit1 = make_unit(vec![
        CreateTable::test(qname("parent"))
            .with_columns(vec![col("id", "integer", false)])
            .into(),
    ]);
    apply(&mut catalog, &unit1);

    // ATTACH PARTITION on an index that doesn't exist — should not panic
    let unit2 = make_unit(vec![IrNode::AlterIndexAttachPartition {
        parent_index_name: QualifiedName::unqualified("idx_nonexistent"),
        child_index_name: QualifiedName::unqualified("idx_child"),
    }]);
    apply(&mut catalog, &unit2);

    // Catalog unchanged
    catalog.assert_table("parent");
}

#[test]
fn test_rename_column_updates_check_expression() {
    let mut catalog = Catalog::new();

    let unit1 = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![
                col("id", "integer", false),
                col("ts", "timestamptz", false),
            ])
            .with_constraints(vec![TableConstraint::Check {
                name: Some("chk_ts".to_string()),
                expression: "(ts >= '2024-01-01')".to_string(),
                referenced_columns: vec!["ts".to_string()],
                not_valid: false,
            }])
            .into(),
    ]);
    apply(&mut catalog, &unit1);

    let unit2 = make_unit(vec![IrNode::RenameColumn {
        table: qname("t"),
        old_name: "ts".to_string(),
        new_name: "created_at".to_string(),
    }]);
    apply(&mut catalog, &unit2);

    let table = catalog.table("t");
    let check = table
        .constraints
        .iter()
        .find(|c| matches!(c, ConstraintState::Check { name, .. } if name == "chk_ts"))
        .expect("CHECK constraint should still exist");

    if let ConstraintState::Check { expression, .. } = check {
        assert!(
            expression.contains("created_at"),
            "CHECK expression should contain 'created_at' after rename, got: {expression}"
        );
        assert!(
            !expression.contains("ts"),
            "CHECK expression should no longer contain 'ts' after rename, got: {expression}"
        );
    } else {
        panic!("expected Check constraint");
    }
}

#[test]
fn test_replace_column_in_expression_word_boundary() {
    // Simple replacement
    assert_eq!(
        replace_column_in_expression("(id > 0)", "id", "user_id"),
        "(user_id > 0)"
    );

    // Should NOT replace substring match: `id` inside `id_type`
    assert_eq!(
        replace_column_in_expression("(id_type = 'foo')", "id", "user_id"),
        "(id_type = 'foo')"
    );

    // Multiple occurrences
    assert_eq!(
        replace_column_in_expression("(ts >= '2024' AND ts < '2025')", "ts", "created_at"),
        "(created_at >= '2024' AND created_at < '2025')"
    );
}

#[test]
fn test_rename_column_updates_partition_by_columns() {
    let mut catalog = Catalog::new();

    let unit1 = make_unit(vec![
        CreateTable::test(qname("measurements"))
            .with_columns(vec![
                col("id", "bigint", false),
                col("ts", "timestamptz", false),
            ])
            .with_partition_by(PartitionStrategy::Range, vec!["ts".to_string()])
            .into(),
    ]);
    apply(&mut catalog, &unit1);

    let unit2 = make_unit(vec![IrNode::RenameColumn {
        table: qname("measurements"),
        old_name: "ts".to_string(),
        new_name: "created_at".to_string(),
    }]);
    apply(&mut catalog, &unit2);

    let table = catalog.table("measurements");
    let pb = table
        .partition_by
        .as_ref()
        .expect("partition_by should be set");
    assert_eq!(
        pb.columns,
        vec!["created_at".to_string()],
        "partition_by columns should be updated after rename"
    );
}

#[test]
fn test_drop_not_null() {
    let mut catalog = Catalog::new();

    // Create table with a NOT NULL column.
    let unit1 = make_unit(vec![
        CreateTable::test(qname("orders"))
            .with_columns(vec![
                col("id", "integer", false),
                col("status", "text", false),
            ])
            .into(),
    ]);
    apply(&mut catalog, &unit1);

    let table = catalog.table("orders");
    assert!(!table.get_column("status").unwrap().nullable);

    // DROP NOT NULL on status.
    let unit2 = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: qname("orders"),
        actions: vec![AlterTableAction::DropNotNull {
            column_name: "status".to_string(),
        }],
    })]);
    apply(&mut catalog, &unit2);

    let table = catalog.table("orders");
    assert!(
        table.get_column("status").unwrap().nullable,
        "column should be nullable after DROP NOT NULL"
    );
}

fn column_nullability(catalog: &Catalog, table: &str) -> Vec<(String, bool)> {
    catalog
        .table(table)
        .columns
        .iter()
        .map(|column| (column.name.clone(), column.nullable))
        .collect()
}

#[rstest]
#[case::create_table_not_null(&["CREATE TABLE orders (id int, status text, NOT NULL status);"], false)]
#[case::alter_table_add_not_null(
    &[
        "CREATE TABLE orders (id int, status text);",
        "ALTER TABLE orders ADD CONSTRAINT orders_status_nn NOT NULL status;",
    ],
    false
)]
#[case::alter_table_add_not_null_not_valid(
    &[
        "CREATE TABLE orders (id int, status text);",
        "ALTER TABLE orders ADD CONSTRAINT orders_status_nn NOT NULL status NOT VALID;",
    ],
    true
)]
fn not_null_table_constraint_replays_by_validity(
    #[case] sql_steps: &[&str],
    #[case] status_nullable: bool,
) {
    let catalog = replay_sql(sql_steps);
    assert_eq!(
        column_nullability(&catalog, "orders"),
        [
            ("id".to_string(), true),
            ("status".to_string(), status_nullable)
        ]
    );
}

#[rstest]
#[case::serial_in_create_table(&["CREATE TABLE orders (id bigserial, status text);"])]
#[case::identity_in_create_table(
    &["CREATE TABLE orders (id bigint GENERATED ALWAYS AS IDENTITY, status text);"]
)]
#[case::serial_in_add_column(
    &[
        "CREATE TABLE orders ();",
        "ALTER TABLE orders ADD COLUMN id serial, ADD COLUMN status text;",
    ]
)]
#[case::identity_in_add_column(
    &[
        "CREATE TABLE orders ();",
        "ALTER TABLE orders
             ADD COLUMN id int GENERATED BY DEFAULT AS IDENTITY,
             ADD COLUMN status text;",
    ]
)]
#[case::partition_of_a_parent_with_an_identity_column(
    &[
        "CREATE TABLE all_orders (id bigint GENERATED ALWAYS AS IDENTITY, status text)
             PARTITION BY LIST (status);",
        "CREATE TABLE orders PARTITION OF all_orders DEFAULT;",
    ]
)]
#[case::identity_dropped(
    &[
        "CREATE TABLE orders (id bigint GENERATED ALWAYS AS IDENTITY, status text);",
        "ALTER TABLE orders ALTER COLUMN id DROP IDENTITY;",
    ]
)]
fn serial_and_identity_columns_replay_as_not_null(#[case] sql_steps: &[&str]) {
    let catalog = replay_sql(sql_steps);
    assert_eq!(
        column_nullability(&catalog, "orders"),
        [("id".to_string(), false), ("status".to_string(), true)]
    );
}

#[test]
fn drop_not_null_makes_a_serial_column_nullable() {
    let catalog = replay_sql(&[
        "CREATE TABLE orders (id bigserial, status text);",
        "ALTER TABLE orders ALTER COLUMN id DROP NOT NULL;",
    ]);
    assert_eq!(
        column_nullability(&catalog, "orders"),
        [("id".to_string(), true), ("status".to_string(), true)]
    );
}

#[test]
fn test_drop_not_null_nonexistent_column() {
    let mut catalog = Catalog::new();

    let unit1 = make_unit(vec![
        CreateTable::test(qname("orders"))
            .with_columns(vec![col("id", "integer", false)])
            .into(),
    ]);
    apply(&mut catalog, &unit1);

    // DROP NOT NULL on a column that doesn't exist — should be a no-op.
    let unit2 = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: qname("orders"),
        actions: vec![AlterTableAction::DropNotNull {
            column_name: "ghost".to_string(),
        }],
    })]);
    apply(&mut catalog, &unit2);

    // Table still has its original column, no panic.
    let table = catalog.table("orders");
    assert_eq!(table.columns.len(), 1);
}

/// Helper: builds a catalog and returns (catalog, table_key, constraint_name)
/// for the drop-constraint-by-type rstest group.
fn drop_constraint_setup_fk() -> (Catalog, &'static str, &'static str) {
    let mut catalog = Catalog::new();
    let unit1 = make_unit(vec![create_table_with_inline_pk(qname("customers")).into()]);
    apply(&mut catalog, &unit1);
    let unit2 = make_unit(vec![
        CreateTable::test(qname("orders"))
            .with_columns(vec![
                col("id", "integer", false),
                col("customer_id", "integer", false),
            ])
            .with_constraints(vec![TableConstraint::ForeignKey {
                name: Some("fk_customer".to_string()),
                columns: vec!["customer_id".to_string()],
                ref_table: qname("customers"),
                ref_columns: vec!["id".to_string()],
                not_valid: false,
            }])
            .into(),
    ]);
    apply(&mut catalog, &unit2);
    (catalog, "orders", "fk_customer")
}

fn drop_constraint_setup_pk() -> (Catalog, &'static str, &'static str) {
    let mut catalog = Catalog::new();
    let unit1 = make_unit(vec![
        CreateTable::test(qname("orders"))
            .with_columns(vec![col("id", "integer", false)])
            .with_constraints(vec![TableConstraint::PrimaryKey {
                name: None,
                columns: vec!["id".to_string()],
                include_columns: vec![],
                using_index: None,
            }])
            .into(),
    ]);
    apply(&mut catalog, &unit1);
    (catalog, "orders", "orders_pkey")
}

fn drop_constraint_setup_unique() -> (Catalog, &'static str, &'static str) {
    let mut catalog = Catalog::new();
    let unit1 = make_unit(vec![
        CreateTable::test(qname("users"))
            .with_columns(vec![
                col("id", "integer", false),
                col("email", "text", false),
            ])
            .with_constraints(vec![TableConstraint::Unique {
                name: Some("uq_email".to_string()),
                columns: vec!["email".to_string()],
                include_columns: vec![],
                using_index: None,
            }])
            .into(),
    ]);
    apply(&mut catalog, &unit1);
    (catalog, "users", "uq_email")
}

fn drop_constraint_setup_check() -> (Catalog, &'static str, &'static str) {
    let mut catalog = Catalog::new();
    let unit1 = make_unit(vec![
        CreateTable::test(qname("orders"))
            .with_columns(vec![
                col("id", "integer", false),
                col("amount", "integer", false),
            ])
            .with_constraints(vec![TableConstraint::Check {
                name: Some("chk_positive".to_string()),
                expression: "(amount > 0)".to_string(),
                referenced_columns: vec!["amount".to_string()],
                not_valid: false,
            }])
            .into(),
    ]);
    apply(&mut catalog, &unit1);
    (catalog, "orders", "chk_positive")
}

fn drop_constraint_setup_exclude() -> (Catalog, &'static str, &'static str) {
    let mut catalog = Catalog::new();
    let unit1 = make_unit(vec![
        CreateTable::test(qname("bookings"))
            .with_columns(vec![
                col("id", "integer", false),
                col("room", "text", false),
                col("during", "tsrange", false),
            ])
            .with_constraints(vec![TableConstraint::Exclude {
                name: Some("excl_room_overlap".to_string()),
                elements: vec![],
                include_columns: vec![],
            }])
            .into(),
    ]);
    apply(&mut catalog, &unit1);
    (catalog, "bookings", "excl_room_overlap")
}

#[rstest]
#[case::fk(drop_constraint_setup_fk())]
#[case::pk(drop_constraint_setup_pk())]
#[case::unique(drop_constraint_setup_unique())]
#[case::check(drop_constraint_setup_check())]
#[case::exclude(drop_constraint_setup_exclude())]
fn test_drop_constraint_by_type(#[case] setup: (Catalog, &'static str, &'static str)) {
    let (mut catalog, table_key, constraint_name) = setup;

    // Verify constraint exists before drop.
    let table = catalog.table(table_key);
    assert!(
        !table.constraints.is_empty(),
        "Constraint should exist before DROP CONSTRAINT"
    );

    // Drop the constraint.
    let unit = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: qname(table_key),
        actions: vec![AlterTableAction::DropConstraint {
            constraint_name: constraint_name.to_string(),
        }],
    })]);
    apply(&mut catalog, &unit);

    let table = catalog.table(table_key);
    // For PK: also verify has_primary_key and synthetic index removal.
    if constraint_name == "orders_pkey" {
        assert!(
            !table.has_primary_key,
            "has_primary_key should be false after dropping PK"
        );
        assert!(
            !table.indexes.iter().any(|i| i.name == "orders_pkey"),
            "synthetic pkey index should be removed"
        );
    }
    // All cases: the single constraint should be gone after drop.
    assert!(
        table.constraints.is_empty(),
        "{constraint_name} should be removed after DROP CONSTRAINT, but found {:?}",
        table.constraints,
    );
}

#[test]
fn test_drop_custom_named_pk_constraint() {
    let mut catalog = Catalog::new();

    let unit1 = make_unit(vec![
        CreateTable::test(qname("orders"))
            .with_columns(vec![col("id", "integer", false)])
            .with_constraints(vec![TableConstraint::PrimaryKey {
                name: Some("pk_orders".to_string()),
                columns: vec!["id".to_string()],
                include_columns: vec![],
                using_index: None,
            }])
            .into(),
    ]);
    apply(&mut catalog, &unit1);

    assert!(catalog.table("orders").has_primary_key);

    let unit2 = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: qname("orders"),
        actions: vec![AlterTableAction::DropConstraint {
            constraint_name: "pk_orders".to_string(),
        }],
    })]);
    apply(&mut catalog, &unit2);

    let table = catalog.table("orders");
    assert!(
        !table.has_primary_key,
        "custom-named PK should be dropped by matching name"
    );
}

#[test]
fn test_drop_nonexistent_constraint() {
    let mut catalog = Catalog::new();

    let unit1 = make_unit(vec![
        CreateTable::test(qname("orders"))
            .with_columns(vec![col("id", "integer", false)])
            .into(),
    ]);
    apply(&mut catalog, &unit1);

    // Drop a constraint that doesn't exist — should be a no-op, no panic.
    let unit2 = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: qname("orders"),
        actions: vec![AlterTableAction::DropConstraint {
            constraint_name: "ghost_constraint".to_string(),
        }],
    })]);
    apply(&mut catalog, &unit2);

    let table = catalog.table("orders");
    assert_eq!(table.columns.len(), 1);
    assert!(table.constraints.is_empty());
}

#[test]
fn test_drop_constraint_preserves_others() {
    let mut catalog = Catalog::new();

    let unit1 = make_unit(vec![
        CreateTable::test(qname("orders"))
            .with_columns(vec![
                col("id", "integer", false),
                col("amount", "integer", false),
                col("email", "text", false),
            ])
            .with_constraints(vec![
                TableConstraint::Check {
                    name: Some("chk_positive".to_string()),
                    expression: "(amount > 0)".to_string(),
                    referenced_columns: vec!["amount".to_string()],
                    not_valid: false,
                },
                TableConstraint::Unique {
                    name: Some("uq_email".to_string()),
                    columns: vec!["email".to_string()],
                    include_columns: vec![],
                    using_index: None,
                },
            ])
            .into(),
    ]);
    apply(&mut catalog, &unit1);

    let table = catalog.table("orders");
    assert_eq!(
        table.constraints.len(),
        2,
        "should start with 2 constraints"
    );

    // Drop only the CHECK constraint.
    let unit2 = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: qname("orders"),
        actions: vec![AlterTableAction::DropConstraint {
            constraint_name: "chk_positive".to_string(),
        }],
    })]);
    apply(&mut catalog, &unit2);

    let table = catalog.table("orders");
    assert_eq!(
        table.constraints.len(),
        1,
        "should have 1 constraint remaining"
    );
    assert!(
        table
            .constraints
            .iter()
            .any(|c| matches!(c, ConstraintState::Unique { name, .. } if name == "uq_email")),
        "UNIQUE constraint should be preserved"
    );
    assert!(
        !table
            .constraints
            .iter()
            .any(|c| matches!(c, ConstraintState::Check { .. })),
        "CHECK constraint should be removed"
    );
}

/// Helper for VALIDATE CONSTRAINT tests. Returns (catalog, table, validate_name, expected_not_valid).
fn validate_constraint_setup_fk() -> (Catalog, &'static str, &'static str, bool) {
    let mut catalog = Catalog::new();
    let unit1 = make_unit(vec![create_table_with_inline_pk(qname("customers")).into()]);
    apply(&mut catalog, &unit1);
    let unit2 = make_unit(vec![
        CreateTable::test(qname("orders"))
            .with_columns(vec![
                col("id", "integer", false),
                col("customer_id", "integer", false),
            ])
            .with_constraints(vec![TableConstraint::ForeignKey {
                name: Some("fk_customer".to_string()),
                columns: vec!["customer_id".to_string()],
                ref_table: qname("customers"),
                ref_columns: vec!["id".to_string()],
                not_valid: true,
            }])
            .into(),
    ]);
    apply(&mut catalog, &unit2);
    // Validate the correct name -> not_valid should become false.
    (catalog, "orders", "fk_customer", false)
}

fn validate_constraint_setup_check() -> (Catalog, &'static str, &'static str, bool) {
    let mut catalog = Catalog::new();
    let unit1 = make_unit(vec![
        CreateTable::test(qname("orders"))
            .with_columns(vec![
                col("id", "integer", false),
                col("amount", "integer", false),
            ])
            .with_constraints(vec![TableConstraint::Check {
                name: Some("chk_positive".to_string()),
                expression: "(amount > 0)".to_string(),
                referenced_columns: vec!["amount".to_string()],
                not_valid: true,
            }])
            .into(),
    ]);
    apply(&mut catalog, &unit1);
    (catalog, "orders", "chk_positive", false)
}

fn validate_constraint_setup_nonexistent() -> (Catalog, &'static str, &'static str, bool) {
    let mut catalog = Catalog::new();
    let unit1 = make_unit(vec![
        CreateTable::test(qname("orders"))
            .with_columns(vec![col("id", "integer", false)])
            .with_constraints(vec![TableConstraint::Check {
                name: Some("chk_real".to_string()),
                expression: "(id > 0)".to_string(),
                referenced_columns: vec!["id".to_string()],
                not_valid: true,
            }])
            .into(),
    ]);
    apply(&mut catalog, &unit1);
    // Validating a non-matching name -> not_valid stays true.
    (catalog, "orders", "ghost_constraint", true)
}

fn validate_constraint_setup_already_valid() -> (Catalog, &'static str, &'static str, bool) {
    let mut catalog = Catalog::new();
    let unit1 = make_unit(vec![
        CreateTable::test(qname("orders"))
            .with_columns(vec![
                col("id", "integer", false),
                col("amount", "integer", false),
            ])
            .with_constraints(vec![TableConstraint::Check {
                name: Some("chk_positive".to_string()),
                expression: "(amount > 0)".to_string(),
                referenced_columns: vec!["amount".to_string()],
                not_valid: false, // already valid
            }])
            .into(),
    ]);
    apply(&mut catalog, &unit1);
    // Validating an already-valid constraint -> stays false.
    (catalog, "orders", "chk_positive", false)
}

#[rstest]
#[case::fk_not_valid_to_valid(validate_constraint_setup_fk())]
#[case::check_not_valid_to_valid(validate_constraint_setup_check())]
#[case::nonexistent_constraint_stays_not_valid(validate_constraint_setup_nonexistent())]
#[case::already_valid_stays_valid(validate_constraint_setup_already_valid())]
fn test_validate_constraint(#[case] setup: (Catalog, &'static str, &'static str, bool)) {
    let (mut catalog, table_key, validate_name, expected_not_valid) = setup;

    let unit = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: qname(table_key),
        actions: vec![AlterTableAction::ValidateConstraint {
            constraint_name: validate_name.to_string(),
        }],
    })]);
    apply(&mut catalog, &unit);

    let table = catalog.table(table_key);
    // Every constraint in the table should have the expected not_valid state.
    for constraint in &table.constraints {
        let actual_not_valid = match constraint {
            ConstraintState::ForeignKey { not_valid, .. } => *not_valid,
            ConstraintState::Check { not_valid, .. } => *not_valid,
            _ => continue,
        };
        assert_eq!(
            actual_not_valid, expected_not_valid,
            "After VALIDATE CONSTRAINT '{validate_name}', not_valid should be {expected_not_valid}"
        );
    }
}

#[test]
fn test_drop_unique_constraint_removes_backing_index() {
    let mut catalog = Catalog::new();

    // Create table, then add a unique index and a UNIQUE constraint via USING INDEX.
    let unit1 = make_unit(vec![
        CreateTable::test(qname("users"))
            .with_columns(vec![
                col("id", "integer", false),
                col("email", "text", false),
            ])
            .into(),
    ]);
    apply(&mut catalog, &unit1);

    let unit2 = make_unit(vec![IrNode::CreateIndex(CreateIndex {
        index_name: Some("uq_email".to_string()),
        table_name: qname("users"),
        columns: vec![IndexColumn::Column("email".to_string())],
        include_columns: vec![],
        key_options: vec![],
        unique: true,
        concurrent: true,
        if_not_exists: false,
        where_clause: None,
        only: false,
        access_method: IndexState::DEFAULT_ACCESS_METHOD.to_string(),
    })]);
    apply(&mut catalog, &unit2);

    let unit3 = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: qname("users"),
        actions: vec![AlterTableAction::add_constraint(TableConstraint::Unique {
            name: Some("uq_email".to_string()),
            columns: vec![],
            include_columns: vec![],
            using_index: Some("uq_email".to_string()),
        })],
    })]);
    apply(&mut catalog, &unit3);

    let table = catalog.table("users");
    assert!(
        table.indexes.iter().any(|i| i.name == "uq_email"),
        "backing index should exist before drop"
    );
    assert!(
        table
            .constraints
            .iter()
            .any(|c| matches!(c, ConstraintState::Unique { name, .. } if name == "uq_email")),
        "UNIQUE constraint should exist before drop"
    );

    // DROP CONSTRAINT should remove both the constraint and backing index.
    let unit4 = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: qname("users"),
        actions: vec![AlterTableAction::DropConstraint {
            constraint_name: "uq_email".to_string(),
        }],
    })]);
    apply(&mut catalog, &unit4);

    let table = catalog.table("users");
    assert!(
        !table
            .constraints
            .iter()
            .any(|c| matches!(c, ConstraintState::Unique { .. })),
        "UNIQUE constraint should be removed"
    );
    assert!(
        !table.indexes.iter().any(|i| i.name == "uq_email"),
        "backing index should be removed when constraint is dropped"
    );
    // Verify the reverse map is also cleaned up.
    assert!(
        catalog.get_index(&rel("uq_email")).is_none(),
        "index should be unregistered from reverse map"
    );
}

#[test]
fn test_set_default_on_column() {
    let mut catalog = Catalog::new();
    let unit1 = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![col("val", "integer", false)])
            .into(),
    ]);
    apply(&mut catalog, &unit1);

    // Column should have no default initially.
    let table = catalog.table("t");
    assert!(!table.get_column("val").unwrap().has_default);
    assert!(table.get_column("val").unwrap().default_expr.is_none());

    // SET DEFAULT 0
    let unit2 = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: qname("t"),
        actions: vec![AlterTableAction::SetDefault {
            column_name: "val".to_string(),
            default_expr: DefaultExpr::Literal("0".to_string()),
        }],
    })]);
    apply(&mut catalog, &unit2);

    let table = catalog.table("t");
    let col = table.get_column("val").unwrap();
    assert!(
        col.has_default,
        "has_default should be true after SET DEFAULT"
    );
    assert_eq!(
        col.default_expr,
        Some(DefaultExpr::Literal("0".to_string())),
        "default_expr should be Literal(\"0\")"
    );
}

#[test]
fn test_drop_default_on_column() {
    let mut catalog = Catalog::new();
    let unit1 = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![
                ColumnDef::test("val", "integer")
                    .with_nullable(false)
                    .with_default(DefaultExpr::Literal("0".to_string())),
            ])
            .into(),
    ]);
    apply(&mut catalog, &unit1);

    // Column should have default initially.
    let table = catalog.table("t");
    assert!(table.get_column("val").unwrap().has_default);

    // DROP DEFAULT
    let unit2 = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: qname("t"),
        actions: vec![AlterTableAction::DropDefault {
            column_name: "val".to_string(),
        }],
    })]);
    apply(&mut catalog, &unit2);

    let table = catalog.table("t");
    let col = table.get_column("val").unwrap();
    assert!(
        !col.has_default,
        "has_default should be false after DROP DEFAULT"
    );
    assert!(
        col.default_expr.is_none(),
        "default_expr should be None after DROP DEFAULT"
    );
}

#[rstest]
#[case::set_default_nonexistent_column(
    AlterTableAction::SetDefault {
        column_name: "nonexistent".to_string(),
        default_expr: DefaultExpr::Literal("0".to_string()),
    },
    "t",
    false  // column starts WITHOUT default
)]
#[case::drop_default_nonexistent_column(
    AlterTableAction::DropDefault {
        column_name: "nonexistent".to_string(),
    },
    "t",
    true  // column starts WITH default
)]
#[case::set_default_nonexistent_table(
    AlterTableAction::SetDefault {
        column_name: "col".to_string(),
        default_expr: DefaultExpr::Literal("0".to_string()),
    },
    "nonexistent",
    false  // no table
)]
#[case::drop_default_nonexistent_table(
    AlterTableAction::DropDefault {
        column_name: "col".to_string(),
    },
    "nonexistent",
    false  // no table
)]
fn test_set_or_drop_default_on_nonexistent_target_is_noop(
    #[case] action: AlterTableAction<QualifiedName>,
    #[case] table_name: &str,
    #[case] col_has_default: bool,
) {
    let mut catalog = Catalog::new();

    if table_name == "t" {
        let col_def = if col_has_default {
            ColumnDef::test("val", "integer")
                .with_nullable(false)
                .with_default(DefaultExpr::Literal("0".to_string()))
        } else {
            col("val", "integer", false)
        };
        let unit1 = make_unit(vec![
            CreateTable::test(qname("t"))
                .with_columns(vec![col_def])
                .into(),
        ]);
        apply(&mut catalog, &unit1);
    }

    // Apply action targeting nonexistent column or table.
    let unit = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: qname(table_name),
        actions: vec![action],
    })]);
    apply(&mut catalog, &unit);

    if table_name == "t" {
        let table = catalog.table("t");
        assert_eq!(
            table.get_column("val").unwrap().has_default,
            col_has_default,
            "existing column's default state should be unaffected"
        );
    } else {
        catalog.assert_no_table(table_name);
    }
}

#[test]
fn test_set_default_overwrites_existing_default() {
    let mut catalog = Catalog::new();
    let unit1 = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![
                ColumnDef::test("val", "text")
                    .with_nullable(false)
                    .with_default(DefaultExpr::Literal("old".to_string())),
            ])
            .into(),
    ]);
    apply(&mut catalog, &unit1);

    // Column should have "old" default.
    let table = catalog.table("t");
    assert_eq!(
        table.get_column("val").unwrap().default_expr,
        Some(DefaultExpr::Literal("old".to_string()))
    );

    // SET DEFAULT 'new' — overwrites existing default.
    let unit2 = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: qname("t"),
        actions: vec![AlterTableAction::SetDefault {
            column_name: "val".to_string(),
            default_expr: DefaultExpr::Literal("new".to_string()),
        }],
    })]);
    apply(&mut catalog, &unit2);

    let table = catalog.table("t");
    let col = table.get_column("val").unwrap();
    assert!(col.has_default, "has_default should still be true");
    assert_eq!(
        col.default_expr,
        Some(DefaultExpr::Literal("new".to_string())),
        "default_expr should be overwritten to 'new'"
    );
}

#[test]
fn test_set_default_function_call_preserved() {
    let mut catalog = Catalog::new();
    let unit1 = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![col("token", "uuid", true)])
            .into(),
    ]);
    apply(&mut catalog, &unit1);

    // SET DEFAULT gen_random_uuid()
    let unit2 = make_unit(vec![IrNode::AlterTable(AlterTable {
        only: false,
        name: qname("t"),
        actions: vec![AlterTableAction::SetDefault {
            column_name: "token".to_string(),
            default_expr: DefaultExpr::FunctionCall {
                name: "gen_random_uuid".to_string(),
                args: vec![],
                calls_in_args: vec![],
            },
        }],
    })]);
    apply(&mut catalog, &unit2);

    let table = catalog.table("t");
    let col = table.get_column("token").unwrap();
    assert!(
        col.has_default,
        "has_default should be true after SET DEFAULT"
    );
    assert_eq!(
        col.default_expr,
        Some(DefaultExpr::FunctionCall {
            name: "gen_random_uuid".to_string(),
            args: vec![],
            calls_in_args: vec![],
        }),
        "FunctionCall default should be preserved in catalog"
    );
}

#[test]
fn test_gin_index_does_not_cover_fk() {
    let catalog = CatalogBuilder::new()
        .table("orders", |t| {
            t.column("tags", "text[]", false).index_with_method(
                "idx_tags_gin",
                &["tags"],
                false,
                "gin",
            );
        })
        .build();

    let orders = catalog.table("orders");
    assert!(
        !orders.has_indexed_fk_column(&["tags".to_string()]),
        "GIN index should NOT satisfy FK coverage"
    );
}

#[test]
fn test_btree_index_covers_fk() {
    let catalog = CatalogBuilder::new()
        .table("orders", |t| {
            t.column("customer_id", "integer", false).index(
                "idx_customer",
                &["customer_id"],
                false,
            );
        })
        .build();

    let orders = catalog.table("orders");
    assert!(
        orders.has_indexed_fk_column(&["customer_id".to_string()]),
        "btree index should satisfy FK coverage"
    );
}

#[test]
fn test_replay_preserves_access_method() {
    let mut catalog = Catalog::new();
    let unit = make_unit(vec![
        CreateTable::test(qname("t"))
            .with_columns(vec![col("tags", "text[]", false)])
            .into(),
        CreateIndex::test(Some("idx_tags".to_string()), qname("t"))
            .with_columns(vec![IndexColumn::Column("tags".to_string())])
            .with_access_method("gin")
            .into(),
    ]);
    apply(&mut catalog, &unit);

    let table = catalog.table("t");
    let idx = table.indexes.iter().find(|i| i.name == "idx_tags").unwrap();
    assert_eq!(
        idx.access_method, "gin",
        "access_method should be preserved through replay"
    );
    assert!(!idx.is_btree(), "GIN index should not be btree");
}

mod collision_suffixes;
mod create_index_onto_taken_name;
mod drop_index_of_constraint;
mod generated_names;
mod hypertables;
mod implicit_index_names;
mod inline_primary_key;
mod name_index_upkeep;
mod not_null_on_partitioned_parent;
mod primary_key_not_null;
mod rename_constraint;
mod rename_index;
mod rename_onto_taken_name;
mod schema_scoped_indexes;
mod tables_before_unit;
mod temporary_tables;
mod using_index_of_another_table;
mod warning_location;

#[rstest]
#[case::identity_always("id integer GENERATED ALWAYS AS IDENTITY", true)]
#[case::identity_by_default("id integer GENERATED BY DEFAULT AS IDENTITY", true)]
#[case::plain("id integer NOT NULL", false)]
#[case::serial("id serial", false)]
#[case::generated_from_an_expression(
    "code integer, id integer GENERATED ALWAYS AS (code * 2) STORED",
    false
)]
fn test_a_column_is_an_identity_column_when_it_is_declared_as_one(
    #[case] columns: &str,
    #[case] is_identity: bool,
) {
    let created = replay_sql(&[&format!("CREATE TABLE created ({columns});")]);
    let altered = replay_sql(&[
        "CREATE TABLE altered (note text);",
        &format!(
            "ALTER TABLE altered ADD COLUMN {};",
            columns.replace(", ", ", ADD COLUMN ")
        ),
    ]);

    for (catalog, table) in [(&created, "created"), (&altered, "altered")] {
        let column = catalog.table(table).get_column("id").expect("column id");
        assert_eq!(column.is_identity, is_identity, "{table}");
    }
}

#[rstest]
#[case::virtual_keyword(
    "total integer, id integer GENERATED ALWAYS AS (total * 2) VIRTUAL",
    true
)]
#[case::no_storage_keyword("total integer, id integer GENERATED ALWAYS AS (total * 2)", true)]
#[case::stored(
    "total integer, id integer GENERATED ALWAYS AS (total * 2) STORED",
    false
)]
#[case::identity("id integer GENERATED ALWAYS AS IDENTITY", false)]
#[case::plain("id integer NOT NULL", false)]
fn test_a_column_is_a_virtual_generated_column_when_it_is_declared_as_one(
    #[case] columns: &str,
    #[case] is_virtual_generated: bool,
) {
    let created = replay_sql(&[&format!("CREATE TABLE created ({columns});")]);
    let altered = replay_sql(&[
        "CREATE TABLE altered (note text);",
        &format!(
            "ALTER TABLE altered ADD COLUMN {};",
            columns.replace(", ", ", ADD COLUMN ")
        ),
    ]);

    for (catalog, table) in [(&created, "created"), (&altered, "altered")] {
        let column = catalog.table(table).get_column("id").expect("column id");
        assert_eq!(column.is_virtual_generated, is_virtual_generated, "{table}");
    }
}

#[test]
fn test_a_partition_has_the_virtual_generated_columns_of_its_parent() {
    let catalog = replay_sql(&[
        "CREATE TABLE parent (total integer, doubled integer GENERATED ALWAYS AS (total * 2) VIRTUAL) \
             PARTITION BY RANGE (total);",
        "CREATE TABLE child PARTITION OF parent FOR VALUES FROM (0) TO (10);",
    ]);

    let doubled = catalog
        .table("child")
        .get_column("doubled")
        .expect("column doubled");
    assert!(doubled.is_virtual_generated);
}

#[rstest]
#[case::stored("STORED")]
#[case::virtual_keyword("VIRTUAL")]
fn test_set_expression_changes_nothing_the_catalog_holds(#[case] storage: &str) {
    let create = format!(
        "CREATE TABLE t (total integer, doubled integer GENERATED ALWAYS AS (total * 2) {storage});"
    );
    let before = replay_sql(&[&create]);

    let after = replayed_on(
        &before,
        "ALTER TABLE t ALTER COLUMN doubled SET EXPRESSION AS (total * 3);",
    );

    after.assert_same_state_as(&before);
}

#[test]
fn test_rename_column_renames_it_in_a_partial_index_predicate() {
    let catalog = replay_sql(&[
        "CREATE TABLE t (id integer, total integer, old_total integer);",
        "CREATE INDEX t_total_idx ON t (total) WHERE old_total > 0 AND old_total_note(id) <> 'old_total';",
        "ALTER TABLE t RENAME COLUMN old_total TO doubled;",
    ]);

    let index = &catalog.table("t").indexes[0];
    assert_eq!(
        index.where_clause.as_deref(),
        Some("doubled > 0 AND old_total_note(id) <> 'old_total'")
    );
    assert!(index.depends_on_column("doubled"));
    assert!(!index.depends_on_column("old_total"));
}

fn catalogs_visited_by_map_with_state_before(catalog: &Catalog, sql: &str) -> Vec<*const Catalog> {
    let units = steps_from_sql(&[sql], TEST_DEFAULT_SCHEMA);
    let statements = units.first().map_or(&[][..], |unit| &unit.statements[..]);
    map_with_state_before(catalog, statements, |state, _| std::ptr::from_ref(state))
}

#[test]
fn map_with_state_before_visits_nothing_for_no_statements() {
    let catalog = replay_sql(&["CREATE TABLE orders (id bigint PRIMARY KEY);"]);

    let visited = catalogs_visited_by_map_with_state_before(&catalog, "");

    assert_eq!(visited, []);
}

#[test]
fn map_with_state_before_gives_a_single_statement_the_catalog_itself() {
    let catalog = replay_sql(&["CREATE TABLE orders (id bigint PRIMARY KEY);"]);

    let visited = catalogs_visited_by_map_with_state_before(
        &catalog,
        "ALTER TABLE orders ADD COLUMN note text;",
    );

    assert_eq!(visited, [std::ptr::from_ref(&catalog)]);
}

#[test]
fn map_with_state_before_gives_several_statements_a_copy_of_the_catalog() {
    let catalog = replay_sql(&["CREATE TABLE orders (id bigint PRIMARY KEY);"]);

    let visited = catalogs_visited_by_map_with_state_before(
        &catalog,
        "ALTER TABLE orders ADD COLUMN note text; ALTER TABLE orders DROP COLUMN note;",
    );

    assert_eq!(visited.len(), 2);
    assert!(!visited.contains(&std::ptr::from_ref(&catalog)));
    assert!(catalog.table("orders").get_column("note").is_none());
}

#[rstest]
#[case::made_by_create_table_as(&["CREATE TABLE staging AS SELECT 1 AS id;"], "staging", true)]
#[case::made_by_create_materialized_view(
    &["CREATE MATERIALIZED VIEW staging AS SELECT 1 AS id;"],
    "staging",
    true
)]
#[case::under_the_name_a_rename_gave_it(
    &["CREATE TABLE staging AS SELECT 1 AS id; ALTER TABLE staging RENAME TO staged;"],
    "staged",
    true
)]
#[case::under_the_name_a_rename_took_from_it(
    &["CREATE TABLE staging AS SELECT 1 AS id; ALTER TABLE staging RENAME TO staged;"],
    "staging",
    false
)]
#[case::after_a_rename_onto_a_taken_name(
    &["CREATE TABLE taken (id bigint);
       CREATE TABLE staging AS SELECT 1 AS id;
       ALTER TABLE staging RENAME TO taken;"],
    "staging",
    true
)]
#[case::dropped(
    &["CREATE TABLE staging AS SELECT 1 AS id;", "DROP TABLE staging;"],
    "staging",
    false
)]
#[case::dropped_with_its_schema(
    &["CREATE SCHEMA audit; CREATE TABLE audit.staging AS SELECT 1 AS id;", "DROP SCHEMA audit CASCADE;"],
    "audit.staging",
    false
)]
#[case::dropped_and_created_as_a_table(
    &["CREATE TABLE staging AS SELECT 1 AS id; DROP TABLE staging; CREATE TABLE staging (id bigint);"],
    "staging",
    false
)]
#[case::a_view_under_the_name_of_a_dropped_materialized_view(
    &["CREATE MATERIALIZED VIEW staging AS SELECT 1 AS id;
       DROP MATERIALIZED VIEW staging;
       CREATE VIEW staging AS SELECT 1 AS id;"],
    "staging",
    false
)]
#[case::a_view(&["CREATE VIEW staging AS SELECT 1 AS id;"], "staging", false)]
#[case::a_table(&["CREATE TABLE staging (id bigint);"], "staging", false)]
#[case::temporary(&["CREATE TEMPORARY TABLE staging AS SELECT 1 AS id;"], "staging", false)]
#[case::selected_into_a_temporary_table(&["SELECT 1 AS id INTO TEMPORARY staging;"], "staging", false)]
#[case::written_into_pg_temp(&["CREATE TABLE pg_temp.staging AS SELECT 1 AS id;"], "pg_temp.staging", false)]
#[case::a_table_under_the_name_of_a_dropped_materialized_view(
    &["CREATE MATERIALIZED VIEW staging AS SELECT 1 AS id;
       DROP MATERIALIZED VIEW staging;
       CREATE TABLE staging (id bigint);"],
    "staging",
    false
)]
fn a_relation_counts_as_made_from_a_query_until_replay_sees_it_dropped_or_renamed_away(
    #[case] migrations: &[&str],
    #[case] name: &str,
    #[case] made_from_a_query: bool,
) {
    let catalog = replay_sql(migrations);

    assert_eq!(
        catalog.is_made_from_a_query(&crate::catalog::builder::test_relation(name)),
        made_from_a_query
    );
}
