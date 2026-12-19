#!/usr/bin/env bash
#
# failing-read-stub.sh: stand-in `cat` or `tail` for test-release-scripts.sh,
# linked into place under the name of the program it stands in for. Runs the
# real program with the arguments it got, but when one of them is the file
# FAILING_READ_STUB_FILE names it prints the first 10 bytes of that file and
# exits 1, as a read that fails part-way does.
#
# Required environment (set by the test, not a real caller):
#   FAILING_READ_STUB_REAL  the path of the real program.
#   FAILING_READ_STUB_FILE  the file that is not read to its end, as the
#                           caller names it.

set -euo pipefail

for argument in "$@"; do
  if [[ "$argument" == "$FAILING_READ_STUB_FILE" ]]; then
    head -c 10 -- "$argument"
    echo "$(basename "$0"): $argument: Input/output error" >&2
    exit 1
  fi
done
exec "$FAILING_READ_STUB_REAL" "$@"
