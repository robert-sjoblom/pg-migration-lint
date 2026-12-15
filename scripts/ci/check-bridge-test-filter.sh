#!/usr/bin/env bash
#
# check-bridge-test-filter.sh ARCHIVE NEXTEST_ARGUMENT...
#
# Fails unless the tests that the nextest arguments select in ARCHIVE, the
# test binaries built with the bridge-tests feature, are the tests that
# feature adds: the ones ARCHIVE lists and the build without the feature
# does not. Run where that build (`--features docgen`) is in the target
# directory. Lists tests and runs none, so it needs no Java.
#
# Needs `cargo nextest` and `jq`.

set -euo pipefail

export LC_ALL=C

readonly BUILD_WITHOUT_THE_FEATURE=(--features docgen)
readonly WHERE_THE_FILTER_IS='BRIDGE_TESTS_FILTER in .github/workflows/ci.yml'

if [[ "$#" -lt 2 ]]; then
  echo "usage: check-bridge-test-filter.sh ARCHIVE NEXTEST_ARGUMENT..." >&2
  exit 1
fi
archive="$1"
shift

# Prints "BINARY-ID TEST" for every test the listing selects, sorted.
selected_tests() {
  local listing

  listing="$(cargo nextest list --message-format json "$@")" || return
  if ! jq -r '."rust-suites" | to_entries[] | .key as $binary_id | .value.testcases | to_entries[]
      | select(.value."filter-match".status == "matches") | "\($binary_id) \(.key)"' <<<"$listing" | sort; then
    echo "::error::What 'cargo nextest list --message-format json $*' printed is not a nextest listing of test binaries and their tests." >&2
    return 1
  fi
}

require_tests() {
  if [[ -z "$2" ]]; then
    echo "::error::nextest lists no test ${1}." >&2
    exit 1
  fi
}

without_the_feature="$(selected_tests "${BUILD_WITHOUT_THE_FEATURE[@]}")"
require_tests "in the build without the bridge-tests feature" "$without_the_feature"
in_the_archive="$(selected_tests --archive-file "$archive")"
require_tests "in ${archive}" "$in_the_archive"
selected="$(selected_tests --archive-file "$archive" "$@")"
require_tests "for the arguments $*" "$selected"

behind_the_feature="$(comm -23 <(printf '%s\n' "$in_the_archive") <(printf '%s\n' "$without_the_feature"))"
require_tests "that only the bridge-tests feature builds" "$behind_the_feature"

not_selected="$(comm -23 <(printf '%s\n' "$behind_the_feature") <(printf '%s\n' "$selected"))"
selected_without_need="$(comm -13 <(printf '%s\n' "$behind_the_feature") <(printf '%s\n' "$selected"))"

if [[ -n "$not_selected" ]]; then
  echo "::error::The arguments $* leave out $(grep -c '' <<<"$not_selected") test(s) behind the bridge-tests feature, which no job would run:" >&2
  printf '%s\n' "$not_selected" >&2
  echo "Change ${WHERE_THE_FILTER_IS} to select them, or move them into tests/bridge.rs, tests/real_world_liquibase.rs or a gated module named bridge." >&2
fi
if [[ -n "$selected_without_need" ]]; then
  echo "::error::The arguments $* select $(grep -c '' <<<"$selected_without_need") test(s) that the build without the bridge-tests feature has too, which would run a second time in the Liquibase job:" >&2
  printf '%s\n' "$selected_without_need" >&2
  echo "Change ${WHERE_THE_FILTER_IS} to leave them out, or move them out of tests/bridge.rs, tests/real_world_liquibase.rs and any module named bridge." >&2
fi
[[ -z "$not_selected" && -z "$selected_without_need" ]] || exit 1

echo "The arguments select the $(grep -c '' <<<"$selected") tests behind the bridge-tests feature:"
cut -d' ' -f1 <<<"$selected" | uniq -c
