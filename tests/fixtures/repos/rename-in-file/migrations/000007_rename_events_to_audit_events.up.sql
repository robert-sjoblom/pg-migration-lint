BEGIN;

ALTER TABLE events RENAME TO audit_events;

CREATE TABLE audit_events_2027 PARTITION OF audit_events FOR VALUES FROM ('2027-01-01') TO ('2028-01-01');
DROP TABLE events_2025;

UPDATE audit_events SET actor = 'system' WHERE actor IS NULL;
ALTER TABLE audit_events ALTER COLUMN actor SET NOT NULL;

COMMIT;
