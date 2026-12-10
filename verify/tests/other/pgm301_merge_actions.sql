-- @claim: One MERGE can insert, update and delete rows of its target table, one action per WHEN clause that matches
-- @claim: WHEN ... THEN DO NOTHING changes no row
-- @min_version: 15

CREATE TABLE orders (id int PRIMARY KEY, status text);
CREATE TABLE staged (id int PRIMARY KEY, status text);
INSERT INTO orders VALUES (1, 'old'), (2, 'old'), (3, 'old');
INSERT INTO staged VALUES (1, NULL), (2, 'new'), (4, 'new');

MERGE INTO orders o USING staged s ON o.id = s.id
  WHEN MATCHED AND s.status IS NULL THEN DELETE
  WHEN MATCHED THEN UPDATE SET status = s.status
  WHEN NOT MATCHED THEN INSERT (id, status) VALUES (s.id, s.status);

SELECT assert_eq((SELECT string_agg(id || ':' || status, ',' ORDER BY id) FROM orders),
    '2:new,3:old,4:new',
    'MERGE deleted row 1, updated row 2 and inserted row 4');

MERGE INTO orders o USING staged s ON o.id = s.id
  WHEN MATCHED THEN DO NOTHING;
SELECT assert_eq((SELECT string_agg(id || ':' || status, ',' ORDER BY id) FROM orders),
    '2:new,3:old,4:new',
    'MERGE with only DO NOTHING changes no row');
