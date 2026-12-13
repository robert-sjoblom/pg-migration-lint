CREATE TABLE order_lines (
    order_id bigint,
    line_no int,
    sku text,
    PRIMARY KEY (order_id, line_no)
);

CREATE TABLE carrier_accounts (
    id bigint,
    name text
);
ALTER TABLE carrier_accounts ADD CONSTRAINT carrier_accounts_pkey PRIMARY KEY (id);

CREATE TABLE price_points (
    sku text,
    valid_from date,
    amount numeric,
    PRIMARY KEY (sku, valid_from),
    UNIQUE (valid_from, sku)
);
ALTER TABLE price_points DROP CONSTRAINT price_points_pkey;
