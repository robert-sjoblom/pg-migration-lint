-- @claim: DROP COLUMN drops an expression index that references the column inside a SQL/JSON form: JSON_OBJECT, JSON_ARRAY, JSON_SCALAR, or the context item of JSON_VALUE, JSON_QUERY or JSON_EXISTS
-- @claim: DROP COLUMN keeps such an index when the form does not reference the column
-- @min_version: 17

CREATE SCHEMA app;
SET search_path = app, public;

CREATE TABLE ex_json_object (a int, b int);
CREATE INDEX ex_json_object_idx ON ex_json_object ((JSON_OBJECT('k': a RETURNING jsonb)));
SELECT assert_eq(index_names('app.ex_json_object'), 'app.ex_json_object_idx',
    'JSON_OBJECT(''k'': a RETURNING jsonb): the index is created');
ALTER TABLE ex_json_object DROP COLUMN b;
SELECT assert_eq(index_names('app.ex_json_object'), 'app.ex_json_object_idx',
    'JSON_OBJECT(''k'': a RETURNING jsonb): dropping b keeps the index');
ALTER TABLE ex_json_object DROP COLUMN a;
SELECT assert_eq(index_names('app.ex_json_object'), '<none>',
    'JSON_OBJECT(''k'': a RETURNING jsonb): dropping a drops the index');

CREATE TABLE ex_json_array (a int, b int);
CREATE INDEX ex_json_array_idx ON ex_json_array ((JSON_ARRAY(a, b RETURNING jsonb)));
SELECT assert_eq(index_names('app.ex_json_array'), 'app.ex_json_array_idx',
    'JSON_ARRAY(a, b RETURNING jsonb): the index is created');
ALTER TABLE ex_json_array DROP COLUMN b;
SELECT assert_eq(index_names('app.ex_json_array'), '<none>',
    'JSON_ARRAY(a, b RETURNING jsonb): dropping b drops the index');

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
