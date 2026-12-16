BEGIN;

CREATE TABLE payments_new (
    id bigint PRIMARY KEY,
    purchase_id bigint NOT NULL,
    amount numeric(12, 2) NOT NULL,
    currency text NOT NULL DEFAULT 'EUR',
    paid_at timestamptz NOT NULL
);

INSERT INTO payments_new (id, purchase_id, amount, paid_at)
SELECT id, order_id, amount, paid_at FROM payments;

ALTER TABLE payments RENAME TO payments_old;
ALTER TABLE payments_new RENAME TO payments;

CREATE INDEX payments_purchase_id_idx ON payments (purchase_id);
ALTER TABLE payments
    ADD CONSTRAINT payments_purchase_id_fkey FOREIGN KEY (purchase_id) REFERENCES purchases (id);

ALTER TABLE refunds DROP CONSTRAINT refunds_payment_id_fkey;
ALTER TABLE refunds
    ADD CONSTRAINT refunds_payment_id_fkey FOREIGN KEY (payment_id) REFERENCES payments (id) NOT VALID;
ALTER TABLE refunds VALIDATE CONSTRAINT refunds_payment_id_fkey;

DROP TABLE payments_old;

COMMIT;
