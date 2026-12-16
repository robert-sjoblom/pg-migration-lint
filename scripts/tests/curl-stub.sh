#!/usr/bin/env bash
#
# curl-stub.sh: fake `curl` for test-release-scripts.sh, with no network
# access. Logs its arguments and stands in for a download to `--output FILE`.
#
# Required environment (set by the test, not a real caller):
#   CURL_STUB_LOG   file to append "curl <args...>" invocation lines to.
#   CURL_STUB_FILE  the file a download gives: copied to FILE. Unset or
#                   empty: the download fails with curl's exit code for an
#                   HTTP error, 22, and writes nothing.

set -euo pipefail

echo "curl $*" >> "$CURL_STUB_LOG"

output=""
while [[ "$#" -gt 0 ]]; do
  if [[ "$1" == --output ]]; then
    output="$2"
    shift
  fi
  shift
done

if [[ -z "${CURL_STUB_FILE:-}" ]]; then
  echo "curl: (22) The requested URL returned error: 429" >&2
  exit 22
fi
cp -- "$CURL_STUB_FILE" "$output"
