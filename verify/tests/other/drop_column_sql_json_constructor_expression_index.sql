-- @claim: From PG 16, DROP COLUMN drops an expression index that references the column inside JSON_OBJECT or JSON_ARRAY
-- @claim: DROP COLUMN keeps such an index when the form does not reference the column
-- @min_version: 16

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
