-- Normalize persisted names from the old choice protocol to the already active scoring protocol.
DO $$
DECLARE
    setting_row RECORD;
    setting_value JSONB;
    relation_settings JSONB;
    original_relation_settings JSONB;
BEGIN
    FOR setting_row IN SELECT key, value FROM settings WHERE key = 'ai_settings' FOR UPDATE LOOP
        BEGIN
            setting_value := setting_row.value::jsonb;
            relation_settings := setting_value #> '{features,recommendations,tagRelation}';
            original_relation_settings := relation_settings;
            IF jsonb_typeof(relation_settings) = 'object' THEN
                IF relation_settings ->> 'promptVersion' = 'jev-tag-relation-choice-alpha-v1' THEN
                    relation_settings := jsonb_set(relation_settings, '{promptVersion}', '"jev-tag-affinity-score-v1"'::jsonb, true);
                END IF;
                IF relation_settings ->> 'schemaVersion' = 'jev-alpha-choice-relation-v1' THEN
                    relation_settings := jsonb_set(relation_settings, '{schemaVersion}', '"jev-alpha-score-affinity-v1"'::jsonb, true);
                END IF;
                IF relation_settings IS DISTINCT FROM original_relation_settings THEN
                    setting_value := jsonb_set(setting_value, '{features,recommendations,tagRelation}', relation_settings, true);
                    UPDATE settings SET value = setting_value::text, updated_at = NOW() WHERE key = setting_row.key;
                END IF;
            END IF;
        EXCEPTION WHEN invalid_text_representation THEN
            NULL;
        END;
    END LOOP;
END $$;

CREATE INDEX IF NOT EXISTS idx_ai_queue_terminal_day
    ON ai_processing_queue (status, ((completed_at AT TIME ZONE 'UTC')::date))
    WHERE status IN ('completed', 'failed');
CREATE INDEX IF NOT EXISTS idx_ai_queue_history_cursor
    ON ai_processing_queue (created_at, id);
CREATE INDEX IF NOT EXISTS idx_ai_queue_status_cursor
    ON ai_processing_queue (status, created_at, id);
CREATE INDEX IF NOT EXISTS idx_ai_queue_errors_latest
    ON ai_processing_queue ((COALESCE(completed_at, started_at, created_at)) DESC, id DESC, job_type)
    WHERE last_error IS NOT NULL;
DROP INDEX IF EXISTS idx_ai_job_attempts_job;

UPDATE ai_job_attempts attempt
SET finished_at = q.completed_at,
    outcome = 'reconciled_terminal',
    error = COALESCE(attempt.error, 'Queue finalized before attempt outcome was recorded')
FROM ai_processing_queue q
WHERE q.id = attempt.job_id AND attempt.finished_at IS NULL
  AND q.status IN ('completed', 'failed') AND q.completed_at IS NOT NULL;
