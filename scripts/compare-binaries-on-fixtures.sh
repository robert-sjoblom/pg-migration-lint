#!/usr/bin/env bash
#
# compare-binaries-on-fixtures.sh OLD_BINARY NEW_BINARY OUT_DIR [REPOS_DIR]
#
# Runs two builds of pg-migration-lint over every plain SQL fixture repo and
# lists every run whose output differs. For a change that must not move a
# finding: build the parent commit and the change, and expect 0 differences.
#
# Each repo is linted with all of its migration files changed, then with
# each file changed alone, each time as text and as SARIF. Per run it
# compares stdout, stderr, the exit code and the SARIF report.
#
# Every run has the opt-in rules enabled, the ones NEW_BINARY lists with
# `--list-rules disabled`, and `group_threshold = 0`, so that a finding
# that moves can't hide in a group. A build that doesn't know one of those
# rule IDs or config keys won't lint, which counts as a failed run (below).
#
# REPOS_DIR defaults to tests/fixtures/repos of this checkout. A repo
# without a `migrations` directory is skipped and listed: those are the
# Liquibase repos, which need the bridge.
#
# Writes only under OUT_DIR, which must be empty or not exist, and deletes
# nothing. OUT_DIR/projects gets a copy of each repo's migrations with a
# config file, OUT_DIR/runs what each run printed and wrote.
#
# Exit code:
#   0  no output differs
#   1  an output differs
#   2  called wrongly, or a run of either build ended with an exit code
#      other than 0 (nothing at fail_on) or 1 (findings): it did not lint,
#      so equal outputs prove nothing. The summary counts the exit codes
#      of each build.

set -euo pipefail

export LC_ALL=C

readonly REPORT_OF_A_RUN=build/reports/migration-lint/findings.sarif
readonly COMPARED_OUTPUTS=(stdout stderr exit-code sarif)
readonly LINES_SHOWN_OF_A_DIFFERENCE=30
# A build under test may be broken. A fixture run needs far less than this.
readonly ADDRESS_SPACE_LIMIT_KIB=4000000

called_wrongly() {
  echo "$1" >&2
  echo "usage: compare-binaries-on-fixtures.sh OLD_BINARY NEW_BINARY OUT_DIR [REPOS_DIR]" >&2
  exit 2
}

if [[ "$#" -lt 3 || "$#" -gt 4 ]]; then
  called_wrongly "expected 3 or 4 arguments, got $#"
fi
for binary in "$1" "$2"; do
  if [[ ! -f "$binary" || ! -x "$binary" ]]; then
    called_wrongly "not a program: $binary"
  fi
done
repos_dir="${4:-$(dirname -- "${BASH_SOURCE[0]}")/../tests/fixtures/repos}"
if [[ ! -d "$repos_dir" ]]; then
  called_wrongly "not a directory: $repos_dir"
fi
if [[ -e "$3" && ( ! -d "$3" || -n "$(ls -A -- "$3")" ) ]]; then
  called_wrongly "not an empty directory: $3"
fi

mkdir -p -- "$3"
old_binary="$(realpath -- "$1")"
new_binary="$(realpath -- "$2")"
out_dir="$(realpath -- "$3")"
repos_dir="$(realpath -- "$repos_dir")"

# Asked in OUT_DIR, which holds no config file that could change the answer.
if ! opt_in_rules="$(cd -- "$out_dir" && "$new_binary" --list-rules disabled)"; then
  called_wrongly "could not list the opt-in rules of $2"
fi
quoted_opt_in_rule_ids="$(awk '{ printf "%s\"%s\"", separator, $1; separator = ", " }' <<<"$opt_in_rules")"
readonly CONFIG_OF_EVERY_RUN="[migrations]
paths = [\"migrations\"]

[rules]
enabled = [$quoted_opt_in_rule_ids]

[output]
group_threshold = 0"

mkdir -p -- "$out_dir/projects" "$out_dir/runs"

keep_outputs_of_a_run() {
  local binary="$1" project="$2" format="$3" changed_files="$4" kept_as="$5"
  (
    cd -- "$project"
    # Never fails the script: a shell that may not set the limit has a lower one.
    ulimit -Sv "$ADDRESS_SPACE_LIMIT_KIB" 2>/dev/null || true
    exit_code=0
    "$binary" --format "$format" --changed-files "$changed_files" \
      >"$kept_as.stdout" 2>"$kept_as.stderr" || exit_code="$?"
    echo "$exit_code" >"$kept_as.exit-code"
    # Moved, so the next run in this project can't leave the same report behind.
    if [[ -f "$REPORT_OF_A_RUN" ]]; then
      mv -- "$REPORT_OF_A_RUN" "$kept_as.sarif"
    else
      : >"$kept_as.sarif"
    fi
  )
}

exit_codes_of() {
  local build="$1"
  cat -- "$out_dir"/runs/*/*."$build".exit-code | sort -n | uniq -c |
    awk '{ printf "%s%s (%d runs)", separator, $2, $1; separator = ", " }'
}

runs=0
differences=0
skipped_repos=()

for repo in "$repos_dir"/*/; do
  name="$(basename -- "$repo")"
  if [[ ! -d "$repo/migrations" ]]; then
    skipped_repos+=("$name")
    continue
  fi

  project="$out_dir/projects/$name"
  mkdir -p -- "$project" "$out_dir/runs/$name"
  # -L because `suppressed` links to a migration of `all-rules`, and the
  # linter reads no file outside the project.
  cp -RL -- "$repo/migrations" "$project/migrations"
  echo "$CONFIG_OF_EVERY_RUN" >"$project/pg-migration-lint.toml"

  mapfile -t files < <(cd -- "$project" && find migrations -type f -name '*.sql' | sort)
  every_file="$(IFS=,; echo "${files[*]}")"
  changed_file_sets=("$every_file" "${files[@]}")

  for set_number in "${!changed_file_sets[@]}"; do
    changed_files="${changed_file_sets[$set_number]}"
    if [[ "$set_number" -eq 0 ]]; then
      changed="every file"
    else
      changed="$changed_files"
    fi

    for format in text sarif; do
      result="$out_dir/runs/$name/$set_number.$format"
      keep_outputs_of_a_run "$old_binary" "$project" "$format" "$changed_files" "$result.old"
      keep_outputs_of_a_run "$new_binary" "$project" "$format" "$changed_files" "$result.new"
      runs=$((runs + 1))

      for output in "${COMPARED_OUTPUTS[@]}"; do
        if ! cmp -s -- "$result.old.$output" "$result.new.$output"; then
          differences=$((differences + 1))
          echo "DIFFERENT $output: $name, changed: $changed, format: $format"
          diff -- "$result.old.$output" "$result.new.$output" |
            head -n "$LINES_SHOWN_OF_A_DIFFERENCE" || true
        fi
      done
    done
  done
  echo "$name: ${#changed_file_sets[@]} sets of changed files"
done

if [[ "${#skipped_repos[@]}" -gt 0 ]]; then
  echo "skipped, no migrations directory: ${skipped_repos[*]}"
fi
echo "runs compared: $runs, outputs that differ: $differences"

did_not_lint=0
for build in old new; do
  echo "exit codes of the $build build: $(exit_codes_of "$build")"
  if grep -qvxh '[01]' -- "$out_dir"/runs/*/*."$build".exit-code; then
    did_not_lint=1
  fi
done
if [[ "$did_not_lint" -eq 1 ]]; then
  echo "a run ended with an exit code other than 0 or 1: that build did not lint there" >&2
  exit 2
fi
[[ "$differences" -eq 0 ]]
