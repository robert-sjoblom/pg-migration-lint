#!/usr/bin/env bash
#
# bridge-build-image.sh DOCKERFILE
#
# Prints the container image the bridge JAR of a release is built in: the
# image of the stage named `build` in DOCKERFILE, the build tree's
# bridge/Dockerfile.
#
# The workflow that prepares a release names no image of its own. Dependabot
# reads Dockerfiles and no `docker run` line of a workflow, and the
# Dockerfile is in the build tree, so the source id covers the image as it
# covers the sources. RELEASING.md says how the image is moved.
#
# The image is printed only when it is the one Docker builds that stage
# from, which this script can tell only for a Dockerfile it can read line by
# line. It fails when:
#   - a line holds a byte that is not printable ASCII or a tab (a byte order
#     mark, for one, hides the first line from this script and not from
#     Docker);
#   - a line ends in a backslash or holds `<<`: a continued instruction or
#     the body of a here-document can hold a line that looks like the start
#     of a stage and is none, or hide one that is;
#   - a line is a `# syntax=` or `# escape=` directive, which changes how the
#     other lines are read;
#   - a line that starts with FROM, in any letter case and after any
#     whitespace, is not written `FROM IMAGE` or `FROM IMAGE AS NAME`, in
#     capitals and from the first column, with nothing else on the line;
#   - the stages named `build`, in any letter case as Docker reads names,
#     are not exactly one;
#   - that stage's image is not NAME:TAG@sha256:DIGEST. A tag alone names
#     whatever the registry holds on the day of the build; the digest names
#     one image. NAME has no registry host and no path: only an official
#     image of Docker Hub is accepted, so that building a release from
#     another registry takes a change to this script.
#
# A carriage return at the end of a line is ignored, as Docker ignores it.

set -euo pipefail

# shellcheck source=scripts/release/common.sh
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

# Byte classes, not those of the runner's locale.
export LC_ALL=C

readonly UNREADABLE_BYTE_REGEX=$'[^[:print:]\t]'
readonly CONTINUATION_REGEX='\\[[:space:]]*$'
readonly DIRECTIVE_REGEX='^[[:space:]]*#[[:space:]]*([Ss][Yy][Nn][Tt][Aa][Xx]|[Ee][Ss][Cc][Aa][Pp][Ee])[[:space:]]*='
readonly STAGE_START_REGEX='^[[:space:]]*[Ff][Rr][Oo][Mm]([[:space:]]|$)'
readonly STAGE_REGEX='^FROM +([^[:space:]]+)( +AS +([A-Za-z0-9][A-Za-z0-9_.-]*))?$'
readonly PINNED_IMAGE_REGEX='^[a-z0-9]+([._-][a-z0-9]+)*:[A-Za-z0-9_][A-Za-z0-9._-]*@sha256:[0-9a-f]{64}$'
readonly BUILD_STAGE_NAME='build'

dockerfile="${1:?usage: bridge-build-image.sh DOCKERFILE}"

[[ -f "$dockerfile" ]] || fail "There is no file ${dockerfile} to read the image of the bridge build from. Nothing was built."

images=()
line_number=0
while IFS= read -r line || [[ -n "$line" ]]; do
  line_number=$((line_number + 1))
  line="${line%$'\r'}"
  if [[ "$line" =~ $UNREADABLE_BYTE_REGEX ]]; then
    fail "Line ${line_number} of ${dockerfile} holds a byte that is not printable ASCII or a tab. The image of the bridge build is read only from a Dockerfile without such bytes. Nothing was built."
  fi
  if [[ "$line" =~ $CONTINUATION_REGEX ]]; then
    fail "Line ${line_number} of ${dockerfile} ends in a backslash. The image of the bridge build is read only from a Dockerfile without continued lines. Nothing was built."
  fi
  if [[ "$line" == *'<<'* ]]; then
    fail "Line ${line_number} of ${dockerfile} holds '<<'. The image of the bridge build is read only from a Dockerfile without here-documents. Nothing was built."
  fi
  if [[ "$line" =~ $DIRECTIVE_REGEX ]]; then
    fail "Line ${line_number} of ${dockerfile} is a syntax or escape directive. The image of the bridge build is read only from a Dockerfile without one. Nothing was built."
  fi
  [[ "$line" =~ $STAGE_START_REGEX ]] || continue
  if [[ ! "$line" =~ $STAGE_REGEX ]]; then
    fail "Line ${line_number} of ${dockerfile} starts a stage and is not written 'FROM <image>' or 'FROM <image> AS <name>': ${line}. Nothing was built."
  fi
  stage_image="${BASH_REMATCH[1]}"
  stage_name="${BASH_REMATCH[3]}"
  if [[ "${stage_name,,}" == "$BUILD_STAGE_NAME" ]]; then
    images+=("$stage_image")
  fi
done < "$dockerfile"

if [[ "${#images[@]}" -ne 1 ]]; then
  fail "${dockerfile} has ${#images[@]} stages named '${BUILD_STAGE_NAME}', and the image of the bridge build is read from exactly one. Nothing was built."
fi
if [[ ! "${images[0]}" =~ $PINNED_IMAGE_REGEX ]]; then
  fail "The build stage of ${dockerfile} names the image ${images[0]}, which is not of the form NAME:TAG@sha256:DIGEST, with a lower-case NAME without registry or path and 64 lower-case hex digits. The bridge JAR of a release is built only in an official image pinned by digest. Nothing was built."
fi
printf '%s\n' "${images[0]}"
