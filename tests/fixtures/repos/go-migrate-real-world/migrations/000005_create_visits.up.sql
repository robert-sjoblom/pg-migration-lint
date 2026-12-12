CREATE TABLE visits (
    visited_at timestamptz NOT NULL,
    branch_id uuid NOT NULL,
    gate integer NOT NULL,
    card_scanned boolean NOT NULL DEFAULT TRUE
);

CREATE TABLE door_counts (
    counted_at timestamptz NOT NULL,
    branch_id uuid NOT NULL,
    entries integer NOT NULL,
    CONSTRAINT door_counts_branch_id_fkey FOREIGN KEY (branch_id) REFERENCES branches (id)
);

CREATE INDEX door_counts_branch_id_idx ON door_counts (branch_id);
