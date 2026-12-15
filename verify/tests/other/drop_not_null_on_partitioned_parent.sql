-- @claim: DROP NOT NULL on a partitioned table makes the column nullable in every partition, at every level, also in an attached table that declared the column NOT NULL itself
-- @claim: A detached partition and a table attached afterwards keep the column NOT NULL
-- @claim: SET NOT NULL on a partition whose column the parent's DROP NOT NULL made nullable scans the partition once (PGM013)
-- @claim: ALTER TABLE ONLY parent ... DROP NOT NULL leaves the partitions NOT NULL: PostgreSQL 14 to 17 reject it (42P16) and change nothing, 18 and later make the parent's column nullable
-- @claim: SET NOT NULL on a partitioned table makes the column NOT NULL in every partition, at every level
-- @claim: DROP NOT NULL and SET NOT NULL of one column of a partitioned table in one statement, in either order, leave the parent's column NOT NULL; the partitions' columns end nullable on PostgreSQL 14 to 17 and NOT NULL from 18
-- @min_version: 14

CREATE FUNCTION is_not_null(rel text, col text) RETURNS bool LANGUAGE sql AS $$
    SELECT attnotnull FROM pg_attribute WHERE attrelid = rel::regclass AND attname = col
$$;

CREATE FUNCTION scans(rel text) RETURNS bigint LANGUAGE sql AS $$
    SELECT pg_stat_get_xact_numscans(rel::regclass)
$$;

CREATE TABLE dnn (id int NOT NULL, v text NOT NULL) PARTITION BY RANGE (id);
CREATE TABLE dnn_low PARTITION OF dnn FOR VALUES FROM (0) TO (1000);
CREATE TABLE dnn_mid PARTITION OF dnn FOR VALUES FROM (1000) TO (2000) PARTITION BY RANGE (id);
CREATE TABLE dnn_mid_leaf PARTITION OF dnn_mid FOR VALUES FROM (1000) TO (2000);
CREATE TABLE dnn_detached PARTITION OF dnn FOR VALUES FROM (2000) TO (3000);
ALTER TABLE dnn DETACH PARTITION dnn_detached;
CREATE TABLE dnn_attached (id int NOT NULL, v text NOT NULL);
ALTER TABLE dnn ATTACH PARTITION dnn_attached FOR VALUES FROM (4000) TO (5000);
INSERT INTO dnn SELECT g, 'x' FROM generate_series(1, 500) g;

ALTER TABLE dnn ALTER COLUMN v DROP NOT NULL;
SELECT assert_false(is_not_null('dnn', 'v'), 'DROP NOT NULL makes the partitioned table''s column nullable');
SELECT assert_false(is_not_null('dnn_low', 'v'), 'and the column of its partition');
SELECT assert_false(is_not_null('dnn_mid', 'v'), 'and the column of a partitioned partition');
SELECT assert_false(is_not_null('dnn_mid_leaf', 'v'), 'and the column of a partition two levels down');
SELECT assert_false(is_not_null('dnn_attached', 'v'), 'and the column of an attached table that declared it NOT NULL itself');
SELECT assert_true(is_not_null('dnn_detached', 'v'), 'A partition detached before keeps the column NOT NULL');

CREATE TABLE dnn_late (id int NOT NULL, v text NOT NULL);
ALTER TABLE dnn ATTACH PARTITION dnn_late FOR VALUES FROM (3000) TO (4000);
SELECT assert_true(is_not_null('dnn_late', 'v'), 'A table attached afterwards keeps the column NOT NULL');

BEGIN;
SELECT scans('dnn_low') AS before_set \gset
ALTER TABLE dnn_low ALTER COLUMN v SET NOT NULL;
SELECT scans('dnn_low') AS after_set \gset
COMMIT;
SELECT assert_eq((:after_set - :before_set)::bigint, 1::bigint,
    'SET NOT NULL on the partition scans it once after the parent''s DROP NOT NULL');

CREATE TABLE dnn_only (id int NOT NULL, v text NOT NULL) PARTITION BY RANGE (id);
CREATE TABLE dnn_only_low PARTITION OF dnn_only FOR VALUES FROM (0) TO (1000);
SELECT current_setting('server_version_num')::int >= 180000 AS accepts_only \gset
ALTER TABLE ONLY dnn_only ALTER COLUMN v DROP NOT NULL;
SELECT assert_eq(:'LAST_ERROR_SQLSTATE', CASE WHEN :'accepts_only' THEN '00000' ELSE '42P16' END,
    'ONLY parent DROP NOT NULL is rejected with 42P16 on PostgreSQL 14 to 17 and accepted from 18');
SELECT assert_eq(is_not_null('dnn_only', 'v')::text, (NOT :'accepts_only')::text,
    'ONLY parent DROP NOT NULL makes the parent''s column nullable where it is accepted');
SELECT assert_true(is_not_null('dnn_only_low', 'v'), 'ONLY parent DROP NOT NULL leaves the partition''s column NOT NULL');

CREATE TABLE dnn_back (id int NOT NULL, v text NOT NULL) PARTITION BY RANGE (id);
CREATE TABLE dnn_back_mid PARTITION OF dnn_back FOR VALUES FROM (0) TO (1000) PARTITION BY RANGE (id);
CREATE TABLE dnn_back_leaf PARTITION OF dnn_back_mid FOR VALUES FROM (0) TO (1000);
ALTER TABLE dnn_back ALTER COLUMN v DROP NOT NULL;
ALTER TABLE dnn_back ALTER COLUMN v SET NOT NULL;
SELECT assert_true(
    is_not_null('dnn_back', 'v') AND is_not_null('dnn_back_mid', 'v') AND is_not_null('dnn_back_leaf', 'v'),
    'SET NOT NULL on the partitioned table makes the column NOT NULL in its partitions at every level');

CREATE FUNCTION not_null_on(VARIADIC rels text[]) RETURNS text LANGUAGE sql AS $$
    SELECT string_agg(is_not_null(rel, 'v')::text, ',' ORDER BY ordinality)
    FROM unnest(rels) WITH ORDINALITY AS listed(rel, ordinality)
$$;
SELECT CASE WHEN :'accepts_only' THEN 'true,true,true' ELSE 'true,false,false' END AS after_both \gset

ALTER TABLE dnn_back ALTER COLUMN v SET NOT NULL, ALTER COLUMN v DROP NOT NULL;
SELECT assert_eq(not_null_on('dnn_back', 'dnn_back_mid', 'dnn_back_leaf'), :'after_both',
    'SET NOT NULL then DROP NOT NULL in one statement: the parent stays NOT NULL, the partitions end nullable on PostgreSQL 14 to 17 and NOT NULL from 18');
ALTER TABLE dnn_back ALTER COLUMN v SET NOT NULL;
ALTER TABLE dnn_back ALTER COLUMN v DROP NOT NULL, ALTER COLUMN v SET NOT NULL;
SELECT assert_eq(not_null_on('dnn_back', 'dnn_back_mid', 'dnn_back_leaf'), :'after_both',
    'DROP NOT NULL then SET NOT NULL in one statement: the same');
