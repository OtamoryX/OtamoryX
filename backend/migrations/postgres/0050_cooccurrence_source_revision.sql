CREATE TABLE tag_cooccurrence_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    source_revision BIGINT NOT NULL DEFAULT 0,
    built_revision BIGINT NOT NULL DEFAULT -1,
    build_version TEXT NOT NULL DEFAULT ''
);
INSERT INTO tag_cooccurrence_state (id) VALUES (1);

CREATE FUNCTION advance_cooccurrence_source_revision() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE tag_cooccurrence_state SET source_revision = source_revision + 1 WHERE id = 1;
    RETURN NULL;
END;
$$;
CREATE TRIGGER cooccurrence_association_insert AFTER INSERT ON archive_tags
FOR EACH STATEMENT EXECUTE FUNCTION advance_cooccurrence_source_revision();
CREATE TRIGGER cooccurrence_association_delete AFTER DELETE ON archive_tags
FOR EACH STATEMENT EXECUTE FUNCTION advance_cooccurrence_source_revision();
CREATE TRIGGER cooccurrence_association_update AFTER UPDATE OF archive_id, tag_id ON archive_tags
FOR EACH ROW WHEN (OLD.archive_id IS DISTINCT FROM NEW.archive_id OR OLD.tag_id IS DISTINCT FROM NEW.tag_id)
EXECUTE FUNCTION advance_cooccurrence_source_revision();
CREATE TRIGGER cooccurrence_archive_delete AFTER DELETE ON archives
FOR EACH STATEMENT EXECUTE FUNCTION advance_cooccurrence_source_revision();
CREATE TRIGGER cooccurrence_tag_update AFTER UPDATE OF id, namespace ON tags
FOR EACH ROW WHEN (OLD.id IS DISTINCT FROM NEW.id OR OLD.namespace IS DISTINCT FROM NEW.namespace)
EXECUTE FUNCTION advance_cooccurrence_source_revision();
CREATE TRIGGER cooccurrence_tag_insert AFTER INSERT ON tags
FOR EACH STATEMENT EXECUTE FUNCTION advance_cooccurrence_source_revision();
CREATE TRIGGER cooccurrence_tag_delete AFTER DELETE ON tags
FOR EACH STATEMENT EXECUTE FUNCTION advance_cooccurrence_source_revision();
CREATE TRIGGER cooccurrence_policy_insert AFTER INSERT ON recommendation_metadata_namespaces
FOR EACH STATEMENT EXECUTE FUNCTION advance_cooccurrence_source_revision();
CREATE TRIGGER cooccurrence_policy_delete AFTER DELETE ON recommendation_metadata_namespaces
FOR EACH STATEMENT EXECUTE FUNCTION advance_cooccurrence_source_revision();
CREATE TRIGGER cooccurrence_policy_update AFTER UPDATE OF namespace, policy_version ON recommendation_metadata_namespaces
FOR EACH ROW WHEN (OLD.namespace IS DISTINCT FROM NEW.namespace OR OLD.policy_version IS DISTINCT FROM NEW.policy_version)
EXECUTE FUNCTION advance_cooccurrence_source_revision();
