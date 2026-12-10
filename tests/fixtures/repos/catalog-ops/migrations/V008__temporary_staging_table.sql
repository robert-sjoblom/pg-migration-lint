-- Temporary tables and their indexes live in the session's temporary schema
-- and are gone when the migration ends.
CREATE TEMP TABLE staged_orders (id bigint, customer_id bigint) ON COMMIT DROP;
CREATE INDEX staged_orders_idx ON staged_orders (id);
CREATE TEMP TABLE staged_customers (id bigint) ON COMMIT DROP;
CREATE INDEX staged_lookup_idx ON staged_customers (id);
