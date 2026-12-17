#!/usr/bin/env bash
#
# pack-release-files.sh BINARY JAR VERSION SOURCE_ID RUN_ID OUT_DIR
#
# Makes the files of a release from a built binary and a built bridge JAR.
# OUT_DIR, which must not exist or be empty, then holds exactly:
#
#   pg-migration-lint-VERSION-x86_64-unknown-linux-musl.tar.gz
#                          the archive with the binary, under the name
#                          archive_asset_of_version gives for VERSION
#   liquibase-bridge.jar   the JAR, unchanged
#   release-checksums.txt  VERSION, SOURCE_ID, RUN_ID (the workflow run this
#                          is a step of, which keeps OUT_DIR as an artifact)
#                          and the SHA-256 of the two files
#
# and $GITHUB_OUTPUT gets `artifact_name`, the name the workflow uploads
# OUT_DIR under, which the release job later derives from the committed
# release-checksums.txt alone (release_files_artifact_name).
#
# These are the bytes that get published: after the merge nothing is built or
# packed again.

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

usage="usage: pack-release-files.sh BINARY JAR VERSION SOURCE_ID RUN_ID OUT_DIR"
binary="${1:?$usage}"
jar="${2:?$usage}"
version="${3:?$usage}"
source_id="${4:?$usage}"
run_id="${5:?$usage}"
out_dir="${6:?$usage}"

[[ -f "$binary" && ! -L "$binary" ]] || fail "The built binary ${binary} is not a regular file."
[[ -f "$jar" && ! -L "$jar" ]] || fail "The built bridge JAR ${jar} is not a regular file."
[[ -s "$binary" && -s "$jar" ]] || fail "The built binary or the built bridge JAR is empty."
mkdir -p "$out_dir"
[[ -z "$(ls -A "$out_dir")" ]] || fail "${out_dir} is not empty."
archive_asset="$(archive_asset_of_version "$version")" \
  || fail "'${version}' is not a plain X.Y.Z release version, so no archive is named for it."

staging_dir="$(mktemp -d)"
cp "$binary" "$staging_dir/$BINARY_NAME"
chmod +x "$staging_dir/$BINARY_NAME"
tar -czf "$out_dir/$archive_asset" -C "$staging_dir" "$BINARY_NAME"
cp "$jar" "$out_dir/$RELEASE_BRIDGE_JAR_ASSET"

archive_hash="$(sha256_of_file "$out_dir/$archive_asset")"
jar_hash="$(sha256_of_file "$out_dir/$RELEASE_BRIDGE_JAR_ASSET")"
checksums_file="$out_dir/$RELEASE_CHECKSUMS_FILE_NAME"
if ! print_release_checksums "$version" "$source_id" "$run_id" "$archive_hash" "$jar_hash" > "$checksums_file"; then
  fail "Could not write ${RELEASE_CHECKSUMS_FILE_NAME} for version '${version}', source id '${source_id}' and workflow run '${run_id}'."
fi

cat "$checksums_file"
write_output artifact_name "$(release_files_artifact_name "$checksums_file")"
