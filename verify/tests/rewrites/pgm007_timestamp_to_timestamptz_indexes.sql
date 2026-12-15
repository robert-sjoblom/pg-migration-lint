-- @claim: at TimeZone UTC, ALTER COLUMN TYPE timestamp -> timestamptz keeps the table and rebuilds every index that has the column as a key, in an expression or in its WHERE (PGM007)
-- @claim: that covers btree, hash and brin indexes, the index behind a PRIMARY KEY, UNIQUE or EXCLUDE constraint, and the index of each partition
-- @claim: an index with the column only in INCLUDE is kept, and so is an index that does not use the column
-- @claim: an index expression or WHERE that is not immutable for timestamptz makes the statement fail (42P17)
-- @claim: a column in the partition key cannot change type (42P16)
-- @claim: an index that only a partition has is rebuilt, also on a partition of a partition
-- @claim: the index of a partitioned table has no storage of its own, ON ONLY or not
-- @claim: DROP CONSTRAINT in the same statement drops the constraint's index and rebuilds nothing, in either subcommand order
-- @claim: ADD CONSTRAINT ... UNIQUE in the same statement builds its index once
-- @claim: an EXCLUDE constraint with the column only in its WHERE has its index rebuilt
-- @min_version: 14

SET TimeZone = 'UTC';

CREATE FUNCTION retype_seen(
    setup text,
    watched_table text,
    watched_index text,
    retype text DEFAULT 'ALTER TABLE test_tstz ALTER COLUMN seen TYPE timestamptz'
) RETURNS text
LANGUAGE plpgsql AS $$
DECLARE
    table_before oid;
    index_before oid;
    index_existed bool;
BEGIN
    DROP TABLE IF EXISTS test_tstz CASCADE;
    EXECUTE setup;
    table_before := pg_relation_filenode(to_regclass(watched_table));
    index_before := pg_relation_filenode(to_regclass(watched_index));
    index_existed := to_regclass(watched_index) IS NOT NULL;

    BEGIN
        EXECUTE retype;
    EXCEPTION WHEN OTHERS THEN
        RETURN 'rejected with ' || SQLSTATE;
    END;

    RETURN format(
        'table %s, index %s',
        CASE WHEN pg_relation_filenode(to_regclass(watched_table)) = table_before THEN 'kept' ELSE 'rewritten' END,
        CASE
            WHEN to_regclass(watched_index) IS NULL THEN 'gone'
            WHEN NOT index_existed THEN 'created'
            WHEN index_before IS NULL AND pg_relation_filenode(to_regclass(watched_index)) IS NULL THEN 'has no storage'
            WHEN pg_relation_filenode(to_regclass(watched_index)) = index_before THEN 'kept'
            ELSE 'rebuilt'
        END
    );
END;
$$;

CREATE FUNCTION retype_seen_with(
    index_ddl text,
    watched_index text,
    retype text DEFAULT 'ALTER TABLE test_tstz ALTER COLUMN seen TYPE timestamptz'
) RETURNS text
LANGUAGE sql AS $$
    SELECT retype_seen(
        'CREATE TABLE test_tstz(id int NOT NULL, other int NOT NULL, seen timestamp NOT NULL);'
        || 'INSERT INTO test_tstz VALUES (1, 1, ''2024-01-15 12:00:00''), (2, 2, ''2024-07-15 12:00:00'');'
        || index_ddl,
        'test_tstz',
        watched_index,
        retype
    );
$$;

SELECT assert_eq(
    retype_seen_with('CREATE INDEX i ON test_tstz(seen)', 'i'),
    'table kept, index rebuilt', 'btree key column');

SELECT assert_eq(
    retype_seen_with('CREATE INDEX i ON test_tstz(other, seen)', 'i'),
    'table kept, index rebuilt', 'second key column of a btree');

SELECT assert_eq(
    retype_seen_with('CREATE UNIQUE INDEX i ON test_tstz(seen)', 'i'),
    'table kept, index rebuilt', 'unique index');

SELECT assert_eq(
    retype_seen_with('CREATE INDEX i ON test_tstz USING hash (seen)', 'i'),
    'table kept, index rebuilt', 'hash index');

SELECT assert_eq(
    retype_seen_with('CREATE INDEX i ON test_tstz USING brin (seen)', 'i'),
    'table kept, index rebuilt', 'brin index');

SELECT assert_eq(
    retype_seen_with('CREATE INDEX i ON test_tstz((seen IS NULL))', 'i'),
    'table kept, index rebuilt', 'expression over the column');

SELECT assert_eq(
    retype_seen_with('CREATE INDEX i ON test_tstz(other) WHERE seen IS NOT NULL', 'i'),
    'table kept, index rebuilt', 'column only in WHERE');

SELECT assert_eq(
    retype_seen_with('CREATE INDEX i ON test_tstz(seen) WHERE other > 0', 'i'),
    'table kept, index rebuilt', 'key column, WHERE on another column');

SELECT assert_eq(
    retype_seen_with('ALTER TABLE test_tstz ADD CONSTRAINT i PRIMARY KEY (id, seen)', 'i'),
    'table kept, index rebuilt', 'PRIMARY KEY with the column');

SELECT assert_eq(
    retype_seen_with('ALTER TABLE test_tstz ADD CONSTRAINT i UNIQUE (seen)', 'i'),
    'table kept, index rebuilt', 'UNIQUE constraint on the column');

SELECT assert_eq(
    retype_seen_with('ALTER TABLE test_tstz ADD CONSTRAINT i EXCLUDE USING btree (seen WITH =)', 'i'),
    'table kept, index rebuilt', 'EXCLUDE constraint on the column');

SELECT assert_eq(
    retype_seen_with('CREATE INDEX i ON test_tstz(other) INCLUDE (seen)', 'i'),
    'table kept, index kept', 'column only in INCLUDE');

SELECT assert_eq(
    retype_seen_with('ALTER TABLE test_tstz ADD CONSTRAINT i UNIQUE (other) INCLUDE (seen)', 'i'),
    'table kept, index kept', 'UNIQUE constraint with the column only in INCLUDE');

SELECT assert_eq(
    retype_seen_with('CREATE INDEX i ON test_tstz(other)', 'i'),
    'table kept, index kept', 'index on another column');

SELECT assert_eq(
    retype_seen_with('CREATE INDEX on_seen ON test_tstz(seen); CREATE INDEX i ON test_tstz(other)', 'i'),
    'table kept, index kept', 'index on another column, beside one on the column');

SELECT assert_eq(
    retype_seen_with('CREATE INDEX on_seen ON test_tstz(seen); CREATE INDEX i ON test_tstz((other + 1)) WHERE id > 0', 'i'),
    'table kept, index kept', 'expression and WHERE over other columns, beside one on the column');

SELECT assert_eq(
    retype_seen_with('ALTER TABLE test_tstz ADD CONSTRAINT i UNIQUE (other)', 'i'),
    'table kept, index kept', 'UNIQUE constraint on another column');

SELECT assert_eq(
    retype_seen_with('CREATE INDEX i ON test_tstz(date_trunc(''day'', seen))', 'i'),
    'rejected with 42P17', 'date_trunc over the column, stable for timestamptz');

SELECT assert_eq(
    retype_seen_with('CREATE INDEX i ON test_tstz((seen::date))', 'i'),
    'rejected with 42P17', 'cast of the column to date, stable for timestamptz');

SELECT assert_eq(
    retype_seen_with('CREATE INDEX i ON test_tstz(other) WHERE seen > ''2024-01-01''', 'i'),
    'rejected with 42P17', 'WHERE compares the column with a timestamp literal, stable for timestamptz');

SELECT assert_eq(
    retype_seen(
        'CREATE TABLE test_tstz(id int NOT NULL, seen timestamp NOT NULL) PARTITION BY RANGE (id);'
        || 'CREATE TABLE test_tstz_p PARTITION OF test_tstz FOR VALUES FROM (0) TO (100);'
        || 'INSERT INTO test_tstz VALUES (1, ''2024-01-15 12:00:00'');'
        || 'CREATE INDEX i ON test_tstz(seen)',
        'test_tstz_p', 'test_tstz_p_seen_idx'),
    'table kept, index rebuilt', 'partition: its part of the parent''s index on the column');

SELECT assert_eq(
    retype_seen(
        'CREATE TABLE test_tstz(id int NOT NULL, seen timestamp NOT NULL) PARTITION BY RANGE (id);'
        || 'CREATE TABLE test_tstz_p PARTITION OF test_tstz FOR VALUES FROM (0) TO (100);'
        || 'INSERT INTO test_tstz VALUES (1, ''2024-01-15 12:00:00'');'
        || 'CREATE INDEX i ON test_tstz_p(seen)',
        'test_tstz_p', 'i'),
    'table kept, index rebuilt', 'partition: its own index on the column');

SELECT assert_eq(
    retype_seen(
        'CREATE TABLE test_tstz(id int NOT NULL, seen timestamp NOT NULL) PARTITION BY RANGE (id);'
        || 'CREATE TABLE test_tstz_p PARTITION OF test_tstz FOR VALUES FROM (0) TO (100);'
        || 'INSERT INTO test_tstz VALUES (1, ''2024-01-15 12:00:00'');'
        || 'CREATE INDEX i ON test_tstz(id)',
        'test_tstz_p', 'test_tstz_p_id_idx'),
    'table kept, index kept', 'partition: its part of the parent''s index on another column');

SELECT assert_eq(
    retype_seen(
        'CREATE TABLE test_tstz(id int NOT NULL, seen timestamp NOT NULL) PARTITION BY RANGE (seen);'
        || 'CREATE TABLE test_tstz_p PARTITION OF test_tstz FOR VALUES FROM (''2024-01-01'') TO (''2025-01-01'');'
        || 'INSERT INTO test_tstz VALUES (1, ''2024-01-15 12:00:00'');'
        || 'CREATE INDEX i ON test_tstz(seen)',
        'test_tstz_p', 'test_tstz_p_seen_idx'),
    'rejected with 42P16', 'the column is the partition key');

SELECT assert_eq(
    retype_seen(
        'CREATE TABLE test_tstz(id int NOT NULL, seen timestamp NOT NULL) PARTITION BY RANGE ((seen IS NULL));'
        || 'CREATE TABLE test_tstz_p PARTITION OF test_tstz DEFAULT;'
        || 'INSERT INTO test_tstz VALUES (1, ''2024-01-15 12:00:00'');'
        || 'CREATE INDEX i ON test_tstz(id)',
        'test_tstz_p', 'test_tstz_p_id_idx'),
    'rejected with 42P16', 'the column is in a partition key expression');

SELECT assert_eq(
    retype_seen(
        'CREATE TABLE test_tstz(id int NOT NULL, seen timestamp NOT NULL) PARTITION BY RANGE (id);'
        || 'CREATE TABLE test_tstz_p PARTITION OF test_tstz FOR VALUES FROM (0) TO (100) PARTITION BY RANGE (id);'
        || 'CREATE TABLE test_tstz_p_leaf PARTITION OF test_tstz_p FOR VALUES FROM (0) TO (50);'
        || 'INSERT INTO test_tstz VALUES (1, ''2024-01-15 12:00:00'');'
        || 'CREATE INDEX i ON test_tstz_p_leaf(seen)',
        'test_tstz_p_leaf', 'i'),
    'table kept, index rebuilt', 'partition of a partition: its own index on the column');

SELECT assert_eq(
    retype_seen(
        'CREATE TABLE test_tstz(id int NOT NULL, seen timestamp NOT NULL) PARTITION BY RANGE (id);'
        || 'CREATE TABLE test_tstz_p PARTITION OF test_tstz FOR VALUES FROM (0) TO (100) PARTITION BY RANGE (id);'
        || 'CREATE TABLE test_tstz_p_leaf PARTITION OF test_tstz_p FOR VALUES FROM (0) TO (50);'
        || 'INSERT INTO test_tstz VALUES (1, ''2024-01-15 12:00:00'');'
        || 'CREATE INDEX i ON test_tstz(seen)',
        'test_tstz_p_leaf', 'test_tstz_p_leaf_seen_idx'),
    'table kept, index rebuilt', 'partition of a partition: its part of the top parent''s index on the column');

SELECT assert_eq(
    retype_seen(
        'CREATE TABLE test_tstz(id int NOT NULL, seen timestamp NOT NULL) PARTITION BY RANGE (id);'
        || 'CREATE TABLE test_tstz_p PARTITION OF test_tstz FOR VALUES FROM (0) TO (100);'
        || 'INSERT INTO test_tstz VALUES (1, ''2024-01-15 12:00:00'');'
        || 'CREATE INDEX i ON test_tstz(seen)',
        'test_tstz_p', 'i'),
    'table kept, index has no storage', 'partitioned table: its own index on the column');

SELECT assert_eq(
    retype_seen(
        'CREATE TABLE test_tstz(id int NOT NULL, seen timestamp NOT NULL) PARTITION BY RANGE (id);'
        || 'CREATE TABLE test_tstz_p PARTITION OF test_tstz FOR VALUES FROM (0) TO (100);'
        || 'INSERT INTO test_tstz VALUES (1, ''2024-01-15 12:00:00'');'
        || 'CREATE INDEX i ON ONLY test_tstz(seen)',
        'test_tstz_p', 'i'),
    'table kept, index has no storage', 'partitioned table: its ON ONLY index on the column, nothing attached');

SELECT assert_eq(
    retype_seen_with(
        'ALTER TABLE test_tstz ADD CONSTRAINT i UNIQUE (seen)', 'i',
        'ALTER TABLE test_tstz DROP CONSTRAINT i, ALTER COLUMN seen TYPE timestamptz'),
    'table kept, index gone', 'DROP CONSTRAINT before ALTER COLUMN TYPE in one statement');

SELECT assert_eq(
    retype_seen_with(
        'ALTER TABLE test_tstz ADD CONSTRAINT i UNIQUE (seen)', 'i',
        'ALTER TABLE test_tstz ALTER COLUMN seen TYPE timestamptz, DROP CONSTRAINT i'),
    'table kept, index gone', 'DROP CONSTRAINT after ALTER COLUMN TYPE in one statement');

SELECT assert_eq(
    retype_seen_with(
        'SELECT 1', 'i',
        'ALTER TABLE test_tstz ADD CONSTRAINT i UNIQUE (seen), ALTER COLUMN seen TYPE timestamptz'),
    'table kept, index created', 'ADD CONSTRAINT UNIQUE before ALTER COLUMN TYPE in one statement');

SELECT assert_eq(
    (SELECT opcname::text FROM pg_index JOIN pg_opclass ON pg_opclass.oid = indclass[0] WHERE indexrelid = 'i'::regclass),
    'timestamptz_ops', 'the index of that ADD CONSTRAINT is built on the new type');

SELECT assert_eq(
    retype_seen_with(
        'ALTER TABLE test_tstz ADD CONSTRAINT i EXCLUDE USING btree (other WITH =) WHERE (seen IS NOT NULL)', 'i',
        'ALTER TABLE test_tstz ALTER COLUMN seen TYPE timestamptz'),
    'table kept, index rebuilt', 'EXCLUDE constraint with the column only in its WHERE');

DROP TABLE test_tstz;
DROP FUNCTION retype_seen_with(text, text, text);
DROP FUNCTION retype_seen(text, text, text, text);
