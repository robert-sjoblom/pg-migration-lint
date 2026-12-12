CREATE TABLE closures (
    id uuid PRIMARY KEY,
    branch_id uuid NOT NULL,
    closed_on date NOT NULL
);

CREATE INDEX members_email_idx ON members (email);
