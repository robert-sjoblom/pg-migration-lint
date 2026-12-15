#![doc = include_str!("docs/pgm007.md")]

use crate::parser::ir::{AlterTableAction, IrNode, Located, TypeName};
use crate::rules::{Finding, LintContext, Rule, Severity, TableScope, alter_table_check};

pub(super) const DESCRIPTION: &str = "ALTER COLUMN TYPE on existing table causes table rewrite";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm007.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Critical;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    alter_table_check::check_alter_actions(
        statements,
        ctx,
        TableScope::ExcludeCreatedInChange,
        |at, action, stmt, ctx| {
            let AlterTableAction::AlterColumnType {
                column_name,
                new_type,
                old_type,
                using,
            } = action
            else {
                return vec![];
            };

            let table_key = at.name.relation();

            // Resolve old_type: prefer the one from the IR, fall back to catalog.
            let resolved_old_type = old_type.as_ref().or_else(|| {
                ctx.catalog_before
                    .get_table(table_key)
                    .and_then(|t| t.get_column(column_name))
                    .map(|c| &c.type_name)
            });

            let safety = match (using, resolved_old_type) {
                // An expression computes every row's new value, whatever
                // the two types are
                // (`verify/tests/rewrites/pgm007_using_expression_rewrite.sql`).
                (Some(_), _) => CastSafety::Unsafe,
                (None, Some(old)) => is_safe_cast(old, new_type),
                // Old type unknown: no cast can be shown to be safe, and
                // the message says the linter cannot tell.
                (None, None) => CastSafety::Unsafe,
            };

            let table = at.name.display_name();
            let old =
                resolved_old_type.map_or_else(|| "unknown".to_string(), |old| old.to_string());
            let (severity, message) = match (safety, using, resolved_old_type) {
                (CastSafety::Safe, _, _) => return vec![],
                (CastSafety::Info, _, _) => (
                    Severity::Info,
                    format!(
                        "Changing column type on existing table '{table}' \
                         ('{column_name}': {old} \u{2192} {new_type}) rewrites the entire \
                         table under an ACCESS EXCLUSIVE lock unless the session's TimeZone \
                         is UTC or another name for it, such as GMT. Then PostgreSQL keeps \
                         the table but still rebuilds every index on the column under that \
                         lock.",
                    ),
                ),
                (CastSafety::Unsafe, None, None) => (
                    rule.default_severity(),
                    format!(
                        "The linter cannot tell whether changing column type on existing \
                         table '{table}' ('{column_name}': unknown \u{2192} {new_type}) \
                         rewrites the table, because it does not know the column's current \
                         type. The change rewrites the entire table under an ACCESS \
                         EXCLUSIVE lock unless it is one of the safe casts, such as \
                         widening a varchar. For large tables, a rewrite causes extended \
                         downtime. Consider creating a new column, backfilling, and \
                         swapping instead.",
                    ),
                ),
                (CastSafety::Unsafe, _, _) => (
                    rule.default_severity(),
                    format!(
                        "Changing column type on existing table '{table}' \
                         ('{column_name}': {old} \u{2192} {new_type}){with_using} rewrites \
                         the entire table under an ACCESS EXCLUSIVE lock. For large tables, \
                         this causes extended downtime. Consider creating a new column, \
                         backfilling, and swapping instead.",
                        with_using = if using.is_some() {
                            " with a USING expression"
                        } else {
                            ""
                        },
                    ),
                ),
            };

            vec![Finding::new(
                rule.id(),
                severity,
                message,
                ctx.file,
                &stmt.span,
            )]
        },
    )
}

/// Result of checking whether a type cast is safe.
#[derive(Debug, PartialEq, Eq)]
pub enum CastSafety {
    /// No table rewrite needed — produce no finding.
    Safe,
    /// Rewrites the table or only the column's indexes, depending on the
    /// session's `TimeZone`. Produces an INFO finding
    /// (`verify/tests/rewrites/pgm007_timestamp_to_timestamptz.sql`).
    Info,
    /// Requires table rewrite — produce a CRITICAL finding.
    Unsafe,
}

/// Determine whether changing from `old` to `new` is a safe (binary-coercible)
/// cast, a cast reported as INFO, or an unsafe rewrite.
///
/// Safe casts (no finding):
/// - `varchar(N)` -> `varchar(M)` where M > N
/// - `varchar(N)` -> `text` (text has no modifiers)
/// - `numeric(P,S)` -> `numeric(P2,S)` where P2 > P and same scale
/// - `varbit(N)` -> `varbit(M)` where M > N
///
/// INFO casts:
/// - `timestamp` -> `timestamptz`, which rewrites the table or only the
///   column's indexes, depending on the session's `TimeZone`
///
/// Everything else: Unsafe.
pub fn is_safe_cast(old: &TypeName, new: &TypeName) -> CastSafety {
    let old_name = old.name.to_lowercase();
    let new_name = new.name.to_lowercase();

    // varchar/character varying widening or varchar -> text
    if is_varchar_type(&old_name) {
        if is_varchar_type(&new_name) {
            return check_widening_single_modifier(old, new);
        }
        if new_name == "text" {
            // varchar(N) -> text is always safe (removes length limit)
            return CastSafety::Safe;
        }
    }

    // numeric/decimal precision widening (same scale)
    if is_numeric_type(&old_name) && is_numeric_type(&new_name) {
        return check_numeric_widening(old, new);
    }

    // varbit widening
    if is_varbit_type(&old_name) && is_varbit_type(&new_name) {
        return check_widening_single_modifier(old, new);
    }

    // timestamp -> timestamptz
    if is_timestamp_type(&old_name) && is_timestamptz_type(&new_name) {
        return CastSafety::Info;
    }

    CastSafety::Unsafe
}

/// Check if a type name is a varchar variant.
fn is_varchar_type(name: &str) -> bool {
    matches!(name, "varchar" | "character varying")
}

/// Check if a type name is a numeric variant.
fn is_numeric_type(name: &str) -> bool {
    matches!(name, "numeric" | "decimal")
}

/// Check if a type name is a varbit variant.
fn is_varbit_type(name: &str) -> bool {
    matches!(name, "varbit" | "bit varying")
}

/// Check if a type name is timestamp (without timezone).
fn is_timestamp_type(name: &str) -> bool {
    matches!(name, "timestamp" | "timestamp without time zone")
}

/// Check if a type name is timestamptz (with timezone).
fn is_timestamptz_type(name: &str) -> bool {
    matches!(name, "timestamptz" | "timestamp with time zone")
}

/// For types with a single modifier (e.g., varchar(N), varbit(N)):
/// check if new modifier >= old modifier.
fn check_widening_single_modifier(old: &TypeName, new: &TypeName) -> CastSafety {
    match (old.modifiers.first(), new.modifiers.first()) {
        (Some(&old_m), Some(&new_m)) => {
            if new_m >= old_m {
                CastSafety::Safe
            } else {
                CastSafety::Unsafe
            }
        }
        // Old has modifier, new does not (unbounded) — safe (widening)
        (Some(_), None) => CastSafety::Safe,
        // Old has no modifier, new has one — could be narrowing, unsafe
        (None, Some(_)) => CastSafety::Unsafe,
        // Neither has modifiers — same type effectively
        (None, None) => CastSafety::Safe,
    }
}

/// Normalize numeric modifiers: `numeric(P)` is equivalent to `numeric(P, 0)`.
fn normalize_numeric_modifiers(mods: &[i64]) -> (i64, i64) {
    match mods {
        [p, s] => (*p, *s),
        [p] => (*p, 0),
        _ => (-1, -1), // sentinel for unmodified or unexpected
    }
}

/// Check numeric(P,S) -> numeric(P2,S) widening.
/// Safe if: P2 >= P and scale is the same.
fn check_numeric_widening(old: &TypeName, new: &TypeName) -> CastSafety {
    match (old.modifiers.as_slice(), new.modifiers.as_slice()) {
        // Both unmodified (bare `numeric`) — no-op
        ([], []) => CastSafety::Safe,
        // Constrained -> unconstrained is widening (safe)
        (_, []) => CastSafety::Safe,
        // Unconstrained -> constrained is potentially narrowing
        ([], _) => CastSafety::Unsafe,
        // Both have modifiers — normalize and compare
        (old_mods, new_mods) => {
            let (old_p, old_s) = normalize_numeric_modifiers(old_mods);
            let (new_p, new_s) = normalize_numeric_modifiers(new_mods);
            if new_p >= old_p && new_s == old_s {
                CastSafety::Safe
            } else {
                CastSafety::Unsafe
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use crate::catalog::builder::{CatalogBuilder, rel};
    use crate::parser::ir::*;
    use crate::parser::pg_query::parse_sql;
    use crate::rules::RuleId;
    use crate::rules::test_helpers::{
        catalog_from_sql, findings_for_change, lint_ctx, located, messages_for_change, normalized,
    };
    use rstest::rstest;

    #[rstest]
    #[case::varchar_widening_safe("varchar", &[50], "varchar", &[100], CastSafety::Safe)]
    #[case::varchar_to_text_safe("varchar", &[50], "text", &[], CastSafety::Safe)]
    #[case::varchar_narrowing_unsafe("varchar", &[100], "varchar", &[50], CastSafety::Unsafe)]
    #[case::text_to_varchar_unsafe("text", &[], "varchar", &[100], CastSafety::Unsafe)]
    #[case::numeric_widening_same_scale_safe("numeric", &[10, 2], "numeric", &[12, 2], CastSafety::Safe)]
    #[case::numeric_precision_only_to_precision_scale_safe("numeric", &[10], "numeric", &[12, 0], CastSafety::Safe)]
    #[case::numeric_precision_scale_to_precision_only_safe("numeric", &[10, 0], "numeric", &[12], CastSafety::Safe)]
    #[case::numeric_identity_after_normalization("numeric", &[10], "numeric", &[10, 0], CastSafety::Safe)]
    #[case::numeric_narrowing_single_modifier_unsafe("numeric", &[10], "numeric", &[8], CastSafety::Unsafe)]
    #[case::numeric_scale_change_via_normalization_unsafe("numeric", &[10], "numeric", &[10, 2], CastSafety::Unsafe)]
    #[case::numeric_bare_to_bare_safe("numeric", &[], "numeric", &[], CastSafety::Safe)]
    #[case::numeric_bare_to_constrained_unsafe("numeric", &[], "numeric", &[10], CastSafety::Unsafe)]
    #[case::numeric_constrained_to_bare_safe("numeric", &[10, 2], "numeric", &[], CastSafety::Safe)]
    #[case::numeric_scale_change_unsafe("numeric", &[10, 2], "numeric", &[10, 4], CastSafety::Unsafe)]
    #[case::numeric_to_text_unsafe("numeric", &[10, 2], "text", &[], CastSafety::Unsafe)]
    #[case::text_to_numeric_unsafe("text", &[], "numeric", &[10, 2], CastSafety::Unsafe)]
    #[case::decimal_widening_safe("decimal", &[10, 2], "decimal", &[14, 2], CastSafety::Safe)]
    #[case::decimal_to_numeric_widening_safe("decimal", &[10, 2], "numeric", &[14, 2], CastSafety::Safe)]
    #[case::decimal_to_text_unsafe("decimal", &[10, 2], "text", &[], CastSafety::Unsafe)]
    // numeric with weird modifiers (sentinel path)
    #[case::numeric_weird_modifiers_to_numeric_1_1_unsafe("numeric", &[1, 2, 3], "numeric", &[1, 1], CastSafety::Unsafe)]
    #[case::int_to_bigint_unsafe("integer", &[], "bigint", &[], CastSafety::Unsafe)]
    #[case::totally_different_types_unsafe("integer", &[], "text", &[], CastSafety::Unsafe)]
    #[case::timestamp_to_timestamptz_info("timestamp", &[], "timestamptz", &[], CastSafety::Info)]
    #[case::timestamp_without_tz_to_timestamptz_info("timestamp without time zone", &[], "timestamp with time zone", &[], CastSafety::Info)]
    #[case::timestamptz_to_timestamp_unsafe("timestamptz", &[], "timestamp", &[], CastSafety::Unsafe)]
    #[case::timestamp_to_text_unsafe("timestamp", &[], "text", &[], CastSafety::Unsafe)]
    #[case::text_to_timestamptz_unsafe("text", &[], "timestamptz", &[], CastSafety::Unsafe)]
    #[case::integer_is_not_timestamp_type("integer", &[], "timestamptz", &[], CastSafety::Unsafe)]
    #[case::timestamp_to_integer_not_timestamptz("timestamp", &[], "integer", &[], CastSafety::Unsafe)]
    #[case::bit_widening_unsafe("bit", &[8], "bit", &[16], CastSafety::Unsafe)]
    #[case::bit_narrowing_unsafe("bit", &[16], "bit", &[8], CastSafety::Unsafe)]
    #[case::bit_to_varbit_unsafe("bit", &[8], "varbit", &[16], CastSafety::Unsafe)]
    #[case::varbit_to_bit_unsafe("varbit", &[16], "bit", &[8], CastSafety::Unsafe)]
    #[case::varbit_widening_safe("varbit", &[8], "varbit", &[16], CastSafety::Safe)]
    #[case::bit_varying_widening_safe("bit varying", &[8], "bit varying", &[16], CastSafety::Safe)]
    #[case::varbit_narrowing_unsafe("varbit", &[16], "varbit", &[8], CastSafety::Unsafe)]
    #[case::varbit_to_text_unsafe("varbit", &[8], "text", &[], CastSafety::Unsafe)]
    #[case::text_to_varbit_unsafe("text", &[], "varbit", &[16], CastSafety::Unsafe)]
    fn test_is_safe_cast(
        #[case] old_name: &str,
        #[case] old_mods: &[i64],
        #[case] new_name: &str,
        #[case] new_mods: &[i64],
        #[case] expected: CastSafety,
    ) {
        let old = TypeName::with_modifiers(old_name, old_mods.to_vec());
        let new = TypeName::with_modifiers(new_name, new_mods.to_vec());
        assert_eq!(is_safe_cast(&old, &new), expected);
    }

    fn pgm007_findings(existing_schema: &str, sql: &str) -> Vec<Finding> {
        let before = catalog_from_sql(existing_schema);
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");
        RuleId::Pgm007.check(&normalized(parse_sql(sql)), &ctx)
    }

    #[rstest]
    #[case::safe_pair(
        "code varchar(10)",
        "code TYPE text USING upper(code)",
        "varchar(10) \u{2192} text"
    )]
    #[case::widening(
        "code varchar(10)",
        "code TYPE varchar(20) USING trim(code)",
        "varchar(10) \u{2192} varchar(20)"
    )]
    #[case::info_pair(
        "code timestamp",
        "code TYPE timestamptz USING code AT TIME ZONE 'UTC'",
        "timestamp \u{2192} timestamptz"
    )]
    #[case::rewriting_pair("code text", "code TYPE int USING length(code)", "text \u{2192} int4")]
    fn using_expression_is_critical_whatever_the_types(
        #[case] existing_column: &str,
        #[case] alter_column: &str,
        #[case] types_in_message: &str,
    ) {
        let findings = pgm007_findings(
            &format!("CREATE TABLE orders (id bigint, {existing_column});"),
            &format!("ALTER TABLE orders ALTER COLUMN {alter_column};"),
        );

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Critical);
        assert!(
            findings[0].message.starts_with(&format!(
                "Changing column type on existing table 'orders' ('code': {types_in_message}) \
                 with a USING expression rewrites the entire table"
            )),
            "got {}",
            findings[0].message
        );
    }

    #[test]
    fn timestamp_to_timestamptz_message_names_the_time_zone_and_the_index_rebuild() {
        let findings = pgm007_findings(
            "CREATE TABLE orders (id bigint, code timestamp);",
            "ALTER TABLE orders ALTER COLUMN code TYPE timestamptz;",
        );

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Info);
        assert_eq!(
            findings[0].message,
            "Changing column type on existing table 'orders' ('code': timestamp \u{2192} \
             timestamptz) rewrites the entire table under an ACCESS EXCLUSIVE lock unless \
             the session's TimeZone is UTC or another name for it, such as GMT. Then \
             PostgreSQL keeps the table but still rebuilds every index on the column under \
             that lock."
        );
    }

    #[test]
    fn rewriting_cast_message_advises_the_swap_and_names_no_time_zone() {
        let findings = pgm007_findings(
            "CREATE TABLE orders (id bigint, code text);",
            "ALTER TABLE orders ALTER COLUMN code TYPE int;",
        );

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Critical);
        assert!(
            findings[0]
                .message
                .ends_with("Consider creating a new column, backfilling, and swapping instead."),
            "got {}",
            findings[0].message
        );
        assert!(
            !findings[0].message.contains("TimeZone"),
            "got {}",
            findings[0].message
        );
    }

    #[rstest]
    #[case::the_column("code TYPE text USING code")]
    #[case::the_column_in_parentheses("code TYPE text USING (code)")]
    #[case::the_column_qualified_by_its_table("code TYPE text USING orders.code")]
    #[case::the_column_cast_to_the_new_type("code TYPE text USING code::text")]
    fn using_that_is_just_the_column_is_judged_by_the_types_alone(#[case] alter_column: &str) {
        let findings = pgm007_findings(
            "CREATE TABLE orders (id bigint, code varchar(10));",
            &format!("ALTER TABLE orders ALTER COLUMN {alter_column};"),
        );
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn rewriting_type_change_without_using_keeps_the_plain_message() {
        let findings = pgm007_findings(
            "CREATE TABLE orders (id bigint, code int);",
            "ALTER TABLE orders ALTER COLUMN code TYPE bigint;",
        );

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert!(
            findings[0].message.starts_with(
                "Changing column type on existing table 'orders' ('code': int4 \u{2192} int8) \
                 rewrites the entire table"
            ),
            "got {}",
            findings[0].message
        );
    }

    #[rstest]
    #[case::normalize_numeric_modifiers_empty(&[], (-1, -1))]
    #[case::normalize_numeric_modifiers_single(&[10], (10, 0))]
    #[case::normalize_numeric_modifiers_double(&[10, 2], (10, 2))]
    #[case::normalize_numeric_modifiers_triple_falls_to_sentinel(&[1, 2, 3], (-1, -1))]
    fn test_normalize_numeric_modifiers(#[case] input: &[i64], #[case] expected: (i64, i64)) {
        assert_eq!(normalize_numeric_modifiers(input), expected);
    }

    #[rstest]
    #[case::varbit_positive(is_varbit_type, "varbit", true)]
    #[case::bit_varying_positive(is_varbit_type, "bit varying", true)]
    #[case::bit_not_varbit(is_varbit_type, "bit", false)]
    #[case::text_not_varbit(is_varbit_type, "text", false)]
    #[case::varchar_not_varbit(is_varbit_type, "varchar", false)]
    #[case::timestamp_positive(is_timestamp_type, "timestamp", true)]
    #[case::timestamp_without_tz_positive(is_timestamp_type, "timestamp without time zone", true)]
    #[case::timestamptz_not_timestamp(is_timestamp_type, "timestamptz", false)]
    #[case::timestamp_with_tz_not_timestamp(is_timestamp_type, "timestamp with time zone", false)]
    #[case::integer_not_timestamp(is_timestamp_type, "integer", false)]
    #[case::text_not_timestamp(is_timestamp_type, "text", false)]
    #[case::timestamptz_positive(is_timestamptz_type, "timestamptz", true)]
    #[case::timestamp_with_tz_positive(is_timestamptz_type, "timestamp with time zone", true)]
    #[case::timestamp_not_timestamptz(is_timestamptz_type, "timestamp", false)]
    #[case::timestamp_without_tz_not_timestamptz(
        is_timestamptz_type,
        "timestamp without time zone",
        false
    )]
    #[case::integer_not_timestamptz(is_timestamptz_type, "integer", false)]
    #[case::text_not_timestamptz(is_timestamptz_type, "text", false)]
    fn test_type_classifier(
        #[case] classifier: fn(&str) -> bool,
        #[case] input: &str,
        #[case] expected: bool,
    ) {
        assert_eq!(classifier(input), expected);
    }

    #[test]
    fn test_varchar_widening_no_finding() {
        let before = CatalogBuilder::new()
            .table("users", |t| {
                t.column("name", "varchar", false).pk(&["name"]);
                // Need to set the column type with modifiers.
                // The builder uses TypeName::simple, so we need direct manipulation.
            })
            .build();
        // Override the column type with modifiers via a custom approach.
        // Since the builder doesn't support modifiers, we build directly.
        let mut before_with_mods = before.clone();
        before_with_mods.update_table(&rel("users"), |table| {
            if let Some(col) = table.get_column_mut("name") {
                col.type_name = TypeName::with_modifiers("varchar", vec![50]);
            }
        });

        let after = before_with_mods.clone();
        lint_ctx!(ctx, &before_with_mods, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("users"),
            actions: vec![AlterTableAction::AlterColumnType {
                column_name: "name".to_string(),
                new_type: TypeName::with_modifiers("varchar", vec![100]),
                old_type: None,
                using: None,
            }],
        }))];

        let findings = RuleId::Pgm007.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_varchar_widening_with_old_type_directive_in_ir() {
        // Test when old_type is provided in the IR node (not from catalog)
        let before = CatalogBuilder::new()
            .table("users", |t| {
                t.column("name", "varchar", false).pk(&["name"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("users"),
            actions: vec![AlterTableAction::AlterColumnType {
                column_name: "name".to_string(),
                new_type: TypeName::with_modifiers("varchar", vec![100]),
                old_type: Some(TypeName::with_modifiers("varchar", vec![50])),
                using: None,
            }],
        }))];

        let findings = RuleId::Pgm007.check(&stmts, &ctx);
        assert!(
            findings.is_empty(),
            "Widening varchar should be safe even when old_type is provided"
        );
    }

    #[test]
    fn test_alter_column_type_column_not_in_catalog() {
        // Column doesn't exist in catalog — should assume unsafe
        let before = CatalogBuilder::new()
            .table("users", |t| {
                t.column("id", "integer", false).pk(&["id"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("users"),
            actions: vec![AlterTableAction::AlterColumnType {
                column_name: "nonexistent".to_string(),
                new_type: TypeName::simple("text"),
                old_type: None,
                using: None,
            }],
        }))];

        let findings = RuleId::Pgm007.check(&stmts, &ctx);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].severity, Severity::Critical);
    }

    #[rstest]
    #[case::a_table_the_history_never_creates(
        "CREATE TABLE other (id bigint);",
        " The linter has not seen 'orders' created in the migration history: \
         it assumes the table exists and knows nothing else about it."
    )]
    #[case::a_column_the_catalog_does_not_have("CREATE TABLE orders (id bigint);", "")]
    fn a_type_change_from_an_unknown_type_says_the_linter_cannot_tell_whether_it_rewrites(
        #[case] history: &str,
        #[case] unseen_note: &str,
    ) {
        let findings = findings_for_change(
            RuleId::Pgm007,
            history,
            "ALTER TABLE orders ALTER COLUMN note TYPE varchar(200);",
        );

        let reported: Vec<(Severity, String)> = findings
            .into_iter()
            .map(|finding| (finding.severity, finding.message))
            .collect();
        assert_eq!(
            reported,
            [(
                Severity::Critical,
                format!(
                    "The linter cannot tell whether changing column type on existing table \
                     'orders' ('note': unknown \u{2192} varchar(200)) rewrites the table, \
                     because it does not know the column's current type. The change rewrites \
                     the entire table under an ACCESS EXCLUSIVE lock unless it is one of the \
                     safe casts, such as widening a varchar. For large tables, a rewrite \
                     causes extended downtime. Consider creating a new column, backfilling, \
                     and swapping instead.{unseen_note}"
                )
            )]
        );
    }

    #[test]
    fn a_using_expression_on_a_column_of_unknown_type_is_reported_as_a_rewrite() {
        let messages = messages_for_change(
            RuleId::Pgm007,
            "CREATE TABLE orders (id bigint);",
            "ALTER TABLE orders ALTER COLUMN note TYPE text USING upper(note);",
        );

        assert_eq!(
            messages,
            [
                "Changing column type on existing table 'orders' ('note': unknown \u{2192} text) \
              with a USING expression rewrites the entire table under an ACCESS EXCLUSIVE \
              lock. For large tables, this causes extended downtime. Consider creating a \
              new column, backfilling, and swapping instead."
            ]
        );
    }

    #[test]
    fn test_int_to_bigint_fires_critical() {
        let before = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("amount", "integer", false).pk(&["amount"]);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::AlterColumnType {
                column_name: "amount".to_string(),
                new_type: TypeName::simple("bigint"),
                old_type: None,
                using: None,
            }],
        }))];

        let findings = RuleId::Pgm007.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_timestamp_to_timestamptz_fires_info() {
        let before = CatalogBuilder::new()
            .table("events", |t| {
                t.column("created_at", "timestamp", true);
            })
            .build();
        let after = before.clone();
        lint_ctx!(ctx, &before, &after, "migrations/002.sql");

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("events"),
            actions: vec![AlterTableAction::AlterColumnType {
                column_name: "created_at".to_string(),
                new_type: TypeName::simple("timestamptz"),
                old_type: None,
                using: None,
            }],
        }))];

        let findings = RuleId::Pgm007.check(&stmts, &ctx);
        insta::assert_yaml_snapshot!(findings);
    }

    #[test]
    fn test_new_table_no_finding() {
        let before = Catalog::new();
        let after = CatalogBuilder::new()
            .table("orders", |t| {
                t.column("amount", "bigint", false);
            })
            .build();
        lint_ctx!(ctx, &before, &after, "migrations/001.sql", created: ["orders"]);

        let stmts = vec![located(IrNode::AlterTable(AlterTable {
            only: false,
            name: QualifiedName::unqualified("orders"),
            actions: vec![AlterTableAction::AlterColumnType {
                column_name: "amount".to_string(),
                new_type: TypeName::simple("bigint"),
                old_type: None,
                using: None,
            }],
        }))];

        let findings = RuleId::Pgm007.check(&stmts, &ctx);
        assert!(findings.is_empty());
    }
}
