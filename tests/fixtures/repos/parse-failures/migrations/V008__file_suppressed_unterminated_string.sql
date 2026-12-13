-- pgm-lint:suppress-file PGM028

CREATE INDEX orders_amount ON orders (amount);
COMMENT ON TABLE orders IS 'one row per order;
