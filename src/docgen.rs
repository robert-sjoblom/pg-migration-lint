//! Documentation generator for `docs/rules.md`.
//!
//! Feature-gated behind `--features docgen`. Reads rule metadata from
//! [`RuleId`] and each rule's body from [`Rule::explain`] (the markdown in
//! `src/rules/docs/`), renders them through a minijinja template, and
//! exposes an insta snapshot test that fails when the generated output
//! drifts. The same module also checks `SPEC.md` against the binary.

use std::path::Path;

use minijinja::Environment;
use minijinja::syntax::SyntaxConfig;
use minijinja::value::Serde;
use serde::Serialize;
use strum::IntoEnumIterator;

use crate::rules::{RemovedRule, Rule, RuleId};

/// Error type for documentation generation.
#[derive(Debug, thiserror::Error)]
pub enum DocgenError {
    /// Template rendering failed.
    #[error("template error: {0}")]
    Template(#[from] minijinja::Error),
    /// I/O error reading example files or templates.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Top-level context passed to the template.
#[derive(Debug, Serialize)]
pub struct DocsContext {
    /// Total number of rules (for the intro line).
    pub rule_count: usize,
    /// Rule families in display order.
    pub families: Vec<FamilyContext>,
    /// Flat list of all rules (for the rule table).
    pub all_rules: Vec<RuleEntry>,
    /// The rules that were removed (for the removed-rules table).
    pub removed_rules: Vec<RemovedRuleEntry>,
    /// The rules that run only when `rules.enabled` lists them.
    pub opt_in_rules: Vec<RuleEntry>,
}

/// A family of related rules (e.g. "0xx — Unsafe DDL Rules").
#[derive(Debug, Serialize)]
pub struct FamilyContext {
    /// Full heading text (e.g. "0xx — Unsafe DDL Rules").
    pub heading: String,
    /// Optional intro paragraph below the family heading.
    pub intro: Option<String>,
    /// Rules in this family.
    pub rules: Vec<RuleEntry>,
}

/// A single rule entry.
#[derive(Debug, Clone, Serialize)]
pub struct RuleEntry {
    /// Rule ID (e.g. "PGM001").
    pub id: String,
    /// Lowercase anchor for Jekyll (e.g. "pgm001").
    pub anchor: String,
    /// Short description from the rule.
    pub description: String,
    /// Title-case severity (e.g. "Critical").
    pub severity: String,
    /// Full body content (markdown with examples inline).
    pub body: String,
    /// Whether the rule is off unless `rules.enabled` lists it.
    pub opt_in: bool,
}

/// A removed rule.
#[derive(Debug, Clone, Serialize)]
pub struct RemovedRuleEntry {
    /// Rule ID (e.g. "PGM026").
    pub id: String,
    /// The version that removed it (e.g. "3.0").
    pub removed_in: String,
    /// The rule it was merged into, if any.
    pub merged_into: Option<RuleLink>,
}

/// A rule's ID and the anchor of its section.
#[derive(Debug, Clone, Serialize)]
pub struct RuleLink {
    /// Rule ID (e.g. "PGM024").
    pub id: String,
    /// Lowercase anchor for Jekyll (e.g. "pgm024").
    pub anchor: String,
}

/// Family metadata: heading text and optional intro paragraph.
struct FamilyMeta {
    prefix: &'static str,
    heading: &'static str,
    intro: Option<&'static str>,
}

/// Ordered list of families with their display metadata.
const FAMILIES: &[FamilyMeta] = &[
    FamilyMeta {
        prefix: "0xx",
        heading: "0xx — Unsafe DDL Rules",
        intro: None,
    },
    FamilyMeta {
        prefix: "1xx",
        heading: "1xx — Type Anti-pattern Rules",
        intro: Some(
            "These rules flag column types that should be avoided per the PostgreSQL wiki's [\"Don't Do This\"](https://wiki.postgresql.org/wiki/Don't_Do_This) recommendations.",
        ),
    },
    FamilyMeta {
        prefix: "2xx",
        heading: "2xx — Destructive Operation Rules",
        intro: None,
    },
    FamilyMeta {
        prefix: "3xx",
        heading: "3xx — DML in Migration Rules",
        intro: None,
    },
    FamilyMeta {
        prefix: "4xx",
        heading: "4xx — Idempotency Guard Rules",
        intro: None,
    },
    FamilyMeta {
        prefix: "5xx",
        heading: "5xx — Schema Design Rules",
        intro: None,
    },
    FamilyMeta {
        prefix: "9xx",
        heading: "9xx — Meta-behavior Rules",
        intro: None,
    },
];

fn anchor(id: &str) -> String {
    id.to_lowercase()
}

fn family_of(id: &str) -> Option<&'static FamilyMeta> {
    let digit = id.get(3..4)?;
    FAMILIES
        .iter()
        .find(|family| family.prefix.starts_with(digit))
}

/// Build the template context from all rule IDs and their markdown bodies.
pub fn build_context() -> DocsContext {
    let all_rules: Vec<RuleEntry> = RuleId::iter()
        .map(|id| {
            let id_str = id.to_string();
            RuleEntry {
                anchor: anchor(&id_str),
                id: id_str,
                description: id.description().to_string(),
                severity: id.default_severity().title_case().to_string(),
                body: id.explain().trim_end().to_string(),
                opt_in: !id.default_enabled(),
            }
        })
        .collect();

    // Group into families
    let mut families = Vec::new();
    for meta in FAMILIES {
        let rules: Vec<RuleEntry> = all_rules
            .iter()
            .filter(|r| family_of(&r.id).is_some_and(|family| family.prefix == meta.prefix))
            .cloned()
            .collect();

        if !rules.is_empty() {
            families.push(FamilyContext {
                heading: meta.heading.to_string(),
                intro: meta.intro.map(|s| s.to_string()),
                rules,
            });
        }
    }

    let rule_count = all_rules.len();
    let opt_in_rules = all_rules.iter().filter(|r| r.opt_in).cloned().collect();
    let removed_rules = RemovedRule::all()
        .iter()
        .map(|removed| RemovedRuleEntry {
            id: removed.id().to_string(),
            removed_in: removed.removed_in().to_string(),
            merged_into: removed.merged_into().map(|rule| RuleLink {
                id: rule.to_string(),
                anchor: anchor(rule.as_str()),
            }),
        })
        .collect();

    DocsContext {
        rule_count,
        families,
        all_rules,
        removed_rules,
        opt_in_rules,
    }
}

/// Render the docs context through the template.
pub fn render(context: &DocsContext, template_path: &Path) -> Result<String, DocgenError> {
    let template_source = std::fs::read_to_string(template_path)?;

    let mut env = Environment::new();
    env.set_syntax(
        SyntaxConfig::builder()
            .trim_blocks(true)
            .lstrip_blocks(true)
            .build()?,
    );
    env.add_template("rules.md.j2", &template_source)?;

    let tmpl = env.get_template("rules.md.j2")?;
    let rendered = tmpl.render(Serde(context))?;

    Ok(rendered)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project_root() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
    }

    #[test]
    fn docs_rules_md() {
        let template_path = project_root().join("docs/rules.md.j2");

        let ctx = build_context();
        let rendered = render(&ctx, &template_path).expect("render should succeed");

        insta::assert_snapshot!("rules_md", rendered);
    }

    fn rendered_rules_page() -> String {
        render(&build_context(), &project_root().join("docs/rules.md.j2"))
            .expect("render should succeed")
    }

    fn lines_starting_with(page: &str, start: &str) -> usize {
        page.lines().filter(|line| line.starts_with(start)).count()
    }

    #[test]
    fn the_rule_table_has_one_row_per_rule() {
        let page = rendered_rules_page();

        for id in RuleId::iter() {
            let row_start = format!("| [{id}](#{}) | ", anchor(id.as_str()));
            assert_eq!(lines_starting_with(&page, &row_start), 1, "{id}");
        }
    }

    #[test]
    fn every_rule_in_the_table_has_a_section() {
        let context = build_context();
        let rules_with_a_section: usize = context
            .families
            .iter()
            .map(|family| family.rules.len())
            .sum();

        assert_eq!(rules_with_a_section, context.all_rules.len());
    }

    #[test]
    fn the_removed_rules_table_has_one_row_per_removed_rule() {
        let page = rendered_rules_page();

        for removed in RemovedRule::all() {
            let row_start = format!("| {} | ", removed.id());
            assert_eq!(
                lines_starting_with(&page, &row_start),
                1,
                "{}",
                removed.id()
            );
        }
    }

    #[test]
    fn a_pipe_in_a_rule_title_is_escaped_in_the_rule_table() {
        let mut context = build_context();
        context.all_rules[0].description = "CREATE INDEX a|b".to_string();

        let page = render(&context, &project_root().join("docs/rules.md.j2"))
            .expect("render should succeed");

        assert!(
            page.contains("| CREATE INDEX a\\|b |\n"),
            "the row of {} does not escape the pipe",
            context.all_rules[0].id
        );
    }

    /// Rule sections of `SPEC.md`, keyed by rule ID: heading title and the
    /// section body up to the next `###`/`####` heading.
    fn spec_rule_sections(spec: &str) -> std::collections::HashMap<&str, (&str, String)> {
        let mut sections = std::collections::HashMap::new();
        let mut current: Option<(&str, &str)> = None;
        let mut body = String::new();

        for line in spec.lines() {
            if line.starts_with("### ") || line.starts_with("#### ") {
                if let Some((id, title)) = current.take() {
                    let previous = sections.insert(id, (title, std::mem::take(&mut body)));
                    assert!(previous.is_none(), "SPEC.md has two `#### {id}` headings");
                }
                if let Some(rest) = line.strip_prefix("#### PGM")
                    && let (Some(digits), Some(tail)) = (rest.get(..3), rest.get(3..))
                    && digits.chars().all(|c| c.is_ascii_digit())
                    && let Some(title) = tail.strip_prefix(" — ")
                {
                    current = Some((&line[5..11], title));
                }
                continue;
            }
            if current.is_some() {
                body.push_str(line);
                body.push('\n');
            }
        }
        if let Some((id, title)) = current {
            let previous = sections.insert(id, (title, body));
            assert!(previous.is_none(), "SPEC.md has two `#### {id}` headings");
        }
        sections
    }

    #[test]
    fn spec_rule_sections_match_the_binary() {
        let spec =
            std::fs::read_to_string(project_root().join("SPEC.md")).expect("SPEC.md readable");
        let sections = spec_rule_sections(&spec);
        let mut failures = Vec::new();

        if sections.len() != RuleId::iter().count() {
            failures.push(format!(
                "SPEC.md has {} rule headings, RuleId has {} variants",
                sections.len(),
                RuleId::iter().count()
            ));
        }

        for id in RuleId::iter() {
            let Some((title, body)) = sections.get(id.as_str()) else {
                failures.push(format!("{id}: no `#### {id} — ...` heading in SPEC.md"));
                continue;
            };

            if body
                .lines()
                .any(|l| l.trim_start().starts_with("- **Why**"))
            {
                failures.push(format!(
                    "{id}: SPEC section has a **Why** bullet; rationale lives only in src/rules/docs/{}.md",
                    id.as_str().to_lowercase()
                ));
            }

            let plain_title = title.replace('`', "");
            if plain_title != id.description() {
                failures.push(format!(
                    "{id}: SPEC heading {plain_title:?} != DESCRIPTION {:?}",
                    id.description()
                ));
            }

            match body
                .lines()
                .find_map(|l| l.strip_prefix("- **Severity**: "))
            {
                None => failures.push(format!("{id}: no `- **Severity**:` bullet")),
                Some(rest) => {
                    let first = rest
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .trim_end_matches(['.', ',', ';']);
                    let expected = id.default_severity().to_string();
                    if first != expected {
                        failures.push(format!(
                            "{id}: SPEC severity {first:?} != DEFAULT_SEVERITY {expected:?}"
                        ));
                    }
                }
            }
        }

        assert!(
            failures.is_empty(),
            "SPEC.md drifted from the binary:\n{}",
            failures.join("\n")
        );
    }
}
