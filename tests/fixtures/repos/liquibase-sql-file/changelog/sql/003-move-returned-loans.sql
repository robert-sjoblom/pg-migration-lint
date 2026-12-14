INSERT INTO loans_archive (id, member_id)
SELECT id, member_id FROM loans WHERE returned_on IS NOT NULL;

DELETE FROM loans WHERE returned_on IS NOT NULL;
