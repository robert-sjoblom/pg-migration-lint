#!/usr/bin/env bash
#
# source-id.sh: prints the source id of the git work tree it is run in: the
# SHA-256 of the index, which lists every tracked file with its mode and the
# hash of its contents, without release-checksums.txt.
#
# The workflow that prepares a release builds the release's files from the
# source tree that merging the release pull request will give, and writes
# that tree's source id into release-checksums.txt. After the merge the
# release workflow computes the id of the tagged commit. The two are equal
# exactly when the tagged commit holds the sources the files were built
# from.
#
# release-checksums.txt is left out because it is committed after the build.
# The id can only speak for what a build reads if no build can read that
# file: the build jobs never write it to disk (export-build-tree.sh) and
# refuse to build when a file of that name is on the runner
# (check-no-checksums-file.sh). The id is refused for a tree in which
# release-checksums.txt is anything but one regular file: a directory of that
# name would hide every file in it from the id.
#
# Fails when the index has unmerged entries or the tracked files differ from
# it, as the id would then not describe the files a build reads.

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

top_level="$(git rev-parse --show-toplevel)" || fail "source-id.sh must run inside a git work tree."
cd "$top_level"

if [[ -n "$(git ls-files --unmerged)" ]]; then
  fail "The index of ${top_level} has unmerged entries, so it has no source id."
fi
if ! git diff --quiet; then
  fail "Tracked files in ${top_level} differ from the index, so the source id would not describe them."
fi

source_id_of_index || fail "Could not compute the source id of ${top_level}."
