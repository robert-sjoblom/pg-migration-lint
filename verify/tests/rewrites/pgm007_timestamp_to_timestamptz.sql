-- @claim: ALTER COLUMN TYPE from timestamp to timestamptz does not rewrite the table when the session TimeZone is UTC (PGM007)
-- @claim: the same change rewrites the table when the session TimeZone is not UTC
-- @min_version: 14

SELECT rewrite_trap_setup();

CREATE TABLE test_ts_utc(id int, created_at timestamp);
INSERT INTO test_ts_utc SELECT g, timestamp '2024-01-01 12:00:00' FROM generate_series(1, 1000) g;

CREATE TABLE test_ts_other(id int, created_at timestamp);
INSERT INTO test_ts_other SELECT g, timestamp '2024-01-01 12:00:00' FROM generate_series(1, 1000) g;

SET TimeZone = 'UTC';
SELECT rewrite_trap_reset();
ALTER TABLE test_ts_utc ALTER COLUMN created_at TYPE timestamptz;

SELECT assert_false(
    rewrite_trap_fired(),
    'timestamp->timestamptz does NOT rewrite when TimeZone is UTC'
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
DROP TABLE test_ts_utc;
DROP TABLE test_ts_other;
