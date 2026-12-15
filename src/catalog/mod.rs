//! Table catalog and replay engine

pub(crate) mod generated_names;
pub(crate) mod name_index;
pub(crate) mod replay;
pub mod types;

pub mod builder;

pub use replay::TablesBeforeUnit;
pub use types::{
    Catalog, ColumnState, ConstraintState, Constraints, IndexState, PartitionByInfo, RenameClash,
    TableState,
};
