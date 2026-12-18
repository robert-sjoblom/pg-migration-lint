#!/usr/bin/env bash
#
# test-download-binary.sh: test for scripts/download-binary.sh.
#
# There's no shell test framework in this repo, so this is a small
# self-contained bash script: it shadows `gh` on PATH with gh-stub.sh (no
# network access, no real GitHub API calls), runs download-binary.sh across
# the scenarios below, and asserts:
#   1. the script resolves the right tag in each case: an exact release tag
#      to that release or to a failure, never to another release; a
#      major-version ref such as `v2` to the newest published v2.x.y release
#      that ships both the binary and its .sha256; any other ref, such as a
#      branch or a commit SHA, to exactly the release that the `[package]`
#      version in the Cargo.toml of the action's checkout names, with a
#      notice unless the ref is a full commit SHA, and never to a newer or
#      another release, without listing the releases; failing clearly when
#      that release is not there, has no assets yet or is older than
#      v2.16.0, or a lookup fails;
#   2. it invokes `gh` with the right --repo / --pattern;
#   3. it extracts the binary, and no other member of the tarball, in place
#      of any binary already in the install directory, and chmods it
#      executable, unless a download or checksum verification failed or the
#      tarball does not hold the binary, in which case it must leave no
#      binary behind.
#   4. checksum verification behaves correctly: a .sha256 that starts with
#      the tarball's hash lets the install proceed; one with another hash,
#      one that is empty or starts with anything else, one that describes
#      another file, a listed one that cannot be downloaded, and a release
#      without one all hard-fail before extraction.
#   5. a runner other than Linux x86_64, or a missing RUNNER_OS /
#      RUNNER_ARCH, fails with a clear error before any `gh` call.
#   6. a missing `gh`, `sha256sum`, `sort` or `grep` fails with an error
#      naming the tool.
#   7. the action's `version` input (BINARY_VERSION) chooses the release
#      whatever the ref is, written `vX.Y.Z` or `X.Y.Z`, and behaves like an
#      exact release tag: that release or a failure, never a release listing.
#      A value of any other shape, or a version older than v2.16.0, fails
#      before any `gh` call and runs nothing.
#   8. the action's `bridge` input (INSTALL_BRIDGE): `true` installs the
#      liquibase-bridge.jar of the same release as the binary, verified
#      against its .sha256, and writes its path to $GITHUB_ENV as
#      PG_MIGRATION_LINT_BRIDGE_JAR; a JAR that cannot be verified, or a
#      release older than v3.0.0, fails the run and installs neither the JAR
#      nor the binary, and neither does a binary that cannot be extracted;
#      a JAR from a previous run is removed before anything is downloaded;
#      action code of a major older than 3 fails before any `gh` call;
#      `false` or no value downloads no JAR, writes nothing to $GITHUB_ENV
#      and leaves an earlier step's JAR alone; any other value fails before
#      any `gh` call.
#
#   9. the version the script reads from this repository's Cargo.toml is
#      the one `cargo metadata` reports, and a manifest with a multi-line
#      string, or a brace in its package table, where a multi-line inline
#      table would start, which the script's line-based reader cannot
#      follow, gives no version at all instead of a wrong one. A version
#      with a pre-release or build suffix names no release and fails too.
#
#  10. when the checkout of the action holds a release-checksums.txt for the
#      release being installed, the tarball, and the JAR with `bridge`, are
#      verified against the hashes in that file and the release's .sha256
#      assets are neither needed nor downloaded, whatever they say; for any
#      other release, and without the file, the .sha256 assets are used as
#      before; one line of the log says which; a file that is there but not
#      well formed fails the run before any `gh` call, whatever release is
#      asked for.
#
#  11. the archive asset has the name of the version of the release being
#      installed: pg-migration-lint-X.Y.Z-x86_64-unknown-linux-musl.tar.gz
#      from v3.0.0 on, pg-migration-lint-x86_64-linux.tar.gz before; a
#      release whose archive has another name is refused or, for a `vN` ref,
#      skipped, and no other name is asked for; a release-checksums.txt
#      whose archive line is not for its own version is malformed; and no
#      release from v3.0.0 on has an asset under the name by which the
#      action code of 2.17.0 picks the release a commit SHA pin installs.
#
#  12. from the tarball of a release from v3.0.0 on, which also holds the
#      project's licence files and the licences of the crates in the binary,
#      only the binary is extracted into the directory on PATH.
#
# Needs `jq`: the gh stub runs the script's own `--jq` filters with it.
# Needs `cargo`, for `cargo metadata` only: nothing is built.
#
# Run manually: bash scripts/tests/test-download-binary.sh
# CI runs it too (the download-script job in .github/workflows/ci.yml).

set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/../.." && pwd)"
download_binary="$repo_root/scripts/download-binary.sh"
release_checksums_library="$repo_root/scripts/release-checksums.sh"
gh_stub="$script_dir/gh-stub.sh"

if ! command -v jq >/dev/null; then
  echo "test-download-binary.sh needs jq: the gh stub runs download-binary.sh's --jq filter with it. Install jq and run it again." >&2
  exit 1
fi

if ! command -v cargo >/dev/null; then
  echo "test-download-binary.sh needs cargo: it compares the version download-binary.sh reads from Cargo.toml with the one cargo metadata reports. Install cargo and run it again." >&2
  exit 1
fi

suite_scratch_root="$(mktemp -d)"
trap 'rm -rf -- "$suite_scratch_root"' EXIT
export TMPDIR="$suite_scratch_root"

failures=0

pass() { printf '  PASS: %s\n' "$1"; }
fail() { printf '  FAIL: %s\n' "$1"; failures=$((failures + 1)); }

assert_contains() {
  local haystack_file="$1" needle="$2" description="$3"
  if grep -qF -- "$needle" "$haystack_file"; then
    pass "$description"
  else
    fail "$description (expected to find: $needle)"
    echo "    --- actual log ---"
    sed 's/^/    /' "$haystack_file"
    echo "    -------------------"
  fi
}

assert_not_contains() {
  local haystack_file="$1" needle="$2" description="$3"
  if grep -qF -- "$needle" "$haystack_file"; then
    fail "$description (did not expect to find: $needle)"
  else
    pass "$description"
  fi
}

readonly ARCHIVE_NAME_BEFORE_V3="pg-migration-lint-x86_64-linux.tar.gz"

published_archive_name_of_release() {
  case "$1" in
    v[012].*) printf '%s\n' "$ARCHIVE_NAME_BEFORE_V3" ;;
    *) printf 'pg-migration-lint-%s-x86_64-unknown-linux-musl.tar.gz\n' "${1#v}" ;;
  esac
}

# One entry of a `gh api repos/<repo>/releases` response. The kind is
# `published` (the default: a full release with the binary and its
# checksum), `draft`, `prerelease`, `no-binary` (published, but no assets
# uploaded yet), `no-checksum` (the binary is uploaded, its .sha256 not
# yet, or never, as on releases before v2.16.0), `checksum-only` (the
# .sha256 is uploaded, the binary is not) or `with-bridge-checksum` (a full
# release that also has the .sha256 of the bridge JAR, as from v3.0.0 on).
# The archive has the name of the release's version, or the name given as
# the third argument.
release_entry() {
  local tag="$1" kind="${2:-published}" archive="${3:-$(published_archive_name_of_release "$1")}"
  local draft=false prerelease=false
  local assets='[{"name": "liquibase-bridge.jar"}, {"name": "'"$archive"'"}, {"name": "'"$archive"'.sha256"}]'
  case "$kind" in
    published) ;;
    draft) draft=true ;;
    prerelease) prerelease=true ;;
    no-binary) assets='[]' ;;
    no-checksum) assets='[{"name": "liquibase-bridge.jar"}, {"name": "'"$archive"'"}]' ;;
    with-bridge-checksum) assets='[{"name": "liquibase-bridge.jar"}, {"name": "liquibase-bridge.jar.sha256"}, {"name": "'"$archive"'"}, {"name": "'"$archive"'.sha256"}]' ;;
    checksum-only) assets='[{"name": "liquibase-bridge.jar"}, {"name": "'"$archive"'.sha256"}]' ;;
    *) echo "release_entry: unknown kind: $kind" >&2; exit 99 ;;
  esac
  printf '{"tag_name": "%s", "draft": %s, "prerelease": %s, "assets": %s}' \
    "$tag" "$draft" "$prerelease" "$assets"
}

# Prints the JSON array of the given release_entry outputs, in the order
# given (the API's order).
releases_response() {
  (IFS=,; printf '[%s]\n' "$*")
}

# Prints a Cargo.toml whose package has the given version. The other
# `version` keys, of the workspace and of dependencies, name versions that no
# scenario may install.
manifest_with_package_version() {
  cat <<MANIFEST
[workspace.package]
version = "7.0.0"

[package]
name = "pg-migration-lint"
version = "$1"
edition = "2024"

[dependencies]
clap = { version = "8.0.0", features = ["derive"] }

[dependencies.serde]
version = "9.0.0"
MANIFEST
}

# Runs download-binary.sh once, in a fresh sandbox, with the given
# ACTION_REF, GH_STUB_SHA256_MODE and, optionally, RUNNER_OS / RUNNER_ARCH
# (default Linux / X64; an empty value leaves that variable unset) and a
# GH_STUB_RELEASES_RESPONSE for `gh api` to answer with. A caller can also
# prefix the call with SCENARIO_TARBALL_MODE (GH_STUB_TARBALL_MODE),
# SCENARIO_RELEASE_VIEW_ERROR (GH_STUB_RELEASE_VIEW_ERROR) or SCENARIO_PATH
# (the whole PATH, instead of the stub directory in front of the caller's
# PATH) or SCENARIO_VERSION (BINARY_VERSION, the action's `version` input;
# empty without it, as action.yml passes an input that is not set) or
# SCENARIO_STALE_BINARY (any value: the install directory already holds an
# executable binary, with the contents `stale-binary-contents`, and a file
# named `leftover`) or SCENARIO_BRIDGE (INSTALL_BRIDGE, the action's `bridge`
# input; empty without it) or SCENARIO_JAR_MODE (GH_STUB_JAR_MODE) or
# SCENARIO_JAR_SHA256_MODE (GH_STUB_JAR_SHA256_MODE) or
# SCENARIO_ARCHIVE_NAME (GH_STUB_ARCHIVE_NAME) or SCENARIO_STALE_JAR
# (any value: the bridge directory already holds a JAR, with the contents
# `stale-jar-contents`) or SCENARIO_WITHOUT_GITHUB_ENV (any value:
# GITHUB_ENV is unset).
#
# The script runs from a copy in the sandbox that stands in for the action's
# checkout, so the Cargo.toml it reads its own version from is the
# scenario's: by default one whose package version is 2.17.0. Prefix the
# call with SCENARIO_ACTION_VERSION for another package version, or with
# SCENARIO_ACTION_MANIFEST for a manifest file to copy instead (`absent`:
# the checkout has no Cargo.toml). The checkout has no release-checksums.txt
# unless the call is prefixed with SCENARIO_CHECKSUMS, the file to copy
# there (`directory`: a directory of that name instead; `dangling-symlink`:
# a symbolic link of that name to a file that does not exist). The script is
# started the way action.yml
# starts it, through $GITHUB_ACTION_PATH, from a working directory outside
# the checkout.
#
# Leaves behind (as globals for the caller to inspect):
#   SANDBOX        sandbox root for this run
#   GH_LOG         path to this run's gh-invocation log
#   INSTALL_DIR    where download-binary.sh should have installed the binary
#   BRIDGE_JAR     where download-binary.sh should have installed the JAR
#   GITHUB_PATH_FILE  path standing in for the runner's $GITHUB_PATH
#   GITHUB_ENV_FILE   path standing in for the runner's $GITHUB_ENV
#   RUN_EXIT       exit code of download-binary.sh
run_scenario() {
  local ref="$1" sha256_mode="$2" runner_os="${3-Linux}" runner_arch="${4-X64}" releases_response="${5-}"

  SANDBOX="$(mktemp -d)"
  GH_LOG="$SANDBOX/gh-invocations.log"
  : > "$GH_LOG"
  GITHUB_PATH_FILE="$SANDBOX/github-path"
  : > "$GITHUB_PATH_FILE"
  GITHUB_ENV_FILE="$SANDBOX/github-env"
  : > "$GITHUB_ENV_FILE"
  INSTALL_DIR="$SANDBOX/runner-temp/pg-migration-lint-bin"
  BRIDGE_JAR="$SANDBOX/runner-temp/pg-migration-lint-bridge/liquibase-bridge.jar"

  local stub_bin_dir="$SANDBOX/bin"
  mkdir -p "$stub_bin_dir"
  ln -sf "$gh_stub" "$stub_bin_dir/gh"

  local action_checkout="$SANDBOX/action"
  mkdir -p "$action_checkout/scripts"
  cp "$download_binary" "$action_checkout/scripts/download-binary.sh"
  cp "$release_checksums_library" "$action_checkout/scripts/release-checksums.sh"
  case "${SCENARIO_CHECKSUMS-}" in
    "") ;;
    directory) mkdir "$action_checkout/release-checksums.txt" ;;
    dangling-symlink) ln -s "no-such-file" "$action_checkout/release-checksums.txt" ;;
    *) cp "$SCENARIO_CHECKSUMS" "$action_checkout/release-checksums.txt" ;;
  esac
  case "${SCENARIO_ACTION_MANIFEST-}" in
    absent) ;;
    "") manifest_with_package_version "${SCENARIO_ACTION_VERSION-2.17.0}" > "$action_checkout/Cargo.toml" ;;
    *) cp "$SCENARIO_ACTION_MANIFEST" "$action_checkout/Cargo.toml" ;;
  esac

  if [[ -n "${SCENARIO_STALE_BINARY-}" ]]; then
    mkdir -p "$INSTALL_DIR"
    printf 'stale-binary-contents' > "$INSTALL_DIR/pg-migration-lint"
    chmod +x "$INSTALL_DIR/pg-migration-lint"
    : > "$INSTALL_DIR/leftover"
  fi

  if [[ -n "${SCENARIO_STALE_JAR-}" ]]; then
    mkdir -p "$(dirname "$BRIDGE_JAR")"
    printf 'stale-jar-contents' > "$BRIDGE_JAR"
  fi

  local consumer_workspace="$SANDBOX/workspace"
  mkdir -p "$consumer_workspace"

  set +e
  (
  cd "$consumer_workspace"
  # The child shell expands GITHUB_ACTION_PATH, as the action's run step does.
  # shellcheck disable=SC2016
  PATH="${SCENARIO_PATH:-$stub_bin_dir:$PATH}" \
    GITHUB_ACTION_PATH="$action_checkout" \
    GH_STUB_LOG="$GH_LOG" \
    GH_STUB_KNOWN_TAGS="v2.15.0 v2.16.0 v2.16.2 v2.17.0 v3.0.0 v3.0.1 v3.0.2 v3.1.2 v3.2.0 v9.9.9" \
    GH_STUB_SHA256_MODE="$sha256_mode" \
    ACTION_REPOSITORY="test-owner/test-repo" \
    ACTION_REF="$ref" \
    BINARY_VERSION="${SCENARIO_VERSION-}" \
    INSTALL_BRIDGE="${SCENARIO_BRIDGE-}" \
    GITHUB_ENV="$GITHUB_ENV_FILE" \
    GH_TOKEN="fake-token-for-test" \
    GITHUB_PATH="$GITHUB_PATH_FILE" \
    RUNNER_TEMP="$SANDBOX/runner-temp" \
    env -u RUNNER_OS -u RUNNER_ARCH -u GH_STUB_RELEASES_RESPONSE \
    -u GH_STUB_TARBALL_MODE -u GH_STUB_RELEASE_VIEW_ERROR \
    -u GH_STUB_JAR_MODE -u GH_STUB_JAR_SHA256_MODE -u GH_STUB_ARCHIVE_NAME \
    ${SCENARIO_ARCHIVE_NAME:+"GH_STUB_ARCHIVE_NAME=$SCENARIO_ARCHIVE_NAME"} \
    ${SCENARIO_WITHOUT_GITHUB_ENV:+-u GITHUB_ENV} \
    ${SCENARIO_JAR_MODE:+"GH_STUB_JAR_MODE=$SCENARIO_JAR_MODE"} \
    ${SCENARIO_JAR_SHA256_MODE:+"GH_STUB_JAR_SHA256_MODE=$SCENARIO_JAR_SHA256_MODE"} \
    ${runner_os:+"RUNNER_OS=$runner_os"} \
    ${runner_arch:+"RUNNER_ARCH=$runner_arch"} \
    ${releases_response:+"GH_STUB_RELEASES_RESPONSE=$releases_response"} \
    ${SCENARIO_TARBALL_MODE:+"GH_STUB_TARBALL_MODE=$SCENARIO_TARBALL_MODE"} \
    ${SCENARIO_RELEASE_VIEW_ERROR:+"GH_STUB_RELEASE_VIEW_ERROR=$SCENARIO_RELEASE_VIEW_ERROR"} \
    "$BASH" -c '"$GITHUB_ACTION_PATH/scripts/download-binary.sh"' > "$SANDBOX/stdout.log" 2>"$SANDBOX/stderr.log"
  )
  RUN_EXIT=$?
  set -e
}

assert_stopped_before_any_gh_call() {
  if [[ "$RUN_EXIT" -ne 0 ]]; then
    pass "script exits non-zero"
  else
    fail "script exits non-zero (got $RUN_EXIT)"
  fi

  if [[ -s "$GH_LOG" ]]; then
    fail "makes no gh call"
    sed 's/^/    gh log: /' "$GH_LOG"
  else
    pass "makes no gh call"
  fi

  if [[ -e "$INSTALL_DIR/pg-migration-lint" ]]; then
    fail "does not install the binary (found $INSTALL_DIR/pg-migration-lint)"
  else
    pass "does not install the binary"
  fi

  assert_not_contains "$GITHUB_PATH_FILE" "$INSTALL_DIR" \
    "does not add the install directory to \$GITHUB_PATH"
}

assert_failed_without_installing() {
  if [[ "$RUN_EXIT" -ne 0 ]]; then
    pass "script exits non-zero"
  else
    fail "script exits non-zero (got $RUN_EXIT)"
  fi

  if [[ -e "$INSTALL_DIR/pg-migration-lint" ]]; then
    fail "does not install the binary (found $INSTALL_DIR/pg-migration-lint)"
  else
    pass "does not install the binary"
  fi

  assert_not_contains "$GITHUB_PATH_FILE" "$INSTALL_DIR" \
    "does not add the install directory to \$GITHUB_PATH"
}

assert_installed_from_release_list() {
  local expected_tag="$1"

  if [[ "$RUN_EXIT" -eq 0 ]]; then
    pass "script exits 0"
  else
    fail "script exits 0 (got $RUN_EXIT)"
    sed 's/^/    stderr: /' "$SANDBOX/stderr.log"
  fi

  assert_contains "$GH_LOG" "gh api repos/test-owner/test-repo/releases?per_page=100 --paginate --jq" \
    "lists every page of the repo's releases"
  assert_contains "$GH_LOG" "gh release view $expected_tag --repo test-owner/test-repo --json assets" \
    "reads the asset list of $expected_tag"
  assert_contains "$GH_LOG" "gh release download $expected_tag --repo test-owner/test-repo --pattern $(published_archive_name_of_release "$expected_tag") --dir $INSTALL_DIR --clobber" \
    "downloads $expected_tag"
  assert_contains "$GH_LOG" "gh release download $expected_tag --repo test-owner/test-repo --pattern $(published_archive_name_of_release "$expected_tag").sha256 --dir $INSTALL_DIR --clobber" \
    "downloads the .sha256 of $expected_tag"

  if [[ -x "$INSTALL_DIR/pg-migration-lint" ]]; then
    pass "extracted binary exists and is executable"
  else
    fail "extracted binary exists and is executable (not found or not +x at $INSTALL_DIR/pg-migration-lint)"
  fi

  assert_contains "$GITHUB_PATH_FILE" "$INSTALL_DIR" \
    "adds the install directory to \$GITHUB_PATH"
}

assert_resolved_major_ref_to() {
  assert_installed_from_release_list "$1"
  assert_not_contains "$SANDBOX/stderr.log" "::notice::" \
    "does not announce a fallback to the newest release"
}

assert_installed_without_listing_releases() {
  local expected_tag="$1"

  if [[ "$RUN_EXIT" -eq 0 ]]; then
    pass "script exits 0"
  else
    fail "script exits 0 (got $RUN_EXIT)"
    sed 's/^/    stderr: /' "$SANDBOX/stderr.log"
  fi

  assert_not_contains "$GH_LOG" "gh api" \
    "does not list releases"
  assert_contains "$GH_LOG" "gh release view $expected_tag --repo test-owner/test-repo --json assets" \
    "reads the asset list of $expected_tag"
  assert_contains "$GH_LOG" "gh release download $expected_tag --repo test-owner/test-repo --pattern $(published_archive_name_of_release "$expected_tag") --dir $INSTALL_DIR --clobber" \
    "downloads $expected_tag"
  assert_contains "$GH_LOG" "gh release download $expected_tag --repo test-owner/test-repo --pattern $(published_archive_name_of_release "$expected_tag").sha256 --dir $INSTALL_DIR --clobber" \
    "downloads the .sha256 of $expected_tag"

  if [[ "$(grep -c '^gh release download' "$GH_LOG")" -eq 2 ]]; then
    pass "downloads from no other release"
  else
    fail "downloads from no other release"
    sed 's/^/    gh log: /' "$GH_LOG"
  fi

  if [[ -x "$INSTALL_DIR/pg-migration-lint" ]]; then
    pass "extracted binary exists and is executable"
  else
    fail "extracted binary exists and is executable (not found or not +x at $INSTALL_DIR/pg-migration-lint)"
  fi

  assert_contains "$GITHUB_PATH_FILE" "$INSTALL_DIR" \
    "adds the install directory to \$GITHUB_PATH"
}

assert_installed_exactly() {
  assert_installed_without_listing_releases "$1"
  assert_not_contains "$SANDBOX/stderr.log" "::notice::" \
    "prints no notice"
}

assert_installed_release_named_by_manifest_of_commit() {
  local commit_sha="$1" expected_tag="$2"

  assert_installed_without_listing_releases "$expected_tag"
  assert_contains "$SANDBOX/stderr.log" "pg-migration-lint: the Cargo.toml of the action at commit $commit_sha names release $expected_tag, which this run looks up." \
    "says in the log which release the commit names"
  assert_not_contains "$SANDBOX/stderr.log" "::notice::" \
    "prints no notice for a full commit SHA"
}

assert_installed_release_named_by_manifest_with_notice() {
  local ref="$1" expected_tag="$2"

  assert_installed_without_listing_releases "$expected_tag"
  assert_contains "$SANDBOX/stderr.log" "::notice::pg-migration-lint: the action ref '$ref' resolves to the release that the Cargo.toml at that ref names, $expected_tag, which this run looks up: not a build of the ref, and no newer release." \
    "prints a notice naming the release and saying it is no build of the ref"
  assert_contains "$SANDBOX/stderr.log" "or set the action's 'version' input" \
    "the notice says the version input chooses another release"
}

assert_no_bridge_jar_handed_over() {
  if [[ -e "$BRIDGE_JAR" ]]; then
    fail "leaves no bridge JAR behind (found $BRIDGE_JAR)"
  else
    pass "leaves no bridge JAR behind"
  fi

  if [[ -s "$GITHUB_ENV_FILE" ]]; then
    fail "writes nothing to \$GITHUB_ENV"
    sed 's/^/    GITHUB_ENV: /' "$GITHUB_ENV_FILE"
  else
    pass "writes nothing to \$GITHUB_ENV"
  fi
}

assert_bridge_jar_installed_from() {
  local expected_tag="$1"

  if [[ "$RUN_EXIT" -eq 0 ]]; then
    pass "script exits 0"
  else
    fail "script exits 0 (got $RUN_EXIT)"
    sed 's/^/    stderr: /' "$SANDBOX/stderr.log"
  fi

  assert_contains "$GH_LOG" "gh release download $expected_tag --repo test-owner/test-repo --pattern liquibase-bridge.jar --dir $(dirname "$BRIDGE_JAR") --clobber" \
    "downloads the bridge JAR of $expected_tag"
  assert_contains "$GH_LOG" "gh release download $expected_tag --repo test-owner/test-repo --pattern liquibase-bridge.jar.sha256 --dir $(dirname "$BRIDGE_JAR") --clobber" \
    "downloads the .sha256 of the bridge JAR of $expected_tag"
  assert_contains "$GH_LOG" "gh release download $expected_tag --repo test-owner/test-repo --pattern $(published_archive_name_of_release "$expected_tag") --dir $INSTALL_DIR --clobber" \
    "downloads the binary of the same release, $expected_tag"

  if [[ "$(grep -c '^gh release download' "$GH_LOG")" -eq 4 && "$(grep -c "^gh release download $expected_tag " "$GH_LOG")" -eq 4 ]]; then
    pass "downloads four assets, all from $expected_tag"
  else
    fail "downloads four assets, all from $expected_tag"
    sed 's/^/    gh log: /' "$GH_LOG"
  fi

  if [[ -f "$BRIDGE_JAR" && "$(cat "$BRIDGE_JAR")" == "fake-jar-contents" ]]; then
    pass "the bridge JAR of the release is installed"
  else
    fail "the bridge JAR of the release is installed (not found, or other contents, at $BRIDGE_JAR)"
  fi

  if [[ "$(cat "$GITHUB_ENV_FILE")" == "PG_MIGRATION_LINT_BRIDGE_JAR=$BRIDGE_JAR" ]]; then
    pass "writes the JAR's path to \$GITHUB_ENV as PG_MIGRATION_LINT_BRIDGE_JAR, and nothing else"
  else
    fail "writes the JAR's path to \$GITHUB_ENV as PG_MIGRATION_LINT_BRIDGE_JAR, and nothing else"
    sed 's/^/    GITHUB_ENV: /' "$GITHUB_ENV_FILE"
  fi

  if [[ -x "$INSTALL_DIR/pg-migration-lint" ]]; then
    pass "extracted binary exists and is executable"
  else
    fail "extracted binary exists and is executable (not found or not +x at $INSTALL_DIR/pg-migration-lint)"
  fi

  assert_contains "$GITHUB_PATH_FILE" "$INSTALL_DIR" \
    "adds the install directory to \$GITHUB_PATH"
}

# Prints a new directory holding links to the named tools and nothing else,
# for use as a PATH that lacks some tool.
directory_with_only() {
  local dir tool
  dir="$(mktemp -d)"
  for tool in "$@"; do
    ln -s "$(command -v "$tool")" "$dir/$tool"
  done
  printf '%s\n' "$dir"
}

echo "Scenario A: ACTION_REF is itself an existing release tag (v2.15.0); no .sha256 asset listed (old release)"
run_scenario "v2.15.0" "unlisted"

assert_contains "$GH_LOG" "gh release view v2.15.0 --repo test-owner/test-repo --json assets" \
  "reads the asset list of the pinned release tag"
assert_not_contains "$GH_LOG" "gh api" \
  "does not list releases when the pinned ref is an exact release tag"
assert_contains "$SANDBOX/stderr.log" "release v2.15.0 of test-owner/test-repo has no pg-migration-lint-x86_64-linux.tar.gz.sha256 asset, so pg-migration-lint-x86_64-linux.tar.gz cannot be verified. Refusing to install without verification." \
  "says the release cannot be verified"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

echo
echo "Scenario B: ACTION_REF is a branch (main) whose Cargo.toml says 2.16.2; installs v2.16.2, with a notice, though newer releases exist"
SCENARIO_ACTION_VERSION="2.16.2" run_scenario "main" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v2.16.2)" \
  "$(release_entry v9.9.9)" \
  "$(release_entry v2.17.0)" \
  "$(release_entry v2.15.0 no-checksum)")"

assert_installed_release_named_by_manifest_with_notice "main" "v2.16.2"
assert_not_contains "$GH_LOG" "gh release view main" \
  "does not look the branch name up as a release"
assert_not_contains "$GH_LOG" "v2.17.0" \
  "does not touch the newer release of the same major"
assert_not_contains "$GH_LOG" "v9.9.9" \
  "does not touch the release of a newer major"

echo
echo "Scenario C: Linux x86_64 runner (ubuntu-latest); .sha256 asset present and matches (normal case going forward)"
run_scenario "v2.15.0" "match" "Linux" "X64"

if [[ "$RUN_EXIT" -eq 0 ]]; then
  pass "script exits 0"
else
  fail "script exits 0 (got $RUN_EXIT)"
  sed 's/^/    stderr: /' "$SANDBOX/stderr.log"
fi

assert_not_contains "$SANDBOX/stderr.log" "supports only Linux x86_64" \
  "does not reject the runner"
assert_contains "$GH_LOG" "gh release download v2.15.0 --repo test-owner/test-repo --pattern pg-migration-lint-x86_64-linux.tar.gz.sha256 --dir $INSTALL_DIR --clobber" \
  "invokes gh release download for the .sha256 asset"
assert_not_contains "$SANDBOX/stderr.log" "cannot be verified" \
  "does not complain about a missing checksum when one was verified"
assert_not_contains "$GH_LOG" "gh api" \
  "does not list releases when the pinned ref is an exact release tag"
assert_contains "$GH_LOG" "gh release download v2.15.0 --repo test-owner/test-repo --pattern pg-migration-lint-x86_64-linux.tar.gz --dir $INSTALL_DIR --clobber" \
  "downloads exactly the pinned release"

if [[ -x "$INSTALL_DIR/pg-migration-lint" ]]; then
  pass "extracted binary exists and is executable"
else
  fail "extracted binary exists and is executable (not found or not +x at $INSTALL_DIR/pg-migration-lint)"
fi

assert_contains "$GITHUB_PATH_FILE" "$INSTALL_DIR" \
  "adds the install directory to \$GITHUB_PATH"

echo
echo "Scenario D: .sha256 asset present but does not match (tampered/corrupted download)"
run_scenario "v2.15.0" "mismatch"

if [[ "$RUN_EXIT" -ne 0 ]]; then
  pass "script exits non-zero"
else
  fail "script exits non-zero (got $RUN_EXIT)"
fi

assert_contains "$SANDBOX/stderr.log" "checksum verification failed" \
  "prints a clear checksum verification failure error"

if [[ -e "$INSTALL_DIR/pg-migration-lint" ]]; then
  fail "does not extract the binary when checksum verification fails (found $INSTALL_DIR/pg-migration-lint)"
else
  pass "does not extract the binary when checksum verification fails"
fi

assert_not_contains "$GITHUB_PATH_FILE" "$INSTALL_DIR" \
  "does not add the install directory to \$GITHUB_PATH when verification fails"

echo
echo "Scenario E: macOS runner"
run_scenario "v2.15.0" "match" "macOS" "X64"

assert_contains "$SANDBOX/stderr.log" "supports only Linux x86_64 runners (got RUNNER_OS=macOS, RUNNER_ARCH=X64)" \
  "names the supported platform and the runner's own"
assert_stopped_before_any_gh_call

echo
echo "Scenario F: Windows runner"
run_scenario "v2.15.0" "match" "Windows" "X64"

assert_contains "$SANDBOX/stderr.log" "supports only Linux x86_64 runners (got RUNNER_OS=Windows, RUNNER_ARCH=X64)" \
  "names the supported platform and the runner's own"
assert_stopped_before_any_gh_call

echo
echo "Scenario G: Linux ARM64 runner"
run_scenario "v2.15.0" "match" "Linux" "ARM64"

assert_contains "$SANDBOX/stderr.log" "supports only Linux x86_64 runners (got RUNNER_OS=Linux, RUNNER_ARCH=ARM64)" \
  "names the supported platform and the runner's own"
assert_stopped_before_any_gh_call

echo
echo "Scenario H: RUNNER_OS and RUNNER_ARCH unset (run outside a runner)"
run_scenario "v2.15.0" "match" "" ""

assert_contains "$SANDBOX/stderr.log" "RUNNER_OS is required" \
  "says RUNNER_OS must be set"
assert_stopped_before_any_gh_call

echo
echo "Scenario I: RUNNER_OS is Linux but RUNNER_ARCH is unset"
run_scenario "v2.15.0" "match" "Linux" ""

assert_contains "$SANDBOX/stderr.log" "RUNNER_ARCH is required" \
  "says RUNNER_ARCH must be set"
assert_stopped_before_any_gh_call

echo
echo "Scenario J: ACTION_REF is a major-version tag (v2); resolves to the newest v2.x.y by version order, not text order"
run_scenario "v2" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v2.10.0)" \
  "$(release_entry v2.16.2)" \
  "$(release_entry v2.9.0)")"

assert_resolved_major_ref_to "v2.16.2"

echo
echo "Scenario K: ACTION_REF is v2 and newer v3.x / v20.x releases exist"
run_scenario "v2" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v20.0.0)" \
  "$(release_entry v3.0.0)" \
  "$(release_entry v2.16.2)" \
  "$(release_entry v2.15.0)")"

assert_resolved_major_ref_to "v2.16.2"
assert_not_contains "$GH_LOG" "gh release download v3.0.0" \
  "does not download a newer major (v3.0.0)"
assert_not_contains "$GH_LOG" "gh release download v20.0.0" \
  "does not download v20.0.0, whose tag merely starts with v2"

echo
echo "Scenario L: ACTION_REF is v2; newer v2.x releases are a draft, a prerelease, or have no binary uploaded yet"
run_scenario "v2" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v2.19.0 draft)" \
  "$(release_entry v2.18.0 prerelease)" \
  "$(release_entry v2.17.0 no-binary)" \
  "$(release_entry v2.16.2)")"

assert_resolved_major_ref_to "v2.16.2"

echo
echo "Scenario M: ACTION_REF is v4 and no v4.x.y release exists"
run_scenario "v4" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v4.0.0 draft)" \
  "$(release_entry v3.0.0)" \
  "$(release_entry v2.16.2)")"

if [[ "$RUN_EXIT" -ne 0 ]]; then
  pass "script exits non-zero"
else
  fail "script exits non-zero (got $RUN_EXIT)"
fi

assert_contains "$SANDBOX/stderr.log" "ERROR: test-owner/test-repo has no published v4.x.y release (drafts and prereleases do not count). Pin the action to an existing release tag instead." \
  "says no release matches the major version"
assert_not_contains "$SANDBOX/stderr.log" "::notice::" \
  "does not fall back to the newest release of another major"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"

if [[ -e "$INSTALL_DIR/pg-migration-lint" ]]; then
  fail "does not install the binary (found $INSTALL_DIR/pg-migration-lint)"
else
  pass "does not install the binary"
fi

assert_not_contains "$GITHUB_PATH_FILE" "$INSTALL_DIR" \
  "does not add the install directory to \$GITHUB_PATH"

echo
echo "Scenario N: ACTION_REF is v2 and listing the releases fails (API error)"
run_scenario "v2" "match" "Linux" "X64" "HTTP 502: Bad Gateway"

if [[ "$RUN_EXIT" -ne 0 ]]; then
  pass "script exits non-zero"
else
  fail "script exits non-zero (got $RUN_EXIT)"
fi

assert_contains "$SANDBOX/stderr.log" "could not list the releases of test-owner/test-repo to resolve v2" \
  "says the release listing failed"
assert_not_contains "$SANDBOX/stderr.log" "::notice::" \
  "does not fall back to the newest release of another major"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"

echo
echo "Scenario O: ACTION_REF is v2; the newest v2.x release has its binary uploaded but not its .sha256 yet"
run_scenario "v2" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v2.17.0 no-checksum)" \
  "$(release_entry v2.16.2)")"

assert_resolved_major_ref_to "v2.16.2"
assert_not_contains "$GH_LOG" "gh release download v2.17.0" \
  "does not download the release whose checksum is not uploaded yet"

echo
echo "Scenario P: ACTION_REF is shaped like a release tag (v2.99.0) but no such release exists"
run_scenario "v2.99.0" "match"

assert_contains "$SANDBOX/stderr.log" "could not look up release v2.99.0 of test-owner/test-repo" \
  "says the pinned release could not be looked up"
assert_contains "$SANDBOX/stderr.log" "gh reported: release not found" \
  "includes gh's own error"
assert_not_contains "$GH_LOG" "gh api" \
  "does not list releases to find another one"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

echo
echo "Scenario Q: ACTION_REF is an existing release tag (v2.15.0) but looking it up fails (rate limit)"
SCENARIO_RELEASE_VIEW_ERROR="HTTP 403: API rate limit exceeded" run_scenario "v2.15.0" "match"

assert_contains "$SANDBOX/stderr.log" "could not look up release v2.15.0 of test-owner/test-repo" \
  "says the pinned release could not be looked up"
assert_contains "$SANDBOX/stderr.log" "gh reported: HTTP 403: API rate limit exceeded" \
  "includes gh's own error"
assert_not_contains "$GH_LOG" "gh api" \
  "does not list releases to find another one"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

echo
echo "Scenario R: .sha256 asset is listed but downloading it fails"
run_scenario "v2.16.2" "download-fails"

assert_contains "$GH_LOG" "gh release download v2.16.2 --repo test-owner/test-repo --pattern pg-migration-lint-x86_64-linux.tar.gz.sha256 --dir $INSTALL_DIR --clobber" \
  "tries to download the .sha256 asset"
assert_contains "$SANDBOX/stderr.log" "lists pg-migration-lint-x86_64-linux.tar.gz.sha256 but it could not be downloaded" \
  "says the listed checksum could not be downloaded"
assert_not_contains "$SANDBOX/stderr.log" "has no pg-migration-lint-x86_64-linux.tar.gz.sha256 asset" \
  "does not take the failed download for a release without a checksum"
assert_failed_without_installing

echo
echo "Scenario S: no .sha256 asset listed on a release that should have one (v2.17.0)"
run_scenario "v2.17.0" "unlisted"

assert_contains "$SANDBOX/stderr.log" "release v2.17.0 of test-owner/test-repo has no pg-migration-lint-x86_64-linux.tar.gz.sha256 asset, so pg-migration-lint-x86_64-linux.tar.gz cannot be verified. Refusing to install without verification." \
  "says the release cannot be verified"
assert_contains "$SANDBOX/stderr.log" "if v2.17.0 was just released, run the job again, otherwise pin the action to a release that has the asset" \
  "says what to do about it"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

echo
echo "Scenario T: ACTION_REF is a commit SHA whose Cargo.toml says 2.17.0; v2.17.0 has no .sha256 yet and an older release has both assets"
run_scenario "177bf30c259b67837a30ce9d0ac741df6f763d6b" "unlisted" "Linux" "X64" "$(releases_response \
  "$(release_entry v2.17.0 no-checksum)" \
  "$(release_entry v2.16.2)")"

assert_contains "$SANDBOX/stderr.log" "release v2.17.0 of test-owner/test-repo has no pg-migration-lint-x86_64-linux.tar.gz.sha256 asset, so pg-migration-lint-x86_64-linux.tar.gz cannot be verified. Refusing to install without verification." \
  "says the release cannot be verified"
assert_contains "$SANDBOX/stderr.log" "if v2.17.0 was just released, run the job again, otherwise set the action's 'version' input to a release that has the asset or pin the action to one" \
  "says to run the job again"
assert_not_contains "$GH_LOG" "gh api" \
  "does not list releases to find another one"
assert_not_contains "$GH_LOG" "v2.16.2" \
  "does not touch the older release"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

echo
echo "Scenario U: ACTION_REF is a branch and looking the release of its Cargo.toml up fails (API error)"
SCENARIO_RELEASE_VIEW_ERROR="HTTP 502: Bad Gateway" run_scenario "main" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v2.17.0)" \
  "$(release_entry v2.16.2)")"

assert_contains "$SANDBOX/stderr.log" "could not look up release v2.17.0 (the version in the Cargo.toml of the action at the ref 'main') of test-owner/test-repo" \
  "says which release could not be looked up and where its name comes from"
assert_contains "$SANDBOX/stderr.log" "gh reported: HTTP 502: Bad Gateway" \
  "shows gh's own error"
assert_not_contains "$GH_LOG" "gh api" \
  "does not list releases to find another one"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

echo
echo "Scenario V: ACTION_REF is a branch whose Cargo.toml says 2.17.0; v2.17.0 has no assets yet and an older release has both"
SCENARIO_TARBALL_MODE="unlisted" run_scenario "main" "unlisted" "Linux" "X64" "$(releases_response \
  "$(release_entry v2.17.0 no-binary)" \
  "$(release_entry v2.16.2)")"

assert_contains "$SANDBOX/stderr.log" "release v2.17.0 of test-owner/test-repo has no pg-migration-lint-x86_64-linux.tar.gz asset. A release gets its assets a few minutes after it is published: if v2.17.0 was just released, run the job again" \
  "says the release has no tarball yet and to run the job again"
assert_not_contains "$GH_LOG" "gh api" \
  "does not list releases to find another one"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

echo
echo "Scenario W: the tarball is listed but downloading it fails"
SCENARIO_TARBALL_MODE="download-fails" run_scenario "v2.16.2" "match"

assert_contains "$SANDBOX/stderr.log" "could not download pg-migration-lint-x86_64-linux.tar.gz from release v2.16.2 of test-owner/test-repo" \
  "says the tarball could not be downloaded"
assert_not_contains "$GH_LOG" "--pattern pg-migration-lint-x86_64-linux.tar.gz.sha256" \
  "does not go on to the .sha256 asset"
assert_failed_without_installing

echo
echo "Scenario X: ACTION_REF is an existing release tag whose tarball is not uploaded (yet)"
SCENARIO_TARBALL_MODE="unlisted" run_scenario "v2.17.0" "unlisted"

assert_contains "$SANDBOX/stderr.log" "release v2.17.0 of test-owner/test-repo has no pg-migration-lint-x86_64-linux.tar.gz asset" \
  "says the release has no tarball"
assert_not_contains "$GH_LOG" "gh api" \
  "does not list releases to find another one"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

echo
echo "Scenario Y: gh is not installed"
SCENARIO_PATH="$(directory_with_only env bash tar sha256sum)" run_scenario "v2.16.2" "match"

assert_contains "$SANDBOX/stderr.log" "ERROR: gh is not installed or not on PATH." \
  "names gh as the missing tool"
assert_stopped_before_any_gh_call

echo
echo "Scenario Z: sha256sum is not installed"
path_without_sha256sum="$(directory_with_only env bash tar)"
ln -s "$gh_stub" "$path_without_sha256sum/gh"
SCENARIO_PATH="$path_without_sha256sum" run_scenario "v2.16.2" "match"

assert_contains "$SANDBOX/stderr.log" "ERROR: sha256sum is not installed or not on PATH." \
  "names sha256sum as the missing tool"
assert_stopped_before_any_gh_call

readonly commit_sha_ref="177bf30c259b67837a30ce9d0ac741df6f763d6b"
releases_with_a_newer_one="$(releases_response \
  "$(release_entry v9.9.9)" \
  "$(release_entry v2.17.0)" \
  "$(release_entry v2.16.2)")"
readonly releases_with_a_newer_one

echo
echo "Scenario AA: ACTION_REF is a commit SHA and version is v2.16.2; newer releases exist"
SCENARIO_VERSION="v2.16.2" run_scenario "$commit_sha_ref" "match" "Linux" "X64" "$releases_with_a_newer_one"

assert_installed_exactly "v2.16.2"

echo
echo "Scenario AB: version is written without the leading v (2.16.2); ACTION_REF is a branch"
SCENARIO_VERSION="2.16.2" run_scenario "main" "match" "Linux" "X64" "$releases_with_a_newer_one"

assert_installed_exactly "v2.16.2"

echo
echo "Scenario AC: ACTION_REF is a major-version tag (v2) and version is an older v2 release"
SCENARIO_VERSION="v2.16.2" run_scenario "v2" "match" "Linux" "X64" "$releases_with_a_newer_one"

assert_installed_exactly "v2.16.2"

echo
echo "Scenario AD: ACTION_REF is an exact release tag (v2.15.0) and version names another release"
SCENARIO_VERSION="v2.17.0" run_scenario "v2.15.0" "match"

assert_installed_exactly "v2.17.0"

echo
echo "Scenario AE: version names a release that does not exist (v2.99.0); ACTION_REF is a commit SHA"
SCENARIO_VERSION="v2.99.0" run_scenario "$commit_sha_ref" "match" "Linux" "X64" "$releases_with_a_newer_one"

assert_contains "$SANDBOX/stderr.log" "could not look up release v2.99.0 (from the action's 'version' input, 'v2.99.0') of test-owner/test-repo" \
  "says the release named by the version input could not be looked up"
assert_not_contains "$GH_LOG" "gh api" \
  "does not list releases to find another one"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

echo
echo "Scenario AF: version names a release whose tarball is not uploaded (yet); ACTION_REF is a branch"
SCENARIO_VERSION="v2.17.0" SCENARIO_TARBALL_MODE="unlisted" run_scenario "main" "unlisted" "Linux" "X64" "$releases_with_a_newer_one"

assert_contains "$SANDBOX/stderr.log" "release v2.17.0 of test-owner/test-repo has no pg-migration-lint-x86_64-linux.tar.gz asset" \
  "says the release has no tarball"
assert_contains "$SANDBOX/stderr.log" "set the action's 'version' input to a release that has the asset" \
  "points at the version input, not at the action ref"
assert_not_contains "$GH_LOG" "gh api" \
  "does not list releases to find another one"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

echo
echo "Scenario AG: version is the oldest release the action can run (v2.16.0)"
SCENARIO_VERSION="v2.16.0" run_scenario "$commit_sha_ref" "match" "Linux" "X64" "$releases_with_a_newer_one"

assert_installed_exactly "v2.16.0"

for unsupported_version in "v2.15.0" "2.15.9" "v1.0.0" "v0.0.1"; do
  echo
  echo "Scenario AH: version is older than the oldest release the action can run ($unsupported_version)"
  SCENARIO_VERSION="$unsupported_version" run_scenario "$commit_sha_ref" "unlisted"

  assert_contains "$SANDBOX/stderr.log" "ERROR: the 'version' input of the pg-migration-lint action is $unsupported_version, but the action cannot run a release older than v2.16.0" \
    "says the version input is below the minimum"
  assert_stopped_before_any_gh_call
done

echo
echo "Scenario AI: version names a release whose .sha256 is not listed"
SCENARIO_VERSION="v2.17.0" run_scenario "$commit_sha_ref" "unlisted"

assert_contains "$SANDBOX/stderr.log" "so pg-migration-lint-x86_64-linux.tar.gz cannot be verified" \
  "says the release cannot be verified"
assert_contains "$SANDBOX/stderr.log" "otherwise set the action's 'version' input to a release that has the asset" \
  "points at the version input, not at the action ref"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

injection_marker="$(mktemp -d)/created-by-injected-command"
malformed_versions=(
  "v2"
  "latest"
  "2.16"
  "v2.16.2.1"
  "v2.16.2-rc.1"
  "V2.16.2"
  " v2.16.2"
  "v2.16.2 "
  "v2.16.x"
  "refs/tags/v2.16.2"
  "v2.16.2; touch $injection_marker"
  "\$(touch $injection_marker)"
  "\`touch $injection_marker\`"
  "v2.16.2 --repo other-owner/other-repo"
  "--help"
  $'v2.16.2\n::error::injected workflow command'
)
for malformed_version in "${malformed_versions[@]}"; do
  echo
  printf 'Scenario AJ: version is malformed (%q)\n' "$malformed_version"
  SCENARIO_VERSION="$malformed_version" run_scenario "$commit_sha_ref" "match" "Linux" "X64" "$releases_with_a_newer_one"

  assert_contains "$SANDBOX/stderr.log" "ERROR: the 'version' input of the pg-migration-lint action must be a release version such as v3.0.0 or 3.0.0" \
    "says what shape the version input must have"
  assert_stopped_before_any_gh_call

  if [[ -e "$injection_marker" ]]; then
    fail "runs nothing from the version value (found $injection_marker)"
  else
    pass "runs nothing from the version value"
  fi

  if grep -q '^::' "$SANDBOX/stderr.log" "$SANDBOX/stdout.log"; then
    fail "prints no line that starts a workflow command"
    sed 's/^/    stderr: /' "$SANDBOX/stderr.log"
  else
    pass "prints no line that starts a workflow command"
  fi
done

releases_of_three_majors="$(releases_response \
  "$(release_entry v4.0.0)" \
  "$(release_entry v3.0.2)" \
  "$(release_entry v3.0.0)" \
  "$(release_entry v30.1.0)" \
  "$(release_entry v2.17.0)")"
readonly releases_of_three_majors
releases_with_a_newer_v3_minor="$(releases_response \
  "$(release_entry v4.0.0)" \
  "$(release_entry v3.2.0)" \
  "$(release_entry v3.1.2)" \
  "$(release_entry v3.0.0)")"
readonly releases_with_a_newer_v3_minor

echo
echo "Scenario AK: ACTION_REF is a commit SHA whose Cargo.toml says 3.0.0; newer v3 and v4 releases exist"
SCENARIO_ACTION_VERSION="3.0.0" run_scenario "$commit_sha_ref" "match" "Linux" "X64" "$releases_of_three_majors"

assert_installed_release_named_by_manifest_of_commit "$commit_sha_ref" "v3.0.0"

echo
echo "Scenario AL: ACTION_REF is a commit SHA whose Cargo.toml says 2.17.0; the same releases exist"
SCENARIO_ACTION_VERSION="2.17.0" run_scenario "$commit_sha_ref" "match" "Linux" "X64" "$releases_of_three_majors"

assert_installed_release_named_by_manifest_of_commit "$commit_sha_ref" "v2.17.0"

echo
echo "Scenario AM: ACTION_REF is a commit SHA whose Cargo.toml says 5.0.0 and v5.0.0 is not released (yet)"
SCENARIO_ACTION_VERSION="5.0.0" run_scenario "$commit_sha_ref" "match" "Linux" "X64" "$releases_of_three_majors"

assert_contains "$SANDBOX/stderr.log" "ERROR: could not look up release v5.0.0 (the version in the Cargo.toml of the action at the ref '$commit_sha_ref') of test-owner/test-repo, so nothing was installed." \
  "says the release its Cargo.toml names could not be looked up"
assert_contains "$SANDBOX/stderr.log" "gh reported: release not found" \
  "includes gh's own error"
assert_contains "$SANDBOX/stderr.log" "A release is published shortly after its release commit is merged, and gets its assets a few minutes later: if the ref is the release commit of v5.0.0, or a commit soon after it, run the job again." \
  "says to run the job again when the release was just made"
assert_contains "$SANDBOX/stderr.log" "set the action's 'version' input to the release to install" \
  "says to set the version input"
assert_not_contains "$SANDBOX/stderr.log" "is installed" \
  "announces no installed release"
assert_not_contains "$GH_LOG" "gh api" \
  "does not list releases to find another one"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

echo
echo "Scenario BF: ACTION_REF is a commit SHA whose Cargo.toml says 3.1.2; v3.2.0 exists"
SCENARIO_ACTION_VERSION="3.1.2" run_scenario "$commit_sha_ref" "match" "Linux" "X64" "$releases_with_a_newer_v3_minor"

assert_installed_release_named_by_manifest_of_commit "$commit_sha_ref" "v3.1.2"
assert_not_contains "$GH_LOG" "v3.2.0" \
  "does not touch the newer release of the same major"

echo
echo "Scenario BG: ACTION_REF is a branch whose Cargo.toml says 3.1.2; v3.2.0 exists"
SCENARIO_ACTION_VERSION="3.1.2" run_scenario "release-please--branches--main" "match" "Linux" "X64" "$releases_with_a_newer_v3_minor"

assert_installed_release_named_by_manifest_with_notice "release-please--branches--main" "v3.1.2"
assert_not_contains "$GH_LOG" "v3.2.0" \
  "does not touch the newer release of the same major"

for ref_that_is_no_full_sha in "177bf30" "177BF30C259B67837A30CE9D0AC741DF6F763D6B" "refs/heads/main" "v3-beta"; do
  echo
  echo "Scenario BM: ACTION_REF is $ref_that_is_no_full_sha, no full commit SHA, and its Cargo.toml says 3.1.2; v3.2.0 exists"
  SCENARIO_ACTION_VERSION="3.1.2" run_scenario "$ref_that_is_no_full_sha" "match" "Linux" "X64" "$releases_with_a_newer_v3_minor"

  assert_installed_release_named_by_manifest_with_notice "$ref_that_is_no_full_sha" "v3.1.2"
done

echo
echo "Scenario BN: ACTION_REF is a SHA-256 commit SHA whose Cargo.toml says 3.1.2; v3.2.0 exists"
readonly sha256_commit_ref="177bf30c259b67837a30ce9d0ac741df6f763d6b177bf30c259b67837a30ce9d"
SCENARIO_ACTION_VERSION="3.1.2" run_scenario "$sha256_commit_ref" "match" "Linux" "X64" "$releases_with_a_newer_v3_minor"

assert_installed_release_named_by_manifest_of_commit "$sha256_commit_ref" "v3.1.2"

echo
echo "Scenario BO: ACTION_REF is v3; v3 releases exist but none has both assets yet"
run_scenario "v3" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v4.0.0)" \
  "$(release_entry v3.0.2 no-binary)" \
  "$(release_entry v3.0.0 no-checksum)" \
  "$(release_entry v2.17.0)")"

assert_contains "$SANDBOX/stderr.log" "ERROR: test-owner/test-repo has no published v3.x.y release with the assets the action needs (drafts and prereleases do not count). The newest, v3.0.2, needs both pg-migration-lint-3.0.2-x86_64-unknown-linux-musl.tar.gz and pg-migration-lint-3.0.2-x86_64-unknown-linux-musl.tar.gz.sha256 assets. A release gets its assets a few minutes after it is published: if v3.0.2 was just released, run the job again, otherwise pin the action to an existing release tag instead." \
  "says no v3 release has both assets, and names the ones the newest needs"
assert_not_contains "$GH_LOG" "gh release view" \
  "looks no release up"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

echo
echo "Scenario BH: ACTION_REF is a major-version tag (v3) at a commit whose Cargo.toml says 3.1.2; v3.2.0 exists"
SCENARIO_ACTION_VERSION="3.1.2" run_scenario "v3" "match" "Linux" "X64" "$releases_with_a_newer_v3_minor"

assert_resolved_major_ref_to "v3.2.0"

echo
echo "Scenario BI: ACTION_REF is a commit SHA whose Cargo.toml says 3.1.2 and version is v3.0.0"
SCENARIO_ACTION_VERSION="3.1.2" SCENARIO_VERSION="v3.0.0" run_scenario "$commit_sha_ref" "match" "Linux" "X64" "$releases_with_a_newer_v3_minor"

assert_installed_exactly "v3.0.0"

for version_below_minimum in "2.15.0" "2.15.9" "1.0.0" "0.0.1"; do
  echo
  echo "Scenario BJ: ACTION_REF is a commit SHA whose Cargo.toml says $version_below_minimum, older than the oldest release the action can run"
  SCENARIO_ACTION_VERSION="$version_below_minimum" run_scenario "$commit_sha_ref" "match" "Linux" "X64" "$releases_of_three_majors"

  assert_contains "$SANDBOX/stderr.log" "ERROR: the Cargo.toml of the action at the ref '$commit_sha_ref' names version $version_below_minimum, but the action cannot run a release older than v2.16.0" \
    "says the version of the Cargo.toml is below the minimum"
  assert_contains "$SANDBOX/stderr.log" "Set the action's 'version' input to v2.16.0 or newer" \
    "says to set the version input"
  assert_stopped_before_any_gh_call
done

echo
echo "Scenario BK: ACTION_REF is a commit SHA whose Cargo.toml says 2.16.0, the oldest release the action can run"
SCENARIO_ACTION_VERSION="2.16.0" run_scenario "$commit_sha_ref" "match" "Linux" "X64" "$releases_of_three_majors"

assert_installed_release_named_by_manifest_of_commit "$commit_sha_ref" "v2.16.0"

echo
echo "Scenario AN: ACTION_REF is a commit SHA of the v5 action, no v5 release exists, and version is v3.0.0"
SCENARIO_ACTION_VERSION="5.0.0" SCENARIO_VERSION="v3.0.0" run_scenario "$commit_sha_ref" "match" "Linux" "X64" "$releases_of_three_majors"

assert_installed_exactly "v3.0.0"

echo
echo "Scenario AO: ACTION_REF is a commit SHA and the checkout has no Cargo.toml"
SCENARIO_ACTION_MANIFEST="absent" run_scenario "$commit_sha_ref" "match" "Linux" "X64" "$releases_of_three_majors"

assert_contains "$SANDBOX/stderr.log" "the action's own version could not be read from the Cargo.toml of its checkout" \
  "says the action's version is unknown"
assert_contains "$SANDBOX/stderr.log" "Set the action's 'version' input to the release to install" \
  "says to set the version input"
assert_stopped_before_any_gh_call

echo
echo "Scenario AP: ACTION_REF is a major-version tag (v3) and the checkout has no Cargo.toml"
SCENARIO_ACTION_MANIFEST="absent" run_scenario "v3" "match" "Linux" "X64" "$releases_of_three_majors"

assert_resolved_major_ref_to "v3.0.2"

echo
echo "Scenario AQ: ACTION_REF is a branch and the checkout holds this repository's own Cargo.toml"
SCENARIO_ACTION_MANIFEST="$repo_root/Cargo.toml" SCENARIO_RELEASE_VIEW_ERROR="release lookup is not part of this scenario" run_scenario "main" "match" "Linux" "X64" "[]"

release_read_by_script="$(sed -En 's/.*resolves to the release that the Cargo.toml at that ref names, (v[0-9.]+), which this run looks up.*/\1/p' "$SANDBOX/stderr.log")"
release_reported_by_cargo="v$(cargo metadata --no-deps --format-version 1 --manifest-path "$repo_root/Cargo.toml" \
  | jq -r '.packages[] | select(.name == "pg-migration-lint") | .version')"
if [[ -n "$release_read_by_script" && "$release_read_by_script" == "$release_reported_by_cargo" ]]; then
  pass "reads the version that cargo metadata reports from the repository's Cargo.toml"
else
  fail "reads the version that cargo metadata reports from the repository's Cargo.toml (script: '$release_read_by_script', cargo metadata: '$release_reported_by_cargo')"
  sed 's/^/    stderr: /' "$SANDBOX/stderr.log"
fi
assert_failed_without_installing

manifest_fixtures="$(mktemp -d)"
readonly manifest_fixtures

cat > "$manifest_fixtures/prerelease.toml" <<'MANIFEST'
[package]
name = "pg-migration-lint"
version = "3.1.0-rc.1"
MANIFEST

cat > "$manifest_fixtures/build-metadata.toml" <<'MANIFEST'
[package]
name = "pg-migration-lint"
version = "3.1.0+build.5" # set by the release tooling
MANIFEST

printf '[package] # the crate\r\nname = "pg-migration-lint"\r\nversion = "3.0.0"\r\n\r\n[dependencies]\r\n' \
  > "$manifest_fixtures/crlf.toml"

cat > "$manifest_fixtures/version-prefixed-key.toml" <<'MANIFEST'
[package]
name = "pg-migration-lint"
version-foo = "9.0.0"
version = "3.0.0"
MANIFEST

cat > "$manifest_fixtures/multi-line-array.toml" <<'MANIFEST'
[package]
name = "pg-migration-lint"
keywords = [
  "postgresql",
  "version = 9.0.0",
]
version = "3.0.0"
MANIFEST

cat > "$manifest_fixtures/multi-line-inline-table-in-another-table.toml" <<'MANIFEST'
[package]
name = "pg-migration-lint"
version = "3.0.0"

[dependencies]
octocrab = { version = "9.0.0", default-features = false, features = [
  "rustls",
] }
MANIFEST

cat > "$manifest_fixtures/version-key-twice.toml" <<'MANIFEST'
[package]
name = "pg-migration-lint"
version = "3.0.0"
version = "9.0.0"
MANIFEST

for manifest_of_v3 in \
  crlf \
  version-prefixed-key \
  multi-line-array \
  multi-line-inline-table-in-another-table \
  version-key-twice; do
  echo
  echo "Scenario AR: ACTION_REF is a commit SHA and the checkout's Cargo.toml is the $manifest_of_v3 one of a 3.0.0 package"
  SCENARIO_ACTION_MANIFEST="$manifest_fixtures/$manifest_of_v3.toml" run_scenario "$commit_sha_ref" "match" "Linux" "X64" "$releases_of_three_majors"

  assert_installed_release_named_by_manifest_of_commit "$commit_sha_ref" "v3.0.0"
done

for manifest_version_with_suffix in "prerelease:3.1.0-rc.1" "build-metadata:3.1.0+build.5"; do
  echo
  echo "Scenario BL: ACTION_REF is a commit SHA and the version in the checkout's Cargo.toml has a suffix (${manifest_version_with_suffix%%:*})"
  SCENARIO_ACTION_MANIFEST="$manifest_fixtures/${manifest_version_with_suffix%%:*}.toml" run_scenario "$commit_sha_ref" "match" "Linux" "X64" "$releases_of_three_majors"

  assert_contains "$SANDBOX/stderr.log" "ERROR: the Cargo.toml of the action at the ref '$commit_sha_ref' names version ${manifest_version_with_suffix#*:}, which is no release: a release is a plain X.Y.Z version, without a pre-release or build suffix." \
    "says the version of the Cargo.toml names no release"
  assert_contains "$SANDBOX/stderr.log" "Set the action's 'version' input to the release to install" \
    "says to set the version input"
  assert_stopped_before_any_gh_call
done

cat > "$manifest_fixtures/workspace-version-then-bin-table.toml" <<'MANIFEST'
[package]
name = "pg-migration-lint"
version.workspace = true

[[bin]]
name = "pg-migration-lint"
version = "3.0.0"
MANIFEST

cat > "$manifest_fixtures/workspace-version-then-commented-table.toml" <<'MANIFEST'
[package]
name = "pg-migration-lint"
version.workspace = true

[dependencies.serde] # serialization
version = "3.0.0"
MANIFEST

cat > "$manifest_fixtures/workspace-version-then-indented-table.toml" <<'MANIFEST'
[package]
name = "pg-migration-lint"
version.workspace = true

  [dependencies.serde]
  version = "3.0.0"
MANIFEST

cat > "$manifest_fixtures/package-table-of-another-name.toml" <<'MANIFEST'
[workspace.package]
version = "3.0.0"

[package.metadata.docs]
version = "3.0.0"

[package]
name = "pg-migration-lint"
MANIFEST

cat > "$manifest_fixtures/major-with-leading-zero.toml" <<'MANIFEST'
[package]
name = "pg-migration-lint"
version = "03.0.0"
MANIFEST

cat > "$manifest_fixtures/minor-with-leading-zero.toml" <<'MANIFEST'
[package]
name = "pg-migration-lint"
version = "3.00.0"
MANIFEST

cat > "$manifest_fixtures/patch-with-leading-zero.toml" <<'MANIFEST'
[package]
name = "pg-migration-lint"
version = "3.0.00"
MANIFEST

cat > "$manifest_fixtures/version-of-another-shape.toml" <<'MANIFEST'
[package]
name = "pg-migration-lint"
version = "3"
rust-version = "3.0.0"
MANIFEST

: > "$manifest_fixtures/empty.toml"

cat > "$manifest_fixtures/dotted-version-key.toml" <<'MANIFEST'
[package]
name = "pg-migration-lint"
version.x = "9.0.0"
MANIFEST

cat > "$manifest_fixtures/version-inside-multi-line-basic-string.toml" <<'MANIFEST'
[package]
description = """
version = "9.0.0"
"""
version = "3.0.0"
MANIFEST

cat > "$manifest_fixtures/version-inside-multi-line-literal-string.toml" <<'MANIFEST'
[package]
description = '''
version = "9.0.0"
'''
version = "3.0.0"
MANIFEST

cat > "$manifest_fixtures/package-table-inside-multi-line-basic-string.toml" <<'MANIFEST'
[workspace.metadata]
notes = """
[package]
version = "9.0.0"
"""

[package]
name = "pg-migration-lint"
version = "3.0.0"
MANIFEST

cat > "$manifest_fixtures/package-table-inside-multi-line-literal-string.toml" <<'MANIFEST'
[workspace.metadata]
notes = '''
[package]
version = "9.0.0"
'''

[package]
name = "pg-migration-lint"
version = "3.0.0"
MANIFEST

cat > "$manifest_fixtures/version-inside-multi-line-inline-table.toml" <<'MANIFEST'
[package]
name = "x"
edition = "2021"
metadata = {
  version = "9.0.0"
}
version = "3.0.0"
MANIFEST

cat > "$manifest_fixtures/workspace-version-then-multi-line-inline-table.toml" <<'MANIFEST'
[package]
name = "x"
version.workspace = true
metadata = { a = 1,
version = "9.0.0"
}
MANIFEST

cat > "$manifest_fixtures/inline-table-braces-paired-by-comments.toml" <<'MANIFEST'
[package]
name = "x"
edition = "2021"
metadata = { a = 1, # }
version = "9.0.0"
} # {
version = "3.0.0"
MANIFEST

cat > "$manifest_fixtures/version-then-inline-table-braces-paired-by-comments.toml" <<'MANIFEST'
[package]
name = "x"
edition = "2021"
version = "3.0.0"
metadata = { a = 1, # }
version = "9.0.0"
} # {
MANIFEST

cat > "$manifest_fixtures/multi-line-string-after-the-version.toml" <<'MANIFEST'
[package]
name = "pg-migration-lint"
version = "3.0.0"
description = """
A linter.
"""
MANIFEST

for manifest_without_package_version in \
  workspace-version-then-bin-table \
  workspace-version-then-commented-table \
  workspace-version-then-indented-table \
  package-table-of-another-name \
  version-of-another-shape \
  major-with-leading-zero \
  minor-with-leading-zero \
  patch-with-leading-zero \
  empty \
  dotted-version-key \
  version-inside-multi-line-basic-string \
  version-inside-multi-line-literal-string \
  package-table-inside-multi-line-basic-string \
  package-table-inside-multi-line-literal-string \
  version-inside-multi-line-inline-table \
  workspace-version-then-multi-line-inline-table \
  inline-table-braces-paired-by-comments \
  version-then-inline-table-braces-paired-by-comments \
  multi-line-string-after-the-version; do
  echo
  echo "Scenario AS: ACTION_REF is a commit SHA and the checkout's Cargo.toml has no package version the script can read ($manifest_without_package_version)"
  SCENARIO_ACTION_MANIFEST="$manifest_fixtures/$manifest_without_package_version.toml" run_scenario "$commit_sha_ref" "match" "Linux" "X64" "$releases_of_three_majors"

  assert_contains "$SANDBOX/stderr.log" "the action's own version could not be read from the Cargo.toml of its checkout" \
    "says the action's version is unknown"
  assert_contains "$SANDBOX/stderr.log" "Set the action's 'version' input to the release to install" \
    "says to set the version input"
  assert_stopped_before_any_gh_call
done

assert_install_dir_holds_only_the_binary_and_the_downloads() {
  local unexpected
  unexpected="$(cd "$INSTALL_DIR" && find . -mindepth 1 \
    ! -name pg-migration-lint \
    ! -name "$ARCHIVE_NAME_BEFORE_V3" \
    ! -name "$ARCHIVE_NAME_BEFORE_V3.sha256" \
    ! -name leftover)"
  if [[ -z "$unexpected" ]]; then
    pass "puts nothing but the binary on PATH"
  else
    fail "puts nothing but the binary on PATH (found: ${unexpected//$'\n'/ })"
  fi
}

assert_installed_binary_is_the_downloaded_one() {
  if [[ -f "$INSTALL_DIR/pg-migration-lint" && "$(< "$INSTALL_DIR/pg-migration-lint")" == "fake-binary-contents" ]]; then
    pass "the installed binary is the one from the archive"
  else
    fail "the installed binary is the one from the archive"
  fi
}

echo
echo "Scenario AT: the release lists the .sha256 but not the tarball"
SCENARIO_TARBALL_MODE="unlisted" run_scenario "v2.17.0" "match"

assert_contains "$SANDBOX/stderr.log" "release v2.17.0 of test-owner/test-repo has no pg-migration-lint-x86_64-linux.tar.gz asset" \
  "says the release has no tarball"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

echo
echo "Scenario AU: ACTION_REF is v2; the newest v2.x release has its .sha256 uploaded but not its tarball"
run_scenario "v2" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v2.17.0 checksum-only)" \
  "$(release_entry v2.16.2)")"

assert_resolved_major_ref_to "v2.16.2"
assert_not_contains "$GH_LOG" "gh release download v2.17.0" \
  "does not download from the release whose tarball is not uploaded yet"

for unusable_checksum in empty truncated-hash bsd-tag; do
  echo
  echo "Scenario AV: the .sha256 does not start with a SHA-256 hash ($unusable_checksum)"
  run_scenario "v2.16.2" "$unusable_checksum"

  assert_contains "$SANDBOX/stderr.log" "pg-migration-lint-x86_64-linux.tar.gz.sha256 of release v2.16.2 does not start with a SHA-256 hash" \
    "says the checksum file holds no hash"
  assert_failed_without_installing
done

echo
echo "Scenario AW: the .sha256 holds the correct hash and name of another file (/dev/null)"
run_scenario "v2.16.2" "names-another-file"

assert_contains "$SANDBOX/stderr.log" "checksum verification failed for pg-migration-lint-x86_64-linux.tar.gz" \
  "says the tarball failed verification"
assert_failed_without_installing

echo
echo "Scenario AX: the .sha256 line ends with CRLF"
run_scenario "v2.16.2" "crlf"

assert_installed_exactly "v2.16.2"

echo
echo "Scenario AY: the tarball holds other members besides the binary"
SCENARIO_TARBALL_MODE="extra-members" run_scenario "v2.16.2" "match"

assert_installed_exactly "v2.16.2"
assert_installed_binary_is_the_downloaded_one
assert_install_dir_holds_only_the_binary_and_the_downloads

echo
echo "Scenario AZ: the install directory already holds a binary"
SCENARIO_STALE_BINARY=1 run_scenario "v2.16.2" "match"

assert_installed_exactly "v2.16.2"
assert_installed_binary_is_the_downloaded_one

echo
echo "Scenario BA: the tarball does not hold the binary and the install directory already holds one"
SCENARIO_STALE_BINARY=1 SCENARIO_TARBALL_MODE="without-binary" run_scenario "v2.16.2" "match"

assert_contains "$SANDBOX/stderr.log" "could not extract pg-migration-lint from pg-migration-lint-x86_64-linux.tar.gz of release v2.16.2" \
  "says the tarball does not hold the binary"
assert_not_contains "$SANDBOX/stdout.log" "Installed" \
  "does not report an install"
assert_failed_without_installing
assert_install_dir_holds_only_the_binary_and_the_downloads

echo
echo "Scenario BB: the tarball holds a directory named like the binary"
SCENARIO_TARBALL_MODE="binary-is-directory" run_scenario "v2.16.2" "match"

assert_contains "$SANDBOX/stderr.log" "could not extract pg-migration-lint from pg-migration-lint-x86_64-linux.tar.gz of release v2.16.2" \
  "says the tarball does not hold the binary"
assert_not_contains "$SANDBOX/stdout.log" "Installed" \
  "does not report an install"
assert_failed_without_installing

echo
echo "Scenario BD: the tarball holds a symbolic link named like the binary, to a regular file"
SCENARIO_TARBALL_MODE="binary-is-symlink" run_scenario "v2.16.2" "match"

assert_contains "$SANDBOX/stderr.log" "could not extract pg-migration-lint from pg-migration-lint-x86_64-linux.tar.gz of release v2.16.2" \
  "says the tarball does not hold the binary"
assert_not_contains "$SANDBOX/stdout.log" "Installed" \
  "does not report an install"
assert_failed_without_installing
if [[ -L "$INSTALL_DIR/pg-migration-lint" ]]; then
  fail "leaves no symbolic link named like the binary"
else
  pass "leaves no symbolic link named like the binary"
fi

for failing_checksum in mismatch download-fails unlisted; do
  echo
  echo "Scenario BC: verification fails ($failing_checksum) and the install directory already holds a binary"
  SCENARIO_STALE_BINARY=1 run_scenario "v2.16.2" "$failing_checksum"

  assert_failed_without_installing
done

echo
echo "Scenario BF: the tarball of a release from v3.0.0 on holds the licence files next to the binary"
run_scenario "v3.0.0" "match"

assert_installed_exactly "v3.0.0"
assert_installed_binary_is_the_downloaded_one
archive_of_v3_0_0="$(published_archive_name_of_release v3.0.0)"
members_of_tarball="$(tar -tzf "$INSTALL_DIR/$archive_of_v3_0_0" | tr '\n' ' ')"
if [[ "$members_of_tarball" == "pg-migration-lint LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES.txt THIRD-PARTY-LICENSES-RUST-STD.html " ]]; then
  pass "the downloaded tarball holds the binary, the project's two licence files, the licences of the crates and the notices of the Rust standard library"
else
  fail "the downloaded tarball holds the binary, the project's two licence files, the licences of the crates and the notices of the Rust standard library (got: $members_of_tarball)"
fi
files_beside_the_downloads="$(cd "$INSTALL_DIR" && find . -mindepth 1 ! -name "$archive_of_v3_0_0" ! -name "$archive_of_v3_0_0.sha256" | sort | tr '\n' ' ')"
if [[ "$files_beside_the_downloads" == "./pg-migration-lint " ]]; then
  pass "extracts the binary and no licence file into the directory on PATH"
else
  fail "extracts the binary and no licence file into the directory on PATH (found: $files_beside_the_downloads)"
fi
if [[ -x "$INSTALL_DIR/pg-migration-lint" ]]; then
  pass "the installed binary is executable"
else
  fail "the installed binary is executable"
fi

for missing_tool in sort grep; do
  echo
  echo "Scenario BE: $missing_tool is not installed"
  other_tool="grep"
  [[ "$missing_tool" == grep ]] && other_tool="sort"
  path_without_tool="$(directory_with_only env bash tar sha256sum "$other_tool")"
  ln -s "$gh_stub" "$path_without_tool/gh"
  SCENARIO_PATH="$path_without_tool" run_scenario "v2.16.2" "match"

  assert_contains "$SANDBOX/stderr.log" "ERROR: $missing_tool is not installed or not on PATH." \
    "names $missing_tool as the missing tool"
  assert_stopped_before_any_gh_call
done

echo
echo "Scenario CA: bridge is true; the release (v3.0.0) has the JAR and a matching .sha256"
SCENARIO_BRIDGE=true SCENARIO_JAR_SHA256_MODE=match run_scenario "v3.0.0" "match"

assert_bridge_jar_installed_from "v3.0.0"
assert_not_contains "$GH_LOG" "gh api" \
  "does not list releases when the pinned ref is an exact release tag"

echo
echo "Scenario CB: bridge is true and version is 3.0.2; ACTION_REF is a commit SHA"
SCENARIO_BRIDGE=true SCENARIO_JAR_SHA256_MODE=match SCENARIO_VERSION=3.0.2 \
  run_scenario "0123456789abcdef0123456789abcdef01234567" "match"

assert_bridge_jar_installed_from "v3.0.2"

echo
echo "Scenario CC: bridge is true; the release (v3.0.0) has the JAR but no .sha256 for it"
SCENARIO_BRIDGE=true SCENARIO_STALE_JAR=1 run_scenario "v3.0.0" "match"

assert_contains "$SANDBOX/stderr.log" "release v3.0.0 of test-owner/test-repo has no liquibase-bridge.jar.sha256 asset, so liquibase-bridge.jar cannot be verified. Refusing to install without verification." \
  "says the JAR cannot be verified"
assert_contains "$SANDBOX/stderr.log" "the 'bridge' input of the pg-migration-lint action is true" \
  "says the bridge input asked for the JAR"
assert_not_contains "$GH_LOG" "--pattern liquibase-bridge.jar" \
  "does not download the JAR"
assert_failed_without_installing
assert_no_bridge_jar_handed_over

echo
echo "Scenario CD: bridge is true; the JAR's .sha256 does not match"
SCENARIO_BRIDGE=true SCENARIO_JAR_SHA256_MODE=mismatch run_scenario "v3.0.0" "match"

assert_contains "$SANDBOX/stderr.log" "checksum verification failed for liquibase-bridge.jar (release v3.0.0)" \
  "says the JAR failed verification"
assert_failed_without_installing
assert_no_bridge_jar_handed_over

echo
echo "Scenario CE: bridge is true; the JAR's .sha256 holds the hash and name of another file"
SCENARIO_BRIDGE=true SCENARIO_JAR_SHA256_MODE=names-another-file run_scenario "v3.0.0" "match"

assert_contains "$SANDBOX/stderr.log" "checksum verification failed for liquibase-bridge.jar (release v3.0.0)" \
  "says the JAR failed verification"
assert_failed_without_installing
assert_no_bridge_jar_handed_over

for jar_failure in jar-download-fails checksum-download-fails jar-unlisted; do
  jar_mode=ok
  jar_sha256_mode=match
  case "$jar_failure" in
    jar-download-fails) jar_mode=download-fails ;;
    checksum-download-fails) jar_sha256_mode=download-fails ;;
    jar-unlisted) jar_mode=unlisted ;;
  esac
  echo
  echo "Scenario CF: bridge is true; the JAR cannot be had ($jar_failure) and the bridge directory already holds a JAR"
  SCENARIO_BRIDGE=true SCENARIO_STALE_JAR=1 SCENARIO_JAR_MODE="$jar_mode" SCENARIO_JAR_SHA256_MODE="$jar_sha256_mode" \
    run_scenario "v3.0.0" "match"

  assert_failed_without_installing
  assert_no_bridge_jar_handed_over
done

echo
echo "Scenario CG: bridge is false; the release has the JAR and its .sha256"
SCENARIO_BRIDGE=false SCENARIO_JAR_SHA256_MODE=match run_scenario "v3.0.0" "match"

if [[ "$RUN_EXIT" -eq 0 ]]; then
  pass "script exits 0"
else
  fail "script exits 0 (got $RUN_EXIT)"
  sed 's/^/    stderr: /' "$SANDBOX/stderr.log"
fi
assert_not_contains "$GH_LOG" "liquibase-bridge.jar" \
  "downloads no JAR"
assert_no_bridge_jar_handed_over
if [[ -x "$INSTALL_DIR/pg-migration-lint" ]]; then
  pass "extracted binary exists and is executable"
else
  fail "extracted binary exists and is executable (not found or not +x at $INSTALL_DIR/pg-migration-lint)"
fi
assert_contains "$GITHUB_PATH_FILE" "$INSTALL_DIR" \
  "adds the install directory to \$GITHUB_PATH"

echo
echo "Scenario CH: bridge is not set, GITHUB_ENV is unset and the release has no JAR at all"
SCENARIO_WITHOUT_GITHUB_ENV=1 SCENARIO_JAR_MODE=unlisted run_scenario "v3.0.0" "match"

if [[ "$RUN_EXIT" -eq 0 && -x "$INSTALL_DIR/pg-migration-lint" ]]; then
  pass "installs the binary"
else
  fail "installs the binary (exit $RUN_EXIT)"
  sed 's/^/    stderr: /' "$SANDBOX/stderr.log"
fi
assert_not_contains "$GH_LOG" "liquibase-bridge.jar" \
  "downloads no JAR"
assert_no_bridge_jar_handed_over

echo
echo "Scenario CI: bridge is true and version is v2.17.0, a release older than the first with a JAR checksum"
SCENARIO_BRIDGE=true SCENARIO_VERSION=v2.17.0 run_scenario "0123456789abcdef0123456789abcdef01234567" "match"

assert_contains "$SANDBOX/stderr.log" "ERROR: the 'bridge' input of the pg-migration-lint action is true, but release v2.17.0 (from the action's 'version' input, 'v2.17.0') is older than v3.0.0, the first release with a liquibase-bridge.jar.sha256 asset, so its bridge JAR cannot be verified." \
  "says releases before v3.0.0 have no JAR checksum"
assert_contains "$SANDBOX/stderr.log" "Nothing was installed." \
  "says nothing was installed"
assert_stopped_before_any_gh_call
assert_no_bridge_jar_handed_over

echo
echo "Scenario CJ: the same old release (v2.17.0) without bridge"
SCENARIO_VERSION=v2.17.0 run_scenario "0123456789abcdef0123456789abcdef01234567" "match"

if [[ "$RUN_EXIT" -eq 0 && -x "$INSTALL_DIR/pg-migration-lint" ]]; then
  pass "installs the binary"
else
  fail "installs the binary (exit $RUN_EXIT)"
  sed 's/^/    stderr: /' "$SANDBOX/stderr.log"
fi
assert_no_bridge_jar_handed_over

for invalid_bridge in "yes" "TRUE" "1" $'true\n::error::injected'; do
  echo
  printf 'Scenario CK: bridge is %q\n' "$invalid_bridge"
  SCENARIO_BRIDGE="$invalid_bridge" SCENARIO_JAR_SHA256_MODE=match run_scenario "v3.0.0" "match"

  assert_contains "$SANDBOX/stderr.log" "ERROR: the 'bridge' input of the pg-migration-lint action must be true or false, but it is " \
    "says what the bridge input accepts"
  if grep -q '^::' "$SANDBOX/stderr.log"; then
    fail "no line of the error starts with a workflow command"
  else
    pass "no line of the error starts with a workflow command"
  fi
  assert_stopped_before_any_gh_call
  assert_no_bridge_jar_handed_over
done

echo
echo "Scenario CL: bridge is true and GITHUB_ENV is unset"
SCENARIO_BRIDGE=true SCENARIO_WITHOUT_GITHUB_ENV=1 SCENARIO_JAR_SHA256_MODE=match run_scenario "v3.0.0" "match"

assert_contains "$SANDBOX/stderr.log" "GITHUB_ENV is required" \
  "says GITHUB_ENV must be set"
assert_stopped_before_any_gh_call

echo
echo "Scenario CM: bridge is true and ACTION_REF is v3; the newest v3 release has its binary and checksum uploaded but not its JAR checksum yet"
SCENARIO_BRIDGE=true SCENARIO_JAR_SHA256_MODE=match run_scenario "v3" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v3.0.2)" \
  "$(release_entry v3.0.0 with-bridge-checksum)" \
  "$(release_entry v2.17.0)")"

assert_bridge_jar_installed_from "v3.0.0"
assert_not_contains "$GH_LOG" "gh release download v3.0.2" \
  "does not install the release whose JAR cannot be verified yet"

echo
echo "Scenario CN: bridge is not set and ACTION_REF is v3; the same releases exist"
run_scenario "v3" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v3.0.2)" \
  "$(release_entry v3.0.0 with-bridge-checksum)" \
  "$(release_entry v2.17.0)")"

assert_resolved_major_ref_to "v3.0.2"
assert_no_bridge_jar_handed_over

echo
echo "Scenario CO: bridge is true and ACTION_REF is the major-version tag v2"
SCENARIO_BRIDGE=true run_scenario "v2" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v2.17.0)")"

assert_contains "$SANDBOX/stderr.log" "ERROR: the 'bridge' input of the pg-migration-lint action is true, but the action is pinned to the major version tag v2, and every v2.x.y release is older than v3.0.0, the first release with a liquibase-bridge.jar.sha256 asset, so its bridge JAR cannot be verified. Nothing was installed." \
  "says every v2 release is older than the first with a JAR checksum"
assert_not_contains "$SANDBOX/stderr.log" "has no published" \
  "does not blame the releases' assets"
assert_stopped_before_any_gh_call
assert_no_bridge_jar_handed_over

echo
echo "Scenario CP: bridge is true and ACTION_REF is v3; no v3 release has a JAR checksum yet"
SCENARIO_BRIDGE=true run_scenario "v3" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v2.17.0)" \
  "$(release_entry v3.0.2)")"

assert_contains "$SANDBOX/stderr.log" "test-owner/test-repo has no published v3.x.y release with the assets the action needs (drafts and prereleases do not count). The newest, v3.0.2, needs all of the pg-migration-lint-3.0.2-x86_64-unknown-linux-musl.tar.gz, pg-migration-lint-3.0.2-x86_64-unknown-linux-musl.tar.gz.sha256, liquibase-bridge.jar and liquibase-bridge.jar.sha256 assets." \
  "names the four assets a release needs when the bridge is requested"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing
assert_no_bridge_jar_handed_over

for manifest_ref in "main" "0123456789abcdef0123456789abcdef01234567"; do
  echo
  echo "Scenario CQ: bridge is true and ACTION_REF is $manifest_ref, whose Cargo.toml names 3.0.0; the release has all four assets and newer releases exist"
  SCENARIO_BRIDGE=true SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_JAR_SHA256_MODE=match \
    run_scenario "$manifest_ref" "match" "Linux" "X64" "$(releases_response \
    "$(release_entry v3.0.2 with-bridge-checksum)" \
    "$(release_entry v3.0.0 with-bridge-checksum)")"

  assert_bridge_jar_installed_from "v3.0.0"
  assert_not_contains "$GH_LOG" "gh api" \
    "does not list releases"

  echo
  echo "Scenario CW: bridge is true and ACTION_REF is $manifest_ref, whose Cargo.toml names 3.0.0; the release has no JAR"
  SCENARIO_BRIDGE=true SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_JAR_MODE=unlisted SCENARIO_JAR_SHA256_MODE=match SCENARIO_STALE_JAR=1 \
    run_scenario "$manifest_ref" "match" "Linux" "X64" "$(releases_response \
    "$(release_entry v3.0.2 with-bridge-checksum)")"

  assert_contains "$SANDBOX/stderr.log" "ERROR: release v3.0.0 of test-owner/test-repo has no liquibase-bridge.jar asset." \
    "says the named release has no JAR"
  assert_not_contains "$GH_LOG" "gh api" \
    "does not list releases"
  assert_not_contains "$GH_LOG" "v3.0.2" \
    "does not touch another release"
  assert_failed_without_installing
  assert_no_bridge_jar_handed_over

  echo
  echo "Scenario CX: bridge is true and ACTION_REF is $manifest_ref, whose Cargo.toml names 3.0.0; the release has no JAR checksum"
  SCENARIO_BRIDGE=true SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_STALE_JAR=1 \
    run_scenario "$manifest_ref" "match" "Linux" "X64" "$(releases_response \
    "$(release_entry v3.0.2 with-bridge-checksum)")"

  assert_contains "$SANDBOX/stderr.log" "release v3.0.0 of test-owner/test-repo has no liquibase-bridge.jar.sha256 asset, so liquibase-bridge.jar cannot be verified. Refusing to install without verification." \
    "says the JAR of the named release cannot be verified"
  assert_not_contains "$GH_LOG" "--pattern liquibase-bridge.jar" \
    "does not download the JAR"
  assert_not_contains "$GH_LOG" "v3.0.2" \
    "does not touch another release"
  assert_failed_without_installing
  assert_no_bridge_jar_handed_over

  echo
  echo "Scenario CY: bridge is true and ACTION_REF is $manifest_ref, whose Cargo.toml names 2.17.0"
  SCENARIO_BRIDGE=true SCENARIO_ACTION_VERSION=2.17.0 SCENARIO_JAR_SHA256_MODE=match \
    run_scenario "$manifest_ref" "match" "Linux" "X64" "$(releases_response \
    "$(release_entry v3.0.0 with-bridge-checksum)")"

  assert_contains "$SANDBOX/stderr.log" "ERROR: the 'bridge' input of the pg-migration-lint action is true, but release v2.17.0 (the version in the Cargo.toml of the action at the ref '$manifest_ref') is older than v3.0.0, the first release with a liquibase-bridge.jar.sha256 asset, so its bridge JAR cannot be verified. Nothing was installed." \
    "says the release the Cargo.toml names is older than the first with a JAR checksum"
  assert_stopped_before_any_gh_call
  assert_no_bridge_jar_handed_over
done

echo
echo "Scenario CU: bridge is true and ACTION_REF is an exact release tag older than v3.0.0 (v2.17.0); the bridge directory already holds a JAR"
SCENARIO_BRIDGE=true SCENARIO_STALE_JAR=1 run_scenario "v2.17.0" "match"

assert_contains "$SANDBOX/stderr.log" "ERROR: the 'bridge' input of the pg-migration-lint action is true, but release v2.17.0 is older than v3.0.0, the first release with a liquibase-bridge.jar.sha256 asset, so its bridge JAR cannot be verified. Nothing was installed. Install v3.0.0 or newer, or set 'bridge' to false and give the linter a JAR of your own with liquibase.bridge_jar_path in its config file." \
  "says the pinned release is older than the first with a JAR checksum, and what to do"
assert_stopped_before_any_gh_call
assert_no_bridge_jar_handed_over

echo
echo "Scenario CV: bridge is true, looking the release up fails and the bridge directory already holds a JAR"
SCENARIO_BRIDGE=true SCENARIO_STALE_JAR=1 SCENARIO_JAR_SHA256_MODE=match SCENARIO_RELEASE_VIEW_ERROR="HTTP 403: API rate limit exceeded" \
  run_scenario "v3.0.0" "match"

assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing
assert_no_bridge_jar_handed_over

echo
echo "Scenario CR: bridge is true, the tarball cannot be downloaded and the bridge directory already holds a JAR"
SCENARIO_BRIDGE=true SCENARIO_STALE_JAR=1 SCENARIO_TARBALL_MODE=download-fails SCENARIO_JAR_SHA256_MODE=match \
  run_scenario "v3.0.0" "match"

assert_not_contains "$GH_LOG" "--pattern liquibase-bridge.jar" \
  "does not get as far as the JAR"
assert_failed_without_installing
assert_no_bridge_jar_handed_over

echo
echo "Scenario CS: bridge is true and the JAR verifies, but the tarball does not hold the binary"
SCENARIO_BRIDGE=true SCENARIO_TARBALL_MODE=without-binary SCENARIO_JAR_SHA256_MODE=match \
  run_scenario "v3.0.0" "match"

assert_contains "$GH_LOG" "--pattern liquibase-bridge.jar.sha256" \
  "had downloaded the JAR and its checksum"
assert_contains "$SANDBOX/stderr.log" "Nothing was installed." \
  "says nothing was installed"
assert_failed_without_installing
assert_no_bridge_jar_handed_over

echo
echo "Scenario CT: bridge is false and the bridge directory holds the JAR an earlier step installed"
SCENARIO_BRIDGE=false SCENARIO_STALE_JAR=1 run_scenario "v3.0.0" "match"

if [[ "$RUN_EXIT" -eq 0 && -f "$BRIDGE_JAR" && "$(cat "$BRIDGE_JAR")" == "stale-jar-contents" ]]; then
  pass "leaves the earlier step's JAR as it is"
else
  fail "leaves the earlier step's JAR as it is (exit $RUN_EXIT)"
fi

assert_refused_for_lack_of_asset() {
  local tag="$1" expected_asset="$2"

  assert_contains "$SANDBOX/stderr.log" "ERROR: release $tag of test-owner/test-repo has no $expected_asset asset." \
    "names the asset a release of that version must have"
  assert_not_contains "$GH_LOG" "gh release download" \
    "downloads nothing, under no name"
  assert_failed_without_installing
}

echo
echo "Scenario BP: ACTION_REF is the exact release tag v3.1.2; the archive it downloads carries 3.1.2 in its name"
run_scenario "v3.1.2" "match"

assert_installed_exactly "v3.1.2"
assert_contains "$GH_LOG" "gh release download v3.1.2 --repo test-owner/test-repo --pattern pg-migration-lint-3.1.2-x86_64-unknown-linux-musl.tar.gz --dir $INSTALL_DIR --clobber" \
  "downloads pg-migration-lint-3.1.2-x86_64-unknown-linux-musl.tar.gz"
assert_contains "$GH_LOG" "gh release download v3.1.2 --repo test-owner/test-repo --pattern pg-migration-lint-3.1.2-x86_64-unknown-linux-musl.tar.gz.sha256 --dir $INSTALL_DIR --clobber" \
  "downloads its .sha256"
assert_installed_binary_is_the_downloaded_one

echo
echo "Scenario BQ: ACTION_REF is a commit SHA whose Cargo.toml says 3.0.0 and version is v2.17.0; the 2.x archive keeps its old name"
SCENARIO_ACTION_VERSION="3.0.0" SCENARIO_VERSION="v2.17.0" run_scenario "0123456789abcdef0123456789abcdef01234567" "match"

assert_installed_exactly "v2.17.0"
assert_contains "$GH_LOG" "gh release download v2.17.0 --repo test-owner/test-repo --pattern pg-migration-lint-x86_64-linux.tar.gz --dir $INSTALL_DIR --clobber" \
  "downloads pg-migration-lint-x86_64-linux.tar.gz"
assert_not_contains "$GH_LOG" "unknown-linux-musl" \
  "asks for no archive under the name of a release from v3.0.0 on"

echo
echo "Scenario BR: ACTION_REF is a branch whose Cargo.toml says 2.17.0; the 2.x archive keeps its old name"
SCENARIO_ACTION_VERSION="2.17.0" run_scenario "main" "match"

assert_installed_release_named_by_manifest_with_notice "main" "v2.17.0"
assert_contains "$GH_LOG" "gh release download v2.17.0 --repo test-owner/test-repo --pattern pg-migration-lint-x86_64-linux.tar.gz --dir $INSTALL_DIR --clobber" \
  "downloads pg-migration-lint-x86_64-linux.tar.gz"
assert_not_contains "$GH_LOG" "unknown-linux-musl" \
  "asks for no archive under the name of a release from v3.0.0 on"

echo
echo "Scenario BS: release v3.0.0 has its archive only under the name releases before v3.0.0 had"
SCENARIO_ARCHIVE_NAME="$ARCHIVE_NAME_BEFORE_V3" run_scenario "v3.0.0" "match"

assert_refused_for_lack_of_asset "v3.0.0" "pg-migration-lint-3.0.0-x86_64-unknown-linux-musl.tar.gz"

echo
echo "Scenario BT: release v3.0.1 has its archive only under the name of v3.0.0"
SCENARIO_ARCHIVE_NAME="pg-migration-lint-3.0.0-x86_64-unknown-linux-musl.tar.gz" SCENARIO_VERSION="3.0.1" \
  run_scenario "0123456789abcdef0123456789abcdef01234567" "match"

assert_refused_for_lack_of_asset "v3.0.1" "pg-migration-lint-3.0.1-x86_64-unknown-linux-musl.tar.gz"

echo
echo "Scenario BU: release v2.17.0 has its archive only under a name of the kind releases from v3.0.0 on have"
SCENARIO_ARCHIVE_NAME="pg-migration-lint-2.17.0-x86_64-unknown-linux-musl.tar.gz" run_scenario "v2.17.0" "match"

assert_refused_for_lack_of_asset "v2.17.0" "pg-migration-lint-x86_64-linux.tar.gz"

echo
echo "Scenario BV: ACTION_REF is v3; v3.0.2 has the archive under the old name, v3.0.1 under the name of v3.0.0, and v3.0.0 under its own"
run_scenario "v3" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v3.0.2 published "$ARCHIVE_NAME_BEFORE_V3")" \
  "$(release_entry v3.0.1 published "$(published_archive_name_of_release v3.0.0)")" \
  "$(release_entry v3.0.0)" \
  "$(release_entry v2.17.0)")"

assert_resolved_major_ref_to "v3.0.0"
assert_not_contains "$GH_LOG" "gh release view v3.0.2" \
  "does not look up the release whose archive has the old name"
assert_not_contains "$GH_LOG" "gh release view v3.0.1" \
  "does not look up the release whose archive is named for another version"

echo
echo "Scenario BW: ACTION_REF is v3 and every v3 release has its archive under another name than its version's"
run_scenario "v3" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v3.0.1 published "$(published_archive_name_of_release v3.0.0)")" \
  "$(release_entry v3.0.0 published "$ARCHIVE_NAME_BEFORE_V3")" \
  "$(release_entry v2.17.0)")"

assert_contains "$SANDBOX/stderr.log" "ERROR: test-owner/test-repo has no published v3.x.y release with the assets the action needs (drafts and prereleases do not count). The newest, v3.0.1, needs both pg-migration-lint-3.0.1-x86_64-unknown-linux-musl.tar.gz and pg-migration-lint-3.0.1-x86_64-unknown-linux-musl.tar.gz.sha256 assets." \
  "names the assets the newest v3 release needs"
assert_not_contains "$GH_LOG" "gh release view" \
  "looks no release up"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

echo
echo "Scenario BX: ACTION_REF is v2 and v2.17.0 has its archive under a name of the kind releases from v3.0.0 on have"
run_scenario "v2" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v3.0.0)" \
  "$(release_entry v2.17.0 published "pg-migration-lint-2.17.0-x86_64-unknown-linux-musl.tar.gz")" \
  "$(release_entry v2.16.2)")"

assert_resolved_major_ref_to "v2.16.2"

echo
echo "Scenario BY: no release from v3.0.0 on has an asset under the name the action code of 2.17.0 picks releases by"
archive_names_keep_2x_action_code_off_3x_releases() (
  # shellcheck source=scripts/release-checksums.sh
  source "$release_checksums_library"
  local version name
  [[ "$ARCHIVE_ASSET_OF_OLDER_RELEASES" == "pg-migration-lint-x86_64-linux.tar.gz" ]] || return 1
  [[ "$FIRST_VERSION_WITH_VERSIONED_ARCHIVE_ASSET" == "3.0.0" ]] || return 1
  for version in 2.16.0 2.16.2 2.17.0 2.99.99; do
    [[ "$(archive_asset_of_version "$version")" == "pg-migration-lint-x86_64-linux.tar.gz" ]] || return 1
  done
  for version in 3.0.0 3.0.1 3.9.0 3.10.2 4.0.0 10.0.0 30.1.0; do
    name="$(archive_asset_of_version "$version")"
    [[ "$name" == "pg-migration-lint-${version}-x86_64-unknown-linux-musl.tar.gz" ]] || return 1
    [[ "$name" != "pg-migration-lint-x86_64-linux.tar.gz" && "${name}.sha256" != "pg-migration-lint-x86_64-linux.tar.gz.sha256" ]] || return 1
  done
)
if archive_names_keep_2x_action_code_off_3x_releases; then
  pass "releases below 3.0.0 have pg-migration-lint-x86_64-linux.tar.gz, and every release from 3.0.0 on has another name, with its own version in it"
else
  fail "releases below 3.0.0 have pg-migration-lint-x86_64-linux.tar.gz, and every release from 3.0.0 on has another name, with its own version in it"
fi
archive_asset_the_library_names() (
  # shellcheck source=scripts/release-checksums.sh
  source "$release_checksums_library"
  archive_asset_of_version "$1"
)
releases_named_by_the_library="$(releases_response \
  "$(release_entry v3.0.1 published "$(archive_asset_the_library_names 3.0.1)")" \
  "$(release_entry v3.0.0 with-bridge-checksum "$(archive_asset_the_library_names 3.0.0)")" \
  "$(release_entry v2.17.0 published "$(archive_asset_the_library_names 2.17.0)")")"
releases_the_2_17_0_selection_finds="$(jq -r '.[] | select(any(.assets[]; .name == "pg-migration-lint-x86_64-linux.tar.gz") and any(.assets[]; .name == "pg-migration-lint-x86_64-linux.tar.gz.sha256")) | .tag_name' <<<"$releases_named_by_the_library")"
if [[ "$releases_the_2_17_0_selection_finds" == "v2.17.0" ]]; then
  pass "a selection of releases by those two exact asset names finds v2.17.0 and no 3.x release"
else
  fail "a selection of releases by those two exact asset names finds v2.17.0 and no 3.x release (found: ${releases_the_2_17_0_selection_finds//$'\n'/ })"
fi

echo
echo "Scenario BZ: the library names no archive for a version that is not a plain X.Y.Z"
library_names_no_archive_for() (
  # shellcheck source=scripts/release-checksums.sh
  source "$release_checksums_library"
  local name
  [[ -z "${2-}" ]] || LC_ALL="$2"
  if name="$(archive_asset_of_version "$1")"; then
    return 1
  fi
  [[ -z "$name" ]]
)
for no_release_version in "03.0.0" "3.0" "" "3.00.1" "v3.0.0" "3.0.0-rc.1" "3.0.0.1" "٣.0.0"; do
  if library_names_no_archive_for "$no_release_version"; then
    pass "fails and prints no name for '$no_release_version'"
  else
    fail "fails and prints no name for '$no_release_version'"
  fi
done
installed_utf8_locales="$(locale -a 2>/dev/null | grep -i 'utf-\?8$' || true)"
for utf8_locale in $installed_utf8_locales; do
  if library_names_no_archive_for "٣.0.0" "$utf8_locale"; then
    pass "fails and prints no name for '٣.0.0', whose first digit is not ASCII, in the locale $utf8_locale"
  else
    fail "fails and prints no name for '٣.0.0', whose first digit is not ASCII, in the locale $utf8_locale"
  fi
done

assert_refused_as_no_plain_release_version() {
  local tag="$1" tag_source="$2"

  assert_contains "$SANDBOX/stderr.log" "ERROR: release ${tag}${tag_source} is not a plain vX.Y.Z release version: a number in it has a leading zero. No archive is named for it, so nothing was installed." \
    "names the version and says no archive is named for it"
  assert_stopped_before_any_gh_call
}

echo
echo "Scenario CZ: version is 03.0.0, with a leading zero; ACTION_REF is a commit SHA"
SCENARIO_VERSION="03.0.0" run_scenario "0123456789abcdef0123456789abcdef01234567" "match"

assert_refused_as_no_plain_release_version "v03.0.0" " (from the action's 'version' input, '03.0.0')"

echo
echo "Scenario LA: version is v3.00.1, with a leading zero; ACTION_REF is v3"
SCENARIO_VERSION="v3.00.1" run_scenario "v3" "match"

assert_refused_as_no_plain_release_version "v3.00.1" " (from the action's 'version' input, 'v3.00.1')"

echo
echo "Scenario LB: ACTION_REF is shaped like a release tag with a leading zero (v3.00.1)"
run_scenario "v3.00.1" "match"

assert_refused_as_no_plain_release_version "v3.00.1" ""

echo
echo "Scenario LC: ACTION_REF is v3 and the newest v3 release has a tag with a leading zero (v3.01.0); v3.0.0 has its assets"
run_scenario "v3" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v3.01.0 published "pg-migration-lint-x86_64-linux.tar.gz")" \
  "$(release_entry v3.0.0)")"

assert_resolved_major_ref_to "v3.0.0"
assert_not_contains "$GH_LOG" "v3.01.0" \
  "does not touch the release no archive is named for"

echo
echo "Scenario LD: ACTION_REF is v3 and the newest v3 release has a tag with a leading zero (v3.01.0) and no assets; v3.0.0 has its assets"
run_scenario "v3" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v3.01.0 no-binary)" \
  "$(release_entry v3.0.0)")"

assert_resolved_major_ref_to "v3.0.0"
assert_not_contains "$GH_LOG" "v3.01.0" \
  "does not touch the release no archive is named for"

echo
echo "Scenario LE: ACTION_REF is v3 and the only v3 release has a tag with a leading zero (v3.01.0)"
run_scenario "v3" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v3.01.0 published "pg-migration-lint-x86_64-linux.tar.gz")" \
  "$(release_entry v2.17.0)")"

assert_contains "$SANDBOX/stderr.log" "ERROR: test-owner/test-repo has no published v3.x.y release that the action can install (drafts and prereleases do not count). The tag of the newest, v3.01.0, is not a plain vX.Y.Z release version, so no archive is named for it. Pin the action to an existing release tag instead." \
  "names the tag and says no archive is named for it"
assert_not_contains "$GH_LOG" "gh release view" \
  "looks no release up"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

# Prints the SHA-256 of the named release asset as the gh stub serves it.
stub_asset_hash() {
  local asset="$1" dir line
  dir="$(mktemp -d)"
  GH_STUB_LOG="$dir/gh.log" GH_STUB_KNOWN_TAGS="v3.0.0" GH_STUB_SHA256_MODE="match" \
    "$gh_stub" release download v3.0.0 --repo test-owner/test-repo --pattern "$asset" --dir "$dir/assets" --clobber
  line="$(sha256sum < "$dir/assets/$asset")"
  printf '%s\n' "${line%% *}"
}

TARBALL_NAME="$(published_archive_name_of_release v3.0.0)"
readonly TARBALL_NAME
readonly JAR_NAME="liquibase-bridge.jar"
stub_tarball_hash="$(stub_asset_hash "$TARBALL_NAME")"
stub_jar_hash="$(stub_asset_hash "$JAR_NAME")"
another_hash="$(printf 'another file' | sha256sum)"
another_hash="${another_hash%% *}"
a_source_id="$(printf 'a source tree' | sha256sum)"
a_source_id="${a_source_id%% *}"
readonly stub_tarball_hash stub_jar_hash another_hash a_source_id

# Prints the path of a new file holding the given lines.
file_with_lines() {
  local file
  file="$(mktemp)"
  printf '%s\n' "$@" > "$file"
  printf '%s\n' "$file"
}

# Prints the path of a well-formed release-checksums.txt for the given
# version, with the given hashes of the tarball and the JAR (by default the
# hashes of the files the gh stub serves). The tarball has the name of the
# version.
checksums_file() {
  local version="$1" tarball="${2-$stub_tarball_hash}" jar="${3-$stub_jar_hash}"
  file_with_lines \
    "# SHA-256 of the files of release v${version}." \
    "version ${version}" \
    "source ${a_source_id}" \
    "run 4242" \
    "${tarball}  $(published_archive_name_of_release "v${version}")" \
    "${jar}  ${JAR_NAME}"
}

assert_verified_against_committed_checksums() {
  local expected_tag="$1" expected_downloads="${2-1}"

  if [[ "$RUN_EXIT" -eq 0 ]]; then
    pass "script exits 0"
  else
    fail "script exits 0 (got $RUN_EXIT)"
    sed 's/^/    stderr: /' "$SANDBOX/stderr.log"
  fi

  assert_contains "$GH_LOG" "gh release download $expected_tag --repo test-owner/test-repo --pattern $(published_archive_name_of_release "$expected_tag") --dir $INSTALL_DIR --clobber" \
    "downloads the tarball of $expected_tag"
  assert_not_contains "$GH_LOG" ".sha256 --dir" \
    "downloads no .sha256 asset"

  if [[ "$(grep -c '^gh release download' "$GH_LOG")" -eq "$expected_downloads" ]]; then
    pass "downloads $expected_downloads asset(s) and nothing else"
  else
    fail "downloads $expected_downloads asset(s) and nothing else"
    sed 's/^/    gh log: /' "$GH_LOG"
  fi

  assert_contains "$SANDBOX/stdout.log" "pg-migration-lint: release $expected_tag is verified against the SHA-256 values committed in release-checksums.txt at the action's ref." \
    "says the checksums come from the action's own commit"
  assert_not_contains "$SANDBOX/stdout.log" "its own .sha256 assets" \
    "does not say the checksums come from the release"

  if [[ -x "$INSTALL_DIR/pg-migration-lint" ]]; then
    pass "extracted binary exists and is executable"
  else
    fail "extracted binary exists and is executable (not found or not +x at $INSTALL_DIR/pg-migration-lint)"
  fi

  assert_contains "$GITHUB_PATH_FILE" "$INSTALL_DIR" \
    "adds the install directory to \$GITHUB_PATH"
}

assert_says_checksums_come_from_release() {
  local expected_tag="$1" reason="$2"

  assert_contains "$SANDBOX/stdout.log" "pg-migration-lint: release $expected_tag is verified against its own .sha256 assets: $reason" \
    "says the checksums come from the release, and why"
  assert_not_contains "$SANDBOX/stdout.log" "committed in release-checksums.txt" \
    "does not say the checksums come from the action's own commit"
}

echo
echo "Scenario DA: ACTION_REF is a commit SHA whose Cargo.toml and release-checksums.txt name 3.0.0; the release's .sha256 holds another hash"
SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS="$(checksums_file 3.0.0)" \
  run_scenario "0123456789abcdef0123456789abcdef01234567" "mismatch"

assert_verified_against_committed_checksums "v3.0.0"
assert_not_contains "$GH_LOG" "gh api" \
  "does not list releases"

echo
echo "Scenario DB: ACTION_REF is a commit SHA of 3.0.0; the release's tarball is not the committed one, and the release's .sha256 matches the tarball"
SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS="$(checksums_file 3.0.0 "$another_hash")" SCENARIO_STALE_BINARY=1 \
  run_scenario "0123456789abcdef0123456789abcdef01234567" "match"

assert_contains "$SANDBOX/stderr.log" "ERROR: checksum verification failed for $TARBALL_NAME (release v3.0.0): the downloaded file has the SHA-256 $stub_tarball_hash, but release-checksums.txt at the action's ref records $another_hash for it." \
  "names the hash of the download and the committed hash"
assert_contains "$SANDBOX/stderr.log" "Refusing to install." \
  "says it refuses to install"
assert_contains "$SANDBOX/stderr.log" "the asset of the release was replaced after the release was made" \
  "says what a mismatch with the committed hash can mean"
assert_not_contains "$GH_LOG" ".sha256 --dir" \
  "does not fall back to the release's .sha256"
assert_failed_without_installing

echo
echo "Scenario DC: ACTION_REF is the exact release tag v3.0.0 and release-checksums.txt names 3.0.0; the release lists no .sha256"
SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS="$(checksums_file 3.0.0)" run_scenario "v3.0.0" "unlisted"

assert_verified_against_committed_checksums "v3.0.0"
assert_not_contains "$SANDBOX/stderr.log" "::notice::" \
  "prints no notice"

echo
echo "Scenario DD: ACTION_REF is v3 at the commit of 3.0.2, the newest v3 release; the release's .sha256 holds another hash"
SCENARIO_ACTION_VERSION=3.0.2 SCENARIO_CHECKSUMS="$(checksums_file 3.0.2)" \
  run_scenario "v3" "mismatch" "Linux" "X64" "$(releases_response \
  "$(release_entry v3.0.2)" \
  "$(release_entry v3.0.0)")"

assert_verified_against_committed_checksums "v3.0.2"
assert_contains "$GH_LOG" "gh api repos/test-owner/test-repo/releases?per_page=100 --paginate --jq" \
  "lists the releases to find the newest v3"

echo
echo "Scenario DE: ACTION_REF is v3 at the commit of 3.0.0 and v3.0.2 is the newest v3 release"
SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS="$(checksums_file 3.0.0 "$another_hash" "$another_hash")" \
  run_scenario "v3" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v3.0.2)" \
  "$(release_entry v3.0.0)")"

assert_resolved_major_ref_to "v3.0.2"
assert_says_checksums_come_from_release "v3.0.2" "release-checksums.txt at the action's ref is for v3.0.0, another release."

echo
echo "Scenario DF: ACTION_REF is v3 at the commit of 3.0.0, v3.0.2 is the newest v3 release and its .sha256 does not match"
SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS="$(checksums_file 3.0.0)" \
  run_scenario "v3" "mismatch" "Linux" "X64" "$(releases_response \
  "$(release_entry v3.0.2)" \
  "$(release_entry v3.0.0)")"

assert_contains "$SANDBOX/stderr.log" "ERROR: checksum verification failed for $(published_archive_name_of_release v3.0.2) (release v3.0.2). Refusing to install." \
  "fails on the release's own .sha256, though the committed hash of 3.0.0 equals the tarball's"
assert_failed_without_installing

echo
echo "Scenario DG: ACTION_REF is a branch whose Cargo.toml and release-checksums.txt name 3.0.0"
SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS="$(checksums_file 3.0.0)" run_scenario "main" "mismatch"

assert_verified_against_committed_checksums "v3.0.0"
assert_contains "$SANDBOX/stderr.log" "::notice::pg-migration-lint: the action ref 'main' resolves to the release that the Cargo.toml at that ref names, v3.0.0" \
  "still prints the notice about the release a branch installs"

echo
assert_refused_as_no_release_commit() {
  local ref="$1" names_the_release="${2-its Cargo.toml names}"

  assert_contains "$SANDBOX/stderr.log" "ERROR: the action ref '$ref' is not the commit of a release whose files were built: $names_the_release v3.0.2, but its release-checksums.txt holds the checksums of v3.0.0." \
    "says the ref is not the commit of a release with built files, and names both versions"
  assert_contains "$SANDBOX/stderr.log" "Nothing was installed." \
    "says nothing was installed"
  if [[ "$names_the_release" == "the tag names" ]]; then
    assert_contains "$SANDBOX/stderr.log" "Release v3.0.2 was merged without built files, or its tag was moved: use another release. Pin the action to that release's tag or commit SHA or to a major version tag (vN), or set the action's 'version' input to a published release." \
      "says the release has no built files and to use another one"
    assert_not_contains "$SANDBOX/stderr.log" "Pin the action to a release tag (vX.Y.Z)" \
      "does not tell a user who pinned a release tag to pin a release tag"
  else
    assert_contains "$SANDBOX/stderr.log" "Pin the action to a release tag (vX.Y.Z), to the commit SHA of one or to a major version tag (vN), or set the action's 'version' input to a published release." \
      "says what to pin instead"
  fi
  assert_not_contains "$SANDBOX/stdout.log" "is verified against" \
    "does not say the release is verified against anything"
  assert_stopped_before_any_gh_call
}

echo "Scenario DH: ACTION_REF is the release branch: its Cargo.toml names 3.0.2 and its release-checksums.txt still 3.0.0; the release's .sha256 matches"
SCENARIO_ACTION_VERSION=3.0.2 SCENARIO_CHECKSUMS="$(checksums_file 3.0.0 "$another_hash")" \
  run_scenario "release-please--branches--main" "match"

assert_refused_as_no_release_commit "release-please--branches--main"

echo
echo "Scenario DX: ACTION_REF is a commit SHA whose Cargo.toml names 3.0.2 and whose release-checksums.txt names 3.0.0 (a release merged without built files); the release's .sha256 matches"
SCENARIO_ACTION_VERSION=3.0.2 SCENARIO_CHECKSUMS="$(checksums_file 3.0.0)" \
  run_scenario "0123456789abcdef0123456789abcdef01234567" "match"

assert_refused_as_no_release_commit "0123456789abcdef0123456789abcdef01234567"

echo
echo "Scenario DZ: ACTION_REF is the exact release tag v3.0.2 and its release-checksums.txt names 3.0.0 (a release merged without built files); the release's .sha256 matches"
SCENARIO_ACTION_VERSION=3.0.2 SCENARIO_CHECKSUMS="$(checksums_file 3.0.0)" run_scenario "v3.0.2" "match"

assert_refused_as_no_release_commit "v3.0.2" "the tag names"

echo
echo "Scenario DY: ACTION_REF is a commit SHA whose Cargo.toml names 3.0.2 and whose release-checksums.txt names 3.0.0; version names 3.0.0"
SCENARIO_VERSION=3.0.0 SCENARIO_ACTION_VERSION=3.0.2 SCENARIO_CHECKSUMS="$(checksums_file 3.0.0)" \
  run_scenario "0123456789abcdef0123456789abcdef01234567" "mismatch"

assert_verified_against_committed_checksums "v3.0.0"

echo
echo "Scenario DI: version names 3.0.2 and release-checksums.txt names 3.0.0; ACTION_REF is a commit SHA of 3.0.0"
SCENARIO_VERSION=v3.0.2 SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS="$(checksums_file 3.0.0 "$another_hash")" \
  run_scenario "0123456789abcdef0123456789abcdef01234567" "match"

assert_installed_exactly "v3.0.2"
assert_says_checksums_come_from_release "v3.0.2" "release-checksums.txt at the action's ref is for v3.0.0, another release."

echo
echo "Scenario DJ: version names 3.0.0, the release that release-checksums.txt names; ACTION_REF is v3 and v3.0.2 exists"
SCENARIO_VERSION=3.0.0 SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS="$(checksums_file 3.0.0)" \
  run_scenario "v3" "mismatch" "Linux" "X64" "$(releases_response \
  "$(release_entry v3.0.2)" \
  "$(release_entry v3.0.0)")"

assert_verified_against_committed_checksums "v3.0.0"
assert_not_contains "$GH_LOG" "v3.0.2" \
  "does not touch the newer release"

echo
echo "Scenario DK: the checkout has no release-checksums.txt (every commit before the first release that has one)"
SCENARIO_ACTION_VERSION=3.0.0 run_scenario "0123456789abcdef0123456789abcdef01234567" "match"

assert_installed_without_listing_releases "v3.0.0"
assert_says_checksums_come_from_release "v3.0.0" "the action's ref has no release-checksums.txt."

echo
echo "Scenario DL: no release-checksums.txt and the release's .sha256 does not match"
SCENARIO_ACTION_VERSION=3.0.0 run_scenario "0123456789abcdef0123456789abcdef01234567" "mismatch"

assert_contains "$SANDBOX/stderr.log" "ERROR: checksum verification failed for $TARBALL_NAME (release v3.0.0). Refusing to install." \
  "fails on the release's own .sha256"
assert_failed_without_installing

echo
echo "Scenario DM: bridge is true; release-checksums.txt names 3.0.0 and both files match it; the release lists no .sha256 for either"
SCENARIO_BRIDGE=true SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS="$(checksums_file 3.0.0)" \
  run_scenario "0123456789abcdef0123456789abcdef01234567" "unlisted"

assert_verified_against_committed_checksums "v3.0.0" 2
assert_contains "$GH_LOG" "gh release download v3.0.0 --repo test-owner/test-repo --pattern $JAR_NAME --dir $(dirname "$BRIDGE_JAR") --clobber" \
  "downloads the bridge JAR of v3.0.0"
if [[ -f "$BRIDGE_JAR" && "$(cat "$BRIDGE_JAR")" == "fake-jar-contents" ]]; then
  pass "the bridge JAR of the release is installed"
else
  fail "the bridge JAR of the release is installed (not found, or other contents, at $BRIDGE_JAR)"
fi
if [[ "$(cat "$GITHUB_ENV_FILE")" == "PG_MIGRATION_LINT_BRIDGE_JAR=$BRIDGE_JAR" ]]; then
  pass "writes the JAR's path to \$GITHUB_ENV as PG_MIGRATION_LINT_BRIDGE_JAR, and nothing else"
else
  fail "writes the JAR's path to \$GITHUB_ENV as PG_MIGRATION_LINT_BRIDGE_JAR, and nothing else"
fi

echo
echo "Scenario DN: bridge is true; the release's JAR is not the committed one, and the release's .sha256 matches the JAR"
SCENARIO_BRIDGE=true SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS="$(checksums_file 3.0.0 "$stub_tarball_hash" "$another_hash")" \
  SCENARIO_JAR_SHA256_MODE=match SCENARIO_STALE_JAR=1 \
  run_scenario "0123456789abcdef0123456789abcdef01234567" "match"

assert_contains "$SANDBOX/stderr.log" "ERROR: checksum verification failed for $JAR_NAME (release v3.0.0): the downloaded file has the SHA-256 $stub_jar_hash, but release-checksums.txt at the action's ref records $another_hash for it." \
  "names the hash of the downloaded JAR and the committed hash"
assert_not_contains "$GH_LOG" ".sha256 --dir" \
  "does not fall back to the release's .sha256"
assert_failed_without_installing
assert_no_bridge_jar_handed_over

echo
echo "Scenario DO: bridge is false; the committed hash of the JAR is not the release's JAR's"
SCENARIO_BRIDGE=false SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS="$(checksums_file 3.0.0 "$stub_tarball_hash" "$another_hash")" \
  run_scenario "0123456789abcdef0123456789abcdef01234567" "match"

assert_verified_against_committed_checksums "v3.0.0"
assert_not_contains "$GH_LOG" "--pattern $JAR_NAME" \
  "does not download the JAR"

echo
echo "Scenario DP: release-checksums.txt names 3.0.0 and the release has no tarball (yet)"
SCENARIO_TARBALL_MODE=unlisted SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS="$(checksums_file 3.0.0)" \
  run_scenario "0123456789abcdef0123456789abcdef01234567" "unlisted"

assert_contains "$SANDBOX/stderr.log" "release v3.0.0 of test-owner/test-repo has no $TARBALL_NAME asset." \
  "says the release has no tarball"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

# Writes to the given file a release-checksums.txt that is well formed but
# for the named fault.
malformed_checksums_case() {
  local version_line="version 3.0.0" source_line="source $a_source_id" run_line="run 4242"
  local tarball_line="$stub_tarball_hash  $TARBALL_NAME" jar_line="$stub_jar_hash  $JAR_NAME"

  case "$1" in
    "an empty file") : > "$2" ;;
    "no version line") printf '%s\n' "$source_line" "$run_line" "$tarball_line" "$jar_line" > "$2" ;;
    "no source line") printf '%s\n' "$version_line" "$run_line" "$tarball_line" "$jar_line" > "$2" ;;
    "no run line") printf '%s\n' "$version_line" "$source_line" "$tarball_line" "$jar_line" > "$2" ;;
    "no line for the tarball") printf '%s\n' "$version_line" "$source_line" "$run_line" "$jar_line" > "$2" ;;
    "no line for the JAR") printf '%s\n' "$version_line" "$source_line" "$run_line" "$tarball_line" > "$2" ;;
    "two version lines") printf '%s\n' "$version_line" "version 3.0.2" "$source_line" "$run_line" "$tarball_line" "$jar_line" > "$2" ;;
    "two run lines") printf '%s\n' "$version_line" "$source_line" "$run_line" "run 4343" "$tarball_line" "$jar_line" > "$2" ;;
    "two lines for the tarball") printf '%s\n' "$version_line" "$source_line" "$run_line" "$tarball_line" "$another_hash  $TARBALL_NAME" "$jar_line" > "$2" ;;
    "a version with a v") printf '%s\n' "version v3.0.0" "$source_line" "$run_line" "$tarball_line" "$jar_line" > "$2" ;;
    "a version with a pre-release suffix") printf '%s\n' "version 3.0.0-rc.1" "$source_line" "$run_line" "$tarball_line" "$jar_line" > "$2" ;;
    "a version with a digit that is not ASCII") printf '%s\n' "version ٣.0.0" "$source_line" "$run_line" "$tarball_line" "$jar_line" > "$2" ;;
    "a run id with a leading zero") printf '%s\n' "$version_line" "$source_line" "run 04242" "$tarball_line" "$jar_line" > "$2" ;;
    "a run id that is no number") printf '%s\n' "$version_line" "$source_line" "run 42a2" "$tarball_line" "$jar_line" > "$2" ;;
    "a hash in upper case") printf '%s\n' "$version_line" "$source_line" "$run_line" "${stub_tarball_hash^^}  $TARBALL_NAME" "$jar_line" > "$2" ;;
    "a hash that lacks its last digit") printf '%s\n' "$version_line" "$source_line" "$run_line" "${stub_tarball_hash%?}  $TARBALL_NAME" "$jar_line" > "$2" ;;
    "a NUL byte inside a hash")
      printf '%s\n' "$version_line" "$source_line" "$run_line" > "$2"
      printf '%s\0%s  %s\n' "${stub_tarball_hash:0:32}" "${stub_tarball_hash:32}" "$TARBALL_NAME" >> "$2"
      printf '%s\n' "$jar_line" >> "$2"
      ;;
    "one space between hash and name") printf '%s\n' "$version_line" "$source_line" "$run_line" "$stub_tarball_hash $TARBALL_NAME" "$jar_line" > "$2" ;;
    "the tarball of another version") printf '%s\n' "$version_line" "$source_line" "$run_line" "$stub_tarball_hash  $(published_archive_name_of_release v3.0.2)" "$jar_line" > "$2" ;;
    "the tarball under the name it had before v3.0.0") printf '%s\n' "$version_line" "$source_line" "$run_line" "$stub_tarball_hash  $ARCHIVE_NAME_BEFORE_V3" "$jar_line" > "$2" ;;
    "the tarball of another version before the version line") printf '%s\n' "$stub_tarball_hash  $(published_archive_name_of_release v3.0.2)" "$version_line" "$source_line" "$run_line" "$jar_line" > "$2" ;;
    "the tarballs of two versions") printf '%s\n' "$version_line" "$source_line" "$run_line" "$tarball_line" "$stub_tarball_hash  $(published_archive_name_of_release v3.0.2)" "$jar_line" > "$2" ;;
    "the hash of another file as well") printf '%s\n' "$version_line" "$source_line" "$run_line" "$tarball_line" "$jar_line" "$another_hash  pg-migration-lint" > "$2" ;;
    "a line of another shape") printf '%s\n' "$version_line" "$source_line" "$run_line" "$tarball_line" "$jar_line" "SHA256 ($TARBALL_NAME) = $stub_tarball_hash" > "$2" ;;
    "a blank line") printf '%s\n' "$version_line" "" "$source_line" "$run_line" "$tarball_line" "$jar_line" > "$2" ;;
    "CRLF line ends") printf '%s\r\n' "$version_line" "$source_line" "$run_line" "$tarball_line" "$jar_line" > "$2" ;;
    "a carriage return at the end of a comment line") printf '%s\n' $'# a comment\r' "$version_line" "$source_line" "$run_line" "$tarball_line" "$jar_line" > "$2" ;;
    "a carriage return inside a comment line") printf '%s\n' $'# a comment\rversion 3.0.2' "$version_line" "$source_line" "$run_line" "$tarball_line" "$jar_line" > "$2" ;;
    "no newline after the last line")
      printf '%s\n' "$version_line" "$source_line" "$run_line" "$tarball_line" > "$2"
      printf '%s' "$jar_line" >> "$2"
      ;;
    "more lines than a checksums file has")
      printf '%s\n' "$version_line" "$source_line" "$run_line" "$tarball_line" "$jar_line" > "$2"
      for _ in {1..40}; do echo "# padding" >> "$2"; done
      ;;
    *) echo "malformed_checksums_case: unknown case: $1" >&2; exit 99 ;;
  esac
}

for malformed in "an empty file" "no version line" "no source line" "no run line" "no line for the tarball" "no line for the JAR" \
  "two version lines" "two run lines" "two lines for the tarball" "a version with a v" "a version with a pre-release suffix" \
  "a version with a digit that is not ASCII" "a run id with a leading zero" "a run id that is no number" \
  "a hash in upper case" "a hash that lacks its last digit" "a NUL byte inside a hash" "one space between hash and name" \
  "the tarball of another version" "the tarball under the name it had before v3.0.0" \
  "the tarball of another version before the version line" "the tarballs of two versions" \
  "the hash of another file as well" "a line of another shape" "a blank line" "CRLF line ends" \
  "a carriage return at the end of a comment line" "a carriage return inside a comment line" \
  "no newline after the last line" "more lines than a checksums file has"; do
  echo
  echo "Scenario DQ: release-checksums.txt is malformed ($malformed); the release's .sha256 matches"
  malformed_file="$(mktemp)"
  malformed_checksums_case "$malformed" "$malformed_file"
  SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS="$malformed_file" \
    run_scenario "0123456789abcdef0123456789abcdef01234567" "match"

  assert_contains "$SANDBOX/stderr.log" "ERROR: release-checksums.txt at the action's ref cannot be read as the checksums of a release:" \
    "says the checksums file cannot be read"
  assert_contains "$SANDBOX/stderr.log" "Nothing was installed." \
    "says nothing was installed"
  assert_stopped_before_any_gh_call
  case "$malformed" in
    "a NUL byte inside a hash") expected_reason="of a release: it holds a NUL byte." ;;
    "no newline after the last line") expected_reason="of a release: line 5, the last, is not ended by a newline." ;;
    "a version with a digit that is not ASCII") expected_reason="of a release: line 1 names a version that is not a plain X.Y.Z release version." ;;
    "no run line") expected_reason="of a release: it has no run line." ;;
    "CRLF line ends" | "a carriage return at the end of a comment line" | "a carriage return inside a comment line")
      expected_reason="of a release: line 1 holds a carriage return." ;;
    "two run lines") expected_reason="of a release: line 4 is a second run line." ;;
    "two lines for the tarball") expected_reason="of a release: line 5 is a second line for $TARBALL_NAME." ;;
    "the tarball of another version") expected_reason="of a release: line 4 gives the hash of $(published_archive_name_of_release v3.0.2), which is neither $TARBALL_NAME, the archive of version 3.0.0, nor $JAR_NAME." ;;
    "the tarball under the name it had before v3.0.0") expected_reason="of a release: line 4 gives the hash of $ARCHIVE_NAME_BEFORE_V3, which is neither $TARBALL_NAME, the archive of version 3.0.0, nor $JAR_NAME." ;;
    "the tarball of another version before the version line") expected_reason="of a release: line 1 gives the hash of $(published_archive_name_of_release v3.0.2), which is neither $TARBALL_NAME, the archive of version 3.0.0, nor $JAR_NAME." ;;
    "the tarballs of two versions") expected_reason="of a release: lines 4 and 5 give the hashes of two files that are not $JAR_NAME, and a release has one archive." ;;
    "the hash of another file as well") expected_reason="of a release: lines 4 and 6 give the hashes of two files that are not $JAR_NAME, and a release has one archive." ;;
    "no line for the tarball") expected_reason="of a release: it has no line for $TARBALL_NAME." ;;
    "a run id with a leading zero" | "a run id that is no number") expected_reason="of a release: line 3 is not a comment, a version line, a source line, a run line or a SHA-256 line as sha256sum writes it." ;;
    *) expected_reason="" ;;
  esac
  if [[ -n "$expected_reason" ]]; then
    assert_contains "$SANDBOX/stderr.log" "$expected_reason" "gives the reason"
  fi
done

echo
echo "Scenario DR: release-checksums.txt is malformed and version names another release, which the file would not be used for"
SCENARIO_VERSION=v3.0.2 SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS="$(file_with_lines "version 3.0.0")" \
  run_scenario "0123456789abcdef0123456789abcdef01234567" "match"

assert_contains "$SANDBOX/stderr.log" "ERROR: release-checksums.txt at the action's ref cannot be read as the checksums of a release: it has no source line." \
  "says what the file lacks"
assert_stopped_before_any_gh_call

echo
echo "Scenario DS: release-checksums.txt is a directory"
SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS=directory run_scenario "0123456789abcdef0123456789abcdef01234567" "match"

assert_contains "$SANDBOX/stderr.log" "ERROR: release-checksums.txt at the action's ref cannot be read as the checksums of a release: it is not a readable regular file." \
  "says the file is no regular file"
assert_stopped_before_any_gh_call

echo
echo "Scenario DT: bridge is true, release-checksums.txt is malformed and the bridge directory already holds a JAR"
SCENARIO_BRIDGE=true SCENARIO_STALE_JAR=1 SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS="$(file_with_lines "version 3.0.0")" \
  SCENARIO_JAR_SHA256_MODE=match run_scenario "v3.0.0" "match"

assert_stopped_before_any_gh_call
assert_no_bridge_jar_handed_over

echo
echo "Scenario DW: release-checksums.txt is a symbolic link to a file that does not exist"
SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS=dangling-symlink run_scenario "0123456789abcdef0123456789abcdef01234567" "match"

assert_contains "$SANDBOX/stderr.log" "ERROR: release-checksums.txt at the action's ref cannot be read as the checksums of a release: it is not a readable regular file." \
  "says the file is no regular file, and does not take the link for a missing file"
assert_stopped_before_any_gh_call

echo
echo "Scenario DU: release-checksums.txt has its lines in another order, with comments"
unordered_file="$(mktemp)"
printf '%s\n' "$stub_jar_hash  $JAR_NAME" "# a comment" "source $a_source_id" "$stub_tarball_hash  $TARBALL_NAME" "#" "run 4242" "version 3.0.0" > "$unordered_file"
SCENARIO_ACTION_VERSION=3.0.0 SCENARIO_CHECKSUMS="$unordered_file" run_scenario "v3.0.0" "mismatch"

assert_verified_against_committed_checksums "v3.0.0"

echo
echo "Scenario DV: a release-checksums.txt that the library prints is read back with the same values"
printed_checksums_are_read_back() (
  # shellcheck source=scripts/release-checksums.sh
  source "$release_checksums_library"
  printed_file="$(mktemp)"
  print_release_checksums "3.1.2" "$a_source_id" "4242" "$stub_tarball_hash" "$stub_jar_hash" > "$printed_file" \
    && read_release_checksums "$printed_file" \
    && [[ "$RELEASE_CHECKSUMS_VERSION" == "3.1.2" && "$RELEASE_CHECKSUMS_SOURCE" == "$a_source_id" && "$RELEASE_CHECKSUMS_RUN_ID" == "4242" ]] \
    && [[ "$RELEASE_CHECKSUMS_ARCHIVE_HASH" == "$stub_tarball_hash" && "$RELEASE_CHECKSUMS_JAR_HASH" == "$stub_jar_hash" ]] \
    && [[ "$(grep -c "^$stub_tarball_hash  pg-migration-lint-3.1.2-x86_64-unknown-linux-musl.tar.gz\$" "$printed_file")" -eq 1 ]] \
    && [[ "$(grep -c "^$stub_jar_hash  $JAR_NAME\$" "$printed_file")" -eq 1 ]]
)
printer_refuses() (
  # shellcheck source=scripts/release-checksums.sh
  source "$release_checksums_library"
  [[ -z "$(print_release_checksums "$@" || true)" ]] && ! print_release_checksums "$@" > /dev/null
)

if printed_checksums_are_read_back; then
  pass "the reader gives the values that were printed, and the hash lines are the ones sha256sum writes"
else
  fail "the reader gives the values that were printed, and the hash lines are the ones sha256sum writes"
fi
if printer_refuses "v3.1.2" "$a_source_id" "4242" "$stub_tarball_hash" "$stub_jar_hash"; then
  pass "prints nothing for a version with a v"
else
  fail "prints nothing for a version with a v"
fi
if printer_refuses "3.1.2" "$a_source_id" "4242" "${stub_tarball_hash^^}" "$stub_jar_hash"; then
  pass "prints nothing for a hash in upper case"
else
  fail "prints nothing for a hash in upper case"
fi
if printer_refuses "3.1.2" "$a_source_id" "run-4242" "$stub_tarball_hash" "$stub_jar_hash"; then
  pass "prints nothing for a run id that is no number"
else
  fail "prints nothing for a run id that is no number"
fi

echo
if [[ "$failures" -eq 0 ]]; then
  echo "All checks passed."
  exit 0
else
  echo "$failures check(s) failed."
  exit 1
fi
