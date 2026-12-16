#!/usr/bin/env bash
#
# check-bridge-scanned-libraries.sh BOM RUNTIME_TREE
#
# Prints the libraries in BOM, the CycloneDX list the advisory scan reads, and
# fails unless they are the libraries of RUNTIME_TREE, which the bridge JAR
# bundles: none missing, none extra, each at the same version.
#
#   BOM           cyclonedx-maven-plugin:makeBom -DoutputFormat=json
#   RUNTIME_TREE  maven-dependency-plugin:tree -Dscope=runtime -DoutputType=json
#
# The scan itself cannot tell: it passes on a list that lacks a library, and
# the action that runs it turns "no packages found" into success.
#
# Needs `jq`.

set -euo pipefail

export LC_ALL=C

if [[ "$#" -ne 2 ]]; then
  echo "usage: check-bridge-scanned-libraries.sh BOM RUNTIME_TREE" >&2
  exit 1
fi
readonly bom="$1"
readonly runtime_tree="$2"

for file in "$bom" "$runtime_tree"; do
  if [[ ! -s "$file" ]]; then
    echo "::error::$file is missing or empty." >&2
    exit 1
  fi
done

if ! bundled_nodes="$(jq -c '.children[]? | .. | objects | select(has("artifactId"))
    | if ([.groupId, .artifactId, .version, .type, .classifier] | all(type == "string")) then . else error("a node lacks a coordinate") end' "$runtime_tree")"; then
  echo "::error::$runtime_tree is not a dependency tree in the JSON form of maven-dependency-plugin." >&2
  exit 1
fi

# The comparison is by group:artifact:version. Two artifacts that differ only
# in type or classifier would count as one library there.
not_a_plain_jar="$(jq -r 'select(.type != "jar" or .classifier != "")
    | "\(.groupId):\(.artifactId):\(.type):\(.classifier):\(.version)"' <<<"$bundled_nodes")"
if [[ -n "$not_a_plain_jar" ]]; then
  echo "::error::The bridge bundles an artifact with a classifier or a type other than jar, which this check cannot compare (group:artifact:type:classifier:version):" >&2
  echo "$not_a_plain_jar" >&2
  exit 1
fi

bundled="$(jq -r '"\(.groupId):\(.artifactId):\(.version)"' <<<"$bundled_nodes" | sort)"

if ! scanned="$(jq -r 'if (.bomFormat == "CycloneDX" and (.components | type == "array")) then .components[] else error("not a CycloneDX list") end
    | if ([.group, .name, .version] | all(type == "string")) then "\(.group):\(.name):\(.version)" else error("a component lacks a coordinate") end' "$bom")"; then
  echo "::error::$bom is not a CycloneDX list whose components each have a group, a name and a version." >&2
  exit 1
fi
scanned="$(sort <<<"$scanned")"

echo "Libraries the advisory scan reads from $bom:"
echo "${scanned:-(none)}"

if [[ -z "$bundled" ]]; then
  echo "::error::$runtime_tree lists no library, and the bridge JAR bundles several." >&2
  exit 1
fi

if ! difference="$(diff <(echo "$bundled") <(echo "$scanned"))"; then
  echo "::error::The advisory scan would not read the libraries the bridge JAR bundles. Lines with '<' are bundled and not scanned, lines with '>' are scanned and not bundled:" >&2
  echo "$difference" >&2
  exit 1
fi

echo "They are the $(wc -l <<<"$bundled") libraries Maven resolves for the runtime scope."
