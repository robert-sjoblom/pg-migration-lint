use super::*;
use crate::parser::ir::ConstraintOrigin;
use rstest::rstest;

mod constraints;
mod indexes;
mod transactions;

#[rstest]
#[case::grant("GRANT SELECT ON orders TO readonly;")]
#[case::comment_on("COMMENT ON TABLE orders IS 'Order table';")]
#[case::drop_view("DROP VIEW my_view;")]
#[case::drop_sequence("DROP SEQUENCE my_seq;")]
#[case::drop_type("DROP TYPE my_type;")]
#[case::create_view("CREATE VIEW v AS SELECT 1;")]
#[case::create_function(
    "CREATE FUNCTION add(a int, b int) RETURNS int AS 'SELECT a + b' LANGUAGE sql;"
)]
#[case::create_sequence("CREATE SEQUENCE order_seq START 1;")]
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
fn test_byte_offset_to_line_first_line() {
    assert_eq!(byte_offset_to_line("hello\nworld", 0), 1);
    assert_eq!(byte_offset_to_line("hello\nworld", 3), 1);
}

#[test]
fn test_byte_offset_to_line_second_line() {
    assert_eq!(byte_offset_to_line("hello\nworld", 6), 2);
    assert_eq!(byte_offset_to_line("hello\nworld", 10), 2);
}

#[test]
fn test_byte_offset_to_line_at_newline() {
    // Offset at the newline character itself: still line 1
    assert_eq!(byte_offset_to_line("hello\nworld", 5), 1);
}

#[test]
fn test_byte_offset_to_line_multi_line() {
    let source = "line1\nline2\nline3\nline4";
    assert_eq!(byte_offset_to_line(source, 0), 1);
    assert_eq!(byte_offset_to_line(source, 6), 2);
    assert_eq!(byte_offset_to_line(source, 12), 3);
    assert_eq!(byte_offset_to_line(source, 18), 4);
}

#[test]
fn test_byte_offset_to_line_beyond_end() {
    // Should clamp to source length
    assert_eq!(byte_offset_to_line("hello", 999), 1);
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
                } => {
                    assert_eq!(column_name, "status");
                    assert_eq!(new_type.name, "varchar");
                    assert_eq!(new_type.modifiers, vec![100]);
                    assert!(old_type.is_none());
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
        IrNode::Unparseable { .. } => {} // Expected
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
    assert!(matches!(nodes[0].node, IrNode::Unparseable { .. }));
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
fn test_extract_table_hint_alter() {
    let hint = extract_table_hint_from_raw("ALTER TABLE orders ADD COLUMN x int;");
    assert_eq!(hint, Some(QualifiedName::unqualified("orders")));
}

#[test]
fn test_extract_table_hint_create() {
    let hint = extract_table_hint_from_raw("CREATE TABLE IF NOT EXISTS orders (id int);");
    assert_eq!(hint, Some(QualifiedName::unqualified("orders")));
}

#[test]
fn test_extract_table_hint_alter_lowercase() {
    let hint = extract_table_hint_from_raw("alter table orders add column x int;");
    assert_eq!(hint, Some(QualifiedName::unqualified("orders")));
}

#[test]
fn test_extract_table_hint_create_if_exists() {
    let hint = extract_table_hint_from_raw("CREATE TABLE IF EXISTS orders (id int);");
    assert_eq!(hint, Some(QualifiedName::unqualified("orders")));
}

#[test]
fn test_extract_table_hint_alter_only() {
    let hint = extract_table_hint_from_raw("ALTER TABLE ONLY orders ADD COLUMN x int;");
    assert_eq!(hint, Some(QualifiedName::unqualified("orders")));
}

#[test]
fn test_extract_table_hint_schema_qualified() {
    let hint = extract_table_hint_from_raw("ALTER TABLE public.orders ADD COLUMN x int;");
    assert_eq!(hint, Some(QualifiedName::qualified("public", "orders")));
}

#[test]
fn test_extract_table_hint_none() {
    let hint = extract_table_hint_from_raw("DO $$ BEGIN END $$;");
    assert!(hint.is_none());
}

#[test]
fn test_extract_table_hint_after_comment_whose_uppercase_is_shorter() {
    let hint =
        extract_table_hint_from_raw("-- Sipariş kaydı\nALTER TABLE orders ADD COLUMN note text;");
    assert_eq!(hint, Some(QualifiedName::unqualified("orders")));
}

#[test]
fn test_extract_table_hint_after_literal_whose_uppercase_is_longer() {
    let hint = extract_table_hint_from_raw(
        "INSERT INTO notes VALUES ('ǰǰ');\nALTER TABLE ärenden ADD COLUMN note text;",
    );
    assert_eq!(hint, Some(QualifiedName::unqualified("ärenden")));
}

#[test]
fn test_extract_table_hint_reads_non_ascii_if_as_identifier() {
    let hint = extract_table_hint_from_raw("CREATE TABLE ıf not exists orders (id int);");
    assert_eq!(hint, Some(QualifiedName::unqualified("ıf")));
}

fn parsed_alter_table_name(sql: &str) -> QualifiedName {
    match parse_sql(sql)
        .into_iter()
        .next()
        .map(|located| located.node)
    {
        Some(IrNode::AlterTable(alter)) => alter.name,
        other => panic!("{sql}: expected AlterTable, got {other:?}"),
    }
}

#[rstest]
#[case::quoted_schema_with_dot("\"my.schema\".orders", Some("my.schema"), "orders")]
#[case::quoted_table_with_dot("public.\"my.table\"", Some("public"), "my.table")]
#[case::quoted_schema_and_table_with_dots(
    "\"my.schema\".\"my.table\"",
    Some("my.schema"),
    "my.table"
)]
#[case::escaped_quote("\"a\"\"b\"", None, "a\"b")]
#[case::escaped_quote_before_dot("\"a\"\".b\"", None, "a\".b")]
#[case::quoted_with_space("\"my table\"", None, "my table")]
#[case::quoted_keeps_case("\"Orders\"", None, "Orders")]
#[case::unquoted_is_lowercased("Public.Orders", Some("public"), "orders")]
#[case::unquoted_non_ascii_keeps_case("ÄRENDEN", None, "Ärenden")]
#[case::three_parts_drop_the_database("db.App.\"Orders\"", Some("app"), "Orders")]
#[case::whitespace_around_dot("public . orders", Some("public"), "orders")]
#[case::dollar_in_unquoted("or$ders", None, "or$ders")]
#[case::non_breaking_space_starts_name("\u{a0}orders", None, "\u{a0}orders")]
#[case::ideographic_space_inside_name("or\u{3000}ders", None, "or\u{3000}ders")]
fn test_extract_table_hint_reads_name_as_postgres_does(
    #[case] written_name: &str,
    #[case] schema: Option<&str>,
    #[case] name: &str,
) {
    let sql = format!("ALTER TABLE {written_name} ADD COLUMN note text;");
    let expected = QualifiedName {
        schema: schema.map(str::to_string),
        name: name.to_string(),
    };

    let hint = extract_table_hint_from_raw(&sql);

    assert_eq!(hint.as_ref(), Some(&expected));
    assert_eq!(hint, Some(parsed_alter_table_name(&sql)));
}

#[rstest]
#[case::unquoted("A".repeat(70), "a".repeat(63))]
#[case::quoted(format!("\"{}\"", "A".repeat(70)), "A".repeat(63))]
#[case::multibyte_at_char_boundary("ä".repeat(40), "ä".repeat(31))]
fn test_extract_table_hint_cuts_long_name_to_63_bytes(
    #[case] written_name: String,
    #[case] name: String,
) {
    let sql = format!("ALTER TABLE {written_name} ADD COLUMN note text;");

    let hint = extract_table_hint_from_raw(&sql);

    assert_eq!(hint.as_ref(), Some(&QualifiedName::unqualified(name)));
    assert_eq!(hint, Some(parsed_alter_table_name(&sql)));
}

#[rstest]
#[case::unterminated_quote("ALTER TABLE \"orders ADD COLUMN note text;")]
#[case::unterminated_after_escaped_quote("ALTER TABLE \"orders\"\"")]
#[case::unterminated_multibyte("ALTER TABLE public.\"ärenden")]
#[case::empty_quoted_part("ALTER TABLE \"\".orders ADD COLUMN note text;")]
#[case::empty_part_between_dots("ALTER TABLE public..orders ADD COLUMN note text;")]
#[case::leading_dot("ALTER TABLE .orders ADD COLUMN note text;")]
#[case::trailing_dot("ALTER TABLE public.;")]
#[case::four_parts("ALTER TABLE a.b.c.d ADD COLUMN note text;")]
#[case::leading_digit("ALTER TABLE 1orders ADD COLUMN note text;")]
#[case::leading_dollar("ALTER TABLE $x ADD COLUMN note text;")]
#[case::leading_digit_after_dot("ALTER TABLE public.1x ADD COLUMN note text;")]
fn test_extract_table_hint_none_for_name_postgres_rejects(#[case] sql: &str) {
    assert!(pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).is_err());

    assert_eq!(extract_table_hint_from_raw(sql), None);
}

#[rstest]
#[case::uppercase("U&\"d\\0061ta\"")]
#[case::lowercase("u&\"d\\0061ta\"")]
#[case::after_schema("public.U&\"d\\0061ta\"")]
fn test_extract_table_hint_none_for_unicode_escaped_name(#[case] written_name: &str) {
    let sql = format!("ALTER TABLE {written_name} ADD COLUMN note text;");
    assert_eq!(parsed_alter_table_name(&sql).name, "data");

    assert_eq!(extract_table_hint_from_raw(&sql), None);
}

#[test]
fn test_extract_table_hint_only_before_non_breaking_space_name() {
    let sql = "ALTER TABLE ONLY \u{a0} ADD COLUMN note text;";

    let hint = extract_table_hint_from_raw(sql);

    assert_eq!(hint.as_ref(), Some(&QualifiedName::unqualified("\u{a0}")));
    assert_eq!(hint, Some(parsed_alter_table_name(sql)));
}

#[test]
fn test_extract_table_hint_name_starting_with_only() {
    let hint = extract_table_hint_from_raw("ALTER TABLE only_items ADD COLUMN note text;");
    assert_eq!(hint, Some(QualifiedName::unqualified("only_items")));
}

#[test]
fn test_extract_table_hint_if_exists_only() {
    let hint = extract_table_hint_from_raw("ALTER TABLE IF EXISTS ONLY orders ADD COLUMN x int;");
    assert_eq!(hint, Some(QualifiedName::unqualified("orders")));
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
fn test_parse_add_pk_without_using_index() {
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

#[test]
fn test_parse_rename_table() {
    let sql = "ALTER TABLE orders RENAME TO orders_v2;";
    let nodes = parse_sql(sql);
    assert_eq!(nodes.len(), 1);
    match &nodes[0].node {
        IrNode::RenameTable { name, new_name } => {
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

fn row_changes(sql: &str) -> Vec<String> {
    parse_sql(sql)
        .into_iter()
        .map(|located| match located.node {
            IrNode::InsertInto(ii) => format!("insert {} {:?}", ii.table_name.name, ii.source),
            IrNode::UpdateTable(ut) if ut.in_merge => {
                format!("merge-update {}", ut.table_name.name)
            }
            IrNode::UpdateTable(ut) => format!("update {}", ut.table_name.name),
            IrNode::DeleteFrom(df) if df.in_merge => format!("merge-delete {}", df.table_name.name),
            IrNode::DeleteFrom(df) => format!("delete {}", df.table_name.name),
            IrNode::Ignored { .. } => "ignored".to_string(),
            other => panic!("unexpected node: {other:?}"),
        })
        .collect()
}

#[rstest]
#[case::merge_with_every_action(
    "MERGE INTO orders o USING staged s ON o.id = s.id
       WHEN MATCHED AND s.gone THEN DELETE
       WHEN MATCHED THEN UPDATE SET status = s.status
       WHEN NOT MATCHED THEN INSERT (id) VALUES (s.id);",
    &["merge-delete orders", "merge-update orders", "insert orders Merge"]
)]
#[case::merge_repeating_an_action(
    "MERGE INTO orders o USING staged s ON o.id = s.id
       WHEN MATCHED AND s.a THEN UPDATE SET status = 'a'
       WHEN MATCHED THEN UPDATE SET status = 'b';",
    &["merge-update orders"]
)]
#[case::merge_that_does_nothing(
    "MERGE INTO orders o USING staged s ON o.id = s.id WHEN MATCHED THEN DO NOTHING;",
    &["ignored"]
)]
#[case::copy_from_file("COPY orders (id) FROM '/data/orders.csv';", &["insert orders CopyFrom"])]
#[case::copy_from_stdin("COPY orders FROM STDIN;", &["insert orders CopyFrom"])]
#[case::copy_to("COPY orders TO '/data/orders.csv';", &["ignored"])]
#[case::copy_query_to("COPY (SELECT 1) TO STDOUT;", &["ignored"])]
#[case::delete_in_with_of_insert(
    "WITH gone AS (DELETE FROM orders RETURNING id) INSERT INTO archive SELECT id FROM gone;",
    &["delete orders", "insert archive Insert"]
)]
#[case::delete_in_with_written_on_the_select_of_insert(
    "INSERT INTO archive WITH gone AS (DELETE FROM orders RETURNING id) SELECT id FROM gone;",
    &["delete orders", "insert archive Insert"]
)]
#[case::update_in_with_of_select(
    "WITH changed AS (UPDATE orders SET status = 'y' RETURNING id) SELECT count(*) FROM changed;",
    &["update orders"]
)]
#[case::insert_in_with_of_update(
    "WITH logged AS (INSERT INTO audit (note) VALUES ('x') RETURNING id)
     UPDATE orders SET audit_id = logged.id FROM logged;",
    &["insert audit Insert", "update orders"]
)]
#[case::two_data_modifying_ctes_of_delete(
    "WITH a AS (UPDATE orders SET status = 'y' RETURNING id),
          b AS (INSERT INTO audit (note) VALUES ('x'))
     DELETE FROM staged USING a WHERE staged.id = a.id;",
    &["update orders", "insert audit Insert", "delete staged"]
)]
#[case::select_only_with("WITH recent AS (SELECT 1) SELECT * FROM recent;", &["ignored"])]
#[case::plain_select("SELECT 1;", &["ignored"])]
fn row_changing_statements_give_one_node_per_changed_table_and_action(
    #[case] sql: &str,
    #[case] expected: &[&str],
) {
    assert_eq!(row_changes(sql), expected);
}

#[test]
fn row_change_nodes_of_one_statement_share_its_span() {
    let nodes = parse_sql(
        "SELECT 1;
         WITH gone AS (DELETE FROM orders RETURNING id)
         INSERT INTO archive SELECT id FROM gone;",
    );
    assert_eq!(nodes.len(), 3);
    assert_eq!(nodes[1].span, nodes[2].span);
    assert_eq!(nodes[1].span.start_line, 2);
}

#[rstest]
#[case::serial2("serial2", "int2")]
#[case::serial4("serial4", "int4")]
#[case::serial8("serial8", "int8")]
fn serial_aliases_are_serial_columns_of_their_integer_type(
    #[case] written: &str,
    #[case] type_name: &str,
) {
    let nodes = parse_sql(&format!("CREATE TABLE t (id {written});"));
    let IrNode::CreateTable(ct) = &nodes[0].node else {
        panic!("expected CreateTable, got {:?}", nodes[0].node);
    };
    assert_eq!(ct.columns[0].type_name.name, type_name);
    assert!(ct.columns[0].is_serial);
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
                Some(DefaultExpr::Other(_))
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
fn test_extract_table_hint_no_match() {
    let hint = extract_table_hint_from_raw("SELECT 1;");
    assert!(hint.is_none());
}

#[test]
fn test_extract_table_hint_empty() {
    let hint = extract_table_hint_from_raw("");
    assert!(hint.is_none());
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
                AlterTableAction::DetachPartition { child, concurrent } => {
                    assert_eq!(child.name, "measurements_2024");
                    assert!(!concurrent);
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
                AlterTableAction::DetachPartition { child, concurrent } => {
                    assert_eq!(child.name, "measurements_2024");
                    assert!(concurrent);
                }
                other => panic!("Expected DetachPartition, got {:?}", other),
            }
        }
        other => panic!("Expected AlterTable, got {:?}", other),
    }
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

#[rstest]
#[case::json_value("((JSON_VALUE(doc, '$.region')))", "JSON_VALUE(doc , '$.region')")]
#[case::is_document("((x IS DOCUMENT))", "x IS DOCUMENT")]
fn test_partition_by_expression_with_no_searched_column_keeps_its_text(
    #[case] key: &str,
    #[case] expected: &str,
) {
    let sql = format!("CREATE TABLE data (doc jsonb, x xml) PARTITION BY LIST {key};");
    match &parse_sql(&sql)[0].node {
        IrNode::CreateTable(ct) => {
            let pb = ct
                .partition_by
                .as_ref()
                .expect("partition_by should be set");
            assert_eq!(pb.columns, [expected]);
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
                        matches!(default_expr, DefaultExpr::Other(s) if s.contains("timestamptz")),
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
