--liquibase formatted sql

--changeset fixture:025-index-loans-due-on
CREATE INDEX ix_loans_due_on ON loans (due_on);

--changeset fixture:025-index-loans-copy-id
CREATE INDEX ix_loans_copy_id ON loans (copy_id);
