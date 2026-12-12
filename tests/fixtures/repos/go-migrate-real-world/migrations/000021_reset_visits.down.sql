DROP TABLE visits CASCADE;

CREATE TABLE IF NOT EXISTS visits (
    visited_at timestamptz NOT NULL,
    branch_id uuid NOT NULL,
    gate integer NOT NULL,
    card_scanned boolean NOT NULL DEFAULT TRUE
);

SELECT create_hypertable('visits', by_range('visited_at', INTERVAL '1 day'));
