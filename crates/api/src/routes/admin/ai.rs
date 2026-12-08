use axum::Json;
use axum::extract::{Path, State};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xboard_core::services::ai::{
    AiProviderDto, AiProviderIdRequest, AiProviderSaveRequest, AiProviderTestResult, AiSettings,
};

use crate::extractors::{AdminUser, FlexibleBody};
use crate::response::{ApiEnvelope, ApiResult};
use crate::state::AppState;

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/ai/provider/fetch",
    tag = "AdminAi",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses((status = 200, description = "Sanitized AI provider configurations", body = ApiEnvelope<Vec<AiProviderDto>>))
)]
pub async fn ai_provider_fetch(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<Vec<AiProviderDto>>>> {
    let data = state.ai_service()?.list_providers().await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/ai/provider/save",
    tag = "AdminAi",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = AiProviderSaveRequest,
    responses((status = 200, description = "AI provider saved with write-only key", body = ApiEnvelope<AiProviderDto>))
)]
pub async fn ai_provider_save(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<AiProviderSaveRequest>,
) -> ApiResult<Json<ApiEnvelope<AiProviderDto>>> {
    let data = state.ai_service()?.save_provider(&req).await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/ai/provider/test",
    tag = "AdminAi",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = AiProviderSaveRequest,
    responses((status = 200, description = "AI provider test succeeded", body = ApiEnvelope<AiProviderTestResult>))
)]
pub async fn ai_provider_test(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<AiProviderSaveRequest>,
) -> ApiResult<Json<ApiEnvelope<AiProviderTestResult>>> {
    let data = state.ai_service()?.test_provider(&req).await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/ai/provider/delete",
    tag = "AdminAi",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = AiProviderIdRequest,
    responses((status = 200, description = "Non-default AI provider deleted", body = ApiEnvelope<bool>))
)]
pub async fn ai_provider_delete(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<AiProviderIdRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let data = state.ai_service()?.delete_provider(req.id).await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/ai/provider/clearKey",
    tag = "AdminAi",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = AiProviderIdRequest,
    responses((status = 200, description = "AI provider key cleared", body = ApiEnvelope<AiProviderDto>))
)]
pub async fn ai_provider_clear_key(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<AiProviderIdRequest>,
) -> ApiResult<Json<ApiEnvelope<AiProviderDto>>> {
    let data = state.ai_service()?.clear_provider_key(req.id).await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/ai/settings/fetch",
    tag = "AdminAi",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses((status = 200, description = "AI availability, quotas and retention", body = ApiEnvelope<AiSettings>))
)]
pub async fn ai_settings_fetch(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<AiSettings>>> {
    let data = state.ai_service()?.get_settings().await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/ai/settings/save",
    tag = "AdminAi",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = AiSettings,
    responses((status = 200, description = "AI settings saved", body = ApiEnvelope<AiSettings>))
)]
pub async fn ai_settings_save(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<AiSettings>,
) -> ApiResult<Json<ApiEnvelope<AiSettings>>> {
    let data = state.ai_service()?.save_settings(&req).await?;
    Ok(ApiEnvelope::success(data))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(ai_provider_fetch))
        .routes(routes!(ai_provider_save))
        .routes(routes!(ai_provider_delete))
        .routes(routes!(ai_provider_clear_key))
        .routes(routes!(ai_settings_fetch))
        .routes(routes!(ai_settings_save))
}

/// Long-running AI provider connection test route (up to `provider.timeout_secs <= 600s`),
/// mounted outside the default 30s HTTP request timeout layer while retaining full admin auth,
/// secure_path verification, audit logging, and concurrency limits.
pub fn long_running_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(ai_provider_test))
}
