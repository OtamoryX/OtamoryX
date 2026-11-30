-- Preserve the API's exact concatenated identity and the learner's separate
-- normalized identity. Neither is unique: different tags may share an identity.
CREATE INDEX IF NOT EXISTS idx_tags_exact_identity
    ON tags ((namespace || ':' || name));
CREATE INDEX IF NOT EXISTS idx_tags_normalized_identity
    ON tags ((lower(trim(namespace)) || ':' || lower(trim(name))));

-- Derive the UTC day without depending on the connection's time zone.
CREATE INDEX IF NOT EXISTS idx_archives_created_day
    ON archives (((created_at AT TIME ZONE 'UTC')::date));
