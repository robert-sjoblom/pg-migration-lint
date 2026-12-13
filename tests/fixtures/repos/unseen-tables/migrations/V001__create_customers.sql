CREATE TABLE customers (
    id bigint PRIMARY KEY,
    email text NOT NULL,
    region text
);

CREATE VIEW customer_emails AS SELECT id, email FROM customers;

CREATE SEQUENCE invoice_no;
