#![doc = include_str!("docs/pgm006.md")]

use crate::names::ResolvedName;
use crate::parser::ir::{AlterTableAction, ColumnDef, DefaultExpr, IrNode, Located, SourceSpan};
use crate::rules::fn_volatility::{self, FnVolatility};
use crate::rules::{Finding, LintContext, Rule, Severity};
use std::path::Path;

pub(super) const DESCRIPTION: &str = "Volatile default on column";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm006.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Minor;

/// True when the whole default is one `nextval(...)` call, as `serial` and
/// `bigserial` columns have. Such a default gets the sequence message; an
/// expression that only contains a `nextval` call, such as
/// `'x' || nextval('s')`, gets the ordinary volatile one.
fn is_sequence_default(default_expr: &DefaultExpr) -> bool {
    matches!(
        default_expr,
        DefaultExpr::FunctionCall { name, .. } if name.eq_ignore_ascii_case("nextval")
    )
}

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let mut findings = Vec::new();

    for stmt in statements {
        // Only check ALTER TABLE … ADD COLUMN and ALTER COLUMN SET DEFAULT.
        // CREATE TABLE is intentionally skipped — no existing rows means no rewrite.
        if let IrNode::AlterTable(at) = &stmt.node {
            // Skip tables created in this changeset — no existing rows to rewrite.
            let table_key = at.name.relation();
            if ctx.tables_created_in_change.contains(table_key) {
                continue;
            }

            for action in &at.actions {
                match action {
                    AlterTableAction::AddColumn(col) => {
                        if let Some(finding) =
                            check_column(col, &at.name, &rule, ctx.file, &stmt.span)
                        {
                            findings.push(finding);
                        }
                    }
                    AlterTableAction::SetDefault {
                        column_name,
                        default_expr,
                    } => {
                        if let Some(finding) = check_set_default(
                            column_name,
                            default_expr,
                            &at.name,
                            &rule,
                            ctx.file,
                            &stmt.span,
                        ) {
                            findings.push(finding);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    findings
}

/// The function a finding on `default_expr` names, among every function the
/// expression calls, at any depth: the first one known to be volatile, or
/// else the first one of unknown volatility. `None` when the expression
/// calls no function, or only functions known to be stable or immutable.
fn function_to_report(default_expr: &DefaultExpr) -> Option<&str> {
    let function_names = default_expr.function_names();
    let volatility_is =
        |name: &str, wanted: Option<FnVolatility>| fn_volatility::lookup(name) == wanted;
    function_names
        .iter()
        .find(|name| volatility_is(name, Some(FnVolatility::Volatile)))
        .or_else(|| function_names.iter().find(|name| volatility_is(name, None)))
        .copied()
}

/// Check a single column definition for a volatile default.
fn check_column(
    col: &ColumnDef,
    table_name: &ResolvedName,
    rule: &impl Rule,
    file: &Path,
    span: &SourceSpan,
) -> Option<Finding> {
    let default_expr = col.default_expr.as_ref()?;
    let func_name = function_to_report(default_expr)?;

    match fn_volatility::lookup(func_name) {
        Some(FnVolatility::Stable | FnVolatility::Immutable) => None,
        Some(FnVolatility::Volatile) if is_sequence_default(default_expr) => Some(Finding::new(
            rule.id(),
            Severity::Minor,
            format!(
                "Column '{col}' on '{table}' uses a sequence default (serial/bigserial). \
                 This is standard usage — suppress if intentional. Note: on ADD COLUMN \
                 to an existing table, this is volatile and forces a table rewrite.",
                col = col.name,
                table = table_name.display_name(),
            ),
            file,
            span,
        )),
        Some(FnVolatility::Volatile) => Some(Finding::new(
            rule.id(),
            Severity::Minor,
            format!(
                "Column '{col}' on '{table}' uses '{fn_name}()' as default (known volatile). \
                 Unlike non-volatile defaults, this forces a full table rewrite under an \
                 ACCESS EXCLUSIVE lock \u{2014} every existing row must be physically updated \
                 with a computed value. For large tables, this causes extended downtime. \
                 Consider adding the column without a default, then backfilling with \
                 batched UPDATEs.",
                col = col.name,
                table = table_name.display_name(),
                fn_name = func_name,
            ),
            file,
            span,
        )),
        None => Some(Finding::new(
            rule.id(),
            Severity::Info,
            format!(
                "Column '{col}' on '{table}' uses function '{fn_name}()' as default. \
                 If this function is volatile (the default for user-defined functions), \
                 it forces a full table rewrite under an ACCESS EXCLUSIVE lock instead \
                 of a cheap catalog-only change. Verify the function's volatility classification.",
                col = col.name,
                table = table_name.display_name(),
                fn_name = func_name,
            ),
            file,
            span,
        )),
    }
}

/// Check a `SET DEFAULT` action for a volatile function default.
///
/// Unlike `ADD COLUMN`, `SET DEFAULT` does NOT cause a table rewrite — it only
/// changes the catalog entry for future inserts. However, volatile defaults on
/// `SET DEFAULT` are unusual and may indicate the developer expects existing rows
/// to be backfilled (they won't be). Emits INFO severity.
fn check_set_default(
    column_name: &str,
    default_expr: &DefaultExpr,
    table_name: &ResolvedName,
    rule: &impl Rule,
    file: &Path,
    span: &SourceSpan,
) -> Option<Finding> {
    let func_name = function_to_report(default_expr)?;

    match fn_volatility::lookup(func_name) {
        Some(FnVolatility::Stable | FnVolatility::Immutable) => None,
        Some(FnVolatility::Volatile) if is_sequence_default(default_expr) => Some(Finding::new(
            rule.id(),
            Severity::Info,
            format!(
                "SET DEFAULT 'nextval()' on column '{col}' of '{table}' (serial/bigserial). \
                 This is standard usage — suppress if intentional. Note: SET DEFAULT only \
                 affects future INSERTs — existing rows are NOT backfilled.",
                col = column_name,
                table = table_name.display_name(),
            ),
            file,
            span,
        )),
        Some(FnVolatility::Volatile) => Some(Finding::new(
            rule.id(),
            Severity::Info,
            format!(
                "SET DEFAULT '{fn_name}()' on column '{col}' of '{table}' (known volatile). \
                 Note: SET DEFAULT only affects future INSERTs — existing rows are NOT \
                 backfilled. If you need to populate existing rows, use a batched UPDATE.",
                fn_name = func_name,
                col = column_name,
                table = table_name.display_name(),
            ),
            file,
            span,
        )),
        None => Some(Finding::new(
            rule.id(),
            Severity::Info,
            format!(
                "SET DEFAULT '{fn_name}()' on column '{col}' of '{table}' uses a function \
                 default. If this function is volatile, note that SET DEFAULT only affects \
                 future INSERTs — existing rows are NOT backfilled.",
                fn_name = func_name,
                col = column_name,
                table = table_name.display_name(),
            ),
            file,
            span,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::catalog::builder::CatalogBuilder;
    use crate::parser::ir::*;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{lint_ctx, located, normalized};
    use rstest::rstest;

    fn col_with_default(name: &str, default: DefaultExpr) -> ColumnDef {
        ColumnDef::test(name, "timestamptz").with_default(default)
    }

    fn findings_on_existing_orders(sql: &str) -> Vec<Finding> {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "int", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");
        RuleId::Pgm006.check(&normalized(parse_sql(sql)), &ctx)
    }

    #[rstest]
    #[case::operator_expression("double precision DEFAULT (random() * 10)", "random")]
    #[case::argument_of_an_immutable_call("text DEFAULT md5(random()::text)", "random")]
    #[case::cast_of_a_call("text DEFAULT gen_random_uuid()::text", "gen_random_uuid")]
    #[case::coalesce(
        "timestamptz DEFAULT COALESCE(NULL, clock_timestamp())",
        "clock_timestamp"
    )]
    #[case::case_branch(
        "double precision DEFAULT CASE WHEN true THEN random() ELSE 0 END",
        "random"
    )]
    #[case::array_element("double precision[] DEFAULT ARRAY[random()]", "random")]
    #[case::boolean_expression("boolean DEFAULT (true AND NOT (random() > 0.5))", "random")]
    #[case::is_null_test("boolean DEFAULT (random() IS NULL)", "random")]
    #[case::greatest("double precision DEFAULT GREATEST(0.5, random())", "random")]
    #[case::least("double precision DEFAULT LEAST(0.5, random())", "random")]
    #[case::cast_of_a_call_inside_a_call(
        "text DEFAULT md5(clock_timestamp()::text)",
        "clock_timestamp"
    )]
    #[case::sequence_value_inside_an_expression("text DEFAULT 'x' || nextval('s')", "nextval")]
    #[case::volatile_named_before_an_unknown_function(
        "text DEFAULT my_func(1) || md5(random()::text)",
        "random"
    )]
    fn volatile_call_inside_a_default_expression_is_reported_as_known_volatile(
        #[case] column_type_and_default: &str,
        #[case] function: &str,
    ) {
        let findings = findings_on_existing_orders(&format!(
            "ALTER TABLE orders ADD COLUMN c {column_type_and_default};"
        ));

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Minor);
        assert!(
            findings[0].message.starts_with(&format!(
                "Column 'c' on 'orders' uses '{function}()' as default (known volatile)."
            )),
            "got {}",
            findings[0].message
        );
    }

    #[rstest]
    #[case::stable_call_in_an_operator_expression("timestamptz DEFAULT (now() + interval '1 day')")]
    #[case::immutable_call_of_a_stable_call("text DEFAULT upper(to_char(now(), 'YYYY'))")]
    #[case::cast_of_a_stable_call("date DEFAULT now()::date")]
    #[case::operator_expression_without_a_call("int DEFAULT (1 + 2)")]
    #[case::sql_value_function("timestamptz DEFAULT CURRENT_TIMESTAMP")]
    fn default_expression_without_a_volatile_or_unknown_call_is_not_reported(
        #[case] column_type_and_default: &str,
    ) {
        let findings = findings_on_existing_orders(&format!(
            "ALTER TABLE orders ADD COLUMN c {column_type_and_default};"
        ));
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn unknown_function_inside_a_default_expression_is_reported_as_info() {
        let findings = findings_on_existing_orders(
            "ALTER TABLE orders ADD COLUMN c int DEFAULT (my_func() + 1);",
        );

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Info);
        assert!(
            findings[0]
                .message
                .starts_with("Column 'c' on 'orders' uses function 'my_func()' as default."),
            "got {}",
            findings[0].message
        );
    }

    #[rstest]
    #[case::plain("bigint DEFAULT nextval('s')")]
    #[case::regclass_argument("bigint DEFAULT nextval('s'::regclass)")]
    #[case::cast_to_the_column_type("int DEFAULT nextval('s')::int")]
    #[case::cast_function_syntax("int DEFAULT CAST(nextval('s') AS int)")]
    fn default_that_is_exactly_a_nextval_call_gets_the_sequence_message(
        #[case] column_type_and_default: &str,
    ) {
        let findings = findings_on_existing_orders(&format!(
            "ALTER TABLE orders ADD COLUMN c {column_type_and_default};"
        ));

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Minor);
        assert!(
            findings[0]
                .message
                .starts_with("Column 'c' on 'orders' uses a sequence default (serial/bigserial)."),
            "got {}",
            findings[0].message
        );
    }

    #[rstest]
    #[case::plain(
        "nextval('s')",
        "SET DEFAULT 'nextval()' on column 'id' of 'orders' (serial/bigserial)."
    )]
    #[case::cast(
        "nextval('s')::int",
        "SET DEFAULT 'nextval()' on column 'id' of 'orders' (serial/bigserial)."
    )]
    #[case::arithmetic_on_the_sequence_value(
        "nextval('s') + 1",
        "SET DEFAULT 'nextval()' on column 'id' of 'orders' (known volatile)."
    )]
    fn set_default_gets_the_sequence_message_only_for_exactly_a_nextval_call(
        #[case] default: &str,
        #[case] message_start: &str,
    ) {
        let findings = findings_on_existing_orders(&format!(
            "ALTER TABLE orders ALTER COLUMN id SET DEFAULT {default};"
        ));

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Info);
        assert!(
            findings[0].message.starts_with(message_start),
            "got {}",
            findings[0].message
        );
    }

    #[test]
    fn set_default_with_a_volatile_call_inside_an_expression_is_reported_as_info() {
        let findings = findings_on_existing_orders(
            "ALTER TABLE orders ALTER COLUMN id SET DEFAULT (random() * 10)::int;",
        );

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Info);
        assert!(
            findings[0]
                .message
                .starts_with("SET DEFAULT 'random()' on column 'id' of 'orders' (known volatile)."),
            "got {}",
            findings[0].message
        );
    }

    #[test]
    fn test_now_default_no_finding() {
        // now() is STABLE in PostgreSQL — evaluated once at ALTER TABLE time.
        // No table rewrite occurs on PG 11+, so no finding should be emitted.
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "int", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::AddColumn(col_with_default(
                "created_at",
                DefaultExpr::FunctionCall {
                    name: "now".to_string(),
                    args: vec![],
                },
            ))],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "now() is STABLE, should not trigger PGM006"
        );
    }

    #[test]
    fn test_clock_timestamp_fires_warning() {
        // clock_timestamp() is truly volatile — changes between calls.
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "int", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::AddColumn(col_with_default(
                "created_at",
                DefaultExpr::FunctionCall {
                    name: "clock_timestamp".to_string(),
                    args: vec![],
                },
            ))],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "clock_timestamp is volatile");
        assert_eq!(findings[0].severity, Severity::Minor);
    }

    #[test]
    fn test_create_table_with_volatile_default_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("tokens")).with_columns(vec![
                col_with_default(
                    "id",
                    DefaultExpr::FunctionCall {
                        name: "gen_random_uuid".to_string(),
                        args: vec![],
                    },
                ),
            ]),
        ))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "CREATE TABLE should not trigger PGM006"
        );
    }

    #[test]
    fn test_add_column_on_new_in_same_changeset_table_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", created: ["orders"]);

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::AddColumn(col_with_default(
                "created_at",
                DefaultExpr::FunctionCall {
                    name: "now".to_string(),
                    args: vec![],
                },
            ))],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "ADD COLUMN on table created in same changeset should not trigger PGM006"
        );
    }

    #[test]
    fn test_literal_default_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::AddColumn(
                ColumnDef::test("status", "text")
                    .with_default(DefaultExpr::Literal("active".to_string())),
            )],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_unknown_function_fires_info() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::AddColumn(col_with_default(
                "computed",
                DefaultExpr::FunctionCall {
                    name: "my_custom_func".to_string(),
                    args: vec![],
                },
            ))],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_nextval_fires_warning() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::AddColumn(col_with_default(
                "id",
                DefaultExpr::FunctionCall {
                    name: "nextval".to_string(),
                    args: vec!["orders_id_seq".to_string()],
                },
            ))],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_no_default_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::AddColumn(ColumnDef::test("note", "text"))],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_mixed_case_stable_no_finding() {
        // Verify case-insensitive matching: "NOW" should be classified as STABLE.
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "int", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::AddColumn(col_with_default(
                "created_at",
                DefaultExpr::FunctionCall {
                    name: "NOW".to_string(),
                    args: vec![],
                },
            ))],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "NOW (uppercase) is STABLE, should not trigger PGM006"
        );
    }

    #[test]
    fn test_mixed_case_volatile_fires_warning() {
        // Verify case-insensitive matching: "Gen_Random_Uuid" should be KnownVolatile.
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "int", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::AddColumn(col_with_default(
                "token",
                DefaultExpr::FunctionCall {
                    name: "Gen_Random_Uuid".to_string(),
                    args: vec![],
                },
            ))],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "Gen_Random_Uuid (mixed case) is volatile"
        );
        assert_eq!(findings[0].severity, Severity::Minor);
    }

    #[test]
    fn test_txid_current_is_stable_no_finding() {
        // txid_current() is STABLE in PostgreSQL (provolatile = 's').
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "int", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::AddColumn(col_with_default(
                "txid",
                DefaultExpr::FunctionCall {
                    name: "txid_current".to_string(),
                    args: vec![],
                },
            ))],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "txid_current() is STABLE, should not trigger PGM006"
        );
    }

    #[test]
    fn test_set_default_volatile_fires_info() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "int", false).column("token", "uuid", true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::SetDefault {
                column_name: "token".to_string(),
                default_expr: DefaultExpr::FunctionCall {
                    name: "gen_random_uuid".to_string(),
                    args: vec![],
                },
            }],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "volatile SET DEFAULT should fire");
        assert_eq!(findings[0].severity, Severity::Info);
        assert!(findings[0].message.contains("NOT backfilled"));
    }

    #[test]
    fn test_set_default_stable_no_finding() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "int", false)
                    .column("created_at", "timestamptz", true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::SetDefault {
                column_name: "created_at".to_string(),
                default_expr: DefaultExpr::FunctionCall {
                    name: "now".to_string(),
                    args: vec![],
                },
            }],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "now() is STABLE, SET DEFAULT should not trigger PGM006"
        );
    }

    #[test]
    fn test_set_default_literal_no_finding() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "int", false).column("status", "text", true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::SetDefault {
                column_name: "status".to_string(),
                default_expr: DefaultExpr::Literal("active".to_string()),
            }],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        assert!(findings.is_empty(), "Literal SET DEFAULT should not fire");
    }

    #[test]
    fn test_set_default_nextval_fires_info() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "int", false).column("seq_col", "int", true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::SetDefault {
                column_name: "seq_col".to_string(),
                default_expr: DefaultExpr::FunctionCall {
                    name: "nextval".to_string(),
                    args: vec!["orders_seq_col_seq".to_string()],
                },
            }],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "nextval SET DEFAULT should fire");
        assert_eq!(findings[0].severity, Severity::Info);
        assert!(findings[0].message.contains("serial/bigserial"));
        assert!(findings[0].message.contains("NOT backfilled"));
    }

    #[test]
    fn test_set_default_unknown_function_fires_info() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "int", false)
                    .column("computed", "text", true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::SetDefault {
                column_name: "computed".to_string(),
                default_expr: DefaultExpr::FunctionCall {
                    name: "my_custom_func".to_string(),
                    args: vec![],
                },
            }],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        assert_eq!(
            findings.len(),
            1,
            "unknown function SET DEFAULT should fire"
        );
        assert_eq!(findings[0].severity, Severity::Info);
        assert!(findings[0].message.contains("NOT backfilled"));
    }

    #[test]
    fn test_set_default_on_new_table_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", created: ["orders"]);

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::SetDefault {
                column_name: "token".to_string(),
                default_expr: DefaultExpr::FunctionCall {
                    name: "gen_random_uuid".to_string(),
                    args: vec![],
                },
            }],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "SET DEFAULT on table created in same changeset should not fire"
        );
    }
}
