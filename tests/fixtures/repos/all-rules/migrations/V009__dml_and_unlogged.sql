-- PGM302: UPDATE on existing table
UPDATE products SET sku = 'SKU-UPDATED' WHERE id = 100;

-- PGM302 at MAJOR: DELETE without WHERE on existing table
DELETE FROM products;

-- PGM506: CREATE UNLOGGED TABLE
CREATE UNLOGGED TABLE scratch_data (id int, payload text);
