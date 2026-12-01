use std::path::{Component, Path, PathBuf};

use axum::extract::{Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, HOST};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use xboard_core::error::AppError;

use crate::response::ApiError;
use crate::routes::client::handle_short_subscribe_request;
use crate::state::AppState;
use xboard_core::crypto::constant_time_eq_str;

#[derive(Debug, Clone)]
pub struct StaticSpaDirs {
    pub user_dist: PathBuf,
    pub admin_dist: PathBuf,
}

impl Default for StaticSpaDirs {
    fn default() -> Self {
        Self {
            user_dist: PathBuf::from("./web-user/dist"),
            admin_dist: PathBuf::from("./web-admin/dist"),
        }
    }
}

fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("wasm") => "application/wasm",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Resolves a relative URL sub-path inside `base_dir`, strictly rejecting any `..`, root, or prefix components.
fn safe_join_dist(base_dir: &Path, rel_path: &str) -> Option<PathBuf> {
    let trimmed = rel_path.trim_matches('/');
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }

    let mut joined = base_dir.to_path_buf();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(seg) => joined.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(joined)
}

async fn try_serve_static_file(base_dir: &Path, rel_path: &str, is_head: bool) -> Option<Response> {
    let file_path = safe_join_dist(base_dir, rel_path)?;
    let meta = tokio::fs::metadata(&file_path).await.ok()?;
    if !meta.is_file() {
        return None;
    }

    let bytes = if is_head {
        Vec::new()
    } else {
        tokio::fs::read(&file_path).await.ok()?
    };

    let mime = mime_for_path(&file_path);
    let cache_ctrl = if rel_path.trim_start_matches('/').starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600"
    };

    let mut res = (StatusCode::OK, bytes).into_response();
    res.headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(mime));
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static(cache_ctrl));
    Some(res)
}

fn escape_html_attr(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Injects dynamic `<base href="/{secure_path}/" />` and `window.__XBOARD_SECURE_PATH__`
/// into `web-admin/dist/index.html` so changing `secure_path` at runtime requires zero rebuilds.
pub fn render_admin_index_html(raw_html: &str, secure_path: &str) -> String {
    let clean_sp = secure_path.trim().trim_matches('/');
    let escaped_attr = escape_html_attr(clean_sp);
    let json_literal = serde_json::to_string(clean_sp).unwrap_or_else(|_| "\"admin\"".to_string());
    let snippet = format!(
        "<base href=\"/{escaped_attr}/\" /><script>window.__XBOARD_SECURE_PATH__={json_literal};</script>"
    );

    if let Some(idx) = raw_html.find("<head>") {
        let insert_pos = idx + "<head>".len();
        let mut out = String::with_capacity(raw_html.len() + snippet.len());
        out.push_str(&raw_html[..insert_pos]);
        out.push_str(&snippet);
        out.push_str(&raw_html[insert_pos..]);
        out
    } else {
        format!("{snippet}{raw_html}")
    }
}

fn html_no_cache_response(body: String, is_head: bool) -> Response {
    let payload = if is_head { String::new() } else { body };
    let mut res = (StatusCode::OK, payload).into_response();
    res.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}

fn is_missing_hashed_asset(rel_path: &str) -> bool {
    let trimmed = rel_path.trim_start_matches('/');
    trimmed.starts_with("assets/")
}

/// Unified Axum fallback handler serving:
/// 1. JSON `404` for any unmatched `/api/*` route.
/// 2. `web-admin/dist` static assets & SPA `index.html` under dynamic `/{secure_path}` (constant-time checked).
/// 3. Dynamic short subscription route `GET /{subscribe_path}/{token}` (default `/s/{token}`).
/// 4. `web-user/dist` static assets & SPA `index.html` for `/` (with `safe_mode_enable` host check) and user routes.
pub async fn spa_fallback_handler(State(state): State<AppState>, req: Request) -> Response {
    let method = req.method().clone();
    let is_head = method == Method::HEAD;
    let raw_path = req.uri().path().to_string();

    if raw_path == "/api" || raw_path.starts_with("/api/") {
        return ApiError(AppError::NotFound("Not Found".to_string())).into_response();
    }

    if method != Method::GET && !is_head {
        return ApiError(AppError::NotFound("Not Found".to_string())).into_response();
    }

    let expected_secure_path = match state.admin.as_ref() {
        Some(admin_svc) => match admin_svc.resolve_secure_path().await {
            Ok(sp) => sp,
            Err(err) => return ApiError(err).into_response(),
        },
        None => "admin".to_string(),
    };

    let trimmed = raw_path.trim_start_matches('/');
    let (first_seg, admin_sub_path) = match trimmed.split_once('/') {
        Some((first, rest)) => (first, rest),
        None => (trimmed, ""),
    };

    // Dynamic `/{secure_path}` Admin Console Hosting
    if !expected_secure_path.is_empty() && constant_time_eq_str(first_seg, &expected_secure_path) {
        if !admin_sub_path.is_empty() {
            if let Some(asset_res) =
                try_serve_static_file(&state.static_dirs.admin_dist, admin_sub_path, is_head).await
            {
                return asset_res;
            }
            if is_missing_hashed_asset(admin_sub_path) {
                return ApiError(AppError::NotFound("Asset not found".to_string())).into_response();
            }
        }

        let admin_index = state.static_dirs.admin_dist.join("index.html");
        return match tokio::fs::read_to_string(&admin_index).await {
            Ok(raw_html) => {
                let rendered = render_admin_index_html(&raw_html, &expected_secure_path);
                html_no_cache_response(rendered, is_head)
            }
            Err(_) => ApiError(AppError::NotFound("Not Found".to_string())).into_response(),
        };
    }

    // Dynamic `/{subscribe_path}/{token}` Short Subscription Route (`routes/web.php` line 90)
    if let Some(client_svc) = state.client.as_ref() {
        let sub_path = match client_svc.resolve_subscribe_path().await {
            Ok(sp) => sp,
            Err(err) => return ApiError(err).into_response(),
        };
        let clean_trimmed = trimmed.trim_end_matches('/');
        if !sub_path.is_empty()
            && sub_path != "assets"
            && let Some(rest) = clean_trimmed.strip_prefix(&sub_path)
            && let Some(route_token) = rest.strip_prefix('/')
            && !route_token.is_empty()
            && !route_token.contains('/')
        {
            return handle_short_subscribe_request(
                &state,
                route_token,
                req.uri(),
                req.headers(),
                is_head,
            )
            .await;
        }
    }

    // `safe_mode_enable` Host Check on User Portal Root `GET /` (`routes/web.php` lines 23–30)
    if trimmed.is_empty()
        && let Some(client_svc) = state.client.as_ref()
    {
        let host_hdr = req.headers().get(HOST).and_then(|v| v.to_str().ok());
        match client_svc.is_root_host_allowed(host_hdr).await {
            Ok(true) => {}
            Ok(false) => {
                return ApiError(AppError::Forbidden("Forbidden".to_string())).into_response();
            }
            Err(err) => return ApiError(err).into_response(),
        }
    }

    // User Portal Hosting (`/` and SPA client routes)
    if !trimmed.is_empty() {
        if let Some(asset_res) =
            try_serve_static_file(&state.static_dirs.user_dist, trimmed, is_head).await
        {
            return asset_res;
        }
        if is_missing_hashed_asset(trimmed) {
            return ApiError(AppError::NotFound("Asset not found".to_string())).into_response();
        }
    }

    let user_index = state.static_dirs.user_dist.join("index.html");
    match tokio::fs::read_to_string(&user_index).await {
        Ok(raw_html) => html_no_cache_response(raw_html, is_head),
        Err(_) => ApiError(AppError::NotFound("Not Found".to_string())).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;

    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;
    use uuid::Uuid;
    use xboard_core::auth::{AuthRepository, AuthService, AuthenticatedUser, JwtManager};
    use xboard_core::error::AppResult;
    use xboard_core::models::{Server, ServerMachine, ServerType};

    use super::*;
    use crate::build_router;

    struct DummyAuthRepo;

    impl AuthRepository for DummyAuthRepo {
        fn find_user_by_id(
            &self,
            _user_id: i64,
        ) -> Pin<Box<dyn Future<Output = AppResult<Option<AuthenticatedUser>>> + Send + '_>> {
            Box::pin(async { Ok(None) })
        }

        fn find_user_by_sanctum_hash(
            &self,
            _token_sha256_hex: &str,
        ) -> Pin<Box<dyn Future<Output = AppResult<Option<AuthenticatedUser>>> + Send + '_>> {
            Box::pin(async { Ok(None) })
        }

        fn find_server(
            &self,
            _node_id: &str,
            _node_type: Option<ServerType>,
        ) -> Pin<Box<dyn Future<Output = AppResult<Option<Server>>> + Send + '_>> {
            Box::pin(async { Ok(None) })
        }

        fn find_machine(
            &self,
            _machine_id: i64,
        ) -> Pin<Box<dyn Future<Output = AppResult<Option<ServerMachine>>> + Send + '_>> {
            Box::pin(async { Ok(None) })
        }

        fn find_machine_node(
            &self,
            _machine_id: i64,
            _node_id: i64,
        ) -> Pin<Box<dyn Future<Output = AppResult<Option<Server>>> + Send + '_>> {
            Box::pin(async { Ok(None) })
        }

        fn touch_machine_seen(
            &self,
            _machine_id: i64,
        ) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + '_>> {
            Box::pin(async { Ok(()) })
        }

        fn get_server_token(
            &self,
        ) -> Pin<Box<dyn Future<Output = AppResult<Option<String>>> + Send + '_>> {
            Box::pin(async { Ok(None) })
        }
    }

    #[test]
    fn safe_join_blocks_traversal_and_allows_nested_assets() {
        let root = Path::new("/tmp/dist");
        assert!(safe_join_dist(root, "../secret.txt").is_none());
        assert!(safe_join_dist(root, "assets/../../etc/passwd").is_none());
        assert!(safe_join_dist(root, "").is_none());
        assert_eq!(
            safe_join_dist(root, "assets/index-abc.js"),
            Some(root.join("assets").join("index-abc.js"))
        );
    }

    #[tokio::test]
    async fn serves_user_and_admin_spas_with_fallbacks_and_api_404() {
        let base_tmp = std::env::temp_dir().join(format!("xboard_spa_test_{}", Uuid::new_v4()));
        let user_dir = base_tmp.join("user");
        let admin_dir = base_tmp.join("admin");
        tokio::fs::create_dir_all(user_dir.join("assets"))
            .await
            .unwrap();
        tokio::fs::create_dir_all(admin_dir.join("assets"))
            .await
            .unwrap();

        tokio::fs::write(
            user_dir.join("index.html"),
            "<!doctype html><html><head><title>User</title></head><body>USER_SPA</body></html>",
        )
        .await
        .unwrap();
        tokio::fs::write(user_dir.join("assets/app.js"), "console.log('user');")
            .await
            .unwrap();

        tokio::fs::write(
            admin_dir.join("index.html"),
            "<!doctype html><html><head><title>Admin</title></head><body>ADMIN_SPA</body></html>",
        )
        .await
        .unwrap();
        tokio::fs::write(admin_dir.join("assets/admin.js"), "console.log('admin');")
            .await
            .unwrap();

        let jwt = JwtManager::new("0123456789abcdef0123456789abcdef", 3600).unwrap();
        let auth = AuthService::new(Arc::new(DummyAuthRepo), jwt);
        let state = AppState::from_auth_only(auth).with_static_dirs(&user_dir, &admin_dir);
        let app = build_router(state);

        // 1. User SPA root and deep client route fallback
        for uri in ["/", "/orders/TRADE_20261201"] {
            let res = app
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            let body = String::from_utf8(to_bytes(res.into_body(), 65536).await.unwrap().to_vec())
                .unwrap();
            assert!(body.contains("USER_SPA"));
        }

        // 2. User hashed static JS asset
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/assets/app.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get(CONTENT_TYPE).unwrap(),
            "text/javascript; charset=utf-8"
        );

        // 3. Admin SPA under `/admin` and nested `/admin/nodes/groups` injects `<base>` & runtime global
        for uri in ["/admin", "/admin/nodes/groups"] {
            let res = app
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            let body = String::from_utf8(to_bytes(res.into_body(), 65536).await.unwrap().to_vec())
                .unwrap();
            assert!(body.contains("<base href=\"/admin/\" />"));
            assert!(body.contains("window.__XBOARD_SECURE_PATH__=\"admin\""));
            assert!(body.contains("ADMIN_SPA"));
        }

        // 4. Admin static JS asset under `/admin/assets/admin.js`
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/assets/admin.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let js_body =
            String::from_utf8(to_bytes(res.into_body(), 65536).await.unwrap().to_vec()).unwrap();
        assert_eq!(js_body, "console.log('admin');");

        // 5. Unknown `/api/*` endpoint must still return JSON 404 (not SPA HTML)
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/unknown-endpoint")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            res.headers().get(CONTENT_TYPE).unwrap(),
            "application/json"
        );

        let _ = tokio::fs::remove_dir_all(&base_tmp).await;
    }
}
