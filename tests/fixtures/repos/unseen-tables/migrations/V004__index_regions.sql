CREATE INDEX customers_region_idx ON customers (region);
CREATE INDEX invoices_region_idx ON invoices (region);
CREATE INDEX payments_region_idx ON payments (region);
CREATE INDEX customers_email_idx ON customers (email);
CREATE INDEX shipments_region_idx ON shipments (region);
CREATE INDEX refunds_region_idx ON refunds (region);
CREATE INDEX returns_region_idx ON returns (region);
