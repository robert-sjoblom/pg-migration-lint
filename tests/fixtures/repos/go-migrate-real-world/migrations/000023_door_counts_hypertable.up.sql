ALTER TABLE door_counts
    DROP CONSTRAINT door_counts_branch_id_fkey;

SELECT create_hypertable('door_counts', by_range('counted_at', INTERVAL '7 days'),
                         migrate_data => true);

ALTER TABLE door_counts
    SET (timescaledb.compress, timescaledb.compress_orderby = 'counted_at DESC',
        timescaledb.compress_segmentby = 'branch_id');

SELECT add_compression_policy('door_counts', compress_after => INTERVAL '14 days');
