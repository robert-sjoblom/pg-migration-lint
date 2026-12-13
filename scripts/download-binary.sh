#!/usr/bin/env bash
#
# download-binary.sh — download the pg-migration-lint release binary that
# the action's `version` input names or, without it, the one that matches
# this composite action's own pinned ref, verify it, extract the binary and
# nothing else, and add its directory to PATH so later composite-action steps
# can call `pg-migration-lint` directly.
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
#                      this script's directory. The major of its `[package]`
#                      `version` is the action's own major version, which a
#                      branch or commit SHA ref follows. release-please
#                      writes that version in every release commit, so the
#                      checkout of any commit names the release line it
#                      belongs to. Read only for a ref that is neither a
#                      release tag nor a major-version tag, and only without
#                      BINARY_VERSION.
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
#   RUNNER_TEMP               Preferred scratch directory. Falls back to
#                             `mktemp -d` when unset (e.g. under manual
#                             testing outside a real runner).
#
# Checksum verification: .github/workflows/release-please.yml publishes a
# `.sha256` asset alongside pg-migration-lint-x86_64-linux.tar.gz. Nothing is
# installed from an archive that was not verified against it: a release
# without the `.sha256` in its asset list is an error, and so is a `.sha256`
# that cannot be downloaded or does not start with a SHA-256 hash, the format
# `sha256sum` writes. Only that hash is read from the file. It is checked
# against the downloaded archive itself, whatever file name the `.sha256`
# gives, so a `.sha256` that describes another file verifies nothing.
# The checksum guards against a corrupted or mismatched download, not against
# a compromised release: whoever can replace the archive can replace its
# `.sha256` too.
# Releases before v2.16.0 have no `.sha256`. No ref leads this script to one:
# a major-version ref such as `v2`, and a ref that is no release tag at all,
# only resolve to a release that has both assets, BINARY_VERSION accepts no
# release older than v2.16.0, and an exact release tag ref runs the script of
# its own release.
#
# Only the member named `pg-migration-lint` is extracted from the archive,
# after any binary a previous run left in the install directory is removed,
# so the directory added to PATH never holds another member of the archive
# or a binary that this run did not verify. A member of that name that is
# not a regular file, such as a symbolic link or a directory, is an error
# and is removed again.

set -euo pipefail

readonly ASSET_PATTERN='pg-migration-lint-x86_64-linux.tar.gz'
readonly ASSET_RUNNER_OS='Linux'
readonly ASSET_RUNNER_ARCH='X64'
readonly BINARY_NAME='pg-migration-lint'
readonly RELEASE_TAG_REGEX='^v[0-9]+\.[0-9]+\.[0-9]+$'
readonly BINARY_VERSION_REGEX='^v?[0-9]+\.[0-9]+\.[0-9]+$'
# v2.16.0 is the first release whose binary has the `github-review`
# subcommand that action.yml runs. It is also the first with a .sha256 asset,
# so every release the `version` input accepts can be verified.
readonly MINIMUM_BINARY_VERSION='v2.16.0'

: "${ACTION_REPOSITORY:?ACTION_REPOSITORY is required — see header comment}"
: "${ACTION_REF:?ACTION_REF is required — see header comment}"
: "${GITHUB_PATH:?GITHUB_PATH is required (normally set by the GitHub Actions runner)}"
: "${RUNNER_OS:?RUNNER_OS is required (normally set by the GitHub Actions runner)}"
: "${RUNNER_ARCH:?RUNNER_ARCH is required (normally set by the GitHub Actions runner)}"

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
# minutes. Requiring both keeps a `vN` ref, or a ref that is no release tag,
# on the previous release of its major during that window instead of
# failing. The first release of a major has no previous one:
# until its assets are uploaded the run fails and says to run the job again.
readonly RELEASE_TAGS_WITH_VERIFIABLE_BINARY_JQ=".[] | select((.draft or .prerelease) | not) | select(any(.assets[]; .name == \"${ASSET_PATTERN}\") and any(.assets[]; .name == \"${ASSET_PATTERN}.sha256\")) | .tag_name"

newest_verifiable_release() {
  local repo="$1" tag_regex="$2" release_tags

  release_tags="$(gh api "repos/${repo}/releases?per_page=100" --paginate --jq "$RELEASE_TAGS_WITH_VERIFIABLE_BINARY_JQ")" || return 1
  { grep -E "$tag_regex" <<<"$release_tags" || true; } | sort -V | tail -n 1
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
    printf "ERROR: the 'version' input of the %s action must be a release version such as v2.16.2 or 2.16.2, but it is %q. Leave it out to derive the release from the ref the action is pinned to.\n" "$BINARY_NAME" "$version" >&2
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
readonly MANIFEST_VERSION_REGEX='^[[:space:]]*version[[:space:]]*=[[:space:]]*"([0-9]+)\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.+-]*)?"[[:space:]]*(#.*)?$'

# Prints the major-version tag (`vN`) of the `[package]` version in the
# given Cargo.toml, or fails when the file has none. Every line that starts
# with `[` ends the package table, whatever its shape, so a version that
# belongs to another table is never taken for the package's. The reader goes
# line by line and cannot tell the lines inside a multi-line string or a
# multi-line inline table from the package's own keys and table headers. So
# a manifest fails too, rather than give the major of a version written in
# one of those, when it has `"""` or `'''` anywhere, or when a line of the
# package table has a `{` or a `}` at all. Counting braces would not do: one
# in a comment or a string pairs up with a real one. The cost is that a
# package line with a brace of any kind, such as
# `readme = { workspace = true }` or a description that holds one, fails
# closed. scripts/tests/test-download-binary.sh compares the major read here
# with the one `cargo metadata` reports, so CI catches that for this
# repository's own manifest. A brace in another table is fine, as this
# repository's own dependencies have: no value can put a `[package]` line
# there. A multi-line array is read correctly: none of its lines is a
# `version` key, and one that starts with `[` only ends the package table.
major_of_manifest() {
  local manifest="$1" line in_package_table=false major=""

  [[ -r "$manifest" ]] || return 1
  while IFS= read -r line || [[ -n "$line" ]]; do
    if [[ "$line" =~ $MANIFEST_MULTI_LINE_STRING_REGEX ]]; then
      return 1
    elif [[ "$line" =~ $MANIFEST_TABLE_HEADER_REGEX ]]; then
      in_package_table=false
      [[ "$line" =~ $MANIFEST_PACKAGE_HEADER_REGEX ]] && in_package_table=true
    elif [[ "$in_package_table" == true && "$line" == *[{}]* ]]; then
      return 1
    elif [[ "$in_package_table" == true && -z "$major" && "$line" =~ $MANIFEST_VERSION_REGEX ]]; then
      major="v${BASH_REMATCH[1]}"
    fi
  done < "$manifest"
  [[ -n "$major" ]] || return 1
  printf '%s\n' "$major"
}

# Resolve the release tag to download from the ref the action was pinned to:
#   - a major-version tag such as `v2` (moved to each v2.x.y release by
#     .github/workflows/release-please.yml): the newest published v2.x.y
#     release that ships the binary and its .sha256, so a newer major is
#     never picked up;
#   - an exact release tag such as `v1.2.3`: that release and no other. It is
#     returned without a lookup; the asset lookup below fails if it does not
#     exist or cannot be read;
#   - anything else, such as `@main` or a commit SHA: the newest such release
#     of the action's own major version, which major_of_manifest reads from
#     the checkout, with a notice naming it and the `version` input. A newer
#     major is never picked up here either: when the action's own major has
#     no release, or cannot be read, that is an error, and only the `version`
#     input chooses another release.
resolve_tag() {
  local repo="$1" ref="$2" tag major

  if [[ "$ref" =~ $RELEASE_TAG_REGEX ]]; then
    printf '%s\n' "$ref"
    return 0
  fi

  if [[ "$ref" =~ ^v[0-9]+$ ]]; then
    if ! tag="$(newest_verifiable_release "$repo" "^${ref}\.[0-9]+\.[0-9]+$")"; then
      echo "ERROR: could not list the releases of ${repo} to resolve ${ref}." >&2
      return 1
    fi
    if [[ -z "$tag" ]]; then
      echo "ERROR: ${repo} has no published ${ref}.x.y release with both ${ASSET_PATTERN} and ${ASSET_PATTERN}.sha256 assets (drafts and prereleases do not count). Pin the action to an existing release tag instead." >&2
      return 1
    fi
    printf '%s\n' "$tag"
    return 0
  fi

  if ! major="$(major_of_manifest "$ACTION_MANIFEST")"; then
    echo "ERROR: the action ref '${ref}' is neither a release tag (vX.Y.Z) nor a major version tag (vN), and the action's own major version could not be read from the Cargo.toml of its checkout, so there is no release to follow. Set the action's 'version' input to the release to install." >&2
    return 1
  fi
  if ! tag="$(newest_verifiable_release "$repo" "^${major}\.[0-9]+\.[0-9]+$")"; then
    echo "ERROR: could not list the releases of ${repo} to find the newest ${major}.x.y one for the ref '${ref}'." >&2
    return 1
  fi
  if [[ -z "$tag" ]]; then
    echo "ERROR: the action at the ref '${ref}' belongs to major version ${major}, and ${repo} has no published ${major}.x.y release with both ${ASSET_PATTERN} and ${ASSET_PATTERN}.sha256 assets (drafts and prereleases do not count). A release gets its assets a few minutes after it is published: if the first ${major}.x.y release was just made, run the job again. A release of another major version is never installed in its place: otherwise set the action's 'version' input to the release to install." >&2
    return 1
  fi
  echo "::notice::${BINARY_NAME}: the action ref '${ref}' is neither a release tag (vX.Y.Z) nor a major version tag (vN), so the release follows the action's own major version, ${major}: the newest published ${major}.x.y release, ${tag}, is installed. To choose the release, set the action's 'version' input (for example 'version: ${tag}') or pin the action to a release tag." >&2
  printf '%s\n' "$tag"
}

if [[ -n "${BINARY_VERSION:-}" ]]; then
  tag="$(release_tag_for_version "$BINARY_VERSION")"
  readonly CHOOSE_ANOTHER_RELEASE="set the action's 'version' input to a release that has the asset"
  readonly TAG_SOURCE=" (from the action's 'version' input, '${BINARY_VERSION}')"
else
  tag="$(resolve_tag "$ACTION_REPOSITORY" "$ACTION_REF")"
  readonly CHOOSE_ANOTHER_RELEASE="pin the action to a release that has the asset"
  readonly TAG_SOURCE=""
fi

# 2>&1 so a failure message can quote what gh said. On success a stray
# stderr line is harmless: asset names are only ever matched as whole lines.
if ! release_assets="$(gh release view "$tag" --repo "$ACTION_REPOSITORY" --json assets --jq '.assets[].name' 2>&1)"; then
  echo "ERROR: could not look up release ${tag}${TAG_SOURCE} of ${ACTION_REPOSITORY}, so nothing was installed. gh reported: ${release_assets}" >&2
  exit 1
fi

release_has_asset() {
  grep -Fxq -- "$1" <<<"$release_assets"
}

# Downloads the named asset of the release into the given directory and
# verifies it against the hash in the release's `<asset>.sha256`. Fails,
# having said why, unless the file now in the directory has that hash.
download_verified_asset() {
  local asset="$1" dir="$2" expected_hash=""
  local checksum_asset="${asset}.sha256"

  if ! release_has_asset "$asset"; then
    echo "ERROR: release ${tag} of ${ACTION_REPOSITORY} has no ${asset} asset. A release gets its assets a few minutes after it is published: if ${tag} was just released, run the job again, otherwise ${CHOOSE_ANOTHER_RELEASE}." >&2
    return 1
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

install_dir="${RUNNER_TEMP:-$(mktemp -d)}/pg-migration-lint-bin"
mkdir -p "$install_dir"
rm -rf -- "${install_dir:?}/$BINARY_NAME"

download_verified_asset "$ASSET_PATTERN" "$install_dir" || exit 1

if ! tar -xzf "$install_dir/$ASSET_PATTERN" -C "$install_dir" "$BINARY_NAME" \
  || [[ ! -f "$install_dir/$BINARY_NAME" || -L "$install_dir/$BINARY_NAME" ]]; then
  rm -rf -- "${install_dir:?}/$BINARY_NAME"
  echo "ERROR: could not extract ${BINARY_NAME} from ${ASSET_PATTERN} of release ${tag}: the archive must hold the binary as a regular file named ${BINARY_NAME}. Nothing was installed." >&2
  exit 1
fi
chmod +x "$install_dir/$BINARY_NAME"

echo "$install_dir" >> "$GITHUB_PATH"

echo "Installed ${BINARY_NAME} (${tag}) to ${install_dir}"
