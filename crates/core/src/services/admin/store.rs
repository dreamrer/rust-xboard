use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;

use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

use crate::error::AppResult;
use crate::models::{
    Coupon, GiftCardCode, GiftCardTemplate, Knowledge, MailTemplate, Notice, Order, Payment, Plan,
    Plugin, Server, ServerMachine, ServerRoute, Ticket, TicketMessage, User,
};
use crate::services::admin::dto::{
    AdminCouponQuery, AdminOrderQuery, AdminTicketQuery, AdminUserBulkScopeRequest, AdminUserQuery,
    AuditLogItemDto, AuditLogQuery, BulkScope, FailedJobsPageDto, FailedJobsQuery,
    GiftCardCodeQuery, GiftCardStatisticsDto, GiftCardTemplateCreateRequest, GiftCardTemplateQuery,
    GiftCardTemplateUpdateRequest, GiftCardUpdateCodeRequest, GiftCardUsageQuery,
    KnowledgeSaveRequest, MachineHistoryQuery, MachineLoadHistoryItemDto, NewAuditLog,
    NormalizedPlanSave, NormalizedServerSave, NormalizedUserUpdate, NoticeSaveRequest,
    QueueStatsDto, QueueWorkloadItemDto, ServerGroupDto, ServerGroupSaveRequest,
    ServerMachineDto, ServerMachineNodeDto, ServerMachineSaveRequest, ServerRouteSaveRequest,
    SortItem, SystemStatusDto,
};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Live observability bridge supplied by `xboard-jobs` for `/system/*` endpoints.
pub trait SystemMetricsProvider: Send + Sync {
    fn system_status(&self) -> BoxFuture<'_, SystemStatusDto>;
    fn queue_stats(&self) -> BoxFuture<'_, QueueStatsDto>;
    fn queue_workload(&self) -> BoxFuture<'_, Vec<QueueWorkloadItemDto>>;
    fn queue_masters(&self) -> BoxFuture<'_, Value>;
    fn failed_jobs(&self, query: &FailedJobsQuery) -> BoxFuture<'_, FailedJobsPageDto>;
}

/// Default fallback metrics provider used when background scheduler is not attached.
#[derive(Default)]
pub struct NoopSystemMetricsProvider;

impl SystemMetricsProvider for NoopSystemMetricsProvider {
    fn system_status(&self) -> BoxFuture<'_, SystemStatusDto> {
        Box::pin(async {
            SystemStatusDto {
                schedule: false,
                horizon: false,
                schedule_last_runtime: None,
            }
        })
    }

    fn queue_stats(&self) -> BoxFuture<'_, QueueStatsDto> {
        Box::pin(async {
            QueueStatsDto {
                failed_jobs: 0,
                jobs_per_minute: 0.0,
                paused_masters: 0,
                periods: serde_json::json!({ "failedJobs": 10080, "recentJobs": 60 }),
                processes: 0,
                queue_with_max_runtime: None,
                queue_with_max_throughput: None,
                recent_jobs: 0,
                status: false,
                wait: serde_json::json!({}),
            }
        })
    }

    fn queue_workload(&self) -> BoxFuture<'_, Vec<QueueWorkloadItemDto>> {
        Box::pin(async { Vec::new() })
    }

    fn queue_masters(&self) -> BoxFuture<'_, Value> {
        Box::pin(async { serde_json::json!([]) })
    }

    fn failed_jobs(&self, query: &FailedJobsQuery) -> BoxFuture<'_, FailedJobsPageDto> {
        let current = query.current.unwrap_or(1).max(1);
        let page_size = query.page_size.unwrap_or(20).max(10);
        Box::pin(async move {
            FailedJobsPageDto {
                data: Vec::new(),
                total: 0,
                current,
                page_size,
            }
        })
    }
}

/// Record returned when listing plans with group name and user counts.
#[derive(Debug, Clone)]
pub struct PlanWithStats {
    pub plan: Plan,
    pub group_name: Option<String>,
    pub users_count: i64,
    pub active_users_count: i64,
}

/// Record returned when listing orders with plan name.
#[derive(Debug, Clone)]
pub struct OrderWithPlan {
    pub order: Order,
    pub plan_name: Option<String>,
}

/// Record returned for order detail.
#[derive(Debug, Clone)]
pub struct OrderDetailRecord {
    pub order: Order,
    pub plan: Option<Plan>,
    pub user: Option<User>,
    pub invite_user: Option<User>,
    pub surplus_orders: Vec<Order>,
}

/// Record returned when listing users with relations.
#[derive(Debug, Clone)]
pub struct UserWithRelations {
    pub user: User,
    pub plan_name: Option<String>,
    pub group_name: Option<String>,
    pub invite_user_email: Option<String>,
}

/// Input spec for creating a generated user.
#[derive(Debug, Clone)]
pub struct GeneratedUserSpec {
    pub email: String,
    pub password_hash: String,
    pub plain_password: String,
    pub uuid: Uuid,
    pub token: String,
    pub plan_id: Option<i64>,
    pub group_id: Option<i64>,
    pub transfer_enable: i64,
    pub speed_limit: Option<i32>,
    pub device_limit: Option<i32>,
    pub expired_at: Option<DateTime<Utc>>,
    pub remind_expire: bool,
    pub remind_traffic: bool,
}

/// Input spec for inserting coupons.
#[derive(Debug, Clone)]
pub struct NewCouponSpec {
    pub code: String,
    pub name: String,
    pub coupon_type: i16,
    pub value: i64,
    pub show: bool,
    pub limit_use: Option<i32>,
    pub limit_use_with_user: Option<i32>,
    pub limit_plan_ids: Option<Vec<i64>>,
    pub limit_period: Option<Vec<String>>,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
}

/// Gift card template with code/usage counts.
#[derive(Debug, Clone)]
pub struct GiftCardTemplateWithStats {
    pub template: GiftCardTemplate,
    pub codes_count: i64,
    pub used_count: i64,
}

/// Gift card code with template name and optional user email.
#[derive(Debug, Clone)]
pub struct GiftCardCodeWithMeta {
    pub code: GiftCardCode,
    pub template_name: String,
    pub user_email: Option<String>,
}

/// Gift card usage with template, code, user, inviter metadata.
#[derive(Debug, Clone)]
pub struct GiftCardUsageWithMeta {
    pub id: i64,
    pub code: String,
    pub template_name: String,
    pub user_email: String,
    pub invite_user_email: Option<String>,
    pub rewards_given: Value,
    pub invite_rewards: Option<Value>,
    pub multiplier_bps: i32,
    pub created_at: DateTime<Utc>,
}

/// Input spec for creating a gift card code row.
#[derive(Debug, Clone)]
pub struct NewGiftCardCodeSpec {
    pub template_id: i64,
    pub code: String,
    pub batch_id: String,
    pub expires_at: Option<DateTime<Utc>>,
    pub max_usage: i32,
}

/// Ticket with user relations.
#[derive(Debug, Clone)]
pub struct TicketWithUser {
    pub ticket: Ticket,
    pub user: Option<UserWithRelations>,
}

/// Ticket detail with messages & user.
#[derive(Debug, Clone)]
pub struct TicketDetailRecord {
    pub ticket: Ticket,
    pub user: Option<UserWithRelations>,
    pub messages: Vec<TicketMessage>,
}

/// Payment save normalized payload.
#[derive(Debug, Clone)]
pub struct NormalizedPaymentSave {
    pub id: Option<i64>,
    pub uuid: String,
    pub payment: String,
    pub name: String,
    pub icon: Option<String>,
    pub config: Value,
    pub notify_domain: Option<String>,
    pub handling_fee_fixed: Option<i64>,
    pub handling_fee_percent_bps: Option<i32>,
}

/// Core persistence abstraction for all V2 Admin endpoints.
pub trait AdminStore: Send + Sync {
    // --- Subscribe & Mail Templates ---
    fn load_subscribe_templates(&self) -> BoxFuture<'_, AppResult<HashMap<String, String>>>;
    fn upsert_subscribe_template(&self, name: &str, content: &str) -> BoxFuture<'_, AppResult<()>>;

    fn list_mail_templates(&self) -> BoxFuture<'_, AppResult<Vec<MailTemplate>>>;
    fn get_mail_template(&self, name: &str) -> BoxFuture<'_, AppResult<Option<MailTemplate>>>;
    fn upsert_mail_template(
        &self,
        name: &str,
        subject: &str,
        content: &str,
    ) -> BoxFuture<'_, AppResult<()>>;
    fn delete_mail_template(&self, name: &str) -> BoxFuture<'_, AppResult<()>>;

    // --- Plugins & Audit Logs ---
    fn list_plugins(&self) -> BoxFuture<'_, AppResult<Vec<Plugin>>>;
    fn find_plugin(&self, code: &str) -> BoxFuture<'_, AppResult<Option<Plugin>>>;
    fn upsert_plugin(
        &self,
        code: &str,
        name: &str,
        plugin_type: &str,
        version: &str,
        config: Value,
    ) -> BoxFuture<'_, AppResult<()>>;
    fn set_plugin_enabled(&self, code: &str, enabled: bool) -> BoxFuture<'_, AppResult<bool>>;
    fn update_plugin_config(&self, code: &str, config: Value) -> BoxFuture<'_, AppResult<bool>>;
    fn delete_plugin(&self, code: &str) -> BoxFuture<'_, AppResult<bool>>;

    fn insert_audit_log(&self, log: &NewAuditLog) -> BoxFuture<'_, AppResult<()>>;
    fn query_audit_logs(
        &self,
        query: &AuditLogQuery,
    ) -> BoxFuture<'_, AppResult<(Vec<AuditLogItemDto>, i64)>>;

    // --- Server Groups & Routes ---
    fn list_server_groups(&self) -> BoxFuture<'_, AppResult<Vec<ServerGroupDto>>>;
    fn save_server_group(&self, req: &ServerGroupSaveRequest) -> BoxFuture<'_, AppResult<bool>>;
    fn drop_server_group(&self, id: i64) -> BoxFuture<'_, AppResult<bool>>;

    fn list_server_routes(&self) -> BoxFuture<'_, AppResult<Vec<ServerRoute>>>;
    fn save_server_route(&self, req: &ServerRouteSaveRequest) -> BoxFuture<'_, AppResult<bool>>;
    fn drop_server_route(&self, id: i64) -> BoxFuture<'_, AppResult<bool>>;

    // --- Servers ---
    fn list_servers(&self) -> BoxFuture<'_, AppResult<Vec<Server>>>;
    fn save_server(&self, spec: &NormalizedServerSave) -> BoxFuture<'_, AppResult<bool>>;
    fn quick_update_server(
        &self,
        id: i64,
        show: Option<bool>,
        machine_id: Option<Option<i64>>,
        enabled: Option<bool>,
    ) -> BoxFuture<'_, AppResult<bool>>;
    fn drop_server(&self, id: i64) -> BoxFuture<'_, AppResult<bool>>;
    fn copy_server(&self, id: i64) -> BoxFuture<'_, AppResult<bool>>;
    fn sort_servers(&self, items: &[SortItem]) -> BoxFuture<'_, AppResult<bool>>;
    fn batch_delete_servers(&self, ids: &[i64]) -> BoxFuture<'_, AppResult<bool>>;
    fn batch_update_servers(
        &self,
        ids: &[i64],
        show: Option<bool>,
        enabled: Option<bool>,
        machine_id: Option<Option<i64>>,
    ) -> BoxFuture<'_, AppResult<bool>>;
    fn reset_server_traffic(&self, ids: &[i64]) -> BoxFuture<'_, AppResult<bool>>;

    // --- Machines ---
    fn list_machines(&self) -> BoxFuture<'_, AppResult<Vec<ServerMachineDto>>>;
    fn find_machine(&self, id: i64) -> BoxFuture<'_, AppResult<Option<ServerMachine>>>;
    fn save_machine(
        &self,
        req: &ServerMachineSaveRequest,
        new_token: Option<&str>,
    ) -> BoxFuture<'_, AppResult<ServerMachine>>;
    fn update_machine_token(&self, id: i64, token: &str) -> BoxFuture<'_, AppResult<bool>>;
    fn drop_machine(&self, id: i64) -> BoxFuture<'_, AppResult<bool>>;
    fn list_machine_nodes(&self, machine_id: i64) -> BoxFuture<'_, AppResult<Vec<ServerMachineNodeDto>>>;
    fn list_machine_history(
        &self,
        query: &MachineHistoryQuery,
    ) -> BoxFuture<'_, AppResult<Vec<MachineLoadHistoryItemDto>>>;

    // --- Plans ---
    fn list_plans(&self) -> BoxFuture<'_, AppResult<Vec<PlanWithStats>>>;
    fn find_plan(&self, id: i64) -> BoxFuture<'_, AppResult<Option<Plan>>>;
    fn save_plan(&self, spec: &NormalizedPlanSave) -> BoxFuture<'_, AppResult<bool>>;
    fn quick_update_plan(
        &self,
        id: i64,
        show: Option<bool>,
        renew: Option<bool>,
        sell: Option<bool>,
    ) -> BoxFuture<'_, AppResult<bool>>;
    fn drop_plan(&self, id: i64) -> BoxFuture<'_, AppResult<bool>>;
    fn sort_plans(&self, ids: &[i64]) -> BoxFuture<'_, AppResult<bool>>;

    // --- Orders ---
    fn query_orders(
        &self,
        query: &AdminOrderQuery,
    ) -> BoxFuture<'_, AppResult<(Vec<OrderWithPlan>, i64)>>;
    fn find_order_detail(&self, id: i64) -> BoxFuture<'_, AppResult<Option<OrderDetailRecord>>>;
    fn update_order_commission_status(
        &self,
        trade_no: &str,
        commission_status: i16,
    ) -> BoxFuture<'_, AppResult<bool>>;

    // --- Users ---
    fn query_users(
        &self,
        query: &AdminUserQuery,
    ) -> BoxFuture<'_, AppResult<(Vec<UserWithRelations>, i64)>>;
    fn list_users_by_scope(
        &self,
        scope: BulkScope,
        req: &AdminUserBulkScopeRequest,
    ) -> BoxFuture<'_, AppResult<Vec<UserWithRelations>>>;
    /// Keyset cursor-paginated slice of users matching `scope` (`u.id > after_id ORDER BY u.id ASC LIMIT limit`).
    fn list_users_by_scope_page(
        &self,
        scope: BulkScope,
        req: &AdminUserBulkScopeRequest,
        after_id: i64,
        limit: i64,
    ) -> BoxFuture<'_, AppResult<Vec<UserWithRelations>>> {
        let r = req.clone();
        Box::pin(async move {
            let mut all = self.list_users_by_scope(scope, &r).await?;
            all.sort_by_key(|u| u.user.id);
            Ok(all
                .into_iter()
                .filter(|u| u.user.id > after_id)
                .take(usize::try_from(limit.max(0)).unwrap_or(0))
                .collect())
        })
    }
    fn find_user_by_id(&self, id: i64) -> BoxFuture<'_, AppResult<Option<UserWithRelations>>>;
    fn find_user_by_email(&self, email: &str) -> BoxFuture<'_, AppResult<Option<User>>>;
    /// Batch-checks which normalized emails already exist in `v2_user` (avoids N+1 checks in `generate_users`).
    fn find_existing_emails(
        &self,
        emails: &[String],
    ) -> BoxFuture<'_, AppResult<std::collections::HashSet<String>>> {
        let list = emails.to_vec();
        Box::pin(async move {
            let mut found = std::collections::HashSet::new();
            for email in list {
                if self.find_user_by_email(&email).await?.is_some() {
                    found.insert(email);
                }
            }
            Ok(found)
        })
    }
    fn update_user(&self, spec: &NormalizedUserUpdate, revoke_sessions: bool)
        -> BoxFuture<'_, AppResult<bool>>;
    fn create_generated_users(
        &self,
        specs: &[GeneratedUserSpec],
    ) -> BoxFuture<'_, AppResult<Vec<User>>>;
    fn ban_users_by_scope(
        &self,
        scope: BulkScope,
        req: &AdminUserBulkScopeRequest,
    ) -> BoxFuture<'_, AppResult<Vec<i64>>>;
    fn reset_user_secret(
        &self,
        id: i64,
        new_token: &str,
        new_uuid: Uuid,
    ) -> BoxFuture<'_, AppResult<bool>>;
    fn set_user_invite(&self, id: i64, invite_user_id: Option<i64>) -> BoxFuture<'_, AppResult<bool>>;
    fn destroy_user(&self, id: i64) -> BoxFuture<'_, AppResult<bool>>;

    // --- Coupons ---
    fn query_coupons(
        &self,
        query: &AdminCouponQuery,
    ) -> BoxFuture<'_, AppResult<(Vec<Coupon>, i64)>>;
    fn save_coupon(&self, id: Option<i64>, spec: &NewCouponSpec) -> BoxFuture<'_, AppResult<bool>>;
    fn insert_coupons_batch(&self, specs: &[NewCouponSpec]) -> BoxFuture<'_, AppResult<()>>;
    fn toggle_coupon_show(&self, id: i64) -> BoxFuture<'_, AppResult<bool>>;
    fn update_coupon_show(&self, id: i64, show: bool) -> BoxFuture<'_, AppResult<bool>>;
    fn drop_coupon(&self, id: i64) -> BoxFuture<'_, AppResult<bool>>;

    // --- Gift Cards ---
    fn query_gift_templates(
        &self,
        query: &GiftCardTemplateQuery,
    ) -> BoxFuture<'_, AppResult<(Vec<GiftCardTemplateWithStats>, i64)>>;
    fn find_gift_template(&self, id: i64) -> BoxFuture<'_, AppResult<Option<GiftCardTemplate>>>;
    fn create_gift_template(
        &self,
        req: &GiftCardTemplateCreateRequest,
        admin_id: i64,
    ) -> BoxFuture<'_, AppResult<GiftCardTemplate>>;
    fn update_gift_template(
        &self,
        req: &GiftCardTemplateUpdateRequest,
    ) -> BoxFuture<'_, AppResult<GiftCardTemplate>>;
    fn delete_gift_template(&self, id: i64) -> BoxFuture<'_, AppResult<bool>>;
    fn insert_gift_codes_batch(
        &self,
        codes: &[NewGiftCardCodeSpec],
    ) -> BoxFuture<'_, AppResult<Vec<GiftCardCode>>>;
    fn query_gift_codes(
        &self,
        query: &GiftCardCodeQuery,
    ) -> BoxFuture<'_, AppResult<(Vec<GiftCardCodeWithMeta>, i64)>>;
    fn list_gift_codes_by_batch(&self, batch_id: &str) -> BoxFuture<'_, AppResult<Vec<String>>>;
    fn find_gift_code(&self, id: i64) -> BoxFuture<'_, AppResult<Option<GiftCardCode>>>;
    fn update_gift_code(
        &self,
        req: &GiftCardUpdateCodeRequest,
    ) -> BoxFuture<'_, AppResult<GiftCardCode>>;
    fn delete_gift_code(&self, id: i64) -> BoxFuture<'_, AppResult<bool>>;
    fn query_gift_usages(
        &self,
        query: &GiftCardUsageQuery,
    ) -> BoxFuture<'_, AppResult<(Vec<GiftCardUsageWithMeta>, i64)>>;
    fn gift_card_statistics(
        &self,
        start_date: &str,
        end_date: &str,
    ) -> BoxFuture<'_, AppResult<GiftCardStatisticsDto>>;

    // --- Tickets ---
    fn query_tickets(
        &self,
        query: &AdminTicketQuery,
    ) -> BoxFuture<'_, AppResult<(Vec<TicketWithUser>, i64)>>;
    fn find_ticket_detail(&self, id: i64) -> BoxFuture<'_, AppResult<Option<TicketDetailRecord>>>;

    // --- Payments ---
    fn list_payments(&self) -> BoxFuture<'_, AppResult<Vec<Payment>>>;
    fn find_payment(&self, id: i64) -> BoxFuture<'_, AppResult<Option<Payment>>>;
    fn save_payment(&self, spec: &NormalizedPaymentSave) -> BoxFuture<'_, AppResult<bool>>;
    fn toggle_payment(&self, id: i64) -> BoxFuture<'_, AppResult<bool>>;
    fn drop_payment(&self, id: i64) -> BoxFuture<'_, AppResult<bool>>;
    fn sort_payments(&self, ids: &[i64]) -> BoxFuture<'_, AppResult<bool>>;

    // --- Notices & Knowledge ---
    fn list_notices(&self) -> BoxFuture<'_, AppResult<Vec<Notice>>>;
    fn save_notice(&self, req: &NoticeSaveRequest) -> BoxFuture<'_, AppResult<bool>>;
    fn toggle_notice_show(&self, id: i64) -> BoxFuture<'_, AppResult<bool>>;
    fn drop_notice(&self, id: i64) -> BoxFuture<'_, AppResult<bool>>;
    fn sort_notices(&self, ids: &[i64]) -> BoxFuture<'_, AppResult<bool>>;

    fn list_knowledge(&self) -> BoxFuture<'_, AppResult<Vec<Knowledge>>>;
    fn find_knowledge(&self, id: i64) -> BoxFuture<'_, AppResult<Option<Knowledge>>>;
    fn list_knowledge_categories(&self) -> BoxFuture<'_, AppResult<Vec<String>>>;
    fn save_knowledge(&self, req: &KnowledgeSaveRequest) -> BoxFuture<'_, AppResult<bool>>;
    fn toggle_knowledge_show(&self, id: i64) -> BoxFuture<'_, AppResult<bool>>;
    fn drop_knowledge(&self, id: i64) -> BoxFuture<'_, AppResult<bool>>;
    fn sort_knowledge(&self, ids: &[i64]) -> BoxFuture<'_, AppResult<bool>>;
}
