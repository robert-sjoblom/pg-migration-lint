#!/usr/bin/env bash
#
# tar-stub.sh: stand-in `tar` for test-release-scripts.sh. Runs the real tar
# with the arguments it got, but for the one thing TAR_STUB_FAULT names, so
# that a test can have pack-release-files.sh pack an archive it never packs
# with a working tar.
#
# Required environment (set by the test, not a real caller):
#   TAR_STUB_REAL   the path of the real tar.
#   TAR_STUB_FAULT  `packs-no-crate-licences` (an archive made with `-cf` gets
#                   no THIRD-PARTY-LICENSES.txt) or `lists-no-details` (a
#                   listing with `-tvzf` prints nothing and exits 0).

set -euo pipefail

packs=0
lists_details=0
arguments_without_crate_licences=()
for argument in "$@"; do
  [[ "$argument" == -cf ]] && packs=1
  [[ "$argument" == -tvzf ]] && lists_details=1
  [[ "$argument" == THIRD-PARTY-LICENSES.txt ]] || arguments_without_crate_licences+=("$argument")
done

case "$TAR_STUB_FAULT" in
  packs-no-crate-licences)
    [[ "$packs" -eq 0 ]] || exec "$TAR_STUB_REAL" "${arguments_without_crate_licences[@]}"
    ;;
  lists-no-details)
    [[ "$lists_details" -eq 0 ]] || exit 0
    ;;
  *)
    echo "tar-stub: unknown TAR_STUB_FAULT '$TAR_STUB_FAULT'" >&2
    exit 99
    ;;
esac
exec "$TAR_STUB_REAL" "$@"
