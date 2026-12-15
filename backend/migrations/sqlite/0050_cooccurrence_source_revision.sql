-- A source revision survives a crash between tag changes and graph publication.
-- Existing graphs are deliberately unverified until the first successful rebuild.
CREATE TABLE tag_cooccurrence_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    source_revision INTEGER NOT NULL DEFAULT 0,
    built_revision INTEGER NOT NULL DEFAULT -1,
    build_version TEXT NOT NULL DEFAULT ''
);
INSERT INTO tag_cooccurrence_state (id) VALUES (1);

CREATE TRIGGER cooccurrence_association_insert AFTER INSERT ON archive_tags
BEGIN UPDATE tag_cooccurrence_state SET source_revision = source_revision + 1 WHERE id = 1; END;
CREATE TRIGGER cooccurrence_association_delete AFTER DELETE ON archive_tags
BEGIN UPDATE tag_cooccurrence_state SET source_revision = source_revision + 1 WHERE id = 1; END;
CREATE TRIGGER cooccurrence_association_update AFTER UPDATE OF archive_id, tag_id ON archive_tags
WHEN OLD.archive_id IS NOT NEW.archive_id OR OLD.tag_id IS NOT NEW.tag_id
BEGIN UPDATE tag_cooccurrence_state SET source_revision = source_revision + 1 WHERE id = 1; END;
CREATE TRIGGER cooccurrence_archive_delete AFTER DELETE ON archives
BEGIN UPDATE tag_cooccurrence_state SET source_revision = source_revision + 1 WHERE id = 1; END;
CREATE TRIGGER cooccurrence_tag_update AFTER UPDATE OF id, namespace ON tags
WHEN OLD.id IS NOT NEW.id OR OLD.namespace IS NOT NEW.namespace
BEGIN UPDATE tag_cooccurrence_state SET source_revision = source_revision + 1 WHERE id = 1; END;
CREATE TRIGGER cooccurrence_tag_insert AFTER INSERT ON tags
BEGIN UPDATE tag_cooccurrence_state SET source_revision = source_revision + 1 WHERE id = 1; END;
CREATE TRIGGER cooccurrence_tag_delete AFTER DELETE ON tags
BEGIN UPDATE tag_cooccurrence_state SET source_revision = source_revision + 1 WHERE id = 1; END;
CREATE TRIGGER cooccurrence_policy_insert AFTER INSERT ON recommendation_metadata_namespaces
BEGIN UPDATE tag_cooccurrence_state SET source_revision = source_revision + 1 WHERE id = 1; END;
CREATE TRIGGER cooccurrence_policy_delete AFTER DELETE ON recommendation_metadata_namespaces
BEGIN UPDATE tag_cooccurrence_state SET source_revision = source_revision + 1 WHERE id = 1; END;
CREATE TRIGGER cooccurrence_policy_update AFTER UPDATE OF namespace, policy_version ON recommendation_metadata_namespaces
WHEN OLD.namespace IS NOT NEW.namespace OR OLD.policy_version IS NOT NEW.policy_version
BEGIN UPDATE tag_cooccurrence_state SET source_revision = source_revision + 1 WHERE id = 1; END;
