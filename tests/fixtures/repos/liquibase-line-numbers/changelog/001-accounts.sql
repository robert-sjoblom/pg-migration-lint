--liquibase formatted sql

--changeset alice:create-accounts
--comment: the accounts table
CREATE TABLE accounts (
    id bigint PRIMARY KEY,
    name text NOT NULL
);
--rollback DROP TABLE accounts;

--changeset alice:index-accounts-name
--preconditions onFail:MARK_RAN
--precondition-sql-check expectedResult:0 SELECT count(*) FROM pg_indexes WHERE indexname = 'accounts_name_idx'

-- names are looked up on every login
CREATE INDEX accounts_name_idx ON accounts (name);

CREATE INDEX accounts_name_lower_idx
    ON accounts (lower(name));
--rollback DROP INDEX accounts_name_idx;
--rollback DROP INDEX accounts_name_lower_idx;

--changeset bob:create-touch-function splitStatements:false
CREATE FUNCTION touch() RETURNS trigger AS $$
BEGIN
    NEW.name := NEW.name;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE INDEX accounts_id_name_idx ON accounts (id, name);

--changeset bob:reindex-with-a-delimiter endDelimiter:/
DROP INDEX accounts_id_name_idx
/
CREATE INDEX accounts_name_id_idx
    ON accounts (name, id)
/

--changeset bob:two-statements-on-one-line
DROP INDEX accounts_name_id_idx; CREATE INDEX accounts_id_idx ON accounts (id);

--changeset carol:index-customers
--comment: customers are searched by name and by email
CREATE INDEX customers_name_idx ON customers (name);

-- the email is the login
CREATE INDEX customers_email_idx
    ON customers (email);
--rollback DROP INDEX customers_name_idx;
--rollback DROP INDEX customers_email_idx;
