use axum::Json;
use axum::extract::{Path, Query, State};
use serde_json::Value;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xboard_core::crypto::ech::EchKeyPair;
use xboard_core::services::admin::dto::{
    AdminServerDto, EchKeyQuery, IdRequest, IdsRequest, MachineHistoryQuery,
    MachineIdQuery, MachineInstallCommandDto, MachineLoadHistoryItemDto, MachineTokenDto,
    ServerBatchUpdateRequest, ServerGroupDto, ServerGroupSaveRequest, ServerMachineDto,
    ServerMachineNodeDto, ServerMachineSaveRequest, ServerQuickUpdateRequest, ServerRouteDto,
    ServerRouteSaveRequest, ServerSaveRequest,
};

use crate::extractors::{AdminUser, FlexibleBody, RequestOrigin};
use crate::response::{ApiEnvelope, ApiResult};
use crate::routes::admin::ServerSortRequest;
use crate::state::AppState;

// =============================================================================
// 1. Server Groups (`V2\Admin\Server\GroupController`)
// =============================================================================

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/server/group/fetch",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses(
        (status = 200, description = "Permission groups list with user & node counts", body = ApiEnvelope<Vec<ServerGroupDto>>)
    )
)]
pub async fn server_group_fetch(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<Vec<ServerGroupDto>>>> {
    let list = state.admin_service()?.list_server_groups().await?;
    Ok(ApiEnvelope::success(list))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/server/group/save",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = ServerGroupSaveRequest,
    responses(
        (status = 200, description = "Permission group saved", body = ApiEnvelope<bool>)
    )
)]
pub async fn server_group_save(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<ServerGroupSaveRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.admin_service()?.save_server_group(&req).await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/server/group/drop",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = IdRequest,
    responses(
        (status = 200, description = "Permission group deleted", body = ApiEnvelope<bool>)
    )
)]
pub async fn server_group_drop(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<IdRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.admin_service()?.drop_server_group(req.id).await?;
    Ok(ApiEnvelope::success(ok))
}

// =============================================================================
// 2. Server Routes (`V2\Admin\Server\RouteController`)
// =============================================================================

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/server/route/fetch",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses(
        (status = 200, description = "Routing rule groups list", body = ApiEnvelope<Vec<ServerRouteDto>>)
    )
)]
pub async fn server_route_fetch(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<Vec<ServerRouteDto>>>> {
    let list = state.admin_service()?.list_server_routes().await?;
    Ok(ApiEnvelope::success(list))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/server/route/save",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = ServerRouteSaveRequest,
    responses(
        (status = 200, description = "Routing rule saved", body = ApiEnvelope<bool>)
    )
)]
pub async fn server_route_save(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<ServerRouteSaveRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.admin_service()?.save_server_route(&req).await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/server/route/drop",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = IdRequest,
    responses(
        (status = 200, description = "Routing rule deleted", body = ApiEnvelope<bool>)
    )
)]
pub async fn server_route_drop(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<IdRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.admin_service()?.drop_server_route(req.id).await?;
    Ok(ApiEnvelope::success(ok))
}

// =============================================================================
// 3. Proxy Nodes (`V2\Admin\Server\ManageController`)
// =============================================================================

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/server/manage/getNodes",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses(
        (status = 200, description = "All proxy nodes with live online status", body = ApiEnvelope<Vec<AdminServerDto>>)
    )
)]
pub async fn server_manage_get_nodes(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<Vec<AdminServerDto>>>> {
    let list = state.admin_service()?.get_nodes().await?;
    Ok(ApiEnvelope::success(list))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/server/manage/save",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = ServerSaveRequest,
    responses(
        (status = 200, description = "Proxy node created or updated", body = ApiEnvelope<bool>)
    )
)]
pub async fn server_manage_save(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<ServerSaveRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.admin_service()?.save_server(&req).await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/server/manage/update",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = ServerQuickUpdateRequest,
    responses(
        (status = 200, description = "Node visibility/enabled/machine updated", body = ApiEnvelope<bool>)
    )
)]
pub async fn server_manage_update(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<ServerQuickUpdateRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.admin_service()?.quick_update_server(&req).await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/server/manage/drop",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = IdRequest,
    responses(
        (status = 200, description = "Proxy node deleted", body = ApiEnvelope<bool>)
    )
)]
pub async fn server_manage_drop(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<IdRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.admin_service()?.drop_server(req.id).await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/server/manage/copy",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = IdRequest,
    responses(
        (status = 200, description = "Proxy node duplicated", body = ApiEnvelope<bool>)
    )
)]
pub async fn server_manage_copy(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<IdRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.admin_service()?.copy_server(req.id).await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/server/manage/sort",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = ServerSortRequest,
    responses(
        (status = 200, description = "Proxy node sort order saved", body = ApiEnvelope<bool>)
    )
)]
pub async fn server_manage_sort(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<ServerSortRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let items = req.into_sort_items();
    let ok = state.admin_service()?.sort_servers(&items).await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/server/manage/batchDelete",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = IdsRequest,
    responses(
        (status = 200, description = "Proxy nodes batch deleted", body = ApiEnvelope<bool>)
    )
)]
pub async fn server_manage_batch_delete(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<IdsRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state
        .admin_service()?
        .batch_delete_servers(&req.ids)
        .await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/server/manage/batchUpdate",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = ServerBatchUpdateRequest,
    responses(
        (status = 200, description = "Proxy nodes batch updated", body = ApiEnvelope<bool>)
    )
)]
pub async fn server_manage_batch_update(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<ServerBatchUpdateRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.admin_service()?.batch_update_servers(&req).await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/server/manage/resetTraffic",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = IdRequest,
    responses(
        (status = 200, description = "Node traffic counters reset", body = ApiEnvelope<bool>)
    )
)]
pub async fn server_manage_reset_traffic(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<IdRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.admin_service()?.reset_server_traffic(req.id).await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/server/manage/batchResetTraffic",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = IdsRequest,
    responses(
        (status = 200, description = "Batch node traffic counters reset", body = ApiEnvelope<bool>)
    )
)]
pub async fn server_manage_batch_reset_traffic(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<IdsRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state
        .admin_service()?
        .batch_reset_server_traffic(&req.ids)
        .await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/server/manage/generateEchKey",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(
        ("secure_path" = String, Path, description = "Dynamic admin secure path"),
        ("public_name" = Option<String>, Query, description = "ECH public outer SNI domain")
    ),
    responses(
        (status = 200, description = "Generated RFC 7748 X25519 ECH PEM keypair", body = ApiEnvelope<EchKeyPair>)
    )
)]
pub async fn server_manage_generate_ech_key(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    Query(query): Query<EchKeyQuery>,
) -> ApiResult<Json<ApiEnvelope<EchKeyPair>>> {
    let pair = state
        .admin_service()?
        .generate_ech_key(query.public_name.as_deref())?;
    Ok(ApiEnvelope::success(pair))
}

// =============================================================================
// 4. Dedicated Machines (`V2\Admin\Server\MachineController`)
// =============================================================================

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/server/machine/fetch",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    responses(
        (status = 200, description = "Managed host machines list", body = ApiEnvelope<Vec<ServerMachineDto>>)
    )
)]
pub async fn server_machine_fetch(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
) -> ApiResult<Json<ApiEnvelope<Vec<ServerMachineDto>>>> {
    let list = state.admin_service()?.list_machines().await?;
    Ok(ApiEnvelope::success(list))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/server/machine/save",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = ServerMachineSaveRequest,
    responses(
        (status = 200, description = "Machine saved or newly created with token & install command", body = ApiEnvelope<Value>)
    )
)]
pub async fn server_machine_save(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    RequestOrigin(origin): RequestOrigin,
    FlexibleBody(req): FlexibleBody<ServerMachineSaveRequest>,
) -> ApiResult<Json<ApiEnvelope<Value>>> {
    let data = state
        .admin_service()?
        .save_machine(&req, origin.as_deref())
        .await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/server/machine/drop",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = IdRequest,
    responses(
        (status = 200, description = "Machine deleted", body = ApiEnvelope<bool>)
    )
)]
pub async fn server_machine_drop(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<IdRequest>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let ok = state.admin_service()?.drop_machine(req.id).await?;
    Ok(ApiEnvelope::success(ok))
}

#[utoipa::path(
    post,
    path = "/api/v2/{secure_path}/server/machine/resetToken",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(("secure_path" = String, Path, description = "Dynamic admin secure path")),
    request_body = IdRequest,
    responses(
        (status = 200, description = "Machine token rotated", body = ApiEnvelope<MachineTokenDto>)
    )
)]
pub async fn server_machine_reset_token(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    FlexibleBody(req): FlexibleBody<IdRequest>,
) -> ApiResult<Json<ApiEnvelope<MachineTokenDto>>> {
    let data = state.admin_service()?.reset_machine_token(req.id).await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/server/machine/getToken",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(
        ("secure_path" = String, Path, description = "Dynamic admin secure path"),
        ("id" = i64, Query, description = "Machine ID")
    ),
    responses(
        (status = 200, description = "Machine auth token", body = ApiEnvelope<MachineTokenDto>)
    )
)]
pub async fn server_machine_get_token(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    Query(query): Query<IdRequest>,
) -> ApiResult<Json<ApiEnvelope<MachineTokenDto>>> {
    let data = state.admin_service()?.get_machine_token(query.id).await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/server/machine/installCommand",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(
        ("secure_path" = String, Path, description = "Dynamic admin secure path"),
        ("id" = i64, Query, description = "Machine ID")
    ),
    responses(
        (status = 200, description = "One-line machine node install command", body = ApiEnvelope<MachineInstallCommandDto>)
    )
)]
pub async fn server_machine_install_command(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    RequestOrigin(origin): RequestOrigin,
    Query(query): Query<IdRequest>,
) -> ApiResult<Json<ApiEnvelope<MachineInstallCommandDto>>> {
    let data = state
        .admin_service()?
        .get_machine_install_command(query.id, origin.as_deref())
        .await?;
    Ok(ApiEnvelope::success(data))
}

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/server/machine/nodes",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(
        ("secure_path" = String, Path, description = "Dynamic admin secure path"),
        ("machine_id" = i64, Query, description = "Machine ID")
    ),
    responses(
        (status = 200, description = "Nodes hosted on the machine", body = ApiEnvelope<Vec<ServerMachineNodeDto>>)
    )
)]
pub async fn server_machine_nodes(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    Query(query): Query<MachineIdQuery>,
) -> ApiResult<Json<ApiEnvelope<Vec<ServerMachineNodeDto>>>> {
    let list = state
        .admin_service()?
        .list_machine_nodes(query.machine_id)
        .await?;
    Ok(ApiEnvelope::success(list))
}

#[utoipa::path(
    get,
    path = "/api/v2/{secure_path}/server/machine/history",
    tag = "AdminServer",
    security(("bearer_auth" = [])),
    params(
        ("secure_path" = String, Path, description = "Dynamic admin secure path"),
        ("machine_id" = i64, Query, description = "Machine ID"),
        ("limit" = Option<i64>, Query, description = "Max points to return"),
        ("range_hours" = Option<i64>, Query, description = "Lookback window in hours")
    ),
    responses(
        (status = 200, description = "Machine CPU/memory/disk/network load history", body = ApiEnvelope<Vec<MachineLoadHistoryItemDto>>)
    )
)]
pub async fn server_machine_history(
    State(state): State<AppState>,
    Path(_secure_path): Path<String>,
    AdminUser(_admin): AdminUser,
    Query(query): Query<MachineHistoryQuery>,
) -> ApiResult<Json<ApiEnvelope<Vec<MachineLoadHistoryItemDto>>>> {
    let list = state.admin_service()?.list_machine_history(&query).await?;
    Ok(ApiEnvelope::success(list))
}

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(server_group_fetch))
        .routes(routes!(server_group_save))
        .routes(routes!(server_group_drop))
        .routes(routes!(server_route_fetch))
        .routes(routes!(server_route_save))
        .routes(routes!(server_route_drop))
        .routes(routes!(server_manage_get_nodes))
        .routes(routes!(server_manage_save))
        .routes(routes!(server_manage_update))
        .routes(routes!(server_manage_drop))
        .routes(routes!(server_manage_copy))
        .routes(routes!(server_manage_sort))
        .routes(routes!(server_manage_batch_delete))
        .routes(routes!(server_manage_batch_update))
        .routes(routes!(server_manage_reset_traffic))
        .routes(routes!(server_manage_batch_reset_traffic))
        .routes(routes!(server_manage_generate_ech_key))
        .routes(routes!(server_machine_fetch))
        .routes(routes!(server_machine_save))
        .routes(routes!(server_machine_drop))
        .routes(routes!(server_machine_reset_token))
        .routes(routes!(server_machine_get_token))
        .routes(routes!(server_machine_install_command))
        .routes(routes!(server_machine_nodes))
        .routes(routes!(server_machine_history))
}
