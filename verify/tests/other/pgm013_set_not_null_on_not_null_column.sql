-- @claim: SET NOT NULL on a column that is already NOT NULL scans nothing; on a nullable column it scans the table (PGM013)
-- @min_version: 14

CREATE TABLE snn (a int NOT NULL, v text);
INSERT INTO snn SELECT g, 'x' FROM generate_series(1, 1000) g;

-- pg_stat_get_xact_numscans counts the sequential scans this session has
-- started on the table and not yet reported to the statistics collector, so
-- each claim compares the count before and after its statement.
BEGIN;
SELECT pg_stat_get_xact_numscans('snn'::regclass) AS scans_at_start \gset
ALTER TABLE snn ALTER COLUMN a SET NOT NULL;
SELECT pg_stat_get_xact_numscans('snn'::regclass) AS scans_after_no_op \gset
ALTER TABLE snn ALTER COLUMN v SET NOT NULL;
SELECT pg_stat_get_xact_numscans('snn'::regclass) AS scans_after_nullable \gset
COMMIT;
SELECT assert_eq(
    (:scans_after_no_op - :scans_at_start)::bigint, 0::bigint,
    'SET NOT NULL on a column that is already NOT NULL scans nothing'
);
SELECT assert_eq(
    (:scans_after_nullable - :scans_after_no_op)::bigint, 1::bigint,
    'SET NOT NULL on a nullable column scans the table'
);
