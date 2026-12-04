use xboard_core::services::ai::{
    AiCrypto, AiPromptMessage, AiProvider, AiProviderDto, AiProviderSaveRequest, AiSettings,
    AiUpstreamEvent, SseDecoder, build_prompt, estimate_tokens, normalize_provider_base_url,
    validate_ai_settings, validate_provider_request,
};

const AI_MIGRATION: &str = include_str!("../../../migrations/20261204000002_ai_assistant.sql");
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

    let mut settings = AiSettings::default();
    settings.enabled = true;
    validate_ai_settings(&settings).unwrap();
    settings.user_rate_per_minute = 0;
    assert!(validate_ai_settings(&settings).is_err());
    settings.user_rate_per_minute = 6;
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
    };
    let mut stream = service.start_chat(1, request.clone()).await.unwrap();
    let mut answer = String::new();
    let final_usage = loop {
        let event = tokio::time::timeout(std::time::Duration::from_secs(5), stream.recv())
            .await
            .unwrap()
            .expect("stream should end after done");
        match event {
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
