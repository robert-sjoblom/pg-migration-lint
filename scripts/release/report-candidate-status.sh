#!/usr/bin/env bash
#
# report-candidate-status.sh
#
# Sets the `release-checksums` status of the release pull request's head
# from what candidate-state.sh found, so that the status is green only on a
# head whose committed checksums are of files built from the sources a merge
# gives now:
#
#   current                 success: ready to merge. set-commit-status.sh
#                           sets it only when the advisory checks passed for
#                           the head, and otherwise pending or failure.
#   stale, `other-sources`  pending: the base branch moved since the files
#                           were built.
#   stale, `no-checksums`   pending: the files are not built.
#   stale, `files-gone`     pending: the built files can no longer be used.
#
# With BUILDING=true a stale state is reported as a build in progress
# instead: the workflow that prepares the release is about to build.
#
# With CHECKING=true a current state is reported as pending instead: the
# workflow that prepares the release has its advisory checks still to run,
# and calls this script again without CHECKING when they have passed and
# record-advisory-checks.sh has recorded that. With both set no state gives
# success.
#
# Required environment:
#   REPO         owner/repo
#   BASE_BRANCH  the branch releases are made from
#   MAIN_SHA     the commit of BASE_BRANCH the head was compared with
#   HEAD_SHA     the head of the release pull request
#   STATE        candidate-state.sh's `state`
#   REASON       candidate-state.sh's `reason` (with `stale`)
#   VERSION      candidate-state.sh's `version`
#   GH_TOKEN     token for `gh` (statuses: write)
# Optional environment:
#   BUILDING     `true` when this workflow run builds the files next
#   CHECKING     `true` when this workflow run runs its advisory checks next
#   RUN_URL      the workflow run, linked from the status

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

: "${REPO:?}" "${BASE_BRANCH:?}" "${HEAD_SHA:?}" "${MAIN_SHA:?}" "${STATE:?}" "${VERSION:?}"

[[ "$MAIN_SHA" =~ $COMMIT_SHA_REGEX ]] || fail "'${MAIN_SHA}' is not a full commit SHA."
[[ "$VERSION" =~ $RELEASE_CHECKSUMS_VERSION_REGEX ]] || fail "'${VERSION}' is not a release version."
readonly BASE_COMMIT="${MAIN_SHA:0:12}"
readonly RUN_PREPARE="run '${PREPARE_WORKFLOW_NAME}'"

case "$STATE" in
  current)
    if [[ "${CHECKING-}" == true ]]; then
      status=pending
      description="Checking v${VERSION} for advisories before its checksums are confirmed for ${BASE_BRANCH} at ${BASE_COMMIT}. Do not merge yet."
    else
      status=success
      description="The committed checksums of the v${VERSION} release files match ${BASE_BRANCH} at ${BASE_COMMIT}. Ready to merge."
    fi
    ;;
  stale)
    status=pending
    if [[ "${BUILDING-}" == true ]]; then
      description="Building the v${VERSION} release files for ${BASE_BRANCH} at ${BASE_COMMIT}. Do not merge yet."
    else
      case "${REASON-}" in
        other-sources) description="${BASE_BRANCH} moved since the release files were built; ${RUN_PREPARE} again. Do not merge." ;;
        no-checksums) description="The v${VERSION} release files are not built; ${RUN_PREPARE}. Do not merge." ;;
        files-gone) description="The built v${VERSION} release files can no longer be used; ${RUN_PREPARE} again. Do not merge." ;;
        *) fail "'${REASON-}' is not a reason candidate-state.sh gives." ;;
      esac
    fi
    ;;
  *) fail "'${STATE}' is not a state candidate-state.sh gives." ;;
esac

"${RELEASE_SCRIPTS_DIR}/set-commit-status.sh" "$HEAD_SHA" "$status" "$description"
