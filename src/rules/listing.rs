//! Lists of names as a finding's message writes them.
//!
//! A message that names every table, column or index of a list grows with the
//! list, and a list repeated in many findings makes the report grow with the
//! square of the input. Every rule writes its lists through this module, so a
//! message holds a bounded number of names and says how many it left out.
//! `no_rule_joins_names_by_hand` (in `listing_tests`) fails when a rule joins
//! a list itself.
//!
//! Names are written as given. Escaping them for a terminal, Markdown or JSON
//! is the reporters' job.

/// The most tables, indexes or other relations of one list a message writes
/// before it cuts the list.
const MAX_NAMES_LISTED: usize = 10;

/// The most columns of one key a message writes before it cuts the list.
/// PostgreSQL allows an index, a primary key, a unique constraint and a
/// foreign key 32 columns each, so every key it can create is written in
/// full, and a key it rejects does not put its whole column list into each
/// message.
pub(super) const MAX_COLUMNS_LISTED: usize = 32;

/// Names of relations separated by commas: `a, b, c`. A list of more than
/// [`MAX_NAMES_LISTED`] + 1 names is cut after [`MAX_NAMES_LISTED`]:
/// `a, b, and 12 more`. One name more than the limit is still written, as
/// `and 1 more` would hide a name and save nothing.
pub(super) fn listed<N: AsRef<str>>(names: impl IntoIterator<Item = N>) -> String {
    write_list(MAX_NAMES_LISTED, names, Quotes::None)
}

/// [`listed`] with each name in single quotes: `'a', 'b', and 12 more`.
pub(super) fn listed_quoted<N: AsRef<str>>(names: impl IntoIterator<Item = N>) -> String {
    write_list(MAX_NAMES_LISTED, names, Quotes::Single)
}

/// The columns of one key, written as [`listed`] writes names, with
/// [`MAX_COLUMNS_LISTED`] as the limit.
pub(super) fn listed_columns<N: AsRef<str>>(columns: impl IntoIterator<Item = N>) -> String {
    write_list(MAX_COLUMNS_LISTED, columns, Quotes::None)
}

#[derive(Clone, Copy)]
enum Quotes {
    None,
    Single,
}

struct WrittenList {
    text: String,
    quotes: Quotes,
    is_empty: bool,
}

impl WrittenList {
    fn separate(&mut self) {
        if !self.is_empty {
            self.text.push_str(", ");
        }
        self.is_empty = false;
    }

    fn push_name(&mut self, name: &str) {
        self.separate();
        match self.quotes {
            Quotes::None => self.text.push_str(name),
            Quotes::Single => {
                self.text.push('\'');
                self.text.push_str(name);
                self.text.push('\'');
            }
        }
    }

    fn push_count_of_the_rest(&mut self, left_out: usize) {
        self.separate();
        self.text.push_str(&format!("and {left_out} more"));
    }
}

fn write_list<N: AsRef<str>>(
    limit: usize,
    names: impl IntoIterator<Item = N>,
    quotes: Quotes,
) -> String {
    let mut names = names.into_iter();
    let mut written = WrittenList {
        text: String::new(),
        quotes,
        is_empty: true,
    };
    for name in names.by_ref().take(limit) {
        written.push_name(name.as_ref());
    }
    if let Some(one_past_the_limit) = names.next() {
        match names.count() {
            0 => written.push_name(one_past_the_limit.as_ref()),
            after_it => written.push_count_of_the_rest(after_it + 1),
        }
    }
    written.text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered(count: usize) -> Vec<String> {
        (1..=count).map(|n| format!("t{n}")).collect()
    }

    #[test]
    fn no_names_are_an_empty_list() {
        assert_eq!(listed(Vec::<String>::new()), "");
        assert_eq!(listed_quoted(Vec::<String>::new()), "");
        assert_eq!(listed_columns(Vec::<String>::new()), "");
    }

    #[test]
    fn one_name_is_written_alone() {
        assert_eq!(listed(["orders"]), "orders");
        assert_eq!(listed_quoted(["orders"]), "'orders'");
    }

    #[test]
    fn two_names_are_separated_by_a_comma() {
        assert_eq!(listed(["orders", "audit.events"]), "orders, audit.events");
        assert_eq!(
            listed_quoted(["orders", "audit.events"]),
            "'orders', 'audit.events'"
        );
    }

    #[test]
    fn ten_names_are_all_written() {
        assert_eq!(
            listed(numbered(10)),
            "t1, t2, t3, t4, t5, t6, t7, t8, t9, t10"
        );
        assert_eq!(
            listed_quoted(numbered(10)),
            "'t1', 't2', 't3', 't4', 't5', 't6', 't7', 't8', 't9', 't10'"
        );
    }

    #[test]
    fn the_eleventh_name_is_written_when_it_is_the_last() {
        assert_eq!(
            listed(numbered(11)),
            "t1, t2, t3, t4, t5, t6, t7, t8, t9, t10, t11"
        );
        assert_eq!(
            listed_quoted(numbered(11)),
            "'t1', 't2', 't3', 't4', 't5', 't6', 't7', 't8', 't9', 't10', 't11'"
        );
    }

    #[test]
    fn twelve_names_are_written_as_the_first_ten_and_a_count_of_two() {
        assert_eq!(
            listed(numbered(12)),
            "t1, t2, t3, t4, t5, t6, t7, t8, t9, t10, and 2 more"
        );
        assert_eq!(
            listed_quoted(numbered(12)),
            "'t1', 't2', 't3', 't4', 't5', 't6', 't7', 't8', 't9', 't10', and 2 more"
        );
    }

    #[test]
    fn many_names_are_written_as_the_first_ten_and_a_count() {
        assert_eq!(
            listed(numbered(2_000)),
            "t1, t2, t3, t4, t5, t6, t7, t8, t9, t10, and 1990 more"
        );
    }

    #[test]
    fn the_written_length_does_not_grow_with_the_number_of_names() {
        assert_eq!(
            listed(numbered(20_000)).len(),
            listed(numbered(20_001)).len()
        );
    }

    #[test]
    fn thirty_three_columns_of_a_key_are_all_written() {
        assert_eq!(listed_columns(numbered(32)), numbered(32).join(", "));
        assert_eq!(listed_columns(numbered(33)), numbered(33).join(", "));
    }

    #[test]
    fn thirty_four_columns_of_a_key_are_written_as_the_first_thirty_two_and_a_count_of_two() {
        assert_eq!(
            listed_columns(numbered(34)),
            format!("{}, and 2 more", numbered(32).join(", "))
        );
    }

    #[test]
    fn names_are_written_as_given() {
        let names = ["it's", "a, b", "Über\ttable", "<b>|`x`", "line\nbreak"];
        assert_eq!(
            listed(names),
            "it's, a, b, Über\ttable, <b>|`x`, line\nbreak"
        );
        assert_eq!(
            listed_quoted(names),
            "'it's', 'a, b', 'Über\ttable', '<b>|`x`', 'line\nbreak'"
        );
    }

    #[test]
    fn an_empty_name_keeps_its_place_in_the_list() {
        assert_eq!(listed(["", "a", ""]), ", a, ");
        assert_eq!(listed(["", ""]), ", ");
        assert_eq!(listed_quoted(["", "a"]), "'', 'a'");
        let twelve_empty_names = vec![""; 12];
        assert_eq!(listed(twelve_empty_names), ", , , , , , , , , , and 2 more");
    }

    #[test]
    fn a_limit_of_zero_writes_one_name_or_only_the_count() {
        assert_eq!(write_list(0, numbered(1), Quotes::None), "t1");
        assert_eq!(write_list(0, numbered(3), Quotes::None), "and 3 more");
    }

    #[test]
    fn names_are_taken_from_any_iterator_of_strings() {
        let owned = [String::from("a"), String::from("b")];
        assert_eq!(listed(&owned), "a, b");
        assert_eq!(listed(owned.iter().map(String::as_str)), "a, b");
        assert_eq!(listed(owned.iter().rev()), "b, a");
    }
}
