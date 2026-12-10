-- @claim: CREATE INDEX ON ONLY on a table that is not partitioned builds an ordinary valid index: ONLY changes nothing (PGM001)
-- @claim: The build takes the same SHARE lock on the table as without ONLY
-- @claim: The same holds for a partition that is not itself partitioned
-- @min_version: 14

CREATE TABLE plain_only(id int, val text);
INSERT INTO plain_only SELECT g, md5(g::text) FROM generate_series(1, 1000) g;

BEGIN;
CREATE INDEX plain_only_val_idx ON ONLY plain_only (val);
SELECT assert_eq(
    (SELECT string_agg(mode, ',' ORDER BY mode) FROM pg_locks
      WHERE relation = 'plain_only'::regclass AND pid = pg_backend_pid()),
    'ShareLock',
    'CREATE INDEX ON ONLY on a plain table holds a SHARE lock on the table'
);
COMMIT;

SELECT assert_true(
    (SELECT indisvalid AND indisready FROM pg_index WHERE indexrelid = 'plain_only_val_idx'::regclass),
    'ON ONLY index on a plain table is valid and ready'
);

CREATE TABLE plain_without_only(id int, val text);
BEGIN;
CREATE INDEX plain_without_only_val_idx ON plain_without_only (val);
SELECT assert_eq(
    (SELECT string_agg(mode, ',' ORDER BY mode) FROM pg_locks
      WHERE relation = 'plain_without_only'::regclass AND pid = pg_backend_pid()),
    'ShareLock',
    'CREATE INDEX without ONLY holds the same SHARE lock'
);
COMMIT;

CREATE TABLE parted_only(id int, val text) PARTITION BY RANGE (id);
CREATE TABLE parted_only_1 PARTITION OF parted_only FOR VALUES FROM (0) TO (1000);
INSERT INTO parted_only SELECT g, md5(g::text) FROM generate_series(1, 999) g;

CREATE INDEX parted_only_1_val_idx ON ONLY parted_only_1 (val);
SELECT assert_true(
    (SELECT indisvalid AND indisready FROM pg_index WHERE indexrelid = 'parted_only_1_val_idx'::regclass),
    'ON ONLY index on a leaf partition is valid and ready'
);

CREATE INDEX parted_only_val_idx ON ONLY parted_only (val);
SELECT assert_false(
    (SELECT indisvalid FROM pg_index WHERE indexrelid = 'parted_only_val_idx'::regclass),
    'ON ONLY index on the partitioned parent is invalid, for contrast'
);
