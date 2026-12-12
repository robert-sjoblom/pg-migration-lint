CREATE TABLE transaction_references_y2028 PARTITION OF transaction_references
    FOR VALUES FROM ('2028-01-01') TO ('2029-01-01');
COMMIT;

CREATE TABLE booking_information_y2028 PARTITION OF booking_information
    FOR VALUES FROM ('2028-01-01') TO ('2029-01-01');
COMMIT;

CREATE TABLE transaction_references_y2029 PARTITION OF transaction_references
    FOR VALUES FROM ('2029-01-01') TO ('2030-01-01');
CREATE TABLE booking_information_y2029 PARTITION OF booking_information
    FOR VALUES FROM ('2029-01-01') TO ('2030-01-01');
