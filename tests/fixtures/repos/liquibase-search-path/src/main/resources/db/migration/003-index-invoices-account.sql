--liquibase formatted sql

--changeset dev:003-index-invoices-account
CREATE INDEX idx_invoices_account_id ON invoices (account_id);
