#!/usr/bin/env bash
#
# download-binary.sh — download the pg-migration-lint release binary that
# the action's `version` input names or, without it, the one that matches
# this composite action's own pinned ref, verify it, extract the binary and
# nothing else, and add its directory to PATH so later composite-action steps
# can call `pg-migration-lint` directly. With INSTALL_BRIDGE=true it also
# installs the Liquibase bridge JAR of the same release, verified the same
# way, and hands its path to the linter through $GITHUB_ENV.
#
# Which release a ref installs:
#   `vN`, such as `v2`    the newest published release of that major. It is
#                         the one ref that follows new releases.
#   `vX.Y.Z`              exactly that release.
#   a commit SHA          exactly the release that `[package]` `version` in
#   or a branch           the Cargo.toml of that commit names, and no newer
#                         one, so a SHA pin runs the same binary until the
#                         SHA itself is changed.
# BINARY_VERSION, the `version` input, replaces all of them.
#
# Required environment:
#   ACTION_REPOSITORY  owner/repo hosting *this action* (NOT the consumer
#                      repo that invokes it). Must be forwarded explicitly
#                      by the calling step's `env:` block from
#                      `${{ github.action_repository }}`.
#
#                      Two gotchas stack up here:
#                        1. Reading `${{ github.action_repository }}`
#                           directly inside a composite action's `run:`
#                           shell resolves to an empty string — a known,
#                           confirmed-not-fixed runner bug
#                           (actions/runner#2525, closed as "not planned").
#                           The expression only evaluates correctly when
#                           assigned in a step's `env:` block, so
#                           action.yml captures it there instead.
#                        2. The captured env var must NOT be named
#                           `GITHUB_ACTION_REPOSITORY` (or anything else
#                           starting with `GITHUB_`/`RUNNER_`): those
#                           prefixes are reserved for the runner's own
#                           variables, and GitHub's docs state that a
#                           step's `env:` assignment to a reserved name is
#                           silently ignored in favor of the runner's own
#                           value for that name --
#                           https://docs.github.com/en/actions/reference/workflows-and-actions/variables#default-environment-variables
#                           Using a reserved name here would silently
#                           reproduce bug #1, just one level removed. Hence
#                           the unprefixed `ACTION_REPOSITORY` name.
#   ACTION_REF         Same two caveats as above, for
#                      `${{ github.action_ref }}`. This is the ref the
#                      consumer pinned the action to (the moving
#                      major-version tag like `v2`, a released tag like
#                      `v1.2.3`, a branch like `main`, or a commit SHA).
#   GH_TOKEN           Token for `gh` CLI API auth (forwarded from this
#                      action's `github-token` input).
#   GITHUB_PATH        Runner-provided file; appended to so the extracted
#                      binary's directory ends up on PATH.
#   RUNNER_OS          Runner-provided, like GITHUB_PATH. Releases ship
#   RUNNER_ARCH        only a Linux x86_64 binary, for runners such as
#                      `ubuntu-latest`, so anything but `Linux` / `X64`
#                      exits with an error before any `gh` call. Outside a
#                      runner, set them by hand.
#
# Required file:
#   ../Cargo.toml      The manifest in the action's own checkout, next to
#                      this script's directory. Its `[package]` `version`,
#                      X.Y.Z, names the release vX.Y.Z that a branch or
#                      commit SHA ref installs. release-please writes that
#                      version in every release commit and nothing else
#                      changes it, so the release commit of vX.Y.Z and every
#                      commit after it, up to the next release commit, name
#                      vX.Y.Z: a branch between releases installs the last
#                      release. A version older than v2.16.0, or one with a
#                      pre-release or build suffix (releases are tagged
#                      vX.Y.Z only), is an error before any `gh` call. Read
#                      only for a ref that is neither a release tag nor a
#                      major-version tag, and only without BINARY_VERSION.
#   release-checksums.sh  The library next to this script, which reads
#                      release-checksums.txt (see "Checksum verification").
#
# Optional file:
#   ../release-checksums.txt  The SHA-256 of the files of one release, in the
#                      action's own checkout. See "Checksum verification".
#
# Optional environment:
#   BINARY_VERSION            The action's `version` input: the release whose
#                             binary to install, written `vX.Y.Z` or `X.Y.Z`.
#                             It replaces ACTION_REF as the source of the
#                             release tag and is treated like an exact
#                             release tag ref: that release and no other.
#                             Anything of another shape, and any version
#                             older than v2.16.0 (the first release with the
#                             `github-review` subcommand the action runs), is
#                             an error before any `gh` call. Empty or unset
#                             means "derive the release from ACTION_REF".
#                             action.yml forwards
#                             it through the step's `env:` block, never by
#                             interpolating it into the `run:` script.
#   INSTALL_BRIDGE            The action's `bridge` input: `true` installs
#                             the release's liquibase-bridge.jar as well,
#                             `false`, empty or unset does not. Any other
#                             value is an error before any `gh` call.
#   GITHUB_ENV                Runner-provided file. Required, and written
#                             to, only with INSTALL_BRIDGE=true.
#   RUNNER_TEMP               Preferred scratch directory. Falls back to
#                             `mktemp -d` when unset (e.g. under manual
#                             testing outside a real runner).
#
# Checksum verification: nothing is installed from a file that was not
# verified against a SHA-256 hash, and the hash comes from one of two places.
# One line of the log says which.
#
#   The action's own commit. release-checksums.txt in the action's checkout
#   records the hashes of the files of one release, and names its version
#   (scripts/release-checksums.sh has the format;
#   .github/workflows/prepare-release.yml commits the file in the release
#   pull request, before the files are published). When the release this run
#   installs is that version, the archive, and the bridge JAR when it is
#   asked for, are verified against the hashes in the file, and against
#   nothing else: the release's `.sha256` assets are not downloaded and need
#   not exist, as they could only repeat the committed hash or contradict
#   it, and a file that contradicts the committed hash is refused either
#   way. This is the case for the commit of a release tag, by SHA or by tag,
#   for every commit after it up to the next release commit, and for a `vN`
#   ref while its own release is the newest of its major. A commit SHA pin
#   therefore fixes the bytes of the binary and of the JAR along with the
#   action's code: a release asset replaced later no longer has the
#   committed hash, and the run fails.
#
#   Neither. A commit SHA or a branch whose Cargo.toml names one release,
#   or an exact release tag, while the commit's release-checksums.txt holds
#   the checksums of another release, is not the commit of a release whose
#   files were built: it is the release pull request's branch, or a release
#   merged without its files. With no `version` input the run fails there,
#   before anything is looked up. A `vN` ref is not judged this way.
#
#   The release. In any other case the hash is the one in the release's
#   `.sha256` asset, which .github/workflows/release-please.yml publishes
#   alongside each file: when the action's checkout has no
#   release-checksums.txt (every commit before v3.0.0), when a `vN` ref
#   resolves to a release newer than the commit the tag is on (the minutes
#   between a release and the move of its major tag), and when the
#   `version` input names another release. A release without the `.sha256` in its asset list is then
#   an error, and so is a `.sha256` that cannot be downloaded or does not
#   start with a SHA-256 hash, the format `sha256sum` writes. Only that hash
#   is read from the file. It is checked against the downloaded file itself,
#   whatever file name the `.sha256` gives, so a `.sha256` that describes
#   another file verifies nothing. This hash guards against a corrupted or
#   mismatched download, not against a compromised release: whoever can
#   replace the archive can replace its `.sha256` too.
#
# A release-checksums.txt that is there but is not well formed is an error
# before any `gh` call, whatever release the run would install: the run never
# falls back to the release's `.sha256` because the committed file could not
# be read.
# Releases before v2.16.0 have no `.sha256`. No ref leads this script to one:
# a major-version ref such as `v2` only resolves to a release that has both
# assets, BINARY_VERSION and the Cargo.toml of a branch or commit SHA ref
# name no release older than v2.16.0, and an exact release tag ref runs the
# script of its own release.
#
# Bridge JAR: with INSTALL_BRIDGE=true the script downloads
# liquibase-bridge.jar from the release it installs the binary from, never
# from another one, into a directory of its own that is not on PATH, and
# verifies it exactly as it verifies the archive: against the hash in
# release-checksums.txt when that file is for the release, against the
# release's liquibase-bridge.jar.sha256 otherwise. It then appends
# `PG_MIGRATION_LINT_BRIDGE_JAR=<path of the JAR>` to $GITHUB_ENV, which the
# linter reads as the default of `liquibase.bridge_jar_path`, so the
# consumer's config needs no path. v3.0.0 is the first release with a
# liquibase-bridge.jar.sha256 and the first whose binary reads the variable,
# so an older release with INSTALL_BRIDGE=true is an error before any `gh`
# call, whether the `version` input, an exact release tag ref or the
# Cargo.toml of a branch or commit SHA ref names it. Each of those names one
# release exactly: when it lacks the JAR or its checksum the run fails, and
# no other release is looked at. Only a major-version ref such as `v3`
# chooses among releases, and with INSTALL_BRIDGE=true it resolves to the
# newest one that has all four assets; a major-version ref older than `v3`
# is an error before any `gh` call too.
# With INSTALL_BRIDGE=true a JAR that a previous run left in the directory is
# removed before the release is chosen or looked up,
# so a run that fails at any later point leaves no JAR for a variable that an
# earlier step exported to point at. A JAR that cannot be downloaded or
# verified fails the run, and so does an archive the binary cannot be
# extracted from after the JAR was verified: in both cases no JAR is left in
# the directory, nothing is written to $GITHUB_ENV or $GITHUB_PATH, and no
# binary is installed. Without INSTALL_BRIDGE=true (`false`, empty or unset)
# no JAR asset is asked for or downloaded, a release needs none, and a JAR
# and a variable that an earlier step of the job set up are left as they are.
# Running the JAR takes a `java` on PATH, which this script neither installs
# nor checks.
#
# The archive is the asset that archive_asset_of_version
# (scripts/release-checksums.sh) names for the version of the release being
# installed: pg-migration-lint-X.Y.Z-x86_64-unknown-linux-musl.tar.gz from
# v3.0.0 on, pg-migration-lint-x86_64-linux.tar.gz before. No other name is
# tried. A release without the asset of its version is an error that names
# it, and a `vN` ref skips such a release.
#
# Only the member named `pg-migration-lint` is extracted from the archive,
# after any binary a previous run left in the install directory is removed,
# so the directory added to PATH never holds another member of the archive
# or a binary that this run did not verify. A member of that name that is
# not a regular file, such as a symbolic link or a directory, is an error
# and is removed again. From v3.0.0 on the archive also holds the project's
# licence files and the licences of the crates and the other code in the binary
# (scripts/release/pack-release-files.sh). They are not extracted: a runner
# needs the binary, and the downloaded archive, which stays in the install
# directory, still carries them.

set -euo pipefail

# Without `dirname`, so that the check for the tools the script needs, below,
# is what reports a PATH that lacks them.
case "${BASH_SOURCE[0]}" in
  */*) readonly SCRIPT_DIR="${BASH_SOURCE[0]%/*}" ;;
  *) readonly SCRIPT_DIR="." ;;
esac

# shellcheck source=scripts/release-checksums.sh
source "${SCRIPT_DIR}/release-checksums.sh"

readonly ASSET_RUNNER_OS='Linux'
readonly ASSET_RUNNER_ARCH='X64'
readonly BINARY_NAME='pg-migration-lint'
readonly RELEASE_TAG_REGEX='^v[0-9]+\.[0-9]+\.[0-9]+$'
readonly BINARY_VERSION_REGEX='^v?[0-9]+\.[0-9]+\.[0-9]+$'
# v2.16.0 is the first release whose binary has the `github-review`
# subcommand that action.yml runs. It is also the first with a .sha256 asset,
# so every release that the `version` input or the Cargo.toml of a branch or
# commit SHA ref may name can be verified.
readonly MINIMUM_BINARY_VERSION='v2.16.0'
readonly BRIDGE_JAR_ASSET="$RELEASE_BRIDGE_JAR_ASSET"
readonly BRIDGE_JAR_VARIABLE='PG_MIGRATION_LINT_BRIDGE_JAR'
# v3.0.0 is the first release with a .sha256 asset for the bridge JAR, and
# the first whose binary reads BRIDGE_JAR_VARIABLE.
readonly MINIMUM_BRIDGE_VERSION='v3.0.0'

: "${ACTION_REPOSITORY:?ACTION_REPOSITORY is required — see header comment}"
: "${ACTION_REF:?ACTION_REF is required — see header comment}"
: "${GITHUB_PATH:?GITHUB_PATH is required (normally set by the GitHub Actions runner)}"
: "${RUNNER_OS:?RUNNER_OS is required (normally set by the GitHub Actions runner)}"
: "${RUNNER_ARCH:?RUNNER_ARCH is required (normally set by the GitHub Actions runner)}"

# %q keeps a value with newlines on one line, so it cannot start a line with
# a `::` workflow command in the job log.
case "${INSTALL_BRIDGE:-false}" in
  true | false) readonly BRIDGE_REQUESTED="${INSTALL_BRIDGE:-false}" ;;
  *)
    printf "ERROR: the 'bridge' input of the %s action must be true or false, but it is %q.\n" "$BINARY_NAME" "$INSTALL_BRIDGE" >&2
    exit 1
    ;;
esac
if [[ "$BRIDGE_REQUESTED" == true ]]; then
  : "${GITHUB_ENV:?GITHUB_ENV is required when the bridge input is true (normally set by the GitHub Actions runner)}"
fi

if [[ "$RUNNER_OS" != "$ASSET_RUNNER_OS" || "$RUNNER_ARCH" != "$ASSET_RUNNER_ARCH" ]]; then
  echo "ERROR: the ${BINARY_NAME} action supports only Linux x86_64 runners (got RUNNER_OS=${RUNNER_OS}, RUNNER_ARCH=${RUNNER_ARCH}). Run the job on a Linux x86_64 runner such as ubuntu-latest." >&2
  exit 1
fi

for required_tool in gh tar sha256sum sort grep; do
  if ! command -v "$required_tool" >/dev/null 2>&1; then
    echo "ERROR: ${required_tool} is not installed or not on PATH. The ${BINARY_NAME} action needs gh, tar, sha256sum, sort and grep on the runner." >&2
    exit 1
  fi
done

# release-please publishes a release before the release workflow uploads its
# assets, so the newest release can lack the binary or its checksum for a few
# minutes. Requiring both keeps a `vN` ref on the previous release of its
# major during that window instead of failing. The first release of a major
# has no previous one: until its assets are uploaded the run fails and names
# the assets its newest release needs.
# When the bridge JAR is requested, a release also needs the JAR and its
# checksum, for the same reason. This applies to a `vN` ref only: every
# other ref and the `version` input name one release exactly, which is
# installed whole or not at all.
assets_a_major_ref_requires_of_release() {
  local tag="$1" archive_asset

  archive_asset="$(archive_asset_of_version "${tag#v}")" || return 1
  printf '%s\n' "$archive_asset" "${archive_asset}.sha256"
  if [[ "$BRIDGE_REQUESTED" == true ]]; then
    printf '%s\n' "$BRIDGE_JAR_ASSET" "${BRIDGE_JAR_ASSET}.sha256"
  fi
}

described_assets_a_major_ref_requires_of_release() {
  local required_assets
  local -a assets

  required_assets="$(assets_a_major_ref_requires_of_release "$1")" || return 1
  mapfile -t assets <<<"$required_assets"
  if [[ ${#assets[@]} -eq 2 ]]; then
    printf 'both %s and %s assets\n' "${assets[@]}"
  else
    printf 'all of the %s, %s, %s and %s assets\n' "${assets[@]}"
  fi
}

readonly PUBLISHED_RELEASES_WITH_ASSET_NAMES_JQ='.[] | select((.draft or .prerelease) | not) | [.tag_name, .assets[].name] | @tsv'

published_releases_with_asset_names() {
  gh api "repos/$1/releases?per_page=100" --paginate --jq "$PUBLISHED_RELEASES_WITH_ASSET_NAMES_JQ"
}

newest_release() {
  local releases="$1" tag_regex="$2" tag matching_tags=""

  while IFS=$'\t' read -r tag _; do
    [[ "$tag" =~ $tag_regex ]] && matching_tags+="${tag}"$'\n'
  done <<<"$releases"
  printf '%s' "$matching_tags" | sort -V | tail -n 1
}

newest_verifiable_release() {
  local releases="$1" tag_regex="$2" tag tab_separated_asset_names required_assets required_asset verifiable_releases=""

  while IFS=$'\t' read -r tag tab_separated_asset_names; do
    [[ "$tag" =~ $tag_regex ]] || continue
    required_assets="$(assets_a_major_ref_requires_of_release "$tag")" || continue
    while IFS= read -r required_asset; do
      [[ $'\t'"$tab_separated_asset_names"$'\t' == *$'\t'"$required_asset"$'\t'* ]] || continue 2
    done <<<"$required_assets"
    verifiable_releases+="${tag}"$'\n'
  done <<<"$releases"
  newest_release "$verifiable_releases" "$tag_regex"
}

is_at_least() {
  local version="$1" minimum="$2"

  [[ "$(printf '%s\n' "$version" "$minimum" | sort -V | head -n 1)" == "$minimum" ]]
}

# %q keeps a value with newlines on one line, so it cannot start a line with
# a `::` workflow command in the job log.
release_tag_for_version() {
  local version="$1" tag

  if [[ ! "$version" =~ $BINARY_VERSION_REGEX ]]; then
    printf "ERROR: the 'version' input of the %s action must be a release version such as v3.0.0 or 3.0.0, but it is %q. Leave it out to derive the release from the ref the action is pinned to.\n" "$BINARY_NAME" "$version" >&2
    return 1
  fi
  tag="v${version#v}"
  if ! is_at_least "$tag" "$MINIMUM_BINARY_VERSION"; then
    echo "ERROR: the 'version' input of the ${BINARY_NAME} action is ${version}, but the action cannot run a release older than ${MINIMUM_BINARY_VERSION}: older binaries have no github-review subcommand. Set 'version' to ${MINIMUM_BINARY_VERSION} or newer." >&2
    return 1
  fi
  printf '%s\n' "$tag"
}

ACTION_MANIFEST="$(dirname "${BASH_SOURCE[0]}")/../Cargo.toml"
readonly ACTION_MANIFEST
readonly MANIFEST_TABLE_HEADER_REGEX='^[[:space:]]*\['
readonly MANIFEST_PACKAGE_HEADER_REGEX='^[[:space:]]*\[package\][[:space:]]*(#.*)?$'
readonly MANIFEST_MULTI_LINE_STRING_REGEX="\"\"\"|'''"
readonly MANIFEST_VERSION_REGEX='^[[:space:]]*version[[:space:]]*=[[:space:]]*"((0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)([-+][0-9A-Za-z.+-]*)?)"[[:space:]]*(#.*)?$'

# Prints the `[package]` version of the given Cargo.toml as it is written
# there, pre-release or build suffix included, or fails when the file has
# none. Every line that starts with `[` ends the package table, whatever its
# shape, so a version that belongs to another table is never taken for the
# package's. The reader goes line by line and cannot tell the lines inside a
# multi-line string or a multi-line inline table from the package's own keys
# and table headers. So a manifest fails too, rather than give a version
# written in one of those, when it has `"""` or `'''` anywhere, or when a
# line of the package table has a `{` or a `}` at all. Counting braces would
# not do: one in a comment or a string pairs up with a real one. The cost is
# that a package line with a brace of any kind, such as
# `readme = { workspace = true }` or a description that holds one, fails
# closed. scripts/tests/test-download-binary.sh compares the version read
# here with the one `cargo metadata` reports, so CI catches that for this
# repository's own manifest. A brace in another table is fine, as this
# repository's own dependencies have: no value can put a `[package]` line
# there. A multi-line array is read correctly: none of its lines is a
# `version` key, and one that starts with `[` only ends the package table.
# A version number with a leading zero, such as `03.1.2`, is no version to
# Cargo and is not read here either.
version_of_manifest() {
  local manifest="$1" line in_package_table=false version=""

  [[ -r "$manifest" ]] || return 1
  while IFS= read -r line || [[ -n "$line" ]]; do
    if [[ "$line" =~ $MANIFEST_MULTI_LINE_STRING_REGEX ]]; then
      return 1
    elif [[ "$line" =~ $MANIFEST_TABLE_HEADER_REGEX ]]; then
      in_package_table=false
      [[ "$line" =~ $MANIFEST_PACKAGE_HEADER_REGEX ]] && in_package_table=true
    elif [[ "$in_package_table" == true && "$line" == *[{}]* ]]; then
      return 1
    elif [[ "$in_package_table" == true && -z "$version" && "$line" =~ $MANIFEST_VERSION_REGEX ]]; then
      version="${BASH_REMATCH[1]}"
    fi
  done < "$manifest"
  [[ -n "$version" ]] || return 1
  printf '%s\n' "$version"
}

# Prints what the ref the action is pinned to is: `release_tag` (`vX.Y.Z`),
# `major_tag` (`vN`) or `other` (a branch, a commit SHA or anything else).
kind_of_ref() {
  if [[ "$1" =~ $RELEASE_TAG_REGEX ]]; then
    echo release_tag
  elif [[ "$1" =~ ^v[0-9]+$ ]]; then
    echo major_tag
  else
    echo other
  fi
}

is_full_commit_sha() {
  [[ "$1" =~ ^[0-9a-f]{40}$ || "$1" =~ ^[0-9a-f]{64}$ ]]
}

# Prints the tag of the release that the Cargo.toml of the action's checkout
# names, for a ref that is neither a release tag nor a major-version tag,
# and says which release that is: in a plain log line for a full commit SHA,
# the pin that is meant to install exactly this, and in a notice for a
# branch or any other ref, where a reader may expect a build of the branch
# or the newest release. Nothing is looked up here: like an exact release
# tag ref, the tag goes to the asset lookup below, which fails if the release
# does not exist or has no assets yet. Fails, having said why, when the
# version cannot be read, has a pre-release or build suffix, or is older
# than MINIMUM_BINARY_VERSION.
release_tag_named_by_manifest() {
  local ref="$1" version tag

  if ! version="$(version_of_manifest "$ACTION_MANIFEST")"; then
    echo "ERROR: the action ref '${ref}' is neither a release tag (vX.Y.Z) nor a major version tag (vN), and the action's own version could not be read from the Cargo.toml of its checkout, so there is no release to install. Set the action's 'version' input to the release to install." >&2
    return 1
  fi
  tag="v${version}"
  if [[ ! "$tag" =~ $RELEASE_TAG_REGEX ]]; then
    echo "ERROR: the Cargo.toml of the action at the ref '${ref}' names version ${version}, which is no release: a release is a plain X.Y.Z version, without a pre-release or build suffix. Set the action's 'version' input to the release to install." >&2
    return 1
  fi
  if ! is_at_least "$tag" "$MINIMUM_BINARY_VERSION"; then
    echo "ERROR: the Cargo.toml of the action at the ref '${ref}' names version ${version}, but the action cannot run a release older than ${MINIMUM_BINARY_VERSION}: older binaries have no github-review subcommand. Set the action's 'version' input to ${MINIMUM_BINARY_VERSION} or newer." >&2
    return 1
  fi
  if is_full_commit_sha "$ref"; then
    echo "${BINARY_NAME}: the Cargo.toml of the action at commit ${ref} names release ${tag}, which this run looks up." >&2
  else
    echo "::notice::${BINARY_NAME}: the action ref '${ref}' resolves to the release that the Cargo.toml at that ref names, ${tag}, which this run looks up: not a build of the ref, and no newer release. To choose the release, pin the action to a release tag or to the commit SHA of one, or set the action's 'version' input." >&2
  fi
  printf '%s\n' "$tag"
}

fail_if_bridge_needs_a_newer_major() {
  local major="$1"

  if [[ "$BRIDGE_REQUESTED" == true ]] && ! is_at_least "${major}.0.0" "$MINIMUM_BRIDGE_VERSION"; then
    echo "ERROR: the 'bridge' input of the ${BINARY_NAME} action is true, but the action is pinned to the major version tag ${major}, and every ${major}.x.y release is older than ${MINIMUM_BRIDGE_VERSION}, the first release with a ${BRIDGE_JAR_ASSET}.sha256 asset, so its bridge JAR cannot be verified. Nothing was installed. Use the action from ${MINIMUM_BRIDGE_VERSION} on, or set 'bridge' to false and give the linter a JAR of your own with liquibase.bridge_jar_path in its config file." >&2
    return 1
  fi
}

# Resolve the release tag to download from the ref the action was pinned to:
#   - a major-version tag such as `v2` (moved to each v2.x.y release by
#     .github/workflows/release-please.yml): the newest published v2.x.y
#     release that ships the binary and its .sha256, so a newer major is
#     never picked up;
#   - an exact release tag such as `v1.2.3`: that release and no other. It is
#     returned without a lookup; the asset lookup below fails if it does not
#     exist or cannot be read;
# Any other ref, such as `@main` or a commit SHA, is not resolved here:
# release_tag_named_by_manifest names its release.
resolve_tag() {
  local repo="$1" ref="$2" tag kind releases releases_of_major newest_of_major assets_the_newest_needs

  kind="$(kind_of_ref "$ref")"
  if [[ "$kind" == release_tag ]]; then
    printf '%s\n' "$ref"
    return 0
  fi

  if [[ "$kind" == major_tag ]]; then
    fail_if_bridge_needs_a_newer_major "$ref" || return 1
    releases_of_major="^${ref}\.[0-9]+\.[0-9]+$"
    if ! releases="$(published_releases_with_asset_names "$repo")"; then
      echo "ERROR: could not list the releases of ${repo} to resolve ${ref}." >&2
      return 1
    fi
    tag="$(newest_verifiable_release "$releases" "$releases_of_major")"
    newest_of_major="$(newest_release "$releases" "$releases_of_major")"
    if [[ -z "$newest_of_major" ]]; then
      echo "ERROR: ${repo} has no published ${ref}.x.y release (drafts and prereleases do not count). Pin the action to an existing release tag instead." >&2
      return 1
    fi
    if [[ -z "$tag" ]] && ! assets_the_newest_needs="$(described_assets_a_major_ref_requires_of_release "$newest_of_major")"; then
      echo "ERROR: ${repo} has no published ${ref}.x.y release that the action can install (drafts and prereleases do not count). The tag of the newest, ${newest_of_major}, is not a plain vX.Y.Z release version, so no archive is named for it. Pin the action to an existing release tag instead." >&2
      return 1
    fi
    if [[ -z "$tag" ]]; then
      echo "ERROR: ${repo} has no published ${ref}.x.y release with the assets the action needs (drafts and prereleases do not count). The newest, ${newest_of_major}, needs ${assets_the_newest_needs}. A release gets its assets a few minutes after it is published: if ${newest_of_major} was just released, run the job again, otherwise pin the action to an existing release tag instead." >&2
      return 1
    fi
    printf '%s\n' "$tag"
    return 0
  fi

  echo "ERROR: the action ref '${ref}' is neither a release tag (vX.Y.Z) nor a major version tag (vN), so it names no release here. Pin the action to a release tag, a major version tag or a commit SHA, or set the action's 'version' input." >&2
  return 1
}

# Before the release is chosen or looked up, so that a run that asks for the
# bridge and fails at any later point leaves no JAR from an earlier step behind.
scratch_dir="${RUNNER_TEMP:-$(mktemp -d)}"
bridge_dir="${scratch_dir}/pg-migration-lint-bridge"
if [[ "$BRIDGE_REQUESTED" == true ]]; then
  mkdir -p "$bridge_dir"
  rm -rf -- "${bridge_dir:?}/$BRIDGE_JAR_ASSET"
fi

readonly ACTION_CHECKSUMS="${SCRIPT_DIR}/../${RELEASE_CHECKSUMS_FILE_NAME}"

# Before the release is chosen, so that a file that cannot be read stops the
# run whatever release it would install, and before any `gh` call.
committed_checksums_version=""
if [[ -e "$ACTION_CHECKSUMS" || -L "$ACTION_CHECKSUMS" ]]; then
  if ! read_release_checksums "$ACTION_CHECKSUMS"; then
    echo "ERROR: ${RELEASE_CHECKSUMS_FILE_NAME} at the action's ref cannot be read as the checksums of a release: ${RELEASE_CHECKSUMS_ERROR}. Nothing was installed. The release workflow of ${ACTION_REPOSITORY} writes that file, so a release tag and the commit SHA of one always hold a readable one: pin the action to one of those, and report this to ${ACTION_REPOSITORY} if the ref is one already." >&2
    exit 1
  fi
  committed_checksums_version="$RELEASE_CHECKSUMS_VERSION"
fi
readonly committed_checksums_version

# A release commit holds the checksums of its own version, and so does every
# commit up to the next one. A ref that names one release, by its tag or by
# its Cargo.toml, at a commit whose checksums are of another is the release
# pull request's branch before its files are built, or a release that was
# merged without them: no files were ever published for the release it
# names, and the release's own .sha256 would be the only thing to verify
# against. A commit without the file predates committed checksums and is
# verified as it always was. A major version tag is not judged here: it
# follows the newest release, which its commit need not be.
refuse_ref_whose_checksums_are_of_another_release() {
  local names_the_release="$1" what_to_do="$2"

  if [[ -n "$committed_checksums_version" && "v${committed_checksums_version}" != "$tag" ]]; then
    echo "ERROR: the action ref '${ACTION_REF}' is not the commit of a release whose files were built: ${names_the_release} ${tag}, but its ${RELEASE_CHECKSUMS_FILE_NAME} holds the checksums of v${committed_checksums_version}. Nothing was installed. ${what_to_do}" >&2
    exit 1
  fi
}

if [[ -n "${BINARY_VERSION:-}" ]]; then
  tag="$(release_tag_for_version "$BINARY_VERSION")"
  readonly CHOOSE_ANOTHER_RELEASE="set the action's 'version' input to a release that has the asset"
  readonly TAG_SOURCE=" (from the action's 'version' input, '${BINARY_VERSION}')"
  readonly RELEASE_MAY_NOT_BE_PUBLISHED_YET=""
elif [[ "$(kind_of_ref "$ACTION_REF")" != other ]]; then
  tag="$(resolve_tag "$ACTION_REPOSITORY" "$ACTION_REF")"
  if [[ "$(kind_of_ref "$ACTION_REF")" == release_tag ]]; then
    refuse_ref_whose_checksums_are_of_another_release "the tag names" \
      "Release ${tag} was merged without built files, or its tag was moved: use another release. Pin the action to that release's tag or commit SHA or to a major version tag (vN), or set the action's 'version' input to a published release."
  fi
  readonly CHOOSE_ANOTHER_RELEASE="pin the action to a release that has the asset"
  readonly TAG_SOURCE=""
  readonly RELEASE_MAY_NOT_BE_PUBLISHED_YET=""
else
  tag="$(release_tag_named_by_manifest "$ACTION_REF")"
  readonly CHOOSE_ANOTHER_RELEASE="set the action's 'version' input to a release that has the asset or pin the action to one"
  readonly TAG_SOURCE=" (the version in the Cargo.toml of the action at the ref '${ACTION_REF}')"
  # release-please bumps the version in the release commit and publishes the
  # release only after that commit is merged, and its own release branch
  # carries the bumped version before that.
  readonly RELEASE_MAY_NOT_BE_PUBLISHED_YET=" A release is published shortly after its release commit is merged, and gets its assets a few minutes later: if the ref is the release commit of ${tag}, or a commit soon after it, run the job again. If the ref is a commit whose version was bumped without a release, set the action's 'version' input to the release to install."
  refuse_ref_whose_checksums_are_of_another_release "its Cargo.toml names" \
    "Pin the action to a release tag (vX.Y.Z), to the commit SHA of one or to a major version tag (vN), or set the action's 'version' input to a published release."
fi

if ! ARCHIVE_ASSET="$(archive_asset_of_version "${tag#v}")"; then
  echo "ERROR: release ${tag}${TAG_SOURCE} is not a plain vX.Y.Z release version: a number in it has a leading zero. No archive is named for it, so nothing was installed. Write the version as the release's tag has it." >&2
  exit 1
fi
readonly ARCHIVE_ASSET

if [[ "$BRIDGE_REQUESTED" == true ]] && ! is_at_least "$tag" "$MINIMUM_BRIDGE_VERSION"; then
  echo "ERROR: the 'bridge' input of the ${BINARY_NAME} action is true, but release ${tag}${TAG_SOURCE} is older than ${MINIMUM_BRIDGE_VERSION}, the first release with a ${BRIDGE_JAR_ASSET}.sha256 asset, so its bridge JAR cannot be verified. Nothing was installed. Install ${MINIMUM_BRIDGE_VERSION} or newer, or set 'bridge' to false and give the linter a JAR of your own with liquibase.bridge_jar_path in its config file." >&2
  exit 1
fi

# 2>&1 so a failure message can quote what gh said. On success a stray
# stderr line is harmless: asset names are only ever matched as whole lines.
if ! release_assets="$(gh release view "$tag" --repo "$ACTION_REPOSITORY" --json assets --jq '.assets[].name' 2>&1)"; then
  echo "ERROR: could not look up release ${tag}${TAG_SOURCE} of ${ACTION_REPOSITORY}, so nothing was installed.${RELEASE_MAY_NOT_BE_PUBLISHED_YET} gh reported: ${release_assets}" >&2
  exit 1
fi

release_has_asset() {
  grep -Fxq -- "$1" <<<"$release_assets"
}

if [[ "v${committed_checksums_version}" == "$tag" ]]; then
  readonly COMMITTED_ARCHIVE_HASH="$RELEASE_CHECKSUMS_ARCHIVE_HASH"
  readonly COMMITTED_BRIDGE_JAR_HASH="$RELEASE_CHECKSUMS_JAR_HASH"
  echo "${BINARY_NAME}: release ${tag} is verified against the SHA-256 values committed in ${RELEASE_CHECKSUMS_FILE_NAME} at the action's ref."
else
  readonly COMMITTED_ARCHIVE_HASH=""
  readonly COMMITTED_BRIDGE_JAR_HASH=""
  if [[ -n "$committed_checksums_version" ]]; then
    echo "${BINARY_NAME}: release ${tag} is verified against its own .sha256 assets: ${RELEASE_CHECKSUMS_FILE_NAME} at the action's ref is for v${committed_checksums_version}, another release."
  else
    echo "${BINARY_NAME}: release ${tag} is verified against its own .sha256 assets: the action's ref has no ${RELEASE_CHECKSUMS_FILE_NAME}."
  fi
fi

# Downloads the named asset of the release into the given directory and
# verifies it: against the given committed hash, or, when that is empty,
# against the hash in the release's `<asset>.sha256`. Fails, having said why,
# unless the file now in the directory has that hash.
download_verified_asset() {
  local asset="$1" dir="$2" committed_hash="$3" expected_hash="" actual_hash=""
  local checksum_asset="${asset}.sha256"

  if ! release_has_asset "$asset"; then
    echo "ERROR: release ${tag} of ${ACTION_REPOSITORY} has no ${asset} asset. A release gets its assets a few minutes after it is published: if ${tag} was just released, run the job again, otherwise ${CHOOSE_ANOTHER_RELEASE}." >&2
    return 1
  fi
  if [[ -n "$committed_hash" ]]; then
    if ! gh release download "$tag" \
      --repo "$ACTION_REPOSITORY" \
      --pattern "$asset" \
      --dir "$dir" \
      --clobber; then
      echo "ERROR: could not download ${asset} from release ${tag} of ${ACTION_REPOSITORY}." >&2
      return 1
    fi
    if ! actual_hash="$(sha256_of_file "$dir/$asset")"; then
      echo "ERROR: could not compute the SHA-256 of the downloaded ${asset} (release ${tag}), so it cannot be verified. Refusing to install." >&2
      return 1
    fi
    if [[ "$actual_hash" != "$committed_hash" ]]; then
      echo "ERROR: checksum verification failed for ${asset} (release ${tag}): the downloaded file has the SHA-256 ${actual_hash}, but ${RELEASE_CHECKSUMS_FILE_NAME} at the action's ref records ${committed_hash} for it. That file was committed when ${tag} was built, so either the download was damaged or the asset of the release was replaced after the release was made. Refusing to install. Run the job again; if it fails the same way, do not install this release by other means, and report it to ${ACTION_REPOSITORY}." >&2
      return 1
    fi
    echo "${asset}: OK (SHA-256 ${actual_hash}, as committed)"
    return 0
  fi
  if ! release_has_asset "$checksum_asset"; then
    echo "ERROR: release ${tag} of ${ACTION_REPOSITORY} has no ${checksum_asset} asset, so ${asset} cannot be verified. Refusing to install without verification. A release gets its assets a few minutes after it is published: if ${tag} was just released, run the job again, otherwise ${CHOOSE_ANOTHER_RELEASE}." >&2
    return 1
  fi

  if ! gh release download "$tag" \
    --repo "$ACTION_REPOSITORY" \
    --pattern "$asset" \
    --dir "$dir" \
    --clobber; then
    echo "ERROR: could not download ${asset} from release ${tag} of ${ACTION_REPOSITORY}." >&2
    return 1
  fi
  if ! gh release download "$tag" \
    --repo "$ACTION_REPOSITORY" \
    --pattern "$checksum_asset" \
    --dir "$dir" \
    --clobber; then
    echo "ERROR: release ${tag} lists ${checksum_asset} but it could not be downloaded. Refusing to install without verification." >&2
    return 1
  fi

  read -r expected_hash _ < "$dir/$checksum_asset" || true
  if [[ ! "$expected_hash" =~ ^[0-9a-fA-F]{64}$ ]]; then
    echo "ERROR: ${checksum_asset} of release ${tag} does not start with a SHA-256 hash, so ${asset} cannot be verified. Refusing to install." >&2
    return 1
  fi
  if ! (cd "$dir" && printf '%s  %s\n' "$expected_hash" "$asset" | sha256sum -c -); then
    echo "ERROR: checksum verification failed for ${asset} (release ${tag}). Refusing to install." >&2
    return 1
  fi
}

install_dir="${scratch_dir}/pg-migration-lint-bin"
mkdir -p "$install_dir"
rm -rf -- "${install_dir:?}/$BINARY_NAME"

download_verified_asset "$ARCHIVE_ASSET" "$install_dir" "$COMMITTED_ARCHIVE_HASH" || exit 1

if [[ "$BRIDGE_REQUESTED" == true ]]; then
  if ! download_verified_asset "$BRIDGE_JAR_ASSET" "$bridge_dir" "$COMMITTED_BRIDGE_JAR_HASH"; then
    rm -rf -- "${bridge_dir:?}/$BRIDGE_JAR_ASSET"
    echo "ERROR: the 'bridge' input of the ${BINARY_NAME} action is true, and the bridge JAR of release ${tag} could not be installed, so nothing was installed." >&2
    exit 1
  fi
fi

if ! tar -xzf "$install_dir/$ARCHIVE_ASSET" -C "$install_dir" "$BINARY_NAME" \
  || [[ ! -f "$install_dir/$BINARY_NAME" || -L "$install_dir/$BINARY_NAME" ]]; then
  rm -rf -- "${install_dir:?}/$BINARY_NAME"
  if [[ "$BRIDGE_REQUESTED" == true ]]; then
    rm -rf -- "${bridge_dir:?}/$BRIDGE_JAR_ASSET"
  fi
  echo "ERROR: could not extract ${BINARY_NAME} from ${ARCHIVE_ASSET} of release ${tag}: the archive must hold the binary as a regular file named ${BINARY_NAME}. Nothing was installed." >&2
  exit 1
fi
chmod +x "$install_dir/$BINARY_NAME"

echo "$install_dir" >> "$GITHUB_PATH"
echo "Installed ${BINARY_NAME} (${tag}) to ${install_dir}"

if [[ "$BRIDGE_REQUESTED" == true ]]; then
  echo "${BRIDGE_JAR_VARIABLE}=${bridge_dir}/${BRIDGE_JAR_ASSET}" >> "$GITHUB_ENV"
  echo "Installed ${BRIDGE_JAR_ASSET} (${tag}) to ${bridge_dir} and set ${BRIDGE_JAR_VARIABLE}"
fi
