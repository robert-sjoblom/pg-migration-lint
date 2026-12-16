#!/usr/bin/env bash
#
# record-advisory-checks.sh COMMIT_SHA started
# record-advisory-checks.sh COMMIT_SHA passed
# record-advisory-checks.sh COMMIT_SHA finished JOB_RESULT...
#
# Writes the advisory record of COMMIT_SHA, a head of the release pull
# request: its commit status `release-advisories`. The record says whether
# the advisory checks of the workflow that prepares a release passed for
# that commit. set-commit-status.sh reads it and sets `release-checksums` to
# success only on a commit whose record is `success`, whichever workflow
# asks. That is why a failed check stays red: the workflow that runs on a
# push compares checksums and runs no check, and it cannot write `success`
# here.
#
# The record sits on the commit the `release-checksums` status sits on. That
# commit's release-checksums.txt names one source tree, and the status is
# green only while a merge gives that tree, so a `success` here always
# stands for checks that read the dependencies the release is built from.
#
#   started   pending. The run is about to check, and a `success` from an
#             earlier run does not stand while it does. The record stays
#             pending when the run dies before it gets to say more.
#   passed    success. Only for the jobs that need all the advisory jobs.
#   finished  failure when one of the JOB_RESULTs, the results of the
#             advisory jobs, is `failure`. Otherwise the record is left as
#             it is. In a later attempt of a run it is left too: the
#             advisory jobs then fail because they refuse a re-run, which
#             says nothing about advisories.
#
# Required environment:
#   REPO         owner/repo
#   BASE_BRANCH  the branch releases are made from
#   MAIN_SHA     the commit of BASE_BRANCH the checks read
#   GH_TOKEN     token for `gh` (statuses: write)
#   RUN_ATTEMPT  with `finished`: the attempt number of this workflow run
# Optional environment:
#   RUN_URL      the workflow run, linked from the status

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

usage="usage: record-advisory-checks.sh COMMIT_SHA started|passed|finished [JOB_RESULT...]"
commit_sha="${1:?$usage}"
outcome="${2:?$usage}"
shift 2
: "${REPO:?}" "${BASE_BRANCH:?}" "${MAIN_SHA:?}"

[[ "$commit_sha" =~ $COMMIT_SHA_REGEX ]] || fail "'${commit_sha}' is not a full commit SHA."
[[ "$MAIN_SHA" =~ $COMMIT_SHA_REGEX ]] || fail "'${MAIN_SHA}' is not a full commit SHA."
readonly CHECKED="${BASE_BRANCH} at ${MAIN_SHA:0:12}"

case "$outcome" in
  started)
    [[ $# -eq 0 ]] || fail "$usage"
    state=pending
    description="The advisory checks for ${CHECKED} have not passed yet."
    ;;
  passed)
    [[ $# -eq 0 ]] || fail "$usage"
    state=success
    description="The advisory checks passed for ${CHECKED}."
    ;;
  finished)
    [[ $# -gt 0 ]] || fail "$usage"
    : "${RUN_ATTEMPT:?}"
    [[ "$RUN_ATTEMPT" =~ ^[1-9][0-9]*$ ]] || fail "'${RUN_ATTEMPT}' is not the attempt number of a workflow run."
    a_check_failed=false
    for job_result in "$@"; do
      case "$job_result" in
        failure) a_check_failed=true ;;
        success | cancelled | skipped) ;;
        *) fail "'${job_result}' is not the result of a job." ;;
      esac
    done
    if [[ "$RUN_ATTEMPT" != 1 ]]; then
      echo "This is attempt ${RUN_ATTEMPT} of the run, in which the advisory jobs check nothing. The ${ADVISORY_RECORD_CONTEXT} status of ${commit_sha} is left as it is."
      exit 0
    fi
    if [[ "$a_check_failed" != true ]]; then
      echo "No advisory job failed ($*). The ${ADVISORY_RECORD_CONTEXT} status of ${commit_sha} is left as it is."
      exit 0
    fi
    state=failure
    description="An advisory check failed for ${CHECKED}. Do not merge. See the workflow run."
    ;;
  *) fail "$usage" ;;
esac

if ! post_commit_status "$ADVISORY_RECORD_CONTEXT" "$commit_sha" "$state" "$description"; then
  fail "Could not set the ${ADVISORY_RECORD_CONTEXT} status of ${commit_sha} to ${state}."
fi
echo "Set the ${ADVISORY_RECORD_CONTEXT} status of ${commit_sha} to ${state}: ${description}"
