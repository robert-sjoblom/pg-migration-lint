-- The names V008 gave its temporary tables and indexes are free again, also
-- for an index on a temporary table V008 did not have (staged_lookup_idx), and
-- the temporary schema shares no names with permanent relations:
-- customers_id_idx is an index of customers (V005) and settings a table
-- (V001). PostgreSQL accepts all six statements.
CREATE TEMP TABLE staged_orders (id bigint, customer_id bigint) ON COMMIT DROP;
CREATE INDEX staged_orders_idx ON staged_orders (id);
CREATE INDEX customers_id_idx ON staged_orders (customer_id);
ALTER TABLE staged_orders RENAME TO settings;
CREATE TEMP TABLE staged_invoices (id bigint) ON COMMIT DROP;
CREATE INDEX staged_lookup_idx ON staged_invoices (id);

-- invoices and customers are permanent tables, so PostgreSQL rejects this
-- rename (PGM027).
ALTER TABLE invoices RENAME TO customers;
