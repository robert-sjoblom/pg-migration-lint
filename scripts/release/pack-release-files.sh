#!/usr/bin/env bash
#
# pack-release-files.sh BINARY CRATE_LICENCES JAR VERSION SOURCE_ID RUN_ID OUT_DIR
#
# Makes the files of a release from a built binary, the licence texts of the
# crates in it (write-crate-licences.sh) and a built bridge JAR. Run in a
# checkout of the commit the release is prepared at: the project's own
# licence files are the LICENSE-APACHE and LICENSE-MIT of the current
# directory. OUT_DIR, which must not exist or be empty, then holds exactly:
#
#   pg-migration-lint-VERSION-x86_64-unknown-linux-musl.tar.gz
#                          the archive, under the name
#                          archive_asset_of_version gives for VERSION. Its
#                          members, all at the top level: the binary as
#                          pg-migration-lint, the two licence files, and
#                          CRATE_LICENCES as THIRD-PARTY-LICENSES.txt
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
# packed again. The archive is still packed so that the same members give the
# same bytes (one time, owner and order for every member, no time in the gzip
# header), so that a build of the same sources can be compared with it.
#
# Fails, before release-checksums.txt is written, unless the packed archive
# holds exactly those members (archive_holds_the_release_members).

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

usage="usage: pack-release-files.sh BINARY CRATE_LICENCES JAR VERSION SOURCE_ID RUN_ID OUT_DIR"
binary="${1:?$usage}"
crate_licences="${2:?$usage}"
jar="${3:?$usage}"
version="${4:?$usage}"
source_id="${5:?$usage}"
run_id="${6:?$usage}"
out_dir="${7:?$usage}"

# One time for every member of every release, so that the bytes of the
# archive do not depend on when it was packed.
readonly MEMBER_TIME='2000-01-01 00:00:00Z'

[[ -f "$binary" && ! -L "$binary" ]] || fail "The built binary ${binary} is not a regular file."
[[ -f "$jar" && ! -L "$jar" ]] || fail "The built bridge JAR ${jar} is not a regular file."
[[ -s "$binary" && -s "$jar" ]] || fail "The built binary or the built bridge JAR is empty."
[[ -f "$crate_licences" && ! -L "$crate_licences" && -s "$crate_licences" ]] \
  || fail "The licences of the crates, ${crate_licences}, are not a regular file with something in it."
for licence in "${PROJECT_LICENCE_FILES[@]}"; do
  [[ -f "$licence" && ! -L "$licence" && -s "$licence" ]] \
    || fail "There is no ${licence} in ${PWD}, or it is not a regular file with something in it. Run pack-release-files.sh in a checkout of the repository."
done
mkdir -p "$out_dir"
[[ -z "$(ls -A "$out_dir")" ]] || fail "${out_dir} is not empty."
archive_asset="$(archive_asset_of_version "$version")" \
  || fail "'${version}' is not a plain X.Y.Z release version, so no archive is named for it."

staging_dir="$(mktemp -d)"
cp "$binary" "$staging_dir/$BINARY_NAME"
chmod 755 "$staging_dir/$BINARY_NAME"
cp "$crate_licences" "$staging_dir/$CRATE_LICENCES_NAME"
cp "${PROJECT_LICENCE_FILES[@]}" "$staging_dir/"
(cd "$staging_dir" && chmod 644 "$CRATE_LICENCES_NAME" "${PROJECT_LICENCE_FILES[@]}")
tar --format=ustar --mtime="$MEMBER_TIME" --owner=0 --group=0 --numeric-owner \
  -cf - -C "$staging_dir" "${ARCHIVE_MEMBERS[@]}" | gzip -n > "$out_dir/$archive_asset"
archive_holds_the_release_members "$out_dir/$archive_asset" "$PWD" \
  || fail "The packed archive is not one a release publishes: ${ARCHIVE_MEMBERS_ERROR}. No checksums were written for it."
cp "$jar" "$out_dir/$RELEASE_BRIDGE_JAR_ASSET"

archive_hash="$(sha256_of_file "$out_dir/$archive_asset")"
jar_hash="$(sha256_of_file "$out_dir/$RELEASE_BRIDGE_JAR_ASSET")"
checksums_file="$out_dir/$RELEASE_CHECKSUMS_FILE_NAME"
if ! print_release_checksums "$version" "$source_id" "$run_id" "$archive_hash" "$jar_hash" > "$checksums_file"; then
  fail "Could not write ${RELEASE_CHECKSUMS_FILE_NAME} for version '${version}', source id '${source_id}' and workflow run '${run_id}'."
fi

cat "$checksums_file"
write_output artifact_name "$(release_files_artifact_name "$checksums_file")"
