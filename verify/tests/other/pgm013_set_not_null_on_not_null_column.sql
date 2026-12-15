-- @claim: SET NOT NULL on a column that is already NOT NULL scans nothing: declared NOT NULL, a primary key column, an identity column, a serial column, or one an earlier SET NOT NULL made NOT NULL (PGM013)
-- @claim: SET NOT NULL on a nullable column scans the table once
-- @claim: SET NOT NULL after DROP NOT NULL scans the table again, in a later statement or in the same one, whatever the written order
-- @claim: SET NOT NULL on the column of a primary key that was dropped scans nothing
-- @claim: DROP COLUMN, ADD COLUMN of the same name and SET NOT NULL in one statement scans the table, though the column was NOT NULL before
-- @min_version: 14

CREATE FUNCTION scans(rel text) RETURNS bigint LANGUAGE sql AS $$
    SELECT pg_stat_get_xact_numscans(rel::regclass)
$$;

CREATE FUNCTION is_not_null(rel text, col text) RETURNS bool LANGUAGE sql AS $$
    SELECT attnotnull FROM pg_attribute WHERE attrelid = rel::regclass AND attname = col
$$;

CREATE TABLE snn (
    declared int NOT NULL,
    key_col int PRIMARY KEY,
    ident int GENERATED ALWAYS AS IDENTITY,
    ser serial,
    v text,
    w text
);
INSERT INTO snn (declared, key_col, v, w) SELECT g, g, 'x', 'y' FROM generate_series(1, 1000) g;

BEGIN;
SELECT scans('snn') AS at_start \gset
ALTER TABLE snn ALTER COLUMN declared SET NOT NULL;
SELECT scans('snn') AS after_declared \gset
ALTER TABLE snn ALTER COLUMN key_col SET NOT NULL;
SELECT scans('snn') AS after_key \gset
ALTER TABLE snn ALTER COLUMN ident SET NOT NULL;
SELECT scans('snn') AS after_identity \gset
ALTER TABLE snn ALTER COLUMN ser SET NOT NULL;
SELECT scans('snn') AS after_serial \gset
ALTER TABLE snn ALTER COLUMN v SET NOT NULL;
SELECT scans('snn') AS after_nullable \gset
ALTER TABLE snn ALTER COLUMN v SET NOT NULL;
SELECT scans('snn') AS after_repeat \gset
ALTER TABLE snn ALTER COLUMN v DROP NOT NULL;
ALTER TABLE snn ALTER COLUMN v SET NOT NULL;
SELECT scans('snn') AS after_drop_then_set \gset
ALTER TABLE snn ALTER COLUMN v DROP NOT NULL, ALTER COLUMN v SET NOT NULL;
SELECT scans('snn') AS after_drop_and_set \gset
ALTER TABLE snn ALTER COLUMN v SET NOT NULL, ALTER COLUMN v DROP NOT NULL;
SELECT scans('snn') AS after_set_and_drop \gset
COMMIT;

SELECT assert_eq((:after_declared - :at_start)::bigint, 0::bigint,
    'SET NOT NULL on a column declared NOT NULL scans nothing');
SELECT assert_eq((:after_key - :after_declared)::bigint, 0::bigint,
    'SET NOT NULL on a primary key column scans nothing');
SELECT assert_eq((:after_identity - :after_key)::bigint, 0::bigint,
    'SET NOT NULL on an identity column scans nothing');
SELECT assert_eq((:after_serial - :after_identity)::bigint, 0::bigint,
    'SET NOT NULL on a serial column scans nothing');
SELECT assert_eq((:after_nullable - :after_serial)::bigint, 1::bigint,
    'SET NOT NULL on a nullable column scans the table once');
SELECT assert_eq((:after_repeat - :after_nullable)::bigint, 0::bigint,
    'A second SET NOT NULL on the same column scans nothing');
SELECT assert_eq((:after_drop_then_set - :after_repeat)::bigint, 1::bigint,
    'SET NOT NULL after DROP NOT NULL in an earlier statement scans the table');
SELECT assert_eq((:after_drop_and_set - :after_drop_then_set)::bigint, 1::bigint,
    'DROP NOT NULL then SET NOT NULL in one statement scans the table');
SELECT assert_eq((:after_set_and_drop - :after_drop_and_set)::bigint, 1::bigint,
    'SET NOT NULL then DROP NOT NULL in one statement scans the table');
SELECT assert_true(is_not_null('snn', 'v'),
    'The column is NOT NULL after a statement with both, whatever the written order');

CREATE TABLE snn_key (id int, v text, CONSTRAINT snn_key_pkey PRIMARY KEY (id));
INSERT INTO snn_key SELECT g, 'x' FROM generate_series(1, 1000) g;
ALTER TABLE snn_key DROP CONSTRAINT snn_key_pkey;
BEGIN;
SELECT scans('snn_key') AS before_dropped_key \gset
ALTER TABLE snn_key ALTER COLUMN id SET NOT NULL;
SELECT scans('snn_key') AS after_dropped_key \gset
COMMIT;
SELECT assert_true(is_not_null('snn_key', 'id'),
    'The column of a dropped primary key is still NOT NULL');
SELECT assert_eq((:after_dropped_key - :before_dropped_key)::bigint, 0::bigint,
    'SET NOT NULL on the column of a dropped primary key scans nothing');

CREATE TABLE snn_readd (id int, v text NOT NULL);
INSERT INTO snn_readd SELECT g, 'x' FROM generate_series(1, 1000) g;
BEGIN;
SELECT scans('snn_readd') AS before_readd \gset
ALTER TABLE snn_readd DROP COLUMN v, ADD COLUMN v text DEFAULT 'y', ALTER COLUMN v SET NOT NULL;
SELECT scans('snn_readd') AS after_readd \gset
COMMIT;
SELECT assert_eq((:after_readd - :before_readd)::bigint, 1::bigint,
    'DROP COLUMN, ADD COLUMN and SET NOT NULL of one column in one statement scans the table once');
