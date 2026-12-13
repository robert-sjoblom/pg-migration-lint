#!/usr/bin/env bash
#
# locate-release-files.sh
#
# First step of publishing a release. Run in a checkout of the release's
# tag, it checks that the tagged commit's release-checksums.txt describes
# files that may be published as this release, finds the workflow artifact
# that holds them, and writes to $GITHUB_OUTPUT:
#
#   artifact_name  the artifact with the release files
#   run_id         the workflow run that built them and keeps the artifact,
#                  as release-checksums.txt names it
#
# It fails, and the workflow then publishes nothing and leaves the major
# version tag where it is, when release-checksums.txt is missing or cannot
# be read, names another version than the tag, names another source id than
# the tagged commit has (source-id.sh: the files were built from other
# sources), when the tag has no GitHub release, when the workflow run the
# file names is not a run of the workflow that prepares a release, started
# by hand on the base branch of this repository at a commit in the tagged
# commit's history that differs from it only in the files a release changes,
# or when that run no longer has the artifact. It fails first of all when
# the tagged commit is not in the history of the base branch as the checkout
# has it (refs/remotes/origin/BASE_BRANCH): a release is a commit of that
# branch.
# The artifact is taken from that run and no other.
# Nothing is ever built in its place: the committed hashes are of the files
# built before the merge, and no other file has them.
#
# Required environment:
#   REPO         owner/repo
#   BASE_BRANCH  the branch releases are made from
#   TAG_NAME     the tag of the release, vX.Y.Z
#   GH_TOKEN     token for `gh` (actions: read, contents: read)

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

: "${REPO:?}" "${BASE_BRANCH:?}" "${TAG_NAME:?}"

readonly NOTHING_PUBLISHED="Nothing was published and the major version tag was not moved. The files of a release are only ever the ones built in its release pull request, so ${TAG_NAME} cannot get files any more: follow 'When the release job fails' in RELEASING.md to withdraw it and make the next patch release."

[[ "$TAG_NAME" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "The release tag '${TAG_NAME}' is not vX.Y.Z. ${NOTHING_PUBLISHED}"
readonly TAG_VERSION="${TAG_NAME#v}"

if ! git merge-base --is-ancestor HEAD "refs/remotes/origin/${BASE_BRANCH}" 2>/dev/null; then
  fail "The commit of ${TAG_NAME} is not in the history of ${BASE_BRANCH}, and a release is only ever a commit of ${BASE_BRANCH}. Nothing was published and the major version tag was not moved. If the tag was typed by hand, check it; if release-please made it, see 'When the release job fails' in RELEASING.md."
fi

if [[ ! -e "$RELEASE_CHECKSUMS_FILE_NAME" ]]; then
  fail "The commit of ${TAG_NAME} has no ${RELEASE_CHECKSUMS_FILE_NAME}: the release pull request was merged before the '${PREPARE_WORKFLOW_NAME}' workflow had committed the checksums of its files. ${NOTHING_PUBLISHED}"
fi
if ! read_release_checksums "$RELEASE_CHECKSUMS_FILE_NAME"; then
  fail "The ${RELEASE_CHECKSUMS_FILE_NAME} in the commit of ${TAG_NAME} cannot be read as the checksums of a release: ${RELEASE_CHECKSUMS_ERROR}. ${NOTHING_PUBLISHED}"
fi
if [[ "$RELEASE_CHECKSUMS_VERSION" != "$TAG_VERSION" ]]; then
  fail "The ${RELEASE_CHECKSUMS_FILE_NAME} in the commit of ${TAG_NAME} is for v${RELEASE_CHECKSUMS_VERSION}: the release pull request was merged before the '${PREPARE_WORKFLOW_NAME}' workflow had committed the checksums of the ${TAG_NAME} files (its ${RELEASE_STATUS_CONTEXT} status was not green). ${NOTHING_PUBLISHED}"
fi

source_id="$("${RELEASE_SCRIPTS_DIR}/source-id.sh")" || fail "Could not compute the source id of the commit of ${TAG_NAME}. Nothing was published and the major version tag was not moved. To try again, $(publish_again "$TAG_NAME")."
if [[ "$RELEASE_CHECKSUMS_SOURCE" != "$source_id" ]]; then
  fail "The ${TAG_NAME} files were built from other sources than the commit of ${TAG_NAME} holds (source id ${RELEASE_CHECKSUMS_SOURCE} in ${RELEASE_CHECKSUMS_FILE_NAME}, ${source_id} for the commit): a commit reached ${BASE_BRANCH} after the files were built and before the release pull request was merged (its ${RELEASE_STATUS_CONTEXT} status was not green for that state). ${NOTHING_PUBLISHED}"
fi

if ! gh api "repos/${REPO}/releases/tags/${TAG_NAME}" --silent; then
  fail "Could not read a GitHub release for the tag ${TAG_NAME} of ${REPO}: this job adds files to the release that release-please made and never makes one. Nothing was published and the major version tag was not moved. If the release exists, $(publish_again "$TAG_NAME")."
fi

artifact_name="$(release_files_artifact_name "$RELEASE_CHECKSUMS_FILE_NAME")"
run_id="$RELEASE_CHECKSUMS_RUN_ID"
if ! artifact_state="$(state_of_release_files_artifact "$REPO" "$BASE_BRANCH" "$run_id" "$artifact_name" .)"; then
  fail "Could not ask for workflow run ${run_id} of ${REPO} and its artifacts, so the ${TAG_NAME} files were not looked for. Nothing was published and the major version tag was not moved. To try again, $(publish_again "$TAG_NAME")."
fi
case "$artifact_state" in
  found) ;;
  untrusted-run)
    fail "Workflow run ${run_id}, which ${RELEASE_CHECKSUMS_FILE_NAME} in the commit of ${TAG_NAME} names as the build of its files, is not a run of ${PREPARE_WORKFLOW_PATH} started by hand on ${BASE_BRANCH} of ${REPO} at a commit in the history of ${TAG_NAME} with the same tree as ${TAG_NAME} outside the files a release changes, so its artifacts are not release files. ${NOTHING_PUBLISHED}"
    ;;
  *)
    fail "Workflow run ${run_id} has no artifact named ${artifact_name} that can still be downloaded, so the ${TAG_NAME} files built in the release pull request are gone (artifacts expire after 90 days; 'Re-run all jobs' on that run deletes them; the run or the artifact may have been deleted). ${NOTHING_PUBLISHED}"
    ;;
esac

echo "The ${TAG_NAME} files are in the artifact ${artifact_name} of workflow run ${run_id}."
write_output artifact_name "$artifact_name"
write_output run_id "$run_id"
