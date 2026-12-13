#!/usr/bin/env bash
#
# check-release-pr-files.sh HEAD_SHA
#
# Run in a checkout of the base branch, it fails unless the release pull
# request whose head is HEAD_SHA changes only the files a release changes:
# the ones release-please writes (CHANGELOG.md, Cargo.toml, Cargo.lock) and
# release-checksums.txt. The changes are what HEAD_SHA changed since the
# commit its branch started from: the one commit its history and the base
# branch's share that holds every other shared commit. A branch with several
# such commits (a merge commit of two lines of history that the base branch
# merged too) is refused, as no single comparison says what it changes. What
# a merge of the branch really gives is checked where the merge is made
# (require_base_tree_with_only_a_release_changed in common.sh).
#
# On HEAD_SHA each of the four files must be a regular file, not a symlink,
# which could point out of the tree, and not executable.
#
# Cargo.toml and Cargo.lock decide what a build runs: a build script, the
# paths of the sources, every dependency and where it comes from. Each must
# therefore be, byte for byte, the file of the commit the branch started
# from, but for one line: the version of the pg-migration-lint
# package (`version = "X.Y.Z"` in Cargo.toml's [package] table and in
# Cargo.lock's entry of that name). That is all release-please has written
# to them in a release of this repository. The two versions must be equal,
# and equal to the one in a release-checksums.txt the pull request has
# changed. What is left for a person to read is CHANGELOG.md.
#
# release-checksums.txt must be absent or, byte for byte, what the workflow that prepares a release
# writes (print_release_checksums) for the values in it: nothing reviews its
# contents, so it may hold no comment line or other byte of anyone's choosing.
# A change to what print_release_checksums writes has to keep accepting the
# file of the release before it, which the release branch inherits from the
# base branch.
#
# The release files are built from whatever is on the release pull request's
# branch, and nothing else reviews that branch: CI does not run on it. This
# check keeps the `release-checksums` status from turning green on a branch
# that carries anything else, such as a changed source file or workflow.

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

head_sha="${1:?usage: check-release-pr-files.sh HEAD_SHA}"
[[ "$head_sha" =~ $COMMIT_SHA_REGEX ]] || fail "'${head_sha}' is not a full commit SHA."

merge_bases="$(git merge-base --all HEAD "$head_sha")" \
  || fail "The release pull request (head ${head_sha}) shares no commit with the base branch."
if [[ ! "$merge_bases" =~ $COMMIT_SHA_REGEX ]]; then
  fail "The release pull request's branch (head ${head_sha}) does not start from one commit of the base branch: its history and the base branch's share ${merge_bases//$'\n'/ and }, neither of which holds the other. A branch of release-please is one commit on top of the base branch, so someone else has pushed to it; what it changes cannot be told from one comparison. No release files were built. Look at the branch's commits before anything else, and do not merge the pull request."
fi
readonly merge_base="$merge_bases"

if ! changed_files="$(git diff --name-only --no-renames "$merge_base" "$head_sha")"; then
  fail "Could not list the files the release pull request (head ${head_sha}) changes."
fi
[[ -n "$changed_files" ]] || fail "The release pull request (head ${head_sha}) changes no file."

unexpected_files=()
while IFS= read -r changed_file; do
  expected=false
  for release_file in "${RELEASE_PR_FILES[@]}"; do
    [[ "$changed_file" == "$release_file" ]] && expected=true
  done
  [[ "$expected" == true ]] || unexpected_files+=("$changed_file")
done <<<"$changed_files"

if ((${#unexpected_files[@]} > 0)); then
  fail "The release pull request (head ${head_sha}) changes files a release does not change: ${unexpected_files[*]}. A release changes only ${RELEASE_PR_FILES[*]}. No release files were built. Someone other than release-please has pushed to its branch: look at the branch's commits before anything else, and do not merge the pull request."
fi
readonly NOT_BUILT="No release files were built. Look at the branch's commits before anything else, and do not merge the pull request."

for release_file in "${RELEASE_PR_FILES[@]}"; do
  tree_entry="$(git ls-tree "$head_sha" -- ":(top)${release_file}")" \
    || fail "Could not read the tree of the release pull request (head ${head_sha})."
  if [[ -n "$tree_entry" && "$tree_entry" != "${REGULAR_FILE_MODE} blob "*$'\t'"${release_file}" ]]; then
    fail "${release_file} on the release pull request's branch is not a regular file (head ${head_sha}). ${NOT_BUILT}"
  fi
done

scratch_dir="$(mktemp -d)"
trap 'rm -rf -- "$scratch_dir"' EXIT

version_of_changed_checksums=""
if git cat-file -e "${head_sha}:${RELEASE_CHECKSUMS_FILE_NAME}" 2>/dev/null; then
  checksums_on_branch="${scratch_dir}/checksums-on-branch"
  git cat-file blob "${head_sha}:${RELEASE_CHECKSUMS_FILE_NAME}" > "$checksums_on_branch" \
    || fail "Could not read ${RELEASE_CHECKSUMS_FILE_NAME} of the release pull request (head ${head_sha})."
  if ! read_release_checksums "$checksums_on_branch"; then
    fail "${RELEASE_CHECKSUMS_FILE_NAME} on the release pull request's branch cannot be read as the checksums of a release: ${RELEASE_CHECKSUMS_ERROR} (head ${head_sha}). ${NOT_BUILT}"
  fi
  if ! print_release_checksums "$RELEASE_CHECKSUMS_VERSION" "$RELEASE_CHECKSUMS_SOURCE" "$RELEASE_CHECKSUMS_RUN_ID" \
    "$RELEASE_CHECKSUMS_ARCHIVE_HASH" "$RELEASE_CHECKSUMS_JAR_HASH" | cmp -s - "$checksums_on_branch"; then
    fail "${RELEASE_CHECKSUMS_FILE_NAME} on the release pull request's branch is not written as the '${PREPARE_WORKFLOW_NAME}' workflow writes it: it holds other bytes than the workflow's own comment lines and the five values (head ${head_sha}). ${NOT_BUILT}"
  fi
  if [[ "$(git rev-parse --verify --quiet "${merge_base}:${RELEASE_CHECKSUMS_FILE_NAME}")" != "$(git rev-parse "${head_sha}:${RELEASE_CHECKSUMS_FILE_NAME}")" ]]; then
    version_of_changed_checksums="$RELEASE_CHECKSUMS_VERSION"
  fi
fi

readonly on_base="on the base branch (${merge_base})" on_branch="on the release pull request's branch"
only_the_package_version_differs Cargo.toml "$merge_base" "$head_sha" "$on_base" "$on_branch" "$scratch_dir" \
  || fail "${CARGO_FILE_ERROR} (head ${head_sha}). ${NOT_BUILT}"
version_in_cargo_toml="$PACKAGE_VERSION"
only_the_package_version_differs Cargo.lock "$merge_base" "$head_sha" "$on_base" "$on_branch" "$scratch_dir" \
  || fail "${CARGO_FILE_ERROR} (head ${head_sha}). ${NOT_BUILT}"
if [[ "$PACKAGE_VERSION" != "$version_in_cargo_toml" ]]; then
  fail "On the release pull request's branch Cargo.toml has the version ${version_in_cargo_toml} and Cargo.lock ${PACKAGE_VERSION} (head ${head_sha}). ${NOT_BUILT}"
fi
if [[ -n "$version_of_changed_checksums" && "$version_of_changed_checksums" != "$version_in_cargo_toml" ]]; then
  fail "${RELEASE_CHECKSUMS_FILE_NAME} on the release pull request's branch is of the release ${version_of_changed_checksums}, and Cargo.toml has the version ${version_in_cargo_toml} (head ${head_sha}). ${NOT_BUILT}"
fi
echo "The release pull request changes only: ${changed_files//$'\n'/ }"
