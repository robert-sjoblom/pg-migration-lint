BEGIN;

ALTER TABLE customers RENAME TO customers_old;
ALTER INDEX customers_pkey RENAME TO customers_old_pkey;

CREATE TABLE customers (
    id bigint PRIMARY KEY,
    email text NOT NULL,
    name text,
    country text NOT NULL DEFAULT 'unknown'
);

INSERT INTO customers (id, email, name)
SELECT id, email, name FROM customers_old;

CREATE UNIQUE INDEX customers_email_key ON customers (email);
ALTER TABLE customers ADD CONSTRAINT customers_email_check CHECK (email <> '');

ALTER TABLE purchases DROP CONSTRAINT orders_customer_id_fkey;
ALTER TABLE purchases
    ADD CONSTRAINT purchases_customer_id_fkey FOREIGN KEY (customer_id) REFERENCES customers (id) NOT VALID;
ALTER TABLE purchases VALIDATE CONSTRAINT purchases_customer_id_fkey;

DROP TABLE customers_old;

COMMIT;
