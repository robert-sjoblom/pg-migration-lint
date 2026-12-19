#!/usr/bin/env bash
#
# cargo-about-stub.sh: fake `cargo-about` for test-release-scripts.sh, which
# reads no crate and uses no network. Logs its arguments and stands in for
# `generate --output-file FILE`.
#
# Required environment (set by the test, not a real caller):
#   CARGO_ABOUT_STUB_LOG   file to append "cargo-about <args...>" invocation
#                          lines to.
#   CARGO_ABOUT_STUB_MODE  what it does. Every mode but `refuses` exits 0.
#     writes                           FILE gets one line of text.
#     stalls                           The same, after 5 seconds.
#     writes-nothing                   FILE is made, empty.
#     refuses                          No FILE, and the exit code cargo-about
#                                      has for a licence that is not
#                                      accepted, 1.
#     warns-of-a-changed-licence-file  FILE gets one line of text, stderr the
#                                      warning cargo-about 0.9.3 has for a
#                                      `clarify` checksum that does not
#                                      match, colour codes included.
#     warns-of-a-crate-not-in-the-graph
#                                      FILE gets one line of text, stderr the
#                                      warning cargo-about 0.9.3 has for a
#                                      `clarify` section that names no crate
#                                      of Cargo.lock. That one has no level
#                                      in brackets.
#     warns-and-prints-many-lines      The checksum warning, then enough
#                                      lines to fill a pipe several times.
#     writes-and-prints-a-line-that-is-no-warning
#                                      FILE gets one line of text, stderr a
#                                      line that calls itself nothing.

set -euo pipefail

echo "cargo-about $*" >> "$CARGO_ABOUT_STUB_LOG"

output_file=""
while [[ "$#" -gt 0 ]]; do
  if [[ "$1" == --output-file ]]; then
    output_file="$2"
    shift
  fi
  shift
done

case "$CARGO_ABOUT_STUB_MODE" in
  writes) echo "the licences of the crates" > "$output_file" ;;
  stalls)
    sleep 5
    echo "the licences of the crates" > "$output_file"
    ;;
  writes-and-prints-a-line-that-is-no-warning)
    echo "  Downloaded aws-lc-sys v0.47.0" >&2
    echo "the licences of the crates" > "$output_file"
    ;;
  writes-nothing) : > "$output_file" ;;
  warns-of-a-changed-licence-file | warns-and-prints-many-lines)
    printf '%s [\033[33mWARN\033[0m] %s\033[0m\n' "2026-01-02T03:04:05.000000000Z" \
      "failed to validate all files specified in clarification for crate aws-lc-sys 0.47.0: checksum mismatch, expected 'an-older-checksum'" >&2
    if [[ "$CARGO_ABOUT_STUB_MODE" == warns-and-prints-many-lines ]]; then
      for ((line = 1; line <= 5000; line++)); do
        echo "line $line of what cargo-about goes on to print after its warning" >&2
      done
    fi
    echo "the licences of the crates, with a generic text" > "$output_file"
    ;;
  warns-of-a-crate-not-in-the-graph)
    echo "warning: config found for a crate not present in the graph" >&2
    echo "the licences of the crates, with a generic text" > "$output_file"
    ;;
  refuses)
    echo "error: failed to satisfy license requirements" >&2
    exit 1
    ;;
  *)
    echo "cargo-about-stub: unknown CARGO_ABOUT_STUB_MODE '$CARGO_ABOUT_STUB_MODE'" >&2
    exit 99
    ;;
esac
