-- @claim: ALTER COLUMN ... SET EXPRESSION on a virtual generated column does not rewrite the table (PGM006)
-- @claim: It still takes ACCESS EXCLUSIVE on the table
-- @claim: A generated column with neither STORED nor VIRTUAL is virtual
-- @claim: ALTER COLUMN ... DROP EXPRESSION on a virtual generated column fails (0A000)
-- @min_version: 18

SELECT rewrite_trap_setup();

CREATE TABLE test_sev(
    id int,
    val int,
    doubled int GENERATED ALWAYS AS (val * 2) VIRTUAL,
    tripled int GENERATED ALWAYS AS (val * 3)
);
INSERT INTO test_sev(id, val) SELECT g, g FROM generate_series(1, 1000) g;

SELECT assert_eq(
    (SELECT attgenerated::text FROM pg_attribute
     WHERE attrelid = 'test_sev'::regclass AND attname = 'tripled'),
    'v',
    'A generated column with neither STORED nor VIRTUAL is virtual'
);

SELECT rewrite_trap_reset();
SELECT pg_relation_filenode('test_sev') AS table_filenode \gset
BEGIN;
ALTER TABLE test_sev
    ALTER COLUMN doubled SET EXPRESSION AS (val * 4),
    ALTER COLUMN tripled SET EXPRESSION AS (val * 6);
SELECT coalesce(string_agg(mode, ',' ORDER BY mode), '') AS locks_after_set_expression
FROM pg_locks
WHERE pid = pg_backend_pid() AND locktype = 'relation' AND relation = 'test_sev'::regclass \gset
COMMIT;
SELECT assert_false(
    rewrite_trap_fired(),
    'SET EXPRESSION on a virtual generated column does NOT rewrite the table'
);
SELECT assert_true(
    pg_relation_filenode('test_sev') = :table_filenode,
    'SET EXPRESSION on a virtual generated column leaves the table in the same file'
);
SELECT assert_eq(
    (SELECT count(*) FROM test_sev WHERE doubled = val * 4 AND tripled = val * 6), 1000::bigint,
    'Every row reads the value of the new expression'
);
SELECT assert_eq(
    :'locks_after_set_expression', 'AccessExclusiveLock',
    'SET EXPRESSION on a virtual generated column holds ACCESS EXCLUSIVE and no other lock on the table'
);

ALTER TABLE test_sev ALTER COLUMN doubled DROP EXPRESSION;
SELECT assert_eq(
    :'LAST_ERROR_SQLSTATE', '0A000',
    'DROP EXPRESSION on a virtual generated column fails with 0A000'
);

SELECT rewrite_trap_teardown();
DROP TABLE test_sev;
