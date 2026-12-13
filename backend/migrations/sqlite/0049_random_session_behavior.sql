-- Cover the per-user candidate aggregation without indexing page-turn events.
CREATE INDEX IF NOT EXISTS idx_behavior_recommendation
    ON user_behavior_events (user_id, archive_id, event_type, occurred_at)
    WHERE event_type IN ('open', 'continue_reading', 'repeat_open');
