#![doc = include_str!("docs/pgm203.md")]

use crate::message::{Message, finding_message};
use crate::names::{RelationName, ResolvedName};
use crate::parser::ir::{IrNode, Located};
use crate::rules::listing::listed;
use crate::rules::{Finding, LintContext, Rule, Severity, existing_table_check};

pub(super) const DESCRIPTION: &str = "TRUNCATE TABLE on existing table";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm203.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Minor;

const CASCADE_SEVERITY: Severity = Severity::Major;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    statements
        .iter()
        .enumerate()
        .filter_map(|(index, stmt)| {
            let IrNode::TruncateTable(truncate) = &stmt.node else {
                return None;
            };
            let table = ctx.table_before_unit(index, truncate.name.relation());
            if !table.is_existing() {
                return None;
            }
            let table_name_before_unit =
                table.key_before_unit().unwrap_or(truncate.name.relation());
            let finding = if truncate.cascade {
                Finding::new(
                    rule.id(),
                    CASCADE_SEVERITY,
                    cascade_message(&truncate.name, table_name_before_unit, ctx),
                    ctx.file,
                    &stmt.span,
                )
            } else {
                rule.make_finding(plain_message(&truncate.name), ctx.file, &stmt.span)
                    .with_dedup_key(table_name_before_unit.clone())
            };
            Some(ctx.with_unseen_table_note(&truncate.name, finding))
        })
        .collect()
}

fn plain_message(table: &ResolvedName) -> Message {
    finding_message!(
        "`TRUNCATE TABLE` '{table}' removes all rows from an existing table. This is irreversible \
         and does not fire `ON DELETE` triggers.",
        table = table.display_name()
    )
}

fn cascade_message(
    table_as_written: &ResolvedName,
    table_name_before_unit: &RelationName,
    ctx: &LintContext<'_>,
) -> Message {
    let table_name = table_as_written.display_name();
    let truncated_with_it = finding_message!(
        "`TRUNCATE TABLE` '{table_name}' `CASCADE` removes all rows from an existing table and \
         silently extends to all tables with foreign key references to '{table_name}', and \
         recursively to their dependents. This is irreversible and does not fire `ON DELETE` \
         triggers.",
        table_name
    );
    let referencing = existing_table_check::tables_with_foreign_key_to(
        ctx.catalog_before,
        table_name_before_unit,
    );
    if referencing.is_empty() {
        finding_message!(
            "{truncated_with_it} Verify the full cascade chain is intentionally truncated.",
            truncated_with_it
        )
    } else {
        finding_message!(
            "{truncated_with_it} Known FK dependencies from: {referencing}.",
            truncated_with_it,
            referencing = listed(referencing)
        )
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

    fn rule_id() -> RuleId {
        RuleId::Pgm203
    }

    fn truncate_audit_trail() -> TruncateTable<QualifiedName> {
        TruncateTable::test(QualifiedName::unqualified("audit_trail"))
    }

    fn truncate_customers() -> TruncateTable<QualifiedName> {
        TruncateTable::test(QualifiedName::unqualified("customers"))
    }

    fn catalog_with_audit_trail() -> Catalog {
        CatalogBuilder::new()
            .table("audit_trail", |t| {
                t.column("id", "bigint", false)
                    .column("action", "text", false)
                    .pk(&["id"]);
            })
            .build()
    }

    fn catalog_with_customers_referenced_by_orders_and_addresses() -> Catalog {
        CatalogBuilder::new()
            .table("customers", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("customer_id", "integer", true)
                    .pk(&["id"])
                    .fk("fk_orders_customer", &["customer_id"], "customers", &["id"]);
            })
            .table("addresses", |t| {
                t.column("id", "integer", false)
                    .column("customer_id", "integer", true)
                    .pk(&["id"])
                    .fk(
                        "fk_addresses_customer",
                        &["customer_id"],
                        "customers",
                        &["id"],
                    );
            })
            .build()
    }

    #[test]
    fn test_truncate_existing_table_fires() {
        let before = catalog_with_audit_trail();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/005.sql");

        let stmts = vec![located(truncate_audit_trail().into())];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_truncate_table_created_in_same_change_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["audit_trail"]);

        let stmts = vec![located(truncate_audit_trail().into())];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_truncate_fires_when_the_history_never_creates_the_table() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(truncate_audit_trail().into())];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn truncate_cascade_on_existing_table_is_major() {
        let before = catalog_with_audit_trail();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/006.sql");

        let stmts = vec![located(truncate_audit_trail().with_cascade(true).into())];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn truncate_cascade_names_the_tables_with_a_foreign_key_to_the_truncated_table() {
        let before = catalog_with_customers_referenced_by_orders_and_addresses();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/010.sql");

        let stmts = vec![located(truncate_customers().with_cascade(true).into())];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn truncate_without_cascade_does_not_name_the_tables_with_a_foreign_key_to_the_truncated_table()
    {
        let before = catalog_with_customers_referenced_by_orders_and_addresses();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/010.sql");

        let stmts = vec![located(truncate_customers().into())];

        let findings = rule_id().check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].severity, Severity::Minor);
        assert_eq!(
            findings[0].message,
            "TRUNCATE TABLE 'customers' removes all rows from an existing table. \
             This is irreversible and does not fire ON DELETE triggers."
        );
    }

    #[test]
    fn truncate_cascade_of_a_table_created_in_the_same_change_gets_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["customers"]);

        let stmts = vec![located(truncate_customers().with_cascade(true).into())];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn truncate_cascade_fires_when_the_history_never_creates_the_table() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/010.sql");

        let stmts = vec![located(truncate_customers().with_cascade(true).into())];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn only_the_finding_without_cascade_carries_the_table_as_dedup_key() {
        let before = catalog_with_audit_trail();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/006.sql");

        let stmts = vec![
            located(truncate_audit_trail().into()),
            located(truncate_audit_trail().with_cascade(true).into()),
            located(truncate_audit_trail().with_cascade(true).into()),
        ];

        let findings = rule_id().check(&stmts, &ctx);
        let severity_and_has_dedup_key: Vec<(Severity, bool)> = findings
            .iter()
            .map(|finding| (finding.severity, finding.dedup_key.is_some()))
            .collect();
        assert_eq!(
            severity_and_has_dedup_key,
            [
                (Severity::Minor, true),
                (Severity::Major, false),
                (Severity::Major, false)
            ]
        );
    }

    #[test]
    fn truncate_cascade_of_several_tables_in_one_statement_reports_each_existing_one_as_major() {
        let findings = findings_for_change(
            rule_id(),
            "CREATE TABLE customers (id bigint PRIMARY KEY);
             CREATE TABLE orders (id bigint PRIMARY KEY, customer_id bigint REFERENCES customers);",
            "CREATE TABLE scratch (id bigint PRIMARY KEY);
             TRUNCATE TABLE customers, orders, scratch CASCADE;",
        );

        let line_severity_and_first_words: Vec<(usize, Severity, &str)> = findings
            .iter()
            .map(|finding| {
                let first_words = finding
                    .message
                    .as_str()
                    .split(" removes")
                    .next()
                    .unwrap_or_default();
                (finding.start_line, finding.severity, first_words)
            })
            .collect();
        assert_eq!(
            line_severity_and_first_words,
            [
                (2, Severity::Major, "TRUNCATE TABLE 'customers' CASCADE"),
                (2, Severity::Major, "TRUNCATE TABLE 'orders' CASCADE"),
            ]
        );
        assert!(
            findings[0]
                .message
                .as_str()
                .ends_with("Known FK dependencies from: orders."),
            "{}",
            findings[0].message.as_str()
        );
    }

    #[test]
    fn a_referencing_table_in_another_schema_is_listed_with_its_schema() {
        let messages = messages_for_change(
            rule_id(),
            "CREATE TABLE customers (id bigint PRIMARY KEY);
             CREATE TABLE orders (id bigint PRIMARY KEY, customer_id bigint REFERENCES customers);
             CREATE SCHEMA audit;
             CREATE TABLE audit.visits (id bigint PRIMARY KEY, customer_id bigint REFERENCES public.customers);",
            "TRUNCATE TABLE customers CASCADE;",
        );

        assert_eq!(messages.len(), 1, "{messages:?}");
        assert!(
            messages[0].ends_with("Known FK dependencies from: audit.visits, orders."),
            "{}",
            messages[0]
        );
    }

    #[test]
    fn referencing_tables_beyond_the_tenth_are_counted_and_not_named() {
        let history: String = ["CREATE TABLE customers (id bigint PRIMARY KEY);\n".to_string()]
            .into_iter()
            .chain((1..=12).map(|n| {
                format!(
                    "CREATE TABLE orders_{n} (id bigint PRIMARY KEY, \
                     customer_id bigint REFERENCES customers (id));\n"
                )
            }))
            .collect();
        let messages =
            messages_for_change(rule_id(), &history, "TRUNCATE TABLE customers CASCADE;");
        insta::assert_yaml_snapshot!(messages);
    }
}
