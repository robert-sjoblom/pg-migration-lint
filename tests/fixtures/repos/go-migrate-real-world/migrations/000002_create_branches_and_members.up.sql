CREATE TABLE branches (
    id uuid PRIMARY KEY,
    region_id bigint NOT NULL,
    kind text NOT NULL,
    opened_on date NOT NULL
);

CREATE TABLE members (
    id uuid PRIMARY KEY,
    branch_id uuid NOT NULL REFERENCES branches (id),
    email text NOT NULL,
    enrolled_at timestamp NOT NULL
);

CREATE INDEX members_branch_id_idx ON members (branch_id);
