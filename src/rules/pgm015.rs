#![doc = include_str!("docs/pgm015.md")]

use crate::message::finding_message;
use crate::parser::ir::{AlterTableAction, ConstraintOrigin, IrNode, Located, TableConstraint};
use crate::rules::{Finding, LintContext, Rule, Severity, TableScope, alter_table_check};

pub(super) const DESCRIPTION: &str = "ADD CHECK on existing table without NOT VALID";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm015.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Critical;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    alter_table_check::check_alter_actions(
        statements,
        ctx,
        TableScope::ExcludeCreatedInChange,
        |at, action, stmt, ctx| {
            if let AlterTableAction::AddConstraint {
                constraint:
                    TableConstraint::Check {
                        not_valid: false, ..
                    },
                origin,
            } = action
            {
                let table = at.name.display_name();
                let message = match origin {
                    // A column constraint cannot be written NOT VALID, so the
                    // CHECK has to leave the ADD COLUMN.
                    ConstraintOrigin::AddColumn => finding_message!(
                        "ADD COLUMN ... CHECK on existing table '{table}' will scan the \
                         entire table while holding an ACCESS EXCLUSIVE lock, blocking \
                         concurrent reads and writes. Add the column without the CHECK, \
                         use ADD CONSTRAINT ... NOT VALID, then VALIDATE CONSTRAINT in a \
                         separate migration.",
                        table
                    ),
                    ConstraintOrigin::AddConstraint => finding_message!(
                        "Adding CHECK constraint on existing table '{table}' without \
                         NOT VALID will scan the entire table while holding an \
                         ACCESS EXCLUSIVE lock, blocking concurrent reads and \
                         writes. Use ADD CONSTRAINT ... NOT VALID, then VALIDATE \
                         CONSTRAINT in a separate migration.",
                        table
                    ),
                };
                vec![rule.make_finding(message, ctx.file, &stmt.span)]
            } else {
                vec![]
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::catalog::builder::CatalogBuilder;
    use crate::parser::ir::*;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{lint_ctx, located, normalized, replayed};
    use rstest::rstest;

    #[rstest]
    #[case::column_enforced("ALTER TABLE orders ADD COLUMN qty int CHECK (qty > 0);", 1)]
    #[case::column_not_enforced(
        "ALTER TABLE orders ADD COLUMN qty int CHECK (qty > 0) NOT ENFORCED;",
        0
    )]
    #[case::table_not_enforced(
        "ALTER TABLE orders ADD CONSTRAINT orders_id_check CHECK (id > 0) NOT ENFORCED;",
        0
    )]
    fn not_enforced_check_is_not_reported(#[case] sql: &str, #[case] expected: usize) {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .build();
        let stmts = normalized(parse_sql(sql));
        let after = replayed(&before, &stmts);
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        assert_eq!(RuleId::Pgm015.check(&stmts, &ctx).len(), expected);
    }

    const ORDERS: &str = "CREATE TABLE orders (id bigint NOT NULL, total numeric);";

    const INLINE_CHECK_ON_ORDERS: &str = "ADD COLUMN ... CHECK on existing table 'orders' will scan the entire table \
         while holding an ACCESS EXCLUSIVE lock, blocking concurrent reads and writes. Add the \
         column without the CHECK, use ADD CONSTRAINT ... NOT VALID, then VALIDATE CONSTRAINT \
         in a separate migration.";

    fn messages_on_orders(change: &str) -> Vec<String> {
        crate::rules::test_helpers::messages_for_change(RuleId::Pgm015, ORDERS, change)
    }

    #[rstest]
    #[case::column_only("ALTER TABLE orders ADD COLUMN status text CHECK (status <> '');")]
    #[case::column_with_a_default(
        "ALTER TABLE orders ADD COLUMN status text DEFAULT 'new' CHECK (status <> '');"
    )]
    #[case::column_keyword_left_out("ALTER TABLE orders ADD status text CHECK (status <> '');")]
    fn check_written_inline_in_add_column_is_reported_as_that_statement(#[case] change: &str) {
        assert_eq!(messages_on_orders(change), [INLINE_CHECK_ON_ORDERS]);
    }

    #[test]
    fn check_written_inline_in_add_column_is_reported_on_the_statement_at_the_rules_severity() {
        let findings = crate::rules::test_helpers::findings_for_change(
            RuleId::Pgm015,
            ORDERS,
            "ALTER TABLE orders ADD COLUMN note text;\n\
             ALTER TABLE orders\n    ADD COLUMN status text CHECK (status <> '');",
        );
        let reported: Vec<(usize, usize, Severity)> = findings
            .iter()
            .map(|finding| (finding.start_line, finding.end_line, finding.severity))
            .collect();
        assert_eq!(reported, [(2, 3, Severity::Critical)], "got {findings:?}");
    }

    #[test]
    fn check_written_inline_in_add_column_on_a_table_created_in_the_same_change_is_not_reported() {
        let messages = messages_on_orders(
            "CREATE TABLE invoices (id bigint NOT NULL);
             ALTER TABLE invoices ADD COLUMN status text CHECK (status <> '');",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn inline_check_and_add_constraint_check_in_one_alter_table_each_get_their_own_message() {
        let messages = messages_on_orders(
            "ALTER TABLE orders
                 ADD COLUMN status text CHECK (status <> ''),
                 ADD CONSTRAINT orders_total_check CHECK (total >= 0);",
        );
        assert_eq!(
            messages,
            [
                INLINE_CHECK_ON_ORDERS,
                "Adding CHECK constraint on existing table 'orders' without NOT VALID will scan \
                 the entire table while holding an ACCESS EXCLUSIVE lock, blocking concurrent \
                 reads and writes. Use ADD CONSTRAINT ... NOT VALID, then VALIDATE CONSTRAINT in \
                 a separate migration."
            ]
        );
    }

    #[test]
    fn check_written_inline_in_add_column_on_a_table_the_history_never_creates_gets_the_unseen_table_note()
     {
        let messages = messages_on_orders(
            "ALTER TABLE audit.shipments ADD COLUMN status text CHECK (status <> '');",
        );
        assert_eq!(
            messages,
            [
                "ADD COLUMN ... CHECK on existing table 'audit.shipments' will scan the entire \
                 table while holding an ACCESS EXCLUSIVE lock, blocking concurrent reads and \
                 writes. Add the column without the CHECK, use ADD CONSTRAINT ... NOT VALID, \
                 then VALIDATE CONSTRAINT in a separate migration. The linter has not seen \
                 'audit.shipments' created in the migration history: it assumes the table \
                 exists and knows nothing else about it."
            ]
        );
    }

    #[test]
    fn test_check_without_not_valid_on_existing_table_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("status", "text", true)
                    .pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::add_constraint(TableConstraint::Check {
                name: Some("orders_status_check".to_string()),
                expression: "status IN ('pending', 'shipped')".to_string(),
                referenced_columns: vec!["status".to_string()],
                not_valid: false,
            })],
        }))];

        let findings = RuleId::Pgm015.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_check_with_not_valid_no_finding() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("status", "text", true)
                    .pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::add_constraint(TableConstraint::Check {
                name: Some("orders_status_check".to_string()),
                expression: "status IN ('pending', 'shipped')".to_string(),
                referenced_columns: vec!["status".to_string()],
                not_valid: true,
            })],
        }))];

        let findings = RuleId::Pgm015.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_check_on_new_table_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("status", "text", true)
                    .pk(&["id"]);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["orders"]);

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::add_constraint(TableConstraint::Check {
                name: Some("orders_status_check".to_string()),
                expression: "status IN ('pending', 'shipped')".to_string(),
                referenced_columns: vec!["status".to_string()],
                not_valid: false,
            })],
        }))];

        let findings = RuleId::Pgm015.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_check_fires_when_the_history_never_creates_the_table() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::add_constraint(TableConstraint::Check {
                name: Some("orders_status_check".to_string()),
                expression: "status IN ('pending', 'shipped')".to_string(),
                referenced_columns: vec!["status".to_string()],
                not_valid: false,
            })],
        }))];

        let findings = RuleId::Pgm015.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }
}
