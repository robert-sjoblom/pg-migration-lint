-- @claim: DROP COLUMN drops an expression index that references the column inside JSON_SCALAR, or as the context item of JSON_VALUE, JSON_QUERY or JSON_EXISTS
-- @claim: JSON_OBJECT and JSON_ARRAY, which PG 16 has too, are in drop_column_sql_json_constructor_expression_index.sql
-- @min_version: 17

CREATE SCHEMA app;
SET search_path = app, public;

CREATE TABLE ex_json_scalar (a int, b int);
CREATE INDEX ex_json_scalar_idx ON ex_json_scalar ((JSON_SCALAR(a)::text));
SELECT assert_eq(index_names('app.ex_json_scalar'), 'app.ex_json_scalar_idx',
    'JSON_SCALAR(a)::text: the index is created');
ALTER TABLE ex_json_scalar DROP COLUMN a;
SELECT assert_eq(index_names('app.ex_json_scalar'), '<none>',
    'JSON_SCALAR(a)::text: dropping a drops the index');

CREATE TABLE ex_json_value (doc jsonb, a int);
CREATE INDEX ex_json_value_idx ON ex_json_value ((JSON_VALUE(doc, '$.region')));
SELECT assert_eq(index_names('app.ex_json_value'), 'app.ex_json_value_idx',
    'JSON_VALUE(doc, ''$.region''): the index is created');
ALTER TABLE ex_json_value DROP COLUMN doc;
SELECT assert_eq(index_names('app.ex_json_value'), '<none>',
    'JSON_VALUE(doc, ''$.region''): dropping doc drops the index');

CREATE TABLE ex_json_query (doc jsonb, a int);
CREATE INDEX ex_json_query_idx ON ex_json_query ((JSON_QUERY(doc, '$.tags')));
SELECT assert_eq(index_names('app.ex_json_query'), 'app.ex_json_query_idx',
    'JSON_QUERY(doc, ''$.tags''): the index is created');
ALTER TABLE ex_json_query DROP COLUMN doc;
SELECT assert_eq(index_names('app.ex_json_query'), '<none>',
    'JSON_QUERY(doc, ''$.tags''): dropping doc drops the index');

CREATE TABLE ex_json_exists (doc jsonb, a int);
CREATE INDEX ex_json_exists_idx ON ex_json_exists ((JSON_EXISTS(doc, '$.region')));
SELECT assert_eq(index_names('app.ex_json_exists'), 'app.ex_json_exists_idx',
    'JSON_EXISTS(doc, ''$.region''): the index is created');
ALTER TABLE ex_json_exists DROP COLUMN doc;
SELECT assert_eq(index_names('app.ex_json_exists'), '<none>',
    'JSON_EXISTS(doc, ''$.region''): dropping doc drops the index');
