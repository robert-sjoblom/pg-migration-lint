--liquibase formatted sql

--changeset dev:001-create-accounts
CREATE TABLE accounts (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    name text NOT NULL,
    opened_at timestamp NOT NULL
);
