#![doc = include_str!("docs/pgm201.md")]

use crate::message::{Message, finding_message};
use crate::names::{RelationName, ResolvedName};
use crate::parser::ir::{IrNode, Located};
use crate::rules::listing::listed;
use crate::rules::{Finding, LintContext, Rule, Severity, existing_table_check};

pub(super) const DESCRIPTION: &str = "DROP TABLE on existing table";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm201.md");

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
            let IrNode::DropTable(drop) = &stmt.node else {
                return None;
            };
            let table = ctx.table_before_unit(index, drop.name.relation());
            if !table.is_existing() {
                return None;
            }
            let table_name_before_unit = table.key_before_unit().unwrap_or(drop.name.relation());
            let finding = if drop.cascade {
                Finding::new(
                    rule.id(),
                    CASCADE_SEVERITY,
                    cascade_message(&drop.name, table_name_before_unit, ctx),
                    ctx.file,
                    &stmt.span,
                )
            } else {
                rule.make_finding(plain_message(&drop.name), ctx.file, &stmt.span)
                    .with_dedup_key(table_name_before_unit.clone())
            };
            Some(ctx.with_unseen_table_note(&drop.name, finding))
        })
        .collect()
}

fn plain_message(table: &ResolvedName) -> Message {
    finding_message!(
        "`DROP TABLE` '{table}' removes an existing table. This is irreversible and all data will \
         be lost.",
        table = table.display_name()
    )
}

fn cascade_message(
    table_as_written: &ResolvedName,
    table_name_before_unit: &RelationName,
    ctx: &LintContext<'_>,
) -> Message {
    let dropped_with_it = finding_message!(
        "`DROP TABLE` '{table}' `CASCADE` removes an existing table and silently drops the objects \
         that depend on it. This is irreversible and all data will be lost.",
        table = table_as_written.display_name()
    );
    let referencing = existing_table_check::tables_with_foreign_key_to(
        ctx.catalog_before,
        table_name_before_unit,
    );
    if referencing.is_empty() {
        finding_message!(
            "{dropped_with_it} Views, triggers, and rules referencing this table are not \
             tracked by the catalog and may also be affected.",
            dropped_with_it
        )
    } else {
        finding_message!(
            "{dropped_with_it} Known FK dependencies from: {referencing}.",
            dropped_with_it,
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
        RuleId::Pgm201
    }

    fn drop_customers() -> DropTable<QualifiedName> {
        DropTable::test(QualifiedName::unqualified("customers")).with_if_exists(false)
    }

    fn catalog_with_customers() -> Catalog {
        CatalogBuilder::new()
            .table("customers", |t| {
                t.column("id", "integer", false).pk(&["id"]);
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
    fn test_drop_existing_table_fires() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .build();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/003.sql");

        let stmts = vec![located(IrNode::DropTable(
            DropTable::test(QualifiedName::unqualified("orders")).with_if_exists(false),
        ))];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_drop_table_created_in_same_change_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["orders"]);

        let stmts = vec![located(IrNode::DropTable(
            DropTable::test(QualifiedName::unqualified("orders")).with_if_exists(false),
        ))];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_drop_fires_when_the_history_never_creates_the_table() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::DropTable(
            DropTable::test(QualifiedName::unqualified("orders")).with_if_exists(false),
        ))];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn drop_cascade_on_existing_table_is_major() {
        let before = catalog_with_customers();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/010.sql");

        let stmts = vec![located(IrNode::DropTable(
            drop_customers().with_cascade(true),
        ))];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn drop_cascade_names_the_tables_with_a_foreign_key_to_the_dropped_table() {
        let before = catalog_with_customers_referenced_by_orders_and_addresses();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/010.sql");

        let stmts = vec![located(IrNode::DropTable(
            drop_customers().with_cascade(true),
        ))];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn drop_without_cascade_does_not_name_the_tables_with_a_foreign_key_to_the_dropped_table() {
        let before = catalog_with_customers_referenced_by_orders_and_addresses();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/010.sql");

        let stmts = vec![located(IrNode::DropTable(drop_customers()))];

        let findings = rule_id().check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].severity, Severity::Minor);
        assert_eq!(
            findings[0].message,
            "DROP TABLE 'customers' removes an existing table. \
             This is irreversible and all data will be lost."
        );
    }

    #[test]
    fn drop_cascade_of_a_table_created_in_the_same_change_gets_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["customers"]);

        let stmts = vec![located(IrNode::DropTable(
            drop_customers().with_cascade(true),
        ))];

        let findings = rule_id().check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn drop_cascade_fires_when_the_history_never_creates_the_table() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/010.sql");

        let stmts = vec![located(IrNode::DropTable(
            drop_customers().with_if_exists(true).with_cascade(true),
        ))];

        let findings = rule_id().check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn only_the_finding_without_cascade_carries_the_table_as_dedup_key() {
        let before = catalog_with_customers();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/010.sql");

        let stmts = vec![
            located(IrNode::DropTable(drop_customers())),
            located(IrNode::DropTable(drop_customers().with_cascade(true))),
        ];

        let findings = rule_id().check(&stmts, &ctx);
        let severity_and_has_dedup_key: Vec<(Severity, bool)> = findings
            .iter()
            .map(|finding| (finding.severity, finding.dedup_key.is_some()))
            .collect();
        assert_eq!(
            severity_and_has_dedup_key,
            [(Severity::Minor, true), (Severity::Major, false)]
        );
    }

    #[test]
    fn drop_cascade_of_several_tables_in_one_statement_reports_each_existing_one_as_major() {
        let findings = findings_for_change(
            rule_id(),
            "CREATE TABLE customers (id bigint PRIMARY KEY);
             CREATE TABLE orders (id bigint PRIMARY KEY, customer_id bigint REFERENCES customers);",
            "CREATE TABLE scratch (id bigint PRIMARY KEY);
             DROP TABLE customers, orders, scratch CASCADE;",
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
                (2, Severity::Major, "DROP TABLE 'customers' CASCADE"),
                (2, Severity::Major, "DROP TABLE 'orders' CASCADE"),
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
            "DROP TABLE customers CASCADE;",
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
        let messages = messages_for_change(rule_id(), &history, "DROP TABLE customers CASCADE;");
        insta::assert_yaml_snapshot!(messages);
    }
}
