CREATE UNIQUE INDEX CONCURRENTLY order_lines_pkey_new ON order_lines (order_id, line_no);
ALTER TABLE order_lines
    DROP CONSTRAINT order_lines_pkey,
    ADD CONSTRAINT order_lines_pkey PRIMARY KEY USING INDEX order_lines_pkey_new;

CREATE UNIQUE INDEX CONCURRENTLY carrier_accounts_pkey_new ON carrier_accounts (id);
ALTER TABLE carrier_accounts
    DROP CONSTRAINT carrier_accounts_pkey,
    ADD CONSTRAINT carrier_accounts_pkey PRIMARY KEY USING INDEX carrier_accounts_pkey_new;
