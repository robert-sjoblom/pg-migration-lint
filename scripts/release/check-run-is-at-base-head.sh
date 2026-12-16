#!/usr/bin/env bash
#
# check-run-is-at-base-head.sh: fails unless the base branch is at MAIN_SHA,
# the commit this workflow run was started for.
#
# A workflow run keeps the commit it was started for: a run that waited in
# the queue still checks out that commit and executes its workflow file. (So
# does a re-run of an earlier run, which refuse-rerun.sh stops before this.) The workflow that prepares a release must build
# for the base branch as it is now, and publishing takes files only from a
# run whose commit has the tree the release was made from, so a run for an
# older commit is stopped here, before it builds or sets a status. The
# workflow calls it a second time before it confirms checksums the pull
# request held already, as its advisory checks ran in between; a failure
# there is followed by a failure status.
#
# Required environment:
#   REPO         owner/repo
#   BASE_BRANCH  the branch releases are made from
#   MAIN_SHA     the commit of BASE_BRANCH the run was started for
#   GH_TOKEN     token for `gh` (contents: read)

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

: "${REPO:?}" "${BASE_BRANCH:?}" "${MAIN_SHA:?}"

if ! base_sha="$(gh api "repos/${REPO}/git/ref/heads/${BASE_BRANCH}" --jq .object.sha)"; then
  fail "Could not read the head of ${BASE_BRANCH} of ${REPO}. This run stops here: it commits nothing and does not set the status to success. Start the '${PREPARE_WORKFLOW_NAME}' workflow anew."
fi
if [[ "$base_sha" != "$MAIN_SHA" ]]; then
  fail "This run is for ${BASE_BRANCH} at ${MAIN_SHA}, and ${BASE_BRANCH} is now at ${base_sha}. This run stops here: it commits nothing and does not set the status to success. Start the '${PREPARE_WORKFLOW_NAME}' workflow anew on ${BASE_BRANCH}: a re-run of an earlier run, and a run that waited while ${BASE_BRANCH} moved, is still a run for the older commit."
fi
echo "${BASE_BRANCH} is at ${MAIN_SHA}."
