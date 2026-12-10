-- @claim: ALTER COLUMN TYPE ... USING <expression> rewrites the table even for a pair of types that needs no rewrite without USING (PGM007)
-- @claim: USING that is just the column, alone, in parentheses, qualified by its table or cast to the new type, converts as no USING does: no rewrite for such a pair
-- @claim: USING an expression rewrites even when the type does not change
-- @min_version: 14

SELECT rewrite_trap_setup();

CREATE TABLE test_using(
    id int,
    plain varchar(10),
    bare varchar(10),
    parens varchar(10),
    qualified varchar(10),
    cast_to_new varchar(10),
    cast_to_new_length varchar(10),
    fn_call varchar(10),
    concat varchar(10),
    same_type text,
    amount numeric(10,2),
    seen timestamp
);
INSERT INTO test_using VALUES (1, 'a', 'a', 'a', 'a', 'a', 'a', 'a', 'a', 'a', 1.5, now());

SELECT rewrite_trap_reset();
ALTER TABLE test_using ALTER COLUMN plain TYPE text;
SELECT assert_false(rewrite_trap_fired(), 'varchar(10)->text without USING does NOT rewrite, for contrast');

SELECT rewrite_trap_reset();
ALTER TABLE test_using ALTER COLUMN bare TYPE text USING bare;
SELECT assert_false(rewrite_trap_fired(), 'varchar(10)->text USING bare does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_using ALTER COLUMN parens TYPE text USING (parens);
SELECT assert_false(rewrite_trap_fired(), 'varchar(10)->text USING (parens) does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_using ALTER COLUMN qualified TYPE text USING test_using.qualified;
SELECT assert_false(rewrite_trap_fired(), 'varchar(10)->text USING test_using.qualified does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_using ALTER COLUMN cast_to_new TYPE text USING cast_to_new::text;
SELECT assert_false(rewrite_trap_fired(), 'varchar(10)->text USING cast_to_new::text does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_using ALTER COLUMN cast_to_new_length TYPE varchar(20) USING cast_to_new_length::varchar(20);
SELECT assert_false(rewrite_trap_fired(), 'varchar(10)->varchar(20) USING col::varchar(20) does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_using ALTER COLUMN amount TYPE numeric(12,2) USING CAST(amount AS numeric(12,2));
SELECT assert_false(rewrite_trap_fired(), 'numeric(10,2)->numeric(12,2) USING CAST(amount AS numeric(12,2)) does NOT rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_using ALTER COLUMN fn_call TYPE text USING upper(fn_call);
SELECT assert_true(rewrite_trap_fired(), 'varchar(10)->text USING upper(fn_call) DOES rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_using ALTER COLUMN concat TYPE text USING concat || '';
SELECT assert_true(rewrite_trap_fired(), 'varchar(10)->text USING a concatenation of the column DOES rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_using ALTER COLUMN same_type TYPE text USING upper(same_type);
SELECT assert_true(rewrite_trap_fired(), 'text->text USING upper(same_type) DOES rewrite');

SELECT rewrite_trap_reset();
ALTER TABLE test_using ALTER COLUMN seen TYPE timestamptz USING seen AT TIME ZONE 'UTC';
SELECT assert_true(rewrite_trap_fired(), 'timestamp->timestamptz USING seen AT TIME ZONE ''UTC'' DOES rewrite');

SELECT rewrite_trap_teardown();
DROP TABLE test_using;
