#!/usr/bin/env bash
#
# candidate-state.sh CANDIDATE_DIR SOURCE_ID
#
# Says whether the release pull request holds the checksums of release files
# built from the source tree in CANDIDATE_DIR (the work tree
# merge-release-pr.sh made, whose source id is SOURCE_ID), and writes to
# $GITHUB_OUTPUT:
#
#   version  the version in CANDIDATE_DIR's Cargo.toml: the release being
#            prepared.
#   state    `current` when CANDIDATE_DIR's release-checksums.txt names that
#            version and SOURCE_ID and the workflow run it names still has
#            the artifact with the files it describes: the pull request can
#            be merged and published as it is.
#            `stale` in every other case.
#   reason   why the state is `stale`:
#            `no-checksums`   the pull request has no checksums for this
#                             version: no file (the state before the first
#                             release that has one, and after release-please
#                             rewrote its branch), the previous release's
#                             file, or one that cannot be read.
#            `other-sources`  its checksums are of files built from other
#                             sources: the base branch has moved since.
#            `files-gone`     the files it describes cannot be taken from
#                             the run it names any more.
#
# It builds nothing and executes nothing from CANDIDATE_DIR: it runs
# `cargo metadata --no-deps` on the candidate's manifest and reads files.
#
# Required environment:
#   REPO         owner/repo
#   BASE_BRANCH  the branch releases are made from
#   GH_TOKEN     token for `gh` (actions: read)

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

candidate_dir="${1:?usage: candidate-state.sh CANDIDATE_DIR SOURCE_ID}"
source_id="${2:?usage: candidate-state.sh CANDIDATE_DIR SOURCE_ID}"
: "${REPO:?}" "${BASE_BRANCH:?}"

[[ "$source_id" =~ $RELEASE_CHECKSUMS_HASH_REGEX ]] || fail "'${source_id}' is not a source id."

if ! metadata="$(cargo metadata --no-deps --format-version 1 --manifest-path "${candidate_dir}/Cargo.toml")"; then
  fail "Could not read the Cargo.toml of the release pull request's source tree."
fi
version="$(jq -r --arg name "$BINARY_NAME" '[.packages[] | select(.name == $name) | .version] | first // empty' <<<"$metadata")"
[[ "$version" =~ $RELEASE_CHECKSUMS_VERSION_REGEX ]] \
  || fail "The Cargo.toml of the release pull request names version '${version}', which is not a plain X.Y.Z release version, so no release files were built."
write_output version "$version"

checksums_file="${candidate_dir}/${RELEASE_CHECKSUMS_FILE_NAME}"
if [[ ! -e "$checksums_file" ]]; then
  echo "The release pull request has no ${RELEASE_CHECKSUMS_FILE_NAME} yet."
  reason=no-checksums
elif ! read_release_checksums "$checksums_file"; then
  echo "The ${RELEASE_CHECKSUMS_FILE_NAME} of the release pull request cannot be read (${RELEASE_CHECKSUMS_ERROR})."
  reason=no-checksums
elif [[ "$RELEASE_CHECKSUMS_VERSION" != "$version" ]]; then
  echo "The ${RELEASE_CHECKSUMS_FILE_NAME} of the release pull request is for v${RELEASE_CHECKSUMS_VERSION}, the previous release."
  reason=no-checksums
elif [[ "$RELEASE_CHECKSUMS_SOURCE" != "$source_id" ]]; then
  echo "The ${RELEASE_CHECKSUMS_FILE_NAME} of the release pull request describes files built from other sources than the ones a merge gives now."
  reason=other-sources
else
  artifact_name="$(release_files_artifact_name "$checksums_file")"
  run_id="$RELEASE_CHECKSUMS_RUN_ID"
  if ! artifact_state="$(state_of_release_files_artifact "$REPO" "$BASE_BRANCH" "$run_id" "$artifact_name" "$candidate_dir")"; then
    fail "Could not ask for workflow run ${run_id} of ${REPO} and its artifacts. ${TRY_AGAIN}"
  fi
  if [[ "$artifact_state" == found ]]; then
    echo "The release pull request holds the checksums of the v${version} files that workflow run ${run_id} built from these sources."
    write_output state current
    exit 0
  fi
  echo "The artifact ${artifact_name} with the v${version} files cannot be taken from workflow run ${run_id} (${artifact_state})."
  reason=files-gone
fi
write_output state stale
write_output reason "$reason"
