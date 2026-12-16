#!/usr/bin/env bash
#
# set-commit-status.sh COMMIT_SHA STATE DESCRIPTION
#
# Sets the commit status `release-checksums` of COMMIT_SHA to STATE
# (`pending`, `success`, `failure` or `error`). The release pull request
# shows the status of its head commit: it is `success` only on a commit that
# holds the checksums of release files built from the sources a merge gives
# and for which the advisory checks passed, and that is the only state in
# which the pull request may be merged.
#
# `success` is what the caller asks for, and the advisory record of
# COMMIT_SHA decides whether it is set (record-advisory-checks.sh writes the
# record). Every script that sets the status goes through here, so no
# workflow can set it to success on a commit whose checks did not pass:
#
#   record `success`             success, with DESCRIPTION.
#   record `failure` or `error`  failure: the checks failed for this commit.
#   record `pending`, or none    pending: the checks have not passed for it.
#
# The other states are set as asked, without reading the record.
#
# Required environment:
#   REPO      owner/repo
#   GH_TOKEN  token for `gh` (statuses: write)
# Optional environment:
#   RUN_URL   the workflow run, linked from the status

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

usage="usage: set-commit-status.sh COMMIT_SHA STATE DESCRIPTION"
commit_sha="${1:?$usage}"
state="${2:?$usage}"
description="${3:?$usage}"
: "${REPO:?}"

[[ "$commit_sha" =~ $COMMIT_SHA_REGEX ]] || fail "'${commit_sha}' is not a full commit SHA."
case "$state" in
  pending | success | failure | error) ;;
  *) fail "'${state}' is not a commit status state." ;;
esac

if [[ "$state" == success ]]; then
  if ! advisory_record="$(advisory_record_of "$commit_sha")"; then
    fail "Could not read the ${ADVISORY_RECORD_CONTEXT} status of ${commit_sha}, so its ${RELEASE_STATUS_CONTEXT} status was not set to success."
  fi
  case "$advisory_record" in
    success) ;;
    failure | error)
      state=failure
      description="The advisory checks failed for this commit. Do not merge. Fix what they found, then run '${PREPARE_WORKFLOW_NAME}' again."
      ;;
    *)
      state=pending
      description="The advisory checks have not passed for this commit; run '${PREPARE_WORKFLOW_NAME}'. Do not merge."
      ;;
  esac
  echo "The ${ADVISORY_RECORD_CONTEXT} status of ${commit_sha} is ${advisory_record}."
fi

if ! post_commit_status "$RELEASE_STATUS_CONTEXT" "$commit_sha" "$state" "$description"; then
  fail "Could not set the ${RELEASE_STATUS_CONTEXT} status of ${commit_sha} to ${state}."
fi
echo "Set the ${RELEASE_STATUS_CONTEXT} status of ${commit_sha} to ${state}: ${description}"
