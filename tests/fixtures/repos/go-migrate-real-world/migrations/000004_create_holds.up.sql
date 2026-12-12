CREATE TABLE holds (
    id uuid PRIMARY KEY,
    member_id uuid NOT NULL,
    book_code text NOT NULL,
    state integer DEFAULT 0,
    period date NOT NULL DEFAULT CURRENT_DATE
);

CREATE TABLE hold_notes (
    id uuid PRIMARY KEY,
    hold_id uuid NOT NULL,
    kind varchar NOT NULL,
    body text NOT NULL,
    period date NOT NULL DEFAULT CURRENT_DATE
);
