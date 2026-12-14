//! The licence texts the bridge JAR carries are copies: of this project's MIT
//! licence, and of the Apache License 2.0 as the Apache Software Foundation
//! publishes it. The project's own `LICENSE-APACHE` is that published text
//! too. These tests fail when a copy and its original differ.
//!
//! The Maven build cannot compare them, as it sees only `bridge/`. It checks
//! the Apache text against a hash and the index below it against the
//! libraries of the JAR (`bridge/src/test/java/BundledLibraryLicences.java`).

const JAR_LICENCE_FILE: &str = include_str!("../bridge/src/main/resources/META-INF/LICENSE");
const JAR_MIT_LICENCE: &str =
    include_str!("../bridge/src/main/resources/META-INF/licenses/MIT.txt");
const CANONICAL_APACHE_LICENSE: &str =
    include_str!("../bridge/src/test/resources/licences/Apache-2.0.txt");
const PROJECT_MIT_LICENCE: &str = include_str!("../LICENSE-MIT");
const PROJECT_APACHE_LICENSE: &str = include_str!("../LICENSE-APACHE");
const INDEX_HEADING: &str = "LICENCES OF THE PARTS OF THIS JAR";

#[test]
fn the_mit_licence_in_the_bridge_jar_is_the_one_of_the_project() {
    assert_eq!(JAR_MIT_LICENCE, PROJECT_MIT_LICENCE);
}

#[test]
fn the_apache_license_of_the_project_is_the_canonical_text() {
    assert_eq!(PROJECT_APACHE_LICENSE, CANONICAL_APACHE_LICENSE);
}

#[test]
fn the_licence_file_of_the_bridge_jar_starts_with_the_canonical_apache_license() {
    let rule = "=".repeat(80);
    let separator = format!("\n{rule}\n{INDEX_HEADING}\n{rule}\n");
    let (licence_text, _index) = JAR_LICENCE_FILE
        .split_once(&separator)
        .expect("META-INF/LICENSE has the index heading");

    assert_eq!(licence_text, CANONICAL_APACHE_LICENSE);
}

#[test]
fn the_canonical_apache_license_is_the_unmodified_text() {
    assert_eq!(CANONICAL_APACHE_LICENSE.len(), 11358);
    for unmodified_wording in [
        "submitted to Licensor for inclusion in the Work",
        "communication on electronic mailing lists",
        "excluding those notices that do not",
        "Copyright [yyyy] [name of copyright owner]",
    ] {
        assert!(
            CANONICAL_APACHE_LICENSE.contains(unmodified_wording),
            "missing: {unmodified_wording}"
        );
    }
}
