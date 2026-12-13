#!/usr/bin/env bash
#
# check-no-checksums-file.sh DIRECTORY
#
# Last step before the release files are built: fails when anything named
# release-checksums.txt, a file, a directory or a symlink, is anywhere under
# DIRECTORY, the runner's workspace.
#
# release-checksums.txt is the one tracked file the source id does not cover,
# so nothing a build can reach may carry its name. The build jobs are made so
# that none is left when the build starts: export-build-tree.sh never writes
# the release branch's, and narrowing the checkout to the scripts removes
# the base branch's own. This check does not rely on that having gone as
# planned.
# git's own directories are searched like any other. A symlink of that name
# is found; a symlink to a directory is not followed (following could leave
# the workspace or never end), so what is behind one is searched only where
# it really is, when that is under DIRECTORY.

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

directory="${1:?usage: check-no-checksums-file.sh DIRECTORY}"

if ! found="$(find "$directory" -name "$RELEASE_CHECKSUMS_FILE_NAME" -print)"; then
  fail "Could not search ${directory} for ${RELEASE_CHECKSUMS_FILE_NAME}. Nothing was built."
fi
if [[ -n "$found" ]]; then
  fail "${RELEASE_CHECKSUMS_FILE_NAME} is on the build runner, where a build could read it: ${found//$'\n'/, }. Nothing was built."
fi
echo "No ${RELEASE_CHECKSUMS_FILE_NAME} under ${directory}."
