ALTER TABLE orders RENAME TO purchases;
UPDATE purchases SET note = '' WHERE note IS NULL;
ALTER TABLE purchases ALTER COLUMN note SET NOT NULL;
ALTER TABLE purchases ALTER COLUMN total TYPE numeric(12, 2);
ALTER TABLE purchases DROP COLUMN placed_at;
CREATE INDEX purchases_status_idx ON purchases (status);
