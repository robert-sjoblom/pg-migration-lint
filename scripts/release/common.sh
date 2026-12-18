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
# The page of the Rust toolchain with the copyright notices of the standard
# library and of the crates it is built from, as the archive names it.
readonly STD_NOTICES_NAME='THIRD-PARTY-LICENSES-RUST-STD.html'
readonly ARCHIVE_MEMBERS=("$BINARY_NAME" "${PROJECT_LICENCE_FILES[@]}" "$CRATE_LICENCES_NAME" "$STD_NOTICES_NAME")
# The directory of the repository with the licence texts of the C code that
# is linked into the binary, and the file in it that lists them.
# pack-release-files.sh appends the texts to the CRATE_LICENCES_NAME member.
readonly LINKED_IN_LICENCES_DIR='linked-in-licences'
readonly LINKED_IN_LICENCES_INDEX='INDEX'
readonly LINKED_IN_LICENCES_ENTRY_REGEX='^([0-9a-f]{64})  ([A-Za-z0-9][A-Za-z0-9._-]*)  ([^[:space:]].*)$'
# The text of musl libc in that directory. Its heading in the index starts
# with `musl libc X.Y.Z,`, the version the text is the COPYRIGHT of.
readonly MUSL_LICENCE_FILE='musl-COPYRIGHT'
readonly MUSL_HEADING_REGEX='^musl libc ([0-9]+\.[0-9]+\.[0-9]+),'
readonly MUSL_VERSION_REGEX='^[0-9]+\.[0-9]+\.[0-9]+$'
readonly LICENCE_SECTION_RULE='--------------------------------------------------------------------------------'
# What collect-toolchain-licences.sh writes in the build job and
# pack-release-files.sh reads: the names in the directory that goes from the
# one to the other. STD_NOTICES_PAGE and STD_LICENCES_DIR are also the names
# under share/doc/rust/ of the toolchain, where the rustc component of
# rustup puts them.
readonly TOOLCHAIN_DOC_DIR='share/doc/rust'
readonly STD_NOTICES_PAGE='COPYRIGHT-library.html'
readonly STD_LICENCES_DIR='licenses'
readonly RUSTC_VERSION_FILE='rustc-version.txt'
readonly MUSL_VERSION_FILE='musl-version.txt'
# The first line of `rustc --version --verbose` of a stable toolchain.
readonly RUSTC_VERSION_LINE_REGEX='^rustc ([0-9]+\.[0-9]+\.[0-9]+) \([0-9a-f]+ [0-9]{4}-[0-9]{2}-[0-9]{2}\)$'
readonly SPDX_LICENCE_ID_REGEX='^[A-Za-z0-9][A-Za-z0-9.+-]*$'
# The line of COPYRIGHT-library.html at which the part about the standard
# library's own files ends and the crates begin. The crates have their
# licence texts in the page; the files before this line name theirs by SPDX
# id, and the texts are in STD_LICENCES_DIR.
readonly STD_NOTICES_END_OF_OWN_FILES='id="out-of-tree-dependencies"'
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
# archive of every release already prepared. STD_NOTICES_NAME became a
# member before any release with licence files was prepared, so there is no
# archive without it to accept.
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

# Appends to OUT_FILE the section of one licence text: the heading between
# two rules, then the text, with a newline after it when it ends without one.
licence_section_is_appended() {
  local heading="$1" text="$2" out_file="$3"

  {
    printf '\n%s\n%s\n%s\n\n' "$LICENCE_SECTION_RULE" "$heading" "$LICENCE_SECTION_RULE"
    cat -- "$text"
    if [[ -n "$(tail -c 1 -- "$text")" ]]; then
      printf '\n'
    fi
  } >> "$out_file"
}

# Writes to OUT_FILE, which it replaces, the licence texts of the C code
# that is linked into the binary: every text the index of LICENCES_DIR
# lists, in that order, each under the heading the index gives it. The index
# has one line for each text, `SHA-256  FILE  HEADING`, and lines that are
# empty or start with `#`, which are skipped.
#
# Fails, with the reason in LINKED_IN_LICENCES_ERROR, when there is no
# index, a line of it is not such an entry, it lists no text, one twice or
# itself, a text is missing, empty, no regular file or does not have the
# SHA-256 of its entry, or the directory holds a file the index does not
# list. So a text that is dropped, cut short or edited fails the pack: a
# release is never packed without the texts the index names. Prints nothing.
linked_in_licences_are_written() {
  local licences_dir="$1" out_file="$2" index entry line_number=0 recorded_hash file heading text actual_hash
  local listed_files=() listed_file file_in_dir is_listed
  local LC_ALL=C

  LINKED_IN_LICENCES_ERROR=""
  index="$licences_dir/$LINKED_IN_LICENCES_INDEX"
  if [[ ! -f "$index" || -L "$index" ]]; then
    LINKED_IN_LICENCES_ERROR="there is no ${index}, the list of the texts"
    return 1
  fi
  if ! cat > "$out_file" <<'HEADING'

Licences of what else is linked into the pg-migration-lint binary
=================================================================

The binary also holds libpg_query, the C library in the pg_query crate, with
the PostgreSQL sources and the other code that library brings along, musl
libc and the Rust standard library. Their licence texts and notices follow.
Each is a copy of the file its source ships.
HEADING
  then
    LINKED_IN_LICENCES_ERROR="${out_file} cannot be written"
    return 1
  fi
  while IFS= read -r entry || [[ -n "$entry" ]]; do
    line_number=$((line_number + 1))
    if [[ -z "$entry" || "$entry" == '#'* ]]; then
      continue
    fi
    if [[ ! "$entry" =~ $LINKED_IN_LICENCES_ENTRY_REGEX ]]; then
      LINKED_IN_LICENCES_ERROR="line ${line_number} of ${index} is not 'SHA-256  FILE  HEADING', with two spaces between the parts"
      return 1
    fi
    recorded_hash="${BASH_REMATCH[1]}"
    file="${BASH_REMATCH[2]}"
    heading="${BASH_REMATCH[3]}"
    for listed_file in "${listed_files[@]}"; do
      if [[ "$listed_file" == "$file" ]]; then
        LINKED_IN_LICENCES_ERROR="${index} lists ${file} twice (line ${line_number})"
        return 1
      fi
    done
    if [[ "$file" == "$LINKED_IN_LICENCES_INDEX" ]]; then
      LINKED_IN_LICENCES_ERROR="line ${line_number} of ${index} lists the index itself"
      return 1
    fi
    listed_files+=("$file")
    text="$licences_dir/$file"
    if [[ ! -f "$text" || -L "$text" || ! -s "$text" ]]; then
      LINKED_IN_LICENCES_ERROR="the text ${text} (${heading}) is missing, empty or not a regular file"
      return 1
    fi
    if ! actual_hash="$(sha256_of_file "$text")"; then
      LINKED_IN_LICENCES_ERROR="the SHA-256 of the text ${text} cannot be computed"
      return 1
    fi
    if [[ "$actual_hash" != "$recorded_hash" ]]; then
      LINKED_IN_LICENCES_ERROR="the text ${text} (${heading}) has the SHA-256 ${actual_hash}, but line ${line_number} of ${index} records ${recorded_hash}: the text is not the one that was copied from its source"
      return 1
    fi
    if ! licence_section_is_appended "$heading" "$text" "$out_file"; then
      LINKED_IN_LICENCES_ERROR="the text ${text} cannot be written to ${out_file}"
      return 1
    fi
  done < "$index"
  if [[ "${#listed_files[@]}" -eq 0 ]]; then
    LINKED_IN_LICENCES_ERROR="${index} lists no text"
    return 1
  fi
  while IFS= read -r file_in_dir; do
    is_listed=false
    for listed_file in "$LINKED_IN_LICENCES_INDEX" "${listed_files[@]}"; do
      if [[ "$listed_file" == "$file_in_dir" ]]; then
        is_listed=true
      fi
    done
    if [[ "$is_listed" == false ]]; then
      LINKED_IN_LICENCES_ERROR="${licences_dir} holds ${file_in_dir}, which ${index} does not list"
      return 1
    fi
  done < <(ls -A -- "$licences_dir")
}

# Reads the musl version that the text MUSL_LICENCE_FILE of LICENCES_DIR is
# the COPYRIGHT of into CHECKED_IN_MUSL_VERSION: the one its heading in the
# index starts with. Fails, with the reason in CHECKED_IN_MUSL_VERSION_ERROR,
# when the index has no such entry or its heading names no version.
checked_in_musl_version_is_read() {
  local index="$1/$LINKED_IN_LICENCES_INDEX" entry
  local LC_ALL=C

  CHECKED_IN_MUSL_VERSION=""
  CHECKED_IN_MUSL_VERSION_ERROR=""
  while IFS= read -r entry || [[ -n "$entry" ]]; do
    if [[ "$entry" =~ $LINKED_IN_LICENCES_ENTRY_REGEX && "${BASH_REMATCH[2]}" == "$MUSL_LICENCE_FILE" ]]; then
      if [[ "${BASH_REMATCH[3]}" =~ $MUSL_HEADING_REGEX ]]; then
        CHECKED_IN_MUSL_VERSION="${BASH_REMATCH[1]}"
        return 0
      fi
      CHECKED_IN_MUSL_VERSION_ERROR="the heading of ${MUSL_LICENCE_FILE} in ${index} does not start with 'musl libc X.Y.Z,', the version the text is for"
      return 1
    fi
  done < "$index"
  CHECKED_IN_MUSL_VERSION_ERROR="${index} lists no ${MUSL_LICENCE_FILE}"
  return 1
}

# Reads the version of the musl libc in LIBC_ARCHIVE, a libc.a, into
# MUSL_VERSION. musl keeps it as a string in the object version.lo
# (src/internal/version.c), and that object holds no other line that is
# only a version. Fails, with the reason in MUSL_VERSION_ERROR, when it is
# not exactly one X.Y.Z. Needs `ar` and `strings`.
musl_version_is_read() {
  local libc_archive="$1" versions
  local LC_ALL=C

  MUSL_VERSION=""
  MUSL_VERSION_ERROR=""
  if [[ ! -f "$libc_archive" || -L "$libc_archive" || ! -s "$libc_archive" ]]; then
    MUSL_VERSION_ERROR="${libc_archive} is missing, empty or not a regular file"
    return 1
  fi
  versions="$(set -o pipefail; ar p "$libc_archive" version.lo 2>/dev/null | strings -a | grep -x -E '[0-9]+\.[0-9]+\.[0-9]+')" || true
  if [[ ! "$versions" =~ $MUSL_VERSION_REGEX ]]; then
    MUSL_VERSION_ERROR="the member version.lo of ${libc_archive}, in which musl keeps its version, cannot be read with ar and strings or does not hold exactly one X.Y.Z version (found: '${versions//$'\n'/ }')"
    return 1
  fi
  MUSL_VERSION="$versions"
}

# Reads into STD_LICENCE_IDS the SPDX ids of the licences that PAGE, a
# COPYRIGHT-library.html, names for the standard library's own files: every
# id in a `License:` line before STD_NOTICES_END_OF_OWN_FILES. Fails, with
# the reason in STD_LICENCE_IDS_ERROR, when the page has no such line, names
# no licence before it or names something that is no SPDX id: the page is
# then not laid out as this function knows it, and which texts it needs is
# not known.
std_licence_ids_are_read() {
  local page="$1" expressions id
  local LC_ALL=C

  STD_LICENCE_IDS=()
  STD_LICENCE_IDS_ERROR=""
  if ! grep -q -F -- "$STD_NOTICES_END_OF_OWN_FILES" "$page" 2>/dev/null; then
    STD_LICENCE_IDS_ERROR="${page} has no line with ${STD_NOTICES_END_OF_OWN_FILES}, where the part about the standard library's own files ends"
    return 1
  fi
  expressions="$(sed -e "/${STD_NOTICES_END_OF_OWN_FILES}/q" -- "$page" \
    | sed -n 's/.*<b>License:<\/b>\([^<]*\)<.*/\1/p' | tr '()' '  ' | tr -s ' ' '\n' | sort -u)"
  while IFS= read -r id; do
    case "$id" in
      '' | AND | OR | WITH) continue ;;
    esac
    if [[ ! "$id" =~ $SPDX_LICENCE_ID_REGEX ]]; then
      STD_LICENCE_IDS_ERROR="${page} names '${id}' as a licence of the standard library's own files, which is no SPDX id"
      return 1
    fi
    STD_LICENCE_IDS+=("$id")
  done <<<"$expressions"
  if [[ "${#STD_LICENCE_IDS[@]}" -eq 0 ]]; then
    STD_LICENCE_IDS_ERROR="${page} names no licence for the standard library's own files"
    return 1
  fi
}

# Checks that TEXTS_DIR holds what collect-toolchain-licences.sh writes for
# the toolchain that compiled the binary: RUSTC_VERSION_FILE, whose first
# line is that of a stable rustc, STD_NOTICES_PAGE, the text of every
# licence that page names for the standard library's own files, as
# STD_LICENCES_DIR/ID.txt, and MUSL_VERSION_FILE with one X.Y.Z. Leaves the
# first line in TOOLCHAIN_RUSTC_VERSION_LINE, the Rust version in
# TOOLCHAIN_RUST_VERSION, the ids in STD_LICENCE_IDS and the musl version
# in TOOLCHAIN_MUSL_VERSION. Fails, with the reason in
# TOOLCHAIN_LICENCES_ERROR, which names the file, when one is missing,
# empty or no regular file. Prints nothing.
toolchain_licences_are_complete() {
  local texts_dir="$1" file id
  local LC_ALL=C

  TOOLCHAIN_LICENCES_ERROR=""
  TOOLCHAIN_RUSTC_VERSION_LINE=""
  TOOLCHAIN_RUST_VERSION=""
  TOOLCHAIN_MUSL_VERSION=""
  for file in "$RUSTC_VERSION_FILE" "$STD_NOTICES_PAGE" "$MUSL_VERSION_FILE"; do
    if [[ ! -f "$texts_dir/$file" || -L "$texts_dir/$file" || ! -s "$texts_dir/$file" ]]; then
      TOOLCHAIN_LICENCES_ERROR="${texts_dir}/${file} is missing, empty or not a regular file"
      return 1
    fi
  done
  IFS= read -r TOOLCHAIN_RUSTC_VERSION_LINE < "$texts_dir/$RUSTC_VERSION_FILE" || true
  if [[ ! "$TOOLCHAIN_RUSTC_VERSION_LINE" =~ $RUSTC_VERSION_LINE_REGEX ]]; then
    TOOLCHAIN_LICENCES_ERROR="the first line of ${texts_dir}/${RUSTC_VERSION_FILE}, '${TOOLCHAIN_RUSTC_VERSION_LINE}', is not the 'rustc X.Y.Z (HASH DATE)' of a stable toolchain, so it does not say which Rust the texts belong to"
    return 1
  fi
  TOOLCHAIN_RUST_VERSION="${BASH_REMATCH[1]}"
  if ! std_licence_ids_are_read "$texts_dir/$STD_NOTICES_PAGE"; then
    TOOLCHAIN_LICENCES_ERROR="$STD_LICENCE_IDS_ERROR"
    return 1
  fi
  for id in "${STD_LICENCE_IDS[@]}"; do
    file="$texts_dir/$STD_LICENCES_DIR/$id.txt"
    if [[ ! -f "$file" || -L "$file" || ! -s "$file" ]]; then
      TOOLCHAIN_LICENCES_ERROR="${file}, the text of a licence that ${STD_NOTICES_PAGE} names for the standard library's own files, is missing, empty or not a regular file"
      return 1
    fi
  done
  IFS= read -r TOOLCHAIN_MUSL_VERSION < "$texts_dir/$MUSL_VERSION_FILE" || true
  if [[ ! "$TOOLCHAIN_MUSL_VERSION" =~ $MUSL_VERSION_REGEX || "$(wc -l < "$texts_dir/$MUSL_VERSION_FILE")" -ne 1 ]]; then
    TOOLCHAIN_LICENCES_ERROR="${texts_dir}/${MUSL_VERSION_FILE} does not hold one line with the X.Y.Z version of the musl libc that was linked, so the musl version is not known"
    return 1
  fi
}

# Appends to OUT_FILE the section of the Rust standard library, from
# TEXTS_DIR, which toolchain_licences_are_complete has checked in this
# shell: the toolchain the texts are of, as `rustc --version --verbose`
# gave it, where the page with the notices is, and every licence text under
# its own heading. Fails when OUT_FILE cannot be written or the SHA-256 of
# the page cannot be computed.
std_licences_are_appended() {
  local texts_dir="$1" out_file="$2" page_hash id

  page_hash="$(sha256_of_file "$texts_dir/$STD_NOTICES_PAGE")" || return 1
  {
    printf '\n%s\n%s\n%s\n\n' "$LICENCE_SECTION_RULE" \
      "The Rust standard library ${TOOLCHAIN_RUST_VERSION} (MIT or Apache-2.0), of the toolchain that compiled the binary" \
      "$LICENCE_SECTION_RULE"
    cat -- "$texts_dir/$RUSTC_VERSION_FILE"
    if [[ -n "$(tail -c 1 -- "$texts_dir/$RUSTC_VERSION_FILE")" ]]; then
      printf '\n'
    fi
    cat <<NOTE

The copyright notices of the standard library and of the crates it is built
from are in ${STD_NOTICES_NAME}, next to this file. That file
is ${TOOLCHAIN_DOC_DIR}/${STD_NOTICES_PAGE} of this toolchain. Its SHA-256:

  ${page_hash}

The licences that page names for the standard library's own files follow.
Each is the file of that name in ${TOOLCHAIN_DOC_DIR}/${STD_LICENCES_DIR}/ of this toolchain.
The libc.a this toolchain links into the binary is musl libc ${TOOLCHAIN_MUSL_VERSION}, whose
COPYRIGHT is above.
NOTE
  } >> "$out_file" || return 1
  for id in "${STD_LICENCE_IDS[@]}"; do
    licence_section_is_appended "The Rust standard library ${TOOLCHAIN_RUST_VERSION}: ${STD_LICENCES_DIR}/${id}.txt" \
      "$texts_dir/$STD_LICENCES_DIR/$id.txt" "$out_file" || return 1
  done
}
