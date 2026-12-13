--liquibase formatted sql

--changeset dev:002b-create-payments
CREATE TABLE payments (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    invoice_id bigint NOT NULL,
    amount numeric(12, 2) NOT NULL,
    paid_at timestamp NOT NULL
);
