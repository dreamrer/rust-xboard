-- AI assistant reliability & performance hardening:
-- 1. Track heartbeat `updated_at` on `v2_ai_message` so abandoned `streaming` rows from
--    restarts or transient persistence errors can be safely reaped without colliding with
--    active long-running streams.
-- 2. Add single-column indexes for daily retention cleanup queries.

ALTER TABLE v2_ai_message
    ADD COLUMN IF NOT EXISTS updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW();

ALTER TABLE v2_ai_message
    ADD COLUMN IF NOT EXISTS reasoning_content TEXT;

UPDATE v2_ai_message
SET updated_at = created_at
WHERE updated_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_v2_ai_message_streaming_updated
    ON v2_ai_message (updated_at)
    WHERE status = 'streaming';

CREATE INDEX IF NOT EXISTS idx_v2_ai_session_last_message
    ON v2_ai_session (last_message_at);

CREATE INDEX IF NOT EXISTS idx_v2_ai_rate_window_start
    ON v2_ai_rate_window (window_start);

CREATE INDEX IF NOT EXISTS idx_v2_ai_usage_daily_date
    ON v2_ai_usage_daily (usage_date);
