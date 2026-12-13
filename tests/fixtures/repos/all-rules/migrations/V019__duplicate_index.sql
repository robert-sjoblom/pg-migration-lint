-- PGM508: exact duplicate of idx_customers_customer_id from V003 (PGM001 too: no CONCURRENTLY)
CREATE INDEX idx_customers_customer_idx ON customers (customer_id);