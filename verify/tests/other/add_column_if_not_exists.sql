-- @claim: ADD COLUMN IF NOT EXISTS of a column the table has is skipped as a whole: the column keeps its type, nullability and default, and no inline FOREIGN KEY, UNIQUE, CHECK or PRIMARY KEY of the new definition is added
-- @claim: The other subcommands of the same ALTER TABLE still run
-- @claim: A column the same statement drops is gone when ADD COLUMN IF NOT EXISTS looks, so it is added
-- @claim: Of two ADD COLUMN IF NOT EXISTS of one new column in one statement, the first adds it and the second is skipped
-- @min_version: 14

CREATE SCHEMA app;
SET search_path = app, public;

CREATE FUNCTION column_definition(tbl text, col text) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT coalesce(
        (SELECT format_type(a.atttypid, a.atttypmod)
                || CASE WHEN a.attnotnull THEN ' NOT NULL' ELSE '' END
                || CASE WHEN a.atthasdef THEN ' DEFAULT' ELSE '' END
           FROM pg_attribute a
          WHERE a.attrelid = to_regclass(tbl) AND a.attname = col AND NOT a.attisdropped),
        '<no column>');
$$;

CREATE FUNCTION constraints_of_every_kind(tbl text) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT 'p=' || constraint_names(tbl, 'p') || ' u=' || constraint_names(tbl, 'u')
        || ' f=' || constraint_names(tbl, 'f') || ' c=' || constraint_names(tbl, 'c');
$$;

CREATE TABLE customers (id bigint PRIMARY KEY);
CREATE TABLE orders (id bigint, customer_id bigint, code text);

ALTER TABLE orders ADD COLUMN IF NOT EXISTS customer_id int NOT NULL DEFAULT 0 REFERENCES customers (id);
ALTER TABLE orders ADD COLUMN IF NOT EXISTS code varchar(10) UNIQUE CHECK (code <> '');
ALTER TABLE orders ADD COLUMN IF NOT EXISTS id int PRIMARY KEY;

SELECT assert_eq(
    column_definition('app.orders', 'customer_id') || '; ' || column_definition('app.orders', 'code')
        || '; ' || column_definition('app.orders', 'id'),
    'bigint; text; bigint',
    'the existing columns keep their type, nullability and default');
SELECT assert_eq(constraints_of_every_kind('app.orders'), 'p=<none> u=<none> f=<none> c=<none>',
    'no inline constraint of a skipped ADD COLUMN is added');
SELECT assert_eq(index_names('app.orders'), '<none>', 'no index is created for a skipped ADD COLUMN');

ALTER TABLE orders
    ADD COLUMN IF NOT EXISTS code varchar(10) UNIQUE,
    ADD COLUMN note text,
    ADD CONSTRAINT orders_id_check CHECK (id > 0);

SELECT assert_eq(
    column_definition('app.orders', 'note') || '; ' || constraints_of_every_kind('app.orders'),
    'text; p=<none> u=<none> f=<none> c=orders_id_check',
    'the other subcommands of the statement run');

ALTER TABLE orders DROP COLUMN code, ADD COLUMN IF NOT EXISTS code varchar(10) UNIQUE;

SELECT assert_eq(
    column_definition('app.orders', 'code') || '; ' || constraints_of_every_kind('app.orders'),
    'character varying(10); p=<none> u=orders_code_key f=<none> c=orders_id_check',
    'a column dropped in the same statement is added again, with its constraint');

ALTER TABLE orders
    ADD COLUMN IF NOT EXISTS region int,
    ADD COLUMN IF NOT EXISTS region text REFERENCES customers (id);

SELECT assert_eq(
    column_definition('app.orders', 'region') || '; ' || constraint_names('app.orders', 'f'),
    'integer; <none>',
    'the second ADD COLUMN IF NOT EXISTS of one column in a statement is skipped');
