-- Indexes for the member lookups of the front desk.

CREATE INDEX members_email_idx ON members (email);

-- pgm-lint:suppress PGM001
CREATE INDEX members_joined_on_idx ON members (joined_on);

CREATE INDEX members_phone_idx
    ON members (phone);
