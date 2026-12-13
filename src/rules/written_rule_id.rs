//! Rule IDs as a user writes them.
//!
//! `--explain`, the `[rules]` lists of the configuration file and
//! suppression comments all read a rule ID through [`WrittenRuleId`], so an
//! ID means the same thing in each of them. This is the only place that
//! ignores letter case: [`RuleId`]'s own `FromStr` and [`RemovedRule::find`]
//! match the canonical upper-case form.

use std::str::FromStr;

use crate::rules::{RemovedRule, RuleId};

/// The rule that an ID written by a user names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrittenRuleId {
    /// A rule that exists.
    Existing(RuleId),
    /// A rule that was removed.
    Removed(&'static RemovedRule),
}

/// An ID that names neither a rule nor a removed rule, as it was written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown rule ID '{written}'")]
pub struct UnknownRuleId {
    written: String,
}

impl FromStr for WrittenRuleId {
    type Err = UnknownRuleId;

    /// Reads `written` in any ASCII letter case.
    fn from_str(written: &str) -> Result<Self, Self::Err> {
        let canonical = written.to_ascii_uppercase();
        if let Some(removed) = RemovedRule::find(&canonical) {
            return Ok(Self::Removed(removed));
        }
        canonical
            .parse()
            .map(Self::Existing)
            .map_err(|_| UnknownRuleId {
                written: written.to_owned(),
            })
    }
}

impl<'de> serde::Deserialize<'de> for WrittenRuleId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let written: String = serde::Deserialize::deserialize(deserializer)?;
        written.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case::upper("PGM001")]
    #[case::lower("pgm001")]
    #[case::mixed("Pgm001")]
    fn an_existing_rule_is_read_in_any_letter_case(#[case] written: &str) {
        assert_eq!(
            written.parse::<WrittenRuleId>(),
            Ok(WrittenRuleId::Existing(RuleId::Pgm001))
        );
    }

    #[rstest]
    #[case::upper("PGM023")]
    #[case::lower("pgm023")]
    #[case::mixed("pGm023")]
    fn a_removed_rule_is_read_in_any_letter_case_and_keeps_its_canonical_id(#[case] written: &str) {
        let Ok(WrittenRuleId::Removed(removed)) = written.parse::<WrittenRuleId>() else {
            panic!("{written} should name a removed rule");
        };

        assert_eq!(removed.id(), "PGM023");
    }

    #[rstest]
    #[case::never_existed("PGM999")]
    #[case::never_existed_lower("pgm999")]
    #[case::not_an_id("garbage")]
    #[case::surrounding_space(" PGM001")]
    #[case::non_ascii_letter("PGM00\u{0661}")]
    #[case::empty("")]
    fn an_id_that_names_no_rule_is_an_error_that_shows_it_as_written(#[case] written: &str) {
        let error = written
            .parse::<WrittenRuleId>()
            .expect_err("the ID names no rule");

        assert_eq!(error.to_string(), format!("unknown rule ID '{written}'"));
    }
}
