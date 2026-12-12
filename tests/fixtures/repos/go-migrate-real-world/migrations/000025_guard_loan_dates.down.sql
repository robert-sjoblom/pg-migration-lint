BEGIN;

DROP TRIGGER IF EXISTS reject_backdated_loan ON loans;

DROP FUNCTION IF EXISTS reject_backdated_loan();

COMMIT;
