#!/usr/bin/env bash
#
# commit-checksums.sh CHECKSUMS_FILE
#
# Commits CHECKSUMS_FILE as release-checksums.txt onto the release pull
# request's branch, as a commit whose only parent is HEAD_SHA, the head the
# release files were built for, and writes to $GITHUB_OUTPUT:
#
#   commit_sha  the new commit.
#   base_moved  `false` when the base branch is still at MAIN_SHA once the
#               commit is on the branch, so the commit holds the checksums of
#               what a merge gives. `true` when the base branch moved, or
#               could not be read, in the moment between the check below and
#               the commit: the commit is there, and is not ready to merge.
#
# It fails without committing when the base branch is no longer at MAIN_SHA
# or the pull request's branch no longer at HEAD_SHA: the files then describe
# sources that are no longer what a merge gives, and the release is prepared
# again by hand.
#
# The commit is made through the API and the branch is moved without force,
# which GitHub accepts only as a fast-forward: only while the branch still
# points at HEAD_SHA. release-please rewrites its branch by force, so a
# rewrite in the same moment wins and this commit is dropped, never the
# other way round. Nothing is ever pushed to the base branch.
#
#   REPO         owner/repo
#   BASE_BRANCH  the branch releases are made from
#   MAIN_SHA     the commit of BASE_BRANCH the files were built for
#   HEAD_REF     the release pull request's branch
#   HEAD_SHA     the head of that branch the files were built for
#   GH_TOKEN     token for `gh` (contents: write)

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

checksums_file="${1:?usage: commit-checksums.sh CHECKSUMS_FILE}"
: "${REPO:?}" "${BASE_BRANCH:?}" "${MAIN_SHA:?}" "${HEAD_REF:?}" "${HEAD_SHA:?}"

[[ "$HEAD_SHA" =~ $COMMIT_SHA_REGEX ]] || fail "'${HEAD_SHA}' is not a full commit SHA."
[[ "$HEAD_REF" =~ $RELEASE_PR_BRANCH_REGEX ]] || fail "'${HEAD_REF}' is not a release-please branch, and this script commits to no other."
[[ "$HEAD_REF" != "$BASE_BRANCH" ]] || fail "This script never commits to ${BASE_BRANCH}."
read_release_checksums "$checksums_file" \
  || fail "${checksums_file} cannot be read as the checksums of a release: ${RELEASE_CHECKSUMS_ERROR}."
readonly VERSION="$RELEASE_CHECKSUMS_VERSION"

head_of() {
  gh api "repos/${REPO}/git/ref/heads/$1" --jq .object.sha
}

moved_meanwhile() {
  fail "$1 The checksums of the v${VERSION} files were not committed, because the files were built for sources that are no longer what a merge gives. Start the '${PREPARE_WORKFLOW_NAME}' workflow again."
}

base_sha="$(head_of "$BASE_BRANCH")" || fail "Could not read the head of ${BASE_BRANCH}. ${START_ANEW}"
[[ "$base_sha" == "$MAIN_SHA" ]] || moved_meanwhile "${BASE_BRANCH} has moved from ${MAIN_SHA} to ${base_sha} while the release files were built."
branch_sha="$(head_of "$HEAD_REF")" || fail "Could not read the head of ${HEAD_REF}. ${START_ANEW}"
[[ "$branch_sha" == "$HEAD_SHA" ]] || moved_meanwhile "${HEAD_REF} has moved from ${HEAD_SHA} to ${branch_sha} while the release files were built."

blob_sha="$(jq -n --rawfile content "$checksums_file" '{content: $content, encoding: "utf-8"}' \
  | gh api --method POST "repos/${REPO}/git/blobs" --input - --jq .sha)" \
  || fail "Could not create the blob of ${RELEASE_CHECKSUMS_FILE_NAME}. ${START_ANEW}"
base_tree_sha="$(gh api "repos/${REPO}/git/commits/${HEAD_SHA}" --jq .tree.sha)" \
  || fail "Could not read the commit ${HEAD_SHA}. ${START_ANEW}"
tree_sha="$(jq -n --arg base "$base_tree_sha" --arg path "$RELEASE_CHECKSUMS_FILE_NAME" --arg blob "$blob_sha" \
  '{base_tree: $base, tree: [{path: $path, mode: "100644", type: "blob", sha: $blob}]}' \
  | gh api --method POST "repos/${REPO}/git/trees" --input - --jq .sha)" \
  || fail "Could not create the tree with ${RELEASE_CHECKSUMS_FILE_NAME}. ${START_ANEW}"
commit_sha="$(jq -n --arg tree "$tree_sha" --arg parent "$HEAD_SHA" \
  --arg message "chore(release): record the checksums of the v${VERSION} release files" \
  '{message: $message, tree: $tree, parents: [$parent]}' \
  | gh api --method POST "repos/${REPO}/git/commits" --input - --jq .sha)" \
  || fail "Could not create the commit with ${RELEASE_CHECKSUMS_FILE_NAME}. ${START_ANEW}"
[[ "$commit_sha" =~ $COMMIT_SHA_REGEX ]] || fail "The API returned no usable commit SHA."

if ! jq -n --arg sha "$commit_sha" '{sha: $sha, force: false}' \
  | gh api --method PATCH "repos/${REPO}/git/refs/heads/${HEAD_REF}" --input - --silent; then
  branch_sha="$(head_of "$HEAD_REF")" || fail "Could not move ${HEAD_REF} to ${commit_sha}, and could not read where it points. ${START_ANEW}"
  [[ "$branch_sha" == "$HEAD_SHA" ]] \
    || moved_meanwhile "${HEAD_REF} has moved from ${HEAD_SHA} to ${branch_sha} while the release files were built."
  fail "Could not move ${HEAD_REF} from ${HEAD_SHA} to ${commit_sha}, though the branch has not moved. ${START_ANEW}"
fi

echo "Committed ${RELEASE_CHECKSUMS_FILE_NAME} for v${VERSION} onto ${HEAD_REF} as ${commit_sha}."
write_output commit_sha "$commit_sha"

base_sha_after_commit="$(head_of "$BASE_BRANCH")" || base_sha_after_commit=""
if [[ "$base_sha_after_commit" == "$MAIN_SHA" ]]; then
  write_output base_moved false
else
  echo "::warning::${BASE_BRANCH} is no longer at ${MAIN_SHA} (now '${base_sha_after_commit}'), so the committed checksums are not of what a merge gives. Start the '${PREPARE_WORKFLOW_NAME}' workflow again."
  write_output base_moved true
fi
