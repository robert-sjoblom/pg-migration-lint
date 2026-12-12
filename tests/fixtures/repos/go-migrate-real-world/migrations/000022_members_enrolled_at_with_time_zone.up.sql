BEGIN;

ALTER TABLE members ALTER COLUMN enrolled_at TYPE timestamp with time zone USING enrolled_at AT TIME ZONE 'UTC';

END;
