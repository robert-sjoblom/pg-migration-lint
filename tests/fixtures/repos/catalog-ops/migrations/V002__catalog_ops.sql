-- VALIDATE CONSTRAINT: FK becomes valid in catalog
ALTER TABLE orders VALIDATE CONSTRAINT fk_customer;

-- VALIDATE CONSTRAINT: CHECK becomes valid in catalog
ALTER TABLE orders VALIDATE CONSTRAINT chk_status;

-- DROP CONSTRAINT: remove FK from catalog. The index that covered it goes too;
-- PGM501 would report that drop if the FK were still there.
ALTER TABLE orders DROP CONSTRAINT fk_customer;
DROP INDEX idx_orders_customer_id;

-- DROP NOT NULL: status becomes nullable in catalog
ALTER TABLE orders ALTER COLUMN status DROP NOT NULL;

-- DROP NOT NULL: key becomes nullable in catalog
ALTER TABLE settings ALTER COLUMN key DROP NOT NULL;

-- DROP NOT NULL: name becomes nullable, so its UNIQUE constraint no longer
-- stands in for a primary key: PGM502 reports feature_flags, not PGM503
CREATE TABLE feature_flags (
    name text NOT NULL,
    CONSTRAINT uq_feature_flags_name UNIQUE (name)
);
ALTER TABLE feature_flags ALTER COLUMN name DROP NOT NULL;
