mod common;

const FIXTURE: &str = "create-table-like";
const COPY: &str = "V002__orders_new_like_orders.sql";
const INDEX_ON_THE_COPY: &str = "V003__index_orders_new.sql";

fn rule_and_message(findings: &[pg_migration_lint::rules::Finding]) -> Vec<String> {
    findings
        .iter()
        .map(|f| format!("{} {}", f.rule_id, f.message))
        .collect()
}

#[test]
fn like_including_all_of_a_table_with_a_primary_key_is_not_a_table_without_one() {
    let findings = common::lint_fixture_rules(FIXTURE, &[COPY], &["PGM502", "PGM503"]);

    assert_eq!(rule_and_message(&findings), Vec::<String>::new());
}

#[test]
fn an_index_added_to_the_copy_in_a_later_file_is_judged_against_the_copied_indexes() {
    let findings =
        common::lint_fixture_rules(FIXTURE, &[COPY, INDEX_ON_THE_COPY], &["PGM502", "PGM508"]);

    assert_eq!(
        rule_and_message(&findings),
        [
            "PGM508 Index 'orders_new_by_status' on 'orders_new' (status) is an exact duplicate \
             of index 'orders_new_status_idx'."
        ]
    );
}
