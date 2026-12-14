CREATE TABLE reservations (
    id bigint PRIMARY KEY,
    member_id bigint NOT NULL REFERENCES members (id),
    reserved_on date NOT NULL
);
