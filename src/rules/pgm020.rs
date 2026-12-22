#![doc = include_str!("docs/pgm020.md")]

use crate::message::finding_message;
use crate::parser::ir::{AlterTableAction, IrNode, Located, TriggerDisableScope};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str = "DISABLE TRIGGER on table suppresses FK enforcement";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm020.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Minor;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for (index, stmt) in statements.iter().enumerate() {
        let IrNode::AlterTable(ref at) = stmt.node else {
            continue;
        };

        let severity = if ctx
            .table_before_unit(index, at.name.relation())
            .is_existing()
        {
            rule.default_severity()
        } else {
            Severity::Info
        };

        for action in &at.actions {
            let AlterTableAction::DisableTrigger { scope } = action else {
                continue;
            };
            let (disabling, detail) = match scope {
                TriggerDisableScope::Named(name) => (
                    finding_message!("`DISABLE TRIGGER` '{name}'", name),
                    "suppresses the named trigger. If this trigger enforces \
                     business logic and is not re-enabled in the same migration, \
                     those guarantees are lost.",
                ),
                TriggerDisableScope::All => (
                    finding_message!("`DISABLE TRIGGER ALL`"),
                    "suppresses all triggers including foreign key enforcement. \
                     If this is not re-enabled in the same migration, \
                     referential integrity guarantees are lost.",
                ),
                TriggerDisableScope::User => (
                    finding_message!("`DISABLE TRIGGER USER`"),
                    "suppresses user-defined triggers (FK enforcement triggers \
                     are not affected). If this is not re-enabled in the same \
                     migration, business logic guarantees are lost.",
                ),
            };
            let message = finding_message!(
                "{disabling} on table '{table}' {detail}",
                disabling,
                table = at.name.display_name(),
                detail
            );
            findings.push(ctx.with_unseen_table_note(
                &at.name,
                Finding::new(rule.id(), severity, message, ctx.file, &stmt.span),
            ));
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
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{catalog_from_sql, lint_ctx, located};
    use rstest::rstest;

    /// Helper to build an ALTER TABLE ... DISABLE TRIGGER statement.
    fn disable_trigger_stmt(table: &str, scope: TriggerDisableScope) -> Located<IrNode> {
        located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified(table),
            actions: vec![AlterTableAction::DisableTrigger { scope }],
        }))
    }

    fn existing_orders_catalogs() -> (crate::catalog::Catalog, crate::catalog::Catalog) {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("status", "text", true);
            })
            .build();
        let after = before.clone();
        (before, after)
    }

    #[rstest]
    #[case::all("all", TriggerDisableScope::All)]
    #[case::named("named", TriggerDisableScope::Named("my_trigger".to_string()))]
    #[case::user("user", TriggerDisableScope::User)]
    fn fires_on_existing_table(#[case] name: &str, #[case] scope: TriggerDisableScope) {
        let (before, after) = existing_orders_catalogs();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![disable_trigger_stmt("orders", scope)];

        let findings = RuleId::Pgm020.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(format!("fires_on_existing_table_{name}"), findings);
    }

    #[test]
    fn test_fires_at_info_on_new_table() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "bigint", false)
                    .column("status", "text", true);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["orders"]);

        let stmts = vec![disable_trigger_stmt("orders", TriggerDisableScope::All)];

        let findings = RuleId::Pgm020.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_fires_at_info_on_a_table_an_earlier_migration_made_from_a_query() {
        let before = catalog_from_sql("CREATE TABLE orders AS SELECT 1 AS id;");
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![disable_trigger_stmt("orders", TriggerDisableScope::All)];

        let findings = RuleId::Pgm020.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_fires_at_minor_when_the_history_never_creates_the_table() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![disable_trigger_stmt("orders", TriggerDisableScope::All)];

        let findings = RuleId::Pgm020.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }
}
