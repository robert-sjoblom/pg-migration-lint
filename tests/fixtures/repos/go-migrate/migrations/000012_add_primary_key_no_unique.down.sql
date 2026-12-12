-- Down migration: undo the primary key addition.
-- Down files are ignored, so dropping the primary key column reports nothing.
ALTER TABLE audit_log DROP COLUMN id;
