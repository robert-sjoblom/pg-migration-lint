-- Down migration: undo the primary key addition.
-- Linted against the schema after 000012's up, where audit_log.id is the
-- primary key, so PGM009 and PGM011 fire, capped to INFO (PGM901).
ALTER TABLE audit_log DROP COLUMN id;
