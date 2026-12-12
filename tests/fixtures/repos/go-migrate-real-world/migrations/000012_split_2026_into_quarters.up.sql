BEGIN;

DROP TABLE loan_notes_p2026;
DROP TABLE loans_p2026;

CREATE TABLE loans_p2026q1 PARTITION OF loans FOR VALUES FROM ('2026-01-01') TO ('2026-04-01');
CREATE INDEX loans_p2026q1_state_idx ON loans_p2026q1 USING btree (state);

CREATE TABLE loan_notes_p2026q1 PARTITION OF loan_notes FOR VALUES FROM ('2026-01-01') TO ('2026-04-01');
ALTER TABLE loan_notes_p2026q1 ADD CONSTRAINT loan_notes_p2026q1_loan_fkey FOREIGN KEY (loan_id, period) REFERENCES loans_p2026q1 (id, period) ON DELETE CASCADE;
ALTER TABLE loan_notes_p2026q1 ADD PRIMARY KEY (id);
CREATE INDEX ON loan_notes_p2026q1 (loan_id);

CREATE TABLE loans_p2026q2 PARTITION OF loans FOR VALUES FROM ('2026-04-01') TO ('2026-07-01');
CREATE INDEX loans_p2026q2_state_idx ON loans_p2026q2 USING btree (state);

CREATE TABLE loan_notes_p2026q2 PARTITION OF loan_notes FOR VALUES FROM ('2026-04-01') TO ('2026-07-01');
ALTER TABLE loan_notes_p2026q2 ADD CONSTRAINT loan_notes_p2026q2_loan_fkey FOREIGN KEY (loan_id, period) REFERENCES loans_p2026q2 (id, period) ON DELETE CASCADE;
ALTER TABLE loan_notes_p2026q2 ADD PRIMARY KEY (id);
CREATE INDEX ON loan_notes_p2026q2 (loan_id);

COMMIT;
