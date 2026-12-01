use axum::Json;
use axum::Router;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::http::header::AUTHORIZATION;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xboard_core::services::passport::{
    AuthDataResponse, ForgetPasswordRequest, InvitePvRequest, LoginRequest, MailLinkRequest,
    QuickLoginUrlRequest, RegisterRequest, SendEmailVerifyRequest, Token2LoginOutcome,
    Token2LoginQuery,
};

use crate::extractors::{ClientIp, FlexibleBody, RequestOrigin};
use crate::response::{ApiEnvelope, ApiResult};
use crate::state::AppState;

/// `POST /api/v1/passport/comm/sendEmailVerify` — Send 6-digit email verification code.
#[utoipa::path(
    post,
    path = "/api/v1/passport/comm/sendEmailVerify",
    tag = "Passport",
    request_body = SendEmailVerifyRequest,
    responses(
        (status = 200, description = "Verification code queued/sent", body = ApiEnvelope<bool>),
        (status = 400, description = "Captcha, whitelist, or cooldown check failed"),
        (status = 422, description = "Invalid email format")
    )
)]
pub async fn send_email_verify(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    FlexibleBody(req): FlexibleBody<SendEmailVerifyRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state
        .passport_service()?
        .send_email_verify(&req, ip.as_deref())
        .await?;
    Ok(ApiEnvelope::success(ok))
}

/// `POST /api/v1/passport/comm/pv` — Record invitation link page view.
#[utoipa::path(
    post,
    path = "/api/v1/passport/comm/pv",
    tag = "Passport",
    request_body = InvitePvRequest,
    responses(
        (status = 200, description = "PV recorded", body = ApiEnvelope<bool>)
    )
)]
pub async fn invite_pv(
    State(state): State<AppState>,
    FlexibleBody(req): FlexibleBody<InvitePvRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.passport_service()?.record_invite_pv(&req).await?;
    Ok(ApiEnvelope::success(ok))
}

/// `POST /api/v1/passport/auth/register` — Register a new user account.
#[utoipa::path(
    post,
    path = "/api/v1/passport/auth/register",
    tag = "Passport",
    request_body = RegisterRequest,
    responses(
        (status = 200, description = "Registered and authenticated", body = ApiEnvelope<AuthDataResponse>),
        (status = 400, description = "Whitelist, Gmail alias, closed registration, or duplicate email"),
        (status = 422, description = "Validation failed"),
        (status = 429, description = "IP registration rate limit exceeded")
    )
)]
pub async fn register(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    FlexibleBody(req): FlexibleBody<RegisterRequest>,
) -> ApiResult<Json<ApiEnvelope<AuthDataResponse>>> {
    let auth_data = state
        .passport_service()?
        .register(&req, ip.as_deref())
        .await?;
    Ok(ApiEnvelope::success(auth_data))
}

/// `POST /api/v1/passport/auth/login` — Authenticate with email & password.
#[utoipa::path(
    post,
    path = "/api/v1/passport/auth/login",
    tag = "Passport",
    request_body = LoginRequest,
    responses(
        (status = 200, description = "Authenticated", body = ApiEnvelope<AuthDataResponse>),
        (status = 400, description = "Invalid credentials or suspended account"),
        (status = 422, description = "Validation failed"),
        (status = 429, description = "Too many failed password attempts")
    )
)]
pub async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    FlexibleBody(req): FlexibleBody<LoginRequest>,
) -> ApiResult<Json<ApiEnvelope<AuthDataResponse>>> {
    let auth_data = state.passport_service()?.login(&req, ip.as_deref()).await?;
    Ok(ApiEnvelope::success(auth_data))
}

/// `POST /api/v1/passport/auth/forget` — Reset password using email verification code.
#[utoipa::path(
    post,
    path = "/api/v1/passport/auth/forget",
    tag = "Passport",
    request_body = ForgetPasswordRequest,
    responses(
        (status = 200, description = "Password reset succeeded", body = ApiEnvelope<bool>),
        (status = 400, description = "Invalid verification code or unregistered email"),
        (status = 422, description = "Validation failed"),
        (status = 429, description = "Too many failed reset attempts")
    )
)]
pub async fn forget_password(
    State(state): State<AppState>,
    FlexibleBody(req): FlexibleBody<ForgetPasswordRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.passport_service()?.reset_password(&req).await?;
    Ok(ApiEnvelope::success(ok))
}

/// `POST /api/v1/passport/auth/loginWithMailLink` — Request passwordless magic login email.
#[utoipa::path(
    post,
    path = "/api/v1/passport/auth/loginWithMailLink",
    tag = "Passport",
    request_body = MailLinkRequest,
    responses(
        (status = 200, description = "Magic login email processed", body = ApiEnvelope<bool>),
        (status = 404, description = "Magic link login is disabled"),
        (status = 429, description = "Cooldown active")
    )
)]
pub async fn login_with_mail_link(
    State(state): State<AppState>,
    RequestOrigin(origin): RequestOrigin,
    FlexibleBody(req): FlexibleBody<MailLinkRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state
        .passport_service()?
        .send_login_mail_link(&req, origin.as_deref())
        .await?;
    Ok(ApiEnvelope::success(ok))
}

/// `GET /api/v1/passport/auth/token2Login` — Exchange temporary verify token or redirect.
#[utoipa::path(
    get,
    path = "/api/v1/passport/auth/token2Login",
    tag = "Passport",
    params(
        ("token" = Option<String>, Query, description = "Direct redirect token"),
        ("verify" = Option<String>, Query, description = "One-time verification token"),
        ("redirect" = Option<String>, Query, description = "Frontend redirect route")
    ),
    responses(
        (status = 200, description = "Token exchanged for session", body = ApiEnvelope<AuthDataResponse>),
        (status = 302, description = "Redirected to frontend login route"),
        (status = 400, description = "Invalid or expired token")
    )
)]
pub async fn token_to_login(
    State(state): State<AppState>,
    RequestOrigin(origin): RequestOrigin,
    Query(query): Query<Token2LoginQuery>,
) -> ApiResult<Response> {
    match state
        .passport_service()?
        .token_to_login(&query, origin.as_deref())
        .await?
    {
        Token2LoginOutcome::Redirect(target) => Ok(Redirect::temporary(&target).into_response()),
        Token2LoginOutcome::Authenticated(auth_data) => {
            Ok(ApiEnvelope::success(auth_data).into_response())
        }
    }
}

/// `POST /api/v1/passport/auth/getQuickLoginUrl` — Generate a 60s one-time quick login URL.
#[utoipa::path(
    post,
    path = "/api/v1/passport/auth/getQuickLoginUrl",
    tag = "Passport",
    request_body = QuickLoginUrlRequest,
    responses(
        (status = 200, description = "Quick login URL generated", body = ApiEnvelope<String>),
        (status = 401, description = "Missing or expired authorization token")
    )
)]
pub async fn get_quick_login_url(
    State(state): State<AppState>,
    headers: HeaderMap,
    RequestOrigin(origin): RequestOrigin,
    FlexibleBody(req): FlexibleBody<QuickLoginUrlRequest>,
) -> ApiResult<Json<ApiEnvelope<String>>> {
    let header_auth = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let effective_auth = req.auth_data.as_deref().or(header_auth.as_deref());

    let url = state
        .passport_service()?
        .get_quick_login_url(effective_auth, req.redirect.as_deref(), origin.as_deref())
        .await?;
    Ok(ApiEnvelope::success(url))
}

/// V1 Passport OpenAPI router (`/api/v1/passport/*`).
pub fn passport_v1_openapi_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(send_email_verify))
        .routes(routes!(invite_pv))
        .routes(routes!(register))
        .routes(routes!(login))
        .routes(routes!(forget_password))
        .routes(routes!(login_with_mail_link))
        .routes(routes!(token_to_login))
        .routes(routes!(get_quick_login_url))
}

/// V2 Passport compatibility router (`/api/v2/passport/*`, mirrors `app/Http/Routes/V2/PassportRoute.php`).
pub fn passport_v2_router() -> Router<AppState> {
    Router::new()
        .route("/api/v2/passport/comm/sendEmailVerify", post(send_email_verify))
        .route("/api/v2/passport/comm/pv", post(invite_pv))
        .route("/api/v2/passport/auth/register", post(register))
        .route("/api/v2/passport/auth/login", post(login))
        .route("/api/v2/passport/auth/forget", post(forget_password))
        .route("/api/v2/passport/auth/loginWithMailLink", post(login_with_mail_link))
        .route("/api/v2/passport/auth/token2Login", get(token_to_login))
        .route("/api/v2/passport/auth/getQuickLoginUrl", post(get_quick_login_url))
}
