DO $$
DECLARE
    tries int := 0;
BEGIN
    LOOP
        tries := tries + 1;
        BEGIN
            PERFORM set_config('lock_timeout', '1s', true);
            CREATE INDEX IF NOT EXISTS hold_notes_kind_idx ON ONLY hold_notes (body, kind) WHERE kind IN ('pickup', 'renewal');
            RETURN;
        EXCEPTION WHEN lock_not_available THEN
            IF tries >= 10 THEN
                RAISE;
            END IF;
            PERFORM pg_sleep(2);
        END;
    END LOOP;
END $$;
