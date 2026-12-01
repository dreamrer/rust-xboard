use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;

use arc_swap::ArcSwap;
use chrono::Utc;
use redis::AsyncCommands;
use redis::aio::ConnectionManager;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use tracing::{info, warn};
use utoipa::ToSchema;

use crate::error::{AppError, AppResult};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const CACHE_OP_TIMEOUT: Duration = Duration::from_millis(800);
const CIRCUIT_BREAKER_COOLDOWN_MS: i64 = 15_000;

/// Admin-facing runtime status for optional Redis caching (`GET/POST /system/redisCache`).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RedisCacheStatusDto {
    /// Whether `REDIS_URL` is configured in the deployment environment.
    pub configured: bool,
    /// Whether the PostgreSQL `redis_cache_enable` switch is currently enabled.
    pub enabled: bool,
    /// Whether this instance currently has a healthy active Redis connection.
    pub connected: bool,
    /// One of `"disabled"`, `"active"`, or `"fallback"`.
    pub state: String,
    /// Human-readable status summary displayed in the admin panel.
    pub message: String,
    /// Optional last redacted connection/runtime error when in `"fallback"` state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// Strips embedded passwords from any `redis://user:pass@host` or `rediss://...` substrings
/// before logging or surfacing diagnostics to the admin UI.
pub fn redact_redis_error(raw: &str) -> String {
    let mut out = raw.to_string();
    for scheme in ["redis://", "rediss://"] {
        let mut search_from = 0;
        while let Some(rel_idx) = out[search_from..].find(scheme) {
            let start = search_from + rel_idx + scheme.len();
            let rest = &out[start..];
            let end_rel = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ','))
                .unwrap_or(rest.len());
            let authority_and_path = &rest[..end_rel];
            if let Some(at_idx) = authority_and_path.find('@') {
                out.replace_range(start..(start + at_idx), "***");
                search_from = start + 4;
            } else {
                search_from = start + end_rel;
            }
        }
    }
    out
}

/// Shared multiplexed async Redis connection manager.
/// Cloning `RedisPool` is cheap and lock-free across Tokio tasks.
#[derive(Clone)]
pub struct RedisPool {
    client: redis::Client,
    manager: ConnectionManager,
}

impl RedisPool {
    pub async fn connect(redis_url: &str) -> AppResult<Self> {
        let client = redis::Client::open(redis_url)?;
        let manager = tokio::time::timeout(CONNECT_TIMEOUT, ConnectionManager::new(client.clone()))
            .await
            .map_err(|_| anyhow::anyhow!("Redis connection timed out after 3s"))??;
        let pool = Self { client, manager };
        let _ = tokio::time::timeout(CONNECT_TIMEOUT, pool.ping())
            .await
            .map_err(|_| anyhow::anyhow!("Redis PING timed out after 3s"))??;
        info!("Redis async ConnectionManager initialized");
        Ok(pool)
    }

    pub fn client(&self) -> &redis::Client {
        &self.client
    }

    pub fn connection(&self) -> ConnectionManager {
        self.manager.clone()
    }

    pub async fn ping(&self) -> AppResult<String> {
        let mut conn = self.manager.clone();
        let pong: String = redis::cmd("PING").query_async(&mut conn).await?;
        Ok(pong)
    }

    pub async fn get_string(&self, key: &str) -> AppResult<Option<String>> {
        let mut conn = self.manager.clone();
        let val: Option<String> = conn.get(key).await?;
        Ok(val)
    }

    pub async fn set_string(&self, key: &str, value: &str, ttl_secs: Option<u64>) -> AppResult<()> {
        let mut conn = self.manager.clone();
        match ttl_secs {
            Some(ttl) => {
                let _: () = conn.set_ex(key, value, ttl.max(1)).await?;
            }
            None => {
                let _: () = conn.set(key, value).await?;
            }
        }
        Ok(())
    }

    pub async fn del(&self, key: &str) -> AppResult<()> {
        let mut conn = self.manager.clone();
        let _: usize = conn.del(key).await?;
        Ok(())
    }

    /// Atomically fetches and deletes `key` in a single server-side Lua execution (`M13` TOCTOU prevention).
    pub async fn get_del(&self, key: &str) -> AppResult<Option<String>> {
        let mut conn = self.manager.clone();
        let val: Option<String> = redis::Script::new(
            "local v = redis.call('GET', KEYS[1]); if v then redis.call('DEL', KEYS[1]) end; return v",
        )
        .key(key)
        .invoke_async(&mut conn)
        .await?;
        Ok(val)
    }

    /// Atomically increments `key` and sets `EXPIRE` on first creation.
    pub async fn incr_with_ttl(&self, key: &str, ttl_secs: u64) -> AppResult<i64> {
        let mut conn = self.manager.clone();
        let count: i64 = redis::Script::new(
            "local c = redis.call('INCR', KEYS[1]); if c == 1 then redis.call('EXPIRE', KEYS[1], ARGV[1]) end; return c",
        )
        .key(key)
        .arg(ttl_secs)
        .invoke_async(&mut conn)
        .await?;
        Ok(count)
    }

    /// Fetches multiple keys in a single `MGET` round-trip (`C1-perf` N+1 fix).
    pub async fn mget_strings(&self, keys: &[String]) -> AppResult<Vec<Option<String>>> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let mut conn = self.manager.clone();
        let vals: Vec<Option<String>> = redis::cmd("MGET").arg(keys).query_async(&mut conn).await?;
        Ok(vals)
    }

    /// Writes multiple `(key, value, ttl_secs)` entries using chunked Redis pipelines.
    pub async fn set_strings_ex_batch(&self, entries: &[(String, String, u64)]) -> AppResult<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let mut conn = self.manager.clone();
        for chunk in entries.chunks(256) {
            let mut pipe = redis::pipe();
            for (k, v, ttl) in chunk {
                pipe.cmd("SET")
                    .arg(k)
                    .arg(v)
                    .arg("EX")
                    .arg((*ttl).max(1))
                    .ignore();
            }
            let _: () = pipe.query_async(&mut conn).await?;
        }
        Ok(())
    }

    /// Deletes multiple keys in a single `DEL` round-trip.
    pub async fn del_many(&self, keys: &[String]) -> AppResult<()> {
        if keys.is_empty() {
            return Ok(());
        }
        let mut conn = self.manager.clone();
        let _: usize = redis::cmd("DEL").arg(keys).query_async(&mut conn).await?;
        Ok(())
    }

    /// Atomically sets `key` only if absent (`SET key value NX EX ttl`). Returns `true` if acquired.
    pub async fn set_nx_ex(&self, key: &str, value: &str, ttl_secs: u64) -> AppResult<bool> {
        let mut conn = self.manager.clone();
        let res: Option<String> = redis::cmd("SET")
            .arg(key)
            .arg(value)
            .arg("NX")
            .arg("EX")
            .arg(ttl_secs.max(1))
            .query_async(&mut conn)
            .await?;
        Ok(res.as_deref() == Some("OK"))
    }
}

struct RuntimeRedisInner {
    configured_url: Option<String>,
    enabled: AtomicBool,
    pool: ArcSwap<Option<Arc<RedisPool>>>,
    unhealthy_until_ms: AtomicI64,
    last_error: std::sync::RwLock<Option<String>>,
    connect_lock: Mutex<()>,
}

/// Optional, hot-toggleable Redis read-cache runtime with automatic PostgreSQL fallback.
///
/// - Defaults to disabled (`PostgreSQL + in-process cache only`) with zero startup Redis dependency.
/// - Admins can toggle `redis_cache_enable` live without restarting any panel replica.
/// - If Redis temporarily disconnects while enabled, a 15s circuit breaker immediately falls back
///   to PostgreSQL with 0ms penalty and recovers automatically once Redis responds to `PING`.
#[derive(Clone)]
pub struct RuntimeRedisCache {
    inner: Arc<RuntimeRedisInner>,
}

impl RuntimeRedisCache {
    pub fn new(configured_url: Option<String>) -> Self {
        let normalized = configured_url
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty());
        Self {
            inner: Arc::new(RuntimeRedisInner {
                configured_url: normalized,
                enabled: AtomicBool::new(false),
                pool: ArcSwap::from_pointee(None),
                unhealthy_until_ms: AtomicI64::new(0),
                last_error: std::sync::RwLock::new(None),
                connect_lock: Mutex::new(()),
            }),
        }
    }

    /// Disabled cache handle for PostgreSQL-only deployments and unit tests.
    pub fn disabled() -> Self {
        Self::new(None)
    }

    pub fn is_configured(&self) -> bool {
        self.inner.configured_url.is_some()
    }

    pub fn is_enabled(&self) -> bool {
        self.inner.enabled.load(Ordering::Acquire)
    }

    fn is_circuit_open(&self) -> bool {
        let until = self.inner.unhealthy_until_ms.load(Ordering::Acquire);
        until > 0 && Utc::now().timestamp_millis() < until
    }

    /// Returns the live `RedisPool` ONLY when enabled, connected, and not tripped by the circuit breaker.
    pub fn active_pool(&self) -> Option<Arc<RedisPool>> {
        if !self.is_enabled() || self.is_circuit_open() {
            return None;
        }
        self.inner.pool.load_full().as_ref().clone()
    }

    /// Records a runtime Redis failure and opens the 15s circuit breaker so subsequent requests
    /// immediately fall back to PostgreSQL without waiting for timeouts.
    pub fn report_failure(&self, err: &dyn std::fmt::Display) {
        let redacted = redact_redis_error(&err.to_string());
        let until = Utc::now().timestamp_millis() + CIRCUIT_BREAKER_COOLDOWN_MS;
        let prev = self
            .inner
            .unhealthy_until_ms
            .swap(until, Ordering::AcqRel);
        if let Ok(mut guard) = self.inner.last_error.write() {
            *guard = Some(redacted.clone());
        }
        if prev == 0 || Utc::now().timestamp_millis() >= prev {
            warn!(
                error = %redacted,
                cooldown_secs = CIRCUIT_BREAKER_COOLDOWN_MS / 1000,
                "Redis cache temporarily unavailable; falling back to PostgreSQL"
            );
        }
    }

    pub fn report_success(&self) {
        if self.inner.unhealthy_until_ms.swap(0, Ordering::AcqRel) != 0
            && let Ok(mut guard) = self.inner.last_error.write()
        {
            *guard = None;
        }
    }

    /// Tests connectivity to configured `REDIS_URL` (`CONNECT + PING` within 3s) and activates
    /// Redis caching on this instance if healthy. Fails cleanly without flipping `enabled` on error.
    pub async fn test_and_enable(&self) -> AppResult<RedisCacheStatusDto> {
        let Some(ref url) = self.inner.configured_url else {
            return Err(AppError::validation(
                "未配置环境变量 REDIS_URL，请先在部署配置中设置后再启用 Redis 缓存",
            ));
        };

        let _guard = self.inner.connect_lock.lock().await;
        match RedisPool::connect(url).await {
            Ok(pool) => {
                self.inner.pool.store(Arc::new(Some(Arc::new(pool))));
                self.inner.unhealthy_until_ms.store(0, Ordering::Release);
                if let Ok(mut err_guard) = self.inner.last_error.write() {
                    *err_guard = None;
                }
                self.inner.enabled.store(true, Ordering::Release);
                info!("Redis cache enabled after connectivity verification");
                Ok(self.status())
            }
            Err(err) => {
                let redacted = redact_redis_error(&err.to_string());
                if let Ok(mut err_guard) = self.inner.last_error.write() {
                    *err_guard = Some(redacted.clone());
                }
                Err(AppError::business(
                    400,
                    400001,
                    format!("Redis 连接测试失败，已继续使用 PostgreSQL：{redacted}"),
                ))
            }
        }
    }

    /// Immediately disables Redis caching on this instance and drops the active pool.
    pub fn disable(&self) -> RedisCacheStatusDto {
        self.inner.enabled.store(false, Ordering::Release);
        self.inner.pool.store(Arc::new(None));
        self.inner.unhealthy_until_ms.store(0, Ordering::Release);
        if let Ok(mut err_guard) = self.inner.last_error.write() {
            *err_guard = None;
        }
        info!("Redis cache disabled; serving from PostgreSQL + in-process cache");
        self.status()
    }

    /// Reconciles local runtime state with the persisted `redis_cache_enable` flag in PostgreSQL.
    /// Invoked once at startup and periodically (~10s) so multi-instance deployments toggle live
    /// without restarting and recover automatically after transient Redis outages.
    pub async fn sync_from_flag(&self, db_enabled: bool) {
        if !db_enabled {
            if self.is_enabled() || self.inner.pool.load().is_some() {
                let _ = self.disable();
            }
            return;
        }

        self.inner.enabled.store(true, Ordering::Release);

        let Some(ref url) = self.inner.configured_url else {
            if let Ok(mut err_guard) = self.inner.last_error.write() {
                *err_guard = Some("未配置 REDIS_URL".to_string());
            }
            return;
        };

        let existing = self.inner.pool.load_full().as_ref().clone();
        let circuit_open = self.is_circuit_open();
        let was_unhealthy = self.inner.unhealthy_until_ms.load(Ordering::Acquire) > 0;

        // Healthy & connected: nothing to reconnect.
        if existing.is_some() && !was_unhealthy {
            return;
        }
        // Still inside failure cooldown window: wait before probing again.
        if circuit_open {
            return;
        }

        let _guard = self.inner.connect_lock.lock().await;
        if !self.is_enabled() {
            return;
        }

        // If we already hold a ConnectionManager after cooldown expired, probe with PING first.
        if let Some(pool) = self.inner.pool.load_full().as_ref().clone() {
            match tokio::time::timeout(CONNECT_TIMEOUT, pool.ping()).await {
                Ok(Ok(_)) => {
                    self.report_success();
                    info!("Redis cache recovered and re-enabled automatically");
                    return;
                }
                Ok(Err(err)) => {
                    self.report_failure(&err);
                    return;
                }
                Err(_) => {
                    self.report_failure(&"Redis PING timed out");
                    return;
                }
            }
        }

        match RedisPool::connect(url).await {
            Ok(pool) => {
                self.inner.pool.store(Arc::new(Some(Arc::new(pool))));
                self.report_success();
                info!("Redis cache connected via live PostgreSQL toggle sync");
            }
            Err(err) => {
                self.report_failure(&err);
            }
        }
    }

    pub fn status(&self) -> RedisCacheStatusDto {
        let configured = self.is_configured();
        let enabled = self.is_enabled();
        let connected = enabled
            && self.inner.pool.load().is_some()
            && self.inner.unhealthy_until_ms.load(Ordering::Acquire) == 0;
        let last_error = self
            .inner
            .last_error
            .read()
            .ok()
            .and_then(|g| g.clone());

        if !enabled {
            let message = if configured {
                "Redis 缓存未启用（当前使用 PostgreSQL + 进程内缓存）".to_string()
            } else {
                "未配置 REDIS_URL，当前使用 PostgreSQL + 进程内缓存".to_string()
            };
            return RedisCacheStatusDto {
                configured,
                enabled: false,
                connected: false,
                state: "disabled".to_string(),
                message,
                last_error: None,
            };
        }

        if connected {
            RedisCacheStatusDto {
                configured,
                enabled: true,
                connected: true,
                state: "active".to_string(),
                message: "Redis 缓存已启用".to_string(),
                last_error: None,
            }
        } else {
            RedisCacheStatusDto {
                configured,
                enabled: true,
                connected: false,
                state: "fallback".to_string(),
                message: "Redis 暂时不可用，已自动回退到 PostgreSQL".to_string(),
                last_error,
            }
        }
    }

    // -------------------------------------------------------------------------
    // Best-effort cache helpers (never return error; trip circuit breaker on fail)
    // -------------------------------------------------------------------------

    pub async fn get_string(&self, key: &str) -> Option<String> {
        let pool = self.active_pool()?;
        match tokio::time::timeout(CACHE_OP_TIMEOUT, pool.get_string(key)).await {
            Ok(Ok(val)) => {
                self.report_success();
                val
            }
            Ok(Err(err)) => {
                self.report_failure(&err);
                None
            }
            Err(_) => {
                self.report_failure(&"Redis GET timed out");
                None
            }
        }
    }

    /// Returns `Some(values)` on a successful Redis `MGET`, or `None` when Redis is disabled/unavailable.
    pub async fn mget_strings(&self, keys: &[String]) -> Option<Vec<Option<String>>> {
        if keys.is_empty() {
            return Some(Vec::new());
        }
        let pool = self.active_pool()?;
        match tokio::time::timeout(CACHE_OP_TIMEOUT, pool.mget_strings(keys)).await {
            Ok(Ok(vals)) => {
                self.report_success();
                Some(vals)
            }
            Ok(Err(err)) => {
                self.report_failure(&err);
                None
            }
            Err(_) => {
                self.report_failure(&"Redis MGET timed out");
                None
            }
        }
    }

    pub async fn set_string(&self, key: &str, value: &str, ttl_secs: u64) {
        let Some(pool) = self.active_pool() else {
            return;
        };
        match tokio::time::timeout(CACHE_OP_TIMEOUT, pool.set_string(key, value, Some(ttl_secs)))
            .await
        {
            Ok(Ok(())) => self.report_success(),
            Ok(Err(err)) => self.report_failure(&err),
            Err(_) => self.report_failure(&"Redis SET timed out"),
        }
    }

    pub async fn set_strings_ex_batch(&self, entries: &[(String, String, u64)]) {
        if entries.is_empty() {
            return;
        }
        let Some(pool) = self.active_pool() else {
            return;
        };
        match tokio::time::timeout(CACHE_OP_TIMEOUT, pool.set_strings_ex_batch(entries)).await {
            Ok(Ok(())) => self.report_success(),
            Ok(Err(err)) => self.report_failure(&err),
            Err(_) => self.report_failure(&"Redis pipelined SET timed out"),
        }
    }

    pub async fn del(&self, key: &str) {
        let Some(pool) = self.active_pool() else {
            return;
        };
        match tokio::time::timeout(CACHE_OP_TIMEOUT, pool.del(key)).await {
            Ok(Ok(())) => self.report_success(),
            Ok(Err(err)) => self.report_failure(&err),
            Err(_) => self.report_failure(&"Redis DEL timed out"),
        }
    }

    pub async fn del_many(&self, keys: &[String]) {
        if keys.is_empty() {
            return;
        }
        let Some(pool) = self.active_pool() else {
            return;
        };
        match tokio::time::timeout(CACHE_OP_TIMEOUT, pool.del_many(keys)).await {
            Ok(Ok(())) => self.report_success(),
            Ok(Err(err)) => self.report_failure(&err),
            Err(_) => self.report_failure(&"Redis DEL batch timed out"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_redis_credentials_from_errors() {
        let msg = "failed to connect to redis://default:s3cr3tPass@10.0.0.5:6379/0: connection refused";
        let clean = redact_redis_error(msg);
        assert!(!clean.contains("s3cr3tPass"));
        assert!(clean.contains("redis://***@10.0.0.5:6379/0"));
    }

    #[tokio::test]
    async fn runtime_redis_cache_defaults_disabled_and_falls_back_cleanly() {
        let unconfigured = RuntimeRedisCache::disabled();
        let st = unconfigured.status();
        assert!(!st.configured);
        assert!(!st.enabled);
        assert!(!st.connected);
        assert_eq!(st.state, "disabled");
        assert!(unconfigured.active_pool().is_none());
        assert!(unconfigured.test_and_enable().await.is_err());
        assert!(!unconfigured.is_enabled());

        // Configured with unreachable port: test_and_enable must fail cleanly without flipping enabled
        let unreachable = RuntimeRedisCache::new(Some("redis://127.0.0.1:1/0".to_string()));
        assert!(unreachable.status().configured);
        assert_eq!(unreachable.status().state, "disabled");
        assert!(unreachable.test_and_enable().await.is_err());
        assert!(!unreachable.is_enabled());
        assert_eq!(unreachable.status().state, "disabled");

        // Live sync when DB flag is enabled but Redis is unreachable enters automatic fallback
        unreachable.sync_from_flag(true).await;
        let fb = unreachable.status();
        assert!(fb.enabled);
        assert!(!fb.connected);
        assert_eq!(fb.state, "fallback");
        assert!(unreachable.active_pool().is_none());

        // Disabling clears fallback cleanly
        let off = unreachable.disable();
        assert!(!off.enabled);
        assert_eq!(off.state, "disabled");
        assert!(off.last_error.is_none());
    }
}
