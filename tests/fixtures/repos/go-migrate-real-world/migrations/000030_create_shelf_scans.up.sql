CREATE TABLE IF NOT EXISTS shelf_scans (
    scanned_at timestamptz NOT NULL,
    shelf_id bigint NOT NULL,
    books_found integer NOT NULL
) WITH (
    tsdb.hypertable,
    tsdb.partition_column = 'scanned_at',
    tsdb.segmentby = 'shelf_id',
    tsdb.orderby = 'scanned_at DESC'
);

CREATE TABLE IF NOT EXISTS shelf_scan_runs (
    started_at timestamptz NOT NULL,
    scanner text NOT NULL
);
