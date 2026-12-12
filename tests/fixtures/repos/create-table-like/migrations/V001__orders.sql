CREATE TABLE orders (
    id bigint PRIMARY KEY,
    status text NOT NULL
);
CREATE INDEX orders_by_status ON orders (status);
