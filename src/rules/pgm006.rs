#![doc = include_str!("docs/pgm006.md")]

use crate::names::ResolvedName;
use crate::parser::ir::{
    AlterTableAction, ColumnDef, DefaultExpr, GeneratedColumn, IrNode, Located, SourceSpan,
};
use crate::rules::fn_volatility::{self, FnVolatility};
use crate::rules::{Finding, LintContext, Rule, Severity};
use std::path::Path;

pub(super) const DESCRIPTION: &str =
    "Volatile default, identity or stored generated column on existing table";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm006.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Critical;

/// Returns true if the function name is `nextval` (case-insensitive).
/// A sequence default gets a message that names the serial types.
fn is_nextval(func_name: &str) -> bool {
    func_name.eq_ignore_ascii_case("nextval")
}

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let mut findings = Vec::new();

    for stmt in statements {
        // CREATE TABLE is intentionally skipped: no existing rows means no rewrite.
        if let IrNode::AlterTable(at) = &stmt.node {
            // Skip tables created in this changeset — no existing rows to rewrite.
            let table_key = at.name.relation();
            if ctx.is_created_in_change(table_key) {
                continue;
            }

            for action in &at.actions {
                let finding = match action {
                    AlterTableAction::AddColumn(col) => {
                        check_column(col, &at.name, &rule, ctx.file, &stmt.span)
                    }
                    AlterTableAction::SetDefault {
                        column_name,
                        default_expr,
                    } => check_set_default(
                        column_name,
                        default_expr,
                        &at.name,
                        &rule,
                        ctx.file,
                        &stmt.span,
                    ),
                    _ => None,
                };
                if let Some(finding) = finding {
                    findings.push(ctx.with_unseen_table_note(&at.name, finding));
                }
            }
        }
    }

    findings
}

/// Check an added column for a value PostgreSQL writes to every existing
/// row: a volatile default, an identity column or a stored generated column.
fn check_column(
    col: &ColumnDef,
    table_name: &ResolvedName,
    rule: &impl Rule,
    file: &Path,
    span: &SourceSpan,
) -> Option<Finding> {
    match col.generated {
        Some(GeneratedColumn::Identity) => {
            return Some(rule.make_finding(
                format!(
                    "Adding identity column '{col}' to '{table}' rewrites the whole table \
                     under an ACCESS EXCLUSIVE lock, which blocks all reads and writes until \
                     it finishes: a sequence value is written to every existing row. To avoid \
                     the rewrite, create a sequence, add the column as a plain integer type \
                     without a default, set the default to nextval() with \
                     ALTER COLUMN ... SET DEFAULT (a catalog-only change that applies to new \
                     rows), then backfill the existing rows with batched UPDATEs. That column \
                     takes its values from the sequence, as a serial column does; it is not \
                     an identity column.",
                    col = col.name,
                    table = table_name.display_name(),
                ),
                file,
                span,
            ));
        }
        Some(GeneratedColumn::StoredExpression) => {
            return Some(rule.make_finding(
                format!(
                    "Adding stored generated column '{col}' to '{table}' rewrites the whole \
                     table under an ACCESS EXCLUSIVE lock, which blocks all reads and writes \
                     until it finishes: the expression is computed and stored for every \
                     existing row. On PostgreSQL 18 or later, a VIRTUAL generated column is \
                     computed when it is read and rewrites nothing. Otherwise add a plain \
                     column, backfill the existing rows with batched UPDATEs, and keep it up \
                     to date with a trigger or in the application.",
                    col = col.name,
                    table = table_name.display_name(),
                ),
                file,
                span,
            ));
        }
        Some(GeneratedColumn::VirtualExpression) | None => {}
    }

    let func_name = match &col.default_expr {
        Some(DefaultExpr::FunctionCall { name, .. }) => name,
        Some(DefaultExpr::Literal(_)) | Some(DefaultExpr::Other(_)) | None => return None,
    };

    match fn_volatility::lookup(func_name) {
        Some(FnVolatility::Stable | FnVolatility::Immutable) => None,
        Some(FnVolatility::Volatile) if is_nextval(func_name) => Some(rule.make_finding(
            format!(
                "Adding column '{col}' to '{table}' with a sequence default \
                 (smallserial, serial or bigserial, or nextval()) rewrites the whole table \
                 under an ACCESS EXCLUSIVE lock, which blocks all reads and writes until it \
                 finishes: a sequence value is written to every existing row. Create the \
                 sequence, add the column as a plain integer type without a default, set the \
                 default to nextval() with ALTER COLUMN ... SET DEFAULT (a catalog-only \
                 change that applies to new rows), then backfill the existing rows with \
                 batched UPDATEs.",
                col = col.name,
                table = table_name.display_name(),
            ),
            file,
            span,
        )),
        Some(FnVolatility::Volatile) => Some(rule.make_finding(
            format!(
                "Adding column '{col}' to '{table}' with the volatile default '{fn_name}()' \
                 rewrites the whole table under an ACCESS EXCLUSIVE lock, which blocks all \
                 reads and writes until it finishes: the default is computed for every \
                 existing row. Add the column without a default, set the default with \
                 ALTER COLUMN ... SET DEFAULT (a catalog-only change that applies to new \
                 rows), then backfill the existing rows with batched UPDATEs.",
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
    let func_name = match default_expr {
        DefaultExpr::FunctionCall { name, .. } => name,
        DefaultExpr::Literal(_) | DefaultExpr::Other(_) => return None,
    };

    match fn_volatility::lookup(func_name) {
        Some(FnVolatility::Stable | FnVolatility::Immutable) => None,
        Some(FnVolatility::Volatile) if is_nextval(func_name) => Some(Finding::new(
            rule.id(),
            Severity::Info,
            format!(
                "SET DEFAULT 'nextval()' on column '{col}' of '{table}' sets a sequence \
                 default. It applies to new rows only and rewrites nothing: existing rows \
                 are NOT backfilled. To populate them, use batched UPDATEs.",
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
                 Note: SET DEFAULT only affects future INSERTs; existing rows are NOT \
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
                 future INSERTs; existing rows are NOT backfilled.",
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
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{findings_for_change, lint_ctx, located, messages_for_change};
    use rstest::rstest;

    fn col_with_default(name: &str, default: DefaultExpr) -> ColumnDef {
        ColumnDef::test(name, "timestamptz").with_default(default)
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
            only: false,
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
    fn test_add_column_clock_timestamp_default_is_critical() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "int", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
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
        insta::assert_yaml_snapshot!(findings);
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

    #[rstest]
    #[case::known_volatile("gen_random_uuid", &[])]
    #[case::sequence("nextval", &["orders_position_seq"])]
    fn test_add_column_on_new_in_same_changeset_table_no_finding(
        #[case] function: &str,
        #[case] args: &[&str],
    ) {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", created: ["orders"]);

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::AddColumn(col_with_default(
                "added",
                DefaultExpr::FunctionCall {
                    name: function.to_string(),
                    args: args.iter().map(|arg| arg.to_string()).collect(),
                },
            ))],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[rstest]
    #[case::smallserial("smallserial")]
    #[case::serial("serial")]
    #[case::bigserial("bigserial")]
    fn test_add_serial_column_gets_the_sequence_message_at_critical(#[case] serial_type: &str) {
        let findings = findings_for_change(
            RuleId::Pgm006,
            "CREATE TABLE orders (id bigint PRIMARY KEY);",
            &format!("ALTER TABLE orders ADD COLUMN position {serial_type};"),
        );

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Critical);
        assert!(
            findings[0].message.contains(
                "with a sequence default (smallserial, serial or bigserial, or nextval())"
            ),
            "got {}",
            findings[0].message
        );
    }

    #[test]
    fn test_literal_default_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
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
    fn test_add_column_unknown_function_default_stays_info() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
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
    fn test_add_column_nextval_default_is_critical() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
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
            only: false,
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
            only: false,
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
    fn test_add_column_mixed_case_volatile_default_is_critical() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "int", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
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
        assert_eq!(findings[0].severity, Severity::Critical);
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
            only: false,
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
            only: false,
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
            only: false,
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
            only: false,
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
    fn test_set_default_nextval_is_info() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "int", false).column("seq_col", "int", true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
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
        insta::assert_yaml_snapshot!(findings);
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
            only: false,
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
            only: false,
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

    const ORDERS_IN_THE_HISTORY: &str = "CREATE TABLE orders (id bigint PRIMARY KEY, total int);";

    #[test]
    fn test_add_identity_column_to_existing_table_is_critical() {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            "ALTER TABLE orders ADD COLUMN seq bigint GENERATED ALWAYS AS IDENTITY;",
        );
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_add_stored_generated_column_to_existing_table_is_critical() {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            "ALTER TABLE orders ADD COLUMN total_text text GENERATED ALWAYS AS (total::text) STORED;",
        );
        insta::assert_yaml_snapshot!(findings);
    }

    #[rstest]
    #[case::always(
        "seq bigint GENERATED ALWAYS AS IDENTITY",
        "Adding identity column 'seq'"
    )]
    #[case::by_default(
        "seq bigint GENERATED BY DEFAULT AS IDENTITY",
        "Adding identity column 'seq'"
    )]
    #[case::not_null(
        "seq bigint NOT NULL GENERATED ALWAYS AS IDENTITY",
        "Adding identity column 'seq'"
    )]
    #[case::stored_not_null(
        "doubled int NOT NULL GENERATED ALWAYS AS (total * 2) STORED",
        "Adding stored generated column 'doubled'"
    )]
    fn test_add_column_that_postgres_fills_in_for_every_row_is_critical(
        #[case] column: &str,
        #[case] message_start: &str,
    ) {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            &format!("ALTER TABLE orders ADD COLUMN {column};"),
        );

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Critical);
        assert!(
            findings[0].message.starts_with(message_start),
            "got {}",
            findings[0].message
        );
    }

    #[rstest]
    #[case::virtual_keyword("ADD COLUMN doubled int GENERATED ALWAYS AS (total * 2) VIRTUAL")]
    #[case::no_storage_keyword("ADD COLUMN doubled int GENERATED ALWAYS AS (total * 2)")]
    #[case::existing_column_made_identity("ALTER COLUMN total ADD GENERATED ALWAYS AS IDENTITY")]
    fn test_generated_clause_that_rewrites_nothing_no_finding(#[case] action: &str) {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            &format!("ALTER TABLE orders {action};"),
        );
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[rstest]
    #[case::identity_added_later(
        "CREATE TABLE events (id bigint); \
         ALTER TABLE events ADD COLUMN seq bigint GENERATED ALWAYS AS IDENTITY;"
    )]
    #[case::stored_added_later(
        "CREATE TABLE events (id bigint); \
         ALTER TABLE events ADD COLUMN doubled bigint GENERATED ALWAYS AS (id * 2) STORED;"
    )]
    #[case::in_create_table(
        "CREATE TABLE events (\
             id bigint GENERATED ALWAYS AS IDENTITY, \
             doubled bigint GENERATED ALWAYS AS (id * 2) STORED);"
    )]
    fn test_identity_or_stored_generated_column_on_new_table_no_finding(#[case] change: &str) {
        let findings = findings_for_change(RuleId::Pgm006, ORDERS_IN_THE_HISTORY, change);
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn test_several_add_columns_in_one_alter_table_get_one_finding_per_rewriting_column() {
        let messages = messages_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            "ALTER TABLE orders \
                 ADD COLUMN seq bigint GENERATED ALWAYS AS IDENTITY, \
                 ADD COLUMN note text, \
                 ADD COLUMN doubled int GENERATED ALWAYS AS (total * 2) STORED, \
                 ADD COLUMN tripled int GENERATED ALWAYS AS (total * 3) VIRTUAL;",
        );

        assert_eq!(messages.len(), 2, "got {messages:?}");
        assert!(
            messages[0].starts_with("Adding identity column 'seq' to 'orders'"),
            "got {}",
            messages[0]
        );
        assert!(
            messages[1].starts_with("Adding stored generated column 'doubled' to 'orders'"),
            "got {}",
            messages[1]
        );
    }

    #[rstest]
    #[case::identity(
        "seq bigint GENERATED ALWAYS AS IDENTITY",
        "Adding identity column 'seq' to 'audit.events'"
    )]
    #[case::stored(
        "doubled bigint GENERATED ALWAYS AS (id * 2) STORED",
        "Adding stored generated column 'doubled' to 'audit.events'"
    )]
    fn test_schema_qualified_existing_table_is_named_with_its_schema(
        #[case] column: &str,
        #[case] message_start: &str,
    ) {
        let messages = messages_for_change(
            RuleId::Pgm006,
            "CREATE SCHEMA audit; CREATE TABLE audit.events (id bigint PRIMARY KEY);",
            &format!("ALTER TABLE audit.events ADD COLUMN {column};"),
        );

        assert_eq!(messages.len(), 1, "got {messages:?}");
        assert!(
            messages[0].starts_with(message_start)
                && !messages[0].contains("The linter has not seen"),
            "got {}",
            messages[0]
        );
    }

    #[test]
    fn test_add_identity_column_to_unseen_table_gets_the_unseen_table_note() {
        let messages = messages_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            "ALTER TABLE legacy ADD COLUMN seq bigint GENERATED ALWAYS AS IDENTITY;",
        );

        assert_eq!(messages.len(), 1, "got {messages:?}");
        assert!(
            messages[0].starts_with("Adding identity column 'seq' to 'legacy'")
                && messages[0].ends_with(
                    "The linter has not seen 'legacy' created in the migration history: \
                     it assumes the table exists and knows nothing else about it."
                ),
            "got {}",
            messages[0]
        );
    }
}
