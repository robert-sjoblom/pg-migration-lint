#!/usr/bin/env bash
# The names set here are read by the scripts that source this file.
# shellcheck disable=SC2034
#
# release-checksums.sh: reads and writes release-checksums.txt, the file in
# the repository root that records the SHA-256 of the files of one release.
# Sourced, never run: by scripts/download-binary.sh, which verifies what it
# downloads against the file, and by the scripts in scripts/release/, which
# write it in the release pull request and check it before a release is
# published.
#
# The file belongs to the release whose version it names. The workflow that
# prepares a release (.github/workflows/prepare-release.yml) commits it onto
# the release pull request, so the commit a release tag points at holds the hashes of
# that release's files, and every later commit up to the next release commit
# holds them unchanged. A commit SHA therefore fixes the hashes too, which a
# `.sha256` asset of the release does not: whoever can replace a release
# asset can replace its `.sha256`.
#
# This comment is the one description of the format.
#
# Format, every line ended by a newline, the last one too, and nothing else
# on it:
#
#   # any number of comment lines, each starting with `#`
#   version X.Y.Z
#   source <64 lowercase hex digits>
#   run <decimal number>
#   <64 lowercase hex digits>  pg-migration-lint-X.Y.Z-x86_64-unknown-linux-musl.tar.gz
#   <64 lowercase hex digits>  liquibase-bridge.jar
#
# `version` is the release, without the `v` of its tag. `source` identifies
# the source tree the files were built from (scripts/release/source-id.sh).
# `run` is the id of the workflow run that built the files and keeps them as
# an artifact until they are published; scripts/download-binary.sh requires
# the line and does not use its value. The two last lines are what
# `sha256sum` prints for the two files, so
# `sha256sum -c --ignore-missing release-checksums.txt` checks downloaded
# files by hand. The lines may come in any order. The archive's name carries
# the version of the `version` line (archive_asset_of_version), so the hash
# of one release's archive is never read as that of another's.
#
# The reader fails closed. A file is read only when every line has one of the
# shapes above and each of the five values is there exactly once: a blank
# line, a carriage return on any line, a comment included, a NUL byte, an
# upper-case hash, a digit that is not an ASCII digit, another file name, an
# archive named for another version, a
# version with a suffix or a leading zero, a repeated or missing value, a
# last line without its newline and a file of more than
# RELEASE_CHECKSUMS_MAX_LINES lines all make the whole file unreadable, and
# no value of it is used. Lines are matched in the C locale,
# so `[0-9]` and `[a-f]` mean the ASCII characters whatever the runner's
# locale is.

readonly RELEASE_CHECKSUMS_FILE_NAME='release-checksums.txt'
# The published 2.17.0 action code, pinned by commit SHA, installs the newest
# release of any major version that has the archive and its .sha256 under the
# names releases before 3.0.0 have. A release without those names is
# invisible to it (issue 888). With the version in the name, no fixed URL
# follows the latest release either.
readonly FIRST_VERSION_WITH_VERSIONED_ARCHIVE_ASSET='3.0.0'
readonly ARCHIVE_ASSET_OF_OLDER_RELEASES='pg-migration-lint-x86_64-linux.tar.gz'
readonly RELEASE_BRIDGE_JAR_ASSET='liquibase-bridge.jar'
readonly RELEASE_CHECKSUMS_MAX_LINES=32
readonly RELEASE_CHECKSUMS_VERSION_REGEX='^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'
readonly RELEASE_CHECKSUMS_HASH_REGEX='^[0-9a-f]{64}$'
readonly RELEASE_CHECKSUMS_VERSION_LINE_REGEX='^version ([^ ]+)$'
readonly RELEASE_CHECKSUMS_SOURCE_LINE_REGEX='^source ([0-9a-f]{64})$'
readonly RELEASE_CHECKSUMS_RUN_ID_REGEX='^[1-9][0-9]{0,18}$'
readonly RELEASE_CHECKSUMS_RUN_LINE_REGEX='^run ([1-9][0-9]{0,18})$'
readonly RELEASE_CHECKSUMS_HASH_LINE_REGEX='^([0-9a-f]{64})  ([^ ]+)$'

archive_asset_of_version() {
  local version="$1" older_of_the_two
  local LC_ALL=C

  [[ "$version" =~ $RELEASE_CHECKSUMS_VERSION_REGEX ]] || return 1
  older_of_the_two="$(printf '%s\n' "$version" "$FIRST_VERSION_WITH_VERSIONED_ARCHIVE_ASSET" | sort -V | head -n 1)"
  if [[ "$older_of_the_two" == "$FIRST_VERSION_WITH_VERSIONED_ARCHIVE_ASSET" ]]; then
    printf 'pg-migration-lint-%s-x86_64-unknown-linux-musl.tar.gz\n' "$version"
  else
    printf '%s\n' "$ARCHIVE_ASSET_OF_OLDER_RELEASES"
  fi
}

# Reads the given release-checksums.txt into RELEASE_CHECKSUMS_VERSION,
# RELEASE_CHECKSUMS_SOURCE, RELEASE_CHECKSUMS_RUN_ID,
# RELEASE_CHECKSUMS_ARCHIVE_HASH and RELEASE_CHECKSUMS_JAR_HASH. Fails, with
# the reason in RELEASE_CHECKSUMS_ERROR and the five values empty, unless the
# whole file is well formed. Prints nothing.
read_release_checksums() {
  local file="$1" line line_number=0 version="" source_id="" run_id="" archive_hash="" jar_hash=""
  local file_that_is_not_the_jar="" its_line_number="" archive_asset=""
  local last_line_is_unterminated=false
  local LC_ALL=C

  RELEASE_CHECKSUMS_VERSION=""
  RELEASE_CHECKSUMS_SOURCE=""
  RELEASE_CHECKSUMS_RUN_ID=""
  RELEASE_CHECKSUMS_ARCHIVE_HASH=""
  RELEASE_CHECKSUMS_JAR_HASH=""
  RELEASE_CHECKSUMS_ERROR=""

  if [[ ! -f "$file" || ! -r "$file" ]]; then
    RELEASE_CHECKSUMS_ERROR="it is not a readable regular file"
    return 1
  fi

  # `read -d ''` succeeds only when it finds a NUL byte, which the line reader
  # below would drop without a word.
  if IFS= read -r -d '' line < "$file"; then
    RELEASE_CHECKSUMS_ERROR="it holds a NUL byte"
    return 1
  fi

  while IFS= read -r line || { [[ -n "$line" ]] && last_line_is_unterminated=true; }; do
    line_number=$((line_number + 1))
    if [[ "$last_line_is_unterminated" == true ]]; then
      RELEASE_CHECKSUMS_ERROR="line ${line_number}, the last, is not ended by a newline"
      return 1
    fi
    if ((line_number > RELEASE_CHECKSUMS_MAX_LINES)); then
      RELEASE_CHECKSUMS_ERROR="it has more than ${RELEASE_CHECKSUMS_MAX_LINES} lines"
      return 1
    fi
    if [[ "$line" == *$'\r'* ]]; then
      RELEASE_CHECKSUMS_ERROR="line ${line_number} holds a carriage return"
      return 1
    fi
    if [[ "$line" == '#'* ]]; then
      continue
    elif [[ "$line" =~ $RELEASE_CHECKSUMS_VERSION_LINE_REGEX ]]; then
      if [[ -n "$version" ]]; then
        RELEASE_CHECKSUMS_ERROR="line ${line_number} is a second version line"
        return 1
      fi
      version="${BASH_REMATCH[1]}"
      if [[ ! "$version" =~ $RELEASE_CHECKSUMS_VERSION_REGEX ]]; then
        RELEASE_CHECKSUMS_ERROR="line ${line_number} names a version that is not a plain X.Y.Z release version"
        return 1
      fi
    elif [[ "$line" =~ $RELEASE_CHECKSUMS_SOURCE_LINE_REGEX ]]; then
      if [[ -n "$source_id" ]]; then
        RELEASE_CHECKSUMS_ERROR="line ${line_number} is a second source line"
        return 1
      fi
      source_id="${BASH_REMATCH[1]}"
    elif [[ "$line" =~ $RELEASE_CHECKSUMS_RUN_LINE_REGEX ]]; then
      if [[ -n "$run_id" ]]; then
        RELEASE_CHECKSUMS_ERROR="line ${line_number} is a second run line"
        return 1
      fi
      run_id="${BASH_REMATCH[1]}"
    elif [[ "$line" =~ $RELEASE_CHECKSUMS_HASH_LINE_REGEX ]]; then
      if [[ "${BASH_REMATCH[2]}" == "$RELEASE_BRIDGE_JAR_ASSET" ]]; then
        if [[ -n "$jar_hash" ]]; then
          RELEASE_CHECKSUMS_ERROR="line ${line_number} is a second line for ${RELEASE_BRIDGE_JAR_ASSET}"
          return 1
        fi
        jar_hash="${BASH_REMATCH[1]}"
      elif [[ "${BASH_REMATCH[2]}" == "$file_that_is_not_the_jar" ]]; then
        RELEASE_CHECKSUMS_ERROR="line ${line_number} is a second line for ${file_that_is_not_the_jar}"
        return 1
      elif [[ -n "$file_that_is_not_the_jar" ]]; then
        RELEASE_CHECKSUMS_ERROR="lines ${its_line_number} and ${line_number} give the hashes of two files that are not ${RELEASE_BRIDGE_JAR_ASSET}, and a release has one archive"
        return 1
      else
        # The version line, which names the archive, may come later.
        file_that_is_not_the_jar="${BASH_REMATCH[2]}"
        its_line_number="$line_number"
        archive_hash="${BASH_REMATCH[1]}"
      fi
    else
      RELEASE_CHECKSUMS_ERROR="line ${line_number} is not a comment, a version line, a source line, a run line or a SHA-256 line as sha256sum writes it"
      return 1
    fi
  done < "$file"

  if [[ -z "$version" ]]; then
    RELEASE_CHECKSUMS_ERROR="it has no version line"
  elif ! archive_asset="$(archive_asset_of_version "$version")"; then
    RELEASE_CHECKSUMS_ERROR="no archive is named for its version, ${version}"
  elif [[ -z "$source_id" ]]; then
    RELEASE_CHECKSUMS_ERROR="it has no source line"
  elif [[ -z "$run_id" ]]; then
    RELEASE_CHECKSUMS_ERROR="it has no run line"
  elif [[ -z "$archive_hash" ]]; then
    RELEASE_CHECKSUMS_ERROR="it has no line for ${archive_asset}"
  elif [[ "$file_that_is_not_the_jar" != "$archive_asset" ]]; then
    RELEASE_CHECKSUMS_ERROR="line ${its_line_number} gives the hash of ${file_that_is_not_the_jar}, which is neither ${archive_asset}, the archive of version ${version}, nor ${RELEASE_BRIDGE_JAR_ASSET}"
  elif [[ -z "$jar_hash" ]]; then
    RELEASE_CHECKSUMS_ERROR="it has no line for ${RELEASE_BRIDGE_JAR_ASSET}"
  fi
  [[ -z "$RELEASE_CHECKSUMS_ERROR" ]] || return 1

  RELEASE_CHECKSUMS_VERSION="$version"
  RELEASE_CHECKSUMS_SOURCE="$source_id"
  RELEASE_CHECKSUMS_RUN_ID="$run_id"
  RELEASE_CHECKSUMS_ARCHIVE_HASH="$archive_hash"
  RELEASE_CHECKSUMS_JAR_HASH="$jar_hash"
}

# Prints a release-checksums.txt for the given version, source id, workflow
# run id, archive hash and bridge JAR hash. Fails, printing nothing, when one
# of them does not have the shape the reader accepts.
print_release_checksums() {
  local version="$1" source_id="$2" run_id="$3" archive_hash="$4" jar_hash="$5" archive_asset
  local LC_ALL=C

  [[ "$version" =~ $RELEASE_CHECKSUMS_VERSION_REGEX ]] || return 1
  archive_asset="$(archive_asset_of_version "$version")" || return 1
  [[ "$source_id" =~ $RELEASE_CHECKSUMS_HASH_REGEX ]] || return 1
  [[ "$run_id" =~ $RELEASE_CHECKSUMS_RUN_ID_REGEX ]] || return 1
  [[ "$archive_hash" =~ $RELEASE_CHECKSUMS_HASH_REGEX ]] || return 1
  [[ "$jar_hash" =~ $RELEASE_CHECKSUMS_HASH_REGEX ]] || return 1

  printf '# SHA-256 of the files of release v%s. The release workflow writes this file\n' "$version"
  printf '# in the release pull request; scripts/release-checksums.sh has the format.\n'
  printf '# Do not edit it by hand.\n'
  printf 'version %s\n' "$version"
  printf 'source %s\n' "$source_id"
  printf 'run %s\n' "$run_id"
  printf '%s  %s\n' "$archive_hash" "$archive_asset"
  printf '%s  %s\n' "$jar_hash" "$RELEASE_BRIDGE_JAR_ASSET"
}

# Prints the SHA-256 of the given file, or fails.
sha256_of_file() {
  local line

  line="$(sha256sum < "$1")" || return 1
  [[ "${line%% *}" =~ $RELEASE_CHECKSUMS_HASH_REGEX ]] || return 1
  printf '%s\n' "${line%% *}"
}

# Prints the name of the workflow artifact that holds the files the given
# release-checksums.txt describes. The name carries the version and the hash
# of the checksums file itself, which holds the id of the run and the hashes
# of both files, so two builds never share a name.
release_files_artifact_name() {
  local file="$1" file_hash

  read_release_checksums "$file" || return 1
  file_hash="$(sha256_of_file "$file")" || return 1
  printf 'release-files-v%s-%s\n' "$RELEASE_CHECKSUMS_VERSION" "$file_hash"
}
