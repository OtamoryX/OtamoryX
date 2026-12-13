CREATE TABLE user_archive_states (
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    archive_id UUID NOT NULL REFERENCES archives(id) ON DELETE CASCADE,
    liked INTEGER NOT NULL DEFAULT 0 CHECK (liked IN (0, 1)),
    new_cleared INTEGER NOT NULL DEFAULT 0 CHECK (new_cleared IN (0, 1)),
    version BIGINT NOT NULL DEFAULT 0 CHECK (version >= 0),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (user_id, archive_id)
);
CREATE INDEX idx_user_archive_states_archive ON user_archive_states(archive_id);
CREATE INDEX idx_user_archive_states_liked ON user_archive_states(user_id, archive_id) WHERE liked = 1;
INSERT INTO user_archive_states (user_id, archive_id, new_cleared, version)
SELECT progress.user_id, progress.archive_id, 1, 1 FROM reading_progress progress
JOIN users ON users.id = progress.user_id JOIN archives ON archives.id = progress.archive_id
WHERE progress.current_page > 1;
CREATE TABLE personal_tag_migration_map (
    tag_id UUID PRIMARY KEY,
    old_identity TEXT NOT NULL,
    new_namespace TEXT NOT NULL
);
INSERT INTO personal_tag_migration_map (tag_id, old_identity, new_namespace)
SELECT id, lower(trim(namespace)) || ':' || name, CASE
    WHEN EXISTS (SELECT 1 FROM tags existing WHERE existing.namespace = 'legacy-personal' AND existing.name = tags.name)
    THEN 'legacy-personal:' || id::text ELSE 'legacy-personal' END
FROM tags WHERE lower(trim(namespace)) = 'personal';
UPDATE tags legacy SET namespace = map.new_namespace
FROM personal_tag_migration_map map WHERE legacy.id = map.tag_id;
UPDATE categories SET search_criteria = jsonb_set(search_criteria, '{tags}', (
    SELECT jsonb_agg(CASE
        WHEN lower(value #>> '{}') = 'system:new' THEN to_jsonb('personal:new'::text)
        WHEN lower(value #>> '{}') LIKE 'personal:%' THEN COALESCE(
            (SELECT to_jsonb(map.new_namespace || ':' || substr(value #>> '{}', strpos(value #>> '{}', ':') + 1))
             FROM personal_tag_migration_map map
             WHERE map.old_identity = lower(split_part(value #>> '{}', ':', 1))
                 || ':' || substr(value #>> '{}', strpos(value #>> '{}', ':') + 1)
             ORDER BY map.tag_id LIMIT 1),
            to_jsonb('removed-personal:' || substr(value #>> '{}', strpos(value #>> '{}', ':') + 1)))
        ELSE value END)
    FROM jsonb_array_elements(search_criteria->'tags') value
))
WHERE jsonb_typeof(search_criteria->'tags') = 'array'
  AND EXISTS (SELECT 1 FROM jsonb_array_elements(search_criteria->'tags') value
              WHERE lower(value #>> '{}') = 'system:new' OR lower(value #>> '{}') LIKE 'personal:%');
DELETE FROM archive_tags WHERE tag_id IN (
    SELECT id FROM tags WHERE lower(trim(namespace)) = 'system' AND lower(trim(name)) = 'new'
);
DELETE FROM tags WHERE lower(trim(namespace)) = 'system' AND lower(trim(name)) = 'new';
DROP TABLE personal_tag_migration_map;
CREATE FUNCTION reject_personal_content_tags() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF lower(trim(NEW.namespace)) = 'personal'
       OR (lower(trim(NEW.namespace)) = 'system' AND lower(trim(NEW.name)) = 'new') THEN
        RAISE EXCEPTION 'personal states cannot be content tags';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER prevent_personal_content_tags BEFORE INSERT OR UPDATE OF namespace, name ON tags
FOR EACH ROW EXECUTE FUNCTION reject_personal_content_tags();
CREATE FUNCTION clear_personal_new_on_progress() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.current_page > 1 THEN
        INSERT INTO user_archive_states (user_id, archive_id, new_cleared, version)
        VALUES (NEW.user_id, NEW.archive_id, 1, 1)
        ON CONFLICT(user_id, archive_id) DO UPDATE SET new_cleared = 1,
            version = user_archive_states.version + 1, updated_at = CURRENT_TIMESTAMP
        WHERE user_archive_states.new_cleared = 0;
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER clear_personal_new_on_progress AFTER INSERT OR UPDATE OF current_page ON reading_progress
FOR EACH ROW EXECUTE FUNCTION clear_personal_new_on_progress();
