-- @claim: From PG 16, a column tested with IS JSON counts toward an unnamed CHECK's name like any other referenced column
-- @claim: From PG 16, a column referenced inside JSON_OBJECT or JSON_ARRAY counts the same way
-- @min_version: 16

CREATE SCHEMA app;
SET search_path = app, public;

CREATE TABLE ck_is_json (doc text, CHECK (doc IS JSON OBJECT));
SELECT assert_eq(constraint_names('app.ck_is_json', 'c'), 'ck_is_json_doc_check',
    'CHECK (doc IS JSON OBJECT) references doc: {table}_{col}_check');

CREATE TABLE ck_is_json_two (doc text, alt text, CHECK (doc IS JSON OR alt IS JSON));
SELECT assert_eq(constraint_names('app.ck_is_json_two', 'c'), 'ck_is_json_two_check',
    'two columns tested with IS JSON give {table}_check');

CREATE TABLE ck_json_array (v int, CHECK (JSON_ARRAY(v, 1) IS NOT NULL));
SELECT assert_eq(constraint_names('app.ck_json_array', 'c'), 'ck_json_array_v_check',
    'CHECK referencing one column inside JSON_ARRAY is {table}_{col}_check');

CREATE TABLE ck_json_object (k text, v int, CHECK (JSON_OBJECT(k: v) IS NOT NULL));
SELECT assert_eq(constraint_names('app.ck_json_object', 'c'), 'ck_json_object_check',
    'CHECK referencing a key column and a value column inside JSON_OBJECT is {table}_check');

CREATE TABLE ck_json_object_key (k text, CHECK (JSON_OBJECT(k: 1) IS NOT NULL));
SELECT assert_eq(constraint_names('app.ck_json_object_key', 'c'), 'ck_json_object_key_k_check',
    'CHECK referencing one column as a JSON_OBJECT key is {table}_{col}_check');

CREATE TABLE ck_json_object_value (v int, CHECK (JSON_OBJECT('k': v) IS NOT NULL));
SELECT assert_eq(constraint_names('app.ck_json_object_value', 'c'), 'ck_json_object_value_v_check',
    'CHECK referencing one column as a JSON_OBJECT value is {table}_{col}_check');
