use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::{DateTime, Datelike, Duration, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use tracing::{error, info, warn};
use utoipa::ToSchema;

use crate::db::pg_kv_set_nx;
use crate::error::{AppError, AppResult};
use crate::models::{Order, Plan, PlanPeriod, Ticket, TicketMessage, User};
use crate::redis_pool::RuntimeRedisCache;
use crate::services::mail::{MailService, SendMailRequest};
use crate::services::random_hex_32;
use crate::services::telegram::TelegramTicketReplier;
use crate::services::traffic_reset::{
    SOURCE_ORDER, calculate_next_reset_time, reset_user_traffic_in_tx,
};
use crate::services::traffic_reset_admin::{TrafficResetService, days_in_month};
use crate::settings::SettingService;

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub const COMMISSION_STATUS_PENDING: i16 = 0;
pub const COMMISSION_STATUS_ISSUING: i16 = 1;
pub const COMMISSION_STATUS_VALID: i16 = 2;
pub const COMMISSION_STATUS_INVALID: i16 = 3;

/// Validates legal admin state transitions for `v2_order.commission_status`.
///
/// Rules:
/// - Only targets `0` (pending), `1` (issuing/approved), and `3` (invalid/rejected) are allowed
///   via admin action; `2` (valid/settled) is reserved exclusively for the settlement transaction.
/// - Once an order has reached `2` (valid/settled), has non-zero `actual_commission_balance`, or
///   already has any `v2_commission_log` row, its commission state is terminal and immutable.
/// - Approving (`0 -> 1`) is restricted to `COMPLETED` orders with an inviter and positive
///   `commission_balance`.
pub fn validate_admin_commission_transition(
    order: &Order,
    target_status: i16,
    has_existing_commission_log: bool,
) -> AppResult<()> {
    if !matches!(
        target_status,
        COMMISSION_STATUS_PENDING | COMMISSION_STATUS_ISSUING | COMMISSION_STATUS_INVALID
    ) {
        return Err(AppError::validation(
            "非法的目标佣金状态（仅支持 0=待确认、1=发放中、3=已驳回）",
        ));
    }

    if order.commission_status == COMMISSION_STATUS_VALID
        || has_existing_commission_log
        || order.actual_commission_balance.unwrap_or(0) > 0
    {
        return Err(AppError::business(
            409,
            409,
            "该订单佣金已发放，不可重复修改状态",
        ));
    }

    match (order.commission_status, target_status) {
        (COMMISSION_STATUS_PENDING, COMMISSION_STATUS_ISSUING) => {
            if order.status != Order::STATUS_COMPLETED {
                return Err(AppError::business(
                    400,
                    400,
                    "仅已完成订单可批准佣金发放",
                ));
            }
            if order.invite_user_id.is_none() || order.commission_balance <= 0 {
                return Err(AppError::business(
                    400,
                    400,
                    "该订单无有效邀请返佣金额，无法批准发放",
                ));
            }
            Ok(())
        }
        (COMMISSION_STATUS_PENDING, COMMISSION_STATUS_INVALID)
        | (COMMISSION_STATUS_ISSUING, COMMISSION_STATUS_INVALID) => Ok(()),
        (COMMISSION_STATUS_INVALID, COMMISSION_STATUS_PENDING) => {
            if order.status != Order::STATUS_COMPLETED {
                return Err(AppError::business(
                    400,
                    400,
                    "仅已完成订单可恢复待确认佣金状态",
                ));
            }
            Ok(())
        }
        _ => Err(AppError::business(409, 409, "非法的佣金状态流转")),
    }
}

pub const TICKET_STATUS_OPEN: i16 = 0;
pub const TICKET_STATUS_CLOSED: i16 = 1;
pub const TICKET_REPLY_WAITING: i16 = 0;
pub const TICKET_REPLY_REPLIED: i16 = 1;

pub fn period_months(period: PlanPeriod) -> Option<u32> {
    match period {
        PlanPeriod::Monthly => Some(1),
        PlanPeriod::Quarterly => Some(3),
        PlanPeriod::HalfYearly => Some(6),
        PlanPeriod::Yearly => Some(12),
        PlanPeriod::TwoYearly => Some(24),
        PlanPeriod::ThreeYearly => Some(36),
        PlanPeriod::Onetime | PlanPeriod::ResetTraffic => None,
    }
}

pub fn add_calendar_months(base: DateTime<Utc>, months: u32) -> DateTime<Utc> {
    let total_m = (base.month() - 1) + months;
    let target_y = base.year() + i32::try_from(total_m / 12).unwrap_or(0);
    let target_m = (total_m % 12) + 1;
    let max_d = days_in_month(target_y, target_m);
    let target_d = base.day().min(max_d);
    Utc.with_ymd_and_hms(
        target_y,
        target_m,
        target_d,
        base.hour(),
        base.minute(),
        base.second(),
    )
    .single()
    .unwrap_or(base + Duration::days(i64::from(months) * 30))
}

pub fn compute_percentage_cents(amount_cents: i64, percent: i64) -> i64 {
    if amount_cents <= 0 || percent <= 0 {
        return 0;
    }
    let scaled = (i128::from(amount_cents) * i128::from(percent)) / 100;
    i64::try_from(scaled).unwrap_or(i64::MAX)
}

pub fn to_legacy_period(period: &str) -> &'static str {
    match PlanPeriod::parse_flexible(period) {
        Some(PlanPeriod::Monthly) => "month_price",
        Some(PlanPeriod::Quarterly) => "quarter_price",
        Some(PlanPeriod::HalfYearly) => "half_year_price",
        Some(PlanPeriod::Yearly) => "year_price",
        Some(PlanPeriod::TwoYearly) => "two_year_price",
        Some(PlanPeriod::ThreeYearly) => "three_year_price",
        Some(PlanPeriod::Onetime) => "onetime_price",
        Some(PlanPeriod::ResetTraffic) => "reset_price",
        None => "month_price",
    }
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct AdminOrderAssignRequest {
    pub email: String,
    pub plan_id: i64,
    pub period: String,
    pub total_amount: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewAssignedOrder {
    pub invite_user_id: Option<i64>,
    pub user_id: i64,
    pub plan_id: i64,
    pub order_type: i16,
    pub period: String,
    pub trade_no: String,
    pub total_amount: i64,
    pub commission_balance: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OrderCheckReport {
    pub cancelled_timeout: usize,
    pub opened_processing: usize,
    pub errors: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CommissionSettlementReport {
    pub auto_checked_orders: u64,
    pub settled_orders: usize,
    pub total_payout_cents: i64,
    pub errors: usize,
}

#[derive(Debug, Clone)]
pub struct CommissionPayoutEntry {
    pub inviter_id: i64,
    pub amount_cents: i64,
}

#[derive(Debug, Clone, Copy)]
pub struct AdminOrderOpenPolicy {
    pub system_reset_method: i16,
    pub new_order_event_id: i64,
    pub renew_order_event_id: i64,
    pub change_order_event_id: i64,
}

pub trait AdminOpsStore: Send + Sync {
    // --- Orders & Commissions ---
    fn find_order_by_trade_no(&self, trade_no: &str) -> BoxFuture<'_, AppResult<Option<Order>>>;
    fn find_user_by_email(&self, normalized_email: &str) -> BoxFuture<'_, AppResult<Option<User>>>;
    fn find_user_by_id(&self, user_id: i64) -> BoxFuture<'_, AppResult<Option<User>>>;
    fn find_users_by_ids(
        &self,
        user_ids: &[i64],
    ) -> BoxFuture<'_, AppResult<HashMap<i64, User>>> {
        let ids = user_ids.to_vec();
        Box::pin(async move {
            let mut out = HashMap::with_capacity(ids.len());
            for uid in ids {
                if let Some(u) = self.find_user_by_id(uid).await? {
                    out.insert(uid, u);
                }
            }
            Ok(out)
        })
    }
    fn find_plan_by_id(&self, plan_id: i64) -> BoxFuture<'_, AppResult<Option<Plan>>>;
    fn has_incomplete_order(&self, user_id: i64) -> BoxFuture<'_, AppResult<bool>>;
    fn has_valid_paid_order(&self, user_id: i64) -> BoxFuture<'_, AppResult<bool>>;
    fn insert_assigned_order(&self, spec: &NewAssignedOrder) -> BoxFuture<'_, AppResult<Order>>;

    fn mark_order_processing_tx(
        &self,
        trade_no: &str,
        callback_no: Option<&str>,
        manual_paid: bool,
        paid_at: DateTime<Utc>,
    ) -> BoxFuture<'_, AppResult<Option<Order>>>;

    #[allow(clippy::type_complexity)]
    fn open_order_tx(
        &self,
        trade_no: &str,
        now: DateTime<Utc>,
        policy: AdminOrderOpenPolicy,
    ) -> BoxFuture<'_, AppResult<Option<(Order, User, Plan)>>>;

    fn cancel_order_tx(&self, trade_no: &str) -> BoxFuture<'_, AppResult<bool>>;
    fn list_open_or_pending_orders(&self, limit: i64) -> BoxFuture<'_, AppResult<Vec<Order>>>;
    /// Lists only orders that actually need action right now: `status = 1` (processing)
    /// or `status = 0` with `created_at <= pending_cutoff` (expired pending), preventing
    /// fresh pending orders from starving the batch budget.
    fn list_actionable_orders(
        &self,
        pending_cutoff: DateTime<Utc>,
        limit: i64,
    ) -> BoxFuture<'_, AppResult<Vec<Order>>> {
        Box::pin(async move {
            let orders = self.list_open_or_pending_orders(limit).await?;
            Ok(orders
                .into_iter()
                .filter(|o| {
                    o.status == Order::STATUS_PROCESSING
                        || (o.status == Order::STATUS_PENDING && o.created_at <= pending_cutoff)
                })
                .collect())
        })
    }
    fn promote_due_commissions(&self, cutoff: DateTime<Utc>) -> BoxFuture<'_, AppResult<u64>>;
    fn list_issuing_commission_orders(&self, limit: i64) -> BoxFuture<'_, AppResult<Vec<Order>>>;

    fn settle_single_order_commission_tx(
        &self,
        order_id: i64,
        payouts: &[CommissionPayoutEntry],
        credit_to_balance: bool,
    ) -> BoxFuture<'_, AppResult<i64>>;

    // --- Admin Tickets ---
    fn find_ticket(&self, ticket_id: i64) -> BoxFuture<'_, AppResult<Option<Ticket>>>;
    fn add_ticket_reply_tx(
        &self,
        ticket_id: i64,
        replier_user_id: i64,
        message: &str,
        is_admin_reply: bool,
    ) -> BoxFuture<'_, AppResult<(Ticket, TicketMessage)>>;
    fn close_ticket_admin(&self, ticket_id: i64) -> BoxFuture<'_, AppResult<bool>>;
    fn close_stale_replied_tickets(&self, cutoff: DateTime<Utc>) -> BoxFuture<'_, AppResult<u64>>;
    fn acquire_ticket_email_throttle(&self, user_id: i64) -> BoxFuture<'_, AppResult<bool>>;
}

pub struct PgRedisAdminOpsStore {
    db: PgPool,
}

impl PgRedisAdminOpsStore {
    pub fn new(db: PgPool) -> Self {
        Self { db }
    }
}

impl AdminOpsStore for PgRedisAdminOpsStore {
    fn find_order_by_trade_no(&self, trade_no: &str) -> BoxFuture<'_, AppResult<Option<Order>>> {
        let tno = trade_no.to_string();
        Box::pin(async move {
            let row: Option<Order> = sqlx::query_as("SELECT * FROM v2_order WHERE trade_no = $1")
                .bind(&tno)
                .fetch_optional(&self.db)
                .await?;
            Ok(row)
        })
    }

    fn find_user_by_email(&self, normalized_email: &str) -> BoxFuture<'_, AppResult<Option<User>>> {
        let email = normalized_email.to_string();
        Box::pin(async move {
            let row: Option<User> = sqlx::query_as("SELECT * FROM v2_user WHERE email = $1")
                .bind(&email)
                .fetch_optional(&self.db)
                .await?;
            Ok(row)
        })
    }

    fn find_user_by_id(&self, user_id: i64) -> BoxFuture<'_, AppResult<Option<User>>> {
        Box::pin(async move {
            let row: Option<User> = sqlx::query_as("SELECT * FROM v2_user WHERE id = $1")
                .bind(user_id)
                .fetch_optional(&self.db)
                .await?;
            Ok(row)
        })
    }

    fn find_users_by_ids(
        &self,
        user_ids: &[i64],
    ) -> BoxFuture<'_, AppResult<HashMap<i64, User>>> {
        let ids = user_ids.to_vec();
        Box::pin(async move {
            if ids.is_empty() {
                return Ok(HashMap::new());
            }
            let rows: Vec<User> = sqlx::query_as("SELECT * FROM v2_user WHERE id = ANY($1)")
                .bind(&ids)
                .fetch_all(&self.db)
                .await?;
            Ok(rows.into_iter().map(|u| (u.id, u)).collect())
        })
    }

    fn find_plan_by_id(&self, plan_id: i64) -> BoxFuture<'_, AppResult<Option<Plan>>> {
        Box::pin(async move {
            let row: Option<Plan> = sqlx::query_as("SELECT * FROM v2_plan WHERE id = $1")
                .bind(plan_id)
                .fetch_optional(&self.db)
                .await?;
            Ok(row)
        })
    }

    fn has_incomplete_order(&self, user_id: i64) -> BoxFuture<'_, AppResult<bool>> {
        Box::pin(async move {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM v2_order WHERE user_id = $1 AND status IN (0, 1))",
            )
            .bind(user_id)
            .fetch_one(&self.db)
            .await?;
            Ok(exists)
        })
    }

    fn has_valid_paid_order(&self, user_id: i64) -> BoxFuture<'_, AppResult<bool>> {
        Box::pin(async move {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM v2_order WHERE user_id = $1 AND status NOT IN (0, 2))",
            )
            .bind(user_id)
            .fetch_one(&self.db)
            .await?;
            Ok(exists)
        })
    }

    fn insert_assigned_order(&self, spec: &NewAssignedOrder) -> BoxFuture<'_, AppResult<Order>> {
        let s = spec.clone();
        Box::pin(async move {
            let row: Order = sqlx::query_as(
                r#"
                INSERT INTO v2_order (
                    invite_user_id, user_id, plan_id, "type", period, trade_no,
                    total_amount, status, commission_status, commission_balance,
                    created_at, updated_at
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, 0, 0, $8, NOW(), NOW())
                RETURNING *
                "#,
            )
            .bind(s.invite_user_id)
            .bind(s.user_id)
            .bind(s.plan_id)
            .bind(s.order_type)
            .bind(&s.period)
            .bind(&s.trade_no)
            .bind(s.total_amount)
            .bind(s.commission_balance)
            .fetch_one(&self.db)
            .await?;
            Ok(row)
        })
    }

    fn mark_order_processing_tx(
        &self,
        trade_no: &str,
        callback_no: Option<&str>,
        manual_paid: bool,
        paid_at: DateTime<Utc>,
    ) -> BoxFuture<'_, AppResult<Option<Order>>> {
        let tno = trade_no.to_string();
        let cb: Option<String> = callback_no
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Box::pin(async move {
            let mut tx = self.db.begin().await?;
            let order: Option<Order> =
                sqlx::query_as("SELECT * FROM v2_order WHERE trade_no = $1 FOR UPDATE")
                    .bind(&tno)
                    .fetch_optional(&mut *tx)
                    .await?;
            let Some(order) = order else {
                return Err(AppError::business(404, 400202, "订单不存在"));
            };
            if order.status != Order::STATUS_PENDING {
                tx.rollback().await?;
                return Ok(None);
            }
            if let Some(ref cb_no) = cb {
                let duplicate_cb: bool = sqlx::query_scalar(
                    r#"
                    SELECT EXISTS(
                        SELECT 1 FROM v2_order
                        WHERE id != $1
                          AND payment_id IS NOT DISTINCT FROM $2
                          AND callback_no = $3
                    )
                    "#,
                )
                .bind(order.id)
                .bind(order.payment_id)
                .bind(cb_no)
                .fetch_one(&mut *tx)
                .await?;
                if duplicate_cb {
                    tx.rollback().await?;
                    return Err(AppError::business(
                        409,
                        409,
                        "Duplicate payment callback_no",
                    ));
                }
            }
            let updated: Order = sqlx::query_as(
                r#"
                UPDATE v2_order
                SET status = $1,
                    paid_at = $2,
                    callback_no = $3,
                    manual_paid = $4,
                    updated_at = NOW()
                WHERE id = $5
                RETURNING *
                "#,
            )
            .bind(Order::STATUS_PROCESSING)
            .bind(paid_at)
            .bind(cb.as_deref())
            .bind(manual_paid)
            .bind(order.id)
            .fetch_one(&mut *tx)
            .await?;
            tx.commit().await?;
            Ok(Some(updated))
        })
    }

    fn open_order_tx(
        &self,
        trade_no: &str,
        now: DateTime<Utc>,
        policy: AdminOrderOpenPolicy,
    ) -> BoxFuture<'_, AppResult<Option<(Order, User, Plan)>>> {
        let tno = trade_no.to_string();
        Box::pin(async move {
            let mut tx = self.db.begin().await?;

            // Read plan_id first so row locks follow strict global order:
            // `v2_plan -> v2_order -> v2_user` (matching `PgOrderStore`).
            let Some(target_plan_id): Option<i64> = sqlx::query_scalar(
                "SELECT plan_id FROM v2_order WHERE trade_no = $1 AND status = $2",
            )
            .bind(&tno)
            .bind(Order::STATUS_PROCESSING)
            .fetch_optional(&mut *tx)
            .await?
            else {
                tx.rollback().await?;
                return Ok(None);
            };

            let plan: Plan = sqlx::query_as("SELECT * FROM v2_plan WHERE id = $1 FOR UPDATE")
                .bind(target_plan_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| AppError::business(400, 400202, "订阅不存在"))?;

            let order: Option<Order> = sqlx::query_as(
                "SELECT * FROM v2_order WHERE trade_no = $1 AND status = $2 FOR UPDATE",
            )
            .bind(&tno)
            .bind(Order::STATUS_PROCESSING)
            .fetch_optional(&mut *tx)
            .await?;

            let Some(order) = order else {
                tx.rollback().await?;
                return Ok(None);
            };

            let mut user: User =
                sqlx::query_as("SELECT * FROM v2_user WHERE id = $1 FOR UPDATE")
                    .bind(order.user_id)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or_else(|| AppError::NotFound("用户不存在".to_string()))?;

            // Re-verify plan capacity limit before activating a non-renewal / non-reset order
            // for a user not already holding this plan.
            if let Some(cap) = plan.capacity_limit
                && order.order_type != Order::TYPE_RENEWAL
                && order.order_type != Order::TYPE_RESET_TRAFFIC
                && user.plan_id != Some(plan.id)
            {
                let active_excluding_self: i64 = sqlx::query_scalar(
                    r#"
                    SELECT COUNT(*)::bigint
                    FROM v2_user
                    WHERE plan_id = $1
                      AND id <> $2
                      AND (expired_at IS NULL OR expired_at >= $3)
                    "#,
                )
                .bind(plan.id)
                .bind(user.id)
                .bind(now)
                .fetch_one(&mut *tx)
                .await?;
                if active_excluding_self >= i64::from(cap) {
                    tx.rollback().await?;
                    return Err(AppError::business(400, 400, "当前套餐已售罄"));
                }
            }

            if let Some(credit) = order.surplus_credit
                && credit > 0
            {
                user.balance = user.balance.saturating_add(credit);
            }

            if let Some(ref surplus_ids) = order.surplus_order_ids
                && !surplus_ids.0.is_empty()
            {
                sqlx::query("UPDATE v2_order SET status = $1, updated_at = NOW() WHERE id = ANY($2)")
                    .bind(Order::STATUS_DISCOUNTED)
                    .bind(&surplus_ids.0)
                    .execute(&mut *tx)
                    .await?;
            }

            let period = PlanPeriod::parse_flexible(&order.period)
                .ok_or_else(|| AppError::validation("无效的套餐周期"))?;

            match period {
                PlanPeriod::Onetime => {
                    reset_user_traffic_in_tx(
                        &mut tx,
                        &mut user,
                        Some(&plan),
                        policy.system_reset_method,
                        SOURCE_ORDER,
                        now,
                    )
                    .await?;
                    user.transfer_enable =
                        crate::services::guest::plan_transfer_to_bytes(plan.transfer_enable);
                    user.plan_id = Some(plan.id);
                    user.group_id = plan.group_id;
                    user.expired_at = None;
                    user.next_reset_at = None;
                }
                PlanPeriod::ResetTraffic => {
                    reset_user_traffic_in_tx(
                        &mut tx,
                        &mut user,
                        Some(&plan),
                        policy.system_reset_method,
                        SOURCE_ORDER,
                        now,
                    )
                    .await?;
                }
                recurring => {
                    let was_lifetime = user.expired_at.is_none();
                    if order.order_type == Order::TYPE_UPGRADE {
                        user.expired_at = Some(now);
                    }
                    let base = match user.expired_at {
                        Some(exp) if exp > now => exp,
                        _ => now,
                    };
                    let months = period_months(recurring)
                        .ok_or_else(|| AppError::validation("无效的套餐周期"))?;
                    user.transfer_enable =
                        crate::services::guest::plan_transfer_to_bytes(plan.transfer_enable);
                    user.plan_id = Some(plan.id);
                    user.group_id = plan.group_id;
                    user.expired_at = Some(add_calendar_months(base, months));

                    let event_id = match order.order_type {
                        Order::TYPE_NEW_PURCHASE => policy.new_order_event_id,
                        Order::TYPE_RENEWAL => policy.renew_order_event_id,
                        Order::TYPE_UPGRADE => policy.change_order_event_id,
                        _ => 0,
                    };
                    if was_lifetime
                        || order.order_type == Order::TYPE_NEW_PURCHASE
                        || event_id == 1
                    {
                        reset_user_traffic_in_tx(
                            &mut tx,
                            &mut user,
                            Some(&plan),
                            policy.system_reset_method,
                            SOURCE_ORDER,
                            now,
                        )
                        .await?;
                    } else {
                        user.next_reset_at = calculate_next_reset_time(
                            &user,
                            Some(&plan),
                            policy.system_reset_method,
                            now,
                        );
                    }
                }
            }

            user.speed_limit = plan.speed_limit;
            user.device_limit = plan.device_limit;

            let updated_user: User = sqlx::query_as(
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
                    updated_at = NOW()
                WHERE id = $13
                RETURNING *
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
            .bind(user.id)
            .fetch_one(&mut *tx)
            .await?;

            let completed_order: Order = sqlx::query_as(
                "UPDATE v2_order SET status = $1, updated_at = NOW() WHERE id = $2 AND status = $3 RETURNING *",
            )
            .bind(Order::STATUS_COMPLETED)
            .bind(order.id)
            .bind(Order::STATUS_PROCESSING)
            .fetch_one(&mut *tx)
            .await?;

            tx.commit().await?;
            Ok(Some((completed_order, updated_user, plan)))
        })
    }

    fn cancel_order_tx(&self, trade_no: &str) -> BoxFuture<'_, AppResult<bool>> {
        let tno = trade_no.to_string();
        Box::pin(async move {
            let mut tx = self.db.begin().await?;
            let order: Option<Order> = sqlx::query_as(
                "SELECT * FROM v2_order WHERE trade_no = $1 AND status = $2 FOR UPDATE",
            )
            .bind(&tno)
            .bind(Order::STATUS_PENDING)
            .fetch_optional(&mut *tx)
            .await?;

            let Some(order) = order else {
                tx.rollback().await?;
                return Ok(false);
            };

            let updated = sqlx::query(
                "UPDATE v2_order SET status = $1, updated_at = NOW() WHERE id = $2 AND status = $3",
            )
            .bind(Order::STATUS_CANCELLED)
            .bind(order.id)
            .bind(Order::STATUS_PENDING)
            .execute(&mut *tx)
            .await?;
            if updated.rows_affected() != 1 {
                tx.rollback().await?;
                return Ok(false);
            }

            // Restore limited coupon usage count inside the same transaction before locking `v2_user`.
            if let Some(cid) = order.coupon_id {
                sqlx::query(
                    "UPDATE v2_coupon SET limit_use = limit_use + 1, updated_at = NOW() WHERE id = $1 AND limit_use IS NOT NULL",
                )
                .bind(cid)
                .execute(&mut *tx)
                .await?;
            }

            if let Some(refund) = order.balance_amount
                && refund > 0
            {
                // M3: Acquire row lock on `v2_user` following global lock order (`v2_order` -> `v2_coupon` -> `v2_user`)
                let _locked_uid: i64 =
                    sqlx::query_scalar("SELECT id FROM v2_user WHERE id = $1 FOR UPDATE")
                        .bind(order.user_id)
                        .fetch_one(&mut *tx)
                        .await?;
                sqlx::query(
                    "UPDATE v2_user SET balance = balance + $1, updated_at = NOW() WHERE id = $2",
                )
                .bind(refund)
                .bind(order.user_id)
                .execute(&mut *tx)
                .await?;
            }

            tx.commit().await?;
            Ok(true)
        })
    }

    fn list_open_or_pending_orders(&self, limit: i64) -> BoxFuture<'_, AppResult<Vec<Order>>> {
        Box::pin(async move {
            let rows: Vec<Order> = sqlx::query_as(
                "SELECT * FROM v2_order WHERE status IN (0, 1) ORDER BY created_at ASC, id ASC LIMIT $1",
            )
            .bind(limit)
            .fetch_all(&self.db)
            .await?;
            Ok(rows)
        })
    }

    fn list_actionable_orders(
        &self,
        pending_cutoff: DateTime<Utc>,
        limit: i64,
    ) -> BoxFuture<'_, AppResult<Vec<Order>>> {
        Box::pin(async move {
            let rows: Vec<Order> = sqlx::query_as(
                r#"
                SELECT * FROM v2_order
                WHERE status = 1 OR (status = 0 AND created_at <= $1)
                ORDER BY created_at ASC, id ASC
                LIMIT $2
                "#,
            )
            .bind(pending_cutoff)
            .bind(limit)
            .fetch_all(&self.db)
            .await?;
            Ok(rows)
        })
    }

    fn promote_due_commissions(&self, cutoff: DateTime<Utc>) -> BoxFuture<'_, AppResult<u64>> {
        Box::pin(async move {
            let res = sqlx::query(
                r#"
                UPDATE v2_order
                SET commission_status = $1, updated_at = NOW()
                WHERE commission_status = $2
                  AND invite_user_id IS NOT NULL
                  AND status = $3
                  AND updated_at <= $4
                "#,
            )
            .bind(COMMISSION_STATUS_ISSUING)
            .bind(COMMISSION_STATUS_PENDING)
            .bind(Order::STATUS_COMPLETED)
            .bind(cutoff)
            .execute(&self.db)
            .await?;
            Ok(res.rows_affected())
        })
    }

    fn list_issuing_commission_orders(&self, limit: i64) -> BoxFuture<'_, AppResult<Vec<Order>>> {
        Box::pin(async move {
            let rows: Vec<Order> = sqlx::query_as(
                "SELECT * FROM v2_order WHERE status = $1 AND commission_status = $2 AND invite_user_id IS NOT NULL ORDER BY id ASC LIMIT $3",
            )
            .bind(Order::STATUS_COMPLETED)
            .bind(COMMISSION_STATUS_ISSUING)
            .bind(limit)
            .fetch_all(&self.db)
            .await?;
            Ok(rows)
        })
    }

    fn settle_single_order_commission_tx(
        &self,
        order_id: i64,
        payouts: &[CommissionPayoutEntry],
        credit_to_balance: bool,
    ) -> BoxFuture<'_, AppResult<i64>> {
        let entries = payouts.to_vec();
        Box::pin(async move {
            let mut tx = self.db.begin().await?;
            let order: Option<Order> = sqlx::query_as(
                r#"
                SELECT * FROM v2_order
                WHERE id = $1
                  AND status = $2
                  AND commission_status = $3
                FOR UPDATE
                "#,
            )
            .bind(order_id)
            .bind(Order::STATUS_COMPLETED)
            .bind(COMMISSION_STATUS_ISSUING)
            .fetch_optional(&mut *tx)
            .await?;

            let Some(order) = order else {
                tx.rollback().await?;
                return Ok(0);
            };

            // Independent order-level idempotency check: if any commission log or settled balance
            // already exists for this trade_no, finalize status to VALID without double-crediting.
            let already_logged: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM v2_commission_log WHERE trade_no = $1)",
            )
            .bind(&order.trade_no)
            .fetch_one(&mut *tx)
            .await?;
            if already_logged || order.actual_commission_balance.unwrap_or(0) > 0 {
                sqlx::query(
                    "UPDATE v2_order SET commission_status = $1, updated_at = NOW() WHERE id = $2 AND commission_status = $3",
                )
                .bind(COMMISSION_STATUS_VALID)
                .bind(order.id)
                .bind(COMMISSION_STATUS_ISSUING)
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;
                return Ok(0);
            }

            let mut total_paid: i64 = 0;
            for entry in &entries {
                if entry.amount_cents <= 0 {
                    continue;
                }

                // Atomic per-(trade_no, invite_user_id) idempotency guard backed by
                // `uq_v2_commission_log_trade_inviter`: insert ledger row FIRST and only credit
                // the inviter if this row was newly inserted.
                let inserted_log_id: Option<i64> = sqlx::query_scalar(
                    r#"
                    INSERT INTO v2_commission_log (
                        invite_user_id, user_id, trade_no, order_amount, get_amount, created_at, updated_at
                    )
                    VALUES ($1, $2, $3, $4, $5, NOW(), NOW())
                    ON CONFLICT (trade_no, invite_user_id) WHERE NOT is_legacy_duplicate DO NOTHING
                    RETURNING id
                    "#,
                )
                .bind(entry.inviter_id)
                .bind(order.user_id)
                .bind(&order.trade_no)
                .bind(order.total_amount)
                .bind(entry.amount_cents)
                .fetch_optional(&mut *tx)
                .await?;

                if inserted_log_id.is_none() {
                    continue;
                }

                if credit_to_balance {
                    sqlx::query(
                        "UPDATE v2_user SET balance = balance + $1, updated_at = NOW() WHERE id = $2",
                    )
                    .bind(entry.amount_cents)
                    .bind(entry.inviter_id)
                    .execute(&mut *tx)
                    .await?;
                } else {
                    sqlx::query(
                        "UPDATE v2_user SET commission_balance = commission_balance + $1, updated_at = NOW() WHERE id = $2",
                    )
                    .bind(entry.amount_cents)
                    .bind(entry.inviter_id)
                    .execute(&mut *tx)
                    .await?;
                }

                total_paid = total_paid.saturating_add(entry.amount_cents);
            }

            sqlx::query(
                r#"
                UPDATE v2_order
                SET commission_status = $1,
                    actual_commission_balance = COALESCE(actual_commission_balance, 0) + $2,
                    updated_at = NOW()
                WHERE id = $3 AND commission_status = $4
                "#,
            )
            .bind(COMMISSION_STATUS_VALID)
            .bind(total_paid)
            .bind(order.id)
            .bind(COMMISSION_STATUS_ISSUING)
            .execute(&mut *tx)
            .await?;

            tx.commit().await?;
            Ok(total_paid)
        })
    }

    fn find_ticket(&self, ticket_id: i64) -> BoxFuture<'_, AppResult<Option<Ticket>>> {
        Box::pin(async move {
            let row: Option<Ticket> = sqlx::query_as("SELECT * FROM v2_ticket WHERE id = $1")
                .bind(ticket_id)
                .fetch_optional(&self.db)
                .await?;
            Ok(row)
        })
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
            let mut tx = self.db.begin().await?;
            let msg: TicketMessage = sqlx::query_as(
                r#"
                INSERT INTO v2_ticket_message (user_id, ticket_id, message, is_admin, created_at, updated_at)
                VALUES ($1, $2, $3, $4, NOW(), NOW())
                RETURNING *
                "#,
            )
            .bind(replier_user_id)
            .bind(ticket_id)
            .bind(&msg_text)
            .bind(is_admin_reply)
            .fetch_one(&mut *tx)
            .await?;

            let reply_status = if is_admin_reply {
                TICKET_REPLY_REPLIED
            } else {
                TICKET_REPLY_WAITING
            };
            let ticket: Ticket = sqlx::query_as(
                r#"
                UPDATE v2_ticket
                SET reply_status = $1, last_reply_user_id = $2, updated_at = NOW()
                WHERE id = $3
                RETURNING *
                "#,
            )
            .bind(reply_status)
            .bind(replier_user_id)
            .bind(ticket_id)
            .fetch_one(&mut *tx)
            .await?;

            tx.commit().await?;
            Ok((ticket, msg))
        })
    }

    fn close_ticket_admin(&self, ticket_id: i64) -> BoxFuture<'_, AppResult<bool>> {
        Box::pin(async move {
            let res = sqlx::query(
                "UPDATE v2_ticket SET status = $1, updated_at = NOW() WHERE id = $2",
            )
            .bind(TICKET_STATUS_CLOSED)
            .bind(ticket_id)
            .execute(&self.db)
            .await?;
            Ok(res.rows_affected() > 0)
        })
    }

    fn close_stale_replied_tickets(&self, cutoff: DateTime<Utc>) -> BoxFuture<'_, AppResult<u64>> {
        Box::pin(async move {
            let res = sqlx::query(
                r#"
                UPDATE v2_ticket
                SET status = $1, updated_at = NOW()
                WHERE status = $2
                  AND reply_status = $3
                  AND updated_at <= $4
                  AND (last_reply_user_id IS NULL OR last_reply_user_id <> user_id)
                "#,
            )
            .bind(TICKET_STATUS_CLOSED)
            .bind(TICKET_STATUS_OPEN)
            .bind(TICKET_REPLY_REPLIED)
            .bind(cutoff)
            .execute(&self.db)
            .await?;
            Ok(res.rows_affected())
        })
    }

    fn acquire_ticket_email_throttle(&self, user_id: i64) -> BoxFuture<'_, AppResult<bool>> {
        Box::pin(async move {
            let key = format!("ticket_sendEmailNotify_{user_id}");
            pg_kv_set_nx(&self.db, &key, "1", 1800).await
        })
    }
}

#[derive(Clone)]
pub struct AdminOpsService {
    store: Arc<dyn AdminOpsStore>,
    settings: SettingService,
    mail: MailService,
    #[allow(dead_code)]
    traffic_reset: TrafficResetService,
}

impl AdminOpsService {
    pub fn new(
        store: Arc<dyn AdminOpsStore>,
        settings: SettingService,
        mail: MailService,
        traffic_reset: TrafficResetService,
    ) -> Self {
        Self {
            store,
            settings,
            mail,
            traffic_reset,
        }
    }

    pub fn from_pg_redis(
        db: PgPool,
        _redis: RuntimeRedisCache,
        settings: SettingService,
        mail: MailService,
        traffic_reset: TrafficResetService,
    ) -> Self {
        Self::new(
            Arc::new(PgRedisAdminOpsStore::new(db)),
            settings,
            mail,
            traffic_reset,
        )
    }

    pub async fn find_order(&self, trade_no: &str) -> AppResult<Option<Order>> {
        self.store.find_order_by_trade_no(trade_no).await
    }

    pub async fn paid(&self, trade_no: &str, callback_no: &str) -> AppResult<bool> {
        let cb = Some(callback_no.trim()).filter(|s| !s.is_empty());
        self.mark_order_paid_internal(trade_no, cb, false).await
    }

    /// Marks an order paid via explicit admin manual settlement, recording `manual_paid = true`
    /// while keeping third-party gateway `callback_no` as `NULL` so multiple manual settlements
    /// on the same payment channel never collide on `uq_v2_order_payment_callback`.
    pub async fn paid_manual(&self, trade_no: &str) -> AppResult<bool> {
        self.mark_order_paid_internal(trade_no, None, true).await
    }

    async fn mark_order_paid_internal(
        &self,
        trade_no: &str,
        callback_no: Option<&str>,
        manual_paid: bool,
    ) -> AppResult<bool> {
        let Some(order) = self.store.find_order_by_trade_no(trade_no).await? else {
            return Err(AppError::business(404, 400202, "订单不存在"));
        };
        if order.status != Order::STATUS_PENDING {
            return Err(AppError::business(400, 400, "只能对待支付的订单进行操作"));
        }

        let transitioned = self
            .store
            .mark_order_processing_tx(trade_no, callback_no, manual_paid, Utc::now())
            .await?;
        if transitioned.is_some() {
            self.open(trade_no).await?;
        }
        Ok(true)
    }

    pub async fn open(&self, trade_no: &str) -> AppResult<bool> {
        let now = Utc::now();
        let policy = AdminOrderOpenPolicy {
            system_reset_method: i16::try_from(
                self.settings.get_i64("reset_traffic_method", 1).await?,
            )
            .unwrap_or(1),
            new_order_event_id: self.settings.get_i64("new_order_event_id", 0).await?,
            renew_order_event_id: self.settings.get_i64("renew_order_event_id", 0).await?,
            change_order_event_id: self.settings.get_i64("change_order_event_id", 0).await?,
        };

        let Some((_order, _user, _plan)) = self.store.open_order_tx(trade_no, now, policy).await?
        else {
            return Ok(false);
        };
        Ok(true)
    }

    pub async fn cancel(&self, trade_no: &str) -> AppResult<bool> {
        let Some(order) = self.store.find_order_by_trade_no(trade_no).await? else {
            return Err(AppError::business(404, 400202, "订单不存在"));
        };
        if order.status != Order::STATUS_PENDING {
            return Err(AppError::business(400, 400, "只能对待支付的订单进行操作"));
        }
        if !self.store.cancel_order_tx(trade_no).await? {
            return Err(AppError::business(400, 400, "更新失败"));
        }
        Ok(true)
    }

    pub async fn assign_order(&self, req: &AdminOrderAssignRequest) -> AppResult<String> {
        if req.total_amount < 0 {
            return Err(AppError::validation("订单金额不能为负数"));
        }
        let normalized_email = crate::models::normalize_email(&req.email);
        let user = self
            .store
            .find_user_by_email(&normalized_email)
            .await?
            .ok_or_else(|| AppError::business(404, 400202, "该用户不存在"))?;
        let plan = self
            .store
            .find_plan_by_id(req.plan_id)
            .await?
            .ok_or_else(|| AppError::business(404, 400202, "该订阅不存在"))?;

        if self.store.has_incomplete_order(user.id).await? {
            return Err(AppError::business(
                400,
                400,
                "该用户还有待支付的订单，无法分配",
            ));
        }

        let period = PlanPeriod::parse_flexible(&req.period)
            .ok_or_else(|| AppError::validation("无效的订阅周期"))?;
        let now = Utc::now();

        let order_type = if period == PlanPeriod::ResetTraffic {
            Order::TYPE_RESET_TRAFFIC
        } else if user.plan_id.is_some() && user.plan_id != Some(plan.id) {
            Order::TYPE_UPGRADE
        } else if user.plan_id == Some(plan.id) && user.expired_at.is_some_and(|e| e > now) {
            Order::TYPE_RENEWAL
        } else {
            Order::TYPE_NEW_PURCHASE
        };

        let (invite_user_id, commission_balance) = self
            .compute_invite_commission(&user, req.total_amount)
            .await?;

        let created = self
            .store
            .insert_assigned_order(&NewAssignedOrder {
                invite_user_id,
                user_id: user.id,
                plan_id: plan.id,
                order_type,
                period: period.as_key().to_string(),
                trade_no: random_hex_32(),
                total_amount: req.total_amount,
                commission_balance,
            })
            .await?;

        Ok(created.trade_no)
    }

    async fn compute_invite_commission(
        &self,
        user: &User,
        total_amount: i64,
    ) -> AppResult<(Option<i64>, i64)> {
        let Some(inviter_id) = user.invite_user_id else {
            return Ok((None, 0));
        };
        if total_amount <= 0 {
            return Ok((None, 0));
        }
        let Some(inviter) = self.store.find_user_by_id(inviter_id).await? else {
            return Ok((Some(inviter_id), 0));
        };

        let mut commission_type = inviter.commission_type;
        if commission_type == User::COMMISSION_TYPE_SYSTEM {
            let first_only = self
                .settings
                .get_bool("commission_first_time_enable", true)
                .await?;
            commission_type = if first_only {
                User::COMMISSION_TYPE_ONETIME
            } else {
                User::COMMISSION_TYPE_PERIOD
            };
        }

        let eligible = match commission_type {
            User::COMMISSION_TYPE_PERIOD => true,
            User::COMMISSION_TYPE_ONETIME => !self.store.has_valid_paid_order(user.id).await?,
            _ => false,
        };
        if !eligible {
            return Ok((Some(inviter_id), 0));
        }

        let rate = match inviter.commission_rate {
            Some(r) if r > 0 => i64::from(r),
            _ => self.settings.get_i64("invite_commission", 10).await?,
        };
        Ok((Some(inviter_id), compute_percentage_cents(total_amount, rate)))
    }

    pub async fn process_pending_and_processing_orders(
        &self,
        now: DateTime<Utc>,
    ) -> AppResult<OrderCheckReport> {
        let mut report = OrderCheckReport::default();
        let timeout_cutoff = now - Duration::hours(2);
        let orders = self.store.list_actionable_orders(timeout_cutoff, 500).await?;

        for order in orders {
            match order.status {
                Order::STATUS_PENDING if order.created_at <= timeout_cutoff => {
                    match self.store.cancel_order_tx(&order.trade_no).await {
                        Ok(true) => report.cancelled_timeout += 1,
                        Ok(false) => {}
                        Err(err) => {
                            report.errors += 1;
                            error!(trade_no = %order.trade_no, error = %err, "Failed to cancel expired order");
                        }
                    }
                }
                Order::STATUS_PROCESSING => match self.open(&order.trade_no).await {
                    Ok(true) => report.opened_processing += 1,
                    Ok(false) => {}
                    Err(err) => {
                        report.errors += 1;
                        error!(trade_no = %order.trade_no, error = %err, "Failed to open processing order");
                    }
                },
                _ => {}
            }
        }
        if report.cancelled_timeout > 0 || report.opened_processing > 0 {
            info!(
                cancelled = report.cancelled_timeout,
                opened = report.opened_processing,
                "Order sweep completed"
            );
        }
        Ok(report)
    }

    pub async fn settle_commissions(
        &self,
        now: DateTime<Utc>,
    ) -> AppResult<CommissionSettlementReport> {
        let mut report = CommissionSettlementReport::default();

        if self
            .settings
            .get_bool("commission_auto_check_enable", true)
            .await?
        {
            let cutoff = now - Duration::days(3);
            report.auto_checked_orders = self.store.promote_due_commissions(cutoff).await?;
        }

        let distribution_enable = self
            .settings
            .get_bool("commission_distribution_enable", false)
            .await?;
        let share_levels: Vec<i64> = if distribution_enable {
            vec![
                self.settings.get_i64("commission_distribution_l1", 0).await?,
                self.settings.get_i64("commission_distribution_l2", 0).await?,
                self.settings.get_i64("commission_distribution_l3", 0).await?,
            ]
        } else {
            vec![100]
        };

        let withdraw_close_enable = self.settings.get_bool("withdraw_close_enable", false).await?;
        let orders = self.store.list_issuing_commission_orders(200).await?;
        if orders.is_empty() {
            return Ok(report);
        }

        // Batch-preload inviter chains across all levels (at most `share_levels.len()` queries
        // instead of up to `orders.len() * 3` sequential `find_user_by_id` N+1 queries).
        let mut users_cache: HashMap<i64, User> = HashMap::new();
        let mut frontier: Vec<i64> = orders.iter().filter_map(|o| o.invite_user_id).collect();
        for _ in 0..share_levels.len() {
            frontier.sort_unstable();
            frontier.dedup();
            frontier.retain(|uid| !users_cache.contains_key(uid));
            if frontier.is_empty() {
                break;
            }
            let fetched = self.store.find_users_by_ids(&frontier).await?;
            let mut next_frontier = Vec::new();
            for (uid, user) in fetched {
                if let Some(parent_id) = user.invite_user_id
                    && !users_cache.contains_key(&parent_id)
                {
                    next_frontier.push(parent_id);
                }
                users_cache.insert(uid, user);
            }
            frontier = next_frontier;
        }

        for order in orders {
            let mut payouts = Vec::new();
            let mut cursor = order.invite_user_id;
            let mut visited = std::collections::HashSet::new();

            for &level_pct in &share_levels {
                let Some(inviter_id) = cursor else {
                    break;
                };
                if !visited.insert(inviter_id) {
                    break;
                }
                let Some(inviter) = users_cache.get(&inviter_id) else {
                    break;
                };
                let share_cents = compute_percentage_cents(order.commission_balance, level_pct);
                if share_cents > 0 {
                    payouts.push(CommissionPayoutEntry {
                        inviter_id,
                        amount_cents: share_cents,
                    });
                }
                cursor = inviter.invite_user_id;
            }

            match self
                .store
                .settle_single_order_commission_tx(order.id, &payouts, withdraw_close_enable)
                .await
            {
                Ok(paid) => {
                    if paid > 0 {
                        report.settled_orders += 1;
                        report.total_payout_cents = report.total_payout_cents.saturating_add(paid);
                    }
                }
                Err(err) => {
                    report.errors += 1;
                    warn!(order_id = order.id, error = %err, "Commission settlement failed");
                }
            }
        }
        Ok(report)
    }

    pub async fn reply_ticket_by_admin(
        &self,
        ticket_id: i64,
        message: &str,
        admin_user_id: i64,
    ) -> AppResult<(Ticket, TicketMessage)> {
        let trimmed = message.trim();
        if trimmed.is_empty() {
            return Err(AppError::validation("消息不能为空"));
        }
        // H6: Enforce admin/staff privilege inside the domain service itself (defense in depth)
        if let Some(replier) = self.store.find_user_by_id(admin_user_id).await?
            && !replier.is_admin
            && !replier.is_staff
        {
            return Err(AppError::Forbidden("无权回复工单".to_string()));
        }
        let Some(existing) = self.store.find_ticket(ticket_id).await? else {
            return Err(AppError::business(404, 400202, "工单不存在"));
        };
        let is_admin = admin_user_id != existing.user_id;
        let (ticket, ticket_msg) = self
            .store
            .add_ticket_reply_tx(ticket_id, admin_user_id, trimmed, is_admin)
            .await?;

        if let Ok(true) = self
            .store
            .acquire_ticket_email_throttle(ticket.user_id)
            .await
            && let Ok(Some(owner)) = self.store.find_user_by_id(ticket.user_id).await
        {
            let app_name = self
                .settings
                .get_string("app_name", "XBoard")
                .await
                .unwrap_or_else(|_| "XBoard".to_string());
            let app_url = self
                .settings
                .get_string("app_url", "")
                .await
                .unwrap_or_default();
            let mut vars = HashMap::new();
            vars.insert("name".to_string(), app_name.clone());
            vars.insert("url".to_string(), app_url);
            vars.insert(
                "content".to_string(),
                format!("主题：{}\r\n回复内容：{}", ticket.subject, ticket_msg.message),
            );
            let _ = self
                .mail
                .send_email(SendMailRequest {
                    email: owner.email,
                    subject: format!("您在{app_name}的工单得到了回复"),
                    template_name: "notify".to_string(),
                    template_vars: vars,
                })
                .await;
        }
        Ok((ticket, ticket_msg))
    }

    pub async fn close_ticket_admin(&self, ticket_id: i64) -> AppResult<bool> {
        if !self.store.close_ticket_admin(ticket_id).await? {
            return Err(AppError::business(404, 400202, "工单不存在"));
        }
        Ok(true)
    }

    pub async fn close_stale_tickets(&self, now: DateTime<Utc>) -> AppResult<u64> {
        let cutoff = now - Duration::hours(24);
        self.store.close_stale_replied_tickets(cutoff).await
    }
}

impl TelegramTicketReplier for AdminOpsService {
    fn reply_ticket<'a>(
        &'a self,
        ticket_id: i64,
        message: &'a str,
        admin_user_id: i64,
    ) -> Pin<Box<dyn Future<Output = AppResult<()>> + Send + 'a>> {
        Box::pin(async move {
            self.reply_ticket_by_admin(ticket_id, message, admin_user_id)
                .await?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_months_and_commission_percentage_math_are_exact() {
        let jan31 = Utc.with_ymd_and_hms(2026, 1, 31, 12, 0, 0).unwrap();
        assert_eq!(
            add_calendar_months(jan31, 1),
            Utc.with_ymd_and_hms(2026, 2, 28, 12, 0, 0).unwrap()
        );
        assert_eq!(compute_percentage_cents(1999, 15), 299);
        assert_eq!(compute_percentage_cents(10000, 60), 6000);
    }
}
