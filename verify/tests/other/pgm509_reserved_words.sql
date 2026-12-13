-- @claim: PG 16 to 19 reserve the same 101 words (pg_get_keywords() catcode R or T), the list in src/rules/reserved_keywords.rs
-- @claim: PG 14 and 15 reserve those words except system_user, so the newest list is also the union over every supported version (PGM509)
-- @min_version: 14

SELECT assert_eq(
    (SELECT md5(string_agg(word, ',' ORDER BY word COLLATE "C"))
       FROM (SELECT word FROM pg_get_keywords() WHERE catcode IN ('R', 'T')
             UNION
             SELECT 'system_user') reserved_or_system_user),
    '5184118a1e1cc2fbd5a40133533f0c1f',
    'the reserved words, with system_user added, are the same list on every version');

SELECT assert_eq(
    (SELECT count(*) FROM pg_get_keywords() WHERE catcode IN ('R', 'T')),
    CASE WHEN current_setting('server_version_num')::int >= 160000 THEN 101 ELSE 100 END::bigint,
    '101 reserved words from PG 16, 100 before');

SELECT assert_eq(
    (SELECT count(*) FROM pg_get_keywords() WHERE word = 'system_user' AND catcode IN ('R', 'T')),
    CASE WHEN current_setting('server_version_num')::int >= 160000 THEN 1 ELSE 0 END::bigint,
    'system_user is reserved from PG 16 and not a keyword before');
