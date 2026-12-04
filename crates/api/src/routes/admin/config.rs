use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use serde_json::{Value, json};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xboard_core::error::AppError;
use xboard_core::redis_pool::RedisCacheStatusDto;
use xboard_core::services::admin::dto::{
    AuditLogPageDto, AuditLogQuery, ConfigFetchQuery, FailedJobsPageDto, FailedJobsQuery,
    MailTemplateDetail, MailTemplateListItem, MailTemplateNameRequest, MailTemplateSaveRequest,
    MailTemplateTestRequest, PluginCodeRequest, PluginConfigUpdateRequest, PluginInfoDto,
    PluginListQuery, PluginTypeDto, QueueStatsDto, QueueWorkloadItemDto, SaveThemeConfigRequest,
    SetTelegramWebhookRequest, SystemStatusDto, ThemeListResponse, ThemeNameRequest,
    ToggleRedisCacheRequest,
};
use xboard_core::services::telegram::SetTelegramWebhookResult;

use crate::extractors::{AdminUser, FlexibleBody};
use crate::response::{ApiEnvelope, ApiResult};
use crate::routes::admin::OptionalFlexibleBody;
use crate::state::AppState;

// =============================================================================
// 1. Config (`V2\Admin\ConfigController`)
// =============================================================================

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/config/fetch",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(
        ("secure_path" = String, Path, description = "Dynamic admin secure path"),
        ("key" = Option<String>, Query, description = "Optional config section key (invite, site, subscribe, frontend, server, email, telegram, app, safe, captcha)")
    ),
    responses(
        (status = 200, description = "System configuration values", body = ApiEnvelope<Value>)
    )
)]
pub async fn config_fetch(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    Query(query): Query<ConfigFetchQuery>,
) -> ApiResult<Json<ApiEnvelope<Value>>> {
    let data = state
        .admin_service()?
        .fetch_config(query.key.as_deref())
        .await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/config/save",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = HashMap<String, Value>,
    responses(
        (status = 200, description = "Configuration saved", body = ApiEnvelope<bool>)
    )
)]
pub async fn config_save(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(payload): FlexibleBody<HashMap<String, Value>>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.admin_service()?.save_config(payload).await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/config/getEmailTemplate",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses(
        (status = 200, description = "Available email template themes", body = ApiEnvelope<Vec<String>>)
    )
)]
pub async fn config_get_email_template(
    State(_state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<Vec<String>>>> {
    Ok(ApiEnvelope::success(vec![
        "default".to_string(),
        "classic".to_string(),
    ]))
}

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/config/getThemeTemplate",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses(
        (status = 200, description = "Available frontend themes", body = ApiEnvelope<Vec<String>>)
    )
)]
pub async fn config_get_theme_template(
    State(_state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<Vec<String>>>> {
    Ok(ApiEnvelope::success(vec!["Xboard".to_string()]))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/config/setTelegramWebhook",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = SetTelegramWebhookRequest,
    responses(
        (status = 200, description = "Telegram Bot webhook registered", body = ApiEnvelope<SetTelegramWebhookResult>)
    )
)]
pub async fn config_set_telegram_webhook(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    OptionalFlexibleBody(req): OptionalFlexibleBody<SetTelegramWebhookRequest>,
) -> ApiResult<Json<ApiEnvelope<SetTelegramWebhookResult>>> {
    let result = state
        .admin_service()?
        .set_telegram_webhook(req.telegram_bot_token.as_deref())
        .await?;
    Ok(ApiEnvelope::success(result))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/config/testSendMail",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses(
        (status = 200, description = "Test email result", body = ApiEnvelope<Value>)
    )
)]
pub async fn config_test_send_mail(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<Value>>> {
    let data = state
        .admin_service()?
        .test_send_mail(&admin.user().email)
        .await?;
    Ok(ApiEnvelope::success(data))
}

// =============================================================================
// 2. Mail Templates (`V2\Admin\MailTemplateController`)
// =============================================================================

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/mail/template/list",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses(
        (status = 200, description = "Email templates list", body = ApiEnvelope<Vec<MailTemplateListItem>>)
    )
)]
pub async fn mail_template_list(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<Vec<MailTemplateListItem>>>> {
    let list = state.admin_service()?.list_mail_templates().await?;
    Ok(ApiEnvelope::success(list))
}

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/mail/template/get",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(
        ("secure_path" = String, Path, description = "Dynamic admin secure path"),
        ("name" = String, Query, description = "Template name (verify, notify, remindExpire, remindTraffic, mailLogin)")
    ),
    responses(
        (status = 200, description = "Email template detail", body = ApiEnvelope<MailTemplateDetail>)
    )
)]
pub async fn mail_template_get(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    Query(query): Query<MailTemplateNameRequest>,
) -> ApiResult<Json<ApiEnvelope<MailTemplateDetail>>> {
    let detail = state.admin_service()?.get_mail_template(&query.name).await?;
    Ok(ApiEnvelope::success(detail))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/mail/template/save",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = MailTemplateSaveRequest,
    responses(
        (status = 200, description = "Template saved", body = ApiEnvelope<bool>)
    )
)]
pub async fn mail_template_save(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<MailTemplateSaveRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.admin_service()?.save_mail_template(&req).await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/mail/template/reset",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = MailTemplateNameRequest,
    responses(
        (status = 200, description = "Template reset to default", body = ApiEnvelope<bool>)
    )
)]
pub async fn mail_template_reset(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<MailTemplateNameRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.admin_service()?.reset_mail_template(&req.name).await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/mail/template/test",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = MailTemplateTestRequest,
    responses(
        (status = 200, description = "Test email sent", body = ApiEnvelope<bool>)
    )
)]
pub async fn mail_template_test(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(admin): AdminUser,
    FlexibleBody(req): FlexibleBody<MailTemplateTestRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let data = state
        .admin_service()?
        .test_mail_template(&req, &admin.user().email)
        .await?;
    Ok(ApiEnvelope::success(data))
}

// =============================================================================
// 3. Theme (`V2\Admin\ThemeController`)
// =============================================================================

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/theme/getThemes",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses(
        (status = 200, description = "Available themes and active theme", body = ApiEnvelope<ThemeListResponse>)
    )
)]
pub async fn theme_get_themes(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<ThemeListResponse>>> {
    let data = state.admin_service()?.get_themes().await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/theme/upload",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses(
        (status = 400, description = "Built-in SPA theme upload not supported at runtime")
    )
)]
pub async fn theme_upload(
    State(_state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    Err(AppError::business(
        400,
        400,
        "Rust 版本采用内置 React 19 SPA 主题，不支持运行时上传 PHP 主题包",
    )
    .into())
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/theme/delete",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = ThemeNameRequest,
    responses(
        (status = 400, description = "Built-in theme cannot be deleted")
    )
)]
pub async fn theme_delete(
    State(_state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(_req): FlexibleBody<ThemeNameRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    Err(AppError::business(400, 400, "默认内置主题不可删除").into())
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/theme/getThemeConfig",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = ThemeNameRequest,
    responses(
        (status = 200, description = "Theme configuration JSON", body = ApiEnvelope<Value>)
    )
)]
pub async fn theme_get_config(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<ThemeNameRequest>,
) -> ApiResult<Json<ApiEnvelope<Value>>> {
    let data = state.admin_service()?.get_theme_config(&req.name).await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/theme/saveThemeConfig",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = SaveThemeConfigRequest,
    responses(
        (status = 200, description = "Saved theme configuration", body = ApiEnvelope<Value>)
    )
)]
pub async fn theme_save_config(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<SaveThemeConfigRequest>,
) -> ApiResult<Json<ApiEnvelope<Value>>> {
    let data = state
        .admin_service()?
        .save_theme_config(&req.name, req.config)
        .await?;
    Ok(ApiEnvelope::success(data))
}

// =============================================================================
// 4. Plugins (`V2\Admin\PluginController`)
// =============================================================================

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/plugin/types",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses(
        (status = 200, description = "Supported plugin categories", body = ApiEnvelope<Vec<PluginTypeDto>>)
    )
)]
pub async fn plugin_types(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<Vec<PluginTypeDto>>>> {
    let types = state.admin_service()?.plugin_types();
    Ok(ApiEnvelope::success(types))
}

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/plugin/getPlugins",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(
        ("secure_path" = String, Path, description = "Dynamic admin secure path"),
        ("type" = Option<String>, Query, description = "Optional plugin category filter")
    ),
    responses(
        (status = 200, description = "Built-in plugins list with state", body = ApiEnvelope<Vec<PluginInfoDto>>)
    )
)]
pub async fn plugin_list(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    Query(query): Query<PluginListQuery>,
) -> ApiResult<Json<ApiEnvelope<Vec<PluginInfoDto>>>> {
    let list = state
        .admin_service()?
        .list_plugins(query.plugin_type.as_deref())
        .await?;
    Ok(ApiEnvelope::success(list))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/plugin/upload",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses(
        (status = 400, description = "Built-in Rust drivers cannot be uploaded dynamically")
    )
)]
pub async fn plugin_upload(
    State(_state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    Err(AppError::business(
        400,
        400,
        "Rust 版本采用编译期内置安全插件驱动，不支持运行时上传 PHP 插件包",
    )
    .into())
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/plugin/delete",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = PluginCodeRequest,
    responses(
        (status = 400, description = "Built-in plugins cannot be deleted")
    )
)]
pub async fn plugin_delete(
    State(_state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(_req): FlexibleBody<PluginCodeRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    Err(AppError::business(400, 400, "内置核心插件不可删除，请使用禁用或卸载功能").into())
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/plugin/install",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = PluginCodeRequest,
    responses(
        (status = 200, description = "Plugin installed", body = ApiEnvelope<bool>)
    )
)]
pub async fn plugin_install(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<PluginCodeRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.admin_service()?.install_plugin(&req.code).await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/plugin/uninstall",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = PluginCodeRequest,
    responses(
        (status = 200, description = "Plugin uninstalled", body = ApiEnvelope<bool>)
    )
)]
pub async fn plugin_uninstall(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<PluginCodeRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.admin_service()?.uninstall_plugin(&req.code).await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/plugin/enable",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = PluginCodeRequest,
    responses(
        (status = 200, description = "Plugin enabled", body = ApiEnvelope<bool>)
    )
)]
pub async fn plugin_enable(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<PluginCodeRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state
        .admin_service()?
        .set_plugin_enabled(&req.code, true)
        .await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/plugin/disable",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = PluginCodeRequest,
    responses(
        (status = 200, description = "Plugin disabled", body = ApiEnvelope<bool>)
    )
)]
pub async fn plugin_disable(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<PluginCodeRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state
        .admin_service()?
        .set_plugin_enabled(&req.code, false)
        .await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/plugin/config",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(
        ("secure_path" = String, Path, description = "Dynamic admin secure path"),
        ("code" = String, Query, description = "Plugin code")
    ),
    responses(
        (status = 200, description = "Plugin configuration schema & values", body = ApiEnvelope<Value>)
    )
)]
pub async fn plugin_get_config(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    Query(query): Query<PluginCodeRequest>,
) -> ApiResult<Json<ApiEnvelope<Value>>> {
    let cfg = state.admin_service()?.get_plugin_config(&query.code).await?;
    Ok(ApiEnvelope::success(cfg))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/plugin/config",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = PluginConfigUpdateRequest,
    responses(
        (status = 200, description = "Plugin configuration saved", body = ApiEnvelope<bool>)
    )
)]
pub async fn plugin_update_config(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<PluginConfigUpdateRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state
        .admin_service()?
        .update_plugin_config(&req.code, req.config)
        .await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/plugin/upgrade",
    tag = "AdminConfig",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = PluginCodeRequest,
    responses(
        (status = 200, description = "Built-in plugin is already up to date", body = ApiEnvelope<Value>)
    )
)]
pub async fn plugin_upgrade(
    State(_state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<PluginCodeRequest>,
) -> ApiResult<Json<ApiEnvelope<Value>>> {
    Ok(ApiEnvelope::success_with_message(
        json!({ "code": req.code, "upgraded": false }),
        "内置插件已是最新版本",
    ))
}

// =============================================================================
// 5. System & Audit Log (`V2\Admin\SystemController`)
// =============================================================================

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/system/redisCache",
    tag = "AdminSystem",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses(
        (status = 200, description = "Optional Redis cache runtime status", body = ApiEnvelope<RedisCacheStatusDto>)
    )
)]
pub async fn system_get_redis_cache(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<RedisCacheStatusDto>>> {
    let data = state.admin_service()?.get_redis_cache_status().await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/system/redisCache",
    tag = "AdminSystem",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = ToggleRedisCacheRequest,
    responses(
        (status = 200, description = "Updated optional Redis cache runtime status", body = ApiEnvelope<RedisCacheStatusDto>)
    )
)]
pub async fn system_toggle_redis_cache(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<ToggleRedisCacheRequest>,
) -> ApiResult<Json<ApiEnvelope<RedisCacheStatusDto>>> {
    let data = state
        .admin_service()?
        .set_redis_cache_enabled(req.enabled, req.cluster)
        .await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/system/getSystemStatus",
    tag = "AdminSystem",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses(
        (status = 200, description = "Scheduler and worker health status", body = ApiEnvelope<SystemStatusDto>)
    )
)]
pub async fn system_get_status(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<SystemStatusDto>>> {
    let data = state.admin_service()?.get_system_status().await;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/system/getQueueStats",
    tag = "AdminSystem",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses(
        (status = 200, description = "Background queue runtime statistics", body = ApiEnvelope<QueueStatsDto>)
    )
)]
pub async fn system_get_queue_stats(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<QueueStatsDto>>> {
    let data = state.admin_service()?.get_queue_stats().await;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/system/getQueueWorkload",
    tag = "AdminSystem",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses(
        (status = 200, description = "Per-queue workload breakdown", body = ApiEnvelope<Vec<QueueWorkloadItemDto>>)
    )
)]
pub async fn system_get_queue_workload(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<Vec<QueueWorkloadItemDto>>>> {
    let data = state.admin_service()?.get_queue_workload().await;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/system/getQueueMasters",
    tag = "AdminSystem",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses(
        (status = 200, description = "Active queue worker supervisors", body = ApiEnvelope<Value>)
    )
)]
pub async fn system_get_queue_masters(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<Value>>> {
    let data = state.admin_service()?.get_queue_masters().await;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/system/getHorizonFailedJobs",
    tag = "AdminSystem",
    security(("bearer_auth" = [])),
    params(
        ("secure_path" = String, Path, description = "Dynamic admin secure path"),
        ("current" = Option<i64>, Query, description = "Page number"),
        ("page_size" = Option<i64>, Query, description = "Page size")
    ),
    responses(
        (status = 200, description = "Recent failed background jobs", body = ApiEnvelope<FailedJobsPageDto>)
    )
)]
pub async fn system_get_failed_jobs(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    Query(query): Query<FailedJobsQuery>,
) -> ApiResult<Json<ApiEnvelope<FailedJobsPageDto>>> {
    let data = state.admin_service()?.get_failed_jobs(&query).await;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/system/getAuditLog",
    tag = "AdminSystem",
    security(("bearer_auth" = [])),
    params(
        ("secure_path" = String, Path, description = "Dynamic admin secure path"),
        ("current" = Option<i64>, Query, description = "Page number"),
        ("page_size" = Option<i64>, Query, description = "Page size"),
        ("action" = Option<String>, Query, description = "Filter by action name"),
        ("admin_id" = Option<i64>, Query, description = "Filter by admin user ID"),
        ("keyword" = Option<String>, Query, description = "Search URI or action")
    ),
    responses(
        (status = 200, description = "Paginated admin audit logs", body = ApiEnvelope<AuditLogPageDto>)
    )
)]
pub async fn system_get_audit_log_get(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    Query(query): Query<AuditLogQuery>,
) -> ApiResult<Json<ApiEnvelope<AuditLogPageDto>>> {
    let data = state.admin_service()?.get_audit_log(&query).await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/system/getAuditLog",
    tag = "AdminSystem",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = AuditLogQuery,
    responses(
        (status = 200, description = "Paginated admin audit logs", body = ApiEnvelope<AuditLogPageDto>)
    )
)]
pub async fn system_get_audit_log_post(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    OptionalFlexibleBody(query): OptionalFlexibleBody<AuditLogQuery>,
) -> ApiResult<Json<ApiEnvelope<AuditLogPageDto>>> {
    let data = state.admin_service()?.get_audit_log(&query).await?;
    Ok(ApiEnvelope::success(data))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(config_fetch))
        .routes(routes!(config_save))
        .routes(routes!(config_get_email_template))
        .routes(routes!(config_get_theme_template))
        .routes(routes!(config_set_telegram_webhook))
        .routes(routes!(config_test_send_mail))
        .routes(routes!(mail_template_list))
        .routes(routes!(mail_template_get))
        .routes(routes!(mail_template_save))
        .routes(routes!(mail_template_reset))
        .routes(routes!(mail_template_test))
        .routes(routes!(theme_get_themes))
        .routes(routes!(theme_upload))
        .routes(routes!(theme_delete))
        .routes(routes!(theme_get_config))
        .routes(routes!(theme_save_config))
        .routes(routes!(plugin_types))
        .routes(routes!(plugin_list))
        .routes(routes!(plugin_upload))
        .routes(routes!(plugin_delete))
        .routes(routes!(plugin_install))
        .routes(routes!(plugin_uninstall))
        .routes(routes!(plugin_enable))
        .routes(routes!(plugin_disable))
        .routes(routes!(plugin_get_config, plugin_update_config))
        .routes(routes!(plugin_upgrade))
        .routes(routes!(system_get_redis_cache, system_toggle_redis_cache))
        .routes(routes!(system_get_status))
        .routes(routes!(system_get_queue_stats))
        .routes(routes!(system_get_queue_workload))
        .routes(routes!(system_get_queue_masters))
        .routes(routes!(system_get_failed_jobs))
        .routes(routes!(system_get_audit_log_get, system_get_audit_log_post))
}
