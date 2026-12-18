//! SQL parsing and IR generation

mod hypertable;
pub mod ir;
pub(crate) mod pg_query;

pub use ir::{
    AlterTable, AlterTableAction, Cluster, ColumnDef, ConstraintOrigin, CreateIndex, CreateTable,
    DefaultExpr, DeleteFrom, DropIndex, DropSchema, DropTable, IndexColumn, IndexKeyOptions,
    InsertInto, IrNode, Located, PartitionBy, PartitionStrategy, QualifiedName, SourceSpan,
    TableConstraint, TablePersistence, TransactionControl, TriggerDisableScope, TruncateTable,
    TypeName, UpdateTable,
};
