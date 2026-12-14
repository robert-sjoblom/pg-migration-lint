//! The names one schema has taken, indexed for choosing a generated name.
//!
//! Replay gives an unnamed constraint or index the name Postgres would
//! generate: the first of `{stem}`, `{stem}1`, `{stem}2`, ... that is free
//! (`catalog::generated_names`). Asking the tables for each candidate in
//! turn costs the size of the schema per candidate and one candidate per
//! name already taken, which made a file of `n` unnamed constraints cubic in
//! `n`. [`SchemaNameIndex`] answers both questions in logarithmic time or
//! better: whether a name is taken, and the first free number after a stem.
//!
//! The index holds nothing the tables and the index registry do not hold.
//! [`Catalog`](super::types::Catalog) keeps it in step with them in the few
//! methods that change either, and `Catalog::name_index_drift` rebuilds it
//! from them to check that.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// A set of numbers from 1 up, kept as its maximal runs of consecutive
/// numbers: the first number of each run with the last.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct NumberRuns {
    last_by_first: BTreeMap<u32, u32>,
}

impl NumberRuns {
    fn run_holding(&self, number: u32) -> Option<(u32, u32)> {
        self.last_by_first
            .range(..=number)
            .next_back()
            .map(|(first, last)| (*first, *last))
            .filter(|(_, last)| *last >= number)
    }

    fn insert(&mut self, number: u32) {
        if self.run_holding(number).is_some() {
            return;
        }
        let run_before = number
            .checked_sub(1)
            .and_then(|before| self.run_holding(before));
        let run_after = number
            .checked_add(1)
            .and_then(|after| self.last_by_first.remove(&after).map(|last| (after, last)));
        let first = run_before.map_or(number, |(first, _)| first);
        let last = run_after.map_or(number, |(_, last)| last);
        self.last_by_first.insert(first, last);
    }

    fn remove(&mut self, number: u32) {
        let Some((first, last)) = self.run_holding(number) else {
            return;
        };
        self.last_by_first.remove(&first);
        if first < number {
            self.last_by_first.insert(first, number - 1);
        }
        if number < last {
            self.last_by_first.insert(number + 1, last);
        }
    }

    /// The lowest number from `from` up that is not in the set.
    fn first_absent(&self, from: u32) -> u32 {
        match self.run_holding(from) {
            Some((_, last)) => last.saturating_add(1),
            None => from,
        }
    }

    fn is_empty(&self) -> bool {
        self.last_by_first.is_empty()
    }
}

/// Split `name` into a stem and the number written after it, when the name
/// is one a numbered candidate can equal: `orders_check12` is `orders_check`
/// and 12. The number is the whole run of digits the name ends with, at
/// least 1 and written without a leading zero, as Postgres writes it. A
/// name that ends another way (`orders_check`, `orders_check01`) is no
/// stem's candidate.
fn stem_and_number(name: &str) -> Option<(&str, u32)> {
    let stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let digits = &name[stem.len()..];
    if digits.is_empty() || digits.starts_with('0') {
        return None;
    }
    digits.parse().ok().map(|number| (stem, number))
}

/// The names of the form `{stem}{number}` among a set of names, for finding
/// the first free number after a stem without trying each in turn. A stem
/// asked about must not end in a digit: only then is the number of a name
/// the whole run of digits it ends with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct NumberedNames {
    numbers_by_stem: HashMap<Arc<str>, NumberRuns>,
}

impl NumberedNames {
    /// Record whether `name` is in the set. Recording what already holds
    /// changes nothing.
    fn set(&mut self, name: &str, present: bool) {
        let Some((stem, number)) = stem_and_number(name) else {
            return;
        };
        if present {
            if let Some(numbers) = self.numbers_by_stem.get_mut(stem) {
                numbers.insert(number);
            } else {
                let mut numbers = NumberRuns::default();
                numbers.insert(number);
                self.numbers_by_stem.insert(Arc::from(stem), numbers);
            }
        } else if let Some(numbers) = self.numbers_by_stem.get_mut(stem) {
            numbers.remove(number);
            if numbers.is_empty() {
                self.numbers_by_stem.remove(stem);
            }
        }
    }

    /// The lowest number from `from` up for which `{stem}{number}` is not
    /// in the set.
    fn first_absent(&self, stem: &str, from: u32) -> u32 {
        debug_assert!(
            !stem.ends_with(|c: char| c.is_ascii_digit()),
            "a stem that ends in a digit has no numbers of its own: {stem}"
        );
        self.numbers_by_stem
            .get(stem)
            .map_or(from, |numbers| numbers.first_absent(from))
    }

    fn is_empty(&self) -> bool {
        self.numbers_by_stem.is_empty()
    }
}

/// How many constraints of one schema have a name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ConstraintNameUse {
    /// Constraints of any kind, on any table of the schema.
    constraints: u32,
    /// Those of them that are PRIMARY KEY, UNIQUE or EXCLUDE: each has an
    /// index of its name, so the name is a relation's too.
    index_backed: u32,
}

/// The constraint and relation names one schema has taken, or one statement
/// so far (`replay::statement_names`).
///
/// Constraint names are counted, since two tables of a schema can each have
/// a constraint of one name. Relation names (tables, registered indexes and
/// the indexes of index-backed constraints) are held only as the numbered
/// ones: the catalog's tables and index registry already answer whether one
/// name is a relation's.
///
/// The names are `Arc<str>`, so a copy of the index, which every copy of the
/// catalog makes, shares their text and allocates none of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SchemaNameIndex {
    constraints: HashMap<Arc<str>, ConstraintNameUse>,
    numbered_constraints: NumberedNames,
    numbered_relations: NumberedNames,
}

impl SchemaNameIndex {
    /// Count a constraint called `name`.
    pub(crate) fn add_constraint(&mut self, name: &str, index_backed: bool) {
        let name_use = match self.constraints.get_mut(name) {
            Some(name_use) => name_use,
            None => {
                self.numbered_constraints.set(name, true);
                self.constraints.entry(Arc::from(name)).or_default()
            }
        };
        name_use.constraints += 1;
        name_use.index_backed += u32::from(index_backed);
    }

    /// Stop counting a constraint called `name` that
    /// [`add_constraint`](Self::add_constraint) counted with the same
    /// `index_backed`.
    pub(crate) fn remove_constraint(&mut self, name: &str, index_backed: bool) {
        let Some(name_use) = self.constraints.get_mut(name) else {
            debug_assert!(false, "constraint {name} was never counted");
            return;
        };
        debug_assert!(
            name_use.index_backed >= u32::from(index_backed),
            "constraint {name} was never counted as index-backed"
        );
        name_use.constraints = name_use.constraints.saturating_sub(1);
        name_use.index_backed = name_use
            .index_backed
            .saturating_sub(u32::from(index_backed));
        if name_use.constraints == 0 {
            self.constraints.remove(name);
            self.numbered_constraints.set(name, false);
        }
    }

    /// True if a constraint of the schema is called `name`.
    pub(crate) fn has_constraint(&self, name: &str) -> bool {
        self.constraints.contains_key(name)
    }

    /// True if a PRIMARY KEY, UNIQUE or EXCLUDE constraint of the schema is
    /// called `name`.
    pub(crate) fn has_index_backed_constraint(&self, name: &str) -> bool {
        self.constraints
            .get(name)
            .is_some_and(|name_use| name_use.index_backed > 0)
    }

    /// Record whether a relation of the schema is called `name`.
    pub(crate) fn set_relation(&mut self, name: &str, present: bool) {
        self.numbered_relations.set(name, present);
    }

    /// The lowest number from `from` up for which no constraint of the
    /// schema is called `{stem}{number}`. `stem` must not end in a digit.
    pub(crate) fn first_number_no_constraint_has(&self, stem: &str, from: u32) -> u32 {
        self.numbered_constraints.first_absent(stem, from)
    }

    /// The lowest number from `from` up for which no relation of the schema
    /// is called `{stem}{number}`. `stem` must not end in a digit.
    pub(crate) fn first_number_no_relation_has(&self, stem: &str, from: u32) -> u32 {
        self.numbered_relations.first_absent(stem, from)
    }

    /// True if the index records no name at all.
    pub(crate) fn is_empty(&self) -> bool {
        self.constraints.is_empty()
            && self.numbered_constraints.is_empty()
            && self.numbered_relations.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    fn runs_of(numbers: &[u32]) -> NumberRuns {
        let mut runs = NumberRuns::default();
        for number in numbers {
            runs.insert(*number);
        }
        runs
    }

    fn runs_as_pairs(runs: &NumberRuns) -> Vec<(u32, u32)> {
        runs.last_by_first
            .iter()
            .map(|(first, last)| (*first, *last))
            .collect()
    }

    #[rstest]
    #[case::one_number(&[3], &[(3, 3)])]
    #[case::extends_a_run_upwards(&[1, 2, 3], &[(1, 3)])]
    #[case::extends_a_run_downwards(&[3, 2, 1], &[(1, 3)])]
    #[case::joins_two_runs(&[1, 3, 2], &[(1, 3)])]
    #[case::keeps_a_gap(&[1, 2, 4, 5], &[(1, 2), (4, 5)])]
    #[case::inserting_twice_changes_nothing(&[1, 2, 2, 1], &[(1, 2)])]
    #[case::the_highest_number_has_none_after_it(&[u32::MAX - 1, u32::MAX], &[(u32::MAX - 1, u32::MAX)])]
    fn inserted_numbers_form_maximal_runs(
        #[case] inserted: &[u32],
        #[case] expected: &[(u32, u32)],
    ) {
        assert_eq!(runs_as_pairs(&runs_of(inserted)), expected);
    }

    #[rstest]
    #[case::the_only_number(&[3], 3, &[])]
    #[case::the_first_of_a_run(&[1, 2, 3], 1, &[(2, 3)])]
    #[case::the_last_of_a_run(&[1, 2, 3], 3, &[(1, 2)])]
    #[case::the_middle_of_a_run_splits_it(&[1, 2, 3], 2, &[(1, 1), (3, 3)])]
    #[case::an_absent_number_changes_nothing(&[1, 2, 4], 3, &[(1, 2), (4, 4)])]
    fn removing_a_number_leaves_the_rest(
        #[case] inserted: &[u32],
        #[case] removed: u32,
        #[case] expected: &[(u32, u32)],
    ) {
        let mut runs = runs_of(inserted);
        runs.remove(removed);
        assert_eq!(runs_as_pairs(&runs), expected);
    }

    #[rstest]
    #[case::nothing_taken(&[], 1, 1)]
    #[case::from_inside_a_run(&[1, 2, 3], 2, 4)]
    #[case::from_the_start_of_a_run(&[1, 2, 3], 1, 4)]
    #[case::from_a_gap(&[1, 2, 4], 3, 3)]
    #[case::from_past_every_run(&[1, 2], 7, 7)]
    #[case::does_not_skip_a_gap_to_a_later_run(&[1, 3, 4], 1, 2)]
    #[case::from_before_a_run_that_starts_later(&[5, 6], 1, 1)]
    fn first_absent_is_the_lowest_free_number_from_the_start_given(
        #[case] taken: &[u32],
        #[case] from: u32,
        #[case] expected: u32,
    ) {
        assert_eq!(runs_of(taken).first_absent(from), expected);
    }

    #[rstest]
    #[case::no_digits("orders_check", None)]
    #[case::one_digit("orders_check1", Some(("orders_check", 1)))]
    #[case::several_digits("orders_check120", Some(("orders_check", 120)))]
    #[case::the_number_is_the_whole_run_of_digits("t1_c2_idx34", Some(("t1_c2_idx", 34)))]
    #[case::a_leading_zero_is_no_number("orders_check01", None)]
    #[case::zero_is_no_number("orders_check0", None)]
    #[case::digits_only("42", Some(("", 42)))]
    #[case::more_than_a_number_holds("orders_check99999999999", None)]
    #[case::a_multibyte_stem("größe_check7", Some(("größe_check", 7)))]
    #[case::a_digit_that_is_not_ascii_is_no_number("orders_check٣", None)]
    fn a_name_splits_into_stem_and_number(
        #[case] name: &str,
        #[case] expected: Option<(&str, u32)>,
    ) {
        assert_eq!(stem_and_number(name), expected);
    }

    #[test]
    fn a_constraint_name_is_taken_until_every_constraint_of_that_name_is_removed() {
        let mut index = SchemaNameIndex::default();
        index.add_constraint("positive", false);
        index.add_constraint("positive", false);

        index.remove_constraint("positive", false);
        assert!(index.has_constraint("positive"));

        index.remove_constraint("positive", false);
        assert!(!index.has_constraint("positive"));
        assert!(index.is_empty());
    }

    #[test]
    fn a_name_is_an_index_backed_constraints_only_while_one_of_that_kind_has_it() {
        let mut index = SchemaNameIndex::default();
        index.add_constraint("orders_key", false);
        assert!(!index.has_index_backed_constraint("orders_key"));

        index.add_constraint("orders_key", true);
        assert!(index.has_index_backed_constraint("orders_key"));

        index.remove_constraint("orders_key", true);
        assert!(!index.has_index_backed_constraint("orders_key"));
        assert!(index.has_constraint("orders_key"));
    }

    #[test]
    fn the_first_free_number_follows_the_numbered_constraint_names() {
        let mut index = SchemaNameIndex::default();
        index.add_constraint("t_check", false);
        index.add_constraint("t_check1", false);
        index.add_constraint("t_check2", false);
        index.add_constraint("t_check4", false);
        assert_eq!(index.first_number_no_constraint_has("t_check", 1), 3);

        index.remove_constraint("t_check1", false);
        assert_eq!(index.first_number_no_constraint_has("t_check", 1), 1);
        assert_eq!(index.first_number_no_constraint_has("t_check", 2), 3);
    }

    #[test]
    fn a_numbered_constraint_name_two_tables_have_stays_taken_when_one_drops_it() {
        let mut index = SchemaNameIndex::default();
        index.add_constraint("t_check1", false);
        index.add_constraint("t_check1", false);

        index.remove_constraint("t_check1", false);

        assert_eq!(index.first_number_no_constraint_has("t_check", 1), 2);
    }

    #[test]
    fn constraint_and_relation_numbers_are_separate() {
        let mut index = SchemaNameIndex::default();
        index.add_constraint("t_c_key1", true);
        index.set_relation("t_c_idx1", true);

        assert_eq!(index.first_number_no_constraint_has("t_c_idx", 1), 1);
        assert_eq!(index.first_number_no_relation_has("t_c_key", 1), 1);
        assert_eq!(index.first_number_no_relation_has("t_c_idx", 1), 2);

        index.set_relation("t_c_idx1", false);
        assert_eq!(index.first_number_no_relation_has("t_c_idx", 1), 1);
    }

    #[test]
    fn an_index_emptied_of_every_name_equals_a_new_one() {
        let mut index = SchemaNameIndex::default();
        index.add_constraint("t_check1", true);
        index.set_relation("t_check1", true);
        index.set_relation("t9", true);

        index.remove_constraint("t_check1", true);
        index.set_relation("t_check1", false);
        index.set_relation("t9", false);

        assert_eq!(index, SchemaNameIndex::default());
    }
}
