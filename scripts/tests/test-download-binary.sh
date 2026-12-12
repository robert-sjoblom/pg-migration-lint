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
#      branch or a commit SHA, to the newest such release of any major, with
#      a notice; failing clearly when there is none or a lookup fails;
#   2. it invokes `gh` with the right --repo / --pattern;
#   3. it extracts the tarball and chmods the binary executable, unless
#      a download or checksum verification failed, in which case it must not.
#   4. checksum verification behaves correctly: a matching .sha256 lets the
#      install proceed; a mismatching one, or a listed one that cannot be
#      downloaded, hard-fails before extraction; a release without one
#      installs unverified with a warning only when it is older than v2.16.0,
#      and is an error otherwise.
#   5. a runner other than Linux x86_64, or a missing RUNNER_OS /
#      RUNNER_ARCH, fails with a clear error before any `gh` call.
#   6. a missing `gh` or `sha256sum` fails with an error naming the tool.
#   7. the action's `version` input (BINARY_VERSION) chooses the release
#      whatever the ref is, written `vX.Y.Z` or `X.Y.Z`, and behaves like an
#      exact release tag: that release or a failure, never a release listing.
#      A value of any other shape, or a version older than v2.16.0, fails
#      before any `gh` call and runs nothing.
#
# Needs `jq`: the gh stub runs the script's own `--jq` filters with it.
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
# uploaded yet) or `no-checksum` (the binary is uploaded, its .sha256 not
# yet, or never, as on releases before v2.16.0).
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

# Runs download-binary.sh once, in a fresh sandbox, with the given
# ACTION_REF, GH_STUB_SHA256_MODE and, optionally, RUNNER_OS / RUNNER_ARCH
# (default Linux / X64; an empty value leaves that variable unset) and a
# GH_STUB_RELEASES_RESPONSE for `gh api` to answer with. A caller can also
# prefix the call with SCENARIO_TARBALL_MODE (GH_STUB_TARBALL_MODE),
# SCENARIO_RELEASE_VIEW_ERROR (GH_STUB_RELEASE_VIEW_ERROR) or SCENARIO_PATH
# (the whole PATH, instead of the stub directory in front of the caller's
# PATH) or SCENARIO_VERSION (BINARY_VERSION, the action's `version` input;
# empty without it, as action.yml passes an input that is not set). Leaves
# behind (as globals for the caller to inspect):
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

  set +e
  PATH="${SCENARIO_PATH:-$stub_bin_dir:$PATH}" \
    GH_STUB_LOG="$GH_LOG" \
    GH_STUB_KNOWN_TAGS="v2.15.0 v2.16.0 v2.16.2 v2.17.0 v9.9.9" \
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
    "$download_binary" > "$SANDBOX/stdout.log" 2>"$SANDBOX/stderr.log"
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

if [[ "$RUN_EXIT" -eq 0 ]]; then
  pass "script exits 0"
else
  fail "script exits 0 (got $RUN_EXIT)"
  sed 's/^/    stderr: /' "$SANDBOX/stderr.log"
fi

assert_contains "$GH_LOG" "gh release view v2.15.0 --repo test-owner/test-repo --json assets" \
  "reads the asset list of the pinned release tag"
assert_not_contains "$SANDBOX/stderr.log" "::notice::" \
  "does not announce a fallback to the newest release"
assert_not_contains "$GH_LOG" "gh api" \
  "does not list releases when the pinned ref is an exact release tag"
assert_contains "$GH_LOG" "gh release download v2.15.0 --repo test-owner/test-repo --pattern pg-migration-lint-x86_64-linux.tar.gz --dir $INSTALL_DIR --clobber" \
  "invokes gh release download with the right tag/repo/pattern"
assert_not_contains "$GH_LOG" "--pattern pg-migration-lint-x86_64-linux.tar.gz.sha256" \
  "does not try to download a .sha256 asset the release does not list"
assert_contains "$SANDBOX/stderr.log" "predates checksum publishing" \
  "warns that this release predates checksum publishing"

if [[ -x "$INSTALL_DIR/pg-migration-lint" ]]; then
  pass "extracted binary exists and is executable"
else
  fail "extracted binary exists and is executable (not found or not +x at $INSTALL_DIR/pg-migration-lint)"
fi

assert_contains "$GITHUB_PATH_FILE" "$INSTALL_DIR" \
  "adds the install directory to \$GITHUB_PATH"

echo
echo "Scenario B: ACTION_REF is a branch (main); installs the newest release of any major, with a notice"
run_scenario "main" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v2.16.2)" \
  "$(release_entry v9.9.9)" \
  "$(release_entry v2.15.0 no-checksum)")"

assert_installed_from_release_list "v9.9.9"
assert_not_contains "$GH_LOG" "gh release view main" \
  "does not look the branch name up as a release"
assert_contains "$SANDBOX/stderr.log" "::notice::pg-migration-lint: the action ref 'main' is neither a release tag (vX.Y.Z) nor a major version tag (vN), so the newest published release, v9.9.9, is installed." \
  "prints a notice naming the release it picked and why"
assert_contains "$SANDBOX/stderr.log" "set the action's 'version' input (for example 'version: v9.9.9')" \
  "the notice says the version input chooses the release"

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
assert_not_contains "$SANDBOX/stderr.log" "predates checksum publishing" \
  "does not warn about a missing checksum when one was verified"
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
assert_not_contains "$SANDBOX/stderr.log" "predates checksum publishing" \
  "does not take the failed download for a release without a checksum"
assert_failed_without_installing

echo
echo "Scenario S: no .sha256 asset listed on a release from v2.16.0 on (v2.17.0)"
run_scenario "v2.17.0" "unlisted"

assert_contains "$SANDBOX/stderr.log" "release v2.17.0 of test-owner/test-repo has no pg-migration-lint-x86_64-linux.tar.gz.sha256 asset, which every release from v2.16.0 on must have" \
  "says the release must have a checksum"
assert_not_contains "$SANDBOX/stderr.log" "predates checksum publishing" \
  "does not call the release older than checksum publishing"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

echo
echo "Scenario T: ACTION_REF is a commit SHA; the newest releases have no assets or no .sha256 yet, or are a draft or a prerelease"
run_scenario "177bf30c259b67837a30ce9d0ac741df6f763d6b" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v9.9.9 no-binary)" \
  "$(release_entry v3.1.0 draft)" \
  "$(release_entry v3.0.0 prerelease)" \
  "$(release_entry v2.17.0 no-checksum)" \
  "$(release_entry v2.16.2)" \
  "$(release_entry v2.15.0 no-checksum)")"

assert_installed_from_release_list "v2.16.2"
assert_not_contains "$GH_LOG" "gh release download v9.9.9" \
  "does not download the newest release, whose assets are not uploaded yet"
assert_not_contains "$GH_LOG" "gh release download v2.17.0" \
  "does not download the release whose checksum is not uploaded yet"
assert_contains "$SANDBOX/stderr.log" "so the newest published release, v2.16.2, is installed" \
  "prints a notice naming the release it picked"
assert_contains "$SANDBOX/stderr.log" "set the action's 'version' input (for example 'version: v2.16.2')" \
  "the notice says the version input chooses the release"

echo
echo "Scenario U: ACTION_REF is a branch and listing the releases fails (API error)"
run_scenario "main" "match" "Linux" "X64" "HTTP 502: Bad Gateway"

assert_contains "$SANDBOX/stderr.log" "could not list the releases of test-owner/test-repo to find the newest one for the ref 'main'" \
  "says the release listing failed"
assert_contains "$SANDBOX/stderr.log" "HTTP 502: Bad Gateway" \
  "shows gh's own error"
assert_not_contains "$GH_LOG" "gh release download" \
  "downloads nothing"
assert_failed_without_installing

echo
echo "Scenario V: ACTION_REF is a branch and no release has both assets"
run_scenario "main" "match" "Linux" "X64" "$(releases_response \
  "$(release_entry v2.17.0 no-binary)" \
  "$(release_entry v2.15.0 no-checksum)")"

assert_contains "$SANDBOX/stderr.log" "test-owner/test-repo has no published release with both" \
  "says no release can be installed"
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

assert_installed_exactly() {
  local expected_tag="$1"

  if [[ "$RUN_EXIT" -eq 0 ]]; then
    pass "script exits 0"
  else
    fail "script exits 0 (got $RUN_EXIT)"
    sed 's/^/    stderr: /' "$SANDBOX/stderr.log"
  fi

  assert_not_contains "$GH_LOG" "gh api" \
    "does not list releases"
  assert_not_contains "$SANDBOX/stderr.log" "::notice::" \
    "does not announce a fallback to the newest release"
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
  assert_not_contains "$SANDBOX/stderr.log" "Installing pg-migration-lint without verification" \
    "does not install without verification"
  assert_stopped_before_any_gh_call
done

echo
echo "Scenario AI: version names a release from v2.16.0 on whose .sha256 is not listed"
SCENARIO_VERSION="v2.17.0" run_scenario "$commit_sha_ref" "unlisted"

assert_contains "$SANDBOX/stderr.log" "which every release from v2.16.0 on must have" \
  "says the release must have a checksum"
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

echo
if [[ "$failures" -eq 0 ]]; then
  echo "All checks passed."
  exit 0
else
  echo "$failures check(s) failed."
  exit 1
fi
