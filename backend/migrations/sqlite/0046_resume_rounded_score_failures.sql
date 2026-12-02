-- Recover only the historical redundant-Score validation failures after the parser fix.
-- Keep original job IDs, pair reservations, attempt counts and audit errors; never create new jobs.
UPDATE ai_processing_queue
SET status = 'pending', started_at = NULL, completed_at = NULL,
    lease_expires_at = NULL, next_run_at = CURRENT_TIMESTAMP
WHERE job_type = 'tag_relation_jev' AND status = 'failed'
  AND last_error LIKE '%Score does not match its probability-weighted position%';
