-- @claim: ADD COLUMN with volatile default forces table rewrite (PGM006)
-- @claim: ADD COLUMN with non-volatile default does NOT rewrite (lazy apply)
-- @claim: A volatile call anywhere in the default expression forces the rewrite; a stable call inside an expression does not
-- @claim: A volatile call in a branch the planner removes (CASE WHEN true, COALESCE after a constant) does NOT rewrite
-- @claim: A volatile call inside an XML form (XMLELEMENT, XMLFOREST, XMLCONCAT, XMLPI, XMLROOT, XMLPARSE, XMLSERIALIZE, XMLEXISTS, IS DOCUMENT) forces the rewrite
-- @claim: A volatile call inside a SQL/JSON form forces the rewrite: JSON_OBJECT and JSON_ARRAY from PG 16, JSON, JSON_SCALAR, JSON_SERIALIZE, JSON_VALUE, JSON_QUERY and JSON_EXISTS from PG 17. Earlier versions reject the statement
-- @claim: An XML or SQL/JSON form with no volatile call in it does NOT rewrite
-- @min_version: 14

-- Setup rewrite detection
SELECT rewrite_trap_setup();

CREATE TABLE test_vd(id int, val text);
INSERT INTO test_vd SELECT g, md5(g::text) FROM generate_series(1, 1000) g;

-- Test 1: Non-volatile default should NOT rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN created_at timestamptz DEFAULT '2024-01-01'::timestamptz;

SELECT assert_false(
    rewrite_trap_fired(),
    'Non-volatile literal default does NOT rewrite (lazy apply)'
);

-- Test 2: Volatile default (clock_timestamp) SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN updated_at timestamptz DEFAULT clock_timestamp();

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile default (clock_timestamp) DOES rewrite'
);

-- Test 3: Volatile default (random) SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN rand_val double precision DEFAULT random();

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile default (random) DOES rewrite'
);

-- Test 4: Volatile default (gen_random_uuid) SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN uuid_val uuid DEFAULT gen_random_uuid();

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile default (gen_random_uuid) DOES rewrite'
);

-- Test 5: Non-volatile function default should NOT rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN zero_val int DEFAULT 0;

SELECT assert_false(
    rewrite_trap_fired(),
    'Non-volatile literal 0 default does NOT rewrite'
);

-- Test 6: Volatile call inside an operator expression SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN scaled_rand double precision DEFAULT (random() * 10);

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile call inside an expression (random() * 10) DOES rewrite'
);

-- Test 7: Volatile call in the arguments of an immutable function SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN token text DEFAULT md5(random()::text);

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile call nested in an immutable call (md5(random()::text)) DOES rewrite'
);

-- Test 8: Cast of a volatile call SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN public_ref text DEFAULT (gen_random_uuid())::text;

SELECT assert_true(
    rewrite_trap_fired(),
    'Cast of a volatile call ((gen_random_uuid())::text) DOES rewrite'
);

-- Test 9: Sequence value inside COALESCE SHOULD rewrite
CREATE SEQUENCE test_vd_position_seq;
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN position bigint DEFAULT COALESCE(nextval('test_vd_position_seq'), 0);

SELECT assert_true(
    rewrite_trap_fired(),
    'Sequence value inside COALESCE (COALESCE(nextval(...), 0)) DOES rewrite'
);

-- Test 10: Volatile call in a CASE result that can be chosen SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN stamped_at timestamptz
    DEFAULT CASE WHEN EXTRACT(dow FROM now()) = 0 THEN clock_timestamp() ELSE now() END;

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile call in a CASE result (CASE WHEN ... THEN clock_timestamp() ...) DOES rewrite'
);

-- Test 11: Stable call inside an expression should NOT rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN expires_at timestamptz DEFAULT (now() + interval '1 day');

SELECT assert_false(
    rewrite_trap_fired(),
    'Stable call inside an expression (now() + interval) does NOT rewrite'
);

-- Test 12: Stable call with AT TIME ZONE should NOT rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN created_utc timestamp DEFAULT (now() AT TIME ZONE 'UTC');

SELECT assert_false(
    rewrite_trap_fired(),
    'Stable call with AT TIME ZONE (now() AT TIME ZONE ''UTC'') does NOT rewrite'
);

-- Test 13: Volatile call in a CASE branch the planner removes should NOT rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN dead_branch double precision DEFAULT CASE WHEN true THEN 0 ELSE random() END;

SELECT assert_false(
    rewrite_trap_fired(),
    'Volatile call in a removed CASE branch (CASE WHEN true THEN 0 ELSE random() END) does NOT rewrite'
);

-- Test 14: Volatile call after a constant in COALESCE should NOT rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN dead_argument double precision DEFAULT COALESCE(1, random());

SELECT assert_false(
    rewrite_trap_fired(),
    'Volatile call after a constant in COALESCE (COALESCE(1, random())) does NOT rewrite'
);

-- XML forms. Every supported version has them; the server needs libxml.

-- Test 15: Volatile call inside XMLELEMENT SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN xml_element xml DEFAULT XMLELEMENT(name a, random());

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile call inside an XML form (XMLELEMENT(name a, random())) DOES rewrite'
);

-- Test 16: Volatile call inside XMLATTRIBUTES of XMLELEMENT SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN xml_attribute xml DEFAULT XMLELEMENT(name a, XMLATTRIBUTES(random() AS r));

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile call inside an XML form (XMLELEMENT(name a, XMLATTRIBUTES(random() AS r))) DOES rewrite'
);

-- Test 17: Volatile call inside XMLFOREST SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN xml_forest xml DEFAULT XMLFOREST(random() AS a);

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile call inside an XML form (XMLFOREST(random() AS a)) DOES rewrite'
);

-- Test 18: Volatile call inside XMLCONCAT SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN xml_concat xml DEFAULT XMLCONCAT(random()::text::xml, '<a/>');

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile call inside an XML form (XMLCONCAT(random()::text::xml, ''<a/>'')) DOES rewrite'
);

-- Test 19: Volatile call inside XMLPI SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN xml_pi xml DEFAULT XMLPI(name a, random()::text);

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile call inside an XML form (XMLPI(name a, random()::text)) DOES rewrite'
);

-- Test 20: Volatile call inside XMLROOT SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN xml_root xml DEFAULT XMLROOT('<a/>'::xml, VERSION random()::text);

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile call inside an XML form (XMLROOT(''<a/>''::xml, VERSION random()::text)) DOES rewrite'
);

-- Test 21: Volatile call inside XMLPARSE SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN xml_parse xml DEFAULT XMLPARSE(CONTENT random()::text);

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile call inside an XML form (XMLPARSE(CONTENT random()::text)) DOES rewrite'
);

-- Test 22: Volatile call inside XMLSERIALIZE SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN xml_serialize text DEFAULT XMLSERIALIZE(CONTENT random()::text::xml AS text);

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile call inside an XML form (XMLSERIALIZE(CONTENT random()::text::xml AS text)) DOES rewrite'
);

-- Test 23: Volatile call inside XMLEXISTS SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN xml_exists boolean DEFAULT XMLEXISTS('//a' PASSING BY REF (('<a>' || random()::text || '</a>')::xml));

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile call inside an XML form (XMLEXISTS(''//a'' PASSING BY REF ((''<a>'' || random()::text || ''</a>'')::xml))) DOES rewrite'
);

-- Test 24: Volatile call inside IS DOCUMENT SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN xml_is_document boolean DEFAULT (random()::text::xml IS DOCUMENT);

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile call inside an XML form ((random()::text::xml IS DOCUMENT)) DOES rewrite'
);

-- Test 25: XML form with no volatile call should NOT rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN xml_constant xml DEFAULT XMLELEMENT(name a, XMLATTRIBUTES(1 AS r), 'b');

SELECT assert_false(
    rewrite_trap_fired(),
    'XML form with no volatile call (XMLELEMENT(name a, XMLATTRIBUTES(1 AS r), ''b'')) does NOT rewrite'
);

-- SQL/JSON forms. A version without the syntax rejects the ALTER TABLE, so
-- nothing is rewritten there, and psql carries on.
CREATE FUNCTION test_vd_has_column(column_name name) RETURNS bool LANGUAGE sql AS $$
    SELECT EXISTS (SELECT FROM pg_attribute
                    WHERE attrelid = 'test_vd'::regclass AND attname = column_name AND NOT attisdropped)
$$;

SELECT (current_setting('server_version_num')::int >= 160000)::text AS has_json_constructors,
       (current_setting('server_version_num')::int >= 170000)::text AS has_json_query_functions
\gset

-- Test 26: Volatile call inside JSON_OBJECT SHOULD rewrite (PG 16+)
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN json_object json DEFAULT JSON_OBJECT('a': random());

SELECT assert_eq(
    rewrite_trap_fired()::text, :'has_json_constructors',
    'Volatile call inside a SQL/JSON form (JSON_OBJECT(''a'': random())) DOES rewrite from PG 16; earlier versions reject it'
);

-- Test 27: Volatile call inside JSON_ARRAY SHOULD rewrite (PG 16+)
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN json_array json DEFAULT JSON_ARRAY(random(), 1);

SELECT assert_eq(
    rewrite_trap_fired()::text, :'has_json_constructors',
    'Volatile call inside a SQL/JSON form (JSON_ARRAY(random(), 1)) DOES rewrite from PG 16; earlier versions reject it'
);

-- Test 28: Volatile call inside JSON() SHOULD rewrite. PG 14 to 16 read
-- JSON(x) as a cast to json, PG 17+ as the SQL/JSON constructor.
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN json_parse json DEFAULT JSON(random()::text);

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile call inside JSON() (JSON(random()::text)) DOES rewrite, as a cast on PG 14 to 16 and as a SQL/JSON constructor from PG 17'
);

-- Test 29: Volatile call inside JSON_SCALAR SHOULD rewrite (PG 17+)
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN json_scalar json DEFAULT JSON_SCALAR(random());

SELECT assert_eq(
    rewrite_trap_fired()::text, :'has_json_query_functions',
    'Volatile call inside a SQL/JSON form (JSON_SCALAR(random())) DOES rewrite from PG 17; earlier versions reject it'
);

-- Test 30: Volatile call inside JSON_SERIALIZE SHOULD rewrite (PG 17+)
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN json_serialize text DEFAULT JSON_SERIALIZE(to_json(random()));

SELECT assert_eq(
    rewrite_trap_fired()::text, :'has_json_query_functions',
    'Volatile call inside a SQL/JSON form (JSON_SERIALIZE(to_json(random()))) DOES rewrite from PG 17; earlier versions reject it'
);

-- Test 31: Volatile call inside JSON_VALUE SHOULD rewrite (PG 17+)
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN json_value text DEFAULT JSON_VALUE(to_jsonb(random()), '$');

SELECT assert_eq(
    rewrite_trap_fired()::text, :'has_json_query_functions',
    'Volatile call inside a SQL/JSON form (JSON_VALUE(to_jsonb(random()), ''$'')) DOES rewrite from PG 17; earlier versions reject it'
);

-- Test 32: Volatile call inside JSON_QUERY SHOULD rewrite (PG 17+)
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN json_query jsonb DEFAULT JSON_QUERY(to_jsonb(random()), '$');

SELECT assert_eq(
    rewrite_trap_fired()::text, :'has_json_query_functions',
    'Volatile call inside a SQL/JSON form (JSON_QUERY(to_jsonb(random()), ''$'')) DOES rewrite from PG 17; earlier versions reject it'
);

-- Test 33: Volatile call inside JSON_EXISTS SHOULD rewrite (PG 17+)
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN json_exists boolean DEFAULT JSON_EXISTS(to_jsonb(random()), '$');

SELECT assert_eq(
    rewrite_trap_fired()::text, :'has_json_query_functions',
    'Volatile call inside a SQL/JSON form (JSON_EXISTS(to_jsonb(random()), ''$'')) DOES rewrite from PG 17; earlier versions reject it'
);

-- Test 34: Volatile call in the PASSING clause of JSON_VALUE SHOULD rewrite (PG 17+)
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN json_value_passing text DEFAULT JSON_VALUE('{}'::jsonb, '$.a' PASSING random() AS v);

SELECT assert_eq(
    rewrite_trap_fired()::text, :'has_json_query_functions',
    'Volatile call inside a SQL/JSON form (JSON_VALUE(''{}''::jsonb, ''$.a'' PASSING random() AS v)) DOES rewrite from PG 17; earlier versions reject it'
);

-- Test 35: Volatile call in the ON EMPTY default of JSON_VALUE SHOULD rewrite (PG 17+)
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN json_value_on_empty text DEFAULT JSON_VALUE('{}'::jsonb, '$.a' DEFAULT random()::text ON EMPTY);

SELECT assert_eq(
    rewrite_trap_fired()::text, :'has_json_query_functions',
    'Volatile call inside a SQL/JSON form (JSON_VALUE(''{}''::jsonb, ''$.a'' DEFAULT random()::text ON EMPTY)) DOES rewrite from PG 17; earlier versions reject it'
);

-- Test 36: SQL/JSON constructor with no volatile call should NOT rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN json_constant json DEFAULT JSON_OBJECT('a': JSON_ARRAY(1, 2));

SELECT assert_eq(
    (NOT rewrite_trap_fired() AND test_vd_has_column('json_constant'))::text, :'has_json_constructors',
    'SQL/JSON constructor with no volatile call (JSON_OBJECT(''a'': JSON_ARRAY(1, 2))) is added and does NOT rewrite from PG 16; earlier versions reject it'
);

-- Test 37: SQL/JSON query function with no volatile call should NOT rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN json_value_constant text DEFAULT JSON_VALUE('{"a": 1}'::jsonb, '$.a');

SELECT assert_eq(
    (NOT rewrite_trap_fired() AND test_vd_has_column('json_value_constant'))::text, :'has_json_query_functions',
    'SQL/JSON query function with no volatile call (JSON_VALUE(''{"a": 1}''::jsonb, ''$.a'')) is added and does NOT rewrite from PG 17; earlier versions reject it'
);

-- Cleanup
SELECT rewrite_trap_teardown();
DROP FUNCTION test_vd_has_column(name);
DROP TABLE test_vd;
