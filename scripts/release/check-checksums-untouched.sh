#!/usr/bin/env bash
#
# check-checksums-untouched.sh
#
# CI's guard for release-checksums.txt on ordinary pull requests. Run in a
# checkout that has both commits, it fails when the pull request adds,
# changes or deletes the file, unless the pull request is the release pull
# request: one that the release bot opened from a `release-please--` branch
# of this repository itself.
#
# Only the workflow that prepares a release writes the file, onto the
# release pull request. A change to it anywhere else would make main vouch
# for files that the workflow did not build, or stop vouching for the ones
# it did.
#
# The guard is a tripwire against a mistake, not a control: a pull request
# runs its own copy of this script and of the workflow that calls it, and
# the check is not required for merging. What publishing relies on is in
# locate-release-files.sh.
#
# Required environment:
#   REPO       owner/repo of the base repository
#   HEAD_REPO  owner/repo the pull request comes from
#   HEAD_REF   the pull request's branch
#   PR_AUTHOR  the login of the account that opened the pull request
#   BASE_SHA   the commit of the base branch the pull request is compared to
#   HEAD_SHA   the pull request's head commit

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

: "${REPO:?}" "${HEAD_REPO:?}" "${HEAD_REF:?}" "${PR_AUTHOR:?}" "${BASE_SHA:?}" "${HEAD_SHA:?}"

if [[ "$HEAD_REPO" == "$REPO" && "$HEAD_REF" =~ $RELEASE_PR_BRANCH_REGEX && "$PR_AUTHOR" == "$RELEASE_PR_AUTHOR" ]]; then
  echo "This is the release pull request, which carries ${RELEASE_CHECKSUMS_FILE_NAME}."
  exit 0
fi

if ! changed="$(git diff --name-only --no-renames "${BASE_SHA}...${HEAD_SHA}" -- ":(top)${RELEASE_CHECKSUMS_FILE_NAME}")"; then
  fail "Could not compare ${HEAD_SHA} with ${BASE_SHA}."
fi
if [[ -n "$changed" ]]; then
  fail "This pull request adds, changes or deletes ${RELEASE_CHECKSUMS_FILE_NAME}. Only the '${PREPARE_WORKFLOW_NAME}' workflow writes that file, in the release pull request: it holds the SHA-256 of the files of the last release, which the GitHub Action verifies its downloads against. Take the change out of this pull request. RELEASING.md describes how the file is made."
fi
echo "${RELEASE_CHECKSUMS_FILE_NAME} is untouched."
