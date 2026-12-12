DO $$
DECLARE
    parent_index oid := to_regclass('hold_notes_kind_idx');
    children int;
BEGIN
    IF parent_index IS NULL THEN
        RAISE EXCEPTION 'hold_notes_kind_idx does not exist';
    END IF;

    SELECT count(*) INTO children FROM pg_inherits WHERE inhparent = parent_index;
    IF children <> 2 THEN
        RAISE EXCEPTION 'hold_notes_kind_idx has % of 2 partition indexes', children;
    END IF;

    IF NOT (SELECT indisvalid FROM pg_index WHERE indexrelid = parent_index) THEN
        RAISE EXCEPTION 'hold_notes_kind_idx is invalid';
    END IF;
END $$;
