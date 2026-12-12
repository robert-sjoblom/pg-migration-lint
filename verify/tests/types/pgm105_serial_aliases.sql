-- @claim: serial2, serial4 and serial8 are accepted as column types and give smallint, integer and bigint columns
-- @claim: Each gets a nextval() default from a sequence of its own, like smallserial, serial and bigserial
-- @min_version: 14

CREATE TABLE serial_aliases (a serial2, b serial4, c serial8, d smallserial, e serial, f bigserial);

SELECT assert_eq(
    (SELECT string_agg(format_type(atttypid, atttypmod), ',' ORDER BY attnum) FROM pg_attribute
      WHERE attrelid = 'serial_aliases'::regclass AND attnum > 0),
    'smallint,integer,bigint,smallint,integer,bigint',
    'serial2, serial4 and serial8 have the types of smallserial, serial and bigserial');

SELECT assert_eq(
    (SELECT count(DISTINCT pg_get_expr(adbin, adrelid)) FROM pg_attrdef
      WHERE adrelid = 'serial_aliases'::regclass
        AND pg_get_expr(adbin, adrelid) LIKE 'nextval(%'),
    6::bigint,
    'every serial column, alias or not, has a nextval() default from a sequence of its own');

SELECT assert_true(
    (SELECT bool_and(attnotnull) FROM pg_attribute
      WHERE attrelid = 'serial_aliases'::regclass AND attnum > 0),
    'every serial column, alias or not, is NOT NULL');
