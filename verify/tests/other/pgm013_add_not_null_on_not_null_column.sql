-- @claim: ADD NOT NULL col, and ADD CONSTRAINT name NOT NULL col, scan the table once on a nullable column (PGM013)
-- @claim: On a column that is already NOT NULL, ADD NOT NULL col scans nothing, and so does ADD CONSTRAINT name NOT NULL col: accepted under the name the column's constraint has, rejected (55000) under another
-- @claim: DROP CONSTRAINT of the column's not-null constraint with SET NOT NULL, or with ADD NOT NULL, in one statement scans the table, though the column was NOT NULL before
-- @min_version: 18

CREATE FUNCTION scans(rel text) RETURNS bigint LANGUAGE sql AS $$
    SELECT pg_stat_get_xact_numscans(rel::regclass)
$$;

CREATE FUNCTION not_null_constraints(rel text) RETURNS text LANGUAGE sql AS $$
    SELECT COALESCE(string_agg(conname, ',' ORDER BY conname), '<none>') FROM pg_constraint
    WHERE conrelid = rel::regclass AND contype = 'n'
$$;

CREATE TABLE ann (declared int NOT NULL, v text, w text);
INSERT INTO ann SELECT g, 'x', 'y' FROM generate_series(1, 1000) g;

BEGIN;
SELECT scans('ann') AS at_start \gset
ALTER TABLE ann ADD NOT NULL v;
SELECT scans('ann') AS after_unnamed_nullable \gset
ALTER TABLE ann ADD CONSTRAINT ann_w_nn NOT NULL w;
SELECT scans('ann') AS after_named_nullable \gset
ALTER TABLE ann ADD NOT NULL declared;
SELECT scans('ann') AS after_unnamed_not_null \gset
ALTER TABLE ann ADD CONSTRAINT ann_w_nn NOT NULL w;
SELECT :'LAST_ERROR_SQLSTATE' AS same_name_sqlstate \gset
SELECT scans('ann') AS after_same_name \gset
SAVEPOINT before_other_name;
ALTER TABLE ann ADD CONSTRAINT ann_declared_other NOT NULL declared;
ROLLBACK TO SAVEPOINT before_other_name;
SELECT :'LAST_ERROR_SQLSTATE' AS other_name_sqlstate \gset
SELECT scans('ann') AS after_other_name \gset
COMMIT;

SELECT assert_eq((:after_unnamed_nullable - :at_start)::bigint, 1::bigint,
    'ADD NOT NULL on a nullable column scans the table once');
SELECT assert_eq((:after_named_nullable - :after_unnamed_nullable)::bigint, 1::bigint,
    'ADD CONSTRAINT name NOT NULL on a nullable column scans the table once');
SELECT assert_eq((:after_unnamed_not_null - :after_named_nullable)::bigint, 0::bigint,
    'ADD NOT NULL on a column that is already NOT NULL scans nothing');
SELECT assert_eq((:after_same_name - :after_unnamed_not_null)::bigint, 0::bigint,
    'ADD CONSTRAINT NOT NULL under the name the column''s constraint has scans nothing');
SELECT assert_eq((:after_other_name - :after_same_name)::bigint, 0::bigint,
    'ADD CONSTRAINT NOT NULL under another name scans nothing');
SELECT assert_eq(:'same_name_sqlstate', '00000',
    'ADD CONSTRAINT NOT NULL under the name the column''s constraint has is accepted');
SELECT assert_eq(:'other_name_sqlstate', '55000',
    'ADD CONSTRAINT NOT NULL under another name is rejected with 55000');
SELECT assert_eq(not_null_constraints('ann'), 'ann_declared_not_null,ann_v_not_null,ann_w_nn',
    'The column keeps the one not-null constraint it had');

CREATE TABLE ann_swap (id int, v text NOT NULL, w text NOT NULL);
INSERT INTO ann_swap SELECT g, 'x', 'y' FROM generate_series(1, 1000) g;
BEGIN;
SELECT scans('ann_swap') AS before_swap \gset
ALTER TABLE ann_swap DROP CONSTRAINT ann_swap_v_not_null, ALTER COLUMN v SET NOT NULL;
SELECT scans('ann_swap') AS after_drop_and_set \gset
ALTER TABLE ann_swap DROP CONSTRAINT ann_swap_w_not_null, ADD NOT NULL w;
SELECT scans('ann_swap') AS after_drop_and_add \gset
COMMIT;
SELECT assert_eq((:after_drop_and_set - :before_swap)::bigint, 1::bigint,
    'DROP CONSTRAINT of the not-null constraint with SET NOT NULL in one statement scans the table once');
SELECT assert_eq((:after_drop_and_add - :after_drop_and_set)::bigint, 1::bigint,
    'DROP CONSTRAINT of the not-null constraint with ADD NOT NULL in one statement scans the table once');
