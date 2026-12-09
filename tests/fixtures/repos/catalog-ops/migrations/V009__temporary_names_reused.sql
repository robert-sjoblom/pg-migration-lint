-- The names V008 gave its temporary table and index are free again, and the
-- temporary schema shares no names with permanent relations:
-- customers_id_idx is an index of customers (V005) and settings a table
-- (V001). PostgreSQL accepts all four statements.
CREATE TEMP TABLE staged_orders (id bigint, customer_id bigint) ON COMMIT DROP;
CREATE INDEX staged_orders_idx ON staged_orders (id);
CREATE INDEX customers_id_idx ON staged_orders (customer_id);
ALTER TABLE staged_orders RENAME TO settings;

-- invoices and customers are permanent tables, so PostgreSQL rejects this
-- rename (PGM027).
ALTER TABLE invoices RENAME TO customers;
