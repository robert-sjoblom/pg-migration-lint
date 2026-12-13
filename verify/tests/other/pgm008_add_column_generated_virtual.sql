-- @claim: ADD COLUMN ... NOT NULL GENERATED ALWAYS AS (expr) VIRTUAL succeeds on a table with rows when expr is not NULL for any row, and does not rewrite the table (PGM006, PGM008)
-- @claim: ADD COLUMN ... NOT NULL GENERATED ALWAYS AS (expr) VIRTUAL fails (23502) when expr is NULL for a row
-- @claim: CREATE INDEX on a virtual generated column fails (0A000)
-- @min_version: 18

SELECT rewrite_trap_setup();

CREATE TABLE test_acv(id int, val text);
INSERT INTO test_acv SELECT g, md5(g::text) FROM generate_series(1, 1000) g;

SELECT rewrite_trap_reset();
ALTER TABLE test_acv ADD COLUMN virtual_col int NOT NULL GENERATED ALWAYS AS (id + 1) VIRTUAL;
SELECT assert_eq(
    (SELECT count(virtual_col) FROM test_acv), 1000::bigint,
    'ADD COLUMN NOT NULL GENERATED ALWAYS AS (id + 1) VIRTUAL succeeds on a table with rows'
);
SELECT assert_false(
    rewrite_trap_fired(),
    'ADD COLUMN GENERATED ALWAYS AS (...) VIRTUAL does NOT rewrite the table'
);

DO $$
BEGIN
    ALTER TABLE test_acv ADD COLUMN virtual_null int NOT NULL GENERATED ALWAYS AS (NULLIF(id, 1)) VIRTUAL;
    PERFORM assert_true(false, 'A NOT NULL virtual generated column whose expression is NULL for a row should fail');
EXCEPTION WHEN not_null_violation THEN
    PERFORM assert_true(true, 'A NOT NULL virtual generated column whose expression is NULL for a row fails with 23502');
END;
$$;

CREATE INDEX test_acv_virtual_col ON test_acv (virtual_col);
SELECT assert_eq(
    :'LAST_ERROR_SQLSTATE', '0A000',
    'CREATE INDEX on a virtual generated column fails with 0A000'
);

SELECT rewrite_trap_teardown();
DROP TABLE test_acv;
