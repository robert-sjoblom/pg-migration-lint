-- Recovery from an interrupted DETACH ... CONCURRENTLY: FINALIZE completes it, so the
-- child is standalone and the DROP locks no parent. PGM024 must not fire.
ALTER TABLE booking_information DETACH PARTITION booking_information_y2027 FINALIZE;
DROP TABLE booking_information_y2027;
