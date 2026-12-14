-- Runs in the changeset's transaction, where CONCURRENTLY fails.
CREATE INDEX CONCURRENTLY loans_due_on_idx ON loans (due_on);
