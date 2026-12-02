-- Resume the same durable jobs after rounding-aware Score validation; preserve audit history.
UPDATE ai_processing_queue
SET status = 'pending', started_at = NULL, completed_at = NULL,
    lease_expires_at = NULL, next_run_at = CURRENT_TIMESTAMP
WHERE job_type = 'tag_relation_jev' AND status = 'failed'
  AND last_error LIKE '%Score does not match its probability-weighted position%';
