//! pg_query spike - run with `cargo test --test pg_query_spike -- --nocapture`
//!
//! This test documents pg_query AST behavior for the Phase 1 agents.

// pg_query spike tests

/// Extract the canonical type name(s) from a CREATE TABLE statement
fn extract_type_info(sql: &str) -> String {
    let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    let stmts = &result.protobuf.stmts;
    let stmt = stmts[0].stmt.as_ref().unwrap().node.as_ref().unwrap();

    if let pg_query::NodeEnum::CreateStmt(create) = stmt {
        let col_node = create.table_elts[0].node.as_ref().unwrap();
        if let pg_query::NodeEnum::ColumnDef(col) = col_node {
            let tn = col.type_name.as_ref().unwrap();
            let names: Vec<String> = tn
                .names
                .iter()
                .filter_map(|n| n.node.as_ref())
                .map(|n| match n {
                    pg_query::NodeEnum::String(s) => s.sval.clone(),
                    _ => "??".to_string(),
                })
                .collect();
            let typmods: Vec<String> = tn
                .typmods
                .iter()
                .filter_map(|n| n.node.as_ref())
                .map(|n| format!("{:?}", n))
                .collect();
            let constraints: Vec<String> = col
                .constraints
                .iter()
                .filter_map(|n| n.node.as_ref())
                .map(|n| format!("{:?}", n))
                .collect();
            let default = col
                .raw_default
                .as_ref()
                .map(|d| format!("{:?}", d.node.as_ref().unwrap()));

            format!(
                "names={}, typmods=[{}], typemod={}, is_not_null={}, constraints=[{}], raw_default={:?}",
                names.join("."),
                typmods.join(", "),
                tn.typemod,
                col.is_not_null,
                constraints.join(", "),
                default,
            )
        } else {
            "not a column".to_string()
        }
    } else {
        "not a create stmt".to_string()
    }
}

#[test]
fn spike_type_canonical_names() {
    let cases = [
        ("int", "CREATE TABLE t (col int);"),
        ("integer", "CREATE TABLE t (col integer);"),
        ("int4", "CREATE TABLE t (col int4);"),
        ("int8", "CREATE TABLE t (col int8);"),
        ("bigint", "CREATE TABLE t (col bigint);"),
        ("smallint", "CREATE TABLE t (col smallint);"),
        ("int2", "CREATE TABLE t (col int2);"),
        ("bool", "CREATE TABLE t (col bool);"),
        ("boolean", "CREATE TABLE t (col boolean);"),
        ("varchar", "CREATE TABLE t (col varchar);"),
        ("varchar(100)", "CREATE TABLE t (col varchar(100));"),
        (
            "character varying",
            "CREATE TABLE t (col character varying);",
        ),
        (
            "character varying(100)",
            "CREATE TABLE t (col character varying(100));",
        ),
        ("text", "CREATE TABLE t (col text);"),
        ("char", "CREATE TABLE t (col char);"),
        ("char(5)", "CREATE TABLE t (col char(5));"),
        ("character", "CREATE TABLE t (col character);"),
        ("serial", "CREATE TABLE t (col serial);"),
        ("bigserial", "CREATE TABLE t (col bigserial);"),
        ("numeric", "CREATE TABLE t (col numeric);"),
        ("numeric(10,2)", "CREATE TABLE t (col numeric(10,2));"),
        ("decimal", "CREATE TABLE t (col decimal);"),
        ("float", "CREATE TABLE t (col float);"),
        ("real", "CREATE TABLE t (col real);"),
        ("double precision", "CREATE TABLE t (col double precision);"),
        ("timestamp", "CREATE TABLE t (col timestamp);"),
        ("timestamptz", "CREATE TABLE t (col timestamptz);"),
        (
            "timestamp with time zone",
            "CREATE TABLE t (col timestamp with time zone);",
        ),
        ("uuid", "CREATE TABLE t (col uuid);"),
        ("jsonb", "CREATE TABLE t (col jsonb);"),
        ("json", "CREATE TABLE t (col json);"),
    ];

    println!("\n{:<30} | CANONICAL FORM", "INPUT TYPE");
    println!("{:-<30}-+-{:-<80}", "", "");

    for (label, sql) in cases {
        let info = extract_type_info(sql);
        println!("{:<30} | {}", label, info);
    }
}

#[test]
fn spike_serial_expansion() {
    println!("\n=== serial ===");
    println!("{}", extract_type_info("CREATE TABLE t (id serial);"));
    println!("\n=== bigserial ===");
    println!("{}", extract_type_info("CREATE TABLE t (id bigserial);"));
    println!("\n=== serial PRIMARY KEY ===");
    println!(
        "{}",
        extract_type_info("CREATE TABLE t (id serial PRIMARY KEY);")
    );
}

#[test]
fn spike_serial_alias_spellings() {
    let column_types = [
        "smallserial",
        "serial",
        "bigserial",
        "serial2",
        "serial4",
        "serial8",
        "SERIAL4",
        "Serial8",
        "\"serial4\"",
        "\"SERIAL4\"",
        "pg_catalog.serial4",
        "pg_catalog.serial",
        "public.serial4",
        "serial4[]",
        "serial4 NOT NULL",
        "serial4 NULL",
    ];

    for column_type in column_types {
        println!(
            "{:<22} | {}",
            column_type,
            extract_type_info(&format!("CREATE TABLE t (id {column_type});"))
        );
    }
}

fn array_bounds_of_first_column(sql: &str) -> Vec<i32> {
    let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .and_then(|stmt| stmt.node.as_ref())
        .expect("statement");
    let pg_query::NodeEnum::CreateStmt(create) = stmt else {
        panic!("not a CREATE TABLE: {stmt:?}");
    };
    let Some(pg_query::NodeEnum::ColumnDef(column)) = create.table_elts[0].node.as_ref() else {
        panic!("not a column");
    };
    column
        .type_name
        .as_ref()
        .expect("type name")
        .array_bounds
        .iter()
        .map(|bound| match bound.node.as_ref() {
            Some(pg_query::NodeEnum::Integer(size)) => size.ival,
            other => panic!("unexpected bound: {other:?}"),
        })
        .collect()
}

#[test]
fn spike_array_type_bounds() {
    let bounds = |column_type: &str| {
        array_bounds_of_first_column(&format!("CREATE TABLE t (col {column_type});"))
    };

    assert_eq!(bounds("text"), [] as [i32; 0]);
    assert_eq!(bounds("varchar(20)"), [] as [i32; 0]);
    assert_eq!(bounds("text[]"), [-1]);
    assert_eq!(bounds("text[][]"), [-1, -1]);
    assert_eq!(bounds("text[3]"), [3]);
    assert_eq!(bounds("text ARRAY"), [-1]);
    assert_eq!(bounds("text ARRAY[3]"), [3]);
    assert_eq!(bounds("varchar(20)[]"), [-1]);
    assert_eq!(bounds("serial4[]"), [-1]);
    assert_eq!(bounds("pg_catalog.int4[]"), [-1]);
}

fn type_of_first_column(sql: &str) -> pg_query::protobuf::TypeName {
    let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .and_then(|stmt| stmt.node.as_ref())
        .expect("statement");
    let pg_query::NodeEnum::CreateStmt(create) = stmt else {
        panic!("not a CREATE TABLE: {stmt:?}");
    };
    let Some(pg_query::NodeEnum::ColumnDef(column)) = create.table_elts[0].node.as_ref() else {
        panic!("not a column");
    };
    column.type_name.clone().expect("type name")
}

fn string_values(nodes: &[pg_query::protobuf::Node]) -> Vec<String> {
    nodes
        .iter()
        .map(|node| match node.node.as_ref() {
            Some(pg_query::NodeEnum::String(s)) => s.sval.clone(),
            other => panic!("not a string: {other:?}"),
        })
        .collect()
}

#[test]
fn spike_written_type_names_and_modifiers() {
    let names = |column_type: &str| {
        string_values(&type_of_first_column(&format!("CREATE TABLE t (col {column_type});")).names)
    };

    for grammar_qualified in ["int", "integer", "pg_catalog.int4"] {
        assert_eq!(names(grammar_qualified), ["pg_catalog", "int4"]);
    }
    assert_eq!(names("int4"), ["int4"]);
    assert_eq!(names("boolean"), ["pg_catalog", "bool"]);
    assert_eq!(names("bool"), ["bool"]);
    assert_eq!(names("float(53)"), ["pg_catalog", "float8"]);
    assert_eq!(names("float(24)"), ["pg_catalog", "float4"]);
    assert_eq!(
        names("timestamp with time zone"),
        ["pg_catalog", "timestamptz"]
    );
    assert_eq!(names("timestamptz"), ["timestamptz"]);
    assert_eq!(names("text"), ["text"]);
    assert_eq!(names("\"text\""), ["text"]);
    assert_eq!(names("\"Text\""), ["Text"]);
    assert_eq!(names("TEXT"), ["text"]);
    assert_eq!(names("s2.label[]"), ["s2", "label"]);
    for always_numeric in ["numeric", "decimal", "dec", "numeric(10,2)", "decimal(10)"] {
        assert_eq!(names(always_numeric), ["pg_catalog", "numeric"]);
    }
    assert_eq!(names("\"decimal\""), ["decimal"]);

    pg_query::parse(
        "CREATE TABLE t (col orders.code%TYPE);",
        pg_query::ParserOptions::DEFAULT,
    )
    .expect_err("%TYPE is not accepted for a column");

    let modifiers = |column_type: &str| {
        type_of_first_column(&format!("CREATE TABLE t (col {column_type});"))
            .typmods
            .iter()
            .map(|modifier| match modifier.node.as_ref() {
                Some(pg_query::NodeEnum::AConst(constant)) => match &constant.val {
                    Some(pg_query::protobuf::a_const::Val::Ival(integer)) => {
                        format!("integer {}", integer.ival)
                    }
                    Some(pg_query::protobuf::a_const::Val::Sval(string)) => {
                        format!("string {}", string.sval)
                    }
                    other => panic!("unexpected constant: {other:?}"),
                },
                Some(pg_query::NodeEnum::ColumnRef(name)) => {
                    format!("name {}", string_values(&name.fields).join("."))
                }
                Some(pg_query::NodeEnum::AExpr(_)) => "expression".to_string(),
                other => panic!("unexpected modifier: {other:?}"),
            })
            .collect::<Vec<_>>()
    };

    assert_eq!(modifiers("float(53)"), [] as [&str; 0]);
    assert_eq!(modifiers("varchar(20)[]"), ["integer 20"]);
    assert_eq!(
        modifiers("geometry(Point,4326)[]"),
        ["name point", "integer 4326"]
    );
    assert_eq!(modifiers("geometry(\"Point\")"), ["name Point"]);
    assert_eq!(modifiers("measure('m')"), ["string m"]);
    assert_eq!(modifiers("measure(-1)"), ["integer -1"]);
    assert_eq!(modifiers("measure(1 + 1)"), ["expression"]);
    assert_eq!(modifiers("interval day to second"), ["integer 7176"]);
    assert_eq!(
        modifiers("interval day to second(0)"),
        ["integer 7176", "integer 0"]
    );
}

/// Extract constraint info from CREATE TABLE to compare inline vs table-level
fn extract_create_info(sql: &str) -> String {
    let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    let stmts = &result.protobuf.stmts;
    let stmt = stmts[0].stmt.as_ref().unwrap().node.as_ref().unwrap();

    if let pg_query::NodeEnum::CreateStmt(create) = stmt {
        let mut lines = vec![];

        for elt in &create.table_elts {
            let node = elt.node.as_ref().unwrap();
            match node {
                pg_query::NodeEnum::ColumnDef(col) => {
                    let constraint_types: Vec<String> = col
                        .constraints
                        .iter()
                        .filter_map(|c| c.node.as_ref())
                        .map(|c| match c {
                            pg_query::NodeEnum::Constraint(con) => {
                                format!("contype={:?}", con.contype())
                            }
                            _ => "??".to_string(),
                        })
                        .collect();
                    lines.push(format!(
                        "  Column '{}': constraints=[{}]",
                        col.colname,
                        constraint_types.join(", ")
                    ));
                }
                pg_query::NodeEnum::Constraint(con) => {
                    let keys: Vec<String> = con
                        .keys
                        .iter()
                        .filter_map(|k| k.node.as_ref())
                        .map(|k| match k {
                            pg_query::NodeEnum::String(s) => s.sval.clone(),
                            _ => "??".to_string(),
                        })
                        .collect();
                    let fk_info = if let Some(pk_table) = con.pktable.as_ref() {
                        let fk_cols: Vec<String> = con
                            .fk_attrs
                            .iter()
                            .filter_map(|k| k.node.as_ref())
                            .map(|k| match k {
                                pg_query::NodeEnum::String(s) => s.sval.clone(),
                                _ => "??".to_string(),
                            })
                            .collect();
                        let pk_cols: Vec<String> = con
                            .pk_attrs
                            .iter()
                            .filter_map(|k| k.node.as_ref())
                            .map(|k| match k {
                                pg_query::NodeEnum::String(s) => s.sval.clone(),
                                _ => "??".to_string(),
                            })
                            .collect();
                        format!(
                            ", fk_attrs=[{}], pk_table={}, pk_attrs=[{}]",
                            fk_cols.join(","),
                            pk_table.relname,
                            pk_cols.join(","),
                        )
                    } else {
                        String::new()
                    };
                    lines.push(format!(
                        "  TableConstraint: contype={:?}, keys=[{}]{}",
                        con.contype(),
                        keys.join(","),
                        fk_info,
                    ));
                }
                _ => lines.push(format!("  Other: {:?}", node)),
            }
        }
        lines.join("\n")
    } else {
        "not a create stmt".to_string()
    }
}

#[test]
fn spike_inline_vs_table_level_constraints() {
    let cases = [
        ("Inline PK", "CREATE TABLE foo (id int PRIMARY KEY);"),
        (
            "Table-level PK",
            "CREATE TABLE foo (id int, PRIMARY KEY (id));",
        ),
        (
            "Inline FK (REFERENCES)",
            "CREATE TABLE orders (customer_id int REFERENCES customers(id));",
        ),
        (
            "Table-level FK",
            "CREATE TABLE orders (customer_id int, FOREIGN KEY (customer_id) REFERENCES customers(id));",
        ),
        ("Inline UNIQUE", "CREATE TABLE users (email text UNIQUE);"),
        (
            "Table-level UNIQUE",
            "CREATE TABLE users (email text, UNIQUE (email));",
        ),
        ("Inline NOT NULL", "CREATE TABLE t (col text NOT NULL);"),
        ("Inline CHECK", "CREATE TABLE t (col int CHECK (col > 0));"),
        (
            "Table-level CHECK",
            "CREATE TABLE t (col int, CHECK (col > 0));",
        ),
    ];

    for (label, sql) in cases {
        println!("\n=== {} ===", label);
        println!("{}", extract_create_info(sql));
    }
}

#[test]
fn spike_defaults_ast() {
    let cases = [
        ("Literal 0", "CREATE TABLE t (col int DEFAULT 0);"),
        (
            "Literal string",
            "CREATE TABLE t (col text DEFAULT 'active');",
        ),
        ("now()", "CREATE TABLE t (col timestamp DEFAULT now());"),
        (
            "gen_random_uuid()",
            "CREATE TABLE t (col uuid DEFAULT gen_random_uuid());",
        ),
        (
            "nextval",
            "CREATE TABLE t (col int DEFAULT nextval('t_col_seq'::regclass));",
        ),
        ("TRUE", "CREATE TABLE t (col bool DEFAULT TRUE);"),
    ];

    for (label, sql) in cases {
        println!("\n=== {} ===", label);
        println!("{}", extract_type_info(sql));
    }
}

#[test]
fn spike_alter_table_ast() {
    let sqls = [
        "ALTER TABLE orders ADD COLUMN status text NOT NULL DEFAULT 'pending';",
        "ALTER TABLE orders DROP COLUMN old_field;",
        "ALTER TABLE orders ADD CONSTRAINT fk_customer FOREIGN KEY (customer_id) REFERENCES customers(id);",
        "ALTER TABLE orders ALTER COLUMN status TYPE varchar(100);",
        "ALTER TABLE orders ALTER COLUMN price SET NOT NULL;",
    ];

    for sql in sqls {
        let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
        let stmt = result.protobuf.stmts[0]
            .stmt
            .as_ref()
            .unwrap()
            .node
            .as_ref()
            .unwrap();
        println!("\n=== {} ===", sql);
        if let pg_query::NodeEnum::AlterTableStmt(alter) = stmt {
            println!("table: {}", alter.relation.as_ref().unwrap().relname);
            for cmd_node in &alter.cmds {
                if let Some(pg_query::NodeEnum::AlterTableCmd(cmd)) = cmd_node.node.as_ref() {
                    println!(
                        "  subtype={:?}, name='{}', behavior={:?}",
                        cmd.subtype(),
                        cmd.name,
                        cmd.behavior()
                    );
                    if let Some(ref def) = cmd.def {
                        println!("  def={:?}", def.node.as_ref().unwrap());
                    }
                    if let Some(ref new_owner) = cmd.newowner {
                        println!("  newowner={:?}", new_owner);
                    }
                }
            }
        }
    }
}

#[test]
fn spike_create_drop_index_ast() {
    let sqls = [
        "CREATE INDEX idx_status ON orders (status);",
        "CREATE INDEX CONCURRENTLY idx_status ON orders (status);",
        "CREATE UNIQUE INDEX idx_email ON users (email);",
        "CREATE INDEX idx_composite ON orders (customer_id, status);",
        "DROP INDEX idx_status;",
        "DROP INDEX CONCURRENTLY idx_status;",
        "DROP INDEX IF EXISTS idx_status;",
        "DROP INDEX CONCURRENTLY IF EXISTS idx_status;",
        "DROP TABLE orders;",
        "DROP TABLE IF EXISTS orders;",
    ];

    for sql in sqls {
        let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
        let stmt = result.protobuf.stmts[0]
            .stmt
            .as_ref()
            .unwrap()
            .node
            .as_ref()
            .unwrap();
        println!("\n=== {} ===", sql);
        match stmt {
            pg_query::NodeEnum::IndexStmt(idx) => {
                println!(
                    "  name={}, table={}, unique={}, concurrent={}",
                    idx.idxname,
                    idx.relation.as_ref().unwrap().relname,
                    idx.unique,
                    idx.concurrent,
                );
                for param in &idx.index_params {
                    if let Some(pg_query::NodeEnum::IndexElem(elem)) = param.node.as_ref() {
                        println!("  column: name={}", elem.name);
                    }
                }
            }
            pg_query::NodeEnum::DropStmt(drop) => {
                println!(
                    "  concurrent={}, missing_ok={}",
                    drop.concurrent, drop.missing_ok
                );
                for obj in &drop.objects {
                    println!("  object: {:?}", obj.node.as_ref().unwrap());
                }
            }
            _ => println!("  unexpected: {:?}", stmt),
        }
    }
}

#[test]
fn spike_do_block() {
    let sql = "DO $$ BEGIN RAISE NOTICE 'hello'; END $$;";
    let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .unwrap()
        .node
        .as_ref()
        .unwrap();
    println!("\n=== DO block ===");
    println!("{:#?}", stmt);
}

#[test]
fn spike_multi_statement_offsets() {
    let sql = "CREATE TABLE foo (id int);\nCREATE INDEX idx ON foo (id);\nALTER TABLE foo ADD COLUMN name text;";
    let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");

    println!("\n=== Multi-statement offsets ===");
    for (i, stmt) in result.protobuf.stmts.iter().enumerate() {
        println!(
            "  stmt[{}]: location={}, len={}",
            i, stmt.stmt_location, stmt.stmt_len
        );
    }
}

#[test]
fn spike_ignored_statements() {
    let sqls = [
        "GRANT SELECT ON orders TO readonly;",
        "COMMENT ON TABLE orders IS 'Order table';",
        "CREATE VIEW order_view AS SELECT * FROM orders;",
        "CREATE FUNCTION my_func() RETURNS void AS $$ BEGIN END; $$ LANGUAGE plpgsql;",
    ];

    for sql in sqls {
        let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT);
        println!("\n=== {} ===", sql);
        match result {
            Ok(parsed) => {
                let stmt = parsed.protobuf.stmts[0]
                    .stmt
                    .as_ref()
                    .unwrap()
                    .node
                    .as_ref()
                    .unwrap();
                // Just print the variant name
                println!("  Parsed as: {:?}", std::mem::discriminant(stmt));
                println!("  Full: {:#?}", stmt);
            }
            Err(e) => println!("  Parse error: {}", e),
        }
    }
}

#[test]
fn spike_index_rangevar_inh() {
    // Verifies RangeVar.inh behavior for CREATE INDEX with/without ONLY.
    // Normal: inh = true (recurse into partitions).
    // ONLY:   inh = false (parent-only, no recursion).
    // pg_query explicitly sets inh=true for the normal case, so the protobuf
    // bool default of false does not cause ambiguity.
    let sqls = [
        ("CREATE INDEX idx ON foo (col)", true),
        ("CREATE INDEX idx ON ONLY foo (col)", false),
    ];
    for (sql, expected_inh) in sqls {
        let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
        let stmt = result.protobuf.stmts[0]
            .stmt
            .as_ref()
            .unwrap()
            .node
            .as_ref()
            .unwrap();
        if let pg_query::NodeEnum::IndexStmt(idx) = stmt {
            let rel = idx.relation.as_ref().unwrap();
            assert_eq!(rel.inh, expected_inh, "inh mismatch for: {}", sql);
        } else {
            panic!("expected IndexStmt for: {}", sql);
        }
    }
}

#[test]
fn spike_truncate_stmt() {
    let sqls = [
        "TRUNCATE TABLE audit_trail;",
        "TRUNCATE TABLE audit_trail CASCADE;",
        "TRUNCATE TABLE t1, t2, t3 CASCADE;",
    ];

    for sql in sqls {
        let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
        let stmt = result.protobuf.stmts[0]
            .stmt
            .as_ref()
            .unwrap()
            .node
            .as_ref()
            .unwrap();
        println!("\n=== {} ===", sql);
        println!("{:#?}", stmt);
    }
}

#[test]
fn spike_alter_index_attach_partition() {
    // Investigates how pg_query represents ALTER INDEX ... ATTACH PARTITION.
    // This is needed for partition-aware index tracking: when a child index is
    // attached to a parent ON ONLY index, we flip parent.only = false.
    let sqls = [
        // Basic ATTACH PARTITION
        "ALTER INDEX idx_parent ATTACH PARTITION idx_child;",
        // Schema-qualified
        "ALTER INDEX myschema.idx_parent ATTACH PARTITION myschema.idx_child;",
        // For comparison: ALTER TABLE ... ATTACH PARTITION (table-level)
        "ALTER TABLE parent_table ATTACH PARTITION child_table FOR VALUES FROM (1) TO (100);",
        // ALTER INDEX with other operations (SET/RESET)
        "ALTER INDEX idx_foo SET (fillfactor = 70);",
        // ALTER INDEX RENAME
        "ALTER INDEX idx_old RENAME TO idx_new;",
        // ALTER INDEX RENAME, schema-qualified source
        "ALTER INDEX myschema.idx_old RENAME TO idx_new;",
        // ALTER INDEX SET TABLESPACE
        "ALTER INDEX idx_foo SET TABLESPACE fast_ssd;",
        // ALTER INDEX ALL IN TABLESPACE
        "ALTER INDEX ALL IN TABLESPACE old_space SET TABLESPACE new_space;",
    ];

    for sql in sqls {
        let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT);
        println!("\n=== {} ===", sql);
        match result {
            Ok(parsed) => {
                let stmt = parsed.protobuf.stmts[0]
                    .stmt
                    .as_ref()
                    .unwrap()
                    .node
                    .as_ref()
                    .unwrap();
                // Print the discriminant to see which NodeEnum variant it is
                println!("  Variant: {:?}", std::mem::discriminant(stmt));
                println!("  Full AST:");
                println!("{:#?}", stmt);
            }
            Err(e) => println!("  Parse error: {}", e),
        }
    }
}

#[test]
fn spike_drop_schema_ast() {
    let sql = "DROP SCHEMA myschema CASCADE";
    let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .unwrap()
        .node
        .as_ref()
        .unwrap();

    // Verify it's a DropStmt with ObjectSchema type
    if let pg_query::NodeEnum::DropStmt(drop) = stmt {
        assert_eq!(
            drop.remove_type(),
            pg_query::protobuf::ObjectType::ObjectSchema,
            "Expected ObjectSchema"
        );
        assert!(!drop.missing_ok, "Should not have IF EXISTS");
        assert_eq!(
            drop.behavior(),
            pg_query::protobuf::DropBehavior::DropCascade,
            "Expected CASCADE"
        );

        // Schema names are String nodes directly in objects[] (NOT wrapped in List)
        assert!(!drop.objects.is_empty(), "Should have at least one object");
        let first_obj = drop.objects[0].node.as_ref().unwrap();
        if let pg_query::NodeEnum::String(s) = first_obj {
            assert_eq!(s.sval, "myschema");
        } else {
            panic!("Expected String node for schema name, got: {:?}", first_obj);
        }
    } else {
        panic!("Expected DropStmt, got: {:?}", stmt);
    }
}

#[test]
fn spike_drop_schema_if_exists_no_cascade() {
    let sql = "DROP SCHEMA IF EXISTS myschema";
    let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .unwrap()
        .node
        .as_ref()
        .unwrap();

    if let pg_query::NodeEnum::DropStmt(drop) = stmt {
        assert_eq!(
            drop.remove_type(),
            pg_query::protobuf::ObjectType::ObjectSchema
        );
        assert!(drop.missing_ok, "Should have IF EXISTS");
        assert_eq!(
            drop.behavior(),
            pg_query::protobuf::DropBehavior::DropRestrict,
            "Expected RESTRICT (no CASCADE)"
        );

        let first_obj = drop.objects[0].node.as_ref().unwrap();
        if let pg_query::NodeEnum::String(s) = first_obj {
            assert_eq!(s.sval, "myschema");
        } else {
            panic!("Expected String node");
        }
    } else {
        panic!("Expected DropStmt");
    }
}

#[test]
fn spike_drop_schema_multiple_schemas() {
    let sql = "DROP SCHEMA foo, bar CASCADE";
    let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");

    // Multiple schemas in one DROP produce a single DropStmt with multiple objects
    assert_eq!(
        result.protobuf.stmts.len(),
        1,
        "Should be a single statement"
    );

    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .unwrap()
        .node
        .as_ref()
        .unwrap();

    if let pg_query::NodeEnum::DropStmt(drop) = stmt {
        assert_eq!(
            drop.remove_type(),
            pg_query::protobuf::ObjectType::ObjectSchema
        );
        assert_eq!(drop.objects.len(), 2, "Should have two schema objects");

        // Both are bare String nodes
        let names: Vec<&str> = drop
            .objects
            .iter()
            .filter_map(|obj| match obj.node.as_ref() {
                Some(pg_query::NodeEnum::String(s)) => Some(s.sval.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(names, vec!["foo", "bar"]);
    } else {
        panic!("Expected DropStmt, got: {:?}", stmt);
    }
}

#[test]
fn spike_alter_column_set_drop_default() {
    let sqls = [
        "ALTER TABLE t ALTER COLUMN col SET DEFAULT 42;",
        "ALTER TABLE t ALTER COLUMN col SET DEFAULT now();",
        "ALTER TABLE t ALTER COLUMN col DROP DEFAULT;",
    ];
    for sql in sqls {
        let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
        let stmt = result.protobuf.stmts[0]
            .stmt
            .as_ref()
            .unwrap()
            .node
            .as_ref()
            .unwrap();
        println!("\n=== {} ===", sql);
        if let pg_query::NodeEnum::AlterTableStmt(alter) = stmt {
            for cmd_node in &alter.cmds {
                if let Some(pg_query::NodeEnum::AlterTableCmd(cmd)) = cmd_node.node.as_ref() {
                    println!(
                        "  subtype={:?}, name='{}', def={:?}",
                        cmd.subtype(),
                        cmd.name,
                        cmd.def.as_ref().map(|d| d.node.as_ref())
                    );
                }
            }
        }
    }
}

#[test]
fn spike_index_access_method() {
    let sqls = [
        "CREATE INDEX idx ON t (col);",
        "CREATE INDEX idx ON t USING btree (col);",
        "CREATE INDEX idx ON t USING gin (col);",
        "CREATE INDEX idx ON t USING gist (col);",
        "CREATE INDEX idx ON t USING hash (col);",
        "CREATE INDEX idx ON t USING brin (col);",
    ];
    for sql in sqls {
        let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
        let stmt = result.protobuf.stmts[0]
            .stmt
            .as_ref()
            .unwrap()
            .node
            .as_ref()
            .unwrap();
        if let pg_query::NodeEnum::IndexStmt(idx) = stmt {
            println!("{}: access_method={:?}", sql, idx.access_method);
        }
    }
}

#[test]
fn spike_vacuum_full() {
    let result = pg_query::parse("VACUUM FULL orders;", pg_query::ParserOptions::DEFAULT)
        .expect("should parse");
    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .unwrap()
        .node
        .as_ref()
        .unwrap();

    if let pg_query::NodeEnum::VacuumStmt(vacuum) = stmt {
        // FULL is indicated by a DefElem with defname "full" in options
        assert!(vacuum.is_vacuumcmd, "is_vacuumcmd is true even for FULL");
        assert_eq!(vacuum.options.len(), 1);
        let opt = match vacuum.options[0].node.as_ref().unwrap() {
            pg_query::NodeEnum::DefElem(d) => d,
            other => panic!("Expected DefElem, got: {other:?}"),
        };
        assert_eq!(opt.defname, "full");

        // Relation is wrapped in VacuumRelation
        assert_eq!(vacuum.rels.len(), 1);
        let rel = match vacuum.rels[0].node.as_ref().unwrap() {
            pg_query::NodeEnum::VacuumRelation(vr) => vr.relation.as_ref().unwrap(),
            other => panic!("Expected VacuumRelation, got: {other:?}"),
        };
        assert_eq!(rel.relname, "orders");
        assert_eq!(rel.schemaname, "");
    } else {
        panic!("Expected VacuumStmt, got: {stmt:?}");
    }
}

#[test]
fn spike_vacuum_plain() {
    let result =
        pg_query::parse("VACUUM orders;", pg_query::ParserOptions::DEFAULT).expect("should parse");
    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .unwrap()
        .node
        .as_ref()
        .unwrap();

    if let pg_query::NodeEnum::VacuumStmt(vacuum) = stmt {
        // Plain VACUUM has no options
        assert!(vacuum.is_vacuumcmd);
        assert!(vacuum.options.is_empty(), "Plain VACUUM has no options");
        assert_eq!(vacuum.rels.len(), 1);
    } else {
        panic!("Expected VacuumStmt, got: {stmt:?}");
    }
}

#[test]
fn spike_vacuum_full_analyze() {
    let result = pg_query::parse(
        "VACUUM (FULL, ANALYZE) orders;",
        pg_query::ParserOptions::DEFAULT,
    )
    .expect("should parse");
    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .unwrap()
        .node
        .as_ref()
        .unwrap();

    if let pg_query::NodeEnum::VacuumStmt(vacuum) = stmt {
        // Parenthesized form with FULL and ANALYZE
        assert_eq!(vacuum.options.len(), 2);
        let option_names: Vec<&str> = vacuum
            .options
            .iter()
            .filter_map(|n| match n.node.as_ref() {
                Some(pg_query::NodeEnum::DefElem(d)) => Some(d.defname.as_str()),
                _ => None,
            })
            .collect();
        assert!(option_names.contains(&"full"));
        assert!(option_names.contains(&"analyze"));
    } else {
        panic!("Expected VacuumStmt, got: {stmt:?}");
    }
}

/// Documents how pg_query represents SQL keyword defaults (CURRENT_TIMESTAMP,
/// CURRENT_DATE, etc.) versus function call defaults (now(), random()).
///
/// Key finding: SQL-standard datetime keywords like CURRENT_TIMESTAMP are NOT
/// placed in `raw_default` at all. Instead, pg_query puts them inside a
/// `Constraint` node with `contype = Default`. The constraint's `raw_expr`
/// contains an `SQLValueFunction` node. Only actual function call syntax
/// (e.g. `now()`) produces a `FuncCall` node in `raw_default`.
///
/// This means our `convert_default_expr` never sees SQL keywords — they arrive
/// via the constraint path, not the raw_default path. The practical effect is
/// that `CURRENT_TIMESTAMP`, `CURRENT_DATE`, etc. become `DefaultExpr::Other`
/// and never reach `classify_volatility()`.
#[test]
fn spike_sql_value_function_vs_func_call() {
    // SQL keywords: pg_query puts DEFAULT in a Constraint node, not raw_default.
    // The default value is in Constraint.raw_expr as SQLValueFunction.
    let keyword_sql = "CREATE TABLE t (col timestamptz DEFAULT CURRENT_TIMESTAMP);";
    let result =
        pg_query::parse(keyword_sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .unwrap()
        .node
        .as_ref()
        .unwrap();
    let pg_query::NodeEnum::CreateStmt(create) = stmt else {
        panic!("expected CreateStmt");
    };
    let col_node = create.table_elts[0].node.as_ref().unwrap();
    let pg_query::NodeEnum::ColumnDef(col) = col_node else {
        panic!("expected ColumnDef");
    };

    // raw_default is None for SQL keyword defaults
    assert!(
        col.raw_default.is_none(),
        "CURRENT_TIMESTAMP should NOT appear in raw_default"
    );

    // Instead it's in a Constraint node with contype = Default
    let constraint = col
        .constraints
        .iter()
        .find_map(|c| match c.node.as_ref() {
            Some(pg_query::NodeEnum::Constraint(con))
                if con.contype() == pg_query::protobuf::ConstrType::ConstrDefault =>
            {
                Some(con)
            }
            _ => None,
        })
        .expect("should have a DEFAULT constraint");

    let raw_expr = constraint
        .raw_expr
        .as_ref()
        .expect("DEFAULT constraint should have raw_expr")
        .node
        .as_ref()
        .unwrap();

    assert!(
        matches!(raw_expr, pg_query::NodeEnum::SqlvalueFunction(_)),
        "CURRENT_TIMESTAMP should be SQLValueFunction, got: {raw_expr:?}"
    );

    // Function calls: pg_query puts these in raw_default as FuncCall.
    let func_sql = "CREATE TABLE t (col timestamptz DEFAULT now());";
    let result = pg_query::parse(func_sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .unwrap()
        .node
        .as_ref()
        .unwrap();
    let pg_query::NodeEnum::CreateStmt(create) = stmt else {
        panic!("expected CreateStmt");
    };
    let col_node = create.table_elts[0].node.as_ref().unwrap();
    let pg_query::NodeEnum::ColumnDef(col) = col_node else {
        panic!("expected ColumnDef");
    };

    // For function calls, the default CAN appear in either raw_default or constraints.
    // Check both paths.
    let func_node = if let Some(ref rd) = col.raw_default {
        rd.node.clone().unwrap()
    } else {
        // Fall back to constraint path
        let constraint = col
            .constraints
            .iter()
            .find_map(|c| match c.node.as_ref() {
                Some(pg_query::NodeEnum::Constraint(con))
                    if con.contype() == pg_query::protobuf::ConstrType::ConstrDefault =>
                {
                    Some(con)
                }
                _ => None,
            })
            .expect("should have a DEFAULT constraint");
        constraint
            .raw_expr
            .as_ref()
            .expect("should have raw_expr")
            .node
            .clone()
            .unwrap()
    };

    assert!(
        matches!(func_node, pg_query::NodeEnum::FuncCall(_)),
        "now() should be FuncCall, got: {func_node:?}"
    );

    // Verify all SQL datetime keywords go through the constraint path
    let keyword_cases = [
        (
            "CURRENT_TIMESTAMP",
            "CREATE TABLE t (c timestamptz DEFAULT CURRENT_TIMESTAMP);",
        ),
        (
            "CURRENT_DATE",
            "CREATE TABLE t (c date DEFAULT CURRENT_DATE);",
        ),
        (
            "CURRENT_TIME",
            "CREATE TABLE t (c timetz DEFAULT CURRENT_TIME);",
        ),
        ("LOCALTIME", "CREATE TABLE t (c time DEFAULT LOCALTIME);"),
        (
            "LOCALTIMESTAMP",
            "CREATE TABLE t (c timestamp DEFAULT LOCALTIMESTAMP);",
        ),
    ];

    for (label, sql) in keyword_cases {
        let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
        let stmt = result.protobuf.stmts[0]
            .stmt
            .as_ref()
            .unwrap()
            .node
            .as_ref()
            .unwrap();
        let pg_query::NodeEnum::CreateStmt(create) = stmt else {
            panic!("expected CreateStmt");
        };
        let col_node = create.table_elts[0].node.as_ref().unwrap();
        let pg_query::NodeEnum::ColumnDef(col) = col_node else {
            panic!("expected ColumnDef");
        };
        assert!(
            col.raw_default.is_none(),
            "{label} should NOT be in raw_default"
        );
    }
}

#[test]
fn spike_reindex_stmt() {
    let sqls = [
        "REINDEX TABLE orders;",
        "REINDEX TABLE CONCURRENTLY orders;",
        "REINDEX INDEX idx_orders_status;",
        "REINDEX INDEX CONCURRENTLY idx_orders_status;",
        "REINDEX SCHEMA public;",
        "REINDEX SCHEMA CONCURRENTLY public;",
        "REINDEX DATABASE mydb;",
        "REINDEX DATABASE CONCURRENTLY mydb;",
        "REINDEX TABLE myschema.orders;",
        "REINDEX SYSTEM mydb;",
        "REINDEX SYSTEM CONCURRENTLY mydb;",
    ];

    for sql in sqls {
        let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
        let stmt = result.protobuf.stmts[0]
            .stmt
            .as_ref()
            .unwrap()
            .node
            .as_ref()
            .unwrap();
        println!("\n=== {} ===", sql);
        println!("{:#?}", stmt);
    }
}

#[test]
fn spike_float_type_canonical_names() {
    let cases = [
        ("real", "CREATE TABLE t (col real);"),
        ("float4", "CREATE TABLE t (col float4);"),
        ("double precision", "CREATE TABLE t (col double precision);"),
        ("float8", "CREATE TABLE t (col float8);"),
        ("float", "CREATE TABLE t (col float);"),
        ("float(1)", "CREATE TABLE t (col float(1));"),
        ("float(24)", "CREATE TABLE t (col float(24));"),
        ("float(25)", "CREATE TABLE t (col float(25));"),
        ("float(53)", "CREATE TABLE t (col float(53));"),
    ];

    println!("\n{:<25} | CANONICAL FORM", "INPUT TYPE");
    println!("{:-<25}-+-{:-<80}", "", "");

    for (label, sql) in cases {
        let info = extract_type_info(sql);
        println!("{:<25} | {}", label, info);
    }
}

#[test]
fn spike_float_types_canonical_name_assertions() {
    // Verify that pg_query normalizes all float variants to float4 or float8
    let float4_sqls = [
        "CREATE TABLE t (col real);",
        "CREATE TABLE t (col float4);",
        // bare `float` maps to float8 in PostgreSQL (not float4)
        "CREATE TABLE t (col float(1));",
        "CREATE TABLE t (col float(24));",
    ];
    for sql in float4_sqls {
        let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
        let stmt = result.protobuf.stmts[0]
            .stmt
            .as_ref()
            .unwrap()
            .node
            .as_ref()
            .unwrap();
        let pg_query::NodeEnum::CreateStmt(create) = stmt else {
            panic!("expected CreateStmt");
        };
        let col_node = create.table_elts[0].node.as_ref().unwrap();
        let pg_query::NodeEnum::ColumnDef(col) = col_node else {
            panic!("expected ColumnDef");
        };
        let tn = col.type_name.as_ref().unwrap();
        let names: Vec<String> = tn
            .names
            .iter()
            .filter_map(|n| n.node.as_ref())
            .map(|n| match n {
                pg_query::NodeEnum::String(s) => s.sval.clone(),
                _ => "??".to_string(),
            })
            .collect();
        let canonical = names.last().unwrap();
        assert_eq!(
            canonical, "float4",
            "Expected float4 for SQL: {sql}, got names={names:?}"
        );
    }

    let float8_sqls = [
        "CREATE TABLE t (col double precision);",
        "CREATE TABLE t (col float8);",
        "CREATE TABLE t (col float);", // bare float = float8 in PostgreSQL
        "CREATE TABLE t (col float(25));",
        "CREATE TABLE t (col float(53));",
    ];
    for sql in float8_sqls {
        let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
        let stmt = result.protobuf.stmts[0]
            .stmt
            .as_ref()
            .unwrap()
            .node
            .as_ref()
            .unwrap();
        let pg_query::NodeEnum::CreateStmt(create) = stmt else {
            panic!("expected CreateStmt");
        };
        let col_node = create.table_elts[0].node.as_ref().unwrap();
        let pg_query::NodeEnum::ColumnDef(col) = col_node else {
            panic!("expected ColumnDef");
        };
        let tn = col.type_name.as_ref().unwrap();
        let names: Vec<String> = tn
            .names
            .iter()
            .filter_map(|n| n.node.as_ref())
            .map(|n| match n {
                pg_query::NodeEnum::String(s) => s.sval.clone(),
                _ => "??".to_string(),
            })
            .collect();
        let canonical = names.last().unwrap();
        assert_eq!(
            canonical, "float8",
            "Expected float8 for SQL: {sql}, got names={names:?}"
        );
    }
}

#[test]
fn test_stmt_location_with_leading_comment() {
    let sql = "-- pgm-lint:suppress PGM508\n\nCREATE INDEX CONCURRENTLY idx_foo ON foo (id);";
    let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    for stmt in &result.protobuf.stmts {
        println!(
            "stmt_location={}, stmt_len={}",
            stmt.stmt_location, stmt.stmt_len
        );
    }
}

/// Verify that pg_query lowercases unquoted identifiers and preserves case
/// for double-quoted ones. This is the foundation of PGM509 detection.
#[test]
fn test_quoted_vs_unquoted_identifier_casing() {
    // Unquoted: pg_query lowercases everything
    let sql = "CREATE TABLE MyTable (MyColumn int);";
    let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .unwrap()
        .node
        .as_ref()
        .unwrap();
    let pg_query::NodeEnum::CreateStmt(create) = stmt else {
        panic!("expected CreateStmt");
    };
    let rel = create.relation.as_ref().unwrap();
    assert_eq!(
        rel.relname, "mytable",
        "unquoted table should be lowercased"
    );
    let col_node = create.table_elts[0].node.as_ref().unwrap();
    let pg_query::NodeEnum::ColumnDef(col) = col_node else {
        panic!("expected ColumnDef");
    };
    assert_eq!(
        col.colname, "mycolumn",
        "unquoted column should be lowercased"
    );

    // Quoted: pg_query preserves original case
    let sql = r#"CREATE TABLE "MyTable" ("MyColumn" int);"#;
    let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .unwrap()
        .node
        .as_ref()
        .unwrap();
    let pg_query::NodeEnum::CreateStmt(create) = stmt else {
        panic!("expected CreateStmt");
    };
    let rel = create.relation.as_ref().unwrap();
    assert_eq!(rel.relname, "MyTable", "quoted table should preserve case");
    let col_node = create.table_elts[0].node.as_ref().unwrap();
    let pg_query::NodeEnum::ColumnDef(col) = col_node else {
        panic!("expected ColumnDef");
    };
    assert_eq!(
        col.colname, "MyColumn",
        "quoted column should preserve case"
    );
}

/// Verify that pg_query lowercases unquoted new names in RENAME TO and
/// preserves case for quoted ones.
#[test]
fn test_rename_stmt_newname_casing() {
    // Unquoted: pg_query lowercases the new name
    let sql = "ALTER TABLE users RENAME TO Users;";
    let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .unwrap()
        .node
        .as_ref()
        .unwrap();
    let pg_query::NodeEnum::RenameStmt(rename) = stmt else {
        panic!("expected RenameStmt, got {stmt:?}");
    };
    assert_eq!(
        rename.newname, "users",
        "unquoted RENAME TO should lowercase the new name"
    );

    // Quoted: pg_query preserves the new name case
    let sql = r#"ALTER TABLE users RENAME TO "Users";"#;
    let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .unwrap()
        .node
        .as_ref()
        .unwrap();
    let pg_query::NodeEnum::RenameStmt(rename) = stmt else {
        panic!("expected RenameStmt, got {stmt:?}");
    };
    assert_eq!(
        rename.newname, "Users",
        "quoted RENAME TO should preserve case"
    );
}

/// Verify that pg_query successfully parses reserved words when double-quoted.
#[test]
fn test_reserved_word_as_quoted_identifier() {
    // "order" is a reserved word — can only be used as identifier when quoted
    let sql = r#"CREATE TABLE "order" ("select" text);"#;
    let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .unwrap()
        .node
        .as_ref()
        .unwrap();
    let pg_query::NodeEnum::CreateStmt(create) = stmt else {
        panic!("expected CreateStmt");
    };
    let rel = create.relation.as_ref().unwrap();
    assert_eq!(rel.relname, "order");
    let col_node = create.table_elts[0].node.as_ref().unwrap();
    let pg_query::NodeEnum::ColumnDef(col) = col_node else {
        panic!("expected ColumnDef");
    };
    assert_eq!(col.colname, "select");
}

/// Investigates whether `ATTACH`/`DETACH PARTITION` can be combined with each
/// other or with other `ALTER TABLE` actions in one comma-separated statement.
/// They never can, because PostgreSQL's `partition_cmd` grammar production is
/// a standalone alternative to `alter_table_cmds`, not a member of that list,
/// even though the protobuf `AlterTableType` enum lists `AT_AttachPartition` /
/// `AT_DetachPartition` as ordinary subtypes alongside `AT_AddColumn` etc.,
/// which could misleadingly suggest they're combinable at the AST level.
#[test]
fn spike_partition_cmd_is_not_combinable() {
    let sqls = [
        // Two partition names in one DETACH PARTITION clause.
        "ALTER TABLE p DETACH PARTITION x, y;",
        // Two separate DETACH PARTITION clauses, comma-joined.
        "ALTER TABLE p DETACH PARTITION x, DETACH PARTITION y;",
        // DETACH PARTITION followed by an ordinary alter_table_cmd.
        "ALTER TABLE p DETACH PARTITION x, ADD COLUMN c int;",
        // Ordinary alter_table_cmd followed by DETACH PARTITION.
        "ALTER TABLE p ADD COLUMN c int, DETACH PARTITION x;",
        // Two ATTACH PARTITION clauses, comma-joined.
        "ALTER TABLE p ATTACH PARTITION x FOR VALUES FROM (1) TO (2), \
         ATTACH PARTITION y FOR VALUES FROM (2) TO (3);",
        // ATTACH PARTITION followed by an ordinary alter_table_cmd.
        "ALTER TABLE p ATTACH PARTITION x FOR VALUES FROM (1) TO (2), ADD COLUMN c int;",
        // Baseline: two ordinary alter_table_cmds do combine.
        "ALTER TABLE p ADD COLUMN c int, ADD COLUMN d int;",
    ];

    for sql in sqls {
        let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT);
        println!("\n=== {sql} ===");
        match result {
            Ok(parsed) => {
                let stmt = parsed.protobuf.stmts[0]
                    .stmt
                    .as_ref()
                    .unwrap()
                    .node
                    .as_ref()
                    .unwrap();
                if let pg_query::NodeEnum::AlterTableStmt(alter) = stmt {
                    println!("  Parsed OK, {} cmd(s):", alter.cmds.len());
                    for cmd_node in &alter.cmds {
                        if let Some(pg_query::NodeEnum::AlterTableCmd(cmd)) = cmd_node.node.as_ref()
                        {
                            println!("    subtype={:?}", cmd.subtype());
                        }
                    }
                } else {
                    println!("  Parsed OK, but not AlterTableStmt: {stmt:?}");
                }
            }
            Err(e) => println!("  Parse error: {e}"),
        }
    }
}

/// How do the three forms of `DETACH PARTITION` differ in the AST? The plain
/// and `CONCURRENTLY` forms share `AT_DetachPartition` and differ in
/// `PartitionCmd.concurrent`; `FINALIZE` has its own subtype,
/// `AT_DetachPartitionFinalize`, with the child in the same `PartitionCmd.name`
/// and `concurrent` false.
#[test]
fn spike_detach_partition_plain_concurrently_and_finalize() {
    use pg_query::protobuf::AlterTableType;

    let cases = [
        (
            "ALTER TABLE p DETACH PARTITION x;",
            AlterTableType::AtDetachPartition,
            false,
        ),
        (
            "ALTER TABLE p DETACH PARTITION x CONCURRENTLY;",
            AlterTableType::AtDetachPartition,
            true,
        ),
        (
            "ALTER TABLE p DETACH PARTITION x FINALIZE;",
            AlterTableType::AtDetachPartitionFinalize,
            false,
        ),
    ];

    for (sql, expected_subtype, expected_concurrent) in cases {
        let parsed = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
        let stmt = parsed.protobuf.stmts[0]
            .stmt
            .as_ref()
            .unwrap()
            .node
            .as_ref()
            .unwrap();
        let pg_query::NodeEnum::AlterTableStmt(alter) = stmt else {
            panic!("expected AlterTableStmt for {sql}");
        };
        assert_eq!(alter.cmds.len(), 1, "{sql}");
        let Some(pg_query::NodeEnum::AlterTableCmd(cmd)) = alter.cmds[0].node.as_ref() else {
            panic!("expected AlterTableCmd for {sql}");
        };
        println!("\n=== {sql} ===\n{cmd:#?}");
        assert_eq!(cmd.subtype(), expected_subtype, "{sql}");
        let Some(pg_query::NodeEnum::PartitionCmd(partition_cmd)) =
            cmd.def.as_ref().and_then(|def| def.node.as_ref())
        else {
            panic!("expected PartitionCmd for {sql}");
        };
        assert_eq!(partition_cmd.name.as_ref().unwrap().relname, "x", "{sql}");
        assert_eq!(partition_cmd.concurrent, expected_concurrent, "{sql}");
        assert!(partition_cmd.bound.is_none(), "{sql}");
    }

    assert!(
        pg_query::parse(
            "ALTER TABLE p DETACH PARTITION x CONCURRENTLY FINALIZE;",
            pg_query::ParserOptions::DEFAULT
        )
        .is_err(),
        "CONCURRENTLY and FINALIZE are alternatives in the grammar"
    );
}

/// Inspect the `exclusions` field on an EXCLUDE `Constraint` node — does each
/// element come through as a `List` pairing an `IndexElem` with an operator
/// name list, and how do plain-column vs. expression elements differ?
#[test]
fn spike_exclude_constraint_exclusions_shape() {
    let sqls = [
        "CREATE TABLE t (room int4range, period tsrange, \
         EXCLUDE USING gist (room WITH =, period WITH &&));",
        "CREATE TABLE t (name text, \
         EXCLUDE USING gist (lower(name) WITH =));",
    ];

    for sql in sqls {
        let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
        let stmt = result.protobuf.stmts[0]
            .stmt
            .as_ref()
            .unwrap()
            .node
            .as_ref()
            .unwrap();
        println!("\n=== {sql} ===");
        if let pg_query::NodeEnum::CreateStmt(create) = stmt {
            for elt in &create.table_elts {
                if let Some(pg_query::NodeEnum::Constraint(con)) = elt.node.as_ref() {
                    println!("contype={:?}", con.contype());
                    println!("exclusions ({} entries):", con.exclusions.len());
                    for excl in &con.exclusions {
                        println!("{:#?}", excl);
                    }
                }
            }
        } else {
            println!("  Parsed OK, but not CreateStmt: {stmt:?}");
        }
    }
}

/// Parse `CREATE INDEX ON t (<element>)` and return the single index element's
/// expression node. Panics if the element is a plain column (`IndexElem.name`).
fn index_element_expression(element: &str) -> pg_query::NodeEnum {
    let sql = format!("CREATE INDEX ON t ({element});");
    let result = pg_query::parse(&sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .unwrap()
        .node
        .as_ref()
        .unwrap();
    let pg_query::NodeEnum::IndexStmt(idx) = stmt else {
        panic!("not an IndexStmt: {stmt:?}");
    };
    let Some(pg_query::NodeEnum::IndexElem(elem)) = idx.index_params[0].node.as_ref() else {
        panic!("not an IndexElem: {:?}", idx.index_params[0]);
    };
    assert!(elem.name.is_empty(), "{element} parsed as a plain column");
    elem.expr.as_ref().unwrap().node.clone().unwrap()
}

/// The raw-tree node kinds behind expression index elements, as Postgres's
/// `FigureColnameInternal` sees them when it picks each element's part of a
/// generated index name. Measured names are in `verify/tests/naming/create_index.sql`.
#[test]
fn spike_index_element_expression_node_kinds() {
    use pg_query::NodeEnum;
    use pg_query::protobuf::{AExprKind, MinMaxOp};

    assert!(matches!(
        index_element_expression("(a)"),
        NodeEnum::ColumnRef(_)
    ));

    let NodeEnum::AExpr(nullif) = index_element_expression("nullif(a, b)") else {
        panic!("nullif is not an A_Expr");
    };
    assert_eq!(nullif.kind(), AExprKind::AexprNullif);

    let NodeEnum::MinMaxExpr(greatest) = index_element_expression("greatest(a, b)") else {
        panic!("greatest is not a MinMaxExpr");
    };
    assert_eq!(greatest.op(), MinMaxOp::IsGreatest);
    let NodeEnum::MinMaxExpr(least) = index_element_expression("least(a, b)") else {
        panic!("least is not a MinMaxExpr");
    };
    assert_eq!(least.op(), MinMaxOp::IsLeast);

    assert!(matches!(
        index_element_expression("(ARRAY[a, b])"),
        NodeEnum::AArrayExpr(_)
    ));

    // COLLATE inside the parentheses is part of the expression; COLLATE after
    // them belongs to the IndexElem and leaves `expr` as the bare function call.
    assert!(matches!(
        index_element_expression("(lower(e) COLLATE \"C\")"),
        NodeEnum::CollateClause(_)
    ));
    assert!(matches!(
        index_element_expression("lower(e) COLLATE \"C\""),
        NodeEnum::FuncCall(_)
    ));

    // A subscript keeps the column in `arg`; a field selection puts the field
    // name in `indirection` as a String.
    let NodeEnum::AIndirection(subscript) = index_element_expression("(arr[1])") else {
        panic!("arr[1] is not an A_Indirection");
    };
    assert!(matches!(
        subscript.arg.as_ref().unwrap().node.as_ref(),
        Some(NodeEnum::ColumnRef(_))
    ));
    assert!(matches!(
        subscript.indirection[0].node.as_ref(),
        Some(NodeEnum::AIndices(_))
    ));
    let NodeEnum::AIndirection(field) = index_element_expression("((p).x)") else {
        panic!("(p).x is not an A_Indirection");
    };
    assert!(matches!(
        field.indirection[0].node.as_ref(),
        Some(NodeEnum::String(s)) if s.sval == "x"
    ));

    // SQL-standard type names are rewritten to their internal names in the raw
    // tree, so the last element of `names` is what Postgres puts in the name.
    for (element, internal_name) in [
        ("(CAST(a + b AS bigint))", "int8"),
        ("((a + b)::int)", "int4"),
        ("((a + b)::double precision)", "float8"),
        ("((a + b)::text)", "text"),
    ] {
        let NodeEnum::TypeCast(cast) = index_element_expression(element) else {
            panic!("{element} is not a TypeCast");
        };
        let last_name = cast.type_name.as_ref().unwrap().names.last().unwrap();
        assert!(
            matches!(last_name.node.as_ref(), Some(NodeEnum::String(s)) if s.sval == internal_name),
            "{element}: expected last type name part {internal_name}, got {last_name:?}"
        );
    }
}

/// Where INCLUDE columns land: `IndexStmt.index_including_params` holds
/// `IndexElem`s, while UNIQUE, PRIMARY KEY and EXCLUDE constraints hold bare
/// `String` nodes in `Constraint.including`.
#[test]
fn spike_include_columns_shape() {
    use pg_query::NodeEnum;

    let result = pg_query::parse(
        "CREATE INDEX ON t (a) INCLUDE (b, c);",
        pg_query::ParserOptions::DEFAULT,
    )
    .unwrap();
    let stmt = result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .unwrap()
        .node
        .as_ref()
        .unwrap();
    let NodeEnum::IndexStmt(idx) = stmt else {
        panic!("not an IndexStmt: {stmt:?}");
    };
    let included: Vec<&str> = idx
        .index_including_params
        .iter()
        .map(|n| match n.node.as_ref() {
            Some(NodeEnum::IndexElem(elem)) => elem.name.as_str(),
            other => panic!("INCLUDE entry is not an IndexElem: {other:?}"),
        })
        .collect();
    assert_eq!(included, ["b", "c"]);

    for constraint in [
        "UNIQUE (a) INCLUDE (b, c)",
        "PRIMARY KEY (a) INCLUDE (b, c)",
        "EXCLUDE USING btree (a WITH =) INCLUDE (b, c)",
    ] {
        let sql = format!("CREATE TABLE t (a int, b int, c int, {constraint});");
        let result = pg_query::parse(&sql, pg_query::ParserOptions::DEFAULT).unwrap();
        let stmt = result.protobuf.stmts[0]
            .stmt
            .as_ref()
            .unwrap()
            .node
            .as_ref()
            .unwrap();
        let NodeEnum::CreateStmt(create) = stmt else {
            panic!("not a CreateStmt: {stmt:?}");
        };
        let con = create
            .table_elts
            .iter()
            .find_map(|elt| match elt.node.as_ref() {
                Some(NodeEnum::Constraint(con)) => Some(con),
                _ => None,
            })
            .unwrap();
        let included: Vec<&str> = con
            .including
            .iter()
            .map(|n| match n.node.as_ref() {
                Some(NodeEnum::String(s)) => s.sval.as_str(),
                other => panic!("{constraint}: INCLUDE entry is not a String: {other:?}"),
            })
            .collect();
        assert_eq!(included, ["b", "c"], "{constraint}");
    }
}

/// `ALTER TABLE ... RENAME CONSTRAINT` is a `RenameStmt` with
/// `OBJECT_TABCONSTRAINT`: the table in `relation` (`inh` false under ONLY),
/// the old constraint name in `subname`, `IF EXISTS` in `missing_ok`.
/// `ALTER DOMAIN ... RENAME CONSTRAINT` is `OBJECT_DOMCONSTRAINT`, with the
/// domain in `object` and no `relation`.
#[test]
fn spike_rename_constraint_stmt_shape() {
    use pg_query::protobuf::ObjectType;

    fn rename_stmt(sql: &str) -> pg_query::protobuf::RenameStmt {
        let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
        let stmt = result.protobuf.stmts[0]
            .stmt
            .as_ref()
            .unwrap()
            .node
            .as_ref()
            .unwrap();
        let pg_query::NodeEnum::RenameStmt(rename) = stmt else {
            panic!("{sql}: expected RenameStmt, got {stmt:?}");
        };
        *rename.clone()
    }

    let plain = rename_stmt("ALTER TABLE orders RENAME CONSTRAINT orders_pkey TO purchases_pkey;");
    assert_eq!(plain.rename_type(), ObjectType::ObjectTabconstraint);
    let relation = plain.relation.as_ref().expect("relation");
    assert_eq!(relation.relname, "orders");
    assert_eq!(relation.schemaname, "");
    assert!(relation.inh);
    assert_eq!(plain.subname, "orders_pkey");
    assert_eq!(plain.newname, "purchases_pkey");
    assert!(!plain.missing_ok);
    assert!(plain.object.is_none());

    let guarded =
        rename_stmt("ALTER TABLE IF EXISTS ONLY app.orders RENAME CONSTRAINT \"Old\" TO New;");
    assert_eq!(guarded.rename_type(), ObjectType::ObjectTabconstraint);
    let relation = guarded.relation.as_ref().expect("relation");
    assert_eq!(relation.schemaname, "app");
    assert_eq!(relation.relname, "orders");
    assert!(!relation.inh, "ONLY clears inh");
    assert!(guarded.missing_ok, "IF EXISTS sets missing_ok");
    assert_eq!(guarded.subname, "Old", "quoted old name keeps its case");
    assert_eq!(guarded.newname, "new", "unquoted new name is lowercased");

    let domain = rename_stmt("ALTER DOMAIN positive_int RENAME CONSTRAINT c TO d;");
    assert_eq!(domain.rename_type(), ObjectType::ObjectDomconstraint);
    assert!(domain.relation.is_none());
    assert!(domain.object.is_some());
    assert_eq!(domain.subname, "c");
    assert_eq!(domain.newname, "d");
}

/// The raw parse tree keeps no node for parentheses: a parenthesized column
/// element, however deeply nested, is an `IndexElem` with an empty `name` and
/// a bare `ColumnRef` in `expr`. COLLATE written inside the parentheses wraps
/// that `ColumnRef` in a `CollateClause`. INCLUDE and EXCLUDE elements have the
/// same shape.
#[test]
fn spike_parenthesized_index_column_shape() {
    use pg_query::NodeEnum;

    fn single_column_field(node: &NodeEnum) -> Option<&str> {
        let NodeEnum::ColumnRef(column) = node else {
            return None;
        };
        match column.fields.as_slice() {
            [field] => match field.node.as_ref() {
                Some(NodeEnum::String(s)) => Some(s.sval.as_str()),
                _ => None,
            },
            _ => None,
        }
    }

    fn first_statement(sql: &str) -> NodeEnum {
        let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
        result.protobuf.stmts[0]
            .stmt
            .as_ref()
            .unwrap()
            .node
            .clone()
            .unwrap()
    }

    for element in ["(a)", "(((a)))", "( ( a ) )"] {
        assert_eq!(
            single_column_field(&index_element_expression(element)),
            Some("a"),
            "{element}"
        );
    }

    let NodeEnum::ColumnRef(qualified) = index_element_expression("(t.a)") else {
        panic!("(t.a) is not a ColumnRef");
    };
    assert_eq!(qualified.fields.len(), 2);

    let NodeEnum::CollateClause(collate) = index_element_expression("(a COLLATE \"C\")") else {
        panic!("(a COLLATE \"C\") is not a CollateClause");
    };
    assert_eq!(
        single_column_field(collate.arg.as_ref().unwrap().node.as_ref().unwrap()),
        Some("a")
    );

    let NodeEnum::IndexStmt(idx) = first_statement("CREATE INDEX ON t (a) INCLUDE ((b));") else {
        panic!("not an IndexStmt");
    };
    let Some(NodeEnum::IndexElem(included)) = idx.index_including_params[0].node.as_ref() else {
        panic!("INCLUDE entry is not an IndexElem");
    };
    assert!(included.name.is_empty());
    assert_eq!(
        single_column_field(included.expr.as_ref().unwrap().node.as_ref().unwrap()),
        Some("b")
    );

    let NodeEnum::CreateStmt(create) =
        first_statement("CREATE TABLE t (a int, EXCLUDE USING btree ((a) WITH =));")
    else {
        panic!("not a CreateStmt");
    };
    let Some(NodeEnum::Constraint(con)) = create.table_elts[1].node.as_ref() else {
        panic!("second table element is not a Constraint");
    };
    let Some(NodeEnum::List(pair)) = con.exclusions[0].node.as_ref() else {
        panic!("exclusion entry is not a List");
    };
    let Some(NodeEnum::IndexElem(excluded)) = pair.items[0].node.as_ref() else {
        panic!("exclusion element is not an IndexElem");
    };
    assert!(excluded.name.is_empty());
    assert_eq!(
        single_column_field(excluded.expr.as_ref().unwrap().node.as_ref().unwrap()),
        Some("a")
    );
}

/// Every transaction-control statement is a `TransactionStmt`; its `kind`
/// tells them apart. `BEGIN` and `START TRANSACTION` keep separate kinds,
/// `END` is `COMMIT` and `ABORT` is `ROLLBACK`. `AND CHAIN` sets `chain`
/// and keeps the kind. `ROLLBACK TO` is its own kind, as are the savepoint
/// and two-phase-commit statements, which carry `savepoint_name` or `gid`.
#[test]
fn spike_transaction_stmt_kinds() {
    use pg_query::protobuf::{TransactionStmt, TransactionStmtKind as Kind};

    fn transaction_stmt(sql: &str) -> TransactionStmt {
        let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
        assert_eq!(result.protobuf.stmts.len(), 1, "{sql}");
        let stmt = result.protobuf.stmts[0]
            .stmt
            .as_ref()
            .unwrap()
            .node
            .as_ref()
            .unwrap();
        let pg_query::NodeEnum::TransactionStmt(transaction) = stmt else {
            panic!("{sql}: expected TransactionStmt, got {stmt:?}");
        };
        transaction.clone()
    }

    let cases = [
        ("BEGIN;", Kind::TransStmtBegin, false),
        ("BEGIN WORK;", Kind::TransStmtBegin, false),
        ("BEGIN TRANSACTION;", Kind::TransStmtBegin, false),
        (
            "BEGIN ISOLATION LEVEL SERIALIZABLE;",
            Kind::TransStmtBegin,
            false,
        ),
        ("START TRANSACTION;", Kind::TransStmtStart, false),
        ("START TRANSACTION READ ONLY;", Kind::TransStmtStart, false),
        ("COMMIT;", Kind::TransStmtCommit, false),
        ("COMMIT WORK;", Kind::TransStmtCommit, false),
        ("COMMIT TRANSACTION;", Kind::TransStmtCommit, false),
        ("COMMIT AND NO CHAIN;", Kind::TransStmtCommit, false),
        ("COMMIT AND CHAIN;", Kind::TransStmtCommit, true),
        ("END;", Kind::TransStmtCommit, false),
        ("END TRANSACTION;", Kind::TransStmtCommit, false),
        ("END AND CHAIN;", Kind::TransStmtCommit, true),
        ("ROLLBACK;", Kind::TransStmtRollback, false),
        ("ROLLBACK WORK;", Kind::TransStmtRollback, false),
        ("ROLLBACK AND CHAIN;", Kind::TransStmtRollback, true),
        ("ABORT;", Kind::TransStmtRollback, false),
        ("ABORT TRANSACTION;", Kind::TransStmtRollback, false),
        ("ABORT AND CHAIN;", Kind::TransStmtRollback, true),
        (
            "SAVEPOINT before_backfill;",
            Kind::TransStmtSavepoint,
            false,
        ),
        (
            "RELEASE SAVEPOINT before_backfill;",
            Kind::TransStmtRelease,
            false,
        ),
        ("RELEASE before_backfill;", Kind::TransStmtRelease, false),
        (
            "ROLLBACK TO SAVEPOINT before_backfill;",
            Kind::TransStmtRollbackTo,
            false,
        ),
        (
            "ROLLBACK TO before_backfill;",
            Kind::TransStmtRollbackTo,
            false,
        ),
        (
            "ROLLBACK WORK TO SAVEPOINT before_backfill;",
            Kind::TransStmtRollbackTo,
            false,
        ),
        (
            "PREPARE TRANSACTION 'gid_1';",
            Kind::TransStmtPrepare,
            false,
        ),
        (
            "COMMIT PREPARED 'gid_1';",
            Kind::TransStmtCommitPrepared,
            false,
        ),
        (
            "ROLLBACK PREPARED 'gid_1';",
            Kind::TransStmtRollbackPrepared,
            false,
        ),
    ];

    for (sql, kind, chain) in cases {
        let transaction = transaction_stmt(sql);
        assert_eq!(transaction.kind(), kind, "{sql}");
        assert_eq!(transaction.chain, chain, "{sql}");
    }

    let isolation = transaction_stmt("BEGIN ISOLATION LEVEL SERIALIZABLE;");
    assert_eq!(isolation.options.len(), 1);
    assert!(transaction_stmt("BEGIN;").options.is_empty());

    for sql in [
        "SAVEPOINT before_backfill;",
        "RELEASE before_backfill;",
        "ROLLBACK TO before_backfill;",
    ] {
        assert_eq!(
            transaction_stmt(sql).savepoint_name,
            "before_backfill",
            "{sql}"
        );
    }
    for sql in [
        "PREPARE TRANSACTION 'gid_1';",
        "COMMIT PREPARED 'gid_1';",
        "ROLLBACK PREPARED 'gid_1';",
    ] {
        assert_eq!(transaction_stmt(sql).gid, "gid_1", "{sql}");
    }
}

/// How the scanner turns a written relation name into `RangeVar` fields.
/// A dot inside double quotes is part of the name, and `""` inside quotes is
/// one `"`. Quoted parts keep their case; unquoted parts are lowercased in
/// ASCII only, so `ÄRENDEN` becomes `Ärenden`. Either kind is cut to 63
/// bytes at a character boundary. Whitespace may surround a dot. A
/// three-part name puts its first part in `catalogname`; four parts, an
/// empty quoted part, `..` and an unterminated quote are parse errors.
#[test]
fn spike_range_var_name_folding() {
    fn range_var(name: &str) -> pg_query::protobuf::RangeVar {
        let sql = format!("ALTER TABLE {name} ADD COLUMN note text;");
        let result = pg_query::parse(&sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
        let stmt = result.protobuf.stmts[0]
            .stmt
            .as_ref()
            .unwrap()
            .node
            .as_ref()
            .unwrap();
        let pg_query::NodeEnum::AlterTableStmt(alter) = stmt else {
            panic!("{sql}: expected AlterTableStmt, got {stmt:?}");
        };
        alter.relation.clone().expect("relation")
    }

    let cases = [
        ("\"my.schema\".orders", "", "my.schema", "orders"),
        ("public.\"my.table\"", "", "public", "my.table"),
        ("\"my.schema\".\"my.table\"", "", "my.schema", "my.table"),
        ("\"a\"\"b\"", "", "", "a\"b"),
        ("\"Orders\"", "", "", "Orders"),
        ("Orders", "", "", "orders"),
        ("ÄRENDEN", "", "", "Ärenden"),
        ("db.App.Orders", "db", "app", "orders"),
        ("public . orders", "", "public", "orders"),
        ("or$ders", "", "", "or$ders"),
    ];
    for (name, catalog, schema, relation) in cases {
        let rv = range_var(name);
        assert_eq!(rv.catalogname, catalog, "{name}");
        assert_eq!(rv.schemaname, schema, "{name}");
        assert_eq!(rv.relname, relation, "{name}");
    }

    let long_unquoted = "A".repeat(70);
    assert_eq!(range_var(&long_unquoted).relname, "a".repeat(63));
    let long_quoted = format!("\"{}\"", "A".repeat(70));
    assert_eq!(range_var(&long_quoted).relname, "A".repeat(63));
    let long_multibyte = "ä".repeat(40);
    assert_eq!(range_var(&long_multibyte).relname, "ä".repeat(31));

    for name in ["a.b.c.d", "\"\".orders", "public..orders", "\"orders"] {
        let sql = format!("ALTER TABLE {name} ADD COLUMN note text;");
        assert!(
            pg_query::parse(&sql, pg_query::ParserOptions::DEFAULT).is_err(),
            "{sql}"
        );
    }
}

/// The first statement of `sql` as a `NodeEnum`.
fn first_statement_node(sql: &str) -> pg_query::NodeEnum {
    let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .unwrap()
        .node
        .clone()
        .unwrap()
}

/// The `Constraint` nodes among `CREATE TABLE`'s table elements.
fn create_table_constraints(sql: &str) -> Vec<pg_query::protobuf::Constraint> {
    let pg_query::NodeEnum::CreateStmt(create) = first_statement_node(sql) else {
        panic!("{sql}: not a CreateStmt");
    };
    create
        .table_elts
        .iter()
        .filter_map(|elt| match elt.node.as_ref() {
            Some(pg_query::NodeEnum::Constraint(con)) => Some(*con.clone()),
            _ => None,
        })
        .collect()
}

/// The constraints written on the column `column` of a `CREATE TABLE`.
fn create_table_column_constraints(sql: &str, column: &str) -> Vec<pg_query::protobuf::Constraint> {
    let pg_query::NodeEnum::CreateStmt(create) = first_statement_node(sql) else {
        panic!("{sql}: not a CreateStmt");
    };
    let column_def = create
        .table_elts
        .iter()
        .find_map(|elt| match elt.node.as_ref() {
            Some(pg_query::NodeEnum::ColumnDef(col)) if col.colname == column => Some(col.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{sql}: no column {column}"));
    column_def
        .constraints
        .iter()
        .filter_map(|n| match n.node.as_ref() {
            Some(pg_query::NodeEnum::Constraint(con)) => Some(*con.clone()),
            _ => None,
        })
        .collect()
}

/// The subcommands of an `ALTER TABLE`.
fn alter_table_cmds(sql: &str) -> Vec<pg_query::protobuf::AlterTableCmd> {
    let pg_query::NodeEnum::AlterTableStmt(alter) = first_statement_node(sql) else {
        panic!("{sql}: not an AlterTableStmt");
    };
    alter
        .cmds
        .iter()
        .filter_map(|n| match n.node.as_ref() {
            Some(pg_query::NodeEnum::AlterTableCmd(cmd)) => Some(*cmd.clone()),
            _ => None,
        })
        .collect()
}

/// The `Constraint` an `ALTER TABLE ... ADD` subcommand adds.
fn added_constraint(cmd: &pg_query::protobuf::AlterTableCmd) -> pg_query::protobuf::Constraint {
    match cmd.def.as_ref().and_then(|d| d.node.as_ref()) {
        Some(pg_query::NodeEnum::Constraint(con)) => *con.clone(),
        other => panic!("ADD subcommand without a Constraint: {other:?}"),
    }
}

fn constraint_keys(con: &pg_query::protobuf::Constraint) -> Vec<&str> {
    con.keys
        .iter()
        .map(|k| match k.node.as_ref() {
            Some(pg_query::NodeEnum::String(s)) => s.sval.as_str(),
            other => panic!("key is not a String: {other:?}"),
        })
        .collect()
}

/// PostgreSQL 18's table constraint `[CONSTRAINT name] NOT NULL column`, in
/// `CREATE TABLE` (anywhere in the element list) and in `ALTER TABLE ... ADD`,
/// is a `Constraint` with `CONSTR_NOTNULL` and the one column in `keys`.
/// `NOT VALID` sets `skip_validation` and clears `initially_valid`, and
/// `NO INHERIT` sets `is_no_inherit`. The raw tree leaves
/// `CreateStmt.nnconstraints` empty; parse analysis fills it. A column's own
/// `CONSTRAINT name NOT NULL` keeps its name in `conname`, with no `keys`.
/// `DEFERRABLE` is rejected.
#[test]
fn spike_pg18_not_null_table_constraint_shape() {
    use pg_query::protobuf::{AlterTableType, ConstrType};

    for sql in [
        "CREATE TABLE t (a int, b int, NOT NULL a);",
        "CREATE TABLE t (NOT NULL a, a int);",
    ] {
        let constraints = create_table_constraints(sql);
        assert_eq!(constraints.len(), 1, "{sql}");
        assert_eq!(constraints[0].contype(), ConstrType::ConstrNotnull, "{sql}");
        assert_eq!(constraints[0].conname, "", "{sql}");
        assert_eq!(constraint_keys(&constraints[0]), ["a"], "{sql}");
        assert!(!constraints[0].skip_validation, "{sql}");
        assert!(
            create_table_column_constraints(sql, "a").is_empty(),
            "{sql}"
        );
        let pg_query::NodeEnum::CreateStmt(create) = first_statement_node(sql) else {
            panic!("{sql}: not a CreateStmt");
        };
        assert!(create.nnconstraints.is_empty(), "{sql}");
    }

    let named = &create_table_constraints(
        "CREATE TABLE t (a int, CONSTRAINT a_nn NOT NULL a NOT VALID NO INHERIT);",
    )[0];
    assert_eq!(named.contype(), ConstrType::ConstrNotnull);
    assert_eq!(named.conname, "a_nn");
    assert_eq!(constraint_keys(named), ["a"]);
    assert!(named.skip_validation);
    assert!(!named.initially_valid);
    assert!(named.is_no_inherit);

    let cmds = alter_table_cmds(
        "ALTER TABLE t ADD NOT NULL a, ADD CONSTRAINT t_b_nn NOT NULL b NOT VALID;",
    );
    assert_eq!(cmds.len(), 2);
    assert!(
        cmds.iter()
            .all(|cmd| cmd.subtype() == AlterTableType::AtAddConstraint)
    );
    let unnamed = added_constraint(&cmds[0]);
    assert_eq!(unnamed.contype(), ConstrType::ConstrNotnull);
    assert_eq!(unnamed.conname, "");
    assert_eq!(constraint_keys(&unnamed), ["a"]);
    assert!(!unnamed.skip_validation);
    let not_valid = added_constraint(&cmds[1]);
    assert_eq!(not_valid.conname, "t_b_nn");
    assert_eq!(constraint_keys(&not_valid), ["b"]);
    assert!(not_valid.skip_validation);

    let column_level =
        &create_table_column_constraints("CREATE TABLE t (a int CONSTRAINT a_nn NOT NULL);", "a")
            [0];
    assert_eq!(column_level.contype(), ConstrType::ConstrNotnull);
    assert_eq!(column_level.conname, "a_nn");
    assert!(column_level.keys.is_empty());

    assert!(
        pg_query::parse(
            "ALTER TABLE t ADD CONSTRAINT x NOT NULL a DEFERRABLE;",
            pg_query::ParserOptions::DEFAULT
        )
        .is_err()
    );
}

/// Other PostgreSQL 18 syntax the IR conversion meets:
/// - `GENERATED ALWAYS AS (expr)` is a `CONSTR_GENERATED` column constraint
///   whose `generated_kind` is `v` (VIRTUAL, the default without a keyword)
///   or `s` (STORED).
/// - `WITHOUT OVERLAPS` in a PRIMARY KEY or UNIQUE keeps the column in
///   `keys` and sets `without_overlaps`; `PERIOD` in a FOREIGN KEY keeps the
///   column in `fk_attrs` / `pk_attrs` and sets `fk_with_period` /
///   `pk_with_period`.
/// - A table constraint's `NOT ENFORCED` clears `is_enforced` and sets
///   `skip_validation`, as `NOT VALID` does. On a column it is a
///   `CONSTR_ATTR_NOT_ENFORCED` node after the constraint it qualifies, which
///   keeps `is_enforced` and `skip_validation` as if it were enforced. Other
///   attribute nodes, such as `CONSTR_ATTR_DEFERRABLE`, can come between them,
///   in `ALTER TABLE ... ADD COLUMN` as in `CREATE TABLE`.
/// - `ALTER CONSTRAINT ... [NOT] ENFORCED` and `... [NO] INHERIT` are
///   `AT_AlterConstraint` subcommands with an `ATAlterConstraint` definition.
#[test]
fn spike_pg18_constraint_syntax_shapes() {
    use pg_query::NodeEnum;
    use pg_query::protobuf::{AlterTableType, ConstrType};

    for (sql, kind) in [
        (
            "CREATE TABLE t (a int, b int GENERATED ALWAYS AS (a * 2));",
            "v",
        ),
        (
            "CREATE TABLE t (a int, b int GENERATED ALWAYS AS (a * 2) VIRTUAL);",
            "v",
        ),
        (
            "CREATE TABLE t (a int, b int GENERATED ALWAYS AS (a * 2) STORED);",
            "s",
        ),
    ] {
        let constraints = create_table_column_constraints(sql, "b");
        assert_eq!(constraints.len(), 1, "{sql}");
        assert_eq!(
            constraints[0].contype(),
            ConstrType::ConstrGenerated,
            "{sql}"
        );
        assert_eq!(constraints[0].generated_kind, kind, "{sql}");
        assert!(constraints[0].raw_expr.is_some(), "{sql}");
    }

    let temporal_key = &create_table_constraints(
        "CREATE TABLE t (id int, valid tsrange, PRIMARY KEY (id, valid WITHOUT OVERLAPS));",
    )[0];
    assert_eq!(temporal_key.contype(), ConstrType::ConstrPrimary);
    assert_eq!(constraint_keys(temporal_key), ["id", "valid"]);
    assert!(temporal_key.without_overlaps);

    let temporal_fk = added_constraint(
        &alter_table_cmds(
            "ALTER TABLE t ADD CONSTRAINT fk FOREIGN KEY (id, PERIOD valid) REFERENCES p (id, PERIOD valid);",
        )[0],
    );
    assert_eq!(temporal_fk.contype(), ConstrType::ConstrForeign);
    assert_eq!(temporal_fk.fk_attrs.len(), 2);
    assert_eq!(temporal_fk.pk_attrs.len(), 2);
    assert!(temporal_fk.fk_with_period);
    assert!(temporal_fk.pk_with_period);

    for sql in [
        "ALTER TABLE t ADD CONSTRAINT c CHECK (a > 0) NOT ENFORCED;",
        "ALTER TABLE t ADD CONSTRAINT fk FOREIGN KEY (a) REFERENCES p NOT ENFORCED;",
    ] {
        let not_enforced = added_constraint(&alter_table_cmds(sql)[0]);
        assert!(!not_enforced.is_enforced, "{sql}");
        assert!(not_enforced.skip_validation, "{sql}");
    }
    let enforced = added_constraint(
        &alter_table_cmds("ALTER TABLE t ADD CONSTRAINT c CHECK (a > 0) ENFORCED;")[0],
    );
    assert!(enforced.is_enforced);
    assert!(!enforced.skip_validation);

    let column_check =
        create_table_column_constraints("CREATE TABLE t (a int CHECK (a > 0) NOT ENFORCED);", "a");
    let kinds: Vec<ConstrType> = column_check.iter().map(|con| con.contype()).collect();
    assert_eq!(
        kinds,
        [ConstrType::ConstrCheck, ConstrType::ConstrAttrNotEnforced]
    );
    assert!(column_check[0].is_enforced);
    assert!(!column_check[0].skip_validation);

    let added_column = &alter_table_cmds(
        "ALTER TABLE t ADD COLUMN c bigint REFERENCES p DEFERRABLE NOT ENFORCED;",
    )[0];
    assert_eq!(added_column.subtype(), AlterTableType::AtAddColumn);
    let Some(NodeEnum::ColumnDef(column_def)) =
        added_column.def.as_ref().and_then(|d| d.node.as_ref())
    else {
        panic!("ADD COLUMN without a ColumnDef");
    };
    let column_fk: Vec<pg_query::protobuf::Constraint> = column_def
        .constraints
        .iter()
        .filter_map(|n| match n.node.as_ref() {
            Some(NodeEnum::Constraint(con)) => Some(*con.clone()),
            _ => None,
        })
        .collect();
    let kinds: Vec<ConstrType> = column_fk.iter().map(|con| con.contype()).collect();
    assert_eq!(
        kinds,
        [
            ConstrType::ConstrForeign,
            ConstrType::ConstrAttrDeferrable,
            ConstrType::ConstrAttrNotEnforced
        ]
    );
    assert!(column_fk[0].is_enforced);
    assert!(!column_fk[0].skip_validation);

    for (sql, enforceability, inheritability) in [
        (
            "ALTER TABLE t ALTER CONSTRAINT c NOT ENFORCED;",
            true,
            false,
        ),
        ("ALTER TABLE t ALTER CONSTRAINT c NO INHERIT;", false, true),
    ] {
        let cmd = &alter_table_cmds(sql)[0];
        assert_eq!(cmd.subtype(), AlterTableType::AtAlterConstraint, "{sql}");
        let Some(NodeEnum::AtalterConstraint(alter)) =
            cmd.def.as_ref().and_then(|d| d.node.as_ref())
        else {
            panic!("{sql}: no ATAlterConstraint");
        };
        assert_eq!(alter.conname, "c", "{sql}");
        assert_eq!(alter.alter_enforceability, enforceability, "{sql}");
        assert_eq!(alter.alter_inheritability, inheritability, "{sql}");
    }
}

/// `ALTER TABLE ... ADD COLUMN` carries a `GENERATED` clause as the same
/// column constraints as `CREATE TABLE`: `CONSTR_IDENTITY` for an identity
/// column, and `CONSTR_GENERATED` with `generated_kind` `s` for `STORED` and
/// `v` for `VIRTUAL` or no keyword. Making an existing column an identity
/// column is another subcommand, `AT_AddIdentity`, with no `ColumnDef`.
#[test]
fn spike_alter_table_generated_column_shapes() {
    use pg_query::NodeEnum;
    use pg_query::protobuf::{AlterTableType, ConstrType};

    for (column, contype, generated_kind) in [
        (
            "b bigint GENERATED ALWAYS AS IDENTITY",
            ConstrType::ConstrIdentity,
            "",
        ),
        (
            "b bigint GENERATED BY DEFAULT AS IDENTITY",
            ConstrType::ConstrIdentity,
            "",
        ),
        (
            "b int GENERATED ALWAYS AS (a * 2) STORED",
            ConstrType::ConstrGenerated,
            "s",
        ),
        (
            "b int GENERATED ALWAYS AS (a * 2) VIRTUAL",
            ConstrType::ConstrGenerated,
            "v",
        ),
        (
            "b int GENERATED ALWAYS AS (a * 2)",
            ConstrType::ConstrGenerated,
            "v",
        ),
    ] {
        let sql = format!("ALTER TABLE t ADD COLUMN {column};");
        let cmd = &alter_table_cmds(&sql)[0];
        assert_eq!(cmd.subtype(), AlterTableType::AtAddColumn, "{sql}");
        let Some(NodeEnum::ColumnDef(column_def)) = cmd.def.as_ref().and_then(|d| d.node.as_ref())
        else {
            panic!("{sql}: ADD COLUMN without a ColumnDef");
        };
        let constraints: Vec<&pg_query::protobuf::Constraint> = column_def
            .constraints
            .iter()
            .filter_map(|n| match n.node.as_ref() {
                Some(NodeEnum::Constraint(con)) => Some(con.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(constraints.len(), 1, "{sql}");
        assert_eq!(constraints[0].contype(), contype, "{sql}");
        assert_eq!(constraints[0].generated_kind, generated_kind, "{sql}");
    }

    let made_identity =
        &alter_table_cmds("ALTER TABLE t ALTER COLUMN a ADD GENERATED ALWAYS AS IDENTITY;")[0];
    assert_eq!(made_identity.subtype(), AlterTableType::AtAddIdentity);
    assert_eq!(made_identity.name, "a");
    assert!(!matches!(
        made_identity.def.as_ref().and_then(|d| d.node.as_ref()),
        Some(NodeEnum::ColumnDef(_))
    ));
}

/// `ALTER COLUMN ... SET EXPRESSION AS (expr)` is the subcommand
/// `AT_SetExpression`: the column in `name`, the new expression in `def` as a
/// plain expression node. Nothing says whether the column is stored or
/// virtual. `DROP EXPRESSION` is `AT_DropExpression` with no `def`, and
/// `IF EXISTS` sets `missing_ok`.
#[test]
fn spike_alter_column_set_and_drop_expression_shapes() {
    use pg_query::NodeEnum;
    use pg_query::protobuf::AlterTableType;

    let set_expression =
        &alter_table_cmds("ALTER TABLE t ALTER COLUMN g SET EXPRESSION AS (a * 3);")[0];
    assert_eq!(set_expression.subtype(), AlterTableType::AtSetExpression);
    assert_eq!(set_expression.name, "g");
    assert!(matches!(
        set_expression.def.as_ref().and_then(|d| d.node.as_ref()),
        Some(NodeEnum::AExpr(_))
    ));

    let without_column_keyword =
        &alter_table_cmds("ALTER TABLE t ALTER g SET EXPRESSION AS (a * 3);")[0];
    assert_eq!(
        without_column_keyword.subtype(),
        AlterTableType::AtSetExpression
    );
    assert_eq!(without_column_keyword.name, "g");

    for (sql, missing_ok) in [
        ("ALTER TABLE t ALTER COLUMN g DROP EXPRESSION;", false),
        (
            "ALTER TABLE t ALTER COLUMN g DROP EXPRESSION IF EXISTS;",
            true,
        ),
    ] {
        let drop_expression = &alter_table_cmds(sql)[0];
        assert_eq!(
            drop_expression.subtype(),
            AlterTableType::AtDropExpression,
            "{sql}"
        );
        assert_eq!(drop_expression.name, "g", "{sql}");
        assert!(drop_expression.def.is_none(), "{sql}");
        assert_eq!(drop_expression.missing_ok, missing_ok, "{sql}");
    }
}

fn first_statement(sql: &str) -> pg_query::NodeEnum {
    let result = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).expect("parse failed");
    result.protobuf.stmts[0]
        .stmt
        .as_ref()
        .and_then(|stmt| stmt.node.clone())
        .expect("a statement")
}

#[test]
fn spike_alter_statements_carry_the_object_type_they_were_written_for() {
    use pg_query::NodeEnum;
    use pg_query::protobuf::ObjectType;

    for (sql, objtype) in [
        ("ALTER TABLE t ADD COLUMN n text;", ObjectType::ObjectTable),
        (
            "ALTER TABLE ONLY t ALTER COLUMN n TYPE bigint;",
            ObjectType::ObjectTable,
        ),
        (
            "ALTER TYPE address ALTER ATTRIBUTE zip TYPE varchar(10);",
            ObjectType::ObjectType,
        ),
        (
            "ALTER TYPE address DROP ATTRIBUTE street;",
            ObjectType::ObjectType,
        ),
        (
            "ALTER FOREIGN TABLE remote_orders ADD COLUMN n text NOT NULL;",
            ObjectType::ObjectForeignTable,
        ),
        (
            "ALTER VIEW order_names ALTER COLUMN name SET DEFAULT 'x';",
            ObjectType::ObjectView,
        ),
        (
            "ALTER MATERIALIZED VIEW totals SET (fillfactor = 70);",
            ObjectType::ObjectMatview,
        ),
        (
            "ALTER SEQUENCE order_no OWNER TO app;",
            ObjectType::ObjectSequence,
        ),
        (
            "ALTER INDEX idx SET (fillfactor = 70);",
            ObjectType::ObjectIndex,
        ),
    ] {
        let NodeEnum::AlterTableStmt(alter) = first_statement(sql) else {
            panic!("{sql}: not an AlterTableStmt");
        };
        assert_eq!(alter.objtype(), objtype, "{sql}");
    }

    for (sql, rename_type, relation_type) in [
        (
            "ALTER TABLE t RENAME TO u;",
            ObjectType::ObjectTable,
            ObjectType::ObjectAccessMethod,
        ),
        (
            "ALTER TABLE t RENAME COLUMN a TO b;",
            ObjectType::ObjectColumn,
            ObjectType::ObjectTable,
        ),
        (
            "ALTER TABLE t RENAME CONSTRAINT a TO b;",
            ObjectType::ObjectTabconstraint,
            ObjectType::ObjectAccessMethod,
        ),
        (
            "ALTER VIEW v RENAME TO w;",
            ObjectType::ObjectView,
            ObjectType::ObjectAccessMethod,
        ),
        (
            "ALTER VIEW v RENAME COLUMN a TO b;",
            ObjectType::ObjectColumn,
            ObjectType::ObjectView,
        ),
        (
            "ALTER MATERIALIZED VIEW v RENAME TO w;",
            ObjectType::ObjectMatview,
            ObjectType::ObjectAccessMethod,
        ),
        (
            "ALTER MATERIALIZED VIEW v RENAME COLUMN a TO b;",
            ObjectType::ObjectColumn,
            ObjectType::ObjectMatview,
        ),
        (
            "ALTER FOREIGN TABLE f RENAME TO g;",
            ObjectType::ObjectForeignTable,
            ObjectType::ObjectAccessMethod,
        ),
        (
            "ALTER FOREIGN TABLE f RENAME COLUMN a TO b;",
            ObjectType::ObjectColumn,
            ObjectType::ObjectForeignTable,
        ),
        (
            "ALTER SEQUENCE s RENAME TO r;",
            ObjectType::ObjectSequence,
            ObjectType::ObjectAccessMethod,
        ),
        (
            "ALTER TYPE address RENAME ATTRIBUTE zip TO postcode;",
            ObjectType::ObjectAttribute,
            ObjectType::ObjectType,
        ),
        (
            "ALTER INDEX i RENAME TO j;",
            ObjectType::ObjectIndex,
            ObjectType::ObjectAccessMethod,
        ),
    ] {
        let NodeEnum::RenameStmt(rename) = first_statement(sql) else {
            panic!("{sql}: not a RenameStmt");
        };
        assert_eq!(
            (rename.rename_type(), rename.relation_type()),
            (rename_type, relation_type),
            "{sql}"
        );
    }
}

#[test]
fn spike_statements_that_create_a_relation_other_than_a_table_name_it_in_a_range_var() {
    use pg_query::NodeEnum;

    let NodeEnum::ViewStmt(view) = first_statement("CREATE OR REPLACE VIEW audit.v AS SELECT 1;")
    else {
        panic!("not a ViewStmt");
    };
    let view = view.view.expect("view name");
    assert_eq!(
        (view.schemaname.as_str(), view.relname.as_str()),
        ("audit", "v")
    );

    let NodeEnum::CreateSeqStmt(sequence) = first_statement("CREATE SEQUENCE IF NOT EXISTS s;")
    else {
        panic!("not a CreateSeqStmt");
    };
    assert_eq!(sequence.sequence.expect("sequence name").relname, "s");

    let NodeEnum::CreateForeignTableStmt(foreign) =
        first_statement("CREATE FOREIGN TABLE f (id bigint) SERVER remote;")
    else {
        panic!("not a CreateForeignTableStmt");
    };
    let base = foreign.base_stmt.expect("base statement");
    assert_eq!(base.relation.expect("foreign table name").relname, "f");

    let NodeEnum::CompositeTypeStmt(composite) =
        first_statement("CREATE TYPE address AS (street text, zip text);")
    else {
        panic!("not a CompositeTypeStmt");
    };
    assert_eq!(composite.typevar.expect("type name").relname, "address");

    assert!(matches!(
        first_statement("CREATE TYPE mood AS ENUM ('sad', 'ok');"),
        NodeEnum::CreateEnumStmt(_)
    ));
}

fn parse_error(sql: &str) -> String {
    match pg_query::parse(sql, pg_query::ParserOptions::DEFAULT) {
        Err(pg_query::Error::Parse(message)) => message,
        other => panic!("expected a parse error, got {other:?}"),
    }
}

fn statement_locations(sql: &str) -> Vec<(i32, i32)> {
    pg_query::parse(sql, pg_query::ParserOptions::DEFAULT)
        .expect("parse failed")
        .protobuf
        .stmts
        .iter()
        .map(|statement| (statement.stmt_location, statement.stmt_len))
        .collect()
}

fn scanner_split(sql: &str) -> Vec<&str> {
    pg_query::split_with_scanner(sql).expect("split_with_scanner failed")
}

fn semicolon_offsets(sql: &str) -> Vec<i32> {
    pg_query::scan(sql)
        .expect("scan failed")
        .tokens
        .iter()
        .filter(|token| token.token() == pg_query::protobuf::Token::Ascii59)
        .map(|token| token.start)
        .collect()
}

#[test]
fn spike_one_bad_statement_fails_the_whole_parse_and_the_error_has_no_position() {
    let sql = "DROP INDEX;\nDROP TABLE t;\nCREATE INDEX t_a2 ON t (a);\n";

    assert_eq!(
        pg_query::parse(sql, pg_query::ParserOptions::DEFAULT).map(|_| ()),
        Err(pg_query::Error::Parse(
            "syntax error at or near \";\"".to_string()
        ))
    );
    assert_eq!(
        pg_query::split_with_parser(sql),
        Err(pg_query::Error::Split(
            "syntax error at or near \";\"".to_string()
        ))
    );
}

#[test]
fn spike_split_with_scanner_drops_a_statement_that_holds_no_keyword() {
    assert_eq!(
        scanner_split("SELECT 1; asdf; SELEC 2; SELECT 3"),
        ["SELECT 1", " SELECT 3"]
    );
    assert_eq!(
        scanner_split("DROP INDEX;\nDROP TABLE t;"),
        ["DROP INDEX", "\nDROP TABLE t"]
    );
}

#[test]
fn spike_split_with_scanner_cuts_a_begin_atomic_body_at_its_semicolons() {
    assert_eq!(
        scanner_split(
            "CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; SELECT 2; END;"
        ),
        [
            "CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1",
            " SELECT 2",
            " END"
        ]
    );
}

#[test]
fn spike_scan_reports_every_semicolon_as_a_token_but_not_those_in_strings_or_comments() {
    assert_eq!(
        semicolon_offsets("SELECT ';' /* ; */; -- ;\nDO $$ BEGIN; END $$;;"),
        [18, 44, 45]
    );
    assert_eq!(
        semicolon_offsets("CREATE RULE r AS ON INSERT TO t DO (SELECT 1; SELECT 2);"),
        [44, 55]
    );
    assert_eq!(semicolon_offsets("SELECT 'å'; SELEC 'ö';"), [11, 23]);
}

#[test]
fn spike_scan_reports_comments_as_tokens() {
    use pg_query::protobuf::Token;

    let kinds: Vec<Token> = pg_query::scan("-- a\n/* b */ SELEC 1")
        .expect("scan failed")
        .tokens
        .iter()
        .map(|token| token.token())
        .collect();

    assert_eq!(
        kinds,
        [
            Token::SqlComment,
            Token::CComment,
            Token::Ident,
            Token::Iconst
        ]
    );
}

#[test]
fn spike_scan_accepts_psql_meta_commands_and_the_parser_rejects_them() {
    let sql = "\\set ON_ERROR_STOP on\nCREATE TABLE a (id int);\n\\i other.sql\n\\connect db\n";

    assert_eq!(semicolon_offsets(sql), [45]);
    assert_eq!(
        parse_error("\\set ON_ERROR_STOP on\nCREATE TABLE a (id int)"),
        "syntax error at or near \"\\\""
    );
}

#[test]
fn spike_scan_fails_on_an_unterminated_string_comment_or_dollar_quote() {
    for (sql, message) in [
        (
            "SELECT 1;\nSELECT 'abc;\nSELECT 2;",
            "unterminated quoted string at or near \"'abc;\nSELECT 2;\"",
        ),
        (
            "SELECT 1;\n/* abc;\nSELECT 2;",
            "unterminated /* comment at or near \"/* abc;\nSELECT 2;\"",
        ),
        (
            "SELECT 1;\nDO $$ BEGIN;\nSELECT 2;",
            "unterminated dollar-quoted string at or near \"$$ BEGIN;\nSELECT 2;\"",
        ),
    ] {
        assert_eq!(
            pg_query::scan(sql).map(|_| ()),
            Err(pg_query::Error::Scan(message.to_string()))
        );
        assert_eq!(
            pg_query::split_with_scanner(sql),
            Err(pg_query::Error::Split(message.to_string()))
        );
        assert_eq!(parse_error(sql), message);
    }
}

#[test]
fn spike_copy_from_stdin_data_is_scanned_as_sql() {
    let with_quote_in_data =
        "COPY a (id, b) FROM stdin;\n1\tfoo;bar\n2\tit's\n\\.\nDROP TABLE a;\n";
    assert!(pg_query::scan(with_quote_in_data).is_err());

    let without_quote_in_data = "COPY a (id, b) FROM stdin;\n1\tfoo;bar\n\\.\nDROP TABLE a;\n";
    assert_eq!(semicolon_offsets(without_quote_in_data), [25, 32, 52]);
    assert_eq!(parse_error("\n1\tfoo"), "syntax error at or near \"1\"");
}

#[test]
fn spike_a_byte_order_mark_fails_the_first_statement() {
    assert_eq!(
        parse_error("\u{feff}SELECT 1;\nSELECT 2;"),
        "syntax error at or near \"\u{feff}SELECT\""
    );
}

#[test]
fn spike_a_nul_byte_is_rejected_before_the_parser_and_the_scanner_run() {
    let sql = "SELECT 1;\0SELECT 2;";

    assert!(matches!(
        pg_query::parse(sql, pg_query::ParserOptions::DEFAULT),
        Err(pg_query::Error::Conversion(_))
    ));
    assert!(matches!(
        pg_query::scan(sql),
        Err(pg_query::Error::Conversion(_))
    ));
}

#[test]
fn spike_a_statement_cut_short_fails_at_end_of_input() {
    for cut_short in [
        "DROP INDEX",
        "CREATE TABLE b (id int",
        "CREATE RULE r AS ON INSERT TO t DO (SELECT 1",
        "CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1",
        "CREATE FUNCTION f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; SELECT 2",
    ] {
        assert_eq!(parse_error(cut_short), "syntax error at end of input");
    }
}

#[test]
fn spike_a_statement_that_is_wrong_before_its_end_fails_at_a_token() {
    assert_eq!(
        parse_error("DROP INDEX;\nDROP TABLE t"),
        "syntax error at or near \";\""
    );
    assert_eq!(
        parse_error("CREATE TABLE b (id int;\nCREATE TABLE c (id int)"),
        "syntax error at or near \";\""
    );
    assert_eq!(
        parse_error("ALTER TABLE a ADD COLUM b int"),
        "syntax error at or near \"int\""
    );
}

#[test]
fn spike_statement_location_is_the_first_token_after_comments_and_its_length_ends_at_the_semicolon()
{
    assert_eq!(
        statement_locations("-- a\nSELECT 1 /* c */ ; -- x\n SELECT 2  ; SELECT 3 -- t\n"),
        [(5, 17), (30, 10), (42, 0)]
    );
    assert_eq!(statement_locations(";\n-- a\n SELECT 1;"), [(8, 8)]);
    assert_eq!(
        statement_locations("/* a */ SELECT 1;;\n; -- only a comment\n"),
        [(8, 8)]
    );
}

fn target_list_function_calls(sql: &str) -> Vec<pg_query::protobuf::FuncCall> {
    use pg_query::NodeEnum;

    let NodeEnum::SelectStmt(select) = first_statement(sql) else {
        panic!("not a SelectStmt: {sql}");
    };
    select
        .target_list
        .iter()
        .map(|target| match target.node.as_ref() {
            Some(NodeEnum::ResTarget(target)) => match target.val.as_ref().unwrap().node.as_ref() {
                Some(NodeEnum::FuncCall(call)) => (**call).clone(),
                other => panic!("not a FuncCall: {other:?}"),
            },
            other => panic!("not a ResTarget: {other:?}"),
        })
        .collect()
}

fn name_parts(nodes: &[pg_query::protobuf::Node]) -> Vec<&str> {
    nodes
        .iter()
        .map(|node| match node.node.as_ref() {
            Some(pg_query::NodeEnum::String(part)) => part.sval.as_str(),
            other => panic!("not a String: {other:?}"),
        })
        .collect()
}

fn string_constant(node: Option<&pg_query::NodeEnum>) -> Option<&str> {
    use pg_query::protobuf::a_const::Val;

    match node {
        Some(pg_query::NodeEnum::AConst(constant)) => match constant.val.as_ref() {
            Some(Val::Sval(text)) => Some(text.sval.as_str()),
            _ => None,
        },
        _ => None,
    }
}

#[test]
fn spike_select_function_call_is_a_func_call_in_the_target_list_with_its_name_folded_unless_quoted()
{
    let calls = target_list_function_calls(
        "SELECT Create_Hypertable('Metrics', 'time'), Public.\"Create_Hypertable\"('b', 'time');",
    );

    assert_eq!(name_parts(&calls[0].funcname), ["create_hypertable"]);
    assert_eq!(
        name_parts(&calls[1].funcname),
        ["public", "Create_Hypertable"]
    );
    assert_eq!(
        string_constant(calls[0].args[0].node.as_ref()),
        Some("Metrics"),
        "the text of a string constant is kept as written"
    );
}

#[test]
fn spike_function_call_arguments_named_cast_and_not_constant() {
    use pg_query::NodeEnum;

    let calls = target_list_function_calls(
        "SELECT f(relation => 'audit.\"Metrics\"'::regclass, if_not_exists => TRUE), \
                f(tbl), f('a' || 'b'), f($1), f(E'm'), f(12345);",
    );

    let Some(NodeEnum::NamedArgExpr(named)) = calls[0].args[0].node.as_ref() else {
        panic!("not a NamedArgExpr");
    };
    assert_eq!(named.name, "relation");
    let Some(NodeEnum::TypeCast(cast)) = named.arg.as_ref().unwrap().node.as_ref() else {
        panic!("not a TypeCast");
    };
    assert_eq!(
        string_constant(cast.arg.as_ref().unwrap().node.as_ref()),
        Some("audit.\"Metrics\"")
    );

    assert!(matches!(
        calls[1].args[0].node,
        Some(NodeEnum::ColumnRef(_))
    ));
    assert!(matches!(calls[2].args[0].node, Some(NodeEnum::AExpr(_))));
    assert!(matches!(calls[3].args[0].node, Some(NodeEnum::ParamRef(_))));
    assert_eq!(string_constant(calls[4].args[0].node.as_ref()), Some("m"));
    assert_eq!(string_constant(calls[5].args[0].node.as_ref()), None);
}

#[test]
fn spike_function_in_from_is_a_range_function_holding_a_list_whose_first_item_is_the_func_call() {
    use pg_query::NodeEnum;

    let NodeEnum::SelectStmt(select) = first_statement(
        "SELECT * FROM create_hypertable('a', 'time'), ts.create_hypertable('b', 'time');",
    ) else {
        panic!("not a SelectStmt");
    };

    let called: Vec<Vec<&str>> = select
        .from_clause
        .iter()
        .map(|item| {
            let Some(NodeEnum::RangeFunction(range_function)) = item.node.as_ref() else {
                panic!("not a RangeFunction");
            };
            assert_eq!(range_function.functions.len(), 1);
            let Some(NodeEnum::List(function_and_columns)) =
                range_function.functions[0].node.as_ref()
            else {
                panic!("not a List");
            };
            let Some(NodeEnum::FuncCall(call)) = function_and_columns.items[0].node.as_ref() else {
                panic!("not a FuncCall");
            };
            name_parts(&call.funcname)
        })
        .collect();

    assert_eq!(
        called,
        [vec!["create_hypertable"], vec!["ts", "create_hypertable"]]
    );
}

#[test]
fn spike_create_table_with_options_are_def_elems_with_a_namespace() {
    use pg_query::NodeEnum;

    let NodeEnum::CreateStmt(create) = first_statement(
        "CREATE TABLE m (at timestamptz) WITH (tsdb.hypertable, TimescaleDB.hypertable = false, \
         tsdb.hypertable = true, tsdb.hypertable = 'on', tsdb.hypertable = 1, fillfactor = 70);",
    ) else {
        panic!("not a CreateStmt");
    };

    let options: Vec<(&str, &str, Option<String>)> = create
        .options
        .iter()
        .map(|option| {
            let Some(NodeEnum::DefElem(option)) = option.node.as_ref() else {
                panic!("not a DefElem");
            };
            let value = option.arg.as_ref().map(|value| match value.node.as_ref() {
                Some(NodeEnum::String(text)) => format!("String {}", text.sval),
                Some(NodeEnum::Integer(number)) => format!("Integer {}", number.ival),
                other => panic!("neither String nor Integer: {other:?}"),
            });
            (option.defnamespace.as_str(), option.defname.as_str(), value)
        })
        .collect();

    assert_eq!(
        options,
        [
            ("tsdb", "hypertable", None),
            (
                "timescaledb",
                "hypertable",
                Some("String false".to_string())
            ),
            ("tsdb", "hypertable", Some("String true".to_string())),
            ("tsdb", "hypertable", Some("String on".to_string())),
            ("tsdb", "hypertable", Some("Integer 1".to_string())),
            ("", "fillfactor", Some("Integer 70".to_string())),
        ]
    );
}

fn select_value(expression: &str) -> pg_query::NodeEnum {
    use pg_query::NodeEnum;

    let NodeEnum::SelectStmt(select) = first_statement(&format!("SELECT {expression};")) else {
        panic!("not a SelectStmt: {expression}");
    };
    let Some(NodeEnum::ResTarget(target)) = select.target_list[0].node.as_ref() else {
        panic!("not a ResTarget: {expression}");
    };
    target
        .val
        .as_ref()
        .and_then(|value| value.node.clone())
        .expect("a value")
}

fn node_kind(node: &pg_query::protobuf::Node) -> String {
    let debug = format!("{:?}", node.node.as_ref().expect("a node"));
    debug.split('(').next().expect("a variant name").to_string()
}

fn node_kinds(nodes: &[pg_query::protobuf::Node]) -> Vec<String> {
    nodes.iter().map(node_kind).collect()
}

#[test]
fn spike_xml_forms_are_xml_expr_with_named_args_as_res_targets_and_plain_args() {
    use pg_query::NodeEnum;
    use pg_query::protobuf::XmlExprOp;

    let xml_expr = |expression: &str| match select_value(expression) {
        NodeEnum::XmlExpr(xml) => *xml,
        other => panic!("{expression} is not an XmlExpr: {other:?}"),
    };

    let element = xml_expr("XMLELEMENT(name a, XMLATTRIBUTES(x AS b, y), z)");
    assert_eq!(element.op(), XmlExprOp::IsXmlelement);
    assert_eq!(node_kinds(&element.named_args), ["ResTarget", "ResTarget"]);
    assert_eq!(node_kinds(&element.args), ["ColumnRef"]);
    let Some(NodeEnum::ResTarget(attribute)) = element.named_args[0].node.as_ref() else {
        panic!("not a ResTarget");
    };
    assert_eq!(node_kind(attribute.val.as_ref().unwrap()), "ColumnRef");

    let forest = xml_expr("XMLFOREST(x AS a, y)");
    assert_eq!(forest.op(), XmlExprOp::IsXmlforest);
    assert_eq!(node_kinds(&forest.named_args), ["ResTarget", "ResTarget"]);
    assert!(forest.args.is_empty());

    for (expression, op, args) in [
        (
            "XMLCONCAT(x, y)",
            XmlExprOp::IsXmlconcat,
            vec!["ColumnRef", "ColumnRef"],
        ),
        ("XMLPI(name a, x)", XmlExprOp::IsXmlpi, vec!["ColumnRef"]),
        (
            "XMLROOT(x, VERSION y, STANDALONE YES)",
            XmlExprOp::IsXmlroot,
            vec!["ColumnRef", "ColumnRef", "AConst"],
        ),
        (
            "XMLPARSE(DOCUMENT x)",
            XmlExprOp::IsXmlparse,
            vec!["ColumnRef", "AConst"],
        ),
        ("(x IS DOCUMENT)", XmlExprOp::IsDocument, vec!["ColumnRef"]),
    ] {
        let xml = xml_expr(expression);
        assert_eq!(xml.op(), op, "{expression}");
        assert_eq!(node_kinds(&xml.args), args, "{expression}");
        assert!(xml.named_args.is_empty(), "{expression}");
    }
}

#[test]
fn spike_xmlserialize_is_its_own_node_and_xmlexists_is_a_func_call() {
    use pg_query::NodeEnum;

    let NodeEnum::XmlSerialize(serialize) = select_value("XMLSERIALIZE(CONTENT x AS text)") else {
        panic!("not an XmlSerialize");
    };
    assert_eq!(node_kind(serialize.expr.as_ref().unwrap()), "ColumnRef");

    let NodeEnum::FuncCall(exists) = select_value("XMLEXISTS('//a' PASSING BY REF x)") else {
        panic!("not a FuncCall");
    };
    assert_eq!(name_parts(&exists.funcname), ["pg_catalog", "xmlexists"]);
    assert_eq!(node_kinds(&exists.args), ["AConst", "ColumnRef"]);
}

#[test]
fn spike_sql_json_constructors_hold_their_values_in_json_value_expr_raw_expr() {
    use pg_query::NodeEnum;

    let NodeEnum::JsonObjectConstructor(object) = select_value("JSON_OBJECT(k: x, 'b' VALUE y)")
    else {
        panic!("not a JsonObjectConstructor");
    };
    assert_eq!(node_kinds(&object.exprs), ["JsonKeyValue", "JsonKeyValue"]);
    let Some(NodeEnum::JsonKeyValue(pair)) = object.exprs[0].node.as_ref() else {
        panic!("not a JsonKeyValue");
    };
    assert_eq!(node_kind(pair.key.as_ref().unwrap()), "ColumnRef");
    let value = pair.value.as_ref().unwrap();
    assert_eq!(node_kind(value.raw_expr.as_ref().unwrap()), "ColumnRef");
    assert!(value.formatted_expr.is_none());

    let NodeEnum::JsonArrayConstructor(array) = select_value("JSON_ARRAY(x, 1)") else {
        panic!("not a JsonArrayConstructor");
    };
    assert_eq!(node_kinds(&array.exprs), ["JsonValueExpr", "JsonValueExpr"]);

    let NodeEnum::JsonArrayQueryConstructor(array_of_query) =
        select_value("JSON_ARRAY(SELECT x FROM t)")
    else {
        panic!("not a JsonArrayQueryConstructor");
    };
    assert_eq!(
        node_kind(array_of_query.query.as_ref().unwrap()),
        "SelectStmt"
    );

    let NodeEnum::JsonParseExpr(parse) = select_value("JSON(x)") else {
        panic!("not a JsonParseExpr");
    };
    let parsed = parse.expr.as_ref().unwrap();
    assert_eq!(node_kind(parsed.raw_expr.as_ref().unwrap()), "ColumnRef");

    let NodeEnum::JsonScalarExpr(scalar) = select_value("JSON_SCALAR(x)") else {
        panic!("not a JsonScalarExpr");
    };
    assert_eq!(node_kind(scalar.expr.as_ref().unwrap()), "ColumnRef");

    let NodeEnum::JsonSerializeExpr(serialize) = select_value("JSON_SERIALIZE(x)") else {
        panic!("not a JsonSerializeExpr");
    };
    let serialized = serialize.expr.as_ref().unwrap();
    assert_eq!(
        node_kind(serialized.raw_expr.as_ref().unwrap()),
        "ColumnRef"
    );

    let NodeEnum::JsonObjectAgg(object_agg) = select_value("JSON_OBJECTAGG(k: v)") else {
        panic!("not a JsonObjectAgg");
    };
    let aggregated_pair = object_agg.arg.as_ref().unwrap();
    assert_eq!(
        node_kind(aggregated_pair.key.as_ref().unwrap()),
        "ColumnRef"
    );

    let NodeEnum::JsonArrayAgg(array_agg) = select_value("JSON_ARRAYAGG(v)") else {
        panic!("not a JsonArrayAgg");
    };
    let aggregated = array_agg.arg.as_ref().unwrap();
    assert_eq!(
        node_kind(aggregated.raw_expr.as_ref().unwrap()),
        "ColumnRef"
    );
}

#[test]
fn spike_sql_json_query_functions_are_json_func_expr_with_passing_and_behavior_expressions() {
    use pg_query::NodeEnum;
    use pg_query::protobuf::JsonExprOp;

    let NodeEnum::JsonFuncExpr(value) = select_value(
        "JSON_VALUE(x, p PASSING y AS v RETURNING int DEFAULT z ON EMPTY DEFAULT w ON ERROR)",
    ) else {
        panic!("not a JsonFuncExpr");
    };
    assert_eq!(value.op(), JsonExprOp::JsonValueOp);
    let context_item = value.context_item.as_ref().unwrap();
    assert_eq!(
        node_kind(context_item.raw_expr.as_ref().unwrap()),
        "ColumnRef"
    );
    assert_eq!(node_kind(value.pathspec.as_ref().unwrap()), "ColumnRef");
    assert_eq!(node_kinds(&value.passing), ["JsonArgument"]);
    let Some(NodeEnum::JsonArgument(passed)) = value.passing[0].node.as_ref() else {
        panic!("not a JsonArgument");
    };
    let passed_value = passed.val.as_ref().unwrap();
    assert_eq!(
        node_kind(passed_value.raw_expr.as_ref().unwrap()),
        "ColumnRef"
    );
    let on_empty = value.on_empty.as_ref().unwrap();
    assert_eq!(node_kind(on_empty.expr.as_ref().unwrap()), "ColumnRef");
    let on_error = value.on_error.as_ref().unwrap();
    assert_eq!(node_kind(on_error.expr.as_ref().unwrap()), "ColumnRef");

    for (expression, op) in [
        ("JSON_QUERY(x, '$.a')", JsonExprOp::JsonQueryOp),
        ("JSON_EXISTS(x, '$.a')", JsonExprOp::JsonExistsOp),
    ] {
        let NodeEnum::JsonFuncExpr(function) = select_value(expression) else {
            panic!("{expression} is not a JsonFuncExpr");
        };
        assert_eq!(function.op(), op, "{expression}");
    }
}
