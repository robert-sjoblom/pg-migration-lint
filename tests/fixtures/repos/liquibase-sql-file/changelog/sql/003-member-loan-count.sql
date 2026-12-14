-- How many loans a member has out.
CREATE OR REPLACE FUNCTION member_loan_count(member bigint) RETURNS bigint AS $$
BEGIN
    RETURN (SELECT count(*) FROM loans WHERE member_id = member AND returned_on IS NULL);
END;
$$ LANGUAGE plpgsql;
