CREATE INDEX CONCURRENTLY IF NOT EXISTS hold_notes_p2024_kind_idx
ON hold_notes_p2024 (body, kind)
WHERE kind IN ('pickup', 'renewal');
