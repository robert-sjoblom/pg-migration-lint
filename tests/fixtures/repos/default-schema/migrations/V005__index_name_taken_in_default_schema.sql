-- idx_customers_name was created on the bare customers table. With
-- default_schema = "app" it is in the schema of app.invoices, so the name is
-- taken; otherwise the two are in different schemas.
CREATE INDEX idx_customers_name ON app.invoices (order_id);
