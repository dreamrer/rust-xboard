use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use rand::RngExt;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use sqlx::types::Json;
use utoipa::ToSchema;

use crate::error::{AppError, AppResult};
use crate::models::{GiftCardCode, GiftCardTemplate, GiftCardUsage, Plan, User};
use crate::services::captcha::parse_decimal_to_bps;
use crate::services::guest::{PublicPlanDto, format_public_plan, plan_transfer_to_bytes};
use crate::services::parse_decimal_str_scaled;
use crate::services::traffic_reset::{SOURCE_GIFT_CARD, reset_user_traffic_in_tx};
use crate::settings::SettingService;

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub const CARD_TYPE_GENERAL: i16 = 1;
pub const CARD_TYPE_PLAN: i16 = 2;
pub const CARD_TYPE_MYSTERY: i16 = 3;

pub const CODE_STATUS_UNUSED: i16 = 0;
pub const CODE_STATUS_USED: i16 = 1;
pub const CODE_STATUS_EXPIRED: i16 = 2;
pub const CODE_STATUS_DISABLED: i16 = 3;

pub fn card_type_name(card_type: i16) -> &'static str {
    match card_type {
        CARD_TYPE_GENERAL => "通用礼品卡",
        CARD_TYPE_PLAN => "套餐礼品卡",
        CARD_TYPE_MYSTERY => "盲盒礼品卡",
        _ => "未知类型",
    }
}

pub fn code_status_name(status: i16) -> &'static str {
    match status {
        CODE_STATUS_UNUSED => "未使用",
        CODE_STATUS_USED => "已使用",
        CODE_STATUS_EXPIRED => "已过期",
        CODE_STATUS_DISABLED => "已禁用",
        _ => "未知状态",
    }
}

pub fn card_type_map() -> BTreeMap<i16, String> {
    BTreeMap::from([
        (CARD_TYPE_GENERAL, "通用礼品卡".to_string()),
        (CARD_TYPE_PLAN, "套餐礼品卡".to_string()),
        (CARD_TYPE_MYSTERY, "盲盒礼品卡".to_string()),
    ])
}

// =============================================================================
// DTOs (with utoipa OpenAPI schemas)
// =============================================================================

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct GiftCardCodeRequest {
    pub code: String,
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct GiftCardHistoryQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct GiftCardDetailQuery {
    pub id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardTemplateSummaryDto {
    pub name: String,
    pub description: Option<String>,
    #[serde(rename = "type")]
    pub card_type: i16,
    pub type_name: String,
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_image: Option<String>,
    pub theme_color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardCodeInfoDto {
    pub code: String,
    pub template: GiftCardTemplateSummaryDto,
    pub status: i16,
    pub status_name: String,
    pub expires_at: Option<i64>,
    pub usage_count: i32,
    pub max_usage: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_info: Option<Box<PublicPlanDto>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardCheckResponse {
    pub code_info: GiftCardCodeInfoDto,
    pub reward_preview: Value,
    pub can_redeem: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardRedeemResponse {
    pub message: String,
    pub rewards: Value,
    pub invite_rewards: Option<Value>,
    pub template_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardHistoryItemDto {
    pub id: i64,
    pub code: String,
    pub template_name: String,
    pub template_type: i16,
    pub template_type_name: String,
    pub rewards_given: Value,
    pub invite_rewards: Option<Value>,
    pub multiplier_applied: Value,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardPaginationDto {
    pub current_page: i64,
    pub last_page: i64,
    pub per_page: i64,
    pub total: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardHistoryResponse {
    pub data: Vec<GiftCardHistoryItemDto>,
    pub pagination: GiftCardPaginationDto,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardInviteUserBriefDto {
    pub id: i64,
    pub email: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardUsageDetailDto {
    pub id: i64,
    pub code: String,
    pub template: GiftCardTemplateSummaryDto,
    pub rewards_given: Value,
    pub invite_rewards: Option<Value>,
    pub invite_user: Option<GiftCardInviteUserBriefDto>,
    pub user_level_at_use: Option<i32>,
    pub plan_id_at_use: Option<i64>,
    pub multiplier_applied: Value,
    pub notes: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GiftCardTypesResponse {
    pub types: BTreeMap<i16, String>,
}

// =============================================================================
// Pure Eligibility, Festival Bonus & Reward Calculation Helpers
// =============================================================================

pub fn is_code_available(code: &GiftCardCode, now: DateTime<Utc>) -> bool {
    if code.status == CODE_STATUS_EXPIRED || code.status == CODE_STATUS_DISABLED {
        return false;
    }
    if let Some(exp) = code.expires_at
        && exp < now
    {
        return false;
    }
    code.usage_count < code.max_usage
}

pub fn validate_code_and_template_active(
    template: &GiftCardTemplate,
    code: &GiftCardCode,
    now: DateTime<Utc>,
) -> AppResult<()> {
    if !template.status {
        return Err(AppError::business(400, 400, "该礼品卡类型已停用"));
    }
    if !is_code_available(code, now) {
        return Err(AppError::business(
            400,
            400,
            format!("兑换码不可用：{}", code_status_name(code.status)),
        ));
    }
    Ok(())
}

/// Evaluates user eligibility (`GiftCardTemplate::checkUserConditions` + `checkUsageLimit`).
pub fn check_gift_card_eligibility(
    template: &GiftCardTemplate,
    user: &User,
    has_completed_order: bool,
    user_usage_count: i64,
    last_usage_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> (bool, Option<String>) {
    match template.card_type {
        CARD_TYPE_GENERAL => {
            if let Some(obj) = template.rewards.0.as_object() {
                let requires_plan = obj.get("transfer_enable").is_some_and(|v| !v.is_null())
                    || obj.get("expire_days").is_some_and(|v| !v.is_null())
                    || obj.get("reset_package").is_some_and(|v| !v.is_null());
                if requires_plan && user.plan_id.is_none() {
                    return (false, Some("您不满足此礼品卡的使用条件".to_string()));
                }
            }
        }
        CARD_TYPE_PLAN if user.is_active(now) => {
            return (false, Some("您不满足此礼品卡的使用条件".to_string()));
        }
        _ => {}
    }

    if let Some(ref conds) = template.conditions
        && let Some(obj) = conds.0.as_object()
    {
        if obj
            .get("new_user_only")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            let max_days = obj
                .get("new_user_max_days")
                .and_then(Value::as_i64)
                .unwrap_or(7);
            if user.created_at < now - Duration::days(max_days) {
                return (false, Some("您不满足此礼品卡的使用条件".to_string()));
            }
        }

        if obj
            .get("paid_user_only")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            && !has_completed_order
        {
            return (false, Some("您不满足此礼品卡的使用条件".to_string()));
        }

        if let Some(allowed) = obj.get("allowed_plans").and_then(Value::as_array)
            && let Some(uid_plan) = user.plan_id
        {
            let matched = allowed.iter().any(|v| v.as_i64() == Some(uid_plan));
            if !matched {
                return (false, Some("您不满足此礼品卡的使用条件".to_string()));
            }
        }

        if obj
            .get("require_invite")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            && user.invite_user_id.is_none()
        {
            return (false, Some("您不满足此礼品卡的使用条件".to_string()));
        }
    }

    if let Some(ref limits) = template.limits
        && let Some(obj) = limits.0.as_object()
    {
        if let Some(max_use) = obj.get("max_use_per_user").and_then(Value::as_i64)
            && user_usage_count >= max_use
        {
            return (false, Some("您已达到此礼品卡的使用限制".to_string()));
        }
        if let Some(cooldown_hours) = obj.get("cooldown_hours").and_then(Value::as_i64)
            && let Some(last) = last_usage_at
            && now < last + Duration::hours(cooldown_hours)
        {
            return (false, Some("您已达到此礼品卡的使用限制".to_string()));
        }
    }

    (true, None)
}

/// Computes festival multiplier in basis points (`10000` = `1.00x`) without floating-point drift.
pub fn compute_festival_bonus_bps(template: &GiftCardTemplate, now: DateTime<Utc>) -> i32 {
    let Some(ref special) = template.special_config else {
        return 10_000;
    };
    let Some(obj) = special.0.as_object() else {
        return 10_000;
    };
    let Some(start) = obj.get("start_time").and_then(Value::as_i64) else {
        return 10_000;
    };
    let Some(end) = obj.get("end_time").and_then(Value::as_i64) else {
        return 10_000;
    };
    let ts = now.timestamp();
    if ts < start || ts > end {
        return 10_000;
    }
    match obj.get("festival_bonus") {
        Some(Value::Number(n)) => parse_decimal_to_bps(&n.to_string(), 10_000) as i32,
        Some(Value::String(s)) => parse_decimal_to_bps(s, 10_000) as i32,
        _ => 10_000,
    }
}

/// Formats basis points (`10000` = `1.0`) cleanly as JSON number for `multiplier_applied`.
pub fn format_bps_as_json(bps: i32) -> Value {
    let whole = bps / 10_000;
    let frac = (bps % 10_000).abs();
    if frac == 0 {
        Value::from(whole)
    } else {
        let s = format!("{whole}.{frac:04}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string();
        serde_json::from_str::<Value>(&s).unwrap_or_else(|_| Value::from(whole))
    }
}

/// Calculates actual rewards (mystery box weighted draw + festival bonus in integer bps).
pub fn calculate_actual_rewards(
    template: &GiftCardTemplate,
    now: DateTime<Utc>,
) -> (Value, i32) {
    let mut actual = template
        .rewards
        .0
        .as_object()
        .cloned()
        .unwrap_or_default();

    if template.card_type == CARD_TYPE_MYSTERY
        && let Some(items) = actual
            .get("random_rewards")
            .and_then(Value::as_array)
            .cloned()
    {
        let total_weight: i64 = items
            .iter()
            .filter_map(|item| item.get("weight").and_then(Value::as_i64))
            .filter(|&w| w > 0)
            .sum();
        if total_weight > 0 {
            let pick: i64 = rand::rng().random_range(1..=total_weight);
            let mut acc: i64 = 0;
            for item in &items {
                let w = item.get("weight").and_then(Value::as_i64).unwrap_or(0);
                if w <= 0 {
                    continue;
                }
                acc += w;
                if pick <= acc {
                    if let Some(obj) = item.as_object() {
                        for (k, v) in obj {
                            if k != "weight" {
                                actual.insert(k.clone(), v.clone());
                            }
                        }
                    }
                    break;
                }
            }
        }
    }

    let bonus_bps = compute_festival_bonus_bps(template, now);
    if bonus_bps > 10_000 {
        let scalable_keys = [
            "balance",
            "transfer_enable",
            "device_limit",
            "expire_days",
            "plan_validity_days",
        ];
        for key in scalable_keys {
            if let Some(v) = actual.get(key).and_then(Value::as_i64)
                && v > 0
            {
                let scaled = ((i128::from(v) * i128::from(bonus_bps)) / 10_000) as i64;
                actual.insert(key.to_string(), json!(scaled));
            }
        }
    }

    (Value::Object(actual), bonus_bps)
}

/// Parses `invite_reward_rate` (e.g. `0.2` or `"0.2"`) into basis points (`2000` = `20%`).
pub fn parse_invite_reward_rate_bps(rewards: &Value) -> Option<i64> {
    let val = rewards.get("invite_reward_rate")?;
    match val {
        Value::Number(n) => parse_decimal_str_scaled(&n.to_string(), 4),
        Value::String(s) => parse_decimal_str_scaled(s, 4),
        _ => None,
    }
}

pub fn mask_gift_code(code: &str) -> String {
    let prefix: String = code.chars().take(8).collect();
    format!("{prefix}****")
}

pub fn mask_email_short(email: &str) -> String {
    let prefix: String = email.chars().take(3).collect();
    format!("{prefix}***@***")
}

// =============================================================================
// Store Trait & PostgreSQL Implementation (`SELECT ... FOR UPDATE`)
// =============================================================================

pub struct GiftCardCheckSnapshot {
    pub code: GiftCardCode,
    pub template: GiftCardTemplate,
    pub user: User,
    pub has_completed_order: bool,
    pub user_usage_count: i64,
    pub last_usage_at: Option<DateTime<Utc>>,
    pub reward_plan: Option<Plan>,
}

pub struct GiftCardUsageRow {
    pub usage: GiftCardUsage,
    pub code: Option<GiftCardCode>,
    pub template: Option<GiftCardTemplate>,
    pub invite_user: Option<User>,
}

pub trait GiftCardStore: Send + Sync {
    fn load_check_snapshot(
        &self,
        user_id: i64,
        code: &str,
    ) -> BoxFuture<'_, AppResult<GiftCardCheckSnapshot>>;

    fn redeem_tx(
        &self,
        user_id: i64,
        code: String,
        ip_address: Option<String>,
        user_agent: Option<String>,
        system_reset_method: i16,
        now: DateTime<Utc>,
    ) -> BoxFuture<'_, AppResult<GiftCardRedeemResponse>>;

    fn list_user_history(
        &self,
        user_id: i64,
        page: i64,
        per_page: i64,
    ) -> BoxFuture<'_, AppResult<(Vec<GiftCardUsageRow>, i64)>>;

    fn find_user_usage_detail(
        &self,
        user_id: i64,
        usage_id: i64,
    ) -> BoxFuture<'_, AppResult<Option<GiftCardUsageRow>>>;
}

/// Production PostgreSQL `GiftCardStore` with strict `SELECT ... FOR UPDATE` row locking.
pub struct PgGiftCardStore {
    db: PgPool,
}

impl PgGiftCardStore {
    pub fn new(db: PgPool) -> Self {
        Self { db }
    }
}

impl GiftCardStore for PgGiftCardStore {
    fn load_check_snapshot(
        &self,
        user_id: i64,
        code_str: &str,
    ) -> BoxFuture<'_, AppResult<GiftCardCheckSnapshot>> {
        let code_str = code_str.to_string();
        Box::pin(async move {
            let code: GiftCardCode =
                sqlx::query_as("SELECT * FROM v2_gift_card_code WHERE code = $1")
                    .bind(&code_str)
                    .fetch_optional(&self.db)
                    .await?
                    .ok_or_else(|| AppError::business(400, 400, "兑换码不存在"))?;

            let template: GiftCardTemplate =
                sqlx::query_as("SELECT * FROM v2_gift_card_template WHERE id = $1")
                    .bind(code.template_id)
                    .fetch_optional(&self.db)
                    .await?
                    .ok_or_else(|| AppError::business(400, 400, "该礼品卡类型不存在"))?;

            let user: User = sqlx::query_as("SELECT * FROM v2_user WHERE id = $1")
                .bind(user_id)
                .fetch_optional(&self.db)
                .await?
                .ok_or_else(|| AppError::business(400, 400, "用户信息未提供"))?;

            let has_completed_order: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM v2_order WHERE user_id = $1 AND status = 3)",
            )
            .bind(user_id)
            .fetch_one(&self.db)
            .await?;

            let user_usage_count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*)::bigint FROM v2_gift_card_usage WHERE template_id = $1 AND user_id = $2",
            )
            .bind(template.id)
            .bind(user_id)
            .fetch_one(&self.db)
            .await?;

            let last_usage_at: Option<DateTime<Utc>> = sqlx::query_scalar(
                r#"
                SELECT created_at FROM v2_gift_card_usage
                WHERE template_id = $1 AND user_id = $2
                ORDER BY created_at DESC LIMIT 1
                "#,
            )
            .bind(template.id)
            .bind(user_id)
            .fetch_optional(&self.db)
            .await?;

            let reward_plan = if template.card_type == CARD_TYPE_PLAN
                && let Some(pid) = template.rewards.0.get("plan_id").and_then(Value::as_i64)
            {
                sqlx::query_as::<_, Plan>("SELECT * FROM v2_plan WHERE id = $1")
                    .bind(pid)
                    .fetch_optional(&self.db)
                    .await?
            } else {
                None
            };

            Ok(GiftCardCheckSnapshot {
                code,
                template,
                user,
                has_completed_order,
                user_usage_count,
                last_usage_at,
                reward_plan,
            })
        })
    }

    fn redeem_tx(
        &self,
        user_id: i64,
        code_str: String,
        ip_address: Option<String>,
        user_agent: Option<String>,
        system_reset_method: i16,
        now: DateTime<Utc>,
    ) -> BoxFuture<'_, AppResult<GiftCardRedeemResponse>> {
        Box::pin(async move {
            let mut tx = self.db.begin().await?;

            // Global lock order: v2_gift_card_code -> v2_gift_card_template -> v2_user (ordered by id ASC)
            let code: GiftCardCode =
                sqlx::query_as("SELECT * FROM v2_gift_card_code WHERE code = $1 FOR UPDATE")
                    .bind(&code_str)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or_else(|| AppError::business(400, 400, "兑换码不存在"))?;

            let template: GiftCardTemplate =
                sqlx::query_as("SELECT * FROM v2_gift_card_template WHERE id = $1 FOR UPDATE")
                    .bind(code.template_id)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or_else(|| AppError::business(400, 400, "该礼品卡类型不存在"))?;

            let mut user: User =
                sqlx::query_as("SELECT * FROM v2_user WHERE id = $1 FOR UPDATE")
                    .bind(user_id)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or_else(|| AppError::business(400, 400, "用户信息未提供"))?;

            validate_code_and_template_active(&template, &code, now)?;

            let has_completed_order: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM v2_order WHERE user_id = $1 AND status = 3)",
            )
            .bind(user.id)
            .fetch_one(&mut *tx)
            .await?;

            let user_usage_count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*)::bigint FROM v2_gift_card_usage WHERE template_id = $1 AND user_id = $2",
            )
            .bind(template.id)
            .bind(user.id)
            .fetch_one(&mut *tx)
            .await?;

            let last_usage_at: Option<DateTime<Utc>> = sqlx::query_scalar(
                r#"
                SELECT created_at FROM v2_gift_card_usage
                WHERE template_id = $1 AND user_id = $2
                ORDER BY created_at DESC LIMIT 1
                "#,
            )
            .bind(template.id)
            .bind(user.id)
            .fetch_optional(&mut *tx)
            .await?;

            let (can_redeem, reason) = check_gift_card_eligibility(
                &template,
                &user,
                has_completed_order,
                user_usage_count,
                last_usage_at,
                now,
            );
            if !can_redeem {
                return Err(AppError::business(
                    400,
                    400,
                    reason.unwrap_or_else(|| "您不满足此礼品卡的使用条件".to_string()),
                ));
            }

            let (actual_rewards, multiplier_bps) = calculate_actual_rewards(&template, now);

            // Apply rewards to user
            if let Some(bal) = actual_rewards.get("balance").and_then(Value::as_i64)
                && bal > 0
            {
                user.balance = user.balance.saturating_add(bal);
            }
            if let Some(tf) = actual_rewards.get("transfer_enable").and_then(Value::as_i64)
                && tf > 0
            {
                user.transfer_enable = user.transfer_enable.saturating_add(tf);
            }
            if let Some(dev) = actual_rewards.get("device_limit").and_then(Value::as_i64)
                && dev > 0
            {
                user.device_limit = Some(
                    user.device_limit
                        .unwrap_or(0)
                        .saturating_add(dev as i32),
                );
            }
            if actual_rewards
                .get("reset_package")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                && let Some(curr_pid) = user.plan_id
            {
                let curr_plan: Option<Plan> =
                    sqlx::query_as("SELECT * FROM v2_plan WHERE id = $1")
                        .bind(curr_pid)
                        .fetch_optional(&mut *tx)
                        .await?;
                reset_user_traffic_in_tx(
                    &mut tx,
                    &mut user,
                    curr_plan.as_ref(),
                    system_reset_method,
                    SOURCE_GIFT_CARD,
                    now,
                )
                .await?;
            }

            if let Some(plan_id) = actual_rewards.get("plan_id").and_then(Value::as_i64) {
                let maybe_plan: Option<Plan> =
                    sqlx::query_as("SELECT * FROM v2_plan WHERE id = $1")
                        .bind(plan_id)
                        .fetch_optional(&mut *tx)
                        .await?;
                if let Some(plan) = maybe_plan {
                    user.plan_id = Some(plan.id);
                    user.group_id = plan.group_id;
                    user.transfer_enable = plan_transfer_to_bytes(plan.transfer_enable);
                    user.speed_limit = plan.speed_limit;
                    user.device_limit = plan.device_limit;
                    let validity_days = actual_rewards
                        .get("plan_validity_days")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    if validity_days > 0 {
                        let base = user.expired_at.unwrap_or(now).max(now);
                        user.expired_at = Some(base + Duration::days(validity_days));
                    }
                }
            } else if let Some(days) = actual_rewards.get("expire_days").and_then(Value::as_i64)
                && days > 0
            {
                let base = user.expired_at.unwrap_or(now).max(now);
                user.expired_at = Some(base + Duration::days(days));
            }

            let user_level_at_use: Option<i32> = if let Some(pid) = user.plan_id {
                sqlx::query_scalar("SELECT sort FROM v2_plan WHERE id = $1")
                    .bind(pid)
                    .fetch_optional(&mut *tx)
                    .await?
                    .flatten()
            } else {
                None
            };

            sqlx::query(
                r#"
                UPDATE v2_user
                SET balance = $1,
                    u = $2,
                    d = $3,
                    transfer_enable = $4,
                    plan_id = $5,
                    group_id = $6,
                    expired_at = $7,
                    speed_limit = $8,
                    device_limit = $9,
                    next_reset_at = $10,
                    last_reset_at = $11,
                    reset_count = $12,
                    updated_at = $13
                WHERE id = $14
                "#,
            )
            .bind(user.balance)
            .bind(user.u)
            .bind(user.d)
            .bind(user.transfer_enable)
            .bind(user.plan_id)
            .bind(user.group_id)
            .bind(user.expired_at)
            .bind(user.speed_limit)
            .bind(user.device_limit)
            .bind(user.next_reset_at)
            .bind(user.last_reset_at)
            .bind(user.reset_count)
            .bind(now)
            .bind(user.id)
            .execute(&mut *tx)
            .await?;

            // Optional invite rewards for inviter (avoid self-deadlock if invite_user_id == user.id)
            let mut invite_rewards: Option<Value> = None;
            if let Some(inviter_id) = user.invite_user_id
                && inviter_id != user.id
                && let Some(rate_bps) = parse_invite_reward_rate_bps(&actual_rewards)
                && rate_bps > 0
            {
                let maybe_inviter: Option<User> =
                    sqlx::query_as("SELECT * FROM v2_user WHERE id = $1 FOR UPDATE")
                        .bind(inviter_id)
                        .fetch_optional(&mut *tx)
                        .await?;
                if let Some(mut inviter) = maybe_inviter {
                    let mut inv_map = Map::new();
                    if let Some(bal) = actual_rewards.get("balance").and_then(Value::as_i64)
                        && bal > 0
                    {
                        let inv_bal = ((i128::from(bal) * i128::from(rate_bps)) / 10_000) as i64;
                        if inv_bal > 0 {
                            inviter.balance = inviter.balance.saturating_add(inv_bal);
                            inv_map.insert("balance".to_string(), json!(inv_bal));
                        }
                    }
                    if let Some(tf) = actual_rewards.get("transfer_enable").and_then(Value::as_i64)
                        && tf > 0
                    {
                        let inv_tf = ((i128::from(tf) * i128::from(rate_bps)) / 10_000) as i64;
                        if inv_tf > 0 {
                            inviter.transfer_enable =
                                inviter.transfer_enable.saturating_add(inv_tf);
                            inv_map.insert("transfer_enable".to_string(), json!(inv_tf));
                        }
                    }
                    if !inv_map.is_empty() {
                        sqlx::query(
                            r#"
                            UPDATE v2_user
                            SET balance = $1, transfer_enable = $2, updated_at = $3
                            WHERE id = $4
                            "#,
                        )
                        .bind(inviter.balance)
                        .bind(inviter.transfer_enable)
                        .bind(now)
                        .bind(inviter.id)
                        .execute(&mut *tx)
                        .await?;
                        invite_rewards = Some(Value::Object(inv_map));
                    }
                }
            }

            let actual_rewards_for_code = if template.card_type == CARD_TYPE_MYSTERY {
                Some(Json(actual_rewards.clone()))
            } else {
                code.actual_rewards.clone()
            };

            let code_upd = sqlx::query(
                r#"
                UPDATE v2_gift_card_code
                SET status = $1,
                    user_id = $2,
                    used_at = $3,
                    usage_count = usage_count + 1,
                    actual_rewards = $4,
                    updated_at = $3
                WHERE id = $5 AND usage_count < max_usage
                "#,
            )
            .bind(CODE_STATUS_USED)
            .bind(user.id)
            .bind(now)
            .bind(actual_rewards_for_code)
            .bind(code.id)
            .execute(&mut *tx)
            .await?;

            if code_upd.rows_affected() != 1 {
                return Err(AppError::business(400, 400, "兑换码不可用：已使用"));
            }

            sqlx::query(
                r#"
                INSERT INTO v2_gift_card_usage (
                    code_id, template_id, user_id, invite_user_id,
                    rewards_given, invite_rewards, user_level_at_use,
                    plan_id_at_use, multiplier_bps, ip_address, user_agent, notes, created_at
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, NULL, $12)
                "#,
            )
            .bind(code.id)
            .bind(template.id)
            .bind(user.id)
            .bind(user.invite_user_id)
            .bind(Json(actual_rewards.clone()))
            .bind(invite_rewards.clone().map(Json))
            .bind(user_level_at_use)
            .bind(user.plan_id)
            .bind(multiplier_bps)
            .bind(ip_address.as_deref())
            .bind(user_agent.as_deref())
            .bind(now)
            .execute(&mut *tx)
            .await?;

            tx.commit().await?;

            Ok(GiftCardRedeemResponse {
                message: "兑换成功！".to_string(),
                rewards: actual_rewards,
                invite_rewards,
                template_name: template.name,
            })
        })
    }

    fn list_user_history(
        &self,
        user_id: i64,
        page: i64,
        per_page: i64,
    ) -> BoxFuture<'_, AppResult<(Vec<GiftCardUsageRow>, i64)>> {
        Box::pin(async move {
            let total: i64 = sqlx::query_scalar(
                "SELECT COUNT(*)::bigint FROM v2_gift_card_usage WHERE user_id = $1",
            )
            .bind(user_id)
            .fetch_one(&self.db)
            .await?;

            let safe_per_page = per_page.clamp(1, 200);
            let offset = page.max(1).saturating_sub(1).saturating_mul(safe_per_page);
            let usages: Vec<GiftCardUsage> = sqlx::query_as(
                r#"
                SELECT * FROM v2_gift_card_usage
                WHERE user_id = $1
                ORDER BY created_at DESC, id DESC
                LIMIT $2 OFFSET $3
                "#,
            )
            .bind(user_id)
            .bind(safe_per_page)
            .bind(offset)
            .fetch_all(&self.db)
            .await?;

            if usages.is_empty() {
                return Ok((Vec::new(), total));
            }

            let mut code_ids: Vec<i64> = usages.iter().map(|u| u.code_id).collect();
            code_ids.sort_unstable();
            code_ids.dedup();
            let codes: Vec<GiftCardCode> =
                sqlx::query_as("SELECT * FROM v2_gift_card_code WHERE id = ANY($1)")
                    .bind(&code_ids)
                    .fetch_all(&self.db)
                    .await?;
            let code_map: std::collections::HashMap<i64, GiftCardCode> =
                codes.into_iter().map(|c| (c.id, c)).collect();

            let mut template_ids: Vec<i64> = usages.iter().map(|u| u.template_id).collect();
            template_ids.sort_unstable();
            template_ids.dedup();
            let templates: Vec<GiftCardTemplate> =
                sqlx::query_as("SELECT * FROM v2_gift_card_template WHERE id = ANY($1)")
                    .bind(&template_ids)
                    .fetch_all(&self.db)
                    .await?;
            let template_map: std::collections::HashMap<i64, GiftCardTemplate> =
                templates.into_iter().map(|t| (t.id, t)).collect();

            let mut out = Vec::with_capacity(usages.len());
            for usage in usages {
                let code = code_map.get(&usage.code_id).cloned();
                let template = template_map.get(&usage.template_id).cloned();
                out.push(GiftCardUsageRow {
                    usage,
                    code,
                    template,
                    invite_user: None,
                });
            }
            Ok((out, total))
        })
    }

    fn find_user_usage_detail(
        &self,
        user_id: i64,
        usage_id: i64,
    ) -> BoxFuture<'_, AppResult<Option<GiftCardUsageRow>>> {
        Box::pin(async move {
            let Some(usage): Option<GiftCardUsage> = sqlx::query_as(
                "SELECT * FROM v2_gift_card_usage WHERE user_id = $1 AND id = $2",
            )
            .bind(user_id)
            .bind(usage_id)
            .fetch_optional(&self.db)
            .await?
            else {
                return Ok(None);
            };

            let code: Option<GiftCardCode> =
                sqlx::query_as("SELECT * FROM v2_gift_card_code WHERE id = $1")
                    .bind(usage.code_id)
                    .fetch_optional(&self.db)
                    .await?;
            let template: Option<GiftCardTemplate> =
                sqlx::query_as("SELECT * FROM v2_gift_card_template WHERE id = $1")
                    .bind(usage.template_id)
                    .fetch_optional(&self.db)
                    .await?;
            let invite_user: Option<User> = if let Some(inv_id) = usage.invite_user_id {
                sqlx::query_as("SELECT * FROM v2_user WHERE id = $1")
                    .bind(inv_id)
                    .fetch_optional(&self.db)
                    .await?
            } else {
                None
            };

            Ok(Some(GiftCardUsageRow {
                usage,
                code,
                template,
                invite_user,
            }))
        })
    }
}

// =============================================================================
// GiftCardService
// =============================================================================

#[derive(Clone)]
pub struct GiftCardService {
    settings: SettingService,
    store: Arc<dyn GiftCardStore>,
}

impl GiftCardService {
    pub fn new(settings: SettingService, store: Arc<dyn GiftCardStore>) -> Self {
        Self { settings, store }
    }

    pub fn from_pg(db: PgPool, settings: SettingService) -> Self {
        Self::new(settings, Arc::new(PgGiftCardStore::new(db)))
    }

    /// Implements `V1\User\GiftCardController@check`.
    pub async fn check(&self, user_id: i64, raw_code: &str) -> AppResult<GiftCardCheckResponse> {
        let code = raw_code.trim();
        if code.is_empty() {
            return Err(AppError::validation("请输入兑换码"));
        }
        let now = Utc::now();
        let snap = self.store.load_check_snapshot(user_id, code).await?;
        validate_code_and_template_active(&snap.template, &snap.code, now)?;

        let (can_redeem, reason) = check_gift_card_eligibility(
            &snap.template,
            &snap.user,
            snap.has_completed_order,
            snap.user_usage_count,
            snap.last_usage_at,
            now,
        );
        let (reward_preview, _) = calculate_actual_rewards(&snap.template, now);
        let system_reset = self.settings.get_i64("reset_traffic_method", 1).await? as i16;

        let code_info = GiftCardCodeInfoDto {
            code: snap.code.code,
            template: GiftCardTemplateSummaryDto {
                name: snap.template.name,
                description: snap.template.description,
                card_type: snap.template.card_type,
                type_name: card_type_name(snap.template.card_type).to_string(),
                icon: snap.template.icon,
                background_image: snap.template.background_image,
                theme_color: snap.template.theme_color,
            },
            status: snap.code.status,
            status_name: code_status_name(snap.code.status).to_string(),
            expires_at: snap.code.expires_at.map(|t| t.timestamp()),
            usage_count: snap.code.usage_count,
            max_usage: snap.code.max_usage,
            plan_info: snap
                .reward_plan
                .as_ref()
                .map(|p| Box::new(format_public_plan(p, system_reset))),
        };

        Ok(GiftCardCheckResponse {
            code_info,
            reward_preview,
            can_redeem,
            reason,
        })
    }

    /// Implements `V1\User\GiftCardController@redeem`.
    pub async fn redeem(
        &self,
        user_id: i64,
        raw_code: &str,
        ip_address: Option<String>,
        user_agent: Option<String>,
    ) -> AppResult<GiftCardRedeemResponse> {
        let code = raw_code.trim();
        let len = code.chars().count();
        if !(8..=32).contains(&len) {
            return Err(AppError::validation(if len < 8 {
                "兑换码长度不能少于8位"
            } else {
                "兑换码长度不能超过32位"
            }));
        }
        let system_reset = self.settings.get_i64("reset_traffic_method", 1).await? as i16;
        self.store
            .redeem_tx(
                user_id,
                code.to_string(),
                ip_address,
                user_agent,
                system_reset,
                Utc::now(),
            )
            .await
    }

    /// Implements `V1\User\GiftCardController@history`.
    pub async fn history(
        &self,
        user_id: i64,
        page: i64,
        per_page: i64,
    ) -> AppResult<GiftCardHistoryResponse> {
        let safe_page = page.max(1);
        let safe_per_page = per_page.clamp(1, 100);
        let (rows, total) = self
            .store
            .list_user_history(user_id, safe_page, safe_per_page)
            .await?;

        let data = rows
            .into_iter()
            .map(|r| {
                let tmpl_type = r.template.as_ref().map(|t| t.card_type).unwrap_or(0);
                GiftCardHistoryItemDto {
                    id: r.usage.id,
                    code: r
                        .code
                        .as_ref()
                        .map(|c| mask_gift_code(&c.code))
                        .unwrap_or_default(),
                    template_name: r.template.as_ref().map(|t| t.name.clone()).unwrap_or_default(),
                    template_type: tmpl_type,
                    template_type_name: card_type_name(tmpl_type).to_string(),
                    rewards_given: r.usage.rewards_given.0,
                    invite_rewards: r.usage.invite_rewards.map(|j| j.0),
                    multiplier_applied: format_bps_as_json(r.usage.multiplier_bps),
                    created_at: r.usage.created_at.timestamp(),
                }
            })
            .collect();

        let last_page = ((total + safe_per_page - 1) / safe_per_page).max(1);
        Ok(GiftCardHistoryResponse {
            data,
            pagination: GiftCardPaginationDto {
                current_page: safe_page,
                last_page,
                per_page: safe_per_page,
                total,
            },
        })
    }

    /// Implements `V1\User\GiftCardController@detail`.
    pub async fn detail(&self, user_id: i64, usage_id: i64) -> AppResult<GiftCardUsageDetailDto> {
        let row = self
            .store
            .find_user_usage_detail(user_id, usage_id)
            .await?
            .ok_or_else(|| AppError::NotFound("记录不存在".to_string()))?;

        let tmpl = row.template.as_ref();
        let tmpl_type = tmpl.map(|t| t.card_type).unwrap_or(0);

        Ok(GiftCardUsageDetailDto {
            id: row.usage.id,
            code: row.code.map(|c| c.code).unwrap_or_default(),
            template: GiftCardTemplateSummaryDto {
                name: tmpl.map(|t| t.name.clone()).unwrap_or_default(),
                description: tmpl.and_then(|t| t.description.clone()),
                card_type: tmpl_type,
                type_name: card_type_name(tmpl_type).to_string(),
                icon: tmpl.and_then(|t| t.icon.clone()),
                background_image: None,
                theme_color: tmpl
                    .map(|t| t.theme_color.clone())
                    .unwrap_or_else(|| "#1890ff".to_string()),
            },
            rewards_given: row.usage.rewards_given.0,
            invite_rewards: row.usage.invite_rewards.map(|j| j.0),
            invite_user: row.invite_user.map(|u| GiftCardInviteUserBriefDto {
                id: u.id,
                email: mask_email_short(&u.email),
            }),
            user_level_at_use: row.usage.user_level_at_use,
            plan_id_at_use: row.usage.plan_id_at_use,
            multiplier_applied: format_bps_as_json(row.usage.multiplier_bps),
            notes: row.usage.notes,
            created_at: row.usage.created_at.timestamp(),
        })
    }

    /// Implements `V1\User\GiftCardController@types`.
    pub fn types(&self) -> GiftCardTypesResponse {
        GiftCardTypesResponse {
            types: card_type_map(),
        }
    }
}
