-- Shown in the order history. Users without one are shown by their email.

-- +goose Up
ALTER TABLE users ADD COLUMN display_name text;

CREATE INDEX idx_users_display_name ON users (display_name);

-- +goose Down
ALTER TABLE users DROP COLUMN display_name;
