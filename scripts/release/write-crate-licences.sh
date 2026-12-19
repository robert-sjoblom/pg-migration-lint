#!/usr/bin/env bash
#
# write-crate-licences.sh CARGO_ABOUT OUT_FILE
#
# Run in a source tree, it writes OUT_FILE: the licence texts of the crates
# that are compiled into the release binary, each with the crates it covers.
# pack-release-files.sh puts the file into the archive as the first part of
# THIRD-PARTY-LICENSES.txt. CARGO_ABOUT is the cargo-about binary that
# scripts/ci/install-cargo-about.sh unpacked.
#
# The crates are the ones Cargo.lock names for the target and the features a
# release is built with (about.toml: x86_64-unknown-linux-musl, the default
# features, no build or test dependencies), so the file cannot drift from
# what is built. The template is about.hbs.
#
# Fails, leaving no OUT_FILE, when a crate's licence is not in the `accepted`
# list of about.toml, when cargo-about cannot tell a crate's licence, when
# Cargo.lock would have to change, or when cargo-about prints anything on
# stderr. A crate under a licence the list lacks therefore fails CI and the
# release build; it is never left out of the file. To accept a licence, add
# it to `allow` in deny.toml and to `accepted` in about.toml.
#
# cargo-about 0.9.3 exits 0 with a warning when a file no longer has the
# checksum that a `clarify` entry of about.toml gives for it, and prints
# generic texts with `<year> <owner>` for that crate. It also exits 0 with a
# warning for a `clarify` section that names no crate of Cargo.lock. Anything it prints
# fails here, because a run that is right prints nothing, also when cargo
# has to download the crates first.
#
# cargo-about asks cargo for the crates, and cargo downloads the ones that
# are not on the machine. For a `git` clarification of about.toml (pg_query)
# cargo-about downloads the licence file from the crate's repository; when
# it cannot, it warns, and the run fails here. Nothing is compiled.
#
# cargo-about has no time limit of its own for those downloads, so it is
# stopped after CARGO_ABOUT_TIME_LIMIT_SECONDS, 300 unless the environment
# sets it (the tests do), and the run fails here.
#
# Needs `cargo` and `timeout` on PATH.

set -euo pipefail

readonly CARGO_ABOUT_TIME_LIMIT_SECONDS="${CARGO_ABOUT_TIME_LIMIT_SECONDS:-300}"
# What `timeout` exits with when it stopped the program, and when it had to
# kill a program that did not stop. It exits with the second one too when
# something else killed the program, such as the kernel when memory ran out.
readonly TIMEOUT_EXIT_STOPPED=124
readonly TIMEOUT_EXIT_KILLED=137

usage="usage: write-crate-licences.sh CARGO_ABOUT OUT_FILE"
cargo_about="${1:?$usage}"
out_file="${2:?$usage}"

if [[ -e "$out_file" || -L "$out_file" ]]; then
  echo "::error::${out_file} exists already. Nothing was written: give write-crate-licences.sh a file that does not exist." >&2
  exit 1
fi
for config_file in about.toml about.hbs Cargo.lock; do
  if [[ ! -f "$config_file" ]]; then
    echo "::error::There is no ${config_file} in ${PWD}. Run write-crate-licences.sh in the source tree the binary is built from." >&2
    exit 1
  fi
done

scratch_dir="$(mktemp -d)"
trap 'rm -rf -- "$scratch_dir"' EXIT
unchecked_file="$scratch_dir/licences"
messages_file="$scratch_dir/cargo-about-messages"

cargo_about_exit=0
timeout --kill-after=10 "$CARGO_ABOUT_TIME_LIMIT_SECONDS" \
  "$cargo_about" generate --locked --fail --config about.toml --output-file "$unchecked_file" about.hbs 2> "$messages_file" \
  || cargo_about_exit=$?
cat "$messages_file" >&2
if [[ "$cargo_about_exit" -eq "$TIMEOUT_EXIT_STOPPED" || "$cargo_about_exit" -eq "$TIMEOUT_EXIT_KILLED" ]]; then
  echo "::error::cargo-about was stopped after the ${CARGO_ABOUT_TIME_LIMIT_SECONDS} second limit or was killed, so the licences of the crates were not written to ${out_file}. If it ran the full ${CARGO_ABOUT_TIME_LIMIT_SECONDS} seconds, a stalled download of the pg_query licence file is the likely cause. Run it again." >&2
  exit 1
fi
if [[ "$cargo_about_exit" -ne 0 ]]; then
  echo "::error::cargo-about did not write the licences of the crates in the binary. If it names a licence that is not accepted, a crate in Cargo.lock has a licence that deny.toml and about.toml do not list: see 'The licences in the archive' in RELEASING.md." >&2
  exit 1
fi
if [[ -s "$messages_file" ]]; then
  echo "::error::cargo-about printed messages on a run that should print none, so the licences of the crates were not written to ${out_file}. If it could not validate the files of a clarification, a crate's licence file changed: read the new file and update its checksum in about.toml. If it could not retrieve such a file from a remote git host, the download failed: run it again. For any other message see 'The licences in the archive' in RELEASING.md." >&2
  exit 1
fi
if [[ ! -s "$unchecked_file" ]]; then
  echo "::error::cargo-about wrote no licence text, so ${out_file} was not written." >&2
  exit 1
fi
mkdir -p "$(dirname "$out_file")"
mv "$unchecked_file" "$out_file"
echo "Wrote the licences of the crates in the binary to ${out_file} ($(wc -c < "$out_file") bytes)."
