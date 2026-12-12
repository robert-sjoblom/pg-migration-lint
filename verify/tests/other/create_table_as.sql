-- @claim: CREATE TABLE ... AS and SELECT ... INTO create an ordinary table with the query's columns and no constraint, index or NOT NULL from the source table
-- @claim: CREATE TABLE IF NOT EXISTS ... AS of a table that exists changes nothing; without IF NOT EXISTS, and with SELECT ... INTO, it fails with 42P07
-- @claim: CREATE TEMP TABLE ... AS and SELECT ... INTO TEMP create the table in the session's temporary schema
-- @min_version: 14

CREATE SCHEMA app;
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

CREATE FUNCTION table_summary(tbl text) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT format('kind=%s persistence=%s columns=%s not_null=%s constraints=%s indexes=%s',
        c.relkind, c.relpersistence,
        (SELECT string_agg(attname::text, ',' ORDER BY attnum)
           FROM pg_attribute WHERE attrelid = c.oid AND attnum > 0 AND NOT attisdropped),
        (SELECT count(*) FROM pg_attribute WHERE attrelid = c.oid AND attnum > 0 AND attnotnull),
        (SELECT count(*) FROM pg_constraint WHERE conrelid = c.oid),
        index_names(tbl))
      FROM pg_class c WHERE c.oid = to_regclass(tbl);
$$;

CREATE TABLE orders (id int PRIMARY KEY, code text NOT NULL UNIQUE, total numeric CHECK (total >= 0));
INSERT INTO orders VALUES (1, 'a', 10);

CREATE TABLE orders_archive AS SELECT * FROM orders;
SELECT * INTO orders_copy FROM orders;

SELECT assert_eq(table_summary('app.orders_archive'),
    'kind=r persistence=p columns=id,code,total not_null=0 constraints=0 indexes=<none>',
    'CREATE TABLE AS: an ordinary table without constraints, indexes or NOT NULL');
SELECT assert_eq(table_summary('app.orders_copy'),
    'kind=r persistence=p columns=id,code,total not_null=0 constraints=0 indexes=<none>',
    'SELECT INTO: an ordinary table without constraints, indexes or NOT NULL');

SELECT assert_eq(statement_error('CREATE TABLE IF NOT EXISTS orders_archive AS SELECT 1 AS other'),
    '<no error>', 'CREATE TABLE IF NOT EXISTS ... AS of an existing table does not fail');
SELECT assert_eq(table_summary('app.orders_archive'),
    'kind=r persistence=p columns=id,code,total not_null=0 constraints=0 indexes=<none>',
    'and leaves the existing table as it was');
SELECT assert_eq(statement_error('CREATE TABLE orders_archive AS SELECT 1 AS other'),
    '42P07 relation "orders_archive" already exists',
    'CREATE TABLE ... AS of an existing table fails');
SELECT assert_eq(statement_error('SELECT 1 AS other INTO orders_copy'),
    '42P07 relation "orders_copy" already exists',
    'SELECT ... INTO an existing table fails');

CREATE TEMP TABLE scratch_a AS SELECT * FROM orders;
SELECT * INTO TEMP scratch_b FROM orders;

SELECT assert_eq(
    (SELECT string_agg(c.relname::text || ':' || c.relpersistence::text
                || ':' || (c.relnamespace = pg_my_temp_schema())::text, ',' ORDER BY c.relname)
       FROM pg_class c WHERE c.relname IN ('scratch_a', 'scratch_b')),
    'scratch_a:t:true,scratch_b:t:true',
    'the TEMP forms create temporary tables in the session''s temporary schema');
