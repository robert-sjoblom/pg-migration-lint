DROP TABLE IF EXISTS tmp_ids;
CREATE TEMP TABLE tmp_ids (id bigint);
INSERT INTO tmp_ids SELECT id FROM customers;
