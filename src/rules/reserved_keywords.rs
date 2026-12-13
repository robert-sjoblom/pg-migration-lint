//! Auto-generated PostgreSQL reserved keywords from `pg_get_keywords()`.
//!
//! DO NOT EDIT BY HAND. Regenerate with:
//!   ./verify/gen-reserved-keywords.sh
//!
//! Source: PostgreSQL 19.0
//!
//! The newest supported version alone is the source. PostgreSQL 14 to 19 reserve
//! the same words, except that `system_user` is reserved only from 16, so this
//! list is also the union over the supported versions
//! (`verify/tests/other/pgm509_reserved_words.sql` fails when that stops holding).

/// Sorted array of PostgreSQL reserved keywords (catcode 'R' and 'T').
///
/// These keywords cannot be used as identifiers (table names, column names)
/// without double-quoting.
const RESERVED: &[&str] = &[
    "all",
    "analyse",
    "analyze",
    "and",
    "any",
    "array",
    "as",
    "asc",
    "asymmetric",
    "authorization",
    "binary",
    "both",
    "case",
    "cast",
    "check",
    "collate",
    "collation",
    "column",
    "concurrently",
    "constraint",
    "create",
    "cross",
    "current_catalog",
    "current_date",
    "current_role",
    "current_schema",
    "current_time",
    "current_timestamp",
    "current_user",
    "default",
    "deferrable",
    "desc",
    "distinct",
    "do",
    "else",
    "end",
    "except",
    "false",
    "fetch",
    "for",
    "foreign",
    "freeze",
    "from",
    "full",
    "grant",
    "group",
    "having",
    "ilike",
    "in",
    "initially",
    "inner",
    "intersect",
    "into",
    "is",
    "isnull",
    "join",
    "lateral",
    "leading",
    "left",
    "like",
    "limit",
    "localtime",
    "localtimestamp",
    "natural",
    "not",
    "notnull",
    "null",
    "offset",
    "on",
    "only",
    "or",
    "order",
    "outer",
    "overlaps",
    "placing",
    "primary",
    "references",
    "returning",
    "right",
    "select",
    "session_user",
    "similar",
    "some",
    "symmetric",
    "system_user",
    "table",
    "tablesample",
    "then",
    "to",
    "trailing",
    "true",
    "union",
    "unique",
    "user",
    "using",
    "variadic",
    "verbose",
    "when",
    "where",
    "window",
    "with",
];

/// Check whether a name is a PostgreSQL reserved keyword.
///
/// The caller must pass a **lowercase** name — this function does no case
/// conversion. The `RESERVED` array contains only lowercase entries.
pub(crate) fn is_reserved(name: &str) -> bool {
    RESERVED.contains(&name)
}
