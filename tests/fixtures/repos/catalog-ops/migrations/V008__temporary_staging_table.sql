-- A temporary table and its index live in the session's temporary schema
-- and are gone when the migration ends.
CREATE TEMP TABLE staged_orders (id bigint, customer_id bigint) ON COMMIT DROP;
CREATE INDEX staged_orders_idx ON staged_orders (id);
