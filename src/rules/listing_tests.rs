//! Keeps rules from joining a list of names into a message by hand.
//!
//! A hand-written join has no bound, so one long list repeated across many
//! findings makes the report grow with the square of the input.
//! `crate::rules::listing` writes a bounded list; this scans the rule sources
//! for joins that go around it.

use std::path::Path;

/// A join in rule code that is not a list of names in a message, or whose
/// length the grammar or a small constant bounds.
struct BoundedJoin {
    file: &'static str,
    /// Text of the line that holds the join, without its indentation.
    line: &'static str,
    reason: &'static str,
}

/// Keep this short. A list of names in a message goes through
/// `crate::rules::listing`, whatever its usual length.
const BOUNDED_JOINS: &[BoundedJoin] = &[];

const HAND_WRITTEN_JOINS: [&str; 5] = [".join(", ".concat(", ":?}", "#?}", "collect::<String>()"];

const HELPER_MODULE: &str = "listing.rs";

fn is_test_only_file(file_name: &str) -> bool {
    file_name.ends_with("_tests.rs") || file_name == "test_helpers.rs"
}

/// The lines of `source` before its inline test module (`#[cfg(test)]` and
/// then `mod <name> {`), numbered from 1. A `#[cfg(test)] mod <name>;`
/// declaration of a module in another file does not end them.
fn library_lines(source: &str) -> impl Iterator<Item = (usize, &str)> {
    let lines: Vec<&str> = source.lines().collect();
    let test_module_start = lines
        .windows(2)
        .position(|pair| pair[0].trim() == "#[cfg(test)]" && opens_an_inline_module(pair[1]))
        .unwrap_or(lines.len());
    lines
        .into_iter()
        .take(test_module_start)
        .enumerate()
        .map(|(index, line)| (index + 1, line))
}

fn opens_an_inline_module(line: &str) -> bool {
    let line = line.trim();
    line.starts_with("mod ") && line.ends_with('{')
}

fn is_allowed(allowed: &[BoundedJoin], file_name: &str, line: &str) -> bool {
    allowed
        .iter()
        .any(|join| join.file == file_name && join.line == line.trim())
}

fn hand_written_joins(file_name: &str, source: &str, allowed: &[BoundedJoin]) -> Vec<String> {
    library_lines(source)
        .filter(|(_, line)| !line.trim_start().starts_with("//"))
        .filter(|(_, line)| HAND_WRITTEN_JOINS.iter().any(|join| line.contains(join)))
        .filter(|(_, line)| !is_allowed(allowed, file_name, line))
        .map(|(number, line)| {
            format!(
                "src/rules/{file_name}:{number}: `{}` joins a list by hand. Write a list of \
                 names in a message with `listed`, `listed_quoted` or `listed_columns` of \
                 `crate::rules::listing`, which cut it. If this is not such a list, or its \
                 length is bounded, add the line to BOUNDED_JOINS in \
                 src/rules/listing_tests.rs with the reason.",
                line.trim()
            )
        })
        .collect()
}

fn stale_entries(file_name: &str, source: &str, allowed: &[BoundedJoin]) -> Vec<String> {
    allowed
        .iter()
        .filter(|join| join.file == file_name)
        .filter(|join| !library_lines(source).any(|(_, line)| line.trim() == join.line))
        .map(|join| {
            format!(
                "BOUNDED_JOINS: src/rules/{file_name} has no line `{}` (allowed because: {}). \
                 Remove the entry or update it.",
                join.line, join.reason
            )
        })
        .collect()
}

fn rule_sources() -> Vec<(String, String)> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/rules");
    let mut sources: Vec<(String, String)> = std::fs::read_dir(&directory)
        .expect("src/rules is readable")
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .map(|path| {
            let file_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .expect("UTF-8 file name")
                .to_string();
            let source = std::fs::read_to_string(&path).expect("rule source is readable");
            (file_name, source)
        })
        .collect();
    sources.sort();
    sources
}

#[test]
fn no_rule_joins_names_by_hand() {
    let sources = rule_sources();
    assert!(
        sources
            .iter()
            .any(|(file_name, _)| file_name == "pgm001.rs"),
        "the scan found no rule sources"
    );

    let mut failures = Vec::new();
    for (file_name, source) in &sources {
        if file_name == HELPER_MODULE || is_test_only_file(file_name) {
            continue;
        }
        failures.extend(hand_written_joins(file_name, source, BOUNDED_JOINS));
        failures.extend(stale_entries(file_name, source, BOUNDED_JOINS));
    }
    for join in BOUNDED_JOINS {
        if !sources.iter().any(|(file_name, _)| file_name == join.file) {
            failures.push(format!(
                "BOUNDED_JOINS: src/rules/{} does not exist (allowed because: {})",
                join.file, join.reason
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

const RULE_WITH_A_JOIN: &str = "\
fn message(tables: &[String]) -> String {
    // tables.join(\", \") would be unbounded
    format!(\"drops {}\", tables.join(\", \"))
}

#[cfg(test)]
mod tests {
    fn expected() -> String {
        [\"a\", \"b\"].join(\", \")
    }
}
";

#[test]
fn a_join_in_rule_code_is_reported_with_its_file_and_line() {
    let failures = hand_written_joins("pgm999.rs", RULE_WITH_A_JOIN, &[]);
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].starts_with(
            "src/rules/pgm999.rs:3: `format!(\"drops {}\", tables.join(\", \"))` joins a list \
             by hand. Write a list of names in a message with `listed`, `listed_quoted` or \
             `listed_columns`"
        ),
        "{}",
        failures[0]
    );
}

#[test]
fn a_join_built_over_several_lines_is_reported_at_the_line_of_the_join() {
    let source = "fn names(tables: &[String]) -> String {\n    tables\n        .iter()\n        \
                  .collect::<Vec<_>>()\n        .concat()\n}\n";
    let failures = hand_written_joins("pgm999.rs", source, &[]);
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(failures[0].starts_with("src/rules/pgm999.rs:5: `.concat()`"));
}

#[test]
fn an_allowed_join_is_not_reported() {
    let allowed = [BoundedJoin {
        file: "pgm999.rs",
        line: "format!(\"drops {}\", tables.join(\", \"))",
        reason: "a test",
    }];
    assert_eq!(
        hand_written_joins("pgm999.rs", RULE_WITH_A_JOIN, &allowed),
        Vec::<String>::new()
    );
    assert_eq!(
        stale_entries("pgm999.rs", RULE_WITH_A_JOIN, &allowed),
        Vec::<String>::new()
    );
}

#[test]
fn an_allowed_join_of_another_file_is_still_reported() {
    let allowed = [BoundedJoin {
        file: "pgm998.rs",
        line: "format!(\"drops {}\", tables.join(\", \"))",
        reason: "a test",
    }];
    assert_eq!(
        hand_written_joins("pgm999.rs", RULE_WITH_A_JOIN, &allowed).len(),
        1
    );
}

#[test]
fn an_allow_list_entry_that_matches_no_line_is_reported() {
    let allowed = [BoundedJoin {
        file: "pgm999.rs",
        line: "columns.join(\"_\")",
        reason: "a constraint name",
    }];
    assert_eq!(
        stale_entries("pgm999.rs", RULE_WITH_A_JOIN, &allowed),
        [
            "BOUNDED_JOINS: src/rules/pgm999.rs has no line `columns.join(\"_\")` (allowed \
             because: a constraint name). Remove the entry or update it."
        ]
    );
}

#[test]
fn a_declaration_of_a_test_module_in_another_file_does_not_end_the_scanned_lines() {
    let source = "mod finding;\n#[cfg(test)]\nmod finding_tests;\nmod lint_context;\n\n\
                  fn names() {}\n\n#[cfg(test)]\nmod tests {\n    fn expected() {}\n}\n";
    let scanned: Vec<(usize, &str)> = library_lines(source).collect();
    assert_eq!(
        scanned,
        [
            (1, "mod finding;"),
            (2, "#[cfg(test)]"),
            (3, "mod finding_tests;"),
            (4, "mod lint_context;"),
            (5, ""),
            (6, "fn names() {}"),
            (7, ""),
        ]
    );
}

#[test]
fn a_source_without_a_test_module_is_scanned_to_its_end() {
    let source = "fn names() {}\nfn more_names() {}\n";
    assert_eq!(library_lines(source).count(), 2);
}

#[rstest::rstest]
#[case::debug_formatting("    format!(\"tables {tables:?}\")")]
#[case::debug_formatting_by_position("    format!(\"tables {:?}\", tables)")]
#[case::pretty_debug_formatting("    format!(\"tables {tables:#?}\")")]
#[case::collected_into_a_string("    tables.iter().map(with_comma).collect::<String>()")]
fn other_ways_to_write_a_whole_list_are_reported(#[case] line: &str) {
    let source = format!("fn message(tables: &[String]) -> String {{\n{line}\n}}\n");
    let failures = hand_written_joins("pgm999.rs", &source, &[]);
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(failures[0].starts_with("src/rules/pgm999.rs:2: "));
}
