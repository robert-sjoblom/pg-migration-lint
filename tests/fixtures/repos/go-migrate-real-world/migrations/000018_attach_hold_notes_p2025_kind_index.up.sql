DO $$
DECLARE
    tries int := 0;
BEGIN
    LOOP
        tries := tries + 1;
        BEGIN
            PERFORM set_config('lock_timeout', '1s', true);
            ALTER INDEX hold_notes_kind_idx ATTACH PARTITION hold_notes_p2025_kind_idx;
            RETURN;
        EXCEPTION WHEN lock_not_available THEN
            IF tries >= 10 THEN
                RAISE;
            END IF;
            PERFORM pg_sleep(2);
        END;
    END LOOP;
END $$;
