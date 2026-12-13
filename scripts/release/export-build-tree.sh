#!/usr/bin/env bash
#
# export-build-tree.sh HEAD_SHA BUILD_DIR
#
# Run in a checkout of the base branch, it creates BUILD_DIR, the directory
# the release files are built in: the source tree that merging the release
# pull request (head HEAD_SHA) into the current commit gives, without
# release-checksums.txt. Prints the source id of that tree as its last line.
#
# The source id leaves out release-checksums.txt, which is committed after
# the build, so a build must not be able to read that file from anywhere:
# whatever it held would be in none of the hashes that vouch for the release.
# The merge is therefore made in git's object store (`git merge-tree`), not
# in a work tree, and the files are written from a scratch index: no file
# named release-checksums.txt is written to disk at any point, and BUILD_DIR
# holds exactly the files the source id lists, and no git metadata.
#
# Every file written is then compared with the tracked one: a regular file
# must have the bytes whose hash the index lists, a symlink the target. A
# .gitattributes or a git setting that makes git write other bytes (eol,
# ident, a filter) fails the export, as the source id would not describe
# what is built.
#
# Fails when HEAD_SHA is not in the checkout, the merge has conflicts, the
# merged tree is not the current commit's tree with only the files of a
# release changed, and in Cargo.toml and Cargo.lock only the package's
# version (require_base_tree_with_only_a_release_changed in common.sh), the
# merged tree has no source id or BUILD_DIR exists. After a
# failure BUILD_DIR may exist and be incomplete; the job has failed and
# builds nothing from it.

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

head_sha="${1:?usage: export-build-tree.sh HEAD_SHA BUILD_DIR}"
build_dir="${2:?usage: export-build-tree.sh HEAD_SHA BUILD_DIR}"

[[ "$head_sha" =~ $COMMIT_SHA_REGEX ]] || fail "'${head_sha}' is not a full commit SHA."
[[ "$build_dir" == /* ]] || build_dir="${PWD}/${build_dir}"
[[ ! -e "$build_dir" && ! -L "$build_dir" ]] || fail "${build_dir} exists already."

top_level="$(git rev-parse --show-toplevel)" || fail "export-build-tree.sh must run inside a git work tree."
cd "$top_level"

if ! git cat-file -e "${head_sha}^{commit}" 2>/dev/null; then
  fail "The commit ${head_sha}, the head of the release pull request when this run looked, is not in the checkout: the branch has been rewritten since. Run this workflow again."
fi
if ! merged_tree="$(git merge-tree --write-tree --no-messages HEAD "$head_sha")"; then
  fail "The release pull request (head ${head_sha}) does not merge cleanly into $(git rev-parse HEAD), so there is no source tree to build the release files from."
fi

scratch_dir="$(mktemp -d)"
trap 'rm -rf -- "$scratch_dir"' EXIT
export GIT_INDEX_FILE="${scratch_dir}/index"
git read-tree "$merged_tree" || fail "Could not read the merged tree ${merged_tree}."
require_base_tree_with_only_a_release_changed "$merged_tree" "$head_sha" "$scratch_dir"
source_id="$(source_id_of_index)" || fail "The tree that merging the release pull request (head ${head_sha}) gives has no source id, so no build tree was made."

mkdir -p "$build_dir"
git ls-files -z -- "$SOURCE_FILES_PATHSPEC" | git checkout-index -z --stdin --prefix="${build_dir}/" \
  || fail "Could not write the build tree to ${build_dir}."

while IFS= read -r -d '' index_entry; do
  mode_and_hash="${index_entry%%$'\t'*}"
  path="${index_entry#*$'\t'}"
  mode="${mode_and_hash%% *}"
  tracked_hash="${mode_and_hash#* }"
  tracked_hash="${tracked_hash%% *}"
  case "$mode" in
    100644 | 100755)
      [[ -f "${build_dir}/${path}" && ! -L "${build_dir}/${path}" ]] \
        || fail "${path} is not a regular file in the build tree."
      written_hash="$(git hash-object --no-filters -- "${build_dir}/${path}")"
      ;;
    120000)
      [[ -L "${build_dir}/${path}" ]] || fail "${path} is not a symlink in the build tree."
      written_hash="$(printf '%s' "$(readlink -- "${build_dir}/${path}")" | git hash-object --stdin)"
      ;;
    *) fail "${path} is tracked with the mode ${mode}, which a build tree cannot hold." ;;
  esac
  [[ "$written_hash" == "$tracked_hash" ]] \
    || fail "${path} in the build tree does not have the bytes of the tracked file: git changed them on the way out (a .gitattributes or a git setting), so the source id would not describe what is built."
done < <(git ls-files --stage -z -- "$SOURCE_FILES_PATHSPEC")

printf '%s\n' "$source_id"
