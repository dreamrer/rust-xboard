use std::collections::HashMap;
use std::sync::Arc;

use chrono::Utc;
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::Semaphore;
use url::Url;

use crate::error::{AppError, AppResult};
use crate::security::ensure_safe_outbound_url;
use crate::settings::SettingService;

use super::{AiCrypto, AiProvider, AiProviderDto, AiProviderSaveRequest, AiSettings};

#[derive(Clone)]
pub struct AiService {
    pub(crate) db: PgPool,
    pub(crate) settings: SettingService,
    pub(crate) crypto: Option<AiCrypto>,
    pub(crate) http: reqwest::Client,
    pub(crate) stream_limit: Arc<Semaphore>,
}

impl AiService {
    pub fn new(
        db: PgPool,
        settings: SettingService,
        crypto: Option<AiCrypto>,
        max_concurrent_streams: usize,
    ) -> AppResult<Self> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("Xboard-AI/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|err| AppError::Internal(anyhow::anyhow!(err)))?;
        Ok(Self {
            db,
            settings,
            crypto,
            http,
            stream_limit: Arc::new(Semaphore::new(max_concurrent_streams.clamp(1, 64))),
        })
    }

    pub async fn list_providers(&self) -> AppResult<Vec<AiProviderDto>> {
        let rows = sqlx::query_as::<_, AiProvider>(
            "SELECT * FROM v2_ai_provider ORDER BY is_default DESC, id ASC",
        )
        .fetch_all(&self.db)
        .await?;
        Ok(rows.into_iter().map(AiProviderDto::from).collect())
    }

    pub async fn default_provider(&self) -> AppResult<AiProvider> {
        sqlx::query_as::<_, AiProvider>(
            "SELECT * FROM v2_ai_provider WHERE is_default = TRUE AND enabled = TRUE LIMIT 1",
        )
        .fetch_optional(&self.db)
        .await?
        .ok_or_else(|| AppError::business(503, 50301, "未配置可用的默认 AI 供应商"))
    }

    pub(crate) async fn provider_by_id(&self, id: i64) -> AppResult<AiProvider> {
        sqlx::query_as::<_, AiProvider>("SELECT * FROM v2_ai_provider WHERE id = $1")
            .bind(id)
            .fetch_optional(&self.db)
            .await?
            .ok_or_else(|| AppError::NotFound("AI 供应商配置不存在".into()))
    }

    pub async fn save_provider(&self, req: &AiProviderSaveRequest) -> AppResult<AiProviderDto> {
        let base_url =
            normalize_provider_base_url(&req.base_url, req.allow_private_base_url).await?;
        validate_provider_request(req)?;
        let ai_enabled = self.get_settings().await?.enabled;
        let mut tx = self.db.begin().await?;
        // Serialize provider mutations (first-provider default assignment, default switching,
        // deletion, and key clearing) to eliminate TOCTOU races and unique-default collisions.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('v2_ai_provider'))")
            .execute(&mut *tx)
            .await?;
        let existing = if let Some(id) = req.id {
            Some(
                sqlx::query_as::<_, AiProvider>(
                    "SELECT * FROM v2_ai_provider WHERE id = $1 FOR UPDATE",
                )
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| AppError::NotFound("AI 供应商配置不存在".into()))?,
            )
        } else {
            None
        };

        if existing.as_ref().is_some_and(|row| row.is_default) && !req.is_default {
            return Err(AppError::validation(
                "请先将其他供应商设为默认，再取消当前默认配置",
            ));
        }
        if ai_enabled
            && ((existing.as_ref().is_some_and(|row| row.is_default)
                && (!req.enabled || !req.is_default))
                || (req.is_default && !req.enabled))
        {
            return Err(AppError::validation("AI 启用期间默认供应商必须保持启用"));
        }

        let new_key = req
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if let Some(ref existing_row) = existing {
            ensure_saved_key_reuse_allowed(
                &existing_row.base_url,
                &base_url,
                existing_row.api_key_ciphertext.is_some(),
                new_key.is_some(),
            )?;
        }
        let encrypted = if let Some(key) = new_key {
            Some(self.crypto()?.encrypt(key)?)
        } else {
            None
        };
        let key_ciphertext = encrypted.as_ref().map(|value| value.0.clone()).or_else(|| {
            existing
                .as_ref()
                .and_then(|row| row.api_key_ciphertext.clone())
        });
        let key_nonce = encrypted
            .as_ref()
            .map(|value| value.1.clone())
            .or_else(|| existing.as_ref().and_then(|row| row.api_key_nonce.clone()));
        let key_version = encrypted
            .as_ref()
            .map(|value| value.2)
            .or_else(|| existing.as_ref().and_then(|row| row.encryption_key_version));

        let provider_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM v2_ai_provider")
            .fetch_one(&mut *tx)
            .await?;
        let is_default = req.is_default || provider_count == 0;
        if is_default {
            sqlx::query("UPDATE v2_ai_provider SET is_default = FALSE, updated_at = NOW() WHERE is_default = TRUE")
                .execute(&mut *tx)
                .await?;
        }

        let row = if let Some(id) = req.id {
            sqlx::query_as::<_, AiProvider>(
                r#"
                UPDATE v2_ai_provider SET
                    name = $2, driver = 'openai_compatible', base_url = $3, model = $4,
                    api_key_ciphertext = $5, api_key_nonce = $6, encryption_key_version = $7,
                    context_window = $8, max_output_tokens = $9, max_tokens_field = $10,
                    stream_usage = $11, timeout_secs = $12,
                    allow_private_base_url = $13, enabled = $14, is_default = $15,
                    updated_at = NOW()
                WHERE id = $1
                RETURNING *
                "#,
            )
            .bind(id)
            .bind(req.name.trim())
            .bind(&base_url)
            .bind(req.model.trim())
            .bind(key_ciphertext)
            .bind(key_nonce)
            .bind(key_version)
            .bind(req.context_window)
            .bind(req.max_output_tokens)
            .bind(&req.max_tokens_field)
            .bind(req.stream_usage)
            .bind(req.timeout_secs)
            .bind(req.allow_private_base_url)
            .bind(req.enabled)
            .bind(is_default)
            .fetch_one(&mut *tx)
            .await?
        } else {
            sqlx::query_as::<_, AiProvider>(
                r#"
                INSERT INTO v2_ai_provider (
                    name, driver, base_url, model,
                    api_key_ciphertext, api_key_nonce, encryption_key_version,
                    context_window, max_output_tokens, max_tokens_field, stream_usage,
                    timeout_secs, allow_private_base_url, enabled, is_default,
                    created_at, updated_at
                ) VALUES (
                    $1, 'openai_compatible', $2, $3, $4, $5, $6,
                    $7, $8, $9, $10, $11, $12, $13, $14, NOW(), NOW()
                ) RETURNING *
                "#,
            )
            .bind(req.name.trim())
            .bind(&base_url)
            .bind(req.model.trim())
            .bind(key_ciphertext)
            .bind(key_nonce)
            .bind(key_version)
            .bind(req.context_window)
            .bind(req.max_output_tokens)
            .bind(&req.max_tokens_field)
            .bind(req.stream_usage)
            .bind(req.timeout_secs)
            .bind(req.allow_private_base_url)
            .bind(req.enabled)
            .bind(is_default)
            .fetch_one(&mut *tx)
            .await?
        };
        tx.commit().await?;
        Ok(AiProviderDto::from(row))
    }

    pub async fn delete_provider(&self, id: i64) -> AppResult<bool> {
        let mut tx = self.db.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('v2_ai_provider'))")
            .execute(&mut *tx)
            .await?;
        let provider = sqlx::query_as::<_, AiProvider>(
            "SELECT * FROM v2_ai_provider WHERE id = $1 FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("AI 供应商配置不存在".into()))?;
        if provider.is_default {
            return Err(AppError::validation("请先设置其他默认供应商，再删除该配置"));
        }
        let result = sqlx::query("DELETE FROM v2_ai_provider WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(result.rows_affected() == 1)
    }

    pub async fn clear_provider_key(&self, id: i64) -> AppResult<AiProviderDto> {
        let ai_enabled = self.get_settings().await?.enabled;
        let mut tx = self.db.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('v2_ai_provider'))")
            .execute(&mut *tx)
            .await?;
        let provider = sqlx::query_as::<_, AiProvider>(
            "SELECT * FROM v2_ai_provider WHERE id = $1 FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("AI 供应商配置不存在".into()))?;
        if provider.is_default && ai_enabled {
            return Err(AppError::validation("请先关闭 AI，再清除默认供应商 Key"));
        }
        let row = sqlx::query_as::<_, AiProvider>(
            r#"
            UPDATE v2_ai_provider SET api_key_ciphertext = NULL, api_key_nonce = NULL,
                encryption_key_version = NULL, updated_at = NOW()
            WHERE id = $1 RETURNING *
            "#,
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(AiProviderDto::from(row))
    }

    pub async fn get_settings(&self) -> AppResult<AiSettings> {
        let defaults = AiSettings::default();
        Ok(AiSettings {
            enabled: self
                .settings
                .get_bool("ai_enable", defaults.enabled)
                .await?,
            user_daily_token_quota: self
                .settings
                .get_i64("ai_user_daily_token_quota", defaults.user_daily_token_quota)
                .await?,
            global_daily_token_quota: self
                .settings
                .get_i64(
                    "ai_global_daily_token_quota",
                    defaults.global_daily_token_quota,
                )
                .await?,
            user_daily_request_quota: self
                .settings
                .get_i64(
                    "ai_user_daily_request_quota",
                    i64::from(defaults.user_daily_request_quota),
                )
                .await?
                .clamp(1, 100_000) as i32,
            user_rate_per_minute: self
                .settings
                .get_i64(
                    "ai_user_rate_per_minute",
                    i64::from(defaults.user_rate_per_minute),
                )
                .await?
                .clamp(1, 120) as i32,
            retention_days: self
                .settings
                .get_i64("ai_retention_days", i64::from(defaults.retention_days))
                .await?
                .clamp(1, 365) as i32,
        })
    }

    pub async fn save_settings(&self, settings: &AiSettings) -> AppResult<AiSettings> {
        validate_ai_settings(settings)?;
        if settings.enabled {
            let provider = self.default_provider().await?;
            let _ = self.decrypt_provider_key(&provider)?;
        }
        let values = HashMap::from([
            ("ai_enable".into(), json!(settings.enabled)),
            (
                "ai_user_daily_token_quota".into(),
                json!(settings.user_daily_token_quota),
            ),
            (
                "ai_global_daily_token_quota".into(),
                json!(settings.global_daily_token_quota),
            ),
            (
                "ai_user_daily_request_quota".into(),
                json!(settings.user_daily_request_quota),
            ),
            (
                "ai_user_rate_per_minute".into(),
                json!(settings.user_rate_per_minute),
            ),
            ("ai_retention_days".into(), json!(settings.retention_days)),
        ]);
        self.settings.save_batch(&values).await?;
        self.get_settings().await
    }

    pub(crate) fn crypto(&self) -> AppResult<&AiCrypto> {
        self.crypto
            .as_ref()
            .ok_or_else(|| AppError::business(503, 50302, "服务端未配置 AI_CONFIG_ENCRYPTION_KEY"))
    }

    pub(crate) fn decrypt_provider_key(&self, provider: &AiProvider) -> AppResult<String> {
        let ciphertext = provider
            .api_key_ciphertext
            .as_deref()
            .ok_or_else(|| AppError::business(503, 50303, "默认 AI 供应商未配置 API Key"))?;
        let nonce = provider
            .api_key_nonce
            .as_deref()
            .ok_or_else(|| AppError::business(503, 50303, "默认 AI 供应商 Key 数据不完整"))?;
        self.crypto()?.decrypt(ciphertext, nonce)
    }

    pub async fn test_provider(
        &self,
        req: &AiProviderSaveRequest,
    ) -> AppResult<super::AiProviderTestResult> {
        let (provider, key) = self.provider_for_test(req).await?;
        super::openai::test_connection(&self.http, &provider, &key).await
    }

    pub(crate) async fn provider_for_test(
        &self,
        req: &AiProviderSaveRequest,
    ) -> AppResult<(AiProvider, String)> {
        let base_url =
            normalize_provider_base_url(&req.base_url, req.allow_private_base_url).await?;
        validate_provider_request(req)?;
        let existing = if let Some(id) = req.id {
            Some(self.provider_by_id(id).await?)
        } else {
            None
        };
        let supplied_key = req
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty());
        if let Some(ref existing_row) = existing {
            ensure_saved_key_reuse_allowed(
                &existing_row.base_url,
                &base_url,
                existing_row.api_key_ciphertext.is_some(),
                supplied_key.is_some(),
            )?;
        }
        let (ciphertext, nonce, version) = if supplied_key.is_some() {
            (None, None, None)
        } else {
            (
                existing
                    .as_ref()
                    .and_then(|row| row.api_key_ciphertext.clone()),
                existing.as_ref().and_then(|row| row.api_key_nonce.clone()),
                existing.as_ref().and_then(|row| row.encryption_key_version),
            )
        };
        let provider = AiProvider {
            id: req.id.unwrap_or(0),
            name: req.name.trim().into(),
            driver: "openai_compatible".into(),
            base_url,
            model: req.model.trim().into(),
            api_key_ciphertext: ciphertext,
            api_key_nonce: nonce,
            encryption_key_version: version,
            context_window: req.context_window,
            max_output_tokens: req.max_output_tokens,
            max_tokens_field: req.max_tokens_field.clone(),
            stream_usage: req.stream_usage,
            timeout_secs: req.timeout_secs,
            allow_private_base_url: req.allow_private_base_url,
            enabled: req.enabled,
            is_default: req.is_default,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let key = if let Some(key) = supplied_key {
            key.to_string()
        } else {
            self.decrypt_provider_key(&provider)?
        };
        Ok((provider, key))
    }
}

pub fn ensure_saved_key_reuse_allowed(
    existing_base_url: &str,
    new_base_url: &str,
    has_saved_key: bool,
    has_supplied_key: bool,
) -> AppResult<()> {
    if has_saved_key
        && !has_supplied_key
        && existing_base_url.trim().trim_end_matches('/') != new_base_url.trim().trim_end_matches('/')
    {
        return Err(AppError::validation(
            "修改 Base URL 时请重新填写 API Key，避免已保存密钥发送到新地址",
        ));
    }
    Ok(())
}

pub fn validate_provider_request(req: &AiProviderSaveRequest) -> AppResult<()> {
    if req.name.trim().is_empty() || req.name.chars().count() > 64 {
        return Err(AppError::validation("供应商名称长度须为 1～64 个字符"));
    }
    if req.driver != "openai_compatible" {
        return Err(AppError::validation("当前仅支持 OpenAI 兼容协议"));
    }
    if req.model.trim().is_empty() || req.model.chars().count() > 160 {
        return Err(AppError::validation("模型名称长度须为 1～160 个字符"));
    }
    if !(1_024..=1_000_000).contains(&req.context_window) {
        return Err(AppError::validation(
            "上下文上限须为 1,024～1,000,000 Token",
        ));
    }
    if req.max_output_tokens <= 0
        || i64::from(req.max_output_tokens) + 512 >= i64::from(req.context_window)
    {
        return Err(AppError::validation(
            "最大输出 Token 必须为上下文预留至少 512 Token",
        ));
    }
    if !matches!(
        req.max_tokens_field.as_str(),
        "max_tokens" | "max_completion_tokens"
    ) {
        return Err(AppError::validation("不支持的最大 Token 参数字段"));
    }
    if !(5..=600).contains(&req.timeout_secs) {
        return Err(AppError::validation("请求超时须为 5～600 秒"));
    }
    Ok(())
}

pub fn validate_ai_settings(settings: &AiSettings) -> AppResult<()> {
    if settings.user_daily_token_quota <= 0 || settings.global_daily_token_quota <= 0 {
        return Err(AppError::validation("每日 Token 额度必须大于 0"));
    }
    if settings.user_daily_token_quota > 1_000_000_000
        || settings.global_daily_token_quota > 1_000_000_000_000
    {
        return Err(AppError::validation("每日 Token 额度超出允许范围"));
    }
    if !(1..=100_000).contains(&settings.user_daily_request_quota) {
        return Err(AppError::validation("每用户每日可用次数须为 1～100,000"));
    }
    if !(1..=120).contains(&settings.user_rate_per_minute) {
        return Err(AppError::validation("用户每分钟请求数须为 1～120"));
    }
    if !(1..=365).contains(&settings.retention_days) {
        return Err(AppError::validation("会话保留天数须为 1～365"));
    }
    Ok(())
}

pub async fn normalize_provider_base_url(raw: &str, allow_private: bool) -> AppResult<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 512 {
        return Err(AppError::validation("Base URL 长度须为 1～512 个字符"));
    }
    if trimmed.ends_with("/chat/completions") {
        return Err(AppError::validation(
            "Base URL 请填写 API 根路径，不要包含 /chat/completions",
        ));
    }
    let parsed = Url::parse(trimmed).map_err(|_| AppError::validation("Base URL 格式不合法"))?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(AppError::validation(
            "Base URL 不允许包含凭据、查询参数或片段",
        ));
    }
    ensure_safe_outbound_url(trimmed, allow_private, !allow_private).await?;
    Ok(trimmed.to_string())
}
