#![doc = include_str!("docs/pgm107.md")]

use crate::catalog::Catalog;
use crate::catalog::replay::map_with_state_before_if_needed;
use crate::catalog::types::{ColumnState, TableState};
use crate::message::finding_message;
use crate::parser::ir::{
    AlterTable, AlterTableAction, ColumnDef, CreateTable, DefaultExpr, GeneratedColumn, IrNode,
    Located, TableConstraint, TypeName,
};
use crate::rules::using_index::UsingIndex;
use crate::rules::{Finding, LintContext, Rule, Severity};

pub(super) const DESCRIPTION: &str =
    "Primary key column uses integer or smallint instead of bigint";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm107.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Major;

/// Returns `true` for integer types that are too small for a primary key.
fn is_small_int_type(type_name: &str) -> bool {
    matches!(type_name, "int2" | "int4" | "smallint" | "integer")
}

/// Human-readable label for the flagged type.
fn display_type(type_name: &str) -> &str {
    match type_name {
        "int2" | "smallint" => "smallint",
        "int4" | "integer" => "integer",
        _ => type_name,
    }
}

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    map_with_state_before_if_needed(
        ctx.catalog_before,
        statements,
        adds_a_primary_key,
        |state, stmt| statement_findings(&rule, state, stmt, ctx),
    )
    .into_iter()
    .flatten()
    .collect()
}

/// The findings for `stmt`, where `state` is the catalog just before it.
fn statement_findings(
    rule: &impl Rule,
    state: &Catalog,
    stmt: &Located<IrNode>,
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    let (table, columns) = match &stmt.node {
        IrNode::CreateTable(ct) => (&ct.name, exhaustible_key_columns_of_created_table(ct)),
        IrNode::AlterTable(at) => (&at.name, exhaustible_key_columns_of_added_keys(state, at)),
        _ => return Vec::new(),
    };
    columns
        .into_iter()
        .map(|(name, column)| {
            rule.make_finding(
                finding_message!(
                    "Primary key column '{column}' on '{table}' uses {type_name}. \
                     Consider using bigint to avoid exhausting the \
                     integer range on high-write tables.",
                    column = name,
                    table = table.display_name(),
                    type_name = display_type(&column.type_name.name)
                ),
                ctx.file,
                &stmt.span,
            )
        })
        .collect()
}

/// What decides whether a key column can run out of values: its type, and
/// whether PostgreSQL fills it from a sequence.
#[derive(Clone, Copy)]
struct KeyColumn<'a> {
    type_name: &'a TypeName,
    default_expr: Option<&'a DefaultExpr>,
    is_identity: bool,
}

impl<'a> KeyColumn<'a> {
    /// The column as a `CREATE TABLE` or `ADD COLUMN` defines it. A serial
    /// column has the `nextval()` default the parser gives it.
    fn of_definition(column: &'a ColumnDef) -> Self {
        Self {
            type_name: &column.type_name,
            default_expr: column.default_expr.as_ref(),
            is_identity: column.generated == Some(GeneratedColumn::Identity),
        }
    }

    /// The column as the catalog holds it.
    fn of_state(column: &'a ColumnState) -> Self {
        Self {
            type_name: &column.type_name,
            default_expr: column.default_expr.as_ref(),
            is_identity: column.is_identity,
        }
    }

    /// True for an `integer` or `smallint` column that is an identity column
    /// or has a `nextval()` default. Its values come from a sequence, which
    /// only counts up, so the column runs out at the type's limit.
    fn is_exhaustible(&self) -> bool {
        !self.type_name.is_array
            && is_small_int_type(&self.type_name.name)
            && (self.is_identity || self.default_expr.is_some_and(DefaultExpr::is_nextval))
    }
}

/// The only column of each single-column primary key `ct` defines, when it
/// [is exhaustible](KeyColumn::is_exhaustible). The parser promotes an inline
/// `PRIMARY KEY` to the table's constraints, so both spellings are covered.
fn exhaustible_key_columns_of_created_table(ct: &CreateTable) -> Vec<(&str, KeyColumn<'_>)> {
    ct.constraints
        .iter()
        .filter_map(|constraint| match constraint {
            TableConstraint::PrimaryKey { columns, .. } => single(columns),
            _ => None,
        })
        .filter_map(|name| {
            let column = ct.columns.iter().find(|column| &column.name == name)?;
            Some((name.as_str(), KeyColumn::of_definition(column)))
        })
        .filter(|(_, column)| column.is_exhaustible())
        .collect()
}

/// The only item of `items`, when there is exactly one.
fn single<T>(items: &[T]) -> Option<&T> {
    match items {
        [only] => Some(only),
        _ => None,
    }
}

/// True for an `ALTER TABLE` that adds a primary key, the only statement
/// [`exhaustible_key_columns_of_added_keys`] reads the catalog for. A unit
/// without one needs no replay.
fn adds_a_primary_key(node: &IrNode) -> bool {
    matches!(node, IrNode::AlterTable(at) if added_primary_keys(at).next().is_some())
}

/// The `(columns, USING INDEX index)` of each `ADD PRIMARY KEY` in `at`. With
/// `USING INDEX` the columns are empty: they are the index's.
fn added_primary_keys(at: &AlterTable) -> impl Iterator<Item = (&[String], Option<&str>)> {
    at.actions.iter().filter_map(|action| match action {
        AlterTableAction::AddConstraint {
            constraint:
                TableConstraint::PrimaryKey {
                    columns,
                    using_index,
                    ..
                },
            ..
        } => Some((columns.as_slice(), using_index.as_deref())),
        _ => None,
    })
}

/// The only column of each single-column primary key `at` adds, when it
/// [is exhaustible](KeyColumn::is_exhaustible) once `at` has run
/// ([`key_column_after`]). `state` is the catalog just before `at`:
/// `catalog_before` with the earlier statements of the unit replayed on top.
/// With `USING INDEX` the key's columns are the referenced index's, looked up
/// on the altered table.
fn exhaustible_key_columns_of_added_keys<'a>(
    state: &'a Catalog,
    at: &'a AlterTable,
) -> Vec<(&'a str, KeyColumn<'a>)> {
    let table_key = at.name.relation();
    added_primary_keys(at)
        .filter_map(|(columns, using_index)| {
            let (table, name) = match using_index {
                Some(index_name) => match UsingIndex::in_catalog(state, table_key, index_name) {
                    UsingIndex::OfTable { index, table } => {
                        (Some(table), single(&index.entries)?.column_name()?)
                    }
                    UsingIndex::Missing => return None,
                },
                None => (state.get_table(table_key), single(columns)?.as_str()),
            };
            Some((name, key_column_after(at, table, name)?))
        })
        .filter(|(_, column)| column.is_exhaustible())
        .collect()
}

/// Column `name` as it is once `at` has run on `table`, which is `None` for
/// a table the catalog does not have. The column is the one the table holds,
/// else the one an `ADD COLUMN` of `at` defines: `ADD COLUMN IF NOT EXISTS`
/// of a column the table holds adds nothing. A held column that `at` drops
/// is gone, so `DROP COLUMN id, ADD COLUMN id ...` reads the added one. The
/// statement's own `ALTER COLUMN ... TYPE`, `SET DEFAULT` and `DROP DEFAULT`
/// of the column then apply, wherever in the statement the key is written,
/// as PostgreSQL changes the columns before it builds the statement's
/// constraints.
fn key_column_after<'a>(
    at: &'a AlterTable,
    table: Option<&'a TableState>,
    name: &str,
) -> Option<KeyColumn<'a>> {
    let is_dropped = at.actions.iter().any(|action| {
        matches!(action, AlterTableAction::DropColumn { name: dropped } if dropped == name)
    });
    let held = table
        .filter(|_| !is_dropped)
        .and_then(|table| table.get_column(name))
        .map(KeyColumn::of_state);
    let added = || {
        at.actions.iter().find_map(|action| match action {
            AlterTableAction::AddColumn(column) if column.name == name => {
                Some(KeyColumn::of_definition(column))
            }
            _ => None,
        })
    };
    let mut column = held.or_else(added)?;
    for action in &at.actions {
        match action {
            AlterTableAction::AlterColumnType {
                column_name,
                new_type,
                ..
            } if column_name == name => column.type_name = new_type,
            AlterTableAction::SetDefault {
                column_name,
                default_expr,
            } if column_name == name => column.default_expr = Some(default_expr),
            AlterTableAction::DropDefault { column_name } if column_name == name => {
                column.default_expr = None;
            }
            _ => {}
        }
    }
    Some(column)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::catalog::builder::CatalogBuilder;
    use crate::parser::ir::*;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{catalog_from_sql, lint_ctx, located, normalized};
    use rstest::rstest;

    fn messages_for_change(history: &str, change: &str) -> Vec<String> {
        let before = catalog_from_sql(history);
        let after = catalog_from_sql(&format!("{history}\n{change}"));
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");
        RuleId::Pgm107
            .check(&normalized(parse_sql(change)), &ctx)
            .into_iter()
            .map(|finding| finding.message.as_str().to_string())
            .collect()
    }

    fn message(column: &str, table: &str, type_name: &str) -> String {
        format!(
            "Primary key column '{column}' on '{table}' uses {type_name}. Consider using bigint \
             to avoid exhausting the integer range on high-write tables."
        )
    }

    #[rstest]
    #[case::serial("CREATE TABLE orders (id serial PRIMARY KEY);", "integer")]
    #[case::smallserial("CREATE TABLE orders (id smallserial PRIMARY KEY);", "smallint")]
    #[case::serial4("CREATE TABLE orders (id serial4 PRIMARY KEY);", "integer")]
    #[case::serial2("CREATE TABLE orders (id serial2 PRIMARY KEY);", "smallint")]
    #[case::serial4_added_with_its_key(
        "ALTER TABLE orders ADD COLUMN id serial4 PRIMARY KEY;",
        "integer"
    )]
    #[case::identity_always(
        "CREATE TABLE orders (id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY);",
        "integer"
    )]
    #[case::identity_by_default(
        "CREATE TABLE orders (id smallint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY);",
        "smallint"
    )]
    #[case::nextval_default(
        "CREATE TABLE orders (id integer PRIMARY KEY DEFAULT nextval('orders_id_seq'));",
        "integer"
    )]
    #[case::nextval_default_with_regclass_cast(
        "CREATE TABLE orders (id int NOT NULL DEFAULT nextval('orders_id_seq'::regclass), PRIMARY KEY (id));",
        "integer"
    )]
    #[case::schema_qualified_nextval_default(
        "CREATE TABLE orders (id int PRIMARY KEY DEFAULT pg_catalog.nextval('orders_id_seq'));",
        "integer"
    )]
    #[case::serial_with_table_level_key(
        "CREATE TABLE orders (id serial, note text, CONSTRAINT orders_pkey PRIMARY KEY (id));",
        "integer"
    )]
    #[case::serial_key_with_include_columns(
        "CREATE TABLE orders (id serial, note text, PRIMARY KEY (id) INCLUDE (note));",
        "integer"
    )]
    fn test_create_table_with_a_small_single_column_key_fed_by_a_sequence_is_reported(
        #[case] change: &str,
        #[case] type_name: &str,
    ) {
        assert_eq!(
            messages_for_change("", change),
            [message("id", "orders", type_name)]
        );
    }

    #[rstest]
    #[case::plain_integer_key("CREATE TABLE tenants (id integer PRIMARY KEY);")]
    #[case::plain_smallint_key("CREATE TABLE order_states (id smallint PRIMARY KEY, name text);")]
    #[case::integer_key_with_a_constant_default(
        "CREATE TABLE settings (id integer PRIMARY KEY DEFAULT 1);"
    )]
    #[case::bigserial("CREATE TABLE orders (id bigserial PRIMARY KEY);")]
    #[case::serial8("CREATE TABLE orders (id serial8 PRIMARY KEY);")]
    #[case::bigint_identity(
        "CREATE TABLE orders (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY);"
    )]
    #[case::bigint_nextval_default(
        "CREATE TABLE orders (id bigint PRIMARY KEY DEFAULT nextval('orders_id_seq'));"
    )]
    #[case::composite_key_with_a_serial_member(
        "CREATE TABLE order_lines (tenant_id integer, id serial, PRIMARY KEY (tenant_id, id));"
    )]
    #[case::composite_key_with_an_identity_member(
        "CREATE TABLE order_lines (
             order_id bigint,
             line_no integer GENERATED ALWAYS AS IDENTITY,
             PRIMARY KEY (order_id, line_no)
         );"
    )]
    #[case::serial_column_outside_the_key(
        "CREATE TABLE orders (code integer PRIMARY KEY, position serial);"
    )]
    #[case::integer_array_key_with_a_nextval_default(
        "CREATE TABLE orders (id integer[] PRIMARY KEY DEFAULT nextval('orders_id_seq'));"
    )]
    #[case::serial_array_key("CREATE TABLE orders (id serial[] PRIMARY KEY);")]
    #[case::serial_column_without_a_key("CREATE TABLE orders (id serial);")]
    #[case::serial_column_with_a_unique_constraint("CREATE TABLE orders (id serial UNIQUE);")]
    #[case::integer_key_generated_from_an_expression(
        "CREATE TABLE orders (
             code integer,
             id integer GENERATED ALWAYS AS (code * 2) STORED PRIMARY KEY
         );"
    )]
    fn test_create_table_without_a_small_single_column_key_fed_by_a_sequence_is_not_reported(
        #[case] change: &str,
    ) {
        assert_eq!(messages_for_change("", change), [] as [&str; 0]);
    }

    #[rstest]
    #[case::serial_column("CREATE TABLE orders (id serial, note text);")]
    #[case::identity_column(
        "CREATE TABLE orders (id integer GENERATED BY DEFAULT AS IDENTITY, note text);"
    )]
    #[case::nextval_default_set_after_the_table_was_created(
        "CREATE TABLE orders (id integer NOT NULL, note text);
         CREATE SEQUENCE orders_id_seq OWNED BY orders.id;
         ALTER TABLE ONLY orders ALTER COLUMN id SET DEFAULT nextval('orders_id_seq'::regclass);"
    )]
    fn test_add_pk_on_a_small_column_the_history_feeds_from_a_sequence_is_reported(
        #[case] history: &str,
    ) {
        assert_eq!(
            messages_for_change(
                history,
                "ALTER TABLE ONLY orders ADD CONSTRAINT orders_pkey PRIMARY KEY (id);"
            ),
            [message("id", "orders", "integer")]
        );
    }

    #[rstest]
    #[case::plain_integer_column(
        "CREATE TABLE orders (id integer NOT NULL, tenant_id integer NOT NULL);",
        "ALTER TABLE orders ADD PRIMARY KEY (id);"
    )]
    #[case::bigserial_column(
        "CREATE TABLE orders (id bigserial, tenant_id integer NOT NULL);",
        "ALTER TABLE orders ADD PRIMARY KEY (id);"
    )]
    #[case::composite_key_with_a_serial_member(
        "CREATE TABLE orders (id serial, tenant_id integer NOT NULL);",
        "ALTER TABLE orders ADD PRIMARY KEY (tenant_id, id);"
    )]
    #[case::key_on_another_column_than_the_serial_one(
        "CREATE TABLE orders (id serial, tenant_id integer NOT NULL);",
        "ALTER TABLE orders ADD PRIMARY KEY (tenant_id);"
    )]
    #[case::nextval_default_dropped_by_the_history(
        "CREATE TABLE orders (id serial, tenant_id integer NOT NULL);
         ALTER TABLE orders ALTER COLUMN id DROP DEFAULT;",
        "ALTER TABLE orders ADD PRIMARY KEY (id);"
    )]
    #[case::nextval_default_dropped_earlier_in_the_unit(
        "CREATE TABLE orders (id serial, tenant_id integer NOT NULL);",
        "ALTER TABLE orders ALTER COLUMN id DROP DEFAULT;
         ALTER TABLE orders ADD PRIMARY KEY (id);"
    )]
    #[case::serial_column_widened_earlier_in_the_unit(
        "CREATE TABLE orders (id serial, tenant_id integer NOT NULL);",
        "ALTER TABLE orders ALTER COLUMN id TYPE bigint;
         ALTER TABLE orders ADD PRIMARY KEY (id);"
    )]
    #[case::serial_column_changed_to_an_array_earlier_in_the_unit(
        "CREATE TABLE orders (id serial, tenant_id integer NOT NULL);",
        "ALTER TABLE orders ALTER COLUMN id TYPE integer[] USING ARRAY[id];
         ALTER TABLE orders ADD PRIMARY KEY (id);"
    )]
    #[case::serial_column_changed_to_an_array_by_the_statement(
        "CREATE TABLE orders (id serial, tenant_id integer NOT NULL);",
        "ALTER TABLE orders ALTER COLUMN id TYPE integer[] USING ARRAY[id], ADD PRIMARY KEY (id);"
    )]
    #[case::unique_constraint_on_a_serial_column(
        "CREATE TABLE orders (id serial, tenant_id integer NOT NULL);",
        "ALTER TABLE orders ADD CONSTRAINT orders_id_key UNIQUE (id);"
    )]
    fn test_add_pk_that_is_not_a_small_single_column_key_fed_by_a_sequence_is_not_reported(
        #[case] history: &str,
        #[case] change: &str,
    ) {
        assert_eq!(messages_for_change(history, change), [] as [&str; 0]);
    }

    #[rstest]
    #[case::bigserial_narrowed_to_integer(
        "CREATE TABLE orders (id bigserial);",
        "ALTER TABLE orders ALTER COLUMN id TYPE int;
         ALTER TABLE orders ADD PRIMARY KEY (id);"
    )]
    #[case::serial_column_added(
        "CREATE TABLE orders (note text);",
        "ALTER TABLE orders ADD COLUMN id serial;
         ALTER TABLE orders ADD PRIMARY KEY (id);"
    )]
    #[case::nextval_default_set(
        "CREATE TABLE orders (id integer NOT NULL);",
        "CREATE SEQUENCE orders_id_seq;
         ALTER TABLE orders ALTER COLUMN id SET DEFAULT nextval('orders_id_seq');
         ALTER TABLE orders ADD PRIMARY KEY (id);"
    )]
    #[case::table_created_with_an_identity_column(
        "",
        "CREATE TABLE orders (id integer GENERATED ALWAYS AS IDENTITY);
         ALTER TABLE orders ADD PRIMARY KEY (id);"
    )]
    fn test_add_pk_reads_a_column_as_the_earlier_statements_of_the_unit_leave_it(
        #[case] history: &str,
        #[case] change: &str,
    ) {
        assert_eq!(
            messages_for_change(history, change),
            [message("id", "orders", "integer")]
        );
    }

    #[rstest]
    #[case::serial_column_with_inline_key("ALTER TABLE accounts ADD COLUMN id serial PRIMARY KEY;")]
    #[case::serial_column_with_separate_key(
        "ALTER TABLE accounts ADD COLUMN id serial, ADD PRIMARY KEY (id);"
    )]
    #[case::identity_column_with_inline_key(
        "ALTER TABLE accounts ADD COLUMN id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY;"
    )]
    #[case::nextval_column_with_separate_key(
        "ALTER TABLE accounts
             ADD COLUMN id integer NOT NULL DEFAULT nextval('accounts_id_seq'),
             ADD CONSTRAINT accounts_pkey PRIMARY KEY (id);"
    )]
    #[case::key_written_before_its_column(
        "ALTER TABLE accounts ADD PRIMARY KEY (id), ADD COLUMN id serial;"
    )]
    fn test_add_pk_together_with_its_small_sequence_fed_column_is_reported(#[case] change: &str) {
        assert_eq!(
            messages_for_change("CREATE TABLE accounts (name text);", change),
            [message("id", "accounts", "integer")]
        );
    }

    #[rstest]
    #[case::plain_integer_column_with_separate_key(
        "ALTER TABLE accounts ADD COLUMN id int NOT NULL, ADD PRIMARY KEY (id);"
    )]
    #[case::plain_integer_column_with_inline_key(
        "ALTER TABLE accounts ADD COLUMN id smallint PRIMARY KEY;"
    )]
    #[case::bigserial_column("ALTER TABLE accounts ADD COLUMN id bigserial PRIMARY KEY;")]
    #[case::serial_column_in_a_composite_key(
        "ALTER TABLE accounts ADD COLUMN id serial, ADD PRIMARY KEY (name, id);"
    )]
    #[case::serial_column_beside_a_key_on_another_column(
        "ALTER TABLE accounts ADD COLUMN position serial, ADD PRIMARY KEY (name);"
    )]
    fn test_add_pk_together_with_a_column_that_cannot_run_out_is_not_reported(
        #[case] change: &str,
    ) {
        assert_eq!(
            messages_for_change("CREATE TABLE accounts (name text);", change),
            [] as [&str; 0]
        );
    }

    #[rstest]
    #[case::serial_column_widened(
        "ALTER TABLE accounts ALTER COLUMN code TYPE bigint, ADD PRIMARY KEY (code);",
        &[]
    )]
    #[case::serial_column_widened_after_the_key_clause(
        "ALTER TABLE accounts ADD PRIMARY KEY (code), ALTER COLUMN code TYPE bigint;",
        &[]
    )]
    #[case::bigserial_column_narrowed(
        "ALTER TABLE accounts ALTER COLUMN big_code TYPE int, ADD PRIMARY KEY (big_code);",
        &["big_code"]
    )]
    #[case::nextval_default_set(
        "ALTER TABLE accounts ALTER COLUMN plain SET DEFAULT nextval('accounts_plain_seq'), ADD PRIMARY KEY (plain);",
        &["plain"]
    )]
    #[case::nextval_default_dropped(
        "ALTER TABLE accounts ALTER COLUMN code DROP DEFAULT, ADD PRIMARY KEY (code);",
        &[]
    )]
    #[case::nextval_default_replaced_by_a_constant(
        "ALTER TABLE accounts ALTER COLUMN code SET DEFAULT 0, ADD PRIMARY KEY (code);",
        &[]
    )]
    #[case::add_column_if_not_exists_of_a_column_the_table_holds_as_bigint(
        "ALTER TABLE accounts ADD COLUMN IF NOT EXISTS big_code serial PRIMARY KEY;",
        &[]
    )]
    fn test_add_pk_reads_a_column_as_its_own_statement_leaves_it(
        #[case] change: &str,
        #[case] reported_columns: &[&str],
    ) {
        let expected: Vec<String> = reported_columns
            .iter()
            .map(|column| message(column, "accounts", "integer"))
            .collect();
        assert_eq!(
            messages_for_change(
                "CREATE TABLE accounts (code serial, big_code bigserial, plain int NOT NULL);",
                change,
            ),
            expected
        );
    }

    #[rstest]
    #[case::uuid_column_replaced_by_a_serial_one(
        "CREATE TABLE accounts (id uuid NOT NULL, name text);",
        "ALTER TABLE accounts DROP COLUMN id, ADD COLUMN id serial PRIMARY KEY;",
        &["id"]
    )]
    #[case::serial_column_replaced_by_a_bigint_one(
        "CREATE TABLE accounts (id serial, name text);",
        "ALTER TABLE accounts DROP COLUMN id, ADD COLUMN id bigint PRIMARY KEY;",
        &[]
    )]
    fn test_add_pk_on_a_column_its_statement_drops_and_adds_again_reads_the_added_column(
        #[case] history: &str,
        #[case] change: &str,
        #[case] reported_columns: &[&str],
    ) {
        let expected: Vec<String> = reported_columns
            .iter()
            .map(|column| message(column, "accounts", "integer"))
            .collect();
        assert_eq!(messages_for_change(history, change), expected);
    }

    #[test]
    fn test_add_pk_if_not_exists_column_the_table_holds_as_serial_is_reported() {
        assert_eq!(
            messages_for_change(
                "CREATE TABLE accounts (id serial, name text);",
                "ALTER TABLE accounts ADD COLUMN IF NOT EXISTS id bigint PRIMARY KEY;"
            ),
            [message("id", "accounts", "integer")]
        );
    }

    #[test]
    fn test_add_pk_together_with_its_serial_column_on_an_unseen_table_is_reported_without_a_note() {
        assert_eq!(
            messages_for_change("", "ALTER TABLE legacy ADD COLUMN id serial PRIMARY KEY;"),
            [message("id", "legacy", "integer")]
        );
    }

    #[rstest]
    #[case::column_the_statement_does_not_add("ALTER TABLE legacy ADD PRIMARY KEY (id);")]
    #[case::column_the_statement_only_retypes(
        "ALTER TABLE legacy ALTER COLUMN id TYPE int, ADD PRIMARY KEY (id);"
    )]
    #[case::using_index("ALTER TABLE legacy ADD PRIMARY KEY USING INDEX legacy_id_idx;")]
    fn test_add_pk_on_an_unseen_table_with_a_column_the_statement_does_not_add_is_not_reported(
        #[case] change: &str,
    ) {
        assert_eq!(messages_for_change("", change), [] as [&str; 0]);
    }

    #[test]
    fn test_add_pk_using_index_reads_columns_from_the_index_in_the_tables_schema() {
        let messages = messages_for_change(
            "CREATE TABLE analytics.orders (order_id serial);
             CREATE UNIQUE INDEX idx_pk ON analytics.orders (order_id);
             CREATE TABLE data.orders (id bigserial);
             CREATE UNIQUE INDEX idx_pk ON data.orders (id);",
            "ALTER TABLE analytics.orders ADD PRIMARY KEY USING INDEX idx_pk;",
        );
        assert_eq!(
            messages,
            [message("order_id", "analytics.orders", "integer")]
        );
    }

    #[test]
    fn test_add_pk_using_index_of_another_table_reads_its_columns_on_the_altered_table() {
        let messages = messages_for_change(
            "CREATE TABLE customers (id bigserial);
             CREATE UNIQUE INDEX idx_customers_id ON customers (id);
             CREATE TABLE orders (id serial);",
            "ALTER TABLE orders ADD PRIMARY KEY USING INDEX idx_customers_id;",
        );
        assert_eq!(messages, [message("id", "orders", "integer")]);
    }

    #[test]
    fn test_add_pk_using_an_index_created_earlier_in_the_unit_reads_its_columns() {
        let messages = messages_for_change(
            "CREATE TABLE orders (id serial);",
            "CREATE UNIQUE INDEX orders_id_idx ON orders (id);
             ALTER TABLE orders ADD CONSTRAINT orders_pkey PRIMARY KEY USING INDEX orders_id_idx;",
        );
        assert_eq!(messages, [message("id", "orders", "integer")]);
    }

    #[rstest]
    #[case::index_of_two_columns(
        "CREATE TABLE orders (id serial, tenant_id integer NOT NULL);
         CREATE UNIQUE INDEX orders_key_idx ON orders (tenant_id, id);"
    )]
    #[case::index_on_a_plain_integer_column(
        "CREATE TABLE orders (id serial, tenant_id integer NOT NULL);
         CREATE UNIQUE INDEX orders_key_idx ON orders (tenant_id);"
    )]
    #[case::index_on_a_bigserial_column(
        "CREATE TABLE orders (id bigserial);
         CREATE UNIQUE INDEX orders_key_idx ON orders (id);"
    )]
    fn test_add_pk_using_an_index_that_is_not_on_one_small_sequence_fed_column_is_not_reported(
        #[case] history: &str,
    ) {
        assert_eq!(
            messages_for_change(
                history,
                "ALTER TABLE orders ADD PRIMARY KEY USING INDEX orders_key_idx;"
            ),
            [] as [&str; 0]
        );
    }

    #[test]
    fn test_add_pk_using_index_reads_column_types_as_the_earlier_statements_of_the_unit_leave_them()
    {
        let messages = messages_for_change(
            "CREATE TABLE orders (id serial);
             CREATE UNIQUE INDEX orders_id_idx ON orders (id);",
            "ALTER TABLE orders ALTER COLUMN id TYPE bigint;
             ALTER TABLE orders ADD CONSTRAINT orders_pkey PRIMARY KEY USING INDEX orders_id_idx;",
        );
        assert_eq!(messages, [] as [&str; 0]);
    }

    #[test]
    fn test_int4_identity_key_in_create_table_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = normalized(parse_sql(
            "CREATE TABLE orders (id int4 GENERATED ALWAYS AS IDENTITY PRIMARY KEY);",
        ));

        let findings = RuleId::Pgm107.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_smallserial_key_in_create_table_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql");

        let stmts = normalized(parse_sql(
            "CREATE TABLE counters (id smallserial PRIMARY KEY);",
        ));

        let findings = RuleId::Pgm107.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_add_pk_on_an_int4_column_with_a_nextval_default_finding() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column_with_default(
                    "id",
                    "int4",
                    false,
                    DefaultExpr::FunctionCall {
                        name: "nextval".to_string(),
                        args: vec!["'orders_id_seq'".to_string()],
                        calls_in_args: vec![],
                    },
                );
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::add_constraint(
                TableConstraint::PrimaryKey {
                    name: None,
                    columns: vec!["id".to_string()],
                    include_columns: vec![],
                    using_index: None,
                },
            )],
        }))];

        let findings = RuleId::Pgm107.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }
}
