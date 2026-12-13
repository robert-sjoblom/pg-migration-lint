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
#
#   8. the version the script reads from this repository's Cargo.toml is
#      the one `cargo metadata` reports, and a manifest with a multi-line
#      string, or a brace in its package table, where a multi-line inline
#      table would start, which the script's line-based reader cannot
#      follow, gives no version at all instead of a wrong one. A version
#      with a pre-release or build suffix names no release and fails too.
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
gh_stub="$script_dir/gh-stub.sh"

if ! command -v jq >/dev/null; then
  echo "test-download-binary.sh needs jq: the gh stub runs download-binary.sh's --jq filter with it. Install jq and run it again." >&2
  exit 1
fi

if ! command -v cargo >/dev/null; then
  echo "test-download-binary.sh needs cargo: it compares the version download-binary.sh reads from Cargo.toml with the one cargo metadata reports. Install cargo and run it again." >&2
  exit 1
fi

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

# One entry of a `gh api repos/<repo>/releases` response. The kind is
# `published` (the default: a full release with the binary and its
# checksum), `draft`, `prerelease`, `no-binary` (published, but no assets
# uploaded yet), `no-checksum` (the binary is uploaded, its .sha256 not
# yet, or never, as on releases before v2.16.0) or `checksum-only` (the
# .sha256 is uploaded, the binary is not).
release_entry() {
  local tag="$1" kind="${2:-published}"
  local draft=false prerelease=false
  local assets='[{"name": "liquibase-bridge.jar"}, {"name": "pg-migration-lint-x86_64-linux.tar.gz"}, {"name": "pg-migration-lint-x86_64-linux.tar.gz.sha256"}]'
  case "$kind" in
    published) ;;
    draft) draft=true ;;
    prerelease) prerelease=true ;;
    no-binary) assets='[]' ;;
    no-checksum) assets='[{"name": "liquibase-bridge.jar"}, {"name": "pg-migration-lint-x86_64-linux.tar.gz"}]' ;;
    checksum-only) assets='[{"name": "liquibase-bridge.jar"}, {"name": "pg-migration-lint-x86_64-linux.tar.gz.sha256"}]' ;;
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
# named `leftover`).
#
# The script runs from a copy in the sandbox that stands in for the action's
# checkout, so the Cargo.toml it reads its own version from is the
# scenario's: by default one whose package version is 2.17.0. Prefix the
# call with SCENARIO_ACTION_VERSION for another package version, or with
# SCENARIO_ACTION_MANIFEST for a manifest file to copy instead (`absent`:
# the checkout has no Cargo.toml). The script is started the way action.yml
# starts it, through $GITHUB_ACTION_PATH, from a working directory outside
# the checkout.
#
# Leaves behind (as globals for the caller to inspect):
#   SANDBOX        sandbox root for this run
#   GH_LOG         path to this run's gh-invocation log
#   INSTALL_DIR    where download-binary.sh should have installed the binary
#   GITHUB_PATH_FILE  path standing in for the runner's $GITHUB_PATH
#   RUN_EXIT       exit code of download-binary.sh
run_scenario() {
  local ref="$1" sha256_mode="$2" runner_os="${3-Linux}" runner_arch="${4-X64}" releases_response="${5-}"

  SANDBOX="$(mktemp -d)"
  GH_LOG="$SANDBOX/gh-invocations.log"
  : > "$GH_LOG"
  GITHUB_PATH_FILE="$SANDBOX/github-path"
  : > "$GITHUB_PATH_FILE"
  INSTALL_DIR="$SANDBOX/runner-temp/pg-migration-lint-bin"

  local stub_bin_dir="$SANDBOX/bin"
  mkdir -p "$stub_bin_dir"
  ln -sf "$gh_stub" "$stub_bin_dir/gh"

  local action_checkout="$SANDBOX/action"
  mkdir -p "$action_checkout/scripts"
  cp "$download_binary" "$action_checkout/scripts/download-binary.sh"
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

  local consumer_workspace="$SANDBOX/workspace"
  mkdir -p "$consumer_workspace"

  set +e
  (
  cd "$consumer_workspace"
  PATH="${SCENARIO_PATH:-$stub_bin_dir:$PATH}" \
    GITHUB_ACTION_PATH="$action_checkout" \
    GH_STUB_LOG="$GH_LOG" \
    GH_STUB_KNOWN_TAGS="v2.15.0 v2.16.0 v2.16.2 v2.17.0 v3.0.0 v3.0.2 v3.1.2 v3.2.0 v9.9.9" \
    GH_STUB_SHA256_MODE="$sha256_mode" \
    ACTION_REPOSITORY="test-owner/test-repo" \
    ACTION_REF="$ref" \
    BINARY_VERSION="${SCENARIO_VERSION-}" \
    GH_TOKEN="fake-token-for-test" \
    GITHUB_PATH="$GITHUB_PATH_FILE" \
    RUNNER_TEMP="$SANDBOX/runner-temp" \
    env -u RUNNER_OS -u RUNNER_ARCH -u GH_STUB_RELEASES_RESPONSE \
    -u GH_STUB_TARBALL_MODE -u GH_STUB_RELEASE_VIEW_ERROR \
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
  assert_contains "$GH_LOG" "gh release download $expected_tag --repo test-owner/test-repo --pattern pg-migration-lint-x86_64-linux.tar.gz --dir $INSTALL_DIR --clobber" \
    "downloads $expected_tag"
  assert_contains "$GH_LOG" "gh release download $expected_tag --repo test-owner/test-repo --pattern pg-migration-lint-x86_64-linux.tar.gz.sha256 --dir $INSTALL_DIR --clobber" \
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
  assert_contains "$GH_LOG" "gh release download $expected_tag --repo test-owner/test-repo --pattern pg-migration-lint-x86_64-linux.tar.gz --dir $INSTALL_DIR --clobber" \
    "downloads $expected_tag"
  assert_contains "$GH_LOG" "gh release download $expected_tag --repo test-owner/test-repo --pattern pg-migration-lint-x86_64-linux.tar.gz.sha256 --dir $INSTALL_DIR --clobber" \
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

assert_contains "$SANDBOX/stderr.log" "test-owner/test-repo has no published v4.x.y release" \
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
readonly releases_with_a_newer_one="$(releases_response \
  "$(release_entry v9.9.9)" \
  "$(release_entry v2.17.0)" \
  "$(release_entry v2.16.2)")"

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

  assert_contains "$SANDBOX/stderr.log" "ERROR: the 'version' input of the pg-migration-lint action must be a release version such as v2.16.2 or 2.16.2" \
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

readonly releases_of_three_majors="$(releases_response \
  "$(release_entry v4.0.0)" \
  "$(release_entry v3.0.2)" \
  "$(release_entry v3.0.0)" \
  "$(release_entry v30.1.0)" \
  "$(release_entry v2.17.0)")"
readonly releases_with_a_newer_v3_minor="$(releases_response \
  "$(release_entry v4.0.0)" \
  "$(release_entry v3.2.0)" \
  "$(release_entry v3.1.2)" \
  "$(release_entry v3.0.0)")"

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

assert_contains "$SANDBOX/stderr.log" "ERROR: test-owner/test-repo has no published v3.x.y release with both pg-migration-lint-x86_64-linux.tar.gz and pg-migration-lint-x86_64-linux.tar.gz.sha256 assets" \
  "says no v3 release has both assets"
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
    ! -name pg-migration-lint-x86_64-linux.tar.gz \
    ! -name pg-migration-lint-x86_64-linux.tar.gz.sha256 \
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

for missing_tool in sort grep; do
  echo
  echo "Scenario BE: $missing_tool is not installed"
  other_tool=grep
  [[ "$missing_tool" == grep ]] && other_tool=sort
  path_without_tool="$(directory_with_only env bash tar sha256sum "$other_tool")"
  ln -s "$gh_stub" "$path_without_tool/gh"
  SCENARIO_PATH="$path_without_tool" run_scenario "v2.16.2" "match"

  assert_contains "$SANDBOX/stderr.log" "ERROR: $missing_tool is not installed or not on PATH." \
    "names $missing_tool as the missing tool"
  assert_stopped_before_any_gh_call
done

echo
if [[ "$failures" -eq 0 ]]; then
  echo "All checks passed."
  exit 0
else
  echo "$failures check(s) failed."
  exit 1
fi
