//! Rule engine and lint context
//!
//! Each rule implements the `Rule` trait and checks for specific migration safety issues.
//! Rules receive IR nodes and catalog state, returning findings with severity levels.

use crate::parser::ir::{IrNode, Located, SourceSpan};
pub use crate::rules::finding::{
    Finding, FindingLocation, dedup_findings, group_repeated_findings,
};
pub use crate::rules::lint_context::{LintContext, RestOfFile};
pub use crate::rules::removed::RemovedRule;
pub use crate::rules::rule_id::RuleId;
pub use crate::rules::severity::Severity;
pub use crate::rules::transaction_window::{
    TransactionWindow, TransactionWindowKind, TransactionWindows,
};
pub use crate::rules::written_rule_id::{UnknownRuleId, WrittenRuleId};

/// Base URL of the hosted rule reference (GitHub Pages).
///
/// Cross-references inside `src/rules/docs/*.md` link here, so
/// `rule_docs_tests` checks the markdown against this constant.
pub const DOCS_BASE_URL: &str = "https://robert-sjoblom.github.io/pg-migration-lint/rules";

mod alter_table_check;
mod column_type_check;
mod drop_column_check;
mod existing_table_check;
mod finding;
mod fn_volatility;
#[cfg(test)]
mod fn_volatility_tests;
mod lint_context;
mod partition_parent_lock;
mod removed;
mod reserved_keywords;
#[cfg(test)]
mod reserved_keywords_tests;
#[cfg(test)]
mod rule_doc_examples_tests;
#[cfg(test)]
mod rule_docs_tests;
mod rule_id;
mod severity;
#[cfg(test)]
mod test_helpers;
mod transaction_window;
#[cfg(test)]
mod unseen_table_tests;
mod using_index;
mod written_rule_id;

// 0xx — Unsafe DDL
mod pgm001;
mod pgm002;
mod pgm003;
mod pgm004;
mod pgm005;
mod pgm006;
mod pgm007;
mod pgm008;
mod pgm009;
mod pgm010;
mod pgm011;
mod pgm013;
mod pgm014;
mod pgm015;
mod pgm016;
mod pgm017;
mod pgm018;
mod pgm019;
mod pgm020;
mod pgm021;
mod pgm022;
mod pgm024;

// 1xx — Type anti-patterns
mod pgm101;
mod pgm102;
mod pgm103;
mod pgm104;
mod pgm105;
mod pgm106;
mod pgm107;
mod pgm108;
mod pgm109;

// 2xx — Destructive operations
mod pgm201;
mod pgm203;
mod pgm205;

// 3xx — DML in migrations
mod pgm302;

// 4xx — Idempotency guards
mod pgm401;
mod pgm402;
mod pgm403;

// 5xx — Schema design & informational
mod pgm501;
mod pgm502;
mod pgm503;
mod pgm504;
mod pgm505;
mod pgm506;
mod pgm508;
mod pgm509;
mod pgm902;

/// Trait that every rule implements.
pub trait Rule: Send + Sync {
    /// Stable rule identifier.
    fn id(&self) -> RuleId;

    /// Default severity for this rule.
    fn default_severity(&self) -> Severity;

    /// Human-readable short description.
    fn description(&self) -> &'static str;

    /// Detailed explanation for --explain. Includes failure mode, example, fix.
    fn explain(&self) -> &'static str;

    /// Run the rule against a single migration unit.
    ///
    /// `statements` are the IR nodes for the unit being linted.
    /// `ctx` provides catalog state and changed-file context.
    ///
    /// Returns findings, typically with severity from `default_severity()`.
    /// Some rules (PGM006, PGM007, PGM020, PGM024, PGM302) use per-finding
    /// severity.
    /// The caller handles suppression filtering.
    fn check(&self, statements: &[Located<IrNode>], ctx: &LintContext<'_>) -> Vec<Finding>;

    /// Convenience method to construct a Finding with this rule's ID and default severity.
    fn make_finding(&self, message: String, file: &std::path::Path, span: &SourceSpan) -> Finding {
        Finding::new(self.id(), self.default_severity(), message, file, span)
    }
}

/// Controls which tables a rule considers "existing".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableScope {
    /// Table must be an existing one (`LintContext::is_existing_table`): in
    /// catalog_before or unseen, AND not in tables_created_in_change.
    /// For locking/performance rules where brand-new tables are exempt.
    ExcludeCreatedInChange,
    /// Table must exist in catalog_before only.
    /// For side-effect/integrity rules where the warning matters even if the
    /// table was created earlier in the same set of changed files.
    AnyPreExisting,
}

#[cfg(test)]
mod tests {
    use strum::{IntoEnumIterator, VariantArray};

    use crate::catalog::builder::CatalogBuilder;
    use crate::input::TransactionMode;
    use crate::parser::ir::TransactionControl;
    use crate::rules::rule_id::RuleId;
    use crate::rules::severity::Severity;
    use crate::rules::test_helpers::{lint_ctx, located_at};

    use super::*;

    #[test]
    fn test_severity_ordering() {
        assert!(Severity::Info < Severity::Minor);
        assert!(Severity::Minor < Severity::Major);
        assert!(Severity::Major < Severity::Critical);
        assert!(Severity::Critical < Severity::Blocker);
    }

    #[test]
    fn test_all_rules_have_valid_description() {
        for id in RuleId::lint_rules() {
            let desc = id.description();
            assert!(desc.len() > 10, "{id} description too short: {desc:?}");
        }
    }

    #[test]
    fn test_severity_parse() {
        assert_eq!(Severity::parse("blocker"), Some(Severity::Blocker));
        assert_eq!(Severity::parse("critical"), Some(Severity::Critical));
        assert_eq!(Severity::parse("major"), Some(Severity::Major));
        assert_eq!(Severity::parse("minor"), Some(Severity::Minor));
        assert_eq!(Severity::parse("info"), Some(Severity::Info));
        // Case-insensitive
        assert_eq!(Severity::parse("CRITICAL"), Some(Severity::Critical));
        assert_eq!(Severity::parse("Blocker"), Some(Severity::Blocker));
        // Invalid
        assert_eq!(Severity::parse("garbage"), None);
        assert_eq!(Severity::parse("none"), None);
    }

    #[test]
    fn test_rule_id_display_round_trip() {
        // Every variant should survive Display → FromStr round-trip
        for id in RuleId::iter() {
            let s = id.to_string();
            let parsed: RuleId = s.parse().unwrap_or_else(|_| panic!("failed to parse {s}"));
            assert_eq!(id, parsed, "round-trip failed for {s}");
            assert_eq!(id.as_str(), s.as_str());
        }
        assert_eq!(RuleId::iter().count(), 47);
    }

    #[test]
    fn test_rule_id_from_str_unknown() {
        assert!("PGM000".parse::<RuleId>().is_err());
        assert!("PGM999".parse::<RuleId>().is_err());
        assert!("garbage".parse::<RuleId>().is_err());
    }

    #[test]
    fn rule_id_from_str_reads_the_canonical_upper_case_form_only() {
        assert!("pgm001".parse::<RuleId>().is_err());
        assert!("Pgm001".parse::<RuleId>().is_err());
    }

    #[test]
    fn test_rule_id_ordering() {
        // Variants are ordered by declaration order
        assert!(RuleId::Pgm017 < RuleId::Pgm101);
        assert!(RuleId::Pgm106 < RuleId::Pgm201);
        assert!(RuleId::Pgm201 < RuleId::Pgm302);
        assert!(RuleId::Pgm302 < RuleId::Pgm401);
        assert!(RuleId::Pgm402 < RuleId::Pgm501);
        assert!(RuleId::Pgm509 < RuleId::Pgm902);
        // Within a family
        assert!(RuleId::Pgm001 < RuleId::Pgm017);
    }

    #[test]
    fn test_rule_id_serialize_json() {
        let id = RuleId::Pgm003;
        let json = serde_json::to_string(&id).expect("serialize");
        assert_eq!(json, "\"PGM003\"");
    }

    #[test]
    fn test_parse_rule_id_error_display() {
        let err = "BOGUS".parse::<RuleId>().unwrap_err();
        assert_eq!(err.to_string(), "Matching variant not found");
    }

    #[test]
    fn no_rule_reports_transaction_control() {
        let catalog = CatalogBuilder::new().build();
        let statements: Vec<Located<IrNode>> = [
            TransactionControl::Begin,
            TransactionControl::Commit,
            TransactionControl::Rollback,
        ]
        .into_iter()
        .zip(1..)
        .map(|(control, line)| located_at(IrNode::TransactionControl(control), line))
        .collect();

        for &mode in TransactionMode::VARIANTS {
            lint_ctx!(ctx, &catalog, &catalog, "migrations/002.sql", mode: mode);
            for rule in RuleId::iter() {
                let findings = rule.check(&statements, &ctx);
                assert!(findings.is_empty(), "{rule} under {mode:?}: {findings:?}");
            }
        }
    }
}
