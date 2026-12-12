DO $$
DECLARE
    faulty text;
BEGIN
    SELECT string_agg(wanted.relname, ', ')
    INTO faulty
    FROM (VALUES ('hold_notes_p2024_kind_idx'), ('hold_notes_p2025_kind_idx')) AS wanted (relname)
    LEFT JOIN pg_class c ON c.relname = wanted.relname
    LEFT JOIN pg_index i ON i.indexrelid = c.oid
    WHERE i.indexrelid IS NULL OR NOT i.indisvalid;

    IF faulty IS NOT NULL THEN
        RAISE EXCEPTION 'hold_notes kind indexes absent or invalid: %', faulty;
    END IF;
END $$;
