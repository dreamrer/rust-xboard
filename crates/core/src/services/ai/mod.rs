mod chat;
mod context;
mod crypto;
mod openai;
mod provider;
mod types;

pub use context::{AI_SYSTEM_PROMPT, build_prompt, estimate_tokens};
pub use crypto::AiCrypto;
pub use openai::{
    AiUpstreamEvent, MAX_ASSISTANT_CONTENT_BYTES, MAX_SSE_BUFFER_BYTES, MAX_TEST_RESPONSE_BYTES,
    SseDecoder, stream_chat, test_connection,
};
pub use provider::{
    AiService, ensure_saved_key_reuse_allowed, normalize_provider_base_url, validate_ai_settings,
    validate_provider_request,
};
pub use types::*;
