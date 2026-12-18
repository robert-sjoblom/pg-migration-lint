use super::*;
use crate::parser::ir::{ConstraintOrigin, DetachPartitionMode};
use rstest::rstest;

mod constraints;
mod indexes;
mod statement_by_statement;
mod transactions;

#[rstest]
#[case::grant("GRANT SELECT ON orders TO readonly;")]
#[case::comment_on("COMMENT ON TABLE orders IS 'Order table';")]
#[case::drop_view("DROP VIEW my_view;")]
#[case::drop_sequence("DROP SEQUENCE my_seq;")]
#[case::drop_type("DROP TYPE my_type;")]
#[case::create_function(
    "CREATE FUNCTION add(a int, b int) RETURNS int AS 'SELECT a + b' LANGUAGE sql;"
)]
#[case::create_extension("CREATE EXTENSION IF NOT EXISTS pgcrypto;")]
#[case::create_type("CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy');")]
#[case::select("SELECT * FROM foo;")]
#[case::set("SET search_path TO myschema;")]
#[case::revoke("REVOKE SELECT ON orders FROM readonly;")]
#[case::create_trigger(
    "CREATE TRIGGER trg BEFORE INSERT ON foo FOR EACH ROW EXECUTE FUNCTION bar();"
)]
#[case::alter_sequence_rename("ALTER SEQUENCE my_seq RENAME TO new_seq;")]
#[case::alter_domain_rename_constraint("ALTER DOMAIN positive_int RENAME CONSTRAINT c TO d;")]
#[case::drop_function("DROP FUNCTION my_func(int);")]
#[case::create_schema("CREATE SCHEMA myschema;")]
#[case::alter_sequence("ALTER SEQUENCE order_seq RESTART WITH 1000;")]
#[case::vacuum_plain("VACUUM orders;")]
#[case::alter_index_set("ALTER INDEX idx_foo SET (fillfactor = 70);")]
#[case::savepoint("SAVEPOINT before_backfill;")]
#[case::release_savepoint("RELEASE SAVEPOINT before_backfill;")]
#[case::release("RELEASE before_backfill;")]
#[case::rollback_to_savepoint("ROLLBACK TO SAVEPOINT before_backfill;")]
#[case::rollback_to("ROLLBACK TO before_backfill;")]
#[case::prepare_transaction("PREPARE TRANSACTION 'gid_1';")]
#[case::commit_prepared("COMMIT PREPARED 'gid_1';")]
#[case::rollback_prepared("ROLLBACK PREPARED 'gid_1';")]
fn test_parse_ignored_statements(#[case] sql: &str) {
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1, "Expected exactly 1 node for: {sql}");
    assert!(
        matches!(nodes[0].node, IrNode::Ignored { .. }),
        "Expected IrNode::Ignored for: {sql}, got: {:?}",
        nodes[0].node
    );
}

#[test]
fn test_line_at_first_line() {
    assert_eq!(LineIndex::new("hello\nworld").line_at(0), 1);
    assert_eq!(LineIndex::new("hello\nworld").line_at(3), 1);
}

#[test]
fn test_line_at_second_line() {
    assert_eq!(LineIndex::new("hello\nworld").line_at(6), 2);
    assert_eq!(LineIndex::new("hello\nworld").line_at(10), 2);
}

#[test]
fn test_line_at_a_newline_is_the_line_it_ends() {
    assert_eq!(LineIndex::new("hello\nworld").line_at(5), 1);
}

#[test]
fn test_line_at_multi_line() {
    let source = "line1\nline2\nline3\nline4";
    assert_eq!(LineIndex::new(source).line_at(0), 1);
    assert_eq!(LineIndex::new(source).line_at(6), 2);
    assert_eq!(LineIndex::new(source).line_at(12), 3);
    assert_eq!(LineIndex::new(source).line_at(18), 4);
}

#[test]
fn test_line_at_past_the_end_is_the_last_line() {
    assert_eq!(LineIndex::new("hello").line_at(999), 1);
    assert_eq!(LineIndex::new("hello\nworld").line_at(999), 2);
}

#[test]
fn test_line_at_counts_crlf_and_empty_lines_once_each() {
    let source = "a\r\n\r\n\nb";
    assert_eq!(LineIndex::new(source).line_at(0), 1);
    assert_eq!(LineIndex::new(source).line_at(2), 1);
    assert_eq!(LineIndex::new(source).line_at(3), 2);
    assert_eq!(LineIndex::new(source).line_at(5), 3);
    assert_eq!(LineIndex::new(source).line_at(6), 4);
}

#[test]
fn test_line_at_inside_a_multibyte_character() {
    let source = "é\né";
    assert_eq!(LineIndex::new(source).line_at(1), 1);
    assert_eq!(LineIndex::new(source).line_at(4), 2);
}

#[test]
fn test_line_at_in_an_empty_source() {
    assert_eq!(LineIndex::new("").line_at(0), 1);
}

#[test]
fn every_statement_of_a_long_file_gets_its_own_line() {
    let source: String = (0..2000)
        .map(|row| format!("INSERT INTO seed (id) VALUES ({row});\n"))
        .collect();

    let nodes = parse_sql(&source);

    assert_eq!(nodes.len(), 2000);
    for (index, node) in nodes.iter().enumerate() {
        assert_eq!(
            (node.span.start_line, node.span.end_line),
            (index + 1, index + 1)
        );
    }
}

#[test]
fn test_parse_create_table() {
    let sql = "CREATE TABLE orders (id integer PRIMARY KEY, status text NOT NULL);";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert_eq!(ct.name, QualifiedName::unqualified("orders"));
            assert_eq!(ct.columns.len(), 2);
            assert_eq!(ct.columns[0].name, "id");
            assert_eq!(ct.columns[0].type_name.name, "int4");
            assert!(ct.columns[0].is_inline_pk);
            assert!(!ct.columns[0].nullable);
            assert_eq!(ct.columns[1].name, "status");
            assert_eq!(ct.columns[1].type_name.name, "text");
            assert!(!ct.columns[1].nullable);
            assert!(!ct.if_not_exists);
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_create_table_with_schema() {
    let sql = "CREATE TABLE myschema.orders (id int);";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert_eq!(ct.name, QualifiedName::qualified("myschema", "orders"));
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_serial_type() {
    let sql = "CREATE TABLE t (id serial);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert_eq!(ct.columns[0].type_name.name, "int4");
            assert!(
                matches!(ct.columns[0].default_expr, Some(DefaultExpr::FunctionCall { ref name, .. }) if name == "nextval")
            );
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_bigserial_type() {
    let sql = "CREATE TABLE t (id bigserial);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert_eq!(ct.columns[0].type_name.name, "int8");
            assert!(ct.columns[0].default_expr.is_some());
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_smallserial_type() {
    let sql = "CREATE TABLE t (id smallserial);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert_eq!(ct.columns[0].type_name.name, "int2");
            assert!(
                matches!(ct.columns[0].default_expr, Some(DefaultExpr::FunctionCall { ref name, .. }) if name == "nextval")
            );
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_varchar_with_modifier() {
    let sql = "CREATE TABLE t (name varchar(100));";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert_eq!(ct.columns[0].type_name.name, "varchar");
            assert_eq!(ct.columns[0].type_name.modifiers, vec![100]);
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_numeric_with_modifiers() {
    let sql = "CREATE TABLE t (price numeric(10,2));";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert_eq!(ct.columns[0].type_name.name, "numeric");
            assert_eq!(ct.columns[0].type_name.modifiers, vec![10, 2]);
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_type_canonicalization() {
    // All integer aliases should map to int4
    for sql in &[
        "CREATE TABLE t (col int);",
        "CREATE TABLE t (col integer);",
        "CREATE TABLE t (col int4);",
    ] {
        let nodes = parse_sql(sql);
        match &nodes[0].node {
            IrNode::CreateTable(ct) => {
                assert_eq!(ct.columns[0].type_name.name, "int4", "Failed for: {}", sql);
            }
            other => panic!("Expected CreateTable for {}, got: {:?}", sql, other),
        }
    }
}

#[rstest]
#[case::timestamptz("timestamptz", "timestamptz", &[])]
#[case::timestamptz_with_precision("timestamptz(3)", "timestamptz", &[3])]
#[case::with_time_zone("timestamp with time zone", "timestamptz", &[])]
#[case::with_time_zone_and_precision("timestamp(3) with time zone", "timestamptz", &[3])]
#[case::timestamp("timestamp", "timestamp", &[])]
#[case::timestamp_with_precision("timestamp(3)", "timestamp", &[3])]
#[case::without_time_zone("timestamp without time zone", "timestamp", &[])]
#[case::without_time_zone_and_precision("timestamp(3) without time zone", "timestamp", &[3])]
fn every_timestamp_spelling_parses_to_the_short_name_and_its_precision(
    #[case] spelling: &str,
    #[case] name: &str,
    #[case] precision: &[i64],
) {
    let created = parse_sql(&format!("CREATE TABLE t (col {spelling});"));
    let altered = parse_sql(&format!("ALTER TABLE t ALTER COLUMN col TYPE {spelling};"));

    let IrNode::CreateTable(create_table) = &created[0].node else {
        panic!("expected CreateTable, got {:?}", created[0].node);
    };
    let IrNode::AlterTable(alter_table) = &altered[0].node else {
        panic!("expected AlterTable, got {:?}", altered[0].node);
    };
    let AlterTableAction::AlterColumnType { new_type, .. } = &alter_table.actions[0] else {
        panic!("expected AlterColumnType, got {:?}", alter_table.actions[0]);
    };

    let expected = TypeName::with_modifiers(name, precision.to_vec());
    assert_eq!(create_table.columns[0].type_name, expected);
    assert_eq!(new_type, &expected);
}

#[test]
fn test_parse_default_literal() {
    let sql = "CREATE TABLE t (col int DEFAULT 0);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert_eq!(
                ct.columns[0].default_expr,
                Some(DefaultExpr::Literal("0".to_string()))
            );
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_default_function_call() {
    let sql = "CREATE TABLE t (col timestamp DEFAULT now());";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => match &ct.columns[0].default_expr {
            Some(DefaultExpr::FunctionCall { name, .. }) => {
                assert_eq!(name, "now");
            }
            other => panic!("Expected FunctionCall default, got: {:?}", other),
        },
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_default_string_literal() {
    let sql = "CREATE TABLE t (col text DEFAULT 'active');";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert_eq!(
                ct.columns[0].default_expr,
                Some(DefaultExpr::Literal("active".to_string()))
            );
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_table_level_primary_key() {
    let sql = "CREATE TABLE t (id int, name text, PRIMARY KEY (id));";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert!(
                ct.constraints.iter().any(|c| matches!(
                    c,
                    TableConstraint::PrimaryKey { columns, .. } if columns == &["id"]
                )),
                "Expected PrimaryKey constraint, got: {:?}",
                ct.constraints
            );
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_inline_primary_key() {
    let sql = "CREATE TABLE t (id int PRIMARY KEY);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert!(ct.columns[0].is_inline_pk);
            assert!(ct.constraints.iter().any(|c| matches!(
                c,
                TableConstraint::PrimaryKey { columns, .. } if columns == &["id"]
            )),);
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_table_level_foreign_key() {
    let sql = "CREATE TABLE orders (customer_id int, FOREIGN KEY (customer_id) REFERENCES customers(id));";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert!(
                ct.constraints.iter().any(|c| matches!(
                    c,
                    TableConstraint::ForeignKey {
                        columns, ref_table, ref_columns, ..
                    } if columns == &["customer_id"]
                        && ref_table == &QualifiedName::unqualified("customers")
                        && ref_columns == &["id"]
                )),
                "Expected ForeignKey constraint, got: {:?}",
                ct.constraints
            );
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_inline_foreign_key() {
    let sql = "CREATE TABLE orders (customer_id int REFERENCES customers(id));";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert!(
                ct.constraints.iter().any(|c| matches!(
                    c,
                    TableConstraint::ForeignKey {
                        columns, ref_table, ref_columns, ..
                    } if columns == &["customer_id"]
                        && ref_table == &QualifiedName::unqualified("customers")
                        && ref_columns == &["id"]
                )),
                "Expected ForeignKey constraint, got: {:?}",
                ct.constraints
            );
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_unique_constraint() {
    let sql = "CREATE TABLE t (email text, UNIQUE (email));";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert!(ct.constraints.iter().any(|c| matches!(
                c,
                TableConstraint::Unique { columns, .. } if columns == &["email"]
            )),);
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_table_add_column() {
    let sql = "ALTER TABLE orders ADD COLUMN status text NOT NULL DEFAULT 'pending';";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.name, QualifiedName::unqualified("orders"));
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::AddColumn(col) => {
                    assert_eq!(col.name, "status");
                    assert_eq!(col.type_name.name, "text");
                    assert!(!col.nullable);
                    assert_eq!(
                        col.default_expr,
                        Some(DefaultExpr::Literal("pending".to_string()))
                    );
                }
                other => panic!("Expected AddColumn, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_table_drop_column() {
    let sql = "ALTER TABLE orders DROP COLUMN old_field;";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::DropColumn { name } => {
                    assert_eq!(name, "old_field");
                }
                other => panic!("Expected DropColumn, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_table_add_constraint() {
    let sql = "ALTER TABLE orders ADD CONSTRAINT fk_customer FOREIGN KEY (customer_id) REFERENCES customers(id);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::AddConstraint { constraint: tc, .. } => match tc {
                    TableConstraint::ForeignKey {
                        name,
                        columns,
                        ref_table,
                        ref_columns,
                        ..
                    } => {
                        assert_eq!(name.as_deref(), Some("fk_customer"));
                        assert_eq!(columns, &["customer_id"]);
                        assert_eq!(ref_table, &QualifiedName::unqualified("customers"));
                        assert_eq!(ref_columns, &["id"]);
                    }
                    other => panic!("Expected ForeignKey, got: {:?}", other),
                },
                other => panic!("Expected AddConstraint, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_table_alter_column_type() {
    let sql = "ALTER TABLE orders ALTER COLUMN status TYPE varchar(100);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::AlterColumnType {
                    column_name,
                    new_type,
                    old_type,
                    using,
                } => {
                    assert_eq!(column_name, "status");
                    assert_eq!(new_type.name, "varchar");
                    assert_eq!(new_type.modifiers, vec![100]);
                    assert!(old_type.is_none());
                    assert!(using.is_none());
                }
                other => panic!("Expected AlterColumnType, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_table_set_not_null() {
    let sql = "ALTER TABLE orders ALTER COLUMN price SET NOT NULL;";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::SetNotNull { column_name } => {
                    assert_eq!(column_name, "price");
                }
                other => panic!("Expected SetNotNull, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[rstest]
#[case::cascade("DROP SCHEMA myschema CASCADE;", "myschema", true, false)]
#[case::if_exists_no_cascade("DROP SCHEMA IF EXISTS myschema;", "myschema", false, true)]
#[case::if_exists_cascade("DROP SCHEMA IF EXISTS myschema CASCADE;", "myschema", true, true)]
#[case::plain("DROP SCHEMA myschema;", "myschema", false, false)]
#[case::restrict("DROP SCHEMA myschema RESTRICT;", "myschema", false, false)]
fn test_parse_drop_schema_flags(
    #[case] sql: &str,
    #[case] expected_schema: &str,
    #[case] expected_cascade: bool,
    #[case] expected_if_exists: bool,
) {
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::DropSchema(ds) => {
            assert_eq!(ds.schema_name, expected_schema);
            assert_eq!(ds.cascade, expected_cascade);
            assert_eq!(ds.if_exists, expected_if_exists);
        }
        other => panic!("Expected DropSchema, got: {:?}", other),
    }
}

#[test]
fn test_parse_drop_schema_multiple_schemas() {
    let sql = "DROP SCHEMA foo, bar CASCADE;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 2);
    match &nodes[0].node {
        IrNode::DropSchema(ds) => {
            assert_eq!(ds.schema_name, "foo");
            assert!(ds.cascade);
        }
        other => panic!("Expected DropSchema, got: {:?}", other),
    }
    match &nodes[1].node {
        IrNode::DropSchema(ds) => {
            assert_eq!(ds.schema_name, "bar");
            assert!(ds.cascade);
        }
        other => panic!("Expected DropSchema, got: {:?}", other),
    }
}

#[test]
fn test_parse_do_block_as_unparseable() {
    let sql = "DO $$ BEGIN RAISE NOTICE 'hello'; END $$;";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::Unparseable {
            parse_error: None, ..
        } => {}
        other => panic!("Expected Unparseable for DO block, got: {:?}", other),
    }
}

#[test]
fn test_parse_multi_statement() {
    let sql = "CREATE TABLE foo (id int);\nCREATE INDEX idx ON foo (id);\nALTER TABLE foo ADD COLUMN name text;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 3);

    assert!(matches!(nodes[0].node, IrNode::CreateTable(_)));
    assert!(matches!(nodes[1].node, IrNode::CreateIndex(_)));
    assert!(matches!(nodes[2].node, IrNode::AlterTable(_)));

    // Check line numbers
    assert_eq!(nodes[0].span.start_line, 1);
    assert_eq!(nodes[1].span.start_line, 2);
    assert_eq!(nodes[2].span.start_line, 3);
}

#[test]
fn test_parse_invalid_sql() {
    let sql = "THIS IS NOT VALID SQL AT ALL;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    assert!(matches!(
        nodes[0].node,
        IrNode::Unparseable {
            parse_error: Some(_),
            ..
        }
    ));
}

#[test]
fn test_source_span_single_statement() {
    let sql = "CREATE TABLE foo (id int);";
    let nodes = parse_sql(sql);
    assert_eq!(nodes[0].span.start_line, 1);
    assert_eq!(nodes[0].span.end_line, 1);
    assert_eq!(nodes[0].span.start_offset, 0);
}

#[test]
fn test_source_span_multi_line_statement() {
    let sql = "CREATE TABLE foo (\n  id int,\n  name text\n);";
    let nodes = parse_sql(sql);
    assert_eq!(nodes[0].span.start_line, 1);
    assert_eq!(nodes[0].span.end_line, 4);
}

#[rstest]
#[case::multi_line_statement_ending_in_a_two_byte_identifier(
    "ALTER TABLE kund\n  DROP COLUMN å;",
    1,
    2
)]
#[case::statement_ending_in_a_three_byte_identifier(
    "CREATE TABLE t (id int);\nDROP TABLE 表;",
    2,
    2
)]
#[case::unterminated_statement_ending_in_a_three_byte_identifier(
    "CREATE TABLE t (id int);\nDROP TABLE 表",
    2,
    2
)]
#[case::unterminated_statement_followed_by_a_comment_ending_in_a_two_byte_character(
    "CREATE TABLE t (id int);\nDROP TABLE t\n-- tar bort å",
    2,
    3
)]
fn test_source_span_of_last_statement_ending_in_a_multibyte_character(
    #[case] sql: &str,
    #[case] start_line: usize,
    #[case] end_line: usize,
) {
    let nodes = parse_sql(sql);
    let last = nodes.last().expect("at least one statement");
    assert_eq!(
        (last.span.start_line, last.span.end_line),
        (start_line, end_line)
    );
}

#[test]
fn test_source_span_statement_after_leading_comment() {
    // pg_query sets stmt_location=0 for the first statement even when it is
    // preceded by a SQL line comment. The token_start logic must skip the
    // comment so that start_line reflects the line of the actual keyword, not
    // line 1 where the comment begins. This is required for next-statement
    // suppression directives (e.g. `-- pgm-lint:suppress PGM508`) to work.
    let sql = "-- pgm-lint:suppress PGM508\n\nCREATE INDEX CONCURRENTLY idx_foo ON foo (id);";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    assert!(matches!(nodes[0].node, IrNode::CreateIndex(_)));
    assert_eq!(
        nodes[0].span.start_line, 3,
        "CREATE INDEX on line 3 should have start_line=3 so next-statement suppression matches"
    );
}

#[test]
fn test_source_span_statement_after_multiple_comment_lines() {
    // Multiple comment lines before the statement — all must be skipped.
    let sql = "-- first comment\n-- second comment\n\nCREATE TABLE foo (id int);";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    assert_eq!(
        nodes[0].span.start_line, 4,
        "CREATE TABLE on line 4 should have start_line=4"
    );
}

#[test]
fn test_nullable_column_default() {
    let sql = "CREATE TABLE t (name text);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert!(
                ct.columns[0].nullable,
                "Column without NOT NULL should be nullable"
            );
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_not_null_column() {
    let sql = "CREATE TABLE t (name text NOT NULL);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert!(
                !ct.columns[0].nullable,
                "Column with NOT NULL should not be nullable"
            );
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_primary_key_implies_not_null() {
    let sql = "CREATE TABLE t (id int PRIMARY KEY);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert!(
                !ct.columns[0].nullable,
                "PRIMARY KEY column should not be nullable"
            );
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[rstest]
#[case::smallserial("smallserial")]
#[case::serial("serial")]
#[case::bigserial("bigserial")]
#[case::serial2("serial2")]
#[case::serial4("serial4")]
#[case::serial8("serial8")]
#[case::identity_always("bigint GENERATED ALWAYS AS IDENTITY")]
#[case::identity_by_default("int GENERATED BY DEFAULT AS IDENTITY")]
#[case::identity_with_unique("bigint GENERATED ALWAYS AS IDENTITY UNIQUE")]
fn serial_and_identity_columns_are_not_null(#[case] column_type: &str) {
    let nodes = parse_sql(&format!(
        "CREATE TABLE t (id {column_type}); ALTER TABLE t ADD COLUMN id {column_type};"
    ));

    let columns: Vec<&ColumnDef> = nodes
        .iter()
        .flat_map(|stmt| match &stmt.node {
            IrNode::CreateTable(ct) => ct.columns.iter().collect::<Vec<_>>(),
            IrNode::AlterTable(at) => at
                .actions
                .iter()
                .filter_map(|action| match action {
                    AlterTableAction::AddColumn(col) => Some(col),
                    _ => None,
                })
                .collect(),
            other => panic!("unexpected node: {other:?}"),
        })
        .collect();

    assert_eq!(columns.len(), 2, "{columns:?}");
    for column in columns {
        assert!(!column.nullable, "{column:?}");
    }
}

#[rstest]
#[case::brackets("varchar(20)[]")]
#[case::two_dimensions("varchar(20)[][]")]
#[case::sized_dimension("varchar(20)[3]")]
#[case::array_keyword("varchar(20) ARRAY")]
#[case::sized_array_keyword("varchar(20) ARRAY[3]")]
#[case::long_spelling("character varying(20)[]")]
fn array_column_type_keeps_its_element_type_and_is_marked_as_an_array(#[case] written_type: &str) {
    let columns = column_definitions(&format!(
        "CREATE TABLE t (tags {written_type}, name varchar(20));
         ALTER TABLE t ADD COLUMN tags {written_type};"
    ));

    let array_type = TypeName::with_modifiers("varchar", vec![20]).array();
    assert_eq!(columns[0].type_name, array_type);
    assert_eq!(columns[0].type_name.to_string(), "varchar(20)[]");
    assert_eq!(
        columns[1].type_name,
        TypeName::with_modifiers("varchar", vec![20])
    );
    assert_eq!(columns[1].type_name.to_string(), "varchar(20)");
    assert_eq!(columns[2].type_name, array_type);
}

#[test]
fn alter_column_type_keeps_the_array_brackets_of_the_new_type() {
    let IrNode::AlterTable(at) = parse_sql("ALTER TABLE t ALTER COLUMN tags TYPE text[];")
        .remove(0)
        .node
    else {
        panic!("Expected AlterTable");
    };

    assert!(
        matches!(
            &at.actions[..],
            [AlterTableAction::AlterColumnType { new_type, .. }]
                if *new_type == TypeName::simple("text").array()
        ),
        "{:?}",
        at.actions
    );
}

fn written_type_of_the_first_column(written_type: &str) -> WrittenType {
    column_definitions(&format!("CREATE TABLE t (c {written_type});"))
        .remove(0)
        .type_name
        .written
}

fn constant(text: &str) -> WrittenModifier {
    WrittenModifier::Constant(text.to_string())
}

fn name(parts: &[&str]) -> WrittenModifier {
    WrittenModifier::Name(parts.iter().map(|part| part.to_string()).collect())
}

#[rstest]
#[case::schema("s2.label[]", &["s2", "label"], &[])]
#[case::no_schema("label", &["label"], &[])]
#[case::quoted_case("\"Text\"[]", &["Text"], &[])]
#[case::unquoted_case("TEXT[]", &["text"], &[])]
#[case::name_the_grammar_qualifies("int[]", &["pg_catalog", "int4"], &[])]
#[case::serial_is_written_as_its_integer_type("serial", &["int4"], &[])]
#[case::integer_modifiers("numeric(10,2)[]", &["pg_catalog", "numeric"], &[constant("10"), constant("2")])]
#[case::name_modifier(
    "geometry(Point,4326)[]",
    &["geometry"],
    &[name(&["point"]), constant("4326")]
)]
#[case::quoted_name_modifier("geometry(\"Point\")", &["geometry"], &[name(&["Point"])])]
#[case::string_modifier("measure('4326')", &["measure"], &[constant("\"4326\"")])]
#[case::expression_modifier("measure(1 + 1)", &["measure"], &[WrittenModifier::Expression])]
fn type_keeps_the_name_and_modifiers_the_sql_wrote(
    #[case] written_type: &str,
    #[case] qualified_name: &[&str],
    #[case] modifiers: &[WrittenModifier],
) {
    assert_eq!(
        written_type_of_the_first_column(written_type),
        WrittenType::new(
            qualified_name.iter().map(|part| part.to_string()).collect(),
            modifiers.to_vec()
        )
    );
}

#[rstest]
#[case::geometry("geometry(Point,4326)[]", "geometry", &[4326])]
#[case::schema_and_quoted_case("s2.\"Label\"(3)", "label", &[3])]
fn written_type_leaves_the_name_and_integer_modifiers_as_they_were(
    #[case] written_type: &str,
    #[case] name: &str,
    #[case] modifiers: &[i64],
) {
    let type_name = column_definitions(&format!("CREATE TABLE t (c {written_type});"))
        .remove(0)
        .type_name;

    assert_eq!(type_name.name, name);
    assert_eq!(type_name.modifiers, modifiers);
}

#[rstest]
#[case::serial("serial[]")]
#[case::bigserial("bigserial ARRAY")]
#[case::serial4("serial4[]")]
fn array_of_a_serial_type_is_not_a_serial_column(#[case] written_type: &str) {
    let columns = column_definitions(&format!("CREATE TABLE t (ids {written_type});"));

    assert!(columns[0].type_name.is_array, "{:?}", columns[0]);
    assert!(!columns[0].is_serial, "{:?}", columns[0]);
    assert!(columns[0].nullable, "{:?}", columns[0]);
    assert_eq!(columns[0].default_expr, None);
}

fn column_definitions(sql: &str) -> Vec<ColumnDef> {
    parse_sql(sql)
        .into_iter()
        .flat_map(|stmt| match stmt.node {
            IrNode::CreateTable(ct) => ct.columns,
            IrNode::AlterTable(at) => at
                .actions
                .into_iter()
                .filter_map(|action| match action {
                    AlterTableAction::AddColumn(col) => Some(col),
                    _ => None,
                })
                .collect(),
            other => panic!("unexpected node: {other:?}"),
        })
        .collect()
}

#[rstest]
#[case::serial2("serial2", "smallserial", "int2")]
#[case::serial4("serial4", "serial", "int4")]
#[case::serial8("serial8", "bigserial", "int8")]
#[case::upper_case_serial4("SERIAL4", "serial", "int4")]
#[case::mixed_case_serial8("Serial8", "bigserial", "int8")]
#[case::quoted_lower_case_serial2("\"serial2\"", "smallserial", "int2")]
#[case::serial4_with_primary_key("serial4 PRIMARY KEY", "serial PRIMARY KEY", "int4")]
#[case::serial8_with_not_null_and_unique(
    "serial8 NOT NULL UNIQUE",
    "bigserial NOT NULL UNIQUE",
    "int8"
)]
fn serial_alias_column_parses_to_the_same_column_as_its_long_name(
    #[case] alias: &str,
    #[case] long_name: &str,
    #[case] integer_type: &str,
) {
    let sql = |column_type: &str| {
        format!("CREATE TABLE t (id {column_type}); ALTER TABLE t ADD COLUMN id {column_type};")
    };

    let alias_columns = column_definitions(&sql(alias));

    assert_eq!(alias_columns.len(), 2, "{alias_columns:?}");
    for column in &alias_columns {
        assert_eq!(column.type_name, TypeName::simple(integer_type));
        assert!(column.is_serial, "{column:?}");
        assert!(!column.nullable, "{column:?}");
        assert_eq!(
            column.default_expr,
            Some(DefaultExpr::FunctionCall {
                name: "nextval".to_string(),
                args: vec![],
                calls_in_args: vec![],
            })
        );
    }
    assert_eq!(alias_columns, column_definitions(&sql(long_name)));
}

#[rstest]
#[case::int4("int4")]
#[case::int8("int8")]
#[case::serial_with_another_digit("serial16")]
#[case::bigserial_with_a_digit("bigserial8")]
fn type_names_near_the_serial_aliases_are_not_serial(#[case] column_type: &str) {
    let columns = column_definitions(&format!("CREATE TABLE t (id {column_type});"));

    assert_eq!(columns[0].type_name, TypeName::simple(column_type));
    assert!(!columns[0].is_serial, "{:?}", columns[0]);
    assert!(columns[0].nullable, "{:?}", columns[0]);
    assert_eq!(columns[0].default_expr, None);
}

#[rstest]
#[case::stored("int GENERATED ALWAYS AS (1) STORED")]
#[case::plain_integer_with_sequence_default("int DEFAULT nextval('t_id_seq')")]
fn other_generated_and_sequence_default_columns_stay_nullable(#[case] column_type: &str) {
    let nodes = parse_sql(&format!("CREATE TABLE t (id {column_type});"));
    match &nodes[0].node {
        IrNode::CreateTable(ct) => assert!(ct.columns[0].nullable, "{:?}", ct.columns[0]),
        other => panic!("Expected CreateTable, got: {other:?}"),
    }
}

#[test]
fn test_parse_check_constraint() {
    let sql = "CREATE TABLE t (col int, CHECK (col > 0));";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert!(
                ct.constraints
                    .iter()
                    .any(|c| matches!(c, TableConstraint::Check { .. })),
                "Expected CHECK constraint, got: {:?}",
                ct.constraints
            );
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_exclude_constraint_plain_columns() {
    let sql = "CREATE TABLE t (room int4range, period tsrange, \
               EXCLUDE USING gist (room WITH =, period WITH &&));";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            let exclude = ct
                .constraints
                .iter()
                .find(|c| matches!(c, TableConstraint::Exclude { .. }))
                .expect("Expected EXCLUDE constraint");
            match exclude {
                TableConstraint::Exclude { elements, .. } => {
                    assert_eq!(
                        elements,
                        &[
                            IndexColumn::Column("room".to_string()),
                            IndexColumn::Column("period".to_string()),
                        ]
                    );
                }
                other => panic!("Expected Exclude, got: {:?}", other),
            }
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_exclude_constraint_expression_element() {
    let sql = "CREATE TABLE t (name text, EXCLUDE USING gist (lower(name) WITH =));";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            let exclude = ct
                .constraints
                .iter()
                .find(|c| matches!(c, TableConstraint::Exclude { .. }))
                .expect("Expected EXCLUDE constraint");
            match exclude {
                TableConstraint::Exclude { elements, .. } => {
                    assert_eq!(elements.len(), 1);
                    match &elements[0] {
                        IndexColumn::Expression {
                            referenced_columns, ..
                        } => {
                            assert_eq!(referenced_columns, &["name".to_string()]);
                        }
                        other => panic!("Expected Expression element, got: {:?}", other),
                    }
                }
                other => panic!("Expected Exclude, got: {:?}", other),
            }
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_add_column_serial() {
    let sql = "ALTER TABLE t ADD COLUMN seq_id serial;";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::AlterTable(at) => match &at.actions[0] {
            AlterTableAction::AddColumn(col) => {
                assert_eq!(col.type_name.name, "int4");
                assert!(matches!(
                    col.default_expr,
                    Some(DefaultExpr::FunctionCall { ref name, .. }) if name == "nextval"
                ));
            }
            other => panic!("Expected AddColumn, got: {:?}", other),
        },
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_boolean_default() {
    let sql = "CREATE TABLE t (active bool DEFAULT TRUE);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => match &ct.columns[0].default_expr {
            Some(DefaultExpr::Literal(v)) => {
                assert_eq!(v, "true");
            }
            other => panic!("Expected Literal default, got: {:?}", other),
        },
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_table_add_primary_key() {
    let sql = "ALTER TABLE t ADD PRIMARY KEY (id);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::AlterTable(at) => match &at.actions[0] {
            AlterTableAction::AddConstraint {
                constraint:
                    TableConstraint::PrimaryKey {
                        columns,
                        using_index,
                        ..
                    },
                ..
            } => {
                assert_eq!(columns, &["id"]);
                assert_eq!(*using_index, None);
            }
            other => panic!("Expected AddConstraint PrimaryKey, got: {:?}", other),
        },
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_add_pk_using_index() {
    let sql = "ALTER TABLE t ADD PRIMARY KEY USING INDEX idx_foo;";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::AlterTable(at) => match &at.actions[0] {
            AlterTableAction::AddConstraint {
                constraint:
                    TableConstraint::PrimaryKey {
                        columns,
                        using_index,
                        ..
                    },
                ..
            } => {
                assert!(
                    columns.is_empty(),
                    "columns should be empty with USING INDEX"
                );
                assert_eq!(using_index.as_deref(), Some("idx_foo"));
            }
            other => panic!("Expected AddConstraint PrimaryKey, got: {:?}", other),
        },
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_add_unique_using_index() {
    let sql = "ALTER TABLE t ADD CONSTRAINT uq_email UNIQUE USING INDEX idx_email;";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::AlterTable(at) => match &at.actions[0] {
            AlterTableAction::AddConstraint {
                constraint:
                    TableConstraint::Unique {
                        name,
                        columns,
                        using_index,
                        ..
                    },
                ..
            } => {
                assert_eq!(name.as_deref(), Some("uq_email"));
                assert!(
                    columns.is_empty(),
                    "columns should be empty with USING INDEX"
                );
                assert_eq!(using_index.as_deref(), Some("idx_email"));
            }
            other => panic!("Expected AddConstraint Unique, got: {:?}", other),
        },
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_inline_pk_no_using_index() {
    let sql = "CREATE TABLE t (id int PRIMARY KEY);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            let pk = ct
                .constraints
                .iter()
                .find(|c| matches!(c, TableConstraint::PrimaryKey { .. }))
                .expect("should have PK constraint");
            match pk {
                TableConstraint::PrimaryKey {
                    columns,
                    using_index,
                    ..
                } => {
                    assert_eq!(columns, &["id"]);
                    assert_eq!(*using_index, None);
                }
                _ => unreachable!(),
            }
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_inline_unique_no_using_index() {
    let sql = "CREATE TABLE t (email text UNIQUE);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            let uq = ct
                .constraints
                .iter()
                .find(|c| matches!(c, TableConstraint::Unique { .. }))
                .expect("should have UNIQUE constraint");
            match uq {
                TableConstraint::Unique { using_index, .. } => {
                    assert_eq!(*using_index, None);
                }
                _ => unreachable!(),
            }
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_add_fk_not_valid() {
    let sql = "ALTER TABLE orders ADD CONSTRAINT fk_customer FOREIGN KEY (customer_id) REFERENCES customers(id) NOT VALID;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::AddConstraint {
                    constraint:
                        TableConstraint::ForeignKey {
                            name,
                            columns,
                            ref_table,
                            ref_columns,
                            not_valid,
                        },
                    ..
                } => {
                    assert_eq!(name.as_deref(), Some("fk_customer"));
                    assert_eq!(columns, &["customer_id"]);
                    assert_eq!(ref_table, &QualifiedName::unqualified("customers"));
                    assert_eq!(ref_columns, &["id"]);
                    assert!(*not_valid, "Expected not_valid to be true");
                }
                other => panic!("Expected AddConstraint ForeignKey, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_add_fk_without_not_valid() {
    let sql = "ALTER TABLE orders ADD CONSTRAINT fk_customer FOREIGN KEY (customer_id) REFERENCES customers(id);";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::AddConstraint {
                    constraint: TableConstraint::ForeignKey { not_valid, .. },
                    ..
                } => {
                    assert!(!*not_valid, "Expected not_valid to be false");
                }
                other => panic!("Expected AddConstraint ForeignKey, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_add_check_not_valid() {
    let sql = "ALTER TABLE orders ADD CONSTRAINT chk_amount CHECK (amount > 0) NOT VALID;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::AddConstraint {
                    constraint:
                        TableConstraint::Check {
                            name, not_valid, ..
                        },
                    ..
                } => {
                    assert_eq!(name.as_deref(), Some("chk_amount"));
                    assert!(*not_valid, "Expected not_valid to be true");
                }
                other => panic!("Expected AddConstraint Check, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_add_check_without_not_valid() {
    let sql = "ALTER TABLE orders ADD CONSTRAINT chk_amount CHECK (amount > 0);";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::AddConstraint {
                    constraint: TableConstraint::Check { not_valid, .. },
                    ..
                } => {
                    assert!(!*not_valid, "Expected not_valid to be false");
                }
                other => panic!("Expected AddConstraint Check, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[rstest]
#[case::plain("ALTER TABLE orders RENAME TO orders_v2;", false)]
#[case::if_exists("ALTER TABLE IF EXISTS orders RENAME TO orders_v2;", true)]
fn rename_table_carries_whether_it_is_written_with_if_exists(
    #[case] sql: &str,
    #[case] written_with_if_exists: bool,
) {
    let nodes = parse_sql(sql);

    let [
        Located {
            node: IrNode::RenameTable { if_exists, .. },
            ..
        },
    ] = nodes.as_slice()
    else {
        panic!("expected one RenameTable, got {nodes:?}");
    };
    assert_eq!(*if_exists, written_with_if_exists);
}

#[test]
fn test_parse_rename_table() {
    let sql = "ALTER TABLE orders RENAME TO orders_v2;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::RenameTable { name, new_name, .. } => {
            assert_eq!(name.name, "orders");
            assert_eq!(new_name, "orders_v2");
        }
        other => panic!("Expected RenameTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_rename_column() {
    let sql = "ALTER TABLE orders RENAME COLUMN status TO order_status;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::RenameColumn {
            table,
            old_name,
            new_name,
        } => {
            assert_eq!(table.name, "orders");
            assert_eq!(old_name, "status");
            assert_eq!(new_name, "order_status");
        }
        other => panic!("Expected RenameColumn, got: {:?}", other),
    }
}

#[rstest]
#[case::unqualified(
    "ALTER TABLE orders RENAME CONSTRAINT orders_pkey TO purchases_pkey;",
    QualifiedName::unqualified("orders"),
    "orders_pkey",
    "purchases_pkey"
)]
#[case::schema_qualified(
    "ALTER TABLE billing.orders RENAME CONSTRAINT orders_pkey TO purchases_pkey;",
    QualifiedName::qualified("billing", "orders"),
    "orders_pkey",
    "purchases_pkey"
)]
#[case::if_exists_and_only(
    "ALTER TABLE IF EXISTS ONLY orders RENAME CONSTRAINT orders_pkey TO purchases_pkey;",
    QualifiedName::unqualified("orders"),
    "orders_pkey",
    "purchases_pkey"
)]
#[case::quoted_names_keep_their_case(
    r#"ALTER TABLE orders RENAME CONSTRAINT "Orders_PK" TO "Purchases_PK";"#,
    QualifiedName::unqualified("orders"),
    "Orders_PK",
    "Purchases_PK"
)]
fn test_parse_rename_constraint(
    #[case] sql: &str,
    #[case] expected_table: QualifiedName,
    #[case] expected_old_name: &str,
    #[case] expected_new_name: &str,
) {
    let nodes = parse_sql(sql);
    let [located] = nodes.as_slice() else {
        panic!("Expected one node for `{sql}`, got: {nodes:?}");
    };
    let IrNode::RenameConstraint {
        table,
        old_name,
        new_name,
    } = &located.node
    else {
        panic!("Expected RenameConstraint, got: {:?}", located.node);
    };
    assert_eq!(table, &expected_table);
    assert_eq!(old_name, expected_old_name);
    assert_eq!(new_name, expected_new_name);
}

// Schema-qualified DROP INDEX: see test_parse_drop_index_flags rstest.

#[rstest]
#[case::temp("CREATE TEMP TABLE scratch (id int);", TablePersistence::Temporary)]
#[case::temporary(
    "CREATE TEMPORARY TABLE scratch (id int);",
    TablePersistence::Temporary
)]
#[case::permanent("CREATE TABLE scratch (id int);", TablePersistence::Permanent)]
#[case::unlogged(
    "CREATE UNLOGGED TABLE scratch (id int, payload text);",
    TablePersistence::Unlogged
)]
fn test_table_persistence(#[case] sql: &str, #[case] expected: TablePersistence) {
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert_eq!(ct.persistence, expected);
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_create_table_if_not_exists() {
    let sql = "CREATE TABLE IF NOT EXISTS orders (id int);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert_eq!(ct.name, QualifiedName::unqualified("orders"));
            assert!(ct.if_not_exists);
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_truncate_table() {
    let sql = "TRUNCATE TABLE foo;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::TruncateTable(tt) => {
            assert_eq!(tt.name, QualifiedName::unqualified("foo"));
            assert!(!tt.cascade);
        }
        other => panic!("Expected TruncateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_truncate_table_cascade() {
    let sql = "TRUNCATE TABLE foo CASCADE;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::TruncateTable(tt) => {
            assert_eq!(tt.name, QualifiedName::unqualified("foo"));
            assert!(tt.cascade);
        }
        other => panic!("Expected TruncateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_truncate_multi_table() {
    let sql = "TRUNCATE TABLE t1, t2, t3 CASCADE;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 3);
    let names: Vec<&str> = nodes
        .iter()
        .map(|n| match &n.node {
            IrNode::TruncateTable(tt) => {
                assert!(tt.cascade);
                tt.name.name.as_str()
            }
            other => panic!("Expected TruncateTable, got: {:?}", other),
        })
        .collect();
    assert_eq!(names, vec!["t1", "t2", "t3"]);
}

#[test]
fn test_parse_drop_table_multi() {
    let sql = "DROP TABLE t1, t2;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 2);
    match &nodes[0].node {
        IrNode::DropTable(dt) => {
            assert_eq!(dt.name, QualifiedName::unqualified("t1"));
        }
        other => panic!("Expected DropTable, got: {:?}", other),
    }
    match &nodes[1].node {
        IrNode::DropTable(dt) => {
            assert_eq!(dt.name, QualifiedName::unqualified("t2"));
        }
        other => panic!("Expected DropTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_truncate_schema_qualified() {
    let sql = "TRUNCATE TABLE myschema.foo;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::TruncateTable(tt) => {
            assert_eq!(tt.name, QualifiedName::qualified("myschema", "foo"));
            assert!(!tt.cascade);
        }
        other => panic!("Expected TruncateTable, got: {:?}", other),
    }
}

#[rstest]
#[case::plain("DROP TABLE foo;", None, "foo", false, false)]
#[case::if_exists("DROP TABLE IF EXISTS foo;", None, "foo", false, true)]
#[case::cascade("DROP TABLE foo CASCADE;", None, "foo", true, false)]
#[case::if_exists_cascade("DROP TABLE IF EXISTS orders CASCADE;", None, "orders", true, true)]
#[case::unqualified("DROP TABLE orders;", None, "orders", false, false)]
#[case::schema_qualified(
    "DROP TABLE myschema.orders;",
    Some("myschema"),
    "orders",
    false,
    false
)]
#[case::schema_qualified_foo("DROP TABLE myschema.foo;", Some("myschema"), "foo", false, false)]
#[case::three_part_name(
    "DROP TABLE mycat.myschema.foo;",
    Some("myschema"),
    "foo",
    false,
    false
)]
fn test_parse_drop_table_flags(
    #[case] sql: &str,
    #[case] expected_schema: Option<&str>,
    #[case] expected_name: &str,
    #[case] cascade: bool,
    #[case] if_exists: bool,
) {
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::DropTable(dt) => {
            let expected_qname = match expected_schema {
                Some(s) => QualifiedName::qualified(s, expected_name),
                None => QualifiedName::unqualified(expected_name),
            };
            assert_eq!(dt.name, expected_qname, "name mismatch for: {sql}");
            assert_eq!(dt.cascade, cascade, "cascade mismatch for: {sql}");
            assert_eq!(dt.if_exists, if_exists, "if_exists mismatch for: {sql}");
        }
        other => panic!("Expected DropTable for `{sql}`, got: {other:?}"),
    }
}

#[test]
fn test_parse_drop_table_multi_mixed_qualified() {
    let sql = "DROP TABLE foo, myschema.bar;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 2);
    match &nodes[0].node {
        IrNode::DropTable(dt) => {
            assert_eq!(dt.name, QualifiedName::unqualified("foo"));
        }
        other => panic!("Expected DropTable for foo, got: {:?}", other),
    }
    match &nodes[1].node {
        IrNode::DropTable(dt) => {
            assert_eq!(dt.name, QualifiedName::qualified("myschema", "bar"));
        }
        other => panic!("Expected DropTable for bar, got: {:?}", other),
    }
}

#[test]
fn test_parse_drop_table_multi_cascade_if_exists() {
    let sql = "DROP TABLE IF EXISTS t1, t2 CASCADE;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 2);
    for (i, expected_name) in ["t1", "t2"].iter().enumerate() {
        match &nodes[i].node {
            IrNode::DropTable(dt) => {
                assert_eq!(dt.name, QualifiedName::unqualified(*expected_name));
                assert!(dt.cascade, "Expected cascade for {}", expected_name);
                assert!(dt.if_exists, "Expected if_exists for {}", expected_name);
            }
            other => panic!("Expected DropTable for {}, got: {:?}", expected_name, other),
        }
    }
}

#[test]
fn test_parse_truncate_bare() {
    // "TRUNCATE foo" is valid SQL without the optional TABLE keyword
    let sql = "TRUNCATE foo;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::TruncateTable(tt) => {
            assert_eq!(tt.name, QualifiedName::unqualified("foo"));
            assert!(!tt.cascade);
        }
        other => panic!("Expected TruncateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_truncate_multi_schema_qualified() {
    let sql = "TRUNCATE TABLE myschema.t1, public.t2 CASCADE;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 2);
    match &nodes[0].node {
        IrNode::TruncateTable(tt) => {
            assert_eq!(tt.name, QualifiedName::qualified("myschema", "t1"));
            assert!(tt.cascade);
        }
        other => panic!("Expected TruncateTable, got: {:?}", other),
    }
    match &nodes[1].node {
        IrNode::TruncateTable(tt) => {
            assert_eq!(tt.name, QualifiedName::qualified("public", "t2"));
            assert!(tt.cascade);
        }
        other => panic!("Expected TruncateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_insert() {
    let sql = "INSERT INTO foo (id) VALUES (1);";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::InsertInto(ii) => {
            assert_eq!(ii.table_name.name, "foo");
        }
        other => panic!("Expected InsertInto, got: {:?}", other),
    }
}

#[test]
fn test_parse_insert_schema_qualified() {
    let sql = "INSERT INTO myschema.foo (id) VALUES (1);";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::InsertInto(ii) => {
            assert_eq!(ii.table_name, QualifiedName::qualified("myschema", "foo"));
        }
        other => panic!("Expected InsertInto, got: {:?}", other),
    }
}

#[test]
fn test_parse_update() {
    let sql = "UPDATE foo SET bar = 1 WHERE id = 2;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::UpdateTable(ut) => {
            assert_eq!(ut.table_name.name, "foo");
        }
        other => panic!("Expected UpdateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_delete() {
    let sql = "DELETE FROM foo WHERE id = 1;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::DeleteFrom(df) => {
            assert_eq!(df.table_name.name, "foo");
        }
        other => panic!("Expected DeleteFrom, got: {:?}", other),
    }
}

fn update_has_where_clause(sql: &str) -> bool {
    match parse_sql(sql).as_slice() {
        [
            Located {
                node: IrNode::UpdateTable(update),
                ..
            },
        ] => update.has_where_clause,
        other => panic!("Expected one UpdateTable, got: {:?}", other),
    }
}

fn delete_has_where_clause(sql: &str) -> bool {
    match parse_sql(sql).as_slice() {
        [
            Located {
                node: IrNode::DeleteFrom(delete),
                ..
            },
        ] => delete.has_where_clause,
        other => panic!("Expected one DeleteFrom, got: {:?}", other),
    }
}

#[test]
fn update_records_whether_it_has_a_where_clause() {
    assert!(update_has_where_clause(
        "UPDATE foo SET bar = 1 WHERE id = 2;"
    ));
    assert!(update_has_where_clause(
        "UPDATE foo SET bar = b.bar FROM b WHERE b.id = foo.id;"
    ));
    assert!(update_has_where_clause(
        "UPDATE foo SET bar = 1 WHERE true;"
    ));

    assert!(!update_has_where_clause("UPDATE foo SET bar = 1;"));
    assert!(!update_has_where_clause(
        "UPDATE foo SET bar = b.bar FROM b;"
    ));
    assert!(!update_has_where_clause(
        "UPDATE foo SET bar = 1 RETURNING id;"
    ));
}

#[test]
fn delete_records_whether_it_has_a_where_clause() {
    assert!(delete_has_where_clause("DELETE FROM foo WHERE id = 1;"));
    assert!(delete_has_where_clause(
        "DELETE FROM foo USING b WHERE b.id = foo.id;"
    ));
    assert!(delete_has_where_clause("DELETE FROM foo WHERE true;"));
    assert!(delete_has_where_clause(
        "DELETE FROM foo WHERE CURRENT OF foo_cursor;"
    ));

    assert!(!delete_has_where_clause("DELETE FROM foo;"));
    assert!(!delete_has_where_clause("DELETE FROM foo USING b;"));
    assert!(!delete_has_where_clause(
        "DELETE FROM ONLY foo RETURNING id;"
    ));
}

#[rstest]
#[case::create_table_as(
    "CREATE TABLE orders_archive AS SELECT * FROM orders;",
    None,
    "orders_archive"
)]
#[case::create_table_as_in_a_schema(
    "CREATE TABLE audit.orders_archive AS SELECT * FROM orders;",
    Some("audit"),
    "orders_archive"
)]
#[case::create_temporary_table_as(
    "CREATE TEMP TABLE batch AS SELECT id FROM orders;",
    None,
    "batch"
)]
#[case::select_into("SELECT * INTO orders_copy FROM orders;", None, "orders_copy")]
#[case::select_into_after_with(
    "WITH recent AS (SELECT * FROM orders) SELECT * INTO orders_copy FROM recent;",
    None,
    "orders_copy"
)]
#[case::create_materialized_view(
    "CREATE MATERIALIZED VIEW order_totals AS SELECT count(*) AS n FROM orders;",
    None,
    "order_totals"
)]
fn a_statement_that_creates_a_relation_from_a_query_names_the_relation(
    #[case] sql: &str,
    #[case] schema: Option<&str>,
    #[case] name: &str,
) {
    let nodes = parse_sql(sql);

    let created: Vec<&QualifiedName> = nodes
        .iter()
        .map(|located| match &located.node {
            IrNode::CreateTableAs { name, .. } => name,
            other => panic!("Expected CreateTableAs for: {sql}, got: {other:?}"),
        })
        .collect();
    let expected = match schema {
        Some(schema) => QualifiedName::qualified(schema, name),
        None => QualifiedName::unqualified(name),
    };
    assert_eq!(created, [&expected]);
}

#[rstest]
#[case::create_table_as("CREATE TABLE staging AS SELECT 1 AS id;", false)]
#[case::create_unlogged_table_as("CREATE UNLOGGED TABLE staging AS SELECT 1 AS id;", false)]
#[case::create_materialized_view("CREATE MATERIALIZED VIEW staging AS SELECT 1 AS id;", false)]
#[case::select_into("SELECT 1 AS id INTO staging;", false)]
#[case::create_temporary_table_as("CREATE TEMPORARY TABLE staging AS SELECT 1 AS id;", true)]
#[case::create_temp_table_as("CREATE TEMP TABLE staging AS SELECT 1 AS id;", true)]
#[case::select_into_temporary("SELECT 1 AS id INTO TEMPORARY staging;", true)]
#[case::select_into_temp("SELECT 1 AS id INTO TEMP staging;", true)]
fn a_statement_that_creates_a_relation_from_a_query_carries_whether_it_is_temporary(
    #[case] sql: &str,
    #[case] expected: bool,
) {
    let nodes = parse_sql(sql);

    let flags: Vec<bool> = nodes
        .iter()
        .map(|located| match &located.node {
            IrNode::CreateTableAs { temporary, .. } => *temporary,
            other => panic!("Expected CreateTableAs for: {sql}, got: {other:?}"),
        })
        .collect();
    assert_eq!(flags, [expected]);
}

#[rstest]
#[case::create_table_as("CREATE TABLE orders_archive AS SELECT 1 AS id;", false)]
#[case::create_table_as_if_not_exists(
    "CREATE TABLE IF NOT EXISTS orders_archive AS SELECT 1 AS id;",
    true
)]
#[case::create_materialized_view_if_not_exists(
    "CREATE MATERIALIZED VIEW IF NOT EXISTS orders_archive AS SELECT 1 AS id;",
    true
)]
#[case::select_into("SELECT 1 AS id INTO orders_archive;", false)]
fn a_statement_that_creates_a_relation_from_a_query_carries_if_not_exists(
    #[case] sql: &str,
    #[case] expected: bool,
) {
    let nodes = parse_sql(sql);

    let flags: Vec<bool> = nodes
        .iter()
        .map(|located| match &located.node {
            IrNode::CreateTableAs { if_not_exists, .. } => *if_not_exists,
            other => panic!("Expected CreateTableAs for: {sql}, got: {other:?}"),
        })
        .collect();
    assert_eq!(flags, [expected]);
}

#[rstest]
#[case::view(
    "CREATE VIEW order_names AS SELECT name FROM orders;",
    None,
    "order_names"
)]
#[case::replaced_view_in_a_schema(
    "CREATE OR REPLACE VIEW audit.order_names AS SELECT name FROM orders;",
    Some("audit"),
    "order_names"
)]
#[case::sequence("CREATE SEQUENCE IF NOT EXISTS order_no;", None, "order_no")]
#[case::foreign_table(
    "CREATE FOREIGN TABLE remote_orders (id bigint) SERVER remote;",
    None,
    "remote_orders"
)]
#[case::composite_type("CREATE TYPE address AS (street text, zip text);", None, "address")]
fn a_statement_that_creates_a_relation_other_than_a_table_names_the_relation(
    #[case] sql: &str,
    #[case] schema: Option<&str>,
    #[case] name: &str,
) {
    let nodes = parse_sql(sql);

    let created: Vec<&QualifiedName> = nodes
        .iter()
        .map(|located| match &located.node {
            IrNode::CreateOtherRelation { name } => name,
            other => panic!("Expected CreateOtherRelation for: {sql}, got: {other:?}"),
        })
        .collect();
    let expected = match schema {
        Some(schema) => QualifiedName::qualified(schema, name),
        None => QualifiedName::unqualified(name),
    };
    assert_eq!(created, [&expected]);
}

#[rstest]
#[case::enum_type("CREATE TYPE mood AS ENUM ('sad', 'ok');")]
#[case::alter_type_alter_attribute("ALTER TYPE address ALTER ATTRIBUTE zip TYPE varchar(10);")]
#[case::alter_type_drop_attribute("ALTER TYPE address DROP ATTRIBUTE street;")]
#[case::alter_type_rename_attribute("ALTER TYPE address RENAME ATTRIBUTE zip TO postcode;")]
#[case::alter_foreign_table_alter_column_type(
    "ALTER FOREIGN TABLE remote_orders ALTER COLUMN id TYPE numeric;"
)]
#[case::alter_foreign_table_add_column(
    "ALTER FOREIGN TABLE remote_orders ADD COLUMN n text NOT NULL;"
)]
#[case::alter_foreign_table_rename_column(
    "ALTER FOREIGN TABLE remote_orders RENAME COLUMN n TO m;"
)]
#[case::alter_foreign_table_rename("ALTER FOREIGN TABLE remote_orders RENAME TO remote_purchases;")]
#[case::alter_view_alter_column("ALTER VIEW order_names ALTER COLUMN name SET DEFAULT 'x';")]
#[case::alter_view_rename_column("ALTER VIEW order_names RENAME COLUMN name TO order_name;")]
#[case::alter_view_rename("ALTER VIEW order_names RENAME TO order_labels;")]
#[case::alter_materialized_view_set("ALTER MATERIALIZED VIEW order_totals SET (fillfactor = 70);")]
#[case::alter_materialized_view_rename_column(
    "ALTER MATERIALIZED VIEW order_totals RENAME COLUMN n TO total;"
)]
#[case::alter_materialized_view_rename("ALTER MATERIALIZED VIEW order_totals RENAME TO totals;")]
#[case::alter_sequence_owned_by("ALTER SEQUENCE order_no OWNED BY NONE;")]
#[case::alter_sequence_rename("ALTER SEQUENCE order_no RENAME TO order_number;")]
fn a_statement_written_for_a_relation_that_is_not_a_table_is_ignored(#[case] sql: &str) {
    let nodes = parse_sql(sql);

    assert!(
        matches!(nodes.as_slice(), [located] if matches!(located.node, IrNode::Ignored { .. })),
        "{nodes:?}"
    );
}

#[rstest]
#[case::alter_column_type("ALTER TABLE orders ALTER COLUMN id TYPE numeric;")]
#[case::only("ALTER TABLE ONLY orders ADD COLUMN n text NOT NULL;")]
#[case::if_exists("ALTER TABLE IF EXISTS orders DROP COLUMN n;")]
fn alter_table_is_an_alter_table_node(#[case] sql: &str) {
    let nodes = parse_sql(sql);

    assert!(
        matches!(nodes.as_slice(), [located] if matches!(located.node, IrNode::AlterTable(_))),
        "{nodes:?}"
    );
}

#[test]
fn alter_table_rename_column_is_a_rename_column_node() {
    let nodes = parse_sql("ALTER TABLE orders RENAME COLUMN n TO note;");

    assert!(
        matches!(nodes.as_slice(), [located] if matches!(located.node, IrNode::RenameColumn { .. })),
        "{nodes:?}"
    );
}

#[test]
fn a_select_without_into_is_ignored() {
    let nodes = parse_sql("SELECT * FROM orders;");

    assert!(
        matches!(nodes.as_slice(), [located] if matches!(located.node, IrNode::Ignored { .. })),
        "{nodes:?}"
    );
}

#[test]
fn test_parse_alter_table_enable_trigger_as_other() {
    // ALTER TABLE with an unrecognized subtype produces AlterTable with Other actions, not Ignored
    let sql = "ALTER TABLE foo ENABLE TRIGGER ALL;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.name.name, "foo");
            assert_eq!(at.actions.len(), 1);
            assert!(matches!(at.actions[0], AlterTableAction::Other { .. }));
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_table_owner_as_other() {
    let sql = "ALTER TABLE foo OWNER TO new_owner;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    // OWNER TO is parsed as AlterTableStmt by pg_query but maps to Other action
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            assert!(matches!(at.actions[0], AlterTableAction::Other { .. }));
        }
        // Some pg_query versions may route OWNER TO elsewhere, accept Ignored too
        IrNode::Ignored { .. } => {}
        other => panic!("Expected AlterTable or Ignored, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_table_drop_not_null() {
    let sql = "ALTER TABLE foo ALTER COLUMN bar DROP NOT NULL;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::DropNotNull { column_name } => {
                    assert_eq!(column_name, "bar");
                }
                other => panic!("Expected DropNotNull action, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_table_drop_constraint() {
    let sql = "ALTER TABLE orders DROP CONSTRAINT fk_customer;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.name.name, "orders");
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::DropConstraint { constraint_name } => {
                    assert_eq!(constraint_name, "fk_customer");
                }
                other => panic!("Expected DropConstraint action, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_table_validate_constraint() {
    let sql = "ALTER TABLE orders VALIDATE CONSTRAINT fk_customer;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.name.name, "orders");
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::ValidateConstraint { constraint_name } => {
                    assert_eq!(constraint_name, "fk_customer");
                }
                other => panic!("Expected ValidateConstraint action, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_table_drop_constraint_if_exists() {
    let sql = "ALTER TABLE orders DROP CONSTRAINT IF EXISTS fk_customer;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.name.name, "orders");
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::DropConstraint { constraint_name } => {
                    assert_eq!(constraint_name, "fk_customer");
                }
                other => panic!("Expected DropConstraint action, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_default_float_literal() {
    let sql = "CREATE TABLE t (price numeric DEFAULT 9.99);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            // Float literals come through as Literal
            assert!(ct.columns[0].default_expr.is_some());
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_default_null() {
    let sql = "CREATE TABLE t (name text DEFAULT NULL);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert!(ct.columns[0].default_expr.is_some());
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_default_typecast() {
    let sql = "CREATE TABLE t (ts timestamptz DEFAULT '2024-01-01'::timestamptz);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert!(matches!(
                ct.columns[0].default_expr,
                Some(DefaultExpr::Other { .. })
            ));
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_default_expression() {
    let sql = "CREATE TABLE t (computed int DEFAULT 1 + 2);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            // Arithmetic expressions should produce Other
            assert!(ct.columns[0].default_expr.is_some());
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_table_add_column_with_inline_fk() {
    let sql = "ALTER TABLE orders ADD COLUMN customer_id int REFERENCES customers(id);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            // Should produce AddColumn + AddConstraint (FK)
            assert!(
                at.actions.len() >= 2,
                "Expected at least 2 actions (AddColumn + FK), got {}",
                at.actions.len()
            );
            assert!(matches!(at.actions[0], AlterTableAction::AddColumn(_)));
            assert!(matches!(
                at.actions[1],
                AlterTableAction::AddConstraint {
                    constraint: TableConstraint::ForeignKey { .. },
                    origin: ConstraintOrigin::AddColumn,
                }
            ));
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_table_add_column_with_inline_unique() {
    let sql = "ALTER TABLE t ADD COLUMN email text UNIQUE;";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert!(at.actions.len() >= 2);
            assert!(matches!(at.actions[0], AlterTableAction::AddColumn(_)));
            assert!(matches!(
                at.actions[1],
                AlterTableAction::AddConstraint {
                    constraint: TableConstraint::Unique { .. },
                    origin: ConstraintOrigin::AddColumn,
                }
            ));
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_table_add_column_with_inline_check() {
    let sql = "ALTER TABLE t ADD COLUMN age int CHECK (age > 0);";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert!(at.actions.len() >= 2);
            assert!(matches!(at.actions[0], AlterTableAction::AddColumn(_)));
            assert!(matches!(
                at.actions[1],
                AlterTableAction::AddConstraint {
                    constraint: TableConstraint::Check { .. },
                    origin: ConstraintOrigin::AddColumn,
                }
            ));
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[rstest]
#[case::unique("ALTER TABLE t ADD UNIQUE (a);")]
#[case::named_primary_key("ALTER TABLE t ADD CONSTRAINT t_pk PRIMARY KEY (a);")]
#[case::primary_key_using_index("ALTER TABLE t ADD PRIMARY KEY USING INDEX t_a_idx;")]
#[case::check("ALTER TABLE t ADD CHECK (a > 0);")]
#[case::foreign_key("ALTER TABLE t ADD FOREIGN KEY (a) REFERENCES ref;")]
#[case::exclude("ALTER TABLE t ADD EXCLUDE USING gist (a WITH &&);")]
fn add_constraint_subcommand_has_add_constraint_origin(#[case] sql: &str) {
    let nodes = parse_sql(sql);
    let IrNode::AlterTable(at) = &nodes[0].node else {
        panic!("Expected AlterTable for `{sql}`, got: {:?}", nodes[0].node);
    };
    assert!(
        matches!(
            at.actions.as_slice(),
            [AlterTableAction::AddConstraint {
                origin: ConstraintOrigin::AddConstraint,
                ..
            }]
        ),
        "{:?}",
        at.actions
    );
}

#[test]
fn add_column_inline_constraints_follow_their_column_in_written_order_with_add_column_origin() {
    let nodes = parse_sql(
        "ALTER TABLE t ADD COLUMN c int REFERENCES ref UNIQUE CHECK (c > 0),
            ADD CONSTRAINT t_a_key UNIQUE (a),
            ADD COLUMN d int PRIMARY KEY;",
    );
    let IrNode::AlterTable(at) = &nodes[0].node else {
        panic!("Expected AlterTable, got: {:?}", nodes[0].node);
    };
    assert_eq!(
        at.actions,
        [
            AlterTableAction::AddColumn(ColumnDef::test("c", "int4")),
            AlterTableAction::add_column_constraint(TableConstraint::ForeignKey {
                name: None,
                columns: vec!["c".to_string()],
                ref_table: QualifiedName::unqualified("ref"),
                ref_columns: vec![],
                not_valid: false,
            }),
            AlterTableAction::add_column_constraint(TableConstraint::Unique {
                name: None,
                columns: vec!["c".to_string()],
                include_columns: vec![],
                using_index: None,
            }),
            AlterTableAction::add_column_constraint(TableConstraint::Check {
                name: None,
                expression: "c > 0".to_string(),
                referenced_columns: vec!["c".to_string()],
                not_valid: false,
            }),
            AlterTableAction::add_constraint(TableConstraint::Unique {
                name: Some("t_a_key".to_string()),
                columns: vec!["a".to_string()],
                include_columns: vec![],
                using_index: None,
            }),
            AlterTableAction::AddColumn(ColumnDef::test("d", "int4").with_inline_pk()),
            AlterTableAction::add_column_constraint(TableConstraint::PrimaryKey {
                name: None,
                columns: vec!["d".to_string()],
                include_columns: vec![],
                using_index: None,
            }),
        ]
    );
}

#[test]
fn test_parse_create_table_with_named_check() {
    let sql = "CREATE TABLE t (col int, CONSTRAINT chk_col CHECK (col > 0));";
    let nodes = parse_sql(sql);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            let check = ct
                .constraints
                .iter()
                .find(|c| matches!(c, TableConstraint::Check { .. }));
            assert!(check.is_some());
            match check.unwrap() {
                TableConstraint::Check { name, .. } => {
                    assert_eq!(name.as_deref(), Some("chk_col"));
                }
                _ => unreachable!(),
            }
        }
        other => panic!("Expected CreateTable, got: {:?}", other),
    }
}

#[test]
fn test_relation_to_qualified_name_none() {
    let name = relation_to_qualified_name(None);
    assert_eq!(name.name, "unknown");
}

#[test]
fn test_relation_persistence_none() {
    assert_eq!(relation_persistence(None), TablePersistence::Permanent);
}

#[test]
fn test_parse_cluster_with_index() {
    let sql = "CLUSTER customers USING idx_customers_email;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::Cluster(c) => {
            assert_eq!(c.table, QualifiedName::unqualified("customers"));
            assert_eq!(c.index.as_deref(), Some("idx_customers_email"));
        }
        other => panic!("Expected Cluster, got: {:?}", other),
    }
}

#[test]
fn test_parse_cluster_without_index() {
    let sql = "CLUSTER events;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::Cluster(c) => {
            assert_eq!(c.table, QualifiedName::unqualified("events"));
            assert!(c.index.is_none());
        }
        other => panic!("Expected Cluster, got: {:?}", other),
    }
}

#[test]
fn test_parse_cluster_schema_qualified() {
    let sql = "CLUSTER myschema.orders USING idx_orders_id;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::Cluster(c) => {
            assert_eq!(c.table.schema.as_deref(), Some("myschema"));
            assert_eq!(c.table.name, "orders");
            assert_eq!(c.index.as_deref(), Some("idx_orders_id"));
        }
        other => panic!("Expected Cluster, got: {:?}", other),
    }
}

#[test]
fn test_parse_vacuum_full() {
    let sql = "VACUUM FULL orders;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::VacuumFull(v) => {
            assert_eq!(
                v.table.as_ref().unwrap(),
                &QualifiedName::unqualified("orders")
            );
        }
        other => panic!("Expected VacuumFull, got: {:?}", other),
    }
}

#[test]
fn test_parse_vacuum_full_schema_qualified() {
    let sql = "VACUUM FULL myschema.orders;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::VacuumFull(v) => {
            let table = v.table.as_ref().unwrap();
            assert_eq!(table.schema.as_deref(), Some("myschema"));
            assert_eq!(table.name, "orders");
        }
        other => panic!("Expected VacuumFull, got: {:?}", other),
    }
}

#[test]
fn test_parse_vacuum_full_analyze() {
    let sql = "VACUUM (FULL, ANALYZE) orders;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::VacuumFull(v) => {
            assert_eq!(
                v.table.as_ref().unwrap(),
                &QualifiedName::unqualified("orders")
            );
        }
        other => panic!("Expected VacuumFull, got: {:?}", other),
    }
}

#[test]
fn test_parse_vacuum_full_multiple_tables() {
    let sql = "VACUUM FULL orders, customers;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 2);
    match &nodes[0].node {
        IrNode::VacuumFull(v) => {
            assert_eq!(
                v.table.as_ref().unwrap(),
                &QualifiedName::unqualified("orders")
            );
        }
        other => panic!("Expected VacuumFull for first table, got: {:?}", other),
    }
    match &nodes[1].node {
        IrNode::VacuumFull(v) => {
            assert_eq!(
                v.table.as_ref().unwrap(),
                &QualifiedName::unqualified("customers")
            );
        }
        other => panic!("Expected VacuumFull for second table, got: {:?}", other),
    }
}

#[test]
fn test_parse_vacuum_full_no_table() {
    let nodes = parse_sql("VACUUM FULL;");
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::VacuumFull(v) => {
            assert!(
                v.table.is_none(),
                "VACUUM FULL with no table should have table=None"
            );
        }
        other => panic!("Expected VacuumFull, got: {other:?}"),
    }
}

#[test]
fn test_partition_by_range() {
    let nodes =
        parse_sql("CREATE TABLE measurements (id int, ts timestamptz) PARTITION BY RANGE (ts);");
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            let pb = ct
                .partition_by
                .as_ref()
                .expect("partition_by should be set");
            assert_eq!(pb.strategy, PartitionStrategy::Range);
            assert_eq!(pb.columns, vec!["ts".to_string()]);
            assert!(ct.partition_of.is_none());
        }
        other => panic!("Expected CreateTable, got {:?}", other),
    }
}

#[test]
fn test_partition_by_list() {
    let nodes =
        parse_sql("CREATE TABLE sales (region text, amount int) PARTITION BY LIST (region);");
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            let pb = ct
                .partition_by
                .as_ref()
                .expect("partition_by should be set");
            assert_eq!(pb.strategy, PartitionStrategy::List);
            assert_eq!(pb.columns, vec!["region".to_string()]);
        }
        other => panic!("Expected CreateTable, got {:?}", other),
    }
}

#[test]
fn test_partition_by_hash() {
    let nodes = parse_sql("CREATE TABLE data (id int) PARTITION BY HASH (id);");
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            let pb = ct
                .partition_by
                .as_ref()
                .expect("partition_by should be set");
            assert_eq!(pb.strategy, PartitionStrategy::Hash);
            assert_eq!(pb.columns, vec!["id".to_string()]);
        }
        other => panic!("Expected CreateTable, got {:?}", other),
    }
}

#[test]
fn test_partition_of() {
    let nodes = parse_sql(
        "CREATE TABLE measurements_2024 PARTITION OF measurements FOR VALUES FROM ('2024-01-01') TO ('2025-01-01');",
    );
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            assert!(ct.partition_by.is_none());
            let parent = ct
                .partition_of
                .as_ref()
                .expect("partition_of should be set");
            assert_eq!(parent.name, "measurements");
            assert!(parent.schema.is_none());
        }
        other => panic!("Expected CreateTable, got {:?}", other),
    }
}

#[test]
fn test_attach_partition() {
    let nodes = parse_sql(
        "ALTER TABLE measurements ATTACH PARTITION measurements_2024 FOR VALUES FROM ('2024-01-01') TO ('2025-01-01');",
    );
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.name.name, "measurements");
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::AttachPartition { child } => {
                    assert_eq!(child.name, "measurements_2024");
                }
                other => panic!("Expected AttachPartition, got {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got {:?}", other),
    }
}

#[test]
fn test_detach_partition() {
    let nodes = parse_sql("ALTER TABLE measurements DETACH PARTITION measurements_2024;");
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::DetachPartition { child, mode } => {
                    assert_eq!(child.name, "measurements_2024");
                    assert_eq!(*mode, DetachPartitionMode::Plain);
                }
                other => panic!("Expected DetachPartition, got {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got {:?}", other),
    }
}

#[test]
fn test_detach_partition_concurrently() {
    let nodes =
        parse_sql("ALTER TABLE measurements DETACH PARTITION measurements_2024 CONCURRENTLY;");
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::DetachPartition { child, mode } => {
                    assert_eq!(child.name, "measurements_2024");
                    assert_eq!(*mode, DetachPartitionMode::Concurrently);
                }
                other => panic!("Expected DetachPartition, got {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got {:?}", other),
    }
}

#[test]
fn test_detach_partition_finalize() {
    let nodes =
        parse_sql("ALTER TABLE measurements DETACH PARTITION audit.measurements_2024 FINALIZE;");
    assert_eq!(nodes.len(), 1);
    let IrNode::AlterTable(at) = &nodes[0].node else {
        panic!("Expected AlterTable, got {:?}", nodes[0].node);
    };
    assert_eq!(at.name.name, "measurements");
    let [AlterTableAction::DetachPartition { child, mode }] = at.actions.as_slice() else {
        panic!("Expected one DetachPartition, got {:?}", at.actions);
    };
    assert_eq!(*mode, DetachPartitionMode::Finalize);
    assert_eq!(child.schema.as_deref(), Some("audit"));
    assert_eq!(child.name, "measurements_2024");
}

#[test]
fn test_partition_by_expression() {
    let nodes = parse_sql(
        "CREATE TABLE events (id int, ts timestamptz) PARTITION BY RANGE (EXTRACT(YEAR FROM ts));",
    );
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            let pb = ct
                .partition_by
                .as_ref()
                .expect("partition_by should be set");
            assert_eq!(pb.strategy, PartitionStrategy::Range);
            // Expression partition key: column refs are extracted from the AST
            // instead of deparsing the expression text.
            assert_eq!(pb.columns, vec!["ts".to_string()]);
        }
        other => panic!("Expected CreateTable, got {:?}", other),
    }
}

#[test]
fn test_partition_by_expression_date_trunc() {
    let nodes = parse_sql(
        "CREATE TABLE events (id int, ts timestamptz) PARTITION BY RANGE (date_trunc('month', ts));",
    );
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            let pb = ct
                .partition_by
                .as_ref()
                .expect("partition_by should be set");
            assert_eq!(pb.strategy, PartitionStrategy::Range);
            assert_eq!(pb.columns, vec!["ts".to_string()]);
        }
        other => panic!("Expected CreateTable, got {:?}", other),
    }
}

#[test]
fn test_partition_by_mixed_column_and_expression() {
    // One simple column and one expression — both should be resolved to column refs.
    let nodes = parse_sql(
        "CREATE TABLE events (id int, region text, ts timestamptz) PARTITION BY RANGE (region, date_trunc('month', ts));",
    );
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            let pb = ct
                .partition_by
                .as_ref()
                .expect("partition_by should be set");
            assert_eq!(pb.strategy, PartitionStrategy::Range);
            assert_eq!(pb.columns, vec!["region".to_string(), "ts".to_string()]);
        }
        other => panic!("Expected CreateTable, got {:?}", other),
    }
}

#[test]
fn test_partition_by_expression_arithmetic() {
    // Expression referencing two columns: (a + b)
    let nodes = parse_sql("CREATE TABLE data (a int, b int, c text) PARTITION BY RANGE ((a + b));");
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::CreateTable(ct) => {
            let pb = ct
                .partition_by
                .as_ref()
                .expect("partition_by should be set");
            assert_eq!(pb.strategy, PartitionStrategy::Range);
            assert_eq!(pb.columns, vec!["a".to_string(), "b".to_string()]);
        }
        other => panic!("Expected CreateTable, got {:?}", other),
    }
}

#[rstest]
#[case::first_appearance_order("((b + a))", &["b", "a"])]
#[case::repeated_column("((a + a))", &["a"])]
#[case::collated_function_call("((lower(t) COLLATE \"C\"))", &["t"])]
#[case::subscript("((arr[1]))", &["arr"])]
#[case::array_constructor("((ARRAY[a, b]))", &["a", "b"])]
#[case::in_list("((a IN (b, 1)))", &["a", "b"])]
#[case::between("((a BETWEEN 0 AND b))", &["a", "b"])]
#[case::is_true("((flag IS TRUE))", &["flag"])]
#[case::named_argument("((make_interval(days => a)))", &["a"])]
#[case::row_constructor("((ROW(a, b)))", &["a", "b"])]
#[case::is_json("((t IS JSON))", &["t"])]
#[case::json_value("((JSON_VALUE(doc, '$.region')))", &["doc"])]
#[case::is_document("((x IS DOCUMENT))", &["x"])]
#[case::xmlforest("((XMLFOREST(a AS first, b)::text))", &["a", "b"])]
#[case::json_object("((JSON_OBJECT('k': t)::text))", &["t"])]
#[case::plain_column_then_expression("(flag, (b + a))", &["flag", "b", "a"])]
fn test_partition_by_expression_records_its_distinct_columns_in_first_appearance_order(
    #[case] key: &str,
    #[case] expected: &[&str],
) {
    let sql = format!(
        "CREATE TABLE data (a int, b int, t text, flag bool, arr int[]) PARTITION BY RANGE {key};"
    );
    match &parse_sql(&sql)[0].node {
        IrNode::CreateTable(ct) => {
            let pb = ct
                .partition_by
                .as_ref()
                .expect("partition_by should be set");
            assert_eq!(pb.columns, expected);
        }
        other => panic!("Expected CreateTable, got {:?}", other),
    }
}

#[test]
fn test_partition_by_expression_with_no_searched_column_keeps_its_text() {
    let sql = "CREATE TABLE data (doc jsonb) PARTITION BY LIST ((JSON_ARRAY(SELECT doc)::text));";
    match &parse_sql(sql)[0].node {
        IrNode::CreateTable(ct) => {
            let pb = ct
                .partition_by
                .as_ref()
                .expect("partition_by should be set");
            assert_eq!(pb.columns, ["JSON_ARRAY(SELECT doc)::text"]);
        }
        other => panic!("Expected CreateTable, got {:?}", other),
    }
}

#[rstest]
#[case::parenthesized("((a))")]
#[case::collate_inside_parentheses("((a COLLATE \"C\"))")]
fn test_partition_by_parenthesized_column_is_the_column(#[case] key: &str) {
    let sql = format!("CREATE TABLE data (a text) PARTITION BY RANGE {key};");
    match &parse_sql(&sql)[0].node {
        IrNode::CreateTable(ct) => {
            let pb = ct
                .partition_by
                .as_ref()
                .expect("partition_by should be set");
            assert_eq!(pb.columns, ["a"]);
        }
        other => panic!("Expected CreateTable, got {:?}", other),
    }
}

#[test]
fn test_parse_alter_column_set_default_literal() {
    let sql = "ALTER TABLE t ALTER COLUMN col SET DEFAULT 42;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::SetDefault {
                    column_name,
                    default_expr,
                } => {
                    assert_eq!(column_name, "col");
                    assert!(
                        matches!(default_expr, DefaultExpr::Literal(v) if v == "42"),
                        "Expected Literal(\"42\"), got: {:?}",
                        default_expr,
                    );
                }
                other => panic!("Expected SetDefault, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_column_set_default_function() {
    let sql = "ALTER TABLE t ALTER COLUMN created_at SET DEFAULT now();";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::SetDefault {
                    column_name,
                    default_expr,
                } => {
                    assert_eq!(column_name, "created_at");
                    assert!(
                        matches!(default_expr, DefaultExpr::FunctionCall { name, .. } if name == "now"),
                        "Expected FunctionCall now(), got: {:?}",
                        default_expr,
                    );
                }
                other => panic!("Expected SetDefault, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_column_drop_default() {
    let sql = "ALTER TABLE t ALTER COLUMN col DROP DEFAULT;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::DropDefault { column_name } => {
                    assert_eq!(column_name, "col");
                }
                other => panic!("Expected DropDefault, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

fn alter_table_actions(sql: &str) -> Vec<AlterTableAction<QualifiedName>> {
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1, "{sql}");
    match nodes.into_iter().next().map(|located| located.node) {
        Some(IrNode::AlterTable(alter_table)) => alter_table.actions,
        other => panic!("Expected AlterTable, got: {other:?}"),
    }
}

#[rstest]
#[case::with_column_keyword("ALTER TABLE t ALTER COLUMN doubled SET EXPRESSION AS (total * 3);")]
#[case::without_column_keyword("ALTER TABLE t ALTER doubled SET EXPRESSION AS (total * 3);")]
#[case::only("ALTER TABLE ONLY t ALTER COLUMN doubled SET EXPRESSION AS (total * 3);")]
fn test_parse_alter_column_set_expression(#[case] sql: &str) {
    assert_eq!(
        alter_table_actions(sql),
        vec![AlterTableAction::SetExpression {
            column_name: "doubled".to_string(),
        }]
    );
}

#[test]
fn test_parse_set_expression_among_other_actions_keeps_written_order() {
    let actions = alter_table_actions(
        "ALTER TABLE t \
             ALTER COLUMN doubled SET EXPRESSION AS (total * 3), \
             ALTER COLUMN total SET NOT NULL;",
    );

    assert_eq!(
        actions,
        vec![
            AlterTableAction::SetExpression {
                column_name: "doubled".to_string(),
            },
            AlterTableAction::SetNotNull {
                column_name: "total".to_string(),
            },
        ]
    );
}

#[test]
fn test_parse_alter_column_drop_expression_is_not_modelled() {
    let actions = alter_table_actions("ALTER TABLE t ALTER COLUMN doubled DROP EXPRESSION;");

    assert!(
        matches!(actions.as_slice(), [AlterTableAction::Other { .. }]),
        "got {actions:?}"
    );
}

#[test]
fn test_parse_alter_column_set_default_string_literal() {
    let sql = "ALTER TABLE t ALTER COLUMN status SET DEFAULT 'active';";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::SetDefault {
                    column_name,
                    default_expr,
                } => {
                    assert_eq!(column_name, "status");
                    assert!(
                        matches!(default_expr, DefaultExpr::Literal(v) if v == "active"),
                        "Expected Literal(\"active\"), got: {:?}",
                        default_expr,
                    );
                }
                other => panic!("Expected SetDefault, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

fn using_of_alter_column_type(sql: &str) -> Option<String> {
    match parse_sql(sql).remove(0).node {
        IrNode::AlterTable(at) => match at.actions.into_iter().next() {
            Some(AlterTableAction::AlterColumnType { using, .. }) => using,
            other => panic!("Expected AlterColumnType, got: {other:?}"),
        },
        other => panic!("Expected AlterTable, got: {other:?}"),
    }
}

#[rstest]
#[case::function_call("TYPE text USING upper(code)", "upper(code)")]
#[case::operator("TYPE text USING code || 'x'", "code || 'x'")]
#[case::cast_to_another_type("TYPE text USING code::int", "code::int")]
#[case::cast_to_the_new_type_with_another_length(
    "TYPE varchar(20) USING code::varchar(5)",
    "code::varchar(5)"
)]
#[case::another_column("TYPE text USING other", "other")]
#[case::the_column_of_another_table("TYPE text USING u.code", "u.code")]
#[case::the_column_of_the_table_in_another_schema("TYPE text USING audit.t.code", "audit.t.code")]
#[case::cast_of_an_expression_to_the_new_type(
    "TYPE text USING upper(code)::text",
    "upper(code)::text"
)]
#[case::cast_to_the_element_type_of_the_new_array_type(
    "TYPE text[] USING code::text",
    "code::text"
)]
#[case::cast_to_an_array_of_the_new_type("TYPE text USING code::text[]", "code::text[]")]
#[case::cast_to_an_array_type_of_the_same_name_in_another_schema(
    "TYPE label[] USING code::s2.label[]",
    "code::s2.label[]"
)]
#[case::cast_to_an_array_type_with_another_name_modifier(
    "TYPE geometry(Point)[] USING code::geometry(Polygon)[]",
    "code::geometry(polygon)[]"
)]
fn using_expression_that_computes_a_value_is_kept(#[case] alter_column: &str, #[case] using: &str) {
    assert_eq!(
        using_of_alter_column_type(&format!("ALTER TABLE t ALTER COLUMN code {alter_column};"))
            .as_deref(),
        Some(using)
    );
}

#[rstest]
#[case::no_using("TYPE text")]
#[case::the_column("TYPE text USING code")]
#[case::the_column_in_parentheses("TYPE text USING (code)")]
#[case::the_column_qualified_by_its_table("TYPE text USING t.code")]
#[case::the_qualified_column_cast_to_the_new_type("TYPE text USING (t.code)::text")]
#[case::the_column_cast_to_the_new_type("TYPE text USING code::text")]
#[case::the_column_cast_with_the_new_length("TYPE varchar(20) USING CAST(code AS varchar(20))")]
#[case::the_column_cast_under_another_type_name(
    "TYPE varchar(20) USING code::character varying(20)"
)]
#[case::the_column_cast_to_the_new_array_type("TYPE text[] USING code::text[]")]
#[case::the_column_cast_to_the_new_array_type_spelled_with_pg_catalog(
    "TYPE int[] USING code::pg_catalog.int4[]"
)]
#[case::the_column_cast_to_a_scalar_type_of_the_same_name_in_another_schema(
    "TYPE label USING code::s2.label"
)]
#[case::the_column_cast_to_the_new_array_type_with_another_spelling(
    "TYPE text[] USING CAST(code AS text ARRAY[3])"
)]
fn using_that_is_just_the_column_is_dropped(#[case] alter_column: &str) {
    assert_eq!(
        using_of_alter_column_type(&format!("ALTER TABLE t ALTER COLUMN code {alter_column};")),
        None
    );
}

#[test]
fn using_the_column_qualified_by_the_written_schema_and_table_is_dropped() {
    assert_eq!(
        using_of_alter_column_type(
            "ALTER TABLE audit.t ALTER COLUMN code TYPE text USING audit.t.code;"
        ),
        None
    );
}

#[rstest]
#[case::without_only("ALTER TABLE events ADD PRIMARY KEY (id);", false)]
#[case::only("ALTER TABLE ONLY events ADD PRIMARY KEY (id);", true)]
#[case::only_with_schema("ALTER TABLE ONLY app.events ADD PRIMARY KEY (id);", true)]
#[case::descendants_marked_explicitly("ALTER TABLE events * ADD PRIMARY KEY (id);", false)]
fn alter_table_keeps_only(#[case] sql: &str, #[case] only: bool) {
    let nodes = parse_sql(sql);
    let IrNode::AlterTable(at) = &nodes[0].node else {
        panic!("Expected AlterTable, got: {:?}", nodes[0].node);
    };
    assert_eq!(at.only, only);
}

#[test]
fn test_parse_alter_column_set_default_typecast() {
    let sql = "ALTER TABLE t ALTER COLUMN created_at SET DEFAULT '2024-01-01'::timestamptz;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::SetDefault {
                    column_name,
                    default_expr,
                } => {
                    assert_eq!(column_name, "created_at");
                    assert!(
                        matches!(default_expr, DefaultExpr::Other { sql, .. } if sql.contains("timestamptz")),
                        "Expected Other with typecast, got: {:?}",
                        default_expr,
                    );
                }
                other => panic!("Expected SetDefault, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[test]
fn test_parse_alter_column_set_default_null() {
    let sql = "ALTER TABLE t ALTER COLUMN col SET DEFAULT NULL;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::AlterTable(at) => {
            assert_eq!(at.actions.len(), 1);
            match &at.actions[0] {
                AlterTableAction::SetDefault {
                    column_name,
                    default_expr,
                } => {
                    assert_eq!(column_name, "col");
                    assert!(
                        matches!(default_expr, DefaultExpr::Literal(v) if v == "NULL"),
                        "Expected Literal(\"NULL\"), got: {:?}",
                        default_expr,
                    );
                }
                other => panic!("Expected SetDefault, got: {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got: {:?}", other),
    }
}

#[rstest]
#[case::plain("v text", None)]
#[case::identity_always(
    "v bigint GENERATED ALWAYS AS IDENTITY",
    Some(GeneratedColumn::Identity)
)]
#[case::identity_by_default(
    "v bigint NOT NULL GENERATED BY DEFAULT AS IDENTITY",
    Some(GeneratedColumn::Identity)
)]
#[case::stored_expression(
    "v int GENERATED ALWAYS AS (id + 1) STORED",
    Some(GeneratedColumn::StoredExpression)
)]
#[case::virtual_expression(
    "v int NOT NULL GENERATED ALWAYS AS (id + 1) VIRTUAL",
    Some(GeneratedColumn::VirtualExpression)
)]
#[case::expression_without_a_storage_keyword(
    "v int GENERATED ALWAYS AS (id + 1)",
    Some(GeneratedColumn::VirtualExpression)
)]
fn generated_clause_of_a_column_is_recorded(
    #[case] column: &str,
    #[case] generated: Option<GeneratedColumn>,
) {
    let parsed_columns = |sql: String| -> Vec<ColumnDef> {
        parse_sql(&sql)
            .into_iter()
            .flat_map(|stmt| match stmt.node {
                IrNode::CreateTable(ct) => ct.columns,
                IrNode::AlterTable(at) => at
                    .actions
                    .into_iter()
                    .filter_map(|action| match action {
                        AlterTableAction::AddColumn(col) => Some(col),
                        _ => None,
                    })
                    .collect(),
                other => panic!("unexpected node: {other:?}"),
            })
            .filter(|col| col.name == "v")
            .collect()
    };

    let columns = parsed_columns(format!(
        "CREATE TABLE t (id int, {column}); ALTER TABLE t ADD COLUMN {column};"
    ));

    assert_eq!(columns.len(), 2, "{columns:?}");
    for parsed in columns {
        assert_eq!(parsed.generated, generated, "{parsed:?}");
        assert_eq!(
            parsed.nullable,
            !column.contains("NOT NULL") && generated != Some(GeneratedColumn::Identity),
            "{parsed:?}"
        );
    }
}

const ONE_STATEMENT_OF_EACH_KIND: &[&str] = &[
    "CREATE TABLE orders (id bigint PRIMARY KEY, status text)",
    "CREATE TEMPORARY TABLE staging AS SELECT * FROM orders",
    "ALTER TABLE orders ADD COLUMN note text, ALTER COLUMN status SET NOT NULL",
    "ALTER TABLE orders RENAME TO purchases",
    "ALTER TABLE orders RENAME COLUMN status TO state",
    "ALTER TABLE orders RENAME CONSTRAINT orders_pkey TO purchases_pkey",
    "ALTER INDEX orders_status_idx RENAME TO purchases_status_idx",
    "ALTER INDEX orders_parent_idx ATTACH PARTITION orders_child_idx",
    "ALTER INDEX orders_status_idx SET (fillfactor = 70)",
    "ALTER SEQUENCE orders_id_seq RESTART WITH 1000",
    "CREATE INDEX CONCURRENTLY orders_status_idx ON orders (status)",
    "DROP INDEX orders_status_idx",
    "DROP INDEX CONCURRENTLY orders_status_idx, orders_note_idx",
    "DROP TABLE orders",
    "DROP TABLE orders, customers CASCADE",
    "DROP SCHEMA audit CASCADE",
    "DROP SCHEMA audit, staging",
    "DROP VIEW open_orders",
    "DROP FUNCTION order_total(int)",
    "TRUNCATE orders",
    "TRUNCATE TABLE orders, customers, audit.events CASCADE",
    "TRUNCATE ONLY orders RESTART IDENTITY",
    "INSERT INTO orders (id) VALUES (1)",
    "UPDATE orders SET status = 'done'",
    "DELETE FROM orders",
    "SELECT count(*) FROM orders",
    "CLUSTER orders USING orders_status_idx",
    "CLUSTER",
    "VACUUM FULL",
    "VACUUM (FULL, ANALYZE)",
    "VACUUM FULL orders",
    "VACUUM FULL orders, customers",
    "VACUUM",
    "VACUUM orders",
    "ANALYZE orders",
    "REINDEX TABLE orders",
    "REINDEX INDEX CONCURRENTLY orders_status_idx",
    "BEGIN",
    "START TRANSACTION",
    "SAVEPOINT before_backfill",
    "ROLLBACK TO SAVEPOINT before_backfill",
    "RELEASE SAVEPOINT before_backfill",
    "COMMIT",
    "END",
    "ROLLBACK",
    "ABORT",
    "COMMIT AND CHAIN",
    "ROLLBACK AND CHAIN",
    "PREPARE TRANSACTION 'gid_1'",
    "COMMIT PREPARED 'gid_1'",
    "DO $$ BEGIN PERFORM 1; END $$",
    "SET lock_timeout = '5s'",
    "RESET lock_timeout",
    "LOCK TABLE orders IN ACCESS EXCLUSIVE MODE",
    "GRANT SELECT ON orders TO readonly",
    "REVOKE SELECT ON orders FROM readonly",
    "COMMENT ON TABLE orders IS 'Order table'",
    "CREATE VIEW open_orders AS SELECT * FROM orders",
    "CREATE FUNCTION one() RETURNS int AS 'SELECT 1' LANGUAGE sql",
    "CREATE SEQUENCE order_seq START 1",
    "CREATE EXTENSION IF NOT EXISTS pgcrypto",
    "CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy')",
    "CREATE SCHEMA audit",
    "CREATE TRIGGER trg BEFORE INSERT ON orders FOR EACH ROW EXECUTE FUNCTION audit()",
];

#[rstest]
#[case::one_statement_per_line(";\n")]
#[case::all_statements_on_one_line("; ")]
fn every_statement_of_a_multi_statement_source_yields_at_least_one_node(#[case] separator: &str) {
    let source = format!("{};", ONE_STATEMENT_OF_EACH_KIND.join(separator));

    let mut statement_spans: Vec<SourceSpan> = parse_sql(&source)
        .into_iter()
        .map(|node| node.span)
        .collect();
    statement_spans.dedup();
    let statements_with_a_node: Vec<&str> = statement_spans
        .iter()
        .map(|span| source[span.start_offset..span.end_offset].trim())
        .collect();

    assert_eq!(statements_with_a_node, ONE_STATEMENT_OF_EACH_KIND);
}

#[rstest]
#[case::literal("0", &[])]
#[case::cast_literal("'2024-01-01'::timestamptz", &[])]
#[case::sql_value_keyword("CURRENT_TIMESTAMP", &[])]
#[case::whole_default_is_one_call("gen_random_uuid()", &["gen_random_uuid"])]
#[case::schema_qualified_call("public.uuid_generate_v4()", &["uuid_generate_v4"])]
#[case::cast_of_a_call("(gen_random_uuid())::text", &["gen_random_uuid"])]
#[case::operator("(random() * 10)", &["random"])]
#[case::call_in_the_arguments_of_a_call("md5(random()::text)", &["md5", "random"])]
#[case::named_argument("make_interval(secs => random())", &["make_interval", "random"])]
#[case::coalesce("COALESCE(nextval('s'), 0)", &["nextval"])]
#[case::nullif("NULLIF(random(), 0)", &["random"])]
#[case::greatest("GREATEST(0.5, random())", &["random"])]
#[case::case_condition_and_results(
    "CASE WHEN random() > 0.5 THEN clock_timestamp() ELSE now() END",
    &["random", "clock_timestamp", "now"]
)]
#[case::array_elements("ARRAY[random(), floor(1.5)]", &["random", "floor"])]
#[case::row_fields("ROW(random(), 1)", &["random"])]
#[case::subscript("(ARRAY[random()])[1]", &["random"])]
#[case::in_list("(1 IN (2, floor(random())::int))", &["floor", "random"])]
#[case::between_bounds("(0.5 BETWEEN 0 AND random())", &["random"])]
#[case::boolean_logic_and_null_test("(true AND NOT (random() IS NULL))", &["random"])]
#[case::collate("(md5('a') COLLATE \"C\")", &["md5"])]
#[case::at_time_zone("(now() AT TIME ZONE 'UTC')", &["timezone", "now"])]
#[case::extract("EXTRACT(epoch FROM now())", &["extract", "now"])]
#[case::subquery_is_not_searched("(SELECT random())", &[])]
#[case::xmlelement_attributes_and_content(
    "XMLELEMENT(name a, XMLATTRIBUTES(md5('k') AS k), random())",
    &["md5", "random"]
)]
#[case::xmlforest("XMLFOREST(random() AS a)", &["random"])]
#[case::xmlconcat("XMLCONCAT(random()::text::xml, '<a/>')", &["random"])]
#[case::xmlpi("XMLPI(name a, random()::text)", &["random"])]
#[case::xmlroot("XMLROOT('<a/>'::xml, VERSION random()::text)", &["random"])]
#[case::xmlparse("XMLPARSE(DOCUMENT random()::text)", &["random"])]
#[case::xmlserialize("XMLSERIALIZE(CONTENT random()::text::xml AS text)", &["random"])]
#[case::is_document("(random()::text::xml IS DOCUMENT)", &["random"])]
#[case::xmlexists("XMLEXISTS('//a' PASSING BY REF (random()::text::xml))", &["xmlexists", "random"])]
#[case::json_object_value("JSON_OBJECT('a': random())", &["random"])]
#[case::json_object_key_and_value("JSON_OBJECT(md5('k') VALUE random())", &["md5", "random"])]
#[case::json_array("JSON_ARRAY(random(), 1)", &["random"])]
#[case::json_parse("JSON(random()::text)", &["random"])]
#[case::json_scalar("JSON_SCALAR(random())", &["random"])]
#[case::json_serialize("JSON_SERIALIZE(to_json(random()))", &["to_json", "random"])]
#[case::json_value("JSON_VALUE(to_jsonb(random()), '$')", &["to_jsonb", "random"])]
#[case::json_query("JSON_QUERY(to_jsonb(random()), '$')", &["to_jsonb", "random"])]
#[case::json_exists("JSON_EXISTS(to_jsonb(random()), '$')", &["to_jsonb", "random"])]
#[case::json_value_path_passing_and_behaviors(
    "JSON_VALUE('{}'::jsonb, concat('$', '.a')::jsonpath PASSING random() AS v \
     DEFAULT floor(1.5) ON EMPTY DEFAULT clock_timestamp() ON ERROR)",
    &["concat", "random", "floor", "clock_timestamp"]
)]
#[case::json_objectagg("JSON_OBJECTAGG(md5('k'): random())", &["md5", "random"])]
#[case::json_arrayagg("JSON_ARRAYAGG(random())", &["random"])]
#[case::json_array_of_a_subquery_is_not_searched("JSON_ARRAY(SELECT random())", &[])]
fn default_expression_lists_every_function_it_calls_outermost_first(
    #[case] default: &str,
    #[case] called_functions: &[&str],
) {
    let added = column_definitions(&format!(
        "ALTER TABLE t ADD COLUMN c text DEFAULT {default};"
    ));
    let added_default = added[0].default_expr.as_ref().expect("ADD COLUMN default");
    assert_eq!(added_default.called_functions(), called_functions);

    let set_default = parse_sql(&format!(
        "ALTER TABLE t ALTER COLUMN c SET DEFAULT {default};"
    ));
    let IrNode::AlterTable(alter_table) = &set_default[0].node else {
        panic!("unexpected node: {:?}", set_default[0].node);
    };
    let [AlterTableAction::SetDefault { default_expr, .. }] = alter_table.actions.as_slice() else {
        panic!("unexpected actions: {:?}", alter_table.actions);
    };
    assert_eq!(default_expr.called_functions(), called_functions);
}

#[test]
fn call_with_a_call_in_its_arguments_stays_a_function_call_default() {
    let columns = column_definitions(
        "CREATE TABLE t (c bigint DEFAULT nextval(pg_get_serial_sequence('t', 'c')));",
    );

    assert!(
        matches!(
            &columns[0].default_expr,
            Some(DefaultExpr::FunctionCall { name, calls_in_args, .. })
                if name == "nextval" && calls_in_args == &["pg_get_serial_sequence"]
        ),
        "{:?}",
        columns[0].default_expr
    );
}
