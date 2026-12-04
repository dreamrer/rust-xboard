use std::env;

use anyhow::{Context, Result};

use crate::security::{IpCidr, parse_trusted_proxy_cidrs, validate_jwt_secret_strength};

/// Application bootstrap configuration loaded from environment variables.
#[derive(Debug, Clone)]
pub struct EnvConfig {
    pub app_host: String,
    pub app_port: u16,
    pub database_url: String,
    /// Optional dedicated database URL (e.g., non-superuser schema owner) used solely
    /// to execute startup SQLx migrations before serving traffic on least-privilege `database_url`.
    pub migration_database_url: Option<String>,
    pub run_migrations_on_startup: bool,
    pub database_max_connections: u32,
    pub database_min_connections: u32,
    /// Optional Redis connection URL. Left `None` by default so small deployments only need PostgreSQL;
    /// when configured, admins can enable Redis caching live from the control panel without restart.
    pub redis_url: Option<String>,
    pub redis_nodes: Vec<String>,
    pub redis_namespace: Option<String>,
    pub jwt_secret: String,
    pub jwt_ttl_seconds: u64,
    pub ai_crypto: Option<crate::services::ai::AiCrypto>,
    pub ai_max_concurrent_streams: usize,
    pub trusted_proxies: Vec<IpCidr>,
    pub cors_allowed_origins: Vec<String>,
    pub max_concurrent_requests: usize,
    /// Shared concurrency cap for node push/pull endpoints so node bursts cannot saturate the DB pool.
    pub node_report_max_concurrency: usize,
    /// Shared concurrency cap for heavy admin/subscription queries.
    pub heavy_query_max_concurrency: usize,
    /// Bounded concurrency cap for CPU/memory-intensive Argon2id/Bcrypt password hashing.
    pub password_hash_max_concurrency: usize,
    /// Retention window (hours) for `v2_traffic_report_dedup` idempotency keys.
    pub traffic_dedup_retention_hours: i64,
    pub web_user_dist: String,
    pub web_admin_dist: String,
}

impl EnvConfig {
    pub fn from_env() -> Result<Self> {
        let _ = dotenvy::dotenv();

        let app_host = env::var("APP_HOST").unwrap_or_else(|_| "0.0.0.0".to_string());
        let app_port = env::var("APP_PORT")
            .ok()
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(7001);

        let database_url =
            env::var("DATABASE_URL").context("DATABASE_URL environment variable is required")?;
        let migration_database_url = env::var("MIGRATION_DATABASE_URL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let run_migrations_on_startup = env::var("RUN_MIGRATIONS")
            .ok()
            .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no"))
            .unwrap_or(true);
        let database_max_connections = env::var("DATABASE_MAX_CONNECTIONS")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(32)
            .clamp(2, 200);
        let database_min_connections = env::var("DATABASE_MIN_CONNECTIONS")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(4)
            .clamp(1, database_max_connections);

        let redis_url = env::var("REDIS_URL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let redis_nodes: Vec<String> = env::var("REDIS_NODES")
            .ok()
            .map(|v| {
                v.split(',')
                    .map(str::trim)
                    .filter(|node| !node.is_empty())
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        crate::redis_pool::validate_cluster_node_urls(&redis_nodes)?;
        let redis_namespace = env::var("REDIS_NAMESPACE")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());

        let jwt_secret = env::var("JWT_SECRET")
            .context("JWT_SECRET environment variable is required for token signing")?;
        if let Err(reason) = validate_jwt_secret_strength(&jwt_secret) {
            anyhow::bail!("{reason}");
        }

        let jwt_ttl_seconds = env::var("JWT_TTL_SECONDS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(604_800) // 7 days default (`C1`)
            .clamp(300, 2_592_000);

        let ai_crypto = env::var("AI_CONFIG_ENCRYPTION_KEY")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .map(|value| crate::services::ai::AiCrypto::new(&value).map_err(|err| anyhow::anyhow!(err)))
            .transpose()?;
        let ai_max_concurrent_streams = env::var("AI_MAX_CONCURRENT_STREAMS")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(4)
            .clamp(1, 64);

        let trusted_proxies = env::var("TRUSTED_PROXIES")
            .ok()
            .map(|s| parse_trusted_proxy_cidrs(&s))
            .unwrap_or_default();

        let cors_allowed_origins = env::var("CORS_ALLOWED_ORIGINS")
            .ok()
            .map(|s| {
                s.split(',')
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(|v| v.trim_end_matches('/').to_string())
                    .collect()
            })
            .unwrap_or_default();

        let max_concurrent_requests = env::var("MAX_CONCURRENT_REQUESTS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(1024)
            .clamp(16, 65_536);

        let default_node_report_concurrency = (database_max_connections as usize / 2).clamp(4, 64);
        let node_report_max_concurrency = env::var("NODE_REPORT_MAX_CONCURRENCY")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(default_node_report_concurrency)
            .clamp(2, 256);

        let default_heavy_query_concurrency = (database_max_connections as usize / 4).clamp(2, 32);
        let heavy_query_max_concurrency = env::var("HEAVY_QUERY_MAX_CONCURRENCY")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(default_heavy_query_concurrency)
            .clamp(2, 128);

        let password_hash_max_concurrency = crate::crypto::password::resolve_password_hash_max_concurrency();

        let traffic_dedup_retention_hours = env::var("TRAFFIC_DEDUP_RETENTION_HOURS")
            .ok()
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(24)
            .clamp(1, 168);

        let web_user_dist =
            env::var("WEB_USER_DIST").unwrap_or_else(|_| "./web-user/dist".to_string());
        let web_admin_dist =
            env::var("WEB_ADMIN_DIST").unwrap_or_else(|_| "./web-admin/dist".to_string());

        Ok(Self {
            app_host,
            app_port,
            database_url,
            migration_database_url,
            run_migrations_on_startup,
            database_max_connections,
            database_min_connections,
            redis_url,
            redis_nodes,
            redis_namespace,
            jwt_secret,
            jwt_ttl_seconds,
            ai_crypto,
            ai_max_concurrent_streams,
            trusted_proxies,
            cors_allowed_origins,
            max_concurrent_requests,
            node_report_max_concurrency,
            heavy_query_max_concurrency,
            password_hash_max_concurrency,
            traffic_dedup_retention_hours,
            web_user_dist,
            web_admin_dist,
        })
    }
}
