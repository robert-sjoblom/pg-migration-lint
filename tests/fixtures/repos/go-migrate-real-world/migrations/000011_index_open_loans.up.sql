CREATE INDEX CONCURRENTLY IF NOT EXISTS loans_p2024_open_idx ON loans_p2024 (member_id) WHERE (state = 1 OR state = 0);
CREATE INDEX CONCURRENTLY IF NOT EXISTS loans_p2025_open_idx ON loans_p2025 (member_id) WHERE (state = 1 OR state = 0);
