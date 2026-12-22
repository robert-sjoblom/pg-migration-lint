#![doc = include_str!("docs/pgm006.md")]

use crate::catalog::Catalog;
use crate::catalog::replay::map_with_index_and_state_before_if_needed;
use crate::message::finding_message;
use crate::names::ResolvedName;
use crate::parser::ir::{
    AlterTable, AlterTableAction, ColumnDef, DefaultExpr, GeneratedColumn, IrNode, Located,
    SourceSpan,
};
use crate::rules::fn_volatility::{self, FnVolatility};
use crate::rules::listing::listed_quoted;
use crate::rules::{Finding, LintContext, Rule, Severity, TableBeforeUnit};
use std::path::Path;

pub(super) const DESCRIPTION: &str =
    "Volatile default, identity or stored generated column on existing table";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm006.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Critical;

struct ReportedCalls<'a> {
    distinct_functions_in_text_order: Vec<&'a str>,
    known_volatile: bool,
    one_function_is_the_whole_default: bool,
}

impl ReportedCalls<'_> {
    fn only_function(&self) -> Option<&str> {
        match self.distinct_functions_in_text_order.as_slice() {
            [function] => Some(function),
            _ => None,
        }
    }

    fn listed(&self) -> String {
        listed_quoted(
            self.distinct_functions_in_text_order
                .iter()
                .map(|function| format!("{function}()")),
        )
    }
}

/// One volatile call anywhere in a default makes PostgreSQL rewrite the table
/// (`verify/tests/rewrites/pgm006_volatile_default_rewrite.sql`), so the calls
/// known to be volatile are named, and those of unknown volatility only when
/// there is none.
fn calls_to_report(default_expr: &DefaultExpr) -> Option<ReportedCalls<'_>> {
    let called = default_expr.called_functions();
    let distinct_with = |volatility: Option<FnVolatility>| {
        let mut distinct: Vec<&str> = Vec::new();
        for function in &called {
            if fn_volatility::lookup(function) == volatility && !distinct.contains(function) {
                distinct.push(function);
            }
        }
        distinct
    };
    let volatile = distinct_with(Some(FnVolatility::Volatile));
    let known_volatile = !volatile.is_empty();
    let distinct_functions_in_text_order = if known_volatile {
        volatile
    } else {
        distinct_with(None)
    };
    if distinct_functions_in_text_order.is_empty() {
        return None;
    }
    Some(ReportedCalls {
        one_function_is_the_whole_default: matches!(
            (default_expr, distinct_functions_in_text_order.as_slice()),
            (DefaultExpr::FunctionCall { name, .. }, [function]) if name == function
        ),
        distinct_functions_in_text_order,
        known_volatile,
    })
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
            finding_message!(
                "`SET EXPRESSION` with `ONLY` on stored generated column '{col}' of partitioned \
                 table '{table_name}', which has an index that involves the column, leaves that \
                 index unreadable on every existing partition. With a btree index, reads and \
                 writes on such a partition then fail, plain SELECTs included, until the \
                 partition's index is rebuilt with `REINDEX`. No data is lost. This is a \
                 PostgreSQL defect, measured on PostgreSQL 17 to 19. With `ONLY` the statement \
                 changes the expression of the parent alone and rewrites nothing: existing \
                 partitions keep the old expression. Drop the index, or the constraint it belongs \
                 to, first, or change the expression without `ONLY`, which rewrites every \
                 partition under an ACCESS EXCLUSIVE lock.",
                col,
                table_name
            ),
            file,
            span,
        ));
    }

    let rewrite_and_fix = || {
        finding_message!(
            "rewrites the whole table under an ACCESS EXCLUSIVE lock, \
         which blocks all reads and writes until it finishes: the new expression is computed \
         and stored for every existing row. To avoid the rewrite, add a plain column, backfill \
         the existing rows with batched UPDATEs, keep it up to date with a trigger or in the \
         application, then drop the generated column and rename the new one in its place."
        )
    };

    let message = if column_before_statement.is_some() || added_by_statement.is_some() {
        finding_message!(
            "`SET EXPRESSION` on stored generated column '{col}' of '{table_name}' \
             {rewrite_and_fix} A `VIRTUAL` generated column (PostgreSQL 18 or later) is computed \
             when it is read, and `SET EXPRESSION` on one rewrites nothing.",
            col,
            table_name,
            rewrite_and_fix = rewrite_and_fix()
        )
    } else {
        finding_message!(
            "`SET EXPRESSION` on column '{col}' of '{table_name}', unless it is a virtual \
             generated column, {rewrite_and_fix} The linter has not seen '{col}' created, so it \
             cannot tell whether the column is stored or virtual (PostgreSQL 18 or later): `SET \
             EXPRESSION` on a virtual generated column rewrites nothing.",
            col,
            table_name,
            rewrite_and_fix = rewrite_and_fix()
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
                finding_message!(
                    "Adding identity column '{col}' to '{table}' rewrites the whole table under an \
                     ACCESS EXCLUSIVE lock, which blocks all reads and writes until it finishes: a \
                     sequence value is written to every existing row. To avoid the rewrite, create \
                     a sequence, add the column as a plain integer type without a default, set the \
                     default to `nextval()` with `ALTER COLUMN ... SET DEFAULT` (a catalog-only \
                     change that applies to new rows), then backfill the existing rows with \
                     batched UPDATEs. That column takes its values from the sequence, as a \
                     `serial` column does; it is not an identity column.",
                    col = &col.name,
                    table = table_name.display_name()
                ),
                file,
                span,
            ));
        }
        Some(GeneratedColumn::StoredExpression) => {
            return Some(rule.make_finding(
                finding_message!(
                    "Adding stored generated column '{col}' to '{table}' rewrites the whole table \
                     under an ACCESS EXCLUSIVE lock, which blocks all reads and writes until it \
                     finishes: the expression is computed and stored for every existing row. On \
                     PostgreSQL 18 or later, a `VIRTUAL` generated column is computed when it is \
                     read and rewrites nothing. Otherwise add a plain column, backfill the \
                     existing rows with batched UPDATEs, and keep it up to date with a trigger or \
                     in the application.",
                    col = &col.name,
                    table = table_name.display_name()
                ),
                file,
                span,
            ));
        }
        Some(GeneratedColumn::VirtualExpression) | None => {}
    }

    let default_expr = col.default_expr.as_ref()?;
    let calls = calls_to_report(default_expr)?;
    let col = &col.name;
    let table = table_name.display_name();
    let listed = calls.listed();

    if !calls.known_volatile {
        let message = match calls.only_function() {
            Some(function) => {
                let uses_function = if calls.one_function_is_the_whole_default {
                    finding_message!("uses function '{function}()' as default", function)
                } else {
                    finding_message!("calls function '{function}()' in its default", function)
                };
                finding_message!(
                    "Column '{col}' on '{table}' {uses_function}. \
                     If this function is volatile (the default for user-defined functions), \
                     it forces a full table rewrite under an ACCESS EXCLUSIVE lock instead \
                     of a cheap catalog-only change. Verify the function's volatility \
                     classification.",
                    col,
                    table,
                    uses_function
                )
            }
            None => finding_message!(
                "Column '{col}' on '{table}' calls functions {listed} in its default. \
                 If any of these functions is volatile (the default for user-defined \
                 functions), it forces a full table rewrite under an ACCESS EXCLUSIVE lock \
                 instead of a cheap catalog-only change. Verify each function's volatility \
                 classification.",
                col,
                table,
                listed
            ),
        };
        return Some(Finding::new(rule.id(), Severity::Info, message, file, span));
    }

    let message = if default_expr.is_nextval() {
        finding_message!(
            "Adding column '{col}' to '{table}' with a sequence default (`smallserial`, `serial` \
             or `bigserial`, or `nextval()`) rewrites the whole table under an ACCESS EXCLUSIVE \
             lock, which blocks all reads and writes until it finishes: a sequence value is \
             written to every existing row. Create the sequence, add the column as a plain integer \
             type without a default, set the default to `nextval()` with `ALTER COLUMN ... SET \
             DEFAULT` (a catalog-only change that applies to new rows), then backfill the existing \
             rows with batched UPDATEs.",
            col,
            table
        )
    } else {
        let the_default = if calls.one_function_is_the_whole_default {
            finding_message!("the volatile default {listed}", listed)
        } else if calls.only_function().is_some() {
            finding_message!(
                "a default that calls the volatile function {listed}",
                listed
            )
        } else {
            finding_message!(
                "a default that calls the volatile functions {listed}",
                listed
            )
        };
        finding_message!(
            "Adding column '{col}' to '{table}' with {the_default} rewrites the whole table under \
             an ACCESS EXCLUSIVE lock, which blocks all reads and writes until it finishes: the \
             default is computed for every existing row. Add the column without a default, set the \
             default with `ALTER COLUMN ... SET DEFAULT` (a catalog-only change that applies to \
             new rows), then backfill the existing rows with batched UPDATEs.",
            col,
            table,
            the_default
        )
    };
    Some(rule.make_finding(message, file, span))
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
    let calls = calls_to_report(default_expr)?;
    let col = column_name;
    let table = table_name.display_name();
    let listed = calls.listed();

    let set_default_to = |listed: &str| {
        finding_message!(
            "`SET DEFAULT` {listed} on column '{col}' of '{table}'",
            listed,
            col,
            table = &table
        )
    };
    let message = if default_expr.is_nextval() {
        finding_message!(
            "{set_default} sets a sequence default. It applies to new rows only and rewrites \
             nothing: existing rows are NOT backfilled. To populate them, use batched UPDATEs.",
            set_default = set_default_to("'nextval()'")
        )
    } else {
        let set_default = if calls.one_function_is_the_whole_default {
            set_default_to(&listed)
        } else {
            finding_message!(
                "`SET DEFAULT` on column '{col}' of '{table}' calls {listed}",
                col,
                table = &table,
                listed
            )
        };
        let only_future_inserts = finding_message!(
            "`SET DEFAULT` only affects future INSERTs; existing rows are NOT backfilled."
        );
        if calls.known_volatile {
            finding_message!(
                "{set_default} (known volatile). Note: {only_future_inserts} If you need to \
                 populate existing rows, use a batched `UPDATE`.",
                set_default,
                only_future_inserts
            )
        } else if calls.one_function_is_the_whole_default {
            finding_message!(
                "{set_default} uses a function default. If this function is volatile, note that \
                 {only_future_inserts}",
                set_default,
                only_future_inserts
            )
        } else if calls.only_function().is_some() {
            finding_message!(
                "{set_default}. If this function is volatile, note that {only_future_inserts}",
                set_default,
                only_future_inserts
            )
        } else {
            finding_message!(
                "{set_default}. If any of these functions is volatile, note that \
                 {only_future_inserts}",
                set_default,
                only_future_inserts
            )
        }
    };
    Some(Finding::new(rule.id(), Severity::Info, message, file, span))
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
                    calls_in_args: vec![],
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
                    calls_in_args: vec![],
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
                        calls_in_args: vec![],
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
                    calls_in_args: vec![],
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
            findings[0].message.as_str().contains(
                "with a sequence default (smallserial, serial or bigserial, or nextval())"
            ),
            "got {}",
            findings[0].message.as_str()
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
                    calls_in_args: vec![],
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
                    calls_in_args: vec![],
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
                    calls_in_args: vec![],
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
                    calls_in_args: vec![],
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
                    calls_in_args: vec![],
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
                    calls_in_args: vec![],
                },
            }],
        }))];

        let findings = RuleId::Pgm006.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1, "volatile SET DEFAULT should fire");
        assert_eq!(findings[0].severity, Severity::Info);
        assert!(findings[0].message.as_str().contains("NOT backfilled"));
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
                    calls_in_args: vec![],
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
                    calls_in_args: vec![],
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
                    calls_in_args: vec![],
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
        assert!(findings[0].message.as_str().contains("NOT backfilled"));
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
                    calls_in_args: vec![],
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
            findings[0].message.as_str().starts_with(message_start),
            "got {}",
            findings[0].message.as_str()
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
                .as_str()
                .starts_with("SET EXPRESSION on stored generated column 'doubled' of 'orders'"),
            "got {}",
            findings[0].message.as_str()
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
                .as_str()
                .starts_with(SET_EXPRESSION_MESSAGE_START),
            "got {}",
            findings[0].message.as_str()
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
            findings[0].message.as_str().starts_with(
                "SET EXPRESSION with ONLY on stored generated column 'doubled' of partitioned \
                 table 'events'"
            ) && !findings[0]
                .message
                .as_str()
                .contains("rewrites the whole table"),
            "got {}",
            findings[0].message.as_str()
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

    #[rstest]
    #[case::cast_of_a_call("text DEFAULT (gen_random_uuid())::text", "gen_random_uuid")]
    #[case::cast_function_syntax("text DEFAULT CAST(gen_random_uuid() AS text)", "gen_random_uuid")]
    #[case::cast_of_a_sequence_value("int DEFAULT nextval('orders_position_seq')::int", "nextval")]
    #[case::coalesce_of_a_sequence_value(
        "bigint DEFAULT COALESCE(nextval('orders_position_seq'), 0)",
        "nextval"
    )]
    #[case::sequence_value_with_a_prefix(
        "text DEFAULT 'INV-' || nextval('orders_position_seq')",
        "nextval"
    )]
    #[case::operator("double precision DEFAULT (random() * 10)", "random")]
    #[case::argument_of_an_immutable_call("text DEFAULT md5(random()::text)", "random")]
    #[case::argument_two_calls_deep(
        "text DEFAULT upper(md5(clock_timestamp()::text))",
        "clock_timestamp"
    )]
    #[case::named_argument("interval DEFAULT make_interval(secs => random())", "random")]
    #[case::nullif("double precision DEFAULT NULLIF(random(), 0)", "random")]
    #[case::greatest("double precision DEFAULT GREATEST(0.5, random())", "random")]
    #[case::least("double precision DEFAULT LEAST(0.5, random())", "random")]
    #[case::case_condition(
        "text DEFAULT CASE WHEN random() > 0.5 THEN 'a' ELSE 'b' END",
        "random"
    )]
    #[case::case_result(
        "timestamptz DEFAULT CASE WHEN true THEN clock_timestamp() ELSE now() END",
        "clock_timestamp"
    )]
    #[case::array_element("uuid[] DEFAULT ARRAY[gen_random_uuid()]", "gen_random_uuid")]
    #[case::row_field("record DEFAULT ROW(random(), 1)", "random")]
    #[case::subscript("double precision DEFAULT (ARRAY[random()])[1]", "random")]
    #[case::boolean_logic("boolean DEFAULT (true AND NOT (random() > 0.5))", "random")]
    #[case::null_test("boolean DEFAULT (random() IS NULL)", "random")]
    #[case::in_list("boolean DEFAULT (1 IN (2, floor(random())::int))", "random")]
    #[case::between_bound("boolean DEFAULT (0.5 BETWEEN 0 AND random())", "random")]
    #[case::collate("text DEFAULT (md5(random()::text) COLLATE \"C\")", "random")]
    #[case::at_time_zone(
        "timestamp DEFAULT (clock_timestamp() AT TIME ZONE 'UTC')",
        "clock_timestamp"
    )]
    #[case::extract(
        "numeric DEFAULT EXTRACT(epoch FROM clock_timestamp())",
        "clock_timestamp"
    )]
    #[case::schema_qualified_call(
        "text DEFAULT pg_catalog.gen_random_uuid()::text",
        "gen_random_uuid"
    )]
    #[case::volatile_call_after_a_stable_one(
        "text DEFAULT to_char(now(), 'YYYY') || random()",
        "random"
    )]
    #[case::volatile_call_after_an_unknown_one(
        "text DEFAULT my_func(1) || md5(random()::text)",
        "random"
    )]
    #[case::volatile_call_before_an_unknown_one("text DEFAULT random()::text || my_a()", "random")]
    #[case::the_same_volatile_function_twice(
        "double precision DEFAULT random() + random()",
        "random"
    )]
    #[case::xmlelement_content("xml DEFAULT XMLELEMENT(name a, random())", "random")]
    #[case::xmlelement_attribute(
        "xml DEFAULT XMLELEMENT(name a, XMLATTRIBUTES(random() AS r))",
        "random"
    )]
    #[case::xmlforest("xml DEFAULT XMLFOREST(random() AS a)", "random")]
    #[case::xmlconcat("xml DEFAULT XMLCONCAT(random()::text::xml, '<a/>')", "random")]
    #[case::xmlpi("xml DEFAULT XMLPI(name a, random()::text)", "random")]
    #[case::xmlroot("xml DEFAULT XMLROOT('<a/>'::xml, VERSION random()::text)", "random")]
    #[case::xmlparse("xml DEFAULT XMLPARSE(DOCUMENT random()::text)", "random")]
    #[case::xmlserialize(
        "text DEFAULT XMLSERIALIZE(CONTENT random()::text::xml AS text)",
        "random"
    )]
    #[case::is_document("boolean DEFAULT (random()::text::xml IS DOCUMENT)", "random")]
    #[case::xmlexists(
        "boolean DEFAULT XMLEXISTS('//a' PASSING BY REF (random()::text::xml))",
        "random"
    )]
    #[case::json_object("json DEFAULT JSON_OBJECT('a': random())", "random")]
    #[case::json_array("json DEFAULT JSON_ARRAY(random(), 1)", "random")]
    #[case::json_parse("json DEFAULT JSON(random()::text)", "random")]
    #[case::json_scalar("json DEFAULT JSON_SCALAR(random())", "random")]
    #[case::json_serialize("text DEFAULT JSON_SERIALIZE(to_json(random()))", "random")]
    #[case::json_value("text DEFAULT JSON_VALUE(to_jsonb(random()), '$')", "random")]
    #[case::json_query("jsonb DEFAULT JSON_QUERY(to_jsonb(random()), '$')", "random")]
    #[case::json_exists("boolean DEFAULT JSON_EXISTS(to_jsonb(random()), '$')", "random")]
    #[case::json_value_passing(
        "text DEFAULT JSON_VALUE('{}'::jsonb, '$.a' PASSING random() AS v)",
        "random"
    )]
    #[case::json_value_default_on_empty(
        "text DEFAULT JSON_VALUE('{}'::jsonb, '$.a' DEFAULT random()::text ON EMPTY)",
        "random"
    )]
    fn test_add_column_with_a_volatile_call_inside_the_default_is_critical(
        #[case] type_and_default: &str,
        #[case] function: &str,
    ) {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            &format!("ALTER TABLE orders ADD COLUMN c {type_and_default};"),
        );

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Critical);
        assert!(
            findings[0].message.as_str().starts_with(&format!(
                "Adding column 'c' to 'orders' with a default that calls the volatile function \
                 '{function}()' rewrites the whole table"
            )),
            "got {}",
            findings[0].message.as_str()
        );
    }

    #[rstest]
    #[case::in_text_order(
        "text DEFAULT random()::text || clock_timestamp()::text",
        "'random()', 'clock_timestamp()'"
    )]
    #[case::in_reversed_text_order(
        "text DEFAULT clock_timestamp()::text || random()::text",
        "'clock_timestamp()', 'random()'"
    )]
    #[case::each_once(
        "text DEFAULT random()::text || clock_timestamp()::text || random()::text",
        "'random()', 'clock_timestamp()'"
    )]
    #[case::whole_default_with_another_in_its_arguments(
        "text DEFAULT timeofday() || md5(random()::text)",
        "'timeofday()', 'random()'"
    )]
    #[case::a_sequence_value_and_another_volatile_call(
        "bigint DEFAULT nextval('orders_position_seq') + floor(random() * 10)::bigint",
        "'nextval()', 'random()'"
    )]
    #[case::not_the_unknown_or_stable_ones(
        "text DEFAULT my_a() || random()::text || now()::text || gen_random_uuid()::text",
        "'random()', 'gen_random_uuid()'"
    )]
    fn test_add_column_with_several_volatile_functions_in_the_default_names_each_in_text_order(
        #[case] type_and_default: &str,
        #[case] functions: &str,
    ) {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            &format!("ALTER TABLE orders ADD COLUMN c {type_and_default};"),
        );

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Critical);
        assert!(
            findings[0].message.as_str().starts_with(&format!(
                "Adding column 'c' to 'orders' with a default that calls the volatile functions \
                 {functions} rewrites the whole table"
            )),
            "got {}",
            findings[0].message.as_str()
        );
    }

    #[test]
    fn test_add_column_whose_whole_default_calls_a_second_volatile_function_names_both() {
        let messages = messages_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            "ALTER TABLE orders ADD COLUMN c double precision DEFAULT setseed(random());",
        );

        assert_eq!(messages.len(), 1, "got {messages:?}");
        assert!(
            messages[0].starts_with(
                "Adding column 'c' to 'orders' with a default that calls the volatile functions \
                 'setseed()', 'random()' rewrites the whole table"
            ),
            "got {}",
            messages[0]
        );
    }

    #[test]
    fn test_add_column_with_several_volatile_functions_in_the_default_snapshot() {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            "ALTER TABLE orders ADD COLUMN token text \
             DEFAULT md5(random()::text || clock_timestamp()::text);",
        );
        insta::assert_yaml_snapshot!(findings);
    }

    #[rstest]
    #[case::in_text_order("text DEFAULT my_a() || my_b()", "'my_a()', 'my_b()'")]
    #[case::in_reversed_text_order("text DEFAULT my_b() || my_a()", "'my_b()', 'my_a()'")]
    #[case::each_once("text DEFAULT my_a() || my_b() || my_a()", "'my_a()', 'my_b()'")]
    #[case::whole_default_with_another_in_its_arguments(
        "text DEFAULT my_a(my_b())",
        "'my_a()', 'my_b()'"
    )]
    #[case::not_the_stable_or_immutable_ones(
        "text DEFAULT my_a() || now()::text || md5(app.my_b())",
        "'my_a()', 'my_b()'"
    )]
    #[case::inside_an_xml_form(
        "xml DEFAULT XMLELEMENT(name a, my_a(), my_b())",
        "'my_a()', 'my_b()'"
    )]
    fn test_add_column_with_several_unknown_functions_in_the_default_names_each_in_text_order(
        #[case] type_and_default: &str,
        #[case] functions: &str,
    ) {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            &format!("ALTER TABLE orders ADD COLUMN c {type_and_default};"),
        );

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Info);
        assert!(
            findings[0].message.as_str().starts_with(&format!(
                "Column 'c' on 'orders' calls functions {functions} in its default. \
                 If any of these functions is volatile"
            )),
            "got {}",
            findings[0].message.as_str()
        );
    }

    #[test]
    fn test_add_column_with_several_unknown_functions_in_the_default_snapshot() {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            "ALTER TABLE orders ADD COLUMN label text DEFAULT my_a() || my_b();",
        );
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_add_column_with_twelve_unknown_functions_in_the_default_names_ten_and_counts_the_rest()
    {
        let messages = messages_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            "ALTER TABLE orders ADD COLUMN c text DEFAULT f1() || f2() || f3() || f4() || f5() \
             || f6() || f7() || f8() || f9() || f10() || f11() || f12();",
        );

        assert_eq!(messages.len(), 1, "got {messages:?}");
        assert!(
            messages[0].starts_with(
                "Column 'c' on 'orders' calls functions 'f1()', 'f2()', 'f3()', 'f4()', 'f5()', \
                 'f6()', 'f7()', 'f8()', 'f9()', 'f10()', and 2 more in its default."
            ),
            "got {}",
            messages[0]
        );
    }

    #[test]
    fn test_add_column_whose_whole_default_is_one_unknown_function_called_twice_keeps_the_single_text()
     {
        let messages = messages_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            "ALTER TABLE orders ADD COLUMN c text DEFAULT my_a(my_a());",
        );

        assert_eq!(messages.len(), 1, "got {messages:?}");
        assert!(
            messages[0].starts_with(
                "Column 'c' on 'orders' uses function 'my_a()' as default. \
                 If this function is volatile"
            ),
            "got {}",
            messages[0]
        );
    }

    #[test]
    fn test_add_column_with_a_volatile_call_inside_the_default_snapshot() {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            "ALTER TABLE orders ADD COLUMN public_ref text DEFAULT (gen_random_uuid())::text;",
        );
        insta::assert_yaml_snapshot!(findings);
    }

    #[rstest]
    #[case::stable_call_plus_interval("timestamptz DEFAULT (now() + interval '30 days')")]
    #[case::cast_of_a_stable_call("date DEFAULT now()::date")]
    #[case::at_time_zone("timestamp DEFAULT (now() AT TIME ZONE 'UTC')")]
    #[case::timezone_function("timestamp DEFAULT timezone('UTC', now())")]
    #[case::date_trunc("timestamptz DEFAULT date_trunc('day', now())")]
    #[case::immutable_call_of_a_stable_call("text DEFAULT upper(to_char(now(), 'YYYY'))")]
    #[case::extract("numeric DEFAULT EXTRACT(epoch FROM now())")]
    #[case::statement_timestamp("timestamptz DEFAULT (statement_timestamp() - interval '1 hour')")]
    #[case::transaction_timestamp("timestamptz DEFAULT transaction_timestamp()::timestamptz(0)")]
    #[case::current_timestamp("timestamptz DEFAULT CURRENT_TIMESTAMP")]
    #[case::current_timestamp_with_precision("timestamptz DEFAULT CURRENT_TIMESTAMP(3)")]
    #[case::current_date_plus_days("date DEFAULT (CURRENT_DATE + 30)")]
    #[case::current_time("timetz DEFAULT CURRENT_TIME")]
    #[case::localtime("time DEFAULT LOCALTIME")]
    #[case::localtimestamp("timestamp DEFAULT LOCALTIMESTAMP")]
    #[case::current_user("text DEFAULT CURRENT_USER")]
    #[case::session_user_cast("text DEFAULT SESSION_USER::text")]
    #[case::current_role("text DEFAULT CURRENT_ROLE")]
    #[case::current_schema("text DEFAULT CURRENT_SCHEMA")]
    #[case::current_catalog("text DEFAULT CURRENT_CATALOG")]
    #[case::user("text DEFAULT USER")]
    #[case::current_setting("text DEFAULT COALESCE(current_setting('app.tenant', true), 'none')")]
    #[case::cast_literal("jsonb DEFAULT '{}'::jsonb")]
    #[case::empty_array("text[] DEFAULT ARRAY[]::text[]")]
    #[case::jsonb_build_object("jsonb DEFAULT jsonb_build_object('version', 1)")]
    #[case::arithmetic("int DEFAULT (1 + 2)")]
    #[case::negative_number("int DEFAULT -1")]
    #[case::concat_operator("text DEFAULT 'a' || 'b'")]
    #[case::substring("text DEFAULT substring('abc' FROM 1 FOR 2)")]
    #[case::trim("text DEFAULT trim(BOTH ' ' FROM ' x ')")]
    #[case::position("int DEFAULT position('b' IN 'abc')")]
    #[case::overlay("text DEFAULT overlay('abc' PLACING 'x' FROM 2)")]
    #[case::lpad_of_a_cast("text DEFAULT lpad(1::text, 5, '0')")]
    #[case::case_on_a_stable_call(
        "text DEFAULT CASE WHEN EXTRACT(dow FROM now()) = 0 THEN 'sun' ELSE 'other' END"
    )]
    #[case::null_default("text DEFAULT NULL")]
    fn test_add_column_with_a_default_that_calls_no_volatile_or_unknown_function_no_finding(
        #[case] type_and_default: &str,
    ) {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            &format!("ALTER TABLE orders ADD COLUMN c {type_and_default};"),
        );
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[rstest]
    #[case::operator("int DEFAULT (my_func() + 1)", "my_func")]
    #[case::cast("text DEFAULT uuid_generate_v4()::text", "uuid_generate_v4")]
    #[case::argument_of_a_stable_call(
        "text DEFAULT to_char(my_schema.my_clock(), 'YYYY')",
        "my_clock"
    )]
    fn test_add_column_with_an_unknown_function_inside_the_default_is_info(
        #[case] type_and_default: &str,
        #[case] function: &str,
    ) {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            &format!("ALTER TABLE orders ADD COLUMN c {type_and_default};"),
        );

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Info);
        assert!(
            findings[0].message.as_str().starts_with(&format!(
                "Column 'c' on 'orders' calls function '{function}()' in its default. \
                 If this function is volatile"
            )),
            "got {}",
            findings[0].message.as_str()
        );
    }

    #[rstest]
    #[case::plain("bigint DEFAULT nextval('orders_position_seq')")]
    #[case::regclass_argument("bigint DEFAULT nextval('orders_position_seq'::regclass)")]
    #[case::sequence_looked_up_by_a_call(
        "bigint DEFAULT nextval(pg_get_serial_sequence('orders', 'id'))"
    )]
    fn test_add_column_whose_whole_default_is_nextval_gets_the_sequence_message(
        #[case] type_and_default: &str,
    ) {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            &format!("ALTER TABLE orders ADD COLUMN c {type_and_default};"),
        );

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Critical);
        assert!(
            findings[0]
                .message
                .as_str()
                .starts_with("Adding column 'c' to 'orders' with a sequence default"),
            "got {}",
            findings[0].message.as_str()
        );
    }

    #[test]
    fn test_add_column_with_a_subquery_default_that_postgres_rejects_no_finding() {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            "ALTER TABLE orders ADD COLUMN c double precision DEFAULT (SELECT random());",
        );
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn test_add_column_with_a_nested_volatile_default_on_table_created_in_same_change_no_finding() {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            "CREATE TABLE events (id bigint); \
             ALTER TABLE events ADD COLUMN token text DEFAULT md5(random()::text);",
        );
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[rstest]
    #[case::volatile_call_in_a_cast(
        "(gen_random_uuid())::text",
        "SET DEFAULT on column 'total' of 'orders' calls 'gen_random_uuid()' (known volatile). \
         Note: SET DEFAULT only affects future INSERTs"
    )]
    #[case::sequence_value_in_an_expression(
        "nextval('orders_position_seq') + 1",
        "SET DEFAULT on column 'total' of 'orders' calls 'nextval()' (known volatile)."
    )]
    #[case::unknown_function_in_an_expression(
        "(my_func() + 1)",
        "SET DEFAULT on column 'total' of 'orders' calls 'my_func()'. \
         If this function is volatile, note that SET DEFAULT only affects future INSERTs"
    )]
    #[case::two_volatile_functions(
        "floor(random() * 10) + nextval('orders_position_seq')",
        "SET DEFAULT on column 'total' of 'orders' calls 'random()', 'nextval()' \
         (known volatile). Note: SET DEFAULT only affects future INSERTs"
    )]
    #[case::two_volatile_functions_in_reversed_text_order(
        "nextval('orders_position_seq') + floor(random() * 10)",
        "SET DEFAULT on column 'total' of 'orders' calls 'nextval()', 'random()' \
         (known volatile). Note: SET DEFAULT only affects future INSERTs"
    )]
    #[case::volatile_function_before_an_unknown_one(
        "floor(random() * 10) + my_a()",
        "SET DEFAULT on column 'total' of 'orders' calls 'random()' (known volatile)."
    )]
    #[case::two_unknown_functions(
        "my_a() + my_b()",
        "SET DEFAULT on column 'total' of 'orders' calls 'my_a()', 'my_b()'. \
         If any of these functions is volatile, note that SET DEFAULT only affects future INSERTs"
    )]
    #[case::two_unknown_functions_in_reversed_text_order(
        "my_b() + my_a()",
        "SET DEFAULT on column 'total' of 'orders' calls 'my_b()', 'my_a()'. \
         If any of these functions is volatile"
    )]
    #[case::whole_default_is_an_unknown_function_with_another_in_its_arguments(
        "my_a(my_b())",
        "SET DEFAULT on column 'total' of 'orders' calls 'my_a()', 'my_b()'. \
         If any of these functions is volatile"
    )]
    #[case::volatile_call_inside_a_json_form(
        "JSON_VALUE(to_jsonb(random()), '$' RETURNING int)",
        "SET DEFAULT on column 'total' of 'orders' calls 'random()' (known volatile)."
    )]
    #[case::whole_default_is_a_volatile_call(
        "random()",
        "SET DEFAULT 'random()' on column 'total' of 'orders' (known volatile)."
    )]
    #[case::whole_default_is_an_unknown_function(
        "my_func()",
        "SET DEFAULT 'my_func()' on column 'total' of 'orders' uses a function default."
    )]
    #[case::whole_default_is_nextval(
        "nextval('orders_position_seq')",
        "SET DEFAULT 'nextval()' on column 'total' of 'orders' sets a sequence default."
    )]
    fn test_set_default_that_calls_a_volatile_or_unknown_function_is_info(
        #[case] default: &str,
        #[case] message_start: &str,
    ) {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            &format!("ALTER TABLE orders ALTER COLUMN total SET DEFAULT {default};"),
        );

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Info);
        assert!(
            findings[0].message.as_str().starts_with(message_start),
            "got {}",
            findings[0].message.as_str()
        );
    }

    #[rstest]
    #[case::stable_call_in_an_expression("(now() + interval '1 day')")]
    #[case::keyword("CURRENT_TIMESTAMP")]
    #[case::cast_literal("'0'::int")]
    fn test_set_default_that_calls_no_volatile_or_unknown_function_no_finding(
        #[case] default: &str,
    ) {
        let findings = findings_for_change(
            RuleId::Pgm006,
            ORDERS_IN_THE_HISTORY,
            &format!("ALTER TABLE orders ALTER COLUMN total SET DEFAULT {default};"),
        );
        assert!(findings.is_empty(), "got {findings:?}");
    }
}
