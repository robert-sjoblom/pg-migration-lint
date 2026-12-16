BEGIN;
ALTER TABLE refunds RENAME TO returns;
ALTER TABLE returns ALTER COLUMN amount TYPE numeric(14, 2);
ROLLBACK;

CREATE INDEX refunds_amount_idx ON refunds (amount);
