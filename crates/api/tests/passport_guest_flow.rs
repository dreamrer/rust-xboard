use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use chrono::{DateTime, Utc};
use md5::{Digest, Md5};
use serde_json::{Value, json};
use sqlx::types::Json;
use tokio::sync::Mutex;
use tower::ServiceExt;
use xboard_api::build_router_with_openapi;
use xboard_api::extractors::AuthUser;
use xboard_api::response::ApiEnvelope;
use xboard_api::state::AppState;
use xboard_core::auth::{AuthRepository, AuthService, AuthenticatedUser, JwtManager};
use xboard_core::error::{AppError, AppResult};
use xboard_core::models::{InviteCode, Plan, Server, ServerMachine, ServerType, User};
use xboard_core::services::captcha::{CaptchaProvider, CaptchaRemoteResult, CaptchaService};
use xboard_core::services::guest::{GuestPlanStore, GuestService, PlanWithActiveCount};
use xboard_core::services::mail::{CustomMailTemplate, MailService, MailStore, MailTransport};
use xboard_core::services::passport::{CreateUserSpec, PassportService, PassportStore};
use xboard_core::settings::{SettingService, SettingStore};

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

// =============================================================================
// Shared In-Memory Test Harness Backing All Services & Auth Extractors
// =============================================================================

#[derive(Default)]
struct InMemoryHarness {
    settings_db: Mutex<HashMap<String, Option<String>>>,
    settings_cache: Mutex<Option<HashMap<String, String>>>,
    kv_cache: Mutex<HashMap<String, String>>,
    users: Mutex<Vec<User>>,
    plans: Mutex<Vec<Plan>>,
    invites: Mutex<Vec<InviteCode>>,
    sessions: Mutex<HashMap<String, (i64, i64)>>, // sha256_hex -> (session_id, user_id)
    next_user_id: Mutex<i64>,
    next_session_id: Mutex<i64>,
    sent_emails: Mutex<Vec<(String, String, String)>>, // (to, subject, html_body)
}

impl SettingStore for InMemoryHarness {
    fn load_from_cache(&self) -> BoxFuture<'_, AppResult<Option<HashMap<String, String>>>> {
        Box::pin(async move { Ok(self.settings_cache.lock().await.clone()) })
    }

    fn save_to_cache(&self, raw: &HashMap<String, String>) -> BoxFuture<'_, AppResult<()>> {
        let cloned = raw.clone();
        Box::pin(async move {
            *self.settings_cache.lock().await = Some(cloned);
            Ok(())
        })
    }

    fn invalidate_cache(&self) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            *self.settings_cache.lock().await = None;
            Ok(())
        })
    }

    fn load_all_from_db(&self) -> BoxFuture<'_, AppResult<HashMap<String, Option<String>>>> {
        Box::pin(async move { Ok(self.settings_db.lock().await.clone()) })
    }

    fn upsert_entries(&self, entries: &[(String, Option<String>)]) -> BoxFuture<'_, AppResult<()>> {
        let owned = entries.to_vec();
        Box::pin(async move {
            let mut db = self.settings_db.lock().await;
            for (k, v) in owned {
                db.insert(k, v);
            }
            Ok(())
        })
    }

    fn delete_entry(&self, name: &str) -> BoxFuture<'_, AppResult<()>> {
        let key = name.to_ascii_lowercase();
        Box::pin(async move {
            self.settings_db.lock().await.remove(&key);
            Ok(())
        })
    }
}

impl CaptchaProvider for InMemoryHarness {
    fn verify_turnstile<'a>(
        &'a self,
        _secret: &'a str,
        token: &'a str,
        _remote_ip: Option<&'a str>,
    ) -> BoxFuture<'a, AppResult<CaptchaRemoteResult>> {
        let ok = token == "valid-turnstile-token";
        Box::pin(async move {
            Ok(CaptchaRemoteResult {
                success: ok,
                score_bps: None,
            })
        })
    }

    fn verify_recaptcha<'a>(
        &'a self,
        _secret: &'a str,
        token: &'a str,
        _remote_ip: Option<&'a str>,
    ) -> BoxFuture<'a, AppResult<CaptchaRemoteResult>> {
        let (success, score_bps) = match token {
            "valid-recaptcha-token" => (true, Some(9000)),
            "low-score-v3-token" => (true, Some(2000)),
            _ => (false, None),
        };
        Box::pin(async move { Ok(CaptchaRemoteResult { success, score_bps }) })
    }
}

impl MailStore for InMemoryHarness {
    fn get_custom_template(
        &self,
        _template_name: &str,
    ) -> BoxFuture<'_, AppResult<Option<CustomMailTemplate>>> {
        Box::pin(async { Ok(None) })
    }

    fn record_mail_log<'a>(
        &'a self,
        _email: &'a str,
        _subject: &'a str,
        _template_name: &'a str,
        _error: Option<&'a str>,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

impl MailTransport for InMemoryHarness {
    fn send_html<'a>(
        &'a self,
        to_email: &'a str,
        subject: &'a str,
        html_body: &'a str,
    ) -> BoxFuture<'a, Result<(), String>> {
        let rec = (
            to_email.to_string(),
            subject.to_string(),
            html_body.to_string(),
        );
        Box::pin(async move {
            self.sent_emails.lock().await.push(rec);
            Ok(())
        })
    }
}

impl GuestPlanStore for InMemoryHarness {
    fn list_visible_sellable_plans(&self) -> BoxFuture<'_, AppResult<Vec<PlanWithActiveCount>>> {
        Box::pin(async move {
            let plans = self.plans.lock().await.clone();
            let users = self.users.lock().await.clone();
            let now = Utc::now();
            Ok(plans
                .into_iter()
                .filter(|p| p.show && p.sell)
                .map(|plan| {
                    let active_users = users
                        .iter()
                        .filter(|u| {
                            u.plan_id == Some(plan.id) && u.expired_at.is_none_or(|exp| exp >= now)
                        })
                        .count() as i64;
                    PlanWithActiveCount { plan, active_users }
                })
                .collect())
        })
    }
}

impl AuthRepository for InMemoryHarness {
    fn find_user_by_id(&self, user_id: i64) -> BoxFuture<'_, AppResult<Option<AuthenticatedUser>>> {
        Box::pin(async move {
            let users = self.users.lock().await;
            Ok(users
                .iter()
                .find(|u| u.id == user_id)
                .map(AuthenticatedUser::from))
        })
    }

    fn find_user_by_sanctum_hash(
        &self,
        token_sha256_hex: &str,
    ) -> BoxFuture<'_, AppResult<Option<AuthenticatedUser>>> {
        let hash = token_sha256_hex.to_string();
        Box::pin(async move {
            let session = self.sessions.lock().await.get(&hash).copied();
            let Some((sid, uid)) = session else {
                return Ok(None);
            };
            let users = self.users.lock().await;
            Ok(users.iter().find(|u| u.id == uid).map(|u| {
                let mut principal = AuthenticatedUser::from(u);
                principal.session_id = Some(sid);
                principal
            }))
        })
    }

    fn get_server_token(&self) -> BoxFuture<'_, AppResult<Option<String>>> {
        Box::pin(async { Ok(None) })
    }

    fn find_server(
        &self,
        _node_id_or_code: &str,
        _node_type: Option<ServerType>,
    ) -> BoxFuture<'_, AppResult<Option<Server>>> {
        Box::pin(async { Ok(None) })
    }

    fn find_machine(&self, _machine_id: i64) -> BoxFuture<'_, AppResult<Option<ServerMachine>>> {
        Box::pin(async { Ok(None) })
    }

    fn find_machine_node(
        &self,
        _machine_id: i64,
        _node_id: i64,
    ) -> BoxFuture<'_, AppResult<Option<Server>>> {
        Box::pin(async { Ok(None) })
    }

    fn touch_machine_seen(&self, _machine_id: i64) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

impl PassportStore for InMemoryHarness {
    fn cache_get(&self, key: &str) -> BoxFuture<'_, AppResult<Option<String>>> {
        let k = key.to_string();
        Box::pin(async move { Ok(self.kv_cache.lock().await.get(&k).cloned()) })
    }

    fn cache_set(&self, key: &str, value: &str, _ttl_secs: u64) -> BoxFuture<'_, AppResult<()>> {
        let k = key.to_string();
        let v = value.to_string();
        Box::pin(async move {
            self.kv_cache.lock().await.insert(k, v);
            Ok(())
        })
    }

    fn cache_del(&self, key: &str) -> BoxFuture<'_, AppResult<()>> {
        let k = key.to_string();
        Box::pin(async move {
            self.kv_cache.lock().await.remove(&k);
            Ok(())
        })
    }

    fn cache_take(&self, key: &str) -> BoxFuture<'_, AppResult<Option<String>>> {
        let k = key.to_string();
        Box::pin(async move { Ok(self.kv_cache.lock().await.remove(&k)) })
    }

    fn user_exists_by_email(&self, email: &str) -> BoxFuture<'_, AppResult<bool>> {
        let e = email.to_string();
        Box::pin(async move { Ok(self.users.lock().await.iter().any(|u| u.email == e)) })
    }

    fn find_user_by_email(&self, email: &str) -> BoxFuture<'_, AppResult<Option<User>>> {
        let e = email.to_string();
        Box::pin(async move {
            Ok(self
                .users
                .lock()
                .await
                .iter()
                .find(|u| u.email == e)
                .cloned())
        })
    }

    fn find_user_by_id(&self, user_id: i64) -> BoxFuture<'_, AppResult<Option<User>>> {
        Box::pin(async move {
            Ok(self
                .users
                .lock()
                .await
                .iter()
                .find(|u| u.id == user_id)
                .cloned())
        })
    }

    fn find_plan_by_id(&self, plan_id: i64) -> BoxFuture<'_, AppResult<Option<Plan>>> {
        Box::pin(async move {
            Ok(self
                .plans
                .lock()
                .await
                .iter()
                .find(|p| p.id == plan_id)
                .cloned())
        })
    }

    fn increment_invite_pv(&self, code: &str) -> BoxFuture<'_, AppResult<()>> {
        let c = code.to_string();
        Box::pin(async move {
            if let Some(inv) = self.invites.lock().await.iter_mut().find(|i| i.code == c) {
                inv.pv += 1;
            }
            Ok(())
        })
    }

    fn create_user_transactional(&self, spec: CreateUserSpec) -> BoxFuture<'_, AppResult<User>> {
        Box::pin(async move {
            let mut invites = self.invites.lock().await;
            let mut invite_user_id = None;
            if let Some(ref code) = spec.invite_code {
                match invites.iter_mut().find(|i| i.code == *code && !i.status) {
                    Some(inv) => {
                        if !spec.invite_never_expire {
                            inv.status = true;
                        }
                        invite_user_id = Some(inv.user_id);
                    }
                    None if spec.invite_force => {
                        return Err(AppError::business(400, 400001, "Invalid invitation code"));
                    }
                    None => {}
                }
            }
            drop(invites);

            let mut users = self.users.lock().await;
            if users.iter().any(|u| u.email == spec.email) {
                return Err(AppError::business(400, 400201, "Email already exists"));
            }

            let mut next_id = self.next_user_id.lock().await;
            *next_id += 1;
            let now = Utc::now();
            let user = User {
                id: *next_id,
                invite_user_id,
                parent_id: None,
                telegram_id: None,
                email: spec.email,
                password: spec.password_hash,
                password_algo: None,
                password_salt: None,
                balance: 0,
                discount: None,
                commission_type: 0,
                commission_rate: None,
                commission_auto_check: true,
                commission_balance: 0,
                t: None,
                u: 0,
                d: 0,
                transfer_enable: spec.transfer_enable,
                banned: false,
                is_admin: false,
                is_staff: false,
                last_login_at: Some(now),
                last_login_ip: spec.last_login_ip,
                uuid: spec.uuid,
                group_id: spec.group_id,
                plan_id: spec.plan_id,
                speed_limit: spec.speed_limit,
                device_limit: spec.device_limit,
                online_count: 0,
                last_online_at: None,
                remind_expire: spec.remind_expire,
                remind_traffic: spec.remind_traffic,
                token: spec.subscription_token,
                expired_at: spec.expired_at,
                next_reset_at: None,
                last_reset_at: None,
                reset_count: 0,
                remarks: None,
                created_at: now,
                updated_at: now,
            };
            users.push(user.clone());
            Ok(user)
        })
    }

    fn record_login<'a>(
        &'a self,
        user_id: i64,
        upgraded_hash: Option<&'a str>,
        client_ip: Option<&'a str>,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async move {
            let mut users = self.users.lock().await;
            if let Some(u) = users.iter_mut().find(|u| u.id == user_id) {
                u.last_login_at = Some(Utc::now());
                if let Some(ip) = client_ip {
                    u.last_login_ip = Some(ip.to_string());
                }
                if let Some(hash) = upgraded_hash {
                    u.password = hash.to_string();
                    u.password_algo = None;
                    u.password_salt = None;
                }
            }
            Ok(())
        })
    }

    fn reset_user_password<'a>(
        &'a self,
        user_id: i64,
        new_argon2_hash: &'a str,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async move {
            let mut users = self.users.lock().await;
            if let Some(u) = users.iter_mut().find(|u| u.id == user_id) {
                u.password = new_argon2_hash.to_string();
                u.password_algo = None;
                u.password_salt = None;
            }
            drop(users);
            self.sessions
                .lock()
                .await
                .retain(|_, (_, uid)| *uid != user_id);
            Ok(())
        })
    }

    fn create_session_token<'a>(
        &'a self,
        user_id: i64,
        _device_name: &'a str,
        token_sha256_hex: &'a str,
        _expires_at: DateTime<Utc>,
    ) -> BoxFuture<'a, AppResult<i64>> {
        let hash = token_sha256_hex.to_string();
        Box::pin(async move {
            let mut sid = self.next_session_id.lock().await;
            *sid += 1;
            let id = *sid;
            self.sessions.lock().await.insert(hash, (id, user_id));
            Ok(id)
        })
    }
}

fn setup_test_app() -> (Router, utoipa::openapi::OpenApi, Arc<InMemoryHarness>, SettingService) {
    let harness = Arc::new(InMemoryHarness::default());
    let settings = SettingService::with_store(harness.clone(), Duration::from_secs(60));
    let jwt = JwtManager::new("integration-test-jwt-secret-key-32b!", 3600).unwrap();
    let auth = AuthService::new(harness.clone(), jwt);
    let captcha = CaptchaService::new(settings.clone(), harness.clone());
    let mail = MailService::new(harness.clone(), harness.clone());
    let guest = GuestService::new(settings.clone(), harness.clone());
    let passport = PassportService::new(
        settings.clone(),
        captcha,
        mail,
        auth.clone(),
        harness.clone(),
    );

    let state = AppState::from_services(auth, Some(guest), Some(passport));
    let (router, openapi) = build_router_with_openapi(state.clone());
    let full_router = router.route(
        "/api/v1/user/test-me",
        axum::routing::get(|AuthUser(u): AuthUser| async move { ApiEnvelope::success(u.email) })
            .with_state(state),
    );

    (full_router, openapi, harness, settings)
}

async fn post_json(app: &Router, uri: &str, ip: &str, body: Value) -> (StatusCode, Value) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/json")
                .header("x-forwarded-for", ip)
                .header("origin", "https://panel.example.com")
                .extension(axum::extract::ConnectInfo(std::net::SocketAddr::new(
                    ip.parse().unwrap(),
                    50000,
                )))
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let parsed: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, parsed)
}

#[tokio::test]
async fn guest_config_and_plan_fetch_with_capacity_and_cents_work() {
    let (app, _, harness, settings) = setup_test_app();

    settings
        .set("email_whitelist_enable", json!(true))
        .await
        .unwrap();
    settings
        .set("email_whitelist_suffix", json!(["gmail.com", "proton.me"]))
        .await
        .unwrap();
    settings.set("captcha_enable", json!(true)).await.unwrap();
    settings
        .set("captcha_type", json!("turnstile"))
        .await
        .unwrap();

    let now = Utc::now();
    let mut prices = BTreeMap::new();
    prices.insert("monthly".to_string(), 1990); // ¥19.90 in cents
    prices.insert("yearly".to_string(), 19900);

    harness.plans.lock().await.extend([
        Plan {
            id: 1,
            group_id: Some(1),
            transfer_enable: 200 * 1_073_741_824, // 200 GiB in bytes
            name: "Pro Plan".to_string(),
            prices: Json(prices.clone()),
            sell: true,
            speed_limit: Some(500),
            device_limit: Some(5),
            show: true,
            sort: Some(1),
            renew: true,
            content: Some(
                "Quota: {{transfer}}GB | Speed: {{speed}}Mbps | Devices: {{devices}} | Reset: {{reset_method}}"
                    .to_string(),
            ),
            tags: Json(vec!["Hot".to_string()]),
            reset_traffic_method: Some(1),
            capacity_limit: None,
            created_at: now,
            updated_at: now,
        },
        Plan {
            id: 2,
            group_id: Some(1),
            transfer_enable: 50 * 1_073_741_824,
            name: "SoldOut Plan".to_string(),
            prices: Json(prices),
            sell: true,
            speed_limit: None,
            device_limit: None,
            show: true,
            sort: Some(2),
            renew: true,
            content: None,
            tags: Json(vec![]),
            reset_traffic_method: None,
            capacity_limit: Some(0), // 0 capacity -> filtered out by hasCapacity
            created_at: now,
            updated_at: now,
        },
    ]);

    let cfg_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/guest/comm/config")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cfg_resp.status(), StatusCode::OK);
    let cfg_json: Value =
        serde_json::from_slice(&to_bytes(cfg_resp.into_body(), 65536).await.unwrap()).unwrap();
    assert_eq!(cfg_json["data"]["is_captcha"], 1);
    assert_eq!(cfg_json["data"]["captcha_type"], "turnstile");
    assert_eq!(
        cfg_json["data"]["email_whitelist_suffix"],
        json!(["gmail.com", "proton.me"])
    );

    let plan_resp = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/guest/plan/fetch")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(plan_resp.status(), StatusCode::OK);
    let plan_json: Value =
        serde_json::from_slice(&to_bytes(plan_resp.into_body(), 65536).await.unwrap()).unwrap();
    let plans = plan_json["data"].as_array().unwrap();
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0]["name"], "Pro Plan");
    assert_eq!(plans[0]["month_price"], 1990);
    assert_eq!(plans[0]["year_price"], 19900);
    assert_eq!(plans[0]["transfer_enable"], 200);
    assert_eq!(
        plans[0]["content"],
        "Quota: 200GB | Speed: 500Mbps | Devices: 5 | Reset: Monthly"
    );
}

#[tokio::test]
async fn full_register_flow_enforces_all_risk_controls_and_assigns_trial_plan() {
    let (app, _, harness, settings) = setup_test_app();

    // Enable full security & gift trial policy
    settings.set("captcha_enable", json!(true)).await.unwrap();
    settings
        .set("captcha_type", json!("turnstile"))
        .await
        .unwrap();
    settings
        .set("email_whitelist_enable", json!(true))
        .await
        .unwrap();
    settings
        .set("email_whitelist_suffix", json!(["gmail.com"]))
        .await
        .unwrap();
    settings
        .set("email_gmail_limit_enable", json!(true))
        .await
        .unwrap();
    settings.set("invite_force", json!(true)).await.unwrap();
    settings.set("email_verify", json!(true)).await.unwrap();
    settings
        .set("register_limit_by_ip_enable", json!(true))
        .await
        .unwrap();
    settings
        .set("register_limit_count", json!(1))
        .await
        .unwrap();
    settings.set("try_out_plan_id", json!(10)).await.unwrap();
    settings.set("try_out_hour", json!(24)).await.unwrap();

    let now = Utc::now();
    harness.plans.lock().await.push(Plan {
        id: 10,
        group_id: Some(2),
        transfer_enable: 10 * 1_073_741_824, // 10 GiB trial
        name: "Trial Gift".to_string(),
        prices: Json(BTreeMap::new()),
        sell: false,
        speed_limit: Some(100),
        device_limit: Some(2),
        show: false,
        sort: None,
        renew: false,
        content: None,
        tags: Json(vec![]),
        reset_traffic_method: None,
        capacity_limit: None,
        created_at: now,
        updated_at: now,
    });
    harness.invites.lock().await.push(InviteCode {
        id: 1,
        user_id: 99,
        code: "INVITE2026".to_string(),
        status: false,
        pv: 0,
        created_at: now,
        updated_at: now,
    });

    // 1. Missing Turnstile captcha -> 400
    let (st, _) = post_json(
        &app,
        "/api/v1/passport/comm/sendEmailVerify",
        "203.0.113.10",
        json!({"email": "alice@gmail.com"}),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // 2. Non-whitelisted suffix -> 400
    let (st, body) = post_json(
        &app,
        "/api/v1/passport/comm/sendEmailVerify",
        "203.0.113.10",
        json!({"email": "alice@evil.org", "turnstile_token": "valid-turnstile-token"}),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(body["message"].as_str().unwrap().contains("whitelist"));

    // 3. Valid sendEmailVerify -> 200, immediate repeat -> 400 cooldown
    let (st, _) = post_json(
        &app,
        "/api/v1/passport/comm/sendEmailVerify",
        "203.0.113.10",
        json!({"email": "Alice@GMAIL.com", "turnstile_token": "valid-turnstile-token"}),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(harness.sent_emails.lock().await.len(), 1);

    let (st_repeat, _) = post_json(
        &app,
        "/api/v1/passport/comm/sendEmailVerify",
        "203.0.113.10",
        json!({"email": "alice@gmail.com", "turnstile_token": "valid-turnstile-token"}),
    )
    .await;
    assert_eq!(st_repeat, StatusCode::BAD_REQUEST);

    // 4. Gmail alias restriction (`+` or `.`) -> 400
    let (st_alias, body_alias) = post_json(
        &app,
        "/api/v1/passport/auth/register",
        "203.0.113.10",
        json!({
            "email": "alice+spam@gmail.com",
            "password": "password123",
            "invite_code": "INVITE2026",
            "email_code": "123456",
            "turnstile_token": "valid-turnstile-token"
        }),
    )
    .await;
    assert_eq!(st_alias, StatusCode::BAD_REQUEST);
    assert_eq!(body_alias["message"], "Gmail alias is not supported");

    // 5. Missing mandatory invite_code -> 422
    let email_code = harness
        .kv_cache
        .lock()
        .await
        .get("EMAIL_VERIFY_CODE_alice@gmail.com")
        .cloned()
        .unwrap();
    let (st_no_inv, _) = post_json(
        &app,
        "/api/v1/passport/auth/register",
        "203.0.113.10",
        json!({
            "email": "alice@gmail.com",
            "password": "password123",
            "email_code": email_code,
            "turnstile_token": "valid-turnstile-token"
        }),
    )
    .await;
    assert_eq!(st_no_inv, StatusCode::UNPROCESSABLE_ENTITY);

    // 6. Valid registration succeeds, consumes invite code, assigns trial plan, and authenticates!
    let (st_ok, reg_body) = post_json(
        &app,
        "/api/v1/passport/auth/register",
        "203.0.113.10",
        json!({
            "email": "Alice@Gmail.com",
            "password": "password123",
            "invite_code": "INVITE2026",
            "email_code": email_code,
            "turnstile_token": "valid-turnstile-token"
        }),
    )
    .await;
    assert_eq!(st_ok, StatusCode::OK);
    let bearer = reg_body["data"]["auth_data"].as_str().unwrap().to_string();
    assert!(bearer.starts_with("Bearer "));

    // Verify created user received trial plan & invite binding
    let created = harness.users.lock().await[0].clone();
    assert_eq!(created.email, "alice@gmail.com");
    assert_eq!(created.invite_user_id, Some(99));
    assert_eq!(created.plan_id, Some(10));
    assert_eq!(created.group_id, Some(2));
    assert_eq!(created.transfer_enable, 10 * 1_073_741_824);
    assert!(created.expired_at.is_some());
    assert!(harness.invites.lock().await[0].status); // one-time invite marked used

    // Verify issued Sanctum session token works immediately against `AuthUser` extractor
    let me_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/user/test-me")
                .header("authorization", &bearer)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(me_resp.status(), StatusCode::OK);

    // 7. Second registration from the same IP hits `register_limit_count = 1` -> 429
    let (st_rate, _) = post_json(
        &app,
        "/api/v1/passport/auth/register",
        "203.0.113.10",
        json!({
            "email": "bob@gmail.com",
            "password": "password123",
            "invite_code": "INVITE2026",
            "email_code": "123456",
            "turnstile_token": "valid-turnstile-token"
        }),
    )
    .await;
    assert_eq!(st_rate, StatusCode::TOO_MANY_REQUESTS);
}

#[tokio::test]
async fn legacy_login_rehash_lockout_magic_link_and_password_reset_work() {
    let (app, openapi, harness, settings) = setup_test_app();

    // Verify OpenAPI spec contains all 10 Guest & Passport endpoints
    let paths = &openapi.paths.paths;
    assert!(paths.contains_key("/api/v1/guest/comm/config"));
    assert!(paths.contains_key("/api/v1/guest/plan/fetch"));
    assert!(paths.contains_key("/api/v1/passport/auth/register"));
    assert!(paths.contains_key("/api/v1/passport/auth/login"));
    assert!(paths.contains_key("/api/v1/passport/auth/forget"));
    assert!(paths.contains_key("/api/v1/passport/auth/loginWithMailLink"));
    assert!(paths.contains_key("/api/v1/passport/auth/token2Login"));
    assert!(paths.contains_key("/api/v1/passport/auth/getQuickLoginUrl"));
    assert!(paths.contains_key("/api/v1/passport/comm/sendEmailVerify"));
    assert!(paths.contains_key("/api/v1/passport/comm/pv"));

    // Seed a legacy `md5salt` user
    let salt = "legacysalt";
    let legacy_plain = "oldpass123";
    let mut md5 = Md5::new();
    md5.update(legacy_plain.as_bytes());
    md5.update(salt.as_bytes());
    let md5_hash = hex::encode(md5.finalize());

    let now = Utc::now();
    harness.users.lock().await.push(User {
        id: 50,
        invite_user_id: None,
        parent_id: None,
        telegram_id: None,
        email: "legacy@example.com".to_string(),
        password: md5_hash,
        password_algo: Some("md5salt".to_string()),
        password_salt: Some(salt.to_string()),
        balance: 0,
        discount: None,
        commission_type: 0,
        commission_rate: None,
        commission_auto_check: true,
        commission_balance: 0,
        t: None,
        u: 0,
        d: 0,
        transfer_enable: 0,
        banned: false,
        is_admin: false,
        is_staff: false,
        last_login_at: None,
        last_login_ip: None,
        uuid: uuid::Uuid::new_v4(),
        group_id: None,
        plan_id: None,
        speed_limit: None,
        device_limit: None,
        online_count: 0,
        last_online_at: None,
        remind_expire: true,
        remind_traffic: true,
        token: "subtoken50".to_string(),
        expired_at: None,
        next_reset_at: None,
        last_reset_at: None,
        reset_count: 0,
        remarks: None,
        created_at: now,
        updated_at: now,
    });

    // 1. Login with legacy md5salt password -> succeeds AND transparently upgrades hash to Argon2id!
    let (st_login, login_json) = post_json(
        &app,
        "/api/v2/passport/auth/login",
        "198.51.100.5",
        json!({"email": "legacy@example.com", "password": legacy_plain}),
    )
    .await;
    assert_eq!(st_login, StatusCode::OK);
    let old_bearer = login_json["data"]["auth_data"]
        .as_str()
        .unwrap()
        .to_string();

    {
        let u = &harness.users.lock().await[0];
        assert!(u.password.starts_with("$argon2id$"));
        assert!(u.password_algo.is_none());
        assert!(u.password_salt.is_none());
    }

    // 2. Quick login URL -> one-time exchange via `token2Login?verify=...`
    let (st_quick, quick_json) = post_json(
        &app,
        "/api/v1/passport/auth/getQuickLoginUrl",
        "198.51.100.5",
        json!({"auth_data": old_bearer, "redirect": "order"}),
    )
    .await;
    assert_eq!(st_quick, StatusCode::OK);
    let quick_url = quick_json["data"].as_str().unwrap();
    let verify_code = quick_url
        .split("verify=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap();

    let exchange_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/passport/auth/token2Login?verify={verify_code}"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(exchange_resp.status(), StatusCode::OK);

    // Replaying the same one-time `verify` code must fail with 400
    let replay_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/passport/auth/token2Login?verify={verify_code}"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(replay_resp.status(), StatusCode::BAD_REQUEST);

    // 3. Magic link privacy check: non-existent email returns 200 OK without sending mail
    settings
        .set("login_with_mail_link_enable", json!(true))
        .await
        .unwrap();
    let (st_ghost, _) = post_json(
        &app,
        "/api/v1/passport/auth/loginWithMailLink",
        "198.51.100.5",
        json!({"email": "nobody@example.com"}),
    )
    .await;
    assert_eq!(st_ghost, StatusCode::OK);
    assert_eq!(harness.sent_emails.lock().await.len(), 0);

    // 4. Password reset (`forget`) revokes existing sessions and sets new password
    harness.kv_cache.lock().await.insert(
        "EMAIL_VERIFY_CODE_legacy@example.com".to_string(),
        "654321".to_string(),
    );
    let (st_forget, _) = post_json(
        &app,
        "/api/v1/passport/auth/forget",
        "198.51.100.5",
        json!({
            "email": "legacy@example.com",
            "email_code": "654321",
            "password": "brandNewPassword99"
        }),
    )
    .await;
    assert_eq!(st_forget, StatusCode::OK);

    // Old Sanctum session must now be revoked (403)
    let revoked_check = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/user/test-me")
                .header("authorization", &old_bearer)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(revoked_check.status(), StatusCode::FORBIDDEN);

    // Login with new password succeeds; 2 wrong attempts when limit=2 triggers 429 lockout
    settings
        .set("password_limit_count", json!(2))
        .await
        .unwrap();
    let _ = post_json(
        &app,
        "/api/v1/passport/auth/login",
        "198.51.100.5",
        json!({"email": "legacy@example.com", "password": "wrongpassword1"}),
    )
    .await;
    let _ = post_json(
        &app,
        "/api/v1/passport/auth/login",
        "198.51.100.5",
        json!({"email": "legacy@example.com", "password": "wrongpassword2"}),
    )
    .await;
    let (st_locked, _) = post_json(
        &app,
        "/api/v1/passport/auth/login",
        "198.51.100.5",
        json!({"email": "legacy@example.com", "password": "brandNewPassword99"}),
    )
    .await;
    assert_eq!(st_locked, StatusCode::TOO_MANY_REQUESTS);
}
