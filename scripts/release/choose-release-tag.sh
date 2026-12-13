#!/usr/bin/env bash
#
# choose-release-tag.sh: says which release the publish jobs work on, and
# writes its tag to $GITHUB_OUTPUT as `tag_name`.
#
# After a push it is the release that release-please just made
# (RELEASED_TAG). When the workflow is started by hand it is the tag typed
# in (DISPATCHED_TAG): the way to publish a release whose publish jobs did
# not run or cannot be run again, see RELEASING.md. The publish jobs make the
# same checks either way.
#
# Fails unless the tag is vX.Y.Z, and, when started by hand, unless the
# workflow was started on the default branch, so that the workflow file that
# publishes is the reviewed one.
#
# Required environment:
#   EVENT_NAME      `push` or `workflow_dispatch`
#   REF             the ref the workflow runs on, such as refs/heads/main
#   DEFAULT_BRANCH  the repository's default branch
#   DISPATCHED_TAG  the `tag` input (with workflow_dispatch)
#   RELEASED_TAG    release-please's `tag_name` output (with push)

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

: "${EVENT_NAME:?}" "${REF:?}" "${DEFAULT_BRANCH:?}"

if [[ "$EVENT_NAME" == workflow_dispatch ]]; then
  if [[ "$REF" != "refs/heads/${DEFAULT_BRANCH}" ]]; then
    fail "$(printf 'The workflow was started on %q. Start it on the branch %s: a release is published by the workflow file of that branch only.' "$REF" "$DEFAULT_BRANCH")"
  fi
  tag="${DISPATCHED_TAG-}"
  origin="the 'tag' input"
else
  tag="${RELEASED_TAG-}"
  origin="the tag release-please reported"
fi

LC_ALL=C
if [[ ! "$tag" =~ ^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
  fail "$(printf '%s is %q, which is not a release tag of the form vX.Y.Z. Nothing was published.' "$origin" "$tag")"
fi
write_output tag_name "$tag"
