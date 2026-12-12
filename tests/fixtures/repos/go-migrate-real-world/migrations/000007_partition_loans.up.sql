BEGIN;

ALTER TABLE loans ADD COLUMN period date NOT NULL DEFAULT CURRENT_DATE;
ALTER TABLE loan_notes ADD COLUMN period date NOT NULL DEFAULT CURRENT_DATE;

ALTER TABLE loans RENAME TO old_loans;
ALTER TABLE loan_notes RENAME TO old_loan_notes;

CREATE TABLE IF NOT EXISTS loans
(
    id uuid NOT NULL,
    member_id uuid NOT NULL,
    book_code text NOT NULL,
    loaned_on date NOT NULL,
    state integer NOT NULL,
    period date NOT NULL DEFAULT CURRENT_DATE
) PARTITION BY RANGE (period);

CREATE TABLE loans_p2024 PARTITION OF loans FOR VALUES FROM ('2024-01-01') TO ('2025-01-01');
ALTER TABLE loans_p2024 ADD CONSTRAINT loans_p2024_pkey PRIMARY KEY (id, period);
CREATE INDEX ON loans_p2024 (member_id);

CREATE TABLE loans_p2025 PARTITION OF loans FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');
ALTER TABLE loans_p2025 ADD CONSTRAINT loans_p2025_pkey PRIMARY KEY (id, period);
CREATE INDEX ON loans_p2025 (member_id);

CREATE TABLE loans_p2026 PARTITION OF loans FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
ALTER TABLE loans_p2026 ADD CONSTRAINT loans_p2026_pkey PRIMARY KEY (id, period);
CREATE INDEX ON loans_p2026 (member_id);

CREATE TABLE IF NOT EXISTS loan_notes
(
    id uuid NOT NULL,
    loan_id uuid,
    kind varchar NOT NULL,
    body varchar NOT NULL,
    period date DEFAULT CURRENT_DATE NOT NULL,
    CONSTRAINT loan_notes_loan_kind_key UNIQUE (loan_id, kind, period)
) PARTITION BY RANGE (period);

CREATE TABLE loan_notes_p2024 PARTITION OF loan_notes FOR VALUES FROM ('2024-01-01') TO ('2025-01-01');
ALTER TABLE loan_notes_p2024 ADD CONSTRAINT loan_notes_p2024_loan_fkey FOREIGN KEY (loan_id, period) REFERENCES loans_p2024 (id, period) ON DELETE CASCADE;

CREATE TABLE loan_notes_p2025 PARTITION OF loan_notes FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');
ALTER TABLE loan_notes_p2025 ADD CONSTRAINT loan_notes_p2025_loan_fkey FOREIGN KEY (loan_id, period) REFERENCES loans_p2025 (id, period) ON DELETE CASCADE;

CREATE TABLE loan_notes_p2026 PARTITION OF loan_notes FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
ALTER TABLE loan_notes_p2026 ADD CONSTRAINT loan_notes_p2026_loan_fkey FOREIGN KEY (loan_id, period) REFERENCES loans_p2026 (id, period) ON DELETE CASCADE;

INSERT INTO loans SELECT * FROM old_loans;

UPDATE loans SET period = '2024-06-01';

INSERT INTO loan_notes
    (SELECT
        o.id,
        o.loan_id,
        o.kind,
        o.body,
        l.period
     FROM old_loan_notes AS o
     INNER JOIN loans l ON l.id = o.loan_id
    );

COMMIT;
