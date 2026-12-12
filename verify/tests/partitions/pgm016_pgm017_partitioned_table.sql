-- @claim: ADD PRIMARY KEY / ADD UNIQUE ... USING INDEX on a partitioned table fails with 0A000 (PGM016, PGM017)
-- @claim: CREATE UNIQUE INDEX CONCURRENTLY on a partitioned table fails and creates nothing
-- @claim: ADD PRIMARY KEY / ADD UNIQUE on a partitioned table holds ACCESS EXCLUSIVE on the parent and builds an index on each partition; a partition is locked SHARE up to PostgreSQL 17 and ACCESS EXCLUSIVE from 18
-- @claim: ADD PRIMARY KEY locks a partition ACCESS EXCLUSIVE on every version when a key column is nullable there
-- @claim: ALTER TABLE ONLY parent ADD PRIMARY KEY / ADD UNIQUE locks no partition, builds nothing and leaves the parent index invalid
-- @claim: A partition's own constraint, added with USING INDEX on an index built CONCURRENTLY, can be attached with ALTER INDEX ... ATTACH PARTITION; a plain unique index cannot; once every partition is attached the parent index is valid
-- @claim: ALTER TABLE ONLY parent ADD PRIMARY KEY fails when a key column is not already NOT NULL on the partitions
-- @min_version: 14

CREATE FUNCTION statement_error(stmt text) RETURNS text
LANGUAGE plpgsql AS $$
BEGIN
    EXECUTE stmt;
    RETURN '<no error>';
EXCEPTION WHEN OTHERS THEN
    RETURN SQLSTATE || ' ' || SQLERRM;
END;
$$;

CREATE FUNCTION statement_sqlstate(stmt text) RETURNS text
LANGUAGE plpgsql AS $$
BEGIN
    EXECUTE stmt;
    RETURN '<no error>';
EXCEPTION WHEN OTHERS THEN
    RETURN SQLSTATE;
END;
$$;

CREATE FUNCTION locks_held_on(tbl text) RETURNS text
LANGUAGE sql AS $$
    SELECT coalesce(string_agg(mode, ',' ORDER BY mode), '<none>') FROM pg_locks
     WHERE relation = to_regclass(tbl) AND pid = pg_backend_pid();
$$;

CREATE FUNCTION index_is_valid(idx text) RETURNS bool
LANGUAGE sql AS $$
    SELECT indisvalid FROM pg_index WHERE indexrelid = to_regclass(idx);
$$;

CREATE TABLE events(id int NOT NULL, at int NOT NULL, email text) PARTITION BY RANGE (at);
CREATE TABLE events_1 PARTITION OF events FOR VALUES FROM (0) TO (100);
CREATE TABLE events_2 PARTITION OF events FOR VALUES FROM (100) TO (200);
INSERT INTO events SELECT g, g, g::text FROM generate_series(1, 199) g;

-- CONCURRENTLY cannot run inside a function, so the statement runs bare and
-- psql carries on after its error ("cannot create index on partitioned table
-- "events" concurrently"); the assertion is that it created nothing.
CREATE UNIQUE INDEX CONCURRENTLY events_uq ON events (id, at);
SELECT assert_true(to_regclass('events_uq') IS NULL,
    'CREATE UNIQUE INDEX CONCURRENTLY on a partitioned table creates no index');

CREATE UNIQUE INDEX events_uq ON events (id, at);
SELECT assert_eq(
    statement_error('ALTER TABLE events ADD CONSTRAINT events_pkey PRIMARY KEY USING INDEX events_uq'),
    '0A000 ALTER TABLE / ADD CONSTRAINT USING INDEX is not supported on partitioned tables',
    'ADD PRIMARY KEY USING INDEX on a partitioned table fails'
);
SELECT assert_eq(
    statement_error('ALTER TABLE events ADD CONSTRAINT events_key UNIQUE USING INDEX events_uq'),
    '0A000 ALTER TABLE / ADD CONSTRAINT USING INDEX is not supported on partitioned tables',
    'ADD UNIQUE USING INDEX on a partitioned table fails'
);
SELECT assert_eq(
    statement_error('ALTER TABLE ONLY events ADD CONSTRAINT events_pkey PRIMARY KEY USING INDEX events_uq'),
    '0A000 ALTER TABLE / ADD CONSTRAINT USING INDEX is not supported on partitioned tables',
    'ADD PRIMARY KEY USING INDEX on ONLY a partitioned table fails too'
);
DROP INDEX events_uq;

-- An assertion records its result with an INSERT, which a ROLLBACK would
-- discard, so what a rolled-back transaction held is captured with \gset and
-- asserted after it.
SELECT CASE WHEN current_setting('server_version_num')::int >= 180000
            THEN 'AccessExclusiveLock,ShareLock' ELSE 'ShareLock' END AS partition_locks
\gset

BEGIN;
ALTER TABLE events ADD CONSTRAINT events_pkey PRIMARY KEY (id, at);
SELECT locks_held_on('events') AS pk_parent,
       locks_held_on('events_1') AS pk_partition_1,
       locks_held_on('events_2') AS pk_partition_2,
       index_names('events_1') AS pk_partition_indexes
\gset
ROLLBACK;
SELECT assert_eq(:'pk_parent', 'AccessExclusiveLock,ShareLock',
    'ADD PRIMARY KEY on the partitioned table holds ACCESS EXCLUSIVE on the parent');
SELECT assert_eq(:'pk_partition_1' || ' ' || :'pk_partition_2',
    :'partition_locks' || ' ' || :'partition_locks',
    'ADD PRIMARY KEY on the partitioned table locks every partition SHARE up to 17, ACCESS EXCLUSIVE from 18');
SELECT assert_eq(:'pk_partition_indexes', 'public.events_1_pkey',
    'ADD PRIMARY KEY on the partitioned table builds an index on a partition');

BEGIN;
ALTER TABLE events ADD CONSTRAINT events_email_key UNIQUE (email, at);
SELECT locks_held_on('events') AS uq_parent,
       locks_held_on('events_1') AS uq_partition_1,
       locks_held_on('events_2') AS uq_partition_2
\gset
ROLLBACK;
SELECT assert_eq(:'uq_parent', 'AccessExclusiveLock,ShareLock',
    'ADD UNIQUE on the partitioned table holds ACCESS EXCLUSIVE on the parent');
SELECT assert_eq(:'uq_partition_1' || ' ' || :'uq_partition_2',
    :'partition_locks' || ' ' || :'partition_locks',
    'ADD UNIQUE on the partitioned table locks every partition SHARE up to 17, ACCESS EXCLUSIVE from 18');

BEGIN;
ALTER TABLE ONLY events ADD CONSTRAINT events_pkey PRIMARY KEY (id, at);
ALTER TABLE ONLY events ADD CONSTRAINT events_email_key UNIQUE (email, at);
SELECT assert_eq(locks_held_on('events_1') || ' ' || locks_held_on('events_2'),
    '<none> <none>',
    'ADD PRIMARY KEY and ADD UNIQUE on ONLY the parent lock no partition');
SELECT assert_true(position('AccessExclusiveLock' in locks_held_on('events')) > 0,
    'they hold ACCESS EXCLUSIVE on the parent');
COMMIT;

SELECT assert_eq(index_names('events_1') || ' ' || index_names('events_2'), '<none> <none>',
    'ADD PRIMARY KEY and ADD UNIQUE on ONLY the parent build no partition index');
SELECT assert_false(index_is_valid('events_pkey'), 'the parent primary key index starts invalid');
SELECT assert_false(index_is_valid('events_email_key'), 'the parent unique index starts invalid');

CREATE UNIQUE INDEX CONCURRENTLY events_1_pkey_idx ON events_1 (id, at);
SELECT assert_eq(
    statement_sqlstate('ALTER INDEX events_pkey ATTACH PARTITION events_1_pkey_idx'),
    '42P17',
    'a plain unique index of a partition cannot be attached to the parent primary key index'
);
ALTER TABLE events_1 ADD CONSTRAINT events_1_pkey PRIMARY KEY USING INDEX events_1_pkey_idx;
ALTER INDEX events_pkey ATTACH PARTITION events_1_pkey;
SELECT assert_false(index_is_valid('events_pkey'),
    'the parent primary key index stays invalid while a partition is not attached');

CREATE UNIQUE INDEX CONCURRENTLY events_2_pkey_idx ON events_2 (id, at);
ALTER TABLE events_2 ADD CONSTRAINT events_2_pkey PRIMARY KEY USING INDEX events_2_pkey_idx;
ALTER INDEX events_pkey ATTACH PARTITION events_2_pkey;
SELECT assert_true(index_is_valid('events_pkey'),
    'the parent primary key index is valid once every partition is attached');
SELECT assert_eq(
    (SELECT count(*) FROM pg_constraint
      WHERE contype = 'p' AND conparentid = (SELECT oid FROM pg_constraint WHERE conname = 'events_pkey')),
    2::bigint,
    'both partition primary keys are children of the parent constraint'
);

CREATE UNIQUE INDEX CONCURRENTLY events_1_email_idx ON events_1 (email, at);
ALTER TABLE events_1 ADD CONSTRAINT events_1_email_key UNIQUE USING INDEX events_1_email_idx;
ALTER INDEX events_email_key ATTACH PARTITION events_1_email_key;
CREATE UNIQUE INDEX CONCURRENTLY events_2_email_idx ON events_2 (email, at);
ALTER TABLE events_2 ADD CONSTRAINT events_2_email_key UNIQUE USING INDEX events_2_email_idx;
ALTER INDEX events_email_key ATTACH PARTITION events_2_email_key;
SELECT assert_true(index_is_valid('events_email_key'),
    'the parent unique index is valid once every partition is attached');

CREATE TABLE nullable_key(id int, at int) PARTITION BY RANGE (at);
CREATE TABLE nullable_key_1 PARTITION OF nullable_key FOR VALUES FROM (0) TO (100);

BEGIN;
ALTER TABLE nullable_key ADD CONSTRAINT nullable_key_pkey PRIMARY KEY (id, at);
SELECT locks_held_on('nullable_key_1') AS nullable_key_partition
\gset
ROLLBACK;
SELECT assert_eq(:'nullable_key_partition', 'AccessExclusiveLock,ShareLock',
    'ADD PRIMARY KEY locks a partition ACCESS EXCLUSIVE on every version when a key column is nullable there');

SELECT assert_true(
    statement_sqlstate('ALTER TABLE ONLY nullable_key ADD CONSTRAINT nullable_key_pkey PRIMARY KEY (id, at)') <> '<no error>',
    'ADD PRIMARY KEY on ONLY the parent fails when a key column is nullable on a partition'
);
