CREATE TABLE IF NOT EXISTS gate_readings (
    read_at timestamptz NOT NULL,
    branch_id uuid NOT NULL,
    gate text NOT NULL,
    passes integer NOT NULL
);

SELECT public.create_hypertable('gate_readings', 'read_at',
                                chunk_time_interval => INTERVAL '1 day',
                                if_not_exists => TRUE);

CREATE INDEX IF NOT EXISTS gate_readings_branch_id_read_at_idx
    ON gate_readings (branch_id, read_at DESC);

SELECT add_retention_policy('gate_readings', INTERVAL '2 years', if_not_exists => TRUE);
