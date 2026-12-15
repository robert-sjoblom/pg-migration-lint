//! Rules that no longer exist.
//!
//! A removed rule's ID is still accepted wherever a user writes one, and
//! selects nothing. A suppression comment that names it is read silently,
//! because nobody should have to edit a migration that has already been
//! applied. The configuration file is living, so a mention there is warned
//! about.

use crate::rules::RuleId;

/// Every removed rule. Removing another rule adds one line here.
const REMOVED_RULES: &[RemovedRule] = &[
    RemovedRule::new("PGM012", "3.0"),
    RemovedRule::new("PGM023", "3.0"),
    RemovedRule::new("PGM025", "3.0"),
    RemovedRule::merged("PGM026", "3.0", RuleId::Pgm024),
    RemovedRule::new("PGM027", "3.0"),
    RemovedRule::merged("PGM202", "3.0", RuleId::Pgm201),
    RemovedRule::merged("PGM204", "3.0", RuleId::Pgm203),
    RemovedRule::new("PGM301", "3.0"),
    RemovedRule::merged("PGM303", "3.0", RuleId::Pgm302),
    RemovedRule::new("PGM507", "3.0"),
    RemovedRule::new("PGM901", "3.0"),
];

/// A rule that was removed, the version that removed it, and the rule that
/// reports its findings since, if one does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemovedRule {
    id: &'static str,
    removed_in: &'static str,
    merged_into: Option<RuleId>,
}

impl RemovedRule {
    const fn new(id: &'static str, removed_in: &'static str) -> Self {
        Self {
            id,
            removed_in,
            merged_into: None,
        }
    }

    const fn merged(id: &'static str, removed_in: &'static str, into: RuleId) -> Self {
        Self {
            id,
            removed_in,
            merged_into: Some(into),
        }
    }

    /// Every removed rule, in ID order.
    pub fn all() -> &'static [RemovedRule] {
        REMOVED_RULES
    }

    /// The removed rule with exactly this ID, if there is one. The match is
    /// on the canonical upper-case form: an ID that a user wrote is read
    /// through [`WrittenRuleId`](crate::rules::WrittenRuleId), which ignores
    /// letter case.
    pub fn find(id: &str) -> Option<&'static RemovedRule> {
        REMOVED_RULES.iter().find(|removed| removed.id == id)
    }

    /// The rule's ID, such as `PGM023`.
    pub fn id(&self) -> &'static str {
        self.id
    }

    /// The version that removed the rule, such as `3.0`.
    pub fn removed_in(&self) -> &'static str {
        self.removed_in
    }

    /// The rule that reports what this one did, when it was merged into
    /// another rule.
    pub fn merged_into(&self) -> Option<RuleId> {
        self.merged_into
    }

    /// States that the rule was removed and in which version.
    pub fn notice(&self) -> String {
        format!("rule {} was removed in {}", self.id, self.removed_in)
    }

    /// The warning for a mention of the rule in the configuration setting
    /// `setting`, such as `rules.disabled`.
    pub fn warning(&self, setting: &str) -> String {
        format!(
            "Warning: rule '{}' in {setting} was removed in {} and is ignored",
            self.id, self.removed_in
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pgm023_is_removed_in_3_0() {
        let removed = RemovedRule::find("PGM023").expect("PGM023 is a removed rule");

        assert_eq!(
            removed.warning("rules.disabled"),
            "Warning: rule 'PGM023' in rules.disabled was removed in 3.0 and is ignored"
        );
        assert_eq!(removed.notice(), "rule PGM023 was removed in 3.0");
    }

    #[test]
    fn pgm012_is_removed_in_3_0() {
        let removed = RemovedRule::find("PGM012").expect("PGM012 is a removed rule");

        assert_eq!(
            removed.warning("rules.enabled"),
            "Warning: rule 'PGM012' in rules.enabled was removed in 3.0 and is ignored"
        );
        assert_eq!(removed.notice(), "rule PGM012 was removed in 3.0");
    }

    #[test]
    fn pgm025_is_removed_in_3_0() {
        let removed = RemovedRule::find("PGM025").expect("PGM025 is a removed rule");

        assert_eq!(
            removed.warning("rules.disabled"),
            "Warning: rule 'PGM025' in rules.disabled was removed in 3.0 and is ignored"
        );
        assert_eq!(removed.notice(), "rule PGM025 was removed in 3.0");
    }

    #[test]
    fn pgm026_is_removed_in_3_0() {
        let removed = RemovedRule::find("PGM026").expect("PGM026 is a removed rule");

        assert_eq!(
            removed.warning("rules.disabled"),
            "Warning: rule 'PGM026' in rules.disabled was removed in 3.0 and is ignored"
        );
        assert_eq!(removed.notice(), "rule PGM026 was removed in 3.0");
    }

    #[test]
    fn pgm027_is_removed_in_3_0() {
        let removed = RemovedRule::find("PGM027").expect("PGM027 is a removed rule");

        assert_eq!(
            removed.warning("rules.disabled"),
            "Warning: rule 'PGM027' in rules.disabled was removed in 3.0 and is ignored"
        );
        assert_eq!(removed.notice(), "rule PGM027 was removed in 3.0");
    }

    #[test]
    fn pgm202_is_removed_in_3_0() {
        let removed = RemovedRule::find("PGM202").expect("PGM202 is a removed rule");

        assert_eq!(
            removed.warning("rules.disabled"),
            "Warning: rule 'PGM202' in rules.disabled was removed in 3.0 and is ignored"
        );
        assert_eq!(removed.notice(), "rule PGM202 was removed in 3.0");
    }

    #[test]
    fn pgm204_is_removed_in_3_0() {
        let removed = RemovedRule::find("PGM204").expect("PGM204 is a removed rule");

        assert_eq!(
            removed.warning("rules.disabled"),
            "Warning: rule 'PGM204' in rules.disabled was removed in 3.0 and is ignored"
        );
        assert_eq!(removed.notice(), "rule PGM204 was removed in 3.0");
    }

    #[test]
    fn pgm301_is_removed_in_3_0() {
        let removed = RemovedRule::find("PGM301").expect("PGM301 is a removed rule");

        assert_eq!(
            removed.warning("rules.disabled"),
            "Warning: rule 'PGM301' in rules.disabled was removed in 3.0 and is ignored"
        );
        assert_eq!(removed.notice(), "rule PGM301 was removed in 3.0");
    }

    #[test]
    fn pgm303_is_removed_in_3_0() {
        let removed = RemovedRule::find("PGM303").expect("PGM303 is a removed rule");

        assert_eq!(
            removed.warning("rules.disabled"),
            "Warning: rule 'PGM303' in rules.disabled was removed in 3.0 and is ignored"
        );
        assert_eq!(removed.notice(), "rule PGM303 was removed in 3.0");
    }

    #[test]
    fn pgm507_is_removed_in_3_0() {
        let removed = RemovedRule::find("PGM507").expect("PGM507 is a removed rule");

        assert_eq!(
            removed.warning("rules.disabled"),
            "Warning: rule 'PGM507' in rules.disabled was removed in 3.0 and is ignored"
        );
        assert_eq!(removed.notice(), "rule PGM507 was removed in 3.0");
    }

    #[test]
    fn pgm901_is_removed_in_3_0() {
        let removed = RemovedRule::find("PGM901").expect("PGM901 is a removed rule");

        assert_eq!(
            removed.warning("rules.disabled"),
            "Warning: rule 'PGM901' in rules.disabled was removed in 3.0 and is ignored"
        );
        assert_eq!(removed.notice(), "rule PGM901 was removed in 3.0");
    }

    #[test]
    fn an_existing_rule_and_an_unknown_id_are_not_removed_rules() {
        assert_eq!(RemovedRule::find("PGM001"), None);
        assert_eq!(RemovedRule::find("PGM999"), None);
        assert_eq!(RemovedRule::find("PGM028"), None);
    }

    #[test]
    fn find_matches_the_canonical_upper_case_id_only() {
        assert_eq!(RemovedRule::find("pgm023"), None);
        assert_eq!(RemovedRule::find("Pgm023"), None);
    }

    #[test]
    fn four_removed_rules_were_merged_into_another_rule() {
        let merged: Vec<(&str, RuleId)> = RemovedRule::all()
            .iter()
            .filter_map(|removed| Some((removed.id(), removed.merged_into()?)))
            .collect();

        assert_eq!(
            merged,
            [
                ("PGM026", RuleId::Pgm024),
                ("PGM202", RuleId::Pgm201),
                ("PGM204", RuleId::Pgm203),
                ("PGM303", RuleId::Pgm302),
            ]
        );
    }

    #[test]
    fn removed_rules_are_listed_in_id_order_without_repeats() {
        let ids: Vec<&str> = RemovedRule::all().iter().map(RemovedRule::id).collect();

        assert!(ids.windows(2).all(|pair| pair[0] < pair[1]), "{ids:?}");
    }

    #[test]
    fn no_removed_rule_is_still_a_rule() {
        for removed in REMOVED_RULES {
            assert!(
                removed.id().parse::<RuleId>().is_err(),
                "{} is in REMOVED_RULES but RuleId still has it",
                removed.id()
            );
        }
    }
}
