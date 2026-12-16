#!/usr/bin/env bash
#
# install-cargo-deny.sh DIRECTORY
#
# Downloads the cargo-deny release named below from its GitHub release,
# checks the archive against the SHA-256 below and only then unpacks the
# cargo-deny binary into DIRECTORY, which it creates. Fails, with no binary
# in DIRECTORY, when the download fails or the hash differs. The archive
# stays in DIRECTORY.
#
# Refuses a DIRECTORY that already has a cargo-deny, before any download: a
# failed run would leave that file where the job then looks for the binary,
# and it is not the one whose archive was checked.
#
# Downloads the x86_64 Linux archive whatever the machine, which is what the
# runners of the jobs that use .github/actions/cargo-deny are.
#
# To move to another cargo-deny version, change both constants. The hash is
# the SHA-256 of cargo-deny-VERSION-x86_64-unknown-linux-musl.tar.gz, which
# the release page of https://github.com/EmbarkStudios/cargo-deny shows
# next to the file. Dependabot does not read this file, so nothing proposes
# a new version: look when cargo deny fails to read the advisory database
# or deny.toml needs an option the pinned version lacks.
#
# Needs `curl`, `sha256sum` and `tar`.

set -euo pipefail

export LC_ALL=C

readonly CARGO_DENY_VERSION="0.22.2"
readonly CARGO_DENY_ARCHIVE_SHA256="9f831cfb5d03a5093c0810091a7bd3b5e4724a1288cbe5718d8ce8cef2590adf"

readonly RELEASE_NAME="cargo-deny-${CARGO_DENY_VERSION}-x86_64-unknown-linux-musl"
readonly ARCHIVE="${RELEASE_NAME}.tar.gz"
readonly ARCHIVE_URL="https://github.com/EmbarkStudios/cargo-deny/releases/download/${CARGO_DENY_VERSION}/${ARCHIVE}"

if [[ "$#" -ne 1 ]]; then
  echo "usage: install-cargo-deny.sh DIRECTORY" >&2
  exit 1
fi
readonly directory="$1"

if [[ -e "$directory/cargo-deny" || -L "$directory/cargo-deny" ]]; then
  echo "::error::$directory already has a cargo-deny, which was not checked against the pinned SHA-256. Nothing was downloaded and cargo deny did not run. Give install-cargo-deny.sh a directory without one." >&2
  exit 1
fi

mkdir -p "$directory"

# The archive is 5 MB. Without the limits a stalled download holds the job,
# and the release status with it, until the runner's own limit of hours.
if ! curl --proto '=https' --tlsv1.2 --fail --silent --show-error --location \
    --connect-timeout 20 --max-time 120 --retry 3 --output "$directory/$ARCHIVE" "$ARCHIVE_URL"; then
  echo "::error::Could not download $ARCHIVE_URL. cargo deny did not run." >&2
  exit 1
fi

if ! (cd "$directory" && printf '%s  %s\n' "$CARGO_DENY_ARCHIVE_SHA256" "$ARCHIVE" | sha256sum --check --strict -); then
  echo "::error::$ARCHIVE does not have the SHA-256 that scripts/ci/install-cargo-deny.sh pins for cargo-deny $CARGO_DENY_VERSION. Nothing was unpacked and cargo deny did not run." >&2
  exit 1
fi

tar -xzf "$directory/$ARCHIVE" -C "$directory" --strip-components=1 "$RELEASE_NAME/cargo-deny"
echo "cargo-deny $CARGO_DENY_VERSION is in $directory, SHA-256 of the archive checked."
