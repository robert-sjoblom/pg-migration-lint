//! Shared column type checking logic for rules that flag specific column types.
//!
//! Used by PGM101-104, PGM106, PGM108 and PGM109, which all follow the same
//! pattern: flag columns whose type matches a predicate, across `CreateTable`,
//! `AddColumn`, and `AlterColumnType`.

use crate::Rule;
use crate::message::Message;
use crate::names::ResolvedName;
use crate::parser::ir::{AlterTableAction, IrNode, Located, TypeName};
use crate::rules::{Finding, LintContext};

/// Check all columns in CREATE TABLE and ALTER TABLE statements against a type predicate.
///
/// For each column whose type matches `predicate`, a finding is emitted with a message
/// produced by `message_fn(column_name, table_name, type_name)`.
pub fn check_column_types(
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
    rule: impl Rule,
    predicate: impl Fn(&TypeName) -> bool,
    message_fn: impl Fn(&str, &ResolvedName, &TypeName) -> Message,
) -> Vec<Finding> {
    let mut findings = Vec::new();

    for stmt in statements {
        match &stmt.node {
            IrNode::CreateTable(ct) => {
                for col in &ct.columns {
                    if predicate(&col.type_name) {
                        findings.push(Finding::new(
                            rule.id(),
                            rule.default_severity(),
                            message_fn(&col.name, &ct.name, &col.type_name),
                            ctx.file,
                            &stmt.span,
                        ));
                    }
                }
            }
            IrNode::AlterTable(at) => {
                for action in &at.actions {
                    match action {
                        AlterTableAction::AddColumn(col) if predicate(&col.type_name) => {
                            findings.push(Finding::new(
                                rule.id(),
                                rule.default_severity(),
                                message_fn(&col.name, &at.name, &col.type_name),
                                ctx.file,
                                &stmt.span,
                            ));
                        }
                        AlterTableAction::AlterColumnType {
                            column_name,
                            new_type,
                            ..
                        } if predicate(new_type) => {
                            findings.push(Finding::new(
                                rule.id(),
                                rule.default_severity(),
                                message_fn(column_name, &at.name, new_type),
                                ctx.file,
                                &stmt.span,
                            ));
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    findings
}

#[cfg(test)]
mod tests {
    use crate::rules::RuleId;
    use crate::rules::test_helpers::messages_for_change;
    use rstest::rstest;

    #[rstest]
    #[case::timestamp(RuleId::Pgm101, "timestamp")]
    #[case::timestamp_0(RuleId::Pgm102, "timestamptz(0)")]
    #[case::char_n(RuleId::Pgm103, "char(3)")]
    #[case::money(RuleId::Pgm104, "money")]
    #[case::json(RuleId::Pgm106, "json")]
    #[case::varchar_n(RuleId::Pgm108, "varchar(20)")]
    #[case::double_precision(RuleId::Pgm109, "double precision")]
    fn array_column_is_reported_with_the_message_of_its_element_type(
        #[case] rule: RuleId,
        #[case] element_type: &str,
        #[values("[]", "[][]", " ARRAY")] array_suffix: &str,
    ) {
        let change = |column_type: &str| {
            format!(
                "CREATE TABLE events (id bigint PRIMARY KEY, seen {column_type});
                 ALTER TABLE events ADD COLUMN noted {column_type};
                 ALTER TABLE events ALTER COLUMN noted TYPE {column_type};"
            )
        };

        let of_the_array =
            messages_for_change(rule, "", &change(&format!("{element_type}{array_suffix}")));

        assert_eq!(of_the_array.len(), 3, "{of_the_array:?}");
        assert_eq!(
            of_the_array,
            messages_for_change(rule, "", &change(element_type))
        );
    }
}
