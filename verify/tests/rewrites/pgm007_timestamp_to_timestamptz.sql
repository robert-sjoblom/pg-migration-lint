-- @claim: ALTER COLUMN TYPE timestamp -> timestamptz keeps the table but rebuilds the column's index when the session's TimeZone is UTC (PGM007)
-- @claim: the same holds for other names of UTC: GMT, Etc/UTC, Zulu and +00
-- @claim: with a zone that has rules of its own the table is rewritten: Europe/Stockholm, and also Europe/London and Atlantic/Reykjavik, whose offset can be zero
-- @min_version: 14

CREATE FUNCTION retype_under(zone text, OUT table_kept bool, OUT index_kept bool)
LANGUAGE plpgsql AS $$
DECLARE
    table_before oid;
    index_before oid;
BEGIN
    DROP TABLE IF EXISTS test_tstz;
    CREATE TABLE test_tstz(id int, seen timestamp);
    INSERT INTO test_tstz VALUES (1, '2024-01-15 12:00:00'), (2, '2024-07-15 12:00:00');
    CREATE INDEX test_tstz_seen ON test_tstz(seen);
    table_before := pg_relation_filenode(to_regclass('test_tstz'));
    index_before := pg_relation_filenode(to_regclass('test_tstz_seen'));

    PERFORM set_config('TimeZone', zone, false);
    ALTER TABLE test_tstz ALTER COLUMN seen TYPE timestamptz;

    table_kept := pg_relation_filenode(to_regclass('test_tstz')) = table_before;
    index_kept := pg_relation_filenode(to_regclass('test_tstz_seen')) = index_before;
END;
$$;

CREATE TABLE retyped AS
SELECT zone, r.table_kept, r.index_kept
FROM unnest(ARRAY[
    'UTC', 'GMT', 'Etc/UTC', 'Zulu', '+00',
    'Europe/Stockholm', 'Europe/London', 'Atlantic/Reykjavik'
]) AS zone,
LATERAL retype_under(zone) AS r;

SELECT assert_eq((SELECT count(*) FROM retyped), 8::bigint, 'every zone was tried');

SELECT assert_true((SELECT table_kept FROM retyped WHERE zone = 'UTC'), 'TimeZone UTC: table filenode unchanged (no rewrite)');
SELECT assert_false((SELECT index_kept FROM retyped WHERE zone = 'UTC'), 'TimeZone UTC: index filenode changes (rebuilt)');

SELECT assert_true((SELECT table_kept FROM retyped WHERE zone = 'GMT'), 'TimeZone GMT: table filenode unchanged (no rewrite)');
SELECT assert_false((SELECT index_kept FROM retyped WHERE zone = 'GMT'), 'TimeZone GMT: index filenode changes (rebuilt)');

SELECT assert_true((SELECT table_kept FROM retyped WHERE zone = 'Etc/UTC'), 'TimeZone Etc/UTC: table filenode unchanged (no rewrite)');
SELECT assert_false((SELECT index_kept FROM retyped WHERE zone = 'Etc/UTC'), 'TimeZone Etc/UTC: index filenode changes (rebuilt)');

SELECT assert_true((SELECT table_kept FROM retyped WHERE zone = 'Zulu'), 'TimeZone Zulu: table filenode unchanged (no rewrite)');
SELECT assert_false((SELECT index_kept FROM retyped WHERE zone = 'Zulu'), 'TimeZone Zulu: index filenode changes (rebuilt)');

SELECT assert_true((SELECT table_kept FROM retyped WHERE zone = '+00'), 'TimeZone +00: table filenode unchanged (no rewrite)');
SELECT assert_false((SELECT index_kept FROM retyped WHERE zone = '+00'), 'TimeZone +00: index filenode changes (rebuilt)');

SELECT assert_false((SELECT table_kept FROM retyped WHERE zone = 'Europe/Stockholm'), 'TimeZone Europe/Stockholm: table filenode changes (rewrite)');
SELECT assert_false((SELECT index_kept FROM retyped WHERE zone = 'Europe/Stockholm'), 'TimeZone Europe/Stockholm: index filenode changes (rebuilt)');

SELECT assert_false((SELECT table_kept FROM retyped WHERE zone = 'Europe/London'), 'TimeZone Europe/London: table filenode changes (rewrite)');
SELECT assert_false((SELECT index_kept FROM retyped WHERE zone = 'Europe/London'), 'TimeZone Europe/London: index filenode changes (rebuilt)');

SELECT assert_false((SELECT table_kept FROM retyped WHERE zone = 'Atlantic/Reykjavik'), 'TimeZone Atlantic/Reykjavik: table filenode changes (rewrite)');
SELECT assert_false((SELECT index_kept FROM retyped WHERE zone = 'Atlantic/Reykjavik'), 'TimeZone Atlantic/Reykjavik: index filenode changes (rebuilt)');

DROP TABLE retyped;
DROP TABLE test_tstz;
DROP FUNCTION retype_under(text);
