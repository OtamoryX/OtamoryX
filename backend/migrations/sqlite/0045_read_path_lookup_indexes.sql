-- Preserve the API's exact concatenated identity and the learner's separate
-- normalized identity. Neither is unique: different tags may share an identity.
CREATE INDEX IF NOT EXISTS idx_tags_exact_identity
    ON tags ((namespace || ':' || name));
CREATE INDEX IF NOT EXISTS idx_tags_normalized_identity
    ON tags ((lower(trim(namespace)) || ':' || lower(trim(name))));

-- Keep SQLite's UTC day semantics for archives with mixed timestamp formats.
CREATE INDEX IF NOT EXISTS idx_archives_created_day
    ON archives (date(created_at));
