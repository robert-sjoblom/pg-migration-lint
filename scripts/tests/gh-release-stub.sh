#!/usr/bin/env bash
#
# gh-release-stub.sh: fake `gh` CLI for test-release-scripts.sh. Answers the
# calls the scripts in scripts/release/ make, without any network access,
# from the files of one directory, logs every invocation, and keeps what a
# call sent on stdin for the test to assert against. A `--jq` filter is
# applied to the answer with the real `jq`.
#
# Required environment:
#   GH_STUB_LOG  file to append "gh <args...>" invocation lines to.
#   GH_STUB_DIR  directory with the answers:
#     pr-list.json     what `gh pr list` answers with.
#     run-<id>.json    what `gh api repos/<repo>/actions/runs/<id>` answers
#                      with. Without the file the run does not exist (404).
#     artifacts.json   what `gh api repos/<repo>/actions/runs/<id>/artifacts`
#                      answers with, for every run.
#     release-<tag>    exists when the tag has a GitHub release; without it
#                      `gh api repos/<repo>/releases/tags/<tag>` is a 404.
#     ref-<branch>     the commit SHA `refs/heads/<branch>` points at.
#     contents-<sha>   the release-checksums.txt of the commit <sha>, which
#                      `gh api repos/<repo>/contents/release-checksums.txt?ref=<sha>`
#                      answers with as it is. Without the file it is a 404.
#     ref-update       how a PATCH of a branch ref goes: `ok` (the default;
#                      ref-<branch> then holds the new SHA), `rejected` (it
#                      fails, as GitHub rejects an update that is no
#                      fast-forward) or `rejected-and-moved` (it fails and
#                      ref-<branch> then holds another SHA, as after a force
#                      push by someone else).
#     ref-main-after-update
#                      when it exists: what refs/heads/main points at once a
#                      PATCH of a branch ref has gone through, as when a
#                      pull request is merged in that moment. `unreadable`:
#                      the branch can then not be read at all.
#     statuses-<sha>.json
#                      the newest status of each context of the commit <sha>,
#                      as `gh api repos/<repo>/commits/<sha>/status` answers
#                      with. Without the file the commit has no status. A
#                      POST of a status writes the file, so a status that a
#                      script sets is the one the next call reads.
#     fail             when it exists: every call whose arguments contain
#                      the text of its first line fails.
#   and written by the stub:
#     sent-blob.json, sent-tree.json, sent-commit.json, sent-ref.json,
#     sent-status.json  the JSON body of the matching POST or PATCH.
#     sent-status-<context>.json
#                       the JSON body of the last POST of a status of that
#                       context.

set -euo pipefail

: "${GH_STUB_LOG:?}"
: "${GH_STUB_DIR:?}"

readonly NEW_BLOB_SHA="bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
readonly BASE_TREE_SHA="1111111111111111111111111111111111111111"
readonly NEW_TREE_SHA="2222222222222222222222222222222222222222"
readonly NEW_COMMIT_SHA="cccccccccccccccccccccccccccccccccccccccc"
readonly MOVED_BRANCH_SHA="dddddddddddddddddddddddddddddddddddddddd"

printf 'gh %s\n' "$*" >> "$GH_STUB_LOG"

if [[ -e "$GH_STUB_DIR/fail" ]]; then
  failing_call="$(head -n 1 "$GH_STUB_DIR/fail")"
  if [[ "$*" == *"$failing_call"* ]]; then
    echo "gh-release-stub: simulated failure of: $*" >&2
    exit 1
  fi
fi

jq_filter="."
method="GET"
endpoint=""
reads_stdin=false
subcommand="${1:-} ${2:-}"
[[ "${1:-}" == api ]] && subcommand="api"
arguments=("$@")
index=0
while ((index < ${#arguments[@]})); do
  case "${arguments[index]}" in
    --jq | -q) jq_filter="${arguments[index + 1]}"; index=$((index + 2)) ;;
    --method | -X) method="${arguments[index + 1]}"; index=$((index + 2)) ;;
    --input) reads_stdin=true; index=$((index + 2)) ;;
    repos/*) endpoint="${arguments[index]}"; index=$((index + 1)) ;;
    *) index=$((index + 1)) ;;
  esac
done

answer() {
  jq -r "$jq_filter"
}

keep_body_as() {
  [[ "$reads_stdin" == true ]] || { echo "gh-release-stub: $method $endpoint without --input" >&2; exit 99; }
  cat > "$GH_STUB_DIR/$1"
}

case "$subcommand" in
  "pr list")
    answer < "$GH_STUB_DIR/pr-list.json"
    exit
    ;;
  api) ;;
  *)
    echo "gh-release-stub: unstubbed invocation: $*" >&2
    exit 99
    ;;
esac

case "$method $endpoint" in
  "GET repos/"*"/actions/runs/"*"/artifacts?"*)
    answer < "$GH_STUB_DIR/artifacts.json"
    ;;
  "GET repos/"*"/actions/runs/"*)
    run_id="${endpoint##*/actions/runs/}"
    if [[ ! -e "$GH_STUB_DIR/run-$run_id.json" ]]; then
      echo '{"message": "Not Found", "status": "404"}'
      echo "gh: Not Found (HTTP 404)" >&2
      exit 1
    fi
    answer < "$GH_STUB_DIR/run-$run_id.json"
    ;;
  "GET repos/"*"/releases/tags/"*)
    tag="${endpoint##*/releases/tags/}"
    if [[ ! -e "$GH_STUB_DIR/release-$tag" ]]; then
      echo "gh: Not Found (HTTP 404)" >&2
      exit 1
    fi
    ;;
  "GET repos/"*"/contents/release-checksums.txt?ref="*)
    commit="${endpoint##*?ref=}"
    if [[ ! -e "$GH_STUB_DIR/contents-$commit" ]]; then
      echo "gh: Not Found (HTTP 404)" >&2
      exit 1
    fi
    cat "$GH_STUB_DIR/contents-$commit"
    ;;
  "GET repos/"*"/git/ref/heads/"*)
    branch="${endpoint##*/git/ref/heads/}"
    if [[ ! -e "$GH_STUB_DIR/ref-$branch" ]]; then
      echo "gh: Not Found (HTTP 404)" >&2
      exit 1
    fi
    if [[ "$(cat "$GH_STUB_DIR/ref-$branch")" == unreadable ]]; then
      echo "gh: Server Error (HTTP 500)" >&2
      exit 1
    fi
    jq -n --arg sha "$(cat "$GH_STUB_DIR/ref-$branch")" '{object: {sha: $sha}}' | answer
    ;;
  "GET repos/"*"/git/commits/"*)
    jq -n --arg sha "$BASE_TREE_SHA" '{tree: {sha: $sha}}' | answer
    ;;
  "POST repos/"*"/git/blobs")
    keep_body_as sent-blob.json
    jq -n --arg sha "$NEW_BLOB_SHA" '{sha: $sha}' | answer
    ;;
  "POST repos/"*"/git/trees")
    keep_body_as sent-tree.json
    jq -n --arg sha "$NEW_TREE_SHA" '{sha: $sha}' | answer
    ;;
  "POST repos/"*"/git/commits")
    keep_body_as sent-commit.json
    jq -n --arg sha "$NEW_COMMIT_SHA" '{sha: $sha}' | answer
    ;;
  "PATCH repos/"*"/git/refs/heads/"*)
    branch="${endpoint##*/git/refs/heads/}"
    keep_body_as sent-ref.json
    ref_update="ok"
    [[ -e "$GH_STUB_DIR/ref-update" ]] && ref_update="$(cat "$GH_STUB_DIR/ref-update")"
    case "$ref_update" in
      ok)
        if [[ "$(jq -r .force "$GH_STUB_DIR/sent-ref.json")" != false ]]; then
          echo "gh-release-stub: a branch ref was updated with force" >&2
          exit 99
        fi
        jq -r .sha "$GH_STUB_DIR/sent-ref.json" > "$GH_STUB_DIR/ref-$branch"
        if [[ -e "$GH_STUB_DIR/ref-main-after-update" ]]; then
          cp "$GH_STUB_DIR/ref-main-after-update" "$GH_STUB_DIR/ref-main"
        fi
        ;;
      rejected)
        echo "gh: Update is not a fast forward (HTTP 422)" >&2
        exit 1
        ;;
      rejected-and-moved)
        printf '%s\n' "$MOVED_BRANCH_SHA" > "$GH_STUB_DIR/ref-$branch"
        echo "gh: Update is not a fast forward (HTTP 422)" >&2
        exit 1
        ;;
      *) echo "gh-release-stub: unknown ref-update: $ref_update" >&2; exit 99 ;;
    esac
    ;;
  "POST repos/"*"/statuses/"*)
    commit="${endpoint##*/statuses/}"
    keep_body_as sent-status.json
    context="$(jq -r .context "$GH_STUB_DIR/sent-status.json")"
    cp "$GH_STUB_DIR/sent-status.json" "$GH_STUB_DIR/sent-status-$context.json"
    [[ -e "$GH_STUB_DIR/statuses-$commit.json" ]] || echo '{"statuses": []}' > "$GH_STUB_DIR/statuses-$commit.json"
    jq --slurpfile sent "$GH_STUB_DIR/sent-status.json" \
      '.statuses |= [$sent[0]] + map(select(.context != $sent[0].context))' \
      "$GH_STUB_DIR/statuses-$commit.json" > "$GH_STUB_DIR/statuses-$commit.json.new"
    mv "$GH_STUB_DIR/statuses-$commit.json.new" "$GH_STUB_DIR/statuses-$commit.json"
    ;;
  "GET repos/"*"/commits/"*"/status?"*)
    commit="${endpoint##*/commits/}"
    commit="${commit%%/status?*}"
    if [[ -e "$GH_STUB_DIR/statuses-$commit.json" ]]; then
      answer < "$GH_STUB_DIR/statuses-$commit.json"
    else
      echo '{"statuses": []}' | answer
    fi
    ;;
  *)
    echo "gh-release-stub: unstubbed invocation: $*" >&2
    exit 99
    ;;
esac
