CREATE INDEX CONCURRENTLY IF NOT EXISTS hold_notes_p2025_kind_idx
ON hold_notes_p2025 (body, kind)
WHERE kind IN ('pickup', 'renewal');
