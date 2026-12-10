-- @claim: DROP COLUMN removes every CHECK constraint whose expression references the column, a multi-column one included, without CASCADE
-- @claim: A CHECK constraint that only spells the column's name in a string literal, or as a function or type name, stays
-- @min_version: 14

CREATE SCHEMA app;
SET search_path = app, public;

CREATE TABLE accounts (
    id int,
    active boolean,
    length int,
    date int,
    status text,
    balance int,
    credit int,
    CONSTRAINT status_literal_check CHECK (status IN ('active', 'closed')),
    CONSTRAINT status_function_check CHECK (length(status) > 0),
    CONSTRAINT status_type_check CHECK (status::date IS NOT NULL),
    CONSTRAINT balance_check CHECK (balance >= 0),
    CONSTRAINT balance_credit_check CHECK (balance + credit >= 0));

ALTER TABLE accounts DROP COLUMN active;
ALTER TABLE accounts DROP COLUMN length;
ALTER TABLE accounts DROP COLUMN date;

SELECT assert_eq(constraint_names('app.accounts', 'c'),
    'balance_check,balance_credit_check,status_function_check,status_literal_check,status_type_check',
    'dropping columns named like a literal, a function and a type keeps every CHECK');

ALTER TABLE accounts DROP COLUMN balance;

SELECT assert_eq(constraint_names('app.accounts', 'c'),
    'status_function_check,status_literal_check,status_type_check',
    'dropping a referenced column removes its single-column and its multi-column CHECK');

ALTER TABLE accounts DROP COLUMN status;

SELECT assert_eq(constraint_names('app.accounts', 'c'), '<none>',
    'dropping the column the remaining CHECKs reference removes them');
