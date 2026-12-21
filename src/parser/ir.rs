//! Intermediate Representation (IR) for SQL statements
//!
//! The IR layer decouples the parser from the rule engine. It represents
//! only the information needed for linting, not the full PostgreSQL AST.

use crate::names::{RelationName, ResolvedName, TEMPORARY_SCHEMA};
use std::fmt;

/// A parsed SQL statement mapped to a high-level operation.
/// Each variant carries only the fields rules need — not the full AST.
///
/// Generic over the type of its relation names. The parser produces
/// `IrNode<QualifiedName>`, whose schemas are optional; normalization
/// resolves that into the default `IrNode<ResolvedName>`, which is what
/// replay and the rules see. Bare names (`RENAME TO` targets, index names in
/// `CREATE INDEX`, constraint and column names) stay `String`.
#[derive(Debug, Clone, PartialEq)]
pub enum IrNode<N = ResolvedName> {
    CreateTable(CreateTable<N>),
    AlterTable(AlterTable<N>),
    CreateIndex(CreateIndex<N>),
    DropIndex(DropIndex<N>),
    DropTable(DropTable<N>),
    DropSchema(DropSchema),
    TruncateTable(TruncateTable<N>),
    /// DML: INSERT INTO a table.
    InsertInto(InsertInto<N>),
    /// DML: UPDATE rows in a table.
    UpdateTable(UpdateTable<N>),
    /// DML: DELETE FROM a table.
    DeleteFrom(DeleteFrom<N>),
    /// CLUSTER rewrites the table under ACCESS EXCLUSIVE lock.
    Cluster(Cluster<N>),
    /// `VACUUM FULL` rewrites the table under ACCESS EXCLUSIVE lock.
    VacuumFull(VacuumFull<N>),
    /// `REINDEX`; without `CONCURRENTLY` it takes SHARE on the table and ACCESS EXCLUSIVE on each rebuilt index.
    Reindex(Reindex<N>),
    /// `ALTER INDEX parent ATTACH PARTITION child` — attaches a child index
    /// to a parent ON ONLY index, making it valid (recursive).
    AlterIndexAttachPartition {
        parent_index_name: N,
        child_index_name: N,
    },
    /// Rename an existing table. pg_query emits `RenameStmt`, not `AlterTableStmt`.
    /// `new_name` is bare: the grammar allows no schema, and a rename never
    /// moves a table to another schema.
    RenameTable {
        name: N,
        new_name: String,
        /// `ALTER TABLE IF EXISTS`: no error, and no rename, when no
        /// relation has the name.
        if_exists: bool,
    },
    /// Rename a column on an existing table. pg_query emits `RenameStmt`.
    RenameColumn {
        table: N,
        old_name: String,
        new_name: String,
    },
    /// Rename an existing index. pg_query emits `RenameStmt`.
    RenameIndex {
        index: N,
        new_name: String,
    },
    /// `ALTER TABLE ... RENAME CONSTRAINT`. pg_query emits `RenameStmt`.
    /// The constraint names are bare: a constraint belongs to its table.
    /// `ALTER DOMAIN ... RENAME CONSTRAINT` is `Ignored`.
    RenameConstraint {
        table: N,
        old_name: String,
        new_name: String,
    },
    /// A statement that starts or ends a transaction block. `COMMIT AND
    /// CHAIN` and `ROLLBACK AND CHAIN` become two nodes, the end followed by
    /// `Begin`, as they start the next transaction at once. Savepoints,
    /// `ROLLBACK TO` and the two-phase commit statements are `Ignored`.
    TransactionControl(TransactionControl),
    /// `CREATE TABLE ... AS`, `SELECT ... INTO` or `CREATE MATERIALIZED VIEW`:
    /// a statement that creates the relation `name` from a query. The
    /// relation's columns are not modelled, so it gets no table in the
    /// catalog. Replay records only that the history creates the name.
    /// `if_not_exists` is never set for `SELECT ... INTO`, which has no such
    /// clause. `temporary` is set for `CREATE TEMPORARY TABLE ... AS` and
    /// `SELECT ... INTO TEMPORARY`. The name of a temporary one is still
    /// resolved like a permanent relation's and not into `pg_temp`.
    CreateTableAs {
        name: N,
        if_not_exists: bool,
        temporary: bool,
    },
    /// `CREATE VIEW`, `CREATE SEQUENCE`, `CREATE FOREIGN TABLE` or
    /// `CREATE TYPE ... AS (...)`: a statement that creates the relation
    /// `name`, which is not a table. It gets no table in the catalog. Replay
    /// records only that the history creates the name, so that an
    /// `ALTER TABLE` naming it is not taken for one on an unseen table.
    CreateOtherRelation {
        name: N,
    },
    /// A `SELECT` that calls TimescaleDB's `create_hypertable` or
    /// `create_distributed_hypertable`: each of `tables`, one per call that
    /// names its table with a string constant, becomes a hypertable. Never
    /// empty: a `SELECT` whose calls name no table is `Ignored`.
    CreateHypertable {
        tables: Vec<N>,
    },
    /// SQL that parsed successfully but has no IR mapping (e.g., GRANT, COMMENT ON).
    /// Not an error — just not relevant to linting.
    Ignored {
        raw_sql: String,
    },
    /// SQL that failed to parse or is inherently opaque (DO $$ blocks, dynamic SQL).
    /// Replay skips it.
    Unparseable {
        raw_sql: String,
        /// Why the statement failed to parse, which PGM902 reports. `None`
        /// for a statement that parsed and is opaque.
        parse_error: Option<ParseFailure>,
    },
}

/// Why an [`IrNode::Unparseable`] node failed to parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseFailure {
    /// The parser's or the scanner's message, on one line.
    pub error: String,
    /// How much of the source the node stands for.
    pub extent: ParseFailureExtent,
}

/// How much of a source a [`ParseFailure`] lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseFailureExtent {
    /// One statement the parser rejected. The statements around it were
    /// parsed on their own.
    Statement,
    /// A whole source the scanner rejected (an unterminated string, comment
    /// or dollar quote, a NUL byte), which cannot be split into statements.
    UnsplitSource,
    /// A whole file its migration tool fails on before it runs any of it.
    /// The PostgreSQL parser was not asked.
    FileRejectedByItsTool,
}

impl ParseFailure {
    /// The failure of one statement, with the parser's message.
    pub fn of_statement(error: String) -> Self {
        Self {
            error,
            extent: ParseFailureExtent::Statement,
        }
    }

    /// The failure of a file its migration tool fails on. `error` names the
    /// tool and the reason, as a clause that messages end with a full stop.
    pub fn of_a_file_its_tool_rejects(error: String) -> Self {
        Self {
            error,
            extent: ParseFailureExtent::FileRejectedByItsTool,
        }
    }

    /// The failure of a source that cannot be split into statements, with
    /// the scanner's message.
    pub fn of_unsplit_source(error: String) -> Self {
        Self {
            error,
            extent: ParseFailureExtent::UnsplitSource,
        }
    }
}

impl<N> IrNode<N> {
    /// Every name in the statement that names a table or a relation made in
    /// a table's place: the one the statement is on and the ones it
    /// references (a partition's parent or child, a foreign key's target).
    /// Index names are left out.
    ///
    /// Every variant is spelled out, without wildcards, so a new variant or
    /// a new name-bearing one fails to compile until it is handled here.
    pub fn table_names(&self) -> Vec<&N> {
        match self {
            IrNode::CreateTable(create_table) => std::iter::once(&create_table.name)
                .chain(&create_table.partition_of)
                .chain(
                    create_table
                        .constraints
                        .iter()
                        .filter_map(TableConstraint::referenced_table),
                )
                .collect(),
            IrNode::AlterTable(alter_table) => std::iter::once(&alter_table.name)
                .chain(
                    alter_table
                        .actions
                        .iter()
                        .filter_map(AlterTableAction::other_table),
                )
                .collect(),
            IrNode::CreateIndex(create_index) => vec![&create_index.table_name],
            IrNode::DropTable(drop_table) => vec![&drop_table.name],
            IrNode::TruncateTable(truncate) => vec![&truncate.name],
            IrNode::InsertInto(insert) => vec![&insert.table_name],
            IrNode::UpdateTable(update) => vec![&update.table_name],
            IrNode::DeleteFrom(delete) => vec![&delete.table_name],
            IrNode::Cluster(cluster) => vec![&cluster.table],
            IrNode::VacuumFull(vacuum) => vacuum.table.iter().collect(),
            IrNode::Reindex(reindex) => match (&reindex.kind, &reindex.target) {
                (ReindexObjectKind::Table, ReindexTarget::Relation(table)) => vec![table],
                (
                    ReindexObjectKind::Table
                    | ReindexObjectKind::Index
                    | ReindexObjectKind::Schema
                    | ReindexObjectKind::Database
                    | ReindexObjectKind::System,
                    ReindexTarget::Relation(_) | ReindexTarget::Named(_),
                ) => Vec::new(),
            },
            IrNode::RenameTable { name, .. } => vec![name],
            IrNode::RenameColumn {
                table,
                old_name: _,
                new_name: _,
            }
            | IrNode::RenameConstraint {
                table,
                old_name: _,
                new_name: _,
            } => vec![table],
            IrNode::CreateTableAs { name, .. } => vec![name],
            IrNode::CreateOtherRelation { name } => vec![name],
            IrNode::DropIndex(_)
            | IrNode::DropSchema(_)
            | IrNode::AlterIndexAttachPartition {
                parent_index_name: _,
                child_index_name: _,
            }
            | IrNode::RenameIndex {
                index: _,
                new_name: _,
            }
            | IrNode::TransactionControl(_)
            // Counted here, the table of a `create_hypertable` call would no
            // longer be an unseen table to the rules, in a unit that also
            // creates a temporary table of its name.
            | IrNode::CreateHypertable { tables: _ }
            | IrNode::Ignored { raw_sql: _ }
            | IrNode::Unparseable {
                raw_sql: _,
                parse_error: _,
            } => Vec::new(),
        }
    }
}

/// How a [`IrNode::TransactionControl`] statement moves the transaction state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionControl {
    /// `BEGIN` or `START TRANSACTION`, with any transaction modes.
    Begin,
    /// `COMMIT` or `END`.
    Commit,
    /// `ROLLBACK` or `ABORT`.
    Rollback,
}

/// Partition strategy for `CREATE TABLE ... PARTITION BY`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartitionStrategy {
    Range,
    List,
    Hash,
}

/// Partition key specification from `CREATE TABLE ... PARTITION BY strategy (columns)`.
#[derive(Debug, Clone, PartialEq)]
pub struct PartitionBy {
    pub strategy: PartitionStrategy,
    pub columns: Vec<String>,
}

/// Table persistence mode, mapping 1:1 to PostgreSQL's `relpersistence`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TablePersistence {
    /// Regular permanent table (relpersistence = 'p', default).
    Permanent,
    /// Unlogged table — not WAL-logged, truncated on crash recovery,
    /// not replicated to standbys (relpersistence = 'u').
    Unlogged,
    /// Temporary table — session-local, dropped at end of session or
    /// transaction (relpersistence = 't').
    Temporary,
}

/// Scope of a `DISABLE TRIGGER` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerDisableScope {
    /// `DISABLE TRIGGER name` — disables a specific trigger.
    Named(String),
    /// `DISABLE TRIGGER ALL` — disables all triggers including system/FK triggers.
    All,
    /// `DISABLE TRIGGER USER` — disables only user-defined triggers, not FK triggers.
    User,
}

/// The form of an `ALTER TABLE ... DETACH PARTITION`. Every form ends with
/// the child a standalone table; they differ in the lock on the parent and in
/// whether a transaction block may hold them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetachPartitionMode {
    /// `DETACH PARTITION child`: ACCESS EXCLUSIVE on the parent.
    Plain,
    /// `DETACH PARTITION child CONCURRENTLY`: SHARE UPDATE EXCLUSIVE on the
    /// parent, and PostgreSQL rejects it inside a transaction block.
    Concurrently,
    /// `DETACH PARTITION child FINALIZE`: completes an interrupted
    /// `DETACH ... CONCURRENTLY`. SHARE UPDATE EXCLUSIVE on the parent and
    /// ACCESS EXCLUSIVE on the child, and it waits for older snapshots before
    /// it returns (measured by hand on PostgreSQL 14.24, 16.15 and 18.6). A
    /// transaction block may hold it.
    Finalize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateTable<N = ResolvedName> {
    pub name: N,
    pub columns: Vec<ColumnDef>,
    pub constraints: Vec<TableConstraint<N>>,
    pub persistence: TablePersistence,
    pub if_not_exists: bool,
    /// `PARTITION BY strategy (columns)` clause, if present.
    pub partition_by: Option<PartitionBy>,
    /// Parent table for `CREATE TABLE child PARTITION OF parent ...`.
    pub partition_of: Option<N>,
    /// `WITH (tsdb.hypertable)`: TimescaleDB creates the table as a
    /// hypertable.
    pub is_hypertable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AlterTable<N = ResolvedName> {
    pub name: N,
    /// `ALTER TABLE ONLY name`: the statement applies to `name` alone and
    /// not to its partitions or inheritance children. On a table without
    /// any, `ONLY` changes nothing.
    pub only: bool,
    pub actions: Vec<AlterTableAction<N>>,
}

impl<N> AlterTable<N> {
    /// The index name of each `ADD PRIMARY KEY` or `ADD UNIQUE ... USING
    /// INDEX index` in this statement, in statement order.
    pub fn using_index_constraints(&self) -> impl Iterator<Item = &str> {
        self.actions.iter().filter_map(|action| match action {
            AlterTableAction::AddConstraint {
                constraint:
                    TableConstraint::PrimaryKey {
                        using_index: Some(index),
                        ..
                    },
                ..
            } => Some(index.as_str()),
            AlterTableAction::AddConstraint {
                constraint:
                    TableConstraint::Unique {
                        using_index: Some(index),
                        ..
                    },
                ..
            } => Some(index.as_str()),
            _ => None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AlterTableAction<N = ResolvedName> {
    AddColumn(ColumnDef),
    DropColumn {
        name: String,
    },
    /// A constraint the statement adds, from an `ADD CONSTRAINT` or written
    /// inline in an `ADD COLUMN`. Rules treat both alike; `origin` tells them
    /// apart because Postgres names them in different orders.
    ///
    /// A constraint whose origin is [`ConstraintOrigin::AddColumn`] directly
    /// follows the `AddColumn` it was written in, with the other inline
    /// constraints of that column, in written order. Replay relies on this
    /// to find each one's `ADD COLUMN`.
    AddConstraint {
        constraint: TableConstraint<N>,
        origin: ConstraintOrigin,
    },
    AlterColumnType {
        column_name: String,
        new_type: TypeName,
        /// Only available if catalog provides it — not from the SQL itself.
        /// Rules that need old_type must look it up in the catalog.
        old_type: Option<TypeName>,
        /// The `USING` expression, deparsed, when it computes a new value.
        /// `None` without `USING`, and also when the expression is just the
        /// column, alone, qualified by its table or cast to the new type:
        /// PostgreSQL then converts the column as it does without `USING`
        /// (`verify/tests/rewrites/pgm007_using_expression_rewrite.sql`).
        using: Option<String>,
    },
    /// SET NOT NULL on an existing column (requires ACCESS EXCLUSIVE lock).
    SetNotNull {
        column_name: String,
    },
    /// DROP NOT NULL on an existing column — allows NULLs.
    DropNotNull {
        column_name: String,
    },
    /// SET DEFAULT on an existing column — assigns a new default value.
    SetDefault {
        column_name: String,
        default_expr: DefaultExpr,
    },
    /// DROP DEFAULT on an existing column — removes the default value.
    DropDefault {
        column_name: String,
    },
    /// `ALTER COLUMN ... SET EXPRESSION AS (expr)` (PostgreSQL 17+): a new
    /// expression for a generated column. The statement does not say
    /// whether the column is stored or virtual; the catalog does
    /// (`ColumnState::is_virtual_generated`).
    SetExpression {
        column_name: String,
    },
    /// DROP CONSTRAINT by name.
    DropConstraint {
        constraint_name: String,
    },
    /// VALIDATE CONSTRAINT by name — clears the `not_valid` flag on FK/CHECK.
    ValidateConstraint {
        constraint_name: String,
    },
    /// `ALTER TABLE parent ATTACH PARTITION child FOR VALUES ...`
    AttachPartition {
        child: N,
    },
    /// `ALTER TABLE parent DETACH PARTITION child [CONCURRENTLY | FINALIZE]`
    DetachPartition {
        child: N,
        mode: DetachPartitionMode,
    },
    /// `ALTER TABLE ... DISABLE TRIGGER [name | ALL | USER]`
    DisableTrigger {
        scope: TriggerDisableScope,
    },
    /// Catch-all for ALTER TABLE actions we parse but don't model.
    Other {
        description: String,
    },
}

impl<N> AlterTableAction<N> {
    /// The table the action names besides the altered one: the partition it
    /// attaches or detaches, or the target of the foreign key it adds.
    pub fn other_table(&self) -> Option<&N> {
        match self {
            AlterTableAction::AddConstraint {
                constraint,
                origin: _,
            } => constraint.referenced_table(),
            AlterTableAction::AttachPartition { child }
            | AlterTableAction::DetachPartition { child, mode: _ } => Some(child),
            AlterTableAction::AddColumn(_)
            | AlterTableAction::DropColumn { .. }
            | AlterTableAction::AlterColumnType { .. }
            | AlterTableAction::SetNotNull { .. }
            | AlterTableAction::DropNotNull { .. }
            | AlterTableAction::SetDefault { .. }
            | AlterTableAction::DropDefault { .. }
            | AlterTableAction::SetExpression { .. }
            | AlterTableAction::DropConstraint { .. }
            | AlterTableAction::ValidateConstraint { .. }
            | AlterTableAction::DisableTrigger { .. }
            | AlterTableAction::Other { .. } => None,
        }
    }

    /// An `ADD CONSTRAINT` subcommand adding `constraint`.
    pub fn add_constraint(constraint: TableConstraint<N>) -> Self {
        Self::AddConstraint {
            constraint,
            origin: ConstraintOrigin::AddConstraint,
        }
    }

    /// `constraint` written inline in the column definition of the
    /// preceding `ADD COLUMN`, as in `ADD COLUMN b int UNIQUE`.
    pub fn add_column_constraint(constraint: TableConstraint<N>) -> Self {
        Self::AddConstraint {
            constraint,
            origin: ConstraintOrigin::AddColumn,
        }
    }
}

/// The `ALTER TABLE` subcommand an added constraint was written in. Each
/// variant is named after that subcommand.
///
/// Postgres schedules an `ALTER TABLE` by subcommand: within each pass it
/// creates the constraints of every `ADD COLUMN` before those of any
/// `ADD CONSTRAINT`, so the subcommand decides which of two colliding
/// generated names gets the suffix
/// (`verify/tests/naming/collision_order.sql`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConstraintOrigin {
    /// A column constraint, written inline in an `ADD COLUMN`'s column
    /// definition, as in `ADD COLUMN b int UNIQUE`. An inline PRIMARY KEY
    /// also sets the column's [`ColumnDef::is_inline_pk`].
    AddColumn,
    /// A table constraint, written as an `ADD CONSTRAINT` subcommand of its
    /// own, as in `ADD UNIQUE (b)` or `ADD CONSTRAINT b_key UNIQUE (b)`.
    AddConstraint,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CreateIndex<N = ResolvedName> {
    pub index_name: Option<String>,
    pub table_name: N,
    pub columns: Vec<IndexColumn>,
    /// The options of each key in `columns`, by position. Empty when every
    /// key has the defaults.
    pub key_options: Vec<IndexKeyOptions>,
    /// Non-key columns from `INCLUDE (...)`, in written order.
    pub include_columns: Vec<String>,
    pub unique: bool,
    pub concurrent: bool,
    pub if_not_exists: bool,
    /// Deparsed WHERE clause for partial indexes, e.g. `"active = true"`.
    pub where_clause: Option<String>,
    /// `CREATE INDEX ON ONLY parent_table` — index only on the parent,
    /// not propagated to partitions.
    pub only: bool,
    /// Index access method: `"btree"` (default), `"gin"`, `"gist"`, `"hash"`, `"brin"`.
    pub access_method: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DropIndex<N = ResolvedName> {
    pub index_name: N,
    pub concurrent: bool,
    pub if_exists: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DropTable<N = ResolvedName> {
    pub name: N,
    pub if_exists: bool,
    pub cascade: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DropSchema {
    pub schema_name: String,
    pub if_exists: bool,
    pub cascade: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TruncateTable<N = ResolvedName> {
    pub name: N,
    pub cascade: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InsertInto<N = ResolvedName> {
    pub table_name: N,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UpdateTable<N = ResolvedName> {
    pub table_name: N,
    /// False for an `UPDATE` that changes every row of the table. The
    /// condition itself is not read, so `WHERE true` counts as a clause.
    pub has_where_clause: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeleteFrom<N = ResolvedName> {
    pub table_name: N,
    /// False for a `DELETE` that removes every row of the table. The
    /// condition itself is not read, so `WHERE true` counts as a clause.
    pub has_where_clause: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cluster<N = ResolvedName> {
    pub table: N,
    pub index: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VacuumFull<N = ResolvedName> {
    /// Target table, or `None` for `VACUUM FULL;` (all tables in the database).
    pub table: Option<N>,
}

/// The kind of object targeted by `REINDEX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReindexObjectKind {
    Table,
    Index,
    Schema,
    Database,
    System,
}

impl fmt::Display for ReindexObjectKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Table => write!(f, "TABLE"),
            Self::Index => write!(f, "INDEX"),
            Self::Schema => write!(f, "SCHEMA"),
            Self::Database => write!(f, "DATABASE"),
            Self::System => write!(f, "SYSTEM"),
        }
    }
}

/// Target of a `REINDEX` statement.
#[derive(Debug, Clone, PartialEq)]
pub enum ReindexTarget<N = ResolvedName> {
    /// TABLE or INDEX — uses a schema-qualifiable relation reference.
    Relation(N),
    /// SCHEMA or DATABASE — a plain name (not schema-qualified).
    Named(String),
}

/// `REINDEX [TABLE|INDEX|SCHEMA|DATABASE] [CONCURRENTLY] name`.
#[derive(Debug, Clone, PartialEq)]
pub struct Reindex<N = ResolvedName> {
    pub kind: ReindexObjectKind,
    pub target: ReindexTarget<N>,
    pub concurrent: bool,
}

// --- Supporting types ---

/// A relation name as written in the SQL. `schema` is `None` for unqualified
/// references.
///
/// This is the parser's name type. Normalization turns it into a
/// [`ResolvedName`] with [`resolve`](Self::resolve).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct QualifiedName {
    pub schema: Option<String>,
    pub name: String,
}

impl QualifiedName {
    /// A name written without a schema.
    pub fn unqualified(name: impl Into<String>) -> Self {
        Self {
            schema: None,
            name: name.into(),
        }
    }

    /// A name written as `schema.name`.
    pub fn qualified(schema: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            schema: Some(schema.into()),
            name: name.into(),
        }
    }

    /// Resolve this name against `default_schema`, which fills in the schema
    /// of an unqualified name. The result remembers whether the schema was
    /// filled in, so messages can omit it.
    pub fn resolve(self, default_schema: &str) -> ResolvedName {
        match self.schema {
            Some(schema) => ResolvedName::new(RelationName::new(schema, self.name), false),
            None => ResolvedName::new(RelationName::new(default_schema, self.name), true),
        }
    }

    /// Resolve this unqualified name to the temporary relation of that name,
    /// in [`TEMPORARY_SCHEMA`]. Messages omit the schema, as the SQL did.
    pub(crate) fn resolve_as_temporary(self) -> ResolvedName {
        ResolvedName::new(RelationName::new(TEMPORARY_SCHEMA, self.name), true)
    }
}

impl fmt::Display for QualifiedName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.schema {
            Some(s) => write!(f, "{}.{}", s, self.name),
            None => write!(f, "{}", self.name),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ColumnDef {
    pub name: String,
    pub type_name: TypeName,
    /// False when the column is NOT NULL: declared so, or implicitly, as an
    /// inline `PRIMARY KEY`, a `serial` type or an identity column.
    pub nullable: bool,
    pub default_expr: Option<DefaultExpr>,
    /// True if this column has an inline PRIMARY KEY constraint. The parser
    /// also promotes that key to a `TableConstraint::PrimaryKey` (in
    /// `CreateTable::constraints`, or as an `AddConstraint` action with
    /// origin [`ConstraintOrigin::AddColumn`] after `AddColumn`), and replay
    /// and the rules read only that.
    pub is_inline_pk: bool,
    /// True if this column was declared as `smallserial`, `serial` or `bigserial`,
    /// or as `serial2`, `serial4` or `serial8`.
    pub is_serial: bool,
    /// How PostgreSQL computes the column's value, when the column is
    /// declared `GENERATED`. Such a column needs no `DEFAULT` to be filled
    /// in for the rows a table already has.
    pub generated: Option<GeneratedColumn>,
}

/// The `GENERATED` clause of a column definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeneratedColumn {
    /// `GENERATED { ALWAYS | BY DEFAULT } AS IDENTITY`.
    Identity,
    /// `GENERATED ALWAYS AS (expression) STORED`: the value is written to
    /// every row.
    StoredExpression,
    /// `GENERATED ALWAYS AS (expression) VIRTUAL`, or with neither keyword,
    /// which the PostgreSQL 18 grammar reads as `VIRTUAL`: the value is
    /// computed when the column is read.
    VirtualExpression,
}

#[derive(Debug, Clone)]
pub struct TypeName {
    /// The base type name, lowercased: "integer", "varchar", "numeric", etc.
    pub name: String,
    /// Type modifiers. For varchar(100): `modifiers = [100]`.
    /// For numeric(10,2): `modifiers = [10, 2]`.
    pub modifiers: Vec<i64>,
    /// True for an array type: `text[]`, `varchar(20)[]`, `int ARRAY`.
    /// `name` and `modifiers` are then the element type's. PostgreSQL does
    /// not keep the number of dimensions or their sizes
    /// (`verify/tests/rewrites/pgm007_array_type_rewrite.sql`), so neither
    /// does this.
    pub is_array: bool,
    /// What `name` and `modifiers` leave out of the type the SQL wrote.
    pub written: WrittenType,
}

/// Two spellings that `name`, `modifiers` and `is_array` cannot tell apart
/// are equal, because the type rules, the `USING` check of a scalar column
/// and the catalog comparisons in tests compare types this way.
/// [`WrittenType`] is for the caller that must not take `s2.label` for
/// `public.label`.
impl PartialEq for TypeName {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.modifiers == other.modifiers
            && self.is_array == other.is_array
    }
}

impl TypeName {
    pub fn simple(name: impl Into<String>) -> Self {
        Self::with_modifiers(name, vec![])
    }

    pub fn with_modifiers(name: impl Into<String>, modifiers: Vec<i64>) -> Self {
        let name = name.into().to_lowercase();
        Self {
            written: WrittenType::new(
                vec![name.clone()],
                modifiers
                    .iter()
                    .map(|modifier| WrittenModifier::Constant(modifier.to_string()))
                    .collect(),
            ),
            name,
            modifiers,
            is_array: false,
        }
    }

    /// The array type with this type as its element type.
    pub fn array(mut self) -> Self {
        self.is_array = true;
        self
    }

    /// This type, written in the SQL as `written`.
    pub fn written_as(mut self, written: WrittenType) -> Self {
        self.written = written;
        self
    }
}

/// A type's name and modifiers as the SQL wrote them, to tell whether two
/// written types can be different types. [`TypeName::name`] has lost the
/// schema and the case of a quoted name, and [`TypeName::modifiers`] every
/// modifier that is not an integer, so `s2.label` and `public.label`,
/// `"Text"` and `text`, `geometry(Point,4326)` and `geometry(Polygon,4326)`
/// are the same there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenType {
    qualified_name: Vec<String>,
    modifiers: Vec<WrittenModifier>,
}

/// One modifier of a written type, such as `Point` or `4326` in
/// `geometry(Point,4326)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WrittenModifier {
    /// A constant, as text that differs between kinds of constant: `4326`,
    /// `'Point'`.
    Constant(String),
    /// A name, with the case PostgreSQL reads it in: `point` for `Point`.
    Name(Vec<String>),
    /// Anything else. It is never taken to equal another modifier.
    Expression,
}

impl WrittenType {
    /// `qualified_name` is every part of the name, with the case PostgreSQL
    /// reads it in: `["s2", "label"]` for `s2.label`, `["Text"]` for
    /// `"Text"`, and `["pg_catalog", "int4"]` for `int`, which the grammar
    /// qualifies itself.
    pub fn new(qualified_name: Vec<String>, modifiers: Vec<WrittenModifier>) -> Self {
        Self {
            qualified_name,
            modifiers,
        }
    }

    /// True when the two names are one type under the default search path:
    /// the same name written the same way, or a name written with and
    /// without `pg_catalog`, which PostgreSQL searches first unless the
    /// search path lists it later. A name with a schema and the same name
    /// without one are not, because the search path decides which type the
    /// second one is.
    pub fn names_the_same_type_as(&self, other: &Self) -> bool {
        self.name_outside_pg_catalog() == other.name_outside_pg_catalog()
    }

    /// True when the type is written without modifiers.
    pub fn has_no_modifiers(&self) -> bool {
        self.modifiers.is_empty()
    }

    /// True when both types are written with the same modifiers, none of
    /// them an expression.
    pub fn has_the_same_modifiers_as(&self, other: &Self) -> bool {
        self.modifiers == other.modifiers && !self.modifiers.contains(&WrittenModifier::Expression)
    }

    fn name_outside_pg_catalog(&self) -> &[String] {
        match self.qualified_name.as_slice() {
            [schema, name] if schema == "pg_catalog" => std::slice::from_ref(name),
            name => name,
        }
    }
}

impl fmt::Display for TypeName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.name)?;
        if !self.modifiers.is_empty() {
            let mods: Vec<String> = self.modifiers.iter().map(|m| m.to_string()).collect();
            write!(f, "({})", mods.join(","))?;
        }
        if self.is_array {
            write!(f, "[]")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DefaultExpr {
    /// A constant literal: 0, 'active', TRUE, etc.
    Literal(String),
    /// The whole default is one function call: now(), gen_random_uuid(),
    /// md5(random()::text), etc. `calls_in_args` has the bare name of every
    /// function called inside the arguments, outermost first.
    FunctionCall {
        name: String,
        args: Vec<String>,
        calls_in_args: Vec<String>,
    },
    /// Any other expression, kept as its SQL text. `calls` has the bare name
    /// of every function the parser found called in it, outermost first.
    Other { sql: String, calls: Vec<String> },
}

impl DefaultExpr {
    /// True for a call of `nextval`, the default that feeds a column from a
    /// sequence. A serial column has it too: the parser writes it out.
    pub fn is_nextval(&self) -> bool {
        matches!(self, DefaultExpr::FunctionCall { name, .. } if name.eq_ignore_ascii_case("nextval"))
    }

    /// The bare name of every function the expression calls, at any depth,
    /// outermost first. PostgreSQL treats a default as volatile when any of
    /// them is.
    pub fn called_functions(&self) -> Vec<&str> {
        match self {
            DefaultExpr::Literal(_) => Vec::new(),
            DefaultExpr::FunctionCall {
                name,
                calls_in_args,
                ..
            } => std::iter::once(name)
                .chain(calls_in_args)
                .map(String::as_str)
                .collect(),
            DefaultExpr::Other { calls, .. } => calls.iter().map(String::as_str).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TableConstraint<N = ResolvedName> {
    PrimaryKey {
        name: Option<String>,
        columns: Vec<String>,
        /// Non-key columns from `INCLUDE (...)`, in written order.
        include_columns: Vec<String>,
        /// Index name from `USING INDEX` clause, e.g. `ADD PRIMARY KEY USING INDEX idx`.
        /// When present, `columns` will be empty (PostgreSQL derives them from the index).
        using_index: Option<String>,
    },
    ForeignKey {
        name: Option<String>,
        columns: Vec<String>,
        ref_table: N,
        ref_columns: Vec<String>,
        not_valid: bool,
    },
    Unique {
        name: Option<String>,
        columns: Vec<String>,
        /// Non-key columns from `INCLUDE (...)`, in written order.
        include_columns: Vec<String>,
        /// Index name from `USING INDEX` clause, e.g. `ADD UNIQUE USING INDEX idx`.
        /// When present, `columns` will be empty (PostgreSQL derives them from the index).
        using_index: Option<String>,
    },
    Check {
        name: Option<String>,
        expression: String,
        /// Distinct columns the expression references, in order of first
        /// appearance. Postgres names an unnamed CHECK `{table}_{col}_check`
        /// when there is exactly one, and `{table}_check` otherwise.
        referenced_columns: Vec<String>,
        not_valid: bool,
    },
    /// EXCLUDE constraint. `elements` captures each `WITH`-clause entry's column
    /// or expression (e.g. `room, period` in `room WITH =, period WITH &&`);
    /// the operators themselves are not tracked.
    Exclude {
        name: Option<String>,
        elements: Vec<IndexColumn>,
        /// Non-key columns from `INCLUDE (...)`, in written order.
        include_columns: Vec<String>,
    },
}

impl<N> TableConstraint<N> {
    /// The table a foreign key references. No other constraint names one.
    pub fn referenced_table(&self) -> Option<&N> {
        match self {
            TableConstraint::ForeignKey { ref_table, .. } => Some(ref_table),
            TableConstraint::PrimaryKey { .. }
            | TableConstraint::Unique { .. }
            | TableConstraint::Check { .. }
            | TableConstraint::Exclude { .. } => None,
        }
    }
}

/// What an index key is written with besides its column or expression. The
/// default is a key written with none of it: ascending, NULLs last, the
/// type's default operator class and the column's collation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IndexKeyOptions {
    /// `DESC`.
    pub descending: bool,
    /// Where NULLs sort, as written or as the direction implies: first for
    /// `DESC`, last for `ASC`.
    pub nulls_first: bool,
    /// The operator class as written, such as `text_pattern_ops`.
    pub operator_class: Option<String>,
    /// The `COLLATE` collation as written.
    pub collation: Option<String>,
}

impl IndexKeyOptions {
    /// The options of a key written with none.
    pub const DEFAULT: Self = Self {
        descending: false,
        nulls_first: false,
        operator_class: None,
        collation: None,
    };

    /// The options of the key at `position` in `key_options`, a list that
    /// is empty or shorter than the keys when the rest have the defaults.
    pub fn at(key_options: &[Self], position: usize) -> &Self {
        key_options.get(position).unwrap_or(&Self::DEFAULT)
    }
}

/// An element in an index's column list.
///
/// Most indexes reference plain column names, but expression indexes
/// (e.g. `CREATE INDEX idx ON t (LOWER(email))`) store the deparsed SQL text.
#[derive(Debug, Clone, PartialEq)]
pub enum IndexColumn {
    /// Simple column reference by name. An element written as a parenthesized
    /// column, such as `((a))` or `((a COLLATE "C"))`, is one too: PostgreSQL
    /// indexes it as the plain column.
    Column(String),
    /// Expression index element, stored as deparsed SQL text with
    /// extracted column references for DROP/RENAME tracking.
    Expression {
        text: String,
        /// Distinct columns the expression references, in order of first
        /// appearance.
        referenced_columns: Vec<String>,
        /// What this element contributes to a name Postgres generates for
        /// the index or EXCLUDE constraint, derived from the parse tree the
        /// way `FigureIndexColname` does: a function name, a column or field
        /// name, an internal type name, `case`, or
        /// [`IndexColumn::UNNAMED_EXPRESSION_NAME_PART`].
        generated_name_part: String,
    },
}

impl IndexColumn {
    /// The name part Postgres gives an expression element it has no better
    /// name for, such as an operator expression.
    pub const UNNAMED_EXPRESSION_NAME_PART: &'static str = "expr";

    /// What this element contributes to a name Postgres generates for the
    /// index or EXCLUDE constraint: the column name for a plain column, or the
    /// expression's derived name part.
    ///
    /// This is the name before de-duplication; Postgres appends a number to a
    /// part that repeats an earlier element's (`a, a` becomes `a_a1`).
    pub fn generated_name_part(&self) -> &str {
        match self {
            Self::Column(name) => name,
            Self::Expression {
                generated_name_part,
                ..
            } => generated_name_part,
        }
    }

    /// Returns the column name if this is a plain column, or `None` for expressions.
    pub fn column_name(&self) -> Option<&str> {
        match self {
            Self::Column(n) => Some(n),
            Self::Expression { .. } => None,
        }
    }

    /// Returns true if this entry references the given column — either as a
    /// plain column or inside an expression's `referenced_columns`.
    pub fn references_column(&self, col: &str) -> bool {
        match self {
            Self::Column(name) => name == col,
            Self::Expression {
                referenced_columns, ..
            } => referenced_columns.iter().any(|c| c == col),
        }
    }
}

/// A parsed statement with its source location.
#[derive(Debug, Clone)]
pub struct Located<T> {
    pub node: T,
    pub span: SourceSpan,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourceSpan {
    pub start_line: usize,   // 1-based
    pub end_line: usize,     // 1-based, inclusive
    pub start_offset: usize, // byte offset from start of file
    pub end_offset: usize,
}

impl SourceSpan {
    /// Create a span with only line numbers (offsets set to 0).
    ///
    /// Useful in tests where byte offsets are irrelevant.
    pub fn at(start_line: usize, end_line: usize) -> Self {
        Self {
            start_line,
            end_line,
            start_offset: 0,
            end_offset: 0,
        }
    }
}

#[cfg(test)]
impl ColumnDef {
    /// Minimal column: nullable, no default, not a PK, not serial.
    pub fn test(name: impl Into<String>, type_name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            type_name: TypeName::simple(type_name),
            nullable: true,
            default_expr: None,
            is_inline_pk: false,
            is_serial: false,
            generated: None,
        }
    }

    pub fn with_nullable(mut self, nullable: bool) -> Self {
        self.nullable = nullable;
        self
    }

    pub fn with_default(mut self, default_expr: DefaultExpr) -> Self {
        self.default_expr = Some(default_expr);
        self
    }

    pub fn with_inline_pk(mut self) -> Self {
        self.is_inline_pk = true;
        self.nullable = false;
        self
    }

    pub fn with_serial(mut self) -> Self {
        self.is_serial = true;
        self.default_expr = Some(DefaultExpr::FunctionCall {
            name: "nextval".to_string(),
            args: vec![],
            calls_in_args: vec![],
        });
        self
    }

    pub fn with_type(mut self, type_name: TypeName) -> Self {
        self.type_name = type_name;
        self
    }
}

#[cfg(test)]
impl CreateTable<QualifiedName> {
    /// Minimal CREATE TABLE: no columns, no constraints, permanent, no IF NOT EXISTS, no partitions.
    pub fn test(name: QualifiedName) -> Self {
        Self {
            name,
            columns: vec![],
            constraints: vec![],
            persistence: TablePersistence::Permanent,
            if_not_exists: false,
            partition_by: None,
            partition_of: None,
            is_hypertable: false,
        }
    }

    pub fn with_columns(mut self, columns: Vec<ColumnDef>) -> Self {
        self.columns = columns;
        self
    }

    pub fn with_constraints(mut self, constraints: Vec<TableConstraint<QualifiedName>>) -> Self {
        self.constraints = constraints;
        self
    }

    pub fn with_persistence(mut self, persistence: TablePersistence) -> Self {
        self.persistence = persistence;
        self
    }

    pub fn with_if_not_exists(mut self, if_not_exists: bool) -> Self {
        self.if_not_exists = if_not_exists;
        self
    }

    pub fn with_partition_by(mut self, strategy: PartitionStrategy, columns: Vec<String>) -> Self {
        self.partition_by = Some(PartitionBy { strategy, columns });
        self
    }

    pub fn with_partition_of(mut self, parent: QualifiedName) -> Self {
        self.partition_of = Some(parent);
        self
    }
}

#[cfg(test)]
impl CreateIndex<QualifiedName> {
    /// Minimal CREATE INDEX: no columns, no INCLUDE, not unique, not concurrent, no IF NOT EXISTS, no WHERE, not ONLY, btree.
    pub fn test(index_name: impl Into<Option<String>>, table_name: QualifiedName) -> Self {
        Self {
            index_name: index_name.into(),
            table_name,
            columns: vec![],
            key_options: vec![],
            include_columns: vec![],
            unique: false,
            concurrent: false,
            if_not_exists: false,
            where_clause: None,
            only: false,
            access_method: crate::catalog::types::IndexState::DEFAULT_ACCESS_METHOD.to_string(),
        }
    }

    pub fn with_where_clause(mut self, clause: impl Into<String>) -> Self {
        self.where_clause = Some(clause.into());
        self
    }

    pub fn with_columns(mut self, columns: Vec<IndexColumn>) -> Self {
        self.columns = columns;
        self
    }

    pub fn with_unique(mut self, unique: bool) -> Self {
        self.unique = unique;
        self
    }

    pub fn with_concurrent(mut self, concurrent: bool) -> Self {
        self.concurrent = concurrent;
        self
    }

    pub fn with_if_not_exists(mut self, if_not_exists: bool) -> Self {
        self.if_not_exists = if_not_exists;
        self
    }

    pub fn with_only(mut self, only: bool) -> Self {
        self.only = only;
        self
    }

    pub fn with_access_method(mut self, method: impl Into<String>) -> Self {
        self.access_method = method.into();
        self
    }
}

#[cfg(test)]
impl DropTable<QualifiedName> {
    /// Minimal DROP TABLE: if_exists defaults to true (safe default), cascade false.
    pub fn test(name: QualifiedName) -> Self {
        Self {
            name,
            if_exists: true,
            cascade: false,
        }
    }

    pub fn with_if_exists(mut self, if_exists: bool) -> Self {
        self.if_exists = if_exists;
        self
    }

    pub fn with_cascade(mut self, cascade: bool) -> Self {
        self.cascade = cascade;
        self
    }
}

#[cfg(test)]
impl DropIndex<QualifiedName> {
    /// Minimal DROP INDEX: not concurrent, if_exists defaults to true.
    pub fn test(index_name: QualifiedName) -> Self {
        Self {
            index_name,
            concurrent: false,
            if_exists: true,
        }
    }

    pub fn with_concurrent(mut self, concurrent: bool) -> Self {
        self.concurrent = concurrent;
        self
    }

    pub fn with_if_exists(mut self, if_exists: bool) -> Self {
        self.if_exists = if_exists;
        self
    }
}

#[cfg(test)]
impl DropSchema {
    /// Minimal DROP SCHEMA: if_exists defaults to false, cascade false.
    pub fn test(schema_name: impl Into<String>) -> Self {
        Self {
            schema_name: schema_name.into(),
            if_exists: false,
            cascade: false,
        }
    }

    pub fn with_if_exists(mut self, if_exists: bool) -> Self {
        self.if_exists = if_exists;
        self
    }

    pub fn with_cascade(mut self, cascade: bool) -> Self {
        self.cascade = cascade;
        self
    }
}

#[cfg(test)]
impl TruncateTable<QualifiedName> {
    /// Minimal TRUNCATE TABLE: cascade false.
    pub fn test(name: QualifiedName) -> Self {
        Self {
            name,
            cascade: false,
        }
    }

    pub fn with_cascade(mut self, cascade: bool) -> Self {
        self.cascade = cascade;
        self
    }
}

#[cfg(test)]
impl InsertInto<QualifiedName> {
    /// Minimal INSERT INTO.
    pub fn test(table_name: QualifiedName) -> Self {
        Self { table_name }
    }
}

#[cfg(test)]
impl UpdateTable<QualifiedName> {
    /// Minimal UPDATE, with a WHERE clause.
    pub fn test(table_name: QualifiedName) -> Self {
        Self {
            table_name,
            has_where_clause: true,
        }
    }

    /// Drop the WHERE clause.
    pub fn without_where_clause(mut self) -> Self {
        self.has_where_clause = false;
        self
    }
}

#[cfg(test)]
impl DeleteFrom<QualifiedName> {
    /// Minimal DELETE FROM, with a WHERE clause.
    pub fn test(table_name: QualifiedName) -> Self {
        Self {
            table_name,
            has_where_clause: true,
        }
    }

    /// Drop the WHERE clause.
    pub fn without_where_clause(mut self) -> Self {
        self.has_where_clause = false;
        self
    }
}

#[cfg(test)]
impl Cluster<QualifiedName> {
    /// Minimal CLUSTER: no index.
    pub fn test(table: QualifiedName) -> Self {
        Self { table, index: None }
    }

    pub fn with_index(mut self, index: impl Into<String>) -> Self {
        self.index = Some(index.into());
        self
    }
}

#[cfg(test)]
impl VacuumFull<QualifiedName> {
    /// VACUUM FULL targeting a specific table.
    pub fn test(table: QualifiedName) -> Self {
        Self { table: Some(table) }
    }

    /// VACUUM FULL targeting all tables (no table specified).
    pub fn test_all() -> Self {
        Self { table: None }
    }
}

#[cfg(test)]
impl Reindex<QualifiedName> {
    /// Build a REINDEX TABLE (non-concurrent) for testing.
    pub fn test_table(table: QualifiedName) -> Self {
        Self {
            kind: ReindexObjectKind::Table,
            target: ReindexTarget::Relation(table),
            concurrent: false,
        }
    }

    /// Build a REINDEX INDEX (non-concurrent) for testing.
    pub fn test_index(index: QualifiedName) -> Self {
        Self {
            kind: ReindexObjectKind::Index,
            target: ReindexTarget::Relation(index),
            concurrent: false,
        }
    }

    /// Build a REINDEX SCHEMA (non-concurrent) for testing.
    pub fn test_schema(name: &str) -> Self {
        Self {
            kind: ReindexObjectKind::Schema,
            target: ReindexTarget::Named(name.to_string()),
            concurrent: false,
        }
    }

    /// Build a REINDEX DATABASE (non-concurrent) for testing.
    pub fn test_database(name: &str) -> Self {
        Self {
            kind: ReindexObjectKind::Database,
            target: ReindexTarget::Named(name.to_string()),
            concurrent: false,
        }
    }

    /// Set concurrent flag for testing.
    pub fn with_concurrent(mut self) -> Self {
        self.concurrent = true;
        self
    }
}

// Convenience conversions for test construction: builder.into() -> IrNode variant,
// in parser form or resolved form.
#[cfg(test)]
impl<N> From<CreateTable<N>> for IrNode<N> {
    fn from(value: CreateTable<N>) -> Self {
        IrNode::CreateTable(value)
    }
}

#[cfg(test)]
impl<N> From<AlterTable<N>> for IrNode<N> {
    fn from(value: AlterTable<N>) -> Self {
        IrNode::AlterTable(value)
    }
}

#[cfg(test)]
impl<N> From<CreateIndex<N>> for IrNode<N> {
    fn from(value: CreateIndex<N>) -> Self {
        IrNode::CreateIndex(value)
    }
}

#[cfg(test)]
impl<N> From<DropTable<N>> for IrNode<N> {
    fn from(value: DropTable<N>) -> Self {
        IrNode::DropTable(value)
    }
}

#[cfg(test)]
impl<N> From<DropIndex<N>> for IrNode<N> {
    fn from(value: DropIndex<N>) -> Self {
        IrNode::DropIndex(value)
    }
}

#[cfg(test)]
impl<N> From<DropSchema> for IrNode<N> {
    fn from(value: DropSchema) -> Self {
        IrNode::DropSchema(value)
    }
}

#[cfg(test)]
impl<N> From<TruncateTable<N>> for IrNode<N> {
    fn from(value: TruncateTable<N>) -> Self {
        IrNode::TruncateTable(value)
    }
}

#[cfg(test)]
impl<N> From<InsertInto<N>> for IrNode<N> {
    fn from(value: InsertInto<N>) -> Self {
        IrNode::InsertInto(value)
    }
}

#[cfg(test)]
impl<N> From<UpdateTable<N>> for IrNode<N> {
    fn from(value: UpdateTable<N>) -> Self {
        IrNode::UpdateTable(value)
    }
}

#[cfg(test)]
impl<N> From<DeleteFrom<N>> for IrNode<N> {
    fn from(value: DeleteFrom<N>) -> Self {
        IrNode::DeleteFrom(value)
    }
}

#[cfg(test)]
impl<N> From<Cluster<N>> for IrNode<N> {
    fn from(value: Cluster<N>) -> Self {
        IrNode::Cluster(value)
    }
}

#[cfg(test)]
impl<N> From<VacuumFull<N>> for IrNode<N> {
    fn from(value: VacuumFull<N>) -> Self {
        IrNode::VacuumFull(value)
    }
}

#[cfg(test)]
impl<N> From<Reindex<N>> for IrNode<N> {
    fn from(value: Reindex<N>) -> Self {
        IrNode::Reindex(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_name_in_different_schemas_resolves_to_distinct_relations() {
        let public_orders = QualifiedName::qualified("public", "orders");
        let audit_orders = QualifiedName::qualified("audit", "orders");
        assert_ne!(public_orders, audit_orders);
        assert_ne!(
            public_orders.resolve("public").relation(),
            audit_orders.resolve("public").relation()
        );
    }

    #[test]
    fn unqualified_and_default_qualified_names_resolve_to_equal_names() {
        use std::collections::HashSet;
        let unqualified = QualifiedName::unqualified("orders").resolve("public");
        let default_qualified = QualifiedName::qualified("public", "orders").resolve("public");
        assert_ne!(unqualified.display_name(), default_qualified.display_name());
        assert_eq!(unqualified, default_qualified);
        let set = HashSet::from([unqualified]);
        assert!(set.contains(&default_qualified));
    }

    #[test]
    fn test_display_unqualified() {
        let name = QualifiedName::unqualified("orders");
        assert_eq!(format!("{}", name), "orders");
    }

    #[test]
    fn test_display_qualified() {
        let name = QualifiedName::qualified("myschema", "orders");
        assert_eq!(format!("{}", name), "myschema.orders");
    }

    #[test]
    fn test_hash_consistency() {
        use std::collections::HashSet;
        let a = QualifiedName::qualified("public", "orders");
        let b = QualifiedName::qualified("public", "orders");
        let mut set = HashSet::new();
        set.insert(a);
        assert!(set.contains(&b));
    }
}
