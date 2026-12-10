-- @claim: In one ALTER TABLE, DROP NOT NULL runs before SET NOT NULL of the same column whatever the written order, so "SET NOT NULL c, DROP NOT NULL c" leaves the column NOT NULL (PGM023)
-- @claim: As two statements in that order, the column ends up nullable
-- @min_version: 14

CREATE FUNCTION is_not_null(tbl text, col text) RETURNS bool
LANGUAGE sql STABLE AS $$
    SELECT attnotnull FROM pg_attribute WHERE attrelid = to_regclass(tbl) AND attname = col;
$$;

CREATE TABLE one_statement_set_first(c int);
ALTER TABLE one_statement_set_first ALTER COLUMN c SET NOT NULL, ALTER COLUMN c DROP NOT NULL;
SELECT assert_true(
    is_not_null('one_statement_set_first', 'c'),
    'SET NOT NULL c, DROP NOT NULL c in one statement leaves c NOT NULL'
);

CREATE TABLE one_statement_drop_first(c int);
ALTER TABLE one_statement_drop_first ALTER COLUMN c DROP NOT NULL, ALTER COLUMN c SET NOT NULL;
SELECT assert_true(
    is_not_null('one_statement_drop_first', 'c'),
    'DROP NOT NULL c, SET NOT NULL c in one statement leaves c NOT NULL'
);

CREATE TABLE two_statements(c int);
ALTER TABLE two_statements ALTER COLUMN c SET NOT NULL;
ALTER TABLE two_statements ALTER COLUMN c DROP NOT NULL;
SELECT assert_false(
    is_not_null('two_statements', 'c'),
    'SET NOT NULL c then DROP NOT NULL c as two statements leaves c nullable'
);

CREATE TABLE other_column(c int, d int NOT NULL);
ALTER TABLE other_column ALTER COLUMN c SET NOT NULL, ALTER COLUMN d DROP NOT NULL;
SELECT assert_true(
    is_not_null('other_column', 'c') AND NOT is_not_null('other_column', 'd'),
    'SET NOT NULL c, DROP NOT NULL d in one statement does what the two statements do'
);
