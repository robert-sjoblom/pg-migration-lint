#![doc = include_str!("docs/pgm025.md")]

use crate::catalog::types::ConstraintState;
use crate::parser::ir::{IrNode, Located};
use crate::rules::{Finding, LintContext, Rule, Severity, drop_column_check};

pub(super) const DESCRIPTION: &str = "DROP COLUMN silently removes EXCLUDE constraint";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm025.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Minor;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    drop_column_check::check_drop_column_constraints(
        statements,
        ctx,
        |name, at, table, stmt, ctx| {
            let mut findings = Vec::new();

            // Check Exclude constraints that include this column.
            for constraint in table.constraints_involving_column(name) {
                if let ConstraintState::Exclude {
                    name: constraint_name,
                    ..
                } = constraint
                {
                    findings.push(rule.make_finding(
                        format!(
                            "Dropping column '{col}' from table '{table}' silently \
                             removes EXCLUDE constraint '{constraint_name}'. Verify \
                             that the exclusion guarantee is no longer needed.",
                            col = name,
                            table = at.name.display_name(),
                        ),
                        ctx.file,
                        &stmt.span,
                    ));
                }
            }

            findings
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::catalog::builder::CatalogBuilder;
    use crate::parser::ir::*;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{lint_ctx, located, messages_for_change};

    #[test]
    fn test_drop_exclude_column_fires() {
        let before = CatalogBuilder::new()
            .table("bookings", |t| {
                t.column("room", "integer", false)
                    .column("during", "tsrange", false)
                    .exclude_constraint(Some("excl_bookings_room_during"), &["room", "during"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("bookings"),
            actions: vec![AlterTableAction::DropColumn {
                name: "room".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm025.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_unnamed_exclude_shows_generated_name() {
        let before = CatalogBuilder::new()
            .table("bookings", |t| {
                t.column("room", "integer", false)
                    .column("during", "tsrange", false)
                    .exclude_constraint(None, &["room", "during"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("bookings"),
            actions: vec![AlterTableAction::DropColumn {
                name: "during".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm025.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_drop_non_exclude_column_no_finding() {
        let before = CatalogBuilder::new()
            .table("bookings", |t| {
                t.column("room", "integer", false)
                    .column("during", "tsrange", false)
                    .column("notes", "text", true)
                    .exclude_constraint(Some("excl_bookings_room_during"), &["room", "during"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("bookings"),
            actions: vec![AlterTableAction::DropColumn {
                name: "notes".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm025.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_table_not_in_catalog_before_no_finding() {
        let before = Catalog::new();
        let after = Catalog::new();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("nonexistent"),
            actions: vec![AlterTableAction::DropColumn {
                name: "col".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm025.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_drop_column_after_exclude_already_dropped_no_finding() {
        // EXCLUDE constraint was explicitly removed via DROP CONSTRAINT in an
        // earlier migration. catalog_before reflects no EXCLUDE constraint, so
        // DROP COLUMN should NOT warn about silently removing it.
        let before = CatalogBuilder::new()
            .table("bookings", |t| {
                t.column("room", "integer", false)
                    .column("during", "tsrange", false);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("bookings"),
            actions: vec![AlterTableAction::DropColumn {
                name: "room".to_string(),
            }],
        }))];

        let findings = RuleId::Pgm025.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    const BOOKINGS_WITH_NO_OVERLAP: &str = "CREATE TABLE bookings (id bigint PRIMARY KEY, room integer NOT NULL, during tstzrange NOT NULL, notes text, CONSTRAINT bookings_no_overlap EXCLUDE USING gist (room WITH =, during WITH &&));";

    #[test]
    fn constraint_dropped_by_an_earlier_statement_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm025,
            BOOKINGS_WITH_NO_OVERLAP,
            "ALTER TABLE bookings DROP CONSTRAINT bookings_no_overlap; ALTER TABLE bookings DROP COLUMN room;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn constraint_dropped_in_the_same_alter_table_before_the_column_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm025,
            BOOKINGS_WITH_NO_OVERLAP,
            "ALTER TABLE bookings DROP CONSTRAINT bookings_no_overlap, DROP COLUMN room;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn constraint_dropped_in_the_same_alter_table_after_the_column_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm025,
            BOOKINGS_WITH_NO_OVERLAP,
            "ALTER TABLE bookings DROP COLUMN room, DROP CONSTRAINT bookings_no_overlap;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn constraint_replaced_by_one_on_another_column_before_the_drop_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm025,
            BOOKINGS_WITH_NO_OVERLAP,
            "ALTER TABLE bookings DROP CONSTRAINT bookings_no_overlap; ALTER TABLE bookings ADD COLUMN suite integer; ALTER TABLE bookings ADD CONSTRAINT bookings_suite_no_overlap EXCLUDE USING gist (suite WITH =, during WITH &&); ALTER TABLE bookings DROP COLUMN room;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn constraint_dropped_only_after_the_column_is_reported() {
        let messages = messages_for_change(
            RuleId::Pgm025,
            BOOKINGS_WITH_NO_OVERLAP,
            "ALTER TABLE bookings DROP COLUMN room; ALTER TABLE bookings DROP CONSTRAINT IF EXISTS bookings_no_overlap;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'room' from table 'bookings' silently removes EXCLUDE constraint 'bookings_no_overlap'. Verify that the exclusion guarantee is no longer needed."
            ]
        );
    }

    #[test]
    fn column_renamed_earlier_in_the_migration_is_reported_under_its_new_name() {
        let messages = messages_for_change(
            RuleId::Pgm025,
            BOOKINGS_WITH_NO_OVERLAP,
            "ALTER TABLE bookings RENAME COLUMN room TO room_old; ALTER TABLE bookings DROP COLUMN room_old;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'room_old' from table 'bookings' silently removes EXCLUDE constraint 'bookings_no_overlap'. Verify that the exclusion guarantee is no longer needed."
            ]
        );
    }

    #[test]
    fn table_renamed_earlier_in_the_migration_is_reported_under_its_new_name() {
        let messages = messages_for_change(
            RuleId::Pgm025,
            BOOKINGS_WITH_NO_OVERLAP,
            "ALTER TABLE bookings RENAME TO reservations; ALTER TABLE reservations DROP COLUMN room;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'room' from table 'reservations' silently removes EXCLUDE constraint 'bookings_no_overlap'. Verify that the exclusion guarantee is no longer needed."
            ]
        );
    }

    #[test]
    fn constraint_added_earlier_in_the_migration_is_reported() {
        let messages = messages_for_change(
            RuleId::Pgm025,
            BOOKINGS_WITH_NO_OVERLAP,
            "ALTER TABLE bookings ADD CONSTRAINT bookings_notes_excl EXCLUDE USING gist (notes WITH =); ALTER TABLE bookings DROP COLUMN notes;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'notes' from table 'bookings' silently removes EXCLUDE constraint 'bookings_notes_excl'. Verify that the exclusion guarantee is no longer needed."
            ]
        );
    }

    #[test]
    fn table_recreated_without_the_constraint_is_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm025,
            BOOKINGS_WITH_NO_OVERLAP,
            "DROP TABLE bookings; CREATE TABLE bookings (id bigint PRIMARY KEY, room integer NOT NULL, during tstzrange NOT NULL); ALTER TABLE bookings DROP COLUMN room;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn table_recreated_with_the_constraint_is_a_new_table_and_not_reported() {
        let messages = messages_for_change(
            RuleId::Pgm025,
            BOOKINGS_WITH_NO_OVERLAP,
            "DROP TABLE bookings; CREATE TABLE bookings (room integer, during tstzrange, CONSTRAINT bookings_no_overlap EXCLUDE USING gist (room WITH =, during WITH &&)); ALTER TABLE bookings DROP COLUMN room;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn table_created_in_the_migration_and_renamed_is_still_a_new_table() {
        let messages = messages_for_change(
            RuleId::Pgm025,
            "",
            "CREATE TABLE bookings (room integer, during tstzrange, CONSTRAINT bookings_no_overlap EXCLUDE USING gist (room WITH =, during WITH &&)); ALTER TABLE bookings RENAME TO reservations; ALTER TABLE reservations DROP COLUMN room;",
        );
        assert!(messages.is_empty(), "got {messages:?}");
    }

    #[test]
    fn existing_table_renamed_onto_the_name_of_a_table_the_migration_created_and_dropped_is_reported()
     {
        let messages = messages_for_change(
            RuleId::Pgm025,
            BOOKINGS_WITH_NO_OVERLAP,
            "CREATE TABLE reservations (id bigint); DROP TABLE reservations; ALTER TABLE bookings RENAME TO reservations; ALTER TABLE reservations DROP COLUMN room;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'room' from table 'reservations' silently removes EXCLUDE constraint 'bookings_no_overlap'. Verify that the exclusion guarantee is no longer needed."
            ]
        );
    }

    #[test]
    fn constraint_spanning_two_columns_dropped_in_one_alter_table_is_reported_once() {
        let messages = messages_for_change(
            RuleId::Pgm025,
            BOOKINGS_WITH_NO_OVERLAP,
            "ALTER TABLE bookings DROP COLUMN room, DROP COLUMN during;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'room' from table 'bookings' silently removes EXCLUDE constraint 'bookings_no_overlap'. Verify that the exclusion guarantee is no longer needed."
            ]
        );
    }

    #[test]
    fn column_drop_as_the_only_statement_is_reported() {
        let messages = messages_for_change(
            RuleId::Pgm025,
            BOOKINGS_WITH_NO_OVERLAP,
            "ALTER TABLE bookings DROP COLUMN during;",
        );
        assert_eq!(
            messages,
            [
                "Dropping column 'during' from table 'bookings' silently removes EXCLUDE constraint 'bookings_no_overlap'. Verify that the exclusion guarantee is no longer needed."
            ]
        );
    }
}
