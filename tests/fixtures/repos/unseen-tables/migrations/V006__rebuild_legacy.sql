CREATE TABLE legacy_new AS SELECT * FROM legacy;
ALTER TABLE legacy RENAME TO legacy_old;
ALTER TABLE legacy_new RENAME TO legacy;
CREATE INDEX legacy_a ON legacy (a);
ALTER TABLE legacy ADD PRIMARY KEY (id);
