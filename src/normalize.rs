//! Schema normalization: resolves the parser's names into catalog names.
//!
//! After parsing, unqualified relation names (e.g., `orders`) lack a schema.
//! This module rebuilds every parsed IR node with each `QualifiedName`
//! resolved against a configurable default schema, so that `orders` and
//! `public.orders` resolve to the same catalog key.
//!
//! Every variant and every struct is rebuilt with all of its fields spelled
//! out, without wildcards, so a new variant or a new name-bearing field fails
//! to compile until it is handled here.

use std::collections::{HashMap, HashSet};

use crate::input::MigrationUnit;
use crate::names::ResolvedName;
use crate::parser::ir::*;

/// Resolve every relation name in the migration history against
/// `default_schema`.
///
/// Must be called **after** parsing and **before** catalog replay, which
/// only accepts resolved units.
pub fn resolve_units(
    units: Vec<MigrationUnit<QualifiedName>>,
    default_schema: &str,
) -> Vec<MigrationUnit> {
    units
        .into_iter()
        .map(|unit| resolve_unit(unit, default_schema))
        .collect()
}

fn resolve_unit(unit: MigrationUnit<QualifiedName>, default_schema: &str) -> MigrationUnit {
    let MigrationUnit {
        id,
        statements,
        source_file,
        source_line_offset,
        changelog_file,
        transaction_mode,
        transaction_opt_out,
    } = unit;
    let mut session = SessionNames::new(default_schema);
    MigrationUnit {
        id,
        statements: statements
            .into_iter()
            .map(|Located { node, span }| Located {
                node: session.resolve_node(node),
                span,
            })
            .collect(),
        source_file,
        source_line_offset,
        changelog_file,
        transaction_mode,
        transaction_opt_out,
    }
}

/// Resolve every relation name in a single parsed IR node, as the first
/// statement of a unit: no temporary table exists yet.
#[cfg(test)]
pub(crate) fn resolve_node(node: IrNode<QualifiedName>, default_schema: &str) -> IrNode {
    SessionNames::new(default_schema).resolve_node(node)
}

/// Name resolution for the statements of one migration unit, in order.
///
/// A temporary table lives in its session's temporary schema, which
/// PostgreSQL searches before every other schema. So an unqualified name
/// means the temporary table of that name from the statement that creates
/// it until the one that drops or renames it, and the default schema's
/// relation otherwise (PostgreSQL documentation, `CREATE TABLE`, the
/// `TEMPORARY` parameter). A unit is taken to be one session: each starts
/// without temporary tables.
///
/// An index of a temporary table lives in the temporary schema too. Its
/// unqualified name resolves there only when a `CREATE INDEX` or `ALTER
/// INDEX ... RENAME TO` of the unit wrote that name: the names PostgreSQL
/// generates for unnamed indexes and for constraints' indexes need the
/// catalog, which normalization does not have.
pub(crate) struct SessionNames<'a> {
    default_schema: &'a str,
    temporary_tables: HashSet<String>,
    /// Named index of a temporary table, to the table's name.
    temporary_indexes: HashMap<String, String>,
}

impl<'a> SessionNames<'a> {
    /// A session that has created no temporary table yet.
    pub(crate) fn new(default_schema: &'a str) -> Self {
        Self {
            default_schema,
            temporary_tables: HashSet::new(),
            temporary_indexes: HashMap::new(),
        }
    }

    /// The table, or for `REINDEX` and `CLUSTER` possibly the index, that
    /// `name` refers to at this point of the unit.
    fn relation(&self, name: QualifiedName) -> ResolvedName {
        if name.schema.is_none()
            && (self.temporary_tables.contains(&name.name)
                || self.temporary_indexes.contains_key(&name.name))
        {
            return name.resolve_as_temporary();
        }
        name.resolve(self.default_schema)
    }

    /// The table `name` refers to at this point of the unit.
    fn table(&self, name: QualifiedName) -> ResolvedName {
        if name.schema.is_none() && self.temporary_tables.contains(&name.name) {
            return name.resolve_as_temporary();
        }
        name.resolve(self.default_schema)
    }

    /// The index `name` refers to at this point of the unit.
    fn index(&self, name: QualifiedName) -> ResolvedName {
        if name.schema.is_none() && self.temporary_indexes.contains_key(&name.name) {
            return name.resolve_as_temporary();
        }
        name.resolve(self.default_schema)
    }

    /// The name of the table a `CREATE TABLE` creates. An unqualified
    /// temporary table goes to the temporary schema. Any other table goes
    /// where its name says, whatever temporary table has that name:
    /// PostgreSQL never creates a table in the temporary schema unasked.
    fn created_table(
        &mut self,
        name: QualifiedName,
        persistence: TablePersistence,
    ) -> ResolvedName {
        let resolved = match (&name.schema, persistence) {
            (None, TablePersistence::Temporary) => name.resolve_as_temporary(),
            _ => name.resolve(self.default_schema),
        };
        if resolved.relation().is_temporary() {
            self.temporary_tables.insert(resolved.name().to_string());
        }
        resolved
    }

    fn forget_temporary_table(&mut self, table: &ResolvedName) {
        if table.relation().is_temporary() && self.temporary_tables.remove(table.name()) {
            self.temporary_indexes
                .retain(|_, owner| owner != table.name());
        }
    }

    fn rename_temporary_table(&mut self, table: &ResolvedName, new_name: &str) {
        if table.relation().is_temporary() && self.temporary_tables.remove(table.name()) {
            self.temporary_tables.insert(new_name.to_string());
            for owner in self.temporary_indexes.values_mut() {
                if owner == table.name() {
                    *owner = new_name.to_string();
                }
            }
        }
    }

    fn rename_temporary_index(&mut self, index: &ResolvedName, new_name: &str) {
        if index.relation().is_temporary()
            && let Some(owner) = self.temporary_indexes.remove(index.name())
        {
            self.temporary_indexes.insert(new_name.to_string(), owner);
        }
    }

    /// Resolve every relation name in `node`, the unit's next statement.
    pub(crate) fn resolve_node(&mut self, node: IrNode<QualifiedName>) -> IrNode {
        match node {
            IrNode::CreateTable(CreateTable {
                name,
                columns,
                constraints,
                persistence,
                if_not_exists,
                partition_by,
                partition_of,
                is_hypertable,
            }) => IrNode::CreateTable(CreateTable {
                name: self.created_table(name, persistence),
                columns,
                constraints: constraints
                    .into_iter()
                    .map(|constraint| resolve_constraint(constraint, self))
                    .collect(),
                persistence,
                if_not_exists,
                partition_by,
                partition_of: partition_of.map(|parent| self.table(parent)),
                is_hypertable,
            }),
            IrNode::AlterTable(AlterTable {
                name,
                only,
                actions,
            }) => IrNode::AlterTable(AlterTable {
                name: self.table(name),
                only,
                actions: actions
                    .into_iter()
                    .map(|action| resolve_alter_table_action(action, self))
                    .collect(),
            }),
            IrNode::CreateIndex(CreateIndex {
                index_name,
                table_name,
                columns,
                key_options,
                include_columns,
                unique,
                concurrent,
                if_not_exists,
                where_clause,
                only,
                access_method,
            }) => {
                let table_name = self.table(table_name);
                if table_name.relation().is_temporary()
                    && let Some(index_name) = &index_name
                {
                    self.temporary_indexes
                        .entry(index_name.clone())
                        .or_insert_with(|| table_name.name().to_string());
                }
                IrNode::CreateIndex(CreateIndex {
                    index_name,
                    table_name,
                    columns,
                    key_options,
                    include_columns,
                    unique,
                    concurrent,
                    if_not_exists,
                    where_clause,
                    only,
                    access_method,
                })
            }
            IrNode::DropIndex(DropIndex {
                index_name,
                concurrent,
                if_exists,
            }) => {
                let index_name = self.index(index_name);
                if index_name.relation().is_temporary() {
                    self.temporary_indexes.remove(index_name.name());
                }
                IrNode::DropIndex(DropIndex {
                    index_name,
                    concurrent,
                    if_exists,
                })
            }
            IrNode::DropTable(DropTable {
                name,
                if_exists,
                cascade,
            }) => {
                let name = self.table(name);
                self.forget_temporary_table(&name);
                IrNode::DropTable(DropTable {
                    name,
                    if_exists,
                    cascade,
                })
            }
            IrNode::DropSchema(drop_schema) => IrNode::DropSchema(drop_schema),
            IrNode::TruncateTable(TruncateTable { name, cascade }) => {
                IrNode::TruncateTable(TruncateTable {
                    name: self.table(name),
                    cascade,
                })
            }
            IrNode::InsertInto(InsertInto { table_name }) => IrNode::InsertInto(InsertInto {
                table_name: self.table(table_name),
            }),
            IrNode::UpdateTable(UpdateTable {
                table_name,
                has_where_clause,
            }) => IrNode::UpdateTable(UpdateTable {
                table_name: self.table(table_name),
                has_where_clause,
            }),
            IrNode::DeleteFrom(DeleteFrom {
                table_name,
                has_where_clause,
            }) => IrNode::DeleteFrom(DeleteFrom {
                table_name: self.table(table_name),
                has_where_clause,
            }),
            IrNode::Cluster(Cluster { table, index }) => IrNode::Cluster(Cluster {
                table: self.table(table),
                index,
            }),
            IrNode::VacuumFull(VacuumFull { table }) => IrNode::VacuumFull(VacuumFull {
                table: table.map(|table| self.table(table)),
            }),
            IrNode::Reindex(Reindex {
                kind,
                target,
                concurrent,
            }) => IrNode::Reindex(Reindex {
                kind,
                target: match target {
                    ReindexTarget::Relation(name) => ReindexTarget::Relation(self.relation(name)),
                    ReindexTarget::Named(name) => ReindexTarget::Named(name),
                },
                concurrent,
            }),
            IrNode::AlterIndexAttachPartition {
                parent_index_name,
                child_index_name,
            } => IrNode::AlterIndexAttachPartition {
                parent_index_name: self.index(parent_index_name),
                child_index_name: self.index(child_index_name),
            },
            IrNode::RenameTable {
                name,
                new_name,
                if_exists,
            } => {
                let name = self.table(name);
                self.rename_temporary_table(&name, &new_name);
                IrNode::RenameTable {
                    name,
                    new_name,
                    if_exists,
                }
            }
            IrNode::RenameColumn {
                table,
                old_name,
                new_name,
            } => IrNode::RenameColumn {
                table: self.table(table),
                old_name,
                new_name,
            },
            IrNode::RenameIndex { index, new_name } => {
                let index = self.index(index);
                self.rename_temporary_index(&index, &new_name);
                IrNode::RenameIndex { index, new_name }
            }
            IrNode::RenameConstraint {
                table,
                old_name,
                new_name,
            } => IrNode::RenameConstraint {
                table: self.table(table),
                old_name,
                new_name,
            },
            IrNode::CreateTableAs {
                name,
                if_not_exists,
                temporary,
            } => IrNode::CreateTableAs {
                name: name.resolve(self.default_schema),
                if_not_exists,
                temporary,
            },
            IrNode::CreateOtherRelation { name } => IrNode::CreateOtherRelation {
                name: name.resolve(self.default_schema),
            },
            IrNode::CreateHypertable { tables } => IrNode::CreateHypertable {
                tables: tables.into_iter().map(|table| self.table(table)).collect(),
            },
            IrNode::TransactionControl(control) => IrNode::TransactionControl(control),
            IrNode::Ignored { raw_sql } => IrNode::Ignored { raw_sql },
            IrNode::Unparseable {
                raw_sql,
                parse_error,
            } => IrNode::Unparseable {
                raw_sql,
                parse_error,
            },
        }
    }
}

fn resolve_alter_table_action(
    action: AlterTableAction<QualifiedName>,
    session: &SessionNames<'_>,
) -> AlterTableAction<ResolvedName> {
    match action {
        AlterTableAction::AddColumn(column) => AlterTableAction::AddColumn(column),
        AlterTableAction::DropColumn { name } => AlterTableAction::DropColumn { name },
        AlterTableAction::AddConstraint { constraint, origin } => AlterTableAction::AddConstraint {
            constraint: resolve_constraint(constraint, session),
            origin,
        },
        AlterTableAction::AlterColumnType {
            column_name,
            new_type,
            old_type,
            using,
        } => AlterTableAction::AlterColumnType {
            column_name,
            new_type,
            old_type,
            using,
        },
        AlterTableAction::SetNotNull { column_name } => {
            AlterTableAction::SetNotNull { column_name }
        }
        AlterTableAction::DropNotNull { column_name } => {
            AlterTableAction::DropNotNull { column_name }
        }
        AlterTableAction::SetDefault {
            column_name,
            default_expr,
        } => AlterTableAction::SetDefault {
            column_name,
            default_expr,
        },
        AlterTableAction::DropDefault { column_name } => {
            AlterTableAction::DropDefault { column_name }
        }
        AlterTableAction::SetExpression { column_name } => {
            AlterTableAction::SetExpression { column_name }
        }
        AlterTableAction::DropConstraint { constraint_name } => {
            AlterTableAction::DropConstraint { constraint_name }
        }
        AlterTableAction::ValidateConstraint { constraint_name } => {
            AlterTableAction::ValidateConstraint { constraint_name }
        }
        AlterTableAction::AttachPartition { child } => AlterTableAction::AttachPartition {
            child: session.table(child),
        },
        AlterTableAction::DetachPartition { child, mode } => AlterTableAction::DetachPartition {
            child: session.table(child),
            mode,
        },
        AlterTableAction::DisableTrigger { scope } => AlterTableAction::DisableTrigger { scope },
        AlterTableAction::Other { description } => AlterTableAction::Other { description },
    }
}

fn resolve_constraint(
    constraint: TableConstraint<QualifiedName>,
    session: &SessionNames<'_>,
) -> TableConstraint<ResolvedName> {
    match constraint {
        TableConstraint::PrimaryKey {
            name,
            columns,
            include_columns,
            using_index,
        } => TableConstraint::PrimaryKey {
            name,
            columns,
            include_columns,
            using_index,
        },
        TableConstraint::ForeignKey {
            name,
            columns,
            ref_table,
            ref_columns,
            not_valid,
        } => TableConstraint::ForeignKey {
            name,
            columns,
            ref_table: session.table(ref_table),
            ref_columns,
            not_valid,
        },
        TableConstraint::Unique {
            name,
            columns,
            include_columns,
            using_index,
        } => TableConstraint::Unique {
            name,
            columns,
            include_columns,
            using_index,
        },
        TableConstraint::Check {
            name,
            expression,
            referenced_columns,
            not_valid,
        } => TableConstraint::Check {
            name,
            expression,
            referenced_columns,
            not_valid,
        },
        TableConstraint::Exclude {
            name,
            elements,
            include_columns,
        } => TableConstraint::Exclude {
            name,
            elements,
            include_columns,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::TransactionMode;
    use crate::names::RelationName;
    use rstest::rstest;
    use std::path::PathBuf;

    const DEFAULT_SCHEMA: &str = "public";

    fn resolved(node: impl Into<IrNode<QualifiedName>>) -> IrNode {
        resolve_node(node.into(), DEFAULT_SCHEMA)
    }

    #[track_caller]
    fn assert_resolved_into_default_schema(name: &ResolvedName, bare_name: &str) {
        assert_eq!(
            name.relation(),
            &RelationName::new(DEFAULT_SCHEMA, bare_name)
        );
        assert_eq!(name.display_name(), bare_name);
    }

    #[track_caller]
    fn assert_resolved_into_written_schema(name: &ResolvedName, schema: &str, bare_name: &str) {
        assert_eq!(name.relation(), &RelationName::new(schema, bare_name));
        assert_eq!(name.display_name(), format!("{schema}.{bare_name}"));
    }

    fn parsed_unit(id: &str, nodes: Vec<IrNode<QualifiedName>>) -> MigrationUnit<QualifiedName> {
        MigrationUnit {
            id: id.to_string(),
            statements: nodes
                .into_iter()
                .map(|node| Located {
                    node,
                    span: SourceSpan::at(1, 1),
                })
                .collect(),
            source_file: PathBuf::from(format!("{id}.sql")),
            source_line_offset: 1,
            changelog_file: None,
            transaction_mode: TransactionMode::OneTransactionPerFile,
            transaction_opt_out: crate::input::TransactionOptOut::ConfigSetting,
        }
    }

    fn foreign_key_to(ref_table: QualifiedName) -> TableConstraint<QualifiedName> {
        TableConstraint::ForeignKey {
            name: Some("fk_customer".to_string()),
            columns: vec!["customer_id".to_string()],
            ref_table,
            ref_columns: vec!["id".to_string()],
            not_valid: false,
        }
    }

    #[test]
    fn unqualified_name_resolves_into_default_schema_and_displays_bare() {
        let IrNode::CreateTable(ct) =
            resolved(CreateTable::test(QualifiedName::unqualified("orders")))
        else {
            panic!("expected CreateTable");
        };

        assert_resolved_into_default_schema(&ct.name, "orders");
    }

    #[test]
    fn qualified_name_keeps_its_schema_and_displays_it() {
        let IrNode::CreateTable(ct) = resolved(CreateTable::test(QualifiedName::qualified(
            "myschema", "orders",
        ))) else {
            panic!("expected CreateTable");
        };

        assert_resolved_into_written_schema(&ct.name, "myschema", "orders");
    }

    #[test]
    fn name_qualified_with_default_schema_displays_the_schema_it_was_written_with() {
        let IrNode::CreateTable(ct) = resolved(CreateTable::test(QualifiedName::qualified(
            DEFAULT_SCHEMA,
            "orders",
        ))) else {
            panic!("expected CreateTable");
        };

        assert_resolved_into_written_schema(&ct.name, DEFAULT_SCHEMA, "orders");
    }

    #[test]
    fn resolve_units_resolves_against_the_given_default_schema() {
        let units = resolve_units(
            vec![parsed_unit(
                "001",
                vec![CreateTable::test(QualifiedName::unqualified("orders")).into()],
            )],
            "order",
        );

        let IrNode::CreateTable(ct) = &units[0].statements[0].node else {
            panic!("expected CreateTable");
        };
        assert_eq!(ct.name.relation(), &RelationName::new("order", "orders"));
        assert_eq!(ct.name.display_name(), "orders");
    }

    #[test]
    fn resolve_units_resolves_every_statement_of_every_unit_in_order() {
        let units = resolve_units(
            vec![
                parsed_unit(
                    "001",
                    vec![
                        CreateTable::test(QualifiedName::unqualified("customers")).into(),
                        CreateTable::test(QualifiedName::qualified("audit", "events")).into(),
                    ],
                ),
                parsed_unit(
                    "002",
                    vec![DropTable::test(QualifiedName::unqualified("orders")).into()],
                ),
            ],
            DEFAULT_SCHEMA,
        );

        let ids: Vec<&str> = units.iter().map(|unit| unit.id.as_str()).collect();
        assert_eq!(ids, ["001", "002"]);
        let [first, second] = units[0].statements.as_slice() else {
            panic!("expected two statements in the first unit");
        };
        let IrNode::CreateTable(customers) = &first.node else {
            panic!("expected CreateTable");
        };
        assert_resolved_into_default_schema(&customers.name, "customers");
        let IrNode::CreateTable(events) = &second.node else {
            panic!("expected CreateTable");
        };
        assert_resolved_into_written_schema(&events.name, "audit", "events");
        let [only] = units[1].statements.as_slice() else {
            panic!("expected one statement in the second unit");
        };
        let IrNode::DropTable(dt) = &only.node else {
            panic!("expected DropTable");
        };
        assert_resolved_into_default_schema(&dt.name, "orders");
    }

    const TEMPORARY_SCHEMA: &str = "pg_temp";

    fn resolved_sql_units(units: &[&str]) -> Vec<Vec<IrNode>> {
        let parsed = units
            .iter()
            .enumerate()
            .map(|(i, sql)| MigrationUnit {
                id: format!("{i:03}"),
                statements: crate::parser::pg_query::parse_sql(sql),
                source_file: PathBuf::from(format!("{i:03}.sql")),
                source_line_offset: 1,
                changelog_file: None,
                transaction_mode: TransactionMode::OneTransactionPerFile,
                transaction_opt_out: crate::input::TransactionOptOut::ConfigSetting,
            })
            .collect();
        resolve_units(parsed, DEFAULT_SCHEMA)
            .into_iter()
            .map(|unit| unit.statements.into_iter().map(|stmt| stmt.node).collect())
            .collect()
    }

    fn resolved_sql(sql: &str) -> Vec<IrNode> {
        resolved_sql_units(&[sql]).remove(0)
    }

    /// The relation name a statement is about: the table of a table
    /// statement, the index of an index statement.
    fn subject(node: &IrNode) -> &ResolvedName {
        match node {
            IrNode::CreateTable(ct) => &ct.name,
            IrNode::AlterTable(at) => &at.name,
            IrNode::CreateIndex(ci) => &ci.table_name,
            IrNode::DropIndex(di) => &di.index_name,
            IrNode::DropTable(dt) => &dt.name,
            IrNode::TruncateTable(tt) => &tt.name,
            IrNode::InsertInto(ii) => &ii.table_name,
            IrNode::UpdateTable(ut) => &ut.table_name,
            IrNode::DeleteFrom(df) => &df.table_name,
            IrNode::Cluster(c) => &c.table,
            IrNode::RenameTable { name, .. } => name,
            IrNode::RenameColumn { table, .. } => table,
            IrNode::RenameIndex { index, .. } => index,
            IrNode::RenameConstraint { table, .. } => table,
            IrNode::Reindex(Reindex {
                target: ReindexTarget::Relation(name),
                ..
            }) => name,
            other => panic!("statement without a subject relation: {other:?}"),
        }
    }

    #[track_caller]
    fn assert_resolved_into_temporary_schema(name: &ResolvedName, bare_name: &str) {
        assert_eq!(
            name.relation(),
            &RelationName::new(TEMPORARY_SCHEMA, bare_name)
        );
        assert_eq!(name.display_name(), bare_name);
    }

    #[rstest]
    #[case::temp("CREATE TEMP TABLE stage (id bigint);")]
    #[case::temporary_on_commit_drop("CREATE TEMPORARY TABLE stage (id bigint) ON COMMIT DROP;")]
    #[case::if_not_exists("CREATE TEMP TABLE IF NOT EXISTS stage (id bigint);")]
    fn temporary_table_resolves_into_the_temporary_schema_and_displays_bare(#[case] sql: &str) {
        let nodes = resolved_sql(sql);

        assert_resolved_into_temporary_schema(subject(&nodes[0]), "stage");
    }

    #[rstest]
    #[case::permanent("CREATE TABLE stage (id bigint);")]
    #[case::unlogged("CREATE UNLOGGED TABLE stage (id bigint);")]
    fn table_that_is_not_temporary_resolves_into_the_default_schema(#[case] sql: &str) {
        let nodes = resolved_sql(sql);

        assert_resolved_into_default_schema(subject(&nodes[0]), "stage");
    }

    #[rstest]
    #[case::alter_table("ALTER TABLE stage ADD COLUMN b int;")]
    #[case::create_index("CREATE INDEX stage_idx ON stage (id);")]
    #[case::drop_table("DROP TABLE stage;")]
    #[case::truncate("TRUNCATE stage;")]
    #[case::insert("INSERT INTO stage VALUES (1);")]
    #[case::update("UPDATE stage SET id = 2;")]
    #[case::delete("DELETE FROM stage;")]
    #[case::rename_table("ALTER TABLE stage RENAME TO staging;")]
    #[case::rename_column("ALTER TABLE stage RENAME COLUMN id TO ref;")]
    #[case::rename_constraint("ALTER TABLE stage RENAME CONSTRAINT stage_pkey TO stage_pk;")]
    #[case::reindex("REINDEX TABLE stage;")]
    fn unqualified_name_of_a_temporary_table_created_earlier_in_the_unit_resolves_to_it(
        #[case] statement: &str,
    ) {
        let nodes = resolved_sql(&format!(
            "CREATE TABLE stage (id bigint);
             CREATE TEMP TABLE stage (id bigint PRIMARY KEY);
             {statement}"
        ));

        assert_resolved_into_temporary_schema(subject(&nodes[2]), "stage");
    }

    #[test]
    fn name_qualified_with_another_schema_is_not_the_temporary_table() {
        let nodes = resolved_sql(
            "CREATE TEMP TABLE stage (id bigint);
             ALTER TABLE public.stage ADD COLUMN b int;",
        );

        assert_resolved_into_written_schema(subject(&nodes[1]), DEFAULT_SCHEMA, "stage");
    }

    #[test]
    fn name_written_in_pg_temp_resolves_into_the_temporary_schema_and_displays_it() {
        let nodes = resolved_sql(
            "CREATE TEMP TABLE stage (id bigint);
             ALTER TABLE pg_temp.stage ADD COLUMN b int;",
        );

        assert_resolved_into_written_schema(subject(&nodes[1]), TEMPORARY_SCHEMA, "stage");
    }

    #[test]
    fn table_created_in_pg_temp_takes_its_unqualified_name_for_the_rest_of_the_unit() {
        let nodes = resolved_sql(
            "CREATE TABLE pg_temp.stage (id bigint);
             ALTER TABLE stage ADD COLUMN b int;",
        );

        assert_resolved_into_temporary_schema(subject(&nodes[1]), "stage");
    }

    #[test]
    fn name_before_the_temporary_table_is_created_resolves_into_the_default_schema() {
        let nodes = resolved_sql(
            "ALTER TABLE stage ADD COLUMN b int;
             CREATE TEMP TABLE stage (id bigint);",
        );

        assert_resolved_into_default_schema(subject(&nodes[0]), "stage");
    }

    #[test]
    fn name_after_the_temporary_table_is_dropped_resolves_into_the_default_schema() {
        let nodes = resolved_sql(
            "CREATE TEMP TABLE stage (id bigint);
             DROP TABLE stage;
             ALTER TABLE stage ADD COLUMN b int;",
        );

        assert_resolved_into_temporary_schema(subject(&nodes[1]), "stage");
        assert_resolved_into_default_schema(subject(&nodes[2]), "stage");
    }

    #[test]
    fn name_in_a_later_unit_resolves_into_the_default_schema() {
        let units = resolved_sql_units(&[
            "CREATE TEMP TABLE stage (id bigint);",
            "ALTER TABLE stage ADD COLUMN b int;",
        ]);

        assert_resolved_into_default_schema(subject(&units[1][0]), "stage");
    }

    #[test]
    fn permanent_table_created_under_a_temporary_tables_name_resolves_into_the_default_schema() {
        let nodes = resolved_sql(
            "CREATE TEMP TABLE stage (id bigint);
             CREATE TABLE stage (id bigint);",
        );

        assert_resolved_into_default_schema(subject(&nodes[1]), "stage");
    }

    #[test]
    fn renamed_temporary_table_is_found_under_its_new_name_only() {
        let nodes = resolved_sql(
            "CREATE TEMP TABLE stage (id bigint);
             ALTER TABLE stage RENAME TO staging;
             ALTER TABLE staging ADD COLUMN b int;
             ALTER TABLE stage ADD COLUMN b int;",
        );

        assert_resolved_into_temporary_schema(subject(&nodes[2]), "staging");
        assert_resolved_into_default_schema(subject(&nodes[3]), "stage");
    }

    #[rstest]
    #[case::drop_index("DROP INDEX stage_idx;")]
    #[case::rename_index("ALTER INDEX stage_idx RENAME TO stage_id_idx;")]
    #[case::reindex("REINDEX INDEX stage_idx;")]
    fn unqualified_name_of_an_index_created_on_a_temporary_table_resolves_to_it(
        #[case] statement: &str,
    ) {
        let nodes = resolved_sql(&format!(
            "CREATE TEMP TABLE stage (id bigint);
             CREATE INDEX stage_idx ON stage (id);
             {statement}"
        ));

        assert_resolved_into_temporary_schema(subject(&nodes[2]), "stage_idx");
    }

    #[rstest]
    #[case::dropped("DROP INDEX stage_idx;", "DROP INDEX stage_idx;")]
    #[case::renamed_away(
        "ALTER INDEX stage_idx RENAME TO stage_id_idx;",
        "DROP INDEX stage_idx;"
    )]
    #[case::dropped_with_its_table("DROP TABLE stage;", "DROP INDEX stage_idx;")]
    fn index_name_a_temporary_index_no_longer_has_resolves_into_the_default_schema(
        #[case] freeing_statement: &str,
        #[case] statement: &str,
    ) {
        let nodes = resolved_sql(&format!(
            "CREATE TEMP TABLE stage (id bigint);
             CREATE INDEX stage_idx ON stage (id);
             {freeing_statement}
             {statement}"
        ));

        assert_resolved_into_default_schema(subject(&nodes[3]), "stage_idx");
    }

    #[test]
    fn renamed_temporary_index_is_found_under_its_new_name() {
        let nodes = resolved_sql(
            "CREATE TEMP TABLE stage (id bigint);
             CREATE INDEX stage_idx ON stage (id);
             ALTER INDEX stage_idx RENAME TO stage_id_idx;
             DROP INDEX stage_id_idx;",
        );

        assert_resolved_into_temporary_schema(subject(&nodes[3]), "stage_id_idx");
    }

    #[test]
    fn index_created_on_a_permanent_table_resolves_into_the_default_schema() {
        let nodes = resolved_sql(
            "CREATE TEMP TABLE stage (id bigint);
             CREATE INDEX stage_idx ON stage (id);
             CREATE TABLE orders (id bigint);
             CREATE INDEX orders_idx ON orders (id);
             DROP INDEX orders_idx;",
        );

        assert_resolved_into_default_schema(subject(&nodes[4]), "orders_idx");
    }

    #[test]
    fn foreign_key_to_a_temporary_table_resolves_to_it() {
        let nodes = resolved_sql(
            "CREATE TEMP TABLE stage (id bigint PRIMARY KEY);
             CREATE TEMP TABLE stage_lines (stage_id bigint REFERENCES stage (id));",
        );

        let IrNode::CreateTable(ct) = &nodes[1] else {
            panic!("expected CreateTable");
        };
        let [TableConstraint::ForeignKey { ref_table, .. }] = ct.constraints.as_slice() else {
            panic!("expected one ForeignKey constraint");
        };
        assert_resolved_into_temporary_schema(ref_table, "stage");
    }

    #[test]
    fn resolve_units_keeps_unit_metadata_and_statement_spans() {
        let span = SourceSpan {
            start_line: 3,
            end_line: 5,
            start_offset: 40,
            end_offset: 97,
        };
        let parsed = MigrationUnit {
            id: "changeset-7".to_string(),
            statements: vec![Located {
                node: DropTable::test(QualifiedName::unqualified("orders")).into(),
                span: span.clone(),
            }],
            source_file: PathBuf::from("db/changelog.xml"),
            source_line_offset: 12,
            changelog_file: None,
            transaction_mode: TransactionMode::OneStatementAtATime,
            transaction_opt_out: crate::input::TransactionOptOut::ConfigSetting,
        };

        let [resolved_unit]: [MigrationUnit; 1] = resolve_units(vec![parsed], DEFAULT_SCHEMA)
            .try_into()
            .expect("one unit in, one unit out");

        assert_eq!(resolved_unit.id, "changeset-7");
        assert_eq!(resolved_unit.source_file, PathBuf::from("db/changelog.xml"));
        assert_eq!(resolved_unit.source_line_offset, 12);
        assert_eq!(
            resolved_unit.transaction_mode,
            TransactionMode::OneStatementAtATime
        );
        assert_eq!(resolved_unit.statements.len(), 1);
        assert_eq!(resolved_unit.statements[0].span, span);
    }

    #[test]
    fn create_table_foreign_key_ref_table_is_resolved() {
        let IrNode::CreateTable(ct) = resolved(
            CreateTable::test(QualifiedName::unqualified("orders")).with_constraints(vec![
                foreign_key_to(QualifiedName::unqualified("customers")),
            ]),
        ) else {
            panic!("expected CreateTable");
        };

        let [TableConstraint::ForeignKey { ref_table, .. }] = ct.constraints.as_slice() else {
            panic!("expected one ForeignKey constraint");
        };
        assert_resolved_into_default_schema(ref_table, "customers");
    }

    #[test]
    fn create_table_partition_of_parent_is_resolved() {
        let IrNode::CreateTable(ct) = resolved(
            CreateTable::test(QualifiedName::unqualified("child"))
                .with_partition_of(QualifiedName::unqualified("parent")),
        ) else {
            panic!("expected CreateTable");
        };

        let parent = ct
            .partition_of
            .as_ref()
            .expect("partition_of should be set");
        assert_resolved_into_default_schema(parent, "parent");
        assert_resolved_into_default_schema(&ct.name, "child");
    }

    #[test]
    fn alter_table_name_is_resolved() {
        let IrNode::AlterTable(at) = resolved(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::AddColumn(ColumnDef::test("col", "text"))],
        }) else {
            panic!("expected AlterTable");
        };

        assert_resolved_into_default_schema(&at.name, "orders");
    }

    #[test]
    fn alter_table_add_foreign_key_ref_table_is_resolved() {
        let IrNode::AlterTable(at) = resolved(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::add_constraint(foreign_key_to(
                QualifiedName::unqualified("customers"),
            ))],
        }) else {
            panic!("expected AlterTable");
        };

        let [
            AlterTableAction::AddConstraint {
                constraint: TableConstraint::ForeignKey { ref_table, .. },
                ..
            },
        ] = at.actions.as_slice()
        else {
            panic!("expected one AddConstraint ForeignKey action");
        };
        assert_resolved_into_default_schema(ref_table, "customers");
    }

    #[test]
    fn alter_table_constraint_origin_survives_resolution() {
        let IrNode::AlterTable(at) = resolved(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![
                AlterTableAction::AddColumn(ColumnDef::test("customer_id", "int")),
                AlterTableAction::add_column_constraint(foreign_key_to(
                    QualifiedName::unqualified("customers"),
                )),
                AlterTableAction::add_constraint(foreign_key_to(QualifiedName::unqualified(
                    "customers",
                ))),
            ],
        }) else {
            panic!("expected AlterTable");
        };

        let origins: Vec<ConstraintOrigin> = at
            .actions
            .iter()
            .filter_map(|action| match action {
                AlterTableAction::AddConstraint { origin, .. } => Some(*origin),
                _ => None,
            })
            .collect();
        assert_eq!(
            origins,
            [ConstraintOrigin::AddColumn, ConstraintOrigin::AddConstraint]
        );
    }

    #[test]
    fn alter_table_attach_partition_child_is_resolved() {
        let IrNode::AlterTable(at) = resolved(AlterTable {
            only: false,
            name: QualifiedName::unqualified("parent"),
            actions: vec![AlterTableAction::AttachPartition {
                child: QualifiedName::unqualified("child"),
            }],
        }) else {
            panic!("expected AlterTable");
        };

        assert_resolved_into_default_schema(&at.name, "parent");
        let [AlterTableAction::AttachPartition { child }] = at.actions.as_slice() else {
            panic!("expected one AttachPartition action");
        };
        assert_resolved_into_default_schema(child, "child");
    }

    #[test]
    fn alter_table_detach_partition_child_is_resolved() {
        let IrNode::AlterTable(at) = resolved(AlterTable {
            only: false,
            name: QualifiedName::unqualified("parent"),
            actions: vec![AlterTableAction::DetachPartition {
                child: QualifiedName::unqualified("child"),
                mode: DetachPartitionMode::Plain,
            }],
        }) else {
            panic!("expected AlterTable");
        };

        let [AlterTableAction::DetachPartition { child, .. }] = at.actions.as_slice() else {
            panic!("expected one DetachPartition action");
        };
        assert_resolved_into_default_schema(child, "child");
    }

    #[test]
    fn create_index_table_name_is_resolved_and_index_name_stays_bare() {
        let IrNode::CreateIndex(ci) = resolved(
            CreateIndex::test(
                Some("idx_orders_status".to_string()),
                QualifiedName::unqualified("orders"),
            )
            .with_columns(vec![IndexColumn::Column("status".to_string())]),
        ) else {
            panic!("expected CreateIndex");
        };

        assert_resolved_into_default_schema(&ci.table_name, "orders");
        assert_eq!(ci.index_name.as_deref(), Some("idx_orders_status"));
    }

    #[test]
    fn unqualified_drop_index_name_is_resolved_into_default_schema() {
        let IrNode::DropIndex(di) = resolved(DropIndex::test(QualifiedName::unqualified(
            "idx_orders_status",
        ))) else {
            panic!("expected DropIndex");
        };

        assert_resolved_into_default_schema(&di.index_name, "idx_orders_status");
    }

    #[test]
    fn qualified_drop_index_name_keeps_its_schema() {
        let IrNode::DropIndex(di) = resolved(DropIndex::test(QualifiedName::qualified(
            "myschema",
            "idx_orders_status",
        ))) else {
            panic!("expected DropIndex");
        };

        assert_resolved_into_written_schema(&di.index_name, "myschema", "idx_orders_status");
    }

    #[test]
    fn drop_table_name_is_resolved() {
        let IrNode::DropTable(dt) =
            resolved(DropTable::test(QualifiedName::unqualified("orders")).with_if_exists(false))
        else {
            panic!("expected DropTable");
        };

        assert_resolved_into_default_schema(&dt.name, "orders");
    }

    #[test]
    fn truncate_table_name_is_resolved() {
        let IrNode::TruncateTable(tt) =
            resolved(TruncateTable::test(QualifiedName::unqualified("orders")))
        else {
            panic!("expected TruncateTable");
        };

        assert_resolved_into_default_schema(&tt.name, "orders");
    }

    #[test]
    fn insert_into_table_name_is_resolved() {
        let IrNode::InsertInto(ii) =
            resolved(InsertInto::test(QualifiedName::unqualified("orders")))
        else {
            panic!("expected InsertInto");
        };

        assert_resolved_into_default_schema(&ii.table_name, "orders");
    }

    #[test]
    fn update_table_name_is_resolved() {
        let IrNode::UpdateTable(ut) =
            resolved(UpdateTable::test(QualifiedName::unqualified("orders")))
        else {
            panic!("expected UpdateTable");
        };

        assert_resolved_into_default_schema(&ut.table_name, "orders");
    }

    #[test]
    fn delete_from_table_name_is_resolved() {
        let IrNode::DeleteFrom(df) =
            resolved(DeleteFrom::test(QualifiedName::unqualified("orders")))
        else {
            panic!("expected DeleteFrom");
        };

        assert_resolved_into_default_schema(&df.table_name, "orders");
    }

    #[test]
    fn cluster_table_is_resolved_and_index_stays_bare() {
        let IrNode::Cluster(c) = resolved(
            Cluster::test(QualifiedName::unqualified("orders")).with_index("idx_orders_status"),
        ) else {
            panic!("expected Cluster");
        };

        assert_resolved_into_default_schema(&c.table, "orders");
        assert_eq!(c.index.as_deref(), Some("idx_orders_status"));
    }

    #[test]
    fn vacuum_full_table_is_resolved() {
        let IrNode::VacuumFull(v) =
            resolved(VacuumFull::test(QualifiedName::unqualified("orders")))
        else {
            panic!("expected VacuumFull");
        };

        let table = v.table.as_ref().expect("table should be set");
        assert_resolved_into_default_schema(table, "orders");
    }

    #[test]
    fn vacuum_full_of_every_table_stays_without_a_table() {
        let IrNode::VacuumFull(v) = resolved(VacuumFull::test_all()) else {
            panic!("expected VacuumFull");
        };

        assert!(v.table.is_none());
    }

    #[test]
    fn reindex_relation_target_is_resolved() {
        let IrNode::Reindex(r) = resolved(Reindex::test_index(QualifiedName::unqualified(
            "idx_orders_status",
        ))) else {
            panic!("expected Reindex");
        };

        let ReindexTarget::Relation(index) = &r.target else {
            panic!("expected a relation target");
        };
        assert_resolved_into_default_schema(index, "idx_orders_status");
    }

    #[test]
    fn reindex_schema_target_stays_a_bare_schema_name() {
        let IrNode::Reindex(r) = resolved(Reindex::test_schema("audit")) else {
            panic!("expected Reindex");
        };

        assert_eq!(r.target, ReindexTarget::Named("audit".to_string()));
    }

    #[test]
    fn unqualified_alter_index_attach_partition_names_are_resolved_into_default_schema() {
        let IrNode::AlterIndexAttachPartition {
            parent_index_name,
            child_index_name,
        } = resolved(IrNode::AlterIndexAttachPartition {
            parent_index_name: QualifiedName::unqualified("idx_parent"),
            child_index_name: QualifiedName::unqualified("idx_child"),
        })
        else {
            panic!("expected AlterIndexAttachPartition");
        };

        assert_resolved_into_default_schema(&parent_index_name, "idx_parent");
        assert_resolved_into_default_schema(&child_index_name, "idx_child");
    }

    #[test]
    fn qualified_alter_index_attach_partition_names_keep_their_schemas() {
        let IrNode::AlterIndexAttachPartition {
            parent_index_name,
            child_index_name,
        } = resolved(IrNode::AlterIndexAttachPartition {
            parent_index_name: QualifiedName::qualified("myschema", "idx_parent"),
            child_index_name: QualifiedName::qualified("archive", "idx_child"),
        })
        else {
            panic!("expected AlterIndexAttachPartition");
        };

        assert_resolved_into_written_schema(&parent_index_name, "myschema", "idx_parent");
        assert_resolved_into_written_schema(&child_index_name, "archive", "idx_child");
    }

    #[test]
    fn rename_table_name_is_resolved_and_new_name_stays_bare() {
        let IrNode::RenameTable { name, new_name, .. } = resolved(IrNode::RenameTable {
            name: QualifiedName::unqualified("orders"),
            new_name: "orders_v2".to_string(),
            if_exists: false,
        }) else {
            panic!("expected RenameTable");
        };

        assert_resolved_into_default_schema(&name, "orders");
        assert_eq!(new_name, "orders_v2");
    }

    #[test]
    fn rename_column_table_is_resolved() {
        let IrNode::RenameColumn {
            table,
            old_name,
            new_name,
        } = resolved(IrNode::RenameColumn {
            table: QualifiedName::unqualified("orders"),
            old_name: "status".to_string(),
            new_name: "order_status".to_string(),
        })
        else {
            panic!("expected RenameColumn");
        };

        assert_resolved_into_default_schema(&table, "orders");
        assert_eq!(old_name, "status");
        assert_eq!(new_name, "order_status");
    }

    #[test]
    fn rename_index_name_is_resolved_and_new_name_stays_bare() {
        let IrNode::RenameIndex { index, new_name } = resolved(IrNode::RenameIndex {
            index: QualifiedName::unqualified("idx_orders_status"),
            new_name: "idx_orders_state".to_string(),
        }) else {
            panic!("expected RenameIndex");
        };

        assert_resolved_into_default_schema(&index, "idx_orders_status");
        assert_eq!(new_name, "idx_orders_state");
    }

    fn resolved_rename_constraint(table: QualifiedName) -> (ResolvedName, String, String) {
        let IrNode::RenameConstraint {
            table,
            old_name,
            new_name,
        } = resolved(IrNode::RenameConstraint {
            table,
            old_name: "orders_pkey".to_string(),
            new_name: "purchases_pkey".to_string(),
        })
        else {
            panic!("expected RenameConstraint");
        };
        (table, old_name, new_name)
    }

    #[test]
    fn rename_constraint_table_is_resolved_and_constraint_names_stay_bare() {
        let (table, old_name, new_name) =
            resolved_rename_constraint(QualifiedName::unqualified("orders"));

        assert_resolved_into_default_schema(&table, "orders");
        assert_eq!(old_name, "orders_pkey");
        assert_eq!(new_name, "purchases_pkey");
    }

    #[test]
    fn qualified_rename_constraint_table_keeps_its_schema() {
        let (table, old_name, new_name) =
            resolved_rename_constraint(QualifiedName::qualified("billing", "orders"));

        assert_resolved_into_written_schema(&table, "billing", "orders");
        assert_eq!(old_name, "orders_pkey");
        assert_eq!(new_name, "purchases_pkey");
    }

    #[test]
    fn ignored_statement_passes_through_unchanged() {
        let raw_sql = "GRANT SELECT ON orders TO user".to_string();

        assert_eq!(
            resolved(IrNode::Ignored {
                raw_sql: raw_sql.clone()
            }),
            IrNode::Ignored { raw_sql }
        );
    }

    #[test]
    fn create_hypertable_tables_resolve_like_the_tables_of_other_statements() {
        let mut session = SessionNames::new("telemetry");
        session.resolve_node(IrNode::CreateTable(
            CreateTable::test(QualifiedName::unqualified("scratch"))
                .with_persistence(TablePersistence::Temporary),
        ));

        let IrNode::CreateHypertable { tables } = session.resolve_node(IrNode::CreateHypertable {
            tables: vec![
                QualifiedName::unqualified("metrics"),
                QualifiedName::qualified("audit", "metrics"),
                QualifiedName::unqualified("scratch"),
            ],
        }) else {
            panic!("not a CreateHypertable");
        };

        let relations: Vec<(&str, &str)> = tables
            .iter()
            .map(|table| (table.relation().schema.as_str(), table.name()))
            .collect();
        assert_eq!(
            relations,
            [
                ("telemetry", "metrics"),
                ("audit", "metrics"),
                (TEMPORARY_SCHEMA, "scratch")
            ]
        );
    }

    #[test]
    fn transaction_control_passes_through_unchanged() {
        for control in [
            TransactionControl::Begin,
            TransactionControl::Commit,
            TransactionControl::Rollback,
        ] {
            assert_eq!(
                resolved(IrNode::TransactionControl(control)),
                IrNode::TransactionControl(control)
            );
        }
    }

    #[test]
    fn drop_schema_passes_through_unchanged() {
        let drop_schema = DropSchema::test("audit")
            .with_if_exists(true)
            .with_cascade(true);

        assert_eq!(
            resolved(drop_schema.clone()),
            IrNode::DropSchema(drop_schema)
        );
    }
}
