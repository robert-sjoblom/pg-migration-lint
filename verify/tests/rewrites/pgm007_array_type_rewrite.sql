-- @claim: Changing an array column's element type rewrites the table even when the same change on a scalar column does not (PGM007)
-- @claim: varchar(10)[] -> varchar(20)[], varchar(20)[] -> text[], numeric(10,2)[] -> numeric(12,2)[] and varbit(8)[] -> varbit(16)[] rewrite
-- @claim: timestamp[] -> timestamptz[] rewrites when the session's TimeZone is UTC, where the scalar change keeps the table
-- @claim: A change to the same array type does not rewrite; the number of dimensions, their sizes and the ARRAY spelling are not part of the type
-- @claim: Taking the length or precision off the element type does not rewrite: varchar(20)[] -> varchar[], numeric(12,2)[] -> numeric[], varbit(8)[] -> varbit[], timestamp(3)[] -> timestamp[]
-- @claim: A change between a scalar and an array type needs USING and rewrites
-- @claim: Two types with one bare name are different types: s2.label[] -> public.label[], s2.label[] -> label[], "Text"[] -> text[] and text[] -> "Text"[] rewrite; public.label[] -> label[] does not when public is first in the search path
-- @claim: interval day to second[] -> interval day to second(0)[] rewrites; timestamptz(0)[] -> timestamptz[] and interval(3)[] -> interval[] do not
-- @claim: An array of a serial type is rejected, an identity column cannot be an array, and a nextval() default does not fit an integer[] column
-- @min_version: 14

SELECT rewrite_trap_setup();

SET TimeZone = 'UTC';

CREATE TABLE test_arr(
    id int,
    tags varchar(10)[],
    scalar_tag varchar(10),
    amounts numeric(10,2)[],
    counts numeric(10)[],
    flags varbit(8)[],
    codes varchar(20)[],
    bits varbit(8)[],
    stamps timestamp(3)[],
    seen_at timestamp[],
    scalar_seen_at timestamp,
    sizes int[],
    note text,
    labels text[]
);
INSERT INTO test_arr VALUES (
    1, ARRAY['a'], 'a', ARRAY[1.5], ARRAY[2], ARRAY[B'1'],
    ARRAY['c'], ARRAY[B'1'], ARRAY['2024-01-15 12:00:00.123'::timestamp],
    ARRAY['2024-01-15 12:00:00'::timestamp], '2024-01-15 12:00:00', ARRAY[1], 'n', ARRAY['x']
);

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN scalar_tag TYPE varchar(20);
SELECT assert_false(rewrite_trap_fired(), 'scalar varchar(10)->varchar(20) does NOT rewrite, for contrast');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN tags TYPE varchar(20)[];
SELECT assert_true(rewrite_trap_fired(), 'varchar(10)[]->varchar(20)[] DOES rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN tags TYPE varchar(20)[];
SELECT assert_false(rewrite_trap_fired(), 'varchar(20)[]->varchar(20)[] does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN tags TYPE character varying(20) ARRAY[3];
SELECT assert_false(rewrite_trap_fired(), 'varchar(20)[]->character varying(20) ARRAY[3] does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN tags TYPE text[];
SELECT assert_true(rewrite_trap_fired(), 'varchar(20)[]->text[] DOES rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN tags TYPE text[];
SELECT assert_false(rewrite_trap_fired(), 'text[]->text[] does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN tags TYPE text[] USING tags::text[];
SELECT assert_false(rewrite_trap_fired(), 'text[]->text[] USING tags::text[] does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN tags TYPE text[][];
SELECT assert_false(rewrite_trap_fired(), 'text[]->text[][] does NOT rewrite');
SELECT assert_eq(
    (SELECT format_type(atttypid, atttypmod) FROM pg_attribute WHERE attrelid = 'test_arr'::regclass AND attname = 'tags'),
    'text[]',
    'text[][] is stored as the type text[]'
);

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN tags TYPE text[3];
SELECT assert_false(rewrite_trap_fired(), 'text[]->text[3] does NOT rewrite');
SELECT assert_eq(
    (SELECT format_type(atttypid, atttypmod) FROM pg_attribute WHERE attrelid = 'test_arr'::regclass AND attname = 'tags'),
    'text[]',
    'text[3] is stored as the type text[]'
);

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN amounts TYPE numeric(12,2)[];
SELECT assert_true(rewrite_trap_fired(), 'numeric(10,2)[]->numeric(12,2)[] DOES rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN amounts TYPE numeric[];
SELECT assert_false(rewrite_trap_fired(), 'numeric(12,2)[]->numeric[] does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN codes TYPE varchar[];
SELECT assert_false(rewrite_trap_fired(), 'varchar(20)[]->varchar[] does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN bits TYPE varbit[];
SELECT assert_false(rewrite_trap_fired(), 'varbit(8)[]->varbit[] does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN stamps TYPE timestamp[];
SELECT assert_false(rewrite_trap_fired(), 'timestamp(3)[]->timestamp[] does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN codes TYPE varchar(20)[];
SELECT assert_true(rewrite_trap_fired(), 'varchar[]->varchar(20)[] DOES rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN counts TYPE numeric(10,0)[];
SELECT assert_false(rewrite_trap_fired(), 'numeric(10)[]->numeric(10,0)[] does NOT rewrite: one type written two ways');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN flags TYPE varbit(16)[];
SELECT assert_true(rewrite_trap_fired(), 'varbit(8)[]->varbit(16)[] DOES rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN sizes TYPE integer[];
SELECT assert_false(rewrite_trap_fired(), 'int[]->integer[] does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN sizes TYPE bigint[];
SELECT assert_true(rewrite_trap_fired(), 'int[]->bigint[] DOES rewrite');

SELECT assert_eq(current_setting('TimeZone'), 'UTC', 'the session''s TimeZone is UTC for the timestamp changes');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN scalar_seen_at TYPE timestamptz;
SELECT assert_false(rewrite_trap_fired(), 'scalar timestamp->timestamptz at UTC does NOT rewrite, for contrast');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN seen_at TYPE timestamptz[];
SELECT assert_true(rewrite_trap_fired(), 'timestamp[]->timestamptz[] at UTC DOES rewrite');

ALTER TABLE test_arr ALTER COLUMN note TYPE text[];
SELECT assert_eq(
    :'LAST_ERROR_SQLSTATE' || ' ' || :'LAST_ERROR_MESSAGE',
    '42804 column "note" cannot be cast automatically to type text[]',
    'text->text[] without USING is rejected'
);

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN note TYPE text[] USING ARRAY[note];
SELECT assert_true(rewrite_trap_fired(), 'text->text[] USING ARRAY[note] DOES rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN labels TYPE text;
SELECT assert_eq(
    (SELECT format_type(atttypid, atttypmod) FROM pg_attribute WHERE attrelid = 'test_arr'::regclass AND attname = 'labels'),
    'text',
    'text[]->text without USING is accepted'
);
SELECT assert_true(rewrite_trap_fired(), 'text[]->text without USING DOES rewrite');

CREATE SCHEMA s2;
CREATE DOMAIN s2.label AS varchar(3);
CREATE DOMAIN public.label AS text;
CREATE DOMAIN "Text" AS varchar(5);
SELECT assert_eq(current_schemas(false)::text, '{public}', 'public is the only schema in the search path');

CREATE TABLE test_arr_names(
    id int,
    other_schema s2.label[],
    search_path_name s2.label[],
    quoted "Text"[],
    built_in text[],
    spans interval day to second[],
    stamps timestamptz(0)[],
    spans_3 interval(3)[]
);
INSERT INTO test_arr_names VALUES (
    1, ARRAY['a'], ARRAY['a'], ARRAY['a'], ARRAY['a'], ARRAY['1 day 00:00:01.5'::interval],
    ARRAY['2024-01-15 12:00:00+00'::timestamptz], ARRAY['00:00:01.123'::interval]
);

SELECT rewrite_trap_reset();
ALTER TABLE test_arr_names ALTER COLUMN other_schema TYPE public.label[];
SELECT assert_true(rewrite_trap_fired(), 's2.label[]->public.label[] DOES rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr_names ALTER COLUMN other_schema TYPE label[];
SELECT assert_false(rewrite_trap_fired(), 'public.label[]->label[] does NOT rewrite when public is first in the search path');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr_names ALTER COLUMN search_path_name TYPE label[];
SELECT assert_true(rewrite_trap_fired(), 's2.label[]->label[] DOES rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr_names ALTER COLUMN quoted TYPE text[];
SELECT assert_true(rewrite_trap_fired(), '"Text"[]->text[] DOES rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr_names ALTER COLUMN built_in TYPE "Text"[];
SELECT assert_true(rewrite_trap_fired(), 'text[]->"Text"[] DOES rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr_names ALTER COLUMN quoted TYPE "text"[];
SELECT assert_false(rewrite_trap_fired(), 'text[]->"text"[] does NOT rewrite: a quoted lower-case name is the same name');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr_names ALTER COLUMN spans TYPE interval day to second(0)[];
SELECT assert_true(rewrite_trap_fired(), 'interval day to second[]->interval day to second(0)[] DOES rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr_names ALTER COLUMN stamps TYPE timestamptz[];
SELECT assert_false(rewrite_trap_fired(), 'timestamptz(0)[]->timestamptz[] does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr_names ALTER COLUMN spans_3 TYPE interval[];
SELECT assert_false(rewrite_trap_fired(), 'interval(3)[]->interval[] does NOT rewrite');

CREATE TABLE test_serial_arr(ids serial[]);
SELECT assert_eq(
    :'LAST_ERROR_SQLSTATE' || ' ' || :'LAST_ERROR_MESSAGE',
    '0A000 array of serial is not implemented',
    'a serial[] column is rejected'
);

CREATE TABLE test_identity_arr(ids int[] GENERATED ALWAYS AS IDENTITY);
SELECT assert_eq(
    :'LAST_ERROR_SQLSTATE', '22023',
    'an int[] identity column is rejected'
);

CREATE SEQUENCE test_arr_seq;
CREATE TABLE test_nextval_arr(ids int[] DEFAULT nextval('test_arr_seq'));
SELECT assert_eq(
    :'LAST_ERROR_SQLSTATE', '42804',
    'a nextval() default on an int[] column is rejected'
);

SELECT rewrite_trap_teardown();
DROP TABLE test_arr;
DROP TABLE test_arr_names;
DROP DOMAIN "Text";
DROP DOMAIN public.label;
DROP DOMAIN s2.label;
DROP SCHEMA s2;
