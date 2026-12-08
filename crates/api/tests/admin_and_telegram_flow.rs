use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode};
use chrono::{DateTime, Utc};
use md5::{Digest, Md5};
use serde_json::{Value, json};
use sqlx::types::Json;
use tower::ServiceExt;
use uuid::Uuid;
use xboard_api::state::AppState;
use xboard_api::{build_openapi_3_0_json, build_router};
use xboard_core::auth::{AuthRepository, AuthService, AuthenticatedUser, JwtManager};
use xboard_core::error::{AppError, AppResult};
use xboard_core::models::{
    Coupon, GiftCardCode, GiftCardTemplate, Knowledge, MailTemplate, Notice, Order, Payment, Plan,
    Plugin, Server, ServerMachine, ServerRoute, ServerType, Stat, StatUser, Ticket, TicketMessage,
    TrafficResetLog, User,
};
use xboard_core::services::admin::AdminService;
use xboard_core::services::admin::dto::*;
use xboard_core::services::admin::store::{
    AdminStore, GeneratedUserSpec, GiftCardCodeWithMeta, GiftCardTemplateWithStats,
    GiftCardUsageWithMeta, NewCouponSpec, NewGiftCardCodeSpec, NormalizedPaymentSave,
    OrderDetailRecord, OrderWithPlan, PlanWithStats, TicketDetailRecord, TicketWithUser,
    UserWithRelations,
};
use xboard_core::services::admin_ops::{
    AdminOpsService, AdminOpsStore, CommissionPayoutEntry, NewAssignedOrder,
};
use xboard_core::services::mail::{CustomMailTemplate, MailService, MailStore, MailTransport};
use xboard_core::services::node_registry::NodeRegistry;
use xboard_core::services::statistical::{
    DailyStatAggregate, DashboardAggregateSnapshot, ServerRankItemDto, StatisticalService,
    StatisticalStore,
};
use xboard_core::services::telegram::{
    TelegramBotCommand, TelegramBotInfo, TelegramService, TelegramStore, TelegramTransport,
};
use xboard_core::services::traffic_reset_admin::{
    NewTrafficResetLog, TrafficResetLogFilter, TrafficResetLogRowWithEmail,
    TrafficResetService as AdminTrafficResetService, TrafficResetStatsDto, TrafficResetStore,
};
use xboard_core::settings::{SettingService, SettingStore};
use xboard_jobs::metrics::JobMetricsRegistry;

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

const TEST_BOT_TOKEN: &str = "123456:TEST_TELEGRAM_BOT_TOKEN";

// =============================================================================
// Comprehensive In-Memory Store Backing All Admin + Telegram Endpoints
// =============================================================================

#[derive(Default)]
struct InMemoryAdminHarness {
    settings: Mutex<HashMap<String, Option<String>>>,
    subscribe_templates: Mutex<HashMap<String, String>>,
    mail_templates: Mutex<HashMap<String, MailTemplate>>,
    sent_emails: Mutex<Vec<(String, String, String)>>,
    tg_messages: Mutex<Vec<(i64, String)>>,
    tg_webhook_urls: Mutex<Vec<String>>,
    plugins: Mutex<HashMap<String, Plugin>>,
    audit_logs: Mutex<Vec<AuditLogItemDto>>,
    server_groups: Mutex<Vec<ServerGroupDto>>,
    server_routes: Mutex<Vec<ServerRoute>>,
    servers: Mutex<Vec<Server>>,
    machines: Mutex<Vec<ServerMachine>>,
    plans: Mutex<Vec<Plan>>,
    orders: Mutex<Vec<Order>>,
    users: Mutex<Vec<User>>,
    coupons: Mutex<Vec<Coupon>>,
    gift_templates: Mutex<Vec<GiftCardTemplate>>,
    gift_codes: Mutex<Vec<GiftCardCode>>,
    tickets: Mutex<Vec<Ticket>>,
    ticket_messages: Mutex<Vec<TicketMessage>>,
    payments: Mutex<Vec<Payment>>,
    notices: Mutex<Vec<Notice>>,
    knowledge: Mutex<Vec<Knowledge>>,
    reset_logs: Mutex<Vec<TrafficResetLog>>,
    next_id: Mutex<i64>,
    fail_emails: Mutex<HashSet<String>>,
    find_user_by_id_calls: std::sync::atomic::AtomicUsize,
    find_users_by_ids_calls: std::sync::atomic::AtomicUsize,
    commission_payouts: Mutex<Vec<(i64, Vec<CommissionPayoutEntry>)>>,
}

impl InMemoryAdminHarness {
    fn new_seeded() -> Arc<Self> {
        let now = Utc::now();
        let harness = Arc::new(Self::default());
        *harness.next_id.lock().unwrap() = 100;

        {
            let mut s = harness.settings.lock().unwrap();
            s.insert("secure_path".into(), Some("secret-admin-x9".into()));
            s.insert("app_name".into(), Some("XBoardRust".into()));
            s.insert("app_url".into(), Some("https://panel.example.com".into()));
            s.insert("subscribe_url".into(), Some("https://sub.example.com".into()));
            s.insert("telegram_bot_enable".into(), Some("1".into()));
            s.insert("telegram_bot_token".into(), Some(TEST_BOT_TOKEN.into()));
        }

        let admin_user = User {
            id: 1,
            parent_id: None,
            invite_user_id: None,
            telegram_id: Some(90001),
            email: "admin@example.com".into(),
            password: "$2y$10$dummy".into(),
            password_algo: None,
            password_salt: None,
            balance: 50_000,
            discount: None,
            commission_type: 0,
            commission_rate: Some(15),
            commission_balance: 10_000,
            commission_auto_check: false,
            t: Some(now),
            u: 1_000,
            d: 2_000,
            transfer_enable: 100 * 1_073_741_824,
            banned: false,
            is_admin: true,
            is_staff: true,
            last_login_at: Some(now),
            last_login_ip: Some("127.0.0.1".into()),
            uuid: Uuid::new_v4(),
            group_id: Some(1),
            plan_id: Some(1),
            speed_limit: None,
            device_limit: None,
            online_count: 1,
            last_online_at: Some(now),
            remind_expire: true,
            remind_traffic: true,
            token: "admin_sub_token_001".into(),
            expired_at: Some(now + chrono::Duration::days(30)),
            next_reset_at: Some(now + chrono::Duration::days(15)),
            last_reset_at: None,
            reset_count: 0,
            remarks: None,
            created_at: now,
            updated_at: now,
        };

        let normal_user = User {
            id: 2,
            parent_id: None,
            invite_user_id: Some(1),
            telegram_id: None,
            email: "member@example.com".into(),
            password: "$2y$10$dummy".into(),
            password_algo: None,
            password_salt: None,
            balance: 20_000,
            discount: None,
            commission_type: 0,
            commission_rate: None,
            commission_balance: 0,
            commission_auto_check: false,
            t: Some(now),
            u: 2 * 1_073_741_824,
            d: 3 * 1_073_741_824,
            transfer_enable: 50 * 1_073_741_824,
            banned: false,
            is_admin: false,
            is_staff: false,
            last_login_at: Some(now),
            last_login_ip: Some("127.0.0.2".into()),
            uuid: Uuid::new_v4(),
            group_id: Some(1),
            plan_id: Some(1),
            speed_limit: Some(100),
            device_limit: Some(3),
            online_count: 1,
            last_online_at: Some(now),
            remind_expire: true,
            remind_traffic: true,
            token: "member_sub_token_002".into(),
            expired_at: Some(now + chrono::Duration::days(20)),
            next_reset_at: Some(now + chrono::Duration::days(10)),
            last_reset_at: None,
            reset_count: 0,
            remarks: None,
            created_at: now,
            updated_at: now,
        };

        harness.users.lock().unwrap().extend([admin_user, normal_user]);

        harness.server_groups.lock().unwrap().push(ServerGroupDto {
            id: 1,
            name: "Default VIP".into(),
            users_count: 2,
            server_count: 0,
            created_at: now,
            updated_at: now,
        });

        let mut prices = BTreeMap::new();
        prices.insert("month_price".to_string(), 1990);
        prices.insert("year_price".to_string(), 19900);
        harness.plans.lock().unwrap().push(Plan {
            id: 1,
            group_id: Some(1),
            transfer_enable: 50 * 1_073_741_824,
            name: "Starter Plan".into(),
            prices: Json(prices),
            sell: true,
            speed_limit: Some(100),
            device_limit: Some(3),
            show: true,
            sort: Some(1),
            renew: true,
            content: Some("Starter features".into()),
            tags: Json(vec!["popular".into()]),
            reset_traffic_method: Some(0),
            capacity_limit: None,
            created_at: now,
            updated_at: now,
        });

        harness.tickets.lock().unwrap().push(Ticket {
            id: 42,
            user_id: 2,
            subject: "Cannot connect to HK node".into(),
            level: 1,
            status: 0,
            reply_status: 0,
            last_reply_user_id: Some(2),
            created_at: now,
            updated_at: now,
        });

        harness
    }

    fn alloc_id(&self) -> i64 {
        let mut g = self.next_id.lock().unwrap();
        *g += 1;
        *g
    }
}

impl SettingStore for InMemoryAdminHarness {
    fn load_from_cache(&self) -> BoxFuture<'_, AppResult<Option<HashMap<String, String>>>> {
        Box::pin(async { Ok(None) })
    }
    fn save_to_cache(&self, _raw: &HashMap<String, String>) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async { Ok(()) })
    }
    fn invalidate_cache(&self) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async { Ok(()) })
    }
    fn load_all_from_db(&self) -> BoxFuture<'_, AppResult<HashMap<String, Option<String>>>> {
        let map = self.settings.lock().unwrap().clone();
        Box::pin(async move { Ok(map) })
    }
    fn upsert_entries(&self, entries: &[(String, Option<String>)]) -> BoxFuture<'_, AppResult<()>> {
        let mut s = self.settings.lock().unwrap();
        for (k, v) in entries {
            s.insert(k.to_ascii_lowercase(), v.clone());
        }
        Box::pin(async { Ok(()) })
    }
    fn delete_entry(&self, name: &str) -> BoxFuture<'_, AppResult<()>> {
        self.settings
            .lock()
            .unwrap()
            .remove(&name.to_ascii_lowercase());
        Box::pin(async { Ok(()) })
    }
}

impl AuthRepository for InMemoryAdminHarness {
    fn find_user_by_id(&self, user_id: i64) -> BoxFuture<'_, AppResult<Option<AuthenticatedUser>>> {
        let found = self
            .users
            .lock()
            .unwrap()
            .iter()
            .find(|u| u.id == user_id)
            .map(|u| AuthenticatedUser {
                id: u.id,
                email: u.email.clone(),
                uuid: u.uuid,
                group_id: u.group_id,
                plan_id: u.plan_id,
                is_admin: u.is_admin,
                is_staff: u.is_staff,
                banned: u.banned,
                session_id: None,
            });
        Box::pin(async move { Ok(found) })
    }
    fn find_user_by_sanctum_hash(
        &self,
        _h: &str,
    ) -> BoxFuture<'_, AppResult<Option<AuthenticatedUser>>> {
        Box::pin(async { Ok(None) })
    }
    fn get_server_token(&self) -> BoxFuture<'_, AppResult<Option<String>>> {
        Box::pin(async { Ok(Some("node-token".into())) })
    }
    fn find_server(
        &self,
        _node_id_or_code: &str,
        _node_type: Option<ServerType>,
    ) -> BoxFuture<'_, AppResult<Option<Server>>> {
        Box::pin(async { Ok(None) })
    }
    fn find_machine(&self, _id: i64) -> BoxFuture<'_, AppResult<Option<ServerMachine>>> {
        Box::pin(async { Ok(None) })
    }
    fn find_machine_node(
        &self,
        _machine_id: i64,
        _node_id: i64,
    ) -> BoxFuture<'_, AppResult<Option<Server>>> {
        Box::pin(async { Ok(None) })
    }
    fn touch_machine_seen(&self, _id: i64) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

impl MailStore for InMemoryAdminHarness {
    fn get_custom_template(
        &self,
        name: &str,
    ) -> BoxFuture<'_, AppResult<Option<CustomMailTemplate>>> {
        let tpl = self.mail_templates.lock().unwrap().get(name).map(|t| {
            CustomMailTemplate {
                subject: t.subject.clone(),
                content: t.content.clone(),
            }
        });
        Box::pin(async move { Ok(tpl) })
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

impl MailTransport for InMemoryAdminHarness {
    fn send_html<'a>(
        &'a self,
        to_email: &'a str,
        subject: &'a str,
        html_body: &'a str,
    ) -> BoxFuture<'a, Result<(), String>> {
        if self.fail_emails.lock().unwrap().contains(to_email) {
            return Box::pin(async { Err("550 5.1.1 Mailbox unavailable".to_string()) });
        }
        self.sent_emails.lock().unwrap().push((
            to_email.to_string(),
            subject.to_string(),
            html_body.to_string(),
        ));
        Box::pin(async { Ok(()) })
    }
}

impl TelegramTransport for InMemoryAdminHarness {
    fn get_me<'a>(&'a self, _bot_token: &'a str) -> BoxFuture<'a, AppResult<TelegramBotInfo>> {
        Box::pin(async {
            Ok(TelegramBotInfo {
                id: 777000,
                username: "xboard_rust_bot".into(),
                first_name: Some("XBoardRust".into()),
            })
        })
    }
    fn set_webhook<'a>(
        &'a self,
        _bot_token: &'a str,
        webhook_url: &'a str,
    ) -> BoxFuture<'a, AppResult<()>> {
        self.tg_webhook_urls
            .lock()
            .unwrap()
            .push(webhook_url.to_string());
        Box::pin(async { Ok(()) })
    }
    fn set_my_commands<'a>(
        &'a self,
        _bot_token: &'a str,
        _commands: &'a [TelegramBotCommand],
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async { Ok(()) })
    }
    fn send_message<'a>(
        &'a self,
        _bot_token: &'a str,
        chat_id: i64,
        text: &'a str,
        _parse_mode: Option<&'a str>,
    ) -> BoxFuture<'a, AppResult<()>> {
        self.tg_messages
            .lock()
            .unwrap()
            .push((chat_id, text.to_string()));
        Box::pin(async { Ok(()) })
    }
    fn approve_chat_join_request<'a>(
        &'a self,
        _bot_token: &'a str,
        _chat_id: i64,
        _user_id: i64,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async { Ok(()) })
    }
    fn decline_chat_join_request<'a>(
        &'a self,
        _bot_token: &'a str,
        _chat_id: i64,
        _user_id: i64,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

impl TelegramStore for InMemoryAdminHarness {
    fn find_user_by_telegram_id(&self, tg_id: i64) -> BoxFuture<'_, AppResult<Option<User>>> {
        let u = self
            .users
            .lock()
            .unwrap()
            .iter()
            .find(|u| u.telegram_id == Some(tg_id))
            .cloned();
        Box::pin(async move { Ok(u) })
    }
    fn find_user_by_token(&self, token: &str) -> BoxFuture<'_, AppResult<Option<User>>> {
        let u = self
            .users
            .lock()
            .unwrap()
            .iter()
            .find(|u| u.token == token)
            .cloned();
        Box::pin(async move { Ok(u) })
    }
    fn set_user_telegram_id(
        &self,
        user_id: i64,
        telegram_id: Option<i64>,
    ) -> BoxFuture<'_, AppResult<()>> {
        if let Some(u) = self
            .users
            .lock()
            .unwrap()
            .iter_mut()
            .find(|u| u.id == user_id)
        {
            u.telegram_id = telegram_id;
        }
        Box::pin(async { Ok(()) })
    }
    fn list_admin_telegram_ids(&self, include_staff: bool) -> BoxFuture<'_, AppResult<Vec<i64>>> {
        let ids: Vec<i64> = self
            .users
            .lock()
            .unwrap()
            .iter()
            .filter(|u| u.is_admin || (include_staff && u.is_staff))
            .filter_map(|u| u.telegram_id)
            .collect();
        Box::pin(async move { Ok(ids) })
    }
    fn find_plan_by_id(&self, plan_id: i64) -> BoxFuture<'_, AppResult<Option<Plan>>> {
        let p = self
            .plans
            .lock()
            .unwrap()
            .iter()
            .find(|p| p.id == plan_id)
            .cloned();
        Box::pin(async move { Ok(p) })
    }
    fn load_plugin_config(&self, code: &str) -> BoxFuture<'_, AppResult<Option<Value>>> {
        let c = self
            .plugins
            .lock()
            .unwrap()
            .get(code)
            .and_then(|p| p.config.as_ref().map(|j| j.0.clone()));
        Box::pin(async move { Ok(c) })
    }
}

impl StatisticalStore for InMemoryAdminHarness {
    fn load_dashboard_snapshot(
        &self,
        _now: DateTime<Utc>,
    ) -> BoxFuture<'_, AppResult<DashboardAggregateSnapshot>> {
        let snap = DashboardAggregateSnapshot {
            today_income: 19_900,
            yesterday_income: 15_000,
            current_month_income: 199_000,
            last_month_income: 150_000,
            current_month_commission_payout: 10_000,
            last_month_commission_payout: 8_000,
            ticket_pending_total: 1,
            commission_pending_total: 2,
            online_users: 2,
            online_devices: 3,
            total_users: 2,
            ..DashboardAggregateSnapshot::default()
        };
        Box::pin(async move { Ok(snap) })
    }
    fn list_daily_stats(
        &self,
        _start_at: Option<DateTime<Utc>>,
        _end_at: Option<DateTime<Utc>>,
    ) -> BoxFuture<'_, AppResult<Vec<Stat>>> {
        let now = Utc::now();
        let row = Stat {
            id: 1,
            record_at: now,
            record_type: "d".into(),
            order_count: 5,
            order_total: 19_900,
            commission_count: 2,
            commission_total: 2_000,
            paid_count: 4,
            paid_total: 15_920,
            register_count: 3,
            invite_count: 1,
            transfer_used_total: 5_000_000,
            created_at: now,
            updated_at: now,
        };
        Box::pin(async move { Ok(vec![row]) })
    }
    fn list_server_rank(
        &self,
        _start_at: DateTime<Utc>,
        _end_at: DateTime<Utc>,
        _limit: i64,
    ) -> BoxFuture<'_, AppResult<Vec<ServerRankItemDto>>> {
        Box::pin(async {
            Ok(vec![ServerRankItemDto {
                server_id: 1,
                server_name: "HK-VLESS-01".into(),
                server_type: "vless".into(),
                u: 1_073_741_824,
                d: 2_147_483_648,
                total: 3_221_225_472,
            }])
        })
    }
    fn paginate_stat_user(
        &self,
        user_id: i64,
        _page: i64,
        _page_size: i64,
    ) -> BoxFuture<'_, AppResult<(Vec<StatUser>, i64)>> {
        let now = Utc::now();
        let row = StatUser {
            id: 1,
            user_id,
            server_rate_bps: 10_000,
            u: 1000,
            d: 2000,
            record_type: "d".into(),
            record_at: now,
            created_at: now,
            updated_at: now,
        };
        Box::pin(async move { Ok((vec![row], 1)) })
    }
    fn list_user_consumption_rank(
        &self,
        _s: DateTime<Utc>,
        _e: DateTime<Utc>,
        _l: i64,
    ) -> BoxFuture<'_, AppResult<Vec<Value>>> {
        Box::pin(async { Ok(vec![json!({ "user_id": 2, "total": 5000 })]) })
    }
    fn list_invite_rank(
        &self,
        _s: DateTime<Utc>,
        _e: DateTime<Utc>,
        _l: i64,
    ) -> BoxFuture<'_, AppResult<Vec<Value>>> {
        Box::pin(async { Ok(vec![json!({ "user_id": 1, "count": 5 })]) })
    }
    fn load_traffic_rank(
        &self,
        _is_node: bool,
        _s: DateTime<Utc>,
        _e: DateTime<Utc>,
        _ps: DateTime<Utc>,
        _pe: DateTime<Utc>,
        _l: i64,
    ) -> BoxFuture<'_, AppResult<Vec<(i64, String, i64, i64)>>> {
        Box::pin(async { Ok(vec![(1, "HK-VLESS-01".into(), 3_000_000, 1_500_000)]) })
    }
    fn aggregate_daily_stat(
        &self,
        start_at: DateTime<Utc>,
        _end_at: DateTime<Utc>,
    ) -> BoxFuture<'_, AppResult<DailyStatAggregate>> {
        Box::pin(async move {
            Ok(DailyStatAggregate {
                record_at: start_at,
                ..DailyStatAggregate::default()
            })
        })
    }
    fn upsert_daily_stat(&self, _stat: &DailyStatAggregate) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

impl TrafficResetStore for InMemoryAdminHarness {
    fn find_user_and_plan(
        &self,
        user_id: i64,
    ) -> BoxFuture<'_, AppResult<Option<(User, Option<Plan>)>>> {
        let users = self.users.lock().unwrap();
        let plans = self.plans.lock().unwrap();
        let res = users.iter().find(|u| u.id == user_id).map(|u| {
            let p = u
                .plan_id
                .and_then(|pid| plans.iter().find(|p| p.id == pid).cloned());
            (u.clone(), p)
        });
        Box::pin(async move { Ok(res) })
    }
    fn list_due_users(
        &self,
        _now: DateTime<Utc>,
        _after: i64,
        _limit: i64,
    ) -> BoxFuture<'_, AppResult<Vec<(User, Option<Plan>)>>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn apply_reset_tx(
        &self,
        user_id: i64,
        now: DateTime<Utc>,
        next_reset_at: Option<DateTime<Utc>>,
        log: NewTrafficResetLog,
    ) -> BoxFuture<'_, AppResult<User>> {
        Box::pin(async move {
            let updated = {
                let mut users = self.users.lock().unwrap();
                let user = users
                    .iter_mut()
                    .find(|u| u.id == user_id)
                    .ok_or_else(|| AppError::NotFound("用户不存在".into()))?;
                user.u = log.new_upload;
                user.d = log.new_download;
                user.last_reset_at = Some(now);
                user.next_reset_at = next_reset_at;
                user.reset_count += 1;
                user.clone()
            };

            let log_id = self.alloc_id();
            self.reset_logs.lock().unwrap().push(TrafficResetLog {
                id: log_id,
                user_id: log.user_id,
                reset_type: log.reset_type,
                reset_time: log.reset_time,
                old_upload: log.old_upload,
                old_download: log.old_download,
                old_total: log.old_total,
                new_upload: log.new_upload,
                new_download: log.new_download,
                new_total: log.new_total,
                trigger_source: log.trigger_source,
                metadata: log.metadata.map(Json),
                created_at: now,
                updated_at: now,
            });
            Ok(updated)
        })
    }
    fn clear_user_cache(&self, _user_id: i64, _token: &str) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async { Ok(()) })
    }
    fn query_logs(
        &self,
        _filter: &TrafficResetLogFilter,
    ) -> BoxFuture<'_, AppResult<(Vec<TrafficResetLogRowWithEmail>, i64)>> {
        let logs = self.reset_logs.lock().unwrap().clone();
        let total = logs.len() as i64;
        let rows = logs
            .into_iter()
            .map(|log| TrafficResetLogRowWithEmail {
                log,
                user_email: "member@example.com".into(),
            })
            .collect();
        Box::pin(async move { Ok((rows, total)) })
    }
    fn count_stats_since(&self, _since: DateTime<Utc>) -> BoxFuture<'_, AppResult<TrafficResetStatsDto>> {
        let total = self.reset_logs.lock().unwrap().len() as i64;
        Box::pin(async move {
            Ok(TrafficResetStatsDto {
                total_resets: total,
                auto_resets: 0,
                manual_resets: total,
                cron_resets: 0,
            })
        })
    }
    fn list_user_history(
        &self,
        user_id: i64,
        _limit: i64,
    ) -> BoxFuture<'_, AppResult<Vec<TrafficResetLog>>> {
        let logs = self
            .reset_logs
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.user_id == user_id)
            .cloned()
            .collect();
        Box::pin(async move { Ok(logs) })
    }
}

impl AdminOpsStore for InMemoryAdminHarness {
    fn find_order_by_trade_no(&self, trade_no: &str) -> BoxFuture<'_, AppResult<Option<Order>>> {
        let found = self
            .orders
            .lock()
            .unwrap()
            .iter()
            .find(|o| o.trade_no == trade_no)
            .cloned();
        Box::pin(async move { Ok(found) })
    }
    fn find_user_by_email(&self, email: &str) -> BoxFuture<'_, AppResult<Option<User>>> {
        let found = self
            .users
            .lock()
            .unwrap()
            .iter()
            .find(|u| u.email.eq_ignore_ascii_case(email))
            .cloned();
        Box::pin(async move { Ok(found) })
    }
    fn find_user_by_id(&self, user_id: i64) -> BoxFuture<'_, AppResult<Option<User>>> {
        self.find_user_by_id_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let found = self
            .users
            .lock()
            .unwrap()
            .iter()
            .find(|u| u.id == user_id)
            .cloned();
        Box::pin(async move { Ok(found) })
    }
    fn find_users_by_ids(&self, user_ids: &[i64]) -> BoxFuture<'_, AppResult<HashMap<i64, User>>> {
        self.find_users_by_ids_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let set: HashSet<i64> = user_ids.iter().copied().collect();
        let found: HashMap<i64, User> = self
            .users
            .lock()
            .unwrap()
            .iter()
            .filter(|u| set.contains(&u.id))
            .map(|u| (u.id, u.clone()))
            .collect();
        Box::pin(async move { Ok(found) })
    }
    fn find_plan_by_id(&self, plan_id: i64) -> BoxFuture<'_, AppResult<Option<Plan>>> {
        let found = self
            .plans
            .lock()
            .unwrap()
            .iter()
            .find(|p| p.id == plan_id)
            .cloned();
        Box::pin(async move { Ok(found) })
    }
    fn has_incomplete_order(&self, user_id: i64) -> BoxFuture<'_, AppResult<bool>> {
        let has = self
            .orders
            .lock()
            .unwrap()
            .iter()
            .any(|o| o.user_id == user_id && matches!(o.status, Order::STATUS_PENDING | Order::STATUS_PROCESSING));
        Box::pin(async move { Ok(has) })
    }
    fn has_valid_paid_order(&self, _user_id: i64) -> BoxFuture<'_, AppResult<bool>> {
        Box::pin(async { Ok(false) })
    }
    fn insert_assigned_order(&self, spec: &NewAssignedOrder) -> BoxFuture<'_, AppResult<Order>> {
        let now = Utc::now();
        let order = Order {
            id: self.alloc_id(),
            invite_user_id: spec.invite_user_id,
            user_id: spec.user_id,
            plan_id: spec.plan_id,
            coupon_id: None,
            payment_id: None,
            order_type: spec.order_type,
            period: spec.period.clone(),
            trade_no: spec.trade_no.clone(),
            callback_no: None,
            manual_paid: false,
            total_amount: spec.total_amount,
            handling_amount: None,
            discount_amount: None,
            surplus_amount: None,
            surplus_credit: None,
            balance_amount: None,
            surplus_order_ids: None,
            status: Order::STATUS_PENDING,
            commission_status: 0,
            commission_balance: spec.commission_balance,
            actual_commission_balance: None,
            paid_at: None,
            created_at: now,
            updated_at: now,
        };
        self.orders.lock().unwrap().push(order.clone());
        Box::pin(async move { Ok(order) })
    }
    fn mark_order_processing_tx(
        &self,
        trade_no: &str,
        callback_no: Option<&str>,
        manual_paid: bool,
        paid_at: DateTime<Utc>,
    ) -> BoxFuture<'_, AppResult<Option<Order>>> {
        let cb = callback_no
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let mut orders = self.orders.lock().unwrap();
        let Some(idx) = orders.iter().position(|o| o.trade_no == trade_no) else {
            return Box::pin(async { Ok(None) });
        };
        let target_id = orders[idx].id;
        let target_pid = orders[idx].payment_id;
        if let Some(ref cb_no) = cb
            && orders.iter().any(|o| {
                o.id != target_id
                    && o.payment_id.is_some()
                    && o.payment_id == target_pid
                    && o.callback_no.as_deref() == Some(cb_no.as_str())
            })
        {
            return Box::pin(async {
                Err(AppError::business(409, 409, "Duplicate payment callback_no"))
            });
        }
        let o = &mut orders[idx];
        o.status = Order::STATUS_PROCESSING;
        o.callback_no = cb;
        o.manual_paid = manual_paid;
        o.paid_at = Some(paid_at);
        let updated = Some(o.clone());
        Box::pin(async move { Ok(updated) })
    }
    fn open_order_tx(
        &self,
        trade_no: &str,
        _now: DateTime<Utc>,
        _policy: xboard_core::services::admin_ops::AdminOrderOpenPolicy,
    ) -> BoxFuture<'_, AppResult<Option<(Order, User, Plan)>>> {
        let mut orders = self.orders.lock().unwrap();
        let Some(order) = orders.iter_mut().find(|o| o.trade_no == trade_no) else {
            return Box::pin(async { Ok(None) });
        };
        order.status = Order::STATUS_COMPLETED;
        let ord = order.clone();
        drop(orders);
        let user = self
            .users
            .lock()
            .unwrap()
            .iter()
            .find(|u| u.id == ord.user_id)
            .cloned()
            .unwrap();
        let plan = self
            .plans
            .lock()
            .unwrap()
            .iter()
            .find(|p| p.id == ord.plan_id)
            .cloned()
            .unwrap();
        Box::pin(async move { Ok(Some((ord, user, plan))) })
    }
    fn cancel_order_tx(&self, trade_no: &str) -> BoxFuture<'_, AppResult<bool>> {
        let mut orders = self.orders.lock().unwrap();
        let ok = if let Some(o) = orders.iter_mut().find(|o| o.trade_no == trade_no) {
            o.status = Order::STATUS_CANCELLED;
            true
        } else {
            false
        };
        Box::pin(async move { Ok(ok) })
    }
    fn list_open_or_pending_orders(&self, _limit: i64) -> BoxFuture<'_, AppResult<Vec<Order>>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn list_actionable_orders(
        &self,
        pending_cutoff: DateTime<Utc>,
        limit: i64,
    ) -> BoxFuture<'_, AppResult<Vec<Order>>> {
        let list: Vec<Order> = self
            .orders
            .lock()
            .unwrap()
            .iter()
            .filter(|o| {
                o.status == Order::STATUS_PROCESSING
                    || (o.status == Order::STATUS_PENDING && o.created_at <= pending_cutoff)
            })
            .take(limit.max(0) as usize)
            .cloned()
            .collect();
        Box::pin(async move { Ok(list) })
    }
    fn promote_due_commissions(&self, _cutoff: DateTime<Utc>) -> BoxFuture<'_, AppResult<u64>> {
        Box::pin(async { Ok(0) })
    }
    fn list_issuing_commission_orders(&self, limit: i64) -> BoxFuture<'_, AppResult<Vec<Order>>> {
        let list: Vec<Order> = self
            .orders
            .lock()
            .unwrap()
            .iter()
            .filter(|o| o.commission_status == 1 && o.commission_balance > 0)
            .take(limit.max(0) as usize)
            .cloned()
            .collect();
        Box::pin(async move { Ok(list) })
    }
    fn settle_single_order_commission_tx(
        &self,
        order_id: i64,
        payouts: &[CommissionPayoutEntry],
        _credit_to_balance: bool,
    ) -> BoxFuture<'_, AppResult<i64>> {
        let total: i64 = payouts.iter().map(|p| p.amount_cents).sum();
        self.commission_payouts
            .lock()
            .unwrap()
            .push((order_id, payouts.to_vec()));
        if let Some(o) = self
            .orders
            .lock()
            .unwrap()
            .iter_mut()
            .find(|o| o.id == order_id)
        {
            o.commission_status = 2;
        }
        Box::pin(async move { Ok(total) })
    }
    fn find_ticket(&self, ticket_id: i64) -> BoxFuture<'_, AppResult<Option<Ticket>>> {
        let t = self
            .tickets
            .lock()
            .unwrap()
            .iter()
            .find(|t| t.id == ticket_id)
            .cloned();
        Box::pin(async move { Ok(t) })
    }
    fn add_ticket_reply_tx(
        &self,
        ticket_id: i64,
        replier_user_id: i64,
        message: &str,
        is_admin_reply: bool,
    ) -> BoxFuture<'_, AppResult<(Ticket, TicketMessage)>> {
        let msg_text = message.to_string();
        Box::pin(async move {
            let now = Utc::now();
            let t_clone = {
                let mut tickets = self.tickets.lock().unwrap();
                let ticket = tickets
                    .iter_mut()
                    .find(|t| t.id == ticket_id)
                    .ok_or_else(|| AppError::NotFound("工单不存在".into()))?;
                ticket.reply_status = if is_admin_reply { 1 } else { 0 };
                ticket.last_reply_user_id = Some(replier_user_id);
                ticket.clone()
            };

            let msg = TicketMessage {
                id: self.alloc_id(),
                user_id: replier_user_id,
                ticket_id,
                message: msg_text,
                created_at: now,
                updated_at: now,
            };
            self.ticket_messages.lock().unwrap().push(msg.clone());
            Ok((t_clone, msg))
        })
    }
    fn close_ticket_admin(&self, ticket_id: i64) -> BoxFuture<'_, AppResult<bool>> {
        let mut tickets = self.tickets.lock().unwrap();
        let ok = if let Some(t) = tickets.iter_mut().find(|t| t.id == ticket_id) {
            t.status = 1;
            true
        } else {
            false
        };
        Box::pin(async move { Ok(ok) })
    }
    fn close_stale_replied_tickets(&self, _cutoff: DateTime<Utc>) -> BoxFuture<'_, AppResult<u64>> {
        Box::pin(async { Ok(0) })
    }
    fn acquire_ticket_email_throttle(&self, _user_id: i64) -> BoxFuture<'_, AppResult<bool>> {
        Box::pin(async { Ok(true) })
    }
}

impl AdminStore for InMemoryAdminHarness {
    fn load_subscribe_templates(&self) -> BoxFuture<'_, AppResult<HashMap<String, String>>> {
        let m = self.subscribe_templates.lock().unwrap().clone();
        Box::pin(async move { Ok(m) })
    }
    fn upsert_subscribe_template(&self, name: &str, content: &str) -> BoxFuture<'_, AppResult<()>> {
        self.subscribe_templates
            .lock()
            .unwrap()
            .insert(name.to_string(), content.to_string());
        Box::pin(async { Ok(()) })
    }
    fn list_mail_templates(&self) -> BoxFuture<'_, AppResult<Vec<MailTemplate>>> {
        let list = self.mail_templates.lock().unwrap().values().cloned().collect();
        Box::pin(async move { Ok(list) })
    }
    fn get_mail_template(&self, name: &str) -> BoxFuture<'_, AppResult<Option<MailTemplate>>> {
        let found = self.mail_templates.lock().unwrap().get(name).cloned();
        Box::pin(async move { Ok(found) })
    }
    fn upsert_mail_template(
        &self,
        name: &str,
        subject: &str,
        content: &str,
    ) -> BoxFuture<'_, AppResult<()>> {
        let now = Utc::now();
        self.mail_templates.lock().unwrap().insert(
            name.to_string(),
            MailTemplate {
                id: self.alloc_id(),
                name: name.to_string(),
                subject: subject.to_string(),
                content: content.to_string(),
                created_at: now,
                updated_at: now,
            },
        );
        Box::pin(async { Ok(()) })
    }
    fn delete_mail_template(&self, name: &str) -> BoxFuture<'_, AppResult<()>> {
        self.mail_templates.lock().unwrap().remove(name);
        Box::pin(async { Ok(()) })
    }
    fn list_plugins(&self) -> BoxFuture<'_, AppResult<Vec<Plugin>>> {
        let list = self.plugins.lock().unwrap().values().cloned().collect();
        Box::pin(async move { Ok(list) })
    }
    fn find_plugin(&self, code: &str) -> BoxFuture<'_, AppResult<Option<Plugin>>> {
        let found = self.plugins.lock().unwrap().get(code).cloned();
        Box::pin(async move { Ok(found) })
    }
    fn upsert_plugin(
        &self,
        code: &str,
        name: &str,
        plugin_type: &str,
        version: &str,
        config: Value,
    ) -> BoxFuture<'_, AppResult<()>> {
        let now = Utc::now();
        self.plugins.lock().unwrap().insert(
            code.to_string(),
            Plugin {
                id: self.alloc_id(),
                code: code.to_string(),
                name: name.to_string(),
                plugin_type: plugin_type.to_string(),
                version: version.to_string(),
                is_enabled: false,
                config: Some(Json(config)),
                installed_at: Some(now),
                created_at: now,
                updated_at: now,
            },
        );
        Box::pin(async { Ok(()) })
    }
    fn set_plugin_enabled(&self, code: &str, enabled: bool) -> BoxFuture<'_, AppResult<bool>> {
        let ok = if let Some(p) = self.plugins.lock().unwrap().get_mut(code) {
            p.is_enabled = enabled;
            true
        } else {
            false
        };
        Box::pin(async move { Ok(ok) })
    }
    fn update_plugin_config(&self, code: &str, config: Value) -> BoxFuture<'_, AppResult<bool>> {
        let ok = if let Some(p) = self.plugins.lock().unwrap().get_mut(code) {
            p.config = Some(Json(config));
            true
        } else {
            false
        };
        Box::pin(async move { Ok(ok) })
    }
    fn delete_plugin(&self, code: &str) -> BoxFuture<'_, AppResult<bool>> {
        let ok = self.plugins.lock().unwrap().remove(code).is_some();
        Box::pin(async move { Ok(ok) })
    }
    fn insert_audit_log(&self, log: &NewAuditLog) -> BoxFuture<'_, AppResult<()>> {
        let now = Utc::now();
        let id = self.alloc_id();
        self.audit_logs.lock().unwrap().push(AuditLogItemDto {
            id,
            admin_id: log.admin_id,
            admin: Some(AuditLogAdminBrief {
                id: log.admin_id,
                email: "admin@example.com".into(),
            }),
            action: log.action.clone(),
            method: log.method.clone(),
            uri: log.uri.clone(),
            request_data: log.request_data.clone(),
            ip: log.ip.clone(),
            created_at: now,
            updated_at: now,
        });
        Box::pin(async { Ok(()) })
    }
    fn query_audit_logs(
        &self,
        _query: &AuditLogQuery,
    ) -> BoxFuture<'_, AppResult<(Vec<AuditLogItemDto>, i64)>> {
        let logs = self.audit_logs.lock().unwrap().clone();
        let total = logs.len() as i64;
        Box::pin(async move { Ok((logs, total)) })
    }
    fn list_server_groups(&self) -> BoxFuture<'_, AppResult<Vec<ServerGroupDto>>> {
        let list = self.server_groups.lock().unwrap().clone();
        Box::pin(async move { Ok(list) })
    }
    fn save_server_group(&self, req: &ServerGroupSaveRequest) -> BoxFuture<'_, AppResult<bool>> {
        let now = Utc::now();
        let mut groups = self.server_groups.lock().unwrap();
        if let Some(id) = req.id {
            if let Some(g) = groups.iter_mut().find(|g| g.id == id) {
                g.name = req.name.clone();
                g.updated_at = now;
            }
        } else {
            groups.push(ServerGroupDto {
                id: self.alloc_id(),
                name: req.name.clone(),
                users_count: 0,
                server_count: 0,
                created_at: now,
                updated_at: now,
            });
        }
        Box::pin(async { Ok(true) })
    }
    fn drop_server_group(&self, id: i64) -> BoxFuture<'_, AppResult<bool>> {
        let mut groups = self.server_groups.lock().unwrap();
        let before = groups.len();
        groups.retain(|g| g.id != id);
        let ok = groups.len() < before;
        Box::pin(async move { Ok(ok) })
    }
    fn list_server_routes(&self) -> BoxFuture<'_, AppResult<Vec<ServerRoute>>> {
        let list = self.server_routes.lock().unwrap().clone();
        Box::pin(async move { Ok(list) })
    }
    fn save_server_route(&self, req: &ServerRouteSaveRequest) -> BoxFuture<'_, AppResult<bool>> {
        let now = Utc::now();
        let mut routes = self.server_routes.lock().unwrap();
        routes.push(ServerRoute {
            id: req.id.unwrap_or_else(|| self.alloc_id()),
            remarks: req.remarks.clone(),
            matches: Json(req.matches.clone()),
            action: req.action.clone(),
            action_value: req.action_value.clone(),
            created_at: now,
            updated_at: now,
        });
        Box::pin(async { Ok(true) })
    }
    fn drop_server_route(&self, id: i64) -> BoxFuture<'_, AppResult<bool>> {
        self.server_routes.lock().unwrap().retain(|r| r.id != id);
        Box::pin(async { Ok(true) })
    }
    fn list_servers(&self) -> BoxFuture<'_, AppResult<Vec<Server>>> {
        let list = self.servers.lock().unwrap().clone();
        Box::pin(async move { Ok(list) })
    }
    fn save_server(&self, spec: &NormalizedServerSave) -> BoxFuture<'_, AppResult<bool>> {
        let now = Utc::now();
        let id = spec.id.unwrap_or_else(|| self.alloc_id());
        let srv = Server {
            id,
            server_type: spec.server_type.clone(),
            code: spec.code.clone(),
            parent_id: spec.parent_id,
            machine_id: spec.machine_id,
            group_ids: Json(spec.group_ids.clone()),
            route_ids: Json(spec.route_ids.clone()),
            name: spec.name.clone(),
            rate_bps: spec.rate_bps,
            rate_time_enable: spec.rate_time_enable,
            rate_time_ranges: spec.rate_time_ranges.clone().map(Json),
            transfer_enable: spec.transfer_enable,
            u: 0,
            d: 0,
            tags: Json(spec.tags.clone()),
            excludes: spec.excludes.clone().map(Json),
            ips: spec.ips.clone().map(Json),
            host: spec.host.clone(),
            port: spec.port.clone(),
            server_port: spec.server_port,
            protocol_settings: Json(spec.protocol_settings.clone()),
            custom_outbounds: spec.custom_outbounds.clone().map(Json),
            custom_routes: spec.custom_routes.clone().map(Json),
            cert_config: spec.cert_config.clone().map(Json),
            show: spec.show,
            enabled: Some(spec.enabled),
            sort: Some(1),
            config_version: 1,
            created_at: now,
            updated_at: now,
        };
        let mut servers = self.servers.lock().unwrap();
        servers.retain(|s| s.id != id);
        servers.push(srv);
        Box::pin(async { Ok(true) })
    }
    fn quick_update_server(
        &self,
        id: i64,
        show: Option<bool>,
        machine_id: Option<Option<i64>>,
        enabled: Option<bool>,
    ) -> BoxFuture<'_, AppResult<bool>> {
        if let Some(s) = self.servers.lock().unwrap().iter_mut().find(|s| s.id == id) {
            if let Some(v) = show {
                s.show = v;
            }
            if let Some(v) = machine_id {
                s.machine_id = v;
            }
            if let Some(v) = enabled {
                s.enabled = Some(v);
            }
        }
        Box::pin(async { Ok(true) })
    }
    fn drop_server(&self, id: i64) -> BoxFuture<'_, AppResult<bool>> {
        self.servers.lock().unwrap().retain(|s| s.id != id);
        Box::pin(async { Ok(true) })
    }
    fn copy_server(&self, id: i64) -> BoxFuture<'_, AppResult<bool>> {
        let mut servers = self.servers.lock().unwrap();
        if let Some(mut cloned) = servers.iter().find(|s| s.id == id).cloned() {
            cloned.id = self.alloc_id();
            cloned.show = false;
            servers.push(cloned);
        }
        Box::pin(async { Ok(true) })
    }
    fn sort_servers(&self, items: &[SortItem]) -> BoxFuture<'_, AppResult<bool>> {
        let mut servers = self.servers.lock().unwrap();
        for it in items {
            if let Some(s) = servers.iter_mut().find(|s| s.id == it.id) {
                s.sort = Some(it.order);
            }
        }
        Box::pin(async { Ok(true) })
    }
    fn batch_delete_servers(&self, ids: &[i64]) -> BoxFuture<'_, AppResult<bool>> {
        let set: HashSet<i64> = ids.iter().copied().collect();
        self.servers.lock().unwrap().retain(|s| !set.contains(&s.id));
        Box::pin(async { Ok(true) })
    }
    fn batch_update_servers(
        &self,
        ids: &[i64],
        show: Option<bool>,
        enabled: Option<bool>,
        _machine_id: Option<Option<i64>>,
    ) -> BoxFuture<'_, AppResult<bool>> {
        let set: HashSet<i64> = ids.iter().copied().collect();
        for s in self.servers.lock().unwrap().iter_mut() {
            if set.contains(&s.id) {
                if let Some(v) = show {
                    s.show = v;
                }
                if let Some(v) = enabled {
                    s.enabled = Some(v);
                }
            }
        }
        Box::pin(async { Ok(true) })
    }
    fn reset_server_traffic(&self, ids: &[i64]) -> BoxFuture<'_, AppResult<bool>> {
        let set: HashSet<i64> = ids.iter().copied().collect();
        for s in self.servers.lock().unwrap().iter_mut() {
            if set.contains(&s.id) {
                s.u = 0;
                s.d = 0;
            }
        }
        Box::pin(async { Ok(true) })
    }
    fn list_machines(&self) -> BoxFuture<'_, AppResult<Vec<ServerMachineDto>>> {
        let list = self
            .machines
            .lock()
            .unwrap()
            .iter()
            .map(|m| ServerMachineDto {
                id: m.id,
                name: m.name.clone(),
                notes: m.notes.clone(),
                is_active: m.is_active,
                last_seen_at: m.last_seen_at,
                load_status: m.load_status.as_ref().map(|j| j.0.clone()),
                servers_count: 0,
                created_at: m.created_at,
                updated_at: m.updated_at,
            })
            .collect();
        Box::pin(async move { Ok(list) })
    }
    fn find_machine(&self, id: i64) -> BoxFuture<'_, AppResult<Option<ServerMachine>>> {
        let m = self
            .machines
            .lock()
            .unwrap()
            .iter()
            .find(|m| m.id == id)
            .cloned();
        Box::pin(async move { Ok(m) })
    }
    fn save_machine(
        &self,
        req: &ServerMachineSaveRequest,
        new_token: Option<&str>,
    ) -> BoxFuture<'_, AppResult<ServerMachine>> {
        let now = Utc::now();
        let mut machines = self.machines.lock().unwrap();
        if let Some(id) = req.id
            && let Some(m) = machines.iter_mut().find(|m| m.id == id)
        {
            m.name = req.name.clone();
            m.notes = req.notes.clone();
            if let Some(a) = req.is_active {
                m.is_active = a;
            }
            let out = m.clone();
            return Box::pin(async move { Ok(out) });
        }
        let created = ServerMachine {
            id: self.alloc_id(),
            name: req.name.clone(),
            token: new_token.unwrap_or("tok").to_string(),
            notes: req.notes.clone(),
            is_active: req.is_active.unwrap_or(true),
            last_seen_at: None,
            load_status: None,
            created_at: now,
            updated_at: now,
        };
        machines.push(created.clone());
        Box::pin(async move { Ok(created) })
    }
    fn update_machine_token(&self, id: i64, token: &str) -> BoxFuture<'_, AppResult<bool>> {
        let mut machines = self.machines.lock().unwrap();
        let ok = if let Some(m) = machines.iter_mut().find(|m| m.id == id) {
            m.token = token.to_string();
            true
        } else {
            false
        };
        Box::pin(async move { Ok(ok) })
    }
    fn drop_machine(&self, id: i64) -> BoxFuture<'_, AppResult<bool>> {
        let mut machines = self.machines.lock().unwrap();
        let before = machines.len();
        machines.retain(|m| m.id != id);
        let ok = machines.len() < before;
        Box::pin(async move { Ok(ok) })
    }
    fn list_machine_nodes(
        &self,
        _machine_id: i64,
    ) -> BoxFuture<'_, AppResult<Vec<ServerMachineNodeDto>>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn list_machine_history(
        &self,
        _query: &MachineHistoryQuery,
    ) -> BoxFuture<'_, AppResult<Vec<MachineLoadHistoryItemDto>>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn list_plans(&self) -> BoxFuture<'_, AppResult<Vec<PlanWithStats>>> {
        let list = self
            .plans
            .lock()
            .unwrap()
            .iter()
            .map(|p| PlanWithStats {
                plan: p.clone(),
                group_name: Some("Default VIP".into()),
                users_count: 2,
                active_users_count: 2,
            })
            .collect();
        Box::pin(async move { Ok(list) })
    }
    fn find_plan(&self, id: i64) -> BoxFuture<'_, AppResult<Option<Plan>>> {
        let found = self
            .plans
            .lock()
            .unwrap()
            .iter()
            .find(|p| p.id == id)
            .cloned();
        Box::pin(async move { Ok(found) })
    }
    fn save_plan(&self, spec: &NormalizedPlanSave) -> BoxFuture<'_, AppResult<bool>> {
        let now = Utc::now();
        let id = spec.id.unwrap_or_else(|| self.alloc_id());
        let plan = Plan {
            id,
            group_id: spec.group_id,
            transfer_enable: spec.transfer_enable_bytes,
            name: spec.name.clone(),
            prices: Json(spec.prices_cents.clone()),
            sell: true,
            speed_limit: spec.speed_limit,
            device_limit: spec.device_limit,
            show: true,
            sort: Some(1),
            renew: true,
            content: spec.content.clone(),
            tags: Json(spec.tags.clone()),
            reset_traffic_method: spec.reset_traffic_method,
            capacity_limit: spec.capacity_limit,
            created_at: now,
            updated_at: now,
        };
        let mut plans = self.plans.lock().unwrap();
        plans.retain(|p| p.id != id);
        plans.push(plan);
        Box::pin(async { Ok(true) })
    }
    fn quick_update_plan(
        &self,
        id: i64,
        show: Option<bool>,
        renew: Option<bool>,
        sell: Option<bool>,
    ) -> BoxFuture<'_, AppResult<bool>> {
        if let Some(p) = self.plans.lock().unwrap().iter_mut().find(|p| p.id == id) {
            if let Some(v) = show {
                p.show = v;
            }
            if let Some(v) = renew {
                p.renew = v;
            }
            if let Some(v) = sell {
                p.sell = v;
            }
        }
        Box::pin(async { Ok(true) })
    }
    fn drop_plan(&self, id: i64) -> BoxFuture<'_, AppResult<bool>> {
        self.plans.lock().unwrap().retain(|p| p.id != id);
        Box::pin(async { Ok(true) })
    }
    fn sort_plans(&self, _ids: &[i64]) -> BoxFuture<'_, AppResult<bool>> {
        Box::pin(async { Ok(true) })
    }
    fn query_orders(
        &self,
        _query: &AdminOrderQuery,
    ) -> BoxFuture<'_, AppResult<(Vec<OrderWithPlan>, i64)>> {
        let orders = self.orders.lock().unwrap().clone();
        let total = orders.len() as i64;
        let list = orders
            .into_iter()
            .map(|order| OrderWithPlan {
                order,
                plan_name: Some("Starter Plan".into()),
            })
            .collect();
        Box::pin(async move { Ok((list, total)) })
    }
    fn find_order_detail(&self, id: i64) -> BoxFuture<'_, AppResult<Option<OrderDetailRecord>>> {
        let found = self
            .orders
            .lock()
            .unwrap()
            .iter()
            .find(|o| o.id == id)
            .cloned()
            .map(|order| OrderDetailRecord {
                order,
                plan: self.plans.lock().unwrap().first().cloned(),
                user: self.users.lock().unwrap().get(1).cloned(),
                invite_user: self.users.lock().unwrap().first().cloned(),
                surplus_orders: Vec::new(),
            });
        Box::pin(async move { Ok(found) })
    }
    fn update_order_commission_status(
        &self,
        trade_no: &str,
        commission_status: i16,
    ) -> BoxFuture<'_, AppResult<bool>> {
        let mut orders = self.orders.lock().unwrap();
        let ok = if let Some(o) = orders.iter_mut().find(|o| o.trade_no == trade_no) {
            o.commission_status = commission_status;
            true
        } else {
            false
        };
        Box::pin(async move { Ok(ok) })
    }
    fn query_users(
        &self,
        _query: &AdminUserQuery,
    ) -> BoxFuture<'_, AppResult<(Vec<UserWithRelations>, i64)>> {
        let users = self.users.lock().unwrap().clone();
        let total = users.len() as i64;
        let rows = users
            .into_iter()
            .map(|user| UserWithRelations {
                user,
                plan_name: Some("Starter Plan".into()),
                group_name: Some("Default VIP".into()),
                invite_user_email: None,
            })
            .collect();
        Box::pin(async move { Ok((rows, total)) })
    }
    fn list_users_by_scope(
        &self,
        scope: BulkScope,
        req: &AdminUserBulkScopeRequest,
    ) -> BoxFuture<'_, AppResult<Vec<UserWithRelations>>> {
        let id_set: HashSet<i64> = req.user_ids.iter().copied().collect();
        let rows = self
            .users
            .lock()
            .unwrap()
            .iter()
            .filter(|u| match scope {
                BulkScope::Selected => id_set.contains(&u.id),
                BulkScope::Filtered | BulkScope::All => true,
            })
            .cloned()
            .map(|user| UserWithRelations {
                user,
                plan_name: Some("Starter Plan".into()),
                group_name: Some("Default VIP".into()),
                invite_user_email: None,
            })
            .collect();
        Box::pin(async move { Ok(rows) })
    }
    fn find_user_by_id(&self, id: i64) -> BoxFuture<'_, AppResult<Option<UserWithRelations>>> {
        let found = self
            .users
            .lock()
            .unwrap()
            .iter()
            .find(|u| u.id == id)
            .cloned()
            .map(|user| UserWithRelations {
                user,
                plan_name: Some("Starter Plan".into()),
                group_name: Some("Default VIP".into()),
                invite_user_email: None,
            });
        Box::pin(async move { Ok(found) })
    }
    fn find_user_by_email(&self, email: &str) -> BoxFuture<'_, AppResult<Option<User>>> {
        let found = self
            .users
            .lock()
            .unwrap()
            .iter()
            .find(|u| u.email.eq_ignore_ascii_case(email))
            .cloned();
        Box::pin(async move { Ok(found) })
    }
    fn update_user(
        &self,
        spec: &NormalizedUserUpdate,
        _revoke_sessions: bool,
    ) -> BoxFuture<'_, AppResult<bool>> {
        let mut users = self.users.lock().unwrap();
        let ok = if let Some(u) = users.iter_mut().find(|u| u.id == spec.id) {
            if let Some(bal) = spec.balance_cents {
                u.balance = bal;
            }
            if let Some(b) = spec.banned {
                u.banned = b;
            }
            true
        } else {
            false
        };
        Box::pin(async move { Ok(ok) })
    }
    fn create_generated_users(
        &self,
        specs: &[GeneratedUserSpec],
    ) -> BoxFuture<'_, AppResult<Vec<User>>> {
        let now = Utc::now();
        let mut created = Vec::new();
        let mut users = self.users.lock().unwrap();
        for s in specs {
            let u = User {
                id: self.alloc_id(),
                parent_id: None,
                invite_user_id: None,
                telegram_id: None,
                email: s.email.clone(),
                password: s.password_hash.clone(),
                password_algo: None,
                password_salt: None,
                balance: 0,
                discount: None,
                commission_type: 0,
                commission_rate: None,
                commission_balance: 0,
                commission_auto_check: false,
                t: None,
                u: 0,
                d: 0,
                transfer_enable: s.transfer_enable,
                banned: false,
                is_admin: false,
                is_staff: false,
                last_login_at: None,
                last_login_ip: None,
                uuid: s.uuid,
                group_id: s.group_id,
                plan_id: s.plan_id,
                speed_limit: s.speed_limit,
                device_limit: s.device_limit,
                online_count: 0,
                last_online_at: None,
                remind_expire: s.remind_expire,
                remind_traffic: s.remind_traffic,
                token: s.token.clone(),
                expired_at: s.expired_at,
                next_reset_at: None,
                last_reset_at: None,
                reset_count: 0,
                remarks: None,
                created_at: now,
                updated_at: now,
            };
            users.push(u.clone());
            created.push(u);
        }
        Box::pin(async move { Ok(created) })
    }
    fn ban_users_by_scope(
        &self,
        _scope: BulkScope,
        req: &AdminUserBulkScopeRequest,
    ) -> BoxFuture<'_, AppResult<Vec<i64>>> {
        let mut affected = Vec::new();
        for u in self.users.lock().unwrap().iter_mut() {
            if req.user_ids.contains(&u.id) {
                u.banned = true;
                affected.push(u.id);
            }
        }
        Box::pin(async move { Ok(affected) })
    }
    fn reset_user_secret(
        &self,
        id: i64,
        new_token: &str,
        new_uuid: Uuid,
    ) -> BoxFuture<'_, AppResult<bool>> {
        let mut users = self.users.lock().unwrap();
        let ok = if let Some(u) = users.iter_mut().find(|u| u.id == id) {
            u.token = new_token.to_string();
            u.uuid = new_uuid;
            true
        } else {
            false
        };
        Box::pin(async move { Ok(ok) })
    }
    fn set_user_invite(&self, id: i64, invite_user_id: Option<i64>) -> BoxFuture<'_, AppResult<bool>> {
        let mut users = self.users.lock().unwrap();
        let ok = if let Some(u) = users.iter_mut().find(|u| u.id == id) {
            u.invite_user_id = invite_user_id;
            true
        } else {
            false
        };
        Box::pin(async move { Ok(ok) })
    }
    fn destroy_user(&self, id: i64) -> BoxFuture<'_, AppResult<bool>> {
        let mut users = self.users.lock().unwrap();
        let before = users.len();
        users.retain(|u| u.id != id);
        let ok = users.len() < before;
        Box::pin(async move { Ok(ok) })
    }
    fn query_coupons(&self, _q: &AdminCouponQuery) -> BoxFuture<'_, AppResult<(Vec<Coupon>, i64)>> {
        let list = self.coupons.lock().unwrap().clone();
        let total = list.len() as i64;
        Box::pin(async move { Ok((list, total)) })
    }
    fn save_coupon(&self, id: Option<i64>, spec: &NewCouponSpec) -> BoxFuture<'_, AppResult<bool>> {
        let now = Utc::now();
        self.coupons.lock().unwrap().push(Coupon {
            id: id.unwrap_or_else(|| self.alloc_id()),
            code: spec.code.clone(),
            name: spec.name.clone(),
            coupon_type: spec.coupon_type,
            value: spec.value,
            show: spec.show,
            limit_use: spec.limit_use,
            limit_use_with_user: spec.limit_use_with_user,
            limit_plan_ids: spec.limit_plan_ids.clone().map(Json),
            limit_period: spec.limit_period.clone().map(Json),
            started_at: spec.started_at,
            ended_at: spec.ended_at,
            created_at: now,
            updated_at: now,
        });
        Box::pin(async { Ok(true) })
    }
    fn insert_coupons_batch(&self, specs: &[NewCouponSpec]) -> BoxFuture<'_, AppResult<()>> {
        let now = Utc::now();
        let mut list = self.coupons.lock().unwrap();
        for spec in specs {
            list.push(Coupon {
                id: self.alloc_id(),
                code: spec.code.clone(),
                name: spec.name.clone(),
                coupon_type: spec.coupon_type,
                value: spec.value,
                show: spec.show,
                limit_use: spec.limit_use,
                limit_use_with_user: spec.limit_use_with_user,
                limit_plan_ids: spec.limit_plan_ids.clone().map(Json),
                limit_period: spec.limit_period.clone().map(Json),
                started_at: spec.started_at,
                ended_at: spec.ended_at,
                created_at: now,
                updated_at: now,
            });
        }
        Box::pin(async { Ok(()) })
    }
    fn toggle_coupon_show(&self, id: i64) -> BoxFuture<'_, AppResult<bool>> {
        if let Some(c) = self.coupons.lock().unwrap().iter_mut().find(|c| c.id == id) {
            c.show = !c.show;
        }
        Box::pin(async { Ok(true) })
    }
    fn update_coupon_show(&self, id: i64, show: bool) -> BoxFuture<'_, AppResult<bool>> {
        if let Some(c) = self.coupons.lock().unwrap().iter_mut().find(|c| c.id == id) {
            c.show = show;
        }
        Box::pin(async { Ok(true) })
    }
    fn drop_coupon(&self, id: i64) -> BoxFuture<'_, AppResult<bool>> {
        self.coupons.lock().unwrap().retain(|c| c.id != id);
        Box::pin(async { Ok(true) })
    }
    fn query_gift_templates(
        &self,
        _q: &GiftCardTemplateQuery,
    ) -> BoxFuture<'_, AppResult<(Vec<GiftCardTemplateWithStats>, i64)>> {
        let list: Vec<_> = self
            .gift_templates
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .map(|template| GiftCardTemplateWithStats {
                template,
                codes_count: 0,
                used_count: 0,
            })
            .collect();
        let total = list.len() as i64;
        Box::pin(async move { Ok((list, total)) })
    }
    fn find_gift_template(&self, id: i64) -> BoxFuture<'_, AppResult<Option<GiftCardTemplate>>> {
        let found = self
            .gift_templates
            .lock()
            .unwrap()
            .iter()
            .find(|t| t.id == id)
            .cloned();
        Box::pin(async move { Ok(found) })
    }
    fn create_gift_template(
        &self,
        req: &GiftCardTemplateCreateRequest,
        admin_id: i64,
    ) -> BoxFuture<'_, AppResult<GiftCardTemplate>> {
        let now = Utc::now();
        let tpl = GiftCardTemplate {
            id: self.alloc_id(),
            name: req.name.clone(),
            description: req.description.clone(),
            card_type: req.card_type,
            status: req.status.unwrap_or(true),
            conditions: req.conditions.clone().map(Json),
            rewards: Json(req.rewards.clone()),
            limits: req.limits.clone().map(Json),
            special_config: req.special_config.clone().map(Json),
            icon: req.icon.clone(),
            background_image: req.background_image.clone(),
            theme_color: req
                .theme_color
                .clone()
                .unwrap_or_else(|| "#1890ff".to_string()),
            sort: req.sort.unwrap_or(0),
            admin_id,
            created_at: now,
            updated_at: now,
        };
        self.gift_templates.lock().unwrap().push(tpl.clone());
        Box::pin(async move { Ok(tpl) })
    }
    fn update_gift_template(
        &self,
        req: &GiftCardTemplateUpdateRequest,
    ) -> BoxFuture<'_, AppResult<GiftCardTemplate>> {
        let req_owned = req.clone();
        Box::pin(async move {
            let mut list = self.gift_templates.lock().unwrap();
            let tpl = list
                .iter_mut()
                .find(|t| t.id == req_owned.id)
                .ok_or_else(|| AppError::NotFound("模板不存在".into()))?;
            if let Some(ref name) = req_owned.name {
                tpl.name = name.clone();
            }
            Ok(tpl.clone())
        })
    }
    fn delete_gift_template(&self, id: i64) -> BoxFuture<'_, AppResult<bool>> {
        self.gift_templates.lock().unwrap().retain(|t| t.id != id);
        Box::pin(async { Ok(true) })
    }
    fn insert_gift_codes_batch(
        &self,
        codes: &[NewGiftCardCodeSpec],
    ) -> BoxFuture<'_, AppResult<Vec<GiftCardCode>>> {
        let now = Utc::now();
        let mut created = Vec::new();
        let mut store = self.gift_codes.lock().unwrap();
        for c in codes {
            let row = GiftCardCode {
                id: self.alloc_id(),
                template_id: c.template_id,
                code: c.code.clone(),
                batch_id: Some(c.batch_id.clone()),
                status: 0,
                user_id: None,
                used_at: None,
                expires_at: c.expires_at,
                actual_rewards: None,
                usage_count: 0,
                max_usage: c.max_usage,
                metadata: None,
                created_at: now,
                updated_at: now,
            };
            store.push(row.clone());
            created.push(row);
        }
        Box::pin(async move { Ok(created) })
    }
    fn query_gift_codes(
        &self,
        _q: &GiftCardCodeQuery,
    ) -> BoxFuture<'_, AppResult<(Vec<GiftCardCodeWithMeta>, i64)>> {
        let list: Vec<_> = self
            .gift_codes
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .map(|code| GiftCardCodeWithMeta {
                code,
                template_name: "Welcome Card".into(),
                user_email: None,
            })
            .collect();
        let total = list.len() as i64;
        Box::pin(async move { Ok((list, total)) })
    }
    fn list_gift_codes_by_batch(&self, batch_id: &str) -> BoxFuture<'_, AppResult<Vec<String>>> {
        let codes = self
            .gift_codes
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.batch_id.as_deref() == Some(batch_id))
            .map(|c| c.code.clone())
            .collect();
        Box::pin(async move { Ok(codes) })
    }
    fn find_gift_code(&self, id: i64) -> BoxFuture<'_, AppResult<Option<GiftCardCode>>> {
        let found = self
            .gift_codes
            .lock()
            .unwrap()
            .iter()
            .find(|c| c.id == id)
            .cloned();
        Box::pin(async move { Ok(found) })
    }
    fn update_gift_code(
        &self,
        req: &GiftCardUpdateCodeRequest,
    ) -> BoxFuture<'_, AppResult<GiftCardCode>> {
        let req_owned = req.clone();
        Box::pin(async move {
            let mut codes = self.gift_codes.lock().unwrap();
            let row = codes
                .iter_mut()
                .find(|c| c.id == req_owned.id)
                .ok_or_else(|| AppError::NotFound("兑换码不存在".into()))?;
            if let Some(st) = req_owned.status {
                row.status = st;
            }
            Ok(row.clone())
        })
    }
    fn delete_gift_code(&self, id: i64) -> BoxFuture<'_, AppResult<bool>> {
        self.gift_codes.lock().unwrap().retain(|c| c.id != id);
        Box::pin(async { Ok(true) })
    }
    fn query_gift_usages(
        &self,
        _q: &GiftCardUsageQuery,
    ) -> BoxFuture<'_, AppResult<(Vec<GiftCardUsageWithMeta>, i64)>> {
        Box::pin(async { Ok((Vec::new(), 0)) })
    }
    fn gift_card_statistics(
        &self,
        _start_date: &str,
        _end_date: &str,
    ) -> BoxFuture<'_, AppResult<GiftCardStatisticsDto>> {
        let templates_count = self.gift_templates.lock().unwrap().len() as i64;
        let codes_count = self.gift_codes.lock().unwrap().len() as i64;
        Box::pin(async move {
            Ok(GiftCardStatisticsDto {
                total_stats: GiftCardTotalStatsDto {
                    templates_count,
                    active_templates_count: templates_count,
                    codes_count,
                    used_codes_count: 0,
                    usages_count: 0,
                },
                daily_usages: Vec::new(),
                type_stats: Vec::new(),
            })
        })
    }
    fn query_tickets(
        &self,
        _q: &AdminTicketQuery,
    ) -> BoxFuture<'_, AppResult<(Vec<TicketWithUser>, i64)>> {
        let list: Vec<_> = self
            .tickets
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .map(|ticket| TicketWithUser { ticket, user: None })
            .collect();
        let total = list.len() as i64;
        Box::pin(async move { Ok((list, total)) })
    }
    fn find_ticket_detail(&self, id: i64) -> BoxFuture<'_, AppResult<Option<TicketDetailRecord>>> {
        let found = self
            .tickets
            .lock()
            .unwrap()
            .iter()
            .find(|t| t.id == id)
            .cloned()
            .map(|ticket| {
                let messages = self
                    .ticket_messages
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|m| m.ticket_id == id)
                    .cloned()
                    .collect();
                TicketDetailRecord {
                    ticket,
                    user: None,
                    messages,
                }
            });
        Box::pin(async move { Ok(found) })
    }
    fn list_payments(&self) -> BoxFuture<'_, AppResult<Vec<Payment>>> {
        let list = self.payments.lock().unwrap().clone();
        Box::pin(async move { Ok(list) })
    }
    fn find_payment(&self, id: i64) -> BoxFuture<'_, AppResult<Option<Payment>>> {
        let found = self
            .payments
            .lock()
            .unwrap()
            .iter()
            .find(|p| p.id == id)
            .cloned();
        Box::pin(async move { Ok(found) })
    }
    fn save_payment(&self, spec: &NormalizedPaymentSave) -> BoxFuture<'_, AppResult<bool>> {
        let now = Utc::now();
        let id = spec.id.unwrap_or_else(|| self.alloc_id());
        let p = Payment {
            id,
            uuid: spec.uuid.clone(),
            payment: spec.payment.clone(),
            name: spec.name.clone(),
            icon: spec.icon.clone(),
            config: Json(spec.config.clone()),
            notify_domain: spec.notify_domain.clone(),
            handling_fee_fixed: spec.handling_fee_fixed,
            handling_fee_percent_bps: spec.handling_fee_percent_bps,
            enable: true,
            sort: Some(1),
            created_at: now,
            updated_at: now,
        };
        let mut payments = self.payments.lock().unwrap();
        payments.retain(|x| x.id != id);
        payments.push(p);
        Box::pin(async { Ok(true) })
    }
    fn toggle_payment(&self, id: i64) -> BoxFuture<'_, AppResult<bool>> {
        if let Some(p) = self.payments.lock().unwrap().iter_mut().find(|p| p.id == id) {
            p.enable = !p.enable;
        }
        Box::pin(async { Ok(true) })
    }
    fn drop_payment(&self, id: i64) -> BoxFuture<'_, AppResult<bool>> {
        self.payments.lock().unwrap().retain(|p| p.id != id);
        Box::pin(async { Ok(true) })
    }
    fn sort_payments(&self, _ids: &[i64]) -> BoxFuture<'_, AppResult<bool>> {
        Box::pin(async { Ok(true) })
    }
    fn list_notices(&self) -> BoxFuture<'_, AppResult<Vec<Notice>>> {
        let list = self.notices.lock().unwrap().clone();
        Box::pin(async move { Ok(list) })
    }
    fn save_notice(&self, req: &NoticeSaveRequest) -> BoxFuture<'_, AppResult<bool>> {
        let now = Utc::now();
        let id = req.id.unwrap_or_else(|| self.alloc_id());
        let n = Notice {
            id,
            sort: Some(1),
            title: req.title.clone(),
            content: req.content.clone(),
            show: req.show.unwrap_or(true),
            img_url: req.img_url.clone(),
            tags: Json(req.tags.clone()),
            created_at: now,
            updated_at: now,
        };
        let mut list = self.notices.lock().unwrap();
        list.retain(|x| x.id != id);
        list.push(n);
        Box::pin(async { Ok(true) })
    }
    fn toggle_notice_show(&self, id: i64) -> BoxFuture<'_, AppResult<bool>> {
        if let Some(n) = self.notices.lock().unwrap().iter_mut().find(|n| n.id == id) {
            n.show = !n.show;
        }
        Box::pin(async { Ok(true) })
    }
    fn drop_notice(&self, id: i64) -> BoxFuture<'_, AppResult<bool>> {
        self.notices.lock().unwrap().retain(|n| n.id != id);
        Box::pin(async { Ok(true) })
    }
    fn sort_notices(&self, _ids: &[i64]) -> BoxFuture<'_, AppResult<bool>> {
        Box::pin(async { Ok(true) })
    }
    fn list_knowledge(&self) -> BoxFuture<'_, AppResult<Vec<Knowledge>>> {
        let list = self.knowledge.lock().unwrap().clone();
        Box::pin(async move { Ok(list) })
    }
    fn find_knowledge(&self, id: i64) -> BoxFuture<'_, AppResult<Option<Knowledge>>> {
        let found = self
            .knowledge
            .lock()
            .unwrap()
            .iter()
            .find(|k| k.id == id)
            .cloned();
        Box::pin(async move { Ok(found) })
    }
    fn list_knowledge_categories(&self) -> BoxFuture<'_, AppResult<Vec<String>>> {
        let mut cats: Vec<String> = self
            .knowledge
            .lock()
            .unwrap()
            .iter()
            .map(|k| k.category.clone())
            .collect();
        cats.sort();
        cats.dedup();
        Box::pin(async move { Ok(cats) })
    }
    fn save_knowledge(&self, req: &KnowledgeSaveRequest) -> BoxFuture<'_, AppResult<bool>> {
        let now = Utc::now();
        let id = req.id.unwrap_or_else(|| self.alloc_id());
        let item = Knowledge {
            id,
            language: req.language.clone(),
            category: req.category.clone(),
            title: req.title.clone(),
            body: req.body.clone(),
            sort: Some(1),
            show: req.show.unwrap_or(true),
            created_at: now,
            updated_at: now,
        };
        let mut list = self.knowledge.lock().unwrap();
        list.retain(|x| x.id != id);
        list.push(item);
        Box::pin(async { Ok(true) })
    }
    fn toggle_knowledge_show(&self, id: i64) -> BoxFuture<'_, AppResult<bool>> {
        if let Some(k) = self.knowledge.lock().unwrap().iter_mut().find(|k| k.id == id) {
            k.show = !k.show;
        }
        Box::pin(async { Ok(true) })
    }
    fn drop_knowledge(&self, id: i64) -> BoxFuture<'_, AppResult<bool>> {
        self.knowledge.lock().unwrap().retain(|k| k.id != id);
        Box::pin(async { Ok(true) })
    }
    fn sort_knowledge(&self, _ids: &[i64]) -> BoxFuture<'_, AppResult<bool>> {
        Box::pin(async { Ok(true) })
    }
}

fn build_test_app() -> (Router, Arc<InMemoryAdminHarness>, String, String) {
    let harness = InMemoryAdminHarness::new_seeded();
    let settings = SettingService::with_store(harness.clone(), Duration::from_secs(1));
    let jwt = JwtManager::new("integration-test-jwt-secret-key-32b!", 3600).unwrap();
    let auth = AuthService::new(harness.clone(), jwt.clone());

    let admin_principal = {
        let u = harness.users.lock().unwrap()[0].clone();
        AuthenticatedUser {
            id: u.id,
            email: u.email,
            uuid: u.uuid,
            group_id: u.group_id,
            plan_id: u.plan_id,
            is_admin: true,
            is_staff: true,
            banned: false,
            session_id: None,
        }
    };
    let member_principal = {
        let u = harness.users.lock().unwrap()[1].clone();
        AuthenticatedUser {
            id: u.id,
            email: u.email,
            uuid: u.uuid,
            group_id: u.group_id,
            plan_id: u.plan_id,
            is_admin: false,
            is_staff: false,
            banned: false,
            session_id: None,
        }
    };
    let admin_jwt = jwt.sign_user(&admin_principal).unwrap();
    let member_jwt = jwt.sign_user(&member_principal).unwrap();

    let mail = MailService::new(harness.clone(), harness.clone());
    let traffic_reset = AdminTrafficResetService::new(harness.clone(), settings.clone());
    let admin_ops = AdminOpsService::new(
        harness.clone(),
        settings.clone(),
        mail.clone(),
        traffic_reset.clone(),
    );
    let telegram = TelegramService::new(
        harness.clone(),
        harness.clone(),
        settings.clone(),
        Some(Arc::new(admin_ops.clone())),
    );
    let node_registry = NodeRegistry::new();
    let stats = StatisticalService::new(harness.clone(), node_registry.clone());
    let metrics = Arc::new(JobMetricsRegistry::new());
    metrics.mark_scheduler_started();
    metrics.mark_workers_started();

    let admin = AdminService::new(
        harness.clone(),
        settings,
        mail,
        admin_ops,
        telegram.clone(),
        stats,
        traffic_reset,
        node_registry,
    )
    .with_metrics_provider(metrics);

    let state = AppState::from_auth_only(auth).with_admin_services(admin, telegram);
    let router = build_router(state);

    (router, harness, admin_jwt, member_jwt)
}

async fn send_json(
    app: &Router,
    method: Method,
    uri: &str,
    bearer: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(tok) = bearer {
        builder = builder.header("Authorization", format!("Bearer {tok}"));
    }
    let req = match body {
        Some(v) => builder
            .header("Content-Type", "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024).await.unwrap();
    let val = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
    (status, val)
}

#[tokio::test]
async fn secure_path_guard_auth_and_audit_log_redaction() {
    let (app, harness, admin_jwt, member_jwt) = build_test_app();

    // 1. Wrong secure_path returns 404 even with valid admin token (prevents probing)
    let (status, _) = send_json(
        &app,
        Method::GET,
        "/api/v2/wrong-path/config/fetch",
        Some(&admin_jwt),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 2. Correct secure_path with non-admin token returns 403
    let (status, _) = send_json(
        &app,
        Method::GET,
        "/api/v2/secret-admin-x9/config/fetch",
        Some(&member_jwt),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 3. Correct secure_path + admin POST config/save records sanitized audit log
    let (status, body) = send_json(
        &app,
        Method::POST,
        "/api/v2/secret-admin-x9/config/save",
        Some(&admin_jwt),
        Some(json!({
            "app_name": "UpdatedPanel",
            "telegram_bot_token": "super-secret-bot-token",
            "email_password": "smtp-secret-password"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["data"], true);

    let logs = harness.audit_logs.lock().unwrap().clone();
    assert_eq!(logs.len(), 1);
    let req_data = logs[0].request_data.as_ref().expect("audit payload");
    assert_eq!(req_data["app_name"], "UpdatedPanel");
    assert!(req_data.get("telegram_bot_token").is_none());
    assert!(req_data.get("email_password").is_none());

    // 4. Query audit log via GET and POST
    let (st_get, body_get) = send_json(
        &app,
        Method::GET,
        "/api/v2/secret-admin-x9/system/getAuditLog",
        Some(&admin_jwt),
        None,
    )
    .await;
    assert_eq!(st_get, StatusCode::OK);
    assert_eq!(body_get["data"]["total"], 1);

    let (st_sys, body_sys) = send_json(
        &app,
        Method::GET,
        "/api/v2/secret-admin-x9/system/getSystemStatus",
        Some(&admin_jwt),
        None,
    )
    .await;
    assert_eq!(st_sys, StatusCode::OK);
    assert_eq!(body_sys["data"]["schedule"], true);
    assert_eq!(body_sys["data"]["horizon"], true);
}

#[tokio::test]
async fn admin_full_crud_workflows_servers_commerce_users_stats_and_exports() {
    let (app, _harness, admin_jwt, _) = build_test_app();
    let base = "/api/v2/secret-admin-x9";

    // --- Server Group, Route, Node, ECH Key, Machine ---
    let (st, _) = send_json(
        &app,
        Method::POST,
        &format!("{base}/server/group/save"),
        Some(&admin_jwt),
        Some(json!({ "name": "HK Premium" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _) = send_json(
        &app,
        Method::POST,
        &format!("{base}/server/route/save"),
        Some(&admin_jwt),
        Some(json!({
            "remarks": "Block Ads",
            "match": ["geosite:category-ads-all"],
            "action": "block"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _) = send_json(
        &app,
        Method::POST,
        &format!("{base}/server/manage/save"),
        Some(&admin_jwt),
        Some(json!({
            "type": "vless",
            "name": "HK-01",
            "host": "hk1.example.com",
            "port": "443",
            "server_port": 443,
            "rate": "1.5",
            "group_ids": [1],
            "show": 1
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, nodes) = send_json(
        &app,
        Method::GET,
        &format!("{base}/server/manage/getNodes"),
        Some(&admin_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(nodes["data"].as_array().unwrap().len(), 1);
    assert_eq!(nodes["data"][0]["rate_bps"], 15_000);

    let (st, ech) = send_json(
        &app,
        Method::GET,
        &format!("{base}/server/manage/generateEchKey?public_name=cdn.example.com"),
        Some(&admin_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        ech["data"]["config"]
            .as_str()
            .unwrap()
            .contains("BEGIN ECH CONFIGS")
    );
    assert!(
        ech["data"]["key"]
            .as_str()
            .unwrap()
            .contains("BEGIN ECH KEYS")
    );

    let (st, created_machine) = send_json(
        &app,
        Method::POST,
        &format!("{base}/server/machine/save"),
        Some(&admin_jwt),
        Some(json!({ "name": "Tokyo-Baremetal" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        created_machine["data"]["install_command"]
            .as_str()
            .unwrap()
            .contains("--mode machine")
    );

    // --- Plan, Order Assign -> Paid -> Detail ---
    let (st, _) = send_json(
        &app,
        Method::POST,
        &format!("{base}/plan/save"),
        Some(&admin_jwt),
        Some(json!({
            "name": "Pro Plan",
            "transfer_enable": 200,
            "prices": { "month_price": "9.9", "quarter_price": "27.50" },
            "group_id": 1
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Regression: `plan/save` normalizes yuan decimal strings into exact integer cents under canonical keys (`monthly`, `quarterly`).
    let (st, plans_after) = send_json(
        &app,
        Method::GET,
        &format!("{base}/plan/fetch"),
        Some(&admin_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let pro_plan = plans_after["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Pro Plan")
        .expect("Pro Plan must exist in plan/fetch");
    assert_eq!(pro_plan["prices"]["monthly"], 990);
    assert_eq!(pro_plan["prices"]["quarterly"], 2750);

    // Regression: `ticket/fetch?id=...` MUST NOT double-wrap `ApiEnvelope` (detail sits directly under top-level `data`).
    let (st, ticket_detail) = send_json(
        &app,
        Method::GET,
        &format!("{base}/ticket/fetch?id=42"),
        Some(&admin_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ticket_detail["status"], "success");
    assert_eq!(ticket_detail["data"]["id"], 42);
    assert_eq!(ticket_detail["data"]["status"], 0);
    assert!(
        ticket_detail["data"]["messages"].is_array(),
        "ticket/fetch?id=42 must return messages directly under top-level data without double envelope"
    );

    let (st, assigned) = send_json(
        &app,
        Method::POST,
        &format!("{base}/order/assign"),
        Some(&admin_jwt),
        Some(json!({
            "email": "member@example.com",
            "plan_id": 1,
            "period": "month_price",
            "total_amount": 1990
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let trade_no = assigned["data"].as_str().unwrap().to_string();

    let (st, _) = send_json(
        &app,
        Method::POST,
        &format!("{base}/order/paid"),
        Some(&admin_jwt),
        Some(json!({ "trade_no": trade_no })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // --- Coupon Batch CSV & Gift Card Template + Batch Codes + TXT Export ---
    let (st, csv_val) = send_json(
        &app,
        Method::POST,
        &format!("{base}/coupon/generate"),
        Some(&admin_jwt),
        Some(json!({
            "name": "Launch20",
            "type": 2,
            "value": 20,
            "started_at": 1700000000,
            "ended_at": 2000000000,
            "generate_count": 3
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(csv_val.as_str().unwrap().lines().count() >= 4);

    let (st, tpl_resp) = send_json(
        &app,
        Method::POST,
        &format!("{base}/gift-card/create-template"),
        Some(&admin_jwt),
        Some(json!({
            "name": "Balance 100",
            "type": 1,
            "rewards": { "balance": 10000 }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let template_id = tpl_resp["data"]["id"].as_i64().unwrap();

    let (st, batch_resp) = send_json(
        &app,
        Method::POST,
        &format!("{base}/gift-card/generate-codes"),
        Some(&admin_jwt),
        Some(json!({
            "template_id": template_id,
            "count": 5,
            "prefix": "VIP"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let batch_id = batch_resp["data"]["batch_id"].as_str().unwrap();

    let (st, txt_export) = send_json(
        &app,
        Method::GET,
        &format!("{base}/gift-card/export-codes?batch_id={batch_id}"),
        Some(&admin_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(txt_export.as_str().unwrap().lines().count(), 5);

    // --- Payment, Notice, Knowledge, User CSV Dump, Stats, Traffic Reset ---
    let (st, _) = send_json(
        &app,
        Method::POST,
        &format!("{base}/payment/save"),
        Some(&admin_jwt),
        Some(json!({
            "name": "EPay Main",
            "payment": "EPay",
            "config": { "url": "https://pay.example.com", "pid": "1001", "key": "secret" },
            "handling_fee_percent": "2.5"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, pay_list) = send_json(
        &app,
        Method::GET,
        &format!("{base}/payment/fetch"),
        Some(&admin_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        pay_list["data"][0]["notify_url"]
            .as_str()
            .unwrap()
            .contains("/api/v1/guest/payment/notify/EPay/")
    );

    let (st, dump_csv) = send_json(
        &app,
        Method::POST,
        &format!("{base}/user/dumpCSV"),
        Some(&admin_jwt),
        Some(json!({ "scope": "all" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(dump_csv.as_str().unwrap().contains("member@example.com"));

    // Invite cycle guard rejects setting admin (1) inviter to member (2) whose inviter is admin (1)
    let (st, _) = send_json(
        &app,
        Method::POST,
        &format!("{base}/user/setInviteUser"),
        Some(&admin_jwt),
        Some(json!({ "id": 1, "invite_user_id": 2 })),
    )
    .await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    let (st, stats_resp) = send_json(
        &app,
        Method::GET,
        &format!("{base}/stat/getStats"),
        Some(&admin_jwt),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(stats_resp["data"]["onlineUsers"], 2);

    let (st, reset_resp) = send_json(
        &app,
        Method::POST,
        &format!("{base}/traffic-reset/reset-user"),
        Some(&admin_jwt),
        Some(json!({ "user_id": 2, "reason": "Manual QA reset" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reset_resp["data"]["user_id"], 2);

    let (st, _) = send_json(
        &app,
        Method::POST,
        &format!("{base}/notice/save"),
        Some(&admin_jwt),
        Some(json!({ "title": "Maintenance", "content": "Tonight 02:00 UTC" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _) = send_json(
        &app,
        Method::POST,
        &format!("{base}/knowledge/save"),
        Some(&admin_jwt),
        Some(json!({
            "language": "zh-CN",
            "category": "Getting Started",
            "title": "Clash Meta Setup",
            "body": "Import subscription URL"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn telegram_webhook_commands_and_admin_ticket_reply_e2e() {
    let (app, harness, _, _) = build_test_app();
    let valid_token = hex::encode(Md5::digest(TEST_BOT_TOKEN.as_bytes()));

    // 1. Invalid access_token returns 401
    let (st, _) = send_json(
        &app,
        Method::POST,
        "/api/v1/guest/telegram/webhook?access_token=bad",
        None,
        Some(json!({ "update_id": 1 })),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // 2. /bind command binds Telegram chat 88002 to member@example.com
    let (st, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/guest/telegram/webhook?access_token={valid_token}"),
        None,
        Some(json!({
            "update_id": 2,
            "message": {
                "message_id": 10,
                "chat": { "id": 88002, "type": "private" },
                "text": "/bind https://sub.example.com/api/v1/client/subscribe?token=member_sub_token_002"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(harness.users.lock().unwrap()[1].telegram_id, Some(88002));

    // 3. /traffic returns usage summary to chat 88002
    let (st, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/guest/telegram/webhook?access_token={valid_token}"),
        None,
        Some(json!({
            "update_id": 3,
            "message": {
                "message_id": 11,
                "chat": { "id": 88002, "type": "private" },
                "text": "/traffic@xboard_rust_bot"
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        harness
            .tg_messages
            .lock()
            .unwrap()
            .iter()
            .any(|(chat, txt)| *chat == 88002 && txt.contains("50.00"))
    );

    // 4. Admin replying to ticket notification message posts ticket reply #42
    let (st, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/guest/telegram/webhook?access_token={valid_token}"),
        None,
        Some(json!({
            "update_id": 4,
            "message": {
                "message_id": 12,
                "chat": { "id": 90001, "type": "private" },
                "text": "HK node has been restarted, please retry.",
                "reply_to_message": {
                    "message_id": 9,
                    "text": "📮工单提醒 #42\n主题: Cannot connect to HK node"
                }
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        harness
            .ticket_messages
            .lock()
            .unwrap()
            .iter()
            .any(|m| m.ticket_id == 42 && m.message.contains("HK node has been restarted"))
    );

    // 5. H6: Non-admin member (chat 88002, user #2) attempting to forge a reply to "📮工单提醒 #42" MUST NOT post a ticket reply!
    let before_count = harness.ticket_messages.lock().unwrap().len();
    let (st_non_admin, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/guest/telegram/webhook?access_token={valid_token}"),
        None,
        Some(json!({
            "update_id": 5,
            "message": {
                "message_id": 13,
                "chat": { "id": 88002, "type": "private" },
                "from": { "id": 88002, "is_bot": false },
                "text": "I am a regular user trying to spoof an admin ticket reply!",
                "reply_to_message": {
                    "message_id": 9,
                    "text": "📮工单提醒 #42\n主题: Cannot connect to HK node"
                }
            }
        })),
    )
    .await;
    assert_eq!(st_non_admin, StatusCode::OK);
    assert_eq!(
        harness.ticket_messages.lock().unwrap().len(),
        before_count,
        "Non-admin Telegram user must never be able to reply to admin ticket notifications"
    );

    // 6. M9: Duplicate update_id (4) is deduplicated and does not post a second admin reply
    let (st_dup, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/guest/telegram/webhook?access_token={valid_token}"),
        None,
        Some(json!({
            "update_id": 4,
            "message": {
                "message_id": 12,
                "chat": { "id": 90001, "type": "private" },
                "text": "Duplicate replay message",
                "reply_to_message": {
                    "message_id": 9,
                    "text": "📮工单提醒 #42\n主题: Cannot connect to HK node"
                }
            }
        })),
    )
    .await;
    assert_eq!(st_dup, StatusCode::OK);
    assert_eq!(harness.ticket_messages.lock().unwrap().len(), before_count);

    // 7. M9: When telegram_webhook_secret is configured, missing/wrong X-Telegram-Bot-Api-Secret-Token returns 401
    let (app_with_secret, harness_sec, _, _) = build_test_app();
    harness_sec
        .settings
        .lock()
        .unwrap()
        .insert("telegram_webhook_secret".into(), Some("tg_sec_hdr_999".into()));
    let (st_missing_hdr, _) = send_json(
        &app_with_secret,
        Method::POST,
        &format!("/api/v1/guest/telegram/webhook?access_token={valid_token}"),
        None,
        Some(json!({"update_id": 99})),
    )
    .await;
    assert_eq!(st_missing_hdr, StatusCode::UNAUTHORIZED);
}

#[test]
fn openapi_3_0_3_spec_contains_all_domains_and_valid_refs() {
    let spec = build_openapi_3_0_json();
    assert_eq!(spec["openapi"], "3.0.3");
    assert!(
        spec["info"]["license"].get("identifier").is_none(),
        "OpenAPI 3.0.3 License Object must not contain OpenAPI 3.1 'identifier'"
    );
    assert!(
        spec["components"]["securitySchemes"]["bearer_auth"].is_object(),
        "bearer_auth security scheme must exist"
    );

    let paths = spec["paths"].as_object().expect("paths object");
    assert!(
        paths.len() >= 140,
        "expected >= 140 documented paths (guest + passport + user + all V2 admin), got {}",
        paths.len()
    );
    assert!(paths.contains_key("/api/v1/health"));
    assert!(paths.contains_key("/api/v1/guest/telegram/webhook"));
    assert!(paths.contains_key("/api/v2/{secure_path}/config/fetch"));
    assert!(paths.contains_key("/api/v2/{secure_path}/stat/getStats"));
    assert!(paths.contains_key("/api/v2/{secure_path}/server/manage/generateEchKey"));
    assert!(paths.contains_key("/api/v2/{secure_path}/gift-card/generate-codes"));
    assert!(paths.contains_key("/api/v2/{secure_path}/traffic-reset/user/{userId}/history"));
    assert!(paths.contains_key("/api/v2/{secure_path}/system/redisCache"));

    let schemas = spec["components"]["schemas"]
        .as_object()
        .expect("components.schemas");

    // Recursively verify zero OpenAPI 3.1 type arrays and every $ref resolves cleanly
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Kind {
        NonSchema,
        SchemaMap,
        Schema,
    }
    fn assert_strict_3_0(val: &Value, kind: Kind, schemas: &serde_json::Map<String, Value>) {
        match val {
            Value::Array(arr) => {
                for v in arr {
                    assert_strict_3_0(v, kind, schemas);
                }
            }
            Value::Object(map) => {
                if kind == Kind::Schema
                    && let Some(t) = map.get("type")
                {
                    assert!(
                        t.is_string(),
                        "OpenAPI 3.0.3 forbids array 'type' syntax: {t}"
                    );
                    assert_ne!(
                        t.as_str(),
                        Some("null"),
                        "OpenAPI 3.0.3 forbids type: null"
                    );
                }
                if let Some(Value::String(ref_str)) = map.get("$ref")
                    && let Some(name) = ref_str.strip_prefix("#/components/schemas/")
                {
                    assert!(
                        schemas.contains_key(name),
                        "Dangling schema $ref: {ref_str}"
                    );
                }
                for (k, v) in map {
                    let child_kind = match kind {
                        Kind::SchemaMap => Kind::Schema,
                        _ => match k.as_str() {
                            "schemas" | "properties" => Kind::SchemaMap,
                            "schema" | "items" | "allOf" | "oneOf" | "anyOf" | "not" => {
                                Kind::Schema
                            }
                            "additionalProperties" if v.is_object() => Kind::Schema,
                            _ => Kind::NonSchema,
                        },
                    };
                    assert_strict_3_0(v, child_kind, schemas);
                }
            }
            _ => {}
        }
    }
    assert_strict_3_0(&spec, Kind::NonSchema, schemas);
}

#[tokio::test]
async fn performance_reliability_batching_and_mail_counting_regressions() {
    let harness = InMemoryAdminHarness::new_seeded();
    let now = Utc::now();

    // 1. Seed 3-level invite chain: L3(id=300) <- L2(id=200) <- L1(id=100)
    //    plus a cyclic pair (id=401 <-> id=402) to verify cycle termination
    {
        let template = harness.users.lock().unwrap()[1].clone();
        let make_inviter = |id: i64, email: &str, invite_user_id: Option<i64>| {
            let mut u = template.clone();
            u.id = id;
            u.email = email.into();
            u.invite_user_id = invite_user_id;
            u.uuid = Uuid::new_v4();
            u.token = format!("tok_{id}");
            u
        };
        harness.users.lock().unwrap().extend([
            make_inviter(300, "l3@example.com", None),
            make_inviter(200, "l2@example.com", Some(300)),
            make_inviter(100, "l1@example.com", Some(200)),
            make_inviter(401, "cyc1@example.com", Some(402)),
            make_inviter(402, "cyc2@example.com", Some(401)),
        ]);

        let mut s = harness.settings.lock().unwrap();
        s.insert("commission_distribution_enable".into(), Some("1".into()));
        s.insert("commission_distribution_l1".into(), Some("50".into()));
        s.insert("commission_distribution_l2".into(), Some("30".into()));
        s.insert("commission_distribution_l3".into(), Some("20".into()));
    }

    // 2. Seed 3 issuing commission orders + 3 order-sweep cases (fresh pending, expired pending, processing)
    let make_order = |id: i64,
                      trade_no: &str,
                      status: i16,
                      created_at: DateTime<Utc>,
                      invite_uid: Option<i64>,
                      comm_status: i16,
                      comm_bal: i64| Order {
        id,
        invite_user_id: invite_uid,
        user_id: 2,
        plan_id: 1,
        coupon_id: None,
        payment_id: None,
        order_type: Order::TYPE_NEW_PURCHASE,
        period: "month_price".into(),
        trade_no: trade_no.into(),
        callback_no: None,
        manual_paid: false,
        total_amount: 10_000,
        handling_amount: None,
        discount_amount: None,
        surplus_amount: None,
        surplus_credit: None,
        balance_amount: None,
        surplus_order_ids: None,
        status,
        commission_status: comm_status,
        commission_balance: comm_bal,
        actual_commission_balance: None,
        paid_at: None,
        created_at,
        updated_at: created_at,
    };

    harness.orders.lock().unwrap().extend([
        make_order(501, "COMM-1", Order::STATUS_COMPLETED, now, Some(100), 1, 1000),
        make_order(502, "COMM-2", Order::STATUS_COMPLETED, now, Some(100), 1, 2000),
        make_order(503, "COMM-CYC", Order::STATUS_COMPLETED, now, Some(401), 1, 1000),
        // Order sweep cases:
        make_order(
            601,
            "PEND-FRESH",
            Order::STATUS_PENDING,
            now - chrono::Duration::minutes(10),
            None,
            0,
            0,
        ),
        make_order(
            602,
            "PEND-EXPIRED",
            Order::STATUS_PENDING,
            now - chrono::Duration::hours(3),
            None,
            0,
            0,
        ),
        make_order(
            603,
            "PROC-READY",
            Order::STATUS_PROCESSING,
            now - chrono::Duration::minutes(5),
            None,
            0,
            0,
        ),
    ]);

    let settings = SettingService::with_store(harness.clone(), Duration::from_secs(1));
    let mail = MailService::new(harness.clone(), harness.clone());
    let traffic_reset = AdminTrafficResetService::new(harness.clone(), settings.clone());
    let admin_ops = AdminOpsService::new(
        harness.clone(),
        settings.clone(),
        mail.clone(),
        traffic_reset.clone(),
    );
    let telegram = TelegramService::new(
        harness.clone(),
        harness.clone(),
        settings.clone(),
        Some(Arc::new(admin_ops.clone())),
    );
    let node_registry = NodeRegistry::new();
    let stats = StatisticalService::new(harness.clone(), node_registry.clone());
    let admin = AdminService::new(
        harness.clone(),
        settings,
        mail,
        admin_ops.clone(),
        telegram,
        stats,
        traffic_reset,
        node_registry,
    );

    // A) Commission settlement uses batched `find_users_by_ids` (0 single-row N+1 calls, <= 3 batch calls)
    harness
        .find_user_by_id_calls
        .store(0, std::sync::atomic::Ordering::SeqCst);
    harness
        .find_users_by_ids_calls
        .store(0, std::sync::atomic::Ordering::SeqCst);

    let comm_report = admin_ops.settle_commissions(now).await.unwrap();
    assert_eq!(comm_report.settled_orders, 3);
    // COMM-1: 500+300+200=1000, COMM-2: 1000+600+400=2000, COMM-CYC: 500(401)+300(402) then stops on cycle=800
    assert_eq!(comm_report.total_payout_cents, 3800);
    assert_eq!(
        harness
            .find_user_by_id_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        0,
        "settle_commissions must not issue per-order N+1 find_user_by_id queries"
    );
    assert!(
        harness
            .find_users_by_ids_calls
            .load(std::sync::atomic::Ordering::SeqCst)
            <= 3,
        "settle_commissions must preload at most one batch query per distribution level"
    );

    // B) Order sweep skips fresh pending orders, cancels expired pending, and opens processing
    let sweep = admin_ops
        .process_pending_and_processing_orders(now)
        .await
        .unwrap();
    assert_eq!(sweep.cancelled_timeout, 1);
    assert_eq!(sweep.opened_processing, 1);
    assert_eq!(sweep.errors, 0);
    {
        let orders = harness.orders.lock().unwrap();
        assert_eq!(
            orders.iter().find(|o| o.trade_no == "PEND-FRESH").unwrap().status,
            Order::STATUS_PENDING
        );
        assert_eq!(
            orders.iter().find(|o| o.trade_no == "PEND-EXPIRED").unwrap().status,
            Order::STATUS_CANCELLED
        );
        assert_eq!(
            orders.iter().find(|o| o.trade_no == "PROC-READY").unwrap().status,
            Order::STATUS_COMPLETED
        );
    }

    // C) Mass-mail counts ONLY genuinely delivered SMTP sends (not failed `Ok(Some(err))` deliveries)
    harness
        .fail_emails
        .lock()
        .unwrap()
        .insert("member@example.com".to_string());
    let sent = admin
        .send_mass_mail(&AdminUserSendMailRequest {
            scope: Some("ids".into()),
            user_ids: vec![1, 2],
            filter: vec![],
            sort: vec![],
            subject: "Notice".into(),
            content: "Hello {{user.email}}".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        sent, 1,
        "SMTP-failed recipient must not be counted in mass-mail sent_count"
    );

    // D) Optional Redis cache admin API: defaults disabled, refuses enabling without reachable REDIS_URL,
    //    and leaves PostgreSQL-only state untouched on failure
    let (app, h, admin_jwt, _member_jwt) = build_test_app();
    let (st_get, body_get) = send_json(
        &app,
        Method::GET,
        "/api/v2/secret-admin-x9/system/redisCache",
        Some(&admin_jwt),
        None,
    )
    .await;
    assert_eq!(st_get, StatusCode::OK);
    assert_eq!(body_get["data"]["state"], "disabled");
    assert_eq!(body_get["data"]["enabled"], false);
    assert_eq!(body_get["data"]["configured"], false);

    let (st_enable_fail, _) = send_json(
        &app,
        Method::POST,
        "/api/v2/secret-admin-x9/system/redisCache",
        Some(&admin_jwt),
        Some(json!({ "enabled": true })),
    )
    .await;
    assert_eq!(st_enable_fail, StatusCode::UNPROCESSABLE_ENTITY);

    let (st_disable, body_disable) = send_json(
        &app,
        Method::POST,
        "/api/v2/secret-admin-x9/system/redisCache",
        Some(&admin_jwt),
        Some(json!({ "enabled": false })),
    )
    .await;
    assert_eq!(st_disable, StatusCode::OK);
    assert_eq!(body_disable["data"]["state"], "disabled");
    assert_eq!(body_disable["data"]["enabled"], false);
    assert_eq!(body_disable["data"]["cluster"], false);
    assert_eq!(body_disable["data"]["cluster_configured"], false);

    // D2) Admin Cluster switch: enabling Cluster caching without REDIS_NODES must be rejected,
    //     while saving the Cluster preference with caching disabled succeeds and is reported back.
    let (st_cluster_fail, body_cluster_fail) = send_json(
        &app,
        Method::POST,
        "/api/v2/secret-admin-x9/system/redisCache",
        Some(&admin_jwt),
        Some(json!({ "enabled": true, "cluster": true })),
    )
    .await;
    assert_eq!(st_cluster_fail, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        body_cluster_fail["message"]
            .as_str()
            .unwrap_or_default()
            .contains("REDIS_NODES"),
        "Cluster enable without REDIS_NODES must explain the missing env var: {body_cluster_fail}"
    );

    let (st_cluster_off, body_cluster_off) = send_json(
        &app,
        Method::POST,
        "/api/v2/secret-admin-x9/system/redisCache",
        Some(&admin_jwt),
        Some(json!({ "enabled": false, "cluster": true })),
    )
    .await;
    assert_eq!(st_cluster_off, StatusCode::OK);
    assert_eq!(body_cluster_off["data"]["cluster"], true);
    assert_eq!(body_cluster_off["data"]["state"], "disabled");

    let (st_cluster_status, body_cluster_status) = send_json(
        &app,
        Method::GET,
        "/api/v2/secret-admin-x9/system/redisCache",
        Some(&admin_jwt),
        None,
    )
    .await;
    assert_eq!(st_cluster_status, StatusCode::OK);
    assert_eq!(body_cluster_status["data"]["cluster"], true);
    assert_eq!(body_cluster_status["data"]["enabled"], false);

    // E) Scheduled traffic reset re-checks due state under lock so newly arrived traffic is not wiped
    let now = Utc::now();
    {
        let mut users = h.users.lock().unwrap();
        let target = users.iter_mut().find(|u| u.id == 2).unwrap();
        target.plan_id = Some(1);
        target.u = 500;
        target.d = 700;
        target.expired_at = Some(now + chrono::Duration::days(30));
        target.next_reset_at = Some(now - chrono::Duration::minutes(1));
        target.reset_count = 0;
    }
    let traffic_settings = SettingService::with_store(h.clone(), std::time::Duration::from_secs(60));
    let traffic_svc = AdminTrafficResetService::new(h.clone(), traffic_settings);
    let first = traffic_svc
        .perform_due_reset(2, "cron", None, now)
        .await
        .unwrap();
    assert!(first.is_some(), "first due reset must succeed");

    // Simulate new traffic arriving immediately after the first reset before a duplicate trigger
    {
        let mut users = h.users.lock().unwrap();
        let target = users.iter_mut().find(|u| u.id == 2).unwrap();
        target.u = 1234;
        target.d = 5678;
    }
    let second = traffic_svc
        .perform_due_reset(2, "cron", None, now)
        .await
        .unwrap();
    assert!(
        second.is_none(),
        "second due reset in same cycle must be skipped without wiping new traffic"
    );
    {
        let users = h.users.lock().unwrap();
        let target = users.iter().find(|u| u.id == 2).unwrap();
        assert_eq!(target.u, 1234);
        assert_eq!(target.d, 5678);
        assert_eq!(target.reset_count, 1);
    }

    // F) Telegram `/bind` refuses binding one chat_id to a second account
    {
        let mut users = h.users.lock().unwrap();
        users.iter_mut().find(|u| u.id == 1).unwrap().telegram_id = Some(777_888);
        users.iter_mut().find(|u| u.id == 2).unwrap().telegram_id = None;
    }
    let user2_token = h
        .users
        .lock()
        .unwrap()
        .iter()
        .find(|u| u.id == 2)
        .unwrap()
        .token
        .clone();
    let valid_hook_token = hex::encode(Md5::digest(TEST_BOT_TOKEN.as_bytes()));
    let (st_dup_bind, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/v1/guest/telegram/webhook?access_token={valid_hook_token}"),
        None,
        Some(json!({
            "update_id": 99551,
            "message": {
                "message_id": 1,
                "from": { "id": 777888, "is_bot": false },
                "chat": { "id": 777888, "type": "private" },
                "text": format!("/bind https://panel.example.com/s/{user2_token}")
            }
        })),
    )
    .await;
    assert_eq!(st_dup_bind, StatusCode::OK);
    assert_eq!(
        h.users
            .lock()
            .unwrap()
            .iter()
            .find(|u| u.id == 2)
            .unwrap()
            .telegram_id,
        None,
        "chat_id already bound to user 1 must not be bound to user 2"
    );
}

#[tokio::test]
async fn admin_manual_mark_paid_separates_flag_from_gateway_callback_no_across_same_payment_channel()
{
    let (app, h, admin_jwt, _member_jwt) = build_test_app();
    let now = Utc::now();

    // Seed two pending orders bound to the SAME payment channel (`payment_id = Some(9)`)
    let make_pending = |id: i64, trade_no: &str| Order {
        id,
        invite_user_id: None,
        user_id: 2,
        plan_id: 1,
        coupon_id: None,
        payment_id: Some(9),
        order_type: Order::TYPE_NEW_PURCHASE,
        period: "month_price".into(),
        trade_no: trade_no.into(),
        callback_no: None,
        manual_paid: false,
        total_amount: 1990,
        handling_amount: None,
        discount_amount: None,
        surplus_amount: None,
        surplus_credit: None,
        balance_amount: None,
        surplus_order_ids: None,
        status: Order::STATUS_PENDING,
        commission_status: 0,
        commission_balance: 0,
        actual_commission_balance: None,
        paid_at: None,
        created_at: now,
        updated_at: now,
    };
    h.orders.lock().unwrap().extend([
        make_pending(9001, "MANUAL-SAME-CH-1"),
        make_pending(9002, "MANUAL-SAME-CH-2"),
    ]);

    // Both manual settlements on the SAME payment channel must succeed without colliding on callback_no
    for trade_no in ["MANUAL-SAME-CH-1", "MANUAL-SAME-CH-2"] {
        let (status, body) = send_json(
            &app,
            Method::POST,
            "/api/v2/secret-admin-x9/order/paid",
            Some(&admin_jwt),
            Some(json!({ "trade_no": trade_no })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "manual paid failed for {trade_no}: {body}");
        assert_eq!(body["data"], true);
    }

    let orders = h.orders.lock().unwrap();
    for trade_no in ["MANUAL-SAME-CH-1", "MANUAL-SAME-CH-2"] {
        let ord = orders.iter().find(|o| o.trade_no == trade_no).unwrap();
        assert_eq!(ord.status, Order::STATUS_COMPLETED);
        assert!(ord.manual_paid, "{trade_no} must set manual_paid = true");
        assert_eq!(
            ord.callback_no, None,
            "{trade_no} must keep gateway callback_no as NULL"
        );
    }
}

#[tokio::test]
async fn admin_generic_config_save_rejects_case_insensitive_ai_setting_keys() {
    let (app, h, admin_jwt, _member_jwt) = build_test_app();

    for payload in [
        json!({ "AI_ENABLE": true }),
        json!({ " Ai_User_Daily_Token_Quota ": -1 }),
        json!({ "AI_GLOBAL_DAILY_TOKEN_QUOTA": 999_999_999 }),
        json!({ "AI_USER_DAILY_REQUEST_QUOTA": 999_999 }),
        json!({ "AI_USER_RATE_PER_MINUTE": 100 }),
        json!({ "AI_RETENTION_DAYS": 9999 }),
    ] {
        let (status, body) = send_json(
            &app,
            Method::POST,
            "/api/v2/secret-admin-x9/config/save",
            Some(&admin_jwt),
            Some(payload.clone()),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "generic config/save must reject {payload}, got {status}: {body}"
        );
    }

    let settings = h.settings.lock().unwrap();
    for forbidden in [
        "ai_enable",
        "AI_ENABLE",
        "ai_user_daily_token_quota",
        " Ai_User_Daily_Token_Quota ",
        "ai_global_daily_token_quota",
        "ai_user_daily_request_quota",
        "AI_USER_DAILY_REQUEST_QUOTA",
        "ai_user_rate_per_minute",
        "ai_retention_days",
        "AI_RETENTION_DAYS",
    ] {
        assert!(
            !settings.contains_key(forbidden),
            "forbidden AI config key {forbidden} must not be persisted via generic config/save"
        );
    }
}

#[tokio::test]
async fn admin_ai_provider_test_long_running_route_enforces_secure_path_and_admin_auth() {
    let (app, h, admin_jwt, member_jwt) = build_test_app();
    let sample_body = json!({
        "name": "Test",
        "base_url": "https://api.openai.com/v1",
        "model": "gpt-4o-mini",
        "api_key": "sk-super-secret-do-not-audit"
    });

    // Wrong secure_path must be rejected with 404 by admin_secure_path_and_audit_middleware.
    let (st_wrong_path, _) = send_json(
        &app,
        Method::POST,
        "/api/v2/wrong-path/ai/provider/test",
        Some(&admin_jwt),
        Some(sample_body.clone()),
    )
    .await;
    assert_eq!(st_wrong_path, StatusCode::NOT_FOUND);

    // Non-admin user must be rejected with 403.
    let (st_member, _) = send_json(
        &app,
        Method::POST,
        "/api/v2/secret-admin-x9/ai/provider/test",
        Some(&member_jwt),
        Some(sample_body.clone()),
    )
    .await;
    assert_eq!(st_member, StatusCode::FORBIDDEN);

    // Admin user reaches the mounted long-running handler (500 in in-memory harness where ai_service is None, not 404).
    let (st_admin, _) = send_json(
        &app,
        Method::POST,
        "/api/v2/secret-admin-x9/ai/provider/test",
        Some(&admin_jwt),
        Some(sample_body),
    )
    .await;
    assert_eq!(st_admin, StatusCode::INTERNAL_SERVER_ERROR);

    // Verify audit middleware ran on the long-running route and redacted api_key.
    let logs = h.audit_logs.lock().unwrap();
    for log in logs.iter() {
        let serialized = serde_json::to_string(log).unwrap();
        assert!(
            !serialized.contains("sk-super-secret-do-not-audit"),
            "audit log leaked api_key: {serialized}"
        );
    }
}
