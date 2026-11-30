-- Normalize persisted names from the old choice protocol to the already active scoring protocol.
UPDATE settings
SET value = json_set(value, '$.features.recommendations.tagRelation.promptVersion', 'jev-tag-affinity-score-v1')
WHERE key = 'ai_settings' AND CASE WHEN json_valid(value) THEN
    json_extract(value, '$.features.recommendations.tagRelation.promptVersion') = 'jev-tag-relation-choice-alpha-v1'
    ELSE FALSE END;
UPDATE settings
SET value = json_set(value, '$.features.recommendations.tagRelation.schemaVersion', 'jev-alpha-score-affinity-v1')
WHERE key = 'ai_settings' AND CASE WHEN json_valid(value) THEN
    json_extract(value, '$.features.recommendations.tagRelation.schemaVersion') = 'jev-alpha-choice-relation-v1'
    ELSE FALSE END;

-- SQLite installations already contain mixed timestamp formats. Index the same UTC day
-- expression the status API uses rather than comparing those strings as dates.
CREATE INDEX IF NOT EXISTS idx_ai_queue_terminal_day
    ON ai_processing_queue (status, date(completed_at))
    WHERE status IN ('completed', 'failed');
CREATE INDEX IF NOT EXISTS idx_ai_queue_history_cursor
    ON ai_processing_queue (created_at, id);
CREATE INDEX IF NOT EXISTS idx_ai_queue_status_cursor
    ON ai_processing_queue (status, created_at, id);
CREATE INDEX IF NOT EXISTS idx_ai_queue_errors_latest
    ON ai_processing_queue (COALESCE(completed_at, started_at, created_at) DESC, id DESC, job_type, last_error)
    WHERE last_error IS NOT NULL;

-- The UNIQUE constraint on (job_id, attempt_number) already supports this access path.
DROP INDEX IF EXISTS idx_ai_job_attempts_job;

-- Old releases could commit the terminal job state before recording the attempt outcome.
-- Keep the history, do not infer provider success, and do not schedule any new work.
UPDATE ai_job_attempts AS attempt
SET finished_at = (SELECT q.completed_at FROM ai_processing_queue q WHERE q.id = attempt.job_id),
    outcome = 'reconciled_terminal',
    error = COALESCE(error, 'Queue finalized before attempt outcome was recorded')
WHERE attempt.finished_at IS NULL AND EXISTS (
    SELECT 1 FROM ai_processing_queue q WHERE q.id = attempt.job_id
      AND q.status IN ('completed', 'failed') AND q.completed_at IS NOT NULL
);
