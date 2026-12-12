CREATE TABLE loans (
    id uuid PRIMARY KEY,
    member_id uuid NOT NULL,
    book_code text NOT NULL,
    loaned_on date NOT NULL,
    state integer NOT NULL
);

CREATE TABLE loan_notes (
    id uuid PRIMARY KEY,
    loan_id uuid REFERENCES loans (id) ON DELETE CASCADE,
    kind varchar NOT NULL,
    body varchar NOT NULL
);

CREATE INDEX loan_notes_loan_id_idx ON loan_notes (loan_id);
