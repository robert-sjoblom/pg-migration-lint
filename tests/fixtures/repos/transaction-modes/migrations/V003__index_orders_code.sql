SET lock_timeout = '5s';
CREATE INDEX CONCURRENTLY idx_orders_code ON orders (code);
