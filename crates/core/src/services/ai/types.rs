use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Clone, FromRow)]
pub struct AiProvider {
    pub id: i64,
    pub name: String,
    pub driver: String,
    pub base_url: String,
    pub model: String,
    pub api_key_ciphertext: Option<Vec<u8>>,
    pub api_key_nonce: Option<Vec<u8>>,
    pub encryption_key_version: Option<i32>,
    pub context_window: i32,
    pub max_output_tokens: i32,
    pub max_tokens_field: String,
    pub stream_usage: bool,
    pub timeout_secs: i32,
    pub allow_private_base_url: bool,
    pub enabled: bool,
    pub is_default: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Deserialize, ToSchema)]
#[serde(default)]
pub struct AiProviderSaveRequest {
    pub id: Option<i64>,
    pub name: String,
    pub driver: String,
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
    pub context_window: i32,
    pub max_output_tokens: i32,
    pub max_tokens_field: String,
    pub stream_usage: bool,
    pub timeout_secs: i32,
    pub allow_private_base_url: bool,
    pub enabled: bool,
    pub is_default: bool,
}

impl Default for AiProviderSaveRequest {
    fn default() -> Self {
        Self {
            id: None,
            name: "Custom".into(),
            driver: "openai_compatible".into(),
            base_url: String::new(),
            model: String::new(),
            api_key: None,
            context_window: 32_768,
            max_output_tokens: 2_048,
            max_tokens_field: "max_tokens".into(),
            stream_usage: true,
            timeout_secs: 120,
            allow_private_base_url: false,
            enabled: true,
            is_default: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AiProviderDto {
    pub id: i64,
    pub name: String,
    pub driver: String,
    pub base_url: String,
    pub model: String,
    pub has_key: bool,
    pub context_window: i32,
    pub max_output_tokens: i32,
    pub max_tokens_field: String,
    pub stream_usage: bool,
    pub timeout_secs: i32,
    pub allow_private_base_url: bool,
    pub enabled: bool,
    pub is_default: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

impl From<AiProvider> for AiProviderDto {
    fn from(row: AiProvider) -> Self {
        Self {
            id: row.id,
            name: row.name,
            driver: row.driver,
            base_url: row.base_url,
            model: row.model,
            has_key: row.api_key_ciphertext.is_some(),
            context_window: row.context_window,
            max_output_tokens: row.max_output_tokens,
            max_tokens_field: row.max_tokens_field,
            stream_usage: row.stream_usage,
            timeout_secs: row.timeout_secs,
            allow_private_base_url: row.allow_private_base_url,
            enabled: row.enabled,
            is_default: row.is_default,
            created_at: row.created_at.timestamp(),
            updated_at: row.updated_at.timestamp(),
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AiProviderTestResult {
    pub model: String,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct AiProviderIdRequest {
    pub id: i64,
}

fn default_user_daily_request_quota() -> i32 {
    50
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AiSettings {
    pub enabled: bool,
    pub user_daily_token_quota: i64,
    pub global_daily_token_quota: i64,
    #[serde(default = "default_user_daily_request_quota")]
    pub user_daily_request_quota: i32,
    pub user_rate_per_minute: i32,
    pub retention_days: i32,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            user_daily_token_quota: 20_000,
            global_daily_token_quota: 200_000,
            user_daily_request_quota: default_user_daily_request_quota(),
            user_rate_per_minute: 6,
            retention_days: 30,
        }
    }
}

#[derive(Debug, Clone, FromRow)]
pub struct AiSession {
    pub id: Uuid,
    pub user_id: i64,
    pub title: String,
    pub provider_id: Option<i64>,
    pub provider_name: String,
    pub model: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub last_message_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AiSessionDto {
    pub id: Uuid,
    pub title: String,
    pub provider_name: String,
    pub model: String,
    pub status: String,
    pub created_at: i64,
    pub last_message_at: i64,
}

impl From<AiSession> for AiSessionDto {
    fn from(row: AiSession) -> Self {
        Self {
            id: row.id,
            title: row.title,
            provider_name: row.provider_name,
            model: row.model,
            status: row.status,
            created_at: row.created_at.timestamp(),
            last_message_at: row.last_message_at.timestamp(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct AiSessionCreateRequest {
    pub title: Option<String>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct AiSessionQuery {
    pub session_id: Uuid,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct AiSessionDeleteRequest {
    pub session_id: Uuid,
}

#[derive(Debug, Clone, FromRow)]
pub struct AiMessage {
    pub id: i64,
    pub session_id: Uuid,
    pub reply_to_message_id: Option<i64>,
    pub client_request_id: Option<Uuid>,
    pub role: String,
    pub content: String,
    pub reasoning_content: Option<String>,
    pub status: String,
    pub model: Option<String>,
    pub prompt_tokens: Option<i64>,
    pub completion_tokens: Option<i64>,
    pub reserved_tokens: i64,
    pub usage_estimated: bool,
    pub context_truncated: bool,
    pub error_code: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AiMessageDto {
    pub id: i64,
    pub session_id: Uuid,
    pub reply_to_message_id: Option<i64>,
    pub role: String,
    pub content: String,
    pub reasoning_content: Option<String>,
    pub status: String,
    pub model: Option<String>,
    pub prompt_tokens: Option<i64>,
    pub completion_tokens: Option<i64>,
    pub usage_estimated: bool,
    pub context_truncated: bool,
    pub error_code: Option<String>,
    pub created_at: i64,
}

impl From<AiMessage> for AiMessageDto {
    fn from(row: AiMessage) -> Self {
        Self {
            id: row.id,
            session_id: row.session_id,
            reply_to_message_id: row.reply_to_message_id,
            role: row.role,
            content: row.content,
            reasoning_content: row.reasoning_content,
            status: row.status,
            model: row.model,
            prompt_tokens: row.prompt_tokens,
            completion_tokens: row.completion_tokens,
            usage_estimated: row.usage_estimated,
            context_truncated: row.context_truncated,
            error_code: row.error_code,
            created_at: row.created_at.timestamp(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum AiReasoningEffort {
    Low,
    Medium,
    High,
}

impl AiReasoningEffort {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct AiSendRequest {
    pub session_id: Uuid,
    pub content: String,
    pub client_request_id: Uuid,
    #[serde(default)]
    pub reasoning_effort: Option<AiReasoningEffort>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct AiUsage {
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
}

impl AiUsage {
    pub fn total(&self) -> i64 {
        self.prompt_tokens.saturating_add(self.completion_tokens)
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AiPublicConfig {
    pub enabled: bool,
    pub model: Option<String>,
    pub context_window: Option<i32>,
    pub daily_token_quota: i64,
    pub used_tokens: i64,
    pub remaining_tokens: i64,
    pub daily_request_quota: i32,
    pub used_requests: i64,
    pub remaining_requests: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AiStreamEvent {
    Thinking {
        message_id: i64,
        content: String,
    },
    Delta {
        message_id: i64,
        content: String,
    },
    Done {
        message_id: i64,
        usage: AiUsage,
        usage_estimated: bool,
        context_truncated: bool,
    },
    Error {
        message_id: Option<i64>,
        code: String,
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiPromptMessage {
    pub role: String,
    pub content: String,
}

impl AiPromptMessage {
    pub fn new(role: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            content: content.into(),
        }
    }
}
