-- Match the relation planner's normalized name lookup, not only the concatenated identity.
CREATE INDEX IF NOT EXISTS idx_tags_normalized_name_namespace
    ON tags (lower(trim(name)), lower(trim(namespace)));

-- Remember only confirmed unreadable file contents so a startup scan does not repeatedly
-- decompress the same corrupt archive. A changed file has a different hash and is retried.
CREATE TABLE IF NOT EXISTS archive_scan_failures (
    path TEXT PRIMARY KEY,
    input_hash TEXT NOT NULL,
    error_kind TEXT NOT NULL,
    last_error TEXT,
    attempted_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX IF NOT EXISTS idx_archive_scan_failures_hash
    ON archive_scan_failures (input_hash);
