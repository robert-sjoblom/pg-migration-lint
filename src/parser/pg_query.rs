//! pg_query AST to IR conversion
//!
//! This module converts the pg_query crate's PostgreSQL AST into the simplified
//! IR layer used by the rule engine. It handles type canonicalization, constraint
//! normalization, and source location tracking.

use crate::catalog::types::IndexState;
use crate::parser::hypertable::{is_created_as_hypertable, tables_made_hypertables_by};
use crate::parser::ir::{
    AlterTable, AlterTableAction, Cluster, ColumnDef, CreateIndex, CreateTable, DefaultExpr,
    DeleteFrom, DetachPartitionMode, DropIndex, DropSchema, DropTable, GeneratedColumn,
    IndexColumn, IndexKeyOptions, InsertInto, IrNode, Located, ParseFailure, PartitionBy,
    PartitionStrategy, QualifiedName, Reindex, ReindexObjectKind, ReindexTarget, SourceSpan,
    TableConstraint, TablePersistence, TransactionControl, TriggerDisableScope, TruncateTable,
    TypeName, UpdateTable, VacuumFull, WrittenModifier, WrittenType,
};
use pg_query::NodeEnum;

/// Sentinel type name used when the actual type cannot be determined.
const UNKNOWN_TYPE: &str = "unknown";

#[cfg(test)]
mod tests;

/// What PostgreSQL's parser says about a statement that stops before it is
/// complete. Such a statement may continue past the semicolon it was cut at.
const ERROR_AT_END_OF_INPUT: &str = "syntax error at end of input";

/// The longest parser message an `Unparseable` node keeps. The message for an
/// unterminated string quotes the source from the string to its end.
const MAX_PARSE_ERROR_CHARS: usize = 160;

/// The most pieces between semicolons that are parsed together as one
/// statement that holds semicolons of its own. A rule's action list or a
/// `BEGIN ATOMIC` function body with more statements than this is not kept
/// whole. Without the bound, a construct that is never closed would be
/// parsed again with every later statement of its file.
const MAX_PIECES_OF_ONE_STATEMENT: usize = 256;

/// Parse a SQL source string into a list of located IR nodes.
///
/// Each SQL statement in the source is converted to the most specific IR node
/// possible. Statements that parse but have no IR mapping (e.g., GRANT,
/// COMMENT ON) are returned as `Ignored`.
///
/// A statement that fails to parse is returned as an `Unparseable` node that
/// holds the parser's message in `parse_error`, and the statements around it
/// are converted as usual. A source that cannot be split into statements (an
/// unterminated string, comment or dollar quote, a NUL byte) is returned as
/// one such node that spans all of it.
///
/// Line numbers in the returned `SourceSpan`s are 1-based.
pub fn parse_sql(source: &str) -> Vec<Located<IrNode<QualifiedName>>> {
    match pg_query::parse(source, pg_query::ParserOptions::DEFAULT) {
        Ok(result) => convert_parsed_source(source, &result.protobuf.stmts),
        Err(_) => parse_statement_by_statement(source),
    }
}

/// The IR of a source the parser accepted as a whole.
fn convert_parsed_source(
    source: &str,
    raw_stmts: &[pg_query::protobuf::RawStmt],
) -> Vec<Located<IrNode<QualifiedName>>> {
    let mut nodes = Vec::new();
    let line_index = LineIndex::new(source);

    for raw_stmt in raw_stmts {
        let start_offset = raw_stmt.stmt_location as usize;
        let end_offset = if raw_stmt.stmt_len > 0 {
            start_offset + raw_stmt.stmt_len as usize
        } else {
            source.len()
        };
        let raw_sql = source.get(start_offset..end_offset).unwrap_or("");
        let span = line_index.span_of(source, start_offset..end_offset);

        nodes.extend(located_at(convert_raw_stmt(raw_stmt, raw_sql), &span));
    }

    nodes
}

/// The IR of a source the parser rejected as a whole: each statement is
/// parsed on its own, so only those that fail are lost.
///
/// The scanner finds the semicolons outside strings and comments, and the
/// source is cut at each of them. A statement that holds semicolons of its
/// own (`CREATE RULE ... DO (a; b)`, a `BEGIN ATOMIC` function body) fails
/// at its first one as cut short, and is retried with the text up to each
/// following semicolon for as long as that is what the parser says, up to
/// `MAX_PIECES_OF_ONE_STATEMENT` pieces.
///
/// A source the scanner rejects cannot be split. It is one `Unparseable`
/// node with the scanner's message, from the first line that is neither
/// blank nor a comment, where a next-statement suppression comment at the
/// top of the file points, to the last line.
///
/// Spans are the ones `convert_parsed_source` gives a statement: from its
/// first token to its semicolon, or to the end of the source without one.
fn parse_statement_by_statement(source: &str) -> Vec<Located<IrNode<QualifiedName>>> {
    let line_index = LineIndex::new(source);
    let scanned = match pg_query::scan(source) {
        Ok(scanned) => scanned,
        Err(scan_error) => {
            let end_line = source.lines().count().max(1);
            let start_offset = skip_whitespace_and_comments(source);
            return vec![Located {
                node: IrNode::Unparseable {
                    raw_sql: source.to_string(),
                    parse_error: Some(ParseFailure::of_unsplit_source(parse_error_message(
                        &scan_error,
                    ))),
                },
                span: SourceSpan {
                    start_line: line_index.line_at(start_offset).min(end_line),
                    end_line,
                    start_offset,
                    end_offset: source.len(),
                },
            }];
        }
    };

    let texts = statement_texts(source, &scanned.tokens);
    let mut nodes = Vec::new();
    let mut next = 0;

    while let Some(text) = texts.get(next) {
        let (range, ir_nodes) = match parse_one_statement(source, text.clone()) {
            Ok(ir_nodes) => (text.clone(), ir_nodes),
            Err(error) => {
                let continued = (error == ERROR_AT_END_OF_INPUT)
                    .then(|| parse_continued_statement(source, &texts[next..]))
                    .flatten();
                match continued {
                    Some((texts_used, range, ir_nodes)) => {
                        next += texts_used - 1;
                        (range, ir_nodes)
                    }
                    None => (
                        text.clone(),
                        vec![IrNode::Unparseable {
                            raw_sql: source.get(text.clone()).unwrap_or("").to_string(),
                            parse_error: Some(ParseFailure::of_statement(error)),
                        }],
                    ),
                }
            }
        };
        let span = line_index.span_of(source, range);
        nodes.extend(located_at(ir_nodes, &span));
        next += 1;
    }

    nodes
}

/// The byte range of each statement of a scanned source: from the first
/// token that is not a comment to the next semicolon, or to the end of the
/// source for a last statement without one. Empty statements have no range.
fn statement_texts(
    source: &str,
    tokens: &[pg_query::protobuf::ScanToken],
) -> Vec<std::ops::Range<usize>> {
    use pg_query::protobuf::Token;

    let mut texts = Vec::new();
    let mut statement_start = None;
    for token in tokens {
        match token.token() {
            Token::SqlComment | Token::CComment => {}
            Token::Ascii59 => {
                if let Some(start) = statement_start.take() {
                    texts.push(start..token.start as usize);
                }
            }
            _ => {
                statement_start.get_or_insert(token.start as usize);
            }
        }
    }
    if let Some(start) = statement_start {
        texts.push(start..source.len());
    }
    texts
}

/// The IR nodes of the one statement at `range`, or the parser's message.
fn parse_one_statement(
    source: &str,
    range: std::ops::Range<usize>,
) -> Result<Vec<IrNode<QualifiedName>>, String> {
    let raw_sql = source.get(range).unwrap_or("");
    match pg_query::parse(raw_sql, pg_query::ParserOptions::DEFAULT) {
        Ok(result) => Ok(result
            .protobuf
            .stmts
            .iter()
            .flat_map(|raw_stmt| convert_raw_stmt(raw_stmt, raw_sql))
            .collect()),
        Err(error) => Err(parse_error_message(&error)),
    }
}

/// Parses the statement that starts with `texts[0]`, which the parser found
/// cut short, together with the texts that follow it. Returns how many texts
/// the statement spans, its range and its IR nodes, or `None` when no run of
/// at most `MAX_PIECES_OF_ONE_STATEMENT` texts from the first one parses.
fn parse_continued_statement(
    source: &str,
    texts: &[std::ops::Range<usize>],
) -> Option<(usize, std::ops::Range<usize>, Vec<IrNode<QualifiedName>>)> {
    let start = texts.first()?.start;
    for (index, text) in texts
        .iter()
        .enumerate()
        .take(MAX_PIECES_OF_ONE_STATEMENT)
        .skip(1)
    {
        let range = start..text.end;
        match parse_one_statement(source, range.clone()) {
            Ok(ir_nodes) => return Some((index + 1, range, ir_nodes)),
            Err(error) if error == ERROR_AT_END_OF_INPUT => {}
            Err(_) => return None,
        }
    }
    None
}

/// The parser's or the scanner's own words for why it failed, on one line
/// and at most `MAX_PARSE_ERROR_CHARS` characters long.
fn parse_error_message(error: &pg_query::Error) -> String {
    let message = match error {
        pg_query::Error::Parse(message) | pg_query::Error::Scan(message) => message.clone(),
        other => other.to_string(),
    };
    let one_line = message.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= MAX_PARSE_ERROR_CHARS {
        return one_line;
    }
    let kept: String = one_line.chars().take(MAX_PARSE_ERROR_CHARS).collect();
    format!("{}...", kept.trim_end())
}

/// The IR nodes of one parsed statement whose text is `raw_sql`.
fn convert_raw_stmt(
    raw_stmt: &pg_query::protobuf::RawStmt,
    raw_sql: &str,
) -> Vec<IrNode<QualifiedName>> {
    match raw_stmt.stmt.as_ref().and_then(|s| s.node.as_ref()) {
        Some(node_enum) => convert_node(node_enum, raw_sql),
        None => vec![IrNode::Ignored {
            raw_sql: raw_sql.to_string(),
        }],
    }
}

/// Every node of one statement at that statement's span.
fn located_at(
    ir_nodes: Vec<IrNode<QualifiedName>>,
    span: &SourceSpan,
) -> impl Iterator<Item = Located<IrNode<QualifiedName>>> {
    ir_nodes.into_iter().map(|node| Located {
        node,
        span: span.clone(),
    })
}

/// Advance `pos` past any run of whitespace and SQL line comments (`-- ...`).
///
/// Returns the byte offset of the first character that is neither whitespace
/// nor part of a `--` comment.  Used to find the real token position when
/// `pg_query` sets `stmt_location` to include leading comment text.
fn skip_whitespace_and_line_comments(source: &str, mut pos: usize) -> usize {
    loop {
        // Skip whitespace.
        match source[pos..].find(|c: char| !c.is_whitespace()) {
            None => return pos,
            Some(i) => pos += i,
        }
        // If we're now at a line comment, skip to the next line.
        if source[pos..].starts_with("--") {
            match source[pos..].find('\n') {
                Some(i) => pos += i + 1,
                None => return source.len(),
            }
        } else {
            return pos;
        }
    }
}

/// The byte offset of the first character of `source` that is neither
/// whitespace nor part of a `--` or a closed `/* */` comment: where the
/// first statement starts in a source the scanner cannot read. Nested block
/// comments are not followed.
fn skip_whitespace_and_comments(source: &str) -> usize {
    let mut pos = 0;
    loop {
        pos = skip_whitespace_and_line_comments(source, pos);
        let rest = source.get(pos..).unwrap_or("");
        match rest.strip_prefix("/*").and_then(|body| body.find("*/")) {
            Some(body_len) => pos += body_len + 4,
            None => return pos,
        }
    }
}

/// Where the newlines of a source are, for turning byte offsets into line
/// numbers without rescanning the source for every statement.
struct LineIndex {
    newline_offsets: Vec<usize>,
}

impl LineIndex {
    fn new(source: &str) -> Self {
        Self {
            newline_offsets: source
                .bytes()
                .enumerate()
                .filter(|(_, byte)| *byte == b'\n')
                .map(|(offset, _)| offset)
                .collect(),
        }
    }

    /// The 1-based line number of the byte at `offset`: one more than the
    /// number of newlines before it. `offset` need not be a char boundary
    /// (the last byte of a statement can be inside a multibyte character),
    /// and one past the end of the source is on the last line.
    fn line_at(&self, offset: usize) -> usize {
        self.newline_offsets
            .partition_point(|newline| *newline < offset)
            + 1
    }

    /// The span of the statement at `offsets` in `source`.
    ///
    /// `pg_query` can put a statement's start before SQL line comments that
    /// precede it. `start_line` is the line of the statement's first
    /// keyword, which is what next-statement suppression directives compare
    /// against.
    fn span_of(&self, source: &str, offsets: std::ops::Range<usize>) -> SourceSpan {
        let token_start = skip_whitespace_and_line_comments(source, offsets.start);
        SourceSpan {
            start_line: self.line_at(token_start),
            end_line: self.line_at(offsets.end.saturating_sub(1).max(offsets.start)),
            start_offset: offsets.start,
            end_offset: offsets.end,
        }
    }
}

/// Convert a pg_query `NodeEnum` into one or more IR nodes.
///
/// Most statements produce a single IR node. Multi-target statements like
/// `DROP TABLE t1, t2` or `TRUNCATE t1, t2, t3 CASCADE` produce one node
/// per target table.
fn convert_node(node: &NodeEnum, raw_sql: &str) -> Vec<IrNode<QualifiedName>> {
    match node {
        NodeEnum::CreateStmt(create) => vec![convert_create_table(create, raw_sql)],
        NodeEnum::AlterTableStmt(alter) => {
            use pg_query::protobuf::ObjectType;
            match alter.objtype() {
                ObjectType::ObjectTable => vec![convert_alter_table(alter, raw_sql)],
                ObjectType::ObjectIndex => convert_alter_index(alter, raw_sql),
                _ => vec![IrNode::Ignored {
                    raw_sql: raw_sql.to_string(),
                }],
            }
        }
        NodeEnum::IndexStmt(idx) => vec![convert_create_index(idx)],
        NodeEnum::DropStmt(drop) => convert_drop_stmt(drop, raw_sql),
        NodeEnum::RenameStmt(rename) => vec![convert_rename_stmt(rename, raw_sql)],
        NodeEnum::TruncateStmt(trunc) => convert_truncate_stmt(trunc),
        NodeEnum::InsertStmt(insert) => vec![convert_insert_stmt(insert)],
        NodeEnum::UpdateStmt(update) => vec![convert_update_stmt(update)],
        NodeEnum::DeleteStmt(delete) => vec![convert_delete_stmt(delete)],
        NodeEnum::ClusterStmt(cluster) => vec![convert_cluster_stmt(cluster)],
        NodeEnum::VacuumStmt(vacuum) => convert_vacuum_stmt(vacuum),
        NodeEnum::ReindexStmt(reindex) => vec![convert_reindex_stmt(reindex)],
        NodeEnum::TransactionStmt(transaction) => convert_transaction_stmt(transaction, raw_sql),
        NodeEnum::CreateTableAsStmt(create_as) => {
            vec![convert_into_clause(
                create_as.into.as_deref(),
                create_as.if_not_exists,
                raw_sql,
            )]
        }
        NodeEnum::SelectStmt(select) if select.into_clause.is_some() => {
            vec![convert_into_clause(
                select.into_clause.as_deref(),
                false,
                raw_sql,
            )]
        }
        NodeEnum::SelectStmt(select) => vec![convert_select_without_into(select, raw_sql)],
        NodeEnum::ViewStmt(view) => {
            vec![convert_create_other_relation(view.view.as_ref(), raw_sql)]
        }
        NodeEnum::CreateSeqStmt(sequence) => vec![convert_create_other_relation(
            sequence.sequence.as_ref(),
            raw_sql,
        )],
        NodeEnum::CreateForeignTableStmt(foreign) => vec![convert_create_other_relation(
            foreign
                .base_stmt
                .as_ref()
                .and_then(|base| base.relation.as_ref()),
            raw_sql,
        )],
        NodeEnum::CompositeTypeStmt(composite) => vec![convert_create_other_relation(
            composite.typevar.as_ref(),
            raw_sql,
        )],
        NodeEnum::DoStmt(_) => vec![IrNode::Unparseable {
            raw_sql: raw_sql.to_string(),
            parse_error: None,
        }],
        _ => vec![IrNode::Ignored {
            raw_sql: raw_sql.to_string(),
        }],
    }
}

/// The `IrNode::CreateTableAs` for the relation an `INTO` clause names: the
/// target of `CREATE TABLE ... AS`, `CREATE MATERIALIZED VIEW` or
/// `SELECT ... INTO`. `IrNode::Ignored` when the clause names no relation.
fn convert_into_clause(
    into: Option<&pg_query::protobuf::IntoClause>,
    if_not_exists: bool,
    raw_sql: &str,
) -> IrNode<QualifiedName> {
    match into.and_then(|into| into.rel.as_ref()) {
        Some(relation) => IrNode::CreateTableAs {
            name: relation_to_qualified_name(Some(relation)),
            if_not_exists,
            temporary: relation_persistence(Some(relation)) == TablePersistence::Temporary,
        },
        None => IrNode::Ignored {
            raw_sql: raw_sql.to_string(),
        },
    }
}

fn convert_select_without_into(
    select: &pg_query::protobuf::SelectStmt,
    raw_sql: &str,
) -> IrNode<QualifiedName> {
    let tables = tables_made_hypertables_by(select);
    if tables.is_empty() {
        IrNode::Ignored {
            raw_sql: raw_sql.to_string(),
        }
    } else {
        IrNode::CreateHypertable { tables }
    }
}

/// The `IrNode::CreateOtherRelation` for the relation a `CREATE VIEW`,
/// `CREATE SEQUENCE`, `CREATE FOREIGN TABLE` or `CREATE TYPE ... AS (...)`
/// names. `IrNode::Ignored` when the statement names none.
fn convert_create_other_relation(
    relation: Option<&pg_query::protobuf::RangeVar>,
    raw_sql: &str,
) -> IrNode<QualifiedName> {
    match relation {
        Some(relation) => IrNode::CreateOtherRelation {
            name: relation_to_qualified_name(Some(relation)),
        },
        None => IrNode::Ignored {
            raw_sql: raw_sql.to_string(),
        },
    }
}

/// Convert a pg_query `TransactionStmt` to `IrNode::TransactionControl`.
///
/// - `BEGIN`, `START TRANSACTION` -> `Begin`
/// - `COMMIT`, `END` -> `Commit`; `ROLLBACK`, `ABORT` -> `Rollback`
/// - `... AND CHAIN` -> the end followed by `Begin`, as it starts the next
///   transaction at once
/// - Savepoints, `ROLLBACK TO` and the two-phase commit statements
///   (`PREPARE TRANSACTION`, `COMMIT PREPARED`, `ROLLBACK PREPARED`) ->
///   `IrNode::Ignored`
fn convert_transaction_stmt(
    transaction: &pg_query::protobuf::TransactionStmt,
    raw_sql: &str,
) -> Vec<IrNode<QualifiedName>> {
    use pg_query::protobuf::TransactionStmtKind as Kind;

    let control = match transaction.kind() {
        Kind::TransStmtBegin | Kind::TransStmtStart => TransactionControl::Begin,
        Kind::TransStmtCommit => TransactionControl::Commit,
        Kind::TransStmtRollback => TransactionControl::Rollback,
        Kind::TransStmtSavepoint
        | Kind::TransStmtRelease
        | Kind::TransStmtRollbackTo
        | Kind::TransStmtPrepare
        | Kind::TransStmtCommitPrepared
        | Kind::TransStmtRollbackPrepared
        | Kind::Undefined => {
            return vec![IrNode::Ignored {
                raw_sql: raw_sql.to_string(),
            }];
        }
    };

    let mut nodes = vec![IrNode::TransactionControl(control)];
    if transaction.chain {
        nodes.push(IrNode::TransactionControl(TransactionControl::Begin));
    }
    nodes
}

/// Convert a pg_query `CreateStmt` to `IrNode::CreateTable`.
fn convert_create_table(
    create: &pg_query::protobuf::CreateStmt,
    _raw_sql: &str,
) -> IrNode<QualifiedName> {
    let name = relation_to_qualified_name(create.relation.as_ref());

    let persistence = if matches!(
        create.oncommit(),
        pg_query::protobuf::OnCommitAction::OncommitDrop
            | pg_query::protobuf::OnCommitAction::OncommitDeleteRows
    ) {
        TablePersistence::Temporary
    } else {
        relation_persistence(create.relation.as_ref())
    };

    let mut columns = Vec::new();
    let mut constraints = Vec::new();
    let mut not_null_columns = Vec::new();

    for elt in &create.table_elts {
        let node = match elt.node.as_ref() {
            Some(n) => n,
            None => continue,
        };

        match node {
            NodeEnum::ColumnDef(col) => {
                let (col_def, inline_constraints) = convert_column_def(col);
                columns.push(col_def);
                constraints.extend(inline_constraints);
            }
            NodeEnum::Constraint(con) => {
                if let Some(column) = not_null_table_constraint_column(con) {
                    not_null_columns.push(column);
                } else if let Some(tc) = convert_table_constraint(con, None) {
                    constraints.push(tc);
                }
            }
            _ => {}
        }
    }

    // NOT VALID changes nothing here: a new table has no rows that could
    // violate the constraint, and every row inserted later is checked.
    for column in &mut columns {
        if not_null_columns.contains(&column.name) {
            column.nullable = false;
        }
    }

    // Extract PARTITION BY clause
    let partition_by = create.partspec.as_ref().and_then(|spec| {
        let strategy = match pg_query::protobuf::PartitionStrategy::try_from(spec.strategy) {
            Ok(pg_query::protobuf::PartitionStrategy::Range) => Some(PartitionStrategy::Range),
            Ok(pg_query::protobuf::PartitionStrategy::List) => Some(PartitionStrategy::List),
            Ok(pg_query::protobuf::PartitionStrategy::Hash) => Some(PartitionStrategy::Hash),
            _ => None,
        }?;
        let part_columns: Vec<String> = spec
            .part_params
            .iter()
            .flat_map(|p| match p.node.as_ref() {
                Some(NodeEnum::PartitionElem(elem)) => {
                    if !elem.name.is_empty() {
                        vec![elem.name.clone()]
                    } else if let Some(column) = elem.expr.as_deref().and_then(parenthesized_column)
                    {
                        vec![column]
                    } else {
                        // An expression key contributes the columns it references,
                        // for PGM005's CHECK matching and RENAME COLUMN tracking.
                        // One whose columns the walker cannot find contributes its
                        // text instead, which no CHECK matches, so PGM005 still fires.
                        elem.expr
                            .as_deref()
                            .map(|expr_node| {
                                let referenced = distinct_column_refs_in_order(expr_node);
                                if referenced.is_empty() {
                                    vec![deparse_node(expr_node)]
                                } else {
                                    referenced
                                }
                            })
                            .unwrap_or_default()
                    }
                }
                _ => vec![],
            })
            .collect();
        Some(PartitionBy {
            strategy,
            columns: part_columns,
        })
    });

    // Extract PARTITION OF parent (when partbound is present, inh_relations[0] is the parent)
    let partition_of = if create.partbound.is_some() {
        create
            .inh_relations
            .first()
            .and_then(|node| match node.node.as_ref() {
                Some(NodeEnum::RangeVar(rv)) => Some(relation_to_qualified_name(Some(rv))),
                _ => None,
            })
    } else {
        None
    };

    IrNode::CreateTable(CreateTable {
        name,
        columns,
        constraints,
        persistence,
        if_not_exists: create.if_not_exists,
        partition_by,
        partition_of,
        is_hypertable: is_created_as_hypertable(create),
    })
}

/// Convert a constraint name to `Option<String>`, treating empty strings as `None`.
fn optional_name(name: &str) -> Option<String> {
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// Convert a pg_query `ColumnDef` into an IR `ColumnDef` plus any inline
/// constraints that should be promoted to table-level constraints.
///
/// Returns `(ColumnDef, Vec<TableConstraint>)` where the vector contains
/// inline PRIMARY KEY, FOREIGN KEY, UNIQUE, and CHECK constraints.
fn convert_column_def(
    col: &pg_query::protobuf::ColumnDef,
) -> (ColumnDef, Vec<TableConstraint<QualifiedName>>) {
    let col_name = col.colname.clone();

    // Extract type name
    let (type_name, is_serial) = extract_type_name(col.type_name.as_ref());

    let mut nullable = true;
    let mut default_expr = None;
    let mut is_inline_pk = false;
    let mut generated = None;
    let mut constraints = Vec::new();

    if is_serial {
        default_expr = Some(DefaultExpr::FunctionCall {
            name: "nextval".to_string(),
            args: vec![],
            calls_in_args: vec![],
        });
    }

    // Walk column constraints
    // An attribute such as NOT ENFORCED or DEFERRABLE qualifies the last
    // constraint before it that is not an attribute itself, as in
    // PostgreSQL's `transformConstraintAttrs`.
    let mut attributes_qualify: Option<usize> = None;

    for con_node in &col.constraints {
        let Some(NodeEnum::Constraint(con)) = con_node.node.as_ref() else {
            continue;
        };

        match con.contype() {
            pg_query::protobuf::ConstrType::ConstrAttrNotEnforced => {
                if let Some(constraint) = attributes_qualify.and_then(|i| constraints.get_mut(i)) {
                    mark_not_enforced(constraint);
                }
                continue;
            }
            pg_query::protobuf::ConstrType::ConstrAttrEnforced
            | pg_query::protobuf::ConstrType::ConstrAttrDeferrable
            | pg_query::protobuf::ConstrType::ConstrAttrNotDeferrable
            | pg_query::protobuf::ConstrType::ConstrAttrDeferred
            | pg_query::protobuf::ConstrType::ConstrAttrImmediate => continue,
            _ => {}
        }

        let constraints_before = constraints.len();
        match con.contype() {
            pg_query::protobuf::ConstrType::ConstrNotnull => {
                nullable = false;
            }
            pg_query::protobuf::ConstrType::ConstrDefault => {
                if let Some(ref expr) = con.raw_expr {
                    default_expr = Some(convert_default_expr(expr));
                }
            }
            pg_query::protobuf::ConstrType::ConstrIdentity => {
                generated = Some(GeneratedColumn::Identity);
            }
            pg_query::protobuf::ConstrType::ConstrGenerated => {
                generated = Some(if con.generated_kind == "s" {
                    GeneratedColumn::StoredExpression
                } else {
                    GeneratedColumn::VirtualExpression
                });
            }
            pg_query::protobuf::ConstrType::ConstrPrimary => {
                is_inline_pk = true;
                nullable = false;
                constraints.push(TableConstraint::PrimaryKey {
                    name: optional_name(&con.conname),
                    columns: vec![col_name.clone()],
                    include_columns: vec![],
                    using_index: None,
                });
            }
            pg_query::protobuf::ConstrType::ConstrForeign => {
                let ref_table = relation_to_qualified_name(con.pktable.as_ref());
                let ref_columns = extract_string_list(&con.pk_attrs);
                constraints.push(TableConstraint::ForeignKey {
                    name: optional_name(&con.conname),
                    columns: vec![col_name.clone()],
                    ref_table,
                    ref_columns,
                    not_valid: con.skip_validation,
                });
            }
            pg_query::protobuf::ConstrType::ConstrUnique => {
                constraints.push(TableConstraint::Unique {
                    name: optional_name(&con.conname),
                    columns: vec![col_name.clone()],
                    include_columns: vec![],
                    using_index: None,
                });
            }
            pg_query::protobuf::ConstrType::ConstrCheck => {
                constraints.push(convert_check_constraint(con));
            }
            _ => {}
        }
        attributes_qualify =
            (constraints.len() > constraints_before).then(|| constraints.len() - 1);
    }

    // PostgreSQL makes a serial or identity column NOT NULL and rejects NULL
    // written on one (`verify/tests/other/implicit_not_null.sql`).
    if is_serial || generated == Some(GeneratedColumn::Identity) {
        nullable = false;
    }

    let col_def = ColumnDef {
        name: col_name,
        type_name,
        nullable,
        default_expr,
        is_inline_pk,
        is_serial,
        generated,
    };

    (col_def, constraints)
}

/// Apply a column constraint's `NOT ENFORCED` to the CHECK or FOREIGN KEY it
/// qualifies. PostgreSQL never validates a constraint that is not enforced
/// and marks it NOT VALID, which the table constraint form shows in the raw
/// tree (`skip_validation`) and the column form does not (see
/// `spike_pg18_constraint_syntax_shapes` in `tests/pg_query_spike.rs`).
/// PostgreSQL rejects `NOT ENFORCED` after any other kind of constraint.
fn mark_not_enforced(constraint: &mut TableConstraint<QualifiedName>) {
    match constraint {
        TableConstraint::Check { not_valid, .. }
        | TableConstraint::ForeignKey { not_valid, .. } => {
            *not_valid = true;
        }
        TableConstraint::PrimaryKey { .. }
        | TableConstraint::Unique { .. }
        | TableConstraint::Exclude { .. } => {}
    }
}

/// Extract a canonical `TypeName` from a pg_query `TypeName` node.
///
/// Returns `(TypeName, is_serial)` where `is_serial` is true if the original
/// type was `smallserial`, `serial` or `bigserial`, or one of their other
/// spellings `serial2`, `serial4` and `serial8`. pg_query expands none of
/// them (`spike_serial_alias_spellings` in `tests/pg_query_spike.rs`).
///
/// Canonical name extraction: use the LAST element of `TypeName.names[]`.
/// This normalizes all PostgreSQL type aliases automatically.
/// Rules match on these names: `timestamp`, `timestamptz`, `bpchar` (for
/// `char` and `character`), `varchar` (for `character varying`), `float4`
/// (for `real`), `float8` (for `double precision`), `money` and `json`.
fn extract_type_name(tn: Option<&pg_query::protobuf::TypeName>) -> (TypeName, bool) {
    let tn = match tn {
        Some(t) => t,
        None => return (TypeName::simple(UNKNOWN_TYPE), false),
    };

    // Extract the last string from names[]
    let canonical = tn
        .names
        .iter()
        .rev()
        .find_map(|n| match n.node.as_ref() {
            Some(NodeEnum::String(s)) => Some(s.sval.clone()),
            _ => None,
        })
        .unwrap_or_else(|| UNKNOWN_TYPE.to_string())
        .to_lowercase();

    let modifiers = extract_type_modifiers(&tn.typmods);
    let written = written_type(tn);

    // `text[]`, `text[][]`, `text[3]` and `text ARRAY` all have bounds
    // (`spike_array_type_bounds` in `tests/pg_query_spike.rs`).
    if !tn.array_bounds.is_empty() {
        // PostgreSQL rejects an array of a serial type, so the column gets
        // no sequence
        // (`verify/tests/rewrites/pgm007_array_type_rewrite.sql`).
        return (
            TypeName::with_modifiers(canonical, modifiers)
                .array()
                .written_as(written),
            false,
        );
    }

    let serial_integer_type = match canonical.as_str() {
        "smallserial" | "serial2" => Some("int2"),
        "serial" | "serial4" => Some("int4"),
        "bigserial" | "serial8" => Some("int8"),
        _ => None,
    };
    match serial_integer_type {
        // `serial` is not a type. The column's type is the integer type, so
        // that is also what it is written as.
        Some(integer_type) => (TypeName::with_modifiers(integer_type, modifiers), true),
        None => (
            TypeName::with_modifiers(canonical, modifiers).written_as(written),
            false,
        ),
    }
}

/// See `spike_written_type_names_and_modifiers` in `tests/pg_query_spike.rs`
/// for the shapes.
fn written_type(tn: &pg_query::protobuf::TypeName) -> WrittenType {
    let qualified_name: Vec<String> = tn
        .names
        .iter()
        .filter_map(|part| match part.node.as_ref() {
            Some(NodeEnum::String(s)) => Some(s.sval.clone()),
            _ => None,
        })
        .collect();
    WrittenType::new(
        qualified_name,
        tn.typmods.iter().map(written_modifier).collect(),
    )
}

fn written_modifier(typmod: &pg_query::protobuf::Node) -> WrittenModifier {
    use pg_query::protobuf::a_const::Val;
    match typmod.node.as_ref() {
        Some(NodeEnum::Integer(integer)) => WrittenModifier::Constant(integer.ival.to_string()),
        Some(NodeEnum::AConst(constant)) => match &constant.val {
            Some(Val::Ival(integer)) => WrittenModifier::Constant(integer.ival.to_string()),
            Some(Val::Fval(float)) => WrittenModifier::Constant(float.fval.clone()),
            Some(Val::Boolval(boolean)) => WrittenModifier::Constant(boolean.boolval.to_string()),
            Some(Val::Sval(string)) => WrittenModifier::Constant(format!("{:?}", string.sval)),
            Some(Val::Bsval(bit_string)) => {
                WrittenModifier::Constant(format!("bits {:?}", bit_string.bsval))
            }
            None => WrittenModifier::Expression,
        },
        Some(NodeEnum::ColumnRef(name)) => name
            .fields
            .iter()
            .map(|field| match field.node.as_ref() {
                Some(NodeEnum::String(s)) => Some(s.sval.clone()),
                _ => None,
            })
            .collect::<Option<Vec<String>>>()
            .map_or(WrittenModifier::Expression, WrittenModifier::Name),
        _ => WrittenModifier::Expression,
    }
}

/// Extract integer modifiers from `TypeName.typmods[]`.
///
/// Type modifiers appear as `AConst(Integer)` nodes. For example:
/// - `varchar(100)` has modifiers `[100]`
/// - `numeric(10,2)` has modifiers `[10, 2]`
fn extract_type_modifiers(typmods: &[pg_query::protobuf::Node]) -> Vec<i64> {
    let mut mods = Vec::new();
    for node in typmods {
        if let Some(ref inner) = node.node {
            match inner {
                NodeEnum::Integer(i) => {
                    mods.push(i.ival as i64);
                }
                NodeEnum::AConst(ac) => {
                    if let Some(pg_query::protobuf::a_const::Val::Ival(i)) = &ac.val {
                        mods.push(i.ival as i64);
                    }
                }
                _ => {}
            }
        }
    }
    mods
}

/// Convert a pg_query expression node into an IR `DefaultExpr`.
///
/// Mapping:
/// - `AConst` (Integer, String, Boolean) -> `DefaultExpr::Literal`
/// - `FuncCall` -> `DefaultExpr::FunctionCall`
/// - Everything else -> `DefaultExpr::Other`
fn convert_default_expr(node: &pg_query::protobuf::Node) -> DefaultExpr {
    match node.node.as_ref() {
        Some(NodeEnum::AConst(ac)) => {
            let literal_str = match ac.val.as_ref() {
                Some(pg_query::protobuf::a_const::Val::Ival(i)) => i.ival.to_string(),
                Some(pg_query::protobuf::a_const::Val::Sval(s)) => s.sval.clone(),
                Some(pg_query::protobuf::a_const::Val::Boolval(b)) => {
                    if b.boolval { "true" } else { "false" }.to_string()
                }
                Some(pg_query::protobuf::a_const::Val::Fval(f)) => f.fval.clone(),
                Some(pg_query::protobuf::a_const::Val::Bsval(s)) => s.bsval.clone(),
                None => "NULL".to_string(),
            };
            DefaultExpr::Literal(literal_str)
        }
        Some(NodeEnum::FuncCall(fc)) => DefaultExpr::FunctionCall {
            name: bare_function_name(fc),
            args: fc.args.iter().map(deparse_node).collect(),
            calls_in_args: fc.args.iter().flat_map(called_function_names).collect(),
        },
        Some(_) => DefaultExpr::Other {
            sql: deparse_node(node),
            calls: called_function_names(node),
        },
        None => DefaultExpr::Other {
            sql: "NULL".to_string(),
            calls: Vec::new(),
        },
    }
}

fn bare_function_name(call: &pg_query::protobuf::FuncCall) -> String {
    call.funcname
        .iter()
        .rev()
        .find_map(|n| match n.node.as_ref() {
            Some(NodeEnum::String(s)) => Some(s.sval.clone()),
            _ => None,
        })
        .unwrap_or_else(|| "unknown".to_string())
}

/// A call inside a subquery is not found: [`sub_expressions`] does not
/// descend into one, and PostgreSQL rejects a subquery in a column default.
fn called_function_names(node: &pg_query::protobuf::Node) -> Vec<String> {
    let mut names = Vec::new();
    collect_called_function_names(node, &mut names);
    names
}

fn collect_called_function_names(node: &pg_query::protobuf::Node, names: &mut Vec<String>) {
    let Some(inner) = &node.node else {
        return;
    };
    if let NodeEnum::FuncCall(call) = inner {
        names.push(bare_function_name(call));
    }
    for sub_expression in sub_expressions(inner) {
        collect_called_function_names(sub_expression, names);
    }
}

/// True when the `USING` expression `expr` of `ALTER TABLE table ALTER COLUMN
/// column TYPE new_type` is just the column: `column`, `(column)`,
/// `table.column`, or any of them cast to `new_type`. PostgreSQL converts the
/// column the same way without `USING`.
fn is_plain_conversion_of(
    expr: &pg_query::protobuf::Node,
    table: &QualifiedName,
    column: &str,
    new_type: &TypeName,
) -> bool {
    let is_the_column = |node: &pg_query::protobuf::Node| {
        parenthesized_column(node).as_deref() == Some(column)
            || is_column_qualified_by_its_table(node, table, column)
    };
    match expr.node.as_ref() {
        Some(NodeEnum::TypeCast(cast)) => {
            cast.arg.as_deref().is_some_and(is_the_column)
                && is_the_same_type(&extract_type_name(cast.type_name.as_ref()).0, new_type)
        }
        _ => is_the_column(expr),
    }
}

/// For an array the written types count too, because PGM007 reports
/// nothing for a change to the array
/// type the column has: `TYPE label[] USING code::s2.label[]` computes a
/// value when `label` is `public.label`.
fn is_the_same_type(cast_type: &TypeName, new_type: &TypeName) -> bool {
    cast_type == new_type
        && (!new_type.is_array
            || (cast_type.written.names_the_same_type_as(&new_type.written)
                && cast_type
                    .written
                    .has_the_same_modifiers_as(&new_type.written)))
}

/// True when `expr` is `table.column`, or `schema.table.column` with the
/// schema the statement wrote for `table`.
fn is_column_qualified_by_its_table(
    expr: &pg_query::protobuf::Node,
    table: &QualifiedName,
    column: &str,
) -> bool {
    let Some(NodeEnum::ColumnRef(column_ref)) = expr.node.as_ref() else {
        return false;
    };
    let fields: Option<Vec<&str>> = column_ref
        .fields
        .iter()
        .map(|field| match field.node.as_ref() {
            Some(NodeEnum::String(name)) => Some(name.sval.as_str()),
            _ => None,
        })
        .collect();
    match fields.as_deref() {
        Some([table_name, column_name]) => *table_name == table.name && *column_name == column,
        Some([schema, table_name, column_name]) => {
            table.schema.as_deref() == Some(*schema)
                && *table_name == table.name
                && *column_name == column
        }
        _ => false,
    }
}

/// Convert a pg_query `AlterTableStmt` to `IrNode::AlterTable`.
fn convert_alter_table(
    alter: &pg_query::protobuf::AlterTableStmt,
    raw_sql: &str,
) -> IrNode<QualifiedName> {
    let name = relation_to_qualified_name(alter.relation.as_ref());

    let mut actions = Vec::new();

    for cmd_node in &alter.cmds {
        let Some(NodeEnum::AlterTableCmd(cmd)) = cmd_node.node.as_ref() else {
            continue;
        };

        let new_actions = convert_alter_table_cmd(cmd, &name);
        actions.extend(new_actions);
    }

    if actions.is_empty() {
        return IrNode::Ignored {
            raw_sql: raw_sql.to_string(),
        };
    }

    // `inh = false` means ONLY.
    let only = alter
        .relation
        .as_ref()
        .is_some_and(|relation| !relation.inh);

    IrNode::AlterTable(AlterTable {
        name,
        only,
        actions,
    })
}

/// Convert a single `AlterTableCmd` into one or more `AlterTableAction`s.
///
/// Returns a `Vec` because `ADD COLUMN` with inline constraints (e.g. FK,
/// UNIQUE, CHECK) produces the column action *plus* constraint actions,
/// which follow it with origin
/// [`ConstraintOrigin::AddColumn`](crate::parser::ir::ConstraintOrigin::AddColumn).
fn convert_alter_table_cmd(
    cmd: &pg_query::protobuf::AlterTableCmd,
    table: &QualifiedName,
) -> Vec<AlterTableAction<QualifiedName>> {
    match cmd.subtype() {
        pg_query::protobuf::AlterTableType::AtAddColumn => {
            match cmd.def.as_ref().and_then(|d| d.node.as_ref()) {
                Some(NodeEnum::ColumnDef(col)) => {
                    let (col_def, inline_constraints) = convert_column_def(col);
                    let mut result = vec![AlterTableAction::AddColumn(col_def)];
                    result.extend(
                        inline_constraints
                            .into_iter()
                            .map(AlterTableAction::add_column_constraint),
                    );
                    result
                }
                _ => vec![AlterTableAction::Other {
                    description: "ADD COLUMN (unparseable definition)".to_string(),
                }],
            }
        }
        pg_query::protobuf::AlterTableType::AtDropColumn => vec![AlterTableAction::DropColumn {
            name: cmd.name.clone(),
        }],
        pg_query::protobuf::AlterTableType::AtAddConstraint => {
            match cmd.def.as_ref().and_then(|d| d.node.as_ref()) {
                Some(NodeEnum::Constraint(con)) => match not_null_table_constraint_column(con) {
                    Some(column_name) if con.skip_validation => vec![AlterTableAction::Other {
                        description: format!("ADD NOT NULL {column_name} NOT VALID"),
                    }],
                    Some(column_name) => vec![AlterTableAction::SetNotNull { column_name }],
                    None => match convert_table_constraint(con, None) {
                        Some(tc) => vec![AlterTableAction::add_constraint(tc)],
                        None => vec![AlterTableAction::Other {
                            description: "ADD CONSTRAINT (unknown type)".to_string(),
                        }],
                    },
                },
                _ => vec![AlterTableAction::Other {
                    description: "ADD CONSTRAINT (unparseable)".to_string(),
                }],
            }
        }
        pg_query::protobuf::AlterTableType::AtAlterColumnType => {
            // The new type and the USING expression are in cmd.def, a ColumnDef.
            let column_def = cmd
                .def
                .as_ref()
                .and_then(|d| d.node.as_ref())
                .and_then(|n| match n {
                    NodeEnum::ColumnDef(col) => Some(col),
                    _ => None,
                });
            let new_type = column_def
                .map(|col| extract_type_name(col.type_name.as_ref()).0)
                .unwrap_or_else(|| TypeName::simple(UNKNOWN_TYPE));
            let using = column_def
                .and_then(|col| col.raw_default.as_deref())
                .filter(|expr| !is_plain_conversion_of(expr, table, &cmd.name, &new_type))
                .map(deparse_node);

            vec![AlterTableAction::AlterColumnType {
                column_name: cmd.name.clone(),
                new_type,
                old_type: None, // Must be filled in from catalog during linting
                using,
            }]
        }
        pg_query::protobuf::AlterTableType::AtSetNotNull => {
            vec![AlterTableAction::SetNotNull {
                column_name: cmd.name.clone(),
            }]
        }
        pg_query::protobuf::AlterTableType::AtDropNotNull => {
            vec![AlterTableAction::DropNotNull {
                column_name: cmd.name.clone(),
            }]
        }
        pg_query::protobuf::AlterTableType::AtColumnDefault => {
            // pg_query uses a single enum value for both SET DEFAULT and DROP DEFAULT.
            // cmd.def being Some = SET DEFAULT, None = DROP DEFAULT.
            match cmd.def.as_deref().filter(|def| def.node.is_some()) {
                Some(def) => {
                    vec![AlterTableAction::SetDefault {
                        column_name: cmd.name.clone(),
                        default_expr: convert_default_expr(def),
                    }]
                }
                None => vec![AlterTableAction::DropDefault {
                    column_name: cmd.name.clone(),
                }],
            }
        }
        pg_query::protobuf::AlterTableType::AtSetExpression => {
            vec![AlterTableAction::SetExpression {
                column_name: cmd.name.clone(),
            }]
        }
        pg_query::protobuf::AlterTableType::AtAttachPartition => {
            let child = cmd
                .def
                .as_ref()
                .and_then(|d| d.node.as_ref())
                .and_then(|n| match n {
                    NodeEnum::PartitionCmd(pc) => pc
                        .name
                        .as_ref()
                        .map(|rv| relation_to_qualified_name(Some(rv))),
                    _ => None,
                });
            match child {
                Some(child) => vec![AlterTableAction::AttachPartition { child }],
                None => vec![AlterTableAction::Other {
                    description: "ATTACH PARTITION (unparseable)".to_string(),
                }],
            }
        }
        subtype @ (pg_query::protobuf::AlterTableType::AtDetachPartition
        | pg_query::protobuf::AlterTableType::AtDetachPartitionFinalize) => {
            let result = cmd
                .def
                .as_ref()
                .and_then(|d| d.node.as_ref())
                .and_then(|n| match n {
                    NodeEnum::PartitionCmd(pc) => pc.name.as_ref().map(|rv| {
                        let mode = if subtype
                            == pg_query::protobuf::AlterTableType::AtDetachPartitionFinalize
                        {
                            DetachPartitionMode::Finalize
                        } else if pc.concurrent {
                            DetachPartitionMode::Concurrently
                        } else {
                            DetachPartitionMode::Plain
                        };
                        (relation_to_qualified_name(Some(rv)), mode)
                    }),
                    _ => None,
                });
            match result {
                Some((child, mode)) => {
                    vec![AlterTableAction::DetachPartition { child, mode }]
                }
                None => vec![AlterTableAction::Other {
                    description: "DETACH PARTITION (unparseable)".to_string(),
                }],
            }
        }
        pg_query::protobuf::AlterTableType::AtDisableTrig => {
            let scope = if cmd.name.is_empty() {
                TriggerDisableScope::All
            } else {
                TriggerDisableScope::Named(cmd.name.clone())
            };
            vec![AlterTableAction::DisableTrigger { scope }]
        }
        pg_query::protobuf::AlterTableType::AtDisableTrigAll => {
            vec![AlterTableAction::DisableTrigger {
                scope: TriggerDisableScope::All,
            }]
        }
        pg_query::protobuf::AlterTableType::AtDisableTrigUser => {
            vec![AlterTableAction::DisableTrigger {
                scope: TriggerDisableScope::User,
            }]
        }
        pg_query::protobuf::AlterTableType::AtDropConstraint => {
            vec![AlterTableAction::DropConstraint {
                constraint_name: cmd.name.clone(),
            }]
        }
        pg_query::protobuf::AlterTableType::AtValidateConstraint => {
            vec![AlterTableAction::ValidateConstraint {
                constraint_name: cmd.name.clone(),
            }]
        }
        // ENABLE TRIGGER variants — not flagged, no schema state change.
        pg_query::protobuf::AlterTableType::AtEnableTrig
        | pg_query::protobuf::AlterTableType::AtEnableTrigAll
        | pg_query::protobuf::AlterTableType::AtEnableTrigUser
        | pg_query::protobuf::AlterTableType::AtEnableAlwaysTrig
        | pg_query::protobuf::AlterTableType::AtEnableReplicaTrig => {
            vec![AlterTableAction::Other {
                description: format!("{:?}", cmd.subtype()),
            }]
        }
        other => vec![AlterTableAction::Other {
            description: format!("{:?}", other),
        }],
    }
}

/// Convert a pg_query `AlterTableStmt` with `objtype = ObjectIndex` to IR nodes.
///
/// pg_query represents `ALTER INDEX` as `AlterTableStmt` with `objtype = ObjectIndex`.
/// We only model `ATTACH PARTITION`; all other ALTER INDEX subtypes are ignored.
fn convert_alter_index(
    alter: &pg_query::protobuf::AlterTableStmt,
    raw_sql: &str,
) -> Vec<IrNode<QualifiedName>> {
    let parent_name = match alter.relation.as_ref() {
        Some(r) => relation_to_qualified_name(Some(r)),
        None => {
            return vec![IrNode::Ignored {
                raw_sql: raw_sql.to_string(),
            }];
        }
    };

    for cmd_node in &alter.cmds {
        let Some(NodeEnum::AlterTableCmd(cmd)) = cmd_node.node.as_ref() else {
            continue;
        };

        if cmd.subtype() == pg_query::protobuf::AlterTableType::AtAttachPartition {
            let child = cmd
                .def
                .as_ref()
                .and_then(|d| d.node.as_ref())
                .and_then(|n| match n {
                    NodeEnum::PartitionCmd(pc) => pc
                        .name
                        .as_ref()
                        .map(|rv| relation_to_qualified_name(Some(rv))),
                    _ => None,
                });
            if let Some(child_index_name) = child {
                return vec![IrNode::AlterIndexAttachPartition {
                    parent_index_name: parent_name,
                    child_index_name,
                }];
            }
        }
    }

    // All other ALTER INDEX subtypes (SET, RESET, SET TABLESPACE, etc.)
    vec![IrNode::Ignored {
        raw_sql: raw_sql.to_string(),
    }]
}

/// Convert a pg_query `RenameStmt` to the appropriate IR node.
///
/// - `ObjectType::ObjectTable` with no `subname` → `IrNode::RenameTable`
/// - `ObjectType::ObjectColumn` → `IrNode::RenameColumn`
/// - `ObjectType::ObjectIndex` → `IrNode::RenameIndex`
/// - `ObjectType::ObjectTabconstraint` → `IrNode::RenameConstraint`
/// - Everything else, domain constraints included → `IrNode::Ignored`
fn convert_rename_stmt(
    rename: &pg_query::protobuf::RenameStmt,
    raw_sql: &str,
) -> IrNode<QualifiedName> {
    match rename.rename_type() {
        pg_query::protobuf::ObjectType::ObjectTable => {
            let name = relation_to_qualified_name(rename.relation.as_ref());
            IrNode::RenameTable {
                name,
                new_name: rename.newname.clone(),
                if_exists: rename.missing_ok,
            }
        }
        pg_query::protobuf::ObjectType::ObjectColumn
            if rename.relation_type() == pg_query::protobuf::ObjectType::ObjectTable =>
        {
            let table = relation_to_qualified_name(rename.relation.as_ref());
            IrNode::RenameColumn {
                table,
                old_name: rename.subname.clone(),
                new_name: rename.newname.clone(),
            }
        }
        pg_query::protobuf::ObjectType::ObjectIndex => {
            let index = relation_to_qualified_name(rename.relation.as_ref());
            IrNode::RenameIndex {
                index,
                new_name: rename.newname.clone(),
            }
        }
        pg_query::protobuf::ObjectType::ObjectTabconstraint => {
            let table = relation_to_qualified_name(rename.relation.as_ref());
            IrNode::RenameConstraint {
                table,
                old_name: rename.subname.clone(),
                new_name: rename.newname.clone(),
            }
        }
        _ => IrNode::Ignored {
            raw_sql: raw_sql.to_string(),
        },
    }
}

/// Convert a pg_query `Constraint` node into an IR `TableConstraint`.
///
/// `context_column` is the column name when converting an inline constraint
/// on a ColumnDef (used to set the FK's referencing column). For table-level
/// constraints this is `None`.
fn convert_table_constraint(
    con: &pg_query::protobuf::Constraint,
    context_column: Option<&str>,
) -> Option<TableConstraint<QualifiedName>> {
    let name = optional_name(&con.conname);

    match con.contype() {
        pg_query::protobuf::ConstrType::ConstrPrimary => {
            let mut columns = extract_string_list(&con.keys);
            if columns.is_empty()
                && let Some(col) = context_column
            {
                columns.push(col.to_string());
            }
            Some(TableConstraint::PrimaryKey {
                name,
                columns,
                include_columns: extract_string_list(&con.including),
                using_index: optional_name(&con.indexname),
            })
        }
        pg_query::protobuf::ConstrType::ConstrForeign => {
            let ref_table = relation_to_qualified_name(con.pktable.as_ref());
            let ref_columns = extract_string_list(&con.pk_attrs);
            let mut columns = extract_string_list(&con.fk_attrs);
            if columns.is_empty()
                && let Some(col) = context_column
            {
                columns.push(col.to_string());
            }
            Some(TableConstraint::ForeignKey {
                name,
                columns,
                ref_table,
                ref_columns,
                not_valid: con.skip_validation,
            })
        }
        pg_query::protobuf::ConstrType::ConstrUnique => {
            let mut columns = extract_string_list(&con.keys);
            if columns.is_empty()
                && let Some(col) = context_column
            {
                columns.push(col.to_string());
            }
            Some(TableConstraint::Unique {
                name,
                columns,
                include_columns: extract_string_list(&con.including),
                using_index: optional_name(&con.indexname),
            })
        }
        pg_query::protobuf::ConstrType::ConstrCheck => Some(convert_check_constraint(con)),
        pg_query::protobuf::ConstrType::ConstrExclusion => Some(TableConstraint::Exclude {
            name,
            elements: extract_exclusion_elements(&con.exclusions),
            include_columns: extract_string_list(&con.including),
        }),
        _ => None,
    }
}

/// The column of a not-null constraint written as a table constraint,
/// `[CONSTRAINT name] NOT NULL column [NOT VALID] [NO INHERIT]`, which
/// PostgreSQL 18 accepts in `CREATE TABLE` and in `ALTER TABLE ... ADD`.
/// The grammar puts the one column in `keys` (see
/// `spike_pg18_not_null_table_constraint_shape` in `tests/pg_query_spike.rs`).
///
/// The IR has no not-null constraint: in `CREATE TABLE` it makes the column
/// `NOT NULL`, and in `ALTER TABLE` it is a `SetNotNull`, or with `NOT VALID`
/// an `Other` that leaves the column nullable, as existing rows may still
/// hold NULLs. The constraint's name is dropped, as it is for a column's
/// `CONSTRAINT name NOT NULL` (#287).
fn not_null_table_constraint_column(con: &pg_query::protobuf::Constraint) -> Option<String> {
    if con.contype() != pg_query::protobuf::ConstrType::ConstrNotnull {
        return None;
    }
    match extract_string_list(&con.keys).as_slice() {
        [column] => Some(column.clone()),
        _ => None,
    }
}

/// Convert a CHECK `Constraint` node, written on a column or on the table,
/// into `TableConstraint::Check`.
fn convert_check_constraint(
    con: &pg_query::protobuf::Constraint,
) -> TableConstraint<QualifiedName> {
    let raw_expr = con.raw_expr.as_deref();
    TableConstraint::Check {
        name: optional_name(&con.conname),
        expression: raw_expr.map(deparse_node).unwrap_or_default(),
        referenced_columns: raw_expr
            .map(distinct_column_refs_in_order)
            .unwrap_or_default(),
        not_valid: con.skip_validation,
    }
}

/// Convert a pg_query `IndexElem` into an IR `IndexColumn`.
///
/// Shared by `CREATE INDEX` column lists and EXCLUDE constraint elements,
/// which use the identical `IndexElem` node shape. An element that is only a
/// parenthesized column becomes that column, see [`parenthesized_column`].
fn index_elem_to_column(elem: &pg_query::protobuf::IndexElem) -> Option<IndexColumn> {
    if !elem.name.is_empty() {
        return Some(IndexColumn::Column(elem.name.clone()));
    }
    let expr_node = elem.expr.as_deref()?;
    Some(match parenthesized_column(expr_node) {
        Some(column) => IndexColumn::Column(column),
        // The column references are kept for DROP/RENAME tracking.
        None => IndexColumn::Expression {
            text: deparse_node(expr_node),
            referenced_columns: distinct_column_refs_in_order(expr_node),
            generated_name_part: expression_name_part(expr_node),
        },
    })
}

/// The sort order, operator class and collation an index element is written
/// with. A collation written inside a parenthesized column, as in
/// `((a COLLATE "C"))`, counts like one written after it.
fn index_elem_key_options(elem: &pg_query::protobuf::IndexElem) -> IndexKeyOptions {
    use pg_query::protobuf::{SortByDir, SortByNulls};

    let descending = elem.ordering() == SortByDir::SortbyDesc;
    let nulls_first = match elem.nulls_ordering() {
        SortByNulls::SortbyNullsFirst => true,
        SortByNulls::SortbyNullsLast => false,
        _ => descending,
    };
    let collation_in_expression = || match elem.expr.as_deref()?.node.as_ref()? {
        NodeEnum::CollateClause(collate) => dotted_name(&collate.collname),
        _ => None,
    };
    IndexKeyOptions {
        descending,
        nulls_first,
        operator_class: dotted_name(&elem.opclass),
        collation: dotted_name(&elem.collation).or_else(collation_in_expression),
    }
}

/// A possibly qualified name from its list of `String` nodes, joined with
/// dots. `None` for an empty list.
fn dotted_name(parts: &[pg_query::protobuf::Node]) -> Option<String> {
    let parts: Vec<&str> = parts
        .iter()
        .filter_map(|part| match part.node.as_ref() {
            Some(NodeEnum::String(s)) => Some(s.sval.as_str()),
            _ => None,
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join("."))
}

/// The column an index or partition key expression element consists of, when
/// it is nothing but an unqualified column, as in `((a))`, `(((a)))` or
/// `((a COLLATE "C"))`.
///
/// The grammar parses any parenthesized element as an expression, but
/// PostgreSQL's `ComputeIndexAttrs` and `ComputePartitionAttrs` strip any
/// top-level COLLATE and store an element that is then a column reference as
/// that plain column, just as if it had been written `a` or `a COLLATE "C"`.
/// The raw parse tree keeps no node for the parentheses (see
/// `spike_parenthesized_index_column_shape` in `tests/pg_query_spike.rs`).
fn parenthesized_column(expr: &pg_query::protobuf::Node) -> Option<String> {
    match expr.node.as_ref()? {
        NodeEnum::ColumnRef(column) => match column.fields.as_slice() {
            [field] => match field.node.as_ref()? {
                NodeEnum::String(name) => Some(name.sval.clone()),
                _ => None,
            },
            _ => None,
        },
        NodeEnum::CollateClause(collate) => parenthesized_column(collate.arg.as_deref()?),
        _ => None,
    }
}

/// How firmly a candidate name part holds against an enclosing cast or CASE,
/// after the strength levels in Postgres's `FigureColnameInternal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NamePartStrength {
    /// A type name or `case`: an enclosing cast or CASE replaces it with its own.
    Fallback,
    /// A column, field or function name: every enclosing node keeps it.
    Definite,
}

/// The name part Postgres derives for an expression index or EXCLUDE element,
/// following `FigureIndexColname`. An expression it cannot name gives
/// [`IndexColumn::UNNAMED_EXPRESSION_NAME_PART`].
///
/// Each node kind handled here has its naming asserted in
/// `verify/tests/naming/create_index.sql`; any other kind falls back.
fn expression_name_part(expr: &pg_query::protobuf::Node) -> String {
    figure_name_part(expr)
        .map(|(name, _)| name)
        .unwrap_or_else(|| IndexColumn::UNNAMED_EXPRESSION_NAME_PART.to_string())
}

/// Recursive core of [`expression_name_part`]: the candidate name part for one
/// node and how firmly it holds, or `None` when the node yields no name.
fn figure_name_part(node: &pg_query::protobuf::Node) -> Option<(String, NamePartStrength)> {
    use NamePartStrength::{Definite, Fallback};
    use pg_query::protobuf::{AExprKind, MinMaxOp};

    let definite = |name: String| Some((name, Definite));

    match node.node.as_ref()? {
        NodeEnum::ColumnRef(column) => last_string_value(&column.fields).and_then(definite),
        NodeEnum::AIndirection(indirection) => match last_string_value(&indirection.indirection) {
            Some(field) => definite(field),
            None => figure_name_part(indirection.arg.as_deref()?),
        },
        NodeEnum::FuncCall(call) => last_string_value(&call.funcname).and_then(definite),
        NodeEnum::AExpr(expr) if expr.kind() == AExprKind::AexprNullif => {
            definite("nullif".to_string())
        }
        NodeEnum::CoalesceExpr(_) => definite("coalesce".to_string()),
        NodeEnum::MinMaxExpr(min_max) => match min_max.op() {
            MinMaxOp::IsGreatest => definite("greatest".to_string()),
            MinMaxOp::IsLeast => definite("least".to_string()),
            MinMaxOp::Undefined => None,
        },
        NodeEnum::AArrayExpr(_) => definite("array".to_string()),
        NodeEnum::CollateClause(collate) => figure_name_part(collate.arg.as_deref()?),
        NodeEnum::TypeCast(cast) => {
            let operand = cast.arg.as_deref().and_then(figure_name_part);
            if matches!(operand, Some((_, Definite))) {
                return operand;
            }
            cast.type_name
                .as_ref()
                .and_then(|type_name| last_string_value(&type_name.names))
                .map(|type_name| (type_name, Fallback))
                .or(operand)
        }
        NodeEnum::CaseExpr(case) => {
            let else_result = case.defresult.as_deref().and_then(figure_name_part);
            if matches!(else_result, Some((_, Definite))) {
                else_result
            } else {
                Some(("case".to_string(), Fallback))
            }
        }
        _ => None,
    }
}

/// The value of the last `String` node in a name list such as
/// `ColumnRef.fields`, `FuncCall.funcname` or `TypeName.names`, skipping
/// `*` and subscripts.
fn last_string_value(nodes: &[pg_query::protobuf::Node]) -> Option<String> {
    nodes.iter().rev().find_map(|n| match n.node.as_ref() {
        Some(NodeEnum::String(s)) => Some(s.sval.clone()),
        _ => None,
    })
}

/// Extract the element list from an EXCLUDE constraint's `exclusions` field.
///
/// Each entry is a `List` pairing an `IndexElem` with its operator name list
/// (the operator itself is not tracked). See `spike_exclude_constraint_exclusions_shape`
/// in `tests/pg_query_spike.rs` for the confirmed AST shape.
fn extract_exclusion_elements(exclusions: &[pg_query::protobuf::Node]) -> Vec<IndexColumn> {
    exclusions
        .iter()
        .filter_map(|n| match n.node.as_ref() {
            Some(NodeEnum::List(list)) => list.items.first(),
            _ => None,
        })
        .filter_map(|n| match n.node.as_ref() {
            Some(NodeEnum::IndexElem(elem)) => index_elem_to_column(elem),
            _ => None,
        })
        .collect()
}

/// Convert a pg_query `IndexStmt` to `IrNode::CreateIndex`.
fn convert_create_index(idx: &pg_query::protobuf::IndexStmt) -> IrNode<QualifiedName> {
    let table_name = relation_to_qualified_name(idx.relation.as_ref());

    let index_name = if idx.idxname.is_empty() {
        None
    } else {
        Some(idx.idxname.clone())
    };

    let (columns, mut key_options): (Vec<IndexColumn>, Vec<IndexKeyOptions>) = idx
        .index_params
        .iter()
        .filter_map(|p| match p.node.as_ref() {
            Some(NodeEnum::IndexElem(elem)) => {
                Some((index_elem_to_column(elem)?, index_elem_key_options(elem)))
            }
            _ => None,
        })
        .unzip();
    if key_options
        .iter()
        .all(|options| *options == IndexKeyOptions::DEFAULT)
    {
        key_options.clear();
    }

    let include_columns: Vec<String> = idx
        .index_including_params
        .iter()
        .filter_map(|p| match p.node.as_ref() {
            Some(NodeEnum::IndexElem(elem)) if !elem.name.is_empty() => Some(elem.name.clone()),
            _ => None,
        })
        .collect();

    let where_clause = idx.where_clause.as_ref().map(|node| deparse_node(node));

    // `inh=true` means normal inheritance (indexes propagate to children),
    // `inh=false` means ONLY (index on parent only, not propagated).
    let only = idx.relation.as_ref().map(|r| !r.inh).unwrap_or(false);

    // pg_query always fills access_method (defaults to "btree" when USING is omitted).
    // Normalize empty string defensively in case a future pg_query version changes behavior.
    let access_method = if idx.access_method.is_empty() {
        IndexState::DEFAULT_ACCESS_METHOD.to_string()
    } else {
        idx.access_method.clone()
    };

    IrNode::CreateIndex(CreateIndex {
        index_name,
        table_name,
        columns,
        key_options,
        include_columns,
        unique: idx.unique,
        concurrent: idx.concurrent,
        if_not_exists: idx.if_not_exists,
        where_clause,
        only,
        access_method,
    })
}

/// Convert a pg_query `DropStmt` to the appropriate IR node(s).
///
/// Multi-target statements like `DROP TABLE t1, t2` produce one IR node per
/// target, fixing the previous behavior of only handling the first object.
///
/// - `ObjectType::ObjectIndex` -> `IrNode::DropIndex` (one per index)
/// - `ObjectType::ObjectTable` -> `IrNode::DropTable` (one per table)
/// - Everything else -> `IrNode::Ignored`
fn convert_drop_stmt(
    drop: &pg_query::protobuf::DropStmt,
    raw_sql: &str,
) -> Vec<IrNode<QualifiedName>> {
    match drop.remove_type() {
        pg_query::protobuf::ObjectType::ObjectIndex => {
            let qualified_names = extract_all_qualified_names_from_drop_objects(&drop.objects);
            if qualified_names.is_empty() {
                return vec![IrNode::Ignored {
                    raw_sql: raw_sql.to_string(),
                }];
            }
            qualified_names
                .into_iter()
                .map(|index_name| {
                    IrNode::DropIndex(DropIndex {
                        index_name,
                        concurrent: drop.concurrent,
                        if_exists: drop.missing_ok,
                    })
                })
                .collect()
        }
        pg_query::protobuf::ObjectType::ObjectTable => {
            let qualified_names = extract_all_qualified_names_from_drop_objects(&drop.objects);
            if qualified_names.is_empty() {
                return vec![IrNode::Ignored {
                    raw_sql: raw_sql.to_string(),
                }];
            }
            qualified_names
                .into_iter()
                .map(|name| {
                    IrNode::DropTable(DropTable {
                        name,
                        if_exists: drop.missing_ok,
                        cascade: drop.behavior() == pg_query::protobuf::DropBehavior::DropCascade,
                    })
                })
                .collect()
        }
        pg_query::protobuf::ObjectType::ObjectSchema => {
            let names = extract_schema_names_from_drop_objects(&drop.objects);
            if names.is_empty() {
                return vec![IrNode::Ignored {
                    raw_sql: raw_sql.to_string(),
                }];
            }
            names
                .into_iter()
                .map(|schema_name| {
                    IrNode::DropSchema(DropSchema {
                        schema_name,
                        if_exists: drop.missing_ok,
                        cascade: drop.behavior() == pg_query::protobuf::DropBehavior::DropCascade,
                    })
                })
                .collect()
        }
        _ => vec![IrNode::Ignored {
            raw_sql: raw_sql.to_string(),
        }],
    }
}

/// Convert a pg_query `TruncateStmt` to one IR node per target table.
///
/// `TRUNCATE t1, t2, t3 CASCADE` produces three `TruncateTable` nodes,
/// all sharing the same `cascade` flag.
fn convert_truncate_stmt(trunc: &pg_query::protobuf::TruncateStmt) -> Vec<IrNode<QualifiedName>> {
    let cascade = trunc.behavior() == pg_query::protobuf::DropBehavior::DropCascade;

    trunc
        .relations
        .iter()
        .filter_map(|rel_node| {
            rel_node.node.as_ref().and_then(|n| match n {
                NodeEnum::RangeVar(rv) => Some(IrNode::TruncateTable(TruncateTable {
                    name: relation_to_qualified_name(Some(rv)),
                    cascade,
                })),
                _ => None,
            })
        })
        .collect()
}

/// Convert an `InsertStmt` to `IrNode::InsertInto`.
fn convert_insert_stmt(insert: &pg_query::protobuf::InsertStmt) -> IrNode<QualifiedName> {
    let table_name = relation_to_qualified_name(insert.relation.as_ref());
    IrNode::InsertInto(InsertInto { table_name })
}

/// Convert an `UpdateStmt` to `IrNode::UpdateTable`.
fn convert_update_stmt(update: &pg_query::protobuf::UpdateStmt) -> IrNode<QualifiedName> {
    let table_name = relation_to_qualified_name(update.relation.as_ref());
    IrNode::UpdateTable(UpdateTable {
        table_name,
        has_where_clause: update.where_clause.is_some(),
    })
}

/// Convert a `DeleteStmt` to `IrNode::DeleteFrom`.
fn convert_delete_stmt(delete: &pg_query::protobuf::DeleteStmt) -> IrNode<QualifiedName> {
    let table_name = relation_to_qualified_name(delete.relation.as_ref());
    IrNode::DeleteFrom(DeleteFrom {
        table_name,
        has_where_clause: delete.where_clause.is_some(),
    })
}

fn convert_cluster_stmt(cluster: &pg_query::protobuf::ClusterStmt) -> IrNode<QualifiedName> {
    let table = relation_to_qualified_name(cluster.relation.as_ref());
    let index = if cluster.indexname.is_empty() {
        None
    } else {
        Some(cluster.indexname.clone())
    };
    IrNode::Cluster(Cluster { table, index })
}

/// Convert a `VacuumStmt` to IR.
///
/// Only `VACUUM FULL` is relevant — it rewrites the table under ACCESS EXCLUSIVE.
/// Plain `VACUUM` (no `FULL` option) is mapped to `Ignored`.
fn convert_vacuum_stmt(vacuum: &pg_query::protobuf::VacuumStmt) -> Vec<IrNode<QualifiedName>> {
    let is_full = vacuum.options.iter().any(|n| {
        matches!(
            n.node.as_ref(),
            Some(NodeEnum::DefElem(d)) if d.defname == "full"
        )
    });

    if !is_full {
        return vec![IrNode::Ignored {
            raw_sql: String::new(),
        }];
    }

    // `VACUUM FULL;` with no table list vacuums ALL tables in the database.
    if vacuum.rels.is_empty() {
        return vec![IrNode::VacuumFull(VacuumFull { table: None })];
    }

    vacuum
        .rels
        .iter()
        .filter_map(|n| match n.node.as_ref() {
            Some(NodeEnum::VacuumRelation(vr)) => {
                let table = relation_to_qualified_name(vr.relation.as_ref());
                Some(IrNode::VacuumFull(VacuumFull { table: Some(table) }))
            }
            _ => None,
        })
        .collect()
}

fn convert_reindex_stmt(reindex: &pg_query::protobuf::ReindexStmt) -> IrNode<QualifiedName> {
    use pg_query::protobuf::ReindexObjectType;

    let concurrent = reindex.params.iter().any(|n| {
        matches!(
            n.node.as_ref(),
            Some(NodeEnum::DefElem(d)) if d.defname == "concurrently"
        )
    });

    let (kind, target) = match reindex.kind() {
        ReindexObjectType::ReindexObjectTable => {
            let name = relation_to_qualified_name(reindex.relation.as_ref());
            (ReindexObjectKind::Table, ReindexTarget::Relation(name))
        }
        ReindexObjectType::ReindexObjectIndex => {
            let name = relation_to_qualified_name(reindex.relation.as_ref());
            (ReindexObjectKind::Index, ReindexTarget::Relation(name))
        }
        ReindexObjectType::ReindexObjectSchema => (
            ReindexObjectKind::Schema,
            ReindexTarget::Named(reindex.name.clone()),
        ),
        ReindexObjectType::ReindexObjectDatabase => (
            ReindexObjectKind::Database,
            ReindexTarget::Named(reindex.name.clone()),
        ),
        ReindexObjectType::ReindexObjectSystem => (
            ReindexObjectKind::System,
            ReindexTarget::Named(reindex.name.clone()),
        ),
        _ => (
            ReindexObjectKind::Database,
            ReindexTarget::Named(reindex.name.clone()),
        ),
    };

    IrNode::Reindex(Reindex {
        kind,
        target,
        concurrent,
    })
}

/// Extract schema names from `DropStmt.objects[]` for `DROP SCHEMA`.
///
/// Unlike tables/indexes (where objects are wrapped in `List` nodes), schema
/// names are stored as bare `String` nodes directly in the objects array.
fn extract_schema_names_from_drop_objects(objects: &[pg_query::protobuf::Node]) -> Vec<String> {
    objects
        .iter()
        .filter_map(|obj| {
            if let Some(NodeEnum::String(s)) = obj.node.as_ref() {
                Some(s.sval.clone())
            } else {
                None
            }
        })
        .collect()
}

/// Extract ALL qualified names from `DropStmt.objects[]` for multi-object
/// `DROP TABLE` / `DROP INDEX`.
///
/// For `DROP TABLE foo, myschema.bar`, returns both names.
fn extract_all_qualified_names_from_drop_objects(
    objects: &[pg_query::protobuf::Node],
) -> Vec<QualifiedName> {
    objects
        .iter()
        .filter_map(|obj| {
            if let Some(NodeEnum::List(list)) = obj.node.as_ref() {
                let strings: Vec<String> = list
                    .items
                    .iter()
                    .filter_map(|item| match item.node.as_ref() {
                        Some(NodeEnum::String(s)) => Some(s.sval.clone()),
                        _ => None,
                    })
                    .collect();

                match strings.len() {
                    1 => Some(QualifiedName::unqualified(&strings[0])),
                    2 => Some(QualifiedName::qualified(&strings[0], &strings[1])),
                    _ if !strings.is_empty() => {
                        let name = strings.last().cloned().unwrap_or_default();
                        let schema = strings[strings.len() - 2].clone();
                        Some(QualifiedName::qualified(schema, name))
                    }
                    _ => None,
                }
            } else {
                None
            }
        })
        .collect()
}

/// Convert a pg_query `RangeVar` (relation reference) to a `QualifiedName`.
fn relation_to_qualified_name(rel: Option<&pg_query::protobuf::RangeVar>) -> QualifiedName {
    match rel {
        Some(r) => {
            if r.schemaname.is_empty() {
                QualifiedName::unqualified(&r.relname)
            } else {
                QualifiedName::qualified(&r.schemaname, &r.relname)
            }
        }
        None => QualifiedName::unqualified("unknown"),
    }
}

/// Map a `RangeVar`'s `relpersistence` field to `TablePersistence`.
///
/// In pg_query, the `relpersistence` field is a single character:
/// - `'t'` → Temporary
/// - `'u'` → Unlogged
/// - anything else (typically `'p'` or empty) → Permanent
fn relation_persistence(rel: Option<&pg_query::protobuf::RangeVar>) -> TablePersistence {
    match rel.map(|r| r.relpersistence.as_str()) {
        Some("u") => TablePersistence::Unlogged,
        Some("t") => TablePersistence::Temporary,
        _ => TablePersistence::Permanent,
    }
}

/// Extract a list of string values from pg_query `Node` lists.
///
/// Used for extracting column names from `keys[]`, `fk_attrs[]`, `pk_attrs[]`.
fn extract_string_list(nodes: &[pg_query::protobuf::Node]) -> Vec<String> {
    nodes
        .iter()
        .filter_map(|n| match n.node.as_ref() {
            Some(NodeEnum::String(s)) => Some(s.sval.clone()),
            _ => None,
        })
        .collect()
}

/// Distinct column names an expression references, in order of first
/// appearance, from every `ColumnRef` anywhere in it.
///
/// The one walker for every expression whose columns the catalog tracks:
/// CHECK constraints, whose generated name depends on how many distinct
/// columns they reference, and index, EXCLUDE and partition key expression
/// elements, which DROP COLUMN and RENAME COLUMN replay and PGM005 match on.
/// It descends into operators, boolean logic, function arguments (named ones
/// too), casts, COLLATE, NULL, boolean and `IS JSON` tests, CASE, COALESCE,
/// GREATEST and LEAST, ROW and ARRAY constructors, IN lists, BETWEEN bounds,
/// subscripts, field selections, and the XML and SQL/JSON special forms
/// (`XMLELEMENT`, `XMLSERIALIZE`, `IS DOCUMENT`, `JSON_OBJECT`, `JSON_VALUE`,
/// ...). PostgreSQL drops an index whose expression references a dropped
/// column through any of these
/// (`verify/tests/other/drop_column_expression_index.sql`, and for the
/// SQL/JSON forms `drop_column_sql_json_constructor_expression_index.sql` and
/// `drop_column_sql_json_expression_index.sql` beside it).
///
/// Limits:
/// - A reference contributes its last name, so `t.a` and `s.t.a` give `a`.
///   PostgreSQL indexes `((t.a))` as the plain column `a`, but
///   [`parenthesized_column`] unwraps only an unqualified name, so the IR
///   keeps it as an expression element that references `a`.
/// - A one-name reference that names the table rather than a column, such as
///   the whole-row reference `t` in an index on `t`, gives a column of that
///   name. PostgreSQL keeps such an index on DROP COLUMN, as replay does while
///   the table has no column of that name. `t.*` gives nothing.
/// - Subqueries (`JSON_ARRAY(SELECT ...)` too), aggregate `FILTER` and
///   `ORDER BY`, and window clauses are not searched; PostgreSQL rejects them
///   in index expressions, partition keys and CHECK constraints. A partition
///   key element left with no column keeps its deparsed text instead.
fn distinct_column_refs_in_order(node: &pg_query::protobuf::Node) -> Vec<String> {
    let mut refs = Vec::new();
    collect_distinct_column_refs(node, &mut refs);
    refs
}

/// Recursive helper for [`distinct_column_refs_in_order`].
fn collect_distinct_column_refs(node: &pg_query::protobuf::Node, refs: &mut Vec<String>) {
    let Some(inner) = &node.node else {
        return;
    };
    if let NodeEnum::ColumnRef(column) = inner {
        if let Some(last) = column.fields.last()
            && let Some(NodeEnum::String(s)) = &last.node
            && !refs.contains(&s.sval)
        {
            refs.push(s.sval.clone());
        }
        return;
    }
    for sub_expression in sub_expressions(inner) {
        collect_distinct_column_refs(sub_expression, refs);
    }
}

/// The direct sub-expressions of a raw expression node, in source order.
fn sub_expressions(node: &NodeEnum) -> Vec<&pg_query::protobuf::Node> {
    match node {
        NodeEnum::AExpr(expr) => [expr.lexpr.as_deref(), expr.rexpr.as_deref()]
            .into_iter()
            .flatten()
            .collect(),
        NodeEnum::BoolExpr(expr) => expr.args.iter().collect(),
        NodeEnum::FuncCall(call) => call.args.iter().collect(),
        NodeEnum::NamedArgExpr(arg) => arg.arg.as_deref().into_iter().collect(),
        NodeEnum::TypeCast(cast) => cast.arg.as_deref().into_iter().collect(),
        NodeEnum::CollateClause(collate) => collate.arg.as_deref().into_iter().collect(),
        NodeEnum::NullTest(test) => test.arg.as_deref().into_iter().collect(),
        NodeEnum::BooleanTest(test) => test.arg.as_deref().into_iter().collect(),
        NodeEnum::JsonIsPredicate(test) => test.expr.as_deref().into_iter().collect(),
        NodeEnum::CaseExpr(case) => case
            .arg
            .as_deref()
            .into_iter()
            .chain(&case.args)
            .chain(case.defresult.as_deref())
            .collect(),
        NodeEnum::CaseWhen(when) => [when.expr.as_deref(), when.result.as_deref()]
            .into_iter()
            .flatten()
            .collect(),
        NodeEnum::CoalesceExpr(coalesce) => coalesce.args.iter().collect(),
        NodeEnum::MinMaxExpr(min_max) => min_max.args.iter().collect(),
        NodeEnum::RowExpr(row) => row.args.iter().collect(),
        NodeEnum::AArrayExpr(array) => array.elements.iter().collect(),
        NodeEnum::List(list) => list.items.iter().collect(),
        NodeEnum::AIndirection(indirection) => indirection
            .arg
            .as_deref()
            .into_iter()
            .chain(&indirection.indirection)
            .collect(),
        NodeEnum::AIndices(indices) => [indices.lidx.as_deref(), indices.uidx.as_deref()]
            .into_iter()
            .flatten()
            .collect(),
        NodeEnum::XmlExpr(xml) => xml.named_args.iter().chain(&xml.args).collect(),
        // XMLATTRIBUTES and XMLFOREST hold each item as a ResTarget.
        NodeEnum::ResTarget(target) => target.val.as_deref().into_iter().collect(),
        NodeEnum::XmlSerialize(serialize) => serialize.expr.as_deref().into_iter().collect(),
        NodeEnum::JsonObjectConstructor(object) => object.exprs.iter().collect(),
        NodeEnum::JsonArrayConstructor(array) => array.exprs.iter().collect(),
        NodeEnum::JsonKeyValue(pair) => json_key_value_expressions(pair).collect(),
        NodeEnum::JsonValueExpr(value) => json_value_expressions(Some(value)).collect(),
        NodeEnum::JsonParseExpr(parse) => json_value_expressions(parse.expr.as_deref()).collect(),
        NodeEnum::JsonScalarExpr(scalar) => scalar.expr.as_deref().into_iter().collect(),
        NodeEnum::JsonSerializeExpr(serialize) => {
            json_value_expressions(serialize.expr.as_deref()).collect()
        }
        NodeEnum::JsonFuncExpr(function) => {
            json_value_expressions(function.context_item.as_deref())
                .chain(function.pathspec.as_deref())
                .chain(&function.passing)
                .chain(
                    [function.on_empty.as_deref(), function.on_error.as_deref()]
                        .into_iter()
                        .flatten()
                        .filter_map(|behavior| behavior.expr.as_deref()),
                )
                .collect()
        }
        NodeEnum::JsonArgument(passed) => json_value_expressions(passed.val.as_deref()).collect(),
        NodeEnum::JsonObjectAgg(aggregate) => aggregate
            .arg
            .as_deref()
            .into_iter()
            .flat_map(json_key_value_expressions)
            .collect(),
        NodeEnum::JsonArrayAgg(aggregate) => {
            json_value_expressions(aggregate.arg.as_deref()).collect()
        }
        _ => Vec::new(),
    }
}

fn json_key_value_expressions(
    pair: &pg_query::protobuf::JsonKeyValue,
) -> impl Iterator<Item = &pg_query::protobuf::Node> {
    pair.key
        .as_deref()
        .into_iter()
        .chain(json_value_expressions(pair.value.as_deref()))
}

fn json_value_expressions(
    value: Option<&pg_query::protobuf::JsonValueExpr>,
) -> impl Iterator<Item = &pg_query::protobuf::Node> {
    value.into_iter().flat_map(|value| {
        [value.raw_expr.as_deref(), value.formatted_expr.as_deref()]
            .into_iter()
            .flatten()
    })
}

/// Deparse a pg_query node back to SQL text using pg_query's deparser.
///
/// Falls back to a debug representation if deparsing fails.
///
/// Instead of hardcoding a PostgreSQL version number (which causes a SIGABRT when
/// the linked libpg_query has a different `PG_VERSION_NUM`), we parse a trivial
/// `SELECT NULL` statement to obtain a `ParseResult` with the correct version,
/// then splice our target node into its AST before deparsing.
fn deparse_node(node: &pg_query::protobuf::Node) -> String {
    // Parse a trivial SELECT to get a ParseResult with the correct version
    let mut parse_result = match pg_query::parse("SELECT NULL", pg_query::ParserOptions::DEFAULT) {
        Ok(pr) => pr,
        Err(_) => return format!("{:?}", node.node),
    };

    // Replace the target list's value with our node
    if let Some(stmt) = parse_result.protobuf.stmts.first_mut()
        && let Some(ref mut stmt_node) = stmt.stmt
        && let Some(NodeEnum::SelectStmt(ref mut select)) = stmt_node.node
        && let Some(first_target) = select.target_list.first_mut()
        && let Some(NodeEnum::ResTarget(ref mut res)) = first_target.node
    {
        res.val = Some(Box::new(node.clone()));
    }

    match pg_query::deparse(&parse_result.protobuf, pg_query::DeparseOptions::default()) {
        Ok(sql) => {
            // Strip the "SELECT " prefix
            sql.strip_prefix("SELECT ").unwrap_or(&sql).to_string()
        }
        Err(_) => format!("{:?}", node.node),
    }
}
