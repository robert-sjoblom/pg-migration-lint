-- With default_schema = "app" the index V002 built on app.orders covers this
-- foreign key; otherwise orders has no such index.
ALTER TABLE orders
    ADD CONSTRAINT fk_orders_customer
    FOREIGN KEY (customer_id) REFERENCES app.customers (id) NOT VALID;
