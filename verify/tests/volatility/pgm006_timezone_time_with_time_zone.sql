-- @claim: timezone(text, time with time zone) is volatile on PG 14 and stable from PG 15; no other timezone() overload is volatile on any version
-- @claim: src/rules/fn_volatility.rs holds one volatility per name, the most volatile overload on the newest version, so PGM006 takes timezone() for stable
-- @min_version: 14

SELECT assert_eq(
    (SELECT provolatile::text FROM pg_proc WHERE oid = 'pg_catalog.timezone(text, time with time zone)'::regprocedure),
    CASE WHEN current_setting('server_version_num')::int >= 150000 THEN 's' ELSE 'v' END,
    'timezone(text, timetz) is volatile on PG 14, stable from PG 15');

SELECT assert_eq(
    (SELECT count(*)
       FROM pg_proc
      WHERE proname = 'timezone'
        AND pronamespace = 'pg_catalog'::regnamespace
        AND provolatile = 'v'
        AND oid <> 'pg_catalog.timezone(text, time with time zone)'::regprocedure),
    0::bigint,
    'no other timezone() overload is volatile');

SELECT assert_eq(
    (SELECT max(provolatile)::text FROM pg_proc WHERE proname = 'timezone' AND pronamespace = 'pg_catalog'::regnamespace),
    CASE WHEN current_setting('server_version_num')::int >= 150000 THEN 's' ELSE 'v' END,
    'the most volatile timezone() overload is volatile on PG 14, stable from PG 15');
