CREATE TABLE payments (
    id bigint PRIMARY KEY,
    order_id bigint NOT NULL REFERENCES orders (id),
    amount numeric(12, 2) NOT NULL,
    paid_at timestamptz NOT NULL
);

CREATE INDEX payments_order_id_idx ON payments (order_id);

CREATE TABLE refunds (
    id bigint PRIMARY KEY,
    payment_id bigint NOT NULL REFERENCES payments (id),
    amount numeric(12, 2) NOT NULL
);

CREATE INDEX refunds_payment_id_idx ON refunds (payment_id);
