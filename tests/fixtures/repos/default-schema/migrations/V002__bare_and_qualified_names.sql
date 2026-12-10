-- invoices was created as app.invoices and customers under its bare name.
-- With default_schema = "app" both statements name a table from V001;
-- otherwise neither table is known.
CREATE INDEX idx_invoices_order_id ON invoices (order_id);
CREATE INDEX idx_customers_id_name ON app.customers (id, name);
