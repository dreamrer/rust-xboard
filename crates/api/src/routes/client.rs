use std::sync::{Arc, LazyLock};

use axum::Json;
use axum::Router;
use axum::extract::{Query, State};
use axum::http::header::{CONTENT_TYPE, HOST, USER_AGENT};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xboard_core::error::AppError;
use xboard_core::services::client::{
    ClientAppVersionResponse, ClientSubscribeQuery, ClientTokenQuery, ResolvedClientNode,
};
use xboard_protocols::{
    ClientProtocolFlag, NodeConfig, TemplateOverrides, UserSubscriptionInfo,
    clash::render_app_clash_config, render_subscription, render_subscription_headers,
    resolve_client_info,
};

use crate::response::{ApiEnvelope, ApiError};
use crate::state::AppState;

/// Bounded concurrency cap for CPU-heavy YAML/JSON subscription rendering on `spawn_blocking`.
static SUBSCRIBE_RENDER_SEMAPHORE: LazyLock<Arc<Semaphore>> = LazyLock::new(|| {
    let cap = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(4)
        .saturating_mul(2)
        .clamp(4, 32);
    Arc::new(Semaphore::new(cap))
});

fn is_heavy_subscription_render(node_count: usize, ua_or_flag: &str) -> bool {
    if node_count >= 64 {
        return true;
    }
    matches!(
        resolve_client_info(ua_or_flag.into()).protocol,
        ClientProtocolFlag::Clash
            | ClientProtocolFlag::ClashMeta
            | ClientProtocolFlag::Stash
            | ClientProtocolFlag::SingBox
    )
}

fn to_protocol_node(n: ResolvedClientNode) -> NodeConfig {
    NodeConfig {
        id: n.id,
        name: n.name,
        node_type: n.node_type,
        host: n.host,
        port: n.port,
        ports: n.ports,
        password: None,
        created_at: n.created_at,
        tags: n.tags,
        protocol_settings: n.protocol_settings,
    }
}

fn resolve_request_origin(headers: &HeaderMap) -> (Option<&str>, Option<String>) {
    let host = headers.get(HOST).and_then(|v| v.to_str().ok());
    let scheme = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("http");
    let origin = host.map(|h| format!("{scheme}://{h}"));
    (host, origin)
}

/// Core subscription execution shared by `GET`/`HEAD` `/api/v1/client/subscribe`,
/// `/api/v2/client/subscribe`, and `/{subscribe_path}/{token}`.
pub async fn execute_subscribe(
    state: &AppState,
    route_token: Option<&str>,
    query: &ClientSubscribeQuery,
    headers: &HeaderMap,
    is_head: bool,
) -> Result<Response, ApiError> {
    let effective_token = route_token.or(query.token.as_deref());
    let (host_hdr, origin) = resolve_request_origin(headers);

    let ua_or_flag = query
        .flag
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| headers.get(USER_AGENT).and_then(|v| v.to_str().ok()))
        .unwrap_or("");

    // Fast path for `HEAD` requests: skip loading plan, custom templates, node list, and body rendering.
    if is_head {
        let Some(ctx) = state
            .client_service()?
            .prepare_subscription_head(effective_token, host_hdr, origin.as_deref())
            .await?
        else {
            let mut res = (StatusCode::FORBIDDEN, String::new()).into_response();
            res.headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
            return Ok(res);
        };
        let user_info = UserSubscriptionInfo {
            uuid: ctx.uuid,
            token: ctx.token,
            upload_bytes: ctx.upload_bytes,
            download_bytes: ctx.download_bytes,
            total_bytes: ctx.total_bytes,
            expired_at: ctx.expired_at,
            reset_day: None,
            app_name: ctx.app_name,
            app_url: ctx.app_url,
            subscribe_url: Some(ctx.subscribe_url),
            subscribe_domain: ctx.subscribe_domain,
            show_info_to_server: false,
            show_protocol_to_server: false,
            types_filter: None,
            keywords_filter: None,
            custom_templates: TemplateOverrides::default(),
        };
        let (content_type, resp_headers) = render_subscription_headers(&user_info, ua_or_flag);
        let mut res = (StatusCode::OK, String::new()).into_response();
        if let Ok(ct_val) = HeaderValue::from_str(&content_type) {
            res.headers_mut().insert(CONTENT_TYPE, ct_val);
        }
        for (k, v) in resp_headers {
            if let (Ok(h_name), Ok(h_val)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(&v),
            ) {
                res.headers_mut().insert(h_name, h_val);
            }
        }
        return Ok(res);
    }

    let Some(ctx) = state
        .client_service()?
        .prepare_subscription(effective_token, host_hdr, origin.as_deref())
        .await?
    else {
        let mut res = (StatusCode::FORBIDDEN, String::new()).into_response();
        res.headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        return Ok(res);
    };

    let custom_templates = TemplateOverrides {
        clash: ctx.custom_templates.get("clash").cloned(),
        clashmeta: ctx
            .custom_templates
            .get("clashmeta")
            .or_else(|| ctx.custom_templates.get("clash_meta"))
            .cloned(),
        stash: ctx.custom_templates.get("stash").cloned(),
        singbox: ctx
            .custom_templates
            .get("singbox")
            .or_else(|| ctx.custom_templates.get("sing-box"))
            .cloned(),
        surge: ctx.custom_templates.get("surge").cloned(),
        surfboard: ctx.custom_templates.get("surfboard").cloned(),
    };

    let user_info = UserSubscriptionInfo {
        uuid: ctx.uuid,
        token: ctx.token,
        upload_bytes: ctx.upload_bytes,
        download_bytes: ctx.download_bytes,
        total_bytes: ctx.total_bytes,
        expired_at: ctx.expired_at,
        reset_day: ctx.reset_day,
        app_name: ctx.app_name,
        app_url: ctx.app_url,
        subscribe_url: Some(ctx.subscribe_url),
        subscribe_domain: ctx.subscribe_domain,
        show_info_to_server: ctx.show_info_to_server,
        show_protocol_to_server: ctx.show_protocol_to_server,
        types_filter: query.types.clone(),
        keywords_filter: query.filter.clone(),
        custom_templates,
    };

    let nodes: Vec<NodeConfig> = ctx.nodes.into_iter().map(to_protocol_node).collect();
    let (content_type, resp_headers, body) =
        if is_heavy_subscription_render(nodes.len(), ua_or_flag) {
            let permit = Arc::clone(&SUBSCRIBE_RENDER_SEMAPHORE)
                .acquire_owned()
                .await
                .map_err(|_| {
                    ApiError(AppError::Internal(anyhow::anyhow!(
                        "Subscription render semaphore closed"
                    )))
                })?;
            let ua_owned = ua_or_flag.to_string();
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                render_subscription(&user_info, nodes, ua_owned)
            })
            .await
            .map_err(|err| {
                ApiError(AppError::Internal(anyhow::anyhow!(
                    "Subscription render task panicked: {err}"
                )))
            })?
            .map_err(|err| AppError::Internal(anyhow::anyhow!("Protocol render error: {err}")))?
        } else {
            render_subscription(&user_info, nodes, ua_or_flag).map_err(|err| {
                AppError::Internal(anyhow::anyhow!("Protocol render error: {err}"))
            })?
        };

    let mut res = (StatusCode::OK, body).into_response();
    if let Ok(ct_val) = HeaderValue::from_str(&content_type) {
        res.headers_mut().insert(CONTENT_TYPE, ct_val);
    }
    for (k, v) in resp_headers {
        if let (Ok(h_name), Ok(h_val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(&v),
        ) {
            res.headers_mut().insert(h_name, h_val);
        }
    }
    Ok(res)
}

/// Dispatches `GET /{subscribe_path}/{token}` from the root dynamic router/fallback.
pub async fn handle_short_subscribe_request(
    state: &AppState,
    route_token: &str,
    uri: &Uri,
    headers: &HeaderMap,
    is_head: bool,
) -> Response {
    let query = Query::<ClientSubscribeQuery>::try_from_uri(uri)
        .map(|q| q.0)
        .unwrap_or_default();
    match execute_subscribe(state, Some(route_token), &query, headers, is_head).await {
        Ok(res) => res,
        Err(err) => err.into_response(),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/client/subscribe",
    operation_id = "client_subscribe",
    tag = "Client",
    params(
        ("token" = Option<String>, Query, description = "32-char hex subscription token"),
        ("flag" = Option<String>, Query, description = "Client protocol override (clash, meta, sing-box, surge, shadowrocket, quantumultx, loon, stash, surfboard, shadowsocks)"),
        ("types" = Option<String>, Query, description = "Pipe/comma separated server types filter (e.g. vless|hysteria)"),
        ("filter" = Option<String>, Query, description = "Keyword filter (<= 20 chars)")
    ),
    responses(
        (status = 200, description = "Rendered client subscription payload", body = String),
        (status = 403, description = "Invalid token or unavailable subscription")
    )
)]
pub async fn client_subscribe_v1(
    State(state): State<AppState>,
    method: Method,
    Query(query): Query<ClientSubscribeQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    execute_subscribe(&state, None, &query, &headers, method == Method::HEAD).await
}

pub async fn client_subscribe_v2(
    State(state): State<AppState>,
    method: Method,
    Query(query): Query<ClientSubscribeQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    execute_subscribe(&state, None, &query, &headers, method == Method::HEAD).await
}

#[utoipa::path(
    get,
    path = "/api/v1/client/app/getConfig",
    operation_id = "client_app_get_config",
    tag = "Client",
    params(
        ("token" = Option<String>, Query, description = "32-char hex subscription token")
    ),
    responses(
        (status = 200, description = "Rendered legacy App Clash YAML configuration", body = String),
        (status = 403, description = "Invalid subscription token")
    )
)]
pub async fn client_app_get_config_v1(
    State(state): State<AppState>,
    Query(query): Query<ClientTokenQuery>,
) -> Result<Response, ApiError> {
    let (user_uuid, raw_nodes, custom_tpl) = state
        .client_service()?
        .prepare_v1_app_config(query.token.as_deref())
        .await?;
    let nodes: Vec<NodeConfig> = raw_nodes.into_iter().map(to_protocol_node).collect();
    let yaml = render_app_clash_config(&user_uuid, &nodes, custom_tpl.as_deref())
        .map_err(|err| AppError::Internal(anyhow::anyhow!("App Clash YAML render error: {err}")))?;

    let mut res = (StatusCode::OK, yaml).into_response();
    res.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/yaml; charset=utf-8"),
    );
    Ok(res)
}

pub async fn client_app_get_config_v2(
    State(state): State<AppState>,
    Query(query): Query<ClientTokenQuery>,
) -> Result<Json<Value>, ApiError> {
    let cfg = state
        .client_service()?
        .get_v2_app_config(query.token.as_deref())
        .await?;
    Ok(Json(json!({ "data": cfg })))
}

#[utoipa::path(
    get,
    path = "/api/v1/client/app/getVersion",
    operation_id = "client_app_get_version",
    tag = "Client",
    params(
        ("token" = Option<String>, Query, description = "32-char hex subscription token")
    ),
    responses(
        (status = 200, description = "Client application version metadata", body = ApiEnvelope<ClientAppVersionResponse>),
        (status = 403, description = "Invalid subscription token")
    )
)]
pub async fn client_app_get_version_v1(
    State(state): State<AppState>,
    Query(query): Query<ClientTokenQuery>,
    headers: HeaderMap,
) -> Result<Json<ApiEnvelope<ClientAppVersionResponse>>, ApiError> {
    let ua = headers.get(USER_AGENT).and_then(|v| v.to_str().ok());
    let data = state
        .client_service()?
        .get_app_version(query.token.as_deref(), ua)
        .await?;
    Ok(ApiEnvelope::success(data))
}

pub async fn client_app_get_version_v2(
    State(state): State<AppState>,
    Query(query): Query<ClientTokenQuery>,
    headers: HeaderMap,
) -> Result<Json<ApiEnvelope<ClientAppVersionResponse>>, ApiError> {
    let ua = headers.get(USER_AGENT).and_then(|v| v.to_str().ok());
    let data = state
        .client_service()?
        .get_app_version(query.token.as_deref(), ua)
        .await?;
    Ok(ApiEnvelope::success(data))
}

pub fn client_v1_openapi_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(client_subscribe_v1))
        .routes(routes!(client_app_get_config_v1))
        .routes(routes!(client_app_get_version_v1))
}

pub fn client_v2_router() -> Router<AppState> {
    Router::new()
        .route("/api/v2/client/subscribe", get(client_subscribe_v2))
        .route(
            "/api/v2/client/app/getConfig",
            get(client_app_get_config_v2),
        )
        .route(
            "/api/v2/client/app/getVersion",
            get(client_app_get_version_v2),
        )
}
