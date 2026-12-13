ALTER TABLE customer_emails RENAME TO customer_email_list;
ALTER VIEW customer_email_list RENAME COLUMN email TO address;
ALTER TABLE invoice_no RENAME TO invoice_number;
ALTER SEQUENCE invoice_number RESTART WITH 1000;
