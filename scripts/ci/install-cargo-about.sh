#!/usr/bin/env bash
#
# install-cargo-about.sh DIRECTORY
#
# Downloads the cargo-about release named below from its GitHub release,
# checks the archive against the SHA-256 below and only then unpacks the
# cargo-about binary into DIRECTORY, which it creates. Fails, with no binary
# in DIRECTORY, when the download fails or the hash differs. The archive
# stays in DIRECTORY.
#
# cargo-about writes THIRD-PARTY-LICENSES.txt, the member of the release
# archive with the licence texts of the crates in the binary
# (scripts/release/write-crate-licences.sh). What it writes is published, so
# it is pinned like cargo-deny (install-cargo-deny.sh), which this script
# follows line for line.
#
# Refuses a DIRECTORY that already has a cargo-about, before any download: a
# failed run would leave that file where the job then looks for the binary,
# and it is not the one whose archive was checked.
#
# Downloads the x86_64 Linux archive whatever the machine, which is what the
# runners of the jobs that use it are.
#
# To move to another cargo-about version, change both constants. The hash is
# the SHA-256 of cargo-about-VERSION-x86_64-unknown-linux-musl.tar.gz, which
# the release page of https://github.com/EmbarkStudios/cargo-about shows
# next to the file. Dependabot does not read this file, so nothing proposes
# a new version: look when cargo-about fails to read Cargo.lock or
# about.toml needs an option the pinned version lacks. A new version can
# word or order the file differently, which changes nothing for a release
# already made: its archive is built once.
#
# Needs `curl`, `sha256sum` and `tar`.

set -euo pipefail

export LC_ALL=C

readonly CARGO_ABOUT_VERSION="0.9.3"
readonly CARGO_ABOUT_ARCHIVE_SHA256="3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4"

readonly RELEASE_NAME="cargo-about-${CARGO_ABOUT_VERSION}-x86_64-unknown-linux-musl"
readonly ARCHIVE="${RELEASE_NAME}.tar.gz"
readonly ARCHIVE_URL="https://github.com/EmbarkStudios/cargo-about/releases/download/${CARGO_ABOUT_VERSION}/${ARCHIVE}"

if [[ "$#" -ne 1 ]]; then
  echo "usage: install-cargo-about.sh DIRECTORY" >&2
  exit 1
fi
readonly directory="$1"

if [[ -e "$directory/cargo-about" || -L "$directory/cargo-about" ]]; then
  echo "::error::$directory already has a cargo-about, which was not checked against the pinned SHA-256. Nothing was downloaded and cargo-about did not run. Give install-cargo-about.sh a directory without one." >&2
  exit 1
fi

mkdir -p "$directory"

# The archive is 7 MB. Without the limits a stalled download holds the job,
# and in a release the status with it, until the runner's own limit of hours.
if ! curl --proto '=https' --tlsv1.2 --fail --silent --show-error --location \
    --connect-timeout 20 --max-time 120 --retry 3 --output "$directory/$ARCHIVE" "$ARCHIVE_URL"; then
  echo "::error::Could not download $ARCHIVE_URL. cargo-about did not run." >&2
  exit 1
fi

if ! (cd "$directory" && printf '%s  %s\n' "$CARGO_ABOUT_ARCHIVE_SHA256" "$ARCHIVE" | sha256sum --check --strict -); then
  echo "::error::$ARCHIVE does not have the SHA-256 that scripts/ci/install-cargo-about.sh pins for cargo-about $CARGO_ABOUT_VERSION. Nothing was unpacked and cargo-about did not run." >&2
  exit 1
fi

tar -xzf "$directory/$ARCHIVE" -C "$directory" --strip-components=1 "$RELEASE_NAME/cargo-about"
echo "cargo-about $CARGO_ABOUT_VERSION is in $directory, SHA-256 of the archive checked."
