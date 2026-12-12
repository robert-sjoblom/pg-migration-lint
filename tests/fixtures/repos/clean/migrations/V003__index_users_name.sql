-- users comes from V001. When both files are changed in one run, the table
-- is new, so building the index without CONCURRENTLY is fine.
CREATE INDEX IF NOT EXISTS idx_users_name ON users (name);
