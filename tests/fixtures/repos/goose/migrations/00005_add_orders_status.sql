-- +goose Up
ALTER TABLE orders ADD COLUMN status text;

CREATE INDEX CONCURRENTLY idx_orders_status ON orders (status);

-- +goose Down
DROP INDEX idx_orders_status;
ALTER TABLE orders DROP COLUMN status;
