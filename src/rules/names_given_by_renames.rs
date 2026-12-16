use std::collections::HashMap;

use crate::names::RelationName;
use crate::parser::ir::{IrNode, Located};
use crate::rules::LintContext;

pub(super) struct NamesGivenByRenames {
    by_name_before_unit: HashMap<RelationName, Vec<NameFrom>>,
}

struct NameFrom {
    first_statement: usize,
    // `None` for a rename back to the name the table had before the unit:
    // `catalog_before` has that name as the SQL of the history wrote it.
    // Also `None` once the table is dropped, because the name a rename gave
    // it can by then be another table's.
    bare_name: Option<String>,
}

impl NamesGivenByRenames {
    // Read once per unit, so that a unit of many renames and many findings
    // does not scan its statements for each finding.
    pub(super) fn of_unit(statements: &[Located<IrNode>], ctx: &LintContext<'_>) -> Self {
        let mut by_name_before_unit: HashMap<RelationName, Vec<NameFrom>> = HashMap::new();
        if ctx.tables_before_unit.is_empty() {
            return Self {
                by_name_before_unit,
            };
        }
        for (index, stmt) in statements.iter().enumerate() {
            let first_statement = index + 1;
            let (name_before_unit, bare_name) = match &stmt.node {
                IrNode::RenameTable { name, new_name, .. } => {
                    let renamed_to = name.relation().in_same_schema(new_name);
                    let Some(name_before_unit) = ctx.name_before_unit(first_statement, &renamed_to)
                    else {
                        continue;
                    };
                    // Replay gives a renamed table its bare new name as
                    // display name, so a message after the rename says the
                    // same.
                    let bare_name = (renamed_to != *name_before_unit).then(|| new_name.clone());
                    (name_before_unit.clone(), bare_name)
                }
                IrNode::DropTable(drop_table) => {
                    let Some(name_before_unit) =
                        ctx.name_before_unit(index, drop_table.name.relation())
                    else {
                        continue;
                    };
                    (name_before_unit.clone(), None)
                }
                _ => continue,
            };
            by_name_before_unit
                .entry(name_before_unit)
                .or_default()
                .push(NameFrom {
                    first_statement,
                    bare_name,
                });
        }
        Self {
            by_name_before_unit,
        }
    }

    pub(super) fn display_name_just_before(
        &self,
        statement_index: usize,
        name_before_unit: &RelationName,
        ctx: &LintContext<'_>,
    ) -> String {
        let given_by_a_rename = self
            .by_name_before_unit
            .get(name_before_unit)
            .and_then(|names| {
                names
                    .iter()
                    .rev()
                    .find(|name| name.first_statement <= statement_index)
            })
            .and_then(|name| name.bare_name.clone());
        // A table `catalog_before` does not hold gets its bare name, so a
        // default schema never shows up in a message.
        given_by_a_rename.unwrap_or_else(|| {
            ctx.catalog_before
                .get_table(name_before_unit)
                .map_or_else(|| name_before_unit.name.clone(), |t| t.display_name.clone())
        })
    }
}
