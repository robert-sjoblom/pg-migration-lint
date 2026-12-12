BEGIN;

CREATE TABLE reading_clubs (
    member_id BIGINT PRIMARY KEY
);

CREATE TABLE reading_stats (
    member_id BIGINT NOT NULL,
    books_per_month NUMERIC NOT NULL,
    measured_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (member_id, measured_at)
);

CREATE INDEX reading_stats_member_id_measured_at_desc_idx
    ON reading_stats (member_id, measured_at DESC);

COMMIT;
