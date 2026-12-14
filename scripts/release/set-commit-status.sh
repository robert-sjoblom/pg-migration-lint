#!/usr/bin/env bash
#
# set-commit-status.sh COMMIT_SHA STATE DESCRIPTION
#
# Sets the commit status `release-checksums` of COMMIT_SHA to STATE
# (`pending`, `success`, `failure` or `error`). The release pull request
# shows the status of its head commit: it is `success` only on a commit that
# holds the checksums of release files built from the sources a merge gives,
# and that is the only state in which the pull request may be merged.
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

if ! jq -n --arg state "$state" --arg context "$RELEASE_STATUS_CONTEXT" \
  --arg description "${description:0:140}" --arg target_url "${RUN_URL:-}" \
  '{state: $state, context: $context, description: $description}
   + (if $target_url == "" then {} else {target_url: $target_url} end)' \
  | gh api --method POST "repos/${REPO}/statuses/${commit_sha}" --input - --silent; then
  fail "Could not set the ${RELEASE_STATUS_CONTEXT} status of ${commit_sha} to ${state}."
fi
echo "Set the ${RELEASE_STATUS_CONTEXT} status of ${commit_sha} to ${state}: ${description}"
