pub mod dto;
pub mod payment_registry;
pub mod pg_store;
pub mod store;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::auth::AuthService;
use crate::crypto::ech::{EchKeyPair, generate_ech_key_pair};
use crate::crypto::password::{hash_password_argon2_async, validate_new_password};
use crate::error::{AppError, AppResult};
use crate::models::{
    Coupon, GiftCardCode, GiftCardTemplate, Knowledge, Notice, Order, Payment, PlanPeriod,
    Server, ServerRoute, ServerType,
};
use crate::redis_pool::{RedisCacheStatusDto, RuntimeRedisCache};
use crate::security::{csv_escape_safe, validate_public_http_url};
use crate::services::admin::dto::*;
use crate::services::admin::payment_registry::{
    build_plugin_info, builtin_plugins, find_builtin_plugin, list_payment_method_names,
    payment_driver_form, plugin_types,
};
use crate::services::admin::pg_store::{
    PgRedisAdminStore, gift_card_status_name, gift_card_type_name,
};
use crate::services::admin::store::{
    AdminStore, GeneratedUserSpec, NewCouponSpec, NewGiftCardCodeSpec, NoopSystemMetricsProvider,
    NormalizedPaymentSave, SystemMetricsProvider, UserWithRelations,
};
use crate::services::admin_ops::{AdminOpsService, AdminOrderAssignRequest, to_legacy_period};
use crate::services::mail::{MailService, SendMailRequest, render_placeholders};
use crate::services::node_registry::NodeRegistry;
use crate::services::statistical::{
    ServerRankItemDto, StatDashboardResponse, StatOrderQuery, StatOrderResponse, StatOverrideResponse,
    StatRankingQuery, StatRecordQuery, StatTrafficRankQuery, StatUserPageResponse, StatUserQuery,
    StatisticalService, TrafficRankResponse,
};
use crate::services::telegram::{SetTelegramWebhookResult, TelegramService};
use crate::services::traffic_reset_admin::{
    ManualTrafficResetRequest, ManualTrafficResetResult, TrafficResetLogFilter,
    TrafficResetLogsResponse, TrafficResetService, TrafficResetStatsDto,
    UserTrafficResetHistoryResponse, format_traffic_bytes,
};
use crate::services::{
    DEFAULT_EMAIL_WHITELIST_SUFFIXES, DEFAULT_WITHDRAW_METHODS, normalize_provisioned_email,
    parse_decimal_str_scaled, parse_yuan_value_to_cents, random_alphanum, random_hex_32,
    random_upper_alphanum,
    validate_and_normalize_email,
};
use crate::settings::SettingService;

const GIB: i64 = 1_073_741_824;

/// Supported mail template metadata (`App\Models\MailTemplate::TEMPLATES`).
struct MailTemplateMeta {
    name: &'static str,
    label: &'static str,
    required_vars: &'static [&'static str],
    optional_vars: &'static [&'static str],
}

const MAIL_TEMPLATES_META: &[MailTemplateMeta] = &[
    MailTemplateMeta {
        name: "verify",
        label: "邮箱验证码",
        required_vars: &["code"],
        optional_vars: &["name", "url"],
    },
    MailTemplateMeta {
        name: "notify",
        label: "站点通知",
        required_vars: &["content"],
        optional_vars: &["name", "url"],
    },
    MailTemplateMeta {
        name: "remindExpire",
        label: "到期提醒",
        required_vars: &[],
        optional_vars: &["name", "url"],
    },
    MailTemplateMeta {
        name: "remindTraffic",
        label: "流量提醒",
        required_vars: &[],
        optional_vars: &["name", "url"],
    },
    MailTemplateMeta {
        name: "mailLogin",
        label: "邮件登录",
        required_vars: &["link"],
        optional_vars: &["name", "url"],
    },
];

fn find_mail_template_meta(name: &str) -> Option<&'static MailTemplateMeta> {
    MAIL_TEMPLATES_META.iter().find(|m| m.name == name)
}

fn default_mail_subject(app_name: &str, name: &str) -> String {
    match name {
        "verify" => format!("{app_name} - 邮箱验证码"),
        "notify" => format!("{app_name} - 站点通知"),
        "remindExpire" => format!("{app_name} - 服务即将到期"),
        "remindTraffic" => format!("{app_name} - 流量使用提醒"),
        "mailLogin" => format!("{app_name} - 邮件登录"),
        _ => app_name.to_string(),
    }
}

fn default_mail_content(name: &str) -> String {
    let (title, body) = match name {
        "verify" => (
            "邮箱验证码",
            "您的验证码是：{{code}}，请在 5 分钟内进行验证。如果该验证码不为您本人申请，请无视。",
        ),
        "notify" => ("网站通知", "{{content}}"),
        "remindExpire" => (
            "服务到期提醒",
            "您的服务即将在24小时内到期，如需继续使用请及时续费。",
        ),
        "remindTraffic" => (
            "流量使用提醒",
            "您的流量使用已达到80%，请注意流量使用情况。",
        ),
        "mailLogin" => (
            "登入到{{name}}",
            "您正在登入到{{name}}, 请在 5 分钟内点击下方链接进行登入。如果您未授权该登入请求，请无视。<a href=\"{{link}}\">{{link}}</a>",
        ),
        _ => ("通知", "{{content}}"),
    };
    format!(
        r#"<div style="background:#eee"><table width="600" border="0" align="center" cellpadding="0" cellspacing="0"><tbody><tr><td><div style="background:#fff"><table width="100%" border="0" cellspacing="0" cellpadding="0"><thead><tr><td style="background-color:#415A94;color:#fff;padding:20px 40px;font-size:21px;">{{{{name}}}}</td></tr></thead><tbody><tr><td style="font-size:24px;color:#000;padding:32px 40px 0 40px">{title}</td></tr><tr><td style="font-size:14px;color:#333;padding:20px 40px 32px 40px">尊敬的用户您好！<br /><br />{body}</td></tr></tbody></table></div><div style="padding:20px 40px;font-size:12px;color:#999;background:#f7f7f7"><a href="{{{{url}}}}" style="font-size:14px;color:#929292">返回{{{{name}}}}</a></div></td></tr></tbody></table></div>"#
    )
}

fn value_to_bool(val: &Value) -> bool {
    match val {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64().is_some_and(|i| i != 0),
        Value::String(s) => matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"),
        _ => false,
    }
}

fn mask_email(email: &str) -> String {
    let prefix: String = email.chars().take(3).collect();
    format!("{prefix}***@***")
}

fn csv_escape(field: &str) -> String {
    csv_escape_safe(field)
}

fn shell_quote(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\\''"))
}

/// Resolves audit action string (`api/v2/{secure_path}/server/manage/sort` -> `server_manage.sort`).
pub fn resolve_audit_action(path: &str) -> String {
    let trimmed = path.trim_start_matches('/');
    let stripped = if let Some(rest) = trimmed
        .strip_prefix("api/v2/")
        .or_else(|| trimmed.strip_prefix("api/v1/"))
    {
        match rest.split_once('/') {
            Some((_, after_secure)) => after_secure,
            None => rest,
        }
    } else {
        trimmed
    };
    let normalized = stripped.replace('-', "_");
    let mut parts: Vec<&str> = normalized.split('/').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return "admin.unknown".to_string();
    }
    let method = parts.pop().unwrap_or("unknown");
    if parts.is_empty() {
        format!("admin.{method}")
    } else {
        format!("{}.{method}", parts.join("_"))
    }
}

/// Strips sensitive keys (`password`, `token`, `secret`, `key`, `api_key`, and `*_{password,token,secret,key}`)
/// from admin audit log payloads.
pub fn sanitize_audit_payload(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                let lower = k.to_ascii_lowercase();
                let is_sensitive = lower == "key"
                    || lower.ends_with("_key")
                    || lower.contains("password")
                    || lower.contains("token")
                    || lower.contains("secret")
                    || lower.contains("api_key");
                if is_sensitive {
                    continue;
                }
                out.insert(k.clone(), sanitize_audit_payload(v));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(sanitize_audit_payload).collect()),
        other => other.clone(),
    }
}

/// Unified V2 Admin domain service orchestrating all management operations.
#[derive(Clone)]
pub struct AdminService {
    store: Arc<dyn AdminStore>,
    settings: SettingService,
    mail: MailService,
    ops: AdminOpsService,
    telegram: TelegramService,
    stats: StatisticalService,
    traffic_reset: TrafficResetService,
    node_registry: NodeRegistry,
    metrics: Arc<dyn SystemMetricsProvider>,
    auth: Option<AuthService>,
    redis: RuntimeRedisCache,
}

impl AdminService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        store: Arc<dyn AdminStore>,
        settings: SettingService,
        mail: MailService,
        ops: AdminOpsService,
        telegram: TelegramService,
        stats: StatisticalService,
        traffic_reset: TrafficResetService,
        node_registry: NodeRegistry,
    ) -> Self {
        Self {
            store,
            settings,
            mail,
            ops,
            telegram,
            stats,
            traffic_reset,
            node_registry,
            metrics: Arc::new(NoopSystemMetricsProvider),
            auth: None,
            redis: RuntimeRedisCache::disabled(),
        }
    }

    pub fn with_auth(mut self, auth: AuthService) -> Self {
        self.auth = Some(auth);
        self
    }

    pub fn with_redis_cache(mut self, redis: RuntimeRedisCache) -> Self {
        self.redis = redis;
        self
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_pg_redis(
        db: PgPool,
        redis: RuntimeRedisCache,
        settings: SettingService,
        mail: MailService,
        ops: AdminOpsService,
        telegram: TelegramService,
        stats: StatisticalService,
        traffic_reset: TrafficResetService,
        node_registry: NodeRegistry,
    ) -> Self {
        Self::new(
            Arc::new(PgRedisAdminStore::new(db, redis.clone())),
            settings,
            mail,
            ops,
            telegram,
            stats,
            traffic_reset,
            node_registry,
        )
        .with_redis_cache(redis)
    }

    pub fn with_metrics_provider(mut self, provider: Arc<dyn SystemMetricsProvider>) -> Self {
        self.metrics = provider;
        self
    }

    pub fn settings(&self) -> &SettingService {
        &self.settings
    }

    /// Resolves configured dynamic admin path (`secure_path` -> `frontend_admin_path` -> `"admin"`).
    pub async fn resolve_secure_path(&self) -> AppResult<String> {
        if let Some(sp) = self.settings.get_opt_string("secure_path").await?
            && !sp.trim().is_empty()
        {
            return Ok(sp.trim().trim_matches('/').to_string());
        }
        if let Some(fp) = self.settings.get_opt_string("frontend_admin_path").await?
            && !fp.trim().is_empty()
        {
            return Ok(fp.trim().trim_matches('/').to_string());
        }
        Ok("admin".to_string())
    }

    pub async fn record_audit_log(&self, log: NewAuditLog) -> AppResult<()> {
        self.store.insert_audit_log(&log).await
    }

    // =========================================================================
    // 1. Config & Mail Templates & Theme & Plugin & System
    // =========================================================================

    pub async fn fetch_config(&self, key: Option<&str>) -> AppResult<Value> {
        let templates = self.store.load_subscribe_templates().await?;
        let secure_path = self.resolve_secure_path().await?;
        let withdraw_default: Vec<String> = DEFAULT_WITHDRAW_METHODS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let email_whitelist_default: Vec<String> = DEFAULT_EMAIL_WHITELIST_SUFFIXES
            .iter()
            .map(|s| (*s).to_string())
            .collect();

        let mappings = json!({
            "invite": {
                "invite_force": self.settings.get_bool("invite_force", false).await?,
                "invite_commission": self.settings.get_i64("invite_commission", 10).await?,
                "invite_gen_limit": self.settings.get_i64("invite_gen_limit", 5).await?,
                "invite_never_expire": self.settings.get_bool("invite_never_expire", false).await?,
                "commission_first_time_enable": self.settings.get_bool("commission_first_time_enable", true).await?,
                "commission_auto_check_enable": self.settings.get_bool("commission_auto_check_enable", true).await?,
                "commission_withdraw_limit": self.settings.get_i64("commission_withdraw_limit", 100).await?,
                "commission_withdraw_method": self.settings.get("commission_withdraw_method").await?.unwrap_or_else(|| json!(withdraw_default)),
                "withdraw_close_enable": self.settings.get_bool("withdraw_close_enable", false).await?,
                "commission_distribution_enable": self.settings.get_bool("commission_distribution_enable", false).await?,
                "commission_distribution_l1": self.settings.get("commission_distribution_l1").await?,
                "commission_distribution_l2": self.settings.get("commission_distribution_l2").await?,
                "commission_distribution_l3": self.settings.get("commission_distribution_l3").await?,
            },
            "site": {
                "logo": self.settings.get_opt_string("logo").await?,
                "force_https": i64::from(self.settings.get_bool("force_https", false).await?),
                "stop_register": i64::from(self.settings.get_bool("stop_register", false).await?),
                "app_name": self.settings.get_string("app_name", "XBoard").await?,
                "app_description": self.settings.get_string("app_description", "XBoard is best!").await?,
                "app_url": self.settings.get_opt_string("app_url").await?,
                "subscribe_url": self.settings.get_opt_string("subscribe_url").await?,
                "try_out_plan_id": self.settings.get_i64("try_out_plan_id", 0).await?,
                "try_out_hour": self.settings.get_i64("try_out_hour", 1).await?,
                "tos_url": self.settings.get_opt_string("tos_url").await?,
                "currency": self.settings.get_string("currency", "CNY").await?,
                "currency_symbol": self.settings.get_string("currency_symbol", "¥").await?,
                "ticket_must_wait_reply": self.settings.get_bool("ticket_must_wait_reply", false).await?,
            },
            "subscribe": {
                "plan_change_enable": self.settings.get_bool("plan_change_enable", true).await?,
                "reset_traffic_method": self.settings.get_i64("reset_traffic_method", 0).await?,
                "surplus_enable": self.settings.get_bool("surplus_enable", true).await?,
                "new_order_event_id": self.settings.get_i64("new_order_event_id", 0).await?,
                "renew_order_event_id": self.settings.get_i64("renew_order_event_id", 0).await?,
                "change_order_event_id": self.settings.get_i64("change_order_event_id", 0).await?,
                "show_info_to_server_enable": self.settings.get_bool("show_info_to_server_enable", false).await?,
                "show_protocol_to_server_enable": self.settings.get_bool("show_protocol_to_server_enable", false).await?,
                "default_remind_expire": self.settings.get_bool("default_remind_expire", true).await?,
                "default_remind_traffic": self.settings.get_bool("default_remind_traffic", true).await?,
                "subscribe_path": self.settings.get_string("subscribe_path", "s").await?,
            },
            "frontend": {
                "frontend_theme": self.settings.get_string("frontend_theme", "Xboard").await?,
                "frontend_theme_sidebar": self.settings.get_string("frontend_theme_sidebar", "light").await?,
                "frontend_theme_header": self.settings.get_string("frontend_theme_header", "dark").await?,
                "frontend_theme_color": self.settings.get_string("frontend_theme_color", "default").await?,
                "frontend_background_url": self.settings.get_opt_string("frontend_background_url").await?,
            },
            "server": {
                "server_token": self.settings.get_opt_string("server_token").await?,
                "server_pull_interval": self.settings.get_i64("server_pull_interval", 60).await?,
                "server_push_interval": self.settings.get_i64("server_push_interval", 60).await?,
                "device_limit_mode": self.settings.get_i64("device_limit_mode", 0).await?,
                "server_ws_enable": self.settings.get_bool("server_ws_enable", true).await?,
                "server_ws_url": self.settings.get_string("server_ws_url", "").await?,
                "redis_cache_enable": self.settings.get_bool(crate::settings::REDIS_CACHE_ENABLE_KEY, false).await?,
                "redis_cluster_enable": self.settings.get_bool(crate::settings::REDIS_CLUSTER_ENABLE_KEY, self.redis.cluster_mode()).await?,
            },
            "email": {
                "email_host": self.settings.get_opt_string("email_host").await?,
                "email_port": self.settings.get("email_port").await?,
                "email_username": self.settings.get_opt_string("email_username").await?,
                "email_password": self.settings.get_opt_string("email_password").await?,
                "email_encryption": self.settings.get_opt_string("email_encryption").await?,
                "email_from_address": self.settings.get_opt_string("email_from_address").await?,
                "remind_mail_enable": self.settings.get_bool("remind_mail_enable", false).await?,
            },
            "telegram": {
                "telegram_bot_enable": self.settings.get_bool("telegram_bot_enable", false).await?,
                "telegram_bot_token": self.settings.get_opt_string("telegram_bot_token").await?,
                "telegram_webhook_url": self.settings.get_opt_string("telegram_webhook_url").await?,
                "telegram_discuss_link": self.settings.get_opt_string("telegram_discuss_link").await?,
            },
            "app": {
                "windows_version": self.settings.get_string("windows_version", "").await?,
                "windows_download_url": self.settings.get_string("windows_download_url", "").await?,
                "macos_version": self.settings.get_string("macos_version", "").await?,
                "macos_download_url": self.settings.get_string("macos_download_url", "").await?,
                "android_version": self.settings.get_string("android_version", "").await?,
                "android_download_url": self.settings.get_string("android_download_url", "").await?,
            },
            "safe": {
                "email_verify": self.settings.get_bool("email_verify", false).await?,
                "safe_mode_enable": self.settings.get_bool("safe_mode_enable", false).await?,
                "secure_path": secure_path,
                "email_whitelist_enable": self.settings.get_bool("email_whitelist_enable", false).await?,
                "email_whitelist_suffix": self.settings.get("email_whitelist_suffix").await?.unwrap_or_else(|| json!(email_whitelist_default)),
                "email_gmail_limit_enable": self.settings.get_bool("email_gmail_limit_enable", false).await?,
                "captcha_enable": self.settings.get_bool("captcha_enable", false).await?,
                "captcha_type": self.settings.get_string("captcha_type", "recaptcha").await?,
                "recaptcha_key": self.settings.get_string("recaptcha_key", "").await?,
                "recaptcha_site_key": self.settings.get_string("recaptcha_site_key", "").await?,
                "recaptcha_v3_secret_key": self.settings.get_string("recaptcha_v3_secret_key", "").await?,
                "recaptcha_v3_site_key": self.settings.get_string("recaptcha_v3_site_key", "").await?,
                "recaptcha_v3_score_threshold": self.settings.get_string("recaptcha_v3_score_threshold", "0.5").await?,
                "turnstile_secret_key": self.settings.get_string("turnstile_secret_key", "").await?,
                "turnstile_site_key": self.settings.get_string("turnstile_site_key", "").await?,
                "register_limit_by_ip_enable": self.settings.get_bool("register_limit_by_ip_enable", false).await?,
                "register_limit_count": self.settings.get_i64("register_limit_count", 3).await?,
                "register_limit_expire": self.settings.get_i64("register_limit_expire", 60).await?,
                "password_limit_enable": self.settings.get_bool("password_limit_enable", true).await?,
                "password_limit_count": self.settings.get_i64("password_limit_count", 5).await?,
                "password_limit_expire": self.settings.get_i64("password_limit_expire", 60).await?,
                "recaptcha_enable": self.settings.get_bool("captcha_enable", false).await?,
            },
            "subscribe_template": {
                "subscribe_template_singbox": templates.get("singbox").cloned().unwrap_or_default(),
                "subscribe_template_clash": templates.get("clash").cloned().unwrap_or_default(),
                "subscribe_template_clashmeta": templates.get("clashmeta").cloned().unwrap_or_default(),
                "subscribe_template_stash": templates.get("stash").cloned().unwrap_or_default(),
                "subscribe_template_surge": templates.get("surge").cloned().unwrap_or_default(),
                "subscribe_template_surfboard": templates.get("surfboard").cloned().unwrap_or_default(),
            }
        });

        if let Some(k) = key.map(str::trim).filter(|s| !s.is_empty())
            && let Some(section) = mappings.get(k)
        {
            return Ok(json!({ k: section }));
        }
        Ok(mappings)
    }

    pub async fn save_config(&self, payload: HashMap<String, Value>) -> AppResult<bool> {
        let mut settings_batch = HashMap::new();
        let mut templates_to_save: Vec<(&'static str, String)> = Vec::new();
        let mut redis_toggle_req: Option<bool> = None;
        let mut redis_cluster_req: Option<bool> = None;

        for (raw_k, v) in payload {
            let k = raw_k.trim().to_ascii_lowercase();
            if k.is_empty() {
                continue;
            }
            match k.as_str() {
                "redis_cache_enable" | "redis_cluster_enable" => {
                    let parsed = match &v {
                        Value::Bool(b) => *b,
                        Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
                        Value::String(s) => matches!(
                            s.trim().to_ascii_lowercase().as_str(),
                            "1" | "true" | "yes" | "on"
                        ),
                        _ => false,
                    };
                    if k == "redis_cache_enable" {
                        redis_toggle_req = Some(parsed);
                    } else {
                        redis_cluster_req = Some(parsed);
                    }
                }
                "subscribe_template_singbox" => templates_to_save.push(("singbox", value_as_template_str(&v))),
                "subscribe_template_clash" => templates_to_save.push(("clash", value_as_template_str(&v))),
                "subscribe_template_clashmeta" => templates_to_save.push(("clashmeta", value_as_template_str(&v))),
                "subscribe_template_stash" => templates_to_save.push(("stash", value_as_template_str(&v))),
                "subscribe_template_surge" => templates_to_save.push(("surge", value_as_template_str(&v))),
                "subscribe_template_surfboard" => templates_to_save.push(("surfboard", value_as_template_str(&v))),
                "secure_path" => {
                    if let Some(s) = v.as_str()
                        && (s.len() < 8
                            || !s
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
                    {
                        return Err(AppError::validation(
                            "后台路径长度最小为8位，且只能包含字母、数字、下划线或中划线",
                        ));
                    }
                    settings_batch.insert(k, v);
                }
                "server_token" => {
                    if let Some(s) = v.as_str()
                        && !s.is_empty()
                        && s.len() < 16
                    {
                        return Err(AppError::validation("通讯密钥长度必须大于16位"));
                    }
                    settings_batch.insert(k, v);
                }
                "captcha_type" => {
                    if let Some(s) = v.as_str()
                        && !matches!(s, "recaptcha" | "turnstile" | "recaptcha-v3")
                    {
                        return Err(AppError::validation(
                            "人机验证类型只能选择 recaptcha、turnstile 或 recaptcha-v3",
                        ));
                    }
                    settings_batch.insert(k, v);
                }
                "app_url" | "tos_url" | "logo" | "telegram_webhook_url" | "telegram_discuss_link"
                | "frontend_background_url" | "windows_download_url" | "macos_download_url"
                | "android_download_url" => {
                    if let Some(s) = v.as_str()
                        && !s.trim().is_empty()
                        && validate_public_http_url(s.trim(), false).is_err()
                    {
                        return Err(AppError::validation(format!(
                            "{k} URL格式不正确，必须为合法 http(s):// 地址"
                        )));
                    }
                    settings_batch.insert(k, v);
                }
                "server_ws_url" => {
                    if let Some(s) = v.as_str()
                        && !s.trim().is_empty()
                    {
                        let parsed = url::Url::parse(s.trim()).map_err(|_| {
                            AppError::validation("server_ws_url URL格式不正确")
                        })?;
                        if !matches!(parsed.scheme(), "ws" | "wss" | "http" | "https") {
                            return Err(AppError::validation(
                                "server_ws_url 必须使用 ws(s):// 或 http(s):// 协议",
                            ));
                        }
                    }
                    settings_batch.insert(k, v);
                }
                "ai_enable" | "ai_user_daily_token_quota" | "ai_global_daily_token_quota"
                | "ai_user_daily_request_quota" | "ai_user_rate_per_minute"
                | "ai_retention_days" => {
                    return Err(AppError::validation("AI 设置请使用专用 AI 配置接口保存"));
                }
                _ => {
                    settings_batch.insert(k, v);
                }
            }
        }

        if let Some(enable_redis) = redis_toggle_req {
            self.set_redis_cache_enabled(enable_redis, redis_cluster_req)
                .await?;
        } else if let Some(cluster) = redis_cluster_req {
            if self.redis.is_enabled() {
                // Verify the new mode before persisting it while caching is live.
                self.set_redis_cache_enabled(true, Some(cluster)).await?;
            } else {
                let mut batch = HashMap::new();
                batch.insert(
                    crate::settings::REDIS_CLUSTER_ENABLE_KEY.to_string(),
                    Value::Bool(cluster),
                );
                self.settings.save_batch(&batch).await?;
                self.redis.set_cluster_mode(cluster);
            }
        }
        for (tpl_name, content) in templates_to_save {
            self.store
                .upsert_subscribe_template(tpl_name, &content)
                .await?;
        }
        if !settings_batch.is_empty() {
            self.settings.save_batch(&settings_batch).await?;
        }
        Ok(true)
    }

    pub async fn test_send_mail(&self, admin_email: &str) -> AppResult<Value> {
        let app_name = self.settings.get_string("app_name", "XBoard").await?;
        let app_url = self.settings.get_string("app_url", "").await?;
        let mut vars = HashMap::new();
        vars.insert("name".to_string(), app_name);
        vars.insert("content".to_string(), "This is xboard test email".to_string());
        vars.insert("url".to_string(), app_url);

        let error = self
            .mail
            .send_email(SendMailRequest {
                email: admin_email.to_string(),
                subject: "This is xboard test email".to_string(),
                template_name: "notify".to_string(),
                template_vars: vars,
            })
            .await?;

        Ok(json!({
            "email": admin_email,
            "subject": "This is xboard test email",
            "template_name": "notify",
            "error": error,
        }))
    }

    pub async fn set_telegram_webhook(
        &self,
        override_token: Option<&str>,
    ) -> AppResult<SetTelegramWebhookResult> {
        self.telegram.set_webhook(override_token).await
    }

    // --- Mail Templates ---
    pub async fn list_mail_templates(&self) -> AppResult<Vec<MailTemplateListItem>> {
        let db_rows = self.store.list_mail_templates().await?;
        let by_name: HashMap<String, _> = db_rows
            .into_iter()
            .map(|r| (r.name.clone(), r))
            .collect();

        Ok(MAIL_TEMPLATES_META
            .iter()
            .map(|meta| {
                let db = by_name.get(meta.name);
                MailTemplateListItem {
                    name: meta.name.to_string(),
                    label: meta.label.to_string(),
                    customized: db.is_some(),
                    subject: db.map(|d| d.subject.clone()),
                    updated_at: db.map(|d| d.updated_at),
                }
            })
            .collect())
    }

    pub async fn get_mail_template(&self, name: &str) -> AppResult<MailTemplateDetail> {
        let Some(meta) = find_mail_template_meta(name) else {
            return Err(AppError::NotFound("模板不存在".to_string()));
        };
        let app_name = self.settings.get_string("app_name", "XBoard").await?;
        let db = self.store.get_mail_template(name).await?;

        Ok(MailTemplateDetail {
            name: meta.name.to_string(),
            label: meta.label.to_string(),
            required_vars: meta.required_vars.iter().map(|s| (*s).to_string()).collect(),
            optional_vars: meta.optional_vars.iter().map(|s| (*s).to_string()).collect(),
            customized: db.is_some(),
            subject: db
                .as_ref()
                .map(|d| d.subject.clone())
                .unwrap_or_else(|| default_mail_subject(&app_name, name)),
            content: db
                .map(|d| d.content)
                .unwrap_or_else(|| default_mail_content(name)),
        })
    }

    pub async fn save_mail_template(&self, req: &MailTemplateSaveRequest) -> AppResult<bool> {
        let Some(meta) = find_mail_template_meta(&req.name) else {
            return Err(AppError::NotFound("模板不存在".to_string()));
        };
        if req.subject.trim().is_empty() || req.subject.chars().count() > 255 {
            return Err(AppError::validation("邮件主题不能为空且长度不能超过255字符"));
        }
        if req.content.trim().is_empty() {
            return Err(AppError::validation("邮件内容不能为空"));
        }
        let mut missing = Vec::new();
        for req_var in meta.required_vars {
            let needle = format!("{{{{{req_var}}}}}");
            if !req.content.contains(&needle) {
                missing.push(format!("缺少必要占位符: {needle}"));
            }
        }
        if !missing.is_empty() {
            return Err(AppError::validation(missing.join("; ")));
        }

        self.store
            .upsert_mail_template(&req.name, req.subject.trim(), &req.content)
            .await?;
        self.mail.invalidate_template(&req.name).await;
        Ok(true)
    }

    pub async fn reset_mail_template(&self, name: &str) -> AppResult<bool> {
        if find_mail_template_meta(name).is_none() {
            return Err(AppError::NotFound("模板不存在".to_string()));
        }
        self.store.delete_mail_template(name).await?;
        self.mail.invalidate_template(name).await;
        Ok(true)
    }

    pub async fn test_mail_template(
        &self,
        req: &MailTemplateTestRequest,
        fallback_email: &str,
    ) -> AppResult<bool> {
        if find_mail_template_meta(&req.name).is_none() {
            return Err(AppError::NotFound("模板不存在".to_string()));
        }
        let app_name = self.settings.get_string("app_name", "XBoard").await?;
        let app_url = self
            .settings
            .get_string("app_url", "https://example.com")
            .await?;
        let target_email = req
            .email
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_email);

        let mut vars = HashMap::new();
        vars.insert("name".to_string(), app_name.clone());
        vars.insert("url".to_string(), app_url.clone());
        match req.name.as_str() {
            "verify" => {
                vars.insert("code".to_string(), "123456".to_string());
            }
            "notify" => {
                vars.insert("content".to_string(), "这是一封测试通知邮件。".to_string());
            }
            "mailLogin" => {
                vars.insert("link".to_string(), format!("{app_url}/login?token=test-token"));
            }
            _ => {}
        }

        let subject = match req.name.as_str() {
            "verify" => format!("{app_name} - 验证码测试"),
            "notify" => format!("{app_name} - 通知测试"),
            "remindExpire" => format!("{app_name} - 到期提醒测试"),
            "remindTraffic" => format!("{app_name} - 流量提醒测试"),
            "mailLogin" => format!("{app_name} - 登录链接测试"),
            _ => format!("{app_name} - 邮件测试"),
        };

        let err = self
            .mail
            .send_email(SendMailRequest {
                email: target_email.to_string(),
                subject,
                template_name: req.name.clone(),
                template_vars: vars,
            })
            .await?;

        if let Some(msg) = err {
            return Err(AppError::business(500, 500, format!("发送失败: {msg}")));
        }
        Ok(true)
    }

    // --- Theme & Plugin & System ---
    pub async fn get_themes(&self) -> AppResult<ThemeListResponse> {
        let active = self.settings.get_string("frontend_theme", "Xboard").await?;
        Ok(ThemeListResponse {
            themes: json!({
                "Xboard": {
                    "name": "Xboard",
                    "version": "2.0.0-rust",
                    "description": "Xboard React 19 内置主题",
                    "config": self.get_theme_config("Xboard").await?,
                }
            }),
            active,
        })
    }

    pub async fn get_theme_config(&self, name: &str) -> AppResult<Value> {
        let key = format!("theme_{}_config", name.trim().to_ascii_lowercase());
        Ok(self
            .settings
            .get(&key)
            .await?
            .unwrap_or_else(|| json!({})))
    }

    pub async fn save_theme_config(&self, name: &str, config: Value) -> AppResult<Value> {
        let key = format!("theme_{}_config", name.trim().to_ascii_lowercase());
        self.settings.set(&key, config.clone()).await?;
        Ok(config)
    }

    pub fn plugin_types(&self) -> Vec<PluginTypeDto> {
        plugin_types()
    }

    pub async fn list_plugins(&self, filter_type: Option<&str>) -> AppResult<Vec<PluginInfoDto>> {
        let installed_rows = self.store.list_plugins().await?;
        let by_code: HashMap<String, _> = installed_rows
            .into_iter()
            .map(|r| (r.code.to_ascii_lowercase(), r))
            .collect();

        Ok(builtin_plugins()
            .iter()
            .filter(|spec| {
                filter_type
                    .map(|ft| ft.is_empty() || spec.plugin_type == ft)
                    .unwrap_or(true)
            })
            .map(|spec| build_plugin_info(spec, by_code.get(spec.code)))
            .collect())
    }

    pub async fn install_plugin(&self, code: &str) -> AppResult<bool> {
        let Some(spec) = find_builtin_plugin(code) else {
            return Err(AppError::NotFound("插件不存在".to_string()));
        };
        self.store
            .upsert_plugin(
                spec.code,
                spec.name,
                spec.plugin_type,
                spec.version,
                (spec.default_config)(),
            )
            .await?;
        Ok(true)
    }

    pub async fn uninstall_plugin(&self, code: &str) -> AppResult<bool> {
        if let Some(existing) = self.store.find_plugin(code).await?
            && existing.is_enabled
        {
            return Err(AppError::business(400, 400, "请先禁用插件后再卸载"));
        }
        self.store.delete_plugin(code).await
    }

    pub async fn set_plugin_enabled(&self, code: &str, enabled: bool) -> AppResult<bool> {
        let Some(spec) = find_builtin_plugin(code) else {
            return Err(AppError::NotFound("插件不存在".to_string()));
        };
        if self.store.find_plugin(spec.code).await?.is_none() {
            self.install_plugin(spec.code).await?;
        }
        self.store.set_plugin_enabled(spec.code, enabled).await
    }

    pub async fn get_plugin_config(&self, code: &str) -> AppResult<Value> {
        let Some(spec) = find_builtin_plugin(code) else {
            return Err(AppError::NotFound("插件不存在".to_string()));
        };
        if let Some(row) = self.store.find_plugin(spec.code).await?
            && let Some(cfg) = row.config
        {
            return Ok(cfg.0);
        }
        Ok((spec.default_config)())
    }

    pub async fn update_plugin_config(&self, code: &str, config: Value) -> AppResult<bool> {
        let Some(spec) = find_builtin_plugin(code) else {
            return Err(AppError::NotFound("插件不存在".to_string()));
        };
        if self.store.find_plugin(spec.code).await?.is_none() {
            self.install_plugin(spec.code).await?;
        }
        self.store.update_plugin_config(spec.code, config).await
    }

    pub async fn get_system_status(&self) -> SystemStatusDto {
        self.metrics.system_status().await
    }

    /// Returns the live status of optional Redis caching (`GET /system/redisCache`).
    pub async fn get_redis_cache_status(&self) -> AppResult<RedisCacheStatusDto> {
        let db_enabled = self
            .settings
            .get_bool(crate::settings::REDIS_CACHE_ENABLE_KEY, false)
            .await
            .unwrap_or(false);
        let cluster = self
            .settings
            .get_bool(
                crate::settings::REDIS_CLUSTER_ENABLE_KEY,
                self.redis.cluster_mode(),
            )
            .await
            .unwrap_or_else(|_| self.redis.cluster_mode());
        if db_enabled != self.redis.is_enabled() || cluster != self.redis.cluster_mode() {
            self.redis.sync_from_flags(db_enabled, cluster).await;
        }
        Ok(self.redis.status())
    }

    /// Live-toggles optional Redis caching and standalone/Cluster mode without restarting.
    /// Enabling always verifies connectivity first; any failure restores the previous mode and
    /// leaves PostgreSQL-only mode untouched.
    pub async fn set_redis_cache_enabled(
        &self,
        enabled: bool,
        cluster: Option<bool>,
    ) -> AppResult<RedisCacheStatusDto> {
        let previous_cluster = self.redis.cluster_mode();
        let target_cluster = cluster.unwrap_or(previous_cluster);
        if enabled && target_cluster && !self.redis.cluster_configured() {
            return Err(AppError::validation(
                "已选择 Redis Cluster，但未配置环境变量 REDIS_NODES，请先在部署配置中设置集群节点",
            ));
        }
        if enabled && !target_cluster && !self.redis.standalone_configured() {
            return Err(AppError::validation(
                "已选择单节点模式，但未配置环境变量 REDIS_URL，请先在部署配置中设置单节点地址",
            ));
        }

        if enabled {
            self.redis.set_cluster_mode(target_cluster);
            match self.redis.test_and_enable().await {
                Ok(status) => {
                    let mut batch = HashMap::new();
                    batch.insert(
                        crate::settings::REDIS_CACHE_ENABLE_KEY.to_string(),
                        Value::Bool(true),
                    );
                    if cluster.is_some() {
                        batch.insert(
                            crate::settings::REDIS_CLUSTER_ENABLE_KEY.to_string(),
                            Value::Bool(target_cluster),
                        );
                    }
                    self.settings.save_batch(&batch).await?;
                    Ok(status)
                }
                Err(err) => {
                    // Roll back the mode switch and reconnect with the previous configuration.
                    self.redis.set_cluster_mode(previous_cluster);
                    let still_enabled = self.redis.is_enabled();
                    self.redis
                        .sync_from_flags(still_enabled, previous_cluster)
                        .await;
                    Err(err)
                }
            }
        } else {
            let mut batch = HashMap::new();
            batch.insert(
                crate::settings::REDIS_CACHE_ENABLE_KEY.to_string(),
                Value::Bool(false),
            );
            if cluster.is_some() {
                batch.insert(
                    crate::settings::REDIS_CLUSTER_ENABLE_KEY.to_string(),
                    Value::Bool(target_cluster),
                );
            }
            self.settings.save_batch(&batch).await?;
            self.redis.set_cluster_mode(target_cluster);
            Ok(self.redis.disable())
        }
    }

    pub async fn get_queue_stats(&self) -> QueueStatsDto {
        self.metrics.queue_stats().await
    }

    pub async fn get_queue_workload(&self) -> Vec<QueueWorkloadItemDto> {
        self.metrics.queue_workload().await
    }

    pub async fn get_queue_masters(&self) -> Value {
        self.metrics.queue_masters().await
    }

    pub async fn get_failed_jobs(&self, query: &FailedJobsQuery) -> FailedJobsPageDto {
        self.metrics.failed_jobs(query).await
    }

    pub async fn get_audit_log(&self, query: &AuditLogQuery) -> AppResult<AuditLogPageDto> {
        let (data, total) = self.store.query_audit_logs(query).await?;
        Ok(AuditLogPageDto { data, total })
    }

    // =========================================================================
    // 2. Server Groups, Routes, Nodes & Machines
    // =========================================================================

    pub async fn list_server_groups(&self) -> AppResult<Vec<ServerGroupDto>> {
        self.store.list_server_groups().await
    }

    pub async fn save_server_group(&self, req: &ServerGroupSaveRequest) -> AppResult<bool> {
        if req.name.trim().is_empty() {
            return Err(AppError::validation("组名不能为空"));
        }
        self.store.save_server_group(req).await
    }

    pub async fn drop_server_group(&self, id: i64) -> AppResult<bool> {
        self.store.drop_server_group(id).await
    }

    pub async fn list_server_routes(&self) -> AppResult<Vec<ServerRouteDto>> {
        let rows = self.store.list_server_routes().await?;
        Ok(rows
            .into_iter()
            .map(|r: ServerRoute| ServerRouteDto {
                id: r.id,
                remarks: r.remarks,
                matches: r.matches.0,
                action: r.action,
                action_value: r.action_value,
                created_at: r.created_at,
                updated_at: r.updated_at,
            })
            .collect())
    }

    pub async fn save_server_route(&self, req: &ServerRouteSaveRequest) -> AppResult<bool> {
        if req.remarks.trim().is_empty() {
            return Err(AppError::validation("备注不能为空"));
        }
        if req.matches.is_empty() {
            return Err(AppError::validation("匹配值不能为空"));
        }
        if !matches!(req.action.as_str(), "block" | "direct" | "dns" | "proxy") {
            return Err(AppError::validation("动作类型参数有误"));
        }
        let ok = self.store.save_server_route(req).await?;
        self.node_registry.bump_config_cache_epoch();
        Ok(ok)
    }

    pub async fn drop_server_route(&self, id: i64) -> AppResult<bool> {
        let ok = self.store.drop_server_route(id).await?;
        self.node_registry.bump_config_cache_epoch();
        Ok(ok)
    }

    pub async fn get_nodes(&self) -> AppResult<Vec<AdminServerDto>> {
        let servers = self.store.list_servers().await?;
        let groups = self.store.list_server_groups().await?;
        let group_map: HashMap<i64, String> =
            groups.into_iter().map(|g| (g.id, g.name)).collect();
        let online_ids: HashSet<i64> = self
            .node_registry
            .connected_node_ids()
            .into_iter()
            .collect();

        Ok(servers
            .into_iter()
            .map(|s: Server| {
                let resolved_groups: Vec<ServerGroupBrief> = s
                    .group_ids
                    .0
                    .iter()
                    .filter_map(|v| {
                        v.as_i64()
                            .or_else(|| v.as_str().and_then(|st| st.parse::<i64>().ok()))
                    })
                    .filter_map(|gid| {
                        group_map.get(&gid).map(|name| ServerGroupBrief {
                            id: gid,
                            name: name.clone(),
                        })
                    })
                    .collect();
                let rate_str = format!(
                    "{}.{:02}",
                    s.rate_bps / 10_000,
                    (s.rate_bps.abs() % 10_000) / 100
                );
                AdminServerDto {
                    is_online: online_ids.contains(&s.id),
                    id: s.id,
                    server_type: s.server_type,
                    code: s.code,
                    parent_id: s.parent_id,
                    machine_id: s.machine_id,
                    group_ids: s.group_ids.0,
                    groups: resolved_groups,
                    route_ids: s.route_ids.0,
                    name: s.name,
                    rate: rate_str,
                    rate_bps: s.rate_bps,
                    rate_time_enable: s.rate_time_enable,
                    rate_time_ranges: s.rate_time_ranges.map(|j| j.0),
                    transfer_enable: s.transfer_enable,
                    u: s.u,
                    d: s.d,
                    tags: s.tags.0,
                    excludes: s.excludes.map(|j| j.0),
                    ips: s.ips.map(|j| j.0),
                    host: s.host,
                    port: s.port,
                    server_port: s.server_port,
                    protocol_settings: s.protocol_settings.0,
                    custom_outbounds: s.custom_outbounds.map(|j| j.0),
                    custom_routes: s.custom_routes.map(|j| j.0),
                    cert_config: s.cert_config.map(|j| j.0),
                    show: s.show,
                    enabled: s.enabled.unwrap_or(true),
                    sort: s.sort,
                    created_at: s.created_at,
                    updated_at: s.updated_at,
                }
            })
            .collect())
    }

    pub async fn save_server(&self, req: &ServerSaveRequest) -> AppResult<bool> {
        let server_type = req.server_type.parse::<ServerType>()?;
        if req.name.trim().is_empty() {
            return Err(AppError::validation("节点名称不能为空"));
        }
        if req.host.trim().is_empty() {
            return Err(AppError::validation("节点地址不能为空"));
        }
        let port_str = match &req.port {
            Value::String(s) => s.trim().to_string(),
            Value::Number(n) => n.to_string(),
            _ => return Err(AppError::validation("连接端口不能为空")),
        };
        if port_str.is_empty() {
            return Err(AppError::validation("连接端口不能为空"));
        }
        let rate_raw = match &req.rate {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.trim().to_string(),
            _ => return Err(AppError::validation("倍率格式不正确")),
        };
        let rate_bps = parse_decimal_str_scaled(&rate_raw, 4)
            .filter(|&v| v >= 0)
            .ok_or_else(|| AppError::validation("倍率格式不正确"))?;

        let protocol_settings = if req.protocol_settings.is_object() {
            req.protocol_settings.clone()
        } else {
            json!({})
        };
        validate_server_json_shapes(
            &protocol_settings,
            req.custom_outbounds.as_ref(),
            req.custom_routes.as_ref(),
        )?;

        let spec = NormalizedServerSave {
            id: req.id,
            server_type: server_type.as_str().to_string(),
            code: req.code.clone().filter(|c| !c.trim().is_empty()),
            parent_id: req.parent_id,
            machine_id: req.machine_id.filter(|&id| id > 0),
            group_ids: req.group_ids.clone(),
            route_ids: req.route_ids.clone(),
            name: req.name.trim().to_string(),
            rate_bps,
            rate_time_enable: req.rate_time_enable,
            rate_time_ranges: req.rate_time_ranges.clone(),
            transfer_enable: req.transfer_enable,
            tags: req.tags.clone(),
            excludes: req.excludes.clone(),
            ips: req.ips.clone(),
            host: req.host.trim().to_string(),
            port: port_str,
            server_port: req.server_port,
            protocol_settings,
            custom_outbounds: req.custom_outbounds.clone(),
            custom_routes: req.custom_routes.clone(),
            cert_config: req.cert_config.clone(),
            show: req.show.as_ref().is_some_and(value_to_bool),
            enabled: req.enabled.unwrap_or(true),
        };
        let ok = self.store.save_server(&spec).await?;
        self.node_registry.bump_config_cache_epoch();
        Ok(ok)
    }

    pub async fn quick_update_server(&self, req: &ServerQuickUpdateRequest) -> AppResult<bool> {
        let show = req.show.as_ref().map(value_to_bool);
        let machine_id = req.machine_id.map(|opt| opt.filter(|&id| id > 0));
        let ok = self
            .store
            .quick_update_server(req.id, show, machine_id, req.enabled)
            .await?;
        self.node_registry.bump_config_cache_epoch();
        Ok(ok)
    }

    pub async fn drop_server(&self, id: i64) -> AppResult<bool> {
        let ok = self.store.drop_server(id).await?;
        self.node_registry.bump_config_cache_epoch();
        Ok(ok)
    }

    pub async fn copy_server(&self, id: i64) -> AppResult<bool> {
        let ok = self.store.copy_server(id).await?;
        self.node_registry.bump_config_cache_epoch();
        Ok(ok)
    }

    pub async fn sort_servers(&self, items: &[SortItem]) -> AppResult<bool> {
        let ok = self.store.sort_servers(items).await?;
        self.node_registry.bump_config_cache_epoch();
        Ok(ok)
    }

    pub async fn batch_delete_servers(&self, ids: &[i64]) -> AppResult<bool> {
        if ids.is_empty() {
            return Err(AppError::business(400, 400, "请选择要删除的节点"));
        }
        let ok = self.store.batch_delete_servers(ids).await?;
        self.node_registry.bump_config_cache_epoch();
        Ok(ok)
    }

    pub async fn batch_update_servers(&self, req: &ServerBatchUpdateRequest) -> AppResult<bool> {
        if req.ids.is_empty() {
            return Err(AppError::business(400, 400, "请选择要更新的节点"));
        }
        let show = req.show.as_ref().map(value_to_bool);
        let machine_id = req.machine_id.map(|opt| opt.filter(|&id| id > 0));
        if show.is_none() && req.enabled.is_none() && machine_id.is_none() {
            return Err(AppError::business(400, 400, "没有可更新的字段"));
        }
        let ok = self
            .store
            .batch_update_servers(&req.ids, show, req.enabled, machine_id)
            .await?;
        self.node_registry.bump_config_cache_epoch();
        Ok(ok)
    }

    pub async fn reset_server_traffic(&self, id: i64) -> AppResult<bool> {
        self.store.reset_server_traffic(&[id]).await
    }

    pub async fn batch_reset_server_traffic(&self, ids: &[i64]) -> AppResult<bool> {
        if ids.is_empty() {
            return Err(AppError::business(400, 400, "请选择要重置的节点"));
        }
        self.store.reset_server_traffic(ids).await
    }

    pub fn generate_ech_key(&self, public_name: Option<&str>) -> AppResult<EchKeyPair> {
        let domain = public_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("ech.example.com");
        generate_ech_key_pair(domain)
    }

    // --- Machines ---
    pub async fn list_machines(&self) -> AppResult<Vec<ServerMachineDto>> {
        self.store.list_machines().await
    }

    pub async fn save_machine(
        &self,
        req: &ServerMachineSaveRequest,
        fallback_origin: Option<&str>,
    ) -> AppResult<Value> {
        if req.name.trim().is_empty() {
            return Err(AppError::validation("机器名称不能为空"));
        }
        if req.id.is_some() {
            self.store.save_machine(req, None).await?;
            return Ok(json!(true));
        }
        let token = format!("{}{}", random_hex_32(), random_hex_32());
        let created = self.store.save_machine(req, Some(&token)).await?;
        let install_command = self
            .build_machine_install_command(created.id, &created.token, fallback_origin)
            .await?;
        Ok(json!(ServerMachineCreatedDto {
            id: created.id,
            token: created.token,
            install_command,
        }))
    }

    pub async fn reset_machine_token(&self, id: i64) -> AppResult<MachineTokenDto> {
        let token = format!("{}{}", random_hex_32(), random_hex_32());
        if !self.store.update_machine_token(id, &token).await? {
            return Err(AppError::NotFound("机器不存在".to_string()));
        }
        Ok(MachineTokenDto { token })
    }

    pub async fn get_machine_token(&self, id: i64) -> AppResult<MachineTokenDto> {
        let machine = self
            .store
            .find_machine(id)
            .await?
            .ok_or_else(|| AppError::NotFound("机器不存在".to_string()))?;
        Ok(MachineTokenDto {
            token: machine.token,
        })
    }

    pub async fn get_machine_install_command(
        &self,
        id: i64,
        fallback_origin: Option<&str>,
    ) -> AppResult<MachineInstallCommandDto> {
        let machine = self
            .store
            .find_machine(id)
            .await?
            .ok_or_else(|| AppError::NotFound("机器不存在".to_string()))?;
        let command = self
            .build_machine_install_command(machine.id, &machine.token, fallback_origin)
            .await?;
        Ok(MachineInstallCommandDto { command })
    }

    async fn build_machine_install_command(
        &self,
        machine_id: i64,
        token: &str,
        fallback_origin: Option<&str>,
    ) -> AppResult<String> {
        let app_url = self.settings.get_string("app_url", "").await?;
        let panel_url = if !app_url.trim().is_empty() {
            app_url.trim().trim_end_matches('/').to_string()
        } else {
            fallback_origin
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|orig| validate_public_http_url(orig, false).ok())
                .map(|u| u.as_str().trim_end_matches('/').to_string())
                .unwrap_or_else(|| "http://127.0.0.1:7001".to_string())
        };
        Ok(format!(
            "curl -fsSL https://raw.githubusercontent.com/cedar2025/xboard-node/dev/install.sh | sudo bash -s -- --mode machine --panel {} --token {} --machine-id {machine_id}",
            shell_quote(&panel_url),
            shell_quote(token),
        ))
    }

    pub async fn drop_machine(&self, id: i64) -> AppResult<bool> {
        if !self.store.drop_machine(id).await? {
            return Err(AppError::NotFound("机器不存在".to_string()));
        }
        Ok(true)
    }

    pub async fn list_machine_nodes(&self, machine_id: i64) -> AppResult<Vec<ServerMachineNodeDto>> {
        self.store.list_machine_nodes(machine_id).await
    }

    pub async fn list_machine_history(
        &self,
        query: &MachineHistoryQuery,
    ) -> AppResult<Vec<MachineLoadHistoryItemDto>> {
        self.store.list_machine_history(query).await
    }

    // =========================================================================
    // 3. Plans
    // =========================================================================

    pub async fn list_plans(&self) -> AppResult<Vec<AdminPlanDto>> {
        let rows = self.store.list_plans().await?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let p = r.plan;
                AdminPlanDto {
                    id: p.id,
                    group_id: p.group_id,
                    group: p.group_id.and_then(|gid| {
                        r.group_name.map(|name| ServerGroupBrief { id: gid, name })
                    }),
                    transfer_enable: p.transfer_enable / GIB,
                    transfer_enable_bytes: p.transfer_enable,
                    name: p.name,
                    prices: p.prices.0,
                    sell: p.sell,
                    speed_limit: p.speed_limit,
                    device_limit: p.device_limit,
                    show: p.show,
                    sort: p.sort,
                    renew: p.renew,
                    content: p.content,
                    tags: p.tags.0,
                    reset_traffic_method: p.reset_traffic_method,
                    capacity_limit: p.capacity_limit,
                    users_count: r.users_count,
                    active_users_count: r.active_users_count,
                    created_at: p.created_at,
                    updated_at: p.updated_at,
                }
            })
            .collect())
    }

    pub async fn save_plan(&self, req: &PlanSaveRequest) -> AppResult<bool> {
        if req.name.trim().is_empty() || req.name.chars().count() > 255 {
            return Err(AppError::validation("套餐名称不能为空且不能超过255字符"));
        }
        if req.transfer_enable < 1 {
            return Err(AppError::validation("流量配额必须大于 0"));
        }
        let transfer_enable_bytes = req
            .transfer_enable
            .checked_mul(GIB)
            .ok_or_else(|| AppError::validation("流量配额超出最大允许范围"))?;

        let mut prices_cents = BTreeMap::new();
        for (raw_period, raw_price) in &req.prices {
            let period = PlanPeriod::parse_flexible(raw_period)
                .ok_or_else(|| AppError::validation(format!("不支持的订阅周期: {raw_period}")))?;
            if raw_price.is_null()
                || raw_price.as_str().is_some_and(|s| s.trim().is_empty())
            {
                continue;
            }
            let cents = parse_yuan_value_to_cents(raw_price)
                .ok_or_else(|| AppError::validation("价格必须是数字格式"))?;
            if cents < 0 {
                return Err(AppError::validation("价格不能为负数"));
            }
            if cents > 0 {
                prices_cents.insert(period.as_key().to_string(), cents);
            }
        }

        let spec = NormalizedPlanSave {
            id: req.id,
            name: req.name.trim().to_string(),
            content: req.content.clone(),
            reset_traffic_method: req.reset_traffic_method,
            transfer_enable_bytes,
            prices_cents,
            group_id: req.group_id,
            speed_limit: req.speed_limit,
            device_limit: req.device_limit,
            capacity_limit: req.capacity_limit,
            tags: req.tags.clone(),
            force_update: req.force_update,
        };
        self.store.save_plan(&spec).await
    }

    pub async fn quick_update_plan(&self, req: &PlanQuickUpdateRequest) -> AppResult<bool> {
        self.store
            .quick_update_plan(req.id, req.show, req.renew, req.sell)
            .await
    }

    pub async fn drop_plan(&self, id: i64) -> AppResult<bool> {
        self.store.drop_plan(id).await
    }

    pub async fn sort_plans(&self, ids: &[i64]) -> AppResult<bool> {
        self.store.sort_plans(ids).await
    }

    // =========================================================================
    // 4. Orders
    // =========================================================================

    fn map_order_dto(order: Order, plan_name: Option<String>) -> AdminOrderItemDto {
        let plan_id = order.plan_id;
        AdminOrderItemDto {
            id: order.id,
            invite_user_id: order.invite_user_id,
            user_id: order.user_id,
            plan_id,
            plan: plan_name.map(|name| PlanBriefDto { id: plan_id, name }),
            coupon_id: order.coupon_id,
            payment_id: order.payment_id,
            order_type: order.order_type,
            period: to_legacy_period(&order.period).to_string(),
            trade_no: order.trade_no,
            callback_no: order.callback_no,
            manual_paid: order.manual_paid,
            total_amount: order.total_amount,
            handling_amount: order.handling_amount,
            discount_amount: order.discount_amount,
            surplus_amount: order.surplus_amount,
            surplus_credit: order.surplus_credit,
            balance_amount: order.balance_amount,
            surplus_order_ids: order.surplus_order_ids.map(|j| j.0),
            status: order.status,
            commission_status: order.commission_status,
            commission_balance: order.commission_balance,
            actual_commission_balance: order.actual_commission_balance,
            paid_at: order.paid_at,
            created_at: order.created_at,
            updated_at: order.updated_at,
        }
    }

    pub async fn fetch_orders(
        &self,
        query: &AdminOrderQuery,
    ) -> AppResult<PaginatedData<AdminOrderItemDto>> {
        let current = query.current.unwrap_or(1).max(1);
        let page_size = query.page_size.unwrap_or(10).clamp(1, 200);
        let (rows, total) = self.store.query_orders(query).await?;
        let data = rows
            .into_iter()
            .map(|r| Self::map_order_dto(r.order, r.plan_name))
            .collect();
        Ok(PaginatedData::new(total, current, page_size, data))
    }

    pub async fn order_detail(&self, id: i64) -> AppResult<AdminOrderDetailDto> {
        let rec = self
            .store
            .find_order_detail(id)
            .await?
            .ok_or_else(|| AppError::business(404, 400202, "订单不存在"))?;
        let plan_name = rec.plan.as_ref().map(|p| p.name.clone());
        let order_dto = Self::map_order_dto(rec.order, plan_name);
        let surplus_orders = rec
            .surplus_orders
            .into_iter()
            .map(|o| Self::map_order_dto(o, None))
            .collect();

        Ok(AdminOrderDetailDto {
            order: order_dto,
            user: rec.user.and_then(|u| serde_json::to_value(u).ok()),
            invite_user: rec.invite_user.and_then(|u| serde_json::to_value(u).ok()),
            surplus_orders,
        })
    }

    pub async fn mark_order_paid(&self, trade_no: &str) -> AppResult<bool> {
        self.ops.paid_manual(trade_no).await
    }

    pub async fn cancel_order(&self, trade_no: &str) -> AppResult<bool> {
        self.ops.cancel(trade_no).await
    }

    pub async fn update_order_commission(
        &self,
        req: &OrderUpdateCommissionRequest,
    ) -> AppResult<bool> {
        if !matches!(
            req.commission_status,
            crate::services::admin_ops::COMMISSION_STATUS_PENDING
                | crate::services::admin_ops::COMMISSION_STATUS_ISSUING
                | crate::services::admin_ops::COMMISSION_STATUS_INVALID
        ) {
            return Err(AppError::validation(
                "非法的目标佣金状态（仅支持 0=待确认、1=发放中、3=已驳回）",
            ));
        }
        let updated = self
            .store
            .update_order_commission_status(&req.trade_no, req.commission_status)
            .await?;
        if !updated {
            return Err(AppError::business(404, 400202, "订单不存在"));
        }
        Ok(true)
    }

    pub async fn assign_order(&self, req: &AdminOrderAssignRequest) -> AppResult<String> {
        self.ops.assign_order(req).await
    }

    // =========================================================================
    // 5. Users
    // =========================================================================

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
        let clean = sub_path.trim().trim_matches('/');
        if clean.is_empty() {
            format!("{base}/api/v1/client/subscribe?token={token}")
        } else {
            format!("{base}/{clean}/{token}")
        }
    }

    async fn map_user_dto(&self, rel: UserWithRelations) -> AdminUserDto {
        let u = rel.user;
        let subscribe_url = self.build_subscribe_url(&u.token).await;
        let total_used = u.total_used_traffic();
        let balance_yuan = (u.balance as f64) / 100.0;
        let comm_yuan = (u.commission_balance as f64) / 100.0;
        let group_id = u.group_id;
        let plan_id = u.plan_id;
        let invite_user_id = u.invite_user_id;

        AdminUserDto {
            id: u.id,
            invite_user_id,
            invite_user: invite_user_id.and_then(|iid| {
                rel.invite_user_email
                    .map(|email| UserInviteBriefDto { id: iid, email })
            }),
            telegram_id: u.telegram_id,
            email: u.email,
            balance: balance_yuan,
            balance_cents: u.balance,
            discount: u.discount,
            commission_type: u.commission_type,
            commission_rate: u.commission_rate,
            commission_balance: comm_yuan,
            commission_balance_cents: u.commission_balance,
            t: u.t,
            u: u.u,
            d: u.d,
            total_used,
            transfer_enable: u.transfer_enable,
            banned: u.banned,
            is_admin: u.is_admin,
            is_staff: u.is_staff,
            last_login_at: u.last_login_at,
            last_login_ip: u.last_login_ip,
            uuid: u.uuid,
            group_id,
            group: group_id.and_then(|gid| {
                rel.group_name
                    .map(|name| ServerGroupBrief { id: gid, name })
            }),
            plan_id,
            plan: plan_id.and_then(|pid| rel.plan_name.map(|name| PlanBriefDto { id: pid, name })),
            speed_limit: u.speed_limit,
            device_limit: u.device_limit,
            online_count: u.online_count,
            last_online_at: u.last_online_at,
            remind_expire: u.remind_expire,
            remind_traffic: u.remind_traffic,
            token: u.token,
            subscribe_url,
            expired_at: u.expired_at,
            next_reset_at: u.next_reset_at,
            remarks: u.remarks,
            created_at: u.created_at,
            updated_at: u.updated_at,
        }
    }

    pub fn resolve_bulk_scope(req: &AdminUserBulkScopeRequest) -> AppResult<BulkScope> {
        let scope = match req.scope.as_deref() {
            Some("selected") => BulkScope::Selected,
            Some("filtered") => BulkScope::Filtered,
            Some("all") => BulkScope::All,
            _ => {
                if !req.user_ids.is_empty() {
                    BulkScope::Selected
                } else if !req.filter.is_empty() {
                    BulkScope::Filtered
                } else {
                    BulkScope::All
                }
            }
        };
        if scope == BulkScope::Selected && req.user_ids.is_empty() {
            return Err(AppError::validation("user_ids不能为空"));
        }
        if scope == BulkScope::Filtered {
            if req.filter.is_empty() {
                return Err(AppError::validation(
                    "filtered scope 需要至少一个有效筛选条件",
                ));
            }
            pg_store::validate_user_filters(&req.filter)?;
        }
        Ok(scope)
    }

    pub async fn fetch_users(
        &self,
        query: &AdminUserQuery,
    ) -> AppResult<PaginatedData<AdminUserDto>> {
        let current = query.current.unwrap_or(1).max(1);
        let page_size = query.page_size.unwrap_or(10).clamp(1, 200);
        let (rows, total) = self.store.query_users(query).await?;
        let mut data = Vec::with_capacity(rows.len());
        for rel in rows {
            data.push(self.map_user_dto(rel).await);
        }
        Ok(PaginatedData::new(total, current, page_size, data))
    }

    pub async fn get_user_info_by_id(&self, id: i64) -> AppResult<AdminUserDto> {
        let rel = self
            .store
            .find_user_by_id(id)
            .await?
            .ok_or_else(|| AppError::business(404, 400202, "用户不存在"))?;
        Ok(self.map_user_dto(rel).await)
    }

    pub async fn update_user(&self, req: &AdminUserUpdateRequest) -> AppResult<bool> {
        let existing = self
            .store
            .find_user_by_id(req.id)
            .await?
            .ok_or_else(|| AppError::business(404, 400202, "用户不存在"))?;

        let mut spec = NormalizedUserUpdate {
            id: req.id,
            transfer_enable: req.transfer_enable,
            expired_at: req
                .expired_at
                .map(|opt| opt.and_then(|ts| DateTime::from_timestamp(ts, 0))),
            banned: req.banned,
            commission_rate: req.commission_rate,
            discount: req.discount,
            is_admin: req.is_admin,
            is_staff: req.is_staff,
            u: req.u,
            d: req.d,
            commission_type: req.commission_type,
            remarks: req.remarks.clone(),
            speed_limit: req.speed_limit,
            device_limit: req.device_limit,
            ..Default::default()
        };

        if let Some(ref raw_email) = req.email {
            let norm = normalize_provisioned_email(raw_email)
                .ok_or_else(|| AppError::validation("邮箱需要包含本地部分和域名"))?;
            if let Some(other) = self.store.find_user_by_email(&norm).await?
                && other.id != existing.user.id
            {
                return Err(AppError::business(400, 400201, "邮箱已被使用"));
            }
            spec.email = Some(norm);
        }

        if let Some(ref pw) = req.password
            && !pw.is_empty()
        {
            validate_new_password(pw)?;
            spec.password_hash = Some(hash_password_argon2_async(pw).await?);
        }

        if let Some(opt_pid) = req.plan_id {
            if let Some(pid) = opt_pid {
                let plan = self
                    .store
                    .find_plan(pid)
                    .await?
                    .ok_or_else(|| AppError::business(404, 400202, "订阅计划不存在"))?;
                spec.plan_id = Some(Some(plan.id));
                spec.group_id = Some(plan.group_id);
            } else {
                spec.plan_id = Some(None);
                spec.group_id = Some(None);
            }
        }

        if let Some(ref inv_email) = req.invite_user_email {
            if inv_email.trim().is_empty() {
                spec.invite_user_id = Some(None);
            } else if let Some(inviter) = self.store.find_user_by_email(inv_email).await? {
                if inviter.id == existing.user.id {
                    return Err(AppError::validation("邀请关系不能指向自身"));
                }
                spec.invite_user_id = Some(Some(inviter.id));
            } else {
                spec.invite_user_id = Some(None);
            }
        }

        if let Some(ref bal) = req.balance {
            spec.balance_cents = Some(
                parse_yuan_value_to_cents(bal)
                    .ok_or_else(|| AppError::validation("余额格式不正确"))?,
            );
        }
        if let Some(ref cbal) = req.commission_balance {
            spec.commission_balance_cents = Some(
                parse_yuan_value_to_cents(cbal)
                    .ok_or_else(|| AppError::validation("佣金格式不正确"))?,
            );
        }

        if let Some(Some(r)) = req.commission_rate
            && !(0..=100).contains(&r)
        {
            return Err(AppError::validation("推荐返利比例范围须在0-100之间"));
        }
        if let Some(Some(d)) = req.discount
            && !(0..=100).contains(&d)
        {
            return Err(AppError::validation("专属折扣比例范围须在0-100之间"));
        }

        let revoke_sessions = req.banned == Some(true)
            || spec.password_hash.is_some()
            || req.is_admin == Some(false)
            || req.is_staff == Some(false);
        let updated = self.store.update_user(&spec, revoke_sessions).await?;
        if let Some(ref auth) = self.auth {
            auth.invalidate_user(spec.id).await;
        }
        self.node_registry.bump_users_cache_epoch();
        Ok(updated)
    }

    pub async fn generate_users(
        &self,
        req: &AdminUserGenerateRequest,
    ) -> AppResult<AdminUserGenerateOutcome> {
        let suffix = req.email_suffix.trim().trim_start_matches('@');
        if suffix.is_empty() {
            return Err(AppError::validation("邮箱后缀不能为空"));
        }
        let count = req.generate_count.unwrap_or(0);
        if count > 500 {
            return Err(AppError::validation("生成数量最大为500个"));
        }

        let plan = if let Some(pid) = req.plan_id {
            Some(
                self.store
                    .find_plan(pid)
                    .await?
                    .ok_or_else(|| AppError::business(404, 400202, "订阅计划不存在"))?,
            )
        } else {
            None
        };

        let remind_expire = self.settings.get_bool("default_remind_expire", true).await?;
        let remind_traffic = self
            .settings
            .get_bool("default_remind_traffic", true)
            .await?;
        let expired_at = req
            .expired_at
            .and_then(|ts| DateTime::from_timestamp(ts, 0));

        let prefix_opt = req
            .email_prefix
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let is_single = prefix_opt.is_some() && count == 0;
        let emails: Vec<String> = if let Some(prefix) = prefix_opt {
            if count == 0 {
                let email = validate_and_normalize_email(&format!("{prefix}@{suffix}"))
                    .ok_or_else(|| {
                        AppError::validation("生成邮箱格式无效或规范化后长度超过64个字符")
                    })?;
                if self.store.find_user_by_email(&email).await?.is_some() {
                    return Err(AppError::business(400, 400201, "邮箱已存在于系统中"));
                }
                vec![email]
            } else {
                let mut list = Vec::with_capacity(count as usize);
                for i in 1..=count {
                    let email = validate_and_normalize_email(&format!("{prefix}_{i}@{suffix}"))
                        .ok_or_else(|| {
                            AppError::validation("生成邮箱格式无效或规范化后长度超过64个字符")
                        })?;
                    list.push(email);
                }
                let existing = self.store.find_existing_emails(&list).await?;
                if let Some(dup) = list.iter().find(|e| existing.contains(*e)) {
                    return Err(AppError::business(
                        400,
                        400201,
                        format!("邮箱 {dup} 已存在于系统中"),
                    ));
                }
                list
            }
        } else {
            if count == 0 {
                return Err(AppError::validation("请提供 email_prefix 或 generate_count"));
            }
            let mut list = Vec::with_capacity(count as usize);
            for _ in 0..count {
                let email =
                    validate_and_normalize_email(&format!("{}@{suffix}", random_alphanum(6)))
                        .ok_or_else(|| {
                            AppError::validation("生成邮箱格式无效或规范化后长度超过64个字符")
                        })?;
                list.push(email);
            }
            list
        };

        let mut plain_pairs = Vec::with_capacity(emails.len());
        for email in emails {
            let plain_pw = req
                .password
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&email)
                .to_string();
            validate_new_password(&plain_pw)?;
            plain_pairs.push((email, plain_pw));
        }

        // Compute Argon2 hashes with bounded concurrency (8 workers) instead of serial blocking
        use futures_util::stream::{self, StreamExt};
        let hashed: Vec<AppResult<(String, String, String)>> = stream::iter(plain_pairs)
            .map(|(email, plain_pw)| async move {
                let pw_hash = hash_password_argon2_async(&plain_pw).await?;
                Ok((email, plain_pw, pw_hash))
            })
            .buffered(8)
            .collect()
            .await;

        let mut specs = Vec::with_capacity(hashed.len());
        for item in hashed {
            let (email, plain_pw, pw_hash) = item?;
            specs.push(GeneratedUserSpec {
                email,
                password_hash: pw_hash,
                plain_password: plain_pw,
                uuid: Uuid::new_v4(),
                token: random_hex_32(),
                plan_id: plan.as_ref().map(|p| p.id),
                group_id: plan.as_ref().and_then(|p| p.group_id),
                transfer_enable: plan.as_ref().map(|p| p.transfer_enable).unwrap_or(0),
                speed_limit: plan.as_ref().and_then(|p| p.speed_limit),
                device_limit: plan.as_ref().and_then(|p| p.device_limit),
                expired_at,
                remind_expire,
                remind_traffic,
            });
        }

        let created = self.store.create_generated_users(&specs).await?;
        if is_single {
            return Ok(AdminUserGenerateOutcome::SingleCreated);
        }

        let mut dtos = Vec::with_capacity(created.len());
        for (user, spec) in created.iter().zip(specs.iter()) {
            let subscribe_url = self.build_subscribe_url(&user.token).await;
            dtos.push(GeneratedUserDto {
                email: user.email.clone(),
                password: spec.plain_password.clone(),
                expired_at: user
                    .expired_at
                    .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
                    .unwrap_or_else(|| "长期有效".to_string()),
                uuid: user.uuid,
                created_at: user.created_at.format("%Y-%m-%d %H:%M:%S").to_string(),
                subscribe_url,
            });
        }

        if req.download_csv {
            let mut csv = String::from("\u{FEFF}账号,密码,过期时间,UUID,创建时间,订阅地址\r\n");
            for item in &dtos {
                csv.push_str(&format!(
                    "{},{},{},{},{},{}\r\n",
                    csv_escape(&item.email),
                    csv_escape(&item.password),
                    csv_escape(&item.expired_at),
                    item.uuid,
                    csv_escape(&item.created_at),
                    csv_escape(&item.subscribe_url),
                ));
            }
            return Ok(AdminUserGenerateOutcome::BatchCsv(csv));
        }

        Ok(AdminUserGenerateOutcome::BatchJson(dtos))
    }

    pub async fn dump_users_csv(&self, req: &AdminUserBulkScopeRequest) -> AppResult<String> {
        let scope = Self::resolve_bulk_scope(req)?;
        let mut csv = String::from("\u{FEFF}邮箱,余额,推广佣金,总流量,剩余流量,套餐到期时间,订阅计划,订阅地址\r\n");

        const CHUNK_SIZE: i64 = 1000;
        let mut last_id: i64 = 0;
        loop {
            let users = self
                .store
                .list_users_by_scope_page(scope, req, last_id, CHUNK_SIZE)
                .await?;
            let page_len = users.len() as i64;
            if let Some(last) = users.last() {
                if last.user.id <= last_id {
                    break;
                }
                last_id = last.user.id;
            }
            for rel in users {
                let u = &rel.user;
                let sub_url = self.build_subscribe_url(&u.token).await;
                let bal = crate::services::telegram::cents_to_yuan_string(u.balance);
                let comm = crate::services::telegram::cents_to_yuan_string(u.commission_balance);
                let total_tf = format_traffic_bytes(u.transfer_enable);
                let rem_tf = format_traffic_bytes(u.remaining_traffic());
                let exp = u
                    .expired_at
                    .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
                    .unwrap_or_else(|| "长期有效".to_string());
                let plan_name = rel.plan_name.as_deref().unwrap_or("无订阅");

                csv.push_str(&format!(
                    "{},{},{},{},{},{},{},{}\r\n",
                    csv_escape(&u.email),
                    bal,
                    comm,
                    csv_escape(&total_tf),
                    csv_escape(&rem_tf),
                    csv_escape(&exp),
                    csv_escape(plan_name),
                    csv_escape(&sub_url),
                ));
            }
            if page_len < CHUNK_SIZE {
                break;
            }
        }
        Ok(csv)
    }

    pub async fn send_mass_mail(&self, req: &AdminUserSendMailRequest) -> AppResult<usize> {
        if req.subject.trim().is_empty() || req.content.trim().is_empty() {
            return Err(AppError::validation("主题和内容不能为空"));
        }
        let scope_req = AdminUserBulkScopeRequest {
            scope: req.scope.clone(),
            user_ids: req.user_ids.clone(),
            filter: req.filter.clone(),
            sort: req.sort.clone(),
        };
        let scope = Self::resolve_bulk_scope(&scope_req)?;

        let app_name = self.settings.get_string("app_name", "XBoard").await?;
        let app_url = self.settings.get_string("app_url", "").await?;
        let now_str = Utc::now().format("%Y-%m-%d %H:%M:%S").to_string();

        use futures_util::stream::{self, StreamExt};
        const CHUNK_SIZE: i64 = 1000;
        let mut last_id: i64 = 0;
        let mut sent_count = 0usize;

        loop {
            let users = self
                .store
                .list_users_by_scope_page(scope, &scope_req, last_id, CHUNK_SIZE)
                .await?;
            let page_len = users.len() as i64;
            if let Some(last) = users.last() {
                if last.user.id <= last_id {
                    break;
                }
                last_id = last.user.id;
            }
            if users.is_empty() {
                break;
            }

            let mail_requests: Vec<SendMailRequest> = users
                .into_iter()
                .map(|rel| {
                    let u = &rel.user;
                    let mut placeholders = HashMap::new();
                    placeholders.insert("app.name".to_string(), app_name.clone());
                    placeholders.insert("app.url".to_string(), app_url.clone());
                    placeholders.insert("now".to_string(), now_str.clone());
                    placeholders.insert("user.id".to_string(), u.id.to_string());
                    placeholders.insert("user.email".to_string(), u.email.clone());
                    placeholders.insert("user.uuid".to_string(), u.uuid.to_string());
                    placeholders.insert(
                        "user.plan_name".to_string(),
                        rel.plan_name.clone().unwrap_or_default(),
                    );
                    placeholders.insert(
                        "user.expired_at".to_string(),
                        u.expired_at
                            .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
                            .unwrap_or_default(),
                    );
                    placeholders.insert(
                        "user.transfer_enable".to_string(),
                        u.transfer_enable.to_string(),
                    );
                    placeholders.insert(
                        "user.transfer_used".to_string(),
                        u.total_used_traffic().to_string(),
                    );
                    placeholders.insert(
                        "user.transfer_left".to_string(),
                        u.remaining_traffic().to_string(),
                    );

                    let rendered_subject = render_placeholders(&req.subject, &placeholders);
                    let rendered_content = render_placeholders(&req.content, &placeholders);

                    let mut tpl_vars = HashMap::new();
                    tpl_vars.insert("name".to_string(), app_name.clone());
                    tpl_vars.insert("url".to_string(), app_url.clone());
                    tpl_vars.insert("content".to_string(), rendered_content);

                    SendMailRequest {
                        email: u.email.clone(),
                        subject: rendered_subject,
                        template_name: "notify".to_string(),
                        template_vars: tpl_vars,
                    }
                })
                .collect();

            // Dispatch with bounded concurrency (8 workers) per page and ONLY count mails whose SMTP
            // delivery genuinely succeeded (`Ok(None)`, not `Ok(Some(smtp_err))` or `Err(_)`).
            let mail_svc = self.mail.clone();
            let outcomes: Vec<bool> = stream::iter(mail_requests)
                .map(move |mail_req| {
                    let svc = mail_svc.clone();
                    async move { matches!(svc.send_email(mail_req).await, Ok(None)) }
                })
                .buffer_unordered(8)
                .collect()
                .await;

            sent_count += outcomes.into_iter().filter(|&ok| ok).count();
            if page_len < CHUNK_SIZE {
                break;
            }
        }
        Ok(sent_count)
    }

    pub async fn ban_users(&self, req: &AdminUserBulkScopeRequest) -> AppResult<usize> {
        let scope = Self::resolve_bulk_scope(req)?;
        let banned_ids = self.store.ban_users_by_scope(scope, req).await?;
        if let Some(ref auth) = self.auth {
            use futures_util::stream::{self, StreamExt};

            // Invalidate concurrently: bulk bans must not wait for one Pub/Sub publish per user.
            stream::iter(banned_ids.iter().copied().map(|uid| {
                let auth = auth.clone();
                async move { auth.invalidate_user(uid).await }
            }))
            .buffer_unordered(16)
            .collect::<Vec<()>>()
            .await;
        }
        if !banned_ids.is_empty() {
            self.node_registry.bump_users_cache_epoch();
        }
        Ok(banned_ids.len())
    }

    pub async fn reset_user_secret(&self, id: i64) -> AppResult<bool> {
        let ok = self
            .store
            .reset_user_secret(id, &random_hex_32(), Uuid::new_v4())
            .await?;
        if !ok {
            return Err(AppError::business(404, 400202, "用户不存在"));
        }
        if let Some(ref auth) = self.auth {
            auth.invalidate_user(id).await;
        }
        self.node_registry.bump_users_cache_epoch();
        Ok(true)
    }

    pub async fn set_invite_user(&self, req: &AdminSetInviteUserRequest) -> AppResult<bool> {
        if self.store.find_user_by_id(req.id).await?.is_none() {
            return Err(AppError::business(404, 400202, "用户不存在"));
        }
        if let Some(parent_id) = req.invite_user_id {
            if parent_id == req.id {
                return Err(AppError::validation("邀请关系不能形成循环"));
            }
            if self.store.find_user_by_id(parent_id).await?.is_none() {
                return Err(AppError::validation("邀请人不存在"));
            }
            // Traverse ancestor chain to prevent cycles (`UserController::setInviteUser`)
            let mut visited = HashSet::new();
            visited.insert(req.id);
            let mut cursor = Some(parent_id);
            while let Some(cur) = cursor {
                if !visited.insert(cur) {
                    return Err(AppError::validation("邀请关系不能形成循环"));
                }
                cursor = self
                    .store
                    .find_user_by_id(cur)
                    .await?
                    .and_then(|u| u.user.invite_user_id);
            }
        }
        self.store.set_user_invite(req.id, req.invite_user_id).await
    }

    pub async fn destroy_user(&self, id: i64) -> AppResult<bool> {
        if !self.store.destroy_user(id).await? {
            return Err(AppError::business(404, 400202, "用户不存在"));
        }
        if let Some(ref auth) = self.auth {
            auth.invalidate_user(id).await;
        }
        Ok(true)
    }

    // =========================================================================
    // 6. Coupons
    // =========================================================================

    fn map_coupon_dto(c: Coupon) -> AdminCouponDto {
        AdminCouponDto {
            id: c.id,
            code: c.code,
            name: c.name,
            coupon_type: c.coupon_type,
            value: c.value,
            show: c.show,
            limit_use: c.limit_use,
            limit_use_with_user: c.limit_use_with_user,
            limit_plan_ids: c.limit_plan_ids.map(|j| j.0),
            limit_period: c.limit_period.map(|j| j.0),
            started_at: c.started_at,
            ended_at: c.ended_at,
            created_at: c.created_at,
            updated_at: c.updated_at,
        }
    }

    pub async fn fetch_coupons(
        &self,
        query: &AdminCouponQuery,
    ) -> AppResult<PaginatedData<AdminCouponDto>> {
        let current = query.current.unwrap_or(1).max(1);
        let page_size = query.page_size.unwrap_or(10).clamp(1, 200);
        let (rows, total) = self.store.query_coupons(query).await?;
        let data = rows.into_iter().map(Self::map_coupon_dto).collect();
        Ok(PaginatedData::new(total, current, page_size, data))
    }

    pub async fn generate_coupon(
        &self,
        req: &CouponGenerateRequest,
    ) -> AppResult<CouponGenerateOutcome> {
        if req.name.trim().is_empty() {
            return Err(AppError::validation("名称不能为空"));
        }
        if !matches!(req.coupon_type, 1 | 2) {
            return Err(AppError::validation("类型格式有误"));
        }
        let started_at = DateTime::from_timestamp(req.started_at, 0)
            .ok_or_else(|| AppError::validation("开始时间格式有误"))?;
        let ended_at = DateTime::from_timestamp(req.ended_at, 0)
            .ok_or_else(|| AppError::validation("结束时间格式有误"))?;

        if let Some(count) = req.generate_count
            && count > 0
        {
            if count > 500 {
                return Err(AppError::validation("生成数量最大为500个"));
            }
            let now = Utc::now();
            let mut specs = Vec::with_capacity(count as usize);
            for _ in 0..count {
                specs.push(NewCouponSpec {
                    code: random_alphanum(8),
                    name: req.name.trim().to_string(),
                    coupon_type: req.coupon_type,
                    value: req.value,
                    show: true,
                    limit_use: req.limit_use,
                    limit_use_with_user: req.limit_use_with_user,
                    limit_plan_ids: req.limit_plan_ids.clone(),
                    limit_period: req.limit_period.clone(),
                    started_at,
                    ended_at,
                });
            }
            self.store.insert_coupons_batch(&specs).await?;

            let mut csv = String::from(
                "名称,类型,金额或比例,开始时间,结束时间,可用次数,可用于订阅,券码,生成时间\r\n",
            );
            let start_s = started_at.format("%Y-%m-%d %H:%M:%S").to_string();
            let end_s = ended_at.format("%Y-%m-%d %H:%M:%S").to_string();
            let create_s = now.format("%Y-%m-%d %H:%M:%S").to_string();
            let type_s = if req.coupon_type == 1 { "金额" } else { "比例" };
            let val_s = if req.coupon_type == 1 {
                crate::services::telegram::cents_to_yuan_string(req.value)
            } else {
                req.value.to_string()
            };
            let limit_use_s = req
                .limit_use
                .map(|v| v.to_string())
                .unwrap_or_else(|| "不限制".to_string());
            let plans_s = req
                .limit_plan_ids
                .as_ref()
                .filter(|v| !v.is_empty())
                .map(|ids| {
                    ids.iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .unwrap_or_else(|| "不限制".to_string());

            for s in &specs {
                csv.push_str(&format!(
                    "{},{type_s},{val_s},{start_s},{end_s},{limit_use_s},{plans_s},{},{create_s}\r\n",
                    csv_escape(&s.name),
                    s.code
                ));
            }
            return Ok(CouponGenerateOutcome::BatchCsv(csv));
        }

        let code = req
            .code
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| random_alphanum(8));
        let spec = NewCouponSpec {
            code,
            name: req.name.trim().to_string(),
            coupon_type: req.coupon_type,
            value: req.value,
            show: false,
            limit_use: req.limit_use,
            limit_use_with_user: req.limit_use_with_user,
            limit_plan_ids: req.limit_plan_ids.clone(),
            limit_period: req.limit_period.clone(),
            started_at,
            ended_at,
        };
        self.store.save_coupon(req.id, &spec).await?;
        Ok(CouponGenerateOutcome::Saved)
    }

    pub async fn toggle_coupon_show(&self, id: i64) -> AppResult<bool> {
        if !self.store.toggle_coupon_show(id).await? {
            return Err(AppError::business(404, 400202, "优惠券不存在"));
        }
        Ok(true)
    }

    pub async fn update_coupon(&self, req: &CouponUpdateRequest) -> AppResult<bool> {
        let show = req.show.unwrap_or(false);
        if !self.store.update_coupon_show(req.id, show).await? {
            return Err(AppError::business(404, 400201, "优惠券不存在"));
        }
        Ok(true)
    }

    pub async fn drop_coupon(&self, id: i64) -> AppResult<bool> {
        if !self.store.drop_coupon(id).await? {
            return Err(AppError::business(404, 400202, "优惠券不存在"));
        }
        Ok(true)
    }

    // =========================================================================
    // 7. Gift Cards
    // =========================================================================

    pub fn gift_card_types(&self) -> BTreeMap<i16, &'static str> {
        BTreeMap::from([(1, "通用礼品卡"), (2, "套餐礼品卡"), (3, "盲盒礼品卡")])
    }

    pub async fn fetch_gift_templates(
        &self,
        query: &GiftCardTemplateQuery,
    ) -> AppResult<PaginatedData<GiftCardTemplateDto>> {
        let page = query.page.unwrap_or(1).max(1);
        let per_page = query.per_page.unwrap_or(15).clamp(1, 1000);
        let (rows, total) = self.store.query_gift_templates(query).await?;
        let data = rows
            .into_iter()
            .map(|r| {
                let t = r.template;
                GiftCardTemplateDto {
                    id: t.id,
                    name: t.name,
                    description: t.description,
                    type_name: gift_card_type_name(t.card_type).to_string(),
                    card_type: t.card_type,
                    status: t.status,
                    conditions: t.conditions.map(|j| j.0),
                    rewards: t.rewards.0,
                    limits: t.limits.map(|j| j.0),
                    special_config: t.special_config.map(|j| j.0),
                    icon: t.icon,
                    background_image: t.background_image,
                    theme_color: t.theme_color,
                    sort: t.sort,
                    admin_id: t.admin_id,
                    codes_count: r.codes_count,
                    used_count: r.used_count,
                    created_at: t.created_at,
                    updated_at: t.updated_at,
                }
            })
            .collect();
        Ok(PaginatedData::new(total, page, per_page, data))
    }

    pub async fn create_gift_template(
        &self,
        req: &GiftCardTemplateCreateRequest,
        admin_id: i64,
    ) -> AppResult<GiftCardTemplate> {
        if req.name.trim().is_empty() {
            return Err(AppError::validation("礼品卡名称不能为空"));
        }
        if !matches!(req.card_type, 1..=3) {
            return Err(AppError::validation("无效的礼品卡类型"));
        }
        if !req.rewards.is_object() && !req.rewards.is_array() {
            return Err(AppError::validation("奖励配置不能为空"));
        }
        self.store.create_gift_template(req, admin_id).await
    }

    pub async fn update_gift_template(
        &self,
        req: &GiftCardTemplateUpdateRequest,
    ) -> AppResult<GiftCardTemplate> {
        if let Some(ct) = req.card_type
            && !matches!(ct, 1..=3)
        {
            return Err(AppError::validation("无效的礼品卡类型"));
        }
        self.store.update_gift_template(req).await
    }

    pub async fn delete_gift_template(&self, id: i64) -> AppResult<bool> {
        if !self.store.delete_gift_template(id).await? {
            return Err(AppError::NotFound("模板不存在".to_string()));
        }
        Ok(true)
    }

    pub async fn generate_gift_codes(
        &self,
        req: &GiftCardGenerateCodesRequest,
    ) -> AppResult<GiftCardGenerateCodesOutcome> {
        if req.count == 0 || req.count > 10_000 {
            return Err(AppError::validation("生成数量须在 1 到 10000 之间"));
        }
        let prefix = req.prefix.as_deref().unwrap_or("GC").trim();
        if prefix.len() > 10
            || !prefix
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            return Err(AppError::validation("前缀只能包含大写字母和数字，且不超过10位"));
        }

        let template = self
            .store
            .find_gift_template(req.template_id)
            .await?
            .ok_or_else(|| AppError::NotFound("模板不存在".to_string()))?;
        if !template.status {
            return Err(AppError::business(400, 400, "模板已被禁用"));
        }

        let max_usage = req.max_usage.unwrap_or(1).clamp(1, 1000);
        let expires_at = req
            .expires_hours
            .filter(|&h| h > 0)
            .map(|h| Utc::now() + Duration::hours(h));
        let batch_id = format!("batch_{}", random_alphanum(12));

        let mut seen = HashSet::with_capacity(req.count as usize);
        let mut specs = Vec::with_capacity(req.count as usize);
        for _ in 0..req.count {
            let mut code = format!("{prefix}{}", random_upper_alphanum(12));
            while !seen.insert(code.clone()) {
                code = format!("{prefix}{}", random_upper_alphanum(12));
            }
            specs.push(NewGiftCardCodeSpec {
                template_id: template.id,
                code,
                batch_id: batch_id.clone(),
                expires_at,
                max_usage,
            });
        }

        let created = self.store.insert_gift_codes_batch(&specs).await?;

        if req.download_csv {
            let rewards_str = serde_json::to_string(&template.rewards.0).unwrap_or_default();
            let mut csv = String::from(
                "\u{FEFF}兑换码,前缀,有效期,最大使用次数,批次号,创建时间,模板名称,模板类型,模板奖励,状态\r\n",
            );
            for c in &created {
                let exp = c
                    .expires_at
                    .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
                    .unwrap_or_else(|| "长期有效".to_string());
                let created_s = c.created_at.format("%Y-%m-%d %H:%M:%S").to_string();
                csv.push_str(&format!(
                    "{},{},{},{},{},{},{},{},{},{}\r\n",
                    c.code,
                    prefix,
                    exp,
                    c.max_usage,
                    batch_id,
                    created_s,
                    csv_escape(&template.name),
                    template.card_type,
                    csv_escape(&rewards_str),
                    gift_card_status_name(c.status),
                ));
            }
            return Ok(GiftCardGenerateCodesOutcome::Csv(csv));
        }

        Ok(GiftCardGenerateCodesOutcome::Json(
            GiftCardBatchGeneratedDto {
                batch_id,
                count: created.len(),
                message: "生成成功".to_string(),
            },
        ))
    }

    pub async fn fetch_gift_codes(
        &self,
        query: &GiftCardCodeQuery,
    ) -> AppResult<PaginatedData<GiftCardCodeDto>> {
        let page = query.page.unwrap_or(1).max(1);
        let per_page = query.per_page.unwrap_or(15).clamp(1, 500);
        let (rows, total) = self.store.query_gift_codes(query).await?;
        let data = rows
            .into_iter()
            .map(|r| {
                let c = r.code;
                GiftCardCodeDto {
                    id: c.id,
                    template_id: c.template_id,
                    template_name: r.template_name,
                    code: c.code,
                    batch_id: c.batch_id,
                    status_name: gift_card_status_name(c.status).to_string(),
                    status: c.status,
                    user_id: c.user_id,
                    user_email: r.user_email.as_deref().map(mask_email),
                    used_at: c.used_at,
                    expires_at: c.expires_at,
                    usage_count: c.usage_count,
                    max_usage: c.max_usage,
                    created_at: c.created_at,
                }
            })
            .collect();
        Ok(PaginatedData::new(total, page, per_page, data))
    }

    pub async fn toggle_gift_code(&self, req: &GiftCardToggleCodeRequest) -> AppResult<Value> {
        let code = self
            .store
            .find_gift_code(req.id)
            .await?
            .ok_or_else(|| AppError::NotFound("兑换码不存在".to_string()))?;

        let new_status = match req.action.as_str() {
            "disable" => 3,
            "enable" => {
                if code.status == 3 {
                    0
                } else {
                    code.status
                }
            }
            _ => return Err(AppError::validation("action 必须为 disable 或 enable")),
        };
        self.store
            .update_gift_code(&GiftCardUpdateCodeRequest {
                id: code.id,
                expires_at: None,
                max_usage: None,
                status: Some(new_status),
            })
            .await?;
        Ok(json!({
            "message": if req.action == "disable" { "已禁用" } else { "已启用" }
        }))
    }

    pub async fn export_gift_codes_txt(&self, batch_id: &str) -> AppResult<String> {
        let codes = self.store.list_gift_codes_by_batch(batch_id).await?;
        if codes.is_empty() {
            return Err(AppError::NotFound("批次不存在或无兑换码".to_string()));
        }
        Ok(codes.join("\n"))
    }

    pub async fn update_gift_code(&self, req: &GiftCardUpdateCodeRequest) -> AppResult<GiftCardCode> {
        self.store.update_gift_code(req).await
    }

    pub async fn delete_gift_code(&self, id: i64) -> AppResult<Value> {
        self.store.delete_gift_code(id).await?;
        Ok(json!({ "message": "删除成功" }))
    }

    pub async fn fetch_gift_usages(
        &self,
        query: &GiftCardUsageQuery,
    ) -> AppResult<PaginatedData<GiftCardUsageDto>> {
        let page = query.page.unwrap_or(1).max(1);
        let per_page = query.per_page.unwrap_or(15).clamp(1, 500);
        let (rows, total) = self.store.query_gift_usages(query).await?;
        let data = rows
            .into_iter()
            .map(|r| GiftCardUsageDto {
                id: r.id,
                code: r.code,
                template_name: r.template_name,
                user_email: r.user_email,
                invite_user_email: r.invite_user_email.as_deref().map(mask_email),
                rewards_given: r.rewards_given,
                invite_rewards: r.invite_rewards,
                multiplier_applied: f64::from(r.multiplier_bps) / 10_000.0,
                created_at: r.created_at,
            })
            .collect();
        Ok(PaginatedData::new(total, page, per_page, data))
    }

    pub async fn gift_card_statistics(
        &self,
        query: &GiftCardStatisticsQuery,
    ) -> AppResult<GiftCardStatisticsDto> {
        let now = Utc::now();
        let start = query
            .start_date
            .clone()
            .unwrap_or_else(|| (now - Duration::days(30)).format("%Y-%m-%d").to_string());
        let end = query
            .end_date
            .clone()
            .unwrap_or_else(|| now.format("%Y-%m-%d").to_string());
        self.store.gift_card_statistics(&start, &end).await
    }

    // =========================================================================
    // 8. Tickets
    // =========================================================================

    pub async fn fetch_tickets(&self, query: &AdminTicketQuery) -> AppResult<Value> {
        if let Some(id) = query.id {
            let rec = self
                .store
                .find_ticket_detail(id)
                .await?
                .ok_or_else(|| AppError::business(404, 400202, "工单不存在"))?;
            let user_dto = match rec.user {
                Some(u) => Some(self.map_user_dto(u).await),
                None => None,
            };
            let owner_id = rec.ticket.user_id;
            let messages: Vec<AdminTicketMessageDto> = rec
                .messages
                .into_iter()
                .map(|m| AdminTicketMessageDto {
                    id: m.id,
                    user_id: m.user_id,
                    ticket_id: m.ticket_id,
                    message: m.message,
                    is_me: m.user_id == owner_id,
                    is_admin: m.user_id != owner_id,
                    created_at: m.created_at,
                    updated_at: m.updated_at,
                })
                .collect();
            let detail = AdminTicketDetailDto {
                id: rec.ticket.id,
                user_id: rec.ticket.user_id,
                subject: rec.ticket.subject,
                level: rec.ticket.level,
                status: rec.ticket.status,
                reply_status: rec.ticket.reply_status,
                last_reply_user_id: rec.ticket.last_reply_user_id,
                user: user_dto,
                created_at: rec.ticket.created_at,
                updated_at: rec.ticket.updated_at,
                messages,
            };
            return Ok(json!(detail));
        }

        let (rows, total) = self.store.query_tickets(query).await?;
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            let user_dto = match row.user {
                Some(u) => Some(self.map_user_dto(u).await),
                None => None,
            };
            items.push(AdminTicketItemDto {
                id: row.ticket.id,
                user_id: row.ticket.user_id,
                subject: row.ticket.subject,
                level: row.ticket.level,
                status: row.ticket.status,
                reply_status: row.ticket.reply_status,
                last_reply_user_id: row.ticket.last_reply_user_id,
                user: user_dto,
                created_at: row.ticket.created_at,
                updated_at: row.ticket.updated_at,
            });
        }
        Ok(json!(AdminTicketPageDto { data: items, total }))
    }

    pub async fn reply_ticket(
        &self,
        req: &AdminTicketReplyRequest,
        admin_user_id: i64,
    ) -> AppResult<bool> {
        self.ops
            .reply_ticket_by_admin(req.id, &req.message, admin_user_id)
            .await?;
        Ok(true)
    }

    pub async fn close_ticket(&self, id: i64) -> AppResult<bool> {
        self.ops.close_ticket_admin(id).await
    }

    // =========================================================================
    // 9. Payments
    // =========================================================================

    pub fn payment_methods(&self) -> Vec<String> {
        list_payment_method_names()
    }

    pub async fn fetch_payments(&self) -> AppResult<Vec<AdminPaymentDto>> {
        let app_url = self.settings.get_string("app_url", "").await?;
        let base_origin = app_url.trim().trim_end_matches('/');
        let rows = self.store.list_payments().await?;

        Ok(rows
            .into_iter()
            .map(|p: Payment| {
                let path = format!("/api/v1/guest/payment/notify/{}/{}", p.payment, p.uuid);
                let notify_url = match p.notify_domain.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(domain) => format!("{}{path}", domain.trim_end_matches('/')),
                    None => format!("{base_origin}{path}"),
                };
                AdminPaymentDto {
                    id: p.id,
                    uuid: p.uuid,
                    payment: p.payment,
                    name: p.name,
                    icon: p.icon,
                    config: p.config.0,
                    notify_domain: p.notify_domain,
                    notify_url,
                    handling_fee_fixed: p.handling_fee_fixed,
                    handling_fee_percent: p
                        .handling_fee_percent_bps
                        .map(|bps| f64::from(bps) / 100.0),
                    enable: p.enable,
                    sort: p.sort,
                    created_at: p.created_at,
                    updated_at: p.updated_at,
                }
            })
            .collect())
    }

    pub async fn get_payment_form(
        &self,
        req: &PaymentFormRequest,
    ) -> AppResult<BTreeMap<String, PaymentFormFieldDto>> {
        let existing_cfg = if let Some(id) = req.id {
            self.store.find_payment(id).await?.map(|p| p.config.0)
        } else {
            None
        };
        payment_driver_form(&req.payment, existing_cfg.as_ref())
    }

    pub async fn save_payment(&self, req: &PaymentSaveRequest) -> AppResult<bool> {
        let app_url = self.settings.get_string("app_url", "").await?;
        if app_url.trim().is_empty() {
            return Err(AppError::business(400, 400, "请在站点配置中配置站点地址"));
        }
        if req.name.trim().is_empty() {
            return Err(AppError::validation("显示名称不能为空"));
        }
        if req.payment.trim().is_empty() {
            return Err(AppError::validation("网关参数不能为空"));
        }
        if let Some(ref domain) = req.notify_domain
            && !domain.trim().is_empty()
            && validate_public_http_url(domain.trim(), false).is_err()
        {
            return Err(AppError::validation("自定义通知域名格式有误，必须为合法 http(s):// 地址"));
        }
        let handling_fee_percent_bps = match &req.handling_fee_percent {
            Some(v) if !v.is_null() => {
                let raw = match v {
                    Value::Number(n) => n.to_string(),
                    Value::String(s) => s.trim().to_string(),
                    _ => return Err(AppError::validation("百分比手续费格式有误")),
                };
                if raw.is_empty() {
                    None
                } else {
                    let bps = parse_decimal_str_scaled(&raw, 2)
                        .ok_or_else(|| AppError::validation("百分比手续费格式有误"))?;
                    if !(0..=10_000).contains(&bps) {
                        return Err(AppError::validation("百分比手续费范围须在0-100之间"));
                    }
                    Some(i32::try_from(bps).unwrap_or(0))
                }
            }
            _ => None,
        };

        let spec = NormalizedPaymentSave {
            id: req.id,
            uuid: random_alphanum(8),
            payment: req.payment.trim().to_string(),
            name: req.name.trim().to_string(),
            icon: req.icon.clone(),
            config: req.config.clone(),
            notify_domain: req.notify_domain.clone().filter(|s| !s.trim().is_empty()),
            handling_fee_fixed: req.handling_fee_fixed,
            handling_fee_percent_bps,
        };
        self.store.save_payment(&spec).await
    }

    pub async fn toggle_payment(&self, id: i64) -> AppResult<bool> {
        if !self.store.toggle_payment(id).await? {
            return Err(AppError::business(404, 400202, "支付方式不存在"));
        }
        Ok(true)
    }

    pub async fn drop_payment(&self, id: i64) -> AppResult<bool> {
        if !self.store.drop_payment(id).await? {
            return Err(AppError::business(404, 400202, "支付方式不存在"));
        }
        Ok(true)
    }

    pub async fn sort_payments(&self, ids: &[i64]) -> AppResult<bool> {
        self.store.sort_payments(ids).await
    }

    // =========================================================================
    // 10. Notices & Knowledge
    // =========================================================================

    pub async fn list_notices(&self) -> AppResult<Vec<AdminNoticeDto>> {
        let rows = self.store.list_notices().await?;
        Ok(rows
            .into_iter()
            .map(|n: Notice| AdminNoticeDto {
                id: n.id,
                sort: n.sort,
                title: n.title,
                content: n.content,
                show: n.show,
                img_url: n.img_url,
                tags: n.tags.0,
                created_at: n.created_at,
                updated_at: n.updated_at,
            })
            .collect())
    }

    pub async fn save_notice(&self, req: &NoticeSaveRequest) -> AppResult<bool> {
        if req.title.trim().is_empty() {
            return Err(AppError::validation("标题不能为空"));
        }
        if req.content.trim().is_empty() {
            return Err(AppError::validation("内容不能为空"));
        }
        if let Some(ref url_s) = req.img_url
            && !url_s.trim().is_empty()
            && url::Url::parse(url_s.trim()).is_err()
        {
            return Err(AppError::validation("图片URL格式不正确"));
        }
        self.store.save_notice(req).await
    }

    pub async fn toggle_notice_show(&self, id: i64) -> AppResult<bool> {
        if !self.store.toggle_notice_show(id).await? {
            return Err(AppError::business(404, 400202, "公告不存在"));
        }
        Ok(true)
    }

    pub async fn drop_notice(&self, id: i64) -> AppResult<bool> {
        if !self.store.drop_notice(id).await? {
            return Err(AppError::business(404, 400202, "公告不存在"));
        }
        Ok(true)
    }

    pub async fn sort_notices(&self, ids: &[i64]) -> AppResult<bool> {
        self.store.sort_notices(ids).await
    }

    pub async fn fetch_knowledge(&self, id: Option<i64>) -> AppResult<Value> {
        if let Some(kid) = id {
            let k = self
                .store
                .find_knowledge(kid)
                .await?
                .ok_or_else(|| AppError::business(404, 400202, "知识不存在"))?;
            return Ok(json!(AdminKnowledgeDto {
                id: k.id,
                language: k.language,
                category: k.category,
                title: k.title,
                body: k.body,
                sort: k.sort,
                show: k.show,
                created_at: k.created_at,
                updated_at: k.updated_at,
            }));
        }
        let rows = self.store.list_knowledge().await?;
        let list: Vec<Value> = rows
            .into_iter()
            .map(|k: Knowledge| {
                json!({
                    "id": k.id,
                    "title": k.title,
                    "category": k.category,
                    "language": k.language,
                    "show": k.show,
                    "sort": k.sort,
                    "updated_at": k.updated_at.timestamp(),
                })
            })
            .collect();
        Ok(json!(list))
    }

    pub async fn list_knowledge_categories(&self) -> AppResult<Vec<String>> {
        self.store.list_knowledge_categories().await
    }

    pub async fn save_knowledge(&self, req: &KnowledgeSaveRequest) -> AppResult<bool> {
        if req.title.trim().is_empty()
            || req.category.trim().is_empty()
            || req.language.trim().is_empty()
            || req.body.trim().is_empty()
        {
            return Err(AppError::validation("标题、分类、语言与内容均不能为空"));
        }
        self.store.save_knowledge(req).await
    }

    pub async fn toggle_knowledge_show(&self, id: i64) -> AppResult<bool> {
        if !self.store.toggle_knowledge_show(id).await? {
            return Err(AppError::business(404, 400202, "知识不存在"));
        }
        Ok(true)
    }

    pub async fn drop_knowledge(&self, id: i64) -> AppResult<bool> {
        if !self.store.drop_knowledge(id).await? {
            return Err(AppError::business(404, 400202, "知识不存在"));
        }
        Ok(true)
    }

    pub async fn sort_knowledge(&self, ids: &[i64]) -> AppResult<bool> {
        self.store.sort_knowledge(ids).await
    }

    // =========================================================================
    // 11. Statistics & Traffic Reset Delegates
    // =========================================================================

    pub async fn stat_override(&self) -> AppResult<StatOverrideResponse> {
        self.stats.get_override().await
    }

    pub async fn stat_dashboard(&self) -> AppResult<StatDashboardResponse> {
        self.stats.get_stats().await
    }

    pub async fn stat_server_last_rank(&self) -> AppResult<Vec<ServerRankItemDto>> {
        self.stats.get_server_rank("today").await
    }

    pub async fn stat_server_yesterday_rank(&self) -> AppResult<Vec<ServerRankItemDto>> {
        self.stats.get_server_rank("yesterday").await
    }

    pub async fn stat_order(&self, query: &StatOrderQuery) -> AppResult<StatOrderResponse> {
        self.stats.get_order(query).await
    }

    pub async fn stat_user(&self, query: &StatUserQuery) -> AppResult<StatUserPageResponse> {
        self.stats.get_stat_user(query).await
    }

    pub async fn stat_ranking(&self, query: &StatRankingQuery) -> AppResult<Vec<Value>> {
        self.stats.get_ranking(query).await
    }

    pub async fn stat_record(&self, query: &StatRecordQuery) -> AppResult<Vec<Value>> {
        self.stats.get_stat_record(query).await
    }

    pub async fn stat_traffic_rank(
        &self,
        query: &StatTrafficRankQuery,
    ) -> AppResult<TrafficRankResponse> {
        self.stats.get_traffic_rank(query).await
    }

    pub async fn traffic_reset_logs(
        &self,
        filter: &TrafficResetLogFilter,
    ) -> AppResult<TrafficResetLogsResponse> {
        self.traffic_reset.list_logs(filter).await
    }

    pub async fn traffic_reset_stats(&self, days: i64) -> AppResult<TrafficResetStatsDto> {
        self.traffic_reset.get_stats(days).await
    }

    pub async fn traffic_reset_user_history(
        &self,
        user_id: i64,
        limit: i64,
    ) -> AppResult<UserTrafficResetHistoryResponse> {
        self.traffic_reset.get_user_history(user_id, limit).await
    }

    pub async fn traffic_reset_manual(
        &self,
        req: &ManualTrafficResetRequest,
        admin_id: i64,
    ) -> AppResult<ManualTrafficResetResult> {
        self.traffic_reset.manual_reset(req, admin_id).await
    }
}

fn validate_server_json_shapes(
    protocol_settings: &Value,
    custom_outbounds: Option<&Value>,
    custom_routes: Option<&Value>,
) -> AppResult<()> {
    if let Some(fm) = protocol_settings.get("finalmask")
        && !fm.is_null()
        && !fm.is_object()
    {
        return Err(AppError::validation(
            "finalmask 必须是 JSON 对象（例如 {\"tcp\": [...]}），不能是数组或基础类型",
        ));
    }

    if let Some(extra) = protocol_settings.pointer("/network_settings/extra")
        && !extra.is_null()
    {
        let Some(extra_map) = extra.as_object() else {
            return Err(AppError::validation(
                "XHTTP extra 必须是 JSON 对象（例如 {...}），不能是数组或基础类型",
            ));
        };
        if protocol_settings
            .get("network")
            .and_then(Value::as_str)
            .is_some_and(|n| n.eq_ignore_ascii_case("xhttp"))
            && let Some(headers) = extra_map.get("headers").and_then(Value::as_object)
            && headers.keys().any(|k| k.eq_ignore_ascii_case("host"))
        {
            return Err(AppError::validation(
                "XHTTP extra.headers 不能包含 Host 字段，请改用顶层伪装域名 (Host)",
            ));
        }
    }

    if let Some(co) = custom_outbounds
        && !co.is_null()
        && !co.is_array()
    {
        return Err(AppError::validation(
            "custom_outbounds 必须是 JSON 数组（例如 [...]）",
        ));
    }

    if let Some(cr) = custom_routes
        && !cr.is_null()
        && !cr.is_array()
    {
        return Err(AppError::validation(
            "custom_routes 必须是 JSON 数组（例如 [...]）",
        ));
    }

    Ok(())
}

fn value_as_template_str(val: &Value) -> String {
    match val {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_action_resolution_and_secret_redaction_work() {
        assert_eq!(
            resolve_audit_action("/api/v2/mysecretpath/user/update"),
            "user.update"
        );
        assert_eq!(
            resolve_audit_action("/api/v2/admin/server/manage/sort"),
            "server_manage.sort"
        );
        assert_eq!(
            resolve_audit_action("/api/v2/admin/gift-card/create-template"),
            "gift_card.create_template"
        );

        let sanitized = sanitize_audit_payload(&json!({
            "email": "a@example.com",
            "password": "super-secret-password",
            "token": "abc",
            "nested": {
                "api_key": "xyz",
                "name": "ok"
            }
        }));
        assert_eq!(sanitized["email"], json!("a@example.com"));
        assert!(sanitized.get("password").is_none());
        assert!(sanitized.get("token").is_none());
        assert!(sanitized["nested"].get("api_key").is_none());
        assert_eq!(sanitized["nested"]["name"], json!("ok"));
    }

    #[test]
    fn server_json_shape_validation_rejects_arrays_for_finalmask_and_xhttp_extra() {
        // Valid shapes pass
        assert!(
            validate_server_json_shapes(
                &json!({
                    "network": "xhttp",
                    "network_settings": {
                        "path": "/xhttp",
                        "extra": {
                            "noGRPCHeader": true,
                            "headers": { "User-Agent": "Mozilla/5.0" }
                        }
                    },
                    "finalmask": {
                        "tcp": [{ "type": "fragment" }]
                    }
                }),
                Some(&json!([{ "tag": "direct", "protocol": "freedom" }])),
                Some(&json!([{ "type": "field", "outboundTag": "direct" }])),
            )
            .is_ok()
        );

        // Array `finalmask` rejected
        assert!(
            validate_server_json_shapes(
                &json!({ "finalmask": [{ "type": "fragment" }] }),
                None,
                None,
            )
            .is_err()
        );

        // Array XHTTP `extra` rejected
        assert!(
            validate_server_json_shapes(
                &json!({
                    "network": "xhttp",
                    "network_settings": { "extra": [{ "noGRPCHeader": true }] }
                }),
                None,
                None,
            )
            .is_err()
        );

        // XHTTP `extra.headers` containing `Host` rejected (matches Xray SplitHTTPConfig.Build)
        assert!(
            validate_server_json_shapes(
                &json!({
                    "network": "xhttp",
                    "network_settings": {
                        "extra": { "headers": { "Host": "bad.example.com" } }
                    }
                }),
                None,
                None,
            )
            .is_err()
        );

        // Non-array `custom_outbounds` / `custom_routes` rejected
        assert!(
            validate_server_json_shapes(&json!({}), Some(&json!({ "tag": "direct" })), None)
                .is_err()
        );
        assert!(
            validate_server_json_shapes(&json!({}), None, Some(&json!({ "type": "field" })))
                .is_err()
        );
    }

    #[test]
    fn resolve_bulk_scope_rejects_empty_or_unknown_filtered_scope() {
        let empty_filtered = AdminUserBulkScopeRequest {
            scope: Some("filtered".into()),
            user_ids: vec![],
            filter: vec![],
            sort: vec![],
        };
        assert!(
            AdminService::resolve_bulk_scope(&empty_filtered).is_err(),
            "explicit filtered scope with no filters must not degrade to all users"
        );

        let unknown_filtered = AdminUserBulkScopeRequest {
            scope: Some("filtered".into()),
            user_ids: vec![],
            filter: vec![FilterItem {
                id: "bogus_field".into(),
                value: json!("eq:1"),
                logic: None,
            }],
            sort: vec![],
        };
        assert!(
            AdminService::resolve_bulk_scope(&unknown_filtered).is_err(),
            "unknown filter field must be rejected in bulk scope"
        );
    }
}
