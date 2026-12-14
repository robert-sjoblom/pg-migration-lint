#!/usr/bin/env bash
#
# refuse-rerun.sh: fails unless this is the first attempt of the workflow
# run that prepares a release.
#
# "Re-run all jobs" on a run makes GitHub delete every artifact the earlier
# attempt kept as soon as the new attempt starts, whatever the new attempt
# then does. For this workflow those are the release files a
# release-checksums.txt names. A re-run of the failed jobs, or of one job,
# was seen to leave the artifacts alone. This script does not find out which
# kind of re-run it is in, so it treats every one alike: the attempt is
# refused, and the files the run built are taken as possibly gone. Nothing
# is lost by that. A new run, which has a new id and deletes nothing, looks
# for the files itself: it builds again only when they are gone, and sets
# the status to success without building when they are still there.
#
# A re-run cannot be prevented, and a deletion cannot be undone. What is
# left to do is to say so: when the open release pull request's head holds
# checksums that name this run, its `release-checksums` status, which may be
# green, is set to failure, because the files it stands for may no longer
# exist. A pull request whose checksums name another run is left alone: that
# run's files are untouched. Nothing here ever sets a status to success.
#
# Required environment:
#   RUN_ATTEMPT  the attempt number of this workflow run, 1 for the first
#   RUN_ID       the id of this workflow run
#   REPO         owner/repo
#   BASE_BRANCH  the branch releases are made from
#   GH_TOKEN     token for `gh` (contents: read, pull-requests: read,
#                statuses: write)
# Optional environment:
#   RUN_URL      the page of this workflow run, linked from the status

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

: "${RUN_ATTEMPT:?}" "${RUN_ID:?}" "${REPO:?}" "${BASE_BRANCH:?}"

[[ "$RUN_ATTEMPT" =~ ^[1-9][0-9]*$ ]] || fail "'${RUN_ATTEMPT}' is not the attempt number of a workflow run."
[[ "$RUN_ID" =~ ^[1-9][0-9]*$ ]] || fail "'${RUN_ID}' is not the id of a workflow run."
if [[ "$RUN_ATTEMPT" == 1 ]]; then
  echo "This is the first attempt of workflow run ${RUN_ID}."
  exit 0
fi

scratch_dir="$(mktemp -d)"
trap 'rm -rf -- "$scratch_dir"' EXIT

# Prints the head commit of the open release pull request when its
# release-checksums.txt names this run, and nothing otherwise.
head_whose_checksums_name_this_run() {
  local found="${scratch_dir}/found" checksums="${scratch_dir}/checksums" head_sha

  GITHUB_OUTPUT="$found" "${RELEASE_SCRIPTS_DIR}/find-release-pr.sh" >/dev/null || return 1
  head_sha="$(sed -n 's/^head_sha=//p' "$found")"
  [[ "$head_sha" =~ $COMMIT_SHA_REGEX ]] || return 0
  gh api -H "Accept: application/vnd.github.raw" \
    "repos/${REPO}/contents/${RELEASE_CHECKSUMS_FILE_NAME}?ref=${head_sha}" > "$checksums" 2>/dev/null || return 0
  read_release_checksums "$checksums" || return 0
  [[ "$RELEASE_CHECKSUMS_RUN_ID" == "$RUN_ID" ]] || return 0
  printf '%s %s\n' "$head_sha" "$RELEASE_CHECKSUMS_VERSION"
}

status_note="No status was changed: no open release pull request holds checksums that name this run."
if ! named_by="$(head_whose_checksums_name_this_run)"; then
  status_note="The open release pull request could not be looked up, so no status was changed: do not merge a release pull request whose ${RELEASE_CHECKSUMS_FILE_NAME} names run ${RUN_ID}."
elif [[ -n "$named_by" ]]; then
  head_sha="${named_by%% *}"
  version="${named_by#* }"
  "${RELEASE_SCRIPTS_DIR}/set-commit-status.sh" "$head_sha" failure \
    "Run ${RUN_ID} was re-run: its v${version} release files may be gone. Do not merge. Start '${PREPARE_WORKFLOW_NAME}' anew."
  status_note="The ${RELEASE_STATUS_CONTEXT} status of the release pull request's head ${head_sha}, whose checksums name this run, was set to failure: do not merge it until a new run has set it to success again."
fi

fail "This is attempt ${RUN_ATTEMPT} of workflow run ${RUN_ID}, and every attempt after the first is refused: it builds nothing. 'Re-run all jobs' makes GitHub delete everything the earlier attempt kept, the release files included; a re-run of failed jobs or of one job was seen to leave them. This workflow does not find out which kind this re-run is, so the release files this run built may be gone. ${status_note} Never re-run a '${PREPARE_WORKFLOW_NAME}' run: start a new one (Actions, '${PREPARE_WORKFLOW_NAME}', Run workflow, on ${BASE_BRANCH}). It builds again only if the files are gone. If a release pull request whose checksums name run ${RUN_ID} is merged already and its release is not published yet, run the publish jobs: they publish if the files are still there, and if they are gone that release can no longer be published; see 'When the release job fails' in RELEASING.md."
