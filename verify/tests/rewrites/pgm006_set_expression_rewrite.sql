-- @claim: ALTER COLUMN ... SET EXPRESSION on a stored generated column rewrites the table and every index of it, also when the table is empty or the expression is unchanged (PGM006)
-- @claim: The statement holds ACCESS EXCLUSIVE on the table until its transaction ends
-- @claim: On a partitioned table it rewrites every partition and holds ACCESS EXCLUSIVE on each
-- @claim: With ONLY on a partitioned table it rewrites nothing and locks only the parent: existing partitions keep the old expression, for their rows and for rows inserted later, and a partition created later gets the new one
-- @claim: With ONLY on a partitioned table that has an index involving the column (key, INCLUDE, expression, partial WHERE, or the index of a UNIQUE or PRIMARY KEY constraint), the statement succeeds, takes ACCESS EXCLUSIVE on the partitions and their indexes too, and leaves that index unreadable on every existing partition: every statement that touches the partition fails (XX001), ANALYZE excepted, until the partition index is reindexed. No data is lost. Without ONLY the index is rebuilt and readable. A known upstream PostgreSQL defect
-- @claim: SET EXPRESSION on a column that is not a generated column fails (55000), an identity column included
-- @claim: ALTER COLUMN ... DROP EXPRESSION rewrites nothing: the column keeps its values and becomes a plain column
-- @min_version: 17

CREATE FUNCTION held_lock_modes(locked_table regclass) RETURNS text
LANGUAGE sql AS $$
    SELECT coalesce(string_agg(mode, ',' ORDER BY mode), '')
    FROM pg_locks
    WHERE pid = pg_backend_pid() AND locktype = 'relation' AND relation = locked_table;
$$;

SELECT rewrite_trap_setup();

CREATE TABLE test_se(id int, val int, doubled int GENERATED ALWAYS AS (val * 2) STORED);
INSERT INTO test_se(id, val) SELECT g, g FROM generate_series(1, 1000) g;
CREATE INDEX test_se_doubled_idx ON test_se (doubled);
CREATE INDEX test_se_val_idx ON test_se (val);

SELECT rewrite_trap_reset();
SELECT pg_relation_filenode('test_se') AS table_filenode,
       pg_relation_filenode('test_se_doubled_idx') AS index_filenode,
       pg_relation_filenode('test_se_val_idx') AS other_index_filenode \gset
BEGIN;
ALTER TABLE test_se ALTER COLUMN doubled SET EXPRESSION AS (val * 3);
SELECT held_lock_modes('test_se') AS locks_after_set_expression \gset
COMMIT;
SELECT assert_true(
    rewrite_trap_fired(),
    'SET EXPRESSION on a stored generated column rewrites the table'
);
SELECT assert_true(
    pg_relation_filenode('test_se') <> :table_filenode,
    'SET EXPRESSION on a stored generated column gives the table a new file'
);
SELECT assert_true(
    pg_relation_filenode('test_se_doubled_idx') <> :index_filenode,
    'SET EXPRESSION on a stored generated column rebuilds the index on it'
);
SELECT assert_true(
    pg_relation_filenode('test_se_val_idx') <> :other_index_filenode,
    'SET EXPRESSION on a stored generated column rebuilds an index on another column too'
);
SELECT assert_eq(
    (SELECT count(*) FROM test_se WHERE doubled = val * 3), 1000::bigint,
    'Every existing row has the value of the new expression'
);
SELECT assert_true(
    'AccessExclusiveLock' = ANY (string_to_array(:'locks_after_set_expression', ',')),
    'SET EXPRESSION holds ACCESS EXCLUSIVE on the table until the transaction ends'
);

SELECT rewrite_trap_reset();
ALTER TABLE test_se ALTER COLUMN doubled SET EXPRESSION AS (val * 3);
SELECT assert_true(
    rewrite_trap_fired(),
    'SET EXPRESSION to the expression the column already has rewrites the table too'
);

CREATE TABLE test_se_empty(id int, val int, doubled int GENERATED ALWAYS AS (val * 2) STORED);
SELECT rewrite_trap_reset();
ALTER TABLE test_se_empty ALTER COLUMN doubled SET EXPRESSION AS (val * 3);
SELECT assert_true(
    rewrite_trap_fired(),
    'SET EXPRESSION rewrites an empty table as well'
);

CREATE TABLE test_se_part(id int, val int, doubled int GENERATED ALWAYS AS (val * 2) STORED)
    PARTITION BY RANGE (id);
CREATE TABLE test_se_part_1 PARTITION OF test_se_part FOR VALUES FROM (0) TO (1000);
CREATE TABLE test_se_part_2 PARTITION OF test_se_part FOR VALUES FROM (1000) TO (2000);
INSERT INTO test_se_part(id, val) SELECT g, g FROM generate_series(1, 1500) g;

SELECT pg_relation_filenode('test_se_part_1') AS partition_1_filenode,
       pg_relation_filenode('test_se_part_2') AS partition_2_filenode \gset
BEGIN;
ALTER TABLE test_se_part ALTER COLUMN doubled SET EXPRESSION AS (val * 3);
SELECT held_lock_modes('test_se_part') AS parent_locks,
       held_lock_modes('test_se_part_1') AS partition_1_locks,
       held_lock_modes('test_se_part_2') AS partition_2_locks \gset
COMMIT;
SELECT assert_true(
    pg_relation_filenode('test_se_part_1') <> :partition_1_filenode
        AND pg_relation_filenode('test_se_part_2') <> :partition_2_filenode,
    'SET EXPRESSION on a partitioned table rewrites every partition'
);
SELECT assert_eq(
    (SELECT count(*) FROM test_se_part WHERE doubled = val * 3), 1500::bigint,
    'Every row of every partition has the value of the new expression'
);
SELECT assert_true(
    'AccessExclusiveLock' = ANY (string_to_array(:'parent_locks', ','))
        AND 'AccessExclusiveLock' = ANY (string_to_array(:'partition_1_locks', ','))
        AND 'AccessExclusiveLock' = ANY (string_to_array(:'partition_2_locks', ',')),
    'SET EXPRESSION on a partitioned table holds ACCESS EXCLUSIVE on the parent and on every partition'
);

CREATE TABLE test_se_only(id int, val int, doubled int GENERATED ALWAYS AS (val * 2) STORED)
    PARTITION BY RANGE (id);
CREATE TABLE test_se_only_1 PARTITION OF test_se_only FOR VALUES FROM (0) TO (1000);
CREATE INDEX test_se_only_val_idx ON test_se_only (val);
INSERT INTO test_se_only(id, val) SELECT g, g FROM generate_series(1, 500) g;

SELECT rewrite_trap_reset();
SELECT pg_relation_filenode('test_se_only_1') AS partition_filenode,
       pg_relation_filenode('test_se_only_1_val_idx') AS partition_index_filenode \gset
BEGIN;
ALTER TABLE ONLY test_se_only ALTER COLUMN doubled SET EXPRESSION AS (val * 3);
SELECT held_lock_modes('test_se_only') AS only_parent_locks,
       held_lock_modes('test_se_only_1') AS only_partition_locks \gset
COMMIT;
SELECT assert_false(
    rewrite_trap_fired(),
    'SET EXPRESSION with ONLY on a partitioned table rewrites nothing'
);
SELECT assert_true(
    pg_relation_filenode('test_se_only_1') = :partition_filenode
        AND pg_relation_filenode('test_se_only_1_val_idx') = :partition_index_filenode,
    'SET EXPRESSION with ONLY on a partitioned table leaves the partition and its index in the same files'
);
SELECT assert_eq(
    :'only_parent_locks', 'AccessExclusiveLock',
    'SET EXPRESSION with ONLY on a partitioned table holds ACCESS EXCLUSIVE on the parent'
);
SELECT assert_eq(
    :'only_partition_locks', '',
    'SET EXPRESSION with ONLY on a partitioned table holds no lock on the partition'
);
SELECT assert_eq(
    (SELECT count(*) FROM test_se_only WHERE doubled = val * 2), 500::bigint,
    'After SET EXPRESSION with ONLY the rows of the existing partition keep the value of the old expression'
);
INSERT INTO test_se_only(id, val) VALUES (600, 600);
SELECT assert_eq(
    (SELECT doubled FROM test_se_only WHERE id = 600), 1200,
    'A row inserted into the existing partition afterwards gets the old expression'
);
CREATE TABLE test_se_only_2 PARTITION OF test_se_only FOR VALUES FROM (1000) TO (2000);
INSERT INTO test_se_only(id, val) VALUES (1500, 1500);
SELECT assert_eq(
    (SELECT doubled FROM test_se_only WHERE id = 1500), 4500,
    'A row in a partition created afterwards gets the new expression'
);

-- The unreadable index asserted below is a known upstream PostgreSQL defect:
-- pgsql-hackers thread "ALTER COLUMN SET EXPRESSION on partitions not work in
-- case of constraint dependencies", commitfest entry 7117. When a PostgreSQL
-- release fixes it, the XX001 assertions fail: PGM006's message for this form,
-- its rule text and SPEC then need the fixed versions named.
CREATE TABLE test_se_only_idx(id int, val int, doubled int GENERATED ALWAYS AS (val * 2) STORED)
    PARTITION BY RANGE (id);
CREATE TABLE test_se_only_idx_1 PARTITION OF test_se_only_idx FOR VALUES FROM (0) TO (1000);
CREATE INDEX test_se_only_idx_doubled_idx ON test_se_only_idx (doubled);
INSERT INTO test_se_only_idx(id, val) SELECT g, g FROM generate_series(1, 500) g;

ALTER TABLE test_se_only_idx ALTER COLUMN doubled SET EXPRESSION AS (val * 4);
SET enable_seqscan = off;
SELECT count(*) AS rows_through_index FROM test_se_only_idx WHERE doubled = 40 \gset
RESET enable_seqscan;
SELECT assert_eq(
    :rows_through_index::bigint, 1::bigint,
    'After SET EXPRESSION without ONLY the index on the column of a partitioned table is readable'
);

SELECT rewrite_trap_reset();
BEGIN;
ALTER TABLE ONLY test_se_only_idx ALTER COLUMN doubled SET EXPRESSION AS (val * 3);
\set only_with_index_sqlstate :SQLSTATE
SELECT held_lock_modes('test_se_only_idx') AS only_idx_parent_locks,
       held_lock_modes('test_se_only_idx_1') AS only_idx_partition_locks,
       held_lock_modes('test_se_only_idx_1_doubled_idx') AS only_idx_partition_index_locks \gset
COMMIT;
SELECT assert_eq(
    :'only_with_index_sqlstate', '00000',
    'SET EXPRESSION with ONLY on a partitioned table with an index on the column succeeds'
);
SELECT assert_false(
    rewrite_trap_fired(),
    'It rewrites no partition'
);
SELECT assert_true(
    'AccessExclusiveLock' = ANY (string_to_array(:'only_idx_parent_locks', ','))
        AND 'AccessExclusiveLock' = ANY (string_to_array(:'only_idx_partition_locks', ','))
        AND 'AccessExclusiveLock' = ANY (string_to_array(:'only_idx_partition_index_locks', ',')),
    'With an index on the column it holds ACCESS EXCLUSIVE on the parent, the partition and the partition index'
);
SELECT count(*) FROM test_se_only_idx;
SELECT assert_eq(
    :'SQLSTATE', 'XX001',
    'Known upstream defect: a plain SELECT on the table with default settings then fails with XX001'
);
SET enable_indexscan = off;
SET enable_bitmapscan = off;
SET enable_indexonlyscan = off;
SELECT count(*) FROM test_se_only_idx_1;
SELECT assert_eq(
    :'SQLSTATE', 'XX001',
    'Known upstream defect: a sequential-scan read of the partition fails with XX001'
);
RESET enable_indexscan;
RESET enable_bitmapscan;
RESET enable_indexonlyscan;
INSERT INTO test_se_only_idx(id, val) VALUES (600, 600);
SELECT assert_eq(
    :'SQLSTATE', 'XX001',
    'Known upstream defect: an INSERT into the existing partition fails with XX001'
);
UPDATE test_se_only_idx SET val = val WHERE id = 1;
SELECT assert_eq(
    :'SQLSTATE', 'XX001',
    'Known upstream defect: an UPDATE of the existing partition fails with XX001'
);
DELETE FROM test_se_only_idx WHERE id = 1;
SELECT assert_eq(
    :'SQLSTATE', 'XX001',
    'Known upstream defect: a DELETE from the existing partition fails with XX001'
);
VACUUM test_se_only_idx_1;
SELECT assert_eq(
    :'SQLSTATE', 'XX001',
    'Known upstream defect: VACUUM of the existing partition fails with XX001'
);
ANALYZE test_se_only_idx_1;
SELECT assert_eq(
    :'SQLSTATE', '00000',
    'ANALYZE of the existing partition still works'
);
REINDEX INDEX test_se_only_idx_1_doubled_idx;
SELECT assert_eq(
    (SELECT count(*) FROM test_se_only_idx WHERE doubled = val * 4), 500::bigint,
    'After REINDEX of the partition index every row is there with its old value: no data is lost'
);
SET enable_seqscan = off;
SELECT count(*) AS rows_through_index FROM test_se_only_idx WHERE doubled = 40 \gset
RESET enable_seqscan;
SELECT assert_eq(
    :rows_through_index::bigint, 1::bigint,
    'After REINDEX of the partition index a read through it finds the row by its old value'
);

CREATE TABLE test_se_only_include(id int, val int, doubled int GENERATED ALWAYS AS (val * 2) STORED)
    PARTITION BY RANGE (id);
CREATE TABLE test_se_only_include_1 PARTITION OF test_se_only_include FOR VALUES FROM (0) TO (1000);
CREATE INDEX ON test_se_only_include (val) INCLUDE (doubled);
INSERT INTO test_se_only_include(id, val) SELECT g, g FROM generate_series(1, 500) g;
ALTER TABLE ONLY test_se_only_include ALTER COLUMN doubled SET EXPRESSION AS (val * 3);
SELECT count(*) FROM test_se_only_include;
SELECT assert_eq(
    :'SQLSTATE', 'XX001',
    'Known upstream defect: an index with the column in INCLUDE is left unreadable too'
);

CREATE TABLE test_se_only_partial(id int, val int, doubled int GENERATED ALWAYS AS (val * 2) STORED)
    PARTITION BY RANGE (id);
CREATE TABLE test_se_only_partial_1 PARTITION OF test_se_only_partial FOR VALUES FROM (0) TO (1000);
CREATE INDEX ON test_se_only_partial (val) WHERE doubled > 0;
INSERT INTO test_se_only_partial(id, val) SELECT g, g FROM generate_series(1, 500) g;
ALTER TABLE ONLY test_se_only_partial ALTER COLUMN doubled SET EXPRESSION AS (val * 3);
SELECT count(*) FROM test_se_only_partial;
SELECT assert_eq(
    :'SQLSTATE', 'XX001',
    'Known upstream defect: a partial index with the column in its WHERE clause is left unreadable too'
);

CREATE TABLE test_se_only_expr(id int, val int, doubled int GENERATED ALWAYS AS (val * 2) STORED)
    PARTITION BY RANGE (id);
CREATE TABLE test_se_only_expr_1 PARTITION OF test_se_only_expr FOR VALUES FROM (0) TO (1000);
CREATE INDEX ON test_se_only_expr ((doubled + 1));
INSERT INTO test_se_only_expr(id, val) SELECT g, g FROM generate_series(1, 500) g;
ALTER TABLE ONLY test_se_only_expr ALTER COLUMN doubled SET EXPRESSION AS (val * 3);
SELECT count(*) FROM test_se_only_expr;
SELECT assert_eq(
    :'SQLSTATE', 'XX001',
    'Known upstream defect: an expression index over the column is left unreadable too'
);

CREATE TABLE test_se_only_unique(id int, val int, doubled int GENERATED ALWAYS AS (val * 2) STORED)
    PARTITION BY RANGE (id);
CREATE TABLE test_se_only_unique_1 PARTITION OF test_se_only_unique FOR VALUES FROM (0) TO (1000);
ALTER TABLE test_se_only_unique ADD UNIQUE (id, doubled);
INSERT INTO test_se_only_unique(id, val) SELECT g, g FROM generate_series(1, 500) g;
ALTER TABLE ONLY test_se_only_unique ALTER COLUMN doubled SET EXPRESSION AS (val * 3);
SELECT count(*) FROM test_se_only_unique;
SELECT assert_eq(
    :'SQLSTATE', 'XX001',
    'Known upstream defect: the index of a UNIQUE constraint over the column is left unreadable too'
);

CREATE TABLE test_se_only_pk(id int, val int, doubled int GENERATED ALWAYS AS (val * 2) STORED)
    PARTITION BY RANGE (id);
CREATE TABLE test_se_only_pk_1 PARTITION OF test_se_only_pk FOR VALUES FROM (0) TO (1000);
ALTER TABLE test_se_only_pk ADD PRIMARY KEY (id, doubled);
INSERT INTO test_se_only_pk(id, val) SELECT g, g FROM generate_series(1, 500) g;
ALTER TABLE ONLY test_se_only_pk ALTER COLUMN doubled SET EXPRESSION AS (val * 3);
SELECT count(*) FROM test_se_only_pk;
SELECT assert_eq(
    :'SQLSTATE', 'XX001',
    'Known upstream defect: the index of a PRIMARY KEY over the column is left unreadable too'
);

CREATE TABLE test_se_plain(id int GENERATED ALWAYS AS IDENTITY, val int, note int);
ALTER TABLE test_se_plain ALTER COLUMN note SET EXPRESSION AS (val * 3);
SELECT assert_eq(
    :'SQLSTATE', '55000',
    'SET EXPRESSION on a plain column fails with 55000'
);
ALTER TABLE test_se_plain ALTER COLUMN id SET EXPRESSION AS (val * 3);
SELECT assert_eq(
    :'SQLSTATE', '55000',
    'SET EXPRESSION on an identity column fails with 55000'
);

SELECT rewrite_trap_reset();
SELECT pg_relation_filenode('test_se') AS table_filenode \gset
ALTER TABLE test_se ALTER COLUMN doubled DROP EXPRESSION;
SELECT assert_false(
    rewrite_trap_fired(),
    'DROP EXPRESSION does NOT rewrite the table'
);
SELECT assert_true(
    pg_relation_filenode('test_se') = :table_filenode,
    'DROP EXPRESSION leaves the table in the same file'
);
SELECT assert_eq(
    (SELECT count(*) FROM test_se WHERE doubled = val * 3), 1000::bigint,
    'DROP EXPRESSION keeps the stored values'
);
SELECT assert_eq(
    (SELECT attgenerated::text FROM pg_attribute
     WHERE attrelid = 'test_se'::regclass AND attname = 'doubled'),
    '',
    'The column is a plain column afterwards'
);

SELECT rewrite_trap_teardown();
DROP TABLE test_se;
DROP TABLE test_se_empty;
DROP TABLE test_se_part;
DROP TABLE test_se_only;
DROP TABLE test_se_only_idx;
DROP TABLE test_se_only_include;
DROP TABLE test_se_only_partial;
DROP TABLE test_se_only_expr;
DROP TABLE test_se_only_unique;
DROP TABLE test_se_only_pk;
DROP TABLE test_se_plain;
DROP FUNCTION held_lock_modes(regclass);
