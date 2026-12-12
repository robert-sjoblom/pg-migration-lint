CREATE TABLE customers (
    id bigint PRIMARY KEY,
    name text NOT NULL
);

CREATE INDEX idx_customers_name ON customers (name);

CREATE TABLE orders (
    id bigint PRIMARY KEY,
    customer_id bigint NOT NULL
);

CREATE TABLE app.invoices (
    id bigint PRIMARY KEY,
    order_id bigint NOT NULL
);
