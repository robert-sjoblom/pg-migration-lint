#!/usr/bin/env bash
#
# verify-release-files.sh FILES_DIR
#
# Last step before a release is published. Run in a checkout of the
# release's tag, it checks the archive and the bridge JAR in FILES_DIR, as
# downloaded from the artifact locate-release-files.sh found, against the
# SHA-256 values in the tagged commit's release-checksums.txt, and writes
# next to each its `.sha256` asset, the line `sha256sum` prints for it.
# FILES_DIR then holds the four files to upload, and $GITHUB_OUTPUT gets
# `archive_asset`, the name of the archive, which carries the version.
#
# It then checks that the archive holds what a release publishes
# (archive_holds_the_release_members): the binary, the project's two licence
# files, each byte for byte the file of the tagged commit,
# THIRD-PARTY-LICENSES.txt, the licences of the crates in the binary and of
# what else is linked into it, and THIRD-PARTY-LICENSES-RUST-STD.html, the
# copyright notices of the Rust standard library.
#
# Fails, and the workflow then publishes nothing and leaves the major version
# tag where it is, when a file is missing or does not have the committed
# hash, or when the archive holds anything else.
#
# Required environment:
#   TAG_NAME  the tag of the release, vX.Y.Z

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

files_dir="${1:?usage: verify-release-files.sh FILES_DIR}"
: "${TAG_NAME:?}"

NOTHING_PUBLISHED="Nothing was published and the major version tag was not moved. Try once more, as the download may have been damaged: $(publish_again "$TAG_NAME"). If it fails the same way, ${TAG_NAME} cannot get files any more: follow 'When the release job fails' in RELEASING.md to withdraw it and make the next patch release."
readonly NOTHING_PUBLISHED

read_release_checksums "$RELEASE_CHECKSUMS_FILE_NAME" \
  || fail "The ${RELEASE_CHECKSUMS_FILE_NAME} in the commit of ${TAG_NAME} cannot be read as the checksums of a release: ${RELEASE_CHECKSUMS_ERROR}. ${NOTHING_PUBLISHED}"
[[ "v${RELEASE_CHECKSUMS_VERSION}" == "$TAG_NAME" ]] \
  || fail "The ${RELEASE_CHECKSUMS_FILE_NAME} in the commit of ${TAG_NAME} is for v${RELEASE_CHECKSUMS_VERSION}. ${NOTHING_PUBLISHED}"

verify_release_file() {
  local asset="$1" committed_hash="$2" actual_hash

  [[ -f "$files_dir/$asset" && ! -L "$files_dir/$asset" ]] \
    || fail "The artifact with the ${TAG_NAME} files holds no ${asset}. ${NOTHING_PUBLISHED}"
  actual_hash="$(sha256_of_file "$files_dir/$asset")" \
    || fail "Could not compute the SHA-256 of ${asset}. ${NOTHING_PUBLISHED}"
  [[ "$actual_hash" == "$committed_hash" ]] \
    || fail "${asset} from the artifact has the SHA-256 ${actual_hash}, but ${RELEASE_CHECKSUMS_FILE_NAME} in the commit of ${TAG_NAME} records ${committed_hash}. ${NOTHING_PUBLISHED}"
  printf '%s  %s\n' "$actual_hash" "$asset" > "$files_dir/$asset.sha256"
  echo "${asset}: OK (SHA-256 ${actual_hash}, as committed)"
}

archive_asset="$(archive_asset_of_version "$RELEASE_CHECKSUMS_VERSION")" \
  || fail "No archive is named for version '${RELEASE_CHECKSUMS_VERSION}' of ${RELEASE_CHECKSUMS_FILE_NAME} in the commit of ${TAG_NAME}: it is not a plain X.Y.Z release version. ${NOTHING_PUBLISHED}"
verify_release_file "$archive_asset" "$RELEASE_CHECKSUMS_ARCHIVE_HASH"
verify_release_file "$RELEASE_BRIDGE_JAR_ASSET" "$RELEASE_CHECKSUMS_JAR_HASH"
archive_holds_the_release_members "$files_dir/$archive_asset" "$PWD" \
  || fail "${archive_asset} has the committed SHA-256, but it is not an archive a release publishes: ${ARCHIVE_MEMBERS_ERROR}. Nothing was published and the major version tag was not moved. Trying again gives the same file, so ${TAG_NAME} cannot get files any more: follow 'When the release job fails' in RELEASING.md to withdraw it and make the next patch release."
echo "${archive_asset}: holds ${ARCHIVE_MEMBERS[*]}, the licence files as in the commit of ${TAG_NAME}"
write_output archive_asset "$archive_asset"
