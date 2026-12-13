-- PGM203 at MINOR: TRUNCATE on existing table (audit_trail from V001)
TRUNCATE TABLE audit_trail;

-- PGM203 at MAJOR: TRUNCATE CASCADE on the same table, reported next to the MINOR finding
TRUNCATE TABLE audit_trail CASCADE;

-- PGM201 at MAJOR + PGM401: DROP TABLE CASCADE on existing table (audit_trail from V001)
DROP TABLE audit_trail CASCADE;
