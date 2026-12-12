BEGIN;
ALTER TABLE holds RENAME TO old_holds;
ALTER TABLE hold_notes RENAME TO old_hold_notes;

CREATE TABLE holds (
    id uuid NOT NULL,
    member_id uuid NOT NULL,
    book_code text NOT NULL,
    state integer DEFAULT 0,
    period date DEFAULT CURRENT_DATE NOT NULL
) PARTITION BY RANGE (period);

CREATE TABLE holds_p2024 PARTITION OF holds FOR VALUES FROM ('2024-01-01') TO ('2025-01-01');
ALTER TABLE holds_p2024 ADD CONSTRAINT holds_p2024_pkey PRIMARY KEY (id, period);
CREATE INDEX ON holds_p2024 (member_id);

CREATE TABLE holds_p2025 PARTITION OF holds FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');
ALTER TABLE holds_p2025 ADD CONSTRAINT holds_p2025_pkey PRIMARY KEY (id, period);
CREATE INDEX ON holds_p2025 (member_id);

CREATE TABLE hold_notes (
    id uuid NOT NULL,
    hold_id uuid NOT NULL,
    kind varchar NOT NULL,
    body text NOT NULL,
    period date DEFAULT CURRENT_DATE NOT NULL
) PARTITION BY RANGE (period);

CREATE TABLE hold_notes_p2024 PARTITION OF hold_notes FOR VALUES FROM ('2024-01-01') TO ('2025-01-01');
ALTER TABLE hold_notes_p2024 ADD CONSTRAINT hold_notes_p2024_hold_fkey FOREIGN KEY (hold_id, period) REFERENCES holds_p2024 (id, period) ON DELETE CASCADE;
ALTER TABLE hold_notes_p2024 ADD CONSTRAINT hold_notes_p2024_pkey PRIMARY KEY (id, period);
CREATE INDEX ON hold_notes_p2024 (hold_id);

CREATE TABLE hold_notes_p2025 PARTITION OF hold_notes FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');
ALTER TABLE hold_notes_p2025 ADD CONSTRAINT hold_notes_p2025_hold_fkey FOREIGN KEY (hold_id, period) REFERENCES holds_p2025 (id, period) ON DELETE CASCADE;
ALTER TABLE hold_notes_p2025 ADD CONSTRAINT hold_notes_p2025_pkey PRIMARY KEY (id, period);
CREATE INDEX ON hold_notes_p2025 (hold_id);

INSERT INTO holds SELECT * FROM old_holds;
INSERT INTO hold_notes SELECT * FROM old_hold_notes;

COMMIT;
