-- @claim: CREATE TABLE x (LIKE y) copies the columns and their NOT NULL markers, and no primary key, index or default
-- @claim: INCLUDING INDEXES and INCLUDING ALL copy the PRIMARY KEY and UNIQUE constraints and the other indexes
-- @claim: INCLUDING ALL EXCLUDING INDEXES copies none of them; INCLUDING DEFAULTS copies defaults only
-- @claim: A copied constraint or index gets the name an unnamed one would get on the new table, whatever the source's is named
-- @claim: Foreign keys are never copied
-- @claim: LIKE of a partition copies the indexes its partitioned parent gives it, and not an ON ONLY index of the parent
-- @min_version: 14

CREATE SCHEMA app;
SET search_path = app, public;

CREATE TABLE customers (id bigint PRIMARY KEY);
CREATE TABLE orders (
    id bigint,
    code text NOT NULL,
    status text DEFAULT 'new',
    customer_id bigint REFERENCES customers (id),
    CONSTRAINT orders_primary PRIMARY KEY (id),
    CONSTRAINT orders_code_unique UNIQUE (code)
);
CREATE INDEX orders_by_status ON orders (status DESC);

CREATE TABLE plain_copy (LIKE orders);
SELECT assert_eq(constraint_names('app.plain_copy', 'p'), '<none>',
    'LIKE without options copies no primary key');
SELECT assert_eq(constraint_names('app.plain_copy', 'u'), '<none>',
    'LIKE without options copies no UNIQUE constraint');
SELECT assert_eq(index_names('app.plain_copy'), '<none>',
    'LIKE without options copies no index');
SELECT assert_true(
    (SELECT attnotnull FROM pg_attribute WHERE attrelid = 'app.plain_copy'::regclass AND attname = 'code'),
    'LIKE without options keeps NOT NULL on a column declared NOT NULL');
SELECT assert_false(
    (SELECT atthasdef FROM pg_attribute WHERE attrelid = 'app.plain_copy'::regclass AND attname = 'status'),
    'LIKE without options copies no default');
SELECT assert_eq(
    (SELECT string_agg(attname::text, ',' ORDER BY attnum) FROM pg_attribute
      WHERE attrelid = 'app.plain_copy'::regclass AND attnum > 0 AND NOT attisdropped),
    'id,code,status,customer_id',
    'LIKE copies every column, in order');

CREATE TABLE all_copy (LIKE orders INCLUDING ALL);
SELECT assert_eq(constraint_names('app.all_copy', 'p'), 'all_copy_pkey',
    'INCLUDING ALL copies the primary key as {table}_pkey, not under the source name');
SELECT assert_eq(constraint_names('app.all_copy', 'u'), 'all_copy_code_key',
    'INCLUDING ALL copies a UNIQUE constraint as {table}_{cols}_key');
SELECT assert_eq(index_names('app.all_copy'),
    'app.all_copy_code_key,app.all_copy_pkey,app.all_copy_status_idx',
    'INCLUDING ALL copies a plain index as {table}_{cols}_idx');
SELECT assert_eq(constraint_names('app.all_copy', 'f'), '<none>',
    'INCLUDING ALL copies no foreign key');
SELECT assert_true(
    (SELECT atthasdef FROM pg_attribute WHERE attrelid = 'app.all_copy'::regclass AND attname = 'status'),
    'INCLUDING ALL copies defaults');
SELECT assert_true(
    (SELECT indoption[0] & 1 = 1 FROM pg_index WHERE indexrelid = 'app.all_copy_status_idx'::regclass),
    'a copied index keeps DESC');

CREATE TABLE indexes_copy (LIKE orders INCLUDING INDEXES);
SELECT assert_eq(constraint_names('app.indexes_copy', 'p'), 'indexes_copy_pkey',
    'INCLUDING INDEXES copies the primary key');
SELECT assert_eq(index_names('app.indexes_copy'),
    'app.indexes_copy_code_key,app.indexes_copy_pkey,app.indexes_copy_status_idx',
    'INCLUDING INDEXES copies every index');
SELECT assert_false(
    (SELECT atthasdef FROM pg_attribute WHERE attrelid = 'app.indexes_copy'::regclass AND attname = 'status'),
    'INCLUDING INDEXES copies no default');

CREATE TABLE no_indexes_copy (LIKE orders INCLUDING ALL EXCLUDING INDEXES);
SELECT assert_eq(constraint_names('app.no_indexes_copy', 'p'), '<none>',
    'INCLUDING ALL EXCLUDING INDEXES copies no primary key');
SELECT assert_eq(index_names('app.no_indexes_copy'), '<none>',
    'INCLUDING ALL EXCLUDING INDEXES copies no index');

CREATE TABLE defaults_copy (LIKE orders INCLUDING DEFAULTS);
SELECT assert_eq(constraint_names('app.defaults_copy', 'p'), '<none>',
    'INCLUDING DEFAULTS copies no primary key');
SELECT assert_true(
    (SELECT atthasdef FROM pg_attribute WHERE attrelid = 'app.defaults_copy'::regclass AND attname = 'status'),
    'INCLUDING DEFAULTS copies defaults');

CREATE TABLE own_columns_copy (extra int, LIKE orders INCLUDING INDEXES, CONSTRAINT own_unique UNIQUE (extra));
SELECT assert_eq(constraint_names('app.own_columns_copy', 'u'), 'own_columns_copy_code_key,own_unique',
    'a table with its own constraints gets the copied ones next to them');

CREATE TABLE measurements (id bigint, taken_at timestamptz, PRIMARY KEY (id, taken_at))
    PARTITION BY RANGE (taken_at);
CREATE TABLE measurements_2026 PARTITION OF measurements
    FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
CREATE INDEX measurements_by_time ON measurements (taken_at);
CREATE INDEX measurements_parent_only ON ONLY measurements (id);

CREATE TABLE partition_copy (LIKE measurements_2026 INCLUDING ALL);
SELECT assert_eq(constraint_names('app.partition_copy', 'p'), 'partition_copy_pkey',
    'LIKE of a partition INCLUDING ALL copies the primary key that comes from the parent');
SELECT assert_eq(index_names('app.partition_copy'),
    'app.partition_copy_pkey,app.partition_copy_taken_at_idx',
    'LIKE of a partition copies the parent index it has, and not the ON ONLY one');

CREATE TABLE partition_plain_copy (LIKE measurements_2026);
SELECT assert_eq(constraint_names('app.partition_plain_copy', 'p'), '<none>',
    'LIKE of a partition without options copies no primary key');
