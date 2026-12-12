-- @claim: ALTER COLUMN TYPE from timestamp to timestamptz, without a USING clause and without a precision on the new type, does not rewrite the table when the session TimeZone is UTC (PGM007)
-- @claim: the same holds for GMT, another zone with a fixed zero offset
-- @claim: that statement still rebuilds an index on the column
-- @claim: the same change rewrites the table when the session TimeZone is not UTC
-- @claim: under UTC the table is rewritten when the new type has a precision or the statement has a USING clause
-- @min_version: 14

SELECT rewrite_trap_setup();

CREATE TABLE test_ts_utc(id int, created_at timestamp);
INSERT INTO test_ts_utc SELECT g, timestamp '2024-01-01 12:00:00' FROM generate_series(1, 1000) g;
CREATE INDEX test_ts_utc_created_at ON test_ts_utc (created_at);

CREATE TABLE test_ts_gmt(id int, created_at timestamp);
INSERT INTO test_ts_gmt SELECT g, timestamp '2024-01-01 12:00:00' FROM generate_series(1, 1000) g;

CREATE TABLE test_ts_other(id int, created_at timestamp);
INSERT INTO test_ts_other SELECT g, timestamp '2024-01-01 12:00:00' FROM generate_series(1, 1000) g;

CREATE TABLE test_ts_precision(id int, created_at timestamp);
INSERT INTO test_ts_precision SELECT g, timestamp '2024-01-01 12:00:00' FROM generate_series(1, 1000) g;

CREATE TABLE test_ts_using(id int, created_at timestamp);
INSERT INTO test_ts_using SELECT g, timestamp '2024-01-01 12:00:00' FROM generate_series(1, 1000) g;

SET TimeZone = 'UTC';
CREATE TEMP TABLE _index_before AS
    SELECT pg_relation_filenode('test_ts_utc_created_at') AS filenode;
SELECT rewrite_trap_reset();
ALTER TABLE test_ts_utc ALTER COLUMN created_at TYPE timestamptz;

SELECT assert_false(
    rewrite_trap_fired(),
    'timestamp->timestamptz does NOT rewrite when TimeZone is UTC'
);

SELECT assert_true(
    (SELECT pg_relation_filenode('test_ts_utc_created_at') <> filenode FROM _index_before),
    'timestamp->timestamptz under UTC DOES rebuild an index on the column'
);

SELECT rewrite_trap_reset();
ALTER TABLE test_ts_precision ALTER COLUMN created_at TYPE timestamptz(3);

SELECT assert_true(
    rewrite_trap_fired(),
    'timestamp->timestamptz(3) DOES rewrite when TimeZone is UTC'
);

SELECT rewrite_trap_reset();
ALTER TABLE test_ts_using ALTER COLUMN created_at TYPE timestamptz USING created_at AT TIME ZONE 'UTC';

SELECT assert_true(
    rewrite_trap_fired(),
    'timestamp->timestamptz with a USING clause DOES rewrite when TimeZone is UTC'
);

SET TimeZone = 'GMT';
SELECT rewrite_trap_reset();
ALTER TABLE test_ts_gmt ALTER COLUMN created_at TYPE timestamptz;

SELECT assert_false(
    rewrite_trap_fired(),
    'timestamp->timestamptz does NOT rewrite when TimeZone is GMT'
);

SET TimeZone = 'Europe/Stockholm';
SELECT rewrite_trap_reset();
ALTER TABLE test_ts_other ALTER COLUMN created_at TYPE timestamptz;

SELECT assert_true(
    rewrite_trap_fired(),
    'timestamp->timestamptz DOES rewrite when TimeZone is not UTC'
);

RESET TimeZone;
SELECT rewrite_trap_teardown();
DROP TABLE _index_before;
DROP TABLE test_ts_utc;
DROP TABLE test_ts_gmt;
DROP TABLE test_ts_other;
DROP TABLE test_ts_precision;
DROP TABLE test_ts_using;
