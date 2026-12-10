-- orders was created under its bare name. With default_schema = "app" this is
-- the same table; otherwise app.orders is unknown.
CREATE INDEX idx_orders_customer_id ON app.orders (customer_id);
