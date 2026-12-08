use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::AuthService;
use crate::crypto::password::{
    dummy_verify_password_async, hash_password_argon2_async, validate_login_password,
    validate_new_password, verify_password_async,
};
use crate::crypto::{constant_time_eq_str, sha256_hex};
use crate::db::{
    pg_kv_del, pg_kv_get, pg_kv_incr_with_ttl, pg_kv_set, pg_kv_set_nx, pg_kv_take,
};
use crate::error::{AppError, AppResult};
use crate::models::{Plan, User, normalize_email};
use crate::security::{sanitize_relative_redirect, validate_public_http_url};
use crate::services::captcha::{CaptchaPayload, CaptchaService};
use crate::services::guest::{get_email_whitelist_suffixes, plan_transfer_to_bytes};
use crate::services::mail::{MailService, SendMailRequest};
use crate::services::{
    cache_keys, random_hex_32, random_six_digit_code, validate_and_normalize_email,
    verify_email_suffix,
};
use crate::settings::SettingService;

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

const SESSION_TTL_SECONDS: i64 = 7 * 86_400; // 7 days (`C1` / `L4`)
const MAX_EMAIL_CODE_ATTEMPTS: i64 = 5;
const MAX_SEND_EMAIL_PER_IP: i64 = 15;
const MAX_LOGIN_ERRORS_PER_IP: i64 = 20;

// =============================================================================
// Request & Response DTOs (with utoipa OpenAPI schemas)
// =============================================================================

/// Authentication payload returned on successful register, login, or magic-link verify
/// (`App\Services\AuthService::generateAuthData`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AuthDataResponse {
    /// 32-char subscription token (`user.token`)
    pub token: String,
    /// Bearer session credential (`"Bearer <token>"`)
    pub auth_data: String,
    /// Administrator flag
    pub is_admin: bool,
}

/// Request body for `POST /passport/comm/sendEmailVerify`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct SendEmailVerifyRequest {
    pub email: String,
    pub turnstile_token: Option<String>,
    pub recaptcha_data: Option<String>,
    pub recaptcha_v3_token: Option<String>,
}

/// Request body for `POST /passport/comm/pv`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct InvitePvRequest {
    pub invite_code: Option<String>,
}

/// Request body for `POST /passport/auth/register`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct RegisterRequest {
    pub email: String,
    pub password: String,
    pub invite_code: Option<String>,
    pub email_code: Option<String>,
    pub turnstile_token: Option<String>,
    pub recaptcha_data: Option<String>,
    pub recaptcha_v3_token: Option<String>,
}

/// Request body for `POST /passport/auth/login`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

/// Request body for `POST /passport/auth/forget`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ForgetPasswordRequest {
    pub email: String,
    pub password: String,
    pub email_code: String,
}

/// Request body for `POST /passport/auth/loginWithMailLink`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct MailLinkRequest {
    pub email: String,
    pub redirect: Option<String>,
}

/// Request body for `POST /passport/auth/getQuickLoginUrl`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct QuickLoginUrlRequest {
    pub auth_data: Option<String>,
    pub redirect: Option<String>,
}

/// Query parameters for `GET /passport/auth/token2Login`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct Token2LoginQuery {
    pub token: Option<String>,
    pub verify: Option<String>,
    pub redirect: Option<String>,
}

/// Outcome of `GET /passport/auth/token2Login`.
#[derive(Debug, Clone)]
pub enum Token2LoginOutcome {
    Redirect(String),
    Authenticated(AuthDataResponse),
}

// =============================================================================
// Storage Abstraction for Passport Operations
// =============================================================================

#[derive(Debug, Clone)]
pub struct CreateUserSpec {
    pub email: String,
    pub password_hash: String,
    pub invite_code: Option<String>,
    pub invite_force: bool,
    pub invite_never_expire: bool,
    pub uuid: Uuid,
    pub subscription_token: String,
    pub remind_expire: bool,
    pub remind_traffic: bool,
    pub plan_id: Option<i64>,
    pub group_id: Option<i64>,
    pub transfer_enable: i64,
    pub speed_limit: Option<i32>,
    pub device_limit: Option<i32>,
    pub expired_at: Option<DateTime<Utc>>,
    pub last_login_ip: Option<String>,
}

pub trait PassportStore: Send + Sync {
    fn cache_get(&self, key: &str) -> BoxFuture<'_, AppResult<Option<String>>>;
    fn cache_set(&self, key: &str, value: &str, ttl_secs: u64) -> BoxFuture<'_, AppResult<()>>;
    fn cache_del(&self, key: &str) -> BoxFuture<'_, AppResult<()>>;
    /// Atomically retrieves and removes `key` (`GETDEL` / Lua script) so one-time tokens cannot be replayed concurrently (`M13`).
    fn cache_take(&self, key: &str) -> BoxFuture<'_, AppResult<Option<String>>>;
    /// Atomically sets `key` only when absent or expired (`SET key val NX EX ttl`).
    fn cache_set_nx(&self, key: &str, value: &str, ttl_secs: u64) -> BoxFuture<'_, AppResult<bool>> {
        let k = key.to_string();
        let v = value.to_string();
        Box::pin(async move {
            if self.cache_get(&k).await?.is_some() {
                return Ok(false);
            }
            self.cache_set(&k, &v, ttl_secs).await?;
            Ok(true)
        })
    }
    /// Atomically increments an integer rate/failure counter inside a fixed TTL window.
    fn cache_incr_with_ttl(&self, key: &str, ttl_secs: u64) -> BoxFuture<'_, AppResult<i64>> {
        let k = key.to_string();
        Box::pin(async move {
            let current = self
                .cache_get(&k)
                .await?
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(0);
            let next = current.saturating_add(1);
            self.cache_set(&k, &next.to_string(), ttl_secs).await?;
            Ok(next)
        })
    }

    fn user_exists_by_email(&self, email: &str) -> BoxFuture<'_, AppResult<bool>>;
    fn find_user_by_email(&self, email: &str) -> BoxFuture<'_, AppResult<Option<User>>>;
    fn find_user_by_id(&self, user_id: i64) -> BoxFuture<'_, AppResult<Option<User>>>;
    fn find_plan_by_id(&self, plan_id: i64) -> BoxFuture<'_, AppResult<Option<Plan>>>;

    fn increment_invite_pv(&self, code: &str) -> BoxFuture<'_, AppResult<()>>;

    /// Atomically validates/consumes invite code and inserts `v2_user` inside a DB transaction.
    fn create_user_transactional(&self, spec: CreateUserSpec) -> BoxFuture<'_, AppResult<User>>;

    /// Updates `last_login_at`, `last_login_ip`, and optionally upgrades legacy password hash to Argon2id.
    fn record_login<'a>(
        &'a self,
        user_id: i64,
        upgraded_hash: Option<&'a str>,
        client_ip: Option<&'a str>,
    ) -> BoxFuture<'a, AppResult<()>>;

    /// Resets user password, clears legacy algo/salt, and revokes existing sessions.
    fn reset_user_password<'a>(
        &'a self,
        user_id: i64,
        new_argon2_hash: &'a str,
    ) -> BoxFuture<'a, AppResult<()>>;

    /// Creates a Sanctum-compatible `personal_access_tokens` entry and returns its `id`.
    fn create_session_token<'a>(
        &'a self,
        user_id: i64,
        device_name: &'a str,
        token_sha256_hex: &'a str,
        expires_at: DateTime<Utc>,
    ) -> BoxFuture<'a, AppResult<i64>>;
}

/// Production PostgreSQL implementation of `PassportStore`.
/// Verification codes, one-time magic/quick-login tokens, send cooldowns, and login failure
/// counters are always persisted in PostgreSQL `v2_ephemeral_kv` with atomic `DELETE ... RETURNING`
/// so live toggling of optional Redis caching never invalidates in-flight codes or tokens.
pub struct PgRedisPassportStore {
    db: PgPool,
}

impl PgRedisPassportStore {
    pub fn new(db: PgPool) -> Self {
        Self { db }
    }
}

impl PassportStore for PgRedisPassportStore {
    fn cache_get(&self, key: &str) -> BoxFuture<'_, AppResult<Option<String>>> {
        let k = key.to_string();
        Box::pin(async move { pg_kv_get(&self.db, &k).await })
    }

    fn cache_set(&self, key: &str, value: &str, ttl_secs: u64) -> BoxFuture<'_, AppResult<()>> {
        let k = key.to_string();
        let v = value.to_string();
        Box::pin(async move { pg_kv_set(&self.db, &k, &v, ttl_secs).await })
    }

    fn cache_del(&self, key: &str) -> BoxFuture<'_, AppResult<()>> {
        let k = key.to_string();
        Box::pin(async move { pg_kv_del(&self.db, &k).await })
    }

    fn cache_take(&self, key: &str) -> BoxFuture<'_, AppResult<Option<String>>> {
        let k = key.to_string();
        Box::pin(async move { pg_kv_take(&self.db, &k).await })
    }

    fn cache_set_nx(&self, key: &str, value: &str, ttl_secs: u64) -> BoxFuture<'_, AppResult<bool>> {
        let k = key.to_string();
        let v = value.to_string();
        Box::pin(async move { pg_kv_set_nx(&self.db, &k, &v, ttl_secs).await })
    }

    fn cache_incr_with_ttl(&self, key: &str, ttl_secs: u64) -> BoxFuture<'_, AppResult<i64>> {
        let k = key.to_string();
        Box::pin(async move { pg_kv_incr_with_ttl(&self.db, &k, ttl_secs).await })
    }

    fn user_exists_by_email(&self, email: &str) -> BoxFuture<'_, AppResult<bool>> {
        let e = email.to_string();
        Box::pin(async move {
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM v2_user WHERE email = $1)")
                    .bind(&e)
                    .fetch_one(&self.db)
                    .await?;
            Ok(exists)
        })
    }

    fn find_user_by_email(&self, email: &str) -> BoxFuture<'_, AppResult<Option<User>>> {
        let e = email.to_string();
        Box::pin(async move {
            let row: Option<User> = sqlx::query_as("SELECT * FROM v2_user WHERE email = $1")
                .bind(&e)
                .fetch_optional(&self.db)
                .await?;
            Ok(row)
        })
    }

    fn find_user_by_id(&self, user_id: i64) -> BoxFuture<'_, AppResult<Option<User>>> {
        Box::pin(async move {
            let row: Option<User> = sqlx::query_as("SELECT * FROM v2_user WHERE id = $1")
                .bind(user_id)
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

    fn increment_invite_pv(&self, code: &str) -> BoxFuture<'_, AppResult<()>> {
        let c = code.to_string();
        Box::pin(async move {
            sqlx::query(
                "UPDATE v2_invite_code SET pv = pv + 1, updated_at = NOW() WHERE code = $1",
            )
            .bind(&c)
            .execute(&self.db)
            .await?;
            Ok(())
        })
    }

    fn create_user_transactional(&self, spec: CreateUserSpec) -> BoxFuture<'_, AppResult<User>> {
        Box::pin(async move {
            let mut tx = self.db.begin().await?;

            // Resolve & lock invite code inside transaction (`SELECT ... FOR UPDATE`)
            let mut invite_user_id: Option<i64> = None;
            if let Some(ref raw_code) = spec.invite_code {
                let trimmed_code = raw_code.trim();
                if !trimmed_code.is_empty() {
                    let invite_row: Option<(i64, i64)> = sqlx::query_as(
                        r#"
                        SELECT id, user_id
                        FROM v2_invite_code
                        WHERE code = $1 AND status = FALSE
                        FOR UPDATE
                        "#,
                    )
                    .bind(trimmed_code)
                    .fetch_optional(&mut *tx)
                    .await?;

                    match invite_row {
                        Some((inv_id, inviter_uid)) => {
                            if !spec.invite_never_expire {
                                sqlx::query(
                                    "UPDATE v2_invite_code SET status = TRUE, updated_at = NOW() WHERE id = $1",
                                )
                                .bind(inv_id)
                                .execute(&mut *tx)
                                .await?;
                            }
                            invite_user_id = Some(inviter_uid);
                        }
                        None if spec.invite_force => {
                            return Err(AppError::business(
                                400,
                                400001,
                                "Invalid invitation code",
                            ));
                        }
                        None => {}
                    }
                }
            }

            let insert_res: Result<User, sqlx::Error> = sqlx::query_as(
                r#"
                INSERT INTO v2_user (
                    invite_user_id, email, password, uuid, token,
                    remind_expire, remind_traffic, plan_id, group_id,
                    transfer_enable, speed_limit, device_limit, expired_at,
                    last_login_at, last_login_ip, created_at, updated_at
                )
                VALUES (
                    $1, $2, $3, $4, $5,
                    $6, $7, $8, $9,
                    $10, $11, $12, $13,
                    NOW(), $14, NOW(), NOW()
                )
                RETURNING *
                "#,
            )
            .bind(invite_user_id)
            .bind(&spec.email)
            .bind(&spec.password_hash)
            .bind(spec.uuid)
            .bind(&spec.subscription_token)
            .bind(spec.remind_expire)
            .bind(spec.remind_traffic)
            .bind(spec.plan_id)
            .bind(spec.group_id)
            .bind(spec.transfer_enable)
            .bind(spec.speed_limit)
            .bind(spec.device_limit)
            .bind(spec.expired_at)
            .bind(spec.last_login_ip.as_deref())
            .fetch_one(&mut *tx)
            .await;

            let user = match insert_res {
                Ok(u) => u,
                Err(sqlx::Error::Database(db_err)) if db_err.code().as_deref() == Some("23505") => {
                    return Err(AppError::business(400, 400201, "Email already exists"));
                }
                Err(other) => return Err(AppError::Database(other)),
            };

            tx.commit().await?;
            Ok(user)
        })
    }

    fn record_login<'a>(
        &'a self,
        user_id: i64,
        upgraded_hash: Option<&'a str>,
        client_ip: Option<&'a str>,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async move {
            match upgraded_hash {
                Some(new_hash) => {
                    sqlx::query(
                        r#"
                        UPDATE v2_user
                        SET password = $1,
                            password_algo = NULL,
                            password_salt = NULL,
                            last_login_at = NOW(),
                            last_login_ip = COALESCE($2, last_login_ip),
                            updated_at = NOW()
                        WHERE id = $3
                        "#,
                    )
                    .bind(new_hash)
                    .bind(client_ip)
                    .bind(user_id)
                    .execute(&self.db)
                    .await?;
                }
                None => {
                    sqlx::query(
                        r#"
                        UPDATE v2_user
                        SET last_login_at = NOW(),
                            last_login_ip = COALESCE($1, last_login_ip),
                            updated_at = NOW()
                        WHERE id = $2
                        "#,
                    )
                    .bind(client_ip)
                    .bind(user_id)
                    .execute(&self.db)
                    .await?;
                }
            }
            Ok(())
        })
    }

    fn reset_user_password<'a>(
        &'a self,
        user_id: i64,
        new_argon2_hash: &'a str,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async move {
            let mut tx = self.db.begin().await?;
            sqlx::query(
                r#"
                UPDATE v2_user
                SET password = $1,
                    password_algo = NULL,
                    password_salt = NULL,
                    updated_at = NOW()
                WHERE id = $2
                "#,
            )
            .bind(new_argon2_hash)
            .bind(user_id)
            .execute(&mut *tx)
            .await?;

            sqlx::query("DELETE FROM personal_access_tokens WHERE tokenable_id = $1")
                .bind(user_id)
                .execute(&mut *tx)
                .await?;

            tx.commit().await?;
            Ok(())
        })
    }

    fn create_session_token<'a>(
        &'a self,
        user_id: i64,
        device_name: &'a str,
        token_sha256_hex: &'a str,
        expires_at: DateTime<Utc>,
    ) -> BoxFuture<'a, AppResult<i64>> {
        Box::pin(async move {
            let id: i64 = sqlx::query_scalar(
                r#"
                INSERT INTO personal_access_tokens (
                    tokenable_type, tokenable_id, name, token, abilities, expires_at, created_at, updated_at
                )
                VALUES ('App\Models\User', $1, $2, $3, '["*"]'::jsonb, $4, NOW(), NOW())
                RETURNING id
                "#,
            )
            .bind(user_id)
            .bind(device_name)
            .bind(token_sha256_hex)
            .bind(expires_at)
            .fetch_one(&self.db)
            .await?;
            Ok(id)
        })
    }
}

// =============================================================================
// PassportService (Register, Login, Email Verify, Forget, Magic Link, Quick URL)
// =============================================================================

#[derive(Clone)]
pub struct PassportService {
    settings: SettingService,
    captcha: CaptchaService,
    mail: MailService,
    auth: AuthService,
    store: Arc<dyn PassportStore>,
}

impl PassportService {
    pub fn new(
        settings: SettingService,
        captcha: CaptchaService,
        mail: MailService,
        auth: AuthService,
        store: Arc<dyn PassportStore>,
    ) -> Self {
        Self {
            settings,
            captcha,
            mail,
            auth,
            store,
        }
    }

    /// Issues a Sanctum-compatible stateful session token (`AuthService::generateAuthData`).
    async fn issue_auth_data(&self, user: &User) -> AppResult<AuthDataResponse> {
        let plain_secret = format!("{}{}", random_hex_32(), random_hex_32());
        let token_hash = sha256_hex(&plain_secret);
        let device_name = &random_hex_32()[..20];
        let expires_at = Utc::now() + Duration::seconds(SESSION_TTL_SECONDS);

        let _session_id = self
            .store
            .create_session_token(user.id, device_name, &token_hash, expires_at)
            .await?;

        Ok(AuthDataResponse {
            token: user.token.clone(),
            auth_data: format!("Bearer {plain_secret}"),
            is_admin: user.is_admin,
        })
    }

    fn validate_email_input(raw: &str) -> AppResult<String> {
        if raw.trim().is_empty() {
            return Err(AppError::validation("Email can not be empty"));
        }
        validate_and_normalize_email(raw)
            .ok_or_else(|| AppError::validation("Email format is incorrect"))
    }

    /// 1. `POST /passport/comm/sendEmailVerify` (`Passport\CommController@sendEmailVerify`).
    pub async fn send_email_verify(
        &self,
        req: &SendEmailVerifyRequest,
        client_ip: Option<&str>,
    ) -> AppResult<bool> {
        let email = Self::validate_email_input(&req.email)?;

        // Per-IP email verification send rate limit (`H1`)
        if let Some(ip) = client_ip.filter(|s| !s.trim().is_empty()) {
            let ip_key = cache_keys::send_email_ip_limit(ip);
            let sent = self
                .store
                .cache_get(&ip_key)
                .await?
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(0);
            if sent >= MAX_SEND_EMAIL_PER_IP {
                return Err(AppError::TooManyRequests(
                    "Email verification code has been sent too frequently, please try again later"
                        .to_string(),
                ));
            }
            let _ = self
                .store
                .cache_set(&ip_key, &(sent + 1).to_string(), 600)
                .await;
        }

        // Risk-control 1: Human captcha verification
        self.captcha
            .verify(&CaptchaPayload {
                turnstile_token: req.turnstile_token.clone(),
                recaptcha_data: req.recaptcha_data.clone(),
                recaptcha_v3_token: req.recaptcha_v3_token.clone(),
                remote_ip: client_ip.map(str::to_string),
            })
            .await?;

        // Risk-control 2: Email suffix whitelist (bypassed for already-registered users resetting password)
        if self.settings.get_bool("email_whitelist_enable", false).await? {
            let is_registered = self.store.user_exists_by_email(&email).await?;
            if !is_registered {
                let suffixes = get_email_whitelist_suffixes(&self.settings).await?;
                if !verify_email_suffix(&req.email, &suffixes) {
                    return Err(AppError::business(
                        400,
                        400001,
                        "Email suffix is not in whitelist",
                    ));
                }
            }
        }

        // Risk-control 3: atomic 60-second per-email send cooldown (`SET NX EX 60`)
        let cooldown_key = cache_keys::last_send_email_verify_timestamp(&email);
        let acquired = self
            .store
            .cache_set_nx(&cooldown_key, &Utc::now().timestamp().to_string(), 60)
            .await?;
        if !acquired {
            return Err(AppError::business(
                400,
                400001,
                "Email verification code has been sent, please request again later",
            ));
        }

        let code = random_six_digit_code();
        let app_name = self.settings.get_string("app_name", "XBoard").await?;
        let app_url = self.settings.get_string("app_url", "").await?;
        let subject = format!("{app_name}Email verification code");

        let mut vars = HashMap::with_capacity(3);
        vars.insert("name".to_string(), app_name);
        vars.insert("code".to_string(), code.clone());
        vars.insert("url".to_string(), app_url);

        self.store
            .cache_set(&cache_keys::email_verify_code(&email), &code, 300)
            .await?;
        let _ = self
            .store
            .cache_del(&cache_keys::email_verify_attempts(&email))
            .await;

        if let Err(err) = self
            .mail
            .send_email(SendMailRequest {
                email,
                subject,
                template_name: "verify".to_string(),
                template_vars: vars,
            })
            .await
        {
            let _ = self.store.cache_del(&cooldown_key).await;
            return Err(err);
        }

        Ok(true)
    }

    /// 2. `POST /passport/comm/pv` (`Passport\CommController@pv`).
    pub async fn record_invite_pv(&self, req: &InvitePvRequest) -> AppResult<bool> {
        if let Some(ref code) = req.invite_code {
            let trimmed = code.trim();
            if !trimmed.is_empty() && trimmed.len() <= 64 {
                self.store.increment_invite_pv(trimmed).await?;
            }
        }
        Ok(true)
    }

    /// 3. `POST /passport/auth/register` (`AuthController@register` + `RegisterService`).
    pub async fn register(
        &self,
        req: &RegisterRequest,
        client_ip: Option<&str>,
    ) -> AppResult<AuthDataResponse> {
        let email = Self::validate_email_input(&req.email)?;
        validate_new_password(&req.password)?;

        // Branch 1: Per-IP registration rate limit
        let ip_limit_enabled = self
            .settings
            .get_bool("register_limit_by_ip_enable", false)
            .await?;
        let ip_key = client_ip.map(cache_keys::register_ip_rate_limit);

        if ip_limit_enabled && let Some(ref key) = ip_key {
            let current_ip_count = self
                .store
                .cache_get(key)
                .await?
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(0);
            let max_count = self.settings.get_i64("register_limit_count", 3).await?;
            if current_ip_count >= max_count {
                let minutes = self.settings.get_i64("register_limit_expire", 60).await?;
                return Err(AppError::TooManyRequests(format!(
                    "Register frequently, please try again after {minutes} minute"
                )));
            }
        }

        // Branch 2: Human captcha verification
        self.captcha
            .verify(&CaptchaPayload {
                turnstile_token: req.turnstile_token.clone(),
                recaptcha_data: req.recaptcha_data.clone(),
                recaptcha_v3_token: req.recaptcha_v3_token.clone(),
                remote_ip: client_ip.map(str::to_string),
            })
            .await?;

        // Branch 3: Email suffix whitelist
        if self.settings.get_bool("email_whitelist_enable", false).await? {
            let suffixes = get_email_whitelist_suffixes(&self.settings).await?;
            if !verify_email_suffix(&req.email, &suffixes) {
                return Err(AppError::business(
                    400,
                    400001,
                    "Email suffix is not in the Whitelist",
                ));
            }
        }

        // Branch 4: Gmail alias dot/plus restriction
        if self
            .settings
            .get_bool("email_gmail_limit_enable", false)
            .await?
        {
            let prefix = req.email.split('@').next().unwrap_or("");
            if prefix.contains('.') || prefix.contains('+') {
                return Err(AppError::business(
                    400,
                    400001,
                    "Gmail alias is not supported",
                ));
            }
        }

        // Branch 5: Registration closed switch
        if self.settings.get_bool("stop_register", false).await? {
            return Err(AppError::business(400, 400001, "Registration has closed"));
        }

        // Branch 6: Forced invitation code presence
        let invite_force = self.settings.get_bool("invite_force", false).await?;
        let clean_invite = req
            .invite_code
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if invite_force && clean_invite.is_none() {
            return Err(AppError::validation(
                "You must use the invitation code to register",
            ));
        }

        // Branch 7: Email verification code check (with brute-force attempt cap `L15` + atomic consume `M13`)
        let email_verify_enabled = self.settings.get_bool("email_verify", false).await?;
        let verify_key = cache_keys::email_verify_code(&email);
        let attempts_key = cache_keys::email_verify_attempts(&email);
        if email_verify_enabled {
            let code = req
                .email_code
                .as_deref()
                .map(str::trim)
                .filter(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_digit()))
                .ok_or_else(|| AppError::validation("Email verification code cannot be empty"))?;

            let attempts = self
                .store
                .cache_get(&attempts_key)
                .await?
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(0);
            if attempts >= MAX_EMAIL_CODE_ATTEMPTS {
                let _ = self.store.cache_del(&verify_key).await;
                return Err(AppError::TooManyRequests(
                    "Too many incorrect email verification attempts, please request a new code"
                        .to_string(),
                ));
            }

            let cached_code = self.store.cache_get(&verify_key).await?;
            match cached_code {
                Some(ref expected) if constant_time_eq_str(expected, code) => {}
                _ => {
                    let next_attempts = self
                        .store
                        .cache_incr_with_ttl(&attempts_key, 300)
                        .await
                        .unwrap_or(attempts + 1);
                    if next_attempts >= MAX_EMAIL_CODE_ATTEMPTS {
                        let _ = self.store.cache_del(&verify_key).await;
                    }
                    return Err(AppError::business(
                        400,
                        400001,
                        "Incorrect email verification code",
                    ));
                }
            }
        }

        // Branch 8: Pre-check duplicate email
        if self.store.user_exists_by_email(&email).await? {
            return Err(AppError::business(400, 400201, "Email already exists"));
        }

        // Atomically consume the one-time email verification code right before user creation (`M13`)
        if email_verify_enabled {
            let code = req.email_code.as_deref().map(str::trim).unwrap_or_default();
            let taken = self.store.cache_take(&verify_key).await?;
            if !taken
                .as_deref()
                .is_some_and(|expected| constant_time_eq_str(expected, code))
            {
                return Err(AppError::business(
                    400,
                    400001,
                    "Incorrect email verification code",
                ));
            }
            let _ = self.store.cache_del(&attempts_key).await;
        }

        // Resolve trial / registration gift plan (`UserService::setTryOutPlan`)
        let try_out_plan_id = self.settings.get_i64("try_out_plan_id", 0).await?;
        let (plan_id, group_id, transfer_enable, speed_limit, device_limit, expired_at) =
            if try_out_plan_id > 0 {
                match self.store.find_plan_by_id(try_out_plan_id).await? {
                    Some(plan) => {
                        let try_out_hours =
                            self.settings.get_i64("try_out_hour", 1).await?.max(0);
                        let exp = Utc::now() + Duration::seconds(try_out_hours.saturating_mul(3600));
                        (
                            Some(plan.id),
                            plan.group_id,
                            plan_transfer_to_bytes(plan.transfer_enable),
                            plan.speed_limit,
                            plan.device_limit,
                            Some(exp),
                        )
                    }
                    None => (None, None, 0, None, None, None),
                }
            } else {
                (None, None, 0, None, None, None)
            };

        let remind_expire = self.settings.get_bool("default_remind_expire", true).await?;
        let remind_traffic = self
            .settings
            .get_bool("default_remind_traffic", true)
            .await?;
        let invite_never_expire = self.settings.get_bool("invite_never_expire", false).await?;
        let password_hash = hash_password_argon2_async(&req.password).await?;

        let created_user = self
            .store
            .create_user_transactional(CreateUserSpec {
                email: email.clone(),
                password_hash,
                invite_code: clean_invite,
                invite_force,
                invite_never_expire,
                uuid: Uuid::new_v4(),
                subscription_token: random_hex_32(),
                remind_expire,
                remind_traffic,
                plan_id,
                group_id,
                transfer_enable,
                speed_limit,
                device_limit,
                expired_at,
                last_login_ip: client_ip.map(str::to_string),
            })
            .await?;

        if ip_limit_enabled && let Some(ref key) = ip_key {
            let expire_mins = self
                .settings
                .get_i64("register_limit_expire", 60)
                .await?
                .max(1);
            let ttl = u64::try_from(expire_mins.saturating_mul(60)).unwrap_or(3600);
            let _ = self.store.cache_incr_with_ttl(key, ttl).await;
        }

        self.issue_auth_data(&created_user).await
    }

    /// 4. `POST /passport/auth/login` (`AuthController@login` + `LoginService::login`).
    pub async fn login(
        &self,
        req: &LoginRequest,
        client_ip: Option<&str>,
    ) -> AppResult<AuthDataResponse> {
        let email = normalize_email(&req.email);
        if email.is_empty() {
            return Err(AppError::validation("Email can not be empty"));
        }
        validate_login_password(&req.password)?;

        // Per-IP login failure rate limit (`H1`)
        let ip_err_key = client_ip
            .filter(|s| !s.trim().is_empty())
            .map(cache_keys::login_ip_error_limit);
        let mut ip_errors: i64 = 0;
        if let Some(ref ikey) = ip_err_key {
            ip_errors = self
                .store
                .cache_get(ikey)
                .await?
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(0);
            if ip_errors >= MAX_LOGIN_ERRORS_PER_IP {
                return Err(AppError::TooManyRequests(
                    "Too many failed login attempts from your IP, please try again later."
                        .to_string(),
                ));
            }
        }

        let pwd_limit_enabled = self.settings.get_bool("password_limit_enable", true).await?;
        let err_key = cache_keys::password_error_limit(&email);
        let mut current_errors: i64 = 0;

        if pwd_limit_enabled {
            current_errors = self
                .store
                .cache_get(&err_key)
                .await?
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(0);
            let max_errors = self.settings.get_i64("password_limit_count", 5).await?;
            if current_errors >= max_errors {
                let minutes = self.settings.get_i64("password_limit_expire", 60).await?;
                return Err(AppError::TooManyRequests(format!(
                    "There are too many password errors, please try again after {minutes} minutes."
                )));
            }
        }

        let Some(user) = self.store.find_user_by_email(&email).await? else {
            // L14: Run dummy Argon2id verification so non-existent email takes identical CPU time!
            dummy_verify_password_async(&req.password).await;
            if let Some(ref ikey) = ip_err_key {
                let _ = self.store.cache_incr_with_ttl(ikey, 900).await;
            }
            return Err(AppError::business(
                400,
                400001,
                "Incorrect email or password",
            ));
        };

        let verify_outcome = verify_password_async(
            &req.password,
            &user.password,
            user.password_algo.as_deref(),
            user.password_salt.as_deref(),
        )
        .await?;

        if !verify_outcome.valid {
            if pwd_limit_enabled {
                let expire_mins = self
                    .settings
                    .get_i64("password_limit_expire", 60)
                    .await?
                    .max(1);
                let ttl = u64::try_from(expire_mins.saturating_mul(60)).unwrap_or(3600);
                let _ = self.store.cache_incr_with_ttl(&err_key, ttl).await;
            }
            if let Some(ref ikey) = ip_err_key {
                let _ = self.store.cache_incr_with_ttl(ikey, 900).await;
            }
            return Err(AppError::business(
                400,
                400001,
                "Incorrect email or password",
            ));
        }

        if user.banned {
            return Err(AppError::business(
                400,
                400001,
                "Your account has been suspended",
            ));
        }

        // Transparently rehash legacy MD5 / SHA256 passwords to Argon2id on successful login
        let upgraded_hash = if verify_outcome.needs_rehash {
            Some(hash_password_argon2_async(&req.password).await?)
        } else {
            None
        };

        self.store
            .record_login(user.id, upgraded_hash.as_deref(), client_ip)
            .await?;

        if pwd_limit_enabled && current_errors > 0 {
            let _ = self.store.cache_del(&err_key).await;
        }
        if let Some(ref ikey) = ip_err_key
            && ip_errors > 0
        {
            let _ = self.store.cache_del(ikey).await;
        }

        self.issue_auth_data(&user).await
    }

    /// 5. `POST /passport/auth/forget` (`AuthController@forget` + `LoginService::resetPassword`).
    pub async fn reset_password(&self, req: &ForgetPasswordRequest) -> AppResult<bool> {
        let email = Self::validate_email_input(&req.email)?;
        validate_new_password(&req.password)?;

        let code = req.email_code.trim();
        if code.is_empty() {
            return Err(AppError::validation("Email verification code cannot be empty"));
        }
        if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
            return Err(AppError::validation("Incorrect email verification code"));
        }

        let forget_key = cache_keys::forget_request_limit(&email);
        let attempts = self
            .store
            .cache_get(&forget_key)
            .await?
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0);
        if attempts >= 3 {
            let _ = self.store.cache_del(&cache_keys::email_verify_code(&email)).await;
            return Err(AppError::TooManyRequests(
                "Reset failed, Please try again later".to_string(),
            ));
        }

        let verify_key = cache_keys::email_verify_code(&email);
        let cached_code = self.store.cache_get(&verify_key).await?;
        match cached_code {
            Some(ref expected) if constant_time_eq_str(expected, code) => {}
            _ => {
                let next_attempts = self
                    .store
                    .cache_incr_with_ttl(&forget_key, 300)
                    .await
                    .unwrap_or(attempts + 1);
                if next_attempts >= 3 {
                    let _ = self.store.cache_del(&verify_key).await;
                }
                return Err(AppError::business(
                    400,
                    400001,
                    "Incorrect email verification code",
                ));
            }
        }

        let Some(user) = self.store.find_user_by_email(&email).await? else {
            return Err(AppError::business(
                400,
                400001,
                "This email is not registered in the system",
            ));
        };

        // Atomically consume verification code (`M13`)
        let taken = self.store.cache_take(&verify_key).await?;
        if !taken
            .as_deref()
            .is_some_and(|expected| constant_time_eq_str(expected, code))
        {
            return Err(AppError::business(
                400,
                400001,
                "Incorrect email verification code",
            ));
        }

        let new_hash = hash_password_argon2_async(&req.password).await?;
        self.store.reset_user_password(user.id, &new_hash).await?;
        self.auth.invalidate_user(user.id).await;
        let _ = self.store.cache_del(&forget_key).await;

        Ok(true)
    }

    /// Resolves trusted base frontend URL (`admin_setting('app_url')`), rejecting untrusted Host/Origin poisoning (`H4`).
    async fn resolve_base_url(
        &self,
        fallback_origin: Option<&str>,
        allow_fallback_when_unconfigured: bool,
    ) -> AppResult<String> {
        let configured = self.settings.get_string("app_url", "").await?;
        if !configured.trim().is_empty() {
            return Ok(configured.trim().trim_end_matches('/').to_string());
        }
        let safe_mode = self.settings.get_bool("safe_mode_enable", false).await?;
        if !allow_fallback_when_unconfigured || safe_mode {
            return Err(AppError::business(
                400,
                400,
                "System app_url is not configured",
            ));
        }
        if let Some(orig) = fallback_origin.map(str::trim).filter(|s| !s.is_empty())
            && let Ok(parsed) = validate_public_http_url(orig, false)
            && let Some(host) = parsed.host_str()
        {
            let origin = match parsed.port() {
                Some(port) => format!("{}://{host}:{port}", parsed.scheme()),
                None => format!("{}://{host}", parsed.scheme()),
            };
            return Ok(origin);
        }
        Ok(String::new())
    }

    /// 6. `POST /passport/auth/loginWithMailLink` (`MailLinkService::handleMailLink`).
    pub async fn send_login_mail_link(
        &self,
        req: &MailLinkRequest,
        fallback_origin: Option<&str>,
    ) -> AppResult<bool> {
        let email = Self::validate_email_input(&req.email)?;

        if !self
            .settings
            .get_bool("login_with_mail_link_enable", false)
            .await?
        {
            return Err(AppError::NotFound("Not Found".to_string()));
        }

        let cooldown_key = cache_keys::last_send_login_with_mail_link(&email);
        if self.store.cache_get(&cooldown_key).await?.is_some() {
            return Err(AppError::TooManyRequests(
                "Sending frequently, please try again later".to_string(),
            ));
        }

        // Privacy protection: silently return `true` if the email does not belong to an existing user
        let Some(user) = self.store.find_user_by_email(&email).await? else {
            return Ok(true);
        };

        let base_url = self.resolve_base_url(fallback_origin, true).await?;
        let code = random_hex_32();
        self.store
            .cache_set(&cache_keys::temp_token(&code), &user.id.to_string(), 300)
            .await?;
        self.store
            .cache_set(&cooldown_key, &Utc::now().timestamp().to_string(), 60)
            .await?;

        let target_redirect = sanitize_relative_redirect(req.redirect.as_deref());
        let encoded_redirect: String =
            url::form_urlencoded::byte_serialize(target_redirect.as_bytes()).collect();
        let link = format!("{base_url}/#/login?verify={code}&redirect={encoded_redirect}");

        let app_name = self.settings.get_string("app_name", "XBoard").await?;
        let mut vars = HashMap::with_capacity(3);
        vars.insert("name".to_string(), app_name.clone());
        vars.insert("link".to_string(), link);
        vars.insert("url".to_string(), base_url);

        let _ = self
            .mail
            .send_email(SendMailRequest {
                email: user.email,
                subject: format!("Login to {app_name}"),
                template_name: "mailLogin".to_string(),
                template_vars: vars,
            })
            .await?;

        Ok(true)
    }

    /// 7. `GET /passport/auth/token2Login` (`AuthController@token2Login`).
    pub async fn token_to_login(
        &self,
        query: &Token2LoginQuery,
        fallback_origin: Option<&str>,
    ) -> AppResult<Token2LoginOutcome> {
        if let Some(ref tok) = query.token {
            let trimmed = tok.trim();
            if !trimmed.is_empty() {
                // H5: Verify `token` exists in Redis BEFORE redirecting to block open-redirect abuse!
                if !trimmed.bytes().all(|b| b.is_ascii_hexdigit())
                    || self
                        .store
                        .cache_get(&cache_keys::temp_token(trimmed))
                        .await?
                        .is_none()
                {
                    return Err(AppError::business(400, 400001, "Token error"));
                }
                let target_redirect = sanitize_relative_redirect(query.redirect.as_deref());
                let encoded_token: String =
                    url::form_urlencoded::byte_serialize(trimmed.as_bytes()).collect();
                let encoded_redirect: String =
                    url::form_urlencoded::byte_serialize(target_redirect.as_bytes()).collect();
                let base_url = self.resolve_base_url(fallback_origin, true).await?;
                let target = format!(
                    "{base_url}/#/login?verify={encoded_token}&redirect={encoded_redirect}"
                );
                return Ok(Token2LoginOutcome::Redirect(target));
            }
        }

        if let Some(ref verify_code) = query.verify {
            let trimmed = verify_code.trim();
            if !trimmed.is_empty() {
                let temp_key = cache_keys::temp_token(trimmed);
                // M13: Atomically consume one-time `TEMP_TOKEN_*` so concurrent requests cannot replay it!
                let Some(uid_str) = self.store.cache_take(&temp_key).await? else {
                    return Err(AppError::business(400, 400001, "Token error"));
                };
                let Ok(user_id) = uid_str.parse::<i64>() else {
                    return Err(AppError::business(400, 400001, "Token error"));
                };

                let Some(user) = self.store.find_user_by_id(user_id).await? else {
                    return Err(AppError::business(400, 400001, "User not found"));
                };
                if user.banned {
                    return Err(AppError::business(400, 400001, "User not found"));
                }

                let auth_data = self.issue_auth_data(&user).await?;
                return Ok(Token2LoginOutcome::Authenticated(auth_data));
            }
        }

        Err(AppError::business(400, 400001, "Invalid request"))
    }

    /// 8. `POST /passport/auth/getQuickLoginUrl` (`AuthController@getQuickLoginUrl`).
    pub async fn get_quick_login_url(
        &self,
        raw_authorization: Option<&str>,
        redirect: Option<&str>,
        fallback_origin: Option<&str>,
    ) -> AppResult<String> {
        let raw_auth = raw_authorization
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| AppError::Unauthorized("授权失败，请先登录".to_string()))?;

        let principal = self
            .auth
            .verify_user_bearer(raw_auth)
            .await
            .map_err(|_| AppError::Unauthorized("账号信息已过期，请重新登录".to_string()))?;

        let code = random_hex_32();
        self.store
            .cache_set(&cache_keys::temp_token(&code), &principal.id.to_string(), 60)
            .await?;

        let target_redirect = sanitize_relative_redirect(redirect);
        let encoded_redirect: String =
            url::form_urlencoded::byte_serialize(target_redirect.as_bytes()).collect();
        let base_url = self.resolve_base_url(fallback_origin, true).await?;

        Ok(format!(
            "{base_url}/#/login?verify={code}&redirect={encoded_redirect}"
        ))
    }
}
