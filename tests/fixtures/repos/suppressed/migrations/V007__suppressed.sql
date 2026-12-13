-- pgm-lint:suppress-file PGM201,PGM203,PGM401

TRUNCATE TABLE audit_trail;

TRUNCATE TABLE audit_trail CASCADE;

DROP TABLE audit_trail CASCADE;
