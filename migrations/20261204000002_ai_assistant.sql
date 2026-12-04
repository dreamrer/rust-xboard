-- General-purpose AI assistant: encrypted provider configuration, durable conversations,
-- idempotent requests, atomic quotas, and retention metadata. No RAG tables.

CREATE TABLE IF NOT EXISTS v2_ai_provider (
    id BIGSERIAL PRIMARY KEY,
    name VARCHAR(64) NOT NULL,
    driver VARCHAR(32) NOT NULL DEFAULT 'openai_compatible',
    base_url VARCHAR(512) NOT NULL,
    model VARCHAR(160) NOT NULL,
    api_key_ciphertext BYTEA,
    api_key_nonce BYTEA,
    encryption_key_version INTEGER,
    context_window INTEGER NOT NULL DEFAULT 32768 CHECK (context_window BETWEEN 1024 AND 1000000),
    max_output_tokens INTEGER NOT NULL DEFAULT 2048 CHECK (max_output_tokens > 0),
    max_tokens_field VARCHAR(32) NOT NULL DEFAULT 'max_tokens',
    stream_usage BOOLEAN NOT NULL DEFAULT TRUE,
    timeout_secs INTEGER NOT NULL DEFAULT 120 CHECK (timeout_secs BETWEEN 5 AND 600),
    allow_private_base_url BOOLEAN NOT NULL DEFAULT FALSE,
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    is_default BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    CHECK (driver = 'openai_compatible'),
    CHECK (max_tokens_field IN ('max_tokens', 'max_completion_tokens')),
    CHECK (max_output_tokens < context_window)
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_v2_ai_provider_default
    ON v2_ai_provider (is_default) WHERE is_default = TRUE;

CREATE TABLE IF NOT EXISTS v2_ai_session (
    id UUID PRIMARY KEY,
    user_id BIGINT NOT NULL REFERENCES v2_user(id) ON DELETE CASCADE,
    title VARCHAR(120) NOT NULL,
    provider_id BIGINT REFERENCES v2_ai_provider(id) ON DELETE SET NULL,
    provider_name VARCHAR(64) NOT NULL,
    model VARCHAR(160) NOT NULL,
    status VARCHAR(16) NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'closed')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    last_message_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_v2_ai_session_user_last
    ON v2_ai_session (user_id, last_message_at DESC);

CREATE TABLE IF NOT EXISTS v2_ai_message (
    id BIGSERIAL PRIMARY KEY,
    session_id UUID NOT NULL REFERENCES v2_ai_session(id) ON DELETE CASCADE,
    reply_to_message_id BIGINT REFERENCES v2_ai_message(id) ON DELETE CASCADE,
    client_request_id UUID,
    role VARCHAR(16) NOT NULL CHECK (role IN ('user', 'assistant', 'system')),
    content TEXT NOT NULL,
    status VARCHAR(16) NOT NULL CHECK (status IN ('completed', 'streaming', 'failed', 'interrupted')),
    model VARCHAR(160),
    prompt_tokens BIGINT,
    completion_tokens BIGINT,
    reserved_tokens BIGINT NOT NULL DEFAULT 0,
    usage_estimated BOOLEAN NOT NULL DEFAULT FALSE,
    context_truncated BOOLEAN NOT NULL DEFAULT FALSE,
    error_code VARCHAR(64),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE(session_id, client_request_id),
    UNIQUE(reply_to_message_id)
);

CREATE INDEX IF NOT EXISTS idx_v2_ai_message_session_id
    ON v2_ai_message (session_id, id);

CREATE TABLE IF NOT EXISTS v2_ai_usage_daily (
    scope VARCHAR(40) NOT NULL,
    usage_date DATE NOT NULL,
    request_count BIGINT NOT NULL DEFAULT 0 CHECK (request_count >= 0),
    reserved_tokens BIGINT NOT NULL DEFAULT 0 CHECK (reserved_tokens >= 0),
    used_tokens BIGINT NOT NULL DEFAULT 0 CHECK (used_tokens >= 0),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY(scope, usage_date)
);

CREATE TABLE IF NOT EXISTS v2_ai_rate_window (
    user_id BIGINT NOT NULL REFERENCES v2_user(id) ON DELETE CASCADE,
    window_start TIMESTAMPTZ NOT NULL,
    request_count INTEGER NOT NULL DEFAULT 0 CHECK (request_count >= 0),
    PRIMARY KEY(user_id, window_start)
);
