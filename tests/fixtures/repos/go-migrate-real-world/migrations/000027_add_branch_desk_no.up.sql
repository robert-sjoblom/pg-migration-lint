ALTER TABLE branches
    ADD COLUMN desk_no SMALLINT;

CREATE FUNCTION preset_desk_no(branch_kind TEXT) RETURNS SMALLINT
    IMMUTABLE LANGUAGE sql AS $$
    SELECT CASE branch_kind
        WHEN 'main' THEN 1
        WHEN 'mobile' THEN 2
        WHEN 'archive' THEN 3
    END::SMALLINT
$$;

UPDATE branches SET desk_no = preset_desk_no(kind);
UPDATE branches b SET desk_no = ranked.desk_no
FROM (
    SELECT id, 9 + ROW_NUMBER() OVER (PARTITION BY region_id ORDER BY opened_on, id) AS desk_no
    FROM branches
    WHERE preset_desk_no(kind) IS NULL
) ranked
WHERE b.id = ranked.id;

ALTER TABLE branches
    ALTER COLUMN desk_no SET NOT NULL,
    ADD CONSTRAINT branches_region_desk_no_key UNIQUE (region_id, desk_no),
    ADD CONSTRAINT branches_desk_no_check CHECK (
        CASE
            WHEN preset_desk_no(kind) IS NOT NULL
                THEN desk_no = preset_desk_no(kind)
            ELSE desk_no >= 10
        END
    );

CREATE FUNCTION pick_desk_no() RETURNS trigger AS $$
BEGIN
    IF NEW.desk_no IS NOT NULL THEN
        RETURN NEW;
    END IF;

    NEW.desk_no := COALESCE(
        preset_desk_no(NEW.kind),
        (
            SELECT MIN(free.n)
            FROM (
                SELECT 10 AS n
                UNION ALL
                SELECT desk_no + 1 FROM branches
                WHERE region_id = NEW.region_id AND desk_no >= 10
            ) free
            WHERE NOT EXISTS (
                SELECT 1 FROM branches
                WHERE region_id = NEW.region_id AND desk_no = free.n
            )
        )
    );
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER pick_desk_no_before_insert
    BEFORE INSERT ON branches
    FOR EACH ROW
    EXECUTE FUNCTION pick_desk_no();
