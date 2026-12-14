#!/usr/bin/env bash
#
# find-release-pr.sh: finds the open release pull request, the one
# release-please keeps for the next release, and writes to $GITHUB_OUTPUT:
#
#   state     `none` when there is no release pull request, `found` when
#             there is one.
#   number, head_sha, head_ref
#             the pull request, its head commit and its branch (with `found`).
#
# The pull request is found by release-please's label, not by the action's
# outputs: the action reports a pull request only in a run that created or
# changed it. It must come from a branch of this repository whose name
# starts with `release-please--`. Two such pull requests are an error.
#
# Required environment:
#   REPO         owner/repo
#   BASE_BRANCH  the branch releases are made from
#   GH_TOKEN     token for `gh` (pull-requests: read)

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

: "${REPO:?}" "${BASE_BRANCH:?}"

if ! pull_requests="$(gh pr list --repo "$REPO" --state open --base "$BASE_BRANCH" --label "$RELEASE_PR_LABEL" \
  --json number,headRefName,headRefOid,isCrossRepository --limit 50)"; then
  fail "Could not list the open pull requests of ${REPO}. ${TRY_AGAIN}"
fi
release_pull_requests="$(jq -c '[.[] | select(.isCrossRepository | not) | select(.headRefName | startswith("release-please--"))]' <<<"$pull_requests")"

case "$(jq 'length' <<<"$release_pull_requests")" in
  0)
    echo "No open release pull request."
    write_output state none
    exit 0
    ;;
  1) ;;
  *)
    fail "More than one open pull request of ${REPO} has the label '${RELEASE_PR_LABEL}' and a release-please branch: $(jq -c 'map(.number)' <<<"$release_pull_requests"). Close all but the one release-please maintains, then try again. ${TRY_AGAIN}"
    ;;
esac

number="$(jq -r '.[0].number' <<<"$release_pull_requests")"
head_sha="$(jq -r '.[0].headRefOid' <<<"$release_pull_requests")"
head_ref="$(jq -r '.[0].headRefName' <<<"$release_pull_requests")"
[[ "$number" =~ ^[0-9]+$ ]] || fail "The release pull request has no usable number."
[[ "$head_sha" =~ $COMMIT_SHA_REGEX ]] || fail "The release pull request #${number} has no usable head commit."
[[ "$head_ref" =~ $RELEASE_PR_BRANCH_REGEX ]] || fail "The branch of the release pull request #${number} has a name this workflow does not accept."

write_output state found
write_output number "$number"
write_output head_sha "$head_sha"
write_output head_ref "$head_ref"
