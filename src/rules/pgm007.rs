#![doc = include_str!("docs/pgm007.md")]

use crate::catalog::Catalog;
use crate::catalog::replay::without_constraints_dropped_by;
use crate::message::{Message, finding_message};
use crate::parser::ir::{AlterTable, AlterTableAction, IrNode, Located, TypeName};
use crate::rules::listing::listed_quoted;
use crate::rules::{Finding, LintContext, Rule, Severity, TableScope, alter_table_check};

pub(super) const DESCRIPTION: &str = "ALTER COLUMN TYPE on existing table causes table rewrite";

pub(super) const EXPLAIN: &str = include_str!("docs/pgm007.md");

pub(super) const DEFAULT_SEVERITY: Severity = Severity::Critical;

pub(super) fn check(
    rule: impl Rule,
    statements: &[Located<IrNode>],
    ctx: &LintContext<'_>,
) -> Vec<Finding> {
    alter_table_check::check_alter_actions_with_state_before(
        statements,
        ctx,
        TableScope::ExcludeCreatedInChange,
        changes_column_type,
        |state_before_statement, at, action, stmt, ctx| {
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

            // The column as the unit's earlier statements leave it: renamed,
            // retyped, dropped or added again.
            let resolved_old_type = old_type.as_ref().or_else(|| {
                state_before_statement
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
                (CastSafety::DependsOnTimeZone, _, _) => {
                    let rebuilt = RebuiltAtUtc::of(state_before_statement, at, column_name);
                    (
                        rebuilt.severity(),
                        finding_message!(
                            "Changing column type on existing table '{table}' \
                             ('{column_name}': {old} \u{2192} {new_type}) {effect}",
                            table,
                            column_name,
                            old,
                            new_type,
                            effect = rebuilt.effect()
                        ),
                    )
                }
                (CastSafety::RewritesForTimestamptzPrecision, _, _) => (
                    rule.default_severity(),
                    finding_message!(
                        "Changing column type on existing table '{table}' \
                         ('{column_name}': {old} \u{2192} {new_type}) rewrites the entire \
                         table under an ACCESS EXCLUSIVE lock in every time zone, because \
                         the new precision is below 6. With timestamptz without a precision, \
                         or timestamptz(6), PostgreSQL keeps the table when the session's \
                         TimeZone is UTC and rebuilds only the indexes on the column.",
                        table,
                        column_name,
                        old,
                        new_type
                    ),
                ),
                (CastSafety::Unsafe, None, None) => (
                    rule.default_severity(),
                    finding_message!(
                        "The linter cannot tell whether changing column type on existing \
                         table '{table}' ('{column_name}': unknown \u{2192} {new_type}) \
                         rewrites the table, because it does not know the column's current \
                         type. The change rewrites the entire table under an ACCESS \
                         EXCLUSIVE lock unless it is one of the safe casts, such as \
                         widening a varchar. For large tables, a rewrite causes extended \
                         downtime. Consider creating a new column, backfilling, and \
                         swapping instead.",
                        table,
                        column_name,
                        new_type
                    ),
                ),
                (CastSafety::Unsafe, _, _) => (
                    rule.default_severity(),
                    finding_message!(
                        "Changing column type on existing table '{table}' \
                         ('{column_name}': {old} \u{2192} {new_type}){with_using} rewrites \
                         the entire table under an ACCESS EXCLUSIVE lock. For large tables, \
                         this causes extended downtime. Consider creating a new column, \
                         backfilling, and swapping instead.",
                        table,
                        column_name,
                        old,
                        new_type,
                        with_using = if using.is_some() {
                            " with a USING expression"
                        } else {
                            ""
                        }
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

/// True for an `ALTER COLUMN ... TYPE`, which is judged by the column's
/// type and indexes as they are when the statement runs.
fn changes_column_type(action: &AlterTableAction) -> bool {
    matches!(action, AlterTableAction::AlterColumnType { .. })
}

/// What a `timestamp` to `timestamptz` change still rebuilds when the
/// session's `TimeZone` is UTC and the table is kept
/// (`verify/tests/rewrites/pgm007_timestamp_to_timestamptz_indexes.sql`).
#[derive(Debug, PartialEq, Eq)]
enum RebuiltAtUtc {
    /// No index the catalog knows has the column in its key or `WHERE`.
    Nothing,
    /// The names of the indexes with the column in their key or `WHERE`:
    /// the altered table's in catalog order, then its partitions'. Never
    /// empty.
    Indexes(Vec<String>),
}

impl RebuiltAtUtc {
    /// What `at` rebuilds when it changes the type of `column`, in the
    /// catalog just before it: the indexes of the altered table, then those
    /// of every table below it in its partition hierarchy, as only the
    /// indexes created on a partition itself are recorded there. The index
    /// of a constraint that `at` drops by name is dropped, not rebuilt,
    /// wherever in the statement the `DROP CONSTRAINT` is written.
    fn of(state_before_statement: &Catalog, at: &AlterTable, column: &str) -> Self {
        let altered_key = at.name.relation();
        let altered = state_before_statement
            .get_table(altered_key)
            .map(|table| without_constraints_dropped_by(table, at));
        // A partial index has only the text of its WHERE, so a function or
        // type there that is spelled like the column counts as the column.
        let indexes: Vec<String> = altered
            .iter()
            .chain(state_before_statement.partition_descendants(altered_key))
            .flat_map(|table| table.names_of_indexes_with_column_in_key_or_predicate(column))
            .map(str::to_string)
            .collect();
        if indexes.is_empty() {
            Self::Nothing
        } else {
            Self::Indexes(indexes)
        }
    }

    fn severity(&self) -> Severity {
        match self {
            Self::Nothing => Severity::Info,
            Self::Indexes(_) => Severity::Major,
        }
    }

    /// The rest of the finding's message, after the table, column and types.
    fn effect(&self) -> Message {
        match self {
            Self::Nothing => finding_message!(
                "rewrites the entire table under an ACCESS EXCLUSIVE lock unless \
                              the session's TimeZone is UTC or another name for it, such as \
                              GMT. Then PostgreSQL rewrites nothing, as the linter knows of no \
                              index it would have to rebuild."
            ),
            Self::Indexes(names) => finding_message!(
                "rebuilds {noun} {indexes} under an ACCESS EXCLUSIVE lock, also when the \
                 session's TimeZone is UTC or another name for it, such as GMT. With a time \
                 zone that has rules of its own, such as Europe/Stockholm, PostgreSQL \
                 rewrites the entire table as well.",
                noun = if names.len() == 1 { "index" } else { "indexes" },
                indexes = listed_quoted(names)
            ),
        }
    }
}

/// Result of checking whether a type cast is safe.
#[derive(Debug, PartialEq, Eq)]
pub enum CastSafety {
    /// No table rewrite needed — produce no finding.
    Safe,
    /// Rewrites the table or only the indexes on the column, depending on
    /// the session's `TimeZone`
    /// (`verify/tests/rewrites/pgm007_timestamp_to_timestamptz.sql`): a
    /// `timestamp` to `timestamptz` change whose new type keeps microseconds
    /// (`verify/tests/rewrites/pgm007_timestamp_to_timestamptz_precision.sql`).
    /// Produces a MAJOR finding when the column is indexed and an INFO
    /// finding when it is not ([`RebuiltAtUtc`]).
    DependsOnTimeZone,
    /// A `timestamp` to `timestamptz` change whose new precision is below 6.
    /// It rewrites the table whatever the session's `TimeZone` is
    /// (`verify/tests/rewrites/pgm007_timestamp_to_timestamptz_precision.sql`).
    /// Produces a CRITICAL finding that names the precision as the cause.
    RewritesForTimestamptzPrecision,
    /// Requires table rewrite — produce a CRITICAL finding.
    Unsafe,
}

/// Determine whether changing from `old` to `new` is a safe (binary-coercible)
/// cast, a cast whose effect depends on the session's `TimeZone`, or an
/// unsafe rewrite.
///
/// Safe casts (no finding):
/// - `varchar(N)` -> `varchar(M)` where M > N
/// - `varchar(N)` -> `text` (text has no modifiers)
/// - `numeric(P,S)` -> `numeric(P2,S)` where P2 > P and same scale
/// - `varbit(N)` -> `varbit(M)` where M > N
///
/// Depends on the session's `TimeZone`:
/// - `timestamp(P)` -> `timestamptz` or `timestamptz(6)`, whatever P is,
///   which rewrites the table or only the indexes on the column
///
/// Rewrites the table in every time zone, with a finding of its own:
/// - `timestamp(P)` -> `timestamptz(Q)` with Q below 6
///
/// Everything else: Unsafe.
///
/// The list above is for scalar types. When either type is an array, the
/// change is safe only to the same array type, or to it without the
/// element type's length or precision. `varchar(10)[]` to `varchar(20)[]`,
/// `varchar(20)[]` to `text[]` and `timestamp[]` to `timestamptz[]` at UTC
/// all rewrite the table
/// (`verify/tests/rewrites/pgm007_array_type_rewrite.sql`).
pub fn is_safe_cast(old: &TypeName, new: &TypeName) -> CastSafety {
    if old.is_array || new.is_array {
        return if array_type_change_keeps_the_table(old, new) {
            CastSafety::Safe
        } else {
            CastSafety::Unsafe
        };
    }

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

    if is_timestamp_type(&old_name) && is_timestamptz_type(&new_name) {
        return if keeps_microseconds(new) {
            CastSafety::DependsOnTimeZone
        } else {
            CastSafety::RewritesForTimestamptzPrecision
        };
    }

    CastSafety::Unsafe
}

/// PostgreSQL keeps the table when the array type stays the same, and when
/// only the element type's length or precision is taken off, as in
/// `numeric(12,2)[]` to `numeric[]`. `numeric(P)[]` and `numeric(P,0)[]` are
/// one type written two ways. Two written types that can be different
/// types, such as `s2.label[]` and `label[]`, are not the same type here.
fn array_type_change_keeps_the_table(old: &TypeName, new: &TypeName) -> bool {
    let same_numeric_precision_and_scale = is_numeric_type(&old.name)
        && !old.modifiers.is_empty()
        && !new.modifiers.is_empty()
        && normalize_numeric_modifiers(&old.modifiers)
            == normalize_numeric_modifiers(&new.modifiers);

    old.is_array
        && new.is_array
        && old.written.names_the_same_type_as(&new.written)
        && (new.written.has_no_modifiers()
            || old.written.has_the_same_modifiers_as(&new.written)
            || same_numeric_precision_and_scale)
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

/// True when a `timestamp` or `timestamptz` type stores every microsecond:
/// it has no precision, or precision 6. PostgreSQL reduces a higher
/// precision to 6.
fn keeps_microseconds(timestamp_type: &TypeName) -> bool {
    timestamp_type
        .modifiers
        .first()
        .is_none_or(|&precision| precision >= MICROSECOND_PRECISION)
}

const MICROSECOND_PRECISION: i64 = 6;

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
    #[case::timestamp_to_timestamptz_depends_on_time_zone("timestamp", &[], "timestamptz", &[], CastSafety::DependsOnTimeZone)]
    #[case::timestamp_without_tz_to_timestamptz_depends_on_time_zone("timestamp without time zone", &[], "timestamp with time zone", &[], CastSafety::DependsOnTimeZone)]
    #[case::timestamp_to_timestamptz_7_is_reduced_to_6("timestamp", &[], "timestamptz", &[7], CastSafety::DependsOnTimeZone)]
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

    #[rstest]
    fn timestamp_to_timestamptz_depends_on_time_zone_when_the_new_type_keeps_microseconds(
        #[values("timestamp", "timestamp without time zone")] old_name: &str,
        #[values(&[], &[0], &[3], &[4], &[5], &[6])] old_precision: &[i64],
        #[values("timestamptz", "timestamp with time zone")] new_name: &str,
        #[values(&[], &[6])] new_precision: &[i64],
    ) {
        let old = TypeName::with_modifiers(old_name, old_precision.to_vec());
        let new = TypeName::with_modifiers(new_name, new_precision.to_vec());
        assert_eq!(is_safe_cast(&old, &new), CastSafety::DependsOnTimeZone);
    }

    #[rstest]
    fn timestamp_to_timestamptz_rewrites_for_precision_when_the_new_precision_is_below_6(
        #[values("timestamp", "timestamp without time zone")] old_name: &str,
        #[values(&[], &[0], &[3], &[4], &[5], &[6])] old_precision: &[i64],
        #[values("timestamptz", "timestamp with time zone")] new_name: &str,
        #[values(&[0], &[1], &[2], &[3], &[4], &[5])] new_precision: &[i64],
    ) {
        let old = TypeName::with_modifiers(old_name, old_precision.to_vec());
        let new = TypeName::with_modifiers(new_name, new_precision.to_vec());
        assert_eq!(
            is_safe_cast(&old, &new),
            CastSafety::RewritesForTimestamptzPrecision
        );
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
            findings[0].message.as_str().starts_with(&format!(
                "Changing column type on existing table 'orders' ('code': {types_in_message}) \
                 with a USING expression rewrites the entire table"
            )),
            "got {}",
            findings[0].message.as_str()
        );
    }

    #[rstest]
    #[case::element_widening(
        "tags varchar(10)[]",
        "tags TYPE varchar(20)[]",
        "varchar(10)[] \u{2192} varchar(20)[]"
    )]
    #[case::varchar_array_to_text_array(
        "tags varchar(10)[]",
        "tags TYPE text[]",
        "varchar(10)[] \u{2192} text[]"
    )]
    #[case::array_keyword_syntax(
        "tags varchar(10) ARRAY",
        "tags TYPE varchar(20) ARRAY",
        "varchar(10)[] \u{2192} varchar(20)[]"
    )]
    #[case::numeric_element_widening(
        "tags numeric(10,2)[]",
        "tags TYPE numeric(12,2)[]",
        "numeric(10,2)[] \u{2192} numeric(12,2)[]"
    )]
    #[case::element_length_added(
        "tags varchar[]",
        "tags TYPE varchar(20)[]",
        "varchar[] \u{2192} varchar(20)[]"
    )]
    #[case::element_narrowing(
        "tags varchar(20)[]",
        "tags TYPE varchar(10)[]",
        "varchar(20)[] \u{2192} varchar(10)[]"
    )]
    #[case::numeric_element_scale_change(
        "tags numeric(10)[]",
        "tags TYPE numeric(10,2)[]",
        "numeric(10)[] \u{2192} numeric(10,2)[]"
    )]
    #[case::varbit_element_widening(
        "tags varbit(8)[]",
        "tags TYPE varbit(16)[]",
        "varbit(8)[] \u{2192} varbit(16)[]"
    )]
    #[case::timestamp_array_to_timestamptz_array(
        "tags timestamp[]",
        "tags TYPE timestamptz[]",
        "timestamp[] \u{2192} timestamptz[]"
    )]
    #[case::other_element_type("tags int[]", "tags TYPE bigint[]", "int4[] \u{2192} int8[]")]
    #[case::array_to_its_element_type("tags text[]", "tags TYPE text", "text[] \u{2192} text")]
    #[case::element_type_to_its_array("tags text", "tags TYPE text[]", "text \u{2192} text[]")]
    #[case::numeric_array_to_scalar_of_the_same_precision(
        "tags numeric(10)[]",
        "tags TYPE numeric(10,0)",
        "numeric(10)[] \u{2192} numeric(10,0)"
    )]
    #[case::using_that_casts_the_column_to_the_new_array_type(
        "tags varchar(10)[]",
        "tags TYPE text[] USING tags::text[]",
        "varchar(10)[] \u{2192} text[]"
    )]
    fn array_type_change_is_critical_and_names_the_array_types(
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
            findings[0].message.as_str().starts_with(&format!(
                "Changing column type on existing table 'orders' ('tags': {types_in_message}) \
                 rewrites the entire table"
            )),
            "got {}",
            findings[0].message.as_str()
        );
    }

    #[rstest]
    #[case::scalar_to_array(
        "tags varchar(10)",
        "tags TYPE text[] USING ARRAY[tags::text]",
        "varchar(10) \u{2192} text[]"
    )]
    #[case::array_to_scalar(
        "tags varchar(10)[]",
        "tags TYPE text USING tags[1]",
        "varchar(10)[] \u{2192} text"
    )]
    #[case::cast_to_the_element_type_of_the_new_array_type(
        "tags text[]",
        "tags TYPE text[] USING tags::text",
        "text[] \u{2192} text[]"
    )]
    fn array_type_change_with_a_using_expression_names_the_array_types(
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
            findings[0].message.as_str().starts_with(&format!(
                "Changing column type on existing table 'orders' ('tags': {types_in_message}) \
                 with a USING expression rewrites the entire table"
            )),
            "got {}",
            findings[0].message.as_str()
        );
    }

    #[rstest]
    #[case::bounded_element("tags varchar(20)[]", "tags TYPE varchar(20)[]")]
    #[case::unbounded_element("tags text[]", "tags TYPE text[]")]
    #[case::other_element_type("tags int[]", "tags TYPE integer[]")]
    #[case::dimensions_are_not_part_of_the_type("tags text[]", "tags TYPE text[][]")]
    #[case::sizes_are_not_part_of_the_type("tags text[3]", "tags TYPE text[]")]
    #[case::array_keyword_syntax("tags text[]", "tags TYPE text ARRAY")]
    #[case::numeric_scale_zero_written_out("tags numeric(10)[]", "tags TYPE numeric(10,0)[]")]
    #[case::numeric_scale_zero_left_out("tags decimal(10,0)[]", "tags TYPE numeric(10)[]")]
    #[case::using_that_is_just_the_column("tags text[]", "tags TYPE text[] USING tags::text[]")]
    #[case::varchar_element_length_taken_off("tags varchar(20)[]", "tags TYPE varchar[]")]
    #[case::numeric_element_precision_taken_off("tags numeric(12,2)[]", "tags TYPE numeric[]")]
    #[case::decimal_element_precision_taken_off("tags decimal(12,2)[]", "tags TYPE numeric[]")]
    #[case::varbit_element_length_taken_off("tags varbit(8)[]", "tags TYPE varbit[]")]
    #[case::timestamp_element_precision_taken_off("tags timestamp(3)[]", "tags TYPE timestamp[]")]
    #[case::geometry_element_modifiers_taken_off(
        "tags geometry(Point,4326)[]",
        "tags TYPE geometry[]"
    )]
    fn array_type_change_that_keeps_the_table_is_not_reported(
        #[case] existing_column: &str,
        #[case] alter_column: &str,
    ) {
        let findings = pgm007_findings(
            &format!("CREATE TABLE orders (id bigint, {existing_column});"),
            &format!("ALTER TABLE orders ALTER COLUMN {alter_column};"),
        );
        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[rstest]
    #[case::domain_in_another_schema("s2.label[]", "public.label[]")]
    #[case::domain_in_another_schema_against_the_search_path("s2.label[]", "label[]")]
    #[case::search_path_against_a_schema("label[]", "public.label[]")]
    #[case::quoted_mixed_case_domain_to_the_built_in_type("\"Text\"[]", "text[]")]
    #[case::built_in_type_to_a_quoted_mixed_case_domain("text[]", "\"Text\"[]")]
    #[case::geometry_subtype("geometry(Point,4326)[]", "geometry(Polygon,4326)[]")]
    #[case::geometry_subtype_without_srid("geometry(LineString)[]", "geometry(Polygon)[]")]
    #[case::string_modifier("measure('m')[]", "measure('cm')[]")]
    #[case::name_modifier_against_a_string_modifier("measure(m)[]", "measure('m')[]")]
    #[case::modifier_added("geometry[]", "geometry(Point)[]")]
    #[case::modifier_that_is_an_expression("measure(1 + 1)[]", "measure(1 + 1)[]")]
    #[case::interval_precision_added_to_its_fields(
        "interval day to second[]",
        "interval day to second(0)[]"
    )]
    fn array_type_change_between_written_types_that_can_differ_is_critical(
        #[case] existing_type: &str,
        #[case] new_type: &str,
    ) {
        let findings = pgm007_findings(
            &format!("CREATE TABLE orders (id bigint, tags {existing_type});"),
            &format!("ALTER TABLE orders ALTER COLUMN tags TYPE {new_type};"),
        );

        assert_eq!(findings.len(), 1, "got {findings:?}");
        assert_eq!(findings[0].severity, Severity::Critical);
    }

    #[rstest]
    #[case::int4("int4", "integer")]
    #[case::int("int", "int4")]
    #[case::int8("int8", "bigint")]
    #[case::int2("int2", "smallint")]
    #[case::bool("bool", "boolean")]
    #[case::float8("float8", "double precision")]
    #[case::float("float", "float8")]
    #[case::float_53("float(53)", "double precision")]
    #[case::float_24("float(24)", "real")]
    #[case::float4("float4", "real")]
    #[case::timestamp("timestamp without time zone", "timestamp")]
    #[case::timestamptz("timestamp with time zone", "timestamptz")]
    #[case::timetz("time with time zone", "timetz")]
    #[case::nchar("nchar", "char")]
    #[case::national_character_varying("national character varying", "varchar")]
    #[case::decimal("decimal", "numeric")]
    #[case::pg_catalog_written_out("pg_catalog.int4", "int")]
    #[case::pg_catalog_written_out_for_a_name_the_grammar_leaves_alone("pg_catalog.text", "text")]
    #[case::quoted_lower_case_name("\"text\"", "text")]
    #[case::domain_with_its_schema("public.label", "public.label")]
    #[case::domain_without_its_schema("label", "label")]
    #[case::quoted_mixed_case_domain("\"Text\"", "\"Text\"")]
    #[case::geometry_with_the_same_modifiers("geometry(Point,4326)", "geometry(Point,4326)")]
    #[case::interval_with_the_same_fields("interval day to second", "interval day to second")]
    fn array_type_change_between_two_spellings_of_one_type_is_not_reported(
        #[case] one_spelling: &str,
        #[case] other_spelling: &str,
        #[values(false, true)] swapped: bool,
    ) {
        let (existing_type, new_type) = if swapped {
            (other_spelling, one_spelling)
        } else {
            (one_spelling, other_spelling)
        };

        let findings = pgm007_findings(
            &format!("CREATE TABLE orders (id bigint, tags {existing_type}[]);"),
            &format!("ALTER TABLE orders ALTER COLUMN tags TYPE {new_type}[];"),
        );

        assert!(findings.is_empty(), "got {findings:?}");
    }

    #[test]
    fn the_second_of_two_identical_array_type_changes_in_a_file_is_not_reported() {
        assert_eq!(
            type_changes_reported_on_orders(
                "ALTER TABLE orders ADD COLUMN tags varchar(10)[];
                 ALTER TABLE orders ALTER COLUMN tags TYPE text[];
                 ALTER TABLE orders ALTER COLUMN tags TYPE text[];"
            ),
            [type_change(
                Severity::Critical,
                "'tags': varchar(10)[] \u{2192} text[]"
            )]
        );
    }

    const EVENTS: &str = "CREATE TABLE events (id bigint NOT NULL, kind int, seen timestamp);";
    const SEEN_TO_TIMESTAMPTZ: &str = "ALTER TABLE events ALTER COLUMN seen TYPE timestamptz;";

    fn only_finding(findings: Vec<Finding>) -> Finding {
        assert_eq!(findings.len(), 1, "got {findings:?}");
        findings.into_iter().next().expect("one finding")
    }

    fn seen_to_timestamptz_with(index_ddl: &str) -> Finding {
        only_finding(pgm007_findings(
            &format!("{EVENTS} {index_ddl}"),
            SEEN_TO_TIMESTAMPTZ,
        ))
    }

    #[test]
    fn timestamp_to_timestamptz_on_an_indexed_column_is_major_and_names_the_index() {
        let finding = seen_to_timestamptz_with("CREATE INDEX events_seen ON events (seen);");

        assert_eq!(finding.severity, Severity::Major);
        assert_eq!(
            finding.message,
            "Changing column type on existing table 'events' ('seen': timestamp \u{2192} \
             timestamptz) rebuilds index 'events_seen' under an ACCESS EXCLUSIVE lock, also \
             when the session's TimeZone is UTC or another name for it, such as GMT. With a \
             time zone that has rules of its own, such as Europe/Stockholm, PostgreSQL \
             rewrites the entire table as well."
        );
    }

    #[test]
    fn timestamp_to_timestamptz_names_every_index_on_the_column_in_catalog_order() {
        let finding = seen_to_timestamptz_with(
            "CREATE INDEX events_seen ON events (seen);
             CREATE INDEX events_kind ON events (kind);
             CREATE INDEX events_by_day ON events (kind, seen);",
        );

        assert_eq!(finding.severity, Severity::Major);
        assert!(
            finding.message.as_str().contains(
                ") rebuilds indexes 'events_seen', 'events_by_day' under an ACCESS EXCLUSIVE lock"
            ),
            "got {}",
            finding.message.as_str()
        );
    }

    #[test]
    fn timestamp_to_timestamptz_cuts_a_long_list_of_indexes() {
        let twelve_indexes: String = (1..=12)
            .map(|n| format!("CREATE INDEX events_seen_{n} ON events (seen, id);"))
            .collect();

        let finding = seen_to_timestamptz_with(&twelve_indexes);

        assert!(
            finding
                .message
                .as_str()
                .contains("'events_seen_10', and 2 more under an ACCESS EXCLUSIVE lock"),
            "got {}",
            finding.message.as_str()
        );
    }

    #[test]
    fn timestamp_to_timestamptz_on_a_column_without_an_index_is_info_and_names_no_index() {
        let finding = only_finding(pgm007_findings(EVENTS, SEEN_TO_TIMESTAMPTZ));

        assert_eq!(finding.severity, Severity::Info);
        assert_eq!(
            finding.message,
            "Changing column type on existing table 'events' ('seen': timestamp \u{2192} \
             timestamptz) rewrites the entire table under an ACCESS EXCLUSIVE lock unless \
             the session's TimeZone is UTC or another name for it, such as GMT. Then \
             PostgreSQL rewrites nothing, as the linter knows of no index it would have to \
             rebuild."
        );
    }

    fn precision_rewrite_message(reported_type: &str) -> String {
        format!(
            "Changing column type on existing table 'events' ('seen': timestamp \u{2192} \
             {reported_type}) rewrites the entire table under an ACCESS EXCLUSIVE lock in every \
             time zone, because the new precision is below 6. With timestamptz without a \
             precision, or timestamptz(6), PostgreSQL keeps the table when the session's \
             TimeZone is UTC and rebuilds only the indexes on the column."
        )
    }

    #[rstest]
    #[case::short_spelling("timestamptz(3)", "timestamptz(3)")]
    #[case::long_spelling("timestamp(3) with time zone", "timestamptz(3)")]
    #[case::whole_seconds("timestamptz(0)", "timestamptz(0)")]
    #[case::one_below_microseconds("timestamptz(5)", "timestamptz(5)")]
    fn timestamp_to_timestamptz_with_a_precision_below_6_is_critical_and_blames_the_precision(
        #[case] new_type: &str,
        #[case] reported_type: &str,
    ) {
        let finding = only_finding(pgm007_findings(
            EVENTS,
            &format!("ALTER TABLE events ALTER COLUMN seen TYPE {new_type};"),
        ));

        assert_eq!(finding.severity, Severity::Critical);
        assert_eq!(finding.message, precision_rewrite_message(reported_type));
    }

    #[test]
    fn timestamptz_precision_below_6_on_an_indexed_column_still_blames_the_precision() {
        let finding = only_finding(pgm007_findings(
            &format!("{EVENTS} CREATE INDEX events_seen ON events (seen);"),
            "ALTER TABLE events ALTER COLUMN seen TYPE timestamptz(3);",
        ));

        assert_eq!(finding.severity, Severity::Critical);
        assert_eq!(finding.message, precision_rewrite_message("timestamptz(3)"));
    }

    #[test]
    fn timestamptz_precision_below_6_with_a_using_expression_gets_the_using_message() {
        let finding = only_finding(pgm007_findings(
            EVENTS,
            "ALTER TABLE events ALTER COLUMN seen TYPE timestamptz(3) \
             USING seen AT TIME ZONE 'Europe/Stockholm';",
        ));

        assert_eq!(finding.severity, Severity::Critical);
        assert_eq!(
            finding.message,
            "Changing column type on existing table 'events' ('seen': timestamp \u{2192} \
             timestamptz(3)) with a USING expression rewrites the entire table under an ACCESS \
             EXCLUSIVE lock. For large tables, this causes extended downtime. Consider creating \
             a new column, backfilling, and swapping instead."
        );
    }

    #[rstest]
    #[case::other_type("text")]
    #[case::timestamp_with_a_precision("timestamp(3)")]
    fn rewrite_to_a_type_other_than_timestamptz_gets_the_ordinary_rewrite_message(
        #[case] new_type: &str,
    ) {
        let finding = only_finding(pgm007_findings(
            EVENTS,
            &format!("ALTER TABLE events ALTER COLUMN seen TYPE {new_type};"),
        ));

        assert_eq!(finding.severity, Severity::Critical);
        assert_eq!(
            finding.message,
            format!(
                "Changing column type on existing table 'events' ('seen': timestamp \u{2192} \
                 {new_type}) rewrites the entire table under an ACCESS EXCLUSIVE lock. For large \
                 tables, this causes extended downtime. Consider creating a new column, \
                 backfilling, and swapping instead."
            )
        );
    }

    #[rstest]
    #[case::old_type_without_precision("seen timestamp", "timestamptz(6)")]
    #[case::old_type_with_a_lower_precision(
        "seen timestamp(3) without time zone",
        "timestamptz(6)"
    )]
    #[case::long_spelling("seen timestamp(3)", "timestamp(6) with time zone")]
    #[case::new_type_without_precision("seen timestamp(3)", "timestamp with time zone")]
    fn timestamp_to_timestamptz_that_keeps_microseconds_is_major_with_an_index_and_info_without(
        #[case] column: &str,
        #[case] new_type: &str,
    ) {
        let events = format!("CREATE TABLE events (id bigint NOT NULL, {column});");
        let retype = format!("ALTER TABLE events ALTER COLUMN seen TYPE {new_type};");

        let unindexed = only_finding(pgm007_findings(&events, &retype));
        let indexed = only_finding(pgm007_findings(
            &format!("{events} CREATE INDEX events_seen ON events (seen);"),
            &retype,
        ));

        assert_eq!(unindexed.severity, Severity::Info);
        assert!(
            unindexed
                .message
                .as_str()
                .contains("Then PostgreSQL rewrites nothing"),
            "got {}",
            unindexed.message.as_str()
        );
        assert_eq!(indexed.severity, Severity::Major);
        assert!(
            indexed
                .message
                .as_str()
                .contains("rebuilds index 'events_seen'"),
            "got {}",
            indexed.message.as_str()
        );
    }

    #[rstest]
    #[case::second_key_column("CREATE INDEX i ON events (kind, seen);")]
    #[case::unique_index("CREATE UNIQUE INDEX i ON events (seen);")]
    #[case::hash_index("CREATE INDEX i ON events USING hash (seen);")]
    #[case::brin_index("CREATE INDEX i ON events USING brin (seen);")]
    #[case::expression_over_the_column("CREATE INDEX i ON events ((seen IS NULL));")]
    #[case::column_only_in_where("CREATE INDEX i ON events (kind) WHERE seen IS NOT NULL;")]
    #[case::primary_key("ALTER TABLE events ADD CONSTRAINT i PRIMARY KEY (id, seen);")]
    #[case::unique_constraint("ALTER TABLE events ADD CONSTRAINT i UNIQUE (seen);")]
    #[case::exclude_constraint(
        "ALTER TABLE events ADD CONSTRAINT i EXCLUDE USING btree (seen WITH =);"
    )]
    fn timestamp_to_timestamptz_is_major_for_each_kind_of_index_postgres_rebuilds(
        #[case] index_ddl: &str,
    ) {
        let finding = seen_to_timestamptz_with(index_ddl);

        assert_eq!(
            finding.severity,
            Severity::Major,
            "got {}",
            finding.message.as_str()
        );
        assert!(
            finding
                .message
                .as_str()
                .contains(") rebuilds index 'i' under"),
            "got {}",
            finding.message.as_str()
        );
    }

    #[rstest]
    #[case::on_another_column("CREATE INDEX i ON events (kind);")]
    #[case::column_only_in_include("CREATE INDEX i ON events (kind) INCLUDE (seen);")]
    #[case::unique_constraint_with_the_column_only_in_include(
        "ALTER TABLE events ADD CONSTRAINT i UNIQUE (kind) INCLUDE (seen);"
    )]
    #[case::where_names_a_longer_identifier("CREATE INDEX i ON events (kind) WHERE seen_by > 0;")]
    #[case::on_another_table(
        "CREATE TABLE visits (seen timestamp); CREATE INDEX i ON visits (seen);"
    )]
    fn timestamp_to_timestamptz_is_info_for_an_index_postgres_keeps(#[case] index_ddl: &str) {
        let finding = seen_to_timestamptz_with(index_ddl);

        assert_eq!(
            finding.severity,
            Severity::Info,
            "got {}",
            finding.message.as_str()
        );
        assert!(
            finding
                .message
                .as_str()
                .contains("PostgreSQL rewrites nothing"),
            "got {}",
            finding.message.as_str()
        );
    }

    #[test]
    fn timestamp_to_timestamptz_on_a_partitioned_table_names_the_parents_index() {
        let finding = only_finding(pgm007_findings(
            "CREATE TABLE events (id bigint NOT NULL, seen timestamp) PARTITION BY RANGE (id);
             CREATE TABLE events_p1 PARTITION OF events FOR VALUES FROM (0) TO (100);
             CREATE INDEX events_seen ON events (seen);",
            SEEN_TO_TIMESTAMPTZ,
        ));

        assert_eq!(finding.severity, Severity::Major);
        assert!(
            finding
                .message
                .as_str()
                .contains(") rebuilds index 'events_seen' under"),
            "got {}",
            finding.message.as_str()
        );
    }

    const PARTITIONED_EVENTS: &str = "
        CREATE TABLE events (id bigint NOT NULL, seen timestamp) PARTITION BY RANGE (id);
        CREATE TABLE events_2025 PARTITION OF events FOR VALUES FROM (0) TO (100)
            PARTITION BY RANGE (id);
        CREATE TABLE events_2025_q1 PARTITION OF events_2025 FOR VALUES FROM (0) TO (50);
        CREATE TABLE events_2026 PARTITION OF events FOR VALUES FROM (100) TO (200);";

    #[rstest]
    #[case::a_partition("CREATE INDEX i ON events_2026 (seen);")]
    #[case::a_partitioned_partition("CREATE INDEX i ON events_2025 (seen);")]
    #[case::a_partition_of_a_partition("CREATE INDEX i ON events_2025_q1 (seen);")]
    #[case::the_parent_on_only_with_nothing_attached("CREATE INDEX i ON ONLY events (seen);")]
    fn timestamp_to_timestamptz_on_a_partitioned_table_is_major_for_an_index_on(
        #[case] index_ddl: &str,
    ) {
        let finding = only_finding(pgm007_findings(
            &format!("{PARTITIONED_EVENTS} {index_ddl}"),
            SEEN_TO_TIMESTAMPTZ,
        ));

        assert_eq!(
            finding.severity,
            Severity::Major,
            "got {}",
            finding.message.as_str()
        );
        assert!(
            finding
                .message
                .as_str()
                .contains(") rebuilds index 'i' under"),
            "got {}",
            finding.message.as_str()
        );
    }

    #[test]
    fn timestamp_to_timestamptz_names_the_parents_indexes_then_the_partitions_by_table_name() {
        let finding = only_finding(pgm007_findings(
            &format!(
                "{PARTITIONED_EVENTS}
                 CREATE INDEX on_2026 ON events_2026 (seen);
                 CREATE INDEX on_2025_q1 ON events_2025_q1 (seen);
                 CREATE INDEX on_2026_id ON events_2026 (id);
                 CREATE INDEX on_parent ON events (seen);"
            ),
            SEEN_TO_TIMESTAMPTZ,
        ));

        assert!(
            finding
                .message
                .as_str()
                .contains(") rebuilds indexes 'on_parent', 'on_2025_q1', 'on_2026' under"),
            "got {}",
            finding.message.as_str()
        );
    }

    #[test]
    fn timestamp_to_timestamptz_on_a_partition_ignores_the_indexes_of_its_siblings_and_parent() {
        let finding = only_finding(pgm007_findings(
            &format!(
                "{PARTITIONED_EVENTS}
                 CREATE INDEX on_2026 ON events_2026 (seen);
                 CREATE INDEX on_parent ON ONLY events (seen);"
            ),
            "ALTER TABLE events_2025_q1 ALTER COLUMN seen TYPE timestamptz;",
        ));

        assert_eq!(
            finding.severity,
            Severity::Info,
            "got {}",
            finding.message.as_str()
        );
    }

    #[rstest]
    #[case::drop_first("DROP CONSTRAINT events_seen_key, ALTER COLUMN seen TYPE timestamptz")]
    #[case::drop_last("ALTER COLUMN seen TYPE timestamptz, DROP CONSTRAINT events_seen_key")]
    fn timestamp_to_timestamptz_ignores_the_index_of_a_constraint_the_statement_drops(
        #[case] subcommands: &str,
    ) {
        let finding = only_finding(pgm007_findings(
            &format!("{EVENTS} ALTER TABLE events ADD CONSTRAINT events_seen_key UNIQUE (seen);"),
            &format!("ALTER TABLE events {subcommands};"),
        ));

        assert_eq!(
            finding.severity,
            Severity::Info,
            "got {}",
            finding.message.as_str()
        );
    }

    #[test]
    fn timestamp_to_timestamptz_still_names_the_indexes_the_statement_does_not_drop() {
        let finding = only_finding(pgm007_findings(
            &format!(
                "{EVENTS}
                 ALTER TABLE events ADD CONSTRAINT events_seen_key UNIQUE (seen);
                 CREATE INDEX events_seen ON events (seen);"
            ),
            "ALTER TABLE events DROP CONSTRAINT events_seen_key,
                 ALTER COLUMN seen TYPE timestamptz;",
        ));

        assert!(
            finding
                .message
                .as_str()
                .contains(") rebuilds index 'events_seen' under"),
            "got {}",
            finding.message.as_str()
        );
    }

    #[rstest]
    #[case::add_first(
        "ADD CONSTRAINT events_seen_key UNIQUE (seen), ALTER COLUMN seen TYPE timestamptz"
    )]
    #[case::add_last(
        "ALTER COLUMN seen TYPE timestamptz, ADD CONSTRAINT events_seen_key UNIQUE (seen)"
    )]
    fn timestamp_to_timestamptz_ignores_the_index_of_a_constraint_the_statement_adds(
        #[case] subcommands: &str,
    ) {
        let findings = pgm007_findings(EVENTS, &format!("ALTER TABLE events {subcommands};"));
        let finding = only_finding(findings);

        assert_eq!(
            finding.severity,
            Severity::Info,
            "got {}",
            finding.message.as_str()
        );
    }

    #[test]
    fn timestamp_to_timestamptz_counts_an_index_created_earlier_in_the_same_file() {
        let finding = only_finding(pgm007_findings(
            EVENTS,
            &format!("CREATE INDEX events_seen ON events (seen); {SEEN_TO_TIMESTAMPTZ}"),
        ));

        assert_eq!(finding.severity, Severity::Major);
        assert!(
            finding
                .message
                .as_str()
                .contains(") rebuilds index 'events_seen' under"),
            "got {}",
            finding.message.as_str()
        );
    }

    #[test]
    fn timestamp_to_timestamptz_ignores_an_index_dropped_earlier_in_the_same_file() {
        let finding = only_finding(pgm007_findings(
            &format!("{EVENTS} CREATE INDEX events_seen ON events (seen);"),
            &format!("DROP INDEX events_seen; {SEEN_TO_TIMESTAMPTZ}"),
        ));

        assert_eq!(
            finding.severity,
            Severity::Info,
            "got {}",
            finding.message.as_str()
        );
    }

    #[test]
    fn timestamp_to_timestamptz_ignores_an_index_created_later_in_the_same_file() {
        let finding = only_finding(pgm007_findings(
            EVENTS,
            &format!("{SEEN_TO_TIMESTAMPTZ} CREATE INDEX events_seen ON events (seen);"),
        ));

        assert_eq!(
            finding.severity,
            Severity::Info,
            "got {}",
            finding.message.as_str()
        );
    }

    #[test]
    fn timestamp_to_timestamptz_on_a_table_created_in_the_same_change_is_not_reported() {
        let findings = findings_for_change(
            RuleId::Pgm007,
            "",
            &format!("{EVENTS} CREATE INDEX events_seen ON events (seen); {SEEN_TO_TIMESTAMPTZ}"),
        );

        assert!(findings.is_empty(), "got {findings:?}");
    }

    const ORDERS: &str =
        "CREATE TABLE orders (id bigint NOT NULL, code varchar(10), seen timestamp);";

    /// The severity and the `'column': old → new` part of each PGM007
    /// finding for `change`, a changed migration on top of [`ORDERS`].
    fn type_changes_reported_on_orders(change: &str) -> Vec<(Severity, String)> {
        findings_for_change(RuleId::Pgm007, ORDERS, change)
            .into_iter()
            .map(|finding| {
                let message = &finding.message;
                let start = message.as_str().find("('").map_or(0, |at| at + 1);
                let end = [") rewrites", ") rebuilds"]
                    .iter()
                    .find_map(|after| message.as_str().find(after))
                    .unwrap_or(message.as_str().len());
                (finding.severity, message.as_str()[start..end].to_string())
            })
            .collect()
    }

    fn type_change(severity: Severity, old_and_new: &str) -> (Severity, String) {
        (severity, old_and_new.to_string())
    }

    #[test]
    fn a_column_renamed_earlier_in_the_file_keeps_its_old_type() {
        assert_eq!(
            type_changes_reported_on_orders(
                "ALTER TABLE orders RENAME COLUMN seen TO seen_at;
                 ALTER TABLE orders ALTER COLUMN seen_at TYPE timestamptz;"
            ),
            [type_change(
                Severity::Info,
                "'seen_at': timestamp \u{2192} timestamptz"
            )]
        );
    }

    #[test]
    fn the_second_of_two_identical_type_changes_in_a_file_is_judged_as_a_change_to_the_same_type() {
        assert_eq!(
            type_changes_reported_on_orders(
                "ALTER TABLE orders ALTER COLUMN seen TYPE timestamptz;
                 ALTER TABLE orders ALTER COLUMN seen TYPE timestamptz;
                 ALTER TABLE orders ALTER COLUMN id TYPE int;
                 ALTER TABLE orders ALTER COLUMN id TYPE int;"
            ),
            [
                type_change(Severity::Info, "'seen': timestamp \u{2192} timestamptz"),
                type_change(
                    Severity::Critical,
                    "'seen': timestamptz \u{2192} timestamptz"
                ),
                type_change(Severity::Critical, "'id': int8 \u{2192} int4"),
                type_change(Severity::Critical, "'id': int4 \u{2192} int4"),
            ]
        );
    }

    #[rstest]
    #[case::to_a_wider_type("varchar(50)")]
    #[case::to_the_same_type("varchar(20)")]
    fn a_safe_cast_from_the_type_an_earlier_statement_of_the_file_gave_the_column_is_not_reported(
        #[case] second_type: &str,
    ) {
        let reported = type_changes_reported_on_orders(&format!(
            "ALTER TABLE orders ALTER COLUMN code TYPE varchar(20);
             ALTER TABLE orders ALTER COLUMN code TYPE {second_type};"
        ));

        assert_eq!(reported, []);
    }

    #[test]
    fn a_type_change_is_judged_against_the_type_an_earlier_statement_of_the_file_gave_the_column() {
        assert_eq!(
            type_changes_reported_on_orders(
                "ALTER TABLE orders ALTER COLUMN code TYPE varchar(20);
                 ALTER TABLE orders ALTER COLUMN code TYPE varchar(15);"
            ),
            [type_change(
                Severity::Critical,
                "'code': varchar(20) \u{2192} varchar(15)"
            )]
        );
    }

    #[test]
    fn a_type_change_is_not_judged_against_the_type_a_later_statement_of_the_file_gives_the_column()
    {
        assert_eq!(
            type_changes_reported_on_orders(
                "ALTER TABLE orders ALTER COLUMN code TYPE varchar(5);
                 ALTER TABLE orders ALTER COLUMN code TYPE text;"
            ),
            [type_change(
                Severity::Critical,
                "'code': varchar(10) \u{2192} varchar(5)"
            )]
        );
    }

    #[rstest]
    #[case::narrowed("varchar(5)", &[(Severity::Critical, "'note': varchar(10) \u{2192} varchar(5)")])]
    #[case::widened("varchar(20)", &[])]
    fn a_column_added_earlier_in_the_file_has_the_type_it_was_added_with(
        #[case] new_type: &str,
        #[case] expected: &[(Severity, &str)],
    ) {
        let reported = type_changes_reported_on_orders(&format!(
            "ALTER TABLE orders ADD COLUMN note varchar(10);
             ALTER TABLE orders ALTER COLUMN note TYPE {new_type};"
        ));

        let expected: Vec<_> = expected
            .iter()
            .map(|(severity, old_and_new)| type_change(*severity, old_and_new))
            .collect();
        assert_eq!(reported, expected);
    }

    #[test]
    fn a_column_dropped_and_added_again_earlier_in_the_file_has_the_type_it_was_added_with() {
        assert_eq!(
            type_changes_reported_on_orders(
                "ALTER TABLE orders DROP COLUMN code;
                 ALTER TABLE orders ADD COLUMN code text;
                 ALTER TABLE orders ALTER COLUMN code TYPE varchar(50);"
            ),
            [type_change(
                Severity::Critical,
                "'code': text \u{2192} varchar(50)"
            )]
        );
    }

    #[test]
    fn a_column_dropped_earlier_in_the_file_has_no_known_type() {
        let messages = messages_for_change(
            RuleId::Pgm007,
            ORDERS,
            "ALTER TABLE orders DROP COLUMN code;
             ALTER TABLE orders ALTER COLUMN code TYPE text;",
        );

        assert_eq!(messages.len(), 1, "got {messages:?}");
        assert!(
            messages[0].starts_with(
                "The linter cannot tell whether changing column type on existing table \
                 'orders' ('code': unknown \u{2192} text) rewrites the table"
            ),
            "got {}",
            messages[0]
        );
    }

    #[test]
    fn a_table_renamed_earlier_in_the_file_is_the_existing_table_under_its_new_name() {
        assert_eq!(
            type_changes_reported_on_orders(
                "ALTER TABLE orders RENAME TO purchases;
                 ALTER TABLE purchases ALTER COLUMN id TYPE int;"
            ),
            [type_change(Severity::Critical, "'id': int8 \u{2192} int4")]
        );
    }

    #[test]
    fn a_column_added_in_the_same_alter_table_has_no_known_type() {
        let messages = messages_for_change(
            RuleId::Pgm007,
            ORDERS,
            "ALTER TABLE orders ADD COLUMN note varchar(10), ALTER COLUMN note TYPE varchar(20);",
        );

        assert_eq!(messages.len(), 1, "got {messages:?}");
        assert!(
            messages[0].contains("('note': unknown \u{2192} varchar(20))"),
            "got {}",
            messages[0]
        );
    }

    #[test]
    fn two_type_changes_of_a_column_in_one_alter_table_are_both_judged_against_the_type_before_it()
    {
        assert_eq!(
            type_changes_reported_on_orders(
                "ALTER TABLE orders
                     ALTER COLUMN code TYPE varchar(20),
                     ALTER COLUMN code TYPE varchar(15);"
            ),
            []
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
                .as_str()
                .ends_with("Consider creating a new column, backfilling, and swapping instead."),
            "got {}",
            findings[0].message.as_str()
        );
        assert!(
            !findings[0].message.as_str().contains("TimeZone"),
            "got {}",
            findings[0].message.as_str()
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
            findings[0].message.as_str().starts_with(
                "Changing column type on existing table 'orders' ('code': int4 \u{2192} int8) \
                 rewrites the entire table"
            ),
            "got {}",
            findings[0].message.as_str()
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
            .map(|finding| (finding.severity, finding.message.as_str().to_string()))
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
