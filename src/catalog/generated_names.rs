//! Names Postgres generates for constraints and indexes created without one.
//!
//! A port of `makeObjectName`, `ChooseIndexColumnNames`,
//! `ChooseIndexNameAddition` and `ChooseForeignKeyConstraintNameAddition`
//! (`src/backend/commands/indexcmds.c` and `tablecmds.c`). The behaviour is
//! the one measured on PG 14 to 19 in `verify/tests/naming/*.sql`.
//!
//! When the first choice is already taken in the schema, Postgres retries
//! with a numbered label (`key1`, `key2`, ...): `ChooseConstraintName` and
//! `ChooseRelationName`. [`GeneratedName::choose`] does the same against a
//! [`TakenNames`].

use crate::parser::ir::IndexColumn;

/// `NAMEDATALEN - 1`: the longest identifier Postgres stores, in bytes.
pub(crate) const MAX_IDENTIFIER_BYTES: usize = 63;

/// `NAMEDATALEN`: once the joined column list reaches this many bytes,
/// `ChooseIndexNameAddition` stops appending column names.
const NAME_ADDITION_CAP_BYTES: usize = MAX_IDENTIFIER_BYTES + 1;

/// The label that ends a generated name and identifies the kind of object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NameLabel {
    PrimaryKey,
    Unique,
    ForeignKey,
    Check,
    Exclude,
    Index,
}

impl NameLabel {
    fn as_str(self) -> &'static str {
        match self {
            Self::PrimaryKey => "pkey",
            Self::Unique => "key",
            Self::ForeignKey => "fkey",
            Self::Check => "check",
            Self::Exclude => "excl",
            Self::Index => "idx",
        }
    }

    /// True if `name` is in use where this kind of object needs it free
    /// (`verify/tests/naming/collision_scope.sql`). CHECK and FOREIGN KEY
    /// avoid constraint names only (`ChooseConstraintName`). PRIMARY KEY,
    /// UNIQUE and EXCLUDE also create an index, so they avoid relation names
    /// too (`ChooseRelationName` for a constraint). A plain `CREATE INDEX`
    /// avoids relation names only.
    fn is_taken(self, name: &str, taken: &impl TakenNames) -> bool {
        match self {
            Self::Check | Self::ForeignKey => taken.constraint_taken(name),
            Self::PrimaryKey | Self::Unique | Self::Exclude => {
                taken.constraint_taken(name) || taken.relation_taken(name)
            }
            Self::Index => taken.relation_taken(name),
        }
    }

    /// The lowest number from `from` up for which `{stem}{number}` is not
    /// taken ([`is_taken`](Self::is_taken)).
    fn first_free_number(self, stem: &str, from: u32, taken: &impl TakenNames) -> u32 {
        match self {
            Self::Check | Self::ForeignKey => taken.first_number_no_constraint_has(stem, from),
            Self::Index => taken.first_number_no_relation_has(stem, from),
            Self::PrimaryKey | Self::Unique | Self::Exclude => first_number_free_of_both(
                from,
                |from| taken.first_number_no_constraint_has(stem, from),
                |from| taken.first_number_no_relation_has(stem, from),
            ),
        }
    }
}

/// The lowest number from `from` up that is free in two sets of names, each
/// of which answers for itself: `first_free_in_one(n)` and
/// `first_free_in_other(n)` are the lowest number from `n` up free in that
/// set. Each asks the other to confirm its answer, and the number both
/// agree on is free in both, with every number below it taken in one.
pub(crate) fn first_number_free_of_both(
    from: u32,
    first_free_in_one: impl Fn(u32) -> u32,
    first_free_in_other: impl Fn(u32) -> u32,
) -> u32 {
    let mut number = from;
    loop {
        let free_in_one = first_free_in_one(number);
        let free_in_both = first_free_in_other(free_in_one);
        if free_in_both == free_in_one {
            return free_in_both;
        }
        number = free_in_both;
    }
}

/// The lowest number from `from` up for which `is_taken` does not hold of
/// `{stem}{number}`, found by trying each in turn.
pub(crate) fn first_number_not_taken(
    stem: &str,
    from: u32,
    is_taken: impl Fn(&str) -> bool,
) -> u32 {
    let mut number = from;
    while is_taken(&format!("{stem}{number}")) {
        number += 1;
    }
    number
}

/// The names already in use in one schema, in the two namespaces a
/// generated name must avoid.
pub(crate) trait TakenNames {
    /// True if a constraint in the schema has this name: `pg_constraint`
    /// across every table and kind.
    fn constraint_taken(&self, name: &str) -> bool;

    /// True if a relation in the schema has this name: `pg_class`, which
    /// holds tables, indexes, sequences and views alike.
    fn relation_taken(&self, name: &str) -> bool;

    /// The lowest number from `from` up for which no constraint in the
    /// schema is called `{stem}{number}`: what trying each number in turn
    /// against [`constraint_taken`](Self::constraint_taken) finds
    /// ([`first_number_not_taken`]). `stem` does not end in a digit.
    fn first_number_no_constraint_has(&self, stem: &str, from: u32) -> u32;

    /// The lowest number from `from` up for which no relation in the schema
    /// is called `{stem}{number}`, as
    /// [`relation_taken`](Self::relation_taken) has it. `stem` does not end
    /// in a digit.
    fn first_number_no_relation_has(&self, stem: &str, from: u32) -> u32;
}

/// The parts Postgres builds a generated constraint or index name from: the
/// owning table's bare name, an optional column part, and a label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GeneratedName {
    table: String,
    column_part: Option<String>,
    label: NameLabel,
}

impl GeneratedName {
    /// An unnamed PRIMARY KEY: `{table}_pkey`. The key and INCLUDE columns
    /// never appear in the name.
    pub(crate) fn primary_key(table: &str) -> Self {
        Self::new(table, None, NameLabel::PrimaryKey)
    }

    /// An unnamed UNIQUE constraint: `{table}_{columns}_key`, with the
    /// INCLUDE columns appended to the key columns.
    pub(crate) fn unique(table: &str, columns: &[String], include_columns: &[String]) -> Self {
        let column_part = index_column_part(columns.iter().map(String::as_str), include_columns);
        Self::new(table, Some(column_part), NameLabel::Unique)
    }

    /// An unnamed FOREIGN KEY: `{table}_{referencing columns}_fkey`. The
    /// referenced table and columns never appear in the name.
    pub(crate) fn foreign_key(table: &str, columns: &[String]) -> Self {
        let column_part = join_name_addition(columns.iter().map(String::as_str));
        Self::new(table, Some(column_part), NameLabel::ForeignKey)
    }

    /// An unnamed CHECK: `{table}_{column}_check` when the expression
    /// references exactly one distinct column, `{table}_check` otherwise.
    /// `referenced_columns` must already be distinct, as the IR provides it.
    pub(crate) fn check(table: &str, referenced_columns: &[String]) -> Self {
        let column_part = match referenced_columns {
            [only] => Some(only.clone()),
            _ => None,
        };
        Self::new(table, column_part, NameLabel::Check)
    }

    /// An unnamed EXCLUDE constraint: `{table}_{elements}_excl`, each element
    /// contributing its [`IndexColumn::generated_name_part`], with the
    /// INCLUDE columns appended.
    pub(crate) fn exclude(
        table: &str,
        elements: &[IndexColumn],
        include_columns: &[String],
    ) -> Self {
        let column_part = index_column_part(
            elements.iter().map(IndexColumn::generated_name_part),
            include_columns,
        );
        Self::new(table, Some(column_part), NameLabel::Exclude)
    }

    /// An unnamed `CREATE INDEX`: `{table}_{elements}_idx`, each element
    /// contributing its [`IndexColumn::generated_name_part`], with the
    /// INCLUDE columns appended. `UNIQUE`, `USING`, `WHERE`, sort order,
    /// opclass, `COLLATE` and `CONCURRENTLY` do not change the name.
    pub(crate) fn index(table: &str, elements: &[IndexColumn], include_columns: &[String]) -> Self {
        let column_part = index_column_part(
            elements.iter().map(IndexColumn::generated_name_part),
            include_columns,
        );
        Self::new(table, Some(column_part), NameLabel::Index)
    }

    fn new(table: &str, column_part: Option<String>, label: NameLabel) -> Self {
        Self {
            table: table.to_string(),
            column_part,
            label,
        }
    }

    /// The first choice, cut to 63 bytes: the name Postgres picks when no
    /// object in the schema has it yet. For catalogs that model no other
    /// objects, such as the test builder's; replay uses [`Self::choose`].
    pub(crate) fn unsuffixed(&self) -> String {
        self.with_label(self.label.as_str())
    }

    /// The name Postgres picks: the first of `{label}`, `{label}1`,
    /// `{label}2`, ... that `taken` does not hold in the namespaces this kind
    /// of object must avoid. The number lengthens the label, so the table and
    /// column parts are cut again to keep the name within 63 bytes
    /// (`verify/tests/naming/truncation.sql`).
    ///
    /// The numbers are not tried one by one, which would cost one lookup
    /// per name already taken. All numbers of one length give names with
    /// one stem, the name up to the number, so `taken` is asked for the
    /// first free number after that stem, and the next length is tried when
    /// every number of this one is taken. Should `taken` ever answer with a
    /// number whose name it also reports as taken, which only a `taken`
    /// that contradicts itself does, the numbers are tried one by one after
    /// all, so the name chosen is never one in use.
    pub(crate) fn choose(&self, taken: &impl TakenNames) -> String {
        let chosen = self.first_free_name(taken);
        debug_assert_eq!(
            chosen,
            self.choose_trying_each_number(taken),
            "the first free number after a stem is not the first free name"
        );
        if self.label.is_taken(&chosen, taken) {
            return self.choose_trying_each_number(taken);
        }
        chosen
    }

    fn first_free_name(&self, taken: &impl TakenNames) -> String {
        let unsuffixed = self.unsuffixed();
        if !self.label.is_taken(&unsuffixed, taken) {
            return unsuffixed;
        }
        let mut number = 1u32;
        loop {
            let name = self.with_label(&format!("{}{number}", self.label.as_str()));
            let digits = number.ilog10() + 1;
            let stem = &name[..name.len() - digits as usize];
            let last_of_this_length = 10u32
                .checked_pow(digits)
                .map_or(u32::MAX, |next_length| next_length - 1);
            let free = self.label.first_free_number(stem, number, taken);
            if free <= last_of_this_length {
                return format!("{stem}{free}");
            }
            number = last_of_this_length.saturating_add(1);
        }
    }

    /// [`choose`](Self::choose) as Postgres does it, one name after the
    /// other: what debug builds hold the faster way against.
    fn choose_trying_each_number(&self, taken: &impl TakenNames) -> String {
        let mut name = self.unsuffixed();
        let mut number = 0u32;
        while self.label.is_taken(&name, taken) {
            number += 1;
            name = self.with_label(&format!("{}{number}", self.label.as_str()));
        }
        name
    }

    fn with_label(&self, label: &str) -> String {
        make_object_name(&self.table, self.column_part.as_deref(), label)
    }
}

/// `makeObjectName`: join `name1`, `name2` and `label` with `_`, cutting
/// `name1` and `name2` so the result fits in 63 bytes. The label is never cut.
///
/// While over budget, the longer of the two names loses a byte, and on a tie
/// `name2` loses it. Each name is then clipped back to a whole character, so
/// a multibyte name can leave the result under 63 bytes.
fn make_object_name(name1: &str, name2: Option<&str>, label: &str) -> String {
    let separators = if name2.is_some() { 2 } else { 1 };
    let budget = MAX_IDENTIFIER_BYTES.saturating_sub(label.len() + separators);

    let mut name1_bytes = name1.len();
    let mut name2_bytes = name2.map_or(0, str::len);
    while name1_bytes + name2_bytes > budget {
        if name1_bytes > name2_bytes {
            name1_bytes -= 1;
        } else {
            name2_bytes -= 1;
        }
    }

    let mut name = name1[..name1.floor_char_boundary(name1_bytes)].to_string();
    if let Some(name2) = name2 {
        name.push('_');
        name.push_str(&name2[..name2.floor_char_boundary(name2_bytes)]);
    }
    name.push('_');
    name.push_str(label);
    name
}

/// The column part of an index or index-backed constraint name: the
/// element name parts followed by the INCLUDE columns, made distinct by
/// `ChooseIndexColumnNames`, then joined by `ChooseIndexNameAddition`.
fn index_column_part<'a>(
    element_name_parts: impl IntoIterator<Item = &'a str>,
    include_columns: &'a [String],
) -> String {
    let distinct = choose_index_column_names(
        element_name_parts
            .into_iter()
            .chain(include_columns.iter().map(String::as_str)),
    );
    join_name_addition(distinct.iter().map(String::as_str))
}

/// `ChooseIndexColumnNames`: a part equal to any earlier chosen part gets
/// the first free number appended (`a, a` gives `a, a1`), the original part
/// first clipped so the result stays within 63 bytes.
fn choose_index_column_names<'a>(name_parts: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut chosen: Vec<String> = Vec::new();
    for original in name_parts {
        let mut candidate = original.to_string();
        let mut number = 1usize;
        while chosen.contains(&candidate) {
            let digits = number.to_string();
            let kept = original.floor_char_boundary(MAX_IDENTIFIER_BYTES - digits.len());
            candidate = format!("{}{digits}", &original[..kept]);
            number += 1;
        }
        chosen.push(candidate);
    }
    chosen
}

/// `ChooseIndexNameAddition` and `ChooseForeignKeyConstraintNameAddition`,
/// which are identical: join the names with `_`, appending no further name
/// once the result has reached `NAMEDATALEN` bytes.
///
/// The cap can't change a generated name: [`make_object_name`] keeps at
/// most 58 bytes of it either way. Three 30-byte columns are all appended
/// (the list is 61 bytes before the third), and the cut happens there.
fn join_name_addition<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let mut addition = String::new();
    for name in names {
        if !addition.is_empty() {
            addition.push('_');
        }
        addition.push_str(&name[..name.floor_char_boundary(MAX_IDENTIFIER_BYTES)]);
        if addition.len() >= NAME_ADDITION_CAP_BYTES {
            break;
        }
    }
    addition
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    fn strings(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn column(name: &str) -> IndexColumn {
        IndexColumn::Column(name.to_string())
    }

    fn expression(generated_name_part: &str) -> IndexColumn {
        IndexColumn::Expression {
            text: format!("<{generated_name_part} expression>"),
            referenced_columns: vec![],
            generated_name_part: generated_name_part.to_string(),
        }
    }

    #[derive(Default)]
    struct Taken {
        constraints: Vec<String>,
        relations: Vec<String>,
    }

    impl Taken {
        fn constraints(names: &[&str]) -> Self {
            Self {
                constraints: strings(names),
                relations: vec![],
            }
        }

        fn relations(names: &[&str]) -> Self {
            Self {
                constraints: vec![],
                relations: strings(names),
            }
        }
    }

    impl TakenNames for Taken {
        fn constraint_taken(&self, name: &str) -> bool {
            self.constraints.iter().any(|taken| taken == name)
        }

        fn relation_taken(&self, name: &str) -> bool {
            self.relations.iter().any(|taken| taken == name)
        }

        fn first_number_no_constraint_has(&self, stem: &str, from: u32) -> u32 {
            first_number_not_taken(stem, from, |name| self.constraint_taken(name))
        }

        fn first_number_no_relation_has(&self, stem: &str, from: u32) -> u32 {
            first_number_not_taken(stem, from, |name| self.relation_taken(name))
        }
    }

    #[rstest]
    #[case::pk_inline("pk_inline", "pk_inline_pkey")]
    #[case::pk_table_level("pk_table_level", "pk_table_level_pkey")]
    #[case::pk_composite("pk_composite", "pk_composite_pkey")]
    #[case::pk_include("pk_include", "pk_include_pkey")]
    #[case::pk_add_column("pk_add_column", "pk_add_column_pkey")]
    #[case::pk_add_pk("pk_add_pk", "pk_add_pk_pkey")]
    #[case::schema_qualified_table_uses_bare_name("orders", "orders_pkey")]
    #[case::partitioned_parent("ev", "ev_pkey")]
    #[case::quoted_identifier_keeps_case("Orders", "Orders_pkey")]
    #[case::unquoted_identifier_folded_by_parser("mixedcase", "mixedcase_pkey")]
    fn primary_key_is_table_pkey(#[case] table: &str, #[case] expected: &str) {
        assert_eq!(GeneratedName::primary_key(table).unsuffixed(), expected);
    }

    #[rstest]
    #[case::uq_inline("uq_inline", &["a"], &[], "uq_inline_a_key")]
    #[case::uq_table_level("uq_table_level", &["a"], &[], "uq_table_level_a_key")]
    #[case::uq_multi("uq_multi", &["a", "b"], &[], "uq_multi_a_b_key")]
    #[case::uq_order_follows_constraint_order("uq_order", &["c", "a"], &[], "uq_order_c_a_key")]
    #[case::uq_include_appended("uq_include", &["a"], &["b"], "uq_include_a_b_key")]
    #[case::uq_alter("uq_alter", &["a", "b"], &[], "uq_alter_a_b_key")]
    #[case::uq_add_column("uq_add_column", &["a"], &[], "uq_add_column_a_key")]
    #[case::partitioned_parent("ev", &["u", "ts"], &[], "ev_u_ts_key")]
    #[case::quoted_identifiers_keep_case("Orders", &["Code"], &[], "Orders_Code_key")]
    #[case::quoted_spaces_carry_over("order lines", &["line no"], &[], "order lines_line no_key")]
    fn unique_is_table_columns_key(
        #[case] table: &str,
        #[case] columns: &[&str],
        #[case] include_columns: &[&str],
        #[case] expected: &str,
    ) {
        let name = GeneratedName::unique(table, &strings(columns), &strings(include_columns));
        assert_eq!(name.unsuffixed(), expected);
    }

    #[rstest]
    #[case::fk_inline("fk_inline", &["parent_id"], "fk_inline_parent_id_fkey")]
    #[case::fk_table_level("fk_table_level", &["pid"], "fk_table_level_pid_fkey")]
    #[case::fk_multi_in_fk_order("fk_multi", &["pid", "px"], "fk_multi_pid_px_fkey")]
    #[case::fk_alter("fk_alter", &["pid"], "fk_alter_pid_fkey")]
    #[case::fk_add_column("fk_add_column", &["pid"], "fk_add_column_pid_fkey")]
    #[case::partitioned_parent("ev", &["customer_id"], "ev_customer_id_fkey")]
    fn foreign_key_is_table_referencing_columns_fkey(
        #[case] table: &str,
        #[case] columns: &[&str],
        #[case] expected: &str,
    ) {
        assert_eq!(
            GeneratedName::foreign_key(table, &strings(columns)).unsuffixed(),
            expected
        );
    }

    #[rstest]
    #[case::ck_column("ck_column", &["a"], "ck_column_a_check")]
    #[case::ck_table_one("ck_table_one", &["b"], "ck_table_one_b_check")]
    #[case::ck_table_two("ck_table_two", &["a", "b"], "ck_table_two_check")]
    #[case::ck_table_none("ck_table_none", &[], "ck_table_none_check")]
    #[case::ck_column_other("ck_column_other", &["b", "a"], "ck_column_other_check")]
    #[case::ck_column_foreign("ck_column_foreign", &["a"], "ck_column_foreign_a_check")]
    #[case::ck_column_none("ck_column_none", &[], "ck_column_none_check")]
    #[case::ck_repeat("ck_repeat", &["a"], "ck_repeat_a_check")]
    #[case::ck_function("ck_function", &["a"], "ck_function_a_check")]
    #[case::ck_between("ck_between", &["a", "b", "c"], "ck_between_check")]
    #[case::ck_in_list("ck_in_list", &["a"], "ck_in_list_a_check")]
    #[case::ck_boolean_test("ck_boolean_test", &["flag"], "ck_boolean_test_flag_check")]
    #[case::ck_subscript("ck_subscript", &["arr"], "ck_subscript_arr_check")]
    #[case::ck_alter_one_column("ck_alter", &["a"], "ck_alter_a_check")]
    #[case::ck_alter_two_columns("ck_alter", &["a", "b"], "ck_alter_check")]
    #[case::ck_add_column_own_column("ck_add_column", &["b"], "ck_add_column_b_check")]
    #[case::ck_add_column_other_column("ck_add_column", &["c", "a"], "ck_add_column_check")]
    #[case::ck_is_json("ck_is_json", &["doc"], "ck_is_json_doc_check")]
    #[case::ck_is_json_two("ck_is_json_two", &["doc", "alt"], "ck_is_json_two_check")]
    #[case::partitioned_parent("ev", &["c"], "ev_c_check")]
    #[case::quoted_identifiers_keep_case("Orders", &["Qty"], "Orders_Qty_check")]
    fn check_names_a_single_referenced_column_only(
        #[case] table: &str,
        #[case] referenced_columns: &[&str],
        #[case] expected: &str,
    ) {
        assert_eq!(
            GeneratedName::check(table, &strings(referenced_columns)).unsuffixed(),
            expected
        );
    }

    #[rstest]
    #[case::ex_btree("ex_btree", vec![column("a")], &[], "ex_btree_a_excl")]
    #[case::ex_gist("ex_gist", vec![column("r")], &[], "ex_gist_r_excl")]
    #[case::ex_multi("ex_multi", vec![column("a"), column("b")], &[], "ex_multi_a_b_excl")]
    #[case::ex_function("ex_function", vec![expression("lower")], &[], "ex_function_lower_excl")]
    #[case::ex_operator("ex_operator", vec![expression("expr")], &[], "ex_operator_expr_excl")]
    #[case::ex_include_appended("ex_include", vec![column("a")], &["b"], "ex_include_a_b_excl")]
    #[case::ex_where("ex_where", vec![column("a")], &[], "ex_where_a_excl")]
    #[case::ex_alter("ex_alter", vec![column("a")], &[], "ex_alter_a_excl")]
    fn exclude_is_table_elements_excl(
        #[case] table: &str,
        #[case] elements: Vec<IndexColumn>,
        #[case] include_columns: &[&str],
        #[case] expected: &str,
    ) {
        let name = GeneratedName::exclude(table, &elements, &strings(include_columns));
        assert_eq!(name.unsuffixed(), expected);
    }

    #[rstest]
    #[case::i_single("i_single", vec![column("a")], &[], "i_single_a_idx")]
    #[case::i_multi_in_index_order("i_multi", vec![column("c"), column("a")], &[], "i_multi_c_a_idx")]
    #[case::i_qualified_uses_bare_table("i_qualified", vec![column("a")], &[], "i_qualified_a_idx")]
    #[case::i_lower("i_lower", vec![expression("lower")], &[], "i_lower_lower_idx")]
    #[case::i_qualified_fn("i_qualified_fn", vec![expression("lower")], &[], "i_qualified_fn_lower_idx")]
    #[case::i_coalesce("i_coalesce", vec![expression("coalesce")], &[], "i_coalesce_coalesce_idx")]
    #[case::i_case("i_case", vec![expression("case")], &[], "i_case_case_idx")]
    #[case::i_plus("i_plus", vec![expression("expr")], &[], "i_plus_expr_idx")]
    #[case::i_jsonb("i_jsonb", vec![expression("expr")], &[], "i_jsonb_expr_idx")]
    #[case::i_mixed_column_then_function(
        "i_mixed",
        vec![column("a"), expression("lower")],
        &[],
        "i_mixed_a_lower_idx"
    )]
    #[case::i_mixed_function_operator_column(
        "i_mixed",
        vec![expression("lower"), expression("expr"), column("b")],
        &[],
        "i_mixed_lower_expr_b_idx"
    )]
    #[case::i_cast_column("i_cast_column", vec![expression("a")], &[], "i_cast_column_a_idx")]
    #[case::i_cast_expr_text("i_cast_expr", vec![expression("text")], &[], "i_cast_expr_text_idx")]
    #[case::i_cast_expr_int8("i_cast_expr", vec![expression("int8")], &[], "i_cast_expr_int8_idx")]
    #[case::i_cast_expr_int4("i_cast_expr", vec![expression("int4")], &[], "i_cast_expr_int4_idx")]
    #[case::i_cast_function_lower(
        "i_cast_function",
        vec![expression("lower")],
        &[],
        "i_cast_function_lower_idx"
    )]
    #[case::i_cast_function_coalesce(
        "i_cast_function",
        vec![expression("coalesce")],
        &[],
        "i_cast_function_coalesce_idx"
    )]
    #[case::i_paren_column("i_paren_column", vec![expression("a")], &[], "i_paren_column_a_idx")]
    #[case::i_minmax_greatest("i_minmax", vec![expression("greatest")], &[], "i_minmax_greatest_idx")]
    #[case::i_minmax_least("i_minmax", vec![expression("least")], &[], "i_minmax_least_idx")]
    #[case::i_nullif("i_nullif", vec![expression("nullif")], &[], "i_nullif_nullif_idx")]
    #[case::i_array("i_array", vec![expression("array")], &[], "i_array_array_idx")]
    #[case::i_case_else_column("i_case_else", vec![expression("b")], &[], "i_case_else_b_idx")]
    #[case::i_case_else_function("i_case_else", vec![expression("abs")], &[], "i_case_else_abs_idx")]
    #[case::i_case_else_cast_expression(
        "i_case_else",
        vec![expression("case")],
        &[],
        "i_case_else_case_idx"
    )]
    #[case::i_cast_case("i_cast_case", vec![expression("text")], &[], "i_cast_case_text_idx")]
    #[case::i_collate_expr_column(
        "i_collate_expr",
        vec![expression("email")],
        &[],
        "i_collate_expr_email_idx"
    )]
    #[case::i_collate_expr_function(
        "i_collate_expr",
        vec![expression("lower")],
        &[],
        "i_collate_expr_lower_idx"
    )]
    #[case::i_collate_expr_cast(
        "i_collate_expr",
        vec![expression("text")],
        &[],
        "i_collate_expr_text_idx"
    )]
    #[case::i_indirection_array_subscript(
        "i_indirection",
        vec![expression("arr")],
        &[],
        "i_indirection_arr_idx"
    )]
    #[case::i_indirection_jsonb_subscript(
        "i_indirection",
        vec![expression("js")],
        &[],
        "i_indirection_js_idx"
    )]
    #[case::i_indirection_field_selection(
        "i_indirection",
        vec![expression("x")],
        &[],
        "i_indirection_x_idx"
    )]
    #[case::i_null_test("i_null_test", vec![expression("expr")], &[], "i_null_test_expr_idx")]
    #[case::i_bool_expr("i_bool_expr", vec![expression("expr")], &[], "i_bool_expr_expr_idx")]
    #[case::i_partial("i_partial", vec![column("a")], &[], "i_partial_a_idx")]
    #[case::i_unique_keeps_idx_label("i_unique", vec![column("a")], &[], "i_unique_a_idx")]
    #[case::i_include_appended("i_include", vec![column("a")], &["b"], "i_include_a_b_idx")]
    #[case::i_repeat_column("i_repeat", vec![column("a"), column("a")], &[], "i_repeat_a_a1_idx")]
    #[case::i_repeat_function(
        "i_repeat",
        vec![expression("lower"), expression("lower")],
        &[],
        "i_repeat_lower_lower1_idx"
    )]
    #[case::i_hash("i_hash", vec![column("a")], &[], "i_hash_a_idx")]
    #[case::i_desc("i_desc", vec![column("a")], &[], "i_desc_a_idx")]
    #[case::i_opclass("i_opclass", vec![column("a")], &[], "i_opclass_a_idx")]
    #[case::i_collate("i_collate", vec![column("a")], &[], "i_collate_a_idx")]
    #[case::i_concurrently("i_concurrently", vec![column("a")], &[], "i_concurrently_a_idx")]
    #[case::partitioned_parent("ev", vec![column("c")], &[], "ev_c_idx")]
    #[case::quoted_identifiers_keep_case("Orders", vec![column("Qty")], &[], "Orders_Qty_idx")]
    fn index_is_table_elements_idx(
        #[case] table: &str,
        #[case] elements: Vec<IndexColumn>,
        #[case] include_columns: &[&str],
        #[case] expected: &str,
    ) {
        let name = GeneratedName::index(table, &elements, &strings(include_columns));
        assert_eq!(name.unsuffixed(), expected);
    }

    #[test]
    fn repeated_element_counts_against_every_earlier_choice() {
        let elements = [column("a"), column("a1"), column("a")];
        assert_eq!(
            GeneratedName::index("t", &elements, &[]).unsuffixed(),
            "t_a_a1_a2_idx"
        );
    }

    #[test]
    fn include_column_repeating_a_key_column_is_numbered() {
        let name = GeneratedName::index("t", &[column("a")], &strings(&["a"]));
        assert_eq!(name.unsuffixed(), "t_a_a1_idx");
    }

    #[test]
    fn column_list_stops_growing_once_it_reaches_namedatalen() {
        let thirty = [
            "a23456789012345678901234567890",
            "b23456789012345678901234567890",
            "c23456789012345678901234567890",
            "d23456789012345678901234567890",
        ];
        assert_eq!(
            join_name_addition(thirty),
            "a23456789012345678901234567890_b23456789012345678901234567890_c23456789012345678901234567890"
        );
    }

    #[test]
    fn truncation_pk_on_63_char_table_keeps_58_chars() {
        let name = GeneratedName::primary_key(
            "p23456789012345678901234567890123456789012345678901234567890123",
        );
        assert_eq!(
            name.unsuffixed(),
            "p234567890123456789012345678901234567890123456789012345678_pkey"
        );
    }

    #[test]
    fn truncation_unique_on_63_char_table_keeps_57_chars() {
        let name = GeneratedName::unique(
            "u23456789012345678901234567890123456789012345678901234567890123",
            &strings(&["a"]),
            &[],
        );
        assert_eq!(
            name.unsuffixed(),
            "u23456789012345678901234567890123456789012345678901234567_a_key"
        );
    }

    #[test]
    fn truncation_check_on_63_char_table_keeps_55_chars() {
        let name = GeneratedName::check(
            "k23456789012345678901234567890123456789012345678901234567890123",
            &strings(&["b"]),
        );
        assert_eq!(
            name.unsuffixed(),
            "k234567890123456789012345678901234567890123456789012345_b_check"
        );
    }

    #[test]
    fn truncation_63_char_column_on_short_table_keeps_53_chars() {
        let name = GeneratedName::unique(
            "short",
            &strings(&["c23456789012345678901234567890123456789012345678901234567890123"]),
            &[],
        );
        assert_eq!(
            name.unsuffixed(),
            "short_c2345678901234567890123456789012345678901234567890123_key"
        );
    }

    #[test]
    fn truncation_cuts_only_the_longer_table_when_that_suffices() {
        let name = GeneratedName::unique(
            "w2345678901234567890123456789012345678901234567890",
            &strings(&["customer_id"]),
            &[],
        );
        assert_eq!(
            name.unsuffixed(),
            "w2345678901234567890123456789012345678901234567_customer_id_key"
        );
    }

    #[test]
    fn truncation_cuts_two_63_char_parts_to_29_each() {
        let name = GeneratedName::unique(
            "x23456789012345678901234567890123456789012345678901234567890123",
            &strings(&["y23456789012345678901234567890123456789012345678901234567890123"]),
            &[],
        );
        assert_eq!(
            name.unsuffixed(),
            "x2345678901234567890123456789_y2345678901234567890123456789_key"
        );
    }

    #[test]
    fn truncation_tie_goes_against_the_column_part() {
        let name = GeneratedName::foreign_key(
            "q23456789012345678901234567890",
            &strings(&["r23456789012345678901234567890"]),
        );
        assert_eq!(
            name.unsuffixed(),
            "q2345678901234567890123456789_r234567890123456789012345678_fkey"
        );
    }

    #[test]
    fn truncation_cuts_a_multi_column_list_as_one_string() {
        let elements = [
            column("a23456789012345678901234567890"),
            column("b23456789012345678901234567890"),
            column("c23456789012345678901234567890"),
        ];
        assert_eq!(
            GeneratedName::index("mc", &elements, &[]).unsuffixed(),
            "mc_a23456789012345678901234567890_b234567890123456789012345_idx"
        );
    }

    #[test]
    fn truncation_clips_a_multibyte_table_name_to_a_char_boundary() {
        let name = GeneratedName::primary_key("aååååååååååååååååååååååååååååååå").unsuffixed();
        assert_eq!(name, "aåååååååååååååååååååååååååååå_pkey");
        assert_eq!(name.len(), 62);
    }

    #[test]
    fn truncation_clips_a_multibyte_column_name_to_a_char_boundary() {
        let name =
            GeneratedName::unique("tm", &strings(&["bööööööööööööööööööööööööööööööö"]), &[])
                .unsuffixed();
        assert_eq!(name, "tm_bööööööööööööööööööööööööööö_key");
        assert_eq!(name.len(), 62);
    }

    const D63: &str = "d23456789012345678901234567890123456789012345678901234567890123";

    #[test]
    fn truncation_first_unique_on_63_char_table() {
        let name = GeneratedName::unique(D63, &strings(&["a"]), &[]);
        assert_eq!(
            name.unsuffixed(),
            "d23456789012345678901234567890123456789012345678901234567_a_key"
        );
    }

    #[test]
    fn truncation_collision_label_key1_cuts_the_table_one_byte_more() {
        let name = GeneratedName::unique(D63, &strings(&["a"]), &[]);
        let taken = Taken::constraints(&[&name.unsuffixed()]);
        assert_eq!(
            name.choose(&taken),
            "d2345678901234567890123456789012345678901234567890123456_a_key1"
        );
    }

    #[test]
    fn truncation_collision_label_key10_cuts_the_table_two_bytes_more() {
        let name = GeneratedName::unique(D63, &strings(&["a"]), &[]);
        let mut taken = Taken::constraints(&[&name.unsuffixed()]);
        taken
            .constraints
            .extend((1..10).map(|number| name.with_label(&format!("key{number}"))));
        assert_eq!(
            name.choose(&taken),
            "d234567890123456789012345678901234567890123456789012345_a_key10"
        );
    }

    #[test]
    fn truncation_first_index_on_63_char_table() {
        let name = GeneratedName::index(D63, &[column("a")], &[]);
        assert_eq!(
            name.unsuffixed(),
            "d23456789012345678901234567890123456789012345678901234567_a_idx"
        );
    }

    #[test]
    fn truncation_collision_label_idx1_cuts_the_table_one_byte_more() {
        let name = GeneratedName::index(D63, &[column("a")], &[]);
        let taken = Taken::relations(&[&name.unsuffixed()]);
        assert_eq!(
            name.choose(&taken),
            "d2345678901234567890123456789012345678901234567890123456_a_idx1"
        );
    }

    #[test]
    fn truncation_tables_sharing_a_58_char_prefix_get_the_same_first_choice() {
        let aaa = GeneratedName::primary_key(
            "z23456789012345678901234567890123456789012345678901234567890aaa",
        );
        let bbb = GeneratedName::primary_key(
            "z23456789012345678901234567890123456789012345678901234567890bbb",
        );
        assert_eq!(
            aaa.unsuffixed(),
            "z234567890123456789012345678901234567890123456789012345678_pkey"
        );
        assert_eq!(aaa.unsuffixed(), bbb.unsuffixed());
    }

    #[test]
    fn truncation_collision_label_pkey1_cuts_the_table_one_byte_more() {
        let name = GeneratedName::primary_key(
            "z23456789012345678901234567890123456789012345678901234567890bbb",
        );
        let taken =
            Taken::relations(&["z234567890123456789012345678901234567890123456789012345678_pkey"]);
        assert_eq!(
            name.choose(&taken),
            "z23456789012345678901234567890123456789012345678901234567_pkey1"
        );
    }

    #[test]
    fn choose_keeps_the_first_choice_when_nothing_is_taken() {
        let name = GeneratedName::unique("t", &strings(&["a"]), &[]);
        assert_eq!(name.choose(&Taken::default()), "t_a_key");
    }

    #[test]
    fn choose_numbers_past_every_taken_name() {
        let name = GeneratedName::unique("t", &strings(&["a"]), &[]);
        let taken = Taken {
            constraints: strings(&["t_a_key", "t_a_key2"]),
            relations: strings(&["t_a_key1"]),
        };
        assert_eq!(name.choose(&taken), "t_a_key3");
    }

    #[rstest]
    #[case::check_avoids_constraints(GeneratedName::check("t", &strings(&["a"])), "t_a_check", true, false)]
    #[case::foreign_key_avoids_constraints(
        GeneratedName::foreign_key("t", &strings(&["a"])),
        "t_a_fkey",
        true,
        false
    )]
    #[case::primary_key_avoids_both(GeneratedName::primary_key("t"), "t_pkey", true, true)]
    #[case::unique_avoids_both(GeneratedName::unique("t", &strings(&["a"]), &[]), "t_a_key", true, true)]
    #[case::exclude_avoids_both(GeneratedName::exclude("t", &[column("a")], &[]), "t_a_excl", true, true)]
    #[case::index_avoids_relations(GeneratedName::index("t", &[column("a")], &[]), "t_a_idx", false, true)]
    fn choose_avoids_the_namespaces_of_its_kind(
        #[case] name: GeneratedName,
        #[case] first_choice: &str,
        #[case] avoids_constraints: bool,
        #[case] avoids_relations: bool,
    ) {
        let suffixed = format!("{first_choice}1");
        let expected = |avoids: bool| {
            if avoids {
                suffixed.as_str()
            } else {
                first_choice
            }
        };
        assert_eq!(
            name.choose(&Taken::constraints(&[first_choice])),
            expected(avoids_constraints),
            "taken as a constraint name"
        );
        assert_eq!(
            name.choose(&Taken::relations(&[first_choice])),
            expected(avoids_relations),
            "taken as a relation name"
        );
    }

    fn first_free_in(taken: &'static [u32]) -> impl Fn(u32) -> u32 {
        |from| {
            (from..)
                .find(|number| !taken.contains(number))
                .unwrap_or(u32::MAX)
        }
    }

    #[rstest]
    #[case::nothing_taken(&[], &[], 1, 1)]
    #[case::one_set_holds_the_first_numbers(&[1, 2], &[], 1, 3)]
    #[case::the_other_set_holds_the_first_numbers(&[], &[1, 2], 1, 3)]
    #[case::the_sets_take_turns(&[1, 3], &[2, 4], 1, 5)]
    #[case::a_number_free_in_both_before_later_runs(&[1, 2, 4], &[1, 2, 5], 1, 3)]
    #[case::a_number_free_in_one_set_only_is_taken(&[1, 2, 3], &[4], 1, 5)]
    #[case::numbers_below_the_start_are_not_looked_at(&[], &[3], 2, 2)]
    #[case::the_start_itself_is_taken(&[1, 2], &[3], 3, 4)]
    fn first_number_free_of_both_is_the_lowest_one_neither_set_holds(
        #[case] one: &'static [u32],
        #[case] other: &'static [u32],
        #[case] from: u32,
        #[case] expected: u32,
    ) {
        assert_eq!(
            first_number_free_of_both(from, first_free_in(one), first_free_in(other)),
            expected
        );
        assert_eq!(
            first_number_free_of_both(from, first_free_in(other), first_free_in(one)),
            expected
        );
    }

    #[rstest]
    #[case::unique(GeneratedName::unique("t", &strings(&["a"]), &[]), "t_a_key")]
    #[case::check(GeneratedName::check("t", &strings(&["a"])), "t_a_check")]
    #[case::index(GeneratedName::index("t", &[column("a")], &[]), "t_a_idx")]
    #[case::cut_to_63_bytes(
        GeneratedName::check(&"t".repeat(60), &strings(&["a"])),
        "ttttttttttttttttttttttttttttttttttttttttttttttttttttttt_a_check"
    )]
    fn choose_is_the_first_free_of_the_names_tried_in_turn_however_many_are_taken(
        #[case] name: GeneratedName,
        #[case] first_choice: &str,
        #[values(0, 1, 9, 10, 11, 99, 100, 120)] taken_before: usize,
        #[values(false, true)] with_a_gap: bool,
    ) {
        assert_eq!(name.unsuffixed(), first_choice);
        let mut names: Vec<String> = Vec::new();
        let mut taken = Taken::default();
        for _ in 0..taken_before {
            let next = name.choose_trying_each_number(&taken);
            taken.constraints.push(next.clone());
            taken.relations.push(next.clone());
            names.push(next);
        }
        if with_a_gap && taken_before > 4 {
            let freed = names.remove(taken_before / 2);
            taken.constraints.retain(|name| *name != freed);
            taken.relations.retain(|name| *name != freed);
        }

        assert_eq!(
            name.first_free_name(&taken),
            name.choose_trying_each_number(&taken)
        );
    }
}
