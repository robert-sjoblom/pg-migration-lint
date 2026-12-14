SELECT loans.id, loans.member_id, loans.due_on
FROM loans
WHERE loans.returned_on IS NULL
  AND loans.due_on < current_date
