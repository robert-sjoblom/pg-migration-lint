#!/usr/bin/env bash
# pgm501_fk_nonleading_index_column.check.sh: real enforcement-path check for PGM501
# when the only index holds the foreign key's columns in a non-leading position.
#
# Same technique as pgm501_fk_seqscan_without_index.check.sh: the RI trigger's own
# query is invisible to plain EXPLAIN, so auto_explain with log_nested_statements
# logs its plan to the container's stderr, and this script reads the lines
# `docker logs` gained around a real DELETE or key UPDATE of the referenced row.
# The tables come from the sibling .sql file, which runner.sh runs first against
# the same database.
#
# Each statement runs three ways: DELETE and key UPDATE with the default
# plan_cache_mode (a fresh session, so the RI query gets a custom plan), and DELETE
# with plan_cache_mode = force_generic_plan (the plan a session settles on after it
# has run the same RI query several times).
#
# Usage: pgm501_fk_nonleading_index_column.check.sh <container> <db_name>

set -euo pipefail

CONTAINER="$1"
DB_NAME="$2"
LABEL_PREFIX="fk/pgm501_fk_nonleading_index_column.sql"

run_psql() {
    docker exec -i "$CONTAINER" psql -U postgres -d "$DB_NAME" -v ON_ERROR_STOP=1 -q "$@"
}

record() {
    local passed="$1"
    local label="$2"
    run_psql -c "SELECT assert_true(${passed}, '${label}');" > /dev/null
}

record_match() {
    local plan="$1"
    local pattern="$2"
    local label="$3"
    if echo "$plan" | grep -Eq "$pattern"; then
        record true "$label"
    else
        record false "$label"
    fi
}

# Runs the statements in one rolled-back transaction and prints the log lines the
# container gained meanwhile: one auto_explain block per RI query, among others.
capture_log() {
    local plan_cache_mode="$1"
    local statements="$2"
    local before after
    before=$(docker logs "$CONTAINER" 2>&1 | wc -l)
    run_psql -q > /dev/null <<SQL
LOAD 'auto_explain';
SET auto_explain.log_min_duration = 0;
SET auto_explain.log_nested_statements = on;
SET auto_explain.log_analyze = on;
SET auto_explain.log_buffers = on;
SET plan_cache_mode = ${plan_cache_mode};
BEGIN;
${statements}
ROLLBACK;
SQL
    after=$(docker logs "$CONTAINER" 2>&1 | wc -l)
    docker logs "$CONTAINER" 2>&1 | tail -n +"$((before + 1))" | head -n "$((after - before))"
}

# The auto_explain block of the RI query against one referencing table: from its
# Query Text line through the tab-indented continuation lines, stopping at the
# first line without a leading tab (see the sibling seqscan check script for why a
# fixed `grep -A N` is wrong here).
ri_plan() {
    local log="$1"
    local table="$2"
    echo "$log" | awk -v table="\"${table}\"" '
        capture && !/^\t/ { exit }
        /Query Text:/ && index($0, table) { capture = 1 }
        capture { print }
    '
}

# Pages the scan node touched, from its own `Buffers: shared hit=H read=R` line.
scan_buffers() {
    echo "$1" | awk '
        /Scan/ { in_scan = 1 }
        in_scan && /Buffers:/ {
            total = 0
            for (i = 1; i <= NF; i++) {
                if ($i ~ /^(hit|read)=/) { split($i, kv, "="); total += kv[2] }
            }
            print total
            exit
        }
    '
}

VERSION_NUM=$(run_psql -t -A -c "SELECT current_setting('server_version_num')::int;")
if [ "$VERSION_NUM" -ge 180000 ]; then
    HAS_SKIP_SCAN=true
else
    HAS_SKIP_SCAN=false
fi

WIDE_INDEX_PAGES=$(run_psql -t -A -c "SELECT relpages FROM pg_class WHERE relname = 'nonlead_wide_c_b_idx';")

DELETE_REFERENCED="DELETE FROM parent_n WHERE id = 1; DELETE FROM parent_nab WHERE a = 1;"
UPDATE_REFERENCED_KEY="UPDATE parent_n SET id = 0 WHERE id = 1; UPDATE parent_nab SET a = 0 WHERE a = 1;"

check_run() {
    local run="$1"
    local log="$2"
    local label="${LABEL_PREFIX}: RI check on ${run}:"

    record_match "$(ri_plan "$log" nonlead_hi)" 'Seq Scan on nonlead_hi' \
        "${label} idx(c,b), c unique, uses Seq Scan"
    record_match "$(ri_plan "$log" bridge_hi)" 'Seq Scan on bridge_hi' \
        "${label} bridge PK(x_id,y_id), x_id unique, FK on y_id uses Seq Scan"
    record_match "$(ri_plan "$log" comp_hi)" 'Seq Scan on comp_hi' \
        "${label} FK(a,b) with idx(c,a,b), c unique, uses Seq Scan"

    if [ "$HAS_SKIP_SCAN" = true ]; then
        record_match "$(ri_plan "$log" nonlead_lo)" 'Index Scan using nonlead_lo_c_b_idx' \
            "${label} idx(c,b), c has 3 values, uses Index Scan from 18"
        record_match "$(ri_plan "$log" nonlead_lo)" 'Index Searches: 4$' \
            "${label} idx(c,b), c has 3 values, is a skip scan of 4 index searches from 18"
        record_match "$(ri_plan "$log" bridge_lo)" 'Index Scan using bridge_lo_pkey' \
            "${label} bridge PK(x_id,y_id), x_id has 3 values, FK on y_id uses Index Scan from 18"
        record_match "$(ri_plan "$log" comp_lo)" 'Index Scan using comp_lo_c_a_b_idx' \
            "${label} FK(a,b) with idx(c,a,b), c has 3 values, uses Index Scan from 18"
    else
        record_match "$(ri_plan "$log" nonlead_lo)" 'Seq Scan on nonlead_lo' \
            "${label} idx(c,b), c has 3 values, uses Seq Scan through 17"
        record_match "$(ri_plan "$log" bridge_lo)" 'Seq Scan on bridge_lo' \
            "${label} bridge PK(x_id,y_id), x_id has 3 values, FK on y_id uses Seq Scan through 17"
        record_match "$(ri_plan "$log" comp_lo)" 'Seq Scan on comp_lo' \
            "${label} FK(a,b) with idx(c,a,b), c has 3 values, uses Seq Scan through 17"
    fi

    local wide_plan wide_buffers
    wide_plan=$(ri_plan "$log" nonlead_wide)
    record_match "$wide_plan" 'Index Scan using nonlead_wide_c_b_idx' \
        "${label} idx(c,b), c unique, wide rows, uses Index Scan"
    wide_buffers=$(scan_buffers "$wide_plan")
    if [ -n "$wide_buffers" ] && [ "$((wide_buffers * 10))" -ge "$((WIDE_INDEX_PAGES * 9))" ]; then
        record true "${label} idx(c,b), c unique, wide rows, reads at least 90% of the index pages"
    else
        record false "${label} idx(c,b), c unique, wide rows, reads at least 90% of the index pages"
    fi
}

check_run "DELETE" "$(capture_log auto "$DELETE_REFERENCED")"
check_run "key UPDATE" "$(capture_log auto "$UPDATE_REFERENCED_KEY")"
check_run "DELETE with a generic plan" "$(capture_log force_generic_plan "$DELETE_REFERENCED")"
