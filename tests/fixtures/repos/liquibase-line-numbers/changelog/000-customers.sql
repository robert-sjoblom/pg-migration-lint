--liquibase formatted sql

--changeset alice:create-customers
CREATE TABLE customers (
    id bigint PRIMARY KEY,
    name text NOT NULL,
    email text NOT NULL,
    city text
);
