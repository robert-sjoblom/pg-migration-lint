-- +goose Up
-- +goose ENVSUB ON
GRANT SELECT ON orders TO ${REPORTING_ROLE};
-- +goose ENVSUB OFF

-- +goose Down
-- +goose ENVSUB ON
REVOKE SELECT ON orders FROM ${REPORTING_ROLE};
-- +goose ENVSUB OFF
