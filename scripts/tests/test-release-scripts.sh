#!/usr/bin/env bash
#
# test-release-scripts.sh: test for the scripts in scripts/release/, the
# steps of .github/workflows/prepare-release.yml, which builds the files of
# a release in the release pull request and commits their checksums, and of
# .github/workflows/release-please.yml, which keeps the pull request's
# status honest and publishes exactly those files after the merge.
#
# Like test-download-binary.sh it is a self-contained bash script. It shadows
# `gh` on PATH with gh-release-stub.sh (no network access), builds scratch
# git repositories for the scripts that read one, and asserts:
#   1. the source id (source-id.sh) of a tree does not depend on
#      release-checksums.txt and does depend on every other tracked file;
#   2. merge-release-pr.sh gives the tree, and the source id, that squash
#      merging the release pull request gives, also when the pull request's
#      branch lags the base branch and after the checksum commit is on it;
#   3. find-release-pr.sh takes only one open pull request of this
#      repository with release-please's label and branch name;
#   4. candidate-state.sh says the pull request is current only when it
#      holds checksums for the same version and sources and the workflow run
#      they name still has their artifact and is one that builds release
#      files: a run of the prepare workflow, started by hand on the base
#      branch of this repository at a commit in the base branch's history
#      that has the same workflows and scripts;
#      otherwise it says why not;
#   5. pack-release-files.sh writes the archive, named for the version, the
#      JAR and a release-checksums.txt with their hashes, and names the
#      artifact after that file;
#   6. commit-checksums.sh puts one commit with only release-checksums.txt on
#      top of the head the files were built for, without force, commits to no
#      other branch, and fails without committing when a branch has moved;
#   7. locate-release-files.sh and verify-release-files.sh let a release be
#      published only from a tagged commit whose release-checksums.txt names
#      the tag's version and the commit's own sources, only from the
#      workflow run that file names, only when that run is one that builds
#      release files, and only the files that have the committed hashes,
#      the archive under the name of the tag's version;
#      every failure says that nothing was published and what the maintainer
#      does next;
#   8. check-release-pr-files.sh passes a release pull request that changes
#      only the files of a release, and names any other file;
#   9. check-checksums-untouched.sh fails a pull request that adds, changes,
#      deletes or renames release-checksums.txt unless it comes from a
#      release-please branch of this repository;
#  10. choose-release-tag.sh takes the tag release-please reported after a
#      push and the typed tag when the workflow is started by hand on the
#      default branch, and nothing that is not vX.Y.Z;
#  11. check-default-branch.sh passes on the default branch and on no other
#      ref, also not a tag of the same name;
#  12. report-candidate-status.sh sets the status to success only for a
#      current pull request and to pending, with what to do, otherwise, and
#      to pending for a current one whose advisory checks are still to run;
#      set-commit-status.sh sets success only on a commit whose advisory
#      record (the status release-advisories of that same commit) is
#      success, failure when the record is failure, and pending when it is
#      pending or missing, so that after a failed advisory check neither a
#      re-run of the job that runs on a push nor a pair of pushes that
#      leaves the tree as it was gives success; record-advisory-checks.sh
#      writes the record: pending when a run starts, success when its checks
#      passed, failure when an advisory job failed in the first attempt;
#  13. check-run-is-at-base-head.sh passes only while the base branch is at
#      the commit the workflow run was started for;
#  14. export-build-tree.sh makes the tree the release files are built in
#      from git's objects, without a work tree of the merge: exactly the
#      files the source id covers, byte for byte, and no release-checksums.txt
#      anywhere; check-no-checksums-file.sh fails when a file of that name is
#      under a directory; source-id.sh refuses a release-checksums.txt that
#      is not one regular file; and check-release-pr-files.sh refuses a
#      release branch on which one of the four files is not a regular file
#      or release-checksums.txt is not exactly what the workflow writes.
#  15. check-release-pr-files.sh passes a release branch whose Cargo.toml
#      and Cargo.lock differ from the base branch's only in the version of
#      the package, the same in both, and names the line of any other
#      difference; and a run is no build of the release files when the
#      commits differ in a directory named like a file a release changes;
#  16. a release branch that starts from no single commit of the base branch
#      is refused, and export-build-tree.sh and merge-release-pr.sh refuse a
#      merge that gives anything but the base branch's tree with a release's
#      files changed, while a branch that merely lags the base branch passes.
#  17. refuse-rerun.sh passes the first attempt of a run and fails every
#      later one, and sets the status of the release pull request's head to
#      failure only when its checksums name the run that was run again.
#  18. bridge-build-image.sh prints the image of a Dockerfile's `build`
#      stage only when it is an official image pinned by digest, there is
#      one such stage, and every line that starts a stage is one the script
#      can read; it refuses a Dockerfile with continued lines,
#      here-documents, a syntax or escape directive or bytes outside ASCII;
#      the repository's bridge/Dockerfile passes, and Dockerfile.test builds
#      the bridge in the same image.
#  19. Dockerfile.test ends with the clippy command that the `Run Clippy`
#      step of ci.yml runs.
#  20. the advisory checks (the bridge's libraries, cargo audit, cargo deny)
#      are each one action under .github/actions/ that the job of the same
#      id and name runs in ci.yml and in prepare-release.yml, with no input,
#      no condition and nothing that lets a failed step pass; each action has
#      exactly the steps advisory-action-steps.txt lists, and pins the
#      actions it uses by commit, and the cargo-audit it installs by one
#      exact version; no workflow
#      file holds their commands itself; in prepare-release.yml those jobs
#      get a read-only token and no secret, the two jobs that keep the
#      release files, commit the checksums or set the status to success wait
#      for all three and run only when they passed, no other job can do
#      those things, and the status is set to failure after a job that
#      failed and after a cancelled run; the advisory record is set to
#      pending before the checks run, to success only by those two jobs and
#      before they set the status, and to failure by the job that reports a
#      failed run, before that job sets the status; release-please.yml never
#      writes it, no script but set-commit-status.sh and
#      record-advisory-checks.sh posts a status, and no workflow or action
#      posts one without them; the two workflows start on the events this
#      test names and no other, and one run of prepare-release.yml at a
#      time, none cancelled.
#  21. scripts/ci/install-cargo-deny.sh, which the cargo-deny action runs,
#      and scripts/ci/install-cargo-about.sh each name one version and one
#      SHA-256, download over HTTPS from the GitHub release of that version
#      with time limits, leave no binary when the archive has another hash
#      or the download fails, and download nothing into a directory that
#      already has one.
#  22. the archive pack-release-files.sh writes holds the binary, the
#      project's two licence files, byte for byte those of the directory it
#      runs in, the licences of the crates and the notices of the Rust
#      standard library, has the same bytes whenever
#      it is packed, and is not written without all of them;
#      pack-release-files.sh writes no checksums when the archive it packed
#      does not hold them or tar gives no type, mode and size for a member;
#      verify-release-files.sh publishes no archive that holds anything
#      else or has a member with another owner or group than 0, also when it
#      has the committed hash, and reads a member's owner as numbers, so
#      that a name with a space in it is not read as the size;
#      write-crate-licences.sh has cargo-about write the licences of the
#      crates from the tree it runs in, and fails without a file when
#      cargo-about fails, prints anything on stderr (as it does, with
#      exit code 0, for a licence file that no longer has the checksum in
#      about.toml) or writes nothing; about.toml accepts the licences
#      deny.toml allows and no other; prepare-release.yml writes the
#      licences in the build job after the binary is uploaded, and ci.yml
#      writes them with the same two scripts.
#  23. pack-release-files.sh appends to the licences of the crates, in
#      THIRD-PARTY-LICENSES.txt, every text the INDEX of linked-in-licences/
#      lists (what is linked into the binary besides the crates), under its
#      heading and byte for byte, and packs nothing, naming the text, when
#      one is missing, empty, a symbolic link or not the text its SHA-256 in
#      the INDEX is of, when the directory holds a file the INDEX does not
#      list, or when the INDEX is missing or has a line that is no entry;
#      the repository's own linked-in-licences/ passes, and its headings
#      name the version of the pg_query crate that Cargo.lock has.
#  24. collect-toolchain-licences.sh copies the licence texts of the Rust
#      standard library from the toolchain `rustc` is (a stand-in directory
#      here), with the version of that rustc and of the musl libc in its
#      libc.a, and collects nothing, naming the file, when a text is
#      missing or empty or the musl version cannot be read;
#      pack-release-files.sh packs those texts byte for byte, the page as a
#      member of its own and the licence texts under their headings with
#      the toolchain's version, and packs nothing when one is missing or
#      empty, when the binary does not name that rustc, or when the musl
#      version is not the one the checked-in COPYRIGHT is for.
#
# Needs `git`, `jq`, `tar`, `sha256sum`, `ar`, `strings` and `cargo` (for
# `cargo metadata` only: nothing is built).
#
# Run manually: bash scripts/tests/test-release-scripts.sh
# CI runs it too (the download-script job in .github/workflows/ci.yml).

set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/../.." && pwd)"
release_scripts="$repo_root/scripts/release"
gh_stub="$script_dir/gh-release-stub.sh"

for required_tool in git jq tar sha256sum ar strings cargo; do
  if ! command -v "$required_tool" >/dev/null; then
    echo "test-release-scripts.sh needs ${required_tool}. Install it and run the test again." >&2
    exit 1
  fi
done

# shellcheck source=scripts/release-checksums.sh
source "$repo_root/scripts/release-checksums.sh"

export GIT_CONFIG_GLOBAL=/dev/null
export GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME="test" GIT_AUTHOR_EMAIL="test@example.invalid"
export GIT_COMMITTER_NAME="test" GIT_COMMITTER_EMAIL="test@example.invalid"

# Every mktemp of the suite and of the scripts it runs lands under this one
# directory, which goes when the suite ends.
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
    echo "    --- actual ---"
    sed 's/^/    /' "$haystack_file"
    echo "    --------------"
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

assert_equal() {
  local actual="$1" expected="$2" description="$3"
  if [[ "$actual" == "$expected" ]]; then
    pass "$description"
  else
    fail "$description (expected '$expected', got '$actual')"
  fi
}

assert_exit() {
  local expected="$1" description="$2"
  if [[ "$expected" == nonzero && "$RUN_EXIT" -ne 0 ]] || [[ "$expected" == "$RUN_EXIT" ]]; then
    pass "$description"
  else
    fail "$description (got exit $RUN_EXIT)"
    sed 's/^/    stderr: /' "$SANDBOX/stderr.log"
  fi
}

assert_says_nothing_was_published() {
  assert_contains "$SANDBOX/stderr.log" "Nothing was published and the major version tag was not moved." \
    "says nothing was published and the major version tag stays"
  assert_contains "$SANDBOX/stderr.log" "RELEASING.md" \
    "points the maintainer at the recovery steps"
  if [[ -s "$OUTPUT_FILE" ]]; then
    fail "writes no output"
  else
    pass "writes no output"
  fi
}

readonly MAIN_COMMIT="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
readonly HEAD_COMMIT="eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"
readonly OTHER_SHA="ffffffffffffffffffffffffffffffffffffffff"
readonly NEW_COMMIT_SHA="cccccccccccccccccccccccccccccccccccccccc"
readonly RELEASE_BRANCH="release-please--branches--main--components--pg-migration-lint"
readonly BUILD_RUN_ID=4242

# Starts a fresh sandbox: SANDBOX, GH_DIR (the stub's answers, with main at
# MAIN_COMMIT and the release branch at HEAD_COMMIT), GH_LOG and OUTPUT_FILE (which
# stands in for $GITHUB_OUTPUT).
new_sandbox() {
  SANDBOX="$(mktemp -d)"
  GH_DIR="$SANDBOX/gh"
  GH_LOG="$SANDBOX/gh-invocations.log"
  OUTPUT_FILE="$SANDBOX/github-output"
  mkdir -p "$GH_DIR" "$SANDBOX/bin"
  : > "$GH_LOG"
  : > "$OUTPUT_FILE"
  ln -sf "$gh_stub" "$SANDBOX/bin/gh"
  printf '%s\n' "$MAIN_COMMIT" > "$GH_DIR/ref-main"
  printf '%s\n' "$HEAD_COMMIT" > "$GH_DIR/ref-$RELEASE_BRANCH"
  echo '[]' > "$GH_DIR/pr-list.json"
  echo '{"artifacts": []}' > "$GH_DIR/artifacts.json"
}

# Runs one release script in the current sandbox, from the directory
# RUN_DIR (default: the sandbox), with the stub as `gh`. Leaves RUN_EXIT,
# $SANDBOX/stdout.log and $SANDBOX/stderr.log.
run_release_script() {
  local script="$1"
  shift

  set +e
  (
    cd "${RUN_DIR:-$SANDBOX}"
    PATH="$SANDBOX/bin:$PATH" \
      GH_STUB_LOG="$GH_LOG" \
      GH_STUB_DIR="$GH_DIR" \
      GH_TOKEN="fake-token-for-test" \
      GITHUB_OUTPUT="$OUTPUT_FILE" \
      REPO="test-owner/test-repo" \
      BASE_BRANCH="main" \
      MAIN_SHA="$MAIN_COMMIT" \
      HEAD_REF="${SCENARIO_HEAD_REF-$RELEASE_BRANCH}" \
      HEAD_SHA="${SCENARIO_HEAD_SHA-$HEAD_COMMIT}" \
      TAG_NAME="${SCENARIO_TAG_NAME-v3.0.0}" \
      HEAD_REPO="${SCENARIO_HEAD_REPO-test-owner/test-repo}" \
      BASE_SHA="${SCENARIO_BASE_SHA-}" \
      EVENT_NAME="${SCENARIO_EVENT_NAME-push}" \
      REF="${SCENARIO_REF-refs/heads/main}" \
      DEFAULT_BRANCH="main" \
      DISPATCHED_TAG="${SCENARIO_DISPATCHED_TAG-}" \
      RELEASED_TAG="${SCENARIO_RELEASED_TAG-}" \
      STATE="${SCENARIO_STATE-}" \
      REASON="${SCENARIO_REASON-}" \
      VERSION="${SCENARIO_VERSION-}" \
      BUILDING="${SCENARIO_BUILDING-}" \
      CHECKING="${SCENARIO_CHECKING-}" \
      PR_AUTHOR="${SCENARIO_PR_AUTHOR-github-actions[bot]}" \
      RUN_URL="https://example.invalid/run/1" \
      RUN_ATTEMPT="${SCENARIO_RUN_ATTEMPT-1}" \
      RUN_ID="${SCENARIO_RUN_ID-$BUILD_RUN_ID}" \
      "$release_scripts/$script" "$@" > "$SANDBOX/stdout.log" 2>"$SANDBOX/stderr.log"
  )
  RUN_EXIT=$?
  set -e
}

output_value() {
  sed -n "s/^$1=//p" "$OUTPUT_FILE"
}

readonly PROJECT_MIT_LICENCE="the project's MIT licence"
readonly PROJECT_APACHE_LICENCE="the project's Apache licence"
readonly CRATE_LICENCES="the licences of the crates"

write_project_licences() {
  printf '%s\n' "$PROJECT_MIT_LICENCE" > "$1/LICENSE-MIT"
  printf '%s\n' "$PROJECT_APACHE_LICENCE" > "$1/LICENSE-APACHE"
  chmod 644 "$1/LICENSE-MIT" "$1/LICENSE-APACHE"
}

readonly PARSER_LICENCE="the licence of the parser"
readonly PARSER_HEADING="The parser 1.2 (BSD-3-Clause): LICENSE"
readonly C_LIBRARY_NOTICES="the notices of the C library, without a newline at the end"
readonly C_LIBRARY_HEADING="The C library 3.4 (MIT): COPYRIGHT"

readonly MUSL_NOTICES="the notices of musl libc"
readonly MUSL_OF_TOOLCHAIN="1.2.5"
readonly MUSL_HEADING="musl libc $MUSL_OF_TOOLCHAIN, which the standard library brings (MIT): COPYRIGHT"

readonly RELEASE_TARGET="x86_64-unknown-linux-musl"
readonly TOOLCHAIN_RUSTC_LINE="rustc 1.95.2 (0123abcde 2026-03-04)"
readonly TOOLCHAIN_RUSTC_VERSION="$TOOLCHAIN_RUSTC_LINE
binary: rustc
commit-hash: 0123abcde0123abcde0123abcde0123abcde0123a
commit-date: 2026-03-04
host: x86_64-unknown-linux-gnu
release: 1.95.2
LLVM version: 21.1.0"
readonly BUILT_BINARY="a built binary, which says: rustc version 1.95.2 (0123abcde 2026-03-04)"
readonly STD_NOTICES='<!DOCTYPE html>
<h1>Copyright notices for The Rust Standard Library</h1>
<h2 id="in-tree-files">In-tree files</h2>
    <p><b>License:</b> Apache-2.0 OR MIT</p>
    <p><b>License:</b> Apache-2.0 WITH LLVM-exception AND (Apache-2.0 OR MIT)</p>
<h2 id="out-of-tree-dependencies">Out-of-tree dependencies</h2>
    <p><b>License:</b> Zlib</p>
    <pre>the licence text of a crate the standard library is built from</pre>'
readonly STD_LICENCE_IDS_OF_PAGE="Apache-2.0 LLVM-exception MIT"

# Writes libc.a of the release target into the stand-in toolchain $1, with
# the lines $2 in its member version.lo, where musl has its version, among
# what else `strings` finds there, and a version in another member.
write_libc_archive() {
  local libc_dir="$1/lib/rustlib/$RELEASE_TARGET/lib/self-contained" members_dir

  members_dir="$(mktemp -d)"
  mkdir -p "$libc_dir"
  printf 'GCC: (GNU) 9.4.0\n%s\n../src_musl/src/internal/version.c\n' "$2" > "$members_dir/version.lo"
  printf '7.8.9\n' > "$members_dir/printf.lo"
  (cd "$members_dir" && ar rc "$libc_dir/libc.a" printf.lo version.lo)
}

# Builds in $1 a directory that stands in for the toolchain of a release
# build: the files collect-toolchain-licences.sh reads, where rustup puts
# them, and the text of a licence the page does not name.
write_toolchain_sysroot() {
  local id

  mkdir -p "$1/share/doc/rust/licenses"
  printf '%s\n' "$STD_NOTICES" > "$1/share/doc/rust/COPYRIGHT-library.html"
  for id in $STD_LICENCE_IDS_OF_PAGE GPL-3.0-or-later; do
    printf 'the text of %s, as the toolchain ships it\n' "$id" > "$1/share/doc/rust/licenses/$id.txt"
  done
  write_libc_archive "$1" "${2-$MUSL_OF_TOOLCHAIN}"
}

# Runs collect-toolchain-licences.sh with rustc-stub.sh as `rustc`, which
# says the toolchain is the directory $1. The texts go to $2 (default:
# $SANDBOX/toolchain-licences).
collect_toolchain_licences() {
  ln -sf "$script_dir/rustc-stub.sh" "$SANDBOX/bin/rustc"
  RUSTC_STUB_SYSROOT="$1" RUSTC_STUB_VERSION="${SCENARIO_RUSTC_VERSION-$TOOLCHAIN_RUSTC_VERSION}" \
    run_release_script collect-toolchain-licences.sh "$RELEASE_TARGET" "${2-$SANDBOX/toolchain-licences}"
}

linked_in_index_entry() {
  printf '%s  %s  %s\n' "$(sha256_of_file "$1/linked-in-licences/$2")" "$2" "$3"
}

# Writes into the given directory a linked-in-licences/ with three texts,
# the one of musl libc among them, and the INDEX that lists them.
write_linked_in_licences() {
  mkdir -p "$1/linked-in-licences"
  printf '%s\n' "$PARSER_LICENCE" > "$1/linked-in-licences/parser-LICENSE"
  printf '%s' "$C_LIBRARY_NOTICES" > "$1/linked-in-licences/c-library-COPYRIGHT"
  printf '%s\n' "$MUSL_NOTICES" > "$1/linked-in-licences/musl-COPYRIGHT"
  {
    printf '# The texts of what is linked in.\n\n'
    linked_in_index_entry "$1" parser-LICENSE "$PARSER_HEADING"
    linked_in_index_entry "$1" c-library-COPYRIGHT "$C_LIBRARY_HEADING"
    linked_in_index_entry "$1" musl-COPYRIGHT "$MUSL_HEADING"
  } > "$1/linked-in-licences/INDEX"
}

# pack-release-files.sh reads the project's licence files, and the texts of
# what is linked into the binary besides the crates, from the directory it
# runs in, which is the sandbox unless RUN_DIR names another. The texts of
# the toolchain are collected from the stand-in $SANDBOX/sysroot.
write_licences_for_packing() {
  write_project_licences "$SANDBOX"
  write_linked_in_licences "$SANDBOX"
  printf '%s\n' "$CRATE_LICENCES" > "$SANDBOX/crate-licences.txt"
  write_toolchain_sysroot "$SANDBOX/sysroot"
  collect_toolchain_licences "$SANDBOX/sysroot"
}

# Prints the path of a new git repository with one commit on main: a
# Cargo.toml and a Cargo.lock whose package has the given version, a source
# file, a changelog and the project's two licence files.
new_repository() {
  local version="$1" repository
  repository="$(mktemp -d)"
  git init --quiet --initial-branch=main "$repository"
  mkdir "$repository/src"
  write_project_licences "$repository"
  printf '[package]\nname = "pg-migration-lint"\nversion = "%s"\nedition = "2024"\n' "$version" > "$repository/Cargo.toml"
  printf '[[package]]\nname = "anyhow"\nversion = "1.0.0"\n\n[[package]]\nname = "pg-migration-lint"\nversion = "%s"\ndependencies = [\n "anyhow",\n]\n' "$version" > "$repository/Cargo.lock"
  echo "pub fn lint() {}" > "$repository/src/lib.rs"
  echo "# Changelog" > "$repository/CHANGELOG.md"
  git -C "$repository" add .
  git -C "$repository" commit --quiet -m "feat: first commit"
  printf '%s\n' "$repository"
}

# In the given repository, puts a release-please-like branch `release` on
# the current main: one commit that sets the package version and adds a
# changelog line.
add_release_branch() {
  local repository="$1" version="$2"
  git -C "$repository" checkout --quiet -b release main
  sed -i "3s/.*/version = \"$version\"/" "$repository/Cargo.toml"
  sed -i "7s/.*/version = \"$version\"/" "$repository/Cargo.lock"
  echo "## $version" >> "$repository/CHANGELOG.md"
  git -C "$repository" commit --quiet -am "chore(main): release $version"
  git -C "$repository" checkout --quiet main
}

commit_file() {
  local repository="$1" path="$2" content="$3" message="$4"
  mkdir -p "$(dirname "$repository/$path")"
  printf '%s\n' "$content" > "$repository/$path"
  git -C "$repository" add "$path"
  git -C "$repository" commit --quiet -m "$message"
}

squash_merge_release_branch() {
  local repository="$1"
  git -C "$repository" checkout --quiet main
  git -C "$repository" merge --quiet --squash release > /dev/null
  git -C "$repository" commit --quiet -m "chore(main): release"
}

source_id_of() {
  (cd "$1" && "$release_scripts/source-id.sh")
}

a_source_id="$(printf 'a source tree' | sha256sum)"
a_source_id="${a_source_id%% *}"
readonly a_source_id

# Writes the stub's artifact list of every run: one artifact of the given
# name, expired or not.
one_artifact() {
  local name="$1" expired="${2-false}"
  jq -n --arg name "$name" --argjson expired "$expired" \
    '{artifacts: [{name: $name, expired: $expired}]}' > "$GH_DIR/artifacts.json"
}

# Makes workflow run BUILD_RUN_ID exist in the stub: a run of the prepare
# workflow, started by hand on main of this repository at the commit
# BUILD_RUN_COMMIT, unless a jq expression that changes it is given.
build_run() {
  jq -n --arg commit "$BUILD_RUN_COMMIT" '{path: ".github/workflows/prepare-release.yml", event: "workflow_dispatch",
    head_branch: "main", head_sha: $commit,
    repository: {full_name: "test-owner/test-repo"}, head_repository: {full_name: "test-owner/test-repo"}}
    | '"${1-.}" > "$GH_DIR/run-$BUILD_RUN_ID.json"
}

# Prints a commit that is in the given repository but not in the history of
# its main: where a tag or a rewritten branch named like main could point.
# It differs from main only in a file that a release changes.
commit_outside_main_of() {
  local repository="$1"
  git -C "$repository" checkout --quiet -b outside-main main
  commit_file "$repository" "CHANGELOG.md" "# Another changelog" "docs: a commit that never reached main"
  git -C "$repository" rev-parse HEAD
  git -C "$repository" checkout --quiet main
}

echo "Scenario EA: the source id of a tree"
repository="$(new_repository 3.0.0)"
first_id="$(source_id_of "$repository")"
if [[ "$first_id" =~ ^[0-9a-f]{64}$ ]]; then
  pass "is a SHA-256"
else
  fail "is a SHA-256 (got '$first_id')"
fi
commit_file "$repository" "release-checksums.txt" "anything" "chore: add checksums"
assert_equal "$(source_id_of "$repository")" "$first_id" "does not change when release-checksums.txt is added"
commit_file "$repository" "release-checksums.txt" "something else" "chore: change checksums"
assert_equal "$(source_id_of "$repository")" "$first_id" "does not change when release-checksums.txt changes"
commit_file "$repository" "docs/release-checksums.txt" "a file of the same name elsewhere" "docs: add a file"
second_id="$(source_id_of "$repository")"
if [[ "$second_id" != "$first_id" ]]; then
  pass "changes when a file named release-checksums.txt in another directory is added"
else
  fail "changes when a file named release-checksums.txt in another directory is added"
fi
commit_file "$repository" "src/lib.rs" "pub fn lint() { }" "fix: change a source file"
third_id="$(source_id_of "$repository")"
if [[ "$third_id" != "$second_id" ]]; then
  pass "changes when a source file changes"
else
  fail "changes when a source file changes"
fi
assert_equal "$(cd "$repository/src" && "$release_scripts/source-id.sh")" "$third_id" "is the same from a subdirectory"
chmod +x "$repository/src/lib.rs"
git -C "$repository" commit --quiet -am "chore: make a file executable"
if [[ "$(source_id_of "$repository")" != "$third_id" ]]; then
  pass "changes when only the mode of a file changes"
else
  fail "changes when only the mode of a file changes"
fi

echo
echo "Scenario EB: source-id.sh with a tracked file that differs from the index"
new_sandbox
echo "pub fn changed() {}" > "$repository/src/lib.rs"
RUN_DIR="$repository" run_release_script source-id.sh
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "differ from the index" "says the tracked files differ from the index"
assert_equal "$(cat "$SANDBOX/stdout.log")" "" "prints no source id"

for not_a_regular_file in "a directory" "a symlink" "an executable file"; do
  echo
  echo "Scenario HL: source-id.sh in a tree whose release-checksums.txt is $not_a_regular_file"
  new_sandbox
  repository="$(new_repository 3.0.0)"
  case "$not_a_regular_file" in
    "a directory") commit_file "$repository" "release-checksums.txt/build.rs" "fn main() {}" "chore: a directory" ;;
    "a symlink")
      ln -s src/lib.rs "$repository/release-checksums.txt"
      git -C "$repository" add release-checksums.txt
      git -C "$repository" commit --quiet -m "chore: a symlink"
      ;;
    "an executable file")
      commit_file "$repository" "release-checksums.txt" "anything" "chore: add checksums"
      chmod +x "$repository/release-checksums.txt"
      git -C "$repository" commit --quiet -am "chore: make it executable"
      ;;
  esac
  RUN_DIR="$repository" run_release_script source-id.sh
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "release-checksums.txt is tracked as something other than one regular file" \
    "says release-checksums.txt is not one regular file"
  assert_equal "$(cat "$SANDBOX/stdout.log")" "" "prints no source id"
done

echo
echo "Scenario EC: merge-release-pr.sh when the release branch is on top of main"
new_sandbox
repository="$(new_repository 2.17.0)"
add_release_branch "$repository" 3.0.0
release_head="$(git -C "$repository" rev-parse release)"
RUN_DIR="$repository" run_release_script merge-release-pr.sh "$release_head" "$SANDBOX/candidate"
assert_exit 0 "exits 0"
candidate_id="$(tail -n 1 "$SANDBOX/stdout.log")"
assert_contains "$SANDBOX/candidate/Cargo.toml" 'version = "3.0.0"' "the candidate tree has the release's version"
assert_equal "$(git -C "$repository" rev-parse --abbrev-ref HEAD)" "main" "leaves the checkout it ran in on main"
assert_contains "$repository/Cargo.toml" 'version = "2.17.0"' "leaves the checkout it ran in unchanged"
squash_merge_release_branch "$repository"
assert_equal "$candidate_id" "$(source_id_of "$repository")" "prints the source id the squash-merged commit has"

echo
echo "Scenario ED: merge-release-pr.sh when main got a commit the release branch does not have, and the checksum commit is on the branch"
new_sandbox
repository="$(new_repository 2.17.0)"
add_release_branch "$repository" 3.0.0
commit_file "$repository" "src/later.rs" "pub fn later() {}" "chore: a commit that changes no release note"
release_head="$(git -C "$repository" rev-parse release)"
RUN_DIR="$repository" run_release_script merge-release-pr.sh "$release_head" "$SANDBOX/candidate"
assert_exit 0 "exits 0"
candidate_id="$(tail -n 1 "$SANDBOX/stdout.log")"
if [[ -f "$SANDBOX/candidate/src/later.rs" ]]; then
  pass "the candidate tree has the commit from main"
else
  fail "the candidate tree has the commit from main"
fi
assert_contains "$SANDBOX/candidate/Cargo.toml" 'version = "3.0.0"' "the candidate tree has the release's version"
branch_only_id="$(git -C "$repository" checkout --quiet release && source_id_of "$repository")"
git -C "$repository" checkout --quiet main
if [[ "$candidate_id" != "$branch_only_id" ]]; then
  pass "the source id is not the one of the release branch's head"
else
  fail "the source id is not the one of the release branch's head"
fi
git -C "$repository" checkout --quiet release
commit_file "$repository" "release-checksums.txt" "the checksums" "chore(release): record the checksums"
squash_merge_release_branch "$repository"
assert_equal "$candidate_id" "$(source_id_of "$repository")" "prints the source id the squash-merged commit has, checksum commit included"
commit_file "$repository" "src/after.rs" "pub fn after() {}" "fix: a commit after the build"
if [[ "$candidate_id" != "$(source_id_of "$repository")" ]]; then
  pass "a commit that reaches main after the build gives another source id"
else
  fail "a commit that reaches main after the build gives another source id"
fi

echo
echo "Scenario EE: merge-release-pr.sh when the release branch conflicts with main"
new_sandbox
repository="$(new_repository 2.17.0)"
add_release_branch "$repository" 3.0.0
commit_file "$repository" "CHANGELOG.md" "# Another changelog" "docs: rewrite the changelog"
RUN_DIR="$repository" run_release_script merge-release-pr.sh "$(git -C "$repository" rev-parse release)" "$SANDBOX/candidate"
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "does not merge cleanly" "says the pull request does not merge cleanly"
if grep -qE '^[0-9a-f]{64}$' "$SANDBOX/stdout.log"; then
  fail "prints no source id"
else
  pass "prints no source id"
fi

echo
echo "Scenario EF: merge-release-pr.sh when the head commit is not in the checkout (the branch was rewritten)"
new_sandbox
RUN_DIR="$repository" run_release_script merge-release-pr.sh "$OTHER_SHA" "$SANDBOX/candidate"
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "the branch has been rewritten since" "says the branch was rewritten"
if [[ -e "$SANDBOX/candidate" ]]; then
  fail "creates no candidate tree"
else
  pass "creates no candidate tree"
fi

release_pr_entry() {
  local number="$1" head_ref="$2" cross_repository="${3-false}"
  printf '{"number": %s, "headRefName": "%s", "headRefOid": "%s", "isCrossRepository": %s}' \
    "$number" "$head_ref" "$HEAD_COMMIT" "$cross_repository"
}

echo
echo "Scenario EG: find-release-pr.sh with one open release pull request"
new_sandbox
printf '[%s]\n' "$(release_pr_entry 528 "$RELEASE_BRANCH")" > "$GH_DIR/pr-list.json"
run_release_script find-release-pr.sh
assert_exit 0 "exits 0"
assert_contains "$GH_LOG" "gh pr list --repo test-owner/test-repo --state open --base main --label autorelease: pending" \
  "asks for the open pull requests to main with release-please's label"
assert_equal "$(output_value state)" "found" "state is found"
assert_equal "$(output_value number)" "528" "gives the pull request's number"
assert_equal "$(output_value head_sha)" "$HEAD_COMMIT" "gives its head commit"
assert_equal "$(output_value head_ref)" "$RELEASE_BRANCH" "gives its branch"
assert_not_contains "$GH_LOG" "gh api" "asks for nothing else"

echo
echo "Scenario EH: find-release-pr.sh with no open release pull request"
new_sandbox
run_release_script find-release-pr.sh
assert_exit 0 "exits 0"
assert_equal "$(cat "$OUTPUT_FILE")" "state=none" "state is none and nothing else is written"

echo
echo "Scenario EI: find-release-pr.sh when the labelled pull requests are from a fork or from another branch"
new_sandbox
printf '[%s, %s]\n' "$(release_pr_entry 7 "$RELEASE_BRANCH" true)" "$(release_pr_entry 8 "some-feature")" > "$GH_DIR/pr-list.json"
run_release_script find-release-pr.sh
assert_exit 0 "exits 0"
assert_equal "$(cat "$OUTPUT_FILE")" "state=none" "takes neither for the release pull request"

echo
echo "Scenario EJ: find-release-pr.sh with two open release pull requests"
new_sandbox
printf '[%s, %s]\n' "$(release_pr_entry 528 "$RELEASE_BRANCH")" "$(release_pr_entry 529 "release-please--branches--main")" > "$GH_DIR/pr-list.json"
run_release_script find-release-pr.sh
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "More than one open pull request" "says there is more than one"
assert_contains "$SANDBOX/stderr.log" "[528,529]" "names them"
assert_equal "$(cat "$OUTPUT_FILE")" "" "writes no output"

echo
echo "Scenario EL: find-release-pr.sh when the pull requests cannot be listed"
new_sandbox
echo "pr list" > "$GH_DIR/fail"
run_release_script find-release-pr.sh
assert_exit nonzero "fails"
assert_equal "$(cat "$OUTPUT_FILE")" "" "writes no output"

# Makes CANDIDATE, a tree whose Cargo.toml names 3.0.0, in the current
# sandbox, holding the given release-checksums.txt (`absent`: none), and
# BUILD_RUN_COMMIT, its commit of main.
new_candidate() {
  local checksums="$1"
  CANDIDATE="$(new_repository 3.0.0)"
  BUILD_RUN_COMMIT="$(git -C "$CANDIDATE" rev-parse HEAD)"
  [[ "$checksums" == absent ]] || cp "$checksums" "$CANDIDATE/release-checksums.txt"
}

checksums_file_for() {
  local version="$1" source_id="$2" file
  file="$(mktemp)"
  print_release_checksums "$version" "$source_id" "$BUILD_RUN_ID" "$a_source_id" "$a_source_id" > "$file"
  printf '%s\n' "$file"
}

echo
echo "Scenario EM: candidate-state.sh when the pull request has no release-checksums.txt (before the first release that has one)"
new_sandbox
new_candidate absent
run_release_script candidate-state.sh "$CANDIDATE" "$a_source_id"
assert_exit 0 "exits 0"
assert_equal "$(output_value version)" "3.0.0" "gives the version of the candidate's Cargo.toml"
assert_equal "$(output_value state)" "stale" "state is stale"
assert_equal "$(output_value reason)" "no-checksums" "the reason is that there are no checksums"
assert_not_contains "$GH_LOG" "gh api" "does not look for an artifact"

echo
echo "Scenario EN: candidate-state.sh when release-checksums.txt is for the previous release"
new_sandbox
previous_checksums="$(checksums_file_for 2.17.0 "$a_source_id")"
new_candidate "$previous_checksums"
build_run
one_artifact "$(release_files_artifact_name "$previous_checksums")"
run_release_script candidate-state.sh "$CANDIDATE" "$a_source_id"
assert_exit 0 "exits 0"
assert_equal "$(output_value state)" "stale" "state is stale, though the run still has the artifact of that file"
assert_equal "$(output_value reason)" "no-checksums" "the reason is that there are no checksums for this version"

echo
echo "Scenario EO: candidate-state.sh when release-checksums.txt names the version but other sources"
new_sandbox
other_sources_checksums="$(checksums_file_for 3.0.0 "${a_source_id//a/b}")"
new_candidate "$other_sources_checksums"
build_run
one_artifact "$(release_files_artifact_name "$other_sources_checksums")"
run_release_script candidate-state.sh "$CANDIDATE" "$a_source_id"
assert_exit 0 "exits 0"
assert_equal "$(output_value state)" "stale" "state is stale, though the run still has the artifact of that file"
assert_equal "$(output_value reason)" "other-sources" "the reason is that the files were built from other sources"

echo
echo "Scenario EP: candidate-state.sh when release-checksums.txt cannot be read"
new_sandbox
new_candidate absent
echo "version 3.0.0" > "$CANDIDATE/release-checksums.txt"
run_release_script candidate-state.sh "$CANDIDATE" "$a_source_id"
assert_exit 0 "exits 0"
assert_equal "$(output_value state)" "stale" "state is stale"
assert_equal "$(output_value reason)" "no-checksums" "the reason is that there are no checksums that can be read"

echo
echo "Scenario EQ: candidate-state.sh when release-checksums.txt names the version and the sources and the run it names has the artifact"
new_sandbox
current_checksums="$(checksums_file_for 3.0.0 "$a_source_id")"
new_candidate "$current_checksums"
current_artifact="$(release_files_artifact_name "$current_checksums")"
build_run
one_artifact "$current_artifact"
run_release_script candidate-state.sh "$CANDIDATE" "$a_source_id"
assert_exit 0 "exits 0"
assert_equal "$(output_value state)" "current" "state is current"
assert_not_contains "$OUTPUT_FILE" "reason=" "gives no reason"
assert_contains "$GH_LOG" "gh api repos/test-owner/test-repo/actions/runs/$BUILD_RUN_ID" \
  "asks for the run the checksums file names"
assert_contains "$GH_LOG" "gh api --paginate repos/test-owner/test-repo/actions/runs/$BUILD_RUN_ID/artifacts" \
  "lists every page of that run's artifacts, and of no other run"
assert_not_contains "$GH_LOG" "repos/test-owner/test-repo/actions/artifacts" \
  "does not search the repository's artifacts by name"

for unusable in "expired" "of another name" "in a run that no longer exists" "in a run of another branch" \
  "in a run of a fork's code" "in a run of another workflow file" "in a run for a push" \
  "in a run at a commit outside main's history" "in a run at a commit the checkout does not have" \
  "in a run that names no commit" "in a run that names HEAD for its commit" \
  "in a run at a commit of main whose tree is not main's"; do
  echo
  echo "Scenario ER: candidate-state.sh when the artifact is $unusable"
  new_sandbox
  new_candidate "$current_checksums"
  build_run
  one_artifact "$current_artifact"
  case "$unusable" in
    "expired") one_artifact "$current_artifact" true ;;
    "of another name") one_artifact "${current_artifact}-other" ;;
    "in a run that no longer exists") mv "$GH_DIR/run-$BUILD_RUN_ID.json" "$GH_DIR/run-gone.json" ;;
    "in a run of another branch") build_run '.head_branch = "some-feature"' ;;
    "in a run of a fork's code") build_run '.head_repository.full_name = "someone/test-repo"' ;;
    "in a run of another workflow file") build_run '.path = ".github/workflows/ci.yml"' ;;
    "in a run for a push") build_run '.event = "push"' ;;
    "in a run at a commit outside main's history")
      BUILD_RUN_COMMIT="$(commit_outside_main_of "$CANDIDATE")"
      build_run
      ;;
    "in a run at a commit the checkout does not have") build_run ".head_sha = \"$OTHER_SHA\"" ;;
    "in a run that names no commit") build_run 'del(.head_sha)' ;;
    "in a run that names HEAD for its commit") build_run '.head_sha = "HEAD"' ;;
    "in a run at a commit of main whose tree is not main's")
      commit_file "$CANDIDATE" "scripts/release/common.sh" "changed since the run" "fix: change a release script"
      ;;
  esac
  run_release_script candidate-state.sh "$CANDIDATE" "$a_source_id"
  assert_exit 0 "exits 0"
  assert_equal "$(output_value state)" "stale" "state is stale"
  assert_equal "$(output_value reason)" "files-gone" "the reason is that the files cannot be used"
done

echo
echo "Scenario ER: candidate-state.sh when the run cannot be asked for (API error)"
new_sandbox
new_candidate "$current_checksums"
build_run
one_artifact "$current_artifact"
echo "actions/runs/$BUILD_RUN_ID/artifacts" > "$GH_DIR/fail"
run_release_script candidate-state.sh "$CANDIDATE" "$a_source_id"
assert_exit nonzero "fails"
assert_not_contains "$OUTPUT_FILE" "state=" "gives no state"

echo
echo "Scenario ES: candidate-state.sh when the Cargo.toml names a version that is no release"
new_sandbox
CANDIDATE="$(new_repository 3.0.0-rc.1)"
run_release_script candidate-state.sh "$CANDIDATE" "$a_source_id"
assert_exit nonzero "fails"
assert_not_contains "$OUTPUT_FILE" "state=" "gives no state"

echo
readonly archive_of_3_0_0="pg-migration-lint-3.0.0-x86_64-unknown-linux-musl.tar.gz"

echo "Scenario ET: pack-release-files.sh"
new_sandbox
printf '%s' "$BUILT_BINARY" > "$SANDBOX/built-binary"
chmod 644 "$SANDBOX/built-binary"
printf 'a built jar' > "$SANDBOX/built.jar"
write_licences_for_packing
run_release_script pack-release-files.sh "$SANDBOX/built-binary" "$SANDBOX/crate-licences.txt" "$SANDBOX/toolchain-licences" "$SANDBOX/built.jar" 3.0.0 "$a_source_id" "$BUILD_RUN_ID" "$SANDBOX/release-files"
assert_exit 0 "exits 0"
assert_equal "$(cd "$SANDBOX/release-files" && printf '%s ' *)" "liquibase-bridge.jar $archive_of_3_0_0 release-checksums.txt " \
  "the output directory holds the archive, named for the version, the JAR and the checksums file, and nothing else"
assert_equal "$(tar -tzf "$SANDBOX/release-files/$archive_of_3_0_0" | tr '\n' ' ')" \
  "pg-migration-lint LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES.txt THIRD-PARTY-LICENSES-RUST-STD.html " \
  "the archive holds the binary under its name, the project's two licence files, the licences of the crates and the notices of the Rust standard library, all at the top level, and nothing else"
mkdir "$SANDBOX/extracted"
tar -xzf "$SANDBOX/release-files/$archive_of_3_0_0" -C "$SANDBOX/extracted" || true
if [[ -x "$SANDBOX/extracted/pg-migration-lint" && "$(cat "$SANDBOX/extracted/pg-migration-lint")" == "$BUILT_BINARY" ]]; then
  pass "the binary in the archive is the built one, executable"
else
  fail "the binary in the archive is the built one, executable"
fi
for project_licence in LICENSE-APACHE LICENSE-MIT; do
  if cmp -s "$SANDBOX/extracted/$project_licence" "$SANDBOX/$project_licence"; then
    pass "$project_licence in the archive is, byte for byte, the one of the directory the script ran in"
  else
    fail "$project_licence in the archive is, byte for byte, the one of the directory the script ran in"
  fi
done
rule="--------------------------------------------------------------------------------"
assert_equal "$(cat "$SANDBOX/extracted/THIRD-PARTY-LICENSES.txt")" "$CRATE_LICENCES

Licences of what else is linked into the pg-migration-lint binary
=================================================================

The binary also holds libpg_query, the C library in the pg_query crate, with
the PostgreSQL sources and the other code that library brings along, musl
libc and the Rust standard library. Their licence texts and notices follow.
Each is a copy of the file its source ships.

$rule
$PARSER_HEADING
$rule

$PARSER_LICENCE

$rule
$C_LIBRARY_HEADING
$rule

$C_LIBRARY_NOTICES

$rule
$MUSL_HEADING
$rule

$MUSL_NOTICES

$rule
The Rust standard library 1.95.2 (MIT or Apache-2.0), of the toolchain that compiled the binary
$rule

$TOOLCHAIN_RUSTC_VERSION

The copyright notices of the standard library and of the crates it is built
from are in THIRD-PARTY-LICENSES-RUST-STD.html, next to this file. That file
is share/doc/rust/COPYRIGHT-library.html of this toolchain. Its SHA-256:

  $(sha256_of_file "$SANDBOX/sysroot/share/doc/rust/COPYRIGHT-library.html")

The licences that page names for the standard library's own files follow.
Each is the file of that name in share/doc/rust/licenses/ of this toolchain.
The libc.a this toolchain links into the binary is musl libc $MUSL_OF_TOOLCHAIN, whose
COPYRIGHT is above.

$rule
The Rust standard library 1.95.2: licenses/Apache-2.0.txt
$rule

the text of Apache-2.0, as the toolchain ships it

$rule
The Rust standard library 1.95.2: licenses/LLVM-exception.txt
$rule

the text of LLVM-exception, as the toolchain ships it

$rule
The Rust standard library 1.95.2: licenses/MIT.txt
$rule

the text of MIT, as the toolchain ships it" \
  "THIRD-PARTY-LICENSES.txt in the archive is the given file with the licences of the crates, then every text of linked-in-licences/ under its heading, in the order of the INDEX, then the version of the toolchain that compiled the binary and the licence texts its page names for the standard library's own files, and no other text of the toolchain"
if cmp -s "$SANDBOX/extracted/THIRD-PARTY-LICENSES-RUST-STD.html" "$SANDBOX/sysroot/share/doc/rust/COPYRIGHT-library.html"; then
  pass "THIRD-PARTY-LICENSES-RUST-STD.html in the archive is, byte for byte, COPYRIGHT-library.html of the toolchain"
else
  fail "THIRD-PARTY-LICENSES-RUST-STD.html in the archive is, byte for byte, COPYRIGHT-library.html of the toolchain"
fi
assert_equal "$(tar -tvzf "$SANDBOX/release-files/$archive_of_3_0_0" | awk '{print $1, $6}' | tr '\n' ' ')" \
  "-rwxr-xr-x pg-migration-lint -rw-r--r-- LICENSE-APACHE -rw-r--r-- LICENSE-MIT -rw-r--r-- THIRD-PARTY-LICENSES.txt -rw-r--r-- THIRD-PARTY-LICENSES-RUST-STD.html " \
  "only the binary is executable, whatever modes the packed files had"
assert_equal "$(TZ=UTC tar -tvzf "$SANDBOX/release-files/$archive_of_3_0_0" | awk '{print $2, $4, $5}' | sort -u)" "0/0 2000-01-01 00:00" \
  "every member has the same owner and time, whoever packs and whenever"
assert_equal "$(cat "$SANDBOX/release-files/liquibase-bridge.jar")" "a built jar" "the JAR is the built one"
if read_release_checksums "$SANDBOX/release-files/release-checksums.txt"; then
  pass "the checksums file is one the reader accepts"
else
  fail "the checksums file is one the reader accepts ($RELEASE_CHECKSUMS_ERROR)"
fi
assert_equal "$RELEASE_CHECKSUMS_VERSION" "3.0.0" "it names the version"
assert_equal "$RELEASE_CHECKSUMS_SOURCE" "$a_source_id" "it names the source id"
assert_equal "$RELEASE_CHECKSUMS_RUN_ID" "$BUILD_RUN_ID" "it names the workflow run"
if (cd "$SANDBOX/release-files" && grep -E '^[0-9a-f]{64}  ' release-checksums.txt | sha256sum -c --quiet -); then
  pass "sha256sum -c accepts its hash lines for the two files"
else
  fail "sha256sum -c accepts its hash lines for the two files"
fi
packed_artifact="$(output_value artifact_name)"
assert_equal "$packed_artifact" "release-files-v3.0.0-$(sha256_of_file "$SANDBOX/release-files/release-checksums.txt")" \
  "names the artifact after the version and the hash of the checksums file"
assert_equal "$packed_artifact" "$(release_files_artifact_name "$SANDBOX/release-files/release-checksums.txt")" \
  "which is the name the release job derives from the committed file"
PACKED="$SANDBOX/release-files"

echo
echo "Scenario LA: pack-release-files.sh gives the same archive, byte for byte, when the same files are packed again later, with other times and modes"
hash_of_first_archive="$(sha256_of_file "$PACKED/$archive_of_3_0_0")"
first_checksums="$(cat "$PACKED/release-checksums.txt")"
touch -d '2001-02-03 04:05:06Z' "$SANDBOX/built-binary" "$SANDBOX/crate-licences.txt" "$SANDBOX/LICENSE-MIT"
chmod 600 "$SANDBOX/crate-licences.txt" "$SANDBOX/LICENSE-APACHE"
chmod 700 "$SANDBOX/built-binary"
run_release_script pack-release-files.sh "$SANDBOX/built-binary" "$SANDBOX/crate-licences.txt" "$SANDBOX/toolchain-licences" "$SANDBOX/built.jar" 3.0.0 "$a_source_id" "$BUILD_RUN_ID" "$SANDBOX/packed-again"
assert_exit 0 "exits 0"
assert_equal "$(sha256_of_file "$SANDBOX/packed-again/$archive_of_3_0_0")" "$hash_of_first_archive" \
  "the second archive has the SHA-256 of the first"
assert_equal "$(cat "$SANDBOX/packed-again/release-checksums.txt")" "$first_checksums" \
  "and the checksums file is the same"

for unusable_licences in missing empty symlink; do
  echo
  echo "Scenario LB: pack-release-files.sh when the file with the licences of the crates is $unusable_licences"
  new_sandbox
  printf '%s' "$BUILT_BINARY" > "$SANDBOX/built-binary"
  printf 'a built jar' > "$SANDBOX/built.jar"
  write_project_licences "$SANDBOX"
  case "$unusable_licences" in
    missing) ;;
    empty) : > "$SANDBOX/crate-licences.txt" ;;
    symlink)
      printf '%s\n' "$CRATE_LICENCES" > "$SANDBOX/another-file"
      ln -s "$SANDBOX/another-file" "$SANDBOX/crate-licences.txt"
      ;;
  esac
  run_release_script pack-release-files.sh "$SANDBOX/built-binary" "$SANDBOX/crate-licences.txt" "$SANDBOX/toolchain-licences" "$SANDBOX/built.jar" 3.0.0 "$a_source_id" "$BUILD_RUN_ID" "$SANDBOX/release-files"
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "The licences of the crates, $SANDBOX/crate-licences.txt, are not a regular file with something in it." \
    "says the licences of the crates are no file to pack"
  assert_equal "$(ls -A "$SANDBOX/release-files" 2>/dev/null)" "" "packs nothing"
  assert_equal "$(cat "$OUTPUT_FILE")" "" "names no artifact"
done

for missing_licence in LICENSE-APACHE LICENSE-MIT; do
  echo
  echo "Scenario LC: pack-release-files.sh in a directory without $missing_licence"
  new_sandbox
  printf '%s' "$BUILT_BINARY" > "$SANDBOX/built-binary"
  printf 'a built jar' > "$SANDBOX/built.jar"
  write_licences_for_packing
  mv "$SANDBOX/$missing_licence" "$SANDBOX/$missing_licence.gone"
  run_release_script pack-release-files.sh "$SANDBOX/built-binary" "$SANDBOX/crate-licences.txt" "$SANDBOX/toolchain-licences" "$SANDBOX/built.jar" 3.0.0 "$a_source_id" "$BUILD_RUN_ID" "$SANDBOX/release-files"
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "There is no $missing_licence in $SANDBOX" "names the licence file the directory lacks"
  assert_equal "$(ls -A "$SANDBOX/release-files" 2>/dev/null)" "" "packs nothing"
  assert_equal "$(cat "$OUTPUT_FILE")" "" "names no artifact"
done

while IFS='|' read -r linked_in_fault expected_reason; do
  echo
  echo "Scenario LK: pack-release-files.sh when linked-in-licences/ $linked_in_fault"
  new_sandbox
  printf '%s' "$BUILT_BINARY" > "$SANDBOX/built-binary"
  printf 'a built jar' > "$SANDBOX/built.jar"
  write_licences_for_packing
  linked_in="$SANDBOX/linked-in-licences"
  case "$linked_in_fault" in
    "lacks a text") mv "$linked_in/c-library-COPYRIGHT" "$SANDBOX/c-library-COPYRIGHT.gone" ;;
    "has an empty text") : > "$linked_in/parser-LICENSE" ;;
    "has a text that is a symbolic link")
      mv "$linked_in/parser-LICENSE" "$SANDBOX/parser-LICENSE"
      ln -s "$SANDBOX/parser-LICENSE" "$linked_in/parser-LICENSE"
      ;;
    "has a text that was edited") echo "one more line" >> "$linked_in/parser-LICENSE" ;;
    "has a text that was cut short") printf 'the notices' > "$linked_in/c-library-COPYRIGHT" ;;
    "has a file the index does not list") echo "another licence" > "$linked_in/allocator-LICENSE" ;;
    "has a hidden file the index does not list") echo "another licence" > "$linked_in/.allocator-LICENSE" ;;
    "has no index") mv "$linked_in/INDEX" "$SANDBOX/INDEX.gone" ;;
    "is missing") mv "$linked_in" "$SANDBOX/linked-in-licences.gone" ;;
    "has an index that lists no text") printf '# The texts of what is linked in.\n' > "$linked_in/INDEX" ;;
    "has an index that lists a text twice") linked_in_index_entry "$SANDBOX" parser-LICENSE "$PARSER_HEADING" >> "$linked_in/INDEX" ;;
    "has an index entry without a heading") printf '%s  parser-LICENSE\n' "$(sha256_of_file "$linked_in/parser-LICENSE")" >> "$linked_in/INDEX" ;;
    "has an index entry for a file outside it")
      printf '%s  ../LICENSE-MIT  %s\n' "$(sha256_of_file "$SANDBOX/LICENSE-MIT")" "The project's own licence" >> "$linked_in/INDEX"
      ;;
    "has an index entry for the index")
      printf '%s  INDEX  %s\n' "$(printf 'x' | sha256sum | cut -d' ' -f1)" "The index" >> "$linked_in/INDEX"
      ;;
  esac
  edited_hash="$(sha256_of_file "$linked_in/parser-LICENSE" 2>/dev/null || true)"
  expected_reason="${expected_reason//EDITED_HASH/$edited_hash}"
  expected_reason="${expected_reason//PARSER_HASH/$(printf '%s\n' "$PARSER_LICENCE" | sha256sum | cut -d' ' -f1)}"
  run_release_script pack-release-files.sh "$SANDBOX/built-binary" "$SANDBOX/crate-licences.txt" "$SANDBOX/toolchain-licences" "$SANDBOX/built.jar" 3.0.0 "$a_source_id" "$BUILD_RUN_ID" "$SANDBOX/release-files"
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "::error::The licence texts of what is linked into the binary besides the crates are not all in $SANDBOX/linked-in-licences: $expected_reason" \
    "names what is wrong with the texts"
  assert_contains "$SANDBOX/stderr.log" "Nothing was packed. See 'The licences in the archive' in RELEASING.md." "says nothing was packed and where to read on"
  assert_equal "$(ls -A "$SANDBOX/release-files" 2>/dev/null)" "" "packs nothing"
  assert_equal "$(cat "$OUTPUT_FILE")" "" "names no artifact"
done <<'CASES'
lacks a text|the text linked-in-licences/c-library-COPYRIGHT (The C library 3.4 (MIT): COPYRIGHT) is missing, empty or not a regular file.
has an empty text|the text linked-in-licences/parser-LICENSE (The parser 1.2 (BSD-3-Clause): LICENSE) is missing, empty or not a regular file.
has a text that is a symbolic link|the text linked-in-licences/parser-LICENSE (The parser 1.2 (BSD-3-Clause): LICENSE) is missing, empty or not a regular file.
has a text that was edited|the text linked-in-licences/parser-LICENSE (The parser 1.2 (BSD-3-Clause): LICENSE) has the SHA-256 EDITED_HASH, but line 3 of linked-in-licences/INDEX records PARSER_HASH: the text is not the one that was copied from its source.
has a text that was cut short|the text linked-in-licences/c-library-COPYRIGHT (The C library 3.4 (MIT): COPYRIGHT) has the SHA-256 
has a file the index does not list|linked-in-licences holds allocator-LICENSE, which linked-in-licences/INDEX does not list.
has a hidden file the index does not list|linked-in-licences holds .allocator-LICENSE, which linked-in-licences/INDEX does not list.
has no index|there is no linked-in-licences/INDEX, the list of the texts.
is missing|there is no linked-in-licences/INDEX, the list of the texts.
has an index that lists no text|linked-in-licences/INDEX lists no text.
has an index that lists a text twice|linked-in-licences/INDEX lists parser-LICENSE twice (line 6).
has an index entry without a heading|line 6 of linked-in-licences/INDEX is not 'SHA-256  FILE  HEADING', with two spaces between the parts.
has an index entry for a file outside it|line 6 of linked-in-licences/INDEX is not 'SHA-256  FILE  HEADING', with two spaces between the parts.
has an index entry for the index|line 6 of linked-in-licences/INDEX lists the index itself.
CASES

echo
echo "Scenario LL: pack-release-files.sh packs the texts of the repository's own linked-in-licences/"
new_sandbox
printf '%s' "$BUILT_BINARY" > "$SANDBOX/built-binary"
printf 'a built jar' > "$SANDBOX/built.jar"
printf '%s\n' "$CRATE_LICENCES" > "$SANDBOX/crate-licences.txt"
musl_of_the_repository="$(sed -n 's/^[0-9a-f]\{64\}  musl-COPYRIGHT  musl libc \([0-9.]*\),.*$/\1/p' "$repo_root/linked-in-licences/INDEX")"
write_toolchain_sysroot "$SANDBOX/sysroot" "$musl_of_the_repository"
collect_toolchain_licences "$SANDBOX/sysroot"
RUN_DIR="$repo_root" run_release_script pack-release-files.sh "$SANDBOX/built-binary" "$SANDBOX/crate-licences.txt" "$SANDBOX/toolchain-licences" "$SANDBOX/built.jar" 3.0.0 "$a_source_id" "$BUILD_RUN_ID" "$SANDBOX/release-files"
assert_exit 0 "exits 0: every text the repository's INDEX lists is there, with the SHA-256 it records, the directory holds no other file, and the heading of musl-COPYRIGHT names a musl version ($musl_of_the_repository)"
tar -xzOf "$SANDBOX/release-files/$archive_of_3_0_0" THIRD-PARTY-LICENSES.txt > "$SANDBOX/packed-licences" || true
texts_of_the_repository="$(sed -n 's/^[0-9a-f]\{64\}  \([^ ]*\)  .*$/\1/p' "$repo_root/linked-in-licences/INDEX" | tr '\n' ' ')"
assert_equal "$texts_of_the_repository" \
  "libpg_query-LICENSE postgresql-COPYRIGHT upb-LICENSE utf8_range-LICENSE xxhash-notice musl-COPYRIGHT " \
  "the INDEX lists the texts of libpg_query and the code in it and of musl libc, and none of the Rust standard library, which come from the toolchain"
for text_of_the_repository in $texts_of_the_repository; do
  heading="$(sed -n "s/^[0-9a-f]\\{64\\}  $text_of_the_repository  //p" "$repo_root/linked-in-licences/INDEX")"
  heading_line="$(grep -n -x -F -- "$heading" "$SANDBOX/packed-licences" | head -n 1 | cut -d: -f1)"
  tail -n "+$((${heading_line:-0} + 3))" "$SANDBOX/packed-licences" > "$SANDBOX/packed-from-the-text-on"
  if [[ -n "$heading_line" ]] && cmp -s -n "$(wc -c < "$repo_root/linked-in-licences/$text_of_the_repository")" \
    "$SANDBOX/packed-from-the-text-on" "$repo_root/linked-in-licences/$text_of_the_repository"; then
    pass "$text_of_the_repository is in THIRD-PARTY-LICENSES.txt of the archive, byte for byte, under its heading"
  else
    fail "$text_of_the_repository is in THIRD-PARTY-LICENSES.txt of the archive, byte for byte, under its heading"
  fi
done
pg_query_version="$(awk '$0 == "name = \"pg_query\"" { getline; gsub(/^version = "|"$/, ""); print }' "$repo_root/Cargo.lock")"
assert_equal "$(grep -c -E '^[0-9a-f]{64}  (libpg_query|postgresql|upb|utf8_range|xxhash)-' "$repo_root/linked-in-licences/INDEX")" \
  "$(grep -c -E "^[0-9a-f]{64}  (libpg_query|postgresql|upb|utf8_range|xxhash)-.* in the pg_query crate ${pg_query_version//./\\.} " "$repo_root/linked-in-licences/INDEX")" \
  "every heading of the pg_query crate's code names the version of the crate in Cargo.lock ($pg_query_version), so a new version fails here until its texts are read"

echo
echo "Scenario LM: collect-toolchain-licences.sh copies the standard library's texts from the toolchain rustc is"
new_sandbox
write_toolchain_sysroot "$SANDBOX/sysroot"
collect_toolchain_licences "$SANDBOX/sysroot" "$SANDBOX/collected"
assert_exit 0 "exits 0"
assert_equal "$(cd "$SANDBOX/collected" && find . -type f | sort | tr '\n' ' ')" \
  "./COPYRIGHT-library.html ./licenses/Apache-2.0.txt ./licenses/LLVM-exception.txt ./licenses/MIT.txt ./musl-version.txt ./rustc-version.txt " \
  "the directory holds the page, the text of every licence the page names for the standard library's own files, and the two versions; no text of a licence the page names only for a crate (Zlib) or not at all (GPL-3.0-or-later)"
for copied in COPYRIGHT-library.html licenses/Apache-2.0.txt licenses/LLVM-exception.txt licenses/MIT.txt; do
  if cmp -s "$SANDBOX/collected/$copied" "$SANDBOX/sysroot/share/doc/rust/$copied"; then
    pass "$copied is, byte for byte, share/doc/rust/$copied of the toolchain"
  else
    fail "$copied is, byte for byte, share/doc/rust/$copied of the toolchain"
  fi
done
assert_equal "$(cat "$SANDBOX/collected/rustc-version.txt")" "$TOOLCHAIN_RUSTC_VERSION" "rustc-version.txt is what rustc --version --verbose printed"
assert_equal "$(cat "$SANDBOX/collected/musl-version.txt")" "$MUSL_OF_TOOLCHAIN" \
  "musl-version.txt is the version in version.lo of the target's self-contained libc.a, not a version another member holds"
assert_contains "$SANDBOX/stdout.log" "Collected from $TOOLCHAIN_RUSTC_LINE in $SANDBOX/sysroot: COPYRIGHT-library.html, the licence texts $STD_LICENCE_IDS_OF_PAGE, and the version of its musl libc for $RELEASE_TARGET, $MUSL_OF_TOOLCHAIN." \
  "says which toolchain the texts are of"

while IFS='|' read -r toolchain_fault expected_message; do
  echo
  echo "Scenario LN: collect-toolchain-licences.sh when the toolchain $toolchain_fault"
  new_sandbox
  write_toolchain_sysroot "$SANDBOX/sysroot"
  doc_dir="$SANDBOX/sysroot/share/doc/rust"
  libc_dir="$SANDBOX/sysroot/lib/rustlib/$RELEASE_TARGET/lib/self-contained"
  rustc_fault=""
  case "$toolchain_fault" in
    "has no COPYRIGHT-library.html") mv "$doc_dir/COPYRIGHT-library.html" "$SANDBOX/page.gone" ;;
    "has an empty COPYRIGHT-library.html") : > "$doc_dir/COPYRIGHT-library.html" ;;
    "lacks the text of Apache-2.0") mv "$doc_dir/licenses/Apache-2.0.txt" "$SANDBOX/text.gone" ;;
    "lacks the text of LLVM-exception") mv "$doc_dir/licenses/LLVM-exception.txt" "$SANDBOX/text.gone" ;;
    "lacks the text of MIT") mv "$doc_dir/licenses/MIT.txt" "$SANDBOX/text.gone" ;;
    "has an empty text of MIT") : > "$doc_dir/licenses/MIT.txt" ;;
    "has a page that does not say where the crates begin") printf '<p><b>License:</b> MIT</p>\n' > "$doc_dir/COPYRIGHT-library.html" ;;
    "has a page that names no licence for the standard library's own files") printf '<h2 id="out-of-tree-dependencies">Out-of-tree dependencies</h2>\n' > "$doc_dir/COPYRIGHT-library.html" ;;
    "has no libc.a for the target") mv "$libc_dir/libc.a" "$SANDBOX/libc.gone" ;;
    "has a libc.a without version.lo")
      mv "$libc_dir/libc.a" "$SANDBOX/libc.gone"
      printf '1.2.5\n' > "$SANDBOX/printf.lo"
      (cd "$SANDBOX" && ar rc "$libc_dir/libc.a" printf.lo)
      ;;
    "has a libc.a whose version.lo holds no version") write_libc_archive "$SANDBOX/sysroot" "1.2.5-git-10-gabcdef" ;;
    "has a libc.a whose version.lo holds two versions") write_libc_archive "$SANDBOX/sysroot" $'1.2.5\n1.2.6' ;;
    "does not give its version") rustc_fault=no-version ;;
    "does not say where it is") rustc_fault=no-sysroot ;;
  esac
  RUSTC_STUB_FAULT="$rustc_fault" collect_toolchain_licences "$SANDBOX/sysroot" "$SANDBOX/collected"
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "::error::${expected_message//SYSROOT/$SANDBOX/sysroot}" "names what the toolchain lacks"
  assert_equal "$(ls -A "$SANDBOX/collected" 2>/dev/null)" "" "collects nothing"
done <<'CASES'
has no COPYRIGHT-library.html|The toolchain rustc 1.95.2 (0123abcde 2026-03-04) in SYSROOT has no SYSROOT/share/doc/rust/COPYRIGHT-library.html, or it is empty or not a regular file.
has an empty COPYRIGHT-library.html|The toolchain rustc 1.95.2 (0123abcde 2026-03-04) in SYSROOT has no SYSROOT/share/doc/rust/COPYRIGHT-library.html, or it is empty or not a regular file.
lacks the text of Apache-2.0|The toolchain rustc 1.95.2 (0123abcde 2026-03-04) in SYSROOT has no SYSROOT/share/doc/rust/licenses/Apache-2.0.txt, or it is empty or not a regular file.
lacks the text of LLVM-exception|The toolchain rustc 1.95.2 (0123abcde 2026-03-04) in SYSROOT has no SYSROOT/share/doc/rust/licenses/LLVM-exception.txt, or it is empty or not a regular file.
lacks the text of MIT|The toolchain rustc 1.95.2 (0123abcde 2026-03-04) in SYSROOT has no SYSROOT/share/doc/rust/licenses/MIT.txt, or it is empty or not a regular file.
has an empty text of MIT|The toolchain rustc 1.95.2 (0123abcde 2026-03-04) in SYSROOT has no SYSROOT/share/doc/rust/licenses/MIT.txt, or it is empty or not a regular file.
has a page that does not say where the crates begin|Which licence texts the standard library of rustc 1.95.2 (0123abcde 2026-03-04) in SYSROOT needs is not known: SYSROOT/share/doc/rust/COPYRIGHT-library.html has no line with id="out-of-tree-dependencies"
has a page that names no licence for the standard library's own files|Which licence texts the standard library of rustc 1.95.2 (0123abcde 2026-03-04) in SYSROOT needs is not known: SYSROOT/share/doc/rust/COPYRIGHT-library.html names no licence for the standard library's own files.
has no libc.a for the target|The version of the musl libc that rustc 1.95.2 (0123abcde 2026-03-04) in SYSROOT links into a binary for x86_64-unknown-linux-musl cannot be determined: SYSROOT/lib/rustlib/x86_64-unknown-linux-musl/lib/self-contained/libc.a is missing, empty or not a regular file.
has a libc.a without version.lo|The version of the musl libc that rustc 1.95.2 (0123abcde 2026-03-04) in SYSROOT links into a binary for x86_64-unknown-linux-musl cannot be determined: the member version.lo of SYSROOT/lib/rustlib/x86_64-unknown-linux-musl/lib/self-contained/libc.a, in which musl keeps its version, cannot be read with ar and strings or does not hold exactly one X.Y.Z version (found: '').
has a libc.a whose version.lo holds no version|The version of the musl libc that rustc 1.95.2 (0123abcde 2026-03-04) in SYSROOT links into a binary for x86_64-unknown-linux-musl cannot be determined: the member version.lo of SYSROOT/lib/rustlib/x86_64-unknown-linux-musl/lib/self-contained/libc.a, in which musl keeps its version, cannot be read with ar and strings or does not hold exactly one X.Y.Z version (found: '').
has a libc.a whose version.lo holds two versions|The version of the musl libc that rustc 1.95.2 (0123abcde 2026-03-04) in SYSROOT links into a binary for x86_64-unknown-linux-musl cannot be determined: the member version.lo of SYSROOT/lib/rustlib/x86_64-unknown-linux-musl/lib/self-contained/libc.a, in which musl keeps its version, cannot be read with ar and strings or does not hold exactly one X.Y.Z version (found: '1.2.5 1.2.6').
does not give its version|'rustc --version --verbose' failed, so the toolchain that built the binary is not known and its licence texts were not collected.
does not say where it is|'rustc --print sysroot' failed, so the toolchain that built the binary was not found and its licence texts were not collected.
CASES

while IFS='|' read -r handover_fault expected_message; do
  echo
  echo "Scenario LO: pack-release-files.sh when $handover_fault"
  new_sandbox
  printf '%s' "$BUILT_BINARY" > "$SANDBOX/built-binary"
  printf 'a built jar' > "$SANDBOX/built.jar"
  write_licences_for_packing
  texts="$SANDBOX/toolchain-licences"
  case "$handover_fault" in
    "the toolchain's texts lack COPYRIGHT-library.html") mv "$texts/COPYRIGHT-library.html" "$SANDBOX/text.gone" ;;
    "the toolchain's COPYRIGHT-library.html is empty") : > "$texts/COPYRIGHT-library.html" ;;
    "the toolchain's COPYRIGHT-library.html is a symbolic link")
      mv "$texts/COPYRIGHT-library.html" "$SANDBOX/page-elsewhere"
      ln -s "$SANDBOX/page-elsewhere" "$texts/COPYRIGHT-library.html"
      ;;
    "the toolchain's texts lack licenses/Apache-2.0.txt") mv "$texts/licenses/Apache-2.0.txt" "$SANDBOX/text.gone" ;;
    "the toolchain's texts lack licenses/LLVM-exception.txt") mv "$texts/licenses/LLVM-exception.txt" "$SANDBOX/text.gone" ;;
    "the toolchain's texts lack licenses/MIT.txt") mv "$texts/licenses/MIT.txt" "$SANDBOX/text.gone" ;;
    "the toolchain's licenses/MIT.txt is empty") : > "$texts/licenses/MIT.txt" ;;
    "the toolchain's texts lack rustc-version.txt") mv "$texts/rustc-version.txt" "$SANDBOX/text.gone" ;;
    "the toolchain's rustc-version.txt is empty") : > "$texts/rustc-version.txt" ;;
    "the toolchain's rustc-version.txt is not that of a stable rustc") printf 'rustc 1.96.0-beta.3 (0123abcde 2026-03-04)\n' > "$texts/rustc-version.txt" ;;
    "the directory with the toolchain's texts is missing") mv "$texts" "$SANDBOX/texts.gone" ;;
    "the musl version was not handed over") mv "$texts/musl-version.txt" "$SANDBOX/text.gone" ;;
    "the musl version that was handed over is no version") printf 'unknown\n' > "$texts/musl-version.txt" ;;
    "the toolchain links another musl than the checked-in COPYRIGHT is for")
      mv "$texts" "$SANDBOX/texts-of-1.2.5"
      write_libc_archive "$SANDBOX/sysroot" "1.2.6"
      collect_toolchain_licences "$SANDBOX/sysroot"
      ;;
    "the INDEX does not say which musl version its COPYRIGHT is for")
      sed -i 's/  musl libc [0-9.]*, /  musl libc, /' "$SANDBOX/linked-in-licences/INDEX"
      ;;
    "the INDEX lists no COPYRIGHT of musl")
      mv "$SANDBOX/linked-in-licences/musl-COPYRIGHT" "$SANDBOX/text.gone"
      sed -i '/  musl-COPYRIGHT  /d' "$SANDBOX/linked-in-licences/INDEX"
      ;;
    "the binary was compiled by another rustc than the texts are of") printf 'a built binary, which says: rustc version 1.95.1 (fedcba987 2026-02-01)' > "$SANDBOX/built-binary" ;;
    "the binary names two compilers") printf '%s\nrustc version 1.95.1 (fedcba987 2026-02-01)\n' "$BUILT_BINARY" > "$SANDBOX/built-binary" ;;
    "the binary names no rustc") printf 'a built binary' > "$SANDBOX/built-binary" ;;
  esac
  run_release_script pack-release-files.sh "$SANDBOX/built-binary" "$SANDBOX/crate-licences.txt" "$SANDBOX/toolchain-licences" "$SANDBOX/built.jar" 3.0.0 "$a_source_id" "$BUILD_RUN_ID" "$SANDBOX/release-files"
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "::error::${expected_message//SANDBOX/$SANDBOX}" "names what is wrong"
  assert_contains "$SANDBOX/stderr.log" "Nothing was packed." "says nothing was packed"
  assert_contains "$SANDBOX/stderr.log" "in RELEASING.md." "says where to read on"
  assert_equal "$(ls -A "$SANDBOX/release-files" 2>/dev/null)" "" "packs nothing"
  assert_equal "$(cat "$OUTPUT_FILE")" "" "names no artifact"
done <<'CASES'
the toolchain's texts lack COPYRIGHT-library.html|The licence texts of the Rust toolchain that built the binary are not all there: SANDBOX/toolchain-licences/COPYRIGHT-library.html is missing, empty or not a regular file.
the toolchain's COPYRIGHT-library.html is empty|The licence texts of the Rust toolchain that built the binary are not all there: SANDBOX/toolchain-licences/COPYRIGHT-library.html is missing, empty or not a regular file.
the toolchain's COPYRIGHT-library.html is a symbolic link|The licence texts of the Rust toolchain that built the binary are not all there: SANDBOX/toolchain-licences/COPYRIGHT-library.html is missing, empty or not a regular file.
the toolchain's texts lack licenses/Apache-2.0.txt|The licence texts of the Rust toolchain that built the binary are not all there: SANDBOX/toolchain-licences/licenses/Apache-2.0.txt, the text of a licence that COPYRIGHT-library.html names for the standard library's own files, is missing, empty or not a regular file.
the toolchain's texts lack licenses/LLVM-exception.txt|The licence texts of the Rust toolchain that built the binary are not all there: SANDBOX/toolchain-licences/licenses/LLVM-exception.txt, the text of a licence that COPYRIGHT-library.html names for the standard library's own files, is missing, empty or not a regular file.
the toolchain's texts lack licenses/MIT.txt|The licence texts of the Rust toolchain that built the binary are not all there: SANDBOX/toolchain-licences/licenses/MIT.txt, the text of a licence that COPYRIGHT-library.html names for the standard library's own files, is missing, empty or not a regular file.
the toolchain's licenses/MIT.txt is empty|The licence texts of the Rust toolchain that built the binary are not all there: SANDBOX/toolchain-licences/licenses/MIT.txt, the text of a licence that COPYRIGHT-library.html names for the standard library's own files, is missing, empty or not a regular file.
the toolchain's texts lack rustc-version.txt|The licence texts of the Rust toolchain that built the binary are not all there: SANDBOX/toolchain-licences/rustc-version.txt is missing, empty or not a regular file.
the toolchain's rustc-version.txt is empty|The licence texts of the Rust toolchain that built the binary are not all there: SANDBOX/toolchain-licences/rustc-version.txt is missing, empty or not a regular file.
the toolchain's rustc-version.txt is not that of a stable rustc|The licence texts of the Rust toolchain that built the binary are not all there: the first line of SANDBOX/toolchain-licences/rustc-version.txt, 'rustc 1.96.0-beta.3 (0123abcde 2026-03-04)', is not the 'rustc X.Y.Z (HASH DATE)' of a stable toolchain, so it does not say which Rust the texts belong to.
the directory with the toolchain's texts is missing|The licence texts of the Rust toolchain that built the binary are not all there: SANDBOX/toolchain-licences/rustc-version.txt is missing, empty or not a regular file.
the musl version was not handed over|The licence texts of the Rust toolchain that built the binary are not all there: SANDBOX/toolchain-licences/musl-version.txt is missing, empty or not a regular file.
the musl version that was handed over is no version|The licence texts of the Rust toolchain that built the binary are not all there: SANDBOX/toolchain-licences/musl-version.txt does not hold one line with the X.Y.Z version of the musl libc that was linked, so the musl version is not known.
the toolchain links another musl than the checked-in COPYRIGHT is for|The binary is linked with musl libc 1.2.6, the one rustc 1.95.2 (0123abcde 2026-03-04) brings, but linked-in-licences/musl-COPYRIGHT is the COPYRIGHT of musl libc 1.2.5. Nothing was packed. Replace the text with the COPYRIGHT of musl 1.2.6 and update its line in linked-in-licences/INDEX: see 'musl libc' in RELEASING.md.
the INDEX does not say which musl version its COPYRIGHT is for|The musl version that SANDBOX/linked-in-licences/musl-COPYRIGHT is for is not known: the heading of musl-COPYRIGHT in linked-in-licences/INDEX does not start with 'musl libc X.Y.Z,', the version the text is for.
the INDEX lists no COPYRIGHT of musl|The musl version that SANDBOX/linked-in-licences/musl-COPYRIGHT is for is not known: linked-in-licences/INDEX lists no musl-COPYRIGHT.
the binary was compiled by another rustc than the texts are of|The licence texts in SANDBOX/toolchain-licences are those of rustc 1.95.2 (0123abcde 2026-03-04), but the built binary SANDBOX/built-binary does not say that this toolchain, and no other, compiled it (it names: 'rustc version 1.95.1 (fedcba987 2026-02-01)').
the binary names two compilers|The licence texts in SANDBOX/toolchain-licences are those of rustc 1.95.2 (0123abcde 2026-03-04), but the built binary SANDBOX/built-binary does not say that this toolchain, and no other, compiled it (it names: 'rustc version 1.95.1 (fedcba987 2026-02-01), rustc version 1.95.2 (0123abcde 2026-03-04)').
the binary names no rustc|The licence texts in SANDBOX/toolchain-licences are those of rustc 1.95.2 (0123abcde 2026-03-04), but the built binary SANDBOX/built-binary does not say that this toolchain, and no other, compiled it (it names: '').
CASES

while IFS='|' read -r tar_fault expected_reason; do
  echo
  echo "Scenario LI: pack-release-files.sh when the archive it packed is not one a release publishes (tar $tar_fault)"
  new_sandbox
  printf '%s' "$BUILT_BINARY" > "$SANDBOX/built-binary"
  printf 'a built jar' > "$SANDBOX/built.jar"
  write_licences_for_packing
  ln -sf "$script_dir/tar-stub.sh" "$SANDBOX/bin/tar"
  TAR_STUB_REAL="$(command -v tar)" TAR_STUB_FAULT="$tar_fault" \
    run_release_script pack-release-files.sh "$SANDBOX/built-binary" "$SANDBOX/crate-licences.txt" "$SANDBOX/toolchain-licences" "$SANDBOX/built.jar" 3.0.0 "$a_source_id" "$BUILD_RUN_ID" "$SANDBOX/release-files"
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "::error::The packed archive is not one a release publishes: $expected_reason. No checksums were written for it." \
    "says what is wrong with the archive"
  assert_equal "$(cd "$SANDBOX/release-files" && printf '%s ' *)" "$archive_of_3_0_0 " "writes no checksums file and copies no JAR"
  assert_equal "$(cat "$OUTPUT_FILE")" "" "names no artifact"
done <<'CASES'
packs-no-crate-licences|its members are 'pg-migration-lint LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES-RUST-STD.html', not 'pg-migration-lint LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES.txt THIRD-PARTY-LICENSES-RUST-STD.html'
lists-no-details|tar gives the type, mode and size of 0 of its 5 members
CASES

echo
echo "Scenario KU: pack-release-files.sh names the archive for the version it is given"
new_sandbox
printf '%s' "$BUILT_BINARY" > "$SANDBOX/built-binary"
printf 'a built jar' > "$SANDBOX/built.jar"
write_licences_for_packing
run_release_script pack-release-files.sh "$SANDBOX/built-binary" "$SANDBOX/crate-licences.txt" "$SANDBOX/toolchain-licences" "$SANDBOX/built.jar" 3.1.2 "$a_source_id" "$BUILD_RUN_ID" "$SANDBOX/release-files"
assert_exit 0 "exits 0"
assert_equal "$(cd "$SANDBOX/release-files" && printf '%s ' *)" "liquibase-bridge.jar pg-migration-lint-3.1.2-x86_64-unknown-linux-musl.tar.gz release-checksums.txt " \
  "the archive of 3.1.2 carries 3.1.2 in its name"
assert_contains "$SANDBOX/release-files/release-checksums.txt" "  pg-migration-lint-3.1.2-x86_64-unknown-linux-musl.tar.gz" \
  "the checksums file names the archive of 3.1.2"
assert_not_contains "$SANDBOX/release-files/release-checksums.txt" "x86_64-linux.tar.gz" \
  "the checksums file does not name the archive as releases before 3.0.0 did"

echo
for no_release_version in "3.0.0-rc.1" "03.0.0" "3.0" "v3.0.0"; do
  echo "Scenario KV: pack-release-files.sh with the version $no_release_version, which is no plain X.Y.Z"
  new_sandbox
  printf '%s' "$BUILT_BINARY" > "$SANDBOX/built-binary"
  printf 'a built jar' > "$SANDBOX/built.jar"
  write_licences_for_packing
  run_release_script pack-release-files.sh "$SANDBOX/built-binary" "$SANDBOX/crate-licences.txt" "$SANDBOX/toolchain-licences" "$SANDBOX/built.jar" "$no_release_version" "$a_source_id" "$BUILD_RUN_ID" "$SANDBOX/release-files"
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "'$no_release_version' is not a plain X.Y.Z release version, so no archive is named for it." \
    "names the version and says no archive is named for it"
  assert_equal "$(ls -A "$SANDBOX/release-files")" "" "packs nothing"
  echo
done
echo "Scenario EU: pack-release-files.sh into a directory that holds a file already"
new_sandbox
printf '%s' "$BUILT_BINARY" > "$SANDBOX/built-binary"
printf 'a built jar' > "$SANDBOX/built.jar"
write_licences_for_packing
mkdir "$SANDBOX/release-files"
: > "$SANDBOX/release-files/leftover"
run_release_script pack-release-files.sh "$SANDBOX/built-binary" "$SANDBOX/crate-licences.txt" "$SANDBOX/toolchain-licences" "$SANDBOX/built.jar" 3.0.0 "$a_source_id" "$BUILD_RUN_ID" "$SANDBOX/release-files"
assert_exit nonzero "fails"
assert_equal "$(cat "$OUTPUT_FILE")" "" "names no artifact"

echo
echo "Scenario EV: pack-release-files.sh with an empty binary"
new_sandbox
: > "$SANDBOX/built-binary"
printf 'a built jar' > "$SANDBOX/built.jar"
write_licences_for_packing
run_release_script pack-release-files.sh "$SANDBOX/built-binary" "$SANDBOX/crate-licences.txt" "$SANDBOX/toolchain-licences" "$SANDBOX/built.jar" 3.0.0 "$a_source_id" "$BUILD_RUN_ID" "$SANDBOX/release-files"
assert_exit nonzero "fails"
assert_equal "$(cat "$OUTPUT_FILE")" "" "names no artifact"

for linked in binary jar; do
  echo
  echo "Scenario EV: pack-release-files.sh when the built $linked is a symbolic link to a regular file"
  new_sandbox
  printf '%s' "$BUILT_BINARY" > "$SANDBOX/built-binary"
  printf 'a built jar' > "$SANDBOX/built.jar"
  write_licences_for_packing
  printf 'another file' > "$SANDBOX/another-file"
  case "$linked" in
    binary) ln -sf "$SANDBOX/another-file" "$SANDBOX/built-binary" ;;
    jar) ln -sf "$SANDBOX/another-file" "$SANDBOX/built.jar" ;;
  esac
  run_release_script pack-release-files.sh "$SANDBOX/built-binary" "$SANDBOX/crate-licences.txt" "$SANDBOX/toolchain-licences" "$SANDBOX/built.jar" 3.0.0 "$a_source_id" "$BUILD_RUN_ID" "$SANDBOX/release-files"
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "is not a regular file" "says the file is no regular file"
  assert_equal "$(cat "$OUTPUT_FILE")" "" "names no artifact"
done

echo
echo "Scenario EV: pack-release-files.sh with a run id that is no number"
new_sandbox
printf '%s' "$BUILT_BINARY" > "$SANDBOX/built-binary"
printf 'a built jar' > "$SANDBOX/built.jar"
write_licences_for_packing
run_release_script pack-release-files.sh "$SANDBOX/built-binary" "$SANDBOX/crate-licences.txt" "$SANDBOX/toolchain-licences" "$SANDBOX/built.jar" 3.0.0 "$a_source_id" "4242; true" "$SANDBOX/release-files"
assert_exit nonzero "fails"
assert_equal "$(cat "$OUTPUT_FILE")" "" "names no artifact"

echo
echo "Scenario EW: commit-checksums.sh when neither branch has moved"
new_sandbox
run_release_script commit-checksums.sh "$PACKED/release-checksums.txt"
assert_exit 0 "exits 0"
assert_equal "$(jq -r .content "$GH_DIR/sent-blob.json")" "$(cat "$PACKED/release-checksums.txt")" \
  "the blob is the checksums file"
assert_equal "$(jq -c .tree "$GH_DIR/sent-tree.json")" '[{"path":"release-checksums.txt","mode":"100644","type":"blob","sha":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}]' \
  "the tree changes release-checksums.txt and no other path"
assert_equal "$(jq -r .base_tree "$GH_DIR/sent-tree.json")" "1111111111111111111111111111111111111111" \
  "the tree is based on the tree of the head the files were built for"
assert_contains "$GH_LOG" "gh api repos/test-owner/test-repo/git/commits/$HEAD_COMMIT" \
  "reads that tree from the head commit"
assert_equal "$(jq -c .parents "$GH_DIR/sent-commit.json")" "[\"$HEAD_COMMIT\"]" \
  "the commit's only parent is the head the files were built for"
assert_equal "$(jq -r .message "$GH_DIR/sent-commit.json")" "chore(release): record the checksums of the v3.0.0 release files" \
  "the commit message names the version"
assert_contains "$GH_LOG" "gh api --method PATCH repos/test-owner/test-repo/git/refs/heads/$RELEASE_BRANCH" \
  "moves the release pull request's branch"
assert_equal "$(jq -c . "$GH_DIR/sent-ref.json")" "{\"sha\":\"$NEW_COMMIT_SHA\",\"force\":false}" \
  "to the new commit, without force"
assert_not_contains "$GH_LOG" "refs/heads/main" "updates no ref of main"
assert_equal "$(output_value commit_sha)" "$NEW_COMMIT_SHA" "gives the new commit"
assert_equal "$(output_value base_moved)" "false" "says main has not moved"

echo
echo "Scenario HF: commit-checksums.sh when main moves between the check and the moment the commit is on the branch"
new_sandbox
printf '%s\n' "$OTHER_SHA" > "$GH_DIR/ref-main-after-update"
run_release_script commit-checksums.sh "$PACKED/release-checksums.txt"
assert_exit 0 "exits 0: the commit is made"
assert_equal "$(output_value commit_sha)" "$NEW_COMMIT_SHA" "gives the new commit"
assert_equal "$(output_value base_moved)" "true" "says main has moved, so the commit is not ready to merge"

echo
echo "Scenario HK: commit-checksums.sh when main cannot be read once the commit is on the branch"
new_sandbox
echo "unreadable" > "$GH_DIR/ref-main-after-update"
run_release_script commit-checksums.sh "$PACKED/release-checksums.txt"
assert_exit 0 "exits 0: the commit is made"
assert_equal "$(output_value commit_sha)" "$NEW_COMMIT_SHA" "gives the new commit"
assert_equal "$(output_value base_moved)" "true" "does not say main has not moved"

echo
echo "Scenario EX: commit-checksums.sh when main has moved since the build"
new_sandbox
printf '%s\n' "$OTHER_SHA" > "$GH_DIR/ref-main"
run_release_script commit-checksums.sh "$PACKED/release-checksums.txt"
assert_exit nonzero "fails"
assert_equal "$(cat "$OUTPUT_FILE")" "" "gives no commit"
assert_not_contains "$GH_LOG" "--method" "creates nothing and moves no branch"
assert_contains "$SANDBOX/stderr.log" "::error::main has moved from $MAIN_COMMIT to $OTHER_SHA while the release files were built." \
  "says that main has moved"
assert_contains "$SANDBOX/stderr.log" "Start the 'Prepare release' workflow again." "says to prepare the release again"

echo
echo "Scenario EY: commit-checksums.sh when the release branch was rewritten since the build"
new_sandbox
printf '%s\n' "$OTHER_SHA" > "$GH_DIR/ref-$RELEASE_BRANCH"
run_release_script commit-checksums.sh "$PACKED/release-checksums.txt"
assert_exit nonzero "fails"
assert_equal "$(cat "$OUTPUT_FILE")" "" "gives no commit"
assert_not_contains "$GH_LOG" "--method" "creates nothing and moves no branch"
assert_contains "$SANDBOX/stderr.log" "Start the 'Prepare release' workflow again." "says to prepare the release again"

echo
echo "Scenario EZ: commit-checksums.sh when the release branch is rewritten between the check and the update"
new_sandbox
echo "rejected-and-moved" > "$GH_DIR/ref-update"
run_release_script commit-checksums.sh "$PACKED/release-checksums.txt"
assert_exit nonzero "fails"
assert_equal "$(cat "$OUTPUT_FILE")" "" "gives no commit"
assert_contains "$SANDBOX/stderr.log" "Start the 'Prepare release' workflow again." "says to prepare the release again"
assert_equal "$(jq -r .force "$GH_DIR/sent-ref.json")" "false" "the rejected update was not forced"
assert_equal "$(grep -c -- '--method PATCH' "$GH_LOG")" "1" "does not try the update again"

echo
echo "Scenario FA: commit-checksums.sh when the update is rejected though the release branch has not moved"
new_sandbox
echo "rejected" > "$GH_DIR/ref-update"
run_release_script commit-checksums.sh "$PACKED/release-checksums.txt"
assert_exit nonzero "fails"
assert_equal "$(cat "$OUTPUT_FILE")" "" "gives no commit"
assert_not_contains "$SANDBOX/stderr.log" "Start the 'Prepare release' workflow again." "does not say the branch moved"

for refused_branch in "main" "some-feature" "release-please--branches--main/../../main"; do
  echo
  echo "Scenario FB: commit-checksums.sh when asked to commit to $refused_branch"
  new_sandbox
  printf '%s\n' "$HEAD_COMMIT" > "$GH_DIR/ref-some-feature"
  SCENARIO_HEAD_REF="$refused_branch" run_release_script commit-checksums.sh "$PACKED/release-checksums.txt"
  assert_exit nonzero "fails"
  assert_equal "$(cat "$GH_LOG")" "" "makes no gh call"
done

echo
echo "Scenario FC: commit-checksums.sh with a checksums file that cannot be read"
new_sandbox
echo "version 3.0.0" > "$SANDBOX/broken-checksums.txt"
run_release_script commit-checksums.sh "$SANDBOX/broken-checksums.txt"
assert_exit nonzero "fails"
assert_equal "$(cat "$GH_LOG")" "" "makes no gh call"

echo
echo "Scenario FD: set-commit-status.sh"
new_sandbox
run_release_script set-commit-status.sh "$HEAD_COMMIT" pending "Building the release files of v3.0.0. Do not merge yet."
assert_exit 0 "exits 0"
assert_contains "$GH_LOG" "gh api --method POST repos/test-owner/test-repo/statuses/$HEAD_COMMIT" "posts a status for the commit"
assert_equal "$(jq -c . "$GH_DIR/sent-status.json")" '{"state":"pending","context":"release-checksums","description":"Building the release files of v3.0.0. Do not merge yet.","target_url":"https://example.invalid/run/1"}' \
  "with the state, the context release-checksums, the description and the run"

echo
echo "Scenario FE: set-commit-status.sh with a state that is none"
new_sandbox
run_release_script set-commit-status.sh "$HEAD_COMMIT" green "A description."
assert_exit nonzero "fails"
assert_equal "$(cat "$GH_LOG")" "" "makes no gh call"

# Makes TAGGED, a repository whose main is the squash-merged release commit
# of 3.0.0: built from the candidate tree of a release branch that lags
# main, packed, and with the packed release-checksums.txt committed on the
# release branch before the merge. FILES is a copy of the packed files, as
# downloading the artifact gives them, ARTIFACT their artifact's name, and
# BUILD_RUN_COMMIT the commit of main the files were built for. The checkout
# has main as the workflow's has it, as refs/remotes/origin/main, unless
# TAGGED_WITHOUT_FETCHED_MAIN is set. TAGGED_MAIN_HISTORY names a function
# that adds commits to main before the files are built.
# Packs the archive again, as pack-release-files.sh packs it but for the one
# thing ARCHIVE_FAULT names, so that a test can commit the checksums of an
# archive the script itself never makes.
repack_with_fault() {
  local archive="$1" members_dir members=(pg-migration-lint LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES.txt THIRD-PARTY-LICENSES-RUST-STD.html)
  local owner=(--owner=0 --group=0 --numeric-owner)

  members_dir="$(mktemp -d)"
  tar -xzpf "$archive" -C "$members_dir"
  case "$ARCHIVE_FAULT" in
    extra-member)
      printf 'not-the-real-git' > "$members_dir/git"
      members+=(git)
      ;;
    without-a-project-licence) members=(pg-migration-lint LICENSE-APACHE THIRD-PARTY-LICENSES.txt THIRD-PARTY-LICENSES-RUST-STD.html) ;;
    without-the-crate-licences) members=(pg-migration-lint LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES-RUST-STD.html) ;;
    without-the-std-notices) members=(pg-migration-lint LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES.txt) ;;
    empty-std-notices) : > "$members_dir/THIRD-PARTY-LICENSES-RUST-STD.html" ;;
    another-licence-text) printf 'the MIT licence of another project\n' > "$members_dir/LICENSE-MIT" ;;
    empty-crate-licences) : > "$members_dir/THIRD-PARTY-LICENSES.txt" ;;
    binary-is-symlink) ln -sf LICENSE-MIT "$members_dir/pg-migration-lint" ;;
    binary-not-executable) chmod 644 "$members_dir/pg-migration-lint" ;;
    executable-licence) chmod 755 "$members_dir/LICENSE-APACHE" ;;
    another-owner-with-a-space-in-the-name) owner=(--owner='build user:1000' --group='build group:1000') ;;
    binary-last) members=(LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES.txt THIRD-PARTY-LICENSES-RUST-STD.html pg-migration-lint) ;;
    in-a-directory)
      mkdir "$members_dir/pg-migration-lint-3.0.0"
      mv "$members_dir"/LICENSE-* "$members_dir"/THIRD-PARTY-LICENSES* "$members_dir/pg-migration-lint" "$members_dir/pg-migration-lint-3.0.0/"
      members=(pg-migration-lint-3.0.0)
      ;;
    *)
      echo "repack_with_fault: unknown ARCHIVE_FAULT '$ARCHIVE_FAULT'" >&2
      exit 1
      ;;
  esac
  tar --format=ustar --sort=name --mtime='2000-01-01 00:00:00Z' "${owner[@]}" \
    -cf - -C "$members_dir" "${members[@]}" | gzip -n > "$archive"
}

# Starts a fresh sandbox. With ARCHIVE_FAULT set, the release's files and
# committed checksums are those of an archive with that fault.
new_tagged_release() {
  local candidate_id release_head
  new_sandbox
  TAGGED="$(new_repository 2.17.0)"
  add_release_branch "$TAGGED" 3.0.0
  commit_file "$TAGGED" "src/later.rs" "pub fn later() {}" "chore: a commit that changes no release note"
  [[ -z "${TAGGED_MAIN_HISTORY-}" ]] || "$TAGGED_MAIN_HISTORY" "$TAGGED"
  release_head="$(git -C "$TAGGED" rev-parse release)"
  BUILD_RUN_COMMIT="$(git -C "$TAGGED" rev-parse main)"
  RUN_DIR="$TAGGED" run_release_script merge-release-pr.sh "$release_head" "$SANDBOX/candidate"
  candidate_id="$(tail -n 1 "$SANDBOX/stdout.log")"
  printf '%s' "$BUILT_BINARY" > "$SANDBOX/built-binary"
  printf 'a built jar' > "$SANDBOX/built.jar"
  write_licences_for_packing
  run_release_script pack-release-files.sh "$SANDBOX/built-binary" "$SANDBOX/crate-licences.txt" "$SANDBOX/toolchain-licences" "$SANDBOX/built.jar" 3.0.0 "$candidate_id" "$BUILD_RUN_ID" "$SANDBOX/packed"
  ARTIFACT="$(output_value artifact_name)"
  if [[ -n "${ARCHIVE_FAULT-}" ]]; then
    repack_with_fault "$SANDBOX/packed/$archive_of_3_0_0"
    print_release_checksums 3.0.0 "$candidate_id" "$BUILD_RUN_ID" "$(sha256_of_file "$SANDBOX/packed/$archive_of_3_0_0")" \
      "$(sha256_of_file "$SANDBOX/packed/liquibase-bridge.jar")" > "$SANDBOX/packed/release-checksums.txt"
    ARTIFACT="$(release_files_artifact_name "$SANDBOX/packed/release-checksums.txt")"
  fi
  git -C "$TAGGED" checkout --quiet release
  cp "$SANDBOX/packed/release-checksums.txt" "$TAGGED/release-checksums.txt"
  git -C "$TAGGED" add release-checksums.txt
  git -C "$TAGGED" commit --quiet -m "chore(release): record the checksums"
  squash_merge_release_branch "$TAGGED"
  [[ -n "${TAGGED_WITHOUT_FETCHED_MAIN-}" ]] || git -C "$TAGGED" update-ref refs/remotes/origin/main main
  FILES="$SANDBOX/files"
  mkdir "$FILES"
  cp "$SANDBOX/packed/"* "$FILES/"
  : > "$OUTPUT_FILE"
  : > "$GH_LOG"
  build_run
  one_artifact "$ARTIFACT"
  : > "$GH_DIR/release-v3.0.0"
}

main_is_fetched_again() {
  git -C "$1" update-ref refs/remotes/origin/main main
}

echo
echo "Scenario FF: locate-release-files.sh at the merged release commit, built and committed as the workflow does"
new_tagged_release
RUN_DIR="$TAGGED" run_release_script locate-release-files.sh
assert_exit 0 "exits 0"
assert_equal "$(output_value artifact_name)" "$ARTIFACT" "gives the artifact the files were uploaded as"
assert_equal "$(output_value run_id)" "$BUILD_RUN_ID" "gives the run that release-checksums.txt names"
assert_contains "$GH_LOG" "gh api --paginate repos/test-owner/test-repo/actions/runs/$BUILD_RUN_ID/artifacts" \
  "looks for the artifact in that run"
assert_not_contains "$GH_LOG" "repos/test-owner/test-repo/actions/artifacts" \
  "does not search the repository's artifacts by name"

echo
echo "Scenario FG: locate-release-files.sh when the tagged commit has no release-checksums.txt"
new_tagged_release
git -C "$TAGGED" rm --quiet release-checksums.txt
git -C "$TAGGED" commit --quiet -m "chore: remove the checksums"
main_is_fetched_again "$TAGGED"
RUN_DIR="$TAGGED" run_release_script locate-release-files.sh
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "has no release-checksums.txt: the release pull request was merged before the 'Prepare release' workflow had committed the checksums" \
  "says the pull request was merged before the checksum commit"
assert_says_nothing_was_published
assert_equal "$(cat "$GH_LOG")" "" "looks for no artifact"

echo
echo "Scenario FH: locate-release-files.sh when release-checksums.txt is for the previous release (merged before the checksum commit)"
new_tagged_release
SCENARIO_TAG_NAME="v3.0.2" RUN_DIR="$TAGGED" run_release_script locate-release-files.sh
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "release-checksums.txt in the commit of v3.0.2 is for v3.0.0" \
  "names the version the file is for"
assert_says_nothing_was_published
assert_equal "$(cat "$GH_LOG")" "" "looks for no artifact"

echo
echo "Scenario FI: locate-release-files.sh when release-checksums.txt cannot be read"
new_tagged_release
commit_file "$TAGGED" "release-checksums.txt" "version 3.0.0" "chore: break the checksums"
main_is_fetched_again "$TAGGED"
RUN_DIR="$TAGGED" run_release_script locate-release-files.sh
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "cannot be read as the checksums of a release: it has no source line." \
  "says why the file cannot be read"
assert_says_nothing_was_published
assert_equal "$(cat "$GH_LOG")" "" "looks for no artifact"

echo
echo "Scenario FJ: locate-release-files.sh when a commit reached main between the build and the merge"
new_tagged_release
commit_file "$TAGGED" "src/after.rs" "pub fn after() {}" "fix: a commit the release files were not built from"
main_is_fetched_again "$TAGGED"
RUN_DIR="$TAGGED" run_release_script locate-release-files.sh
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "The v3.0.0 files were built from other sources than the commit of v3.0.0 holds" \
  "says the files were built from other sources"
assert_says_nothing_was_published
assert_equal "$(cat "$GH_LOG")" "" "looks for no artifact"

for unusable in "not in the run" "expired" "of another name" "in a run that no longer exists"; do
  echo
  echo "Scenario FK: locate-release-files.sh when the artifact with the files is $unusable"
  new_tagged_release
  case "$unusable" in
    "not in the run") echo '{"artifacts": []}' > "$GH_DIR/artifacts.json" ;;
    "expired") one_artifact "$ARTIFACT" true ;;
    "of another name") one_artifact "${ARTIFACT}-other" ;;
    "in a run that no longer exists") mv "$GH_DIR/run-$BUILD_RUN_ID.json" "$GH_DIR/run-gone.json" ;;
  esac
  RUN_DIR="$TAGGED" run_release_script locate-release-files.sh
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "Workflow run $BUILD_RUN_ID has no artifact named $ARTIFACT that can still be downloaded" \
    "says the files cannot be found, and names the run and the artifact"
  assert_says_nothing_was_published
done

for untrusted in '.head_branch = "some-feature"' '.head_repository.full_name = "someone/test-repo"' \
  '.repository.full_name = "someone/test-repo"' '.path = ".github/workflows/ci.yml"' \
  '.path = ".github/workflows/release-please.yml"' '.event = "push"' '.event = "pull_request"' \
  "a commit outside the release's history" ".head_sha = \"$OTHER_SHA\"" 'del(.head_sha)' '.head_sha = "HEAD"'; do
  echo
  echo "Scenario FR: locate-release-files.sh when the run release-checksums.txt names has $untrusted"
  new_tagged_release
  if [[ "$untrusted" == "a commit outside the release's history" ]]; then
    BUILD_RUN_COMMIT="$(commit_outside_main_of "$TAGGED")"
    build_run
  else
    build_run "$untrusted"
  fi
  RUN_DIR="$TAGGED" run_release_script locate-release-files.sh
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "Workflow run $BUILD_RUN_ID, which release-checksums.txt in the commit of v3.0.0 names as the build of its files, is not a run of .github/workflows/prepare-release.yml started by hand on main of test-owner/test-repo at a commit in the history of v3.0.0 with the same tree" \
    "says the run is no build of release files"
  assert_says_nothing_was_published
  assert_not_contains "$GH_LOG" "/artifacts" "does not look at the run's artifacts"
done

assert_refuses_the_run_as_no_build_of_release_files() {
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "Workflow run $BUILD_RUN_ID, which release-checksums.txt in the commit of v3.0.0 names as the build of its files, is not a run of .github/workflows/prepare-release.yml started by hand on main of test-owner/test-repo at a commit in the history of v3.0.0 with the same tree as v3.0.0 outside the files a release changes" \
    "says the run is no build of release files"
  assert_says_nothing_was_published
  assert_not_contains "$GH_LOG" "/artifacts" "does not look at the run's artifacts"
}

# Called by name, through TAGGED_MAIN_HISTORY.
# shellcheck disable=SC2329
workflow_changed_then_restored() {
  local repository="$1"
  commit_file "$repository" ".github/workflows/prepare-release.yml" "the reviewed workflow" "ci: add the workflow"
  commit_file "$repository" ".github/workflows/prepare-release.yml" "a workflow that keeps other files" "feat: part 1 of a rebase-merged pull request"
  COMMIT_WITH_CHANGED_WORKFLOW="$(git -C "$repository" rev-parse HEAD)"
  commit_file "$repository" ".github/workflows/prepare-release.yml" "the reviewed workflow" "feat: part 2 of a rebase-merged pull request"
}

echo
echo "Scenario HA: locate-release-files.sh when the run ran at a commit inside main's history whose workflow file a later commit restored"
TAGGED_MAIN_HISTORY=workflow_changed_then_restored new_tagged_release
RUN_DIR="$TAGGED" run_release_script locate-release-files.sh
assert_exit 0 "takes the run at the commit the files were built for"
: > "$OUTPUT_FILE"
: > "$GH_LOG"
BUILD_RUN_COMMIT="$COMMIT_WITH_CHANGED_WORKFLOW"
build_run
RUN_DIR="$TAGGED" run_release_script locate-release-files.sh
assert_refuses_the_run_as_no_build_of_release_files

# Called by name, through TAGGED_MAIN_HISTORY. Adds two commits to main that
# differ in CHANGED_AFTER_THE_RUN and nothing else; RUN_COMMIT_BEFORE_THE_CHANGE
# is the first.
# shellcheck disable=SC2329
main_changed_after_the_run() {
  local repository="$1"
  if [[ "$CHANGED_AFTER_THE_RUN" == "only the name of a file" ]]; then
    commit_file "$repository" "scripts/old-name.sh" "echo tool" "ci: add a script"
    RUN_COMMIT_BEFORE_THE_CHANGE="$(git -C "$repository" rev-parse HEAD)"
    git -C "$repository" mv scripts/old-name.sh scripts/new-name.sh
    git -C "$repository" commit --quiet -m "ci: rename the script"
  elif [[ "$CHANGED_AFTER_THE_RUN" == "only the mode of a script" ]]; then
    commit_file "$repository" "scripts/tool.sh" "echo tool" "ci: add a script"
    RUN_COMMIT_BEFORE_THE_CHANGE="$(git -C "$repository" rev-parse HEAD)"
    chmod +x "$repository/scripts/tool.sh"
    git -C "$repository" commit --quiet -am "ci: make the script executable"
  else
    commit_file "$repository" "$CHANGED_AFTER_THE_RUN" "as it was" "ci: add a file"
    RUN_COMMIT_BEFORE_THE_CHANGE="$(git -C "$repository" rev-parse HEAD)"
    commit_file "$repository" "$CHANGED_AFTER_THE_RUN" "as it is now" "fix: change the file"
  fi
}

for CHANGED_AFTER_THE_RUN in "scripts/release/pack-release-files.sh" "Cargo.toml.bak" "verify/lock-tests/Cargo.toml" \
  "verify/lock-tests/Cargo.lock" "docs/CHANGELOG.md" "only the mode of a script" "only the name of a file"; do
  echo
  echo "Scenario HB: locate-release-files.sh when the run ran at an older commit of main, before this changed: $CHANGED_AFTER_THE_RUN"
  TAGGED_MAIN_HISTORY=main_changed_after_the_run new_tagged_release
  BUILD_RUN_COMMIT="$RUN_COMMIT_BEFORE_THE_CHANGE"
  build_run
  RUN_DIR="$TAGGED" run_release_script locate-release-files.sh
  assert_refuses_the_run_as_no_build_of_release_files
done

echo
echo "Scenario HC: locate-release-files.sh when the tag's commit is not on main"
new_tagged_release
git -C "$TAGGED" update-ref refs/remotes/origin/main "$BUILD_RUN_COMMIT"
RUN_DIR="$TAGGED" run_release_script locate-release-files.sh
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "The commit of v3.0.0 is not in the history of main" "says the tag's commit is not on main"
assert_says_nothing_was_published
assert_equal "$(cat "$GH_LOG")" "" "makes no gh call"

echo
echo "Scenario HD: locate-release-files.sh in a checkout that does not have main"
TAGGED_WITHOUT_FETCHED_MAIN=1 new_tagged_release
RUN_DIR="$TAGGED" run_release_script locate-release-files.sh
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "The commit of v3.0.0 is not in the history of main" "says the tag's commit is not on main"
assert_equal "$(cat "$GH_LOG")" "" "makes no gh call"

echo
echo "Scenario FL: locate-release-files.sh when the run cannot be asked for (API error)"
new_tagged_release
echo "actions/runs/$BUILD_RUN_ID/artifacts" > "$GH_DIR/fail"
RUN_DIR="$TAGGED" run_release_script locate-release-files.sh
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "Nothing was published and the major version tag was not moved. To try again, use 'Re-run failed jobs' on this workflow run, or start the Release Please workflow by hand on the base branch with the tag v3.0.0 ('Re-run all jobs' publishes nothing)." \
  "says nothing was published and how to run the job again"
assert_equal "$(cat "$OUTPUT_FILE")" "" "writes no output"

echo
echo "Scenario FS: locate-release-files.sh when the tag has no GitHub release"
new_tagged_release
mv "$GH_DIR/release-v3.0.0" "$GH_DIR/release-gone"
RUN_DIR="$TAGGED" run_release_script locate-release-files.sh
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "Could not read a GitHub release for the tag v3.0.0" "says the tag has no release"
assert_contains "$SANDBOX/stderr.log" "Nothing was published and the major version tag was not moved." "says nothing was published"
assert_equal "$(cat "$OUTPUT_FILE")" "" "writes no output"
assert_not_contains "$GH_LOG" "actions/runs" "looks for no artifact"

echo
echo "Scenario FM: locate-release-files.sh with a tag that is not vX.Y.Z"
new_tagged_release
SCENARIO_TAG_NAME="pg-migration-lint-v3.0.0" RUN_DIR="$TAGGED" run_release_script locate-release-files.sh
assert_exit nonzero "fails"
assert_says_nothing_was_published

echo
echo "Scenario FN: verify-release-files.sh with the files the release pull request built"
new_tagged_release
RUN_DIR="$TAGGED" run_release_script verify-release-files.sh "$FILES"
assert_exit 0 "exits 0"
for asset in "$archive_of_3_0_0" liquibase-bridge.jar; do
  assert_equal "$(cat "$FILES/$asset.sha256")" "$(cd "$FILES" && sha256sum "$asset")" \
    "writes $asset.sha256 as sha256sum prints it"
done
assert_equal "$(cat "$FILES/$archive_of_3_0_0.sha256")" "$(grep 'tar.gz$' "$TAGGED/release-checksums.txt")" \
  "the .sha256 of the archive is the committed line"
assert_equal "$(output_value archive_asset)" "$archive_of_3_0_0" "gives the upload step the name of the archive of the tag's version"
assert_contains "$SANDBOX/stdout.log" "$archive_of_3_0_0: holds pg-migration-lint LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES.txt THIRD-PARTY-LICENSES-RUST-STD.html, the licence files as in the commit of v3.0.0" \
  "says that the archive holds the binary and the licence texts"
assert_equal "$(cd "$FILES" && printf '%s ' *)" \
  "liquibase-bridge.jar liquibase-bridge.jar.sha256 $archive_of_3_0_0 $archive_of_3_0_0.sha256 release-checksums.txt " \
  "the directory holds the four files to upload and the checksums file, and nothing else"

echo
echo "Scenario KW: verify-release-files.sh when the archive in the artifact is named for another version"
new_tagged_release
mv "$FILES/$archive_of_3_0_0" "$FILES/pg-migration-lint-3.0.2-x86_64-unknown-linux-musl.tar.gz" || true
RUN_DIR="$TAGGED" run_release_script verify-release-files.sh "$FILES"
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "The artifact with the v3.0.0 files holds no $archive_of_3_0_0." "names the archive the release needs"
assert_says_nothing_was_published
assert_equal "$(output_value archive_asset)" "" "gives the upload step no archive name"

echo
echo "Scenario KX: verify-release-files.sh when the archive in the artifact has the name releases before 3.0.0 had"
new_tagged_release
mv "$FILES/$archive_of_3_0_0" "$FILES/pg-migration-lint-x86_64-linux.tar.gz" || true
RUN_DIR="$TAGGED" run_release_script verify-release-files.sh "$FILES"
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "The artifact with the v3.0.0 files holds no $archive_of_3_0_0." "names the archive the release needs"
assert_says_nothing_was_published

for misnamed_archive in "pg-migration-lint-3.0.2-x86_64-unknown-linux-musl.tar.gz" "pg-migration-lint-x86_64-linux.tar.gz"; do
  echo
  echo "Scenario KY: verify-release-files.sh when the committed release-checksums.txt of 3.0.0 gives the hash of $misnamed_archive"
  new_tagged_release
  commit_file "$TAGGED" "release-checksums.txt" "$(sed "s/  $archive_of_3_0_0\$/  $misnamed_archive/" "$TAGGED/release-checksums.txt")" "chore: name another archive" || true
  RUN_DIR="$TAGGED" run_release_script verify-release-files.sh "$FILES"
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "cannot be read as the checksums of a release: line 7 gives the hash of $misnamed_archive, which is neither $archive_of_3_0_0, the archive of version 3.0.0, nor liquibase-bridge.jar." \
    "says which archive the file of 3.0.0 must name"
  assert_says_nothing_was_published
  assert_equal "$(output_value archive_asset)" "" "gives the upload step no archive name"
  assert_equal "$(cd "$FILES" && printf '%s ' *.sha256)" "*.sha256 " "writes no .sha256"
done

for damaged in "$archive_of_3_0_0" liquibase-bridge.jar; do
  echo
  echo "Scenario FO: verify-release-files.sh when $damaged is not the file with the committed hash"
  new_tagged_release
  printf 'x' >> "$FILES/$damaged"
  RUN_DIR="$TAGGED" run_release_script verify-release-files.sh "$FILES"
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "$damaged from the artifact has the SHA-256 $(sha256_of_file "$FILES/$damaged"), but release-checksums.txt in the commit of v3.0.0 records" \
    "names the file, its hash and the committed one"
  assert_says_nothing_was_published
  if [[ -e "$FILES/$damaged.sha256" ]]; then
    fail "writes no .sha256 for the file"
  else
    pass "writes no .sha256 for the file"
  fi
done

echo
echo "Scenario HE: verify-release-files.sh when the JAR in the artifact is a symlink to a file with the committed hash"
new_tagged_release
mv "$FILES/liquibase-bridge.jar" "$SANDBOX/jar-elsewhere"
ln -s "$SANDBOX/jar-elsewhere" "$FILES/liquibase-bridge.jar"
RUN_DIR="$TAGGED" run_release_script verify-release-files.sh "$FILES"
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "The artifact with the v3.0.0 files holds no liquibase-bridge.jar." "does not take the symlink for the file"
assert_says_nothing_was_published

echo
echo "Scenario FP: verify-release-files.sh when the artifact holds no JAR"
new_tagged_release
mv "$FILES/liquibase-bridge.jar" "$FILES/liquibase-bridge.jar.gone"
RUN_DIR="$TAGGED" run_release_script verify-release-files.sh "$FILES"
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "holds no liquibase-bridge.jar" "names the missing file"
assert_says_nothing_was_published

while IFS='|' read -r ARCHIVE_FAULT expected_reason; do
  echo
  echo "Scenario LD: verify-release-files.sh when the archive has the committed hash and is not what a release publishes ($ARCHIVE_FAULT)"
  new_tagged_release
  RUN_DIR="$TAGGED" run_release_script verify-release-files.sh "$FILES"
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "$archive_of_3_0_0 has the committed SHA-256, but it is not an archive a release publishes: $expected_reason." \
    "says what is wrong with the archive"
  assert_contains "$SANDBOX/stderr.log" "Trying again gives the same file, so v3.0.0 cannot get files any more" \
    "says that trying again does not help"
  assert_says_nothing_was_published
done <<'CASES'
extra-member|its members are 'pg-migration-lint LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES.txt THIRD-PARTY-LICENSES-RUST-STD.html git', not 'pg-migration-lint LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES.txt THIRD-PARTY-LICENSES-RUST-STD.html'
without-a-project-licence|its members are 'pg-migration-lint LICENSE-APACHE THIRD-PARTY-LICENSES.txt THIRD-PARTY-LICENSES-RUST-STD.html', not 'pg-migration-lint LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES.txt THIRD-PARTY-LICENSES-RUST-STD.html'
without-the-crate-licences|its members are 'pg-migration-lint LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES-RUST-STD.html', not 'pg-migration-lint LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES.txt THIRD-PARTY-LICENSES-RUST-STD.html'
without-the-std-notices|its members are 'pg-migration-lint LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES.txt', not 'pg-migration-lint LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES.txt THIRD-PARTY-LICENSES-RUST-STD.html'
binary-last|its members are 'LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES.txt THIRD-PARTY-LICENSES-RUST-STD.html pg-migration-lint', not 'pg-migration-lint LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES.txt THIRD-PARTY-LICENSES-RUST-STD.html'
in-a-directory|its members are 'pg-migration-lint-3.0.0/ pg-migration-lint-3.0.0/LICENSE-APACHE pg-migration-lint-3.0.0/LICENSE-MIT pg-migration-lint-3.0.0/THIRD-PARTY-LICENSES-RUST-STD.html pg-migration-lint-3.0.0/THIRD-PARTY-LICENSES.txt pg-migration-lint-3.0.0/pg-migration-lint', not 'pg-migration-lint LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES.txt THIRD-PARTY-LICENSES-RUST-STD.html'
another-licence-text|its member LICENSE-MIT is not the repository's LICENSE-MIT
empty-crate-licences|its member THIRD-PARTY-LICENSES.txt is empty
empty-std-notices|its member THIRD-PARTY-LICENSES-RUST-STD.html is empty
binary-is-symlink|its member pg-migration-lint has the type and mode lrwxrwxrwx, not -rwxr-xr-x
binary-not-executable|its member pg-migration-lint has the type and mode -rw-r--r--, not -rwxr-xr-x
executable-licence|its member LICENSE-APACHE has the type and mode -rwxr-xr-x, not -rw-r--r--
CASES
unset ARCHIVE_FAULT

echo
echo "Scenario LJ: verify-release-files.sh when the members of the archive have another owner, whose name has a space"
ARCHIVE_FAULT=another-owner-with-a-space-in-the-name
new_tagged_release
unset ARCHIVE_FAULT
tar -tvzf "$FILES/$archive_of_3_0_0" > "$SANDBOX/archive-listing.txt"
assert_contains "$SANDBOX/archive-listing.txt" "build user/build group" "the archive names an owner with a space"
RUN_DIR="$TAGGED" run_release_script verify-release-files.sh "$FILES"
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "$archive_of_3_0_0 has the committed SHA-256, but it is not an archive a release publishes: its member pg-migration-lint has the owner and group 1000/1000, not 0/0." \
  "names the owner and group by their numbers, not by a name whose second word would be read as the size"
assert_says_nothing_was_published

echo
echo "Scenario LE: verify-release-files.sh when the tagged commit has another LICENSE-MIT than the archive"
new_tagged_release
printf 'a licence changed after the files were built\n' > "$TAGGED/LICENSE-MIT"
RUN_DIR="$TAGGED" run_release_script verify-release-files.sh "$FILES"
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "its member LICENSE-MIT is not the repository's LICENSE-MIT" "names the licence file that differs"
assert_says_nothing_was_published

echo
echo "Scenario FQ: verify-release-files.sh when release-checksums.txt is for another version than the tag"
new_tagged_release
SCENARIO_TAG_NAME="v3.0.2" RUN_DIR="$TAGGED" run_release_script verify-release-files.sh "$FILES"
assert_exit nonzero "fails"
assert_says_nothing_was_published
if [[ -e "$FILES/$archive_of_3_0_0.sha256" ]]; then
  fail "writes no .sha256"
else
  pass "writes no .sha256"
fi

echo
echo "Scenario GA: source-id.sh in a tree with an unresolved merge"
new_sandbox
repository="$(new_repository 2.17.0)"
add_release_branch "$repository" 3.0.0
commit_file "$repository" "CHANGELOG.md" "# Another changelog" "docs: rewrite the changelog"
git -C "$repository" merge --quiet --no-commit release > /dev/null 2>&1 || true
RUN_DIR="$repository" run_release_script source-id.sh
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "has unmerged entries, so it has no source id" "says the index has unmerged entries"
assert_equal "$(cat "$SANDBOX/stdout.log")" "" "prints no source id"

echo
echo "Scenario GB: check-release-pr-files.sh when the release branch changes what release-please changes, and lags main"
new_sandbox
repository="$(new_repository 2.17.0)"
add_release_branch "$repository" 3.0.0
commit_file "$repository" "src/later.rs" "pub fn later() {}" "chore: a commit on main after the release branch was made"
RUN_DIR="$repository" run_release_script check-release-pr-files.sh "$(git -C "$repository" rev-parse release)"
assert_exit 0 "exits 0: the commit on main is no change of the pull request"

echo
echo "Scenario GC: check-release-pr-files.sh when the checksum commit is on the release branch"
git -C "$repository" checkout --quiet release
commit_file "$repository" "release-checksums.txt" "$(cat "$(checksums_file_for 3.0.0 "$a_source_id")")" "chore(release): record the checksums"
git -C "$repository" checkout --quiet main
RUN_DIR="$repository" run_release_script check-release-pr-files.sh "$(git -C "$repository" rev-parse release)"
assert_exit 0 "exits 0"

# Makes `repository` with a release branch for 3.0.0 on which the given
# shell command has been run and committed.
new_release_branch_with() {
  repository="$(new_repository 2.17.0)"
  add_release_branch "$repository" 3.0.0
  git -C "$repository" checkout --quiet release
  (cd "$repository" && eval "$1")
  git -C "$repository" add --all
  git -C "$repository" commit --quiet -m "chore: a commit on the release branch"
  git -C "$repository" checkout --quiet main
}

# Prints the path of a file that reads as the checksums of 3.0.0 and compiles
# as a Rust build script: every line but the five values is a comment to the
# checksums reader, and the values are inside a Rust block comment.
polyglot_checksums_file() {
  local file
  file="$(mktemp)"
  {
    echo '#![allow(unused)] /*'
    grep -v '^#' "$(checksums_file_for 3.0.0 "$a_source_id")"
    echo '# */ fn main() { println!("run at build time"); }'
  } > "$file"
  printf '%s\n' "$file"
}

for hostile in "Rust code that Cargo.toml names as the build script" "a directory" "a symlink" "an executable file with checksums" \
  "checksums and Rust code at once, which Cargo.toml names as the build script through ../candidate" \
  "checksums with a comment line the workflow does not write" "checksums without the comment lines the workflow writes"; do
  echo
  echo "Scenario HM: check-release-pr-files.sh when the release branch's release-checksums.txt is $hostile"
  new_sandbox
  case "$hostile" in
    "Rust code that Cargo.toml names as the build script")
      new_release_branch_with 'echo "fn main() { println!(\"run at build time\"); }" > release-checksums.txt; echo "build = \"release-checksums.txt\"" >> Cargo.toml'
      expected_refusal="release-checksums.txt on the release pull request's branch cannot be read as the checksums of a release"
      ;;
    "a directory")
      new_release_branch_with 'mkdir release-checksums.txt; echo "fn main() {}" > release-checksums.txt/build.rs'
      expected_refusal="changes files a release does not change: release-checksums.txt/build.rs."
      ;;
    "a symlink")
      new_release_branch_with 'ln -s src/lib.rs release-checksums.txt'
      expected_refusal="release-checksums.txt on the release pull request's branch is not a regular file"
      ;;
    "an executable file with checksums")
      new_release_branch_with "cp '$(checksums_file_for 3.0.0 "$a_source_id")' release-checksums.txt; chmod +x release-checksums.txt"
      expected_refusal="release-checksums.txt on the release pull request's branch is not a regular file"
      ;;
    "checksums and Rust code at once, which Cargo.toml names as the build script through ../candidate")
      polyglot="$(polyglot_checksums_file)"
      if read_release_checksums "$polyglot"; then
        pass "the file reads as the checksums of a release"
      else
        fail "the file reads as the checksums of a release ($RELEASE_CHECKSUMS_ERROR)"
      fi
      new_release_branch_with "cp '$polyglot' release-checksums.txt; echo 'build = \"../candidate/release-checksums.txt\"' >> Cargo.toml"
      expected_refusal="release-checksums.txt on the release pull request's branch is not written as the 'Prepare release' workflow writes it"
      ;;
    "checksums with a comment line the workflow does not write")
      new_release_branch_with "cp '$(checksums_file_for 3.0.0 "$a_source_id")' release-checksums.txt; echo '# one more comment' >> release-checksums.txt"
      expected_refusal="release-checksums.txt on the release pull request's branch is not written as the 'Prepare release' workflow writes it"
      ;;
    "checksums without the comment lines the workflow writes")
      new_release_branch_with "grep -v '^#' '$(checksums_file_for 3.0.0 "$a_source_id")' > release-checksums.txt"
      expected_refusal="release-checksums.txt on the release pull request's branch is not written as the 'Prepare release' workflow writes it"
      ;;
  esac
  RUN_DIR="$repository" run_release_script check-release-pr-files.sh "$(git -C "$repository" rev-parse release)"
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "$expected_refusal" "says what is wrong with the file"
done

for not_regular in "Cargo.toml is a symlink out of the tree" "Cargo.lock is a symlink" "CHANGELOG.md is executable"; do
  echo
  echo "Scenario HU: check-release-pr-files.sh when on the release branch $not_regular"
  new_sandbox
  case "$not_regular" in
    "Cargo.toml is a symlink out of the tree") new_release_branch_with 'ln -sf ../outside-the-tree/Cargo.toml Cargo.toml'; file=Cargo.toml ;;
    "Cargo.lock is a symlink") new_release_branch_with 'ln -sf Cargo.toml Cargo.lock'; file=Cargo.lock ;;
    "CHANGELOG.md is executable") new_release_branch_with 'chmod +x CHANGELOG.md'; file=CHANGELOG.md ;;
  esac
  RUN_DIR="$repository" run_release_script check-release-pr-files.sh "$(git -C "$repository" rev-parse release)"
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "$file on the release pull request's branch is not a regular file" "names the file that is not a regular file"
done

assert_no_checksums_file_under() {
  local found
  found="$(find "$@" -name release-checksums.txt | tr '\n' ' ')"
  assert_equal "$found" "" "no file named release-checksums.txt is written anywhere a build could read it"
}

echo
echo "Scenario HN: export-build-tree.sh for a release pull request that holds checksums and lags main"
new_sandbox
new_release_branch_with "cp '$(checksums_file_for 3.0.0 "$a_source_id")' release-checksums.txt"
commit_file "$repository" "src/later.rs" "pub fn later() {}" "chore: a commit on main after the release branch was made"
release_head="$(git -C "$repository" rev-parse release)"
RUN_DIR="$repository" run_release_script export-build-tree.sh "$release_head" "$SANDBOX/build"
assert_exit 0 "exits 0"
exported_source_id="$(tail -n 1 "$SANDBOX/stdout.log")"
assert_equal "$(cd "$SANDBOX/build" && find . -type f | sort | tr '\n' ' ')" "./CHANGELOG.md ./Cargo.lock ./Cargo.toml ./LICENSE-APACHE ./LICENSE-MIT ./src/later.rs ./src/lib.rs " \
  "the build tree holds the tracked files of the merge, without release-checksums.txt and git's own"
assert_contains "$SANDBOX/build/Cargo.toml" 'version = "3.0.0"' "the build tree has the release's version"
assert_no_checksums_file_under "$SANDBOX" "$repository"
assert_equal "$(git -C "$repository" status --porcelain)" "" "leaves the checkout it ran in unchanged"
assert_equal "$(git -C "$repository" worktree list | wc -l)" "1" "makes no work tree of the merge"
RUN_DIR="$repository" run_release_script merge-release-pr.sh "$release_head" "$SANDBOX/candidate"
assert_equal "$exported_source_id" "$(tail -n 1 "$SANDBOX/stdout.log")" "prints the source id merge-release-pr.sh gives for the same merge"

echo
echo "Scenario HY: export-build-tree.sh in a checkout of main narrowed to its scripts, where main holds the previous release's checksums"
new_sandbox
repository="$(new_repository 2.17.0)"
commit_file "$repository" "release-checksums.txt" "$(cat "$(checksums_file_for 2.17.0 "$a_source_id")")" "chore(main): release 2.17.0"
commit_file "$repository" "scripts/release/tool.sh" "echo tool" "ci: add a script"
add_release_branch "$repository" 3.0.0
git -C "$repository" sparse-checkout set --no-cone '/scripts/'
if [[ -e "$repository/release-checksums.txt" || -e "$repository/Cargo.toml" ]]; then
  fail "the narrowed checkout holds only scripts"
else
  pass "the narrowed checkout holds only scripts"
fi
RUN_DIR="$repository" run_release_script export-build-tree.sh "$(git -C "$repository" rev-parse release)" "$SANDBOX/build"
assert_exit 0 "exits 0"
assert_equal "$(cd "$SANDBOX/build" && find . -type f | sort | tr '\n' ' ')" "./CHANGELOG.md ./Cargo.lock ./Cargo.toml ./LICENSE-APACHE ./LICENSE-MIT ./scripts/release/tool.sh ./src/lib.rs " \
  "the build tree holds every tracked file of the merge but release-checksums.txt, not only the scripts"
assert_no_checksums_file_under "$SANDBOX" "$repository"
run_release_script check-no-checksums-file.sh "$SANDBOX"
assert_exit 0 "check-no-checksums-file.sh passes for the sandbox"
run_release_script check-no-checksums-file.sh "$repository"
assert_exit 0 "check-no-checksums-file.sh passes for the narrowed checkout, git's directory included"

echo
echo "Scenario HO: export-build-tree.sh when the release branch's release-checksums.txt is checksums and Rust code at once and Cargo.toml names ../candidate/release-checksums.txt as the build script"
new_sandbox
new_release_branch_with "cp '$(polyglot_checksums_file)' release-checksums.txt; echo 'build = \"../candidate/release-checksums.txt\"' >> Cargo.toml"
RUN_DIR="$repository" run_release_script export-build-tree.sh "$(git -C "$repository" rev-parse release)" "$SANDBOX/build"
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "Cargo.toml in the tree that merging the release pull request gives differs from the base branch's in line 5, which is not the version of the pg-migration-lint package (line 3)" \
  "names the line of Cargo.toml that a release does not change"
assert_no_checksums_file_under "$SANDBOX" "$repository"
if [[ -e "$SANDBOX/build" || -e "$SANDBOX/candidate" ]]; then
  fail "makes no build tree and no ../candidate"
else
  pass "makes no build tree and no ../candidate"
fi

echo
echo "Scenario HP: export-build-tree.sh when the merged tree's release-checksums.txt is a directory"
new_sandbox
new_release_branch_with 'mkdir release-checksums.txt; echo "fn main() {}" > release-checksums.txt/build.rs'
RUN_DIR="$repository" run_release_script export-build-tree.sh "$(git -C "$repository" rev-parse release)" "$SANDBOX/build"
assert_exit nonzero "fails"
if [[ -e "$SANDBOX/build" ]]; then
  fail "makes no build tree"
else
  pass "makes no build tree"
fi

echo
echo "Scenario HQ: export-build-tree.sh when the release branch conflicts with main"
new_sandbox
repository="$(new_repository 2.17.0)"
add_release_branch "$repository" 3.0.0
commit_file "$repository" "CHANGELOG.md" "# Another changelog" "docs: rewrite the changelog"
RUN_DIR="$repository" run_release_script export-build-tree.sh "$(git -C "$repository" rev-parse release)" "$SANDBOX/build"
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "does not merge cleanly" "says the pull request does not merge cleanly"
if [[ -e "$SANDBOX/build" ]]; then
  fail "makes no build tree"
else
  pass "makes no build tree"
fi

echo
echo "Scenario HR: export-build-tree.sh when the build directory exists already"
new_sandbox
repository="$(new_repository 2.17.0)"
add_release_branch "$repository" 3.0.0
mkdir "$SANDBOX/build"
RUN_DIR="$repository" run_release_script export-build-tree.sh "$(git -C "$repository" rev-parse release)" "$SANDBOX/build"
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "exists already" "says the directory exists"

echo
echo "Scenario HS: export-build-tree.sh with a build directory given relative to the directory it is run in"
new_sandbox
repository="$(new_repository 2.17.0)"
add_release_branch "$repository" 3.0.0
RUN_DIR="$repository/src" run_release_script export-build-tree.sh "$(git -C "$repository" rev-parse release)" "relative-build"
assert_exit 0 "exits 0"
if [[ -f "$repository/src/relative-build/Cargo.toml" ]]; then
  pass "makes the build tree under the directory it was run in"
else
  fail "makes the build tree under the directory it was run in"
fi

echo
echo "Scenario HV: export-build-tree.sh when a .gitattributes of the tree makes git write other bytes than the tracked ones"
new_sandbox
repository="$(new_repository 2.17.0)"
commit_file "$repository" ".gitattributes" "*.rs ident" "chore: expand ident in sources"
ident_keyword="\$Id\$"
commit_file "$repository" "src/id.rs" "// ${ident_keyword}" "feat: a file with an ident keyword"
add_release_branch "$repository" 3.0.0
RUN_DIR="$repository" run_release_script export-build-tree.sh "$(git -C "$repository" rev-parse release)" "$SANDBOX/build"
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "src/id.rs in the build tree does not have the bytes of the tracked file" "names the file whose bytes differ"

for where in "in the directory itself" "in a subdirectory" "as a directory" "as a dangling symlink"; do
  echo
  echo "Scenario HT: check-no-checksums-file.sh when a release-checksums.txt is there $where"
  new_sandbox
  mkdir -p "$SANDBOX/workspace/candidate" "$SANDBOX/workspace/build"
  case "$where" in
    "in the directory itself") echo "fn main() {}" > "$SANDBOX/workspace/release-checksums.txt" ;;
    "in a subdirectory") echo "fn main() {}" > "$SANDBOX/workspace/candidate/release-checksums.txt" ;;
    "as a directory") mkdir "$SANDBOX/workspace/build/release-checksums.txt" ;;
    "as a dangling symlink") ln -s nowhere "$SANDBOX/workspace/build/release-checksums.txt" ;;
  esac
  run_release_script check-no-checksums-file.sh "$SANDBOX/workspace"
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "Nothing was built." "says nothing was built"
done

echo
echo "Scenario HW: check-no-checksums-file.sh when no release-checksums.txt is there"
new_sandbox
mkdir -p "$SANDBOX/workspace/build/docs"
echo "another name" > "$SANDBOX/workspace/build/docs/release-checksums.txt.md"
run_release_script check-no-checksums-file.sh "$SANDBOX/workspace"
assert_exit 0 "exits 0"

# Prints the path of a file that reads as a changelog and compiles as a Rust
# build script.
polyglot_changelog() {
  local file
  file="$(mktemp)"
  printf '%s\n' '//! # Changelog' '//!' '//! ## 3.0.0' 'fn main() { println!("run at build time"); }' > "$file"
  printf '%s\n' "$file"
}

for cargo_change in "Cargo.toml names CHANGELOG.md, a changelog and Rust code at once, as the build script" \
  "Cargo.lock has another version of a dependency" "Cargo.toml has a [patch] table" "Cargo.toml has another edition" \
  "Cargo.toml has a line more above the version" "Cargo.lock has another version of the package than Cargo.toml" \
  "Cargo.toml has a version that is no X.Y.Z" "Cargo.toml has a version of two numbers" "Cargo.toml inherits its version" "Cargo.lock ends without a newline" \
  "Cargo.toml is empty" "Cargo.lock is not there" "release-checksums.txt is of another release than Cargo.toml"; do
  echo
  echo "Scenario IA: check-release-pr-files.sh when on the release branch $cargo_change"
  new_sandbox
  case "$cargo_change" in
    "Cargo.toml names CHANGELOG.md, a changelog and Rust code at once, as the build script")
      new_release_branch_with "cp '$(polyglot_changelog)' CHANGELOG.md; echo 'build = \"CHANGELOG.md\"' >> Cargo.toml"
      expected_refusal="Cargo.toml on the release pull request's branch differs from the base branch's in line 5, which is not the version of the pg-migration-lint package (line 3)"
      ;;
    "Cargo.lock has another version of a dependency")
      new_release_branch_with 'sed -i "3s/.*/version = \"0.9.0\"/" Cargo.lock'
      expected_refusal="Cargo.lock on the release pull request's branch differs from the base branch's in line 3, which is not the version of the pg-migration-lint package (line 7)"
      ;;
    "Cargo.toml has a [patch] table")
      new_release_branch_with 'printf "\n[patch.crates-io]\nanyhow = { path = \"vendored\" }\n" >> Cargo.toml'
      expected_refusal="Cargo.toml on the release pull request's branch differs from the base branch's in line 5,"
      ;;
    "Cargo.toml has another edition")
      new_release_branch_with 'sed -i "s/^edition = .*/edition = \"2021\"/" Cargo.toml'
      expected_refusal="Cargo.toml on the release pull request's branch differs from the base branch's in line 4,"
      ;;
    "Cargo.toml has a line more above the version")
      new_release_branch_with 'sed -i "2a build = \"CHANGELOG.md\"" Cargo.toml'
      expected_refusal="Line 3 of Cargo.toml on the release pull request's branch, where the base branch has the version of the pg-migration-lint package, is not 'version = \"X.Y.Z\"'"
      ;;
    "Cargo.lock has another version of the package than Cargo.toml")
      new_release_branch_with 'sed -i "7s/.*/version = \"3.0.1\"/" Cargo.lock'
      expected_refusal="Cargo.toml has the version 3.0.0 and Cargo.lock 3.0.1"
      ;;
    "Cargo.toml has a version that is no X.Y.Z")
      new_release_branch_with 'sed -i "3s/.*/version = \"3.0.0-rc.1\"/" Cargo.toml'
      expected_refusal="Line 3 of Cargo.toml on the release pull request's branch"
      ;;
    "Cargo.toml has a version of two numbers")
      new_release_branch_with 'sed -i "3s/.*/version = \"3.0\"/" Cargo.toml'
      expected_refusal="Line 3 of Cargo.toml on the release pull request's branch"
      ;;
    "Cargo.toml inherits its version")
      new_release_branch_with 'sed -i "3s/.*/version.workspace = true/" Cargo.toml'
      expected_refusal="Line 3 of Cargo.toml on the release pull request's branch"
      ;;
    "Cargo.lock ends without a newline")
      new_release_branch_with 'truncate -s -1 Cargo.lock'
      expected_refusal="Cargo.lock on the release pull request's branch differs from the base branch's in the end of its last line"
      ;;
    "Cargo.toml is empty")
      new_release_branch_with 'true > Cargo.toml'
      expected_refusal="Line 3 of Cargo.toml on the release pull request's branch"
      ;;
    "Cargo.lock is not there")
      new_release_branch_with 'git mv Cargo.lock CHANGELOG.md.moved; git mv -f CHANGELOG.md.moved CHANGELOG.md'
      expected_refusal="Cargo.lock is not a file on the release pull request's branch"
      ;;
    "release-checksums.txt is of another release than Cargo.toml")
      new_release_branch_with "cp '$(checksums_file_for 3.0.1 "$a_source_id")' release-checksums.txt"
      expected_refusal="release-checksums.txt on the release pull request's branch is of the release 3.0.1, and Cargo.toml has the version 3.0.0"
      ;;
  esac
  RUN_DIR="$repository" run_release_script check-release-pr-files.sh "$(git -C "$repository" rev-parse release)"
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "$expected_refusal" "says what a release does not change"
  assert_contains "$SANDBOX/stderr.log" "do not merge the pull request" "says not to merge"
done

echo
echo "Scenario IB: check-release-pr-files.sh for this repository's own Cargo.toml and Cargo.lock with only the package version changed"
new_sandbox
repository="$(new_repository 2.17.0)"
cp "$repo_root/Cargo.toml" "$repo_root/Cargo.lock" "$repository/"
git -C "$repository" commit --quiet -am "chore: the real manifest and lock file"
git -C "$repository" checkout --quiet -b release main
sed -i '0,/^version = .*/s//version = "999.0.0"/' "$repository/Cargo.toml"
sed -i '/^name = "pg-migration-lint"$/{n;s/.*/version = "999.0.0"/}' "$repository/Cargo.lock"
echo "## 999.0.0" >> "$repository/CHANGELOG.md"
git -C "$repository" commit --quiet -am "chore(main): release 999.0.0"
git -C "$repository" checkout --quiet main
assert_equal "$(git -C "$repository" diff --numstat main release -- Cargo.toml Cargo.lock | tr '\t\n' '  ')" "1 1 Cargo.lock 1 1 Cargo.toml " \
  "the release branch changes one line of each file"
RUN_DIR="$repository" run_release_script check-release-pr-files.sh "$(git -C "$repository" rev-parse release)"
assert_exit 0 "exits 0"

echo
echo "Scenario II: check-release-pr-files.sh when Cargo.toml and Cargo.lock have a version line outside the package's own entry"
new_sandbox
repository="$(new_repository 2.17.0)"
printf '\n[package.metadata.docs]\nversion = "1.0.0"\n' >> "$repository/Cargo.toml"
printf '\n[[patch.unused]]\nname = "pg-migration-lint"\nversion = "0.0.1"\n' >> "$repository/Cargo.lock"
git -C "$repository" commit --quiet -am "chore: metadata with a version"
add_release_branch "$repository" 3.0.0
RUN_DIR="$repository" run_release_script check-release-pr-files.sh "$(git -C "$repository" rev-parse release)"
assert_exit 0 "exits 0"

echo
echo "Scenario IJ: check-release-pr-files.sh when main's Cargo.lock has no entry of the package"
new_sandbox
repository="$(new_repository 2.17.0)"
sed -i '6s/.*/name = "another-package"/' "$repository/Cargo.lock"
git -C "$repository" commit --quiet -am "chore: a lock file of another package"
add_release_branch "$repository" 3.0.0
RUN_DIR="$repository" run_release_script check-release-pr-files.sh "$(git -C "$repository" rev-parse release)"
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "Cargo.lock on the base branch" "names the file of the base branch"
assert_contains "$SANDBOX/stderr.log" "does not have exactly one version line of the pg-migration-lint package" "says the package's version line is not found"

echo
echo "Scenario IC: check-release-pr-files.sh when the release branch still has the checksums of the release before, from main"
new_sandbox
repository="$(new_repository 2.17.0)"
commit_file "$repository" "release-checksums.txt" "$(cat "$(checksums_file_for 2.17.0 "$a_source_id")")" "chore(main): release 2.17.0"
add_release_branch "$repository" 3.0.0
RUN_DIR="$repository" run_release_script check-release-pr-files.sh "$(git -C "$repository" rev-parse release)"
assert_exit 0 "exits 0"

echo
echo "Scenario ID: check-release-pr-files.sh when the release branch changes only the changelog"
new_sandbox
repository="$(new_repository 2.17.0)"
git -C "$repository" checkout --quiet -b release main
commit_file "$repository" "CHANGELOG.md" "# Another changelog" "docs: rewrite the changelog"
git -C "$repository" checkout --quiet main
RUN_DIR="$repository" run_release_script check-release-pr-files.sh "$(git -C "$repository" rev-parse release)"
assert_exit 0 "exits 0"

echo
echo "Scenario IE: two commits that differ only in a file under a directory named like a file a release changes"
new_sandbox
repository="$(mktemp -d)"
git init --quiet --initial-branch=main "$repository"
commit_file "$repository" "Cargo.toml/build.rs" "fn main() {}" "feat: a directory named Cargo.toml"
commit_file "$repository" "Cargo.toml/build.rs" "fn main() { println!(\"changed\"); }" "fix: change the file in it"
same_tree() {
  bash -c 'source "$1/common.sh"; same_tree_outside_release_pr_files "$2" "$3" "$4"' _ "$release_scripts" "$repository" "$1" "$2"
}
if same_tree HEAD~1 HEAD; then
  fail "are not the same tree outside the files a release changes"
else
  pass "are not the same tree outside the files a release changes"
fi
if same_tree HEAD HEAD; then
  pass "a commit is the same tree as itself"
else
  fail "a commit is the same tree as itself"
fi
if same_tree no-such-commit no-such-commit; then
  fail "a commit that is not there is the same tree as nothing"
else
  pass "a commit that is not there is the same tree as nothing"
fi

commit_file "$repository" "src/lib.rs" "pub fn lint() {}" "feat: a file outside the directory"
if (cd "$repository/Cargo.toml" && bash -c 'source "$1/common.sh"; same_tree_outside_release_pr_files . HEAD~1 HEAD' _ "$release_scripts"); then
  fail "asked from a subdirectory, two commits that differ outside it are not the same tree"
else
  pass "asked from a subdirectory, two commits that differ outside it are not the same tree"
fi

# Makes `repository` whose release branch head is a merge commit of two
# commits that main merged too, so that the two branches start from no
# single commit. One of the two adds src/extra.rs, which main keeps and the
# release branch's merge commit drops; the other changes only the changelog.
# Compared with that other commit, the release branch changes only the files
# of a release.
new_criss_cross_release_branch() {
  local with_extra_file with_changelog_line
  repository="$(new_repository 2.17.0)"
  git -C "$repository" checkout --quiet -b with-extra-file main
  commit_file "$repository" "src/extra.rs" "pub fn extra() {}" "feat: a file main keeps"
  with_extra_file="$(git -C "$repository" rev-parse HEAD)"
  git -C "$repository" checkout --quiet -b with-changelog-line main
  echo "a line" >> "$repository/CHANGELOG.md"
  git -C "$repository" commit --quiet -am "docs: a changelog line"
  with_changelog_line="$(git -C "$repository" rev-parse HEAD)"
  git -C "$repository" checkout --quiet main
  git -C "$repository" merge --quiet --no-ff -m "merge both" "$with_extra_file" "$with_changelog_line" > /dev/null
  git -C "$repository" checkout --quiet -b release "$with_changelog_line"
  git -C "$repository" merge --quiet --no-ff --strategy=ours -m "chore(main): release 3.0.0" "$with_extra_file" > /dev/null
  sed -i '3s/.*/version = "3.0.0"/' "$repository/Cargo.toml"
  sed -i '7s/.*/version = "3.0.0"/' "$repository/Cargo.lock"
  echo "## 3.0.0" >> "$repository/CHANGELOG.md"
  git -C "$repository" commit --quiet --amend -am "chore(main): release 3.0.0"
  git -C "$repository" checkout --quiet main
}

echo
echo "Scenario IK: a release branch whose head is a merge commit that shares two commits with main and drops a file main has"
new_sandbox
new_criss_cross_release_branch
release_head="$(git -C "$repository" rev-parse release)"
assert_equal "$(git -C "$repository" merge-base --all main release | wc -l)" "2" "the two branches share two commits, neither holding the other"
assert_equal "$(git -C "$repository" diff --name-only with-changelog-line release | tr '\n' ' ')" "CHANGELOG.md Cargo.lock Cargo.toml " \
  "compared with one of the two, the release branch changes only the files of a release"
merged_tree="$(git -C "$repository" merge-tree --write-tree --no-messages main release)"
if git -C "$repository" cat-file -e "$merged_tree:src/extra.rs" 2>/dev/null; then
  fail "the tree a merge gives lacks the file main has"
else
  pass "the tree a merge gives lacks the file main has"
fi
RUN_DIR="$repository" run_release_script check-release-pr-files.sh "$release_head"
assert_exit nonzero "check-release-pr-files.sh fails"
assert_contains "$SANDBOX/stderr.log" "does not start from one commit of the base branch" "check-release-pr-files.sh says the branch starts from no single commit"
assert_contains "$SANDBOX/stderr.log" "do not merge the pull request" "check-release-pr-files.sh says not to merge"
RUN_DIR="$repository" run_release_script export-build-tree.sh "$release_head" "$SANDBOX/build"
assert_exit nonzero "export-build-tree.sh fails"
assert_contains "$SANDBOX/stderr.log" "gives a tree that differs from that commit's in more than CHANGELOG.md Cargo.lock Cargo.toml release-checksums.txt" \
  "export-build-tree.sh says the merge changes more than a release's files"
if [[ -e "$SANDBOX/build" ]]; then
  fail "export-build-tree.sh makes no build tree"
else
  pass "export-build-tree.sh makes no build tree"
fi
RUN_DIR="$repository" run_release_script merge-release-pr.sh "$release_head" "$SANDBOX/candidate"
assert_exit nonzero "merge-release-pr.sh fails"
assert_contains "$SANDBOX/stderr.log" "gives a tree that differs from that commit's in more than CHANGELOG.md Cargo.lock Cargo.toml release-checksums.txt" \
  "merge-release-pr.sh says the merge changes more than a release's files"
assert_equal "$(tail -n 1 "$SANDBOX/stdout.log")" "" "merge-release-pr.sh prints no source id"

echo
echo "Scenario IL: a release branch that lags main, where main has since changed Cargo.lock and a source file"
new_sandbox
repository="$(new_repository 2.17.0)"
add_release_branch "$repository" 3.0.0
sed -i '3s/.*/version = "1.0.1"/' "$repository/Cargo.lock"
git -C "$repository" commit --quiet -am "deps: bump a dependency"
commit_file "$repository" "src/later.rs" "pub fn later() {}" "feat: a commit on main after the release branch was made"
release_head="$(git -C "$repository" rev-parse release)"
RUN_DIR="$repository" run_release_script check-release-pr-files.sh "$release_head"
assert_exit 0 "check-release-pr-files.sh exits 0"
RUN_DIR="$repository" run_release_script export-build-tree.sh "$release_head" "$SANDBOX/build"
assert_exit 0 "export-build-tree.sh exits 0"
assert_contains "$SANDBOX/build/Cargo.lock" 'version = "1.0.1"' "the build tree has main's dependency version"
assert_contains "$SANDBOX/build/Cargo.lock" 'version = "3.0.0"' "the build tree has the release's version"
RUN_DIR="$repository" run_release_script merge-release-pr.sh "$release_head" "$SANDBOX/candidate"
assert_exit 0 "merge-release-pr.sh exits 0"

for merged_cargo_change in "Cargo.lock has another version of a dependency than main's" "Cargo.lock has another version of the package than Cargo.toml"; do
  echo
  echo "Scenario IM: export-build-tree.sh and merge-release-pr.sh when in the tree a merge gives $merged_cargo_change"
  new_sandbox
  case "$merged_cargo_change" in
    "Cargo.lock has another version of a dependency than main's")
      new_release_branch_with 'sed -i "3s/.*/version = \"0.9.0\"/" Cargo.lock'
      expected_refusal="Cargo.lock in the tree that merging the release pull request gives differs from the base branch's in line 3,"
      ;;
    "Cargo.lock has another version of the package than Cargo.toml")
      new_release_branch_with 'sed -i "7s/.*/version = \"3.0.1\"/" Cargo.lock'
      expected_refusal="In the tree that merging the release pull request gives, Cargo.toml has the version 3.0.0 and Cargo.lock 3.0.1"
      ;;
  esac
  release_head="$(git -C "$repository" rev-parse release)"
  RUN_DIR="$repository" run_release_script export-build-tree.sh "$release_head" "$SANDBOX/build"
  assert_exit nonzero "export-build-tree.sh fails"
  assert_contains "$SANDBOX/stderr.log" "$expected_refusal" "export-build-tree.sh says what a release does not change"
  RUN_DIR="$repository" run_release_script merge-release-pr.sh "$release_head" "$SANDBOX/candidate"
  assert_exit nonzero "merge-release-pr.sh fails"
  assert_contains "$SANDBOX/stderr.log" "$expected_refusal" "merge-release-pr.sh says what a release does not change"
done

echo
echo "Scenario IN: check-release-pr-files.sh when main's Cargo.toml has two version lines in [package]"
new_sandbox
repository="$(new_repository 2.17.0)"
sed -i '3a version = "2.17.0"' "$repository/Cargo.toml"
git -C "$repository" commit --quiet -am "chore: a second version line"
add_release_branch "$repository" 3.0.0
RUN_DIR="$repository" run_release_script check-release-pr-files.sh "$(git -C "$repository" rev-parse release)"
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "Cargo.toml on the base branch" "names the file of the base branch"
assert_contains "$SANDBOX/stderr.log" "does not have exactly one version line of the pg-migration-lint package" "says the package's version line is not the only one"

echo
echo "Scenario IF: export-build-tree.sh for a tree with symlinks and an executable file"
new_sandbox
repository="$(new_repository 2.17.0)"
(cd "$repository" && ln -s lib.rs src/link-to-lib.rs && ln -s no-such-file src/dangling-link && mkdir scripts && echo "echo tool" > scripts/tool.sh && chmod +x scripts/tool.sh)
git -C "$repository" add --all
git -C "$repository" commit --quiet -m "chore: symlinks and an executable script"
add_release_branch "$repository" 3.0.0
RUN_DIR="$repository" run_release_script export-build-tree.sh "$(git -C "$repository" rev-parse release)" "$SANDBOX/build"
assert_exit 0 "exits 0"
assert_equal "$(readlink "$SANDBOX/build/src/link-to-lib.rs")" "lib.rs" "writes the symlink to a file of the tree"
assert_equal "$(readlink "$SANDBOX/build/src/dangling-link")" "no-such-file" "writes the symlink that points nowhere"
if [[ -x "$SANDBOX/build/scripts/tool.sh" ]]; then
  pass "writes the executable file as executable"
else
  fail "writes the executable file as executable"
fi

echo
echo "Scenario IG: export-build-tree.sh when the tree holds a submodule"
new_sandbox
repository="$(new_repository 2.17.0)"
git -C "$repository" update-index --add --cacheinfo "160000,$(git -C "$repository" rev-parse HEAD),vendored"
git -C "$repository" commit --quiet -m "chore: add a submodule"
mkdir "$repository/vendored"
add_release_branch "$repository" 3.0.0
RUN_DIR="$repository" run_release_script export-build-tree.sh "$(git -C "$repository" rev-parse release)" "$SANDBOX/build"
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "vendored is tracked with the mode 160000, which a build tree cannot hold" "names the submodule"

echo
echo "Scenario IH: export-build-tree.sh when a .gitattributes of the tree makes git write other bytes of an executable file"
new_sandbox
repository="$(new_repository 2.17.0)"
commit_file "$repository" ".gitattributes" "*.sh ident" "chore: expand ident in scripts"
commit_file "$repository" "scripts/id.sh" "# ${ident_keyword}" "feat: a script with an ident keyword"
chmod +x "$repository/scripts/id.sh"
git -C "$repository" commit --quiet -am "chore: make the script executable"
add_release_branch "$repository" 3.0.0
RUN_DIR="$repository" run_release_script export-build-tree.sh "$(git -C "$repository" rev-parse release)" "$SANDBOX/build"
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "scripts/id.sh in the build tree does not have the bytes of the tracked file" "names the file whose bytes differ"

echo
echo "Scenario HX: check-no-checksums-file.sh for a directory that does not exist"
new_sandbox
run_release_script check-no-checksums-file.sh "$SANDBOX/no-such-directory"
assert_exit nonzero "fails"

for extra_file in "src/lib.rs" ".github/workflows/release-please.yml" "scripts/release/common.sh" "docs/CHANGELOG.md"; do
  echo
  echo "Scenario GD: check-release-pr-files.sh when the release branch also changes $extra_file"
  new_sandbox
  repository="$(new_repository 2.17.0)"
  add_release_branch "$repository" 3.0.0
  git -C "$repository" checkout --quiet release
  commit_file "$repository" "$extra_file" "something else" "chore: not a commit of release-please"
  git -C "$repository" checkout --quiet main
  RUN_DIR="$repository" run_release_script check-release-pr-files.sh "$(git -C "$repository" rev-parse release)"
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "changes files a release does not change: $extra_file." "names the file"
  assert_contains "$SANDBOX/stderr.log" "do not merge the pull request" "says not to merge"
done

echo
echo "Scenario GE: check-release-pr-files.sh when the release branch changes nothing"
new_sandbox
repository="$(new_repository 2.17.0)"
RUN_DIR="$repository" run_release_script check-release-pr-files.sh "$(git -C "$repository" rev-parse main)"
assert_exit nonzero "fails"

# Makes PR_REPOSITORY with a main that holds a release-checksums.txt and a
# branch `change` on top of it, on which the given shell command has been
# run and committed. PR_BASE and PR_HEAD are the two commits.
new_pull_request() {
  PR_REPOSITORY="$(new_repository 3.0.0)"
  commit_file "$PR_REPOSITORY" "release-checksums.txt" "the checksums of 3.0.0" "chore(main): release 3.0.0"
  PR_BASE="$(git -C "$PR_REPOSITORY" rev-parse main)"
  git -C "$PR_REPOSITORY" checkout --quiet -b change
  (cd "$PR_REPOSITORY" && eval "$1")
  git -C "$PR_REPOSITORY" add --all
  git -C "$PR_REPOSITORY" commit --quiet -m "feat: a change"
  PR_HEAD="$(git -C "$PR_REPOSITORY" rev-parse change)"
}

run_checksums_guard() {
  RUN_DIR="$PR_REPOSITORY" SCENARIO_BASE_SHA="$PR_BASE" SCENARIO_HEAD_SHA="$PR_HEAD" \
    run_release_script check-checksums-untouched.sh
}

echo
echo "Scenario GF: check-checksums-untouched.sh on an ordinary pull request that leaves release-checksums.txt alone"
new_sandbox
new_pull_request 'echo "pub fn more() {}" >> src/lib.rs; mkdir docs; echo "notes" > docs/release-checksums.txt'
SCENARIO_HEAD_REF="some-feature" run_checksums_guard
assert_exit 0 "exits 0"

for touch_command in 'echo "edited" > release-checksums.txt' 'git rm --quiet release-checksums.txt' \
  'git mv release-checksums.txt checksums.txt' 'chmod +x release-checksums.txt'; do
  echo
  echo "Scenario GG: check-checksums-untouched.sh on an ordinary pull request that runs: $touch_command"
  new_sandbox
  new_pull_request "$touch_command"
  SCENARIO_HEAD_REF="some-feature" run_checksums_guard
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "This pull request adds, changes or deletes release-checksums.txt. Only the 'Prepare release' workflow writes that file" \
    "says only the workflow that prepares a release writes the file"
done

echo
echo "Scenario GH: check-checksums-untouched.sh on a pull request that adds release-checksums.txt where main has none"
new_sandbox
PR_REPOSITORY="$(new_repository 3.0.0)"
PR_BASE="$(git -C "$PR_REPOSITORY" rev-parse main)"
git -C "$PR_REPOSITORY" checkout --quiet -b change
commit_file "$PR_REPOSITORY" "release-checksums.txt" "hand-written checksums" "feat: add checksums by hand"
PR_HEAD="$(git -C "$PR_REPOSITORY" rev-parse change)"
SCENARIO_HEAD_REF="some-feature" run_checksums_guard
assert_exit nonzero "fails"

echo
echo "Scenario GI: check-checksums-untouched.sh on the release pull request, which changes release-checksums.txt"
new_sandbox
new_pull_request 'echo "the checksums of 3.0.2" > release-checksums.txt'
run_checksums_guard
assert_exit 0 "exits 0"

echo
echo "Scenario GJ: check-checksums-untouched.sh on a fork's pull request from a branch named like release-please's"
new_sandbox
new_pull_request 'echo "the checksums of 3.0.2" > release-checksums.txt'
SCENARIO_HEAD_REPO="someone/test-repo" run_checksums_guard
assert_exit nonzero "fails"

echo
echo "Scenario HG: check-checksums-untouched.sh on a pull request from a release-please branch of this repository that the release bot did not open"
new_sandbox
new_pull_request 'echo "the checksums of 3.0.2" > release-checksums.txt'
SCENARIO_PR_AUTHOR="someone" run_checksums_guard
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "This pull request adds, changes or deletes release-checksums.txt." "says the pull request touches the file"

echo
echo "Scenario GK: choose-release-tag.sh after a push, with the tag release-please reported"
new_sandbox
SCENARIO_RELEASED_TAG="v3.0.0" SCENARIO_DISPATCHED_TAG="v9.9.9" run_release_script choose-release-tag.sh
assert_exit 0 "exits 0"
assert_equal "$(cat "$OUTPUT_FILE")" "tag_name=v3.0.0" "gives release-please's tag, not the input"

echo
echo "Scenario GL: choose-release-tag.sh when the workflow is started by hand on main with a tag"
new_sandbox
SCENARIO_EVENT_NAME="workflow_dispatch" SCENARIO_DISPATCHED_TAG="v3.0.2" SCENARIO_RELEASED_TAG="v9.9.9" \
  run_release_script choose-release-tag.sh
assert_exit 0 "exits 0"
assert_equal "$(cat "$OUTPUT_FILE")" "tag_name=v3.0.2" "gives the typed tag"

for bad_tag in "" "3.0.2" "v3" "v3.0" "v3.0.2-rc.1" "v03.0.2" "main" "v3.0.2 --repo other/repo" $'v3.0.2\n::error::x' "v٣.0.2"; do
  echo
  printf 'Scenario GM: choose-release-tag.sh when the typed tag is %q\n' "$bad_tag"
  new_sandbox
  SCENARIO_EVENT_NAME="workflow_dispatch" SCENARIO_DISPATCHED_TAG="$bad_tag" run_release_script choose-release-tag.sh
  assert_exit nonzero "fails"
  assert_equal "$(cat "$OUTPUT_FILE")" "" "gives no tag"
  assert_equal "$(grep -c '^::' "$SANDBOX/stderr.log")" "1" "prints one annotation, on one line"
done

for other_ref in "refs/heads/some-feature" "refs/tags/main" "refs/tags/v3.0.2"; do
  echo
  echo "Scenario GN: choose-release-tag.sh when the workflow is started by hand on $other_ref"
  new_sandbox
  SCENARIO_EVENT_NAME="workflow_dispatch" SCENARIO_REF="$other_ref" SCENARIO_DISPATCHED_TAG="v3.0.2" \
    run_release_script choose-release-tag.sh
  assert_exit nonzero "fails"
  assert_equal "$(cat "$OUTPUT_FILE")" "" "gives no tag"
done

echo
echo "Scenario GO: choose-release-tag.sh after a push when release-please reported a tag that is not vX.Y.Z"
new_sandbox
SCENARIO_RELEASED_TAG="pg-migration-lint-v3.0.0" run_release_script choose-release-tag.sh
assert_exit nonzero "fails"
assert_equal "$(cat "$OUTPUT_FILE")" "" "gives no tag"

echo
echo "Scenario GP: check-default-branch.sh on the default branch"
new_sandbox
run_release_script check-default-branch.sh
assert_exit 0 "exits 0"

for other_ref in "refs/heads/some-feature" "refs/tags/main" "refs/heads/main/x" "refs/pull/7/merge" "main"; do
  echo
  echo "Scenario GQ: check-default-branch.sh when the workflow is started on $other_ref"
  new_sandbox
  SCENARIO_REF="$other_ref" run_release_script check-default-branch.sh
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "Nothing was built or committed." "says nothing was built or committed"
  assert_equal "$(cat "$GH_LOG")" "" "makes no gh call"
done

status_description() {
  jq -r .description "$GH_DIR/sent-status.json"
}

# Makes the advisory record of the given commit say the given state in the
# stub, as record-advisory-checks.sh leaves it.
advisory_record_says() {
  local commit="$1" state="$2"
  jq -n --arg state "$state" '{statuses: [{state: $state, context: "release-advisories"}]}' > "$GH_DIR/statuses-$commit.json"
}

release_status() {
  jq -r .state "$GH_DIR/sent-status-release-checksums.json"
}

echo
echo "Scenario GR: report-candidate-status.sh for a pull request whose checksums are current and whose advisory checks passed"
new_sandbox
advisory_record_says "$HEAD_COMMIT" success
SCENARIO_STATE="current" SCENARIO_VERSION="3.0.0" run_release_script report-candidate-status.sh
assert_exit 0 "exits 0"
assert_contains "$GH_LOG" "repos/test-owner/test-repo/statuses/$HEAD_COMMIT" "sets the status of the pull request's head"
assert_equal "$(jq -r .state "$GH_DIR/sent-status.json")" "success" "the status is success"
assert_equal "$(jq -r .context "$GH_DIR/sent-status.json")" "release-checksums" "of the context release-checksums"
assert_equal "$(status_description)" "The committed checksums of the v3.0.0 release files match main at ${MAIN_COMMIT:0:12}. Ready to merge." \
  "the description names the commit of main the checksums were compared with"

echo
echo "Scenario GW: report-candidate-status.sh for a current pull request in the run whose advisory checks are still to run"
new_sandbox
SCENARIO_STATE="current" SCENARIO_VERSION="3.0.0" SCENARIO_BUILDING="true" SCENARIO_CHECKING="true" run_release_script report-candidate-status.sh
assert_exit 0 "exits 0"
assert_equal "$(jq -r .state "$GH_DIR/sent-status.json")" "pending" "the status is pending, not success"
assert_equal "$(status_description)" "Checking v3.0.0 for advisories before its checksums are confirmed for main at ${MAIN_COMMIT:0:12}. Do not merge yet." \
  "the description says the advisory checks are running, and for which commit of main"

echo
echo "Scenario GX: report-candidate-status.sh for a stale pull request in the run that builds the files and checks for advisories"
new_sandbox
SCENARIO_STATE="stale" SCENARIO_REASON="no-checksums" SCENARIO_VERSION="3.0.0" SCENARIO_BUILDING="true" SCENARIO_CHECKING="true" \
  run_release_script report-candidate-status.sh
assert_exit 0 "exits 0"
assert_equal "$(jq -r .state "$GH_DIR/sent-status.json")" "pending" "the status is pending"
assert_equal "$(status_description)" "Building the v3.0.0 release files for main at ${MAIN_COMMIT:0:12}. Do not merge yet." \
  "the description says the files are being built"

echo
echo "Scenario GS: report-candidate-status.sh for a current pull request in the run that would have built"
new_sandbox
advisory_record_says "$HEAD_COMMIT" success
SCENARIO_STATE="current" SCENARIO_VERSION="3.0.0" SCENARIO_BUILDING="true" run_release_script report-candidate-status.sh
assert_exit 0 "exits 0"
assert_equal "$(jq -r .state "$GH_DIR/sent-status.json")" "success" "the status is success: nothing is built"

for stale_reason in "other-sources" "no-checksums" "files-gone"; do
  echo
  echo "Scenario GT: report-candidate-status.sh for a stale pull request, reason $stale_reason"
  new_sandbox
  SCENARIO_STATE="stale" SCENARIO_REASON="$stale_reason" SCENARIO_VERSION="3.0.0" run_release_script report-candidate-status.sh
  assert_exit 0 "exits 0"
  assert_equal "$(jq -r .state "$GH_DIR/sent-status.json")" "pending" "the status is pending, not success"
  case "$stale_reason" in
    "other-sources") expected_description="main moved since the release files were built; run 'Prepare release' again. Do not merge." ;;
    "no-checksums") expected_description="The v3.0.0 release files are not built; run 'Prepare release'. Do not merge." ;;
    "files-gone") expected_description="The built v3.0.0 release files can no longer be used; run 'Prepare release' again. Do not merge." ;;
  esac
  assert_equal "$(status_description)" "$expected_description" "the description says what happened and what to do"
done

echo
echo "Scenario GU: report-candidate-status.sh for a stale pull request in the run that builds the files"
new_sandbox
SCENARIO_STATE="stale" SCENARIO_REASON="other-sources" SCENARIO_VERSION="3.0.0" SCENARIO_BUILDING="true" \
  run_release_script report-candidate-status.sh
assert_exit 0 "exits 0"
assert_equal "$(jq -r .state "$GH_DIR/sent-status.json")" "pending" "the status is pending"
assert_equal "$(status_description)" "Building the v3.0.0 release files for main at ${MAIN_COMMIT:0:12}. Do not merge yet." \
  "the description says the files are being built, and for which commit of main"

for unknown in "state" "reason"; do
  echo
  echo "Scenario GV: report-candidate-status.sh with a $unknown that candidate-state.sh does not give"
  new_sandbox
  if [[ "$unknown" == state ]]; then
    SCENARIO_STATE="found" SCENARIO_VERSION="3.0.0" run_release_script report-candidate-status.sh
  else
    SCENARIO_STATE="stale" SCENARIO_REASON="" SCENARIO_VERSION="3.0.0" run_release_script report-candidate-status.sh
  fi
  assert_exit nonzero "fails"
  assert_equal "$(cat "$GH_LOG")" "" "sets no status"
done


readonly not_passed_description="The advisory checks have not passed for this commit; run 'Prepare release'. Do not merge."
readonly failed_description="The advisory checks failed for this commit. Do not merge. Fix what they found, then run 'Prepare release' again."

while IFS='|' read -r record expected_state expected_description; do
  echo
  echo "Scenario KA: set-commit-status.sh asked for success on a commit whose advisory record is $record"
  new_sandbox
  [[ "$record" == missing ]] || advisory_record_says "$HEAD_COMMIT" "$record"
  run_release_script set-commit-status.sh "$HEAD_COMMIT" success "Ready to merge."
  assert_exit 0 "exits 0"
  assert_contains "$GH_LOG" "gh api --paginate repos/test-owner/test-repo/commits/$HEAD_COMMIT/status?per_page=100" "reads the statuses of that commit"
  assert_equal "$(grep -c '/commits/' "$GH_LOG")" "1" "reads the statuses of no other commit"
  assert_equal "$(jq -r .context "$GH_DIR/sent-status.json")" "release-checksums" "sets the status release-checksums"
  assert_equal "$(release_status)" "$expected_state" "the status is $expected_state"
  assert_equal "$(status_description)" "$expected_description" "the description says why"
done <<CASES
success|success|Ready to merge.
missing|pending|$not_passed_description
pending|pending|$not_passed_description
failure|failure|$failed_description
error|failure|$failed_description
CASES

echo
echo "Scenario KB: set-commit-status.sh asked for success on a commit without a record when another commit has a success record"
new_sandbox
advisory_record_says "$OTHER_SHA" success
advisory_record_says "$MAIN_COMMIT" success
run_release_script set-commit-status.sh "$HEAD_COMMIT" success "Ready to merge."
assert_exit 0 "exits 0"
assert_equal "$(release_status)" "pending" "the status is pending, not success"
assert_equal "$(status_description)" "$not_passed_description" "the description says the checks have not passed for this commit"

echo
echo "Scenario KC: set-commit-status.sh asked for success on a commit whose only status is a green release-checksums"
new_sandbox
jq -n '{statuses: [{state: "success", context: "release-checksums"}, {state: "success", context: "release-advisories-of-another-kind"}]}' > "$GH_DIR/statuses-$HEAD_COMMIT.json"
run_release_script set-commit-status.sh "$HEAD_COMMIT" success "Ready to merge."
assert_exit 0 "exits 0"
assert_equal "$(release_status)" "pending" "the status is pending: a status of another context is no record"

for unreadable_record in "the statuses cannot be read" "the record has a state that is none" "the record is there twice"; do
  echo
  echo "Scenario KD: set-commit-status.sh asked for success when $unreadable_record"
  new_sandbox
  case "$unreadable_record" in
    "the statuses cannot be read") echo "commits/$HEAD_COMMIT/status" > "$GH_DIR/fail" ;;
    "the record has a state that is none") advisory_record_says "$HEAD_COMMIT" "green" ;;
    "the record is there twice")
      jq -n '{statuses: [{state: "success", context: "release-advisories"}, {state: "success", context: "release-advisories"}]}' > "$GH_DIR/statuses-$HEAD_COMMIT.json"
      ;;
  esac
  run_release_script set-commit-status.sh "$HEAD_COMMIT" success "Ready to merge."
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "Could not read the release-advisories status of $HEAD_COMMIT, so its release-checksums status was not set to success." "says the status was not set to success"
  if [[ -e "$GH_DIR/sent-status.json" ]]; then
    fail "sets no status"
  else
    pass "sets no status"
  fi
done

for other_state in "pending" "failure" "error"; do
  echo
  echo "Scenario KE: set-commit-status.sh asked for $other_state on a commit whose advisory record is success"
  new_sandbox
  advisory_record_says "$HEAD_COMMIT" success
  run_release_script set-commit-status.sh "$HEAD_COMMIT" "$other_state" "A description."
  assert_exit 0 "exits 0"
  assert_equal "$(release_status)" "$other_state" "the status is $other_state"
  assert_equal "$(grep -c '/commits/' "$GH_LOG")" "0" "does not read the record"
done

while IFS='|' read -r outcome expected_state expected_description; do
  echo
  echo "Scenario KF: record-advisory-checks.sh $outcome"
  new_sandbox
  run_release_script record-advisory-checks.sh "$HEAD_COMMIT" "$outcome"
  assert_exit 0 "exits 0"
  assert_contains "$GH_LOG" "gh api --method POST repos/test-owner/test-repo/statuses/$HEAD_COMMIT" "posts a status for the commit"
  assert_equal "$(grep -c '^gh ' "$GH_LOG")" "1" "makes no other gh call"
  assert_equal "$(jq -c . "$GH_DIR/sent-status.json")" \
    "{\"state\":\"$expected_state\",\"context\":\"release-advisories\",\"description\":\"$expected_description\",\"target_url\":\"https://example.invalid/run/1\"}" \
    "with the state $expected_state, the context release-advisories, the commit of main the checks read and the run"
done <<CASES
started|pending|The advisory checks for main at ${MAIN_COMMIT:0:12} have not passed yet.
passed|success|The advisory checks passed for main at ${MAIN_COMMIT:0:12}.
CASES

for failed_results in "failure success success" "success failure success" "success success failure" "failure cancelled skipped" "failure"; do
  echo
  echo "Scenario KG: record-advisory-checks.sh finished when the advisory jobs ended $failed_results"
  new_sandbox
  advisory_record_says "$HEAD_COMMIT" pending
  # shellcheck disable=SC2086
  run_release_script record-advisory-checks.sh "$HEAD_COMMIT" finished $failed_results
  assert_exit 0 "exits 0"
  assert_equal "$(jq -c . "$GH_DIR/sent-status.json")" \
    "{\"state\":\"failure\",\"context\":\"release-advisories\",\"description\":\"An advisory check failed for main at ${MAIN_COMMIT:0:12}. Do not merge. See the workflow run.\",\"target_url\":\"https://example.invalid/run/1\"}" \
    "sets the record to failure"
done

for unfailed_results in "success success success" "cancelled cancelled cancelled" "success skipped cancelled" "skipped skipped skipped"; do
  echo
  echo "Scenario KH: record-advisory-checks.sh finished when the advisory jobs ended $unfailed_results"
  new_sandbox
  # shellcheck disable=SC2086
  run_release_script record-advisory-checks.sh "$HEAD_COMMIT" finished $unfailed_results
  assert_exit 0 "exits 0"
  assert_equal "$(cat "$GH_LOG")" "" "makes no gh call: the record stays as it is"
done

echo
echo "Scenario KI: record-advisory-checks.sh finished in the second attempt of a run, where the advisory jobs fail because they refuse a re-run"
new_sandbox
SCENARIO_RUN_ATTEMPT=2 run_release_script record-advisory-checks.sh "$HEAD_COMMIT" finished failure failure failure
assert_exit 0 "exits 0"
assert_equal "$(cat "$GH_LOG")" "" "makes no gh call: the record stays as it is"

while IFS='|' read -r misuse arguments; do
  echo
  echo "Scenario KJ: record-advisory-checks.sh with $misuse"
  new_sandbox
  # shellcheck disable=SC2086
  run_release_script record-advisory-checks.sh $arguments
  assert_exit nonzero "fails"
  assert_equal "$(cat "$GH_LOG")" "" "makes no gh call"
done <<CASES
an outcome that is none|$HEAD_COMMIT success
no outcome|$HEAD_COMMIT
a job result after passed|$HEAD_COMMIT passed success
a job result after started|$HEAD_COMMIT started failure
no job result after finished|$HEAD_COMMIT finished
a job result that is none|$HEAD_COMMIT finished success green success
a commit that is no full SHA|abc123 passed
CASES

echo
echo "Scenario KT: record-advisory-checks.sh finished with a job result that is empty"
new_sandbox
run_release_script record-advisory-checks.sh "$HEAD_COMMIT" finished failure "" success
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "'' is not the result of a job." "says the empty result is none"
assert_equal "$(cat "$GH_LOG")" "" "makes no gh call"

echo
echo "Scenario KK: record-advisory-checks.sh finished with an attempt number that is none"
new_sandbox
SCENARIO_RUN_ATTEMPT="two" run_release_script record-advisory-checks.sh "$HEAD_COMMIT" finished failure success success
assert_exit nonzero "fails"
assert_equal "$(cat "$GH_LOG")" "" "makes no gh call"

echo
echo "Scenario KL: record-advisory-checks.sh when the status cannot be posted"
new_sandbox
echo "statuses/$HEAD_COMMIT" > "$GH_DIR/fail"
run_release_script record-advisory-checks.sh "$HEAD_COMMIT" passed
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "Could not set the release-advisories status of $HEAD_COMMIT to success." "says the record was not written"

prepare_release_starts_with_current_checksums() {
  run_release_script record-advisory-checks.sh "$HEAD_COMMIT" started
  SCENARIO_STATE="current" SCENARIO_VERSION="3.0.0" SCENARIO_BUILDING="true" SCENARIO_CHECKING="true" run_release_script report-candidate-status.sh
}

prepare_release_confirms_the_checksums() {
  run_release_script record-advisory-checks.sh "$HEAD_COMMIT" passed
  SCENARIO_STATE="current" SCENARIO_VERSION="3.0.0" run_release_script report-candidate-status.sh
}

prepare_release_reports_that_it_did_not_finish() {
  run_release_script set-commit-status.sh "$HEAD_COMMIT" failure "Prepare release did not finish. Do not merge. See the workflow run."
  run_release_script record-advisory-checks.sh "$HEAD_COMMIT" finished "$@"
}

release_please_finds_the_checksums_current() {
  SCENARIO_STATE="current" SCENARIO_VERSION="3.0.0" run_release_script report-candidate-status.sh
}

release_please_finds_that_main_moved() {
  SCENARIO_STATE="stale" SCENARIO_REASON="other-sources" SCENARIO_VERSION="3.0.0" run_release_script report-candidate-status.sh
}

echo
echo "Scenario KM: a Prepare release run with current checksums whose advisory checks pass"
new_sandbox
prepare_release_starts_with_current_checksums
assert_equal "$(release_status)" "pending" "the status is pending while the checks run"
prepare_release_confirms_the_checksums
assert_exit 0 "exits 0"
assert_equal "$(release_status)" "success" "the status is success after them"
release_please_finds_the_checksums_current
assert_equal "$(release_status)" "success" "a Release Please run that finds the checksums current leaves it success"

echo
echo "Scenario KN: a re-run of the Release Please status job after an advisory check failed on a pull request that was green"
new_sandbox
prepare_release_starts_with_current_checksums
prepare_release_confirms_the_checksums
assert_equal "$(release_status)" "success" "the status is success after the first Prepare release run"
prepare_release_starts_with_current_checksums
prepare_release_reports_that_it_did_not_finish success success failure
assert_equal "$(release_status)" "failure" "the status is failure after the run whose check failed"
release_please_finds_the_checksums_current
assert_exit 0 "the status job exits 0"
assert_equal "$(release_status)" "failure" "the re-run of the status job sets failure, not success"
assert_equal "$(status_description)" "$failed_description" "and says the advisory checks failed for this commit"
release_please_finds_the_checksums_current
assert_equal "$(release_status)" "failure" "a second re-run sets failure too"

echo
echo "Scenario KO: two pushes that leave the tree as it was after an advisory check failed"
new_sandbox
prepare_release_starts_with_current_checksums
prepare_release_reports_that_it_did_not_finish failure success success
release_please_finds_that_main_moved
assert_equal "$(release_status)" "pending" "the status is pending after the first push"
release_please_finds_the_checksums_current
assert_equal "$(release_status)" "failure" "the status is failure, not success, after the push that takes the first one back"
prepare_release_starts_with_current_checksums
prepare_release_confirms_the_checksums
assert_equal "$(release_status)" "success" "a new Prepare release run whose checks pass sets success"

for unfinished_run in "is still checking" "was cancelled while the advisory jobs ran" "failed in a build job"; do
  echo
  echo "Scenario KP: the Release Please status job on a pull request that was green when a later Prepare release run $unfinished_run"
  new_sandbox
  prepare_release_starts_with_current_checksums
  prepare_release_confirms_the_checksums
  prepare_release_starts_with_current_checksums
  case "$unfinished_run" in
    "is still checking") ;;
    "was cancelled while the advisory jobs ran") prepare_release_reports_that_it_did_not_finish cancelled cancelled cancelled ;;
    "failed in a build job") prepare_release_reports_that_it_did_not_finish success success success ;;
  esac
  release_please_finds_the_checksums_current
  assert_equal "$(release_status)" "pending" "the status is pending, not success: the earlier run's record does not stand"
  assert_equal "$(status_description)" "$not_passed_description" "and says to run Prepare release"
done

echo
echo "Scenario KQ: the Release Please status job on a head that Prepare release never checked, on top of one whose checks passed"
new_sandbox
prepare_release_starts_with_current_checksums
prepare_release_confirms_the_checksums
SCENARIO_HEAD_SHA="$NEW_COMMIT_SHA" release_please_finds_the_checksums_current
assert_contains "$GH_LOG" "repos/test-owner/test-repo/statuses/$NEW_COMMIT_SHA" "sets the status of the new head"
assert_equal "$(release_status)" "pending" "the status is pending: the record of the earlier head is not this head's"

echo
echo "Scenario KR: a Prepare release run that builds, on the checksum commit and on the head it built for"
new_sandbox
run_release_script record-advisory-checks.sh "$HEAD_COMMIT" started
run_release_script record-advisory-checks.sh "$NEW_COMMIT_SHA" passed
run_release_script set-commit-status.sh "$NEW_COMMIT_SHA" success "Checksums of the v3.0.0 release files are committed. Ready to merge."
assert_equal "$(release_status)" "success" "the checksum commit gets success"
release_please_finds_the_checksums_current
assert_equal "$(release_status)" "pending" "the head the files were built for gets no success"

echo
echo "Scenario HH: check-run-is-at-base-head.sh when main is at the commit the run was started for"
new_sandbox
run_release_script check-run-is-at-base-head.sh
assert_exit 0 "exits 0"
assert_contains "$GH_LOG" "gh api repos/test-owner/test-repo/git/ref/heads/main" "reads the head of main"

echo
echo "Scenario HI: check-run-is-at-base-head.sh in a re-run, or a run that waited, after main moved"
new_sandbox
printf '%s\n' "$OTHER_SHA" > "$GH_DIR/ref-main"
run_release_script check-run-is-at-base-head.sh
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "This run is for main at $MAIN_COMMIT, and main is now at $OTHER_SHA." "names both commits"
assert_contains "$SANDBOX/stderr.log" "Start the 'Prepare release' workflow anew" "says to start the workflow anew, not to re-run"
assert_contains "$SANDBOX/stderr.log" "it commits nothing and does not set the status to success" "says what the run does not do, at either place the workflow calls it"
assert_not_contains "$SANDBOX/stderr.log" "no status was set" "does not say that no status is set: after the advisory checks a failure status follows"

echo
echo "Scenario HJ: check-run-is-at-base-head.sh when the head of main cannot be read"
new_sandbox
echo "git/ref/heads/main" > "$GH_DIR/fail"
run_release_script check-run-is-at-base-head.sh
assert_exit nonzero "fails"

echo
echo "Scenario IS: find-release-pr.sh when the pull requests cannot be listed"
new_sandbox
echo "pr list" > "$GH_DIR/fail"
run_release_script find-release-pr.sh
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "start a new 'Prepare release' run, never a re-run of one" "says to start a new run of the workflow that builds, not to re-run one"
assert_not_contains "$SANDBOX/stderr.log" "Re-run this workflow run" "does not say to re-run the run"

echo
echo "Scenario IO: refuse-rerun.sh in the first attempt of a run"
new_sandbox
run_release_script refuse-rerun.sh
assert_exit 0 "exits 0"
assert_equal "$(cat "$GH_LOG")" "" "makes no gh call"

for rerun_case in "the release pull request's checksums name the run" "the release pull request's checksums name another run" \
  "the release pull request has no checksums" "the release pull request's checksums cannot be read" \
  "there is no release pull request" "the pull requests cannot be listed"; do
  echo
  echo "Scenario IP: refuse-rerun.sh in the second attempt of a run when $rerun_case"
  new_sandbox
  printf '[%s]\n' "$(release_pr_entry 528 "$RELEASE_BRANCH")" > "$GH_DIR/pr-list.json"
  expected_status="none"
  expected_note="No status was changed: no open release pull request holds checksums that name this run."
  case "$rerun_case" in
    "the release pull request's checksums name the run")
      cp "$(checksums_file_for 3.0.0 "$a_source_id")" "$GH_DIR/contents-$HEAD_COMMIT"
      expected_status="failure"
      expected_note="The release-checksums status of the release pull request's head $HEAD_COMMIT, whose checksums name this run, was set to failure"
      ;;
    "the release pull request's checksums name another run")
      print_release_checksums 3.0.0 "$a_source_id" 9999 "$a_source_id" "$a_source_id" > "$GH_DIR/contents-$HEAD_COMMIT"
      ;;
    "the release pull request has no checksums") ;;
    "the release pull request's checksums cannot be read") echo "run $BUILD_RUN_ID" > "$GH_DIR/contents-$HEAD_COMMIT" ;;
    "there is no release pull request") echo '[]' > "$GH_DIR/pr-list.json" ;;
    "the pull requests cannot be listed")
      echo "pr list" > "$GH_DIR/fail"
      expected_note="The open release pull request could not be looked up, so no status was changed"
      ;;
  esac
  SCENARIO_RUN_ATTEMPT=2 run_release_script refuse-rerun.sh
  assert_exit nonzero "fails"
  assert_contains "$SANDBOX/stderr.log" "This is attempt 2 of workflow run $BUILD_RUN_ID," "says which attempt of which run it is"
  assert_contains "$SANDBOX/stderr.log" "every attempt after the first is refused: it builds nothing" "says every later attempt is refused"
  assert_contains "$SANDBOX/stderr.log" "the release files this run built may be gone" "says the files may be gone"
  assert_contains "$SANDBOX/stderr.log" "It builds again only if the files are gone" "says a new run builds only if the files are gone"
  assert_contains "$SANDBOX/stderr.log" "Never re-run a 'Prepare release' run: start a new one" "says to start a new run"
  assert_contains "$SANDBOX/stderr.log" "$expected_note" "says what happened to the status"
  if [[ "$expected_status" == failure ]]; then
    assert_equal "$(jq -c . "$GH_DIR/sent-status.json")" \
      "{\"state\":\"failure\",\"context\":\"release-checksums\",\"description\":\"Run $BUILD_RUN_ID was re-run: its v3.0.0 release files may be gone. Do not merge. Start 'Prepare release' anew.\",\"target_url\":\"https://example.invalid/run/1\"}" \
      "sets the status of the pull request's head to failure, saying the files may be gone"
    assert_contains "$GH_LOG" "repos/test-owner/test-repo/statuses/$HEAD_COMMIT" "sets it on the pull request's head"
  elif [[ -e "$GH_DIR/sent-status.json" ]]; then
    fail "sets no status"
  else
    pass "sets no status"
  fi
done

for no_attempt in "0" "two" ""; do
  echo
  echo "Scenario IQ: refuse-rerun.sh when the attempt number is '$no_attempt'"
  new_sandbox
  SCENARIO_RUN_ATTEMPT="$no_attempt" run_release_script refuse-rerun.sh
  assert_exit nonzero "fails"
  assert_equal "$(cat "$GH_LOG")" "" "makes no gh call"
done

echo
echo "Scenario IR: refuse-rerun.sh in the third attempt of a run"
new_sandbox
SCENARIO_RUN_ATTEMPT=3 run_release_script refuse-rerun.sh
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "This is attempt 3 of workflow run $BUILD_RUN_ID," "says which attempt of which run it is"

PINNED_MAVEN_IMAGE="maven:3.9.16-eclipse-temurin-21@sha256:$(printf 'a%.0s' {1..64})"
readonly PINNED_MAVEN_IMAGE
OTHER_PINNED_IMAGE="gradle:9.1.0-jdk21@sha256:$(printf 'b%.0s' {1..64})"
readonly OTHER_PINNED_IMAGE

# Writes a Dockerfile into a new sandbox. Each argument is a printf format:
# write `\n` after a line that is to end, `\r\n` for a DOS line ending.
new_dockerfile() {
  local line_format
  new_sandbox
  : > "$SANDBOX/Dockerfile"
  for line_format in "$@"; do
    # The format is the scenario's own text, escapes included.
    # shellcheck disable=SC2059
    printf "$line_format" >> "$SANDBOX/Dockerfile"
  done
}

assert_prints_the_pinned_image() {
  run_release_script bridge-build-image.sh "$SANDBOX/Dockerfile"
  assert_exit 0 "exits 0"
  assert_equal "$(cat "$SANDBOX/stdout.log")" "$PINNED_MAVEN_IMAGE" "prints the image of the build stage and nothing else"
}

assert_prints_no_image_and_says() {
  run_release_script bridge-build-image.sh "$SANDBOX/Dockerfile"
  assert_exit nonzero "fails"
  assert_equal "$(cat "$SANDBOX/stdout.log")" "" "prints no image"
  assert_contains "$SANDBOX/stderr.log" "$1" "says why"
  assert_contains "$SANDBOX/stderr.log" "Nothing was built." "says nothing was built"
}

echo
echo "Scenario JA: bridge-build-image.sh when the build stage is pinned by digest"
new_dockerfile '# Stage 1\n' "FROM $PINNED_MAVEN_IMAGE AS build\n" 'RUN mvn package\n' 'FROM eclipse-temurin:21-jre-alpine\n' 'COPY --from=build /build/target/a.jar /app/a.jar\n'
assert_prints_the_pinned_image

echo
echo "Scenario JB: bridge-build-image.sh when the lines end in a carriage return and a line feed"
new_dockerfile '# Stage 1\r\n' "FROM $PINNED_MAVEN_IMAGE AS build\r\n" 'RUN mvn package\r\n'
assert_prints_the_pinned_image

echo
echo "Scenario JC: bridge-build-image.sh when the build stage is the last line and has no line ending"
new_dockerfile "FROM $OTHER_PINNED_IMAGE AS tools\n" "FROM $PINNED_MAVEN_IMAGE AS build"
assert_prints_the_pinned_image

echo
echo "Scenario JD: bridge-build-image.sh when the stage name is written BUILD"
new_dockerfile "FROM $PINNED_MAVEN_IMAGE AS BUILD\n"
assert_prints_the_pinned_image

echo
echo "Scenario JE: bridge-build-image.sh when comments and other instructions hold the form of a build stage"
new_dockerfile "# FROM $OTHER_PINNED_IMAGE AS build\n" "FROM $PINNED_MAVEN_IMAGE AS build\n" "RUN echo FROM $OTHER_PINNED_IMAGE AS build\n" "LABEL note=\"FROM $OTHER_PINNED_IMAGE AS build\"\n"
assert_prints_the_pinned_image

while IFS='|' read -r unpinned_case unpinned_image; do
  echo
  echo "Scenario JF: bridge-build-image.sh when the build stage names $unpinned_case"
  new_dockerfile "FROM ${unpinned_image//%/%%} AS build\n"
  assert_prints_no_image_and_says "names the image $unpinned_image, which is not of the form NAME:TAG@sha256:DIGEST"
done <<CASES
a tag without a digest|maven:3.9.16-eclipse-temurin-21
a digest without a tag|maven@sha256:$(printf 'a%.0s' {1..64})
a digest that is too short|maven:3.9.16-eclipse-temurin-21@sha256:$(printf 'a%.0s' {1..63})
a digest that is too long|maven:3.9.16-eclipse-temurin-21@sha256:$(printf 'a%.0s' {1..65})
a digest in upper-case hex|maven:3.9.16-eclipse-temurin-21@sha256:$(printf 'A%.0s' {1..64})
a digest of another algorithm|maven:3.9.16-eclipse-temurin-21@sha512:$(printf 'a%.0s' {1..64})
a build argument|\${MAVEN_IMAGE}
an image with an option after it|$PINNED_MAVEN_IMAGE;--privileged
an option before the image|-v/:/x,$PINNED_MAVEN_IMAGE
an image name with a capital|Maven:3.9.16-eclipse-temurin-21@sha256:$(printf 'a%.0s' {1..64})
an image of another registry|registry.example.invalid/maven:3.9.16-eclipse-temurin-21@sha256:$(printf 'a%.0s' {1..64})
an image of a registry with a port|localhost:5000/maven:3.9.16@sha256:$(printf 'a%.0s' {1..64})
an image of a Docker Hub user|someone/maven:3.9.16-eclipse-temurin-21@sha256:$(printf 'a%.0s' {1..64})
CASES

echo
echo "Scenario JG: bridge-build-image.sh when no stage is named build"
new_dockerfile "FROM $PINNED_MAVEN_IMAGE AS builder\n" "FROM $PINNED_MAVEN_IMAGE\n"
assert_prints_no_image_and_says "has 0 stages named 'build'"

while IFS='|' read -r duplicate_case first_name second_name; do
  echo
  echo "Scenario JH: bridge-build-image.sh when two stages are named build, $duplicate_case"
  new_dockerfile "FROM $OTHER_PINNED_IMAGE AS $first_name\n" "FROM $PINNED_MAVEN_IMAGE AS $second_name\n"
  assert_prints_no_image_and_says "has 2 stages named 'build'"
done <<'CASES'
both in lower case|build|build
the first in capitals|BUILD|build
the second in mixed case|build|Build
CASES

while IFS='|' read -r unread_case unread_line; do
  echo
  echo "Scenario JI: bridge-build-image.sh when a stage starts on a line written $unread_case"
  new_dockerfile "FROM $PINNED_MAVEN_IMAGE AS build\n" "${unread_line}\n"
  assert_prints_no_image_and_says "Line 2 of $SANDBOX/Dockerfile starts a stage and is not written 'FROM <image>' or 'FROM <image> AS <name>'"
done <<CASES
with a lower-case from|from $OTHER_PINNED_IMAGE AS build
with a mixed-case From|From $OTHER_PINNED_IMAGE AS build
with a lower-case as|FROM $OTHER_PINNED_IMAGE as build
after a space|  FROM $OTHER_PINNED_IMAGE AS build
after a tab|\tFROM $OTHER_PINNED_IMAGE AS build
with a tab between its words|FROM\t$OTHER_PINNED_IMAGE AS build
with a platform|FROM --platform=linux/amd64 $OTHER_PINNED_IMAGE AS build
with a comment after it|FROM $OTHER_PINNED_IMAGE AS build # the build stage
with a space at its end|FROM $OTHER_PINNED_IMAGE AS build 
without an image|FROM
CASES

echo
echo "Scenario JJ: bridge-build-image.sh when a here-document holds a line in the form of a build stage"
new_dockerfile "FROM $OTHER_PINNED_IMAGE AS Build\n" 'RUN <<EOF\n' "FROM $PINNED_MAVEN_IMAGE AS build\n" 'EOF\n'
assert_prints_no_image_and_says "Line 2 of $SANDBOX/Dockerfile holds '<<'"

while IFS='|' read -r continued_case continued_line; do
  echo
  echo "Scenario JK: bridge-build-image.sh when a line $continued_case"
  new_dockerfile "${continued_line}\n" "FROM $PINNED_MAVEN_IMAGE AS build\n"
  assert_prints_no_image_and_says "Line 1 of $SANDBOX/Dockerfile ends in a backslash"
done <<'CASES'
ends in a backslash|RUN echo \\
ends in a backslash and a space|RUN echo \\ 
CASES

while IFS='|' read -r directive_case directive_line; do
  echo
  echo "Scenario JL: bridge-build-image.sh when the Dockerfile has $directive_case"
  new_dockerfile "${directive_line}\n" "FROM $PINNED_MAVEN_IMAGE AS build\n"
  assert_prints_no_image_and_says "Line 1 of $SANDBOX/Dockerfile is a syntax or escape directive"
done <<'CASES'
an escape directive|# escape=`
a syntax directive|#syntax = example.invalid/frontend
CASES

echo
echo "Scenario JM: bridge-build-image.sh when the Dockerfile starts with a byte order mark"
new_dockerfile '\357\273\277' "FROM $OTHER_PINNED_IMAGE AS build\n" "FROM $PINNED_MAVEN_IMAGE AS build\n"
assert_prints_no_image_and_says "Line 1 of $SANDBOX/Dockerfile holds a byte that is not printable ASCII or a tab"

echo
echo "Scenario JN: bridge-build-image.sh when the Dockerfile does not exist"
new_sandbox
run_release_script bridge-build-image.sh "$SANDBOX/Dockerfile"
assert_exit nonzero "fails"
assert_contains "$SANDBOX/stderr.log" "There is no file $SANDBOX/Dockerfile" "names the missing file"

echo
echo "Scenario JO: bridge-build-image.sh for the repository's bridge/Dockerfile"
new_sandbox
run_release_script bridge-build-image.sh "$repo_root/bridge/Dockerfile"
assert_exit 0 "exits 0"
release_bridge_image="$(cat "$SANDBOX/stdout.log")"
test_bridge_image="$(sed -n 's/^FROM \([^ ]*\) AS bridge-build$/\1/p' "$repo_root/Dockerfile.test")"
assert_equal "$test_bridge_image" "$release_bridge_image" "Dockerfile.test builds the bridge in the image of the release build"

echo
echo "Scenario JP: Dockerfile.test ends with the clippy command of the Run Clippy step of ci.yml"
ci_clippy_command="$(sed -n '/^ *- name: Run Clippy$/{n;s/^ *run: //p}' "$repo_root/.github/workflows/ci.yml")"
dockerfile_test_clippy_command="$(sed -n 's/^CMD \["sh", "-c", ".* && \(cargo clippy [^"]*\)"\]$/\1/p' "$repo_root/Dockerfile.test")"
if [[ "$ci_clippy_command" == "cargo clippy "* ]]; then
  pass "ci.yml has a Run Clippy step that runs cargo clippy"
else
  fail "ci.yml has a Run Clippy step that runs cargo clippy (got '$ci_clippy_command')"
fi
if [[ "$dockerfile_test_clippy_command" == "cargo clippy "* ]]; then
  pass "the CMD of Dockerfile.test is in the form this test reads"
else
  fail "the CMD of Dockerfile.test is in the form this test reads: CMD [\"sh\", \"-c\", \"<tests> && cargo clippy <arguments>\"] on one line"
fi
assert_equal "$dockerfile_test_clippy_command" "$ci_clippy_command" "Dockerfile.test ends with the clippy command of ci.yml"

readonly ci_workflow="$repo_root/.github/workflows/ci.yml"
readonly release_please_workflow="$repo_root/.github/workflows/release-please.yml"
readonly prepare_workflow="$repo_root/.github/workflows/prepare-release.yml"

# Prints the lines of one job of a workflow file, without comment lines and
# empty lines.
job_of_workflow() {
  local workflow="$1" job_id="$2"
  awk -v start="  ${job_id}:" '
    $0 == start { in_job = 1; print; next }
    in_job && /^  [A-Za-z_-]+:/ { exit }
    in_job && !/^ *#/ && !/^ *$/ { print }
  ' "$workflow"
}

step_that_runs() {
  local command="$1" job_file="$2"
  awk -v command="$command" '
    /^      - / { if (index(step, command)) printf "%s", step; step = "" }
    { step = step $0 "\n" }
    END { if (index(step, command)) printf "%s", step }
  ' "$job_file"
}

job_level_keys() {
  sed -n 's/^    \([a-z-]*\):.*/\1/p' "$1" | tr '\n' ' '
}

# The steps from the checkout to the end of the job, with the version of
# actions/checkout left out.
steps_from_the_checkout() {
  sed -n '/^      - name: Checkout$/,$p' "$1" | sed 's|^\(        uses: actions/checkout@\).*|\1|'
}

# Everything under `runs:` of an action file, without comment lines and
# empty lines, with the version of each action it uses left out.
steps_of_action() {
  sed -n '/^runs:$/,$p' "$1" | grep -v -e '^ *#' -e '^ *$' | sed 's|^\( *uses: [^@]*@\).*|\1|'
}

# A job fails when a step fails only if nothing softens it.
assert_no_step_is_softened() {
  local job_file="$1" job_name="$2"
  assert_not_contains "$job_file" "continue-on-error" "$job_name has no continue-on-error"
  assert_equal "$(grep -E '^ {6,}(- )?if:' "$job_file")" "$EXPECTED_STEP_CONDITIONS" "$job_name has no other step condition"
}

readonly refusal_of_a_rerun="        if: github.run_attempt != 1"
readonly advisory_jobs="bridge-advisories audit deny"

while IFS='|' read -r advisory_job advisory_action advisory_step; do
  echo
  echo "Scenario JQ: the $advisory_job job of ci.yml and of prepare-release.yml runs the $advisory_action action and nothing else"
  new_sandbox
  if [[ -s "$repo_root/.github/actions/$advisory_action/action.yml" ]]; then
    pass "the action exists"
  else
    fail "the action exists (.github/actions/$advisory_action/action.yml)"
  fi
  job_of_workflow "$ci_workflow" "$advisory_job" > "$SANDBOX/ci-job"
  job_of_workflow "$prepare_workflow" "$advisory_job" > "$SANDBOX/prepare-job"
  expected_steps="      - name: Checkout
        uses: actions/checkout@
        with:
          persist-credentials: false
      - name: $advisory_step
        uses: ./.github/actions/$advisory_action"

  assert_equal "$(job_level_keys "$SANDBOX/ci-job")" "name runs-on permissions steps " \
    "the job of ci.yml has no condition, so it runs on every event of ci.yml, the weekly schedule included"
  assert_equal "$(sed -n '/^    steps:$/,$p' "$SANDBOX/ci-job" | steps_from_the_checkout /dev/stdin)" "$expected_steps" \
    "the job of ci.yml checks out the commit of the run and runs the action, with no input and no condition"
  EXPECTED_STEP_CONDITIONS="" assert_no_step_is_softened "$SANDBOX/ci-job" "the job of ci.yml"
  assert_equal "$(grep -c '^      - ' "$SANDBOX/ci-job")" "2" "the job of ci.yml has no other step"

  assert_equal "$(job_level_keys "$SANDBOX/prepare-job")" "name runs-on needs permissions steps " \
    "the job of prepare-release.yml has no condition and no continue-on-error"
  assert_equal "$(steps_from_the_checkout "$SANDBOX/prepare-job")" "$expected_steps" \
    "the job of prepare-release.yml checks out the commit of the run and runs the action, with no input and no condition"
  EXPECTED_STEP_CONDITIONS="$refusal_of_a_rerun" assert_no_step_is_softened "$SANDBOX/prepare-job" "the job of prepare-release.yml"
  # One more than in ci.yml: the refusal of a re-run.
  assert_equal "$(grep -c '^      - ' "$SANDBOX/prepare-job")" "3" "the job of prepare-release.yml has no other step than the refusal of a re-run"
  if grep -qE '^        uses: actions/checkout@[0-9a-f]{40} # v[0-9.]+$' "$SANDBOX/prepare-job"; then
    pass "the checkout of prepare-release.yml is pinned by commit"
  else
    fail "the checkout of prepare-release.yml is pinned by commit"
  fi
  assert_equal "$(grep '^    name: ' "$SANDBOX/prepare-job")" "$(grep '^    name: ' "$SANDBOX/ci-job")" \
    "the job has the same name in both workflows"
  assert_equal "$(sed -n '/^    permissions:$/,/^    [a-z-]*:$/{/^      /p}' "$SANDBOX/prepare-job")" "      contents: read" \
    "the job of prepare-release.yml has a token that only reads the repository"
  assert_not_contains "$SANDBOX/prepare-job" "secrets." "the job of prepare-release.yml gets no secret"
  assert_equal "$(grep '^    needs: ' "$SANDBOX/prepare-job")" "    needs: release-pr" \
    "the job of prepare-release.yml runs after the release pull request is checked"

  for softening in "continue-on-error" "|| true" "|| :" "set +e" "if:"; do
    assert_not_contains "$repo_root/.github/actions/$advisory_action/action.yml" "$softening" "the action has no '$softening'"
  done
  assert_equal "$(steps_of_action "$repo_root/.github/actions/$advisory_action/action.yml")" \
    "$(sed -n "/^# steps of $advisory_action\$/,/^# end\$/{/^# /d;p}" "$script_dir/advisory-action-steps.txt")" \
    "the action runs the steps scripts/tests/advisory-action-steps.txt lists, and no other"
  if grep -E '^ +uses: ' "$repo_root/.github/actions/$advisory_action/action.yml" | grep -qvE '^ +uses: [A-Za-z0-9._/-]+@[0-9a-f]{40} # [A-Za-z0-9.]+$'; then
    fail "every action the action uses is pinned by commit"
  else
    pass "every action the action uses is pinned by commit"
  fi
done <<'CASES'
bridge-advisories|bridge-advisories|Scan the bridge's libraries for advisories
audit|cargo-audit|Audit the crates
deny|cargo-deny|Check the crates with cargo deny
CASES

echo
echo "Scenario JR: no workflow file holds a copy of the advisory checks' commands"
new_sandbox
grep -hv -e '^ *#' -e '^ *uses: \./\.github/actions/[a-z-]*$' "$repo_root"/.github/workflows/*.yml > "$SANDBOX/workflow-lines"
for advisory_command in "cargo audit" "cargo-audit" "cargo-deny" "osv-scanner" "cyclonedx" "check-bridge-scanned-libraries.sh"; do
  assert_not_contains "$SANDBOX/workflow-lines" "$advisory_command" "no workflow file names $advisory_command"
done

while IFS='|' read -r pinned_tool constant_prefix did_not_run; do
  echo
  echo "Scenario JV: install-$pinned_tool.sh unpacks nothing from an archive with another SHA-256 or after a failed download, and refuses a directory that has a $pinned_tool"
  new_sandbox
  install_script="$repo_root/scripts/ci/install-$pinned_tool.sh"
  pinned_version="$(sed -n "s/^readonly ${constant_prefix}_VERSION=\"\\([0-9][0-9.]*\\)\"\$/\\1/p" "$install_script")"
  if [[ -n "$pinned_version" ]]; then
    pass "the script names one $pinned_tool version"
  else
    fail "the script names one $pinned_tool version"
  fi
  if grep -qE "^readonly ${constant_prefix}_ARCHIVE_SHA256=\"[0-9a-f]{64}\"\$" "$install_script"; then
    pass "the script names the SHA-256 of the archive"
  else
    fail "the script names the SHA-256 of the archive"
  fi
  assert_equal "$(grep -v '^#' "$install_script" | grep -v '^$' | head -n 1)" "set -euo pipefail" \
    "the script stops at the first command that fails, tar included"
  tool_release="$pinned_tool-$pinned_version-x86_64-unknown-linux-musl"
  mkdir -p "$SANDBOX/other-archive/$tool_release"
  echo "not the released binary" > "$SANDBOX/other-archive/$tool_release/$pinned_tool"
  tar -czf "$SANDBOX/other-archive.tar.gz" -C "$SANDBOX/other-archive" "$tool_release"
  ln -sf "$script_dir/curl-stub.sh" "$SANDBOX/bin/curl"

  run_install_script() {
    RUN_EXIT=0
    : > "$SANDBOX/curl.log"
    PATH="$SANDBOX/bin:$PATH" CURL_STUB_LOG="$SANDBOX/curl.log" CURL_STUB_FILE="$1" \
      "$install_script" "$2" > "$SANDBOX/stdout.log" 2> "$SANDBOX/stderr.log" || RUN_EXIT=$?
  }

  run_install_script "$SANDBOX/other-archive.tar.gz" "$SANDBOX/other-hash"
  assert_exit 1 "fails on an archive with another SHA-256"
  assert_contains "$SANDBOX/stderr.log" "Nothing was unpacked and $did_not_run" "says that nothing was unpacked"
  if [[ -e "$SANDBOX/other-hash/$pinned_tool" ]]; then
    fail "leaves no $pinned_tool binary"
  else
    pass "leaves no $pinned_tool binary"
  fi
  assert_contains "$SANDBOX/curl.log" \
    "https://github.com/EmbarkStudios/$pinned_tool/releases/download/$pinned_version/$tool_release.tar.gz" \
    "downloads the archive of the pinned version from the GitHub release"
  assert_contains "$SANDBOX/curl.log" "--proto =https" "downloads over HTTPS only"
  assert_contains "$SANDBOX/curl.log" "--fail" "takes an HTTP error for a failed download"
  if grep -qE -- '--connect-timeout [1-9][0-9]* ' "$SANDBOX/curl.log"; then
    pass "limits the time to connect"
  else
    fail "limits the time to connect"
  fi
  if grep -qE -- '--max-time [1-9][0-9]* ' "$SANDBOX/curl.log"; then
    pass "limits the time of the download"
  else
    fail "limits the time of the download"
  fi

  run_install_script "" "$SANDBOX/failed-download"
  assert_exit 1 "fails when the download fails"
  assert_contains "$SANDBOX/stderr.log" "$did_not_run" "says that $pinned_tool did not run"
  if [[ -e "$SANDBOX/failed-download/$pinned_tool" ]]; then
    fail "leaves no $pinned_tool binary after a failed download"
  else
    pass "leaves no $pinned_tool binary after a failed download"
  fi

  mkdir "$SANDBOX/has-a-binary"
  echo "left by an earlier run" > "$SANDBOX/has-a-binary/$pinned_tool"
  run_install_script "$SANDBOX/other-archive.tar.gz" "$SANDBOX/has-a-binary"
  assert_exit 1 "fails when the directory already has a $pinned_tool"
  assert_contains "$SANDBOX/stderr.log" "::error::$SANDBOX/has-a-binary already has a $pinned_tool" "says that the directory has one"
  assert_equal "$(cat "$SANDBOX/curl.log")" "" "downloads nothing then"
  assert_equal "$(ls "$SANDBOX/has-a-binary")" "$pinned_tool" "leaves no archive there"
  assert_equal "$(cat "$SANDBOX/has-a-binary/$pinned_tool")" "left by an earlier run" "leaves the file as it was"
done <<'CASES'
cargo-deny|CARGO_DENY|cargo deny did not run.
cargo-about|CARGO_ABOUT|cargo-about did not run.
CASES

echo
echo "Scenario JS: only record-checksums and confirm-checksums keep files, commit or set a success status in prepare-release.yml"
new_sandbox
assert_equal "$(grep '^[a-z-]*:\|^  [a-z-]*:$' "$prepare_workflow" | sed -n '/^jobs:$/,$p' | tr -d ' :' | tr '\n' ' ')" \
  "jobs release-pr $advisory_jobs build build-bridge record-checksums confirm-checksums release-files-failed " \
  "prepare-release.yml has the jobs this test reads and no other"
for other_job in release-pr build build-bridge release-files-failed $advisory_jobs; do
  job_of_workflow "$prepare_workflow" "$other_job" > "$SANDBOX/other-job"
  assert_not_contains "$SANDBOX/other-job" "contents: write" "$other_job cannot commit"
  assert_not_contains "$SANDBOX/other-job" "retention-days: 90" "$other_job keeps no release files"
  assert_not_contains "$SANDBOX/other-job" " success" "$other_job sets no success status by hand"
  assert_not_contains "$SANDBOX/other-job" "STATE: current" "$other_job reports no current checksums"
  [[ "$other_job" == release-pr ]] || assert_not_contains "$SANDBOX/other-job" "report-candidate-status.sh" "$other_job does not report the state of the checksums"
done
job_of_workflow "$prepare_workflow" release-pr > "$SANDBOX/release-pr-job"
assert_equal "$(grep -c 'report-candidate-status.sh' "$SANDBOX/release-pr-job")" "1" "release-pr reports the state of the checksums in one step"
assert_equal "$(step_that_runs report-candidate-status.sh "$SANDBOX/release-pr-job" | grep -E '^ +(if|BUILDING|CHECKING|run):')" \
  "          BUILDING: 'true'
          CHECKING: 'true'
        run: tools/scripts/release/report-candidate-status.sh" \
  "that step runs in both states with BUILDING and CHECKING, which give no success"

echo
echo "Scenario JT: record-checksums and confirm-checksums wait for the advisory checks, and nothing lets them run after a failed one"
new_sandbox
job_of_workflow "$prepare_workflow" record-checksums > "$SANDBOX/record-job"
assert_equal "$(grep '^    needs: ' "$SANDBOX/record-job")" "    needs: [release-pr, bridge-advisories, audit, deny, build, build-bridge]" \
  "record-checksums needs the three checks and the builds"
assert_equal "$(job_level_keys "$SANDBOX/record-job")" "name runs-on needs permissions env steps " \
  "record-checksums has no condition, so a failed or skipped job it needs skips it"
assert_equal "$(grep -c 'STATE: current' "$SANDBOX/record-job")" "0" "record-checksums reports no current checksums"

job_of_workflow "$prepare_workflow" confirm-checksums > "$SANDBOX/confirm-job"
assert_equal "$(grep '^    needs: ' "$SANDBOX/confirm-job")" "    needs: [release-pr, bridge-advisories, audit, deny]" \
  "confirm-checksums needs the three checks"
assert_equal "$(job_level_keys "$SANDBOX/confirm-job")" "name runs-on needs if permissions env steps " \
  "confirm-checksums has one condition and no continue-on-error"
assert_equal "$(grep '^    if: ' "$SANDBOX/confirm-job")" "    if: needs.release-pr.outputs.state == 'current'" \
  "the condition of confirm-checksums has no status function, so a failed check skips the job"
EXPECTED_STEP_CONDITIONS="$refusal_of_a_rerun" assert_no_step_is_softened "$SANDBOX/confirm-job" "confirm-checksums"
assert_equal "$(grep -E '^        run: ' "$SANDBOX/confirm-job" | tail -n 3)" \
  "        run: scripts/release/check-run-is-at-base-head.sh
        run: scripts/release/record-advisory-checks.sh \"\$HEAD_SHA\" passed
        run: scripts/release/report-candidate-status.sh" \
  "confirm-checksums checks that main has not moved, records that the checks passed, then sets the status, as its last three steps"
assert_not_contains "$SANDBOX/confirm-job" "CHECKING" "confirm-checksums reports the checks as done"

echo
echo "Scenario JU: release-files-failed sets the failure after any job that did not succeed, and after a cancelled run"
new_sandbox
job_of_workflow "$prepare_workflow" release-files-failed > "$SANDBOX/failed-job"
assert_equal "$(grep '^    needs: ' "$SANDBOX/failed-job")" \
  "    needs: [release-pr, bridge-advisories, audit, deny, build, build-bridge, record-checksums, confirm-checksums]" \
  "release-files-failed needs every other job"
assert_equal "$(grep '^    if: ' "$SANDBOX/failed-job")" \
  "    if: (failure() || cancelled()) && needs.release-pr.result == 'success' && needs.release-pr.outputs.head_sha != ''" \
  "release-files-failed runs when a job it needs failed or the run was cancelled"

echo
echo "Scenario JX: the cargo-audit action installs one exact cargo-audit version, and nothing else installs or replaces it"
new_sandbox
steps_of_action "$repo_root/.github/actions/cargo-audit/action.yml" | grep -v '^ *- name: ' > "$SANDBOX/step-lines"
grep -E '^ +run:' "$SANDBOX/step-lines" > "$SANDBOX/run-lines" || true
# cargo install takes MAJOR.MINOR.PATCH without an operator as exactly that
# version; with ^, ~, >= or * it is a range.
if sed -n 1p "$SANDBOX/run-lines" | grep -qE '^      run: cargo install cargo-audit --locked --version [0-9]+\.[0-9]+\.[0-9]+$'; then
  pass "the first command is 'cargo install cargo-audit --locked --version N.N.N'"
else
  fail "the first command is 'cargo install cargo-audit --locked --version N.N.N' (it is: $(sed -n 1p "$SANDBOX/run-lines"))"
fi
assert_equal "$(sed 1d "$SANDBOX/run-lines")" "      run: cargo audit" \
  "the only other command is 'cargo audit', so nothing replaces the installed version before it runs"
# Also the lines of a command written over several lines and the inputs of
# an action that installs tools.
assert_equal "$(grep -i -e 'cargo' -e 'audit' "$SANDBOX/step-lines")" "$(cat "$SANDBOX/run-lines")" \
  "no other line of a step names cargo or audit"

echo
echo "Scenario JY: the advisory record is set to pending before the checks, to success only after them, and to failure after a failed one"
new_sandbox
job_of_workflow "$prepare_workflow" release-pr > "$SANDBOX/release-pr-job"
assert_equal "$(grep -E '^ +(if|run): .*(record-advisory-checks|report-candidate-status)' "$SANDBOX/release-pr-job")" \
  "        run: tools/scripts/release/record-advisory-checks.sh \"\$HEAD_SHA\" started
        run: tools/scripts/release/report-candidate-status.sh" \
  "release-pr sets the record to pending, then the status"
assert_equal "$(step_that_runs record-advisory-checks.sh "$SANDBOX/release-pr-job" | grep -E '^ +(if|HEAD_SHA):')" \
  "          HEAD_SHA: \${{ steps.find.outputs.head_sha }}" \
  "the record is set to pending on the head of the pull request, with no condition"
assert_equal "$(step_that_runs report-candidate-status.sh "$SANDBOX/release-pr-job" | grep -E '^ +(if|HEAD_SHA):')" \
  "          HEAD_SHA: \${{ steps.find.outputs.head_sha }}" \
  "and the status on that same head, with no condition"
EXPECTED_STEP_CONDITIONS="        if: steps.find.outputs.state != 'found'
        if: failure() && steps.find.outputs.head_sha != ''" assert_no_step_is_softened "$SANDBOX/release-pr-job" "release-pr"

for other_job in release-pr build build-bridge release-files-failed $advisory_jobs; do
  job_of_workflow "$prepare_workflow" "$other_job" > "$SANDBOX/other-job"
  assert_not_contains "$SANDBOX/other-job" '" passed' "$other_job does not record that the checks passed"
done
for other_job in build build-bridge record-checksums confirm-checksums $advisory_jobs; do
  job_of_workflow "$prepare_workflow" "$other_job" > "$SANDBOX/other-job"
  assert_not_contains "$SANDBOX/other-job" '" started' "$other_job does not set the record to pending"
  assert_not_contains "$SANDBOX/other-job" '" finished' "$other_job does not record a failed check"
done

job_of_workflow "$prepare_workflow" record-checksums > "$SANDBOX/record-job"
EXPECTED_STEP_CONDITIONS="$refusal_of_a_rerun
        if: steps.commit.outputs.base_moved == 'false'
        if: steps.commit.outputs.base_moved != 'false'" assert_no_step_is_softened "$SANDBOX/record-job" "record-checksums"
assert_equal "$(sed -n '/^    steps:$/{n;N;p}' "$SANDBOX/record-job")" \
  "      - name: Refuse to work in a re-run
$refusal_of_a_rerun" \
  "the first step of record-checksums is the refusal of a re-run"
assert_equal "$(grep -E '^ +(run: )?scripts/release/(commit-checksums|record-advisory-checks|set-commit-status|report-candidate-status)' "$SANDBOX/record-job" | sed 's/^ *//')" \
  "run: scripts/release/commit-checksums.sh release-files/release-checksums.txt
run: scripts/release/record-advisory-checks.sh \"\$COMMIT_SHA\" passed
scripts/release/set-commit-status.sh \"\$COMMIT_SHA\" success \\
run: scripts/release/report-candidate-status.sh" \
  "record-checksums commits, records on the commit that the checks passed, then sets the status"
assert_equal "$(step_that_runs record-advisory-checks.sh "$SANDBOX/record-job" | grep -E '^ +(if|COMMIT_SHA):')" \
  "          COMMIT_SHA: \${{ steps.commit.outputs.commit_sha }}" \
  "the record is written on the checksum commit, with no condition"

job_of_workflow "$prepare_workflow" confirm-checksums > "$SANDBOX/confirm-job"
assert_equal "$(step_that_runs record-advisory-checks.sh "$SANDBOX/confirm-job" | grep -E '^ +(if|HEAD_SHA):')" \
  "          HEAD_SHA: \${{ needs.release-pr.outputs.head_sha }}" \
  "confirm-checksums writes the record on the head it sets the status of, with no condition"
assert_equal "$(step_that_runs report-candidate-status.sh "$SANDBOX/confirm-job" | grep -E '^ +HEAD_SHA:')" \
  "          HEAD_SHA: \${{ needs.release-pr.outputs.head_sha }}" \
  "and sets the status of that same head"

job_of_workflow "$prepare_workflow" release-files-failed > "$SANDBOX/failed-job"
assert_equal "$(step_that_runs record-advisory-checks.sh "$SANDBOX/failed-job" | grep -vE '^ +- name:')" \
  "        env:
          HEAD_SHA: \${{ needs.release-pr.outputs.head_sha }}
          MAIN_SHA: \${{ github.sha }}
          RUN_ATTEMPT: \${{ github.run_attempt }}
          BRIDGE_ADVISORIES_RESULT: \${{ needs.bridge-advisories.result }}
          AUDIT_RESULT: \${{ needs.audit.result }}
          DENY_RESULT: \${{ needs.deny.result }}
        run: |
          scripts/release/record-advisory-checks.sh \"\$HEAD_SHA\" finished \\
            \"\$BRIDGE_ADVISORIES_RESULT\" \"\$AUDIT_RESULT\" \"\$DENY_RESULT\"" \
  "release-files-failed hands the results of the three advisory jobs and the attempt to the script, with no condition"
assert_equal "$(grep -E '^ +(if: |run: scripts/release/refuse-rerun|scripts/release/(record-advisory-checks|set-commit-status))' "$SANDBOX/failed-job" | sed -n '2,$p' | sed 's/^ *//')" \
  "scripts/release/record-advisory-checks.sh \"\$HEAD_SHA\" finished \\
if: \${{ !cancelled() && github.run_attempt == 1 }}
scripts/release/set-commit-status.sh \"\$HEAD_SHA\" failure \\
if: github.run_attempt != 1
run: scripts/release/refuse-rerun.sh" \
  "release-files-failed writes the record before it sets the status, and sets the status also when the record could not be written"
assert_equal "$(step_that_runs set-commit-status.sh "$SANDBOX/failed-job" | grep -vE '^ +- name:')" \
  "        if: \${{ !cancelled() && github.run_attempt == 1 }}
        env:
          HEAD_SHA: \${{ needs.release-pr.outputs.head_sha }}
        run: |
          scripts/release/set-commit-status.sh \"\$HEAD_SHA\" failure \\
            \"Prepare release did not finish. Do not merge. See the workflow run.\"" \
  "release-files-failed sets the failure on the head of the pull request, and the step runs that one command and nothing after it"
assert_not_contains "$SANDBOX/failed-job" "continue-on-error" "release-files-failed has no continue-on-error, so it fails when a step fails"

echo
echo "Scenario JZ: release-please.yml never writes the advisory record, and every status goes through the two scripts that read or write it"
new_sandbox
grep -v '^ *#' "$release_please_workflow" > "$SANDBOX/release-please-lines"
assert_not_contains "$SANDBOX/release-please-lines" "record-advisory-checks.sh" "release-please.yml does not run record-advisory-checks.sh"
assert_not_contains "$SANDBOX/release-please-lines" "release-advisories" "release-please.yml does not name the record"
assert_not_contains "$SANDBOX/release-please-lines" "/statuses/" "release-please.yml posts no status itself"
grep -hv '^ *#' "$repo_root"/.github/workflows/*.yml "$repo_root"/.github/actions/*/action.yml > "$SANDBOX/workflow-lines"
assert_not_contains "$SANDBOX/workflow-lines" "/statuses/" "no workflow or action posts a status itself"
assert_not_contains "$SANDBOX/workflow-lines" "release-advisories" "no workflow or action names the record"
assert_not_contains "$SANDBOX/workflow-lines" "post_commit_status" "no workflow or action calls post_commit_status"
assert_not_contains "$SANDBOX/workflow-lines" "common.sh" "no workflow or action sources common.sh"
assert_not_contains "$SANDBOX/workflow-lines" "release-checksums.sh" "no workflow or action sources release-checksums.sh"

echo
echo "Scenario KZ: the upload step of release-please.yml publishes the four files verify-release-files.sh names, and fails when one is missing"
new_sandbox
job_of_workflow "$release_please_workflow" upload-assets > "$SANDBOX/upload-job"
assert_equal "$(step_that_runs "verify-release-files.sh" "$SANDBOX/upload-job")" \
  "      - name: Verify them against the committed checksums
        id: verify
        working-directory: release
        run: ../tools/scripts/release/verify-release-files.sh \"\$GITHUB_WORKSPACE/release-files\"" \
  "the step that verifies the files is the one whose output names the archive"
assert_equal "$(step_that_runs "softprops/action-gh-release@" "$SANDBOX/upload-job" | grep -v '^        uses: ')" \
  "      - name: Upload assets to release
        with:
          tag_name: \${{ needs.release-tag.outputs.tag_name }}
          fail_on_unmatched_files: true
          files: |
            release-files/\${{ steps.verify.outputs.archive_asset }}
            release-files/\${{ steps.verify.outputs.archive_asset }}.sha256
            release-files/liquibase-bridge.jar
            release-files/liquibase-bridge.jar.sha256
        env:
          GITHUB_TOKEN: \${{ secrets.GITHUB_TOKEN }}" \
  "the upload step lists the archive under the verified name, its .sha256, the JAR and its .sha256, with no glob"
assert_equal "$(grep -c 'softprops/action-gh-release@' "$SANDBOX/upload-job")" "1" "no other step uploads to the release"

echo
echo "Scenario KS: the two release workflows start on the events this test names, and Prepare release runs one at a time"
new_sandbox
workflow_block() {
  local key="$1" workflow="$2"
  sed -n "/^$key:/,/^[a-z]/p" "$workflow" | sed '$d' | grep -v -e '^ *#' -e '^ *$'
}
assert_equal "$(workflow_block on "$prepare_workflow")" \
  "on:
  workflow_dispatch:" \
  "prepare-release.yml starts by hand and on no event"
assert_equal "$(workflow_block on "$release_please_workflow")" \
  "on:
  push:
    branches: [main]
  workflow_dispatch:
    inputs:
      tag:
        description: 'Tag of the existing release whose prebuilt files to publish, vX.Y.Z'
        required: true
        type: string" \
  "release-please.yml starts on a push to main and by hand, and on no pull request event"
for release_workflow in "$prepare_workflow" "$release_please_workflow"; do
  assert_equal "$(grep -c '^on:' "$release_workflow")" "1" "$(basename "$release_workflow") has one on: block"
  assert_not_contains "$release_workflow" "pull_request" "$(basename "$release_workflow") names no pull request event"
done
assert_equal "$(workflow_block concurrency "$prepare_workflow")" \
  "concurrency:
  group: prepare-release
  cancel-in-progress: false" \
  "prepare-release.yml runs one at a time and cancels none"
assert_equal "$(grep -c 'concurrency:' "$prepare_workflow")" "1" "no job of prepare-release.yml has a concurrency group of its own"
assert_equal "$(grep -l 'post_commit_status \|/statuses/' "$release_scripts"/*.sh | sed 's|.*/||' | tr '\n' ' ')" \
  "common.sh record-advisory-checks.sh set-commit-status.sh " \
  "only set-commit-status.sh and record-advisory-checks.sh post a status, through common.sh"
assert_equal "$(grep -c 'post_commit_status "\$RELEASE_STATUS_CONTEXT"' "$release_scripts/set-commit-status.sh")" "1" \
  "set-commit-status.sh posts the status release-checksums"
assert_equal "$(grep -l 'post_commit_status "\$RELEASE_STATUS_CONTEXT"' "$release_scripts"/*.sh | sed 's|.*/||')" "set-commit-status.sh" \
  "and no other script does"
assert_equal "$(grep -l 'post_commit_status "\$ADVISORY_RECORD_CONTEXT"' "$release_scripts"/*.sh | sed 's|.*/||')" "record-advisory-checks.sh" \
  "only record-advisory-checks.sh posts the record"

echo
echo "Scenario LF: about.toml accepts the licences deny.toml allows, in the same order"
toml_string_list() {
  sed -n "/^$1 = \\[\$/,/^\\]\$/p" "$2" | sed -n 's/^ *"\([^"]*\)",$/\1/p' | tr '\n' ' '
}
licences_deny_allows="$(toml_string_list allow "$repo_root/deny.toml")"
if [[ -n "$licences_deny_allows" ]]; then
  pass "deny.toml has an allow list in the form this test reads"
else
  fail "deny.toml has an allow list in the form this test reads: one quoted licence a line"
fi
assert_equal "$(toml_string_list accepted "$repo_root/about.toml")" "$licences_deny_allows" \
  "the accepted list of about.toml is the allow list of deny.toml"
assert_equal "$(grep -E '^(targets|ignore-build-dependencies|ignore-dev-dependencies) = ' "$repo_root/about.toml")" \
  'targets = ["x86_64-unknown-linux-musl"]
ignore-build-dependencies = true
ignore-dev-dependencies = true' \
  "about.toml lists the crates of the release target, without build and test dependencies"
assert_equal "$(sed -n 's/^        run: cargo build \(.*\)$/\1/p' "$prepare_workflow")" "--release --locked --target x86_64-unknown-linux-musl" \
  "which is the target, with the default features, that prepare-release.yml builds the binary for"

echo
echo "Scenario LG: write-crate-licences.sh has cargo-about write the file from the tree it runs in, and fails without a file when cargo-about fails, prints anything on stderr or writes nothing"
run_write_crate_licences() {
  RUN_EXIT=0
  : > "$SANDBOX/cargo-about.log"
  (
    cd "$1"
    CARGO_ABOUT_STUB_LOG="$SANDBOX/cargo-about.log" CARGO_ABOUT_STUB_MODE="$2" \
      "$release_scripts/write-crate-licences.sh" "$script_dir/cargo-about-stub.sh" "$3" > "$SANDBOX/stdout.log" 2> "$SANDBOX/stderr.log"
  ) || RUN_EXIT=$?
}
assert_no_licences_file() {
  if [[ -e "$SANDBOX/out/THIRD-PARTY-LICENSES.txt" || -L "$SANDBOX/out/THIRD-PARTY-LICENSES.txt" ]]; then
    fail "$1"
  else
    pass "$1"
  fi
}
new_source_tree() {
  mkdir "$SANDBOX/tree"
  : > "$SANDBOX/tree/Cargo.lock"
  : > "$SANDBOX/tree/about.toml"
  : > "$SANDBOX/tree/about.hbs"
}
new_sandbox
new_source_tree
run_write_crate_licences "$SANDBOX/tree" writes "$SANDBOX/out/THIRD-PARTY-LICENSES.txt"
assert_exit 0 "exits 0"
assert_equal "$(sed 's/ --output-file [^ ]* / --output-file FILE /' "$SANDBOX/cargo-about.log")" \
  "cargo-about generate --locked --fail --config about.toml --output-file FILE about.hbs" \
  "runs cargo-about once: with the tree's about.toml and about.hbs, with Cargo.lock as it is, failing on a licence it cannot settle"
assert_not_contains "$SANDBOX/cargo-about.log" "--output-file $SANDBOX/out/THIRD-PARTY-LICENSES.txt " \
  "cargo-about does not write to the file itself, which is there only after the run was checked"
assert_equal "$(cat "$SANDBOX/out/THIRD-PARTY-LICENSES.txt")" "the licences of the crates" "the file is what cargo-about wrote"
assert_equal "$(cat "$SANDBOX/stderr.log")" "" "says nothing on stderr when cargo-about says nothing"

new_sandbox
new_source_tree
run_write_crate_licences "$SANDBOX/tree" warns-of-a-changed-licence-file "$SANDBOX/out/THIRD-PARTY-LICENSES.txt"
assert_exit 1 "fails when cargo-about exits 0 and warns that a licence file has another checksum than about.toml gives"
assert_contains "$SANDBOX/stderr.log" "failed to validate all files specified in clarification for crate aws-lc-sys 0.47.0: checksum mismatch" \
  "passes cargo-about's warning on to stderr"
assert_contains "$SANDBOX/stderr.log" "::error::cargo-about printed messages on a run that should print none, so the licences of the crates were not written to $SANDBOX/out/THIRD-PARTY-LICENSES.txt." \
  "says that no licences were written"
assert_contains "$SANDBOX/stderr.log" "read the new file and update its checksum in about.toml" "says what to do about a changed licence file"
assert_contains "$SANDBOX/stderr.log" "'The licences in the archive' in RELEASING.md" "points the maintainer at what to do about any other message"
assert_no_licences_file "leaves no file, though cargo-about wrote one"

new_sandbox
new_source_tree
run_write_crate_licences "$SANDBOX/tree" warns-of-a-crate-not-in-the-graph "$SANDBOX/out/THIRD-PARTY-LICENSES.txt"
assert_exit 1 "fails when cargo-about exits 0 and warns, without a level in brackets, that about.toml names a crate Cargo.lock does not have"
assert_contains "$SANDBOX/stderr.log" "warning: config found for a crate not present in the graph" "passes cargo-about's warning on to stderr"
assert_contains "$SANDBOX/stderr.log" "::error::cargo-about printed messages on a run that should print none" "says that no licences were written"
assert_no_licences_file "leaves no file, though cargo-about wrote one"

new_sandbox
new_source_tree
run_write_crate_licences "$SANDBOX/tree" warns-and-prints-many-lines "$SANDBOX/out/THIRD-PARTY-LICENSES.txt"
assert_exit 1 "fails when cargo-about exits 0, warns and prints 5000 more lines"
assert_equal "$(grep -c 'of what cargo-about goes on to print after its warning$' "$SANDBOX/stderr.log")" "5000" "passes every line on to stderr"
assert_contains "$SANDBOX/stderr.log" "::error::cargo-about printed messages on a run that should print none" "says that no licences were written"
assert_no_licences_file "leaves no file, though cargo-about wrote one"

new_sandbox
new_source_tree
run_write_crate_licences "$SANDBOX/tree" writes-and-prints-a-line-that-is-no-warning "$SANDBOX/out/THIRD-PARTY-LICENSES.txt"
assert_exit 1 "fails when cargo-about exits 0 and prints a line that does not call itself a warning"
assert_contains "$SANDBOX/stderr.log" "Downloaded aws-lc-sys v0.47.0" "passes the line on to stderr"
assert_contains "$SANDBOX/stderr.log" "::error::cargo-about printed messages on a run that should print none" "says that no licences were written"
assert_no_licences_file "leaves no file, though cargo-about wrote one"

new_sandbox
new_source_tree
run_write_crate_licences "$SANDBOX/tree" refuses "$SANDBOX/out/THIRD-PARTY-LICENSES.txt"
assert_exit 1 "fails when cargo-about refuses a licence"
assert_contains "$SANDBOX/stderr.log" "::error::cargo-about did not write the licences of the crates in the binary." "says that no licences were written"
assert_contains "$SANDBOX/stderr.log" "'The licences in the archive' in RELEASING.md" "points the maintainer at what to do"
if grep -q '^## The licences in the archive$' "$repo_root/RELEASING.md"; then
  pass "RELEASING.md has that section"
else
  fail "RELEASING.md has that section"
fi
assert_no_licences_file "leaves no file"

new_sandbox
new_source_tree
run_write_crate_licences "$SANDBOX/tree" writes-nothing "$SANDBOX/out/THIRD-PARTY-LICENSES.txt"
assert_exit 1 "fails when cargo-about writes an empty file"
assert_contains "$SANDBOX/stderr.log" "::error::cargo-about wrote no licence text" "says that the file is empty"
assert_no_licences_file "leaves no file"

new_sandbox
new_source_tree
mkdir "$SANDBOX/out"
echo "left by an earlier run" > "$SANDBOX/out/THIRD-PARTY-LICENSES.txt"
run_write_crate_licences "$SANDBOX/tree" writes "$SANDBOX/out/THIRD-PARTY-LICENSES.txt"
assert_exit 1 "fails when the file exists already"
assert_equal "$(cat "$SANDBOX/cargo-about.log")" "" "does not run cargo-about then"
assert_equal "$(cat "$SANDBOX/out/THIRD-PARTY-LICENSES.txt")" "left by an earlier run" "leaves the file as it was"

for missing_file in about.toml about.hbs Cargo.lock; do
  new_sandbox
  new_source_tree
  mv "$SANDBOX/tree/$missing_file" "$SANDBOX/tree/$missing_file.gone"
  run_write_crate_licences "$SANDBOX/tree" writes "$SANDBOX/out/THIRD-PARTY-LICENSES.txt"
  assert_exit 1 "fails in a directory without $missing_file"
  assert_contains "$SANDBOX/stderr.log" "::error::There is no $missing_file in $SANDBOX/tree." "names $missing_file"
  assert_equal "$(cat "$SANDBOX/cargo-about.log")" "" "does not run cargo-about then"
done

echo
echo "Scenario LH: prepare-release.yml collects the toolchain's licence texts and writes the licences of the crates in the build job, after the binary is uploaded, and packs them; ci.yml writes the crates' the same way"
new_sandbox
job_of_workflow "$prepare_workflow" build > "$SANDBOX/build-job"
assert_equal "$(grep -E '^      - name: ' "$SANDBOX/build-job" | sed -n '/Build release binary/,$p')" \
  "      - name: Build release binary
      - name: Upload release binary
      - name: Collect the licence texts of the toolchain that built the binary
      - name: Upload the licence texts of the toolchain
      - name: Download cargo-about and check its SHA-256
      - name: Write the licences of the crates in the binary
      - name: Upload the licences of the crates" \
  "the build job collects the toolchain's texts right after the build, with no step in between that could install another toolchain, downloads cargo-about only after it has uploaded the binary and those texts, and writes and uploads the licences of the crates last"
assert_equal "$(step_that_runs "collect-toolchain-licences.sh" "$SANDBOX/build-job")" \
  "      - name: Collect the licence texts of the toolchain that built the binary
        working-directory: build
        run: ../tools/scripts/release/collect-toolchain-licences.sh x86_64-unknown-linux-musl \"\$RUNNER_TEMP/toolchain-licences\"" \
  "the build job collects them in the build tree, where cargo ran rustc, for the target it built for"
assert_contains "$SANDBOX/build-job" "        run: cargo build --release --locked --target x86_64-unknown-linux-musl" \
  "which is the target of the build step"
assert_equal "$(step_that_runs "name: built-toolchain-licences" "$SANDBOX/build-job" | grep -v '^        uses: ')" \
  "      - name: Upload the licence texts of the toolchain
        with:
          name: built-toolchain-licences
          path: \${{ runner.temp }}/toolchain-licences/
          if-no-files-found: error
          retention-days: 1" \
  "the build job uploads the directory it collected, and fails without one"
assert_equal "$(step_that_runs "install-cargo-about.sh" "$SANDBOX/build-job")" \
  "      - name: Download cargo-about and check its SHA-256
        run: tools/scripts/ci/install-cargo-about.sh \"\$RUNNER_TEMP/cargo-about\"" \
  "the build job installs cargo-about with main's script, which checks the archive's hash"
assert_equal "$(step_that_runs "write-crate-licences.sh" "$SANDBOX/build-job")" \
  "      - name: Write the licences of the crates in the binary
        working-directory: build
        run: ../tools/scripts/release/write-crate-licences.sh \"\$RUNNER_TEMP/cargo-about/cargo-about\" \"\$RUNNER_TEMP/crate-licences/THIRD-PARTY-LICENSES.txt\"" \
  "the build job writes the licences in the build tree, with the cargo-about it installed"
EXPECTED_STEP_CONDITIONS="$refusal_of_a_rerun" assert_no_step_is_softened "$SANDBOX/build-job" "build"
assert_equal "$(step_that_runs "name: built-crate-licences" "$SANDBOX/build-job" | grep -v '^        uses: ')" \
  "      - name: Upload the licences of the crates
        with:
          name: built-crate-licences
          path: \${{ runner.temp }}/crate-licences/THIRD-PARTY-LICENSES.txt
          if-no-files-found: error
          retention-days: 1" \
  "the build job uploads the file it wrote, and fails without one"
job_of_workflow "$prepare_workflow" record-checksums > "$SANDBOX/record-job"
assert_equal "$(step_that_runs "name: built-crate-licences" "$SANDBOX/record-job" | grep -v '^        uses: ')" \
  "      - name: Download the licences of the crates
        with:
          name: built-crate-licences
          path: built/crate-licences" \
  "record-checksums downloads that file"
assert_equal "$(step_that_runs "name: built-toolchain-licences" "$SANDBOX/record-job" | grep -v '^        uses: ')" \
  "      - name: Download the licence texts of the toolchain
        with:
          name: built-toolchain-licences
          path: built/toolchain-licences" \
  "record-checksums downloads the toolchain's texts"
assert_equal "$(step_that_runs "pack-release-files.sh" "$SANDBOX/record-job" | sed -n '/^        run: |$/,$p')" \
  "        run: |
          scripts/release/pack-release-files.sh built/binary/pg-migration-lint \\
            built/crate-licences/THIRD-PARTY-LICENSES.txt built/toolchain-licences \\
            built/bridge/liquibase-bridge.jar \\
            \"\$VERSION\" \"\$SOURCE_ID\" \"\$RUN_ID\" release-files" \
  "record-checksums packs the binary, the licences of the crates, the toolchain's texts and the JAR, in the checkout whose licence files go into the archive"
job_of_workflow "$ci_workflow" crate-licences > "$SANDBOX/ci-job"
assert_equal "$(grep -E '^        run: ' "$SANDBOX/ci-job")" \
  "        run: scripts/ci/install-cargo-about.sh \"\$RUNNER_TEMP/cargo-about\"
        run: scripts/release/write-crate-licences.sh \"\$RUNNER_TEMP/cargo-about/cargo-about\" \"\$RUNNER_TEMP/crate-licences/THIRD-PARTY-LICENSES.txt\"" \
  "the crate-licences job of ci.yml runs the two scripts the release build runs, and nothing else"
EXPECTED_STEP_CONDITIONS="" assert_no_step_is_softened "$SANDBOX/ci-job" "crate-licences of ci.yml"
assert_equal "$(grep '^    if: ' "$SANDBOX/ci-job")" "    if: github.event_name != 'schedule'" \
  "the job runs on every pull request and push to main"

echo
if [[ "$failures" -eq 0 ]]; then
  echo "All checks passed."
  exit 0
else
  echo "$failures check(s) failed."
  exit 1
fi
