#![doc = include_str!("docs/pgm013.md")]

use crate::catalog::Catalog;
use crate::catalog::replay::map_with_index_and_state_before_if_needed;
use crate::message::finding_message;
use crate::parser::ir::{AlterTableAction, IrNode, Located};
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str =
    "SET NOT NULL on existing table requires ACCESS EXCLUSIVE lock";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm013.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Critical;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    map_with_index_and_state_before_if_needed(
        ctx.catalog_before,
        statements,
        sets_not_null,
        |state, index, stmt| statement_findings(&rule, state, index, stmt, ctx),
    )
    .into_iter()
    .flatten()
    .collect()
}

/// True for an `ALTER TABLE` with a `SET NOT NULL` action, so a unit without
/// one needs no replay: [`statement_findings`] reports nothing else.
fn sets_not_null(node: &IrNode) -> bool {
    matches!(
        node,
        IrNode::AlterTable(at)
            if at
                .actions
                .iter()
                .any(|action| matches!(action, AlterTableAction::SetNotNull { .. }))
    )
}

/// The findings for `stmt`, where `state` is the catalog just before it. A
/// valid CHECK that proves the column is not null, from an earlier migration
/// or from earlier in this one, lets PostgreSQL skip the scan. A CHECK the
/// statement itself drops does not: PostgreSQL runs every `DROP CONSTRAINT`
/// of an `ALTER TABLE` before its `SET NOT NULL`, whatever the written order.
///
/// On a column that is NOT NULL already the statement scans nothing, so it is
/// not reported, unless the statement itself may make the column nullable
/// first. PostgreSQL runs the drops of an `ALTER TABLE` before its
/// `SET NOT NULL`, whatever the written order, and then scans the table: a
/// `DROP NOT NULL` of the column, a `DROP COLUMN` of it that an `ADD COLUMN`
/// follows, and PostgreSQL 18's `DROP CONSTRAINT` of the column's not-null
/// constraint. The catalog keeps no not-null constraint names, so any
/// `DROP CONSTRAINT` of a name the table does not have there counts
/// (`verify/tests/other/pgm013_set_not_null_on_not_null_column.sql`, and
/// `pgm013_add_not_null_on_not_null_column.sql` for the PostgreSQL 18 forms).
fn statement_findings(
    rule: &impl Rule,
    state: &Catalog,
    statement_index: usize,
    stmt: &Located<IrNode>,
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let IrNode::AlterTable(at) = &stmt.node else {
        return Vec::new();
    };
    if !ctx
        .table_before_unit(statement_index, at.name.relation())
        .is_existing()
    {
        return Vec::new();
    }
    let table = state.get_table(at.name.relation());
    let dropped_constraints: Vec<&str> = at
        .actions
        .iter()
        .filter_map(|action| match action {
            AlterTableAction::DropConstraint { constraint_name } => Some(constraint_name.as_str()),
            _ => None,
        })
        .collect();
    let proven_not_null = |column: &str| {
        table.is_some_and(|t| {
            t.valid_checks_proving_not_null(column)
                .any(|check| !dropped_constraints.contains(&check))
        })
    };
    let already_not_null = |column: &str| {
        table.is_some_and(|t| {
            let may_be_made_nullable_by_the_statement =
                at.actions.iter().any(|action| match action {
                    AlterTableAction::DropNotNull { column_name } => column_name == column,
                    AlterTableAction::DropColumn { name } => name == column,
                    AlterTableAction::DropConstraint { constraint_name } => {
                        t.get_constraint(constraint_name).is_none()
                    }
                    _ => false,
                });
            !may_be_made_nullable_by_the_statement
                && t.get_column(column).is_some_and(|col| !col.nullable)
        })
    };
    at.actions
        .iter()
        .filter_map(|action| match action {
            AlterTableAction::SetNotNull { column_name }
                if !already_not_null(column_name) && !proven_not_null(column_name) =>
            {
                Some(ctx.with_unseen_table_note(
                    &at.name,
                    rule.make_finding(
                        finding_message!(
                            "SET NOT NULL on column '{col}' of existing table '{table}' \
                             requires an ACCESS EXCLUSIVE lock and full table scan. \
                             Use a CHECK constraint with NOT VALID, validate it, \
                             then set NOT NULL.",
                            col = column_name,
                            table = at.name.display_name()
                        ),
                        ctx.file,
                        &stmt.span,
                    ),
                ))
            }
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::catalog::builder::CatalogBuilder;
    use crate::parser::ir::*;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{catalog_from_sql, lint_ctx, located, normalized, replayed};
    use rstest::rstest;

    const STATUS_SET_NOT_NULL_MESSAGE: &str = "SET NOT NULL on column 'status' of existing table \
        'orders' requires an ACCESS EXCLUSIVE lock and full table scan. Use a CHECK constraint \
        with NOT VALID, validate it, then set NOT NULL.";

    #[rstest]
    #[case::unnamed("ALTER TABLE orders ADD NOT NULL status;", &[STATUS_SET_NOT_NULL_MESSAGE])]
    #[case::named(
        "ALTER TABLE orders ADD CONSTRAINT orders_status_nn NOT NULL status;",
        &[STATUS_SET_NOT_NULL_MESSAGE]
    )]
    #[case::not_valid(
        "ALTER TABLE orders ADD CONSTRAINT orders_status_nn NOT NULL status NOT VALID;",
        &[]
    )]
    fn add_not_null_table_constraint_on_existing_table_is_set_not_null_unless_not_valid(
        #[case] sql: &str,
        #[case] expected: &[&str],
    ) {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("status", "text", true)
                    .pk(&["id"]);
            })
            .build();
        let stmts = normalized(parse_sql(sql));
        let after = replayed(&before, &stmts);
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let messages: Vec<String> = RuleId::Pgm013
            .check(&stmts, &ctx)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect();
        assert_eq!(messages, expected);
    }

    #[test]
    fn test_set_not_null_on_existing_table_fires() {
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
            actions: vec![AlterTableAction::SetNotNull {
                column_name: "status".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm013.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_set_not_null_on_new_table_no_finding() {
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
            actions: vec![AlterTableAction::SetNotNull {
                column_name: "status".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm013.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_set_not_null_fires_when_the_history_never_creates_the_table() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::SetNotNull {
                column_name: "status".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm013.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    const ORDERS: &str =
        "CREATE TABLE orders (id bigint PRIMARY KEY, status text, region text, \"Note\" text);";
    const ADD_STATUS_CHECK_NOT_VALID: &str = "ALTER TABLE orders ADD CONSTRAINT orders_status_nn \
         CHECK (status IS NOT NULL) NOT VALID;";
    const VALIDATE_STATUS_CHECK: &str = "ALTER TABLE orders VALIDATE CONSTRAINT orders_status_nn;";
    const SET_STATUS_NOT_NULL: &str = "ALTER TABLE orders ALTER COLUMN status SET NOT NULL;";
    const INVOICES_WITH_VALID_STATUS_CHECK: &str = "
        CREATE TABLE invoices (id bigint PRIMARY KEY, status text);
        ALTER TABLE invoices ADD CONSTRAINT invoices_status_nn
            CHECK (status IS NOT NULL) NOT VALID;
        ALTER TABLE invoices VALIDATE CONSTRAINT invoices_status_nn;";
    const AUDIT_ORDERS_WITH_VALID_STATUS_CHECK: &str = "
        CREATE SCHEMA audit;
        CREATE TABLE audit.orders (id bigint PRIMARY KEY, status text);
        ALTER TABLE audit.orders ADD CONSTRAINT orders_status_nn
            CHECK (status IS NOT NULL) NOT VALID;
        ALTER TABLE audit.orders VALIDATE CONSTRAINT orders_status_nn;";

    fn findings_for_change(history: &str, change: &str, in_tool_transaction: bool) -> Vec<Finding> {
        let before = catalog_from_sql(history);
        let after = catalog_from_sql(&format!("{history}\n{change}"));
        lint_ctx!(ctx, &before, &after, "migrations/002.sql", txn: in_tool_transaction);
        RuleId::Pgm013.check(&normalized(parse_sql(change)), &ctx)
    }

    #[rstest]
    fn test_set_not_null_after_check_validated_earlier_in_the_unit_no_finding(
        #[values(true, false)] in_tool_transaction: bool,
    ) {
        let change =
            format!("{ADD_STATUS_CHECK_NOT_VALID}\n{VALIDATE_STATUS_CHECK}\n{SET_STATUS_NOT_NULL}");

        let findings = findings_for_change(ORDERS, &change, in_tool_transaction);

        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[rstest]
    #[case::validated_in_an_earlier_unit(
        &format!("{ORDERS}\n{ADD_STATUS_CHECK_NOT_VALID}\n{VALIDATE_STATUS_CHECK}"),
        SET_STATUS_NOT_NULL.to_string(),
    )]
    #[case::added_in_an_earlier_unit_and_validated_in_this_one(
        &format!("{ORDERS}\n{ADD_STATUS_CHECK_NOT_VALID}"),
        format!("{VALIDATE_STATUS_CHECK}\n{SET_STATUS_NOT_NULL}"),
    )]
    #[case::added_valid_earlier_in_the_unit(
        ORDERS,
        format!(
            "ALTER TABLE orders ADD CONSTRAINT orders_status_nn CHECK (status IS NOT NULL);\n\
             {SET_STATUS_NOT_NULL}"
        ),
    )]
    #[case::column_renamed_after_the_check_was_validated(
        &format!("{ORDERS}\n{ADD_STATUS_CHECK_NOT_VALID}\n{VALIDATE_STATUS_CHECK}"),
        "ALTER TABLE orders RENAME COLUMN status TO state;\n\
         ALTER TABLE orders ALTER COLUMN state SET NOT NULL;"
            .to_string(),
    )]
    #[case::quoted_column_name(
        ORDERS,
        "ALTER TABLE orders ADD CONSTRAINT orders_note_nn CHECK (\"Note\" IS NOT NULL) NOT VALID;\n\
         ALTER TABLE orders VALIDATE CONSTRAINT orders_note_nn;\n\
         ALTER TABLE orders ALTER COLUMN \"Note\" SET NOT NULL;"
            .to_string(),
    )]
    #[case::redundantly_parenthesized_check(
        ORDERS,
        format!(
            "ALTER TABLE orders ADD CONSTRAINT orders_status_nn \
             CHECK ((status IS NOT NULL)) NOT VALID;\n\
             {VALIDATE_STATUS_CHECK}\n{SET_STATUS_NOT_NULL}"
        ),
    )]
    #[case::postfix_notnull_check(
        ORDERS,
        format!(
            "ALTER TABLE orders ADD CONSTRAINT orders_status_nn CHECK (status NOTNULL) NOT VALID;\n\
             {VALIDATE_STATUS_CHECK}\n{SET_STATUS_NOT_NULL}"
        ),
    )]
    #[case::schema_qualified_table(
        AUDIT_ORDERS_WITH_VALID_STATUS_CHECK,
        "ALTER TABLE audit.orders ALTER COLUMN status SET NOT NULL;".to_string(),
    )]
    #[case::statement_drops_another_constraint(
        &format!(
            "{ORDERS}\n{ADD_STATUS_CHECK_NOT_VALID}\n{VALIDATE_STATUS_CHECK}\n\
             ALTER TABLE orders ADD CONSTRAINT orders_region_nn CHECK (region <> '');"
        ),
        "ALTER TABLE orders ALTER COLUMN status SET NOT NULL, DROP CONSTRAINT orders_region_nn;"
            .to_string(),
    )]
    fn test_set_not_null_proven_by_a_valid_check_no_finding(
        #[case] history: &str,
        #[case] change: String,
    ) {
        let findings = findings_for_change(history, &change, true);

        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[rstest]
    #[case::check_left_not_valid(
        "check_left_not_valid",
        ORDERS,
        format!("{ADD_STATUS_CHECK_NOT_VALID}\n{SET_STATUS_NOT_NULL}"),
    )]
    #[case::validated_check_on_another_column(
        "validated_check_on_another_column",
        ORDERS,
        format!(
            "ALTER TABLE orders ADD CONSTRAINT orders_region_nn \
             CHECK (region IS NOT NULL) NOT VALID;\n\
             ALTER TABLE orders VALIDATE CONSTRAINT orders_region_nn;\n\
             {SET_STATUS_NOT_NULL}"
        ),
    )]
    #[case::validated_check_on_another_table(
        "validated_check_on_another_table",
        &format!("{ORDERS}\n{INVOICES_WITH_VALID_STATUS_CHECK}"),
        SET_STATUS_NOT_NULL.to_string(),
    )]
    #[case::validated_check_on_a_table_of_the_same_name_in_another_schema(
        "validated_check_on_a_table_of_the_same_name_in_another_schema",
        &format!("{ORDERS}\n{AUDIT_ORDERS_WITH_VALID_STATUS_CHECK}"),
        SET_STATUS_NOT_NULL.to_string(),
    )]
    #[case::validated_check_dropped_before(
        "validated_check_dropped_before",
        ORDERS,
        format!(
            "{ADD_STATUS_CHECK_NOT_VALID}\n{VALIDATE_STATUS_CHECK}\n\
             ALTER TABLE orders DROP CONSTRAINT orders_status_nn;\n\
             {SET_STATUS_NOT_NULL}"
        ),
    )]
    #[case::validated_check_dropped_by_the_statement_after_set_not_null(
        "validated_check_dropped_by_the_statement_after_set_not_null",
        ORDERS,
        format!(
            "{ADD_STATUS_CHECK_NOT_VALID}\n{VALIDATE_STATUS_CHECK}\n\
             ALTER TABLE orders ALTER COLUMN status SET NOT NULL, \
             DROP CONSTRAINT orders_status_nn;"
        ),
    )]
    #[case::validated_check_dropped_by_the_statement_before_set_not_null(
        "validated_check_dropped_by_the_statement_before_set_not_null",
        ORDERS,
        format!(
            "{ADD_STATUS_CHECK_NOT_VALID}\n{VALIDATE_STATUS_CHECK}\n\
             ALTER TABLE orders DROP CONSTRAINT orders_status_nn, \
             ALTER COLUMN status SET NOT NULL;"
        ),
    )]
    #[case::check_validated_by_the_statement(
        "check_validated_by_the_statement",
        ORDERS,
        format!(
            "{ADD_STATUS_CHECK_NOT_VALID}\n\
             ALTER TABLE orders VALIDATE CONSTRAINT orders_status_nn, \
             ALTER COLUMN status SET NOT NULL;"
        ),
    )]
    #[case::check_added_by_the_statement(
        "check_added_by_the_statement",
        ORDERS,
        "ALTER TABLE orders ADD CONSTRAINT orders_status_nn CHECK (status IS NOT NULL), \
         ALTER COLUMN status SET NOT NULL;"
            .to_string(),
    )]
    #[case::validated_check_with_further_conditions(
        "validated_check_with_further_conditions",
        ORDERS,
        format!(
            "ALTER TABLE orders ADD CONSTRAINT orders_status_nn \
             CHECK (status IS NOT NULL AND region IS NOT NULL) NOT VALID;\n\
             {VALIDATE_STATUS_CHECK}\n{SET_STATUS_NOT_NULL}"
        ),
    )]
    fn test_set_not_null_without_a_valid_check_proving_it_fires(
        #[case] name: &str,
        #[case] history: &str,
        #[case] change: String,
    ) {
        let findings = findings_for_change(history, &change, true);

        insta::assert_yaml_snapshot!(format!("fires_{name}"), findings);
    }

    #[test]
    fn set_not_null_on_a_column_the_catalog_holds_as_not_null_no_finding() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("id", "integer", false)
                    .column("status", "text", false)
                    .pk(&["id"]);
            })
            .build();
        let stmts = normalized(parse_sql(SET_STATUS_NOT_NULL));
        let after = replayed(&before, &stmts);
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let findings = RuleId::Pgm013.check(&stmts, &ctx);

        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[rstest]
    #[case::declared_not_null("CREATE TABLE t (id bigint PRIMARY KEY, v text NOT NULL);", "v")]
    #[case::set_not_null_by_an_earlier_migration(
        "CREATE TABLE t (id bigint, v text); ALTER TABLE t ALTER COLUMN v SET NOT NULL;",
        "v"
    )]
    #[case::added_not_null_by_an_earlier_migration(
        "CREATE TABLE t (id bigint, v text); ALTER TABLE t ADD NOT NULL v;",
        "v"
    )]
    #[case::primary_key_written_on_the_column(
        "CREATE TABLE t (id bigint PRIMARY KEY, v text);",
        "id"
    )]
    #[case::primary_key_written_at_table_level(
        "CREATE TABLE t (id bigint, v text, PRIMARY KEY (id, v));",
        "v"
    )]
    #[case::primary_key_added_by_an_earlier_migration(
        "CREATE TABLE t (id bigint, v text); ALTER TABLE t ADD PRIMARY KEY (id);",
        "id"
    )]
    #[case::column_of_a_primary_key_that_was_dropped(
        "CREATE TABLE t (id bigint, v text, CONSTRAINT t_pkey PRIMARY KEY (id));
         ALTER TABLE t DROP CONSTRAINT t_pkey;",
        "id"
    )]
    #[case::identity_always(
        "CREATE TABLE t (id bigint GENERATED ALWAYS AS IDENTITY, v text);",
        "id"
    )]
    #[case::identity_by_default(
        "CREATE TABLE t (id bigint GENERATED BY DEFAULT AS IDENTITY, v text);",
        "id"
    )]
    #[case::identity_column_added_by_an_earlier_migration(
        "CREATE TABLE t (v text); ALTER TABLE t ADD COLUMN id bigint GENERATED ALWAYS AS IDENTITY;",
        "id"
    )]
    #[case::serial("CREATE TABLE t (id bigserial, v text);", "id")]
    #[case::renamed_after_it_was_declared_not_null(
        "CREATE TABLE t (id bigint, old_v text NOT NULL); ALTER TABLE t RENAME COLUMN old_v TO v;",
        "v"
    )]
    fn set_not_null_on_a_column_that_is_already_not_null_no_finding(
        #[case] history: &str,
        #[case] column: &str,
        #[values(
            "ALTER TABLE t ALTER COLUMN {column} SET NOT NULL;",
            "ALTER TABLE t ADD NOT NULL {column};",
            "ALTER TABLE t ADD CONSTRAINT t_not_null NOT NULL {column};"
        )]
        statement: &str,
    ) {
        let change = statement.replace("{column}", column);

        let findings = findings_for_change(history, &change, true);

        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[rstest]
    #[case::statement_drops_not_null_on_another_column(
        "CREATE TABLE t (id bigint PRIMARY KEY, v text NOT NULL, w text NOT NULL);",
        "ALTER TABLE t ALTER COLUMN w DROP NOT NULL, ALTER COLUMN v SET NOT NULL;"
    )]
    #[case::statement_drops_another_column(
        "CREATE TABLE t (id bigint PRIMARY KEY, v text NOT NULL, w text NOT NULL);",
        "ALTER TABLE t DROP COLUMN w, ALTER COLUMN v SET NOT NULL;"
    )]
    #[case::statement_drops_a_check_the_catalog_has(
        "CREATE TABLE t (id bigint PRIMARY KEY, v text NOT NULL, CONSTRAINT t_v_filled CHECK (v <> ''));",
        "ALTER TABLE t DROP CONSTRAINT t_v_filled, ALTER COLUMN v SET NOT NULL;"
    )]
    #[case::partition_whose_partitioned_parent_dropped_not_null_with_only(
        "CREATE TABLE p (id bigint NOT NULL, v text NOT NULL) PARTITION BY RANGE (id);
         CREATE TABLE t PARTITION OF p FOR VALUES FROM (0) TO (10);
         ALTER TABLE ONLY p ALTER COLUMN v DROP NOT NULL;",
        "ALTER TABLE t ALTER COLUMN v SET NOT NULL;"
    )]
    #[case::partition_detached_before_its_partitioned_parent_dropped_not_null(
        "CREATE TABLE p (id bigint NOT NULL, v text NOT NULL) PARTITION BY RANGE (id);
         CREATE TABLE t PARTITION OF p FOR VALUES FROM (0) TO (10);
         ALTER TABLE p DETACH PARTITION t;
         ALTER TABLE p ALTER COLUMN v DROP NOT NULL;",
        "ALTER TABLE t ALTER COLUMN v SET NOT NULL;"
    )]
    #[case::partition_after_its_partitioned_parent_set_not_null_again(
        "CREATE TABLE p (id bigint NOT NULL, v text NOT NULL) PARTITION BY RANGE (id);
         CREATE TABLE t PARTITION OF p FOR VALUES FROM (0) TO (10);
         ALTER TABLE p ALTER COLUMN v DROP NOT NULL;
         ALTER TABLE p ALTER COLUMN v SET NOT NULL;",
        "ALTER TABLE t ALTER COLUMN v SET NOT NULL;"
    )]
    fn set_not_null_on_a_not_null_column_that_nothing_made_nullable_no_finding(
        #[case] history: &str,
        #[case] change: &str,
    ) {
        let findings = findings_for_change(history, change, true);

        assert!(findings.is_empty(), "got {findings:?}");
    }

    const V_SET_NOT_NULL_MESSAGE: &str = "SET NOT NULL on column 'v' of existing table 't' \
        requires an ACCESS EXCLUSIVE lock and full table scan. Use a CHECK constraint with \
        NOT VALID, validate it, then set NOT NULL.";

    fn reported_lines(history: &str, change: &str) -> Vec<usize> {
        findings_for_change(history, change, true)
            .into_iter()
            .map(|finding| finding.start_line)
            .collect()
    }

    #[rstest]
    #[case::set_not_null_twice(
        "ALTER TABLE t ALTER COLUMN v SET NOT NULL;\nALTER TABLE t ALTER COLUMN v SET NOT NULL;"
    )]
    #[case::set_not_null_then_add_not_null(
        "ALTER TABLE t ALTER COLUMN v SET NOT NULL;\nALTER TABLE t ADD NOT NULL v;"
    )]
    #[case::add_not_null_then_set_not_null(
        "ALTER TABLE t ADD NOT NULL v;\nALTER TABLE t ALTER COLUMN v SET NOT NULL;"
    )]
    #[case::set_not_null_then_set_not_null_after_a_rename(
        "ALTER TABLE t ALTER COLUMN v SET NOT NULL;\nALTER TABLE t RENAME COLUMN v TO w;\n\
         ALTER TABLE t ALTER COLUMN w SET NOT NULL;"
    )]
    fn only_the_first_set_not_null_on_a_nullable_column_in_a_file_is_reported(
        #[case] change: &str,
    ) {
        let lines = reported_lines("CREATE TABLE t (id bigint PRIMARY KEY, v text);", change);

        assert_eq!(lines, [1]);
    }

    #[rstest]
    #[case::add_primary_key("ALTER TABLE t ADD PRIMARY KEY (v);")]
    #[case::add_primary_key_using_index(
        "CREATE UNIQUE INDEX CONCURRENTLY t_v_idx ON t (v);\n\
         ALTER TABLE t ADD CONSTRAINT t_pkey PRIMARY KEY USING INDEX t_v_idx;"
    )]
    fn set_not_null_on_a_column_a_primary_key_added_earlier_in_the_file_holds_no_finding(
        #[case] add_key: &str,
    ) {
        let change = format!("{add_key}\nALTER TABLE t ALTER COLUMN v SET NOT NULL;");

        let findings = findings_for_change("CREATE TABLE t (id bigint, v text);", &change, true);

        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[rstest]
    #[case::dropped_by_an_earlier_migration(
        "CREATE TABLE t (id bigint PRIMARY KEY, v text NOT NULL);
         ALTER TABLE t ALTER COLUMN v DROP NOT NULL;",
        "ALTER TABLE t ALTER COLUMN v SET NOT NULL;",
        1
    )]
    #[case::dropped_earlier_in_the_file(
        "CREATE TABLE t (id bigint PRIMARY KEY, v text NOT NULL);",
        "ALTER TABLE t ALTER COLUMN v DROP NOT NULL;\nALTER TABLE t ALTER COLUMN v SET NOT NULL;",
        2
    )]
    #[case::dropped_by_the_statement_before_set_not_null(
        "CREATE TABLE t (id bigint PRIMARY KEY, v text NOT NULL);",
        "ALTER TABLE t ALTER COLUMN v DROP NOT NULL, ALTER COLUMN v SET NOT NULL;",
        1
    )]
    #[case::dropped_by_the_statement_after_set_not_null(
        "CREATE TABLE t (id bigint PRIMARY KEY, v text NOT NULL);",
        "ALTER TABLE t ALTER COLUMN v SET NOT NULL, ALTER COLUMN v DROP NOT NULL;",
        1
    )]
    #[case::dropped_by_the_statement_before_add_not_null(
        "CREATE TABLE t (id bigint PRIMARY KEY, v text NOT NULL);",
        "ALTER TABLE t ALTER COLUMN v DROP NOT NULL, ADD NOT NULL v;",
        1
    )]
    #[case::column_dropped_and_added_again_by_the_statement(
        "CREATE TABLE t (id bigint PRIMARY KEY, v text NOT NULL);",
        "ALTER TABLE t DROP COLUMN v, ADD COLUMN v text DEFAULT 'y', ALTER COLUMN v SET NOT NULL;",
        1
    )]
    #[case::statement_drops_a_constraint_the_catalog_does_not_have_before_set_not_null(
        "CREATE TABLE t (id bigint PRIMARY KEY, v text NOT NULL);",
        "ALTER TABLE t DROP CONSTRAINT t_v_not_null, ALTER COLUMN v SET NOT NULL;",
        1
    )]
    #[case::statement_drops_a_constraint_the_catalog_does_not_have_before_add_not_null(
        "CREATE TABLE t (id bigint PRIMARY KEY, v text NOT NULL);",
        "ALTER TABLE t DROP CONSTRAINT t_v_not_null, ADD NOT NULL v;",
        1
    )]
    #[case::partition_whose_partitioned_parent_dropped_not_null_in_an_earlier_migration(
        "CREATE TABLE p (id bigint NOT NULL, v text NOT NULL) PARTITION BY RANGE (id);
         CREATE TABLE t PARTITION OF p FOR VALUES FROM (0) TO (10);
         ALTER TABLE p ALTER COLUMN v DROP NOT NULL;",
        "ALTER TABLE t ALTER COLUMN v SET NOT NULL;",
        1
    )]
    #[case::partition_whose_partitioned_parent_dropped_not_null_earlier_in_the_file(
        "CREATE TABLE p (id bigint NOT NULL, v text NOT NULL) PARTITION BY RANGE (id);
         CREATE TABLE t PARTITION OF p FOR VALUES FROM (0) TO (10);",
        "ALTER TABLE p ALTER COLUMN v DROP NOT NULL;\nALTER TABLE t ALTER COLUMN v SET NOT NULL;",
        2
    )]
    #[case::not_null_on_another_column_only(
        "CREATE TABLE t (id bigint PRIMARY KEY, v text, w text NOT NULL);",
        "ALTER TABLE t ALTER COLUMN v SET NOT NULL;",
        1
    )]
    #[case::not_null_on_the_column_of_another_table_only(
        "CREATE TABLE t (id bigint PRIMARY KEY, v text);
         CREATE TABLE u (id bigint PRIMARY KEY, v text NOT NULL);",
        "ALTER TABLE t ALTER COLUMN v SET NOT NULL;",
        1
    )]
    #[case::not_null_on_a_table_of_the_same_name_in_another_schema_only(
        "CREATE TABLE t (id bigint PRIMARY KEY, v text);
         CREATE SCHEMA audit;
         CREATE TABLE audit.t (id bigint PRIMARY KEY, v text NOT NULL);",
        "ALTER TABLE t ALTER COLUMN v SET NOT NULL;",
        1
    )]
    #[case::include_column_of_the_primary_key(
        "CREATE TABLE t (id bigint, v text, PRIMARY KEY (id) INCLUDE (v));",
        "ALTER TABLE t ALTER COLUMN v SET NOT NULL;",
        1
    )]
    #[case::column_the_table_does_not_have(
        "CREATE TABLE t (id bigint PRIMARY KEY, w text NOT NULL);",
        "ALTER TABLE t ALTER COLUMN v SET NOT NULL;",
        1
    )]
    #[case::not_null_constraint_added_not_valid_by_an_earlier_migration(
        "CREATE TABLE t (id bigint PRIMARY KEY, v text);
         ALTER TABLE t ADD CONSTRAINT t_v_nn NOT NULL v NOT VALID;",
        "ALTER TABLE t ALTER COLUMN v SET NOT NULL;",
        1
    )]
    fn set_not_null_on_a_column_not_known_to_be_not_null_fires(
        #[case] history: &str,
        #[case] change: &str,
        #[case] reported_line: usize,
    ) {
        let findings = findings_for_change(history, change, true);

        let reported: Vec<(usize, &str)> = findings
            .iter()
            .map(|finding| (finding.start_line, finding.message.as_str()))
            .collect();
        assert_eq!(reported, [(reported_line, V_SET_NOT_NULL_MESSAGE)]);
    }

    #[test]
    fn every_set_not_null_on_a_table_the_history_never_creates_is_reported() {
        let lines = reported_lines(
            "",
            "ALTER TABLE t ALTER COLUMN v SET NOT NULL;\nALTER TABLE t ALTER COLUMN v SET NOT NULL;",
        );

        assert_eq!(lines, [1, 2]);
    }

    #[test]
    fn set_not_null_on_a_not_null_column_does_not_hide_one_on_a_nullable_column_of_the_statement() {
        let findings = findings_for_change(
            "CREATE TABLE t (id bigint PRIMARY KEY, v text, w text NOT NULL);",
            "ALTER TABLE t ALTER COLUMN w SET NOT NULL, ALTER COLUMN v SET NOT NULL;",
            true,
        );

        let messages: Vec<&str> = findings.iter().map(|f| f.message.as_str()).collect();
        assert_eq!(messages, [V_SET_NOT_NULL_MESSAGE]);
    }

    const ADD_STATUS_NOT_NULL: &str = "ALTER TABLE orders ADD NOT NULL status;";

    #[rstest]
    #[case::unnamed_after_check_validated_earlier_in_the_unit(
        format!("{ADD_STATUS_CHECK_NOT_VALID}\n{VALIDATE_STATUS_CHECK}\n{ADD_STATUS_NOT_NULL}"),
        &[],
    )]
    #[case::named_after_check_validated_earlier_in_the_unit(
        format!(
            "{ADD_STATUS_CHECK_NOT_VALID}\n{VALIDATE_STATUS_CHECK}\n\
             ALTER TABLE orders ADD CONSTRAINT orders_status_not_null NOT NULL status;"
        ),
        &[],
    )]
    #[case::after_check_left_not_valid(
        format!("{ADD_STATUS_CHECK_NOT_VALID}\n{ADD_STATUS_NOT_NULL}"),
        &[STATUS_SET_NOT_NULL_MESSAGE],
    )]
    #[case::statement_drops_the_validated_check(
        format!(
            "{ADD_STATUS_CHECK_NOT_VALID}\n{VALIDATE_STATUS_CHECK}\n\
             ALTER TABLE orders ADD NOT NULL status, DROP CONSTRAINT orders_status_nn;"
        ),
        &[STATUS_SET_NOT_NULL_MESSAGE],
    )]
    #[case::not_valid_after_check_left_not_valid(
        format!(
            "{ADD_STATUS_CHECK_NOT_VALID}\n\
             ALTER TABLE orders ADD CONSTRAINT orders_status_not_null NOT NULL status NOT VALID;"
        ),
        &[],
    )]
    #[case::not_valid_after_check_validated_earlier_in_the_unit(
        format!(
            "{ADD_STATUS_CHECK_NOT_VALID}\n{VALIDATE_STATUS_CHECK}\n\
             ALTER TABLE orders ADD CONSTRAINT orders_status_not_null NOT NULL status NOT VALID;"
        ),
        &[],
    )]
    fn add_not_null_table_constraint_is_reported_unless_a_valid_check_proves_it_or_it_is_not_valid(
        #[case] change: String,
        #[case] expected: &[&str],
    ) {
        let messages: Vec<String> = findings_for_change(ORDERS, &change, true)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect();

        assert_eq!(messages, expected);
    }
}
