-- @claim: A foreign key follows its referenced table through ALTER TABLE ... RENAME TO
-- @claim: DROP TABLE ... CASCADE of a referenced table removes the foreign keys that reference it and keeps the referencing tables and their columns
-- @claim: DROP TABLE without CASCADE of a table another table references fails with 2BP01 and changes nothing
-- @claim: DROP TABLE without CASCADE succeeds when the same statement drops the referencing table, and for a table only its own foreign key references
-- @claim: DROP SCHEMA ... CASCADE removes the foreign keys tables in other schemas have on its tables
-- @min_version: 14

CREATE SCHEMA app;
CREATE SCHEMA crm;
SET search_path = app, public;

CREATE FUNCTION statement_error(stmt text) RETURNS text
LANGUAGE plpgsql AS $$
BEGIN
    EXECUTE stmt;
    RETURN '<no error>';
EXCEPTION WHEN OTHERS THEN
    RETURN SQLSTATE || ' ' || SQLERRM;
END;
$$;

CREATE FUNCTION foreign_keys(tbl text) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT coalesce(
        (SELECT string_agg(conname::text || '->' || confrelid::regclass::text, ',' ORDER BY conname)
           FROM pg_constraint
          WHERE conrelid = to_regclass(tbl) AND contype = 'f'),
        '<none>');
$$;

CREATE FUNCTION column_names(tbl text) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT coalesce(
        (SELECT string_agg(attname::text, ',' ORDER BY attnum)
           FROM pg_attribute
          WHERE attrelid = to_regclass(tbl) AND attnum > 0 AND NOT attisdropped),
        '<no table>');
$$;

CREATE TABLE customers (id int PRIMARY KEY);
CREATE TABLE orders (id int PRIMARY KEY, customer_id int REFERENCES customers (id));

ALTER TABLE customers RENAME TO clients;
SELECT assert_eq(foreign_keys('app.orders'), 'orders_customer_id_fkey->clients',
    'the foreign key references the table under its new name');

SELECT assert_eq(statement_error('DROP TABLE clients'),
    '2BP01 cannot drop table clients because other objects depend on it',
    'DROP TABLE without CASCADE of a referenced table fails');
SELECT assert_eq(foreign_keys('app.orders') || ' ' || column_names('app.clients'),
    'orders_customer_id_fkey->clients id',
    'the failed DROP TABLE leaves the table and the foreign key');

DROP TABLE clients CASCADE;
SELECT assert_eq(foreign_keys('app.orders') || ' ' || column_names('app.orders'),
    '<none> id,customer_id',
    'CASCADE removes the foreign key and keeps the referencing table and column');

CREATE TABLE regions (id int PRIMARY KEY);
CREATE TABLE shops (id int PRIMARY KEY, region_id int REFERENCES regions (id));
SELECT assert_eq(statement_error('DROP TABLE regions, shops'), '<no error>',
    'dropping the referenced and the referencing table in one statement needs no CASCADE');

CREATE TABLE categories (id int PRIMARY KEY, parent_id int REFERENCES categories (id));
SELECT assert_eq(statement_error('DROP TABLE categories'), '<no error>',
    'a table only its own foreign key references drops without CASCADE');

CREATE TABLE crm.accounts (id int PRIMARY KEY);
CREATE TABLE invoices (id int PRIMARY KEY, account_id int REFERENCES crm.accounts (id));
DROP SCHEMA crm CASCADE;
SELECT assert_eq(foreign_keys('app.invoices') || ' ' || column_names('app.invoices'),
    '<none> id,account_id',
    'DROP SCHEMA CASCADE removes the foreign key a table in another schema has on its table');
