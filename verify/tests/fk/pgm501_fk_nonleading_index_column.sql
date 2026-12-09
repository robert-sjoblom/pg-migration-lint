-- @claim: An index that holds a foreign key column only in a non-leading position
--   does not serve the equality lookup on that column through PostgreSQL 17: with
--   idx(c, b) as the only index, a lookup on b is a Seq Scan, whatever the
--   cardinality of c. The same holds for a bridge table (x_id, y_id) whose only
--   index is its PRIMARY KEY (x_id, y_id), looked up by y_id, and for FK(a, b)
--   with idx(c, a, b).
-- @claim: From PostgreSQL 18 the B-tree skip scan serves those lookups with an
--   Index Scan when the leading column has few distinct values (3 here). With a
--   leading column that is unique per row they are still a Seq Scan on 18 and 19.
-- @claim: When the rows are wide enough that the index is much smaller than the
--   heap, every version reads the whole of idx(c, b) instead of the heap: the plan
--   says Index Scan, not Seq Scan, but the work still grows with the table.
--   (pgm501_fk_nonleading_index_column.check.sh measures how much of the index.)
-- @claim: This file measures the lookup path, a plain query filtering on the FK
--   columns. The referential-integrity check a DELETE or key UPDATE of the
--   referenced row runs is measured on the same tables in
--   pgm501_fk_nonleading_index_column.check.sh, since the RI trigger's own query is
--   invisible to plain EXPLAIN. The tables are left in place for it.
-- @min_version: 14

CREATE TABLE parent_n(id int PRIMARY KEY);
CREATE TABLE x_n(id int PRIMARY KEY);
CREATE TABLE parent_nab(a int, b int, PRIMARY KEY(a, b));
INSERT INTO parent_n SELECT g FROM generate_series(1, 10000) g;
INSERT INTO x_n SELECT g FROM generate_series(1, 10000) g;
INSERT INTO parent_nab SELECT g, g FROM generate_series(1, 10000) g;

-- Children exist only for ids 2..N, so the check script can delete or update
-- referenced row 1 without the foreign key rejecting the statement.

CREATE TABLE nonlead_hi(id int, b int REFERENCES parent_n(id), c int);
INSERT INTO nonlead_hi SELECT g, g, g FROM generate_series(2, 10000) g;
CREATE INDEX nonlead_hi_c_b_idx ON nonlead_hi(c, b);

CREATE TABLE nonlead_lo(id int, b int REFERENCES parent_n(id), c int);
INSERT INTO nonlead_lo SELECT g, g, g % 3 FROM generate_series(2, 10000) g;
CREATE INDEX nonlead_lo_c_b_idx ON nonlead_lo(c, b);

CREATE TABLE nonlead_wide(id int, b int REFERENCES parent_n(id), c int, pad text);
INSERT INTO nonlead_wide
    SELECT g, g, g, repeat(md5(g::text), 20) FROM generate_series(2, 10000) g;
CREATE INDEX nonlead_wide_c_b_idx ON nonlead_wide(c, b);

CREATE TABLE bridge_hi(
    x_id int REFERENCES x_n(id),
    y_id int REFERENCES parent_n(id),
    PRIMARY KEY(x_id, y_id));
INSERT INTO bridge_hi SELECT g, g FROM generate_series(2, 10000) g;

CREATE TABLE bridge_lo(
    x_id int REFERENCES x_n(id),
    y_id int REFERENCES parent_n(id),
    PRIMARY KEY(x_id, y_id));
INSERT INTO bridge_lo SELECT g % 3 + 1, g FROM generate_series(2, 10000) g;

CREATE TABLE comp_hi(id int, a int, b int, c int,
    FOREIGN KEY(a, b) REFERENCES parent_nab(a, b));
INSERT INTO comp_hi SELECT g, g, g, g FROM generate_series(2, 10000) g;
CREATE INDEX comp_hi_c_a_b_idx ON comp_hi(c, a, b);

CREATE TABLE comp_lo(id int, a int, b int, c int,
    FOREIGN KEY(a, b) REFERENCES parent_nab(a, b));
INSERT INTO comp_lo SELECT g, g, g, g % 3 FROM generate_series(2, 10000) g;
CREATE INDEX comp_lo_c_a_b_idx ON comp_lo(c, a, b);

ANALYZE;

-- Leading column unique per row: Seq Scan on every version.

SELECT assert_explain_contains(
    'SELECT 1 FROM nonlead_hi WHERE b = 1',
    'Seq Scan',
    'idx(c,b), c unique: lookup on b uses Seq Scan'
);

SELECT assert_explain_contains(
    'SELECT 1 FROM bridge_hi WHERE y_id = 1',
    'Seq Scan',
    'bridge PK(x_id,y_id), x_id unique: lookup on y_id uses Seq Scan'
);

SELECT assert_explain_contains(
    'SELECT 1 FROM comp_hi WHERE a = 1 AND b = 1',
    'Seq Scan',
    'idx(c,a,b), c unique: lookup on (a,b) uses Seq Scan'
);

-- Leading column with 3 distinct values: Seq Scan through 17, skip scan from 18.

SELECT assert_explain_contains(
    'SELECT 1 FROM nonlead_lo WHERE b = 1',
    CASE WHEN current_setting('server_version_num')::int >= 180000
         THEN 'Index Only Scan using nonlead_lo_c_b_idx' ELSE 'Seq Scan' END,
    'idx(c,b), c has 3 values: lookup on b uses Seq Scan through 17, the index from 18'
);

SELECT assert_explain_contains(
    'SELECT 1 FROM bridge_lo WHERE y_id = 1',
    CASE WHEN current_setting('server_version_num')::int >= 180000
         THEN 'Index Only Scan using bridge_lo_pkey' ELSE 'Seq Scan' END,
    'bridge PK(x_id,y_id), x_id has 3 values: lookup on y_id uses Seq Scan through 17, the index from 18'
);

SELECT assert_explain_contains(
    'SELECT 1 FROM comp_lo WHERE a = 1 AND b = 1',
    CASE WHEN current_setting('server_version_num')::int >= 180000
         THEN 'Index Only Scan using comp_lo_c_a_b_idx' ELSE 'Seq Scan' END,
    'idx(c,a,b), c has 3 values: lookup on (a,b) uses Seq Scan through 17, the index from 18'
);

-- Wide rows: the planner reads the whole index in preference to the heap.

SELECT assert_explain_contains(
    'SELECT 1 FROM nonlead_wide WHERE b = 1',
    'Index Only Scan using nonlead_wide_c_b_idx',
    'idx(c,b), c unique, wide rows: lookup on b scans the index, not the heap'
);
