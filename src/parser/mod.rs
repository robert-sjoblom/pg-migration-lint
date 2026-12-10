//! SQL parsing and IR generation

pub mod ir;
pub(crate) mod pg_query;

pub use ir::{
    AlterTable, AlterTableAction, Cluster, ColumnDef, ConstraintOrigin, CreateIndex, CreateTable,
    DefaultExpr, DeleteFrom, DropIndex, DropSchema, DropTable, IndexColumn, IndexKeyOptions,
    InsertInto, InsertSource, IrNode, LikeClause, Located, PartitionBy, PartitionStrategy,
    QualifiedName, SourceSpan, TableConstraint, TablePersistence, TransactionControl,
    TriggerDisableScope, TruncateTable, TypeName, UpdateTable,
};
