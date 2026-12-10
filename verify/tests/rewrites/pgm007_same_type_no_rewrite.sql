-- @claim: ALTER COLUMN TYPE to the type the column already has does not rewrite the table (PGM007)
-- @claim: This holds with and without type modifiers, and for a type written under another of its names
-- @min_version: 14

SELECT rewrite_trap_setup();

CREATE TABLE test_same(
    big bigint,
    small int,
    body text,
    code varchar(10),
    amount numeric(10,2),
    flags bit(8),
    padded char(5),
    seen timestamptz,
    seen_ms timestamp(3),
    ratio double precision,
    ident uuid,
    doc jsonb
);
INSERT INTO test_same VALUES
    (1, 1, 'b', 'c', 1.50, B'10101010', 'p', now(), now(), 0.5, gen_random_uuid(), '{}');

SELECT rewrite_trap_reset();
ALTER TABLE test_same ALTER COLUMN big TYPE bigint;
SELECT assert_false(rewrite_trap_fired(), 'bigint->bigint does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_same ALTER COLUMN big TYPE int8;
SELECT assert_false(rewrite_trap_fired(), 'bigint->int8 does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_same ALTER COLUMN small TYPE integer;
SELECT assert_false(rewrite_trap_fired(), 'int->integer does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_same ALTER COLUMN body TYPE text;
SELECT assert_false(rewrite_trap_fired(), 'text->text does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_same ALTER COLUMN code TYPE varchar(10);
SELECT assert_false(rewrite_trap_fired(), 'varchar(10)->varchar(10) does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_same ALTER COLUMN amount TYPE numeric(10,2);
SELECT assert_false(rewrite_trap_fired(), 'numeric(10,2)->numeric(10,2) does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_same ALTER COLUMN flags TYPE bit(8);
SELECT assert_false(rewrite_trap_fired(), 'bit(8)->bit(8) does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_same ALTER COLUMN padded TYPE char(5);
SELECT assert_false(rewrite_trap_fired(), 'char(5)->char(5) does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_same ALTER COLUMN seen TYPE timestamptz;
SELECT assert_false(rewrite_trap_fired(), 'timestamptz->timestamptz does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_same ALTER COLUMN seen_ms TYPE timestamp(3);
SELECT assert_false(rewrite_trap_fired(), 'timestamp(3)->timestamp(3) does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_same ALTER COLUMN ratio TYPE double precision;
SELECT assert_false(rewrite_trap_fired(), 'double precision->double precision does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_same ALTER COLUMN ident TYPE uuid;
SELECT assert_false(rewrite_trap_fired(), 'uuid->uuid does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_same ALTER COLUMN doc TYPE jsonb;
SELECT assert_false(rewrite_trap_fired(), 'jsonb->jsonb does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_same ALTER COLUMN big TYPE int;
SELECT assert_true(rewrite_trap_fired(), 'bigint->int DOES rewrite, for contrast');

SELECT rewrite_trap_teardown();
DROP TABLE test_same;
