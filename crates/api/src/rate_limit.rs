use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::sync::Arc;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::HeaderValue;
use axum::http::header::RETRY_AFTER;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use governor::clock::DefaultClock;
use governor::state::keyed::DashMapStateStore;
use governor::{Quota, RateLimiter};
use xboard_core::error::AppError;
use xboard_core::security::resolve_trusted_client_ip;

use crate::response::ApiError;
use crate::state::AppState;

type KeyedLimiter = RateLimiter<String, DashMapStateStore<String>, DefaultClock>;

/// Two-tier per-IP GCRA rate limiter powered by `governor` (`H1`):
/// - `auth_limiter`: protects authentication, verification code, coupon, gift-card, and webhook endpoints.
/// - `general_limiter`: protects general user/guest/client endpoints against volumetric floods.
#[derive(Clone)]
pub struct ApiRateLimiter {
    auth_limiter: Arc<KeyedLimiter>,
    general_limiter: Arc<KeyedLimiter>,
}

impl Default for ApiRateLimiter {
    fn default() -> Self {
        Self::new(30, 60, 300, 1200)
    }
}

impl ApiRateLimiter {
    /// Constructs a two-tier keyed limiter:
    /// - `auth_burst` / `auth_per_minute`: burst & per-minute replenishment for sensitive endpoints.
    /// - `general_burst` / `general_per_minute`: burst & per-minute replenishment for general endpoints.
    pub fn new(
        auth_burst: u32,
        auth_per_minute: u32,
        general_burst: u32,
        general_per_minute: u32,
    ) -> Self {
        let auth_quota = Quota::per_minute(
            NonZeroU32::new(auth_per_minute.max(1)).expect("non-zero quota"),
        )
        .allow_burst(NonZeroU32::new(auth_burst.max(1)).expect("non-zero burst"));

        let general_quota = Quota::per_minute(
            NonZeroU32::new(general_per_minute.max(1)).expect("non-zero quota"),
        )
        .allow_burst(NonZeroU32::new(general_burst.max(1)).expect("non-zero burst"));

        Self {
            auth_limiter: Arc::new(RateLimiter::keyed(auth_quota)),
            general_limiter: Arc::new(RateLimiter::keyed(general_quota)),
        }
    }

    pub fn check_path(&self, ip_key: &str, path: &str) -> Result<(), u64> {
        // Node communication endpoints authenticate via dedicated ServerToken and multiplex behind node IPs
        if path.starts_with("/api/v1/server/") || path.starts_with("/api/v2/server/") {
            return Ok(());
        }

        let is_sensitive = path.starts_with("/api/v1/passport/")
            || path.starts_with("/api/v2/passport/")
            || path == "/api/v1/user/gift-card/redeem"
            || path == "/api/v1/user/gift-card/check"
            || path == "/api/v1/user/coupon/check"
            || path == "/api/v1/guest/telegram/webhook";

        if is_sensitive && self.auth_limiter.check_key(&ip_key.to_string()).is_err() {
            return Err(5);
        }

        if self.general_limiter.check_key(&ip_key.to_string()).is_err() {
            return Err(2);
        }

        Ok(())
    }

    /// Evicts expired IP keys and shrinks backing DashMaps to bound long-term memory under IP churn (`Extra #11`).
    pub fn cleanup_stale(&self) {
        self.auth_limiter.retain_recent();
        self.auth_limiter.shrink_to_fit();
        self.general_limiter.retain_recent();
        self.general_limiter.shrink_to_fit();
    }
}

pub async fn api_rate_limit_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let peer_ip = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip());
    let xff = req
        .headers()
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok());
    let x_real_ip = req
        .headers()
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok());

    let ip_key = resolve_trusted_client_ip(peer_ip, xff, x_real_ip, &state.trusted_proxies)
        .unwrap_or_else(|| "local-inproc".to_string());

    let path = req.uri().path();
    if let Err(retry_secs) = state.rate_limiter.check_path(&ip_key, path) {
        let mut resp = ApiError(AppError::TooManyRequests(
            "Too many requests, please slow down".to_string(),
        ))
        .into_response();
        if let Ok(val) = HeaderValue::from_str(&retry_secs.to_string()) {
            resp.headers_mut().insert(RETRY_AFTER, val);
        }
        return resp;
    }

    next.run(req).await
}
