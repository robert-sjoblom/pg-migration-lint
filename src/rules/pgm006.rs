#![doc = include_str!("docs/pgm006.md")]

use crate::catalog::Catalog;
use crate::catalog::replay::map_with_index_and_state_before_if_needed;
use crate::names::ResolvedName;
use crate::parser::ir::{
    AlterTable, AlterTableAction, ColumnDef, DefaultExpr, GeneratedColumn, IrNode, Located,
    SourceSpan,
};
use crate::rules::fn_volatility::{self, FnVolatility};
use crate::rules::{Finding, LintContext, Rule, Severity, TableBeforeUnit};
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
    map_with_index_and_state_before_if_needed(
        ctx.catalog_before,
        statements,
        has_set_expression,
        |catalog_before_statement, index, stmt| {
            let IrNode::AlterTable(at) = &stmt.node else {
                return Vec::new();
            };
            let table = ctx.table_before_unit(index, at.name.relation());
            // PG rejects a statement on a name whose table an earlier
            // statement of the unit renamed away or dropped.
            let names_no_table_of_the_unit =
                ctx.name_before_unit(index, at.name.relation()).is_none();
            if matches!(table, TableBeforeUnit::CreatedInChange) || names_no_table_of_the_unit {
                return Vec::new();
            }
            at.actions
                .iter()
                .filter_map(|action| match action {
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
                    AlterTableAction::SetExpression { column_name } => check_set_expression(
                        column_name,
                        at,
                        catalog_before_statement,
                        &rule,
                        ctx.file,
                        &stmt.span,
                    ),
                    _ => None,
                })
                .map(|finding| ctx.with_unseen_table_note(&at.name, finding))
                .collect()
        },
    )
    .into_iter()
    .flatten()
    .collect()
}

fn has_set_expression(node: &IrNode) -> bool {
    matches!(node, IrNode::AlterTable(at) if at.actions.iter().any(|action| {
        matches!(action, AlterTableAction::SetExpression { .. })
    }))
}

/// Check `ALTER COLUMN ... SET EXPRESSION`, which rewrites the table unless
/// the column is a virtual generated column. The statement does not say
/// which kind the column is, so only a column the linter knows to be
/// virtual is let through: one that is virtual in `catalog_before_statement`
/// or that the same `ALTER TABLE` adds as virtual. A column the catalog does
/// not have, such as any column of an unseen table, is reported.
///
/// With `ONLY` on a partitioned table the statement changes the parent's
/// expression and no partition, so nothing is rewritten. It is still
/// reported when an index of the table depends on the column
/// (`IndexState::depends_on_column`), because the statement then leaves
/// that index unreadable on the existing partitions
/// (`verify/tests/rewrites/pgm006_set_expression_rewrite.sql`).
fn check_set_expression(
    column_name: &str,
    alter_table: &AlterTable,
    catalog_before_statement: &Catalog,
    rule: &impl Rule,
    file: &Path,
    span: &SourceSpan,
) -> Option<Finding> {
    let table = catalog_before_statement.get_table(alter_table.name.relation());
    let column_before_statement = table.and_then(|table| table.get_column(column_name));
    let added_by_statement = alter_table.actions.iter().find_map(|action| match action {
        AlterTableAction::AddColumn(col) if col.name == column_name => Some(col),
        _ => None,
    });
    let is_virtual = column_before_statement.is_some_and(|column| column.is_virtual_generated)
        || added_by_statement
            .is_some_and(|col| col.generated == Some(GeneratedColumn::VirtualExpression));
    if is_virtual {
        return None;
    }

    let col = column_name;
    let table_name = alter_table.name.display_name();

    if alter_table.only
        && let Some(partitioned) = table.filter(|table| table.is_partitioned)
    {
        if partitioned
            .indexes_depending_on_column(column_name)
            .is_empty()
        {
            return None;
        }
        return Some(rule.make_finding(
            format!(
                "SET EXPRESSION with ONLY on stored generated column '{col}' of partitioned \
                 table '{table_name}', which has an index that involves the column, leaves \
                 that index unreadable on every existing partition. With a btree index, \
                 reads and writes on such a partition then fail, plain SELECTs included, \
                 until the partition's index is rebuilt with REINDEX. No data is lost. This \
                 is a PostgreSQL defect, measured on PostgreSQL 17 to 19. With ONLY the \
                 statement changes the expression of the parent alone and rewrites nothing: \
                 existing partitions keep the old expression. Drop the index, or the \
                 constraint it belongs to, first, or change the expression without ONLY, \
                 which rewrites every partition under an ACCESS EXCLUSIVE lock.",
            ),
            file,
            span,
        ));
    }

    const REWRITE_AND_FIX: &str = "rewrites the whole table under an ACCESS EXCLUSIVE lock, \
         which blocks all reads and writes until it finishes: the new expression is computed \
         and stored for every existing row. To avoid the rewrite, add a plain column, backfill \
         the existing rows with batched UPDATEs, keep it up to date with a trigger or in the \
         application, then drop the generated column and rename the new one in its place.";

    let message = if column_before_statement.is_some() || added_by_statement.is_some() {
        format!(
            "SET EXPRESSION on stored generated column '{col}' of '{table_name}' \
             {REWRITE_AND_FIX} A VIRTUAL generated column (PostgreSQL 18 or later) is computed \
             when it is read, and SET EXPRESSION on one rewrites nothing."
        )
    } else {
        format!(
            "SET EXPRESSION on column '{col}' of '{table_name}', unless it is a virtual \
             generated column, {REWRITE_AND_FIX} The linter has not seen '{col}' created, so \
             it cannot tell whether the column is stored or virtual (PostgreSQL 18 or later): \
             SET EXPRESSION on a virtual generated column rewrites nothing."
        )
    };
    Some(rule.make_finding(message, file, span))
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
    #[case::serial2("serial2")]
    #[case::serial4("serial4")]
    #[case::serial8("serial8")]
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

    const ORDERS_WITH_GENERATED_COLUMNS: &str = "CREATE TABLE orders (\
         id bigint PRIMARY KEY, \
         total int, \
         stored_total int GENERATED ALWAYS AS (total * 2) STORED, \
         virtual_total int GENERATED ALWAYS AS (total * 2) VIRTUAL, \
         unmarked_total int GENERATED ALWAYS AS (total * 2));";

    const SET_EXPRESSION_MESSAGE_START: &str = "SET EXPRESSION on stored generated column";

    #[test]
    fn test_set_expression_on_stored_generated_column_of_existing_table_is_critical() {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_WITH_GENERATED_COLUMNS,
            "ALTER TABLE orders ALTER COLUMN stored_total SET EXPRESSION AS (total * 3);",
        );
        insta::assert_yaml_snapshot!(findings);
    }

    #[rstest]
    #[case::virtual_keyword("virtual_total")]
    #[case::no_storage_keyword("unmarked_total")]
    fn test_set_expression_on_virtual_generated_column_no_finding(#[case] column: &str) {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_WITH_GENERATED_COLUMNS,
            &format!("ALTER TABLE orders ALTER COLUMN {column} SET EXPRESSION AS (total * 3);"),
        );
        assert!(findings.is_empty(), "got {findings:?}");
    }

    fn set_expression_on_orders(column: &str) -> Vec<Located<IrNode>> {
        vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::SetExpression {
                column_name: column.to_string(),
            }],
        }))]
    }

    #[test]
    fn test_set_expression_on_column_the_catalog_does_not_know_as_virtual_is_critical() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("total", "int", true)
                    .column("doubled", "int", true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let findings = RuleId::Pgm006.check(&set_expression_on_orders("doubled"), &ctx);

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Critical);
        assert!(
            findings[0]
                .message
                .starts_with("SET EXPRESSION on stored generated column 'doubled' of 'orders'"),
            "got {}",
            findings[0].message
        );
    }

    #[test]
    fn test_set_expression_on_virtual_column_in_built_catalog_no_finding() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("total", "int", true)
                    .virtual_generated_column("doubled", "int");
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let findings = RuleId::Pgm006.check(&set_expression_on_orders("doubled"), &ctx);

        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn test_set_expression_on_table_created_in_same_change_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", created: ["orders"]);

        let findings = RuleId::Pgm006.check(&set_expression_on_orders("doubled"), &ctx);

        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn test_set_expression_on_stored_column_of_new_table_no_finding() {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            "CREATE TABLE events (id bigint, doubled bigint GENERATED ALWAYS AS (id * 2) STORED); \
             ALTER TABLE events ALTER COLUMN doubled SET EXPRESSION AS (id * 3);",
        );
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[rstest]
    #[case::without_column_keyword(
        "ALTER TABLE orders ALTER stored_total SET EXPRESSION AS (total * 3);"
    )]
    #[case::only(
        "ALTER TABLE ONLY orders ALTER COLUMN stored_total SET EXPRESSION AS (total * 3);"
    )]
    fn test_set_expression_on_stored_column_is_critical_however_it_is_written(
        #[case] change: &str,
    ) {
        let findings = findings_for_change(RuleId::Pgm006, ORDERS_WITH_GENERATED_COLUMNS, change);

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Critical);
        assert!(
            findings[0]
                .message
                .starts_with(SET_EXPRESSION_MESSAGE_START),
            "got {}",
            findings[0].message
        );
    }

    #[test]
    fn test_set_expression_on_unseen_table_gets_the_unseen_table_note() {
        let messages = messages_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            "ALTER TABLE legacy ALTER COLUMN doubled SET EXPRESSION AS (total * 3);",
        );

        assert_eq!(messages.len(), 1, "got {messages:?}");
        assert!(
            messages[0].starts_with("SET EXPRESSION on column 'doubled' of 'legacy'")
                && messages[0].ends_with(
                    "The linter has not seen 'legacy' created in the migration history: \
                     it assumes the table exists and knows nothing else about it."
                ),
            "got {}",
            messages[0]
        );
    }

    #[rstest]
    #[case::added_by_an_earlier_statement(
        "ALTER TABLE orders ADD COLUMN tripled int GENERATED ALWAYS AS (total * 3) VIRTUAL; \
         ALTER TABLE orders ALTER COLUMN tripled SET EXPRESSION AS (total * 4);"
    )]
    #[case::added_by_the_same_statement(
        "ALTER TABLE orders \
             ADD COLUMN tripled int GENERATED ALWAYS AS (total * 3) VIRTUAL, \
             ALTER COLUMN tripled SET EXPRESSION AS (total * 4);"
    )]
    #[case::renamed_by_an_earlier_statement(
        "ALTER TABLE orders RENAME COLUMN virtual_total TO tripled; \
         ALTER TABLE orders ALTER COLUMN tripled SET EXPRESSION AS (total * 3);"
    )]
    fn test_set_expression_on_virtual_column_as_earlier_statements_leave_it_no_finding(
        #[case] change: &str,
    ) {
        let findings = findings_for_change(RuleId::Pgm006, ORDERS_WITH_GENERATED_COLUMNS, change);
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn test_set_expression_on_stored_column_that_replaced_a_virtual_one_is_critical() {
        let messages = messages_for_change(
            RuleId::Pgm006,
            ORDERS_WITH_GENERATED_COLUMNS,
            "ALTER TABLE orders DROP COLUMN virtual_total; \
             ALTER TABLE orders RENAME COLUMN stored_total TO virtual_total; \
             ALTER TABLE orders ALTER COLUMN virtual_total SET EXPRESSION AS (total * 3);",
        );

        assert_eq!(messages.len(), 1, "got {messages:?}");
        assert!(
            messages[0].starts_with(
                "SET EXPRESSION on stored generated column 'virtual_total' of 'orders'"
            ),
            "got {}",
            messages[0]
        );
    }

    #[test]
    fn test_each_set_expression_in_one_alter_table_gets_its_own_finding() {
        let messages = messages_for_change(
            RuleId::Pgm006,
            "CREATE TABLE orders (\
                 total int, \
                 doubled int GENERATED ALWAYS AS (total * 2) STORED, \
                 tripled int GENERATED ALWAYS AS (total * 3) STORED, \
                 halved int GENERATED ALWAYS AS (total / 2) VIRTUAL);",
            "ALTER TABLE orders \
                 ALTER COLUMN doubled SET EXPRESSION AS (total * 4), \
                 ALTER COLUMN halved SET EXPRESSION AS (total / 4), \
                 ALTER COLUMN tripled SET EXPRESSION AS (total * 6);",
        );

        assert_eq!(messages.len(), 2, "got {messages:?}");
        assert!(messages[0].contains("'doubled'"), "got {}", messages[0]);
        assert!(messages[1].contains("'tripled'"), "got {}", messages[1]);
    }

    #[test]
    fn test_set_expression_on_stored_column_beside_an_added_virtual_column_is_critical() {
        let messages = messages_for_change(
            RuleId::Pgm006,
            ORDERS_WITH_GENERATED_COLUMNS,
            "ALTER TABLE orders \
                 ADD COLUMN v int GENERATED ALWAYS AS (total) VIRTUAL, \
                 ALTER COLUMN stored_total SET EXPRESSION AS (total * 3);",
        );

        assert_eq!(messages.len(), 1, "got {messages:?}");
        assert!(
            messages[0].starts_with(
                "SET EXPRESSION on stored generated column 'stored_total' of 'orders'"
            ),
            "got {}",
            messages[0]
        );
    }

    const PARTITIONED_EVENTS: &str = "CREATE TABLE events (\
             id bigint, \
             total int, \
             doubled int GENERATED ALWAYS AS (total * 2) STORED) \
         PARTITION BY RANGE (id); \
         CREATE TABLE events_1 PARTITION OF events FOR VALUES FROM (0) TO (1000);";

    #[test]
    fn test_set_expression_with_only_on_partitioned_table_rewrites_nothing_no_finding() {
        let findings = findings_for_change(
            RuleId::Pgm006,
            &format!("{PARTITIONED_EVENTS} CREATE INDEX events_total_idx ON events (total);"),
            "ALTER TABLE ONLY events ALTER COLUMN doubled SET EXPRESSION AS (total * 3);",
        );
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[rstest]
    #[case::partitioned_table_without_only(
        "ALTER TABLE events ALTER COLUMN doubled SET EXPRESSION AS (total * 3);"
    )]
    #[case::partition_with_only(
        "ALTER TABLE ONLY events_1 ALTER COLUMN doubled SET EXPRESSION AS (total * 3);"
    )]
    #[case::plain_table_with_only(
        "ALTER TABLE ONLY orders ALTER COLUMN stored_total SET EXPRESSION AS (total * 3);"
    )]
    fn test_set_expression_that_rewrites_existing_rows_gets_the_rewrite_message(
        #[case] change: &str,
    ) {
        let messages = messages_for_change(
            RuleId::Pgm006,
            &format!("{ORDERS_WITH_GENERATED_COLUMNS} {PARTITIONED_EVENTS}"),
            change,
        );

        assert_eq!(messages.len(), 1, "got {messages:?}");
        assert!(
            messages[0].starts_with(SET_EXPRESSION_MESSAGE_START)
                && messages[0].contains("rewrites the whole table"),
            "got {}",
            messages[0]
        );
    }

    #[rstest]
    #[case::unseen_table(
        "ALTER TABLE ONLY legacy ALTER COLUMN doubled SET EXPRESSION AS (total * 3);"
    )]
    #[case::column_missing_from_the_catalog(
        "ALTER TABLE orders ALTER COLUMN missing SET EXPRESSION AS (total * 3);"
    )]
    fn test_set_expression_on_column_the_linter_has_not_seen_says_it_cannot_tell_its_kind(
        #[case] change: &str,
    ) {
        let messages = messages_for_change(RuleId::Pgm006, ORDERS_WITH_GENERATED_COLUMNS, change);

        assert_eq!(messages.len(), 1, "got {messages:?}");
        assert!(
            messages[0].starts_with("SET EXPRESSION on column '")
                && messages[0].contains("unless it is a virtual generated column"),
            "got {}",
            messages[0]
        );
    }

    #[test]
    fn test_set_expression_on_unseen_column_of_existing_table_snapshot() {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_WITH_GENERATED_COLUMNS,
            "ALTER TABLE orders ALTER COLUMN missing SET EXPRESSION AS (total * 3);",
        );
        insta::assert_yaml_snapshot!(findings);
    }

    #[rstest]
    #[case::plain_index("CREATE INDEX events_doubled_idx ON events (doubled);")]
    #[case::expression_index("CREATE INDEX events_doubled_idx ON events ((doubled + 1));")]
    #[case::unique_constraint("ALTER TABLE events ADD CONSTRAINT events_key UNIQUE (id, doubled);")]
    #[case::primary_key("ALTER TABLE events ADD PRIMARY KEY (id, doubled);")]
    #[case::include_column("CREATE INDEX events_total_idx ON events (total) INCLUDE (doubled);")]
    #[case::partial_index_predicate(
        "CREATE INDEX events_total_idx ON events (total) WHERE doubled > 0;"
    )]
    fn test_set_expression_with_only_on_partitioned_table_with_index_on_the_column_is_critical(
        #[case] index: &str,
    ) {
        let findings = findings_for_change(
            RuleId::Pgm006,
            &format!("{PARTITIONED_EVENTS} {index}"),
            "ALTER TABLE ONLY events ALTER COLUMN doubled SET EXPRESSION AS (total * 3);",
        );

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Critical);
        assert!(
            findings[0].message.starts_with(
                "SET EXPRESSION with ONLY on stored generated column 'doubled' of partitioned \
                 table 'events'"
            ) && !findings[0].message.contains("rewrites the whole table"),
            "got {}",
            findings[0].message
        );
    }

    #[rstest]
    #[case::other_column_in_predicate(
        "CREATE INDEX events_total_idx ON events (total) WHERE total > 0;"
    )]
    #[case::column_name_only_in_a_string_literal(
        "CREATE INDEX events_total_idx ON events (total) WHERE total::text <> 'doubled';"
    )]
    #[case::other_column_included("CREATE INDEX events_id_idx ON events (id) INCLUDE (total);")]
    fn test_set_expression_with_only_on_partitioned_table_with_index_not_on_the_column_no_finding(
        #[case] index: &str,
    ) {
        let findings = findings_for_change(
            RuleId::Pgm006,
            &format!("{PARTITIONED_EVENTS} {index}"),
            "ALTER TABLE ONLY events ALTER COLUMN doubled SET EXPRESSION AS (total * 3);",
        );
        assert!(findings.is_empty(), "got {findings:?}");
    }

    const SET_EXPRESSION_ONLY_ON_EVENTS: &str =
        "ALTER TABLE ONLY events ALTER COLUMN doubled SET EXPRESSION AS (total * 3);";
    const INDEX_ON_DOUBLED: &str = "CREATE INDEX events_doubled_idx ON events (doubled);";

    #[rstest]
    #[case::renamed_in_the_history("ALTER TABLE events RENAME COLUMN old_doubled TO doubled;", "")]
    #[case::renamed_earlier_in_the_unit(
        "",
        "ALTER TABLE events RENAME COLUMN old_doubled TO doubled;"
    )]
    fn test_partial_index_predicate_follows_a_column_rename_for_set_expression_with_only(
        #[case] rename_in_history: &str,
        #[case] rename_in_change: &str,
    ) {
        let messages = messages_for_change(
            RuleId::Pgm006,
            &format!(
                "CREATE TABLE events (\
                     id bigint, \
                     total int, \
                     old_doubled int GENERATED ALWAYS AS (total * 2) STORED) \
                 PARTITION BY RANGE (id); \
                 CREATE INDEX events_total_idx ON events (total) WHERE old_doubled > 0; \
                 {rename_in_history}"
            ),
            &format!("{rename_in_change} {SET_EXPRESSION_ONLY_ON_EVENTS}"),
        );

        assert_eq!(messages.len(), 1, "got {messages:?}");
        assert!(
            messages[0].starts_with("SET EXPRESSION with ONLY on stored generated column"),
            "got {}",
            messages[0]
        );
    }

    #[test]
    fn test_index_created_earlier_in_the_unit_counts_for_set_expression_with_only() {
        let messages = messages_for_change(
            RuleId::Pgm006,
            PARTITIONED_EVENTS,
            &format!("{INDEX_ON_DOUBLED} {SET_EXPRESSION_ONLY_ON_EVENTS}"),
        );

        assert_eq!(messages.len(), 1, "got {messages:?}");
        assert!(
            messages[0].starts_with("SET EXPRESSION with ONLY on stored generated column"),
            "got {}",
            messages[0]
        );
    }

    #[test]
    fn test_index_dropped_earlier_in_the_unit_does_not_count_for_set_expression_with_only() {
        let findings = findings_for_change(
            RuleId::Pgm006,
            &format!("{PARTITIONED_EVENTS} {INDEX_ON_DOUBLED}"),
            &format!("DROP INDEX events_doubled_idx; {SET_EXPRESSION_ONLY_ON_EVENTS}"),
        );
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn test_index_created_later_in_the_unit_does_not_count_for_set_expression_with_only() {
        let findings = findings_for_change(
            RuleId::Pgm006,
            PARTITIONED_EVENTS,
            &format!("{SET_EXPRESSION_ONLY_ON_EVENTS} {INDEX_ON_DOUBLED}"),
        );
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn test_set_expression_on_stored_column_added_by_the_same_statement_gets_the_stored_wording() {
        let messages = messages_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            "ALTER TABLE orders \
                 ADD COLUMN doubled int GENERATED ALWAYS AS (total * 2) STORED, \
                 ALTER COLUMN doubled SET EXPRESSION AS (total * 3);",
        );

        assert_eq!(messages.len(), 2, "got {messages:?}");
        assert!(
            messages[0].starts_with("Adding stored generated column 'doubled' to 'orders'"),
            "got {}",
            messages[0]
        );
        assert!(
            messages[1]
                .starts_with("SET EXPRESSION on stored generated column 'doubled' of 'orders'"),
            "got {}",
            messages[1]
        );
    }

    #[test]
    fn test_set_expression_with_only_on_partitioned_table_with_index_on_the_column_snapshot() {
        let findings = findings_for_change(
            RuleId::Pgm006,
            &format!("{PARTITIONED_EVENTS} CREATE INDEX events_doubled_idx ON events (doubled);"),
            "ALTER TABLE ONLY events ALTER COLUMN doubled SET EXPRESSION AS (total * 3);",
        );
        insta::assert_yaml_snapshot!(findings);
    }

    #[rstest]
    #[case::drop_expression("ALTER TABLE orders ALTER COLUMN stored_total DROP EXPRESSION;")]
    #[case::drop_expression_if_exists(
        "ALTER TABLE orders ALTER COLUMN stored_total DROP EXPRESSION IF EXISTS;"
    )]
    fn test_drop_expression_rewrites_nothing_no_finding(#[case] change: &str) {
        let findings = findings_for_change(RuleId::Pgm006, ORDERS_WITH_GENERATED_COLUMNS, change);
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn test_set_expression_on_schema_qualified_table_is_named_with_its_schema() {
        let messages = messages_for_change(
            RuleId::Pgm006,
            "CREATE SCHEMA audit; \
             CREATE TABLE audit.events (id bigint, doubled bigint GENERATED ALWAYS AS (id * 2) STORED);",
            "ALTER TABLE audit.events ALTER COLUMN doubled SET EXPRESSION AS (id * 3);",
        );

        assert_eq!(messages.len(), 1, "got {messages:?}");
        assert!(
            messages[0].starts_with(
                "SET EXPRESSION on stored generated column 'doubled' of 'audit.events'"
            ) && !messages[0].contains("The linter has not seen"),
            "got {}",
            messages[0]
        );
    }
}
