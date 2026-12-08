use xboard_core::services::ai::{
    AiCrypto, AiPromptMessage, AiProvider, AiProviderDto, AiProviderSaveRequest, AiReasoningEffort,
    AiSettings, AiUpstreamEvent, MAX_SSE_BUFFER_BYTES, MAX_TEST_RESPONSE_BYTES, SseDecoder,
    build_prompt, ensure_saved_key_reuse_allowed, estimate_tokens, normalize_provider_base_url,
    stream_chat, test_connection, validate_ai_settings, validate_provider_request,
};

const AI_MIGRATION: &str = include_str!("../../../migrations/20261204000002_ai_assistant.sql");
const AI_HARDENING_MIGRATION: &str =
    include_str!("../../../migrations/20261204000003_ai_hardening_and_indexes.sql");
const TEST_KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn provider_with_key() -> AiProvider {
    AiProvider {
        id: 1,
        name: "OpenAI".into(),
        driver: "openai_compatible".into(),
        base_url: "https://api.openai.com/v1".into(),
        model: "gpt-test".into(),
        api_key_ciphertext: Some(b"ciphertext".to_vec()),
        api_key_nonce: Some(b"123456789012".to_vec()),
        encryption_key_version: Some(1),
        context_window: 32_768,
        max_output_tokens: 2_048,
        max_tokens_field: "max_completion_tokens".into(),
        stream_usage: true,
        timeout_secs: 120,
        allow_private_base_url: false,
        enabled: true,
        is_default: true,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    }
}

#[test]
fn migration_contains_ai_constraints_without_rag() {
    assert!(AI_MIGRATION.contains("CREATE TABLE IF NOT EXISTS v2_ai_provider"));
    assert!(AI_MIGRATION.contains("context_window BETWEEN 1024 AND 1000000"));
    assert!(AI_MIGRATION.contains("UNIQUE(session_id, client_request_id)"));
    assert!(AI_MIGRATION.contains("UNIQUE(reply_to_message_id)"));
    assert!(AI_MIGRATION.contains("PRIMARY KEY(scope, usage_date)"));
    assert!(!AI_MIGRATION.contains("embedding"));
    assert!(!AI_MIGRATION.contains("knowledge_chunk"));
}

#[test]
fn migration_000003_adds_message_heartbeat_and_cleanup_indexes() {
    assert!(AI_HARDENING_MIGRATION.contains("ADD COLUMN IF NOT EXISTS updated_at"));
    assert!(AI_HARDENING_MIGRATION.contains("ADD COLUMN IF NOT EXISTS reasoning_content"));
    assert!(AI_HARDENING_MIGRATION.contains("idx_v2_ai_message_streaming_updated"));
    assert!(AI_HARDENING_MIGRATION.contains("idx_v2_ai_session_last_message"));
    assert!(AI_HARDENING_MIGRATION.contains("idx_v2_ai_rate_window_start"));
    assert!(AI_HARDENING_MIGRATION.contains("idx_v2_ai_usage_daily_date"));
}

#[test]
fn saved_key_reuse_is_rejected_when_base_url_changes() {
    // Same URL (ignoring trailing slashes) may reuse the saved key.
    ensure_saved_key_reuse_allowed(
        "https://api.openai.com/v1",
        "https://api.openai.com/v1/",
        true,
        false,
    )
    .unwrap();

    // Changing host or path while keeping a saved key without re-entering api_key must fail.
    assert!(
        ensure_saved_key_reuse_allowed(
            "https://api.openai.com/v1",
            "https://attacker.example.com/v1",
            true,
            false,
        )
        .is_err()
    );
    assert!(
        ensure_saved_key_reuse_allowed(
            "https://api.openai.com/v1",
            "https://api.openai.com/v2",
            true,
            false,
        )
        .is_err()
    );

    // Changing URL is allowed when a fresh API key is explicitly provided or when no key was saved.
    ensure_saved_key_reuse_allowed(
        "https://api.openai.com/v1",
        "https://api.deepseek.com/v1",
        true,
        true,
    )
    .unwrap();
    ensure_saved_key_reuse_allowed(
        "https://api.openai.com/v1",
        "https://api.deepseek.com/v1",
        false,
        false,
    )
    .unwrap();
}

#[test]
fn provider_dto_is_write_only_and_contains_no_key_material() {
    let dto = AiProviderDto::from(provider_with_key());
    assert!(dto.has_key);
    let json = serde_json::to_string(&dto).unwrap();
    assert!(json.contains("\"has_key\":true"));
    assert!(!json.contains("ciphertext"));
    assert!(!json.contains("api_key_nonce"));
    assert!(!json.contains("encryption_key_version"));
}

#[test]
fn ai_crypto_roundtrip_uses_random_nonces_and_rejects_wrong_keys() {
    let crypto = AiCrypto::new(TEST_KEY).unwrap();
    let (ciphertext, nonce, version) = crypto.encrypt("sk-super-secret").unwrap();
    assert_eq!(version, 1);
    assert_eq!(nonce.len(), 12);
    assert_ne!(ciphertext, b"sk-super-secret");
    assert_eq!(
        crypto.decrypt(&ciphertext, &nonce).unwrap(),
        "sk-super-secret"
    );

    let (_, other_nonce, _) = crypto.encrypt("sk-super-secret").unwrap();
    assert_ne!(nonce, other_nonce);

    let wrong =
        AiCrypto::new("fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210").unwrap();
    assert!(wrong.decrypt(&ciphertext, &nonce).is_err());
    assert!(crypto.decrypt(&ciphertext, b"short").is_err());
    assert!(AiCrypto::new("too-short").is_err());
}

#[test]
fn provider_and_quota_validation_bounds_context_and_output() {
    let mut provider = AiProviderSaveRequest {
        base_url: "https://api.openai.com/v1".into(),
        model: "custom-model".into(),
        context_window: 1_000_000,
        max_output_tokens: 32_768,
        ..AiProviderSaveRequest::default()
    };
    validate_provider_request(&provider).unwrap();
    provider.max_output_tokens = 999_900;
    assert!(validate_provider_request(&provider).is_err());
    provider.max_output_tokens = 2_048;
    provider.driver = "anthropic".into();
    assert!(validate_provider_request(&provider).is_err());

    let mut settings = AiSettings {
        enabled: true,
        ..AiSettings::default()
    };
    validate_ai_settings(&settings).unwrap();
    settings.user_rate_per_minute = 0;
    assert!(validate_ai_settings(&settings).is_err());
    settings.user_rate_per_minute = 6;
    settings.user_daily_request_quota = 0;
    assert!(validate_ai_settings(&settings).is_err());
    settings.user_daily_request_quota = 100_001;
    assert!(validate_ai_settings(&settings).is_err());
    settings.user_daily_request_quota = 50;
    settings.retention_days = 366;
    assert!(validate_ai_settings(&settings).is_err());
}

#[tokio::test]
async fn provider_url_rejects_credentials_and_requires_explicit_private_opt_in() {
    assert!(
        normalize_provider_base_url("https://user:secret@example.com/v1", false)
            .await
            .is_err()
    );
    assert!(
        normalize_provider_base_url("http://127.0.0.1:8080/v1", false)
            .await
            .is_err()
    );
    assert_eq!(
        normalize_provider_base_url("http://127.0.0.1:8080/v1/", true)
            .await
            .unwrap(),
        "http://127.0.0.1:8080/v1"
    );
    assert!(
        normalize_provider_base_url("https://example.com/v1/chat/completions", false)
            .await
            .is_err()
    );
}

#[test]
fn context_budget_preserves_latest_history_and_reserves_output() {
    let mut provider = provider_with_key();
    provider.context_window = 1_024;
    provider.max_output_tokens = 128;
    let history = vec![
        AiPromptMessage::new("user", "first question".repeat(100)),
        AiPromptMessage::new("assistant", "first answer".repeat(100)),
        AiPromptMessage::new("user", "最近的问题"),
        AiPromptMessage::new("assistant", "最近的回答"),
    ];
    let (prompt, truncated, reserved) =
        build_prompt(&provider, &history, "current question").unwrap();
    assert_eq!(prompt.first().unwrap().role, "system");
    assert_eq!(prompt.last().unwrap().content, "current question");
    assert!(truncated);
    assert!(prompt.len() < history.len() + 2);
    assert!(reserved >= 128);
    assert!(estimate_tokens("中文") >= 2);
    assert!(estimate_tokens("abcd") >= 2);

    provider.context_window = 1_024;
    provider.max_output_tokens = 900;
    assert!(build_prompt(&provider, &history, "current").is_err());
}

#[test]
fn openai_sse_decoder_handles_split_chunks_crlf_usage_and_done() {
    let mut decoder = SseDecoder::default();
    let payload = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":3}}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"!\"}}]}\n\n",
        "data: [DONE]\n\n"
    )
    .as_bytes();
    let split_at = payload.iter().position(|byte| *byte == 0xE4).unwrap() + 1;
    assert!(decoder.push(&payload[..split_at]).is_empty());
    let events: Vec<_> = decoder
        .push(&payload[split_at..])
        .into_iter()
        .map(|item| item.unwrap())
        .collect();
    assert!(events.contains(&AiUpstreamEvent::Delta("你好".into())));
    assert!(events.contains(&AiUpstreamEvent::Delta("!".into())));
    assert!(events.contains(&AiUpstreamEvent::Usage(
        xboard_core::services::ai::AiUsage {
            prompt_tokens: 12,
            completion_tokens: 3,
        }
    )));
    assert!(events.contains(&AiUpstreamEvent::Done));

    let mut crlf = SseDecoder::default();
    let events = crlf.push(b"data: {\"choices\":[{\"delta\":{\"content\":\"A\"}}]}\r\n\r\n");
    assert!(events.into_iter().any(|event| {
        matches!(event.unwrap(), AiUpstreamEvent::Delta(content) if content == "A")
    }));
}

#[test]
fn openai_sse_decoder_rejects_malformed_data_without_exposing_payload() {
    let mut decoder = SseDecoder::default();
    let events = decoder.push(b"data: {not-json}\n\n");
    assert_eq!(events.len(), 1);
    let error = events.into_iter().next().unwrap().unwrap_err();
    assert!(!error.to_string().contains("not-json"));
}

#[test]
fn openai_sse_decoder_enforces_buffer_size_cap() {
    let mut decoder = SseDecoder::default();
    let oversized = vec![b'a'; MAX_SSE_BUFFER_BYTES + 1];
    let events = decoder.push(&oversized);
    assert_eq!(events.len(), 1);
    let err = events.into_iter().next().unwrap().unwrap_err();
    assert!(!err.to_string().contains("aaaa"));
    // Decoder should stop processing once terminated.
    assert!(decoder.push(b"data: [DONE]\n\n").is_empty());
}

#[test]
fn openai_sse_decoder_decodes_reasoning_content_and_reasoning_deltas() {
    let mut decoder = SseDecoder::default();
    let payload = concat!(
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Step 1. \"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"reasoning\":\"Step 2.\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"Final answer\"}}]}\n\n",
        "data: [DONE]\n\n"
    )
    .as_bytes();
    let events: Vec<_> = decoder
        .push(payload)
        .into_iter()
        .map(|item| item.unwrap())
        .collect();
    assert_eq!(
        events,
        vec![
            AiUpstreamEvent::Thinking("Step 1. ".into()),
            AiUpstreamEvent::Thinking("Step 2.".into()),
            AiUpstreamEvent::Delta("Final answer".into()),
            AiUpstreamEvent::Done,
        ]
    );
}

#[tokio::test]
async fn openai_stream_chat_sends_reasoning_effort_and_falls_back_on_400() {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let recorded_efforts = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
    let fallback_calls = Arc::new(AtomicUsize::new(0));

    let efforts_srv = Arc::clone(&recorded_efforts);
    let fallback_srv = Arc::clone(&fallback_calls);
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let efforts = Arc::clone(&efforts_srv);
            let calls = Arc::clone(&fallback_srv);
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buf = [0_u8; 4096];
                let expected = loop {
                    let read = socket.read(&mut buf).await.unwrap_or(0);
                    if read == 0 {
                        break None;
                    }
                    request.extend_from_slice(&buf[..read]);
                    if let Some(header_end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&request[..header_end]);
                        let content_len = headers
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())?
                            })
                            .unwrap_or(0);
                        let total = header_end + 4 + content_len;
                        if request.len() >= total {
                            break Some((header_end, total));
                        }
                    }
                };
                let Some((header_end, total)) = expected else {
                    return;
                };
                let header_text = String::from_utf8_lossy(&request[..header_end]);
                let path = header_text
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("");
                let body_val: serde_json::Value =
                    serde_json::from_slice(&request[header_end + 4..total]).unwrap();
                let effort = body_val
                    .get("reasoning_effort")
                    .and_then(serde_json::Value::as_str)
                    .map(String::from);

                let response = if path == "/supports-effort/chat/completions" {
                    efforts.lock().unwrap().push(effort);
                    let sse = concat!(
                        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Deep thought\"}}]}\n\n",
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Answer\"}}]}\n\n",
                        "data: [DONE]\n\n"
                    );
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        sse.len(),
                        sse
                    )
                } else if path == "/no-effort/chat/completions" {
                    calls.fetch_add(1, Ordering::SeqCst);
                    if effort.is_some() {
                        let err = r#"{"error":{"message":"Unsupported parameter: reasoning_effort"}}"#;
                        format!(
                            "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            err.len(),
                            err
                        )
                    } else {
                        let sse = concat!(
                            "data: {\"choices\":[{\"delta\":{\"content\":\"Fallback OK\"}}]}\n\n",
                            "data: [DONE]\n\n"
                        );
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            sse.len(),
                            sse
                        )
                    }
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_string()
                };
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });

    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    let mut provider = provider_with_key();
    provider.allow_private_base_url = true;
    provider.timeout_secs = 10;
    provider.base_url = format!("http://{address}/supports-effort");

    let mut rx = stream_chat(
        &http,
        provider.clone(),
        "sk-test".into(),
        vec![AiPromptMessage::new("user", "hi")],
        Some(AiReasoningEffort::High),
    )
    .await
    .unwrap();
    let mut got = Vec::new();
    while let Some(ev) = rx.recv().await {
        got.push(ev.unwrap());
    }
    assert_eq!(
        got,
        vec![
            AiUpstreamEvent::Thinking("Deep thought".into()),
            AiUpstreamEvent::Delta("Answer".into()),
            AiUpstreamEvent::Done,
        ]
    );
    assert_eq!(recorded_efforts.lock().unwrap().as_slice(), &[Some("high".into())]);

    // Provider rejecting reasoning_effort with HTTP 400 must automatically fall back once.
    provider.base_url = format!("http://{address}/no-effort");
    let mut rx_fallback = stream_chat(
        &http,
        provider,
        "sk-test".into(),
        vec![AiPromptMessage::new("user", "hi")],
        Some(AiReasoningEffort::Medium),
    )
    .await
    .unwrap();
    let mut fallback_events = Vec::new();
    while let Some(ev) = rx_fallback.recv().await {
        fallback_events.push(ev.unwrap());
    }
    assert_eq!(
        fallback_events,
        vec![
            AiUpstreamEvent::Delta("Fallback OK".into()),
            AiUpstreamEvent::Done,
        ]
    );
    assert_eq!(fallback_calls.load(Ordering::SeqCst), 2);

    server.abort();
}

#[tokio::test]
async fn openai_test_connection_blocks_redirects_null_content_and_oversized_bodies() {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let redirect_target_hits = Arc::new(AtomicUsize::new(0));
    let last_reasoning_body = Arc::new(Mutex::new(String::new()));

    let hits_server = Arc::clone(&redirect_target_hits);
    let body_server = Arc::clone(&last_reasoning_body);
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let hits = Arc::clone(&hits_server);
            let captured_body = Arc::clone(&body_server);
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buf = [0_u8; 4096];
                let expected = loop {
                    let read = socket.read(&mut buf).await.unwrap_or(0);
                    if read == 0 {
                        break None;
                    }
                    request.extend_from_slice(&buf[..read]);
                    if let Some(header_end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&request[..header_end]);
                        let content_len = headers
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())?
                            })
                            .unwrap_or(0);
                        let total = header_end + 4 + content_len;
                        if request.len() >= total {
                            break Some((header_end, total));
                        }
                    }
                };
                let Some((header_end, total)) = expected else {
                    return;
                };
                let header_text = String::from_utf8_lossy(&request[..header_end]);
                let first_line = header_text.lines().next().unwrap_or("");
                let path = first_line.split_whitespace().nth(1).unwrap_or("");
                let req_body = String::from_utf8_lossy(&request[header_end + 4..total]).to_string();

                let response = if path == "/redirect/chat/completions" {
                    format!(
                        "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{address}/secret-target/chat/completions\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                } else if path == "/secret-target/chat/completions" {
                    hits.fetch_add(1, Ordering::SeqCst);
                    let body = r#"{"choices":[{"message":{"content":"leaked"}}]}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                } else if path == "/null-content/chat/completions" {
                    let body = r#"{"choices":[{"message":{"content":null}}]}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                } else if path == "/oversized/chat/completions" {
                    let filler = "x".repeat(MAX_TEST_RESPONSE_BYTES + 1024);
                    let body = format!(
                        r#"{{"choices":[{{"message":{{"content":"{filler}"}}}}]}}"#
                    );
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                } else if path == "/reasoning/chat/completions" {
                    *captured_body.lock().unwrap() = req_body;
                    let body = r#"{"choices":[{"message":{"content":"","reasoning_content":"OK"}}]}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_string()
                };
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });

    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    let mut provider = provider_with_key();
    provider.allow_private_base_url = true;
    provider.timeout_secs = 10;

    // 1. 307 redirect must fail and must NOT forward Authorization header to redirect target.
    provider.base_url = format!("http://{address}/redirect");
    assert!(test_connection(&http, &provider, "sk-secret").await.is_err());
    assert_eq!(redirect_target_hits.load(Ordering::SeqCst), 0);

    // 2. JSON null content must be rejected.
    provider.base_url = format!("http://{address}/null-content");
    assert!(test_connection(&http, &provider, "sk-secret").await.is_err());

    // 3. Oversized response body must be rejected.
    provider.base_url = format!("http://{address}/oversized");
    assert!(test_connection(&http, &provider, "sk-secret").await.is_err());

    // 4. Reasoning model returning reasoning_content succeeds and receives 256 max_completion_tokens.
    provider.base_url = format!("http://{address}/reasoning");
    provider.max_tokens_field = "max_completion_tokens".into();
    provider.max_output_tokens = 2_048;
    let res = test_connection(&http, &provider, "sk-secret").await.unwrap();
    assert_eq!(res.model, "gpt-test");
    let captured = last_reasoning_body.lock().unwrap().clone();
    let sent_json: serde_json::Value = serde_json::from_str(&captured).unwrap();
    assert_eq!(sent_json["max_completion_tokens"], 256);

    server.abort();
}

#[tokio::test]
async fn pg_ai_chat_end_to_end_with_mock_openai() {
    use sqlx::AssertSqlSafe;
    use sqlx::postgres::PgPoolOptions;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use xboard_core::redis_pool::RuntimeRedisCache;
    use xboard_core::services::ai::{AiSendRequest, AiService, AiStreamEvent};
    use xboard_core::settings::SettingService;

    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        return;
    };
    let schema = "test_ai_assistant_e2e";
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .unwrap();
    sqlx::raw_sql(AssertSqlSafe(format!(
        "DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema};"
    )))
    .execute(&admin)
    .await
    .unwrap();
    admin.close().await;
    let schema_owned = schema.to_string();
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .after_connect(move |conn, _| {
            let schema = schema_owned.clone();
            Box::pin(async move {
                sqlx::raw_sql(AssertSqlSafe(format!(
                    "SET search_path TO {schema}, public;"
                )))
                .execute(conn)
                .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!(
        "../../../migrations/20261201000001_init_schema.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(AI_MIGRATION).execute(&pool).await.unwrap();
    sqlx::raw_sql(AI_HARDENING_MIGRATION)
        .execute(&pool)
        .await
        .unwrap();
    for (id, email) in [(1_i64, "ai-one@example.com"), (2, "ai-two@example.com")] {
        sqlx::query(
            "INSERT INTO v2_user (id, email, password, uuid, token) VALUES ($1, $2, 'x', $3, $4)",
        )
        .bind(id)
        .bind(email)
        .bind(uuid::Uuid::new_v4())
        .bind(format!("token-{id}"))
        .execute(&pool)
        .await
        .unwrap();
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_server = Arc::clone(&calls);
    let server = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let calls = Arc::clone(&calls_server);
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buffer = [0_u8; 2048];
                let expected_len = loop {
                    let read = socket.read(&mut buffer).await.unwrap();
                    if read == 0 {
                        break None;
                    }
                    request.extend_from_slice(&buffer[..read]);
                    if let Some(header_end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&request[..header_end]);
                        let content_len = headers
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().ok())?
                            })
                            .unwrap_or(0);
                        let total = header_end + 4 + content_len;
                        if request.len() >= total {
                            break Some(total);
                        }
                    }
                };
                let Some(total) = expected_len else { return };
                let request_text = String::from_utf8_lossy(&request[..total]);
                assert!(request_text.contains("Bearer sk-test"));
                assert!(!request_text.contains("ai-one@example.com"));
                assert!(!request_text.contains("token-1"));
                calls.fetch_add(1, Ordering::SeqCst);
                let body = concat!(
                    "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\" AI\"}}]}\n\n",
                    "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":2}}\n\n",
                    "data: [DONE]\n\n"
                );
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            });
        }
    });

    let settings = SettingService::new(pool.clone(), RuntimeRedisCache::new(None));
    let service = AiService::new(
        pool.clone(),
        settings,
        Some(AiCrypto::new(TEST_KEY).unwrap()),
        2,
    )
    .unwrap();
    let mut provider_req = AiProviderSaveRequest {
        name: "Local mock".into(),
        base_url: format!("http://{address}/v1"),
        model: "mock-1m".into(),
        api_key: Some("sk-test".into()),
        context_window: 1_000_000,
        max_output_tokens: 2_048,
        is_default: true,
        allow_private_base_url: true,
        ..AiProviderSaveRequest::default()
    };
    let provider = service.save_provider(&provider_req).await.unwrap();
    assert!(provider.has_key && provider.is_default);
    let ciphertext: Vec<u8> =
        sqlx::query_scalar("SELECT api_key_ciphertext FROM v2_ai_provider WHERE id = $1")
            .bind(provider.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(!String::from_utf8_lossy(&ciphertext).contains("sk-test"));

    let mut ai_settings = AiSettings {
        enabled: true,
        user_daily_token_quota: 100_000,
        global_daily_token_quota: 100_000,
        user_daily_request_quota: 50,
        user_rate_per_minute: 6,
        retention_days: 30,
    };
    service.save_settings(&ai_settings).await.unwrap();
    let session = service
        .create_session(
            1,
            &xboard_core::services::ai::AiSessionCreateRequest::default(),
        )
        .await
        .unwrap();
    let request = AiSendRequest {
        session_id: session.id,
        content: "Hello".into(),
        client_request_id: uuid::Uuid::new_v4(),
        reasoning_effort: Some(AiReasoningEffort::High),
    };
    let mut stream = service.start_chat(1, request.clone()).await.unwrap();
    let mut answer = String::new();
    let final_usage = loop {
        let event = tokio::time::timeout(std::time::Duration::from_secs(5), stream.recv())
            .await
            .unwrap()
            .expect("stream should end after done");
        match event {
            AiStreamEvent::Thinking { .. } => {}
            AiStreamEvent::Delta { content, .. } => answer.push_str(&content),
            AiStreamEvent::Done { usage, .. } => break usage,
            AiStreamEvent::Error { message, .. } => panic!("unexpected AI error: {message}"),
        }
    };
    assert_eq!(answer, "Hello AI");
    assert_eq!(final_usage.total(), 14);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let messages = service.list_messages(1, session.id).await.unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1].status, "completed");
    assert!(service.list_messages(2, session.id).await.is_err());
    let pub_cfg = service.public_config(1).await.unwrap();
    assert_eq!(pub_cfg.daily_request_quota, 50);
    assert_eq!(pub_cfg.used_requests, 1);
    assert_eq!(pub_cfg.remaining_requests, 49);

    let mut replay = service.start_chat(1, request).await.unwrap();
    let mut replay_done = false;
    while let Some(event) = replay.recv().await {
        if matches!(event, AiStreamEvent::Done { .. }) {
            replay_done = true;
        }
    }
    assert!(replay_done);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "idempotent replay must not call upstream twice"
    );

    provider_req.id = Some(provider.id);
    provider_req.api_key = None;
    provider_req.base_url = format!("http://{address}/v1");
    let preserved = service.save_provider(&provider_req).await.unwrap();
    assert!(preserved.has_key);

    // Changing base_url without providing a new api_key must fail for both save and test
    // so an existing encrypted key cannot be sent to a different endpoint.
    let mut changed_url_req = provider_req.clone();
    changed_url_req.base_url = format!("http://{address}/other");
    assert!(service.save_provider(&changed_url_req).await.is_err());
    assert!(service.test_provider(&changed_url_req).await.is_err());

    // Simulate an abandoned streaming message (e.g., process killed mid-stream) and verify
    // reap_stale_streaming marks it failed, releases reserved_tokens, and unblocks session delete.
    let stale_session = service
        .create_session(
            1,
            &xboard_core::services::ai::AiSessionCreateRequest::default(),
        )
        .await
        .unwrap();
    let stale_user_msg_id: i64 = sqlx::query_scalar(
        "INSERT INTO v2_ai_message \
         (session_id, user_id, role, content, status, client_request_id, created_at, updated_at) \
         VALUES ($1, 1, 'user', 'stale prompt', 'completed', $2, NOW() - INTERVAL '15 minutes', NOW() - INTERVAL '15 minutes') \
         RETURNING id",
    )
    .bind(stale_session.id)
    .bind(uuid::Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .unwrap();
    let stale_assistant_id: i64 = sqlx::query_scalar(
        "INSERT INTO v2_ai_message \
         (session_id, user_id, role, content, status, reply_to_message_id, reserved_tokens, created_at, updated_at) \
         VALUES ($1, 1, 'assistant', '', 'streaming', $2, 500, NOW() - INTERVAL '15 minutes', NOW() - INTERVAL '15 minutes') \
         RETURNING id",
    )
    .bind(stale_session.id)
    .bind(stale_user_msg_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO v2_ai_usage_daily (scope, usage_date, reserved_tokens, used_tokens) \
         VALUES ('user:1', (NOW() AT TIME ZONE 'UTC')::date, 500, 0), \
                ('global', (NOW() AT TIME ZONE 'UTC')::date, 500, 0) \
         ON CONFLICT (scope, usage_date) DO UPDATE \
         SET reserved_tokens = v2_ai_usage_daily.reserved_tokens + 500",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(service.reap_stale_streaming(120).await.unwrap(), 1);
    let (stale_status, stale_err): (String, Option<String>) =
        sqlx::query_as("SELECT status, error_code FROM v2_ai_message WHERE id = $1")
            .bind(stale_assistant_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stale_status, "failed");
    assert_eq!(stale_err.as_deref(), Some("stream_abandoned"));
    let remaining_reserved: i64 = sqlx::query_scalar(
        "SELECT reserved_tokens FROM v2_ai_usage_daily WHERE scope = 'user:1' AND usage_date = (NOW() AT TIME ZONE 'UTC')::date",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(remaining_reserved, 0);
    service
        .delete_session(
            1,
            &xboard_core::services::ai::AiSessionDeleteRequest {
                session_id: stale_session.id,
            },
        )
        .await
        .unwrap();

    ai_settings.user_daily_token_quota = 1;
    service.save_settings(&ai_settings).await.unwrap();
    let blocked_session = service
        .create_session(
            1,
            &xboard_core::services::ai::AiSessionCreateRequest::default(),
        )
        .await
        .unwrap();
    assert!(
        service
            .start_chat(
                1,
                AiSendRequest {
                    session_id: blocked_session.id,
                    content: "This must be blocked".into(),
                    client_request_id: uuid::Uuid::new_v4(),
                    reasoning_effort: None,
                }
            )
            .await
            .is_err()
    );

    ai_settings.enabled = false;
    service.save_settings(&ai_settings).await.unwrap();
    assert!(
        !service
            .clear_provider_key(provider.id)
            .await
            .unwrap()
            .has_key
    );
    sqlx::query("UPDATE v2_ai_session SET last_message_at = NOW() - INTERVAL '60 days'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(service.cleanup_expired().await.unwrap() >= 2);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM v2_ai_message")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );

    drop(service);
    pool.close().await;
    server.abort();
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await
        .unwrap();
    sqlx::raw_sql(AssertSqlSafe(format!(
        "DROP SCHEMA IF EXISTS {schema} CASCADE;"
    )))
    .execute(&admin)
    .await
    .unwrap();
    admin.close().await;
}
