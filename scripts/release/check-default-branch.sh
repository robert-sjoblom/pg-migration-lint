#!/usr/bin/env bash
#
# check-default-branch.sh: fails unless the workflow runs on the
# repository's default branch.
#
# The workflow that prepares a release is started by hand, and a workflow
# started by hand runs the workflow file and the scripts of the ref it was
# started on. Only the default branch's are the reviewed ones, so the release
# files are built, and their checksums committed, by a run on that branch and
# by no other. Publishing does not rely on this check, which a changed
# workflow file would not make: it publishes only a release whose commit is
# in the default branch's history, and takes files only from a run at a
# commit that is in the history of the release's commit and has that commit's
# tree outside the files a release changes (common.sh).
#
# Required environment:
#   REF             the ref the workflow runs on, such as refs/heads/main
#   DEFAULT_BRANCH  the repository's default branch

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

: "${REF:?}" "${DEFAULT_BRANCH:?}"

if [[ "$REF" != "refs/heads/${DEFAULT_BRANCH}" ]]; then
  fail "$(printf 'The workflow was started on %q. Start it on the branch %s: release files are built by the workflow file of that branch only. Nothing was built or committed.' "$REF" "$DEFAULT_BRANCH")"
fi
echo "Running on ${DEFAULT_BRANCH}."
