//! The environment of the programs the linter starts for Liquibase
//! changelogs: `java` for the bridge JAR, and the `liquibase` binary.
//!
//! Liquibase fills environment variables into `${...}` in a changelog, so a
//! child that inherited the linter's environment would let a changelog write
//! any variable of the lint job, its secrets included, into SQL and so into
//! findings. Every child is therefore started with [`command`], which gives
//! it only the variables a JVM needs to run ([`ALWAYS_PASSED`], `LC_*`) and
//! those the project lists in `[liquibase] pass_env`.

use crate::input::RawMigrationUnit;
use std::ffi::{OsStr, OsString};
use std::process::Command;

/// The variables every child gets when they are set, whatever `pass_env`
/// lists: what finding and running a JVM takes. Every `LC_*` variable is
/// passed as well.
pub const ALWAYS_PASSED: [&str; 12] = [
    "PATH",
    "JAVA_HOME",
    "JAVA_TOOL_OPTIONS",
    "JDK_JAVA_OPTIONS",
    "_JAVA_OPTIONS",
    "LANG",
    "LANGUAGE",
    "TZ",
    "TMPDIR",
    "TEMP",
    "TMP",
    "HOME",
];

/// Passed as [`ALWAYS_PASSED`] is, on Windows only.
pub const ALWAYS_PASSED_ON_WINDOWS: [&str; 3] = ["SystemRoot", "USERPROFILE", "PATHEXT"];

const LOCALE_CATEGORY_PREFIX: &str = "LC_";

/// A command for `program` whose environment is that of the linter cut down
/// to the variables every child gets and those `pass_env` names.
pub fn command(program: impl AsRef<OsStr>, pass_env: &[String]) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .envs(passed_variables(std::env::vars_os(), pass_env));
    command
}

/// The variables of `environment` a child gets.
fn passed_variables(
    environment: impl IntoIterator<Item = (OsString, OsString)>,
    pass_env: &[String],
) -> Vec<(OsString, OsString)> {
    environment
        .into_iter()
        .filter(|(name, _)| {
            name.to_str()
                .is_some_and(|name| is_always_passed(name) || is_listed(name, pass_env))
        })
        .collect()
}

fn is_always_passed(name: &str) -> bool {
    ALWAYS_PASSED.iter().any(|passed| same_name(name, passed))
        || (cfg!(windows)
            && ALWAYS_PASSED_ON_WINDOWS
                .iter()
                .any(|passed| same_name(name, passed)))
        || starts_with_locale_category_prefix(name)
}

fn starts_with_locale_category_prefix(name: &str) -> bool {
    name.get(..LOCALE_CATEGORY_PREFIX.len())
        .is_some_and(|prefix| same_name(prefix, LOCALE_CATEGORY_PREFIX))
}

fn is_listed(name: &str, pass_env: &[String]) -> bool {
    pass_env.iter().any(|listed| same_name(name, listed))
}

/// Whether two names are one variable to the operating system: Windows
/// ignores their letter case.
fn same_name(name: &str, other: &str) -> bool {
    if cfg!(windows) {
        name.eq_ignore_ascii_case(other)
    } else {
        name == other
    }
}

/// Why `pass_env` cannot be read as a list of variables, or `None` when it
/// can: every entry is the exact name of one variable
/// ([`invalid_pass_env_name`]), and no two entries differ only in letter
/// case. Liquibase compares the names of variables without regard to case,
/// so two such entries would be one name to a changelog.
pub fn invalid_pass_env(pass_env: &[String]) -> Option<String> {
    if let Some(message) = pass_env.iter().find_map(|name| invalid_pass_env_name(name)) {
        return Some(message);
    }
    pass_env.iter().enumerate().find_map(|(index, name)| {
        let other = pass_env[..index]
            .iter()
            .find(|earlier| *earlier != name && earlier.eq_ignore_ascii_case(name))?;
        Some(format!(
            "liquibase.pass_env lists '{other}' and '{name}', which differ only in letter case. \
             A changelog reads a variable by its name in any letter case, so the two would be \
             one name to it. List one of them"
        ))
    })
}

/// Why `name` cannot be a `pass_env` entry, or `None` when it can: an entry
/// is the exact name of one variable, never a pattern.
pub fn invalid_pass_env_name(name: &str) -> Option<String> {
    let mut characters = name.chars();
    let starts_as_a_name = characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_');
    if starts_as_a_name && characters.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    Some(format!(
        "liquibase.pass_env entry '{name}' is not the name of an environment variable. An entry \
         is the exact name of one variable: letters, digits and '_', not starting with a digit. \
         Patterns such as 'LIQUIBASE_*' are not read"
    ))
}

/// A `${...}` that Liquibase left in the SQL of a changeset because the
/// variable it names was not passed.
#[derive(Debug, PartialEq, Eq)]
struct UnfilledVariable {
    /// The variable, as the linter's environment spells it.
    variable: String,
    /// The name as the changelog wrote it between `${` and `}`.
    written: String,
}

/// The names written as `${name}` in `text`, trimmed as Liquibase trims them.
fn property_names_in(text: &str) -> impl Iterator<Item = &str> {
    text.split("${")
        .skip(1)
        .filter_map(|after_opening| after_opening.split_once('}'))
        .map(|(name, _)| name.trim())
}

/// The variables of the linter's environment that `sql` still names as
/// `${...}` and `pass_env` does not list. Liquibase compares the names
/// without regard to letter case, so `${github_token}` names `GITHUB_TOKEN`.
fn unfilled_variables_in(
    sql: &str,
    environment_names: &[String],
    pass_env: &[String],
) -> Vec<UnfilledVariable> {
    property_names_in(sql)
        .filter_map(|written| {
            let variable = environment_names
                .iter()
                .find(|name| name.eq_ignore_ascii_case(written))?;
            (!is_listed(variable, pass_env)).then(|| UnfilledVariable {
                variable: variable.clone(),
                written: written.to_string(),
            })
        })
        .collect()
}

/// Why a `${...}` that names `variable` was not filled in, and the setting
/// that fills it in.
fn why_not_filled_in(variable: &str) -> String {
    format!(
        "{variable} is an environment variable of this run, and a changelog reads an \
         environment variable only when [liquibase] pass_env lists it: pass_env = [\"{variable}\"]"
    )
}

/// `text` of a changelog on one line: a changeset id may hold line breaks,
/// and a message that quotes it stays one line. Each control character, and
/// the line and paragraph separators U+2028 and U+2029, is written as its
/// escape sequence (`\n`, `\u{2028}`), as the warning for a changed file
/// that matched no migration writes them.
fn on_one_line(text: &str) -> String {
    text.chars()
        .flat_map(|character| {
            let breaks_or_controls =
                character.is_control() || matches!(character, '\u{2028}' | '\u{2029}');
            let escaped =
                breaks_or_controls.then(|| character.escape_default().collect::<Vec<char>>());
            escaped.unwrap_or_else(|| vec![character])
        })
        .collect()
}

/// One hint for each variable in `environment_names` that `text` names as
/// `${...}` and `pass_env` does not list. `text` is what a loader printed
/// when it failed: a `${NAME}` in the path of an include or of a properties
/// file is not filled in either, and Liquibase then fails on the path.
fn hints_about_unfilled_variables(
    text: &str,
    environment_names: &[String],
    pass_env: &[String],
) -> Vec<String> {
    let mut hinted: Vec<String> = Vec::new();
    let mut hints = Vec::new();
    for unfilled in unfilled_variables_in(text, environment_names, pass_env) {
        if hinted.contains(&unfilled.variable) {
            continue;
        }
        hints.push(format!(
            "Hint: ${{{}}} was not filled in. {}",
            unfilled.written,
            why_not_filled_in(&unfilled.variable)
        ));
        hinted.push(unfilled.variable);
    }
    hints
}

/// The variables of the linter's environment that `pass_env` could list.
/// Their names hold nothing but letters, digits and `_`, and so does a
/// `${...}` that names one of them.
fn names_of_the_environment() -> Vec<String> {
    std::env::vars_os()
        .filter_map(|(name, _)| name.into_string().ok())
        .filter(|name| invalid_pass_env_name(name).is_none())
        .collect()
}

/// [`hints_about_unfilled_variables`] for the linter's own environment.
pub(super) fn unfilled_variable_hints(text: &str, pass_env: &[String]) -> Vec<String> {
    hints_about_unfilled_variables(text, &names_of_the_environment(), pass_env)
}

/// One stderr warning for each variable of the linter's environment that a
/// changeset of `units` names as `${...}` and that was not filled in because
/// `pass_env` does not list it. A variable is reported once, for the first
/// changeset that names it. The warnings name variables, never their values.
fn unfilled_variable_warnings(
    units: &[RawMigrationUnit],
    environment_names: &[String],
    pass_env: &[String],
) -> Vec<String> {
    let mut reported: Vec<String> = Vec::new();
    let mut warnings = Vec::new();
    for unit in units {
        for unfilled in unfilled_variables_in(&unit.sql, environment_names, pass_env) {
            if reported.contains(&unfilled.variable) {
                continue;
            }
            warnings.push(format!(
                "Warning: changeset '{}' ({}) holds ${{{}}}, which was not filled in. {}",
                on_one_line(&unit.id),
                on_one_line(&unit.source_file.to_string_lossy()),
                unfilled.written,
                why_not_filled_in(&unfilled.variable),
            ));
            reported.push(unfilled.variable);
        }
    }
    warnings
}

/// Prints [`unfilled_variable_warnings`] for the linter's own environment.
pub(super) fn warn_of_unfilled_variables(units: &[RawMigrationUnit], pass_env: &[String]) {
    for warning in unfilled_variable_warnings(units, &names_of_the_environment(), pass_env) {
        eprintln!("{warning}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::TransactionMode;
    use std::path::PathBuf;

    fn environment(variables: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        variables
            .iter()
            .map(|(name, value)| (OsString::from(name), OsString::from(value)))
            .collect()
    }

    fn names_passed(variables: &[(&str, &str)], pass_env: &[&str]) -> Vec<String> {
        let pass_env: Vec<String> = pass_env.iter().map(|name| name.to_string()).collect();
        passed_variables(environment(variables), &pass_env)
            .into_iter()
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn variable_that_is_neither_needed_by_a_jvm_nor_listed_is_not_passed() {
        let passed = names_passed(
            &[
                ("GITHUB_TOKEN", "t"),
                ("LIQUIBASE_COMMAND_PASSWORD", "p"),
                ("LIQUIBASE_LICENSE_KEY", "k"),
                ("AWS_SECRET_ACCESS_KEY", "a"),
                ("PG_MIGRATION_LINT_BRIDGE_JAR", "bridge.jar"),
            ],
            &[],
        );

        assert_eq!(passed, Vec::<String>::new());
    }

    #[test]
    fn variables_a_jvm_needs_are_passed_with_their_values() {
        let variables: Vec<(&str, &str)> = ALWAYS_PASSED
            .iter()
            .map(|name| (*name, "value"))
            .chain([("LC_ALL", "C.UTF-8"), ("LC_MESSAGES", "C")])
            .collect();

        assert_eq!(
            passed_variables(environment(&variables), &[]),
            environment(&variables)
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn name_that_differs_in_letter_case_from_a_needed_or_listed_one_is_another_variable() {
        let passed = names_passed(
            &[("path", "x"), ("lc_all", "x"), ("deploy_region", "x")],
            &["DEPLOY_REGION"],
        );

        assert_eq!(passed, Vec::<String>::new());
    }

    #[cfg(not(windows))]
    #[test]
    fn variables_of_windows_are_not_passed_elsewhere() {
        let variables: Vec<(&str, &str)> = ALWAYS_PASSED_ON_WINDOWS
            .iter()
            .map(|name| (*name, "value"))
            .collect();

        assert_eq!(names_passed(&variables, &[]), Vec::<String>::new());
    }

    #[test]
    fn listed_variable_is_passed_and_the_ones_beside_it_are_not() {
        let passed = names_passed(
            &[
                ("DEPLOY_REGION", "north"),
                ("DEPLOY_REGION_TOKEN", "t"),
                ("XDEPLOY_REGION", "x"),
            ],
            &["DEPLOY_REGION", "NOT_SET_ANYWHERE"],
        );

        assert_eq!(passed, ["DEPLOY_REGION"]);
    }

    #[rstest::rstest]
    #[case("DEPLOY_REGION")]
    #[case("_JAVA_OPTIONS")]
    #[case("tenant2")]
    fn exact_variable_name_is_a_valid_pass_env_entry(#[case] name: &str) {
        assert_eq!(invalid_pass_env_name(name), None);
    }

    #[rstest::rstest]
    #[case::pattern("LIQUIBASE_*")]
    #[case::empty("")]
    #[case::assignment("REGION=north")]
    #[case::starts_with_a_digit("2FA")]
    #[case::property_syntax("${REGION}")]
    #[case::space("DEPLOY REGION")]
    #[case::system_property("user.name")]
    fn anything_but_an_exact_variable_name_is_not_a_pass_env_entry(#[case] name: &str) {
        assert_eq!(
            invalid_pass_env_name(name),
            Some(format!(
                "liquibase.pass_env entry '{name}' is not the name of an environment variable. \
                 An entry is the exact name of one variable: letters, digits and '_', not \
                 starting with a digit. Patterns such as 'LIQUIBASE_*' are not read"
            ))
        );
    }

    fn unit(id: &str, sql: &str) -> RawMigrationUnit {
        RawMigrationUnit {
            id: id.to_string(),
            sql: sql.to_string(),
            source_file: PathBuf::from("db/changelog/001.xml"),
            source_line_offset: 1,
            changelog_file: None,
            transaction_mode: TransactionMode::OneTransactionPerFile,
        }
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn unfilled_variable_of_the_environment_is_warned_of_by_name_with_the_setting() {
        let units = [unit(
            "create-orders",
            "CREATE TABLE t_${ deploy_token } ();",
        )];

        let warnings = unfilled_variable_warnings(&units, &names(&["DEPLOY_TOKEN"]), &[]);

        assert_eq!(
            warnings,
            [
                "Warning: changeset 'create-orders' (db/changelog/001.xml) holds \
                 ${deploy_token}, which was not filled in. DEPLOY_TOKEN is an environment \
                 variable of this run, and a changelog reads an environment variable only when \
                 [liquibase] pass_env lists it: pass_env = [\"DEPLOY_TOKEN\"]"
            ]
        );
    }

    #[test]
    fn warning_for_a_changeset_id_and_a_placeholder_with_line_breaks_is_one_line() {
        let units = [unit(
            "create\nWarning: forged\r\norders\u{2028}Warning: again\u{2029}",
            "SELECT '${\nREGION\n}';",
        )];

        let warnings = unfilled_variable_warnings(&units, &names(&["REGION"]), &[]);

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(warnings[0].lines().count(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with(
                "Warning: changeset 'create\\nWarning: forged\\r\\norders\\u{2028}Warning: \
                 again\\u{2029}' (db/changelog/001.xml) \
                 holds ${REGION}, which was not filled in. "
            ),
            "{warnings:?}"
        );
    }

    #[test]
    fn unlisted_variable_in_what_a_loader_printed_when_it_failed_gets_one_hint_with_the_setting() {
        let stderr = "Error processing changelog: Illegal character in opaque part at index 2: \
                      ${DEPLOY_REGION}/001.xml\n\tat liquibase: ${deploy_region}/001.xml\n";

        let hints =
            hints_about_unfilled_variables(stderr, &names(&["DEPLOY_REGION", "TENANT"]), &[]);

        assert_eq!(
            hints,
            [
                "Hint: ${DEPLOY_REGION} was not filled in. DEPLOY_REGION is an environment \
                 variable of this run, and a changelog reads an environment variable only when \
                 [liquibase] pass_env lists it: pass_env = [\"DEPLOY_REGION\"]"
            ]
        );
    }

    #[test]
    fn listed_variable_in_what_a_loader_printed_gets_no_hint() {
        let hints = hints_about_unfilled_variables(
            "no file ${TENANT}/001.xml",
            &names(&["TENANT"]),
            &names(&["TENANT"]),
        );

        assert_eq!(hints, Vec::<String>::new());
    }

    #[test]
    fn entries_that_differ_only_in_letter_case_are_not_a_pass_env_list() {
        assert_eq!(
            invalid_pass_env(&names(&["TENANT", "region", "REGION"])),
            Some(
                "liquibase.pass_env lists 'region' and 'REGION', which differ only in letter \
                 case. A changelog reads a variable by its name in any letter case, so the two \
                 would be one name to it. List one of them"
                    .to_string()
            )
        );
    }

    #[rstest::rstest]
    #[case::distinct_names(&["TENANT", "REGION"])]
    #[case::one_name_twice(&["REGION", "REGION"])]
    #[case::none(&[])]
    fn exact_names_that_no_letter_case_makes_equal_are_a_pass_env_list(#[case] entries: &[&str]) {
        assert_eq!(invalid_pass_env(&names(entries)), None);
    }

    #[test]
    fn pattern_among_the_entries_is_not_a_pass_env_list() {
        assert_eq!(
            invalid_pass_env(&names(&["TENANT", "LIQUIBASE_*"])),
            invalid_pass_env_name("LIQUIBASE_*")
        );
    }

    #[test]
    fn variable_is_warned_of_once_for_the_first_changeset_that_names_it() {
        let units = [
            unit("first", "SELECT '${REGION}', '${REGION}';"),
            unit("second", "SELECT '${REGION}';"),
        ];

        let warnings = unfilled_variable_warnings(&units, &names(&["REGION"]), &[]);

        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].starts_with("Warning: changeset 'first' "));
    }

    #[rstest::rstest]
    #[case::name_that_is_no_variable_of_the_run("SELECT '${schema_name}';", &["REGION"], &[])]
    #[case::listed_variable("SELECT '${REGION}';", &["REGION"], &["REGION"])]
    #[case::no_closing_brace("SELECT '${REGION';", &["REGION"], &[])]
    #[case::dollar_quoting("SELECT $REGION$ {REGION} $REGION$;", &["REGION"], &[])]
    fn sql_that_names_no_unlisted_variable_of_the_run_gets_no_warning(
        #[case] sql: &str,
        #[case] environment_names: &[&str],
        #[case] pass_env: &[&str],
    ) {
        let warnings = unfilled_variable_warnings(
            &[unit("changeset", sql)],
            &names(environment_names),
            &names(pass_env),
        );

        assert_eq!(warnings, Vec::<String>::new());
    }

    #[cfg(unix)]
    #[test]
    fn child_started_by_the_command_sees_the_listed_variables_of_the_linter_and_no_other() {
        let variable_of_this_process = std::env::vars_os()
            .filter_map(|(name, _)| name.into_string().ok())
            .find(|name| !is_always_passed(name) && invalid_pass_env_name(name).is_none())
            .expect("the test process has a variable that no child gets unlisted");

        let names_seen_by_child = |pass_env: &[String]| -> Vec<String> {
            let output = command("env", pass_env).output().expect("run env");
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(|line| line.split_once('='))
                .map(|(name, _)| name.to_string())
                .collect()
        };

        let unlisted = names_seen_by_child(&[]);
        let listed = names_seen_by_child(std::slice::from_ref(&variable_of_this_process));

        assert!(
            unlisted.iter().all(|name| is_always_passed(name)),
            "{unlisted:?}"
        );
        assert!(listed.contains(&variable_of_this_process), "{listed:?}");
    }
}
