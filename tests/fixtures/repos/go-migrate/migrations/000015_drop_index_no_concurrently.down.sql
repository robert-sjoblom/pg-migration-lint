-- Down migration without an up file: recreate the index without CONCURRENTLY.
-- Down files are ignored with or without an up file, so this reports nothing.
CREATE INDEX idx_orders_status ON orders (status);
