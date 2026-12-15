-- @claim: an ON ONLY index of a partitioned table with nothing attached is invalid, and the partition has no index
-- @claim: at TimeZone UTC, ALTER COLUMN TYPE timestamp -> timestamptz builds that index on every partition and leaves the parent's index valid (PGM007)
-- @min_version: 14

SET TimeZone = 'UTC';

CREATE TABLE test_tstz(id int NOT NULL, seen timestamp NOT NULL) PARTITION BY RANGE (id);
CREATE TABLE test_tstz_p PARTITION OF test_tstz FOR VALUES FROM (0) TO (100);
INSERT INTO test_tstz VALUES (1, '2024-01-15 12:00:00');
CREATE INDEX test_tstz_seen ON ONLY test_tstz(seen);

SELECT assert_eq(
    (SELECT count(*) FROM pg_index WHERE indrelid = 'test_tstz_p'::regclass),
    0::bigint, 'before: the partition has no index');
SELECT assert_false(
    (SELECT indisvalid FROM pg_index WHERE indexrelid = 'test_tstz_seen'::regclass),
    'before: the ON ONLY index is invalid');

ALTER TABLE test_tstz ALTER COLUMN seen TYPE timestamptz;

SELECT assert_eq(
    (SELECT count(*) FROM pg_index WHERE indrelid = 'test_tstz_p'::regclass),
    1::bigint, 'after: the partition has an index');
SELECT assert_eq(
    (SELECT count(*) FROM pg_inherits
     WHERE inhparent = 'test_tstz_seen'::regclass
       AND inhrelid IN (SELECT indexrelid FROM pg_index WHERE indrelid = 'test_tstz_p'::regclass)),
    1::bigint, 'after: the partition''s index is attached to the parent''s');
SELECT assert_true(
    (SELECT indisvalid FROM pg_index WHERE indexrelid = 'test_tstz_seen'::regclass),
    'after: the parent''s index is valid');

DROP TABLE test_tstz;
