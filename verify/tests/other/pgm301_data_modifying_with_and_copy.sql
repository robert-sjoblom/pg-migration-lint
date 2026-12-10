-- @claim: A DELETE in the top-level WITH clause of an INSERT deletes its rows
-- @claim: A data-modifying WITH written on the SELECT of an INSERT is rejected (0A000) and changes nothing
-- @claim: An UPDATE in the WITH clause of a SELECT updates its rows
-- @claim: COPY table FROM inserts rows
-- @min_version: 14

CREATE TABLE orders (id int PRIMARY KEY, status text);
CREATE TABLE archive (id int PRIMARY KEY, status text);
INSERT INTO orders VALUES (1, 'x'), (2, 'x'), (3, 'keep'), (4, 'keep');

WITH gone AS (DELETE FROM orders WHERE id = 1 RETURNING id, status)
INSERT INTO archive SELECT id, status FROM gone;
SELECT assert_eq((SELECT count(*) FROM orders), 3::bigint,
    'WITH (DELETE) written before INSERT deletes the row');
SELECT assert_eq((SELECT count(*) FROM archive), 1::bigint,
    'and the INSERT gets the deleted row');

DO $$
BEGIN
    EXECUTE 'INSERT INTO archive WITH gone AS (DELETE FROM orders WHERE id = 2 RETURNING id, status)
             SELECT id, status FROM gone';
    PERFORM assert_eq('accepted', '0A000', 'WITH (DELETE) written on the SELECT of an INSERT is rejected');
EXCEPTION WHEN OTHERS THEN
    PERFORM assert_eq(SQLSTATE, '0A000', 'WITH (DELETE) written on the SELECT of an INSERT is rejected');
END $$;
SELECT assert_eq((SELECT count(*) FROM orders), 3::bigint,
    'the rejected statement deleted nothing');

WITH changed AS (UPDATE orders SET status = 'done' WHERE id = 3 RETURNING id)
SELECT count(*) FROM changed;
SELECT assert_eq((SELECT status FROM orders WHERE id = 3), 'done',
    'WITH (UPDATE) under a SELECT updates the row');

COPY orders (id, status) FROM PROGRAM 'echo "9,copied"' WITH (FORMAT csv);
SELECT assert_eq((SELECT status FROM orders WHERE id = 9), 'copied',
    'COPY ... FROM inserts the row');
