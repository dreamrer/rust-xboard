use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use uuid::Uuid;

// =============================================================================
// Shared Request / Pagination / Dynamic Filter Primitives
// =============================================================================

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct IdRequest {
    pub id: i64,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct IdsRequest {
    pub ids: Vec<i64>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct SortItem {
    pub id: i64,
    pub order: i32,
}

#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
pub struct FilterItem {
    pub id: String,
    pub value: Value,
    #[serde(default)]
    pub logic: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
pub struct SortClause {
    pub id: String,
    #[serde(default)]
    pub desc: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PaginatedData<T: Serialize> {
    pub total: i64,
    pub current_page: i64,
    pub per_page: i64,
    pub last_page: i64,
    pub data: Vec<T>,
}

impl<T: Serialize> PaginatedData<T> {
    pub fn new(total: i64, current_page: i64, per_page: i64, data: Vec<T>) -> Self {
        let safe_pp = per_page.max(1);
        let last_page = ((total + safe_pp - 1) / safe_pp).max(1);
        Self {
            total,
            current_page: current_page.max(1),
            per_page: safe_pp,
            last_page,
            data,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulkScope {
    Selected,
    Filtered,
    All,
}

// =============================================================================
// Config, Mail Templates, Theme, Plugin & System DTOs
// =============================================================================

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct ConfigFetchQuery {
    pub key: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct SetTelegramWebhookRequest {
    pub telegram_bot_token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MailTemplateListItem {
    pub name: String,
    pub label: String,
    pub customized: bool,
    pub subject: Option<String>,
    #[serde(with = "chrono::serde::ts_seconds_option")]
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MailTemplateDetail {
    pub name: String,
    pub label: String,
    pub required_vars: Vec<String>,
    pub optional_vars: Vec<String>,
    pub customized: bool,
    pub subject: String,
    pub content: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct MailTemplateNameRequest {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct MailTemplateSaveRequest {
    pub name: String,
    pub subject: String,
    pub content: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct MailTemplateTestRequest {
    pub name: String,
    pub email: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SystemStatusDto {
    pub schedule: bool,
    pub horizon: bool,
    pub schedule_last_runtime: Option<i64>,
}

/// Request payload for `POST /api/v2/{secure_path}/system/redisCache`.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ToggleRedisCacheRequest {
    pub enabled: bool,
    /// Optional live switch between standalone (`REDIS_URL`) and Cluster (`REDIS_NODES`) modes.
    pub cluster: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct QueueWorkloadItemDto {
    pub name: String,
    pub length: usize,
    pub wait: f64,
    pub processes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct QueuePeriodsDto {
    pub failed_jobs: i64,
    pub recent_jobs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct QueueStatsDto {
    pub failed_jobs: u64,
    pub jobs_per_minute: f64,
    pub paused_masters: u64,
    pub periods: Value,
    pub processes: usize,
    pub queue_with_max_runtime: Option<String>,
    pub queue_with_max_throughput: Option<String>,
    pub recent_jobs: u64,
    pub status: bool,
    pub wait: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FailedJobDto {
    pub id: String,
    pub queue: String,
    pub name: String,
    pub exception: String,
    pub failed_at: i64,
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct FailedJobsQuery {
    pub current: Option<i64>,
    pub page_size: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FailedJobsPageDto {
    pub data: Vec<FailedJobDto>,
    pub total: i64,
    pub current: i64,
    pub page_size: i64,
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct AuditLogQuery {
    pub current: Option<i64>,
    pub page_size: Option<i64>,
    pub action: Option<String>,
    pub admin_id: Option<i64>,
    pub keyword: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AuditLogAdminBrief {
    pub id: i64,
    pub email: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AuditLogItemDto {
    pub id: i64,
    pub admin_id: i64,
    pub admin: Option<AuditLogAdminBrief>,
    pub action: String,
    pub method: String,
    pub uri: String,
    pub request_data: Option<Value>,
    pub ip: Option<String>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AuditLogPageDto {
    pub data: Vec<AuditLogItemDto>,
    pub total: i64,
}

#[derive(Debug, Clone)]
pub struct NewAuditLog {
    pub admin_id: i64,
    pub action: String,
    pub method: String,
    pub uri: String,
    pub request_data: Option<Value>,
    pub ip: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ThemeListResponse {
    pub themes: Value,
    pub active: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ThemeNameRequest {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct SaveThemeConfigRequest {
    pub name: String,
    pub config: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PluginTypeDto {
    pub value: String,
    pub label: String,
    pub description: String,
    pub icon: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PluginInfoDto {
    pub code: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    #[serde(rename = "type")]
    pub plugin_type: String,
    pub is_installed: bool,
    pub is_enabled: bool,
    pub is_protected: bool,
    pub can_be_deleted: bool,
    pub config: Value,
    pub readme: String,
    pub need_upgrade: bool,
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct PluginListQuery {
    #[serde(rename = "type")]
    pub plugin_type: Option<String>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct PluginCodeRequest {
    pub code: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct PluginConfigUpdateRequest {
    pub code: String,
    pub config: Value,
}

// =============================================================================
// Server Group, Route, Node & Machine DTOs
// =============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ServerGroupDto {
    pub id: i64,
    pub name: String,
    pub users_count: i64,
    pub server_count: i64,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ServerGroupSaveRequest {
    pub id: Option<i64>,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ServerRouteDto {
    pub id: i64,
    pub remarks: String,
    #[serde(rename = "match")]
    pub matches: Vec<String>,
    pub action: String,
    pub action_value: Option<String>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ServerRouteSaveRequest {
    pub id: Option<i64>,
    pub remarks: String,
    #[serde(rename = "match")]
    pub matches: Vec<String>,
    pub action: String,
    pub action_value: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ServerGroupBrief {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminServerDto {
    pub id: i64,
    #[serde(rename = "type")]
    pub server_type: String,
    pub code: Option<String>,
    pub parent_id: Option<i64>,
    pub machine_id: Option<i64>,
    pub group_ids: Vec<Value>,
    pub groups: Vec<ServerGroupBrief>,
    pub route_ids: Vec<i64>,
    pub name: String,
    pub rate: String,
    pub rate_bps: i64,
    pub rate_time_enable: bool,
    pub rate_time_ranges: Option<Value>,
    pub transfer_enable: Option<i64>,
    pub u: i64,
    pub d: i64,
    pub tags: Vec<String>,
    pub excludes: Option<Value>,
    pub ips: Option<Value>,
    pub host: String,
    pub port: String,
    pub server_port: i32,
    pub protocol_settings: Value,
    pub custom_outbounds: Option<Value>,
    pub custom_routes: Option<Value>,
    pub cert_config: Option<Value>,
    pub show: bool,
    pub enabled: bool,
    pub sort: Option<i32>,
    pub is_online: bool,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ServerSaveRequest {
    pub id: Option<i64>,
    #[serde(rename = "type")]
    pub server_type: String,
    pub code: Option<String>,
    pub parent_id: Option<i64>,
    pub machine_id: Option<i64>,
    #[serde(default)]
    pub group_ids: Vec<Value>,
    #[serde(default)]
    pub route_ids: Vec<i64>,
    pub name: String,
    /// Traffic multiplier (e.g. `1`, `1.5`, `"0.5"`), parsed into exact `rate_bps` (`10000` = `1.00x`).
    pub rate: Value,
    #[serde(default)]
    pub rate_time_enable: bool,
    pub rate_time_ranges: Option<Value>,
    pub transfer_enable: Option<i64>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub excludes: Option<Value>,
    pub ips: Option<Value>,
    pub host: String,
    pub port: Value,
    pub server_port: i32,
    #[serde(default)]
    pub protocol_settings: Value,
    pub custom_outbounds: Option<Value>,
    pub custom_routes: Option<Value>,
    pub cert_config: Option<Value>,
    pub show: Option<Value>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct NormalizedServerSave {
    pub id: Option<i64>,
    pub server_type: String,
    pub code: Option<String>,
    pub parent_id: Option<i64>,
    pub machine_id: Option<i64>,
    pub group_ids: Vec<Value>,
    pub route_ids: Vec<i64>,
    pub name: String,
    pub rate_bps: i64,
    pub rate_time_enable: bool,
    pub rate_time_ranges: Option<Value>,
    pub transfer_enable: Option<i64>,
    pub tags: Vec<String>,
    pub excludes: Option<Value>,
    pub ips: Option<Value>,
    pub host: String,
    pub port: String,
    pub server_port: i32,
    pub protocol_settings: Value,
    pub custom_outbounds: Option<Value>,
    pub custom_routes: Option<Value>,
    pub cert_config: Option<Value>,
    pub show: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ServerQuickUpdateRequest {
    pub id: i64,
    pub show: Option<Value>,
    pub machine_id: Option<Option<i64>>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ServerBatchUpdateRequest {
    pub ids: Vec<i64>,
    pub show: Option<Value>,
    pub enabled: Option<bool>,
    pub machine_id: Option<Option<i64>>,
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct EchKeyQuery {
    pub public_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ServerMachineDto {
    pub id: i64,
    pub name: String,
    pub notes: Option<String>,
    pub is_active: bool,
    #[serde(with = "chrono::serde::ts_seconds_option")]
    pub last_seen_at: Option<DateTime<Utc>>,
    pub load_status: Option<Value>,
    pub servers_count: i64,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ServerMachineSaveRequest {
    pub id: Option<i64>,
    pub name: String,
    pub notes: Option<String>,
    pub is_active: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ServerMachineCreatedDto {
    pub id: i64,
    pub token: String,
    pub install_command: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MachineTokenDto {
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MachineInstallCommandDto {
    pub command: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct MachineIdQuery {
    pub machine_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ServerMachineNodeDto {
    pub id: i64,
    pub name: String,
    #[serde(rename = "type")]
    pub server_type: String,
    pub host: String,
    pub port: String,
    pub show: bool,
    pub enabled: bool,
    pub sort: Option<i32>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct MachineHistoryQuery {
    pub machine_id: i64,
    pub limit: Option<i64>,
    pub range_hours: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MachineLoadHistoryItemDto {
    pub cpu: f64,
    pub mem_total: i64,
    pub mem_used: i64,
    pub disk_total: i64,
    pub disk_used: i64,
    pub net_in_speed: Option<i64>,
    pub net_out_speed: Option<i64>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub recorded_at: DateTime<Utc>,
}

// =============================================================================
// Plan DTOs
// =============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminPlanDto {
    pub id: i64,
    pub group_id: Option<i64>,
    pub group: Option<ServerGroupBrief>,
    /// Transfer quota in GB (integer) for legacy admin UI compatibility, alongside exact bytes.
    pub transfer_enable: i64,
    pub transfer_enable_bytes: i64,
    pub name: String,
    /// Period -> price in cents (`i64`).
    pub prices: BTreeMap<String, i64>,
    pub sell: bool,
    pub speed_limit: Option<i32>,
    pub device_limit: Option<i32>,
    pub show: bool,
    pub sort: Option<i32>,
    pub renew: bool,
    pub content: Option<String>,
    pub tags: Vec<String>,
    pub reset_traffic_method: Option<i16>,
    pub capacity_limit: Option<i32>,
    pub users_count: i64,
    pub active_users_count: i64,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct PlanSaveRequest {
    pub id: Option<i64>,
    pub name: String,
    pub content: Option<String>,
    pub reset_traffic_method: Option<i16>,
    /// Quota in GB (`>= 1`), multiplied by `1_073_741_824` into exact `BIGINT` bytes.
    pub transfer_enable: i64,
    /// Period -> price (accepts cents integer or yuan decimal; normalized to `i64` cents).
    #[serde(default)]
    pub prices: BTreeMap<String, Value>,
    pub group_id: Option<i64>,
    pub speed_limit: Option<i32>,
    pub device_limit: Option<i32>,
    pub capacity_limit: Option<i32>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub force_update: bool,
}

#[derive(Debug, Clone)]
pub struct NormalizedPlanSave {
    pub id: Option<i64>,
    pub name: String,
    pub content: Option<String>,
    pub reset_traffic_method: Option<i16>,
    pub transfer_enable_bytes: i64,
    pub prices_cents: BTreeMap<String, i64>,
    pub group_id: Option<i64>,
    pub speed_limit: Option<i32>,
    pub device_limit: Option<i32>,
    pub capacity_limit: Option<i32>,
    pub tags: Vec<String>,
    pub force_update: bool,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct PlanQuickUpdateRequest {
    pub id: i64,
    pub show: Option<bool>,
    pub renew: Option<bool>,
    pub sell: Option<bool>,
}

// =============================================================================
// Order DTOs
// =============================================================================

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct AdminOrderQuery {
    pub current: Option<i64>,
    #[serde(alias = "pageSize")]
    pub page_size: Option<i64>,
    #[serde(default)]
    pub is_commission: Option<bool>,
    #[serde(default)]
    pub filter: Vec<FilterItem>,
    #[serde(default)]
    pub sort: Vec<SortClause>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PlanBriefDto {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminOrderItemDto {
    pub id: i64,
    pub invite_user_id: Option<i64>,
    pub user_id: i64,
    pub plan_id: i64,
    pub plan: Option<PlanBriefDto>,
    pub coupon_id: Option<i64>,
    pub payment_id: Option<i64>,
    #[serde(rename = "type")]
    pub order_type: i16,
    pub period: String,
    pub trade_no: String,
    pub callback_no: Option<String>,
    #[serde(default)]
    pub manual_paid: bool,
    pub total_amount: i64,
    pub handling_amount: Option<i64>,
    pub discount_amount: Option<i64>,
    pub surplus_amount: Option<i64>,
    pub surplus_credit: Option<i64>,
    pub balance_amount: Option<i64>,
    pub surplus_order_ids: Option<Vec<i64>>,
    pub status: i16,
    pub commission_status: i16,
    pub commission_balance: i64,
    pub actual_commission_balance: Option<i64>,
    #[serde(with = "chrono::serde::ts_seconds_option")]
    pub paid_at: Option<DateTime<Utc>>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminOrderDetailDto {
    #[serde(flatten)]
    pub order: AdminOrderItemDto,
    pub user: Option<Value>,
    pub invite_user: Option<Value>,
    pub surplus_orders: Vec<AdminOrderItemDto>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct OrderTradeNoRequest {
    pub trade_no: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct OrderUpdateCommissionRequest {
    pub trade_no: String,
    pub commission_status: i16,
}

// =============================================================================
// User DTOs
// =============================================================================

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct AdminUserQuery {
    pub current: Option<i64>,
    #[serde(alias = "pageSize")]
    pub page_size: Option<i64>,
    #[serde(default)]
    pub filter: Vec<FilterItem>,
    #[serde(default)]
    pub sort: Vec<SortClause>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct UserInviteBriefDto {
    pub id: i64,
    pub email: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminUserDto {
    pub id: i64,
    pub invite_user_id: Option<i64>,
    pub invite_user: Option<UserInviteBriefDto>,
    pub telegram_id: Option<i64>,
    pub email: String,
    /// Balance in yuan (`balance_cents / 100`) matching `UserController::transformUserData`.
    pub balance: f64,
    pub balance_cents: i64,
    pub discount: Option<i32>,
    pub commission_type: i16,
    pub commission_rate: Option<i32>,
    pub commission_balance: f64,
    pub commission_balance_cents: i64,
    #[serde(with = "chrono::serde::ts_seconds_option")]
    pub t: Option<DateTime<Utc>>,
    pub u: i64,
    pub d: i64,
    pub total_used: i64,
    pub transfer_enable: i64,
    pub banned: bool,
    pub is_admin: bool,
    pub is_staff: bool,
    #[serde(with = "chrono::serde::ts_seconds_option")]
    pub last_login_at: Option<DateTime<Utc>>,
    pub last_login_ip: Option<String>,
    pub uuid: Uuid,
    pub group_id: Option<i64>,
    pub group: Option<ServerGroupBrief>,
    pub plan_id: Option<i64>,
    pub plan: Option<PlanBriefDto>,
    pub speed_limit: Option<i32>,
    pub device_limit: Option<i32>,
    pub online_count: i32,
    #[serde(with = "chrono::serde::ts_seconds_option")]
    pub last_online_at: Option<DateTime<Utc>>,
    pub remind_expire: bool,
    pub remind_traffic: bool,
    pub token: String,
    pub subscribe_url: String,
    #[serde(with = "chrono::serde::ts_seconds_option")]
    pub expired_at: Option<DateTime<Utc>>,
    #[serde(with = "chrono::serde::ts_seconds_option")]
    pub next_reset_at: Option<DateTime<Utc>>,
    pub remarks: Option<String>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct AdminUserUpdateRequest {
    pub id: i64,
    pub email: Option<String>,
    pub password: Option<String>,
    pub transfer_enable: Option<i64>,
    pub expired_at: Option<Option<i64>>,
    pub banned: Option<bool>,
    pub plan_id: Option<Option<i64>>,
    pub commission_rate: Option<Option<i32>>,
    pub discount: Option<Option<i32>>,
    pub is_admin: Option<bool>,
    pub is_staff: Option<bool>,
    pub u: Option<i64>,
    pub d: Option<i64>,
    /// Balance in yuan (parsed with integer math into exact `i64` cents).
    pub balance: Option<Value>,
    pub commission_type: Option<i16>,
    /// Commission balance in yuan (parsed with integer math into exact `i64` cents).
    pub commission_balance: Option<Value>,
    pub invite_user_email: Option<String>,
    pub remarks: Option<Option<String>>,
    pub speed_limit: Option<Option<i32>>,
    pub device_limit: Option<Option<i32>>,
}

#[derive(Debug, Clone, Default)]
pub struct NormalizedUserUpdate {
    pub id: i64,
    pub email: Option<String>,
    pub password_hash: Option<String>,
    pub transfer_enable: Option<i64>,
    pub expired_at: Option<Option<DateTime<Utc>>>,
    pub banned: Option<bool>,
    pub plan_id: Option<Option<i64>>,
    pub group_id: Option<Option<i64>>,
    pub commission_rate: Option<Option<i32>>,
    pub discount: Option<Option<i32>>,
    pub is_admin: Option<bool>,
    pub is_staff: Option<bool>,
    pub u: Option<i64>,
    pub d: Option<i64>,
    pub balance_cents: Option<i64>,
    pub commission_type: Option<i16>,
    pub commission_balance_cents: Option<i64>,
    pub invite_user_id: Option<Option<i64>>,
    pub remarks: Option<Option<String>>,
    pub speed_limit: Option<Option<i32>>,
    pub device_limit: Option<Option<i32>>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct AdminUserGenerateRequest {
    pub email_prefix: Option<String>,
    pub email_suffix: String,
    pub password: Option<String>,
    pub plan_id: Option<i64>,
    pub expired_at: Option<i64>,
    pub generate_count: Option<u32>,
    #[serde(default)]
    pub download_csv: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GeneratedUserDto {
    pub email: String,
    pub password: String,
    pub expired_at: String,
    pub uuid: Uuid,
    pub created_at: String,
    pub subscribe_url: String,
}

#[derive(Debug, Clone)]
pub enum AdminUserGenerateOutcome {
    SingleCreated,
    BatchJson(Vec<GeneratedUserDto>),
    BatchCsv(String),
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct AdminUserBulkScopeRequest {
    pub scope: Option<String>,
    #[serde(default)]
    pub user_ids: Vec<i64>,
    #[serde(default)]
    pub filter: Vec<FilterItem>,
    #[serde(default)]
    pub sort: Vec<SortClause>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct AdminUserSendMailRequest {
    pub subject: String,
    pub content: String,
    pub scope: Option<String>,
    #[serde(default)]
    pub user_ids: Vec<i64>,
    #[serde(default)]
    pub filter: Vec<FilterItem>,
    #[serde(default)]
    pub sort: Vec<SortClause>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct AdminSetInviteUserRequest {
    pub id: i64,
    pub invite_user_id: Option<i64>,
}

// =============================================================================
// Coupon & Gift Card DTOs
// =============================================================================

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct AdminCouponQuery {
    pub current: Option<i64>,
    #[serde(alias = "pageSize")]
    pub page_size: Option<i64>,
    #[serde(default)]
    pub filter: Vec<FilterItem>,
    #[serde(default)]
    pub sort: Vec<SortClause>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminCouponDto {
    pub id: i64,
    pub code: String,
    pub name: String,
    #[serde(rename = "type")]
    pub coupon_type: i16,
    pub value: i64,
    pub show: bool,
    pub limit_use: Option<i32>,
    pub limit_use_with_user: Option<i32>,
    pub limit_plan_ids: Option<Vec<i64>>,
    pub limit_period: Option<Vec<String>>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub started_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub ended_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct CouponGenerateRequest {
    pub id: Option<i64>,
    pub generate_count: Option<u32>,
    pub code: Option<String>,
    pub name: String,
    #[serde(rename = "type")]
    pub coupon_type: i16,
    pub value: i64,
    pub started_at: i64,
    pub ended_at: i64,
    pub limit_use: Option<i32>,
    pub limit_use_with_user: Option<i32>,
    pub limit_plan_ids: Option<Vec<i64>>,
    pub limit_period: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
pub enum CouponGenerateOutcome {
    Saved,
    BatchCsv(String),
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct CouponUpdateRequest {
    pub id: i64,
    pub show: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct GiftCardTemplateQuery {
    #[serde(rename = "type")]
    pub card_type: Option<i16>,
    pub status: Option<i16>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardTemplateDto {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    #[serde(rename = "type")]
    pub card_type: i16,
    pub type_name: String,
    pub status: bool,
    pub conditions: Option<Value>,
    pub rewards: Value,
    pub limits: Option<Value>,
    pub special_config: Option<Value>,
    pub icon: Option<String>,
    pub background_image: Option<String>,
    pub theme_color: String,
    pub sort: i32,
    pub admin_id: i64,
    pub codes_count: i64,
    pub used_count: i64,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct GiftCardTemplateCreateRequest {
    pub name: String,
    pub description: Option<String>,
    #[serde(rename = "type")]
    pub card_type: i16,
    pub status: Option<bool>,
    pub conditions: Option<Value>,
    pub rewards: Value,
    pub limits: Option<Value>,
    pub special_config: Option<Value>,
    pub icon: Option<String>,
    pub background_image: Option<String>,
    pub theme_color: Option<String>,
    pub sort: Option<i32>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct GiftCardTemplateUpdateRequest {
    pub id: i64,
    pub name: Option<String>,
    pub description: Option<Option<String>>,
    #[serde(rename = "type")]
    pub card_type: Option<i16>,
    pub status: Option<bool>,
    pub conditions: Option<Option<Value>>,
    pub rewards: Option<Value>,
    pub limits: Option<Option<Value>>,
    pub special_config: Option<Option<Value>>,
    pub icon: Option<Option<String>>,
    pub background_image: Option<Option<String>>,
    pub theme_color: Option<String>,
    pub sort: Option<i32>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct GiftCardGenerateCodesRequest {
    pub template_id: i64,
    pub count: u32,
    pub prefix: Option<String>,
    pub expires_hours: Option<i64>,
    pub max_usage: Option<i32>,
    #[serde(default)]
    pub download_csv: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardBatchGeneratedDto {
    pub batch_id: String,
    pub count: usize,
    pub message: String,
}

#[derive(Debug, Clone)]
pub enum GiftCardGenerateCodesOutcome {
    Json(GiftCardBatchGeneratedDto),
    Csv(String),
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct GiftCardCodeQuery {
    pub template_id: Option<i64>,
    pub batch_id: Option<String>,
    pub status: Option<i16>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardCodeDto {
    pub id: i64,
    pub template_id: i64,
    pub template_name: String,
    pub code: String,
    pub batch_id: Option<String>,
    pub status: i16,
    pub status_name: String,
    pub user_id: Option<i64>,
    pub user_email: Option<String>,
    #[serde(with = "chrono::serde::ts_seconds_option")]
    pub used_at: Option<DateTime<Utc>>,
    #[serde(with = "chrono::serde::ts_seconds_option")]
    pub expires_at: Option<DateTime<Utc>>,
    pub usage_count: i32,
    pub max_usage: i32,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct GiftCardToggleCodeRequest {
    pub id: i64,
    pub action: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct GiftCardExportCodesQuery {
    pub batch_id: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct GiftCardUpdateCodeRequest {
    pub id: i64,
    pub expires_at: Option<Option<i64>>,
    pub max_usage: Option<i32>,
    pub status: Option<i16>,
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct GiftCardUsageQuery {
    pub template_id: Option<i64>,
    pub user_id: Option<i64>,
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardUsageDto {
    pub id: i64,
    pub code: String,
    pub template_name: String,
    pub user_email: String,
    pub invite_user_email: Option<String>,
    pub rewards_given: Value,
    pub invite_rewards: Option<Value>,
    pub multiplier_applied: f64,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct GiftCardStatisticsQuery {
    pub start_date: Option<String>,
    pub end_date: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardTotalStatsDto {
    pub templates_count: i64,
    pub active_templates_count: i64,
    pub codes_count: i64,
    pub used_codes_count: i64,
    pub usages_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardDailyUsageDto {
    pub date: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardTypeStatDto {
    pub template_name: String,
    pub type_name: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardStatisticsDto {
    pub total_stats: GiftCardTotalStatsDto,
    pub daily_usages: Vec<GiftCardDailyUsageDto>,
    pub type_stats: Vec<GiftCardTypeStatDto>,
}

// =============================================================================
// Ticket, Payment, Notice & Knowledge DTOs
// =============================================================================

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct AdminTicketQuery {
    pub id: Option<i64>,
    pub status: Option<i16>,
    #[serde(default)]
    pub reply_status: Vec<i16>,
    pub email: Option<String>,
    pub current: Option<i64>,
    #[serde(alias = "pageSize")]
    pub page_size: Option<i64>,
    #[serde(default)]
    pub filter: Vec<FilterItem>,
    #[serde(default)]
    pub sort: Vec<SortClause>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminTicketMessageDto {
    pub id: i64,
    pub user_id: i64,
    pub ticket_id: i64,
    pub message: String,
    pub is_me: bool,
    pub is_admin: bool,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminTicketItemDto {
    pub id: i64,
    pub user_id: i64,
    pub subject: String,
    pub level: i16,
    pub status: i16,
    pub reply_status: i16,
    pub last_reply_user_id: Option<i64>,
    pub user: Option<AdminUserDto>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminTicketDetailDto {
    pub id: i64,
    pub user_id: i64,
    pub subject: String,
    pub level: i16,
    pub status: i16,
    pub reply_status: i16,
    pub last_reply_user_id: Option<i64>,
    pub user: Option<AdminUserDto>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub updated_at: DateTime<Utc>,
    pub messages: Vec<AdminTicketMessageDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminTicketPageDto {
    pub data: Vec<AdminTicketItemDto>,
    pub total: i64,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct AdminTicketReplyRequest {
    pub id: i64,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminPaymentDto {
    pub id: i64,
    pub uuid: String,
    pub payment: String,
    pub name: String,
    pub icon: Option<String>,
    pub config: Value,
    pub notify_domain: Option<String>,
    pub notify_url: String,
    pub handling_fee_fixed: Option<i64>,
    pub handling_fee_percent: Option<f64>,
    pub enable: bool,
    pub sort: Option<i32>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct PaymentFormRequest {
    pub payment: String,
    pub id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PaymentFormFieldDto {
    #[serde(rename = "type")]
    pub field_type: String,
    pub label: String,
    pub placeholder: String,
    pub description: String,
    pub value: Value,
    pub options: Vec<Value>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct PaymentSaveRequest {
    pub id: Option<i64>,
    pub name: String,
    pub icon: Option<String>,
    pub payment: String,
    pub config: Value,
    pub notify_domain: Option<String>,
    pub handling_fee_fixed: Option<i64>,
    /// Handling fee percent (0..=100, converted to `handling_fee_percent_bps: i32` via integer math).
    pub handling_fee_percent: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminNoticeDto {
    pub id: i64,
    pub sort: Option<i32>,
    pub title: String,
    pub content: String,
    pub show: bool,
    pub img_url: Option<String>,
    pub tags: Vec<String>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct NoticeSaveRequest {
    pub id: Option<i64>,
    pub title: String,
    pub content: String,
    pub img_url: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub show: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct KnowledgeFetchQuery {
    pub id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AdminKnowledgeDto {
    pub id: i64,
    pub language: String,
    pub category: String,
    pub title: String,
    pub body: String,
    pub sort: Option<i32>,
    pub show: bool,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub created_at: DateTime<Utc>,
    #[serde(with = "chrono::serde::ts_seconds")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct KnowledgeSaveRequest {
    pub id: Option<i64>,
    pub language: String,
    pub category: String,
    pub title: String,
    pub body: String,
    pub show: Option<bool>,
}
