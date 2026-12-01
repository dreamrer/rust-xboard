use std::env;

use anyhow::{Context, Result};

use crate::security::{IpCidr, parse_trusted_proxy_cidrs, validate_jwt_secret_strength};

/// Application bootstrap configuration loaded from environment variables.
#[derive(Debug, Clone)]
pub struct EnvConfig {
    pub app_host: String,
    pub app_port: u16,
    pub database_url: String,
    pub database_max_connections: u32,
    pub database_min_connections: u32,
    /// Optional Redis connection URL. Left `None` by default so small deployments only need PostgreSQL;
    /// when configured, admins can enable Redis caching live from the control panel without restart.
    pub redis_url: Option<String>,
    pub jwt_secret: String,
    pub jwt_ttl_seconds: u64,
    pub trusted_proxies: Vec<IpCidr>,
    pub cors_allowed_origins: Vec<String>,
    pub max_concurrent_requests: usize,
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

        let web_user_dist =
            env::var("WEB_USER_DIST").unwrap_or_else(|_| "./web-user/dist".to_string());
        let web_admin_dist =
            env::var("WEB_ADMIN_DIST").unwrap_or_else(|_| "./web-admin/dist".to_string());

        Ok(Self {
            app_host,
            app_port,
            database_url,
            database_max_connections,
            database_min_connections,
            redis_url,
            jwt_secret,
            jwt_ttl_seconds,
            trusted_proxies,
            cors_allowed_origins,
            max_concurrent_requests,
            web_user_dist,
            web_admin_dist,
        })
    }
}
