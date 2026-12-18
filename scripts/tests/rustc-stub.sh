#!/usr/bin/env bash
#
# rustc-stub.sh: stand-in `rustc` for test-release-scripts.sh. Answers the
# two questions collect-toolchain-licences.sh asks, with what the test set,
# and compiles nothing.
#
# Required environment (set by the test, not a real caller):
#   RUSTC_STUB_VERSION  what `--version --verbose` prints.
#   RUSTC_STUB_SYSROOT  what `--print sysroot` prints: the directory the
#                       test built to stand in for a toolchain.
#
# Optional environment:
#   RUSTC_STUB_FAULT    `no-version` or `no-sysroot`: that question fails.

set -euo pipefail

case "$*" in
  "--version --verbose")
    [[ "${RUSTC_STUB_FAULT-}" != no-version ]] || exit 1
    printf '%s\n' "$RUSTC_STUB_VERSION"
    ;;
  "--print sysroot")
    [[ "${RUSTC_STUB_FAULT-}" != no-sysroot ]] || exit 1
    printf '%s\n' "$RUSTC_STUB_SYSROOT"
    ;;
  *)
    echo "rustc-stub: unexpected arguments '$*'" >&2
    exit 99
    ;;
esac
