//! TimescaleDB hypertable creation, read from the pg_query AST.
//!
//! The functions are matched by name alone, whatever schema the call writes:
//! the extension may be installed in any schema, and the linter does not
//! know which functions a database has.

use crate::parser::ir::QualifiedName;
use pg_query::NodeEnum;
use pg_query::protobuf::{CreateStmt, FuncCall, Node, SelectStmt, a_const};

const HYPERTABLE_FUNCTIONS: [&str; 2] = ["create_hypertable", "create_distributed_hypertable"];

// TimescaleDB 1.x called the argument `main_table`.
const TABLE_ARGUMENT_NAMES: [&str; 2] = ["relation", "main_table"];

// TimescaleDB reads `tsdb` as a short form of its own name.
const OPTION_NAMESPACES: [&str; 2] = ["tsdb", "timescaledb"];

// What PostgreSQL's boolean input reads as true, without the shortened
// spellings `tr`, `tru` and `ye`.
const TRUE_OPTION_VALUES: [&str; 6] = ["true", "t", "yes", "y", "on", "1"];

/// One table per call that names its table with a string constant, which
/// may be cast, in a `SELECT` that is sure to run the call: the calls are
/// the items of a target list without `FROM`, or the call is the only item
/// of `FROM`, and nothing filters rows ([`may_leave_a_call_out`]). A call
/// inside another expression, and one whose table is a variable, a
/// parameter or an expression, gives none.
pub(super) fn tables_made_hypertables_by(select: &SelectStmt) -> Vec<QualifiedName> {
    if may_leave_a_call_out(select) {
        return Vec::new();
    }
    let called: Vec<&Node> = match select.from_clause.as_slice() {
        [] => select
            .target_list
            .iter()
            .filter_map(|target| match target.node.as_ref()? {
                NodeEnum::ResTarget(target) => target.val.as_deref(),
                _ => None,
            })
            .collect(),
        [only_item] => match only_item.node.as_ref() {
            Some(NodeEnum::RangeFunction(range_function)) => range_function
                .functions
                .iter()
                .filter_map(
                    |function_and_columns| match function_and_columns.node.as_ref()? {
                        NodeEnum::List(list) => list.items.first(),
                        _ => None,
                    },
                )
                .collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };

    called
        .into_iter()
        .filter_map(|called| match called.node.as_ref()? {
            NodeEnum::FuncCall(call) => table_made_hypertable_by(call),
            _ => None,
        })
        .collect()
}

// `SELECT create_hypertable('t', 'at') WHERE false` makes no hypertable.
fn may_leave_a_call_out(select: &SelectStmt) -> bool {
    select.where_clause.is_some()
        || !select.group_clause.is_empty()
        || select.having_clause.is_some()
        || select.limit_count.is_some()
        || select.limit_offset.is_some()
}

/// `WITH (tsdb.hypertable)`, which TimescaleDB 2.20 and later read. Written
/// more than once, the last `hypertable` option decides here; what
/// TimescaleDB does with a duplicate was not checked.
pub(super) fn is_created_as_hypertable(create: &CreateStmt) -> bool {
    create
        .options
        .iter()
        .filter_map(|option| match option.node.as_ref()? {
            NodeEnum::DefElem(option)
                if OPTION_NAMESPACES.contains(&option.defnamespace.as_str())
                    && option.defname == "hypertable" =>
            {
                Some(option.arg.as_deref().is_none_or(switches_the_option_on))
            }
            _ => None,
        })
        .next_back()
        .unwrap_or(false)
}

fn switches_the_option_on(value: &Node) -> bool {
    match value.node.as_ref() {
        Some(NodeEnum::String(text)) => TRUE_OPTION_VALUES
            .iter()
            .any(|true_value| text.sval.eq_ignore_ascii_case(true_value)),
        Some(NodeEnum::Integer(number)) => number.ival == 1,
        _ => false,
    }
}

fn table_made_hypertable_by(call: &FuncCall) -> Option<QualifiedName> {
    let function = match call.funcname.last()?.node.as_ref()? {
        NodeEnum::String(name) => name.sval.as_str(),
        _ => return None,
    };
    if !HYPERTABLE_FUNCTIONS.contains(&function) {
        return None;
    }
    // PostgreSQL allows no positional argument after a named one, so a first
    // argument that is named means every argument is.
    let table_argument = match call.args.first()?.node.as_ref()? {
        NodeEnum::NamedArgExpr(_) => {
            call.args
                .iter()
                .find_map(|argument| match argument.node.as_ref()? {
                    NodeEnum::NamedArgExpr(named)
                        if TABLE_ARGUMENT_NAMES.contains(&named.name.as_str()) =>
                    {
                        named.arg.as_deref()?.node.as_ref()
                    }
                    _ => None,
                })?
        }
        positional => positional,
    };
    table_named_by_regclass_text(string_constant(table_argument)?)
}

fn string_constant(node: &NodeEnum) -> Option<&str> {
    match node {
        NodeEnum::AConst(constant) => match constant.val.as_ref()? {
            a_const::Val::Sval(text) => Some(text.sval.as_str()),
            _ => None,
        },
        NodeEnum::TypeCast(cast) => string_constant(cast.arg.as_deref()?.node.as_ref()?),
        _ => None,
    }
}

// PostgreSQL's `regclass` input keeps the case of a part in double quotes,
// where `""` is one quote, and folds any other part to lower case. It takes
// text of digits only for an OID, and accepts three parts only when the
// first is the current database; neither names a table here.
fn table_named_by_regclass_text(text: &str) -> Option<QualifiedName> {
    let text = text.trim_matches(is_whitespace_to_postgres);
    if text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let mut parts = Vec::new();
    let mut rest = text;
    loop {
        let (part, after_part) = leading_identifier(rest)?;
        parts.push(part);
        let after_part = after_part.trim_start_matches(is_whitespace_to_postgres);
        if after_part.is_empty() {
            break;
        }
        rest = after_part
            .strip_prefix('.')?
            .trim_start_matches(is_whitespace_to_postgres);
    }
    let name = parts.pop()?;
    match (parts.pop(), parts.is_empty()) {
        (None, _) => Some(QualifiedName::unqualified(name)),
        (Some(schema), true) => Some(QualifiedName::qualified(schema, name)),
        (Some(_), false) => None,
    }
}

// `scanner_isspace` in PostgreSQL's scansup.c.
fn is_whitespace_to_postgres(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0B' | '\x0C')
}

fn leading_identifier(text: &str) -> Option<(String, &str)> {
    let Some(quoted) = text.strip_prefix('"') else {
        let end = text
            .find(|c: char| c == '.' || is_whitespace_to_postgres(c))
            .unwrap_or(text.len());
        let (identifier, after) = text.split_at(end);
        return (!identifier.is_empty() && !identifier.contains('"'))
            .then(|| (identifier.to_ascii_lowercase(), after));
    };
    let mut identifier = String::new();
    let mut chars = quoted.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if c != '"' {
            identifier.push(c);
        } else if chars.next_if(|&(_, next)| next == '"').is_some() {
            identifier.push('"');
        } else {
            return (!identifier.is_empty()).then(|| (identifier, &quoted[at + 1..]));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::ir::{CreateTable, IrNode};
    use crate::parser::pg_query::parse_sql;
    use rstest::rstest;

    fn hypertables_of(sql: &str) -> Vec<String> {
        parse_sql(sql)
            .into_iter()
            .flat_map(|located| match located.node {
                IrNode::CreateHypertable { tables } => tables,
                IrNode::Ignored { .. } => Vec::new(),
                other => panic!("neither CreateHypertable nor Ignored: {other:?}"),
            })
            .map(|table| table.to_string())
            .collect()
    }

    #[rstest]
    #[case::time_column_name("SELECT create_hypertable('metrics', 'time');", "metrics")]
    #[case::more_arguments(
        "SELECT create_hypertable('metrics', 'time', chunk_time_interval => INTERVAL '1 day', \
         if_not_exists => TRUE, migrate_data => true);",
        "metrics"
    )]
    #[case::dimension("SELECT create_hypertable('metrics', by_range('time'));", "metrics")]
    #[case::function_in_a_schema("SELECT public.create_hypertable('metrics', 'time');", "metrics")]
    #[case::function_in_the_extension_schema(
        "SELECT timescaledb.create_hypertable('metrics', 'time');",
        "metrics"
    )]
    #[case::function_name_in_upper_case("SELECT CREATE_HYPERTABLE('metrics', 'time');", "metrics")]
    #[case::named_table_argument(
        "SELECT create_hypertable(relation => 'metrics', dimension => by_range('time'));",
        "metrics"
    )]
    #[case::named_table_argument_not_first(
        "SELECT create_hypertable(if_not_exists => true, relation => 'metrics', \
         time_column_name => 'time');",
        "metrics"
    )]
    #[case::table_argument_named_as_in_version_1(
        "SELECT create_hypertable(main_table => 'metrics', time_column_name => 'time');",
        "metrics"
    )]
    #[case::cast_to_regclass("SELECT create_hypertable('metrics'::regclass, 'time');", "metrics")]
    #[case::cast_function_syntax(
        "SELECT create_hypertable(CAST('metrics' AS regclass), 'time');",
        "metrics"
    )]
    #[case::cast_twice(
        "SELECT create_hypertable('metrics'::text::regclass, 'time');",
        "metrics"
    )]
    #[case::named_and_cast(
        "SELECT create_hypertable(relation => 'metrics'::regclass, dimension => by_range('time'));",
        "metrics"
    )]
    #[case::table_in_a_schema(
        "SELECT create_hypertable('audit.metrics', 'time');",
        "audit.metrics"
    )]
    #[case::unquoted_table_folds_to_lower_case(
        "SELECT create_hypertable('Audit.Metrics', 'time');",
        "audit.metrics"
    )]
    #[case::quoted_table_keeps_its_case(
        "SELECT create_hypertable('\"Metrics\"', 'time');",
        "Metrics"
    )]
    #[case::quoted_table_in_a_schema(
        "SELECT create_hypertable('audit.\"Metrics\"', 'time');",
        "audit.Metrics"
    )]
    #[case::quoted_schema(
        "SELECT create_hypertable('\"Audit\".metrics', 'time');",
        "Audit.metrics"
    )]
    #[case::dot_inside_quotes(
        "SELECT create_hypertable('\"audit.metrics\"', 'time');",
        "audit.metrics"
    )]
    #[case::doubled_quote_inside_quotes(
        "SELECT create_hypertable('\"odd\"\"name\"', 'time');",
        "odd\"name"
    )]
    #[case::spaces_around_the_parts(
        "SELECT create_hypertable(' audit . metrics ', 'time');",
        "audit.metrics"
    )]
    #[case::tab_newline_and_form_feed_around_the_parts(
        "SELECT create_hypertable(E'\\taudit\\n.\\fmetrics\\r', 'time');",
        "audit.metrics"
    )]
    #[case::no_break_space_is_part_of_the_name(
        "SELECT create_hypertable('\u{a0}metrics', 'time');",
        "\u{a0}metrics"
    )]
    #[case::escape_string("SELECT create_hypertable(E'metrics', 'time');", "metrics")]
    #[case::in_from("SELECT * FROM create_hypertable('metrics', 'time');", "metrics")]
    #[case::distinct_and_order_by(
        "SELECT DISTINCT create_hypertable('metrics', 'time') ORDER BY 1;",
        "metrics"
    )]
    #[case::in_from_with_an_alias(
        "SELECT created FROM public.create_hypertable('metrics', by_range('time')) AS made(id, created);",
        "metrics"
    )]
    #[case::distributed(
        "SELECT create_distributed_hypertable('metrics', 'time', 'device_id');",
        "metrics"
    )]
    fn create_hypertable_call_names_its_table(#[case] sql: &str, #[case] table: &str) {
        assert_eq!(hypertables_of(sql), [table]);
    }

    #[test]
    fn several_calls_in_one_select_name_a_table_each_in_written_order() {
        assert_eq!(
            hypertables_of(
                "SELECT create_hypertable('metrics', 'time'), \
                 create_hypertable(tbl, 'time'), \
                 public.create_hypertable('audit.events', by_range('at'));"
            ),
            ["metrics", "audit.events"]
        );
    }

    #[test]
    fn each_select_of_a_file_is_a_statement_of_its_own() {
        let nodes = parse_sql(
            "SELECT create_hypertable('metrics', 'time');\n\
             SELECT create_hypertable('events', 'at');",
        );

        let lines: Vec<usize> = nodes.iter().map(|node| node.span.start_line).collect();
        assert_eq!(lines, [1, 2]);
    }

    #[rstest]
    #[case::column_reference("SELECT create_hypertable(tbl, 'time') FROM to_convert;")]
    #[case::parameter("SELECT create_hypertable($1, 'time');")]
    #[case::concatenation("SELECT create_hypertable('metrics_' || '2026', 'time');")]
    #[case::function_result("SELECT create_hypertable(format('%I', 'metrics'), 'time');")]
    #[case::subquery("SELECT create_hypertable((SELECT 'metrics'), 'time');")]
    #[case::null("SELECT create_hypertable(NULL, 'time');")]
    #[case::oid("SELECT create_hypertable(16384, 'time');")]
    #[case::oid_as_text("SELECT create_hypertable('16384', 'time');")]
    #[case::empty_text("SELECT create_hypertable('', 'time');")]
    #[case::database_schema_and_table("SELECT create_hypertable('app.audit.metrics', 'time');")]
    #[case::empty_quoted_name("SELECT create_hypertable('\"\"', 'time');")]
    #[case::empty_quoted_schema("SELECT create_hypertable('\"\".metrics', 'time');")]
    #[case::hypertable_size("SELECT hypertable_size('metrics');")]
    #[case::name_that_ends_in_create_hypertable("SELECT try_create_hypertable('metrics', 'time');")]
    #[case::name_that_starts_with_create_hypertable(
        "SELECT create_hypertable_if_missing('metrics', 'time');"
    )]
    #[case::unclosed_quote("SELECT create_hypertable('\"metrics', 'time');")]
    #[case::quote_inside_an_unquoted_part("SELECT create_hypertable('met\"rics', 'time');")]
    #[case::two_names("SELECT create_hypertable('audit metrics', 'time');")]
    #[case::trailing_dot("SELECT create_hypertable('audit.', 'time');")]
    #[case::no_arguments("SELECT create_hypertable();")]
    #[case::only_other_named_arguments("SELECT create_hypertable(if_not_exists => true);")]
    #[case::drop_chunks("SELECT drop_chunks('metrics', INTERVAL '3 months');")]
    #[case::add_dimension("SELECT add_dimension('metrics', by_hash('device_id', 4));")]
    #[case::add_compression_policy(
        "SELECT add_compression_policy('metrics', compress_after => INTERVAL '14 days');"
    )]
    #[case::add_retention_policy("SELECT add_retention_policy('metrics', INTERVAL '1 year');")]
    #[case::set_chunk_time_interval("SELECT set_chunk_time_interval('metrics', INTERVAL '1 day');")]
    #[case::quoted_function_name_in_another_case(
        "SELECT \"Create_Hypertable\"('metrics', 'time');"
    )]
    #[case::call_inside_another_call("SELECT count(create_hypertable('metrics', 'time'));")]
    #[case::where_false("SELECT create_hypertable('metrics', 'time') WHERE false;")]
    #[case::where_true("SELECT create_hypertable('metrics', 'time') WHERE true;")]
    #[case::where_on_the_from_form(
        "SELECT * FROM create_hypertable('metrics', 'time') WHERE false;"
    )]
    #[case::group_by("SELECT create_hypertable('metrics', 'time') GROUP BY 1;")]
    #[case::having("SELECT create_hypertable('metrics', 'time') HAVING false;")]
    #[case::limit("SELECT create_hypertable('metrics', 'time') LIMIT 0;")]
    #[case::fetch_first("SELECT create_hypertable('metrics', 'time') FETCH FIRST 0 ROWS ONLY;")]
    #[case::offset("SELECT create_hypertable('metrics', 'time') OFFSET 1;")]
    #[case::union("SELECT create_hypertable('metrics', 'time') UNION ALL SELECT NULL;")]
    #[case::union_of_two_calls(
        "SELECT create_hypertable('metrics', 'time') UNION SELECT create_hypertable('events', 'at');"
    )]
    #[case::except_of_two_calls(
        "SELECT create_hypertable('metrics', 'time') EXCEPT SELECT create_hypertable('events', 'at');"
    )]
    #[case::intersect("SELECT create_hypertable('metrics', 'time') INTERSECT SELECT NULL;")]
    #[case::except("SELECT NULL EXCEPT SELECT create_hypertable('metrics', 'time');")]
    #[case::target_list_call_with_a_from_clause(
        "SELECT create_hypertable('metrics', 'time') FROM to_convert;"
    )]
    #[case::from_form_beside_a_table(
        "SELECT * FROM create_hypertable('metrics', 'time'), to_convert;"
    )]
    #[case::from_form_beside_another_call(
        "SELECT * FROM create_hypertable('metrics', 'time'), create_hypertable('events', 'at');"
    )]
    #[case::from_form_joined_to_a_table(
        "SELECT * FROM create_hypertable('metrics', 'time') AS made JOIN to_convert ON false;"
    )]
    #[case::call_in_where("SELECT 1 WHERE create_hypertable('metrics', 'time') IS NOT NULL;")]
    #[case::table_of_that_name("SELECT * FROM create_hypertable;")]
    fn statement_that_names_no_table_to_make_a_hypertable_stays_ignored(#[case] sql: &str) {
        let nodes = parse_sql(sql);

        assert!(
            matches!(nodes.as_slice(), [located] if matches!(located.node, IrNode::Ignored { .. })),
            "{nodes:?}"
        );
    }

    #[test]
    fn do_block_that_calls_create_hypertable_stays_opaque() {
        let nodes = parse_sql("DO $$ BEGIN PERFORM create_hypertable('metrics', 'time'); END $$;");

        assert!(
            matches!(nodes.as_slice(), [located] if matches!(located.node, IrNode::Unparseable { .. })),
            "{nodes:?}"
        );
    }

    #[test]
    fn select_into_with_a_create_hypertable_call_still_creates_its_relation() {
        let nodes = parse_sql("SELECT create_hypertable('metrics', 'time') INTO made;");

        assert!(
            matches!(nodes.as_slice(), [located] if matches!(located.node, IrNode::CreateTableAs { .. })),
            "{nodes:?}"
        );
    }

    fn created_table(sql: &str) -> CreateTable<QualifiedName> {
        match parse_sql(sql)
            .into_iter()
            .next()
            .map(|located| located.node)
        {
            Some(IrNode::CreateTable(create_table)) => create_table,
            other => panic!("not a CreateTable: {other:?}"),
        }
    }

    #[rstest]
    #[case::bare_option("tsdb.hypertable")]
    #[case::long_namespace("timescaledb.hypertable")]
    #[case::namespace_in_upper_case("TSDB.Hypertable")]
    #[case::with_other_options(
        "tsdb.hypertable, tsdb.partition_column = 'at', tsdb.segmentby = 'device_id'"
    )]
    #[case::after_a_storage_parameter("fillfactor = 70, tsdb.hypertable")]
    #[case::value_true("tsdb.hypertable = true")]
    #[case::value_true_in_upper_case("tsdb.hypertable = TRUE")]
    #[case::value_on("tsdb.hypertable = on")]
    #[case::value_quoted("tsdb.hypertable = 'true'")]
    #[case::value_one("tsdb.hypertable = 1")]
    #[case::value_one_quoted("tsdb.hypertable = '1'")]
    #[case::switched_off_then_on("tsdb.hypertable = false, tsdb.hypertable")]
    fn create_table_with_the_hypertable_option_is_a_hypertable(#[case] options: &str) {
        let create_table = created_table(&format!(
            "CREATE TABLE metrics (at timestamptz NOT NULL, device_id bigint) WITH ({options});"
        ));

        assert!(create_table.is_hypertable);
    }

    #[rstest]
    #[case::no_with_clause("")]
    #[case::storage_parameter_only("WITH (fillfactor = 70)")]
    #[case::value_false("WITH (tsdb.hypertable = false)")]
    #[case::value_off("WITH (tsdb.hypertable = off)")]
    #[case::value_zero("WITH (tsdb.hypertable = 0)")]
    #[case::value_two("WITH (tsdb.hypertable = 2)")]
    #[case::value_minus_one("WITH (tsdb.hypertable = -1)")]
    #[case::other_options_of_the_extension("WITH (tsdb.partition_column = 'at')")]
    #[case::columnstore("WITH (tsdb.columnstore)")]
    #[case::columnstore_with_a_true_value("WITH (tsdb.columnstore = true)")]
    #[case::create_default_indexes("WITH (timescaledb.create_default_indexes = on)")]
    #[case::switched_on_then_off("WITH (tsdb.hypertable, tsdb.hypertable = false)")]
    #[case::option_without_namespace("WITH (hypertable)")]
    #[case::other_namespace("WITH (toast.hypertable)")]
    fn create_table_without_the_hypertable_option_is_an_ordinary_table(#[case] with: &str) {
        let create_table = created_table(&format!(
            "CREATE TABLE metrics (at timestamptz NOT NULL, device_id bigint) {with};"
        ));

        assert!(!create_table.is_hypertable);
    }
}
