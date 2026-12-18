#!/usr/bin/env bash
#
# collect-toolchain-licences.sh TARGET OUT_DIR
#
# Run in the build job, in the build tree, right after the release binary
# was built for TARGET. It copies to OUT_DIR, which must not exist or be
# empty, the licence texts of the Rust standard library from the toolchain
# that `rustc` in this directory is, the one `cargo build` just ran, and
# records which toolchain that is and which musl libc it links:
#
#   rustc-version.txt       the output of `rustc --version --verbose`
#   COPYRIGHT-library.html  share/doc/rust/COPYRIGHT-library.html of the
#                           toolchain: the copyright notices of the standard
#                           library and of the crates it is built from
#   licenses/ID.txt         share/doc/rust/licenses/ID.txt, for every SPDX
#                           id that page names for the standard library's
#                           own files
#   musl-version.txt        the version of the musl libc in
#                           lib/rustlib/TARGET/lib/self-contained/libc.a,
#                           which rustc links into a static binary for a
#                           musl target
#
# pack-release-files.sh, in another job, puts the texts into the archive
# next to the binary and compares the musl version with the one the
# checked-in COPYRIGHT of musl is for. The texts are taken here, not there,
# because only this job has the toolchain that compiled the binary.
#
# rustup's `rustc` component, which every profile installs, ships the page
# and the licenses/ directory. No component ships a licence file of musl.
#
# Fails, naming the file, when a text is missing or empty, and when the musl
# version cannot be read. Nothing is skipped and nothing is fetched from the
# network.
#
# Needs `rustc`, `ar` and `strings` on PATH.

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

usage="usage: collect-toolchain-licences.sh TARGET OUT_DIR"
target="${1:?$usage}"
out_dir="${2:?$usage}"

rustc_version="$(rustc --version --verbose)" \
  || fail "'rustc --version --verbose' failed, so the toolchain that built the binary is not known and its licence texts were not collected."
sysroot="$(rustc --print sysroot)" \
  || fail "'rustc --print sysroot' failed, so the toolchain that built the binary was not found and its licence texts were not collected."
toolchain="${rustc_version%%$'\n'*} in ${sysroot}"
doc_dir="$sysroot/$TOOLCHAIN_DOC_DIR"

text_of_toolchain_is_usable() {
  [[ -f "$1" && ! -L "$1" && -s "$1" ]]
}

page="$doc_dir/$STD_NOTICES_PAGE"
text_of_toolchain_is_usable "$page" \
  || fail "The toolchain ${toolchain} has no ${page}, or it is empty or not a regular file. It holds the copyright notices of the standard library, and rustup's rustc component ships it. Nothing was collected. See 'The Rust standard library' in RELEASING.md."
std_licence_ids_are_read "$page" \
  || fail "Which licence texts the standard library of ${toolchain} needs is not known: ${STD_LICENCE_IDS_ERROR}. Nothing was collected. See 'The Rust standard library' in RELEASING.md."
for id in "${STD_LICENCE_IDS[@]}"; do
  text_of_toolchain_is_usable "$doc_dir/$STD_LICENCES_DIR/$id.txt" \
    || fail "The toolchain ${toolchain} has no ${doc_dir}/${STD_LICENCES_DIR}/${id}.txt, or it is empty or not a regular file. ${page} names ${id} as a licence of the standard library's own files. Nothing was collected. See 'The Rust standard library' in RELEASING.md."
done
musl_version_is_read "$sysroot/lib/rustlib/$target/lib/self-contained/libc.a" \
  || fail "The version of the musl libc that ${toolchain} links into a binary for ${target} cannot be determined: ${MUSL_VERSION_ERROR}. Nothing was collected. See 'musl libc' in RELEASING.md."

mkdir -p "$out_dir"
[[ -z "$(ls -A "$out_dir")" ]] || fail "${out_dir} is not empty."
mkdir "$out_dir/$STD_LICENCES_DIR"
printf '%s\n' "$rustc_version" > "$out_dir/$RUSTC_VERSION_FILE"
printf '%s\n' "$MUSL_VERSION" > "$out_dir/$MUSL_VERSION_FILE"
cp -- "$page" "$out_dir/$STD_NOTICES_PAGE"
for id in "${STD_LICENCE_IDS[@]}"; do
  cp -- "$doc_dir/$STD_LICENCES_DIR/$id.txt" "$out_dir/$STD_LICENCES_DIR/$id.txt"
done
chmod 644 "$out_dir/$RUSTC_VERSION_FILE" "$out_dir/$MUSL_VERSION_FILE" "$out_dir/$STD_NOTICES_PAGE" "$out_dir/$STD_LICENCES_DIR"/*.txt
toolchain_licences_are_complete "$out_dir" \
  || fail "What was collected from the toolchain ${toolchain} is not complete: ${TOOLCHAIN_LICENCES_ERROR}."

echo "Collected from ${toolchain}: ${STD_NOTICES_PAGE}, the licence texts ${STD_LICENCE_IDS[*]}, and the version of its musl libc for ${target}, ${MUSL_VERSION}."
