-- @claim: ADD COLUMN with volatile default forces table rewrite (PGM006)
-- @claim: ADD COLUMN with non-volatile default does NOT rewrite (lazy apply)
-- @claim: A volatile call anywhere in the default expression forces the rewrite; a stable call inside an expression does not
-- @claim: A volatile call in a branch the planner removes (CASE WHEN true, COALESCE after a constant) does NOT rewrite
-- @min_version: 14

-- Setup rewrite detection
SELECT rewrite_trap_setup();

CREATE TABLE test_vd(id int, val text);
INSERT INTO test_vd SELECT g, md5(g::text) FROM generate_series(1, 1000) g;

-- Test 1: Non-volatile default should NOT rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN created_at timestamptz DEFAULT '2024-01-01'::timestamptz;

SELECT assert_false(
    rewrite_trap_fired(),
    'Non-volatile literal default does NOT rewrite (lazy apply)'
);

-- Test 2: Volatile default (clock_timestamp) SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN updated_at timestamptz DEFAULT clock_timestamp();

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile default (clock_timestamp) DOES rewrite'
);

-- Test 3: Volatile default (random) SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN rand_val double precision DEFAULT random();

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile default (random) DOES rewrite'
);

-- Test 4: Volatile default (gen_random_uuid) SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN uuid_val uuid DEFAULT gen_random_uuid();

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile default (gen_random_uuid) DOES rewrite'
);

-- Test 5: Non-volatile function default should NOT rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN zero_val int DEFAULT 0;

SELECT assert_false(
    rewrite_trap_fired(),
    'Non-volatile literal 0 default does NOT rewrite'
);

-- Test 6: Volatile call inside an operator expression SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN scaled_rand double precision DEFAULT (random() * 10);

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile call inside an expression (random() * 10) DOES rewrite'
);

-- Test 7: Volatile call in the arguments of an immutable function SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN token text DEFAULT md5(random()::text);

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile call nested in an immutable call (md5(random()::text)) DOES rewrite'
);

-- Test 8: Cast of a volatile call SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN public_ref text DEFAULT (gen_random_uuid())::text;

SELECT assert_true(
    rewrite_trap_fired(),
    'Cast of a volatile call ((gen_random_uuid())::text) DOES rewrite'
);

-- Test 9: Sequence value inside COALESCE SHOULD rewrite
CREATE SEQUENCE test_vd_position_seq;
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN position bigint DEFAULT COALESCE(nextval('test_vd_position_seq'), 0);

SELECT assert_true(
    rewrite_trap_fired(),
    'Sequence value inside COALESCE (COALESCE(nextval(...), 0)) DOES rewrite'
);

-- Test 10: Volatile call in a CASE result that can be chosen SHOULD rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN stamped_at timestamptz
    DEFAULT CASE WHEN EXTRACT(dow FROM now()) = 0 THEN clock_timestamp() ELSE now() END;

SELECT assert_true(
    rewrite_trap_fired(),
    'Volatile call in a CASE result (CASE WHEN ... THEN clock_timestamp() ...) DOES rewrite'
);

-- Test 11: Stable call inside an expression should NOT rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN expires_at timestamptz DEFAULT (now() + interval '1 day');

SELECT assert_false(
    rewrite_trap_fired(),
    'Stable call inside an expression (now() + interval) does NOT rewrite'
);

-- Test 12: Stable call with AT TIME ZONE should NOT rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN created_utc timestamp DEFAULT (now() AT TIME ZONE 'UTC');

SELECT assert_false(
    rewrite_trap_fired(),
    'Stable call with AT TIME ZONE (now() AT TIME ZONE ''UTC'') does NOT rewrite'
);

-- Test 13: Volatile call in a CASE branch the planner removes should NOT rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN dead_branch double precision DEFAULT CASE WHEN true THEN 0 ELSE random() END;

SELECT assert_false(
    rewrite_trap_fired(),
    'Volatile call in a removed CASE branch (CASE WHEN true THEN 0 ELSE random() END) does NOT rewrite'
);

-- Test 14: Volatile call after a constant in COALESCE should NOT rewrite
SELECT rewrite_trap_reset();
ALTER TABLE test_vd ADD COLUMN dead_argument double precision DEFAULT COALESCE(1, random());

SELECT assert_false(
    rewrite_trap_fired(),
    'Volatile call after a constant in COALESCE (COALESCE(1, random())) does NOT rewrite'
);

-- Cleanup
SELECT rewrite_trap_teardown();
DROP TABLE test_vd;
