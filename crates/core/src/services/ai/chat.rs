use std::time::Duration;

use chrono::{NaiveDate, Utc};
use sqlx::{Postgres, Transaction};
use tokio::sync::{OwnedSemaphorePermit, mpsc};
use uuid::Uuid;

use crate::error::{AppError, AppResult};

use super::openai::{AiUpstreamEvent, MAX_ASSISTANT_CONTENT_BYTES};
use super::{
    AiMessage, AiMessageDto, AiPromptMessage, AiProvider, AiPublicConfig, AiReasoningEffort,
    AiSendRequest, AiSession, AiSessionCreateRequest, AiSessionDeleteRequest, AiSessionDto,
    AiStreamEvent, AiUsage,
};
use super::{AiService, build_prompt, estimate_tokens};

const STALE_STREAMING_MIN_SECS: i64 = 180;
const STALE_STREAMING_GLOBAL_SECS: i64 = 900;
const STREAM_HEARTBEAT_INTERVAL_SECS: u64 = 15;

fn stale_threshold_secs(timeout_secs: Option<i32>) -> i64 {
    i64::from(timeout_secs.unwrap_or(120))
        .saturating_add(60)
        .max(STALE_STREAMING_MIN_SECS)
}

struct ChatContent<'a> {
    text: &'a str,
    reasoning: Option<&'a str>,
}

struct PreparedChat {
    assistant_message_id: i64,
    reserved_tokens: i64,
    prompt_estimate: i64,
    context_truncated: bool,
    usage_date: NaiveDate,
}

struct FinalizedChat {
    usage: AiUsage,
    usage_estimated: bool,
    context_truncated: bool,
}

impl AiService {
    pub async fn public_config(&self, user_id: i64) -> AppResult<AiPublicConfig> {
        let settings = self.get_settings().await?;
        let provider = if settings.enabled {
            self.default_provider()
                .await
                .ok()
                .filter(|provider| provider.api_key_ciphertext.is_some() && self.crypto.is_some())
        } else {
            None
        };
        let used = self
            .current_usage(&format!("user:{user_id}"), Utc::now().date_naive())
            .await?;
        let committed = used.0.saturating_add(used.1);
        let daily_request_quota = settings.user_daily_request_quota;
        Ok(AiPublicConfig {
            enabled: provider.is_some(),
            model: provider.as_ref().map(|provider| provider.model.clone()),
            context_window: provider.as_ref().map(|provider| provider.context_window),
            daily_token_quota: settings.user_daily_token_quota,
            used_tokens: committed,
            remaining_tokens: settings
                .user_daily_token_quota
                .saturating_sub(committed)
                .max(0),
            daily_request_quota,
            used_requests: used.2,
            remaining_requests: i64::from(daily_request_quota)
                .saturating_sub(used.2)
                .max(0),
        })
    }

    pub async fn create_session(
        &self,
        user_id: i64,
        req: &AiSessionCreateRequest,
    ) -> AppResult<AiSessionDto> {
        if !self.get_settings().await?.enabled {
            return Err(AppError::business(503, 50300, "AI 助手未开启"));
        }
        let provider = self.default_provider().await?;
        let _ = self.decrypt_provider_key(&provider)?;
        let title = req
            .title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .unwrap_or("新会话");
        if title.chars().count() > 120 {
            return Err(AppError::validation("会话标题不能超过 120 个字符"));
        }
        let id = Uuid::new_v4();
        let row = sqlx::query_as::<_, AiSession>(
            r#"
            INSERT INTO v2_ai_session (
                id, user_id, title, provider_id, provider_name, model,
                status, created_at, last_message_at
            ) VALUES ($1, $2, $3, $4, $5, $6, 'active', NOW(), NOW())
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(user_id)
        .bind(title)
        .bind(provider.id)
        .bind(&provider.name)
        .bind(&provider.model)
        .fetch_one(&self.db)
        .await?;
        Ok(AiSessionDto::from(row))
    }

    pub async fn list_sessions(&self, user_id: i64) -> AppResult<Vec<AiSessionDto>> {
        let rows = sqlx::query_as::<_, AiSession>(
            "SELECT * FROM v2_ai_session WHERE user_id = $1 ORDER BY last_message_at DESC LIMIT 100",
        )
        .bind(user_id)
        .fetch_all(&self.db)
        .await?;
        Ok(rows.into_iter().map(AiSessionDto::from).collect())
    }

    pub async fn list_messages(
        &self,
        user_id: i64,
        session_id: Uuid,
    ) -> AppResult<Vec<AiMessageDto>> {
        let _ = self.owned_session(user_id, session_id).await?;
        let rows = sqlx::query_as::<_, AiMessage>(
            r#"
            SELECT * FROM (
                SELECT * FROM v2_ai_message WHERE session_id = $1 ORDER BY id DESC LIMIT 500
            ) recent ORDER BY id ASC
            "#,
        )
        .bind(session_id)
        .fetch_all(&self.db)
        .await?;
        Ok(rows.into_iter().map(AiMessageDto::from).collect())
    }

    pub async fn delete_session(
        &self,
        user_id: i64,
        req: &AiSessionDeleteRequest,
    ) -> AppResult<bool> {
        let mut tx = self.db.begin().await?;
        let session = sqlx::query_as::<_, AiSession>(
            "SELECT * FROM v2_ai_session WHERE id = $1 AND user_id = $2 FOR UPDATE",
        )
        .bind(req.session_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("AI 会话不存在".into()))?;

        let provider_timeout: Option<i32> = if let Some(pid) = session.provider_id {
            sqlx::query_scalar("SELECT timeout_secs FROM v2_ai_provider WHERE id = $1")
                .bind(pid)
                .fetch_optional(&mut *tx)
                .await?
        } else {
            None
        };
        let _ = reap_stale_streaming_tx(
            &mut tx,
            Some(req.session_id),
            stale_threshold_secs(provider_timeout),
        )
        .await?;

        let streaming: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM v2_ai_message WHERE session_id = $1 AND status = 'streaming')",
        )
        .bind(req.session_id)
        .fetch_one(&mut *tx)
        .await?;
        if streaming {
            return Err(AppError::validation("请先停止生成，再删除会话"));
        }
        let result = sqlx::query("DELETE FROM v2_ai_session WHERE id = $1 AND user_id = $2")
            .bind(req.session_id)
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(result.rows_affected() == 1)
    }

    async fn owned_session(&self, user_id: i64, session_id: Uuid) -> AppResult<AiSession> {
        sqlx::query_as::<_, AiSession>("SELECT * FROM v2_ai_session WHERE id = $1 AND user_id = $2")
            .bind(session_id)
            .bind(user_id)
            .fetch_optional(&self.db)
            .await?
            .ok_or_else(|| AppError::NotFound("AI 会话不存在".into()))
    }

    async fn current_usage(&self, scope: &str, date: NaiveDate) -> AppResult<(i64, i64, i64)> {
        let row: Option<(i64, i64, i64)> = sqlx::query_as(
            "SELECT used_tokens, reserved_tokens, request_count FROM v2_ai_usage_daily WHERE scope = $1 AND usage_date = $2",
        )
        .bind(scope)
        .bind(date)
        .fetch_optional(&self.db)
        .await?;
        Ok(row.unwrap_or((0, 0, 0)))
    }

    pub async fn start_chat(
        &self,
        user_id: i64,
        req: AiSendRequest,
    ) -> AppResult<mpsc::Receiver<AiStreamEvent>> {
        let question = req.content.trim().to_string();
        if question.is_empty() || question.chars().count() > 16_000 {
            return Err(AppError::validation("问题长度须为 1～16,000 个字符"));
        }
        if req.client_request_id.is_nil() {
            return Err(AppError::validation("客户端请求 ID 无效"));
        }
        let settings = self.get_settings().await?;
        if !settings.enabled {
            return Err(AppError::business(503, 50300, "AI 助手未开启"));
        }

        // Lock the target session row FIRST so concurrent requests (same or different
        // `client_request_id`) and session deletions serialize cleanly without 23505 races
        // or interleaved prompt history.
        let mut tx = self.db.begin().await?;
        let session = sqlx::query_as::<_, AiSession>(
            "SELECT * FROM v2_ai_session WHERE id = $1 AND user_id = $2 FOR UPDATE",
        )
        .bind(req.session_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("AI 会话不存在".into()))?;
        if session.status != "active" {
            return Err(AppError::validation("会话已关闭，请新建会话"));
        }
        let provider_id = session
            .provider_id
            .ok_or_else(|| AppError::business(503, 50304, "该会话的供应商已删除，请新建会话"))?;
        let provider = sqlx::query_as::<_, AiProvider>("SELECT * FROM v2_ai_provider WHERE id = $1")
            .bind(provider_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| AppError::business(503, 50304, "该会话的供应商已删除，请新建会话"))?;
        if !provider.enabled {
            return Err(AppError::business(
                503,
                50305,
                "该会话的供应商已停用，请新建会话",
            ));
        }
        let api_key = self.decrypt_provider_key(&provider)?;

        // Recover any abandoned `streaming` messages left behind by a restart or transient DB error.
        let _ = reap_stale_streaming_tx(
            &mut tx,
            Some(req.session_id),
            stale_threshold_secs(Some(provider.timeout_secs)),
        )
        .await?;

        // Check idempotent replay BEFORE acquiring `stream_limit` so completed replays do not
        // fail when active streaming concurrency is saturated.
        let duplicate = sqlx::query_as::<_, AiMessage>(
            "SELECT * FROM v2_ai_message WHERE session_id = $1 AND client_request_id = $2 FOR UPDATE",
        )
        .bind(req.session_id)
        .bind(req.client_request_id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(existing) = duplicate {
            if existing.content != question {
                return Err(AppError::validation("该客户端请求 ID 已用于其他内容"));
            }
            let assistant = sqlx::query_as::<_, AiMessage>(
                "SELECT * FROM v2_ai_message WHERE reply_to_message_id = $1",
            )
            .bind(existing.id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| {
                AppError::Internal(anyhow::anyhow!("AI reply placeholder is missing"))
            })?;
            if assistant.status == "streaming" {
                return Err(AppError::TooManyRequests("相同问题正在生成中".into()));
            }
            tx.commit().await?;
            return replay_message(assistant);
        }

        let session_streaming: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM v2_ai_message WHERE session_id = $1 AND status = 'streaming')",
        )
        .bind(req.session_id)
        .fetch_one(&mut *tx)
        .await?;
        if session_streaming {
            return Err(AppError::TooManyRequests(
                "当前会话正在生成中，请等待完成或先停止生成".into(),
            ));
        }

        let history = prompt_history_tx(&mut tx, req.session_id).await?;
        let (prompt, context_truncated, reserved_tokens) =
            build_prompt(&provider, &history, &question)?;
        let prompt_estimate = reserved_tokens.saturating_sub(i64::from(provider.max_output_tokens));
        let usage_date = Utc::now().date_naive();

        let permit =
            self.stream_limit.clone().try_acquire_owned().map_err(|_| {
                AppError::TooManyRequests("当前 AI 会话并发已满，请稍后重试".into())
            })?;

        let rate_count = sqlx::query_scalar::<_, i32>(
            r#"
            INSERT INTO v2_ai_rate_window (user_id, window_start, request_count)
            VALUES ($1, DATE_TRUNC('minute', NOW()), 1)
            ON CONFLICT (user_id, window_start) DO UPDATE
            SET request_count = v2_ai_rate_window.request_count + 1
            WHERE v2_ai_rate_window.request_count < $2
            RETURNING request_count
            "#,
        )
        .bind(user_id)
        .bind(settings.user_rate_per_minute)
        .fetch_optional(&mut *tx)
        .await?;
        if rate_count.is_none() {
            return Err(AppError::TooManyRequests("提问过于频繁，请稍后重试".into()));
        }

        reserve_usage(
            &mut tx,
            &format!("user:{user_id}"),
            usage_date,
            settings.user_daily_token_quota,
            Some(i64::from(settings.user_daily_request_quota)),
            reserved_tokens,
        )
        .await?;
        reserve_usage(
            &mut tx,
            "global",
            usage_date,
            settings.global_daily_token_quota,
            None,
            reserved_tokens,
        )
        .await?;

        let user_message = sqlx::query_as::<_, AiMessage>(
            r#"
            INSERT INTO v2_ai_message (
                session_id, client_request_id, role, content, status, created_at, updated_at
            ) VALUES ($1, $2, 'user', $3, 'completed', NOW(), NOW())
            RETURNING *
            "#,
        )
        .bind(req.session_id)
        .bind(req.client_request_id)
        .bind(&question)
        .fetch_one(&mut *tx)
        .await?;
        let assistant_id: i64 = sqlx::query_scalar(
            r#"
            INSERT INTO v2_ai_message (
                session_id, reply_to_message_id, role, content, status, model,
                reserved_tokens, context_truncated, created_at, updated_at
            ) VALUES ($1, $2, 'assistant', '', 'streaming', $3, $4, $5, NOW(), NOW())
            RETURNING id
            "#,
        )
        .bind(req.session_id)
        .bind(user_message.id)
        .bind(&provider.model)
        .bind(reserved_tokens)
        .bind(context_truncated)
        .fetch_one(&mut *tx)
        .await?;
        let title: String = question.chars().take(40).collect();
        sqlx::query(
            r#"
            UPDATE v2_ai_session SET
                title = CASE WHEN title = '新会话' THEN $2 ELSE title END,
                last_message_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(req.session_id)
        .bind(title)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;

        let prepared = PreparedChat {
            assistant_message_id: assistant_id,
            reserved_tokens,
            prompt_estimate,
            context_truncated,
            usage_date,
        };
        let (tx_event, rx_event) = mpsc::channel(32);
        let service = self.clone();
        let reasoning_effort = req.reasoning_effort;
        tokio::spawn(async move {
            run_chat(
                service,
                user_id,
                provider,
                api_key,
                prompt,
                reasoning_effort,
                prepared,
                tx_event,
                permit,
            )
            .await;
        });
        Ok(rx_event)
    }

    pub async fn reap_stale_streaming(&self, stale_secs: i64) -> AppResult<u64> {
        let mut tx = self.db.begin().await?;
        let reaped = reap_stale_streaming_tx(&mut tx, None, stale_secs.max(1)).await?;
        tx.commit().await?;
        Ok(reaped)
    }

    async fn touch_streaming_heartbeat(&self, assistant_message_id: i64) {
        let _ = sqlx::query(
            "UPDATE v2_ai_message SET updated_at = NOW() WHERE id = $1 AND status = 'streaming'",
        )
        .bind(assistant_message_id)
        .execute(&self.db)
        .await;
    }

    async fn finalize_chat(
        &self,
        user_id: i64,
        prepared: &PreparedChat,
        content: ChatContent<'_>,
        status: &str,
        error_code: Option<&str>,
        reported_usage: Option<AiUsage>,
    ) -> AppResult<FinalizedChat> {
        let reasoning_non_empty = content.reasoning.filter(|text| !text.is_empty());
        let (usage, estimated) = if let Some(usage) = reported_usage {
            (usage, false)
        } else {
            let content_tokens = if content.text.is_empty() {
                0
            } else {
                estimate_tokens(content.text)
            };
            let reasoning_tokens = reasoning_non_empty.map(estimate_tokens).unwrap_or(0);
            (
                AiUsage {
                    prompt_tokens: prepared.prompt_estimate,
                    completion_tokens: content_tokens.saturating_add(reasoning_tokens),
                },
                true,
            )
        };
        let mut tx = self.db.begin().await?;
        let finalized: Option<i64> = sqlx::query_scalar(
            r#"
            UPDATE v2_ai_message SET
                content = $2, reasoning_content = $3, status = $4, prompt_tokens = $5,
                completion_tokens = $6, usage_estimated = $7, error_code = $8, updated_at = NOW()
            WHERE id = $1 AND status = 'streaming'
            RETURNING reserved_tokens
            "#,
        )
        .bind(prepared.assistant_message_id)
        .bind(content.text)
        .bind(reasoning_non_empty)
        .bind(status)
        .bind(usage.prompt_tokens)
        .bind(usage.completion_tokens)
        .bind(estimated)
        .bind(error_code)
        .fetch_optional(&mut *tx)
        .await?;
        if finalized.is_none() {
            return Ok(FinalizedChat {
                usage,
                usage_estimated: estimated,
                context_truncated: prepared.context_truncated,
            });
        }
        settle_usage(
            &mut tx,
            &format!("user:{user_id}"),
            prepared.usage_date,
            prepared.reserved_tokens,
            usage.total(),
        )
        .await?;
        settle_usage(
            &mut tx,
            "global",
            prepared.usage_date,
            prepared.reserved_tokens,
            usage.total(),
        )
        .await?;
        tx.commit().await?;
        Ok(FinalizedChat {
            usage,
            usage_estimated: estimated,
            context_truncated: prepared.context_truncated,
        })
    }

    pub async fn cleanup_expired(&self) -> AppResult<u64> {
        let _ = self.reap_stale_streaming(STALE_STREAMING_GLOBAL_SECS).await?;
        let retention_days = self.get_settings().await?.retention_days;
        let mut deleted = 0_u64;
        for _ in 0..200 {
            let count = sqlx::query(
                r#"
                DELETE FROM v2_ai_session WHERE ctid IN (
                    SELECT ctid FROM v2_ai_session
                    WHERE last_message_at < NOW() - MAKE_INTERVAL(days => $1)
                    LIMIT 5000
                )
                "#,
            )
            .bind(retention_days)
            .execute(&self.db)
            .await?
            .rows_affected();
            deleted = deleted.saturating_add(count);
            if count < 5000 {
                break;
            }
        }
        sqlx::query("DELETE FROM v2_ai_rate_window WHERE window_start < NOW() - INTERVAL '2 days'")
            .execute(&self.db)
            .await?;
        let usage_retention_days = retention_days.max(90);
        sqlx::query(
            "DELETE FROM v2_ai_usage_daily WHERE usage_date < (CURRENT_DATE - MAKE_INTERVAL(days => $1))::date",
        )
        .bind(usage_retention_days)
        .execute(&self.db)
        .await?;
        Ok(deleted)
    }
}

async fn prompt_history_tx(
    tx: &mut Transaction<'_, Postgres>,
    session_id: Uuid,
) -> AppResult<Vec<AiPromptMessage>> {
    let rows = sqlx::query_as::<_, AiMessage>(
        r#"
        SELECT * FROM (
            SELECT * FROM v2_ai_message
            WHERE session_id = $1 AND status IN ('completed', 'interrupted')
            ORDER BY id DESC LIMIT 200
        ) recent ORDER BY id ASC
        "#,
    )
    .bind(session_id)
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .filter(|message| matches!(message.role.as_str(), "user" | "assistant"))
        .map(|message| AiPromptMessage::new(message.role, message.content))
        .collect())
}

async fn reap_stale_streaming_tx(
    tx: &mut Transaction<'_, Postgres>,
    session_id: Option<Uuid>,
    stale_secs: i64,
) -> AppResult<u64> {
    let stale_rows: Vec<(i64, i64, i64, NaiveDate)> = if let Some(sid) = session_id {
        sqlx::query_as(
            r#"
            SELECT m.id, s.user_id, m.reserved_tokens, (m.created_at AT TIME ZONE 'UTC')::date
            FROM v2_ai_message m
            JOIN v2_ai_session s ON s.id = m.session_id
            WHERE m.session_id = $1
              AND m.status = 'streaming'
              AND m.updated_at < NOW() - MAKE_INTERVAL(secs => $2)
            FOR UPDATE OF m SKIP LOCKED
            "#,
        )
        .bind(sid)
        .bind(stale_secs as f64)
        .fetch_all(&mut **tx)
        .await?
    } else {
        sqlx::query_as(
            r#"
            SELECT m.id, s.user_id, m.reserved_tokens, (m.created_at AT TIME ZONE 'UTC')::date
            FROM v2_ai_message m
            JOIN v2_ai_session s ON s.id = m.session_id
            WHERE m.status = 'streaming'
              AND m.updated_at < NOW() - MAKE_INTERVAL(secs => $1)
            LIMIT 500
            FOR UPDATE OF m SKIP LOCKED
            "#,
        )
        .bind(stale_secs as f64)
        .fetch_all(&mut **tx)
        .await?
    };

    let mut reaped = 0_u64;
    for (msg_id, user_id, reserved_tokens, usage_date) in stale_rows {
        let updated = sqlx::query(
            r#"
            UPDATE v2_ai_message
            SET status = 'failed', error_code = 'stream_abandoned', updated_at = NOW()
            WHERE id = $1 AND status = 'streaming'
            "#,
        )
        .bind(msg_id)
        .execute(&mut **tx)
        .await?;
        if updated.rows_affected() == 1 {
            settle_usage(tx, &format!("user:{user_id}"), usage_date, reserved_tokens, 0).await?;
            settle_usage(tx, "global", usage_date, reserved_tokens, 0).await?;
            reaped = reaped.saturating_add(1);
        }
    }
    Ok(reaped)
}

async fn reserve_usage(
    tx: &mut Transaction<'_, Postgres>,
    scope: &str,
    date: NaiveDate,
    token_quota: i64,
    request_quota: Option<i64>,
    reserve: i64,
) -> AppResult<()> {
    let reserved = sqlx::query_scalar::<_, i64>(
        r#"
        INSERT INTO v2_ai_usage_daily (scope, usage_date, request_count, reserved_tokens, used_tokens, updated_at)
        SELECT $1, $2, 1, $3, 0, NOW()
        WHERE $3 <= $4 AND ($5::BIGINT IS NULL OR 1 <= $5)
        ON CONFLICT (scope, usage_date) DO UPDATE SET
            request_count = v2_ai_usage_daily.request_count + 1,
            reserved_tokens = v2_ai_usage_daily.reserved_tokens + $3,
            updated_at = NOW()
        WHERE v2_ai_usage_daily.used_tokens + v2_ai_usage_daily.reserved_tokens + $3 <= $4
          AND ($5::BIGINT IS NULL OR v2_ai_usage_daily.request_count + 1 <= $5)
        RETURNING reserved_tokens
        "#,
    )
    .bind(scope)
    .bind(date)
    .bind(reserve)
    .bind(token_quota)
    .bind(request_quota)
    .fetch_optional(&mut **tx)
    .await?;
    if reserved.is_none() {
        if let Some(limit) = request_quota {
            let current_requests: i64 = sqlx::query_scalar(
                "SELECT COALESCE((SELECT request_count FROM v2_ai_usage_daily WHERE scope = $1 AND usage_date = $2), 0)",
            )
            .bind(scope)
            .bind(date)
            .fetch_one(&mut **tx)
            .await?;
            if current_requests >= limit {
                return Err(AppError::TooManyRequests(
                    "今日 AI 可用次数已用完，请明天再试".into(),
                ));
            }
        }
        return Err(AppError::TooManyRequests(
            "今日 AI Token 额度已用完或不足本次所需".into(),
        ));
    }
    Ok(())
}

async fn settle_usage(
    tx: &mut Transaction<'_, Postgres>,
    scope: &str,
    date: NaiveDate,
    reserved: i64,
    actual: i64,
) -> AppResult<()> {
    sqlx::query(
        r#"
        UPDATE v2_ai_usage_daily SET
            reserved_tokens = GREATEST(0, reserved_tokens - $3),
            used_tokens = used_tokens + $4,
            updated_at = NOW()
        WHERE scope = $1 AND usage_date = $2
        "#,
    )
    .bind(scope)
    .bind(date)
    .bind(reserved)
    .bind(actual.max(0))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn replay_message(message: AiMessage) -> AppResult<mpsc::Receiver<AiStreamEvent>> {
    let (tx, rx) = mpsc::channel(4);
    if message.status == "failed" {
        tx.try_send(AiStreamEvent::Error {
            message_id: Some(message.id),
            code: message
                .error_code
                .unwrap_or_else(|| "previous_failure".into()),
            message: "此前请求失败，请重新发送".into(),
        })
        .map_err(|err| AppError::Internal(anyhow::anyhow!(err)))?;
        return Ok(rx);
    }
    let usage = AiUsage {
        prompt_tokens: message.prompt_tokens.unwrap_or(0),
        completion_tokens: message.completion_tokens.unwrap_or(0),
    };
    if let Some(reasoning) = message
        .reasoning_content
        .filter(|text| !text.is_empty())
    {
        tx.try_send(AiStreamEvent::Thinking {
            message_id: message.id,
            content: reasoning,
        })
        .map_err(|err| AppError::Internal(anyhow::anyhow!(err)))?;
    }
    if !message.content.is_empty() {
        tx.try_send(AiStreamEvent::Delta {
            message_id: message.id,
            content: message.content,
        })
        .map_err(|err| AppError::Internal(anyhow::anyhow!(err)))?;
    }
    tx.try_send(AiStreamEvent::Done {
        message_id: message.id,
        usage,
        usage_estimated: message.usage_estimated,
        context_truncated: message.context_truncated,
    })
    .map_err(|err| AppError::Internal(anyhow::anyhow!(err)))?;
    Ok(rx)
}

#[allow(clippy::too_many_arguments)]
async fn run_chat(
    service: AiService,
    user_id: i64,
    provider: AiProvider,
    api_key: String,
    prompt: Vec<AiPromptMessage>,
    reasoning_effort: Option<AiReasoningEffort>,
    prepared: PreparedChat,
    tx: mpsc::Sender<AiStreamEvent>,
    _permit: OwnedSemaphorePermit,
) {
    let mut upstream = match super::openai::stream_chat(
        &service.http,
        provider,
        api_key,
        prompt,
        reasoning_effort,
    )
    .await
    {
        Ok(stream) => stream,
        Err(error) => {
            finish_error(
                &service,
                user_id,
                &prepared,
                String::new(),
                None,
                &error,
                &tx,
            )
            .await;
            return;
        }
    };
    let mut content = String::new();
    let mut thinking = String::new();
    let mut usage = None;
    let mut heartbeat = tokio::time::interval(Duration::from_secs(STREAM_HEARTBEAT_INTERVAL_SECS));
    heartbeat.tick().await;
    loop {
        tokio::select! {
            biased;
            _ = tx.closed() => {
                let _ = service.finalize_chat(
                    user_id,
                    &prepared,
                    ChatContent { text: &content, reasoning: Some(thinking.as_str()) },
                    "interrupted",
                    Some("client_disconnected"),
                    usage,
                ).await;
                return;
            }
            _ = heartbeat.tick() => {
                service.touch_streaming_heartbeat(prepared.assistant_message_id).await;
            }
            event = upstream.recv() => {
                match event {
                    Some(Ok(AiUpstreamEvent::Thinking(chunk))) => {
                        if thinking.len().saturating_add(chunk.len()) <= MAX_ASSISTANT_CONTENT_BYTES {
                            thinking.push_str(&chunk);
                            if tx.send(AiStreamEvent::Thinking {
                                message_id: prepared.assistant_message_id,
                                content: chunk,
                            }).await.is_err() {
                                let _ = service.finalize_chat(
                                    user_id,
                                    &prepared,
                                    ChatContent { text: &content, reasoning: Some(thinking.as_str()) },
                                    "interrupted",
                                    Some("client_disconnected"),
                                    usage,
                                ).await;
                                return;
                            }
                        }
                    }
                    Some(Ok(AiUpstreamEvent::Delta(delta))) => {
                        if content.len().saturating_add(delta.len()) > MAX_ASSISTANT_CONTENT_BYTES {
                            let error = AppError::business(502, 50220, "AI 回答内容过长，已中止生成");
                            finish_error(&service, user_id, &prepared, content, Some(&thinking), &error, &tx).await;
                            return;
                        }
                        content.push_str(&delta);
                        if tx.send(AiStreamEvent::Delta {
                            message_id: prepared.assistant_message_id,
                            content: delta,
                        }).await.is_err() {
                            let _ = service.finalize_chat(
                                user_id,
                                &prepared,
                                ChatContent { text: &content, reasoning: Some(thinking.as_str()) },
                                "interrupted",
                                Some("client_disconnected"),
                                usage,
                            ).await;
                            return;
                        }
                    }
                    Some(Ok(AiUpstreamEvent::Usage(reported))) => usage = Some(reported),
                    Some(Ok(AiUpstreamEvent::Done)) => {
                        if content.is_empty() {
                            let error = AppError::business(502, 50218, "AI 供应商返回了空内容");
                            finish_error(&service, user_id, &prepared, content, Some(&thinking), &error, &tx).await;
                            return;
                        }
                        match service.finalize_chat(
                            user_id, &prepared, ChatContent { text: &content, reasoning: Some(thinking.as_str()) }, "completed", None, usage,
                        ).await {
                            Ok(done) => {
                                let _ = tx.send(AiStreamEvent::Done {
                                    message_id: prepared.assistant_message_id,
                                    usage: done.usage,
                                    usage_estimated: done.usage_estimated,
                                    context_truncated: done.context_truncated,
                                }).await;
                            }
                            Err(error) => {
                                tracing::error!(message_id = prepared.assistant_message_id, error = %error, "Failed to finalize AI chat");
                                let _ = tx.send(AiStreamEvent::Error {
                                    message_id: Some(prepared.assistant_message_id),
                                    code: "persist_failed".into(),
                                    message: "回答已完成，但保存失败，请刷新后重试".into(),
                                }).await;
                            }
                        }
                        return;
                    }
                    Some(Err(error)) => {
                        finish_error(&service, user_id, &prepared, content, Some(&thinking), &error, &tx).await;
                        return;
                    }
                    None => {
                        finish_error(
                            &service,
                            user_id,
                            &prepared,
                            content,
                            Some(&thinking),
                            &AppError::business(502, 50219, "AI 流式响应意外结束"),
                            &tx,
                        ).await;
                        return;
                    }
                }
            }
        }
    }
}

async fn finish_error(
    service: &AiService,
    user_id: i64,
    prepared: &PreparedChat,
    content: String,
    reasoning_content: Option<&str>,
    error: &AppError,
    tx: &mpsc::Sender<AiStreamEvent>,
) {
    let code = match error {
        AppError::TooManyRequests(_) => "upstream_rate_limited".into(),
        AppError::Business { code, .. } => format!("upstream_{code}"),
        _ => "upstream_failed".into(),
    };
    if let Err(finalize_error) = service
        .finalize_chat(
            user_id,
            prepared,
            ChatContent { text: &content, reasoning: reasoning_content },
            "failed",
            Some(&code),
            None,
        )
        .await
    {
        tracing::error!(message_id = prepared.assistant_message_id, error = %finalize_error, "Failed to finalize failed AI chat");
    }
    let _ = tx
        .send(AiStreamEvent::Error {
            message_id: Some(prepared.assistant_message_id),
            code,
            message: error.client_message().to_string(),
        })
        .await;
}
