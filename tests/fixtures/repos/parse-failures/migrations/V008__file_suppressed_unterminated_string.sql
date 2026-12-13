-- pgm-lint:suppress-file PGM902

CREATE INDEX orders_amount ON orders (amount);
COMMENT ON TABLE orders IS 'one row per order;
