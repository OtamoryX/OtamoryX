-- Personal states are not content tags. Missing state means new and not liked.
CREATE TABLE user_archive_states (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    archive_id TEXT NOT NULL REFERENCES archives(id) ON DELETE CASCADE,
    liked INTEGER NOT NULL DEFAULT 0 CHECK (liked IN (0, 1)),
    new_cleared INTEGER NOT NULL DEFAULT 0 CHECK (new_cleared IN (0, 1)),
    version INTEGER NOT NULL DEFAULT 0 CHECK (version >= 0),
    updated_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (user_id, archive_id)
);
CREATE INDEX idx_user_archive_states_archive ON user_archive_states(archive_id);
CREATE INDEX idx_user_archive_states_liked ON user_archive_states(user_id, archive_id) WHERE liked = 1;

-- Never infer personal reading state from the old globally removed new tag.
INSERT INTO user_archive_states (user_id, archive_id, new_cleared, version)
SELECT progress.user_id, progress.archive_id, 1, 1
FROM reading_progress progress
JOIN users ON users.id = progress.user_id
JOIN archives ON archives.id = progress.archive_id
WHERE progress.current_page > 1;

-- Preserve unrelated custom tags that previously used the newly reserved namespace,
-- including legacy custom tags literally named new/liked. Capture the old identity so
-- persisted dynamic-category filters can follow the rename instead of drifting.
DROP TABLE IF EXISTS personal_tag_migration_map;
CREATE TABLE personal_tag_migration_map (
    tag_id TEXT PRIMARY KEY,
    old_identity TEXT NOT NULL,
    new_namespace TEXT NOT NULL
);
INSERT INTO personal_tag_migration_map (tag_id, old_identity, new_namespace)
SELECT id, lower(trim(namespace)) || ':' || name, CASE
    WHEN EXISTS (SELECT 1 FROM tags existing WHERE existing.namespace = 'legacy-personal' AND existing.name = tags.name)
    THEN 'legacy-personal:' || id ELSE 'legacy-personal' END
FROM tags WHERE lower(trim(namespace)) = 'personal';
UPDATE tags SET namespace = (
    SELECT map.new_namespace FROM personal_tag_migration_map map WHERE map.tag_id = tags.id
)
WHERE id IN (SELECT tag_id FROM personal_tag_migration_map);

-- Normalize only persisted filter values, not routes or arbitrary user text. Old personal
-- identities follow their renamed tag; references to missing personal tags stay non-matching
-- instead of becoming the new personal-state predicates. system:new becomes the personal state.
UPDATE categories SET search_criteria = json_set(search_criteria, '$.tags', json((
    SELECT json_group_array(CASE
        WHEN lower(value) = 'system:new' THEN 'personal:new'
        WHEN lower(value) LIKE 'personal:%' THEN COALESCE(
            (SELECT map.new_namespace || ':' || substr(value, instr(value, ':') + 1)
             FROM personal_tag_migration_map map
             WHERE map.old_identity = lower(substr(value, 1, instr(value, ':') - 1))
                 || ':' || substr(value, instr(value, ':') + 1)
             ORDER BY map.tag_id LIMIT 1),
            'removed-personal:' || substr(value, instr(value, ':') + 1))
        ELSE value END)
    FROM json_each(categories.search_criteria, '$.tags'))))
WHERE json_valid(search_criteria) AND json_type(search_criteria, '$.tags') = 'array'
  AND EXISTS (SELECT 1 FROM json_each(categories.search_criteria, '$.tags')
              WHERE lower(value) = 'system:new' OR lower(value) LIKE 'personal:%');

-- SQLite runs migrations with foreign_keys=OFF, so remove every dependent row explicitly
-- instead of relying on ON DELETE behavior that PostgreSQL gets automatically.
DROP TABLE IF EXISTS removed_global_new;
CREATE TABLE removed_global_new AS
SELECT id FROM tags WHERE lower(trim(namespace)) = 'system' AND lower(trim(name)) = 'new';
DELETE FROM archive_tags WHERE tag_id IN (SELECT id FROM removed_global_new);
DELETE FROM tag_localizations WHERE tag_id IN (SELECT id FROM removed_global_new);
DELETE FROM plugin_tags WHERE tag_id IN (SELECT id FROM removed_global_new);
DELETE FROM ai_tag_applications WHERE tag_id IN (SELECT id FROM removed_global_new);
UPDATE ai_tag_suggestions SET edited_tag_id = NULL WHERE edited_tag_id IN (SELECT id FROM removed_global_new);
DELETE FROM tag_cooccurrence_edges WHERE tag_a_id IN (SELECT id FROM removed_global_new) OR tag_b_id IN (SELECT id FROM removed_global_new);
DELETE FROM tag_semantic_edges WHERE tag_a_id IN (SELECT id FROM removed_global_new) OR tag_b_id IN (SELECT id FROM removed_global_new);
DELETE FROM tag_relation_weight_edges WHERE tag_a_id IN (SELECT id FROM removed_global_new) OR tag_b_id IN (SELECT id FROM removed_global_new);
DELETE FROM tag_relation_user_factors WHERE tag_a_id IN (SELECT id FROM removed_global_new) OR tag_b_id IN (SELECT id FROM removed_global_new);
DELETE FROM tag_relation_user_archive_feedback WHERE tag_a_id IN (SELECT id FROM removed_global_new) OR tag_b_id IN (SELECT id FROM removed_global_new);
DELETE FROM random_recommendation_graph_trials WHERE tag_a_id IN (SELECT id FROM removed_global_new) OR tag_b_id IN (SELECT id FROM removed_global_new);
DELETE FROM tag_relation_pair_reservations WHERE tag_a_id IN (SELECT id FROM removed_global_new) OR tag_b_id IN (SELECT id FROM removed_global_new);
DELETE FROM canonical_theme_names WHERE theme_tag_id IN (SELECT id FROM removed_global_new);
UPDATE content_analysis_themes SET theme_tag_id = NULL WHERE theme_tag_id IN (SELECT id FROM removed_global_new);
UPDATE canonical_theme_embeddings SET theme_tag_id = NULL WHERE theme_tag_id IN (SELECT id FROM removed_global_new);
DELETE FROM tags WHERE id IN (SELECT id FROM removed_global_new);
DROP TABLE removed_global_new;
DROP TABLE personal_tag_migration_map;

-- Enforce the boundary for plugin/import/direct writes as well as public handlers.
CREATE TRIGGER prevent_personal_content_tag_insert BEFORE INSERT ON tags
WHEN lower(trim(NEW.namespace)) = 'personal'
  OR (lower(trim(NEW.namespace)) = 'system' AND lower(trim(NEW.name)) = 'new')
BEGIN SELECT RAISE(ABORT, 'personal states cannot be content tags'); END;
CREATE TRIGGER prevent_personal_content_tag_update BEFORE UPDATE OF namespace, name ON tags
WHEN lower(trim(NEW.namespace)) = 'personal'
  OR (lower(trim(NEW.namespace)) = 'system' AND lower(trim(NEW.name)) = 'new')
BEGIN SELECT RAISE(ABORT, 'personal states cannot be content tags'); END;

-- Clearing is part of the progress write transaction and remains sticky on reset.
CREATE TRIGGER clear_personal_new_on_progress_insert AFTER INSERT ON reading_progress
WHEN NEW.current_page > 1
BEGIN
    INSERT INTO user_archive_states (user_id, archive_id, new_cleared, version)
    VALUES (NEW.user_id, NEW.archive_id, 1, 1)
    ON CONFLICT(user_id, archive_id) DO UPDATE SET
        new_cleared = 1, version = user_archive_states.version + 1, updated_at = CURRENT_TIMESTAMP
    WHERE user_archive_states.new_cleared = 0;
END;
CREATE TRIGGER clear_personal_new_on_progress_update AFTER UPDATE OF current_page ON reading_progress
WHEN NEW.current_page > 1
BEGIN
    INSERT INTO user_archive_states (user_id, archive_id, new_cleared, version)
    VALUES (NEW.user_id, NEW.archive_id, 1, 1)
    ON CONFLICT(user_id, archive_id) DO UPDATE SET
        new_cleared = 1, version = user_archive_states.version + 1, updated_at = CURRENT_TIMESTAMP
    WHERE user_archive_states.new_cleared = 0;
END;
