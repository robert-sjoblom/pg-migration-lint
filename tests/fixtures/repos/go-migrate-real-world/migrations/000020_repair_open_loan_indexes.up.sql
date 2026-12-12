CREATE INDEX CONCURRENTLY IF NOT EXISTS loans_p2024_open_idx ON loans_p2024 (member_id) WHERE (state = 1 OR state = 0);
CREATE INDEX CONCURRENTLY IF NOT EXISTS loans_p2025_open_idx ON loans_p2025 (member_id) WHERE (state = 1 OR state = 0);
DROP INDEX IF EXISTS loans_open_idx;

DROP INDEX CONCURRENTLY IF EXISTS loans_p2024_member_id_idx;
DROP INDEX CONCURRENTLY IF EXISTS loans_p2025_member_id_idx;
DROP INDEX CONCURRENTLY IF EXISTS loans_p2026q1_member_id_idx;
DROP INDEX CONCURRENTLY IF EXISTS loans_p2026q2_member_id_idx;
