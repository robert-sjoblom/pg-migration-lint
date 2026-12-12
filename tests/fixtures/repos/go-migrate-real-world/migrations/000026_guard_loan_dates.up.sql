BEGIN;

CREATE OR REPLACE FUNCTION reject_backdated_loan()
    RETURNS TRIGGER AS $$
BEGIN
    IF NEW.loaned_on < CURRENT_DATE - 7 THEN
        RAISE EXCEPTION 'loan % is dated % and cannot be entered now', NEW.id, NEW.loaned_on;
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER reject_backdated_loan
    BEFORE INSERT ON loans
    FOR EACH ROW
    EXECUTE FUNCTION reject_backdated_loan();

COMMIT;
