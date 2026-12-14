#!/usr/bin/env bash
#
# merge-release-pr.sh HEAD_SHA CANDIDATE_DIR
#
# Creates CANDIDATE_DIR, a new work tree of the repository the script is run
# in, holding the source tree that merging the release pull request gives:
# the current commit, which the workflow checked out from the base branch,
# merged with HEAD_SHA, the head of the release pull request. The merge is
# left uncommitted. Prints the source id of that tree (source-id.sh) as its
# last line.
#
# The release is this tree and not the pull request's head, because the head
# can lag the base branch: release-please rewrites its branch only when the
# pull request's text changes, so a commit that changes no release note
# leaves the branch where it was, and the merge then brings that commit into
# the release.
#
# Fails unless the merged tree is the current commit's tree with only the
# files of a release changed, and in Cargo.toml and Cargo.lock only the
# package's version (require_base_tree_with_only_a_release_changed in
# common.sh).
#
# The work tree is for reading: the version in its Cargo.toml and its
# release-checksums.txt (candidate-state.sh). Nothing is executed from it
# and nothing is built in it: the build jobs write the same merge out
# themselves, without release-checksums.txt (export-build-tree.sh), and get
# the same source id.

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

head_sha="${1:?usage: merge-release-pr.sh HEAD_SHA CANDIDATE_DIR}"
candidate_dir="${2:?usage: merge-release-pr.sh HEAD_SHA CANDIDATE_DIR}"

[[ "$head_sha" =~ $COMMIT_SHA_REGEX ]] || fail "'${head_sha}' is not a full commit SHA."
[[ ! -e "$candidate_dir" ]] || fail "${candidate_dir} exists already."

if ! git cat-file -e "${head_sha}^{commit}" 2>/dev/null; then
  fail "The commit ${head_sha}, the head of the release pull request when this run looked, is not in the checkout: the branch has been rewritten since. Run this workflow again."
fi

git worktree add --quiet --detach "$candidate_dir" HEAD >&2
if ! git -C "$candidate_dir" -c user.name=release -c user.email=release@invalid \
  merge --no-commit --no-ff "$head_sha" >&2; then
  fail "The release pull request (head ${head_sha}) does not merge cleanly into $(git rev-parse HEAD), so there is no source tree to build the release files from. release-please rewrites its branch when the next commit that changes the release notes reaches the base branch; until then the pull request cannot be merged either."
fi

scratch_dir="$(mktemp -d)"
trap 'rm -rf -- "$scratch_dir"' EXIT
merged_tree="$(git -C "$candidate_dir" write-tree)" || fail "Could not read the merged tree in ${candidate_dir}."
require_base_tree_with_only_a_release_changed "$merged_tree" "$head_sha" "$scratch_dir"

(cd "$candidate_dir" && "${RELEASE_SCRIPTS_DIR}/source-id.sh")
