#![doc = include_str!("docs/pgm023.md")]

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use crate::names::RelationName;
use crate::parser::ir::{AlterTableAction, IrNode, Located, SourceSpan};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str =
    "Multiple ALTER TABLE statements on the same table can be combined";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm023.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Minor;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let mut findings = Vec::new();

    let mut chains: HashMap<(RelationName, LockLevel), Chain> = HashMap::new();

    for stmt in statements {
        match &stmt.node {
            IrNode::AlterTable(at) => {
                let key = at.name.relation();

                // Only flag pre-existing tables — new tables have no lock contention risk.
                if !ctx.is_existing_table(key) {
                    continue;
                }

                let Some(lock) = combinable_lock_level(&at.actions) else {
                    continue;
                };
                let not_null_columns = columns_set_not_null(&at.actions);

                match chains.entry((key.clone(), lock)) {
                    Entry::Occupied(mut chain)
                        if chain.get().is_reordered_by_joining(&at.actions) =>
                    {
                        chain.insert(Chain {
                            last_statement: stmt.span.clone(),
                            not_null_columns,
                        });
                    }
                    Entry::Occupied(mut chain) => {
                        let chain = chain.get_mut();
                        findings.push(rule.make_finding(
                            format!(
                                "Table '{}' has multiple ALTER TABLE statements with the same lock \
                                 level in this migration (preceding statement at line {}). \
                                 Combine them into a single ALTER TABLE to reduce lock contention.",
                                at.name.display_name(),
                                chain.last_statement.start_line,
                            ),
                            ctx.file,
                            &stmt.span,
                        ));
                        chain.last_statement = stmt.span.clone();
                        chain.not_null_columns.extend(not_null_columns);
                    }
                    Entry::Vacant(no_chain) => {
                        no_chain.insert(Chain {
                            last_statement: stmt.span.clone(),
                            not_null_columns,
                        });
                    }
                }
            }
            node => {
                // Non-ALTER statement: if it references a table, break its chain.
                if let Some(key) = table_key_of(node) {
                    // Remove both lock-level chains for this table.
                    chains.remove(&(key.clone(), LockLevel::AccessExclusive));
                    chains.remove(&(key.clone(), LockLevel::ShareUpdateExclusive));
                }
            }
        }
    }

    findings
}

/// The consecutive `ALTER TABLE` statements on one table, at one lock level,
/// that can be written as a single statement doing what they do now.
struct Chain {
    /// The statement the next finding names as the preceding one.
    last_statement: SourceSpan,
    /// The columns the chain's statements `SET NOT NULL`. PostgreSQL runs
    /// every `DROP CONSTRAINT` and `DROP NOT NULL` of an `ALTER TABLE` before
    /// its `SET NOT NULL`, whatever the written order, so a later statement
    /// with one of those cannot always join the chain
    /// ([`Chain::is_reordered_by_joining`]).
    not_null_columns: Vec<String>,
}

impl Chain {
    /// True when writing `actions` into the chain's statement would change
    /// what the statements do, because PostgreSQL would run a drop in
    /// `actions` before a `SET NOT NULL` of the chain that is written first:
    ///
    /// - a `DROP CONSTRAINT` could remove the CHECK that lets the `SET NOT
    ///   NULL` skip its table scan (PGM013). The rule does not look the
    ///   constraint up: PostgreSQL accepts more CHECK forms as proof than the
    ///   catalog recognizes.
    /// - a `DROP NOT NULL` of a column the chain sets NOT NULL would run
    ///   first and leave the column NOT NULL, where the separate statements
    ///   leave it nullable
    ///   (`verify/tests/other/pgm023_set_and_drop_not_null_order.sql`).
    ///
    /// Such a statement starts a chain of its own.
    fn is_reordered_by_joining(&self, actions: &[AlterTableAction]) -> bool {
        if self.not_null_columns.is_empty() {
            return false;
        }
        actions.iter().any(|action| match action {
            AlterTableAction::DropConstraint { .. } => true,
            AlterTableAction::DropNotNull { column_name } => {
                self.not_null_columns.contains(column_name)
            }
            _ => false,
        })
    }
}

fn columns_set_not_null(actions: &[AlterTableAction]) -> Vec<String> {
    actions
        .iter()
        .filter_map(|action| match action {
            AlterTableAction::SetNotNull { column_name } => Some(column_name.clone()),
            _ => None,
        })
        .collect()
}

/// Lock level classification for a set of ALTER TABLE actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum LockLevel {
    /// All actions are `VALIDATE CONSTRAINT` — takes `SHARE UPDATE EXCLUSIVE`.
    ShareUpdateExclusive,
    /// Any other action — takes `ACCESS EXCLUSIVE`.
    AccessExclusive,
}

/// Classify the lock level required for a set of ALTER TABLE actions, or
/// `None` if the actions can never be combined with anything else.
///
/// # Why `AttachPartition`/`DetachPartition` return `None`
/// PostgreSQL's grammar makes `ATTACH PARTITION`/`DETACH PARTITION` a
/// `partition_cmd`, which occupies the *entire* `ALTER TABLE` statement. It
/// can never appear alongside another action in a comma-separated list, so
/// "combine them into a single ALTER TABLE" is never applicable advice for
/// these two actions and they're excluded from combinability tracking
/// entirely.
fn combinable_lock_level(actions: &[AlterTableAction]) -> Option<LockLevel> {
    if actions.iter().any(|a| {
        matches!(
            a,
            AlterTableAction::AttachPartition { .. } | AlterTableAction::DetachPartition { .. }
        )
    }) {
        None
    } else if !actions.is_empty()
        && actions
            .iter()
            .all(|a| matches!(a, AlterTableAction::ValidateConstraint { .. }))
    {
        Some(LockLevel::ShareUpdateExclusive)
    } else {
        Some(LockLevel::AccessExclusive)
    }
}

/// The table a non-ALTER IR node references, if any.
///
/// Returns `None` for nodes that don't reference a table (or where the table
/// name is not available without a catalog lookup, like `DropIndex`).
fn table_key_of(node: &IrNode) -> Option<&RelationName> {
    match node {
        IrNode::CreateTable(ct) => Some(ct.name.relation()),
        IrNode::CreateIndex(ci) => Some(ci.table_name.relation()),
        IrNode::DropTable(dt) => Some(dt.name.relation()),
        IrNode::TruncateTable(tt) => Some(tt.name.relation()),
        IrNode::InsertInto(ii) => Some(ii.table_name.relation()),
        IrNode::UpdateTable(ut) => Some(ut.table_name.relation()),
        IrNode::DeleteFrom(df) => Some(df.table_name.relation()),
        IrNode::Cluster(cl) => Some(cl.table.relation()),
        IrNode::VacuumFull(vf) => vf.table.as_ref().map(|t| t.relation()),
        IrNode::Reindex(_) => None,
        IrNode::RenameTable { name, .. } => Some(name.relation()),
        IrNode::RenameColumn { table, .. } => Some(table.relation()),
        IrNode::RenameConstraint { table, .. } => Some(table.relation()),
        // These don't have a table name to extract
        IrNode::AlterTable(_)
        | IrNode::DropIndex(_)
        | IrNode::DropSchema(_)
        | IrNode::RenameIndex { .. }
        | IrNode::AlterIndexAttachPartition { .. }
        | IrNode::TransactionControl(_)
        | IrNode::Ignored { .. }
        | IrNode::Unparseable { .. } => None,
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
    use crate::rules::test_helpers::{
        catalog_from_sql, lint_ctx, located, located_at, normalized, sql_blocks,
    };
    use rstest::rstest;

    fn existing_catalog() -> Catalog {
        CatalogBuilder::new()
            .table("authors", |t| {
                t.column("id", "bigint", false)
                    .column("name", "text", true)
                    .column("email", "text", true)
                    .pk(&["id"]);
            })
            .table("orders", |t| {
                t.column("id", "bigint", false).pk(&["id"]);
            })
            .build()
    }

    fn alter_set_not_null(table: &str, col: &str) -> IrNode<QualifiedName> {
        IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified(table),
            actions: vec![AlterTableAction::SetNotNull {
                column_name: col.to_string(),
            }],
        })
    }

    fn alter_attach(table: &str, child: &str) -> IrNode<QualifiedName> {
        IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified(table),
            actions: vec![AlterTableAction::AttachPartition {
                child: QualifiedName::unqualified(child),
            }],
        })
    }

    fn alter_detach(table: &str, child: &str) -> IrNode<QualifiedName> {
        IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified(table),
            actions: vec![AlterTableAction::DetachPartition {
                child: QualifiedName::unqualified(child),
                concurrent: false,
            }],
        })
    }

    fn alter_validate(table: &str, constraint: &str) -> IrNode<QualifiedName> {
        IrNode::AlterTable(AlterTable {
            name: QualifiedName::unqualified(table),
            actions: vec![AlterTableAction::ValidateConstraint {
                constraint_name: constraint.to_string(),
            }],
        })
    }

    #[test]
    fn two_consecutive_alters_same_table_fires() {
        let before = existing_catalog();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located_at(alter_set_not_null("authors", "name"), 1),
            located_at(alter_set_not_null("authors", "email"), 3),
        ];

        let findings = RuleId::Pgm023.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn three_consecutive_alters_fires_on_second_and_third() {
        let before = existing_catalog();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located_at(alter_set_not_null("authors", "name"), 1),
            located_at(alter_set_not_null("authors", "email"), 3),
            located_at(
                IrNode::AlterTable(AlterTable {
                    name: QualifiedName::unqualified("authors"),
                    actions: vec![AlterTableAction::DropNotNull {
                        column_name: "id".to_string(),
                    }],
                }),
                5,
            ),
        ];

        let findings = RuleId::Pgm023.check(&stmts, &ctx);
        assert_eq!(findings.len(), 2);
    }

    #[test]
    fn two_alters_different_tables_no_finding() {
        let before = existing_catalog();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located_at(alter_set_not_null("authors", "name"), 1),
            located_at(alter_set_not_null("orders", "id"), 3),
        ];

        let findings = RuleId::Pgm023.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn alters_separated_by_alter_on_different_table_still_fires() {
        // Chain on "authors" is NOT broken by an ALTER on "orders"
        let before = existing_catalog();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located_at(alter_set_not_null("authors", "name"), 1),
            located_at(alter_set_not_null("orders", "id"), 3),
            located_at(alter_set_not_null("authors", "email"), 5),
        ];

        let findings = RuleId::Pgm023.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert!(findings[0].message.contains("authors"));
    }

    #[test]
    fn two_validate_constraint_alters_fires() {
        let before = existing_catalog();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located_at(alter_validate("authors", "chk_name"), 1),
            located_at(alter_validate("authors", "chk_email"), 3),
        ];

        let findings = RuleId::Pgm023.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
    }

    #[test]
    fn schema_qualified_name_fires() {
        let before = CatalogBuilder::new()
            .table("myschema.authors", |t| {
                t.column("id", "bigint", false)
                    .column("name", "text", true)
                    .pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located_at(
                IrNode::AlterTable(AlterTable {
                    name: QualifiedName::qualified("myschema", "authors"),
                    actions: vec![AlterTableAction::SetNotNull {
                        column_name: "name".to_string(),
                    }],
                }),
                1,
            ),
            located_at(
                IrNode::AlterTable(AlterTable {
                    name: QualifiedName::qualified("myschema", "authors"),
                    actions: vec![AlterTableAction::DropNotNull {
                        column_name: "id".to_string(),
                    }],
                }),
                3,
            ),
        ];

        let findings = RuleId::Pgm023.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert!(findings[0].message.contains("myschema.authors"));
    }

    #[test]
    fn single_alter_no_finding() {
        let before = existing_catalog();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(alter_set_not_null("authors", "name"))];

        let findings = RuleId::Pgm023.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn new_table_created_in_changeset_no_finding() {
        let before = Catalog::new();
        let after = existing_catalog();
        lint_ctx!(
            ctx,
            &before,
            &after,
            "migrations/001.sql",
            created: ["authors"]
        );

        let stmts = vec![
            located_at(alter_set_not_null("authors", "name"), 1),
            located_at(alter_set_not_null("authors", "email"), 3),
        ];

        let findings = RuleId::Pgm023.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn alters_broken_by_create_index_on_same_table() {
        let before = existing_catalog();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located_at(alter_set_not_null("authors", "name"), 1),
            located_at(
                IrNode::CreateIndex(CreateIndex {
                    index_name: Some("idx_authors_name".to_string()),
                    table_name: QualifiedName::unqualified("authors"),
                    columns: vec![IndexColumn::Column("name".to_string())],
                    include_columns: vec![],
                    unique: false,
                    concurrent: true,
                    if_not_exists: false,
                    where_clause: None,
                    only: false,
                    access_method: "btree".to_string(),
                }),
                3,
            ),
            located_at(alter_set_not_null("authors", "email"), 5),
        ];

        let findings = RuleId::Pgm023.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn validate_then_set_not_null_different_lock_levels_no_finding() {
        let before = existing_catalog();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located_at(alter_validate("authors", "chk_name"), 1),
            located_at(alter_set_not_null("authors", "name"), 3),
        ];

        let findings = RuleId::Pgm023.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn alters_broken_by_insert_into_same_table() {
        let before = existing_catalog();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located_at(alter_set_not_null("authors", "name"), 1),
            located_at(
                IrNode::InsertInto(InsertInto {
                    table_name: QualifiedName::unqualified("authors"),
                }),
                3,
            ),
            located_at(alter_set_not_null("authors", "email"), 5),
        ];

        let findings = RuleId::Pgm023.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn alters_broken_by_rename_constraint_on_same_table() {
        let before = existing_catalog();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located_at(alter_set_not_null("authors", "name"), 1),
            located_at(
                IrNode::RenameConstraint {
                    table: QualifiedName::unqualified("authors"),
                    old_name: "authors_chk".to_string(),
                    new_name: "authors_name_chk".to_string(),
                },
                3,
            ),
            located_at(alter_set_not_null("authors", "email"), 5),
        ];

        let findings = RuleId::Pgm023.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn set_not_null_then_attach_partition_no_finding() {
        let before = existing_catalog();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located_at(alter_set_not_null("authors", "name"), 1),
            located_at(alter_attach("authors", "authors_p1"), 3),
        ];

        let findings = RuleId::Pgm023.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn two_attach_partition_no_finding() {
        let before = existing_catalog();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located_at(alter_attach("authors", "authors_p1"), 1),
            located_at(alter_attach("authors", "authors_p2"), 3),
        ];

        let findings = RuleId::Pgm023.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn detach_then_attach_no_finding() {
        let before = existing_catalog();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located_at(alter_detach("authors", "authors_p1"), 1),
            located_at(alter_attach("authors", "authors_p1"), 3),
        ];

        let findings = RuleId::Pgm023.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn chain_survives_across_transaction_control() {
        let before = existing_catalog();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located_at(IrNode::TransactionControl(TransactionControl::Begin), 1),
            located_at(alter_set_not_null("authors", "name"), 2),
            located_at(IrNode::TransactionControl(TransactionControl::Commit), 3),
            located_at(IrNode::TransactionControl(TransactionControl::Begin), 4),
            located_at(alter_set_not_null("authors", "email"), 5),
            located_at(IrNode::TransactionControl(TransactionControl::Rollback), 6),
        ];

        let findings = RuleId::Pgm023.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].start_line, 5);
    }

    #[test]
    fn chain_survives_across_attach_partition() {
        let before = existing_catalog();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![
            located_at(alter_set_not_null("authors", "name"), 1),
            located_at(alter_attach("authors", "authors_p1"), 3),
            located_at(alter_set_not_null("authors", "email"), 5),
        ];

        let findings = RuleId::Pgm023.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    const ORDERS_WITH_VALID_NOT_NULL_CHECKS: &str = "
        CREATE TABLE customers (id bigint PRIMARY KEY);
        CREATE TABLE orders (
            id bigint,
            status text,
            customer_id bigint,
            CONSTRAINT orders_id_nn CHECK (id IS NOT NULL),
            CONSTRAINT orders_status_nn CHECK (status IS NOT NULL),
            CONSTRAINT orders_customer_fk FOREIGN KEY (customer_id) REFERENCES customers (id)
        );";

    fn findings_for_change(history: &str, change: &str) -> Vec<Finding> {
        let before = catalog_from_sql(history);
        let after = catalog_from_sql(&format!("{history}\n{change}"));
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");
        RuleId::Pgm023.check(&normalized(parse_sql(change)), &ctx)
    }

    fn reported_lines(history: &str, change: &str) -> Vec<usize> {
        findings_for_change(history, change)
            .into_iter()
            .map(|finding| finding.start_line)
            .collect()
    }

    fn validating_migration_of(rule_doc: &str) -> &str {
        sql_blocks(rule_doc)
            .into_iter()
            .find(|sql| sql.contains("VALIDATE CONSTRAINT"))
            .expect("the rule doc has a sql block with `VALIDATE CONSTRAINT`")
    }

    #[rstest]
    #[case::check_proving_the_column_not_null("DROP CONSTRAINT orders_id_nn")]
    #[case::check_on_another_column("DROP CONSTRAINT orders_status_nn")]
    #[case::foreign_key("DROP CONSTRAINT orders_customer_fk")]
    #[case::constraint_the_catalog_does_not_know("DROP CONSTRAINT orders_unknown")]
    #[case::if_exists("DROP CONSTRAINT IF EXISTS orders_id_nn")]
    #[case::alongside_another_action(
        "ALTER COLUMN status SET DEFAULT 'new', DROP CONSTRAINT orders_id_nn"
    )]
    fn drop_constraint_after_set_not_null_no_finding(#[case] drop_action: &str) {
        let change = format!(
            "ALTER TABLE orders ALTER COLUMN id SET NOT NULL;\n\
             ALTER TABLE orders {drop_action};"
        );

        let findings = findings_for_change(ORDERS_WITH_VALID_NOT_NULL_CHECKS, &change);

        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[rstest]
    #[case::pgm013(include_str!("docs/pgm013.md"))]
    #[case::pgm016(include_str!("docs/pgm016.md"))]
    fn documented_validate_set_not_null_drop_constraint_migration_no_finding(
        #[case] rule_doc: &str,
    ) {
        let validating_migration = validating_migration_of(rule_doc);
        assert!(validating_migration.contains("SET NOT NULL"));
        assert!(validating_migration.contains("DROP CONSTRAINT"));
        let history = "
            CREATE TABLE orders (id bigint, status text);
            ALTER TABLE orders ADD CONSTRAINT orders_id_nn CHECK (id IS NOT NULL) NOT VALID;
            ALTER TABLE orders ADD CONSTRAINT orders_status_nn
                CHECK (status IS NOT NULL) NOT VALID;";

        let findings = findings_for_change(history, validating_migration);

        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[rstest]
    #[case::unnamed("ADD NOT NULL id", &[])]
    #[case::named("ADD CONSTRAINT orders_id_not_null NOT NULL id", &[])]
    #[case::not_valid("ADD CONSTRAINT orders_id_not_null NOT NULL id NOT VALID", &[2])]
    fn drop_constraint_after_add_not_null_table_constraint_fires_only_when_not_valid(
        #[case] add_not_null: &str,
        #[case] expected_lines: &[usize],
    ) {
        let change = format!(
            "ALTER TABLE orders {add_not_null};\n\
             ALTER TABLE orders DROP CONSTRAINT orders_id_nn;"
        );

        assert_eq!(
            reported_lines(ORDERS_WITH_VALID_NOT_NULL_CHECKS, &change),
            expected_lines
        );
    }

    #[rstest]
    #[case::alone("ALTER COLUMN id DROP NOT NULL")]
    #[case::alongside_another_action(
        "ALTER COLUMN status SET DEFAULT 'new', ALTER COLUMN id DROP NOT NULL"
    )]
    fn drop_not_null_after_set_not_null_on_the_same_column_no_finding(#[case] drop_action: &str) {
        let change = format!(
            "ALTER TABLE orders ALTER COLUMN id SET NOT NULL;\n\
             ALTER TABLE orders {drop_action};"
        );

        let lines = reported_lines(ORDERS_WITH_VALID_NOT_NULL_CHECKS, &change);

        assert!(lines.is_empty(), "got {lines:?}");
    }

    #[test]
    fn drop_not_null_after_set_not_null_on_another_column_fires() {
        let lines = reported_lines(
            ORDERS_WITH_VALID_NOT_NULL_CHECKS,
            "ALTER TABLE orders ALTER COLUMN id SET NOT NULL;\n\
             ALTER TABLE orders ALTER COLUMN status DROP NOT NULL;",
        );
        assert_eq!(lines, [2]);
    }

    #[test]
    fn drop_not_null_before_set_not_null_on_the_same_column_fires() {
        let lines = reported_lines(
            ORDERS_WITH_VALID_NOT_NULL_CHECKS,
            "ALTER TABLE orders ALTER COLUMN id DROP NOT NULL;\n\
             ALTER TABLE orders ALTER COLUMN id SET NOT NULL;",
        );
        assert_eq!(lines, [2]);
    }

    #[test]
    fn drop_not_null_of_a_column_set_not_null_two_statements_earlier_starts_a_new_chain() {
        let lines = reported_lines(
            ORDERS_WITH_VALID_NOT_NULL_CHECKS,
            "ALTER TABLE orders ALTER COLUMN id SET NOT NULL;\n\
             ALTER TABLE orders ALTER COLUMN status SET DEFAULT 'new';\n\
             ALTER TABLE orders ALTER COLUMN id DROP NOT NULL;\n\
             ALTER TABLE orders ALTER COLUMN status DROP DEFAULT;",
        );
        assert_eq!(lines, [2, 4]);
    }

    #[test]
    fn drop_constraint_before_set_not_null_fires() {
        let change = "ALTER TABLE orders DROP CONSTRAINT orders_id_nn;\n\
                      ALTER TABLE orders ALTER COLUMN id SET NOT NULL;";

        let findings = findings_for_change(ORDERS_WITH_VALID_NOT_NULL_CHECKS, change);

        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn two_drop_constraints_fire() {
        let change = "ALTER TABLE orders DROP CONSTRAINT orders_id_nn;\n\
                      ALTER TABLE orders DROP CONSTRAINT orders_status_nn;";

        assert_eq!(
            reported_lines(ORDERS_WITH_VALID_NOT_NULL_CHECKS, change),
            [2]
        );
    }

    #[test]
    fn drop_constraint_after_set_not_null_ends_the_chain_it_cannot_join() {
        let change = "ALTER TABLE orders ALTER COLUMN id SET NOT NULL;\n\
                      ALTER TABLE orders ALTER COLUMN status SET DEFAULT 'new';\n\
                      ALTER TABLE orders DROP CONSTRAINT orders_id_nn;";

        let findings = findings_for_change(ORDERS_WITH_VALID_NOT_NULL_CHECKS, change);

        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn statements_after_the_drop_constraint_combine_with_it_not_with_the_set_not_null() {
        let change = "ALTER TABLE orders ALTER COLUMN id SET NOT NULL;\n\
                      ALTER TABLE orders DROP CONSTRAINT orders_id_nn;\n\
                      ALTER TABLE orders ALTER COLUMN status SET NOT NULL;\n\
                      ALTER TABLE orders DROP CONSTRAINT orders_status_nn;\n\
                      ALTER TABLE orders ALTER COLUMN status SET DEFAULT 'new';";

        let findings = findings_for_change(ORDERS_WITH_VALID_NOT_NULL_CHECKS, change);

        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn drop_constraint_on_another_table_than_the_set_not_null_fires() {
        let change = "ALTER TABLE orders ALTER COLUMN id SET NOT NULL;\n\
                      ALTER TABLE customers DROP CONSTRAINT customers_unknown;\n\
                      ALTER TABLE customers DROP CONSTRAINT customers_other;\n\
                      ALTER TABLE orders ALTER COLUMN status SET NOT NULL;";

        assert_eq!(
            reported_lines(ORDERS_WITH_VALID_NOT_NULL_CHECKS, change),
            [3, 4]
        );
    }
}
