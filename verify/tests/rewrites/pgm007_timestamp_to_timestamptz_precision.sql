-- @claim: with the session's TimeZone at UTC, ALTER COLUMN TYPE timestamp(p) -> timestamptz(q) keeps the table when the new type has no precision or precision 6, whatever precision the old type has (PGM007)
-- @claim: with any lower new precision, 0 to 5, the table is rewritten at UTC too, also when the old type has the same or a lower precision
-- @claim: timestamptz(7) is reduced to precision 6 and keeps the table
-- @min_version: 14

SET TimeZone = 'UTC';

CREATE FUNCTION with_precision(type_name text, type_precision text) RETURNS text
LANGUAGE sql AS $$
    SELECT CASE
        WHEN type_precision = 'none' THEN type_name
        WHEN type_name = 'timestamp with time zone' THEN format('timestamp(%s) with time zone', type_precision)
        ELSE format('%s(%s)', type_name, type_precision)
    END;
$$;

CREATE FUNCTION table_kept_by_retype(old_type text, new_type text) RETURNS bool
LANGUAGE plpgsql AS $$
DECLARE
    table_before oid;
BEGIN
    DROP TABLE IF EXISTS test_tstz_precision;
    EXECUTE format('CREATE TABLE test_tstz_precision(id int, seen %s)', old_type);
    INSERT INTO test_tstz_precision VALUES (1, '2024-01-15 12:00:00'), (2, '2024-07-15 12:00:00.123456');
    table_before := pg_relation_filenode(to_regclass('test_tstz_precision'));

    EXECUTE format('ALTER TABLE test_tstz_precision ALTER COLUMN seen TYPE %s', new_type);

    RETURN pg_relation_filenode(to_regclass('test_tstz_precision')) = table_before;
END;
$$;

CREATE TABLE retyped AS
SELECT old_precision, new_spelling, new_precision,
       table_kept_by_retype(
           with_precision('timestamp', old_precision),
           with_precision(new_spelling, new_precision)
       ) AS table_kept
FROM unnest(ARRAY['none', '0', '3', '4', '5', '6']) AS old_precision,
     unnest(ARRAY['timestamptz', 'timestamp with time zone']) AS new_spelling,
     unnest(ARRAY['none', '0', '1', '2', '3', '4', '5', '6', '7']) AS new_precision;

SELECT assert_eq((SELECT count(*) FROM retyped), 108::bigint, 'every combination was tried');

SELECT assert_eq(
    (SELECT string_agg(new_precision, ',' ORDER BY new_precision)
     FROM retyped
     WHERE old_precision = old.precision AND new_spelling = new.spelling AND table_kept),
    '6,7,none',
    format('timestamp, old precision %s -> %s: only new precision none, 6 and 7 keep the table at UTC', old.precision, new.spelling)
)
FROM unnest(ARRAY['none', '0', '3', '4', '5', '6']) AS old(precision),
     unnest(ARRAY['timestamptz', 'timestamp with time zone']) AS new(spelling);

SELECT assert_eq(
    (SELECT string_agg(new_precision, ',' ORDER BY new_precision)
     FROM retyped
     WHERE old_precision = old.precision AND new_spelling = new.spelling AND NOT table_kept),
    '0,1,2,3,4,5',
    format('timestamp, old precision %s -> %s: new precision 0 to 5 rewrites the table at UTC', old.precision, new.spelling)
)
FROM unnest(ARRAY['none', '0', '3', '4', '5', '6']) AS old(precision),
     unnest(ARRAY['timestamptz', 'timestamp with time zone']) AS new(spelling);

CREATE TABLE test_tstz_reduced(seen timestamptz(7));
SELECT assert_eq(
    (SELECT format_type(atttypid, atttypmod) FROM pg_attribute
     WHERE attrelid = 'test_tstz_reduced'::regclass AND attname = 'seen'),
    'timestamp(6) with time zone',
    'timestamptz(7) is stored as precision 6'
);

DROP TABLE test_tstz_reduced;
DROP TABLE retyped;
DROP TABLE test_tstz_precision;
DROP FUNCTION table_kept_by_retype(text, text);
DROP FUNCTION with_precision(text, text);
