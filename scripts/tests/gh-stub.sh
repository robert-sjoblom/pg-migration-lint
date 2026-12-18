#!/usr/bin/env bash
#
# gh-stub.sh: fake `gh` CLI for test-download-binary.sh. Simulates
# `gh release view <tag>` / `gh release download` /
# `gh api repos/<repo>/releases` without any network access, and logs every
# invocation for the test to assert against. `gh release view` without a tag
# (the latest release) is deliberately unstubbed: download-binary.sh must not
# ask for it, because the latest release can still lack its assets.
#
# Required environment (set by the test harness, not a real caller):
#   GH_STUB_LOG          file to append "gh <args...>" invocation lines to.
#   GH_STUB_KNOWN_TAGS   space-separated tags that are releases. `gh release
#                        view <tag>` of any other tag fails with gh's
#                        "release not found".
#   GH_STUB_SHA256_MODE  the state of the release's .sha256 asset:
#                          match          - listed; downloads a correct
#                                           .sha256 file for the tarball
#                                           already written into $dir.
#                          mismatch       - listed; downloads a .sha256 file
#                                           with a deliberately wrong digest.
#                          unlisted       - not in the release's asset list,
#                                           as on a release published before
#                                           checksums existed.
#                          download-fails - listed, but downloading it fails.
#                          empty          - listed; downloads an empty file.
#                          names-another-file - listed; downloads the correct
#                                           hash and name of another file,
#                                           /dev/null, which `sha256sum -c`
#                                           on the file itself would accept.
#                          truncated-hash - listed; the tarball's hash without
#                                           its last character, then its name.
#                          bsd-tag        - listed; the correct hash in the
#                                           `SHA256 (name) = hash` format of
#                                           `sha256sum --tag`.
#                          crlf           - listed; the correct `sha256sum`
#                                           line, ended by CRLF.
#
# Optional environment:
#   GH_STUB_TARBALL_MODE       the state of the release's tarball asset: `ok`
#                              (the default: listed and downloadable, with
#                              the members the published releases of its
#                              version have: the binary alone below v3.0.0
#                              and, from v3.0.0 on, the binary, then
#                              LICENSE-APACHE, LICENSE-MIT,
#                              THIRD-PARTY-LICENSES.txt and
#                              THIRD-PARTY-LICENSES-RUST-STD.html, all at
#                              the top level), `unlisted` or
#                              `download-fails`, as
#                              above,
#                              `extra-members` (the binary plus a file named
#                              `git` and one in a `share` directory),
#                              `without-binary` (only a file named `git`),
#                              `binary-is-directory` (a directory named like
#                              the binary, holding a file named `git`) or
#                              `binary-is-symlink` (a symbolic link named
#                              like the binary, to the downloaded tarball,
#                              a regular file next to it). The tarball of
#                              one mode has the same bytes in every run, so
#                              a test can know its hash before the script
#                              under test downloads it.
#   GH_STUB_ARCHIVE_NAME       the name of the release's tarball asset, which
#                              its .sha256 asset follows. Without it a
#                              release has the name the published releases
#                              of its version have:
#                              pg-migration-lint-x86_64-linux.tar.gz below
#                              v3.0.0 and, from v3.0.0 on,
#                              pg-migration-lint-X.Y.Z-x86_64-unknown-linux-musl.tar.gz
#                              with the release's own version. Downloading
#                              an asset the release does not have fails, as
#                              with gh.
#   GH_STUB_JAR_MODE           the state of the release's liquibase-bridge.jar
#                              asset: `ok` (the default: listed and
#                              downloadable), `unlisted` or `download-fails`.
#   GH_STUB_JAR_SHA256_MODE    the state of the release's
#                              liquibase-bridge.jar.sha256 asset: `unlisted`
#                              (the default, as on releases before v3.0.0),
#                              `match`, `mismatch`, `download-fails` or
#                              `names-another-file`, as for
#                              GH_STUB_SHA256_MODE.
#   GH_STUB_RELEASE_VIEW_ERROR makes every `gh release view <tag>` fail with
#                              this message on stderr, known tag or not, like
#                              an API error or a rate limit.
#   GH_STUB_RELEASES_RESPONSE  the JSON array that
#                              `gh api repos/<repo>/releases` responds with.
#                              The stub applies the caller's `--jq` filter to
#                              it with the real `jq`, so the filter itself is
#                              under test. Any value that is not a JSON array,
#                              such as `HTTP 502: Bad Gateway`, makes the call
#                              fail with that error. Without it, `gh api`
#                              counts as unstubbed.

set -euo pipefail

: "${GH_STUB_LOG:?}"
: "${GH_STUB_KNOWN_TAGS:?}"
: "${GH_STUB_SHA256_MODE:?}"
tarball_mode="${GH_STUB_TARBALL_MODE:-ok}"
jar_mode="${GH_STUB_JAR_MODE:-ok}"
jar_sha256_mode="${GH_STUB_JAR_SHA256_MODE:-unlisted}"
readonly JAR_NAME="liquibase-bridge.jar"

case "$GH_STUB_SHA256_MODE" in
  match|mismatch|unlisted|download-fails|empty|names-another-file|truncated-hash|bsd-tag|crlf) ;;
  *) echo "gh-stub: unknown GH_STUB_SHA256_MODE: $GH_STUB_SHA256_MODE" >&2; exit 99 ;;
esac
case "$tarball_mode" in
  ok|unlisted|download-fails|extra-members|without-binary|binary-is-directory|binary-is-symlink) ;;
  *) echo "gh-stub: unknown GH_STUB_TARBALL_MODE: $tarball_mode" >&2; exit 99 ;;
esac
case "$jar_mode" in
  ok|unlisted|download-fails) ;;
  *) echo "gh-stub: unknown GH_STUB_JAR_MODE: $jar_mode" >&2; exit 99 ;;
esac
case "$jar_sha256_mode" in
  match|mismatch|unlisted|download-fails|names-another-file) ;;
  *) echo "gh-stub: unknown GH_STUB_JAR_SHA256_MODE: $jar_sha256_mode" >&2; exit 99 ;;
esac

is_from_v3_on() {
  local major="${1#v}"

  major="${major%%.*}"
  [[ "$major" =~ ^[0-9]+$ ]] && ((major >= 3))
}

tarball_name_of_release() {
  local tag="$1"

  if [[ -n "${GH_STUB_ARCHIVE_NAME:-}" ]]; then
    printf '%s\n' "$GH_STUB_ARCHIVE_NAME"
    return
  fi
  if is_from_v3_on "$tag"; then
    echo "pg-migration-lint-${tag#v}-x86_64-unknown-linux-musl.tar.gz"
  else
    echo "pg-migration-lint-x86_64-linux.tar.gz"
  fi
}

printf 'gh %s\n' "$*" >> "$GH_STUB_LOG"

if [[ "${1:-}" == "api" && "${2:-}" == repos/*/releases* && -n "${GH_STUB_RELEASES_RESPONSE:-}" ]]; then
  if [[ "$GH_STUB_RELEASES_RESPONSE" != \[* ]]; then
    echo "gh: $GH_STUB_RELEASES_RESPONSE" >&2
    exit 1
  fi
  shift 2
  jq_filter="."
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --jq|-q) jq_filter="$2"; shift 2 ;;
      *) shift ;;
    esac
  done
  jq -r "$jq_filter" <<<"$GH_STUB_RELEASES_RESPONSE"
  exit
fi

case "${1:-} ${2:-}" in
  "release view")
    shift 2
    if [[ $# -eq 0 || "$1" == --* ]]; then
      echo "gh-stub: unstubbed invocation: release view without a tag" >&2
      exit 99
    fi
    ref="$1"
    shift
    jq_filter="."
    while [[ $# -gt 0 ]]; do
      case "$1" in
        --jq|-q) jq_filter="$2"; shift 2 ;;
        *) shift ;;
      esac
    done
    if [[ -n "${GH_STUB_RELEASE_VIEW_ERROR:-}" ]]; then
      echo "$GH_STUB_RELEASE_VIEW_ERROR" >&2
      exit 1
    fi
    if [[ " $GH_STUB_KNOWN_TAGS " != *" $ref "* ]]; then
      echo "release not found" >&2
      exit 1
    fi
    asset_names=()
    [[ "$jar_mode" == unlisted ]] || asset_names+=("$JAR_NAME")
    [[ "$jar_sha256_mode" == unlisted ]] || asset_names+=("$JAR_NAME.sha256")
    tarball_name="$(tarball_name_of_release "$ref")"
    [[ "$tarball_mode" == unlisted ]] || asset_names+=("$tarball_name")
    [[ "$GH_STUB_SHA256_MODE" == unlisted ]] || asset_names+=("$tarball_name.sha256")
    if [[ ${#asset_names[@]} -eq 0 ]]; then
      jq -n '{assets: []}' | jq -r "$jq_filter"
      exit
    fi
    printf '%s\n' "${asset_names[@]}" | jq -R '{name: .}' | jq -s '{assets: .}' | jq -r "$jq_filter"
    exit
    ;;
  "release download")
    shift 2
    tag="$1"
    shift
    repo=""
    pattern=""
    dir=""
    while [[ $# -gt 0 ]]; do
      case "$1" in
        --repo) repo="$2"; shift 2 ;;
        --pattern) pattern="$2"; shift 2 ;;
        --dir) dir="$2"; shift 2 ;;
        --clobber) shift ;;
        *) shift ;;
      esac
    done
    : "$tag" "$repo" # asserted by the caller via the invocation log, not here
    mkdir -p "$dir"

    tarball_name="$(tarball_name_of_release "$tag")"
    case "$pattern" in
      "$tarball_name" | "$tarball_name.sha256" | "$JAR_NAME" | "$JAR_NAME.sha256") ;;
      *)
        echo "no assets match the file pattern" >&2
        exit 1
        ;;
    esac

    checksum_mode="$GH_STUB_SHA256_MODE"
    [[ "$pattern" == "$JAR_NAME.sha256" ]] && checksum_mode="$jar_sha256_mode"
    asset_mode="$tarball_mode"
    [[ "$pattern" == "$JAR_NAME" ]] && asset_mode="$jar_mode"
    [[ "$pattern" == *.sha256 ]] && asset_mode="$checksum_mode"
    case "$asset_mode" in
      unlisted)
        echo "no assets match the file pattern" >&2
        exit 1
        ;;
      download-fails)
        echo "gh-stub: simulated download failure of $pattern" >&2
        exit 1
        ;;
    esac

    if [[ "$pattern" == *.sha256 ]]; then
      tarball_name="${pattern%.sha256}"
      real_line="$(cd "$dir" && sha256sum "$tarball_name")"
      real_hash="${real_line%% *}"
      case "$checksum_mode" in
        match) printf '%s\n' "$real_line" > "$dir/$pattern" ;;
        mismatch)
          bad_line="0${real_line:1}"
          [[ "$bad_line" == "$real_line" ]] && bad_line="1${real_line:1}"
          printf '%s\n' "$bad_line" > "$dir/$pattern"
          ;;
        empty) : > "$dir/$pattern" ;;
        names-another-file) sha256sum /dev/null > "$dir/$pattern" ;;
        truncated-hash) printf '%s  %s\n' "${real_hash%?}" "$tarball_name" > "$dir/$pattern" ;;
        bsd-tag) printf 'SHA256 (%s) = %s\n' "$tarball_name" "$real_hash" > "$dir/$pattern" ;;
        crlf) printf '%s\r\n' "$real_line" > "$dir/$pattern" ;;
      esac
      exit 0
    fi

    if [[ "$pattern" == "$JAR_NAME" ]]; then
      printf 'fake-jar-contents' > "$dir/$pattern"
      exit 0
    fi

    workdir="$(mktemp -d)"
    members=(pg-migration-lint)
    case "$tarball_mode" in
      without-binary)
        members=(git)
        ;;
      binary-is-directory)
        mkdir "$workdir/pg-migration-lint"
        printf 'not-the-real-git' > "$workdir/pg-migration-lint/git"
        ;;
      binary-is-symlink)
        ln -s "$pattern" "$workdir/pg-migration-lint"
        ;;
      *)
        printf 'fake-binary-contents' > "$workdir/pg-migration-lint"
        chmod 644 "$workdir/pg-migration-lint"
        ;;
    esac
    if [[ "$tarball_mode" == ok ]] && is_from_v3_on "$tag"; then
      for licence_member in LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES.txt THIRD-PARTY-LICENSES-RUST-STD.html; do
        printf 'fake-%s-contents' "$licence_member" > "$workdir/$licence_member"
        members+=("$licence_member")
      done
    fi
    if [[ "$tarball_mode" == extra-members || "$tarball_mode" == without-binary ]]; then
      printf 'not-the-real-git' > "$workdir/git"
    fi
    if [[ "$tarball_mode" == extra-members ]]; then
      mkdir "$workdir/share"
      printf 'extra' > "$workdir/share/extra-file"
      members=(git pg-migration-lint share)
    fi
    tar --sort=name --mtime='2000-01-01 00:00:00Z' --owner=0 --group=0 --numeric-owner \
      -cf - -C "$workdir" "${members[@]}" | gzip -n > "$dir/$pattern"
    rm -rf "$workdir"
    exit 0
    ;;
  *)
    echo "gh-stub: unstubbed invocation: $*" >&2
    exit 99
    ;;
esac
