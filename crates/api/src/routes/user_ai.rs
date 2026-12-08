use std::convert::Infallible;
use std::time::Duration;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::header::CACHE_CONTROL;
use axum::http::{HeaderName, HeaderValue};
use axum::response::sse::{Event, KeepAlive};
use axum::response::{IntoResponse, Response, Sse};
use futures_util::stream;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xboard_core::services::ai::{
    AiMessageDto, AiPublicConfig, AiSendRequest, AiSessionCreateRequest, AiSessionDeleteRequest,
    AiSessionDto, AiSessionQuery, AiStreamEvent,
};

use crate::extractors::{AuthUser, FlexibleBody};
use crate::response::{ApiEnvelope, ApiResult};
use crate::state::AppState;

const X_ACCEL_BUFFERING: HeaderName = HeaderName::from_static("x-accel-buffering");

#[utoipa::path(
    get,
    path = "/api/v1/user/ai/config",
    tag = "AiAssistant",
    responses((status = 200, description = "AI availability and current daily quota", body = ApiEnvelope<AiPublicConfig>))
)]
pub async fn ai_config(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
) -> ApiResult<Json<ApiEnvelope<AiPublicConfig>>> {
    let data = state.ai_service()?.public_config(user.id).await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    post,
    path = "/api/v1/user/ai/session/create",
    tag = "AiAssistant",
    request_body = AiSessionCreateRequest,
    responses((status = 200, description = "AI session created", body = ApiEnvelope<AiSessionDto>))
)]
pub async fn ai_session_create(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    FlexibleBody(req): FlexibleBody<AiSessionCreateRequest>,
) -> ApiResult<Json<ApiEnvelope<AiSessionDto>>> {
    let data = state.ai_service()?.create_session(user.id, &req).await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    get,
    path = "/api/v1/user/ai/session/fetch",
    tag = "AiAssistant",
    responses((status = 200, description = "Current user's AI sessions", body = ApiEnvelope<Vec<AiSessionDto>>))
)]
pub async fn ai_session_fetch(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
) -> ApiResult<Json<ApiEnvelope<Vec<AiSessionDto>>>> {
    let data = state.ai_service()?.list_sessions(user.id).await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    get,
    path = "/api/v1/user/ai/message/fetch",
    tag = "AiAssistant",
    params(("session_id" = uuid::Uuid, Query, description = "Owned AI session ID")),
    responses((status = 200, description = "AI session messages", body = ApiEnvelope<Vec<AiMessageDto>>))
)]
pub async fn ai_message_fetch(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    Query(query): Query<AiSessionQuery>,
) -> ApiResult<Json<ApiEnvelope<Vec<AiMessageDto>>>> {
    let data = state
        .ai_service()?
        .list_messages(user.id, query.session_id)
        .await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    post,
    path = "/api/v1/user/ai/session/delete",
    tag = "AiAssistant",
    request_body = AiSessionDeleteRequest,
    responses((status = 200, description = "AI session deleted", body = ApiEnvelope<bool>))
)]
pub async fn ai_session_delete(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    FlexibleBody(req): FlexibleBody<AiSessionDeleteRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let data = state.ai_service()?.delete_session(user.id, &req).await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    post,
    path = "/api/v1/user/ai/message/send",
    tag = "AiAssistant",
    request_body = AiSendRequest,
    responses(
        (status = 200, description = "Server-sent events: thinking, delta, done, error", body = AiStreamEvent, content_type = "text/event-stream"),
        (status = 429, description = "AI rate, concurrency, or token quota exceeded")
    )
)]
pub async fn ai_message_send(
    State(state): State<AppState>,
    AuthUser(user): AuthUser,
    FlexibleBody(req): FlexibleBody<AiSendRequest>,
) -> ApiResult<Response> {
    let receiver = state.ai_service()?.start_chat(user.id, req).await?;
    let event_stream = stream::unfold(receiver, |mut receiver| async move {
        receiver.recv().await.map(|event| {
            let name = match event {
                AiStreamEvent::Thinking { .. } => "thinking",
                AiStreamEvent::Delta { .. } => "delta",
                AiStreamEvent::Done { .. } => "done",
                AiStreamEvent::Error { .. } => "error",
            };
            let data = serde_json::to_string(&event).unwrap_or_else(|_| {
                "{\"type\":\"error\",\"code\":\"serialization_failed\",\"message\":\"响应序列化失败\"}".into()
            });
            (Ok::<Event, Infallible>(Event::default().event(name).data(data)), receiver)
        })
    });
    let mut response = Sse::new(event_stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keepalive"),
        )
        .into_response();
    response.headers_mut().insert(
        CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-transform"),
    );
    response
        .headers_mut()
        .insert(X_ACCEL_BUFFERING, HeaderValue::from_static("no"));
    Ok(response)
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(ai_config))
        .routes(routes!(ai_session_create))
        .routes(routes!(ai_session_fetch))
        .routes(routes!(ai_message_fetch))
        .routes(routes!(ai_session_delete))
        .routes(routes!(ai_message_send))
}
