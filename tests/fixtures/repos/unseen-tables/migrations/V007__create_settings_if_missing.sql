CREATE TABLE IF NOT EXISTS settings (
    id bigint PRIMARY KEY,
    name text NOT NULL
);
CREATE INDEX settings_name_idx ON settings (name);
