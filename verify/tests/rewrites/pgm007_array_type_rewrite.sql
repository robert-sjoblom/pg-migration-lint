-- @claim: Changing an array column's element type rewrites the table even when the same change on a scalar column does not (PGM007)
-- @claim: varchar(10)[] -> varchar(20)[] and varchar(20)[] -> text[] rewrite; the scalar forms do not
-- @claim: A change to the identical array type does not rewrite, and the number of dimensions is not part of the type
-- @claim: A change between a scalar and an array type needs USING and rewrites
-- @min_version: 14

SELECT rewrite_trap_setup();

CREATE FUNCTION statement_error(stmt text) RETURNS text
LANGUAGE plpgsql AS $$
BEGIN
    EXECUTE stmt;
    RETURN '<no error>';
EXCEPTION WHEN OTHERS THEN
    RETURN SQLSTATE || ' ' || SQLERRM;
END;
$$;

CREATE TABLE test_arr(
    id int,
    tags varchar(10)[],
    scalar_tag varchar(10),
    amounts numeric(10,2)[],
    counts numeric(10)[],
    note text,
    labels text[]
);
INSERT INTO test_arr VALUES (1, ARRAY['a'], 'a', ARRAY[1.5], ARRAY[2], 'n', ARRAY['x']);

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
ALTER TABLE test_arr ALTER COLUMN tags TYPE text[];
SELECT assert_true(rewrite_trap_fired(), 'varchar(20)[]->text[] DOES rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN tags TYPE text[];
SELECT assert_false(rewrite_trap_fired(), 'text[]->text[] does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN tags TYPE text[][];
SELECT assert_false(rewrite_trap_fired(), 'text[]->text[][] does NOT rewrite');
SELECT assert_eq(
    (SELECT format_type(atttypid, atttypmod) FROM pg_attribute WHERE attrelid = 'test_arr'::regclass AND attname = 'tags'),
    'text[]',
    'text[][] is stored as the type text[]'
);

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN amounts TYPE numeric(12,2)[];
SELECT assert_true(rewrite_trap_fired(), 'numeric(10,2)[]->numeric(12,2)[] DOES rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN counts TYPE numeric(10,0)[];
SELECT assert_false(rewrite_trap_fired(), 'numeric(10)[]->numeric(10,0)[] does NOT rewrite: one type written two ways');

SELECT assert_eq(
    statement_error('ALTER TABLE test_arr ALTER COLUMN note TYPE text[]'),
    '42804 column "note" cannot be cast automatically to type text[]',
    'text->text[] without USING is rejected'
);

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN note TYPE text[] USING ARRAY[note];
SELECT assert_true(rewrite_trap_fired(), 'text->text[] USING ARRAY[note] DOES rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_arr ALTER COLUMN labels TYPE text USING labels[1];
SELECT assert_true(rewrite_trap_fired(), 'text[]->text USING labels[1] DOES rewrite');

SELECT rewrite_trap_teardown();
DROP TABLE test_arr;
