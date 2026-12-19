#!/usr/bin/env bash
# The names set here are read by the scripts that source this file.
# shellcheck disable=SC2034
#
# common.sh: what the scripts in scripts/release/ share. Sourced, never run.
# Those scripts are the steps of .github/workflows/prepare-release.yml, which
# builds the files of a release in the release pull request and commits
# their checksums, and of .github/workflows/release-please.yml, which says
# on the pull request whether those checksums still hold and, after the
# merge, publishes exactly those files. RELEASING.md describes the procedure
# they implement.

RELEASE_SCRIPTS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
readonly RELEASE_SCRIPTS_DIR

# shellcheck source=scripts/release-checksums.sh
source "${RELEASE_SCRIPTS_DIR}/../release-checksums.sh"

readonly RELEASE_PR_LABEL='autorelease: pending'
readonly RELEASE_PR_AUTHOR='github-actions[bot]'
readonly RELEASE_PR_BRANCH_REGEX='^release-please--[A-Za-z0-9._-]+$'
readonly RELEASE_STATUS_CONTEXT='release-checksums'
readonly ADVISORY_RECORD_CONTEXT='release-advisories'
readonly PREPARE_WORKFLOW_PATH='.github/workflows/prepare-release.yml'
readonly PREPARE_WORKFLOW_EVENT='workflow_dispatch'
readonly PREPARE_WORKFLOW_NAME='Prepare release'
readonly RELEASE_PR_FILES=('CHANGELOG.md' 'Cargo.lock' 'Cargo.toml' 'release-checksums.txt')
# The files a source id covers, and a build tree holds: every tracked file
# but release-checksums.txt in the repository root.
readonly SOURCE_FILES_PATHSPEC=":(top,exclude)${RELEASE_CHECKSUMS_FILE_NAME}"
readonly REGULAR_FILE_MODE='100644'
readonly COMMIT_SHA_REGEX='^[0-9a-f]{40}$'
readonly BINARY_NAME='pg-migration-lint'
# The archive's members, in the order they are packed. The Action extracts
# the binary by this name (scripts/download-binary.sh), and the documented
# install by hand does too, so the binary stays a top-level member.
readonly PROJECT_LICENCE_FILES=('LICENSE-APACHE' 'LICENSE-MIT')
readonly CRATE_LICENCES_NAME='THIRD-PARTY-LICENSES.txt'
# The directory of the repository with the licence texts of the C code that
# is linked into the binary, and the file in it that lists them.
# pack-release-files.sh appends the texts to the CRATE_LICENCES_NAME member.
readonly LINKED_IN_LICENCES_DIR='linked-in-licences'
readonly LINKED_IN_LICENCES_INDEX='INDEX'
readonly LINKED_IN_LICENCES_ENTRY_REGEX='^([0-9a-f]{64})  ([A-Za-z0-9][A-Za-z0-9._-]*)  ([^[:space:]].*)$'
readonly LICENCE_SECTION_RULE='--------------------------------------------------------------------------------'
readonly ARCHIVE_MEMBERS=("$BINARY_NAME" "${PROJECT_LICENCE_FILES[@]}" "$CRATE_LICENCES_NAME")
readonly BINARY_MEMBER_MODE='-rwxr-xr-x'
readonly TEXT_MEMBER_MODE='-rw-r--r--'
readonly MEMBER_OWNER_AND_GROUP='0/0'

# What to do after a failure that trying again may cure, in a script that
# both workflows run. A run of the workflow that prepares a release is never
# re-run: a full re-run deletes the files it built, and every re-run is
# refused (refuse-rerun.sh).
readonly TRY_AGAIN="Try again: start a new '${PREPARE_WORKFLOW_NAME}' run, never a re-run of one; a 'Release Please' run can be re-run."
readonly START_ANEW="Start a new '${PREPARE_WORKFLOW_NAME}' run; do not re-run this one: a re-run is refused, and 'Re-run all jobs' deletes what the run has built."

# How a maintainer runs the publish jobs again for the given tag. "Re-run all
# jobs" is no way: release-please then finds the release made already and
# reports none, so the publish jobs are skipped.
publish_again() {
  printf "use 'Re-run failed jobs' on this workflow run, or start the Release Please workflow by hand on the base branch with the tag %s ('Re-run all jobs' publishes nothing)" "$1"
}

# Prints an error annotation on one line and fails.
fail() {
  local message="$*"

  printf '::error::%s\n' "${message//$'\n'/ }" >&2
  exit 1
}

# Posts one commit status. Needs REPO and a token with statuses: write;
# RUN_URL, when set, is linked from the status.
post_commit_status() {
  local context="$1" commit_sha="$2" state="$3" description="$4"

  jq -n --arg state "$state" --arg context "$context" \
    --arg description "${description:0:140}" --arg target_url "${RUN_URL:-}" \
    '{state: $state, context: $context, description: $description}
     + (if $target_url == "" then {} else {target_url: $target_url} end)' \
    | gh api --method POST "repos/${REPO}/statuses/${commit_sha}" --input - --silent
}

# Prints what the advisory record of the given commit says: the state of its
# newest `release-advisories` status (`success`, `failure`, `error` or
# `pending`), or `missing` when the commit has none. Only that one commit is
# asked, so a record on any other commit is never read as this one's. Fails
# when the API cannot be asked or answers with anything else. Needs REPO and
# a token with statuses: read.
advisory_record_of() {
  local commit_sha="$1" states

  states="$(gh api --paginate "repos/${REPO}/commits/${commit_sha}/status?per_page=100" \
    --jq ".statuses[] | select(.context == \"${ADVISORY_RECORD_CONTEXT}\") | .state")" || return 1
  case "$states" in
    '') echo missing ;;
    success | failure | error | pending) printf '%s\n' "$states" ;;
    *) return 1 ;;
  esac
}

# Appends `name=value` to $GITHUB_OUTPUT and repeats it in the log.
write_output() {
  : "${GITHUB_OUTPUT:?GITHUB_OUTPUT is required (normally set by the GitHub Actions runner)}"
  printf '%s=%s\n' "$1" "$2" >> "$GITHUB_OUTPUT"
  printf 'output %s=%s\n' "$1" "$2"
}

# Prints the source id of the git index in effect (the work tree's, or the
# one GIT_INDEX_FILE names): the SHA-256 of its listing of every file but
# release-checksums.txt, with modes and content hashes. Fails, with the
# reason on stderr, when the index tracks release-checksums.txt as anything
# but one regular file: a directory of that name would hide its files from
# the id.
source_id_of_index() {
  local checksums_entries listing_hash

  checksums_entries="$(git ls-files --stage -- ":(top)${RELEASE_CHECKSUMS_FILE_NAME}")" || return 1
  if [[ -n "$checksums_entries" && "$checksums_entries" != "${REGULAR_FILE_MODE} "*$'\t'"${RELEASE_CHECKSUMS_FILE_NAME}" ]]; then
    echo "${RELEASE_CHECKSUMS_FILE_NAME} is tracked as something other than one regular file, so the tree has no source id." >&2
    return 1
  fi
  listing_hash="$(git ls-files --stage -z -- "$SOURCE_FILES_PATHSPEC" | sha256sum)" || return 1
  [[ "${listing_hash%% *}" =~ $RELEASE_CHECKSUMS_HASH_REGEX ]] || return 1
  printf '%s\n' "${listing_hash%% *}"
}

# Prints the top-level entries of the given commit's or tree's tree, whatever
# directory of the repository is given, the files in
# RELEASE_PR_FILES aside. Only a regular file of such a name is left out: a
# directory named like one stays, and with it every file in it.
tree_outside_release_pr_files() {
  local repository_dir="$1" commit="$2" entries entry release_pr_file left_out

  entries="$(git -C "$repository_dir" ls-tree --full-tree "$commit" 2>/dev/null)" || return 1
  while IFS= read -r entry; do
    left_out=false
    for release_pr_file in "${RELEASE_PR_FILES[@]}"; do
      [[ "$entry" == "${REGULAR_FILE_MODE} blob "*$'\t'"${release_pr_file}" ]] && left_out=true
    done
    [[ "$left_out" == true ]] || printf '%s\n' "$entry"
  done <<<"$entries"
}

# Succeeds when the two commits of the repository in the given directory
# hold the same files with the same contents and modes, the files in
# RELEASE_PR_FILES aside.
same_tree_outside_release_pr_files() {
  local repository_dir="$1" commit="$2" other_commit="$3" tree other_tree

  tree="$(tree_outside_release_pr_files "$repository_dir" "$commit")" || return 1
  other_tree="$(tree_outside_release_pr_files "$repository_dir" "$other_commit")" || return 1
  [[ "$tree" == "$other_tree" ]]
}

# Prints the number of the one line of the given Cargo.toml that holds the
# version of its [package] table, or nothing when there is not exactly one.
package_version_line_of_cargo_toml() {
  awk '/^\[/ { in_package = ($0 == "[package]") }
    in_package && /^version = "/ { lines++; line = NR }
    END { if (lines == 1) print line }' "$1"
}

# The same for the entry of the package in a Cargo.lock.
package_version_line_of_cargo_lock() {
  awk -v name_line="name = \"${BINARY_NAME}\"" '
    before_previous == "[[package]]" && previous == name_line && /^version = "/ { lines++; line = NR }
    { before_previous = previous; previous = $0 }
    END { if (lines == 1) print line }' "$1"
}

# Prints where the second file first differs from the first one.
first_difference() {
  LC_ALL=C awk '
    NR == FNR { expected[NR] = $0; expected_lines = NR; next }
    FNR > expected_lines || $0 != expected[FNR] { print "line " FNR; found = 1; exit }
    END { if (!found) print (FNR < expected_lines ? "line " FNR + 1 : "the end of its last line") }' "$1" "$2"
}

# Succeeds when Cargo.toml or Cargo.lock (CARGO_FILE) is in the tree OTHER
# what it is in the commit BASE with one line changed: the version of the
# package, which is `version = "X.Y.Z"` in both. Sets PACKAGE_VERSION to the
# version in OTHER. Otherwise sets CARGO_FILE_ERROR to a sentence that names
# the two by OTHER_WHERE ("on the release pull request's branch") and
# BASE_WHERE ("on the base branch (<commit>)"). Cargo.toml and Cargo.lock
# decide what a build runs, and this is all a release changes in them.
# Run inside the repository; SCRATCH_DIR is a directory to write to.
only_the_package_version_differs() {
  local cargo_file="$1" base_commit="$2" other_tree="$3" base_where="$4" other_where="$5" scratch_dir="$6"
  local in_base="${scratch_dir}/${cargo_file}.base" in_other="${scratch_dir}/${cargo_file}.other"
  local expected_in_other="${scratch_dir}/${cargo_file}.expected" version_line version_text

  if ! git cat-file blob "${base_commit}:${cargo_file}" > "$in_base" 2>/dev/null; then
    CARGO_FILE_ERROR="${cargo_file} is not a file ${base_where}."
    return 1
  fi
  if ! git cat-file blob "${other_tree}:${cargo_file}" > "$in_other" 2>/dev/null; then
    CARGO_FILE_ERROR="${cargo_file} is not a file ${other_where}."
    return 1
  fi
  if [[ "$cargo_file" == Cargo.toml ]]; then
    version_line="$(package_version_line_of_cargo_toml "$in_base")"
  else
    version_line="$(package_version_line_of_cargo_lock "$in_base")"
  fi
  if [[ ! "$version_line" =~ ^[0-9]+$ ]]; then
    CARGO_FILE_ERROR="${cargo_file} ${base_where} does not have exactly one version line of the ${BINARY_NAME} package, so a release's change to it cannot be checked."
    return 1
  fi

  version_text="$(LC_ALL=C sed -n "${version_line}p" "$in_other" 2>/dev/null)"
  PACKAGE_VERSION=""
  if [[ "$version_text" =~ ^version\ =\ \"([0-9.]+)\"$ ]]; then
    PACKAGE_VERSION="${BASH_REMATCH[1]}"
  fi
  if [[ ! "$PACKAGE_VERSION" =~ $RELEASE_CHECKSUMS_VERSION_REGEX ]]; then
    CARGO_FILE_ERROR="Line ${version_line} of ${cargo_file} ${other_where}, where the base branch has the version of the ${BINARY_NAME} package, is not 'version = \"X.Y.Z\"'."
    return 1
  fi
  LC_ALL=C sed "${version_line}s/.*/version = \"${PACKAGE_VERSION}\"/" "$in_base" > "$expected_in_other"
  if ! cmp -s -- "$expected_in_other" "$in_other"; then
    CARGO_FILE_ERROR="${cargo_file} ${other_where} differs from the base branch's in $(first_difference "$expected_in_other" "$in_other"), which is not the version of the ${BINARY_NAME} package (line ${version_line}): a release changes no other line."
    return 1
  fi
}

# Fails unless MERGED_TREE, the tree that merging the release pull request
# (head HEAD_SHA) into the current commit gives, is the current commit's
# tree with nothing changed but the files in RELEASE_PR_FILES, and in
# Cargo.toml and Cargo.lock nothing but the package's version, the same in
# both. This is checked on the very tree the release files are built from,
# whatever the history of the pull request's branch made the merge do.
# Run inside the repository; SCRATCH_DIR is a directory to write to.
require_base_tree_with_only_a_release_changed() {
  local merged_tree="$1" head_sha="$2" scratch_dir="$3" base_commit version_in_cargo_toml
  local not_built="No release files were built. Look at the commits of the pull request's branch before anything else, and do not merge the pull request."
  local merged_where="in the tree that merging the release pull request gives"

  base_commit="$(git rev-parse HEAD)" || fail "Could not read the commit of the base branch."
  if ! same_tree_outside_release_pr_files . "$base_commit" "$merged_tree"; then
    fail "Merging the release pull request (head ${head_sha}) into ${base_commit} gives a tree that differs from that commit's in more than ${RELEASE_PR_FILES[*]}: the history of the pull request's branch makes the merge add, change or drop other files. ${not_built}"
  fi
  only_the_package_version_differs Cargo.toml "$base_commit" "$merged_tree" "on the base branch (${base_commit})" "$merged_where" "$scratch_dir" \
    || fail "${CARGO_FILE_ERROR} (head ${head_sha}). ${not_built}"
  version_in_cargo_toml="$PACKAGE_VERSION"
  only_the_package_version_differs Cargo.lock "$base_commit" "$merged_tree" "on the base branch (${base_commit})" "$merged_where" "$scratch_dir" \
    || fail "${CARGO_FILE_ERROR} (head ${head_sha}). ${not_built}"
  [[ "$PACKAGE_VERSION" == "$version_in_cargo_toml" ]] \
    || fail "In the tree that merging the release pull request gives, Cargo.toml has the version ${version_in_cargo_toml} and Cargo.lock ${PACKAGE_VERSION} (head ${head_sha}). ${not_built}"
}

# Says whether the release files artifact of the given name can be taken from
# the workflow run of the given id, the run a release-checksums.txt names.
# HISTORY_DIR is a git work tree whose HEAD the files are for: the base
# branch's commit they would be merged into, or the release's own commit.
# Prints one word:
#
#   found          the run has the artifact and it has not expired.
#   untrusted-run  the run is not one that builds release files. Such a run
#                  is of this repository's own code (not a fork's) and of the
#                  workflow file that prepares a release, was started by
#                  hand, on a ref named like the base branch, and ran at a
#                  commit that is in the history of HISTORY_DIR's HEAD and
#                  has the same tree as that HEAD outside the files a
#                  release pull request changes.
#                  A run executes the workflow file and the scripts of its
#                  own commit, and the run's branch name says nothing about
#                  that commit: a tag named like the base branch has the
#                  same name. The history condition keeps out commits that
#                  never were on the base branch. The tree condition keeps
#                  out commits that were, but with other workflows or
#                  scripts than HEAD has: an older state of the branch, or
#                  one commit of a rebase-merged pull request whose next
#                  commit took the change back. The run that really built
#                  the files meets both: it ran at the base branch's head,
#                  and merging the release pull request, which changes only
#                  those files, gave HEAD.
#   missing        there is no such run any more, or it has no such artifact
#                  that can still be downloaded.
#
# Fails when the API cannot be asked. The artifact is looked for in that one
# run and nowhere else, so an artifact of the same name from any other run
# is never taken.
state_of_release_files_artifact() {
  local repo="$1" base_branch="$2" run_id="$3" artifact_name="$4" history_dir="$5"
  local run run_commit usable_artifacts

  if ! run="$(gh api "repos/${repo}/actions/runs/${run_id}" 2>&1)"; then
    if [[ "$run" == *"HTTP 404"* ]]; then
      echo missing
      return 0
    fi
    printf '%s\n' "$run" >&2
    return 1
  fi
  if ! jq -e --arg repo "$repo" --arg branch "$base_branch" \
    --arg path "$PREPARE_WORKFLOW_PATH" --arg event "$PREPARE_WORKFLOW_EVENT" '
    .repository.full_name == $repo and .head_repository.full_name == $repo
    and .path == $path and .event == $event and .head_branch == $branch' <<<"$run" >/dev/null; then
    echo untrusted-run
    return 0
  fi
  run_commit="$(jq -r '.head_sha // empty' <<<"$run")"
  if [[ ! "$run_commit" =~ $COMMIT_SHA_REGEX ]] \
    || ! git -C "$history_dir" merge-base --is-ancestor "$run_commit" HEAD 2>/dev/null \
    || ! same_tree_outside_release_pr_files "$history_dir" "$run_commit" HEAD; then
    echo untrusted-run
    return 0
  fi

  usable_artifacts="$(gh api --paginate "repos/${repo}/actions/runs/${run_id}/artifacts?per_page=100" \
    --jq '.artifacts[] | select(.expired | not) | .name')" || return 1
  if grep -Fxq -- "$artifact_name" <<<"$usable_artifacts"; then
    echo found
  else
    echo missing
  fi
}

# Checks that the given archive is one a release publishes: its members are
# exactly ARCHIVE_MEMBERS, in that order and each once, every one a regular
# file that is not empty, the binary executable and the others not, all with
# the owner and group 0 that pack-release-files.sh gives them, and each of
# PROJECT_LICENCE_FILES byte for byte the file of that name in
# LICENCE_DIR. Fails with the reason in ARCHIVE_MEMBERS_ERROR. Prints
# nothing.
#
# main's scripts publish a tag again, also one made before a change here
# (RELEASING.md), so a later change to the members has to keep accepting the
# archive of every release already prepared.
archive_holds_the_release_members() {
  local archive="$1" licence_dir="$2" listing expected_listing mode owner_and_group size member member_number=0
  local expected_mode licence
  local LC_ALL=C

  ARCHIVE_MEMBERS_ERROR=""
  expected_listing="$(printf '%s\n' "${ARCHIVE_MEMBERS[@]}")"
  if ! listing="$(tar -tzf "$archive" 2>/dev/null)"; then
    ARCHIVE_MEMBERS_ERROR="tar cannot list its members"
    return 1
  fi
  if [[ "$listing" != "$expected_listing" ]]; then
    ARCHIVE_MEMBERS_ERROR="its members are '${listing//$'\n'/ }', not '${ARCHIVE_MEMBERS[*]}'"
    return 1
  fi
  while read -r mode owner_and_group size _; do
    member="${ARCHIVE_MEMBERS[member_number]}"
    member_number=$((member_number + 1))
    expected_mode="$TEXT_MEMBER_MODE"
    [[ "$member" == "$BINARY_NAME" ]] && expected_mode="$BINARY_MEMBER_MODE"
    if [[ "$mode" != "$expected_mode" ]]; then
      ARCHIVE_MEMBERS_ERROR="its member ${member} has the type and mode ${mode}, not ${expected_mode}"
      return 1
    fi
    if [[ "$owner_and_group" != "$MEMBER_OWNER_AND_GROUP" ]]; then
      ARCHIVE_MEMBERS_ERROR="its member ${member} has the owner and group ${owner_and_group}, not ${MEMBER_OWNER_AND_GROUP}"
      return 1
    fi
    if [[ ! "$size" =~ ^[1-9][0-9]*$ ]]; then
      ARCHIVE_MEMBERS_ERROR="its member ${member} is empty"
      return 1
    fi
  done < <(tar --numeric-owner -tvzf "$archive" 2>/dev/null)
  if [[ "$member_number" -ne "${#ARCHIVE_MEMBERS[@]}" ]]; then
    ARCHIVE_MEMBERS_ERROR="tar gives the type, mode and size of ${member_number} of its ${#ARCHIVE_MEMBERS[@]} members"
    return 1
  fi
  for licence in "${PROJECT_LICENCE_FILES[@]}"; do
    if [[ ! -f "$licence_dir/$licence" || -L "$licence_dir/$licence" ]]; then
      ARCHIVE_MEMBERS_ERROR="there is no ${licence} to compare its member ${licence} with"
      return 1
    fi
    if ! tar -xzOf "$archive" "$licence" 2>/dev/null | cmp -s - "$licence_dir/$licence"; then
      ARCHIVE_MEMBERS_ERROR="its member ${licence} is not the repository's ${licence}"
      return 1
    fi
  done
}

# Writes to OUT_FILE, which it replaces, the licence texts of the C code
# that is linked into the binary: every text the index of LICENCES_DIR
# lists, in that order, each under the heading the index gives it. The index
# has one line for each text, `SHA-256  FILE  HEADING`, and lines that are
# empty or start with `#`, which are skipped.
#
# Fails, with the reason in LINKED_IN_LICENCES_ERROR, when LICENCES_DIR is a
# symbolic link, with or without a slash at its end, there is no index, the
# index holds a NUL byte, a line of it ends in a carriage return or is not
# such an entry, a heading ends in white space, it lists no text, one twice
# or itself, a text is missing, empty, no regular file, does not have the
# SHA-256 of its entry or holds a NUL byte, a text cannot be read or
# written to OUT_FILE in full, or the directory holds a file the index does
# not list. So a text that is dropped, cut short or edited fails the pack: a
# release is never packed without the texts the index names. Prints nothing
# of its own: what the tools it runs write to stderr comes through.
#
# The check runs in a subshell that resets the glob and match options,
# GLOBIGNORE, LC_ALL and IFS, so that no glob, case or locale setting of the
# caller hides a file the index does not list, and the caller keeps its own.
linked_in_licences_are_written() {
  LINKED_IN_LICENCES_ERROR="$(fault_of_linked_in_licences "$@")"
}

# Fails with the reason on stdout. set -e is off in a function that is called
# on the left of `||`, as this one is, so every command in it that can fail
# is checked where it stands.
fault_of_linked_in_licences() (
  licences_dir="$1"
  out_file="$2"
  line_number=0
  listed_files=()

  set +f -o pipefail
  shopt -u failglob nullglob dotglob nocaseglob nocasematch
  unset GLOBIGNORE
  LC_ALL=C
  IFS=$' \t\n'

  # `[[ -L dir/ ]]` follows the link and is false.
  while [[ "$licences_dir" == ?*/ ]]; do
    licences_dir="${licences_dir%/}"
  done
  if [[ -L "$licences_dir" ]]; then
    printf '%s' "${licences_dir} is a symbolic link"
    return 1
  fi
  index="$licences_dir/$LINKED_IN_LICENCES_INDEX"
  if [[ ! -f "$index" || -L "$index" ]]; then
    printf '%s' "there is no ${index}, the list of the texts"
    return 1
  fi
  # `read` drops a NUL byte without a word, so a line with one would be
  # read as another line than the file has.
  if ! nul_bytes="$(count_of_nul_bytes "$index")"; then
    printf '%s' "${index} cannot be read"
    return 1
  fi
  if [[ "$nul_bytes" -ne 0 ]]; then
    printf '%s' "${index} holds a NUL byte"
    return 1
  fi
  if ! cat > "$out_file" <<'HEADING'

Licences of the C code linked into the pg-migration-lint binary
===============================================================

The binary also holds C code: libpg_query, the C library in the pg_query crate,
with the PostgreSQL, upb, utf8_range and xxHash code in it, and musl libc. The
licence files of libpg_query, PostgreSQL, upb, utf8_range and musl libc follow,
each a copy of the file its source ships, and the notice at the top of xxHash's
xxhash.h. The notices of the Rust standard library are not in this file.
HEADING
  then
    printf '%s' "${out_file} cannot be written"
    return 1
  fi
  while IFS= read -r entry || [[ -n "$entry" ]]; do
    line_number=$((line_number + 1))
    if [[ "$entry" == *$'\r' ]]; then
      printf '%s' "line ${line_number} of ${index} ends in a carriage return. The index has Unix line endings"
      return 1
    fi
    if [[ -z "$entry" || "$entry" == '#'* ]]; then
      continue
    fi
    if [[ ! "$entry" =~ $LINKED_IN_LICENCES_ENTRY_REGEX ]]; then
      printf '%s' "line ${line_number} of ${index} is not 'SHA-256  FILE  HEADING', with two spaces between the parts"
      return 1
    fi
    recorded_hash="${BASH_REMATCH[1]}"
    file="${BASH_REMATCH[2]}"
    heading="${BASH_REMATCH[3]}"
    if [[ "$heading" == *[[:space:]] ]]; then
      printf '%s' "the heading in line ${line_number} of ${index} ends in white space"
      return 1
    fi
    for listed_file in "${listed_files[@]}"; do
      if [[ "$listed_file" == "$file" ]]; then
        printf '%s' "${index} lists ${file} twice (line ${line_number})"
        return 1
      fi
    done
    if [[ "$file" == "$LINKED_IN_LICENCES_INDEX" ]]; then
      printf '%s' "line ${line_number} of ${index} lists the index itself"
      return 1
    fi
    listed_files+=("$file")
    text="$licences_dir/$file"
    if [[ ! -f "$text" || -L "$text" || ! -s "$text" ]]; then
      printf '%s' "the text ${text} (${heading}) is missing, empty or not a regular file"
      return 1
    fi
    if ! actual_hash="$(sha256_of_file "$text")"; then
      printf '%s' "the SHA-256 of the text ${text} cannot be computed"
      return 1
    fi
    if [[ "$actual_hash" != "$recorded_hash" ]]; then
      printf '%s' "the text ${text} (${heading}) has the SHA-256 ${actual_hash}, but line ${line_number} of ${index} records ${recorded_hash}: the text is not the one that was copied from its source"
      return 1
    fi
    if ! nul_bytes="$(count_of_nul_bytes "$text")"; then
      printf '%s' "the text ${text} cannot be read"
      return 1
    fi
    if [[ "$nul_bytes" -ne 0 ]]; then
      printf '%s' "the text ${text} (${heading}) holds a NUL byte"
      return 1
    fi
    # With no NUL byte in the text, the substitution is empty only when the
    # last byte is a newline.
    if ! last_byte="$(tail -c 1 -- "$text")"; then
      printf '%s' "the text ${text} cannot be read"
      return 1
    fi
    if ! printf '\n%s\n%s\n%s\n\n' "$LICENCE_SECTION_RULE" "$heading" "$LICENCE_SECTION_RULE" >> "$out_file" \
      || ! cat -- "$text" >> "$out_file" \
      || { [[ -n "$last_byte" ]] && ! printf '\n' >> "$out_file"; }; then
      printf '%s' "the text ${text} cannot be written to ${out_file}"
      return 1
    fi
  done < "$index"
  if [[ "${#listed_files[@]}" -eq 0 ]]; then
    printf '%s' "${index} lists no text"
    return 1
  fi
  # A glob gives each name whole. A listing read line by line gives a name
  # with a newline in it as two.
  for path_in_dir in "$licences_dir"/* "$licences_dir"/.[!.]* "$licences_dir"/..?*; do
    if [[ ! -e "$path_in_dir" && ! -L "$path_in_dir" ]]; then
      continue
    fi
    file_in_dir="${path_in_dir#"$licences_dir"/}"
    if [[ "$file_in_dir" == *[!A-Za-z0-9._-]* ]]; then
      printf '%s' "${licences_dir} holds a file named ${file_in_dir@Q}, which is no name ${index} can list"
      return 1
    fi
    is_listed=false
    for listed_file in "$LINKED_IN_LICENCES_INDEX" "${listed_files[@]}"; do
      if [[ "$listed_file" == "$file_in_dir" ]]; then
        is_listed=true
      fi
    done
    if [[ "$is_listed" == false ]]; then
      printf '%s' "${licences_dir} holds ${file_in_dir}, which ${index} does not list"
      return 1
    fi
  done
)

# Needs pipefail, which makes a file that cannot be read a failure.
count_of_nul_bytes() {
  tr -cd '\000' < "$1" | wc -c
}
