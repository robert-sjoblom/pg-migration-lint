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
    // PGM024 puts what PGM026 said into the findings it had in 2.x (#552),
    // so a user who had PGM026 disabled gets no finding back.
    RemovedRule::merged_into_existing_findings("PGM026", "3.0", RuleId::Pgm024),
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
    successor: Option<Successor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Successor {
    rule: RuleId,
    reports_the_removed_rule_in: SuccessorFindings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SuccessorFindings {
    New,
    Existing,
}

impl RemovedRule {
    const fn new(id: &'static str, removed_in: &'static str) -> Self {
        Self {
            id,
            removed_in,
            successor: None,
        }
    }

    const fn merged(id: &'static str, removed_in: &'static str, into: RuleId) -> Self {
        Self {
            id,
            removed_in,
            successor: Some(Successor {
                rule: into,
                reports_the_removed_rule_in: SuccessorFindings::New,
            }),
        }
    }

    const fn merged_into_existing_findings(
        id: &'static str,
        removed_in: &'static str,
        into: RuleId,
    ) -> Self {
        Self {
            id,
            removed_in,
            successor: Some(Successor {
                rule: into,
                reports_the_removed_rule_in: SuccessorFindings::Existing,
            }),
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
        self.successor.map(|successor| successor.rule)
    }

    /// What `--explain` says about the rule: that it was removed and in which
    /// version, and for a merged rule which rule to ask about.
    pub fn notice(&self) -> String {
        match self.merged_into() {
            Some(successor) => format!(
                "rule {} was merged into {successor} in {}. Run --explain {successor}",
                self.id, self.removed_in
            ),
            None => format!("rule {} was removed in {}", self.id, self.removed_in),
        }
    }

    /// The warning for a mention of the rule in the `[rules]` list `list`.
    /// For a merged rule it names the rule to write in that list, or says
    /// that `rules.disabled` already has it (`successor`), or that no finding
    /// comes back for the entry.
    pub fn warning(&self, list: RulesList, successor: SuccessorInRulesDisabled) -> String {
        let Some(Successor {
            rule: successor_id,
            reports_the_removed_rule_in,
        }) = self.successor
        else {
            return format!(
                "Warning: rule '{}' in {list} was removed in {} and is ignored",
                self.id, self.removed_in
            );
        };
        let advice = match list {
            RulesList::Disabled if successor == SuccessorInRulesDisabled::Listed => {
                format!("{successor_id} is already disabled, so delete the entry.")
            }
            RulesList::Disabled if reports_the_removed_rule_in == SuccessorFindings::Existing => {
                "It adds no finding to PGM024, so delete the entry.".to_string()
            }
            RulesList::Disabled => format!(
                "To keep its findings off, disable {successor_id}. \
                 That turns off everything else {successor_id} reports too."
            ),
            RulesList::Enabled if successor_id.default_enabled() => {
                format!("{successor_id} is on by default, so delete the entry.")
            }
            RulesList::Enabled => format!("Write {successor_id} to turn its findings on."),
        };
        format!(
            "Warning: rule '{}' in {list} was merged into {successor_id} in {} and is ignored. {advice}",
            self.id, self.removed_in
        )
    }
}

/// Whether `rules.disabled` lists the rule that a removed rule was merged
/// into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuccessorInRulesDisabled {
    /// The rule has a successor and `rules.disabled` lists it.
    Listed,
    /// The rule has no successor, or `rules.disabled` does not list it.
    NotListed,
}

/// A list of rule IDs in the `[rules]` section of the configuration file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RulesList {
    /// `rules.disabled`
    Disabled,
    /// `rules.enabled`
    Enabled,
}

impl std::fmt::Display for RulesList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Disabled => "rules.disabled",
            Self::Enabled => "rules.enabled",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES_MERGED_INTO_EXISTING_FINDINGS: [&str; 1] = ["PGM026"];

    const SUCCESSOR_OF_EACH_REMOVED_RULE: [(&str, Option<&str>); 11] = [
        ("PGM012", None),
        ("PGM023", None),
        ("PGM025", None),
        ("PGM026", Some("PGM024")),
        ("PGM027", None),
        ("PGM202", Some("PGM201")),
        ("PGM204", Some("PGM203")),
        ("PGM301", None),
        ("PGM303", Some("PGM302")),
        ("PGM507", None),
        ("PGM901", None),
    ];

    fn texts_of_each_removed_rule(text: impl Fn(&RemovedRule) -> String) -> Vec<String> {
        RemovedRule::all().iter().map(text).collect()
    }

    fn expected_texts(
        merged: impl Fn(&str, &str) -> String,
        removed: impl Fn(&str) -> String,
    ) -> Vec<String> {
        SUCCESSOR_OF_EACH_REMOVED_RULE
            .iter()
            .map(|(id, successor)| match successor {
                Some(successor) => merged(id, successor),
                None => removed(id),
            })
            .collect()
    }

    #[test]
    fn the_rules_disabled_warning_of_each_merged_rule_says_to_disable_its_successor_when_findings_come_back()
     {
        assert_eq!(
            texts_of_each_removed_rule(
                |rule| rule.warning(RulesList::Disabled, SuccessorInRulesDisabled::NotListed)
            ),
            expected_texts(
                |id, successor| if RULES_MERGED_INTO_EXISTING_FINDINGS.contains(&id) {
                    format!(
                        "Warning: rule '{id}' in rules.disabled was merged into {successor} in \
                         3.0 and is ignored. It adds no finding to PGM024, so delete the entry."
                    )
                } else {
                    format!(
                        "Warning: rule '{id}' in rules.disabled was merged into {successor} in \
                         3.0 and is ignored. To keep its findings off, disable {successor}. That \
                         turns off everything else {successor} reports too."
                    )
                },
                |id| format!(
                    "Warning: rule '{id}' in rules.disabled was removed in 3.0 and is ignored"
                ),
            )
        );
    }

    #[test]
    fn the_rules_enabled_warning_of_each_merged_rule_says_its_successor_is_on_by_default() {
        assert_eq!(
            texts_of_each_removed_rule(
                |rule| rule.warning(RulesList::Enabled, SuccessorInRulesDisabled::NotListed)
            ),
            expected_texts(
                |id, successor| format!(
                    "Warning: rule '{id}' in rules.enabled was merged into {successor} in 3.0 \
                     and is ignored. {successor} is on by default, so delete the entry."
                ),
                |id| format!(
                    "Warning: rule '{id}' in rules.enabled was removed in 3.0 and is ignored"
                ),
            )
        );
    }

    #[test]
    fn the_rules_disabled_warning_of_each_merged_rule_whose_successor_is_disabled_says_to_delete_the_entry()
     {
        assert_eq!(
            texts_of_each_removed_rule(|rule| {
                rule.warning(RulesList::Disabled, SuccessorInRulesDisabled::Listed)
            }),
            expected_texts(
                |id, successor| format!(
                    "Warning: rule '{id}' in rules.disabled was merged into {successor} in 3.0 \
                     and is ignored. {successor} is already disabled, so delete the entry."
                ),
                |id| format!(
                    "Warning: rule '{id}' in rules.disabled was removed in 3.0 and is ignored"
                ),
            )
        );
    }

    #[test]
    fn the_rules_enabled_warning_of_a_merged_rule_is_the_same_when_its_successor_is_disabled() {
        for removed in RemovedRule::all() {
            assert_eq!(
                removed.warning(RulesList::Enabled, SuccessorInRulesDisabled::Listed),
                removed.warning(RulesList::Enabled, SuccessorInRulesDisabled::NotListed)
            );
        }
    }

    #[test]
    fn the_explain_notice_of_each_merged_rule_points_to_explain_of_its_successor() {
        assert_eq!(
            texts_of_each_removed_rule(RemovedRule::notice),
            expected_texts(
                |id, successor| format!(
                    "rule {id} was merged into {successor} in 3.0. Run --explain {successor}"
                ),
                |id| format!("rule {id} was removed in 3.0"),
            )
        );
    }

    #[test]
    fn the_rules_enabled_warning_of_a_rule_merged_into_an_opt_in_rule_says_to_write_that_rule() {
        let merged_into_an_opt_in_rule = RemovedRule::merged("PGM999", "3.0", RuleId::Pgm402);

        assert_eq!(
            merged_into_an_opt_in_rule
                .warning(RulesList::Enabled, SuccessorInRulesDisabled::NotListed),
            "Warning: rule 'PGM999' in rules.enabled was merged into PGM402 in 3.0 and is \
             ignored. Write PGM402 to turn its findings on."
        );
    }

    #[test]
    fn only_pgm026_was_merged_into_findings_its_successor_already_had() {
        let merged_into_existing_findings: Vec<&str> = RemovedRule::all()
            .iter()
            .filter(|removed| {
                removed.successor.is_some_and(|successor| {
                    successor.reports_the_removed_rule_in == SuccessorFindings::Existing
                })
            })
            .map(RemovedRule::id)
            .collect();

        assert_eq!(
            merged_into_existing_findings,
            RULES_MERGED_INTO_EXISTING_FINDINGS
        );
    }

    #[test]
    fn every_removed_rule_is_found_by_its_id() {
        for removed in RemovedRule::all() {
            assert_eq!(RemovedRule::find(removed.id()), Some(removed));
        }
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
