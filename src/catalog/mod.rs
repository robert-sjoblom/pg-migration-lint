//! Table catalog and replay engine

pub(crate) mod generated_names;
pub(crate) mod replay;
mod snapshot_map;
pub mod types;

pub mod builder;

pub use types::{
    Catalog, ColumnState, ConstraintState, IndexState, PartitionByInfo, RenameClash, TableState,
};
