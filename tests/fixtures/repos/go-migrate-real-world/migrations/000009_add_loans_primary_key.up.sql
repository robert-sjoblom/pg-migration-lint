BEGIN;
ALTER TABLE loans ADD CONSTRAINT loans_id_period_pkey PRIMARY KEY (id, period);
COMMIT;
