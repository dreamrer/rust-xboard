use std::collections::BTreeMap;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::header::{ACCEPT, CONTENT_TYPE, ETAG, HOST, IF_NONE_MATCH, USER_AGENT};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use xboard_core::auth::{AuthenticatedNode, NodeAuthQuery};
use xboard_core::error::AppError;
use xboard_core::services::server::{
    CachedJsonPayload, MachineStatusReport, NodeMergedReport, NodeStatusReport, RealityDestFormat,
};

use crate::extractors::{FlexibleBody, NodeAuthV1, NodeAuthV2};
use crate::response::{ApiEnvelope, ApiError, ApiResult};
use crate::state::AppState;

/// Emits a `304 Not Modified` or `200 OK` response from a pre-serialized JSON + SHA-1 ETag entry.
fn cached_json_with_sha1_etag(headers: &HeaderMap, payload: &CachedJsonPayload) -> Response {
    let quoted_etag = format!("\"{}\"", payload.sha1_hex);
    let etag_header = HeaderValue::from_str(&quoted_etag)
        .unwrap_or_else(|_| HeaderValue::from_static("\"\""));

    if let Some(if_none_match) = headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok())
        && if_none_match.contains(&payload.sha1_hex)
    {
        return (StatusCode::NOT_MODIFIED, [(ETAG, etag_header)]).into_response();
    }

    (
        StatusCode::OK,
        [
            (CONTENT_TYPE, HeaderValue::from_static("application/json")),
            (ETAG, etag_header),
        ],
        payload.bytes.clone(),
    )
        .into_response()
}

// =============================================================================
// Shared UniProxy Core Handlers (used by both V1 `/server/UniProxy/*` and V2 `/server/*`)
// =============================================================================

/// Selects REALITY `tls_settings.dest` wire format for V1 `/api/v1/server/UniProxy/config`:
/// - `V2bX` / `XrayR` (`go-resty`, no `Content-Type` on `GET`) expect `SplitHostAndPort` (`dest` host-only + string `server_port`).
/// - `Xboard-Node` legacy V1 (`net/http`, explicitly sets `Content-Type: application/json` and `Accept: application/json` on `GET`) expects `CombinedHostPort` (`dest = host:port`).
fn resolve_v1_reality_dest_format(headers: &HeaderMap) -> RealityDestFormat {
    let ua = headers
        .get(USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ua.contains("go-resty") || ua.contains("v2bx") || ua.contains("xrayr") {
        return RealityDestFormat::SplitHostAndPort;
    }
    let has_json_content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("application/json"));
    let has_json_accept = headers
        .get(ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("application/json"));
    if has_json_content_type && has_json_accept {
        RealityDestFormat::CombinedHostPort
    } else {
        RealityDestFormat::SplitHostAndPort
    }
}

async fn handle_uniproxy_config(
    state: &AppState,
    auth_node: &AuthenticatedNode,
    headers: &HeaderMap,
    reality_dest_format: RealityDestFormat,
) -> ApiResult<Response> {
    let node = auth_node.require_node()?;
    let cached = state
        .server_node_service()?
        .get_cached_http_node_config_json_with_format(node, reality_dest_format)
        .await?;
    Ok(cached_json_with_sha1_etag(headers, &cached))
}

async fn handle_uniproxy_user(
    state: &AppState,
    auth_node: &AuthenticatedNode,
    headers: &HeaderMap,
) -> ApiResult<Response> {
    let node = auth_node.require_node()?;
    let svc = state.server_node_service()?;
    let cached = svc.get_cached_available_users_json(node).await?;
    svc.touch_node(node).await?;
    Ok(cached_json_with_sha1_etag(headers, &cached))
}

fn extract_traffic_batch_id(headers: &HeaderMap, payload_batch_id: Option<&str>) -> Option<String> {
    if let Some(raw) = payload_batch_id
        && let Some(norm) = xboard_core::services::server::normalize_traffic_batch_id(Some(raw))
    {
        return Some(norm);
    }
    for name in [
        "idempotency-key",
        "x-batch-id",
        "x-idempotency-key",
        "x-request-id",
    ] {
        if let Some(val) = headers.get(name).and_then(|v| v.to_str().ok())
            && let Some(norm) =
                xboard_core::services::server::normalize_traffic_batch_id(Some(val))
        {
            return Some(norm);
        }
    }
    None
}

async fn handle_uniproxy_push(
    state: &AppState,
    auth_node: &AuthenticatedNode,
    headers: &HeaderMap,
    raw_body: Bytes,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let node = auth_node.require_node()?;
    let parsed: Value = serde_json::from_slice(&raw_body)
        .map_err(|_| ApiError(AppError::validation("Invalid data format")))?;
    let Some(obj) = parsed.as_object() else {
        return Err(ApiError(AppError::validation("Invalid data format")));
    };

    let typed = obj.iter().filter_map(|(k, v)| {
        let uid = k.trim().parse::<i64>().ok()?;
        let arr = v.as_array()?;
        if arr.len() != 2 {
            return None;
        }
        Some((uid, arr[0].as_i64()?, arr[1].as_i64()?))
    });
    let batch_id = extract_traffic_batch_id(headers, None);
    let _ = state
        .server_node_service()?
        .process_traffic_typed(node, typed, obj.len(), batch_id.as_deref())
        .await?;
    Ok(ApiEnvelope::success(true))
}

async fn handle_uniproxy_alivelist(
    state: &AppState,
    auth_node: &AuthenticatedNode,
) -> ApiResult<Response> {
    let node = auth_node.require_node()?;
    let alive = state.server_node_service()?.get_alive_list(node).await?;
    // Note: `alive` is `BTreeMap<String, u32>`, so an empty map always serializes as `{}` (never `[]`)!
    Ok(Json(json!({ "alive": alive })).into_response())
}

/// Merges URL query parameters with optional JSON/form body auth fields (`token`, `node_id`,
/// `node_type`, `machine_id`) so both query-auth clients (`V2bX`/`XrayR`) and JSON-body-auth
/// clients (`Xboard-Node` POST requests) authenticate seamlessly.
fn merge_node_auth_from_body(mut query: NodeAuthQuery, raw_body: &[u8]) -> NodeAuthQuery {
    if raw_body.is_empty() {
        return query;
    }
    if let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(raw_body) {
        if query
            .token
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
            && let Some(tok) = obj
                .get("token")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            query.token = Some(tok.to_string());
        }
        if query
            .node_id
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
            && let Some(nid) = obj.get("node_id")
        {
            match nid {
                Value::String(s) if !s.trim().is_empty() => {
                    query.node_id = Some(s.trim().to_string());
                }
                Value::Number(n) => query.node_id = Some(n.to_string()),
                _ => {}
            }
        }
        if query
            .node_type
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
            && let Some(nt) = obj
                .get("node_type")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            query.node_type = Some(nt.to_string());
        }
        if query.machine_id.is_none()
            && let Some(mid) = obj.get("machine_id")
        {
            match mid {
                Value::Number(n) => query.machine_id = n.as_i64(),
                Value::String(s) => query.machine_id = s.trim().parse::<i64>().ok(),
                _ => {}
            }
        }
    } else {
        for (k, v) in url::form_urlencoded::parse(raw_body) {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                continue;
            }
            match k.as_ref() {
                "token" if query.token.as_deref().is_none_or(|s| s.trim().is_empty()) => {
                    query.token = Some(trimmed.to_string());
                }
                "node_id" if query.node_id.as_deref().is_none_or(|s| s.trim().is_empty()) => {
                    query.node_id = Some(trimmed.to_string());
                }
                "node_type" if query.node_type.as_deref().is_none_or(|s| s.trim().is_empty()) => {
                    query.node_type = Some(trimmed.to_string());
                }
                "machine_id" if query.machine_id.is_none() => {
                    query.machine_id = trimmed.parse::<i64>().ok();
                }
                _ => {}
            }
        }
    }
    query
}

fn parse_flexible_bytes<T: DeserializeOwned>(raw_body: &[u8]) -> ApiResult<T> {
    if let Ok(parsed) = serde_json::from_slice::<T>(raw_body) {
        return Ok(parsed);
    }
    Err(ApiError(AppError::validation("Invalid request payload")))
}

async fn handle_uniproxy_alive(
    state: &AppState,
    auth_node: &AuthenticatedNode,
    raw_body: Bytes,
) -> ApiResult<Response> {
    let node = auth_node.require_node()?;
    let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(&raw_body) else {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Invalid online data" })),
        )
            .into_response());
    };
    let mut alive_map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (k, v) in obj {
        // Ignore Xboard-Node inline auth metadata fields when mixed into the top-level JSON body
        if matches!(k.as_str(), "token" | "node_id" | "node_type" | "machine_id") {
            continue;
        }
        let Some(arr) = v.as_array() else {
            return Ok((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "Invalid online data" })),
            )
                .into_response());
        };
        let mut ips = Vec::with_capacity(arr.len());
        for item in arr {
            let Some(ip) = item.as_str() else {
                return Ok((
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "Invalid online data" })),
                )
                    .into_response());
            };
            ips.push(ip.to_string());
        }
        alive_map.insert(k, ips);
    }

    state
        .server_node_service()?
        .process_alive(node, &alive_map)
        .await?;
    Ok(Json(json!({ "data": true })).into_response())
}

async fn handle_uniproxy_status(
    state: &AppState,
    auth_node: &AuthenticatedNode,
    report: NodeStatusReport,
) -> ApiResult<Response> {
    let node = auth_node.require_node()?;
    state
        .server_node_service()?
        .process_status(node, &report)
        .await?;
    Ok(Json(json!({
        "data": true,
        "code": 0,
        "message": "success"
    }))
    .into_response())
}

// =============================================================================
// V1 Route Handlers (`/api/v1/server/UniProxy/*` & legacy Tidalab routes)
// =============================================================================

async fn v1_config(
    State(state): State<AppState>,
    NodeAuthV1(node): NodeAuthV1,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let format = resolve_v1_reality_dest_format(&headers);
    handle_uniproxy_config(&state, &node, &headers, format).await
}

async fn v1_user(
    State(state): State<AppState>,
    NodeAuthV1(node): NodeAuthV1,
    headers: HeaderMap,
) -> ApiResult<Response> {
    handle_uniproxy_user(&state, &node, &headers).await
}

async fn v1_push(
    State(state): State<AppState>,
    Query(query): Query<NodeAuthQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let merged = merge_node_auth_from_body(query, &body);
    let node = state.auth.verify_node_v1(&merged, None).await?;
    handle_uniproxy_push(&state, &node, &headers, body).await
}

async fn v1_alivelist(
    State(state): State<AppState>,
    NodeAuthV1(node): NodeAuthV1,
) -> ApiResult<Response> {
    handle_uniproxy_alivelist(&state, &node).await
}

async fn v1_alive(
    State(state): State<AppState>,
    Query(query): Query<NodeAuthQuery>,
    body: Bytes,
) -> ApiResult<Response> {
    let merged = merge_node_auth_from_body(query, &body);
    let node = state.auth.verify_node_v1(&merged, None).await?;
    handle_uniproxy_alive(&state, &node, body).await
}

async fn v1_status(
    State(state): State<AppState>,
    Query(query): Query<NodeAuthQuery>,
    body: Bytes,
) -> ApiResult<Response> {
    let merged = merge_node_auth_from_body(query, &body);
    let node = state.auth.verify_node_v1(&merged, None).await?;
    let report: NodeStatusReport = parse_flexible_bytes(&body)?;
    handle_uniproxy_status(&state, &node, report).await
}

// Legacy Tidalab compatibility handlers (`ShadowsocksTidalabController` & `TrojanTidalabController`)
#[derive(Debug, Deserialize)]
struct TidalabTrafficItem {
    user_id: i64,
    u: i64,
    d: i64,
}

async fn v1_ss_tidalab_user(
    State(state): State<AppState>,
    NodeAuthV1(auth_node): NodeAuthV1,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let node = auth_node.require_node()?;
    let svc = state.server_node_service()?;
    svc.touch_node(node).await?;
    let users = svc.get_available_users(node).await?;
    let cipher = node
        .protocol_settings
        .0
        .get("cipher")
        .cloned()
        .unwrap_or(Value::Null);

    let list: Vec<Value> = users
        .into_iter()
        .map(|u| {
            json!({
                "id": u.id,
                "port": node.server_port,
                "cipher": cipher,
                "secret": u.uuid,
            })
        })
        .collect();

    let sha1_hex = hex::encode(Sha1::digest(serde_json::to_vec(&list).unwrap_or_default()));
    let etag_header = HeaderValue::from_str(&format!("\"{sha1_hex}\""))
        .unwrap_or_else(|_| HeaderValue::from_static("\"\""));
    if let Some(inm) = headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok())
        && inm.contains(&sha1_hex)
    {
        return Ok((StatusCode::NOT_MODIFIED, [(ETAG, etag_header)]).into_response());
    }

    Ok((
        StatusCode::OK,
        [(ETAG, etag_header)],
        Json(json!({ "data": list })),
    )
        .into_response())
}

async fn v1_tidalab_submit(
    State(state): State<AppState>,
    NodeAuthV1(auth_node): NodeAuthV1,
    headers: HeaderMap,
    FlexibleBody(items): FlexibleBody<Vec<TidalabTrafficItem>>,
) -> ApiResult<Response> {
    let node = auth_node.require_node()?;
    let count = items.len();
    let batch_id = extract_traffic_batch_id(&headers, None);
    let _ = state
        .server_node_service()?
        .process_traffic_typed(
            node,
            items.into_iter().map(|item| (item.user_id, item.u, item.d)),
            count,
            batch_id.as_deref(),
        )
        .await?;
    Ok(Json(json!({ "ret": 1, "msg": "ok" })).into_response())
}

#[derive(Debug, Deserialize)]
struct TrojanConfigQuery {
    local_port: Option<i32>,
}

async fn v1_trojan_tidalab_config(
    NodeAuthV1(auth_node): NodeAuthV1,
    Query(q): Query<TrojanConfigQuery>,
) -> ApiResult<Response> {
    let node = auth_node.require_node()?;
    if node.server_type != "trojan" {
        return Err(ApiError(AppError::business(400, 400001, "节点不存在")));
    }
    let local_port = q
        .local_port
        .ok_or_else(|| ApiError(AppError::validation("本地端口不能为空")))?;
    let sni = node
        .protocol_settings
        .0
        .get("server_name")
        .or_else(|| node.protocol_settings.0.pointer("/tls_settings/server_name"))
        .and_then(Value::as_str)
        .unwrap_or(&node.host);

    let cfg = json!({
        "run_type": "server",
        "local_addr": "0.0.0.0",
        "local_port": node.server_port,
        "remote_addr": "www.taobao.com",
        "remote_port": 80,
        "password": [],
        "ssl": {
            "cert": "/root/.cert/server.crt",
            "key": "/root/.cert/server.key",
            "sni": sni,
        },
        "api": {
            "enabled": true,
            "api_addr": "127.0.0.1",
            "api_port": local_port,
        }
    });
    Ok(Json(cfg).into_response())
}

async fn v1_trojan_tidalab_user(
    State(state): State<AppState>,
    NodeAuthV1(auth_node): NodeAuthV1,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let node = auth_node.require_node()?;
    if node.server_type != "trojan" {
        return Err(ApiError(AppError::business(400, 400001, "节点不存在")));
    }
    let svc = state.server_node_service()?;
    svc.touch_node(node).await?;
    let users = svc.get_available_users(node).await?;
    let list: Vec<Value> = users
        .into_iter()
        .map(|u| {
            json!({
                "id": u.id,
                "speed_limit": u.speed_limit,
                "device_limit": u.device_limit,
                "trojan_user": { "password": u.uuid },
            })
        })
        .collect();

    let sha1_hex = hex::encode(Sha1::digest(serde_json::to_vec(&list).unwrap_or_default()));
    let etag_header = HeaderValue::from_str(&format!("\"{sha1_hex}\""))
        .unwrap_or_else(|_| HeaderValue::from_static("\"\""));
    if let Some(inm) = headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok())
        && inm.contains(&sha1_hex)
    {
        return Ok((StatusCode::NOT_MODIFIED, [(ETAG, etag_header)]).into_response());
    }

    Ok((
        StatusCode::OK,
        [(ETAG, etag_header)],
        Json(json!({ "msg": "ok", "data": list })),
    )
        .into_response())
}

// =============================================================================
// V2 Server & Machine Route Handlers (`/api/v2/server/*`)
// =============================================================================

async fn v2_handshake(
    State(state): State<AppState>,
    Query(query): Query<NodeAuthQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let merged = merge_node_auth_from_body(query, &body);
    let _node = state.auth.verify_node_v2(&merged, true).await?;
    let svc = state.server_node_service()?;
    if !svc.is_ws_enabled().await? {
        return Ok(Json(json!({ "websocket": { "enabled": false } })).into_response());
    }

    let ws_url = match svc.custom_ws_url().await? {
        Some(custom) => custom,
        None => {
            let is_https = headers
                .get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|p| p.eq_ignore_ascii_case("https"));
            let scheme = if is_https { "wss" } else { "ws" };
            let host = headers
                .get(HOST)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("127.0.0.1:7001");
            format!("{scheme}://{host}/ws")
        }
    };

    Ok(Json(json!({
        "websocket": {
            "enabled": true,
            "ws_url": ws_url,
        }
    }))
    .into_response())
}

async fn v2_report(
    State(state): State<AppState>,
    Query(query): Query<NodeAuthQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let merged = merge_node_auth_from_body(query, &body);
    let auth_node = state.auth.verify_node_v2(&merged, false).await?;
    let payload: NodeMergedReport = parse_flexible_bytes(&body)?;
    let node = auth_node.require_node()?;
    let svc = state.server_node_service()?;
    svc.touch_node(node).await?;

    if let Some(ref traffic) = payload.traffic
        && !traffic.is_empty()
    {
        let typed = traffic.iter().filter_map(|(uid_str, pair)| {
            let uid = uid_str.trim().parse::<i64>().ok()?;
            Some((uid, pair[0], pair[1]))
        });
        let batch_id = extract_traffic_batch_id(&headers, payload.batch_id.as_deref());
        let _ = svc
            .process_traffic_typed(node, typed, traffic.len(), batch_id.as_deref())
            .await?;
    }

    if let Some(ref alive) = payload.alive
        && !alive.is_empty()
    {
        svc.process_alive(node, alive).await?;
    }

    if let Some(ref online) = payload.online
        && !online.is_empty()
    {
        svc.process_online(node, online).await?;
    }

    if let Some(ref status) = payload.status {
        svc.process_status(node, status).await?;
    }

    if let Some(ref metrics) = payload.metrics
        && !metrics.is_empty()
    {
        svc.update_metrics(node, metrics).await?;
    }

    Ok(Json(json!({ "data": true })).into_response())
}

async fn v2_config(
    State(state): State<AppState>,
    NodeAuthV2(node): NodeAuthV2,
    headers: HeaderMap,
) -> ApiResult<Response> {
    handle_uniproxy_config(&state, &node, &headers, RealityDestFormat::CombinedHostPort).await
}

async fn v2_user(
    State(state): State<AppState>,
    NodeAuthV2(node): NodeAuthV2,
    headers: HeaderMap,
) -> ApiResult<Response> {
    handle_uniproxy_user(&state, &node, &headers).await
}

async fn v2_push(
    State(state): State<AppState>,
    Query(query): Query<NodeAuthQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let merged = merge_node_auth_from_body(query, &body);
    let node = state.auth.verify_node_v2(&merged, false).await?;
    handle_uniproxy_push(&state, &node, &headers, body).await
}

async fn v2_alivelist(
    State(state): State<AppState>,
    NodeAuthV2(node): NodeAuthV2,
) -> ApiResult<Response> {
    handle_uniproxy_alivelist(&state, &node).await
}

async fn v2_alive(
    State(state): State<AppState>,
    Query(query): Query<NodeAuthQuery>,
    body: Bytes,
) -> ApiResult<Response> {
    let merged = merge_node_auth_from_body(query, &body);
    let node = state.auth.verify_node_v2(&merged, false).await?;
    handle_uniproxy_alive(&state, &node, body).await
}

async fn v2_status(
    State(state): State<AppState>,
    Query(query): Query<NodeAuthQuery>,
    body: Bytes,
) -> ApiResult<Response> {
    let merged = merge_node_auth_from_body(query, &body);
    let node = state.auth.verify_node_v2(&merged, false).await?;
    let report: NodeStatusReport = parse_flexible_bytes(&body)?;
    handle_uniproxy_status(&state, &node, report).await
}

#[derive(Debug, Default, Deserialize)]
struct MachineCredsQuery {
    machine_id: Option<i64>,
    token: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct MachineNodesBody {
    machine_id: Option<i64>,
    token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MachineStatusBody {
    machine_id: Option<i64>,
    token: Option<String>,
    #[serde(flatten)]
    report: MachineStatusReport,
}

async fn v2_machine_nodes(
    State(state): State<AppState>,
    Query(q): Query<MachineCredsQuery>,
    body: Bytes,
) -> ApiResult<Response> {
    let body_creds = if body.is_empty() {
        MachineNodesBody::default()
    } else {
        serde_json::from_slice::<MachineNodesBody>(&body).unwrap_or_default()
    };
    let machine_id = q
        .machine_id
        .or(body_creds.machine_id)
        .ok_or_else(|| ApiError(AppError::validation("machine_id is required")))?;
    let token = q
        .token
        .or(body_creds.token)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError(AppError::validation("token is required")))?;

    let (nodes, base_config) = state
        .server_node_service()?
        .list_machine_node_briefs(machine_id, &token)
        .await?;
    Ok(Json(json!({
        "nodes": nodes,
        "base_config": base_config,
    }))
    .into_response())
}

async fn v2_machine_status(
    State(state): State<AppState>,
    Query(q): Query<MachineCredsQuery>,
    FlexibleBody(payload): FlexibleBody<MachineStatusBody>,
) -> ApiResult<Response> {
    let machine_id = q
        .machine_id
        .or(payload.machine_id)
        .ok_or_else(|| ApiError(AppError::validation("machine_id is required")))?;
    let token = q
        .token
        .or(payload.token)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError(AppError::validation("token is required")))?;

    state
        .server_node_service()?
        .report_machine_status(machine_id, &token, &payload.report)
        .await?;
    Ok(Json(json!({ "data": true })).into_response())
}

/// Builds all V1 (`/api/v1/server/*`) and V2 (`/api/v2/server/*`) node & machine routes.
pub fn server_router() -> Router<AppState> {
    Router::new()
        // V1 UniProxy endpoints
        .route("/api/v1/server/UniProxy/config", get(v1_config))
        .route("/api/v1/server/UniProxy/user", get(v1_user))
        .route("/api/v1/server/UniProxy/push", post(v1_push))
        .route("/api/v1/server/UniProxy/alive", post(v1_alive))
        .route("/api/v1/server/UniProxy/alivelist", get(v1_alivelist))
        .route("/api/v1/server/UniProxy/status", post(v1_status))
        // V1 Legacy Tidalab compatibility endpoints
        .route("/api/v1/server/ShadowsocksTidalab/user", get(v1_ss_tidalab_user))
        .route("/api/v1/server/ShadowsocksTidalab/submit", post(v1_tidalab_submit))
        .route("/api/v1/server/TrojanTidalab/config", get(v1_trojan_tidalab_config))
        .route("/api/v1/server/TrojanTidalab/user", get(v1_trojan_tidalab_user))
        .route("/api/v1/server/TrojanTidalab/submit", post(v1_tidalab_submit))
        // V2 Server endpoints
        .route("/api/v2/server/handshake", get(v2_handshake).post(v2_handshake))
        .route("/api/v2/server/report", post(v2_report))
        .route("/api/v2/server/config", get(v2_config))
        .route("/api/v2/server/user", get(v2_user))
        .route("/api/v2/server/push", post(v2_push))
        .route("/api/v2/server/alive", post(v2_alive))
        .route("/api/v2/server/alivelist", get(v2_alivelist))
        .route("/api/v2/server/status", post(v2_status))
        // V2 Machine endpoints
        .route("/api/v2/server/machine/nodes", post(v2_machine_nodes))
        .route("/api/v2/server/machine/status", post(v2_machine_status))
}
