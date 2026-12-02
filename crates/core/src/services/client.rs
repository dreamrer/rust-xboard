use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use md5::{Digest, Md5};
use moka::future::Cache;
use rand::RngExt;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value, json};
use sqlx::PgPool;
use utoipa::ToSchema;

use crate::error::{AppError, AppResult};
use crate::models::{Plan, Server, SubscribeTemplate, User};
use crate::services::plan::user_is_subscription_available;
use crate::services::traffic_reset::calculate_reset_day;
use crate::services::user::build_subscribe_url;
use crate::settings::SettingService;

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

// =============================================================================
// Pure Validation & Helper Functions
// =============================================================================

/// Validates a 32-character hexadecimal subscription token (`Helper::validateSubscriptionToken`).
pub fn validate_subscription_token(raw: &str) -> Option<&str> {
    if raw.len() == 32 && raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(raw)
    } else {
        None
    }
}

/// Resolves static or dynamic port-hopping strings (`"443"` or `"20000-30000"`).
/// Aligns with `ServerService::getAvailableServers` & `Helper::randomPort`.
pub fn resolve_server_port(raw_port: &str) -> (u16, Option<String>) {
    let trimmed = raw_port.trim();
    if let Some((min_str, max_str)) = trimmed.split_once('-') {
        let a = min_str.trim().parse::<u32>().unwrap_or(443).clamp(1, 65535);
        let b = max_str.trim().parse::<u32>().unwrap_or(a).clamp(1, 65535);
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        let picked = rand::rng().random_range(lo..=hi) as u16;
        (picked, Some(trimmed.to_string()))
    } else {
        let p = trimmed.parse::<u32>().unwrap_or(443).clamp(1, 65535) as u16;
        (p, None)
    }
}

/// Extracts bare hostname without `:port` from an HTTP `Host` header.
pub fn extract_host_without_port(raw_host: &str) -> Option<String> {
    let trimmed = raw_host.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('[')
        && let Some((ipv6, _)) = rest.split_once(']')
    {
        return if ipv6.is_empty() {
            None
        } else {
            Some(ipv6.to_ascii_lowercase())
        };
    }
    let host_only = match trimmed.rsplit_once(':') {
        Some((h, port)) if !h.contains(':') && port.bytes().all(|b| b.is_ascii_digit()) => h,
        _ => trimmed,
    };
    let clean = host_only.trim();
    if clean.is_empty() {
        None
    } else {
        Some(clean.to_ascii_lowercase())
    }
}

fn json_decimal_literal(raw: Option<&str>, fallback: &str) -> Value {
    let candidate = raw.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(fallback);
    Number::from_str(candidate)
        .or_else(|_| Number::from_str(fallback))
        .map(Value::Number)
        .unwrap_or_else(|_| Value::from(0))
}

fn json_array_setting(raw: Option<&str>, fallback: Value) -> Value {
    let Some(s) = raw.map(str::trim).filter(|v| !v.is_empty()) else {
        return fallback;
    };
    if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(s) {
        return Value::Array(arr);
    }
    let parts: Vec<Value> = s
        .split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| Value::String(v.to_string()))
        .collect();
    if parts.is_empty() {
        fallback
    } else {
        Value::Array(parts)
    }
}

// =============================================================================
// DTOs & Domain Structs
// =============================================================================

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ClientSubscribeQuery {
    /// Subscription token (`32` hex characters) when using `/api/v1/client/subscribe?token=...`.
    pub token: Option<String>,
    /// Client protocol selector override (e.g. `clash`, `meta`, `sing-box`, `surge`, `shadowrocket`, `quantumultx`, `loon`, `stash`, `surfboard`, `shadowsocks`).
    pub flag: Option<String>,
    /// Optional pipe/comma separated node protocol filter (e.g. `vless|hysteria`).
    pub types: Option<String>,
    /// Optional keyword filter (`<= 20` chars, e.g. `HK|SG`).
    pub filter: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ClientTokenQuery {
    /// Subscription token (`32` hex characters).
    pub token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LegacyAppVersionDto {
    pub version: Option<String>,
    pub download_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ModernAppVersionDto {
    pub windows_version: Option<String>,
    pub windows_download_url: Option<String>,
    pub macos_version: Option<String>,
    pub macos_download_url: Option<String>,
    pub android_version: Option<String>,
    pub android_download_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum ClientAppVersionResponse {
    Modern(ModernAppVersionDto),
    Legacy(LegacyAppVersionDto),
}

/// Resolved server node ready for pure protocol rendering in `xboard-protocols`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedClientNode {
    pub id: i64,
    pub name: String,
    pub node_type: String,
    pub host: String,
    pub port: u16,
    pub ports: Option<String>,
    /// Server (or parent server) creation Unix timestamp in seconds for SS2022 serverKey derivation.
    pub created_at: i64,
    pub tags: Vec<String>,
    pub protocol_settings: Value,
}

/// Complete resolved subscription bundle for an active user.
#[derive(Debug, Clone)]
pub struct ClientSubscriptionContext {
    pub uuid: String,
    pub token: String,
    pub upload_bytes: i64,
    pub download_bytes: i64,
    pub total_bytes: i64,
    pub expired_at: Option<i64>,
    pub reset_day: Option<i32>,
    pub app_name: String,
    pub app_url: Option<String>,
    pub subscribe_url: String,
    pub subscribe_domain: Option<String>,
    pub show_info_to_server: bool,
    pub show_protocol_to_server: bool,
    pub custom_templates: BTreeMap<String, String>,
    pub nodes: Vec<ResolvedClientNode>,
}

// =============================================================================
// Store Trait & PostgreSQL Implementation
// =============================================================================

pub trait ClientStore: Send + Sync {
    fn find_user_by_token<'a>(&'a self, token: &'a str) -> BoxFuture<'a, AppResult<Option<User>>>;
    fn find_plan_by_id(&self, plan_id: i64) -> BoxFuture<'_, AppResult<Option<Plan>>>;
    fn list_available_servers_for_group(
        &self,
        group_id: i64,
    ) -> BoxFuture<'_, AppResult<Vec<Server>>>;
    fn find_servers_created_at(
        &self,
        server_ids: Vec<i64>,
    ) -> BoxFuture<'_, AppResult<HashMap<i64, i64>>>;
    fn load_subscribe_templates(&self) -> BoxFuture<'_, AppResult<BTreeMap<String, String>>>;
}

#[derive(Clone)]
pub struct PgClientStore {
    db: PgPool,
}

impl PgClientStore {
    pub fn new(db: PgPool) -> Self {
        Self { db }
    }
}

impl ClientStore for PgClientStore {
    fn find_user_by_token<'a>(&'a self, token: &'a str) -> BoxFuture<'a, AppResult<Option<User>>> {
        Box::pin(async move {
            let row: Option<User> = sqlx::query_as("SELECT * FROM v2_user WHERE token = $1")
                .bind(token)
                .fetch_optional(&self.db)
                .await?;
            Ok(row)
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

    fn list_available_servers_for_group(
        &self,
        group_id: i64,
    ) -> BoxFuture<'_, AppResult<Vec<Server>>> {
        Box::pin(async move {
            let gid_str = json!([group_id.to_string()]);
            let gid_num = json!([group_id]);
            let rows: Vec<Server> = sqlx::query_as(
                r#"
                SELECT * FROM v2_server
                WHERE show = TRUE
                  AND (group_ids @> $1::jsonb OR group_ids @> $2::jsonb)
                  AND (transfer_enable IS NULL OR transfer_enable = 0 OR (u::numeric + d::numeric) < transfer_enable::numeric)
                ORDER BY sort ASC NULLS LAST, id ASC
                "#,
            )
            .bind(sqlx::types::Json(gid_str))
            .bind(sqlx::types::Json(gid_num))
            .fetch_all(&self.db)
            .await?;
            Ok(rows)
        })
    }

    fn find_servers_created_at(
        &self,
        server_ids: Vec<i64>,
    ) -> BoxFuture<'_, AppResult<HashMap<i64, i64>>> {
        Box::pin(async move {
            if server_ids.is_empty() {
                return Ok(HashMap::new());
            }
            let rows: Vec<(i64, DateTime<Utc>)> =
                sqlx::query_as("SELECT id, created_at FROM v2_server WHERE id = ANY($1)")
                    .bind(&server_ids)
                    .fetch_all(&self.db)
                    .await?;
            Ok(rows
                .into_iter()
                .map(|(id, dt)| (id, dt.timestamp()))
                .collect())
        })
    }

    fn load_subscribe_templates(&self) -> BoxFuture<'_, AppResult<BTreeMap<String, String>>> {
        Box::pin(async move {
            let rows: Vec<SubscribeTemplate> =
                sqlx::query_as("SELECT * FROM v2_subscribe_templates")
                    .fetch_all(&self.db)
                    .await?;
            let mut map = BTreeMap::new();
            for row in rows {
                if let Some(content) = row.content
                    && !content.trim().is_empty()
                {
                    map.insert(row.name.trim().to_ascii_lowercase(), content);
                }
            }
            Ok(map)
        })
    }
}

// =============================================================================
// ClientService
// =============================================================================

#[derive(Clone)]
pub struct ClientService {
    settings: SettingService,
    store: Arc<dyn ClientStore>,
    group_nodes_cache: Option<Cache<i64, Arc<Vec<ResolvedClientNode>>>>,
    templates_cache: Option<Cache<u8, Arc<BTreeMap<String, String>>>>,
}

impl ClientService {
    pub fn new(settings: SettingService, store: Arc<dyn ClientStore>) -> Self {
        Self {
            settings,
            store,
            group_nodes_cache: None,
            templates_cache: None,
        }
    }

    /// Enables Moka singleflight L1 caches for group node lists (5s) and custom templates (30s).
    pub fn with_caches(mut self) -> Self {
        self.group_nodes_cache = Some(
            Cache::builder()
                .max_capacity(256)
                .time_to_live(Duration::from_secs(5))
                .build(),
        );
        self.templates_cache = Some(
            Cache::builder()
                .max_capacity(4)
                .time_to_live(Duration::from_secs(30))
                .build(),
        );
        self
    }

    pub fn from_pg(db: PgPool, settings: SettingService) -> Self {
        Self::new(settings, Arc::new(PgClientStore::new(db))).with_caches()
    }

    /// Authenticates `route_token` or `?token=...` aligned with `App\Http\Middleware\Client`.
    pub async fn authenticate_token(&self, raw_token: Option<&str>) -> AppResult<User> {
        let Some(non_empty) = raw_token.filter(|s| !s.is_empty()) else {
            return Err(AppError::business(403, 403, "token is null"));
        };
        let Some(valid_token) = validate_subscription_token(non_empty) else {
            return Err(AppError::business(403, 403, "token is error"));
        };
        self.store
            .find_user_by_token(valid_token)
            .await?
            .ok_or_else(|| AppError::business(403, 403, "token is error"))
    }

    /// Resolves dynamic short subscription path segment (`subscribe_path`, default `"s"`).
    pub async fn resolve_subscribe_path(&self) -> AppResult<String> {
        let configured = self.settings.get_opt_string("subscribe_path").await?;
        let cleaned = configured
            .as_deref()
            .map(|s| s.trim().trim_matches('/'))
            .filter(|s| !s.is_empty() && *s != "api/v1/client/subscribe")
            .unwrap_or("s");
        Ok(cleaned.to_string())
    }

    /// Enforces `safe_mode_enable` domain binding on `GET /` (`routes/web.php` lines 23–30).
    pub async fn is_root_host_allowed(&self, request_host: Option<&str>) -> AppResult<bool> {
        let safe_mode = self.settings.get_bool("safe_mode_enable", false).await?;
        if !safe_mode {
            return Ok(true);
        }
        let Some(app_url) = self
            .settings
            .get_opt_string("app_url")
            .await?
            .filter(|s| !s.trim().is_empty())
        else {
            return Ok(true);
        };
        let Some(config_host) = url::Url::parse(app_url.trim())
            .ok()
            .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        else {
            return Ok(true);
        };
        let req_host = request_host.and_then(extract_host_without_port);
        Ok(req_host.is_some_and(|h| h.eq_ignore_ascii_case(&config_host)))
    }

    async fn load_nodes_for_group_uncached(
        store: &dyn ClientStore,
        gid: i64,
    ) -> AppResult<Vec<ResolvedClientNode>> {
        let servers = store.list_available_servers_for_group(gid).await?;
        let mut parent_ids: Vec<i64> = servers.iter().filter_map(|s| s.parent_id).collect();
        parent_ids.sort_unstable();
        parent_ids.dedup();
        let parent_created_map = store.find_servers_created_at(parent_ids).await?;

        let mut out = Vec::with_capacity(servers.len());
        for srv in servers {
            let (port, ports) = resolve_server_port(&srv.port);
            let created_at = srv
                .parent_id
                .and_then(|pid| parent_created_map.get(&pid).copied())
                .unwrap_or_else(|| srv.created_at.timestamp());
            out.push(ResolvedClientNode {
                id: srv.id,
                name: srv.name,
                node_type: srv.server_type,
                host: srv.host,
                port,
                ports,
                created_at,
                tags: srv.tags.0,
                protocol_settings: srv.protocol_settings.0,
            });
        }
        Ok(out)
    }

    async fn resolve_nodes_for_group(&self, group_id: Option<i64>) -> AppResult<Vec<ResolvedClientNode>> {
        let Some(gid) = group_id else {
            return Ok(Vec::new());
        };
        if let Some(ref cache) = self.group_nodes_cache {
            let store = Arc::clone(&self.store);
            let cached = cache
                .try_get_with(gid, async move {
                    Self::load_nodes_for_group_uncached(store.as_ref(), gid)
                        .await
                        .map(Arc::new)
                })
                .await
                .map_err(|arc_err| match Arc::try_unwrap(arc_err) {
                    Ok(err) => err,
                    Err(shared) => AppError::Internal(anyhow::anyhow!("{shared}")),
                })?;
            return Ok((*cached).clone());
        }
        Self::load_nodes_for_group_uncached(self.store.as_ref(), gid).await
    }

    async fn load_cached_subscribe_templates(&self) -> AppResult<BTreeMap<String, String>> {
        if let Some(ref cache) = self.templates_cache {
            let store = Arc::clone(&self.store);
            let cached = cache
                .try_get_with(0, async move {
                    store.load_subscribe_templates().await.map(Arc::new)
                })
                .await
                .map_err(|arc_err| match Arc::try_unwrap(arc_err) {
                    Ok(err) => err,
                    Err(shared) => AppError::Internal(anyhow::anyhow!("{shared}")),
                })?;
            return Ok((*cached).clone());
        }
        self.store.load_subscribe_templates().await
    }

    /// Lightweight metadata-only subscription context for `HEAD` requests: skips loading plan,
    /// custom templates, and node lists so clients polling `subscription-userinfo` headers do minimal work.
    pub async fn prepare_subscription_head(
        &self,
        raw_token: Option<&str>,
        request_host: Option<&str>,
        request_origin: Option<&str>,
    ) -> AppResult<Option<ClientSubscriptionContext>> {
        let user = self.authenticate_token(raw_token).await?;
        let now = Utc::now();
        if !user_is_subscription_available(&user, now) {
            return Ok(None);
        }

        let app_name = self.settings.get_string("app_name", "XBoard").await?;
        let app_url = self
            .settings
            .get_opt_string("app_url")
            .await?
            .filter(|s| !s.trim().is_empty());
        let sub_url_setting = self.settings.get_opt_string("subscribe_url").await?;
        let sub_path_setting = self.settings.get_opt_string("subscribe_path").await?;
        let subscribe_url = build_subscribe_url(
            &user.token,
            sub_url_setting.as_deref(),
            sub_path_setting.as_deref(),
            app_url.as_deref(),
            request_origin,
        );
        let subscribe_domain = request_host
            .and_then(extract_host_without_port)
            .or_else(|| {
                app_url
                    .as_deref()
                    .and_then(|u| url::Url::parse(u.trim()).ok())
                    .and_then(|parsed| parsed.host_str().map(str::to_ascii_lowercase))
            });

        Ok(Some(ClientSubscriptionContext {
            uuid: user.uuid.to_string(),
            token: user.token,
            upload_bytes: user.u,
            download_bytes: user.d,
            total_bytes: user.transfer_enable,
            expired_at: user.expired_at.map(|dt| dt.timestamp()),
            reset_day: None,
            app_name,
            app_url,
            subscribe_url,
            subscribe_domain,
            show_info_to_server: false,
            show_protocol_to_server: false,
            custom_templates: BTreeMap::new(),
            nodes: Vec::new(),
        }))
    }

    /// Loads user subscription metadata & available nodes for `ClientController@subscribe`.
    /// Returns `Ok(None)` when user is banned, expired, or out of quota (`403` empty `text/plain`).
    pub async fn prepare_subscription(
        &self,
        raw_token: Option<&str>,
        request_host: Option<&str>,
        request_origin: Option<&str>,
    ) -> AppResult<Option<ClientSubscriptionContext>> {
        let user = self.authenticate_token(raw_token).await?;
        let now = Utc::now();
        if !user_is_subscription_available(&user, now) {
            return Ok(None);
        }

        let system_reset = self.settings.get_i64("reset_traffic_method", 1).await? as i16;
        let plan = match user.plan_id {
            Some(pid) => self.store.find_plan_by_id(pid).await?,
            None => None,
        };
        let reset_day = calculate_reset_day(&user, plan.as_ref(), system_reset, now)
            .and_then(|d| i32::try_from(d).ok());

        let app_name = self.settings.get_string("app_name", "XBoard").await?;
        let app_url = self
            .settings
            .get_opt_string("app_url")
            .await?
            .filter(|s| !s.trim().is_empty());
        let sub_url_setting = self.settings.get_opt_string("subscribe_url").await?;
        let sub_path_setting = self.settings.get_opt_string("subscribe_path").await?;
        let subscribe_url = build_subscribe_url(
            &user.token,
            sub_url_setting.as_deref(),
            sub_path_setting.as_deref(),
            app_url.as_deref(),
            request_origin,
        );

        let subscribe_domain = request_host
            .and_then(extract_host_without_port)
            .or_else(|| {
                app_url
                    .as_deref()
                    .and_then(|u| url::Url::parse(u.trim()).ok())
                    .and_then(|parsed| parsed.host_str().map(str::to_ascii_lowercase))
            });

        let show_info_to_server = self
            .settings
            .get_bool("show_info_to_server_enable", false)
            .await?;
        let show_protocol_to_server = self
            .settings
            .get_bool("show_protocol_to_server_enable", false)
            .await?;

        let custom_templates = self.load_cached_subscribe_templates().await?;
        let nodes = self.resolve_nodes_for_group(user.group_id).await?;

        Ok(Some(ClientSubscriptionContext {
            uuid: user.uuid.to_string(),
            token: user.token,
            upload_bytes: user.u,
            download_bytes: user.d,
            total_bytes: user.transfer_enable,
            expired_at: user.expired_at.map(|dt| dt.timestamp()),
            reset_day,
            app_name,
            app_url,
            subscribe_url,
            subscribe_domain,
            show_info_to_server,
            show_protocol_to_server,
            custom_templates,
            nodes,
        }))
    }

    /// Loads `(user_uuid, nodes, custom_app_clash_template)` for `V1\Client\AppController@getConfig`.
    pub async fn prepare_v1_app_config(
        &self,
        raw_token: Option<&str>,
    ) -> AppResult<(String, Vec<ResolvedClientNode>, Option<String>)> {
        let user = self.authenticate_token(raw_token).await?;
        let nodes = if user_is_subscription_available(&user, Utc::now()) {
            self.resolve_nodes_for_group(user.group_id).await?
        } else {
            Vec::new()
        };
        let templates = self.load_cached_subscribe_templates().await?;
        let custom_app_tpl = templates.get("app_clash").cloned();
        Ok((user.uuid.to_string(), nodes, custom_app_tpl))
    }

    /// Builds JSON payload for `V2\Client\AppController@getConfig`.
    pub async fn get_v2_app_config(&self, raw_token: Option<&str>) -> AppResult<Value> {
        let _user = self.authenticate_token(raw_token).await?;

        let app_name = self.settings.get_string("app_name", "XB加速器").await?;
        let app_description = self
            .settings
            .get_string("app_description", "专业的网络加速服务")
            .await?;
        let app_url = self
            .settings
            .get_string("app_url", "https://app.example.com")
            .await?;
        let logo = self
            .settings
            .get_string("logo", "https://example.com/logo.png")
            .await?;
        let version = self.settings.get_string("app_version", "1.0.0").await?;

        let warn_threshold = json_decimal_literal(
            self.settings
                .get_opt_string("app_traffic_warning_threshold")
                .await?
                .as_deref(),
            "0.8",
        );
        let reminder_days = json_array_setting(
            self.settings
                .get_opt_string("app_subscription_reminder_days")
                .await?
                .as_deref(),
            json!([7, 3, 1]),
        );
        let fallback_servers = json_array_setting(
            self.settings
                .get_opt_string("app_fallback_servers")
                .await?
                .as_deref(),
            json!(["server1", "server2"]),
        );
        let v3_threshold = json_decimal_literal(
            self.settings
                .get_opt_string("recaptcha_v3_score_threshold")
                .await?
                .as_deref(),
            "0.5",
        );
        let withdraw_methods = json_array_setting(
            self.settings
                .get_opt_string("app_withdraw_methods")
                .await?
                .as_deref(),
            json!(["alipay", "wechat", "bank"]),
        );
        let withdraw_fee_rate = json_decimal_literal(
            self.settings
                .get_opt_string("app_withdraw_fee_rate")
                .await?
                .as_deref(),
            "0.01",
        );

        let mut cfg = Map::new();
        cfg.insert(
            "app_info".to_string(),
            json!({
                "app_name": app_name,
                "app_description": app_description,
                "app_url": app_url,
                "logo": logo,
                "version": version,
            }),
        );
        cfg.insert(
            "features".to_string(),
            json!({
                "enable_register": self.settings.get_bool("app_enable_register", true).await?,
                "enable_invite_system": self.settings.get_bool("app_enable_invite_system", true).await?,
                "enable_telegram_bot": self.settings.get_bool("telegram_bot_enable", false).await?,
                "enable_ticket_system": self.settings.get_bool("app_enable_ticket_system", true).await?,
                "ticket_must_wait_reply": self.settings.get_bool("ticket_must_wait_reply", false).await?,
                "enable_commission_system": self.settings.get_bool("app_enable_commission_system", true).await?,
                "enable_traffic_log": self.settings.get_bool("app_enable_traffic_log", true).await?,
                "enable_knowledge_base": self.settings.get_bool("app_enable_knowledge_base", true).await?,
                "enable_announcements": self.settings.get_bool("app_enable_announcements", true).await?,
                "enable_auto_renewal": self.settings.get_bool("app_enable_auto_renewal", false).await?,
                "enable_coupon_system": self.settings.get_bool("app_enable_coupon_system", true).await?,
                "enable_speed_test": self.settings.get_bool("app_enable_speed_test", true).await?,
                "enable_server_ping": self.settings.get_bool("app_enable_server_ping", true).await?,
            }),
        );
        cfg.insert(
            "ui_config".to_string(),
            json!({
                "theme": {
                    "primary_color": self.settings.get_string("app_primary_color", "#00C851").await?,
                    "secondary_color": self.settings.get_string("app_secondary_color", "#007E33").await?,
                    "accent_color": self.settings.get_string("app_accent_color", "#FF6B35").await?,
                    "background_color": self.settings.get_string("app_background_color", "#F5F5F5").await?,
                    "text_color": self.settings.get_string("app_text_color", "#333333").await?,
                },
                "home_screen": {
                    "show_speed_test": self.settings.get_bool("app_show_speed_test", true).await?,
                    "show_traffic_chart": self.settings.get_bool("app_show_traffic_chart", true).await?,
                    "show_server_ping": self.settings.get_bool("app_show_server_ping", true).await?,
                    "default_server_sort": self.settings.get_string("app_default_server_sort", "ping").await?,
                    "show_connection_status": self.settings.get_bool("app_show_connection_status", true).await?,
                },
                "server_list": {
                    "show_country_flags": self.settings.get_bool("app_show_country_flags", true).await?,
                    "show_ping_values": self.settings.get_bool("app_show_ping_values", true).await?,
                    "show_traffic_usage": self.settings.get_bool("app_show_traffic_usage", true).await?,
                    "group_by_country": self.settings.get_bool("app_group_by_country", false).await?,
                    "show_server_status": self.settings.get_bool("app_show_server_status", true).await?,
                },
            }),
        );
        cfg.insert(
            "business_rules".to_string(),
            json!({
                "min_password_length": self.settings.get_i64("app_min_password_length", 8).await?,
                "max_login_attempts": self.settings.get_i64("app_max_login_attempts", 5).await?,
                "session_timeout_minutes": self.settings.get_i64("app_session_timeout_minutes", 30).await?,
                "auto_disconnect_after_minutes": self.settings.get_i64("app_auto_disconnect_after_minutes", 60).await?,
                "max_concurrent_connections": self.settings.get_i64("app_max_concurrent_connections", 3).await?,
                "traffic_warning_threshold": warn_threshold,
                "subscription_reminder_days": reminder_days,
                "connection_timeout_seconds": self.settings.get_i64("app_connection_timeout_seconds", 10).await?,
                "health_check_interval_seconds": self.settings.get_i64("app_health_check_interval_seconds", 30).await?,
            }),
        );
        cfg.insert(
            "server_config".to_string(),
            json!({
                "default_kernel": self.settings.get_string("app_default_kernel", "clash").await?,
                "auto_select_fastest": self.settings.get_bool("app_auto_select_fastest", true).await?,
                "fallback_servers": fallback_servers,
                "enable_auto_switch": self.settings.get_bool("app_enable_auto_switch", true).await?,
                "switch_threshold_ms": self.settings.get_i64("app_switch_threshold_ms", 1000).await?,
            }),
        );
        cfg.insert(
            "security_config".to_string(),
            json!({
                "tos_url": self.settings.get_string("tos_url", "https://example.com/tos").await?,
                "privacy_policy_url": self.settings.get_string("app_privacy_policy_url", "https://example.com/privacy").await?,
                "is_email_verify": i64::from(self.settings.get_bool("email_verify", true).await?),
                "is_invite_force": i64::from(self.settings.get_bool("invite_force", false).await?),
                "email_whitelist_suffix": i64::from(self.settings.get_bool("email_whitelist_suffix", false).await?),
                "is_captcha": i64::from(self.settings.get_bool("captcha_enable", true).await?),
                "captcha_type": self.settings.get_string("captcha_type", "recaptcha").await?,
                "recaptcha_site_key": self.settings.get_string("recaptcha_site_key", "6LeIxAcTAAAAAJcZVRqyHh71UMIEGNQ_MXjiZKhI").await?,
                "recaptcha_v3_site_key": self.settings.get_string("recaptcha_v3_site_key", "6LeIxAcTAAAAAJcZVRqyHh71UMIEGNQ_MXjiZKhI").await?,
                "recaptcha_v3_score_threshold": v3_threshold,
                "turnstile_site_key": self.settings.get_string("turnstile_site_key", "0x4AAAAAAAABkMYinukE8nzUg").await?,
            }),
        );
        cfg.insert(
            "payment_config".to_string(),
            json!({
                "currency": self.settings.get_string("currency", "CNY").await?,
                "currency_symbol": self.settings.get_string("currency_symbol", "¥").await?,
                "withdraw_methods": withdraw_methods,
                "min_withdraw_amount": self.settings.get_i64("app_min_withdraw_amount", 100).await?,
                "withdraw_fee_rate": withdraw_fee_rate,
            }),
        );
        cfg.insert(
            "notification_config".to_string(),
            json!({
                "enable_push_notifications": self.settings.get_bool("app_enable_push_notifications", true).await?,
                "enable_email_notifications": self.settings.get_bool("app_enable_email_notifications", true).await?,
                "enable_sms_notifications": self.settings.get_bool("app_enable_sms_notifications", false).await?,
                "notification_schedule": {
                    "traffic_warning": self.settings.get_bool("app_notification_traffic_warning", true).await?,
                    "subscription_expiry": self.settings.get_bool("app_notification_subscription_expiry", true).await?,
                    "server_maintenance": self.settings.get_bool("app_notification_server_maintenance", true).await?,
                    "promotional_offers": self.settings.get_bool("app_notification_promotional_offers", false).await?,
                },
            }),
        );
        cfg.insert(
            "cache_config".to_string(),
            json!({
                "config_cache_duration": self.settings.get_i64("app_config_cache_duration", 3600).await?,
                "server_list_cache_duration": self.settings.get_i64("app_server_list_cache_duration", 1800).await?,
                "user_info_cache_duration": self.settings.get_i64("app_user_info_cache_duration", 900).await?,
            }),
        );
        cfg.insert("last_updated".to_string(), json!(Utc::now().timestamp()));

        let partial = Value::Object(cfg.clone());
        let serialized = serde_json::to_vec(&partial).unwrap_or_default();
        let config_hash = hex::encode(Md5::digest(&serialized));
        cfg.insert("config_hash".to_string(), Value::String(config_hash));

        Ok(Value::Object(cfg))
    }

    /// Resolves version info for `V1` & `V2` `AppController@getVersion`.
    pub async fn get_app_version(
        &self,
        raw_token: Option<&str>,
        user_agent: Option<&str>,
    ) -> AppResult<ClientAppVersionResponse> {
        let _user = self.authenticate_token(raw_token).await?;
        let ua = user_agent.unwrap_or("");

        if ua.contains("tidalab/4.0.0") || ua.contains("tunnelab/4.0.0") {
            if ua.contains("Win64") {
                Ok(ClientAppVersionResponse::Legacy(LegacyAppVersionDto {
                    version: self.settings.get_opt_string("windows_version").await?,
                    download_url: self.settings.get_opt_string("windows_download_url").await?,
                }))
            } else {
                Ok(ClientAppVersionResponse::Legacy(LegacyAppVersionDto {
                    version: self.settings.get_opt_string("macos_version").await?,
                    download_url: self.settings.get_opt_string("macos_download_url").await?,
                }))
            }
        } else {
            Ok(ClientAppVersionResponse::Modern(ModernAppVersionDto {
                windows_version: self.settings.get_opt_string("windows_version").await?,
                windows_download_url: self.settings.get_opt_string("windows_download_url").await?,
                macos_version: self.settings.get_opt_string("macos_version").await?,
                macos_download_url: self.settings.get_opt_string("macos_download_url").await?,
                android_version: self.settings.get_opt_string("android_version").await?,
                android_download_url: self.settings.get_opt_string("android_download_url").await?,
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscription_token_validator_matches_32_hex_chars() {
        assert_eq!(
            validate_subscription_token("0123456789abcdef0123456789ABCDEF"),
            Some("0123456789abcdef0123456789ABCDEF")
        );
        assert!(validate_subscription_token("").is_none());
        assert!(validate_subscription_token("0123456789abcdef").is_none());
        assert!(validate_subscription_token("0123456789abcdef0123456789abcdeg").is_none());
    }

    #[test]
    fn server_port_resolver_handles_static_and_range_ports() {
        let (p_static, r_static) = resolve_server_port("8443");
        assert_eq!(p_static, 8443);
        assert!(r_static.is_none());

        for _ in 0..20 {
            let (picked, range) = resolve_server_port("20000-20010");
            assert!((20000..=20010).contains(&picked));
            assert_eq!(range.as_deref(), Some("20000-20010"));
        }
    }

    #[test]
    fn host_extractor_strips_ports_cleanly() {
        assert_eq!(
            extract_host_without_port("Panel.Example.com:7001").as_deref(),
            Some("panel.example.com")
        );
        assert_eq!(
            extract_host_without_port("[::1]:7001").as_deref(),
            Some("::1")
        );
        assert_eq!(
            extract_host_without_port("sub.example.com").as_deref(),
            Some("sub.example.com")
        );
    }

    #[tokio::test]
    async fn singleflight_try_get_with_coalesces_concurrent_loads_and_head_skips_nodes() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use uuid::Uuid;
        use crate::settings::SettingStore;

        struct CountingClientStore {
            user: User,
            node_loads: AtomicUsize,
            template_loads: AtomicUsize,
        }

        impl ClientStore for CountingClientStore {
            fn find_user_by_token<'a>(
                &'a self,
                token: &'a str,
            ) -> BoxFuture<'a, AppResult<Option<User>>> {
                let u = (self.user.token == token).then(|| self.user.clone());
                Box::pin(async move { Ok(u) })
            }
            fn find_plan_by_id(&self, _plan_id: i64) -> BoxFuture<'_, AppResult<Option<Plan>>> {
                Box::pin(async { Ok(None) })
            }
            fn list_available_servers_for_group(
                &self,
                _group_id: i64,
            ) -> BoxFuture<'_, AppResult<Vec<Server>>> {
                Box::pin(async move {
                    self.node_loads.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    Ok(Vec::new())
                })
            }
            fn find_servers_created_at(
                &self,
                _server_ids: Vec<i64>,
            ) -> BoxFuture<'_, AppResult<HashMap<i64, i64>>> {
                Box::pin(async { Ok(HashMap::new()) })
            }
            fn load_subscribe_templates(
                &self,
            ) -> BoxFuture<'_, AppResult<BTreeMap<String, String>>> {
                Box::pin(async move {
                    self.template_loads.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(40)).await;
                    Ok(BTreeMap::new())
                })
            }
        }

        struct EmptySettings;
        impl SettingStore for EmptySettings {
            fn load_from_cache(&self) -> BoxFuture<'_, AppResult<Option<HashMap<String, String>>>> {
                Box::pin(async { Ok(None) })
            }
            fn save_to_cache(&self, _raw: &HashMap<String, String>) -> BoxFuture<'_, AppResult<()>> {
                Box::pin(async { Ok(()) })
            }
            fn invalidate_cache(&self) -> BoxFuture<'_, AppResult<()>> {
                Box::pin(async { Ok(()) })
            }
            fn load_all_from_db(&self) -> BoxFuture<'_, AppResult<HashMap<String, Option<String>>>> {
                Box::pin(async { Ok(HashMap::new()) })
            }
            fn upsert_entries(
                &self,
                _entries: &[(String, Option<String>)],
            ) -> BoxFuture<'_, AppResult<()>> {
                Box::pin(async { Ok(()) })
            }
            fn delete_entry(&self, _name: &str) -> BoxFuture<'_, AppResult<()>> {
                Box::pin(async { Ok(()) })
            }
        }

        let now = Utc::now();
        let token = "0123456789abcdef0123456789abcdef".to_string();
        let user = User {
            id: 1,
            invite_user_id: None,
            parent_id: None,
            telegram_id: None,
            email: "sub@example.com".to_string(),
            password: "hash".to_string(),
            password_algo: None,
            password_salt: None,
            balance: 0,
            discount: None,
            commission_type: 0,
            commission_rate: None,
            commission_auto_check: false,
            commission_balance: 0,
            t: None,
            u: 100,
            d: 200,
            transfer_enable: 10_000,
            banned: false,
            is_admin: false,
            last_login_at: None,
            is_staff: false,
            last_login_ip: None,
            uuid: Uuid::new_v4(),
            group_id: Some(7),
            plan_id: None,
            speed_limit: None,
            device_limit: None,
            remind_expire: false,
            remind_traffic: false,
            token: token.clone(),
            expired_at: None,
            remarks: None,
            online_count: 0,
            last_online_at: None,
            next_reset_at: None,
            last_reset_at: None,
            reset_count: 0,
            created_at: now,
            updated_at: now,
        };
        let store = Arc::new(CountingClientStore {
            user,
            node_loads: AtomicUsize::new(0),
            template_loads: AtomicUsize::new(0),
        });
        let settings = SettingService::with_store(Arc::new(EmptySettings), Duration::from_secs(60));
        let svc = ClientService::new(settings, store.clone()).with_caches();

        // 1. HEAD skips node & template loads completely
        let head_ctx = svc
            .prepare_subscription_head(Some(&token), Some("sub.example.com"), None)
            .await
            .unwrap()
            .expect("head context");
        assert_eq!(head_ctx.upload_bytes, 100);
        assert_eq!(store.node_loads.load(Ordering::SeqCst), 0);
        assert_eq!(store.template_loads.load(Ordering::SeqCst), 0);

        // 2. 16 concurrent full subscription requests coalesce into 1 node load + 1 template load
        let mut tasks = Vec::new();
        for _ in 0..16 {
            let s = svc.clone();
            let t = token.clone();
            tasks.push(tokio::spawn(async move {
                s.prepare_subscription(Some(&t), Some("sub.example.com"), None)
                    .await
                    .unwrap()
                    .unwrap()
            }));
        }
        for h in tasks {
            let _ = h.await.unwrap();
        }
        assert_eq!(store.node_loads.load(Ordering::SeqCst), 1);
        assert_eq!(store.template_loads.load(Ordering::SeqCst), 1);
    }
}
