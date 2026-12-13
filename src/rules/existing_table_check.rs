//! Shared helper for PGM201 and PGM203, the rules that report `DROP TABLE` and
//! `TRUNCATE` on a pre-existing table: [`tables_with_foreign_key_to`] finds the
//! dependencies their `CASCADE` message names.

use crate::catalog::Catalog;
use crate::catalog::types::ConstraintState;
use crate::names::RelationName;

/// The display names of the tables in `catalog`, other than `table` itself, that have
/// a foreign key referencing `table`, sorted: the dependencies a `CASCADE` on `table`
/// reaches that the catalog knows of.
pub fn tables_with_foreign_key_to(catalog: &Catalog, table: &RelationName) -> Vec<String> {
    let mut referencing: Vec<String> = catalog
        .tables()
        .filter(|other| other.name != *table)
        .filter(|other| {
            other.constraints.iter().any(|constraint| {
                matches!(constraint, ConstraintState::ForeignKey { ref_table, .. } if ref_table == table)
            })
        })
        .map(|other| other.display_name.clone())
        .collect();
    referencing.sort();
    referencing
}
