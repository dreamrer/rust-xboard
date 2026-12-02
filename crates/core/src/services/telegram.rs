use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use chrono::Utc;
use dashmap::DashMap;
use md5::{Digest, Md5};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use tracing::{error, info, warn};
use utoipa::ToSchema;

use crate::crypto::constant_time_eq_str;
use crate::db::pg_kv_set_nx;
use crate::error::{AppError, AppResult};
use crate::models::{Order, Payment, Plan, Ticket, User};
use crate::redis_pool::RuntimeRedisCache;
use crate::security::validate_public_http_url;
use crate::services::random_hex_32;
use crate::settings::SettingService;

static TICKET_REPLY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(📮.*?工单提醒.*?#?|工单ID: ?)(\d+)").expect("valid ticket reply regex")
});

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Decoupled ticket reply callback for Telegram reply-to-message ticket workflow.
pub trait TelegramTicketReplier: Send + Sync {
    fn reply_ticket<'a>(
        &'a self,
        ticket_id: i64,
        message: &'a str,
        admin_user_id: i64,
    ) -> BoxFuture<'a, AppResult<()>>;
}

/// Escapes legacy Telegram Markdown special characters (`Helper::escapeMarkdown`).
pub fn escape_markdown(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        if matches!(ch, '_' | '*' | '[' | ']' | '`' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Formats bytes to GB with 2 decimal places using exact integer math.
pub fn bytes_to_gb_string(bytes: i64) -> String {
    let neg = bytes < 0;
    let abs = bytes.unsigned_abs();
    const GB: u128 = 1_073_741_824;
    let hundredths = (u128::from(abs) * 100 + GB / 2) / GB;
    let whole = hundredths / 100;
    let frac = hundredths % 100;
    if neg {
        format!("-{whole}.{frac:02}")
    } else {
        format!("{whole}.{frac:02}")
    }
}

/// Formats cents (`i64`) to yuan string (`1234 -> "12.34"`, `1000 -> "10.00"`).
pub fn cents_to_yuan_string(cents: i64) -> String {
    let neg = cents < 0;
    let abs = cents.unsigned_abs();
    let whole = abs / 100;
    let frac = abs % 100;
    if neg {
        format!("-{whole}.{frac:02}")
    } else {
        format!("{whole}.{frac:02}")
    }
}

/// Extracts subscription token from either `?token=<tok>` or the final path segment (`Plugin::extractTokenFromUrl`).
pub fn extract_subscribe_token_from_url(raw_url: &str) -> Option<String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(parsed) = url::Url::parse(trimmed) {
        for (k, v) in parsed.query_pairs() {
            if k == "token" && !v.trim().is_empty() {
                return Some(v.into_owned());
            }
        }
        if let Some(last) = parsed
            .path_segments()
            .and_then(|mut segs| segs.rfind(|s| !s.is_empty()))
        {
            return Some(last.to_string());
        }
    }
    // Fallback: relative path or bare token
    if let Some((_, query)) = trimmed.split_once('?') {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=')
                && k == "token"
                && !v.trim().is_empty()
            {
                return Some(v.trim().to_string());
            }
        }
    }
    let last = trimmed.trim_end_matches('/').rsplit('/').next()?.trim();
    if last.is_empty() {
        None
    } else {
        Some(last.to_string())
    }
}

/// Default Telegram Bot command list (`plugins-core/Telegram/Plugin.php`).
pub fn default_bot_commands() -> Vec<TelegramBotCommand> {
    vec![
        TelegramBotCommand {
            command: "/start".to_string(),
            description: "开始使用".to_string(),
        },
        TelegramBotCommand {
            command: "/bind".to_string(),
            description: "绑定账号".to_string(),
        },
        TelegramBotCommand {
            command: "/traffic".to_string(),
            description: "查看流量".to_string(),
        },
        TelegramBotCommand {
            command: "/getlatesturl".to_string(),
            description: "获取订阅链接".to_string(),
        },
        TelegramBotCommand {
            command: "/unbind".to_string(),
            description: "解绑账号".to_string(),
        },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TelegramBotCommand {
    pub command: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TelegramWebhookQuery {
    pub access_token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SetTelegramWebhookResult {
    pub success: bool,
    pub webhook_url: String,
    pub webhook_base_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelegramBotInfo {
    pub id: i64,
    pub username: String,
    pub first_name: Option<String>,
}

/// Incoming Telegram Update JSON payload (`POST /api/v1/guest/telegram/webhook`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct TelegramWebhookUpdate {
    pub update_id: Option<i64>,
    pub message: Option<Value>,
    pub chat_join_request: Option<Value>,
}

// =============================================================================
// Transport & Store Abstractions
// =============================================================================

pub trait TelegramTransport: Send + Sync {
    fn get_me<'a>(&'a self, bot_token: &'a str) -> BoxFuture<'a, AppResult<TelegramBotInfo>>;

    fn set_webhook<'a>(
        &'a self,
        bot_token: &'a str,
        webhook_url: &'a str,
    ) -> BoxFuture<'a, AppResult<()>>;

    fn set_webhook_with_secret<'a>(
        &'a self,
        bot_token: &'a str,
        webhook_url: &'a str,
        _secret_token: Option<&'a str>,
    ) -> BoxFuture<'a, AppResult<()>> {
        self.set_webhook(bot_token, webhook_url)
    }

    fn set_my_commands<'a>(
        &'a self,
        bot_token: &'a str,
        commands: &'a [TelegramBotCommand],
    ) -> BoxFuture<'a, AppResult<()>>;

    fn send_message<'a>(
        &'a self,
        bot_token: &'a str,
        chat_id: i64,
        text: &'a str,
        parse_mode: Option<&'a str>,
    ) -> BoxFuture<'a, AppResult<()>>;

    fn approve_chat_join_request<'a>(
        &'a self,
        bot_token: &'a str,
        chat_id: i64,
        user_id: i64,
    ) -> BoxFuture<'a, AppResult<()>>;

    fn decline_chat_join_request<'a>(
        &'a self,
        bot_token: &'a str,
        chat_id: i64,
        user_id: i64,
    ) -> BoxFuture<'a, AppResult<()>>;
}

/// Production Telegram Bot API client reusing a single pooled `reqwest::Client` (`rustls`).
#[derive(Clone)]
pub struct ReqwestTelegramTransport {
    client: reqwest::Client,
}

impl ReqwestTelegramTransport {
    pub fn new(client: reqwest::Client) -> Self {
        Self { client }
    }

    pub fn with_default_client() -> AppResult<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|err| {
                AppError::Internal(anyhow::anyhow!("Failed to build Telegram HTTP client: {err}"))
            })?;
        Ok(Self { client })
    }

    async fn call_api(
        &self,
        bot_token: &str,
        method: &str,
        body: Value,
    ) -> AppResult<Value> {
        if bot_token.trim().is_empty() {
            return Err(AppError::validation("Telegram Bot Token 未配置"));
        }
        let url = format!("https://api.telegram.org/bot{}/{method}", bot_token.trim());
        // M10: Never interpolate `err` directly because `reqwest::Error` embeds the URL containing `bot_token`!
        let resp = self
            .client
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|_| AppError::business(502, 502, "Telegram API 请求失败"))?;

        let status = resp.status();
        let data: Value = resp
            .json()
            .await
            .map_err(|_| AppError::business(502, 502, "无效的 Telegram 响应"))?;

        if !status.is_success() || !data.get("ok").and_then(Value::as_bool).unwrap_or(false) {
            let desc = data
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("未知错误");
            return Err(AppError::business(
                400,
                400,
                format!("Telegram API 错误: {desc}"),
            ));
        }

        Ok(data)
    }
}

impl TelegramTransport for ReqwestTelegramTransport {
    fn get_me<'a>(&'a self, bot_token: &'a str) -> BoxFuture<'a, AppResult<TelegramBotInfo>> {
        Box::pin(async move {
            let data = self.call_api(bot_token, "getMe", json!({})).await?;
            let result = data.get("result").cloned().unwrap_or(Value::Null);
            let id = result.get("id").and_then(Value::as_i64).unwrap_or(0);
            let username = result
                .get("username")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let first_name = result
                .get("first_name")
                .and_then(Value::as_str)
                .map(str::to_string);
            Ok(TelegramBotInfo {
                id,
                username,
                first_name,
            })
        })
    }

    fn set_webhook<'a>(
        &'a self,
        bot_token: &'a str,
        webhook_url: &'a str,
    ) -> BoxFuture<'a, AppResult<()>> {
        self.set_webhook_with_secret(bot_token, webhook_url, None)
    }

    fn set_webhook_with_secret<'a>(
        &'a self,
        bot_token: &'a str,
        webhook_url: &'a str,
        secret_token: Option<&'a str>,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async move {
            let mut payload = json!({ "url": webhook_url });
            if let Some(sec) = secret_token.filter(|s| !s.is_empty())
                && let Some(map) = payload.as_object_mut()
            {
                map.insert("secret_token".to_string(), Value::String(sec.to_string()));
            }
            self.call_api(bot_token, "setWebhook", payload).await?;
            Ok(())
        })
    }

    fn set_my_commands<'a>(
        &'a self,
        bot_token: &'a str,
        commands: &'a [TelegramBotCommand],
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async move {
            self.call_api(
                bot_token,
                "setMyCommands",
                json!({
                    "commands": commands,
                    "scope": { "type": "default" }
                }),
            )
            .await?;
            Ok(())
        })
    }

    fn send_message<'a>(
        &'a self,
        bot_token: &'a str,
        chat_id: i64,
        text: &'a str,
        parse_mode: Option<&'a str>,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async move {
            let mut body = json!({
                "chat_id": chat_id,
                "text": text,
            });
            if let Some(mode) = parse_mode
                && !mode.is_empty()
                && let Some(map) = body.as_object_mut()
            {
                map.insert("parse_mode".to_string(), Value::String(mode.to_string()));
            }
            self.call_api(bot_token, "sendMessage", body).await?;
            Ok(())
        })
    }

    fn approve_chat_join_request<'a>(
        &'a self,
        bot_token: &'a str,
        chat_id: i64,
        user_id: i64,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async move {
            self.call_api(
                bot_token,
                "approveChatJoinRequest",
                json!({ "chat_id": chat_id, "user_id": user_id }),
            )
            .await?;
            Ok(())
        })
    }

    fn decline_chat_join_request<'a>(
        &'a self,
        bot_token: &'a str,
        chat_id: i64,
        user_id: i64,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async move {
            self.call_api(
                bot_token,
                "declineChatJoinRequest",
                json!({ "chat_id": chat_id, "user_id": user_id }),
            )
            .await?;
            Ok(())
        })
    }
}

pub trait TelegramStore: Send + Sync {
    fn find_user_by_telegram_id(&self, telegram_id: i64) -> BoxFuture<'_, AppResult<Option<User>>>;
    fn find_user_by_token(&self, token: &str) -> BoxFuture<'_, AppResult<Option<User>>>;
    fn set_user_telegram_id(
        &self,
        user_id: i64,
        telegram_id: Option<i64>,
    ) -> BoxFuture<'_, AppResult<()>>;
    fn list_admin_telegram_ids(&self, include_staff: bool) -> BoxFuture<'_, AppResult<Vec<i64>>>;
    fn find_plan_by_id(&self, plan_id: i64) -> BoxFuture<'_, AppResult<Option<Plan>>>;
    fn load_plugin_config(&self, code: &str) -> BoxFuture<'_, AppResult<Option<Value>>>;
    /// Atomically claims a Telegram `update_id` in shared distributed storage (Redis `SET NX EX`).
    /// Returns `Ok(Some(true))` if claimed for the first time, `Ok(Some(false))` if duplicate,
    /// or `Ok(None)` when no shared cache is configured (falling back to process-local `DashMap`).
    fn claim_update_id(
        &self,
        _update_id: i64,
        _ttl_secs: u64,
    ) -> BoxFuture<'_, AppResult<Option<bool>>> {
        Box::pin(async { Ok(None) })
    }
}

pub struct PgTelegramStore {
    db: PgPool,
}

impl PgTelegramStore {
    pub fn new(db: PgPool) -> Self {
        Self { db }
    }

    pub fn with_redis(db: PgPool, _redis: RuntimeRedisCache) -> Self {
        Self { db }
    }
}

impl TelegramStore for PgTelegramStore {
    fn find_user_by_telegram_id(&self, telegram_id: i64) -> BoxFuture<'_, AppResult<Option<User>>> {
        Box::pin(async move {
            let row: Option<User> = sqlx::query_as(
                "SELECT * FROM v2_user WHERE telegram_id = $1 ORDER BY id ASC LIMIT 1",
            )
            .bind(telegram_id)
            .fetch_optional(&self.db)
            .await?;
            Ok(row)
        })
    }

    fn find_user_by_token(&self, token: &str) -> BoxFuture<'_, AppResult<Option<User>>> {
        let tok = token.to_string();
        Box::pin(async move {
            let row: Option<User> = sqlx::query_as("SELECT * FROM v2_user WHERE token = $1")
                .bind(&tok)
                .fetch_optional(&self.db)
                .await?;
            Ok(row)
        })
    }

    fn set_user_telegram_id(
        &self,
        user_id: i64,
        telegram_id: Option<i64>,
    ) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            match telegram_id {
                Some(tid) => {
                    let res = sqlx::query(
                        "UPDATE v2_user SET telegram_id = $1, updated_at = NOW() WHERE id = $2 AND telegram_id IS NULL",
                    )
                    .bind(tid)
                    .bind(user_id)
                    .execute(&self.db)
                    .await;
                    match res {
                        Ok(done) if done.rows_affected() == 1 => Ok(()),
                        Ok(_) => Err(AppError::business(
                            409,
                            409,
                            "该账号已经绑定了Telegram账号",
                        )),
                        Err(sqlx::Error::Database(db_err))
                            if db_err.code().as_deref() == Some("23505") =>
                        {
                            Err(AppError::business(
                                409,
                                409,
                                "当前Telegram账号已绑定其他账号，请先解绑",
                            ))
                        }
                        Err(other) => Err(AppError::Database(other)),
                    }
                }
                None => {
                    sqlx::query(
                        "UPDATE v2_user SET telegram_id = NULL, updated_at = NOW() WHERE id = $1",
                    )
                    .bind(user_id)
                    .execute(&self.db)
                    .await?;
                    Ok(())
                }
            }
        })
    }

    fn list_admin_telegram_ids(&self, include_staff: bool) -> BoxFuture<'_, AppResult<Vec<i64>>> {
        Box::pin(async move {
            let sql = if include_staff {
                "SELECT telegram_id FROM v2_user WHERE telegram_id IS NOT NULL AND (is_admin = TRUE OR is_staff = TRUE)"
            } else {
                "SELECT telegram_id FROM v2_user WHERE telegram_id IS NOT NULL AND is_admin = TRUE"
            };
            let ids: Vec<i64> = sqlx::query_scalar(sql).fetch_all(&self.db).await?;
            Ok(ids)
        })
    }

    fn find_plan_by_id(&self, plan_id: i64) -> BoxFuture<'_, AppResult<Option<Plan>>> {
        Box::pin(async move {
            let row: Option<Plan> = sqlx::query_as("SELECT * FROM v2_plan WHERE id = $1")
                .bind(plan_id)
                .fetch_optional(&self.db)
                .await?;
            Ok(row)
        })
    }

    fn load_plugin_config(&self, code: &str) -> BoxFuture<'_, AppResult<Option<Value>>> {
        let code_owned = code.to_string();
        Box::pin(async move {
            let cfg: Option<Option<sqlx::types::Json<Value>>> =
                sqlx::query_scalar("SELECT config FROM v2_plugins WHERE code = $1")
                    .bind(&code_owned)
                    .fetch_optional(&self.db)
                    .await?;
            Ok(cfg.flatten().map(|j| j.0))
        })
    }

    fn claim_update_id(
        &self,
        update_id: i64,
        ttl_secs: u64,
    ) -> BoxFuture<'_, AppResult<Option<bool>>> {
        Box::pin(async move {
            let key = format!("tg:webhook:update:{update_id}");
            match pg_kv_set_nx(&self.db, &key, "1", ttl_secs).await {
                Ok(claimed) => Ok(Some(claimed)),
                Err(err) => {
                    warn!(update_id, error = %err, "PostgreSQL Telegram update dedup failed, falling back to local map");
                    Ok(None)
                }
            }
        })
    }
}

// =============================================================================
// TelegramService (Bot API + Webhook Command Engine + Admin Notifications)
// =============================================================================

#[derive(Clone)]
pub struct TelegramService {
    store: Arc<dyn TelegramStore>,
    transport: Arc<dyn TelegramTransport>,
    settings: SettingService,
    tickets: Option<Arc<dyn TelegramTicketReplier>>,
    seen_updates: Arc<DashMap<i64, i64>>,
}

impl TelegramService {
    pub fn new(
        store: Arc<dyn TelegramStore>,
        transport: Arc<dyn TelegramTransport>,
        settings: SettingService,
        tickets: Option<Arc<dyn TelegramTicketReplier>>,
    ) -> Self {
        Self {
            store,
            transport,
            settings,
            tickets,
            seen_updates: Arc::new(DashMap::new()),
        }
    }

    pub fn from_pg(
        db: PgPool,
        settings: SettingService,
        tickets: Option<Arc<dyn TelegramTicketReplier>>,
    ) -> AppResult<Self> {
        let transport = Arc::new(ReqwestTelegramTransport::with_default_client()?);
        Ok(Self::new(
            Arc::new(PgTelegramStore::new(db)),
            transport,
            settings,
            tickets,
        ))
    }

    pub fn from_pg_redis(
        db: PgPool,
        redis: RuntimeRedisCache,
        settings: SettingService,
        tickets: Option<Arc<dyn TelegramTicketReplier>>,
    ) -> AppResult<Self> {
        let transport = Arc::new(ReqwestTelegramTransport::with_default_client()?);
        Ok(Self::new(
            Arc::new(PgTelegramStore::with_redis(db, redis)),
            transport,
            settings,
            tickets,
        ))
    }

    async fn resolve_bot_token(&self, override_token: Option<&str>) -> AppResult<String> {
        if let Some(tok) = override_token.map(str::trim).filter(|s| !s.is_empty()) {
            return Ok(tok.to_string());
        }
        let configured = self
            .settings
            .get_string("telegram_bot_token", "")
            .await?;
        if configured.trim().is_empty() {
            return Err(AppError::validation("Telegram Bot Token 未配置"));
        }
        Ok(configured.trim().to_string())
    }

    /// Configures webhook + bot commands (`POST /config/setTelegramWebhook`).
    pub async fn set_webhook(
        &self,
        override_token: Option<&str>,
    ) -> AppResult<SetTelegramWebhookResult> {
        let custom_url = self
            .settings
            .get_string("telegram_webhook_url", "")
            .await?;
        let app_url = self.settings.get_string("app_url", "").await?;
        let base_url = if !custom_url.trim().is_empty() {
            Some(custom_url.trim().trim_end_matches('/').to_string())
        } else if !app_url.trim().is_empty() {
            Some(app_url.trim().trim_end_matches('/').to_string())
        } else {
            None
        };

        let Some(base) = base_url.clone() else {
            return Err(AppError::validation("Telegram Webhook地址未配置"));
        };
        let _ = validate_public_http_url(&base, false)?;

        let hook_base = if base.contains("/api/v1/guest/telegram/webhook") {
            base.clone()
        } else {
            format!("{base}/api/v1/guest/telegram/webhook")
        };

        let bot_token = self.resolve_bot_token(override_token).await?;
        let access_token = hex::encode(Md5::digest(bot_token.as_bytes()));
        let webhook_url = format!("{hook_base}?access_token={access_token}");

        // M9: Persist & register a 256-bit `X-Telegram-Bot-Api-Secret-Token` with Telegram `setWebhook`
        let existing_secret = self
            .settings
            .get_string("telegram_webhook_secret", "")
            .await?;
        let secret_token = if existing_secret.trim().len() >= 32 {
            existing_secret.trim().to_string()
        } else {
            let generated = format!("{}{}", random_hex_32(), random_hex_32());
            let _ = self
                .settings
                .set("telegram_webhook_secret", json!(&generated))
                .await;
            generated
        };

        let _ = self.transport.get_me(&bot_token).await?;
        self.transport
            .set_webhook_with_secret(&bot_token, &webhook_url, Some(&secret_token))
            .await?;
        let commands = default_bot_commands();
        if let Err(err) = self.transport.set_my_commands(&bot_token, &commands).await {
            warn!(error = %err, "Failed to register Telegram bot commands");
        }

        Ok(SetTelegramWebhookResult {
            success: true,
            webhook_url,
            webhook_base_url: base_url,
        })
    }

    pub async fn send_message(
        &self,
        chat_id: i64,
        text: &str,
        parse_mode: Option<&str>,
    ) -> AppResult<()> {
        let token = self.resolve_bot_token(None).await?;
        self.transport
            .send_message(&token, chat_id, text, parse_mode)
            .await
    }

    pub async fn send_message_with_admin(&self, text: &str, include_staff: bool) -> AppResult<usize> {
        let Ok(token) = self.resolve_bot_token(None).await else {
            return Ok(0);
        };
        let ids = self.store.list_admin_telegram_ids(include_staff).await?;
        let mut sent = 0usize;
        for chat_id in ids {
            match self
                .transport
                .send_message(&token, chat_id, text, Some("markdown"))
                .await
            {
                Ok(()) => sent += 1,
                Err(err) => {
                    warn!(chat_id, error = %err, "Failed to deliver admin Telegram message");
                }
            }
        }
        Ok(sent)
    }

    /// Payment success notification (`plugins-core/Telegram/Plugin.php::sendPaymentNotify`).
    pub async fn send_payment_notify(&self, order: &Order, payment: &Payment) -> AppResult<()> {
        if !self.plugin_bool("enable_payment_notify", true).await {
            return Ok(());
        }
        let message = format!(
            "💰成功收款{}元\n———————————————\n支付接口：{}\n支付渠道：{}\n本站订单：`{}`",
            cents_to_yuan_string(order.total_amount),
            escape_markdown(&payment.payment),
            escape_markdown(&payment.name),
            order.trade_no
        );
        let _ = self.send_message_with_admin(&message, true).await?;
        Ok(())
    }

    /// Ticket creation / user reply notification (`Plugin::sendTicketNotify`).
    pub async fn send_ticket_notify(
        &self,
        ticket: &Ticket,
        user: &User,
        latest_message: &str,
    ) -> AppResult<()> {
        if !self.plugin_bool("enable_ticket_notify", true).await {
            return Ok(());
        }
        let plan = match user.plan_id {
            Some(pid) => self.store.find_plan_by_id(pid).await.ok().flatten(),
            None => None,
        };
        let remaining = bytes_to_gb_string(user.remaining_traffic());
        let total = bytes_to_gb_string(user.transfer_enable);
        let u_gb = bytes_to_gb_string(user.u);
        let d_gb = bytes_to_gb_string(user.d);
        let exp = user
            .expired_at
            .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_else(|| "长期有效".to_string());

        let mut msg = format!(
            "📮 *工单提醒* #{}\n━━━━━━━━━━━━━━━━━━━━\n📧 邮箱: `{}`\n",
            ticket.id, user.email
        );
        if let Some(p) = plan {
            msg.push_str(&format!(
                "📦 套餐: `{}`\n📊 流量: `{}G / {}G` (剩余/总计)\n⬆️⬇️ 已用: `{}G / {}G`\n⏰ 到期: `{}`\n",
                escape_markdown(&p.name),
                remaining,
                total,
                u_gb,
                d_gb,
                exp
            ));
        } else {
            msg.push_str("📦 套餐: `未订购任何套餐`\n");
        }
        msg.push_str(&format!(
            "💰 余额: `{}元`\n💸 佣金: `{}元`\n━━━━━━━━━━━━━━━━━━━━\n📝 *主题*: `{}`\n💬 *内容*: `{}`",
            cents_to_yuan_string(user.balance),
            cents_to_yuan_string(user.commission_balance),
            escape_markdown(&ticket.subject),
            escape_markdown(latest_message),
        ));
        let _ = self.send_message_with_admin(&msg, true).await?;
        Ok(())
    }

    /// Sends node offline alert to administrators (`CheckServer`).
    pub async fn send_node_offline_notify(&self, name: &str, host: &str) -> AppResult<usize> {
        let msg = format!(
            "节点掉线通知\r\n----\r\n节点名称：{}\r\n节点地址：{}\r\n",
            escape_markdown(name),
            escape_markdown(host)
        );
        self.send_message_with_admin(&msg, false).await
    }

    /// Processes incoming Telegram Bot Webhook updates (`POST /api/v1/guest/telegram/webhook`).
    pub async fn handle_webhook(
        &self,
        access_token: Option<&str>,
        update: &TelegramWebhookUpdate,
    ) -> AppResult<()> {
        self.handle_webhook_verified(access_token, None, update).await
    }

    /// Processes incoming Telegram Bot Webhook updates verifying both `access_token` and
    /// `X-Telegram-Bot-Api-Secret-Token` (when configured, `M9`) plus `update_id` replay deduplication.
    pub async fn handle_webhook_verified(
        &self,
        access_token: Option<&str>,
        secret_header: Option<&str>,
        update: &TelegramWebhookUpdate,
    ) -> AppResult<()> {
        let bot_token = self.resolve_bot_token(None).await.map_err(|_| {
            AppError::Unauthorized("access_token is error".to_string())
        })?;
        let expected = hex::encode(Md5::digest(bot_token.as_bytes()));
        let provided = access_token.unwrap_or("");
        if !constant_time_eq_str(provided, &expected) {
            return Err(AppError::Unauthorized("access_token is error".to_string()));
        }

        let configured_secret = self
            .settings
            .get_string("telegram_webhook_secret", "")
            .await
            .unwrap_or_default();
        if !configured_secret.trim().is_empty() {
            let hdr = secret_header.unwrap_or("");
            if !constant_time_eq_str(hdr, configured_secret.trim()) {
                return Err(AppError::Unauthorized(
                    "invalid telegram webhook secret token".to_string(),
                ));
            }
        }

        // Deduplicate `update_id` across instances via Redis `SET NX EX 600` (with local DashMap fallback, `M9` / `Extra #13`)
        if let Some(uid) = update.update_id {
            match self.store.claim_update_id(uid, 600).await? {
                Some(true) => {}
                Some(false) => return Ok(()),
                None => {
                    let now_ts = Utc::now().timestamp();
                    if self.seen_updates.len() > 4096 {
                        self.seen_updates.retain(|_, ts| now_ts - *ts <= 600);
                    }
                    if let Some(prev_ts) = self.seen_updates.insert(uid, now_ts)
                        && now_ts - prev_ts <= 600
                    {
                        return Ok(());
                    }
                }
            }
        }

        if let Some(ref join_req) = update.chat_join_request {
            self.handle_chat_join_request(&bot_token, join_req).await;
        }

        if let Some(ref message) = update.message {
            self.handle_incoming_message(&bot_token, message).await;
        }

        Ok(())
    }

    async fn handle_chat_join_request(&self, bot_token: &str, join_req: &Value) {
        let Some(chat_id) = join_req.pointer("/chat/id").and_then(Value::as_i64) else {
            return;
        };
        let Some(user_id) = join_req.pointer("/from/id").and_then(Value::as_i64) else {
            return;
        };

        let now = Utc::now();
        let approve = match self.store.find_user_by_telegram_id(user_id).await {
            Ok(Some(user)) => user.is_available(now),
            _ => false,
        };

        let res = if approve {
            self.transport
                .approve_chat_join_request(bot_token, chat_id, user_id)
                .await
        } else {
            self.transport
                .decline_chat_join_request(bot_token, chat_id, user_id)
                .await
        };
        if let Err(err) = res {
            warn!(chat_id, user_id, approve, error = %err, "Failed to respond to Telegram chat_join_request");
        }
    }

    async fn handle_incoming_message(&self, bot_token: &str, message: &Value) {
        let Some(text) = message.get("text").and_then(Value::as_str) else {
            return;
        };
        let Some(chat_id) = message.pointer("/chat/id").and_then(Value::as_i64) else {
            return;
        };
        let is_private = message
            .pointer("/chat/type")
            .and_then(Value::as_str)
            .is_some_and(|t| t == "private");

        // Reply-to-message ticket reply branch
        if let Some(reply_text) = message
            .pointer("/reply_to_message/text")
            .and_then(Value::as_str)
        {
            if is_private {
                self.handle_reply_message(bot_token, chat_id, message, text, reply_text)
                    .await;
            }
            return;
        }

        let mut parts = text.split_whitespace();
        let raw_cmd = parts.next().unwrap_or("");
        let args: Vec<&str> = parts.collect();

        // Strip `@bot_username` suffix when command targets this bot
        let cmd = if let Some((base_cmd, target_bot)) = raw_cmd.split_once('@') {
            match self.transport.get_me(bot_token).await {
                Ok(info) if info.username.eq_ignore_ascii_case(target_bot) => base_cmd,
                _ => raw_cmd,
            }
        } else {
            raw_cmd
        };

        let handled = match cmd {
            "/start" => {
                self.cmd_start(bot_token, chat_id).await;
                true
            }
            "/bind" => {
                self.cmd_bind(bot_token, chat_id, is_private, args.first().copied())
                    .await;
                true
            }
            "/traffic" => {
                self.cmd_traffic(bot_token, chat_id, is_private).await;
                true
            }
            "/getlatesturl" => {
                self.cmd_get_latest_url(bot_token, chat_id, is_private).await;
                true
            }
            "/unbind" => {
                self.cmd_unbind(bot_token, chat_id, is_private).await;
                true
            }
            _ => false,
        };

        if !handled && is_private {
            let help = self
                .plugin_string("help_text", "未知命令，请查看帮助")
                .await
                .replace("\\n", "\n");
            let _ = self
                .transport
                .send_message(bot_token, chat_id, &help, None)
                .await;
        }
    }

    async fn cmd_start(&self, bot_token: &str, chat_id: i64) {
        let title = self
            .plugin_string("start_welcome_title", "🎉 欢迎使用 XBoard Telegram Bot！")
            .await;
        let desc = self
            .plugin_string(
                "start_bot_description",
                "🤖 我是您的专属助手，可以帮助您：\n• 绑定您的 XBoard 账号\n• 查看流量使用情况\n• 获取最新订阅链接\n• 管理账号绑定状态",
            )
            .await;
        let footer = self
            .plugin_string("start_footer", "💡 提示：所有命令都需要在私聊中使用")
            .await;

        let mut text = format!("{title}\n\n{desc}\n\n");
        match self.store.find_user_by_telegram_id(chat_id).await {
            Ok(Some(user)) => {
                let guide = self
                    .plugin_string(
                        "start_unbind_guide",
                        "📋 可用命令：\n/traffic - 查看流量使用情况\n/getlatesturl - 获取订阅链接\n/unbind - 解绑账号",
                    )
                    .await;
                text.push_str(&format!("✅ 您已绑定账号：{}\n\n{guide}", user.email));
            }
            _ => {
                let bind_guide = self
                    .plugin_string(
                        "start_bind_guide",
                        "🔗 请先绑定您的 XBoard 账号：\n1. 登录您的 XBoard 账户\n2. 复制您的订阅链接\n3. 发送 /bind + 订阅链接",
                    )
                    .await;
                let bind_cmds = self
                    .plugin_string(
                        "start_bind_commands",
                        "📋 可用命令：\n/bind [订阅链接] - 绑定账号",
                    )
                    .await;
                text.push_str(&format!("{bind_guide}\n\n{bind_cmds}"));
            }
        }
        text.push_str(&format!("\n\n{footer}"));
        let rendered = text.replace("\\n", "\n");
        let _ = self
            .transport
            .send_message(bot_token, chat_id, &rendered, Some("markdown"))
            .await;
    }

    async fn cmd_bind(
        &self,
        bot_token: &str,
        chat_id: i64,
        is_private: bool,
        subscribe_url: Option<&str>,
    ) {
        if !is_private {
            let _ = self
                .transport
                .send_message(bot_token, chat_id, "请在私聊中使用此命令", Some("markdown"))
                .await;
            return;
        }
        let Some(url_str) = subscribe_url else {
            let _ = self
                .transport
                .send_message(
                    bot_token,
                    chat_id,
                    "参数有误，请携带订阅地址发送",
                    Some("markdown"),
                )
                .await;
            return;
        };
        let Some(token) = extract_subscribe_token_from_url(url_str) else {
            let _ = self
                .transport
                .send_message(bot_token, chat_id, "订阅地址无效", Some("markdown"))
                .await;
            return;
        };

        let user = match self.store.find_user_by_token(&token).await {
            Ok(Some(u)) => u,
            Ok(None) => {
                let _ = self
                    .transport
                    .send_message(bot_token, chat_id, "用户不存在", Some("markdown"))
                    .await;
                return;
            }
            Err(err) => {
                error!(error = %err, "Telegram /bind lookup failed");
                let _ = self
                    .transport
                    .send_message(bot_token, chat_id, "系统繁忙，请稍后重试", None)
                    .await;
                return;
            }
        };

        if user.telegram_id.is_some() {
            let _ = self
                .transport
                .send_message(
                    bot_token,
                    chat_id,
                    "该账号已经绑定了Telegram账号",
                    Some("markdown"),
                )
                .await;
            return;
        }

        // Prevent one Telegram chat_id from being bound to multiple panel accounts.
        match self.store.find_user_by_telegram_id(chat_id).await {
            Ok(Some(existing)) => {
                let msg = if existing.id == user.id {
                    "该账号已经绑定了Telegram账号"
                } else {
                    "当前Telegram账号已绑定其他账号，请先解绑"
                };
                let _ = self
                    .transport
                    .send_message(bot_token, chat_id, msg, Some("markdown"))
                    .await;
                return;
            }
            Ok(None) => {}
            Err(err) => {
                error!(error = %err, "Telegram /bind duplicate chat_id check failed");
                let _ = self
                    .transport
                    .send_message(bot_token, chat_id, "系统繁忙，请稍后重试", None)
                    .await;
                return;
            }
        }

        if let Err(err) = self.store.set_user_telegram_id(user.id, Some(chat_id)).await {
            error!(user_id = user.id, error = %err, "Telegram /bind save failed");
            let reply = match err {
                AppError::Business { message, .. } => message,
                _ => "设置失败".to_string(),
            };
            let _ = self
                .transport
                .send_message(bot_token, chat_id, &reply, Some("markdown"))
                .await;
            return;
        }

        info!(user_id = user.id, chat_id, "Telegram account bound");
        let _ = self
            .transport
            .send_message(bot_token, chat_id, "绑定成功", Some("markdown"))
            .await;
    }

    async fn cmd_traffic(&self, bot_token: &str, chat_id: i64, is_private: bool) {
        if !is_private {
            let _ = self
                .transport
                .send_message(bot_token, chat_id, "请在私聊中使用此命令", Some("markdown"))
                .await;
            return;
        }
        let Some(user) = self.load_bound_user(bot_token, chat_id).await else {
            return;
        };

        let used = user.total_used_traffic();
        let total = user.transfer_enable;
        let remaining = total.saturating_sub(used);
        let pct_bps = if total > 0 {
            (i128::from(used) * 10_000) / i128::from(total)
        } else {
            0
        };
        let pct_whole = pct_bps / 100;
        let pct_frac = pct_bps.abs() % 100;

        let text = format!(
            "📊 流量使用情况\n\n已用流量：{}G\n总流量：{}G\n剩余流量：{}G\n使用率：{pct_whole}.{pct_frac:02}%",
            bytes_to_gb_string(used),
            bytes_to_gb_string(total),
            bytes_to_gb_string(remaining),
        );
        let _ = self
            .transport
            .send_message(bot_token, chat_id, &text, Some("markdown"))
            .await;
    }

    async fn cmd_get_latest_url(&self, bot_token: &str, chat_id: i64, is_private: bool) {
        if !is_private {
            let _ = self
                .transport
                .send_message(bot_token, chat_id, "请在私聊中使用此命令", Some("markdown"))
                .await;
            return;
        }
        let Some(user) = self.load_bound_user(bot_token, chat_id).await else {
            return;
        };

        let sub_url = self.build_subscribe_url(&user.token).await;
        let text = format!("🔗 您的订阅链接：\n\n{sub_url}");
        let _ = self
            .transport
            .send_message(bot_token, chat_id, &text, Some("markdown"))
            .await;
    }

    async fn cmd_unbind(&self, bot_token: &str, chat_id: i64, is_private: bool) {
        if !is_private {
            let _ = self
                .transport
                .send_message(bot_token, chat_id, "请在私聊中使用此命令", Some("markdown"))
                .await;
            return;
        }
        let Some(user) = self.load_bound_user(bot_token, chat_id).await else {
            return;
        };

        if let Err(err) = self.store.set_user_telegram_id(user.id, None).await {
            error!(user_id = user.id, error = %err, "Telegram /unbind failed");
            let _ = self
                .transport
                .send_message(bot_token, chat_id, "解绑失败", Some("markdown"))
                .await;
            return;
        }
        let _ = self
            .transport
            .send_message(bot_token, chat_id, "解绑成功", Some("markdown"))
            .await;
    }

    async fn handle_reply_message(
        &self,
        bot_token: &str,
        chat_id: i64,
        message: &Value,
        text: &str,
        reply_text: &str,
    ) {
        // H6: Verify sender matches private `chat_id` and `reply_to_message` was authored by a bot (not forged by user)
        if let Some(from_id) = message.pointer("/from/id").and_then(Value::as_i64)
            && from_id != chat_id
        {
            return;
        }
        if let Some(is_bot) = message
            .pointer("/reply_to_message/from/is_bot")
            .and_then(Value::as_bool)
            && !is_bot
        {
            return;
        }

        let Some(caps) = TICKET_REPLY_RE.captures(reply_text) else {
            return;
        };
        let Some(ticket_id) = caps.get(2).and_then(|m| m.as_str().parse::<i64>().ok()) else {
            let _ = self
                .transport
                .send_message(
                    bot_token,
                    chat_id,
                    "未能识别工单ID，请直接回复工单提醒消息。",
                    Some("markdown"),
                )
                .await;
            return;
        };

        let Some(user) = self.load_bound_user(bot_token, chat_id).await else {
            return;
        };
        // H6: Strictly require administrator or staff privilege to reply to arbitrary tickets via Telegram!
        if !user.is_admin && !user.is_staff {
            warn!(
                user_id = user.id,
                chat_id,
                ticket_id,
                "Blocked unauthorized non-admin Telegram ticket reply attempt"
            );
            let _ = self
                .transport
                .send_message(bot_token, chat_id, "无权执行工单回复操作", Some("markdown"))
                .await;
            return;
        }
        let Some(ref ticket_service) = self.tickets else {
            return;
        };

        match ticket_service.reply_ticket(ticket_id, text, user.id).await {
            Ok(_) => {
                let _ = self
                    .transport
                    .send_message(
                        bot_token,
                        chat_id,
                        &format!("工单 #{ticket_id} 回复成功"),
                        Some("markdown"),
                    )
                    .await;
            }
            Err(AppError::Business {
                http_status: 404, ..
            }) => {
                let _ = self
                    .transport
                    .send_message(bot_token, chat_id, "工单不存在", Some("markdown"))
                    .await;
            }
            Err(err) => {
                warn!(ticket_id, error = %err, "Telegram ticket reply failed");
                let _ = self
                    .transport
                    .send_message(bot_token, chat_id, "系统繁忙，请稍后重试", None)
                    .await;
            }
        }
    }

    async fn load_bound_user(&self, bot_token: &str, chat_id: i64) -> Option<User> {
        match self.store.find_user_by_telegram_id(chat_id).await {
            Ok(Some(user)) => Some(user),
            _ => {
                let _ = self
                    .transport
                    .send_message(bot_token, chat_id, "请先绑定账号", Some("markdown"))
                    .await;
                None
            }
        }
    }

    async fn build_subscribe_url(&self, token: &str) -> String {
        let sub_base = self
            .settings
            .get_string("subscribe_url", "")
            .await
            .unwrap_or_default();
        let app_base = self
            .settings
            .get_string("app_url", "")
            .await
            .unwrap_or_default();
        let base = sub_base
            .split(',')
            .map(str::trim)
            .find(|s| !s.is_empty())
            .unwrap_or_else(|| app_base.trim())
            .trim_end_matches('/');
        let sub_path = self
            .settings
            .get_string("subscribe_path", "s")
            .await
            .unwrap_or_else(|_| "s".to_string());
        let clean_path = sub_path.trim().trim_matches('/');
        if clean_path.is_empty() {
            format!("{base}/api/v1/client/subscribe?token={token}")
        } else {
            format!("{base}/{clean_path}/{token}")
        }
    }

    async fn plugin_bool(&self, key: &str, default: bool) -> bool {
        let Ok(Some(cfg)) = self.store.load_plugin_config("telegram").await else {
            return default;
        };
        cfg.get(key).and_then(Value::as_bool).unwrap_or(default)
    }

    async fn plugin_string(&self, key: &str, default: &str) -> String {
        let Ok(Some(cfg)) = self.store.load_plugin_config("telegram").await else {
            return default.to_string();
        };
        cfg.get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(default)
            .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_subscribe_token_handles_query_and_short_path_urls() {
        assert_eq!(
            extract_subscribe_token_from_url(
                "https://panel.example.com/api/v1/client/subscribe?token=abc123def456"
            ),
            Some("abc123def456".to_string())
        );
        assert_eq!(
            extract_subscribe_token_from_url("https://panel.example.com/s/shorttok999"),
            Some("shorttok999".to_string())
        );
        assert_eq!(
            bytes_to_gb_string(1_610_612_736),
            "1.50"
        );
        assert_eq!(cents_to_yuan_string(1990), "19.90");
    }
}
