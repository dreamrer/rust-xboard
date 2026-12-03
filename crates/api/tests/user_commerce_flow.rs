use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration as StdDuration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use chrono::{DateTime, Duration, Utc};
use md5::{Digest, Md5};
use serde_json::{Map, Value, json};
use sqlx::types::Json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tower::ServiceExt;
use uuid::Uuid;
use xboard_api::build_router_with_openapi;
use xboard_api::state::AppState;
use xboard_core::auth::{AuthRepository, AuthService, AuthenticatedUser, JwtManager};
use xboard_core::error::{AppError, AppResult};
use xboard_core::models::{
    CommissionLog, Coupon, GiftCardCode, GiftCardTemplate, GiftCardUsage, InviteCode, Knowledge,
    Notice, Order, Payment, PersonalAccessToken, Plan, PlanPeriod, Server, ServerMachine,
    ServerType, StatUser, Ticket, TicketMessage, User,
};
use xboard_core::payments::{PaymentGatewayRegistry, join_raw_sorted, md5_hex};
use xboard_core::services::coupon::{
    CouponService, CouponStore, validate_coupon_rules,
};
use xboard_core::services::gift_card::{
    CARD_TYPE_MYSTERY, CODE_STATUS_USED, GiftCardCheckSnapshot, GiftCardRedeemResponse,
    GiftCardService, GiftCardStore, GiftCardUsageRow, calculate_actual_rewards,
    check_gift_card_eligibility, parse_invite_reward_rate_bps, validate_code_and_template_active,
};
use xboard_core::services::guest::{PlanWithActiveCount, plan_transfer_to_bytes};
use xboard_core::services::order::{
    AdminOrderAssignRequest, CheckoutPrepareResult, DEFAULT_ORDER_TIMEOUT_SECS, OrderPolicyConfig,
    OrderSaveRequest, OrderService, OrderStore, OrderWithRelations, PaidOutcome,
    compute_commission_balance, compute_discounts, compute_onetime_surplus,
    compute_periodic_surplus, generate_order_no,
};
use xboard_core::services::payment::{PaymentService, PaymentStore, compute_handling_amount};
use xboard_core::services::plan::{PlanService, PlanStore, validate_plan_purchase};
use xboard_core::services::ticket::{
    TICKET_REPLY_REPLIED, TICKET_REPLY_WAITING, TICKET_STATUS_CLOSED, TICKET_STATUS_OPEN,
    TicketService, TicketStore,
};
use xboard_core::services::traffic_reset::{add_months_clamped, calculate_next_reset_time};
use xboard_core::services::user::{UserCenterService, UserCenterStore, UserInviteStatsRaw};
use xboard_core::settings::{SettingService, SettingStore};

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

const GB: i64 = 1_073_741_824;

// =============================================================================
// Serialized Transactional In-Memory Harness (mirrors PG FOR UPDATE semantics)
// =============================================================================

#[derive(Default)]
struct CommerceDb {
    settings_db: HashMap<String, Option<String>>,
    settings_cache: Option<HashMap<String, String>>,
    kv_cache: HashMap<String, String>,
    users: Vec<User>,
    plans: Vec<Plan>,
    coupons: Vec<Coupon>,
    payments: Vec<Payment>,
    orders: Vec<Order>,
    gift_templates: Vec<GiftCardTemplate>,
    gift_codes: Vec<GiftCardCode>,
    gift_usages: Vec<GiftCardUsage>,
    tickets: Vec<Ticket>,
    ticket_messages: Vec<TicketMessage>,
    invite_codes: Vec<InviteCode>,
    commission_logs: Vec<CommissionLog>,
    notices: Vec<Notice>,
    knowledges: Vec<Knowledge>,
    servers: Vec<Server>,
    stat_users: Vec<StatUser>,
    sessions: Vec<PersonalAccessToken>,
    next_id: i64,
}

impl CommerceDb {
    fn alloc_id(&mut self) -> i64 {
        self.next_id += 1;
        self.next_id
    }
}

#[derive(Clone, Default)]
struct TransactionalHarness {
    db: Arc<Mutex<CommerceDb>>,
}

impl SettingStore for TransactionalHarness {
    fn load_from_cache(&self) -> BoxFuture<'_, AppResult<Option<HashMap<String, String>>>> {
        Box::pin(async move { Ok(self.db.lock().await.settings_cache.clone()) })
    }

    fn save_to_cache(&self, raw: &HashMap<String, String>) -> BoxFuture<'_, AppResult<()>> {
        let cloned = raw.clone();
        Box::pin(async move {
            self.db.lock().await.settings_cache = Some(cloned);
            Ok(())
        })
    }

    fn invalidate_cache(&self) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            self.db.lock().await.settings_cache = None;
            Ok(())
        })
    }

    fn load_all_from_db(&self) -> BoxFuture<'_, AppResult<HashMap<String, Option<String>>>> {
        Box::pin(async move { Ok(self.db.lock().await.settings_db.clone()) })
    }

    fn upsert_entries(&self, entries: &[(String, Option<String>)]) -> BoxFuture<'_, AppResult<()>> {
        let owned = entries.to_vec();
        Box::pin(async move {
            let mut db = self.db.lock().await;
            for (k, v) in owned {
                db.settings_db.insert(k, v);
            }
            Ok(())
        })
    }

    fn delete_entry(&self, name: &str) -> BoxFuture<'_, AppResult<()>> {
        let key = name.to_ascii_lowercase();
        Box::pin(async move {
            self.db.lock().await.settings_db.remove(&key);
            Ok(())
        })
    }
}

impl AuthRepository for TransactionalHarness {
    fn find_user_by_id(&self, user_id: i64) -> BoxFuture<'_, AppResult<Option<AuthenticatedUser>>> {
        Box::pin(async move {
            let db = self.db.lock().await;
            Ok(db
                .users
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
            let db = self.db.lock().await;
            let Some(pat) = db.sessions.iter().find(|s| s.token == hash) else {
                return Ok(None);
            };
            let Some(user) = db.users.iter().find(|u| u.id == pat.tokenable_id) else {
                return Ok(None);
            };
            let mut principal = AuthenticatedUser::from(user);
            principal.session_id = Some(pat.id);
            Ok(Some(principal))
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

impl PlanStore for TransactionalHarness {
    fn find_user_by_id(&self, user_id: i64) -> BoxFuture<'_, AppResult<Option<User>>> {
        Box::pin(async move {
            Ok(self
                .db
                .lock()
                .await
                .users
                .iter()
                .find(|u| u.id == user_id)
                .cloned())
        })
    }

    fn find_plan_with_active_count(
        &self,
        plan_id: i64,
    ) -> BoxFuture<'_, AppResult<Option<PlanWithActiveCount>>> {
        Box::pin(async move {
            let db = self.db.lock().await;
            let Some(plan) = db.plans.iter().find(|p| p.id == plan_id).cloned() else {
                return Ok(None);
            };
            let now = Utc::now();
            let active_users = db
                .users
                .iter()
                .filter(|u| u.plan_id == Some(plan.id) && u.expired_at.is_none_or(|e| e >= now))
                .count() as i64;
            Ok(Some(PlanWithActiveCount { plan, active_users }))
        })
    }

    fn list_visible_sellable_plans(&self) -> BoxFuture<'_, AppResult<Vec<PlanWithActiveCount>>> {
        Box::pin(async move {
            let db = self.db.lock().await;
            let now = Utc::now();
            let mut plans: Vec<Plan> = db
                .plans
                .iter()
                .filter(|p| p.show && p.sell)
                .cloned()
                .collect();
            plans.sort_by_key(|p| (p.sort.unwrap_or(i32::MAX), p.id));
            Ok(plans
                .into_iter()
                .map(|plan| {
                    let active_users = db
                        .users
                        .iter()
                        .filter(|u| {
                            u.plan_id == Some(plan.id) && u.expired_at.is_none_or(|e| e >= now)
                        })
                        .count() as i64;
                    PlanWithActiveCount { plan, active_users }
                })
                .collect())
        })
    }
}

impl CouponStore for TransactionalHarness {
    fn find_coupon_by_code(&self, code: &str) -> BoxFuture<'_, AppResult<Option<Coupon>>> {
        let code = code.to_string();
        Box::pin(async move {
            Ok(self
                .db
                .lock()
                .await
                .coupons
                .iter()
                .find(|c| c.code == code)
                .cloned())
        })
    }

    fn count_user_coupon_usage(
        &self,
        coupon_id: i64,
        user_id: i64,
    ) -> BoxFuture<'_, AppResult<i64>> {
        Box::pin(async move {
            let db = self.db.lock().await;
            let cnt = db
                .orders
                .iter()
                .filter(|o| {
                    o.coupon_id == Some(coupon_id)
                        && o.user_id == user_id
                        && o.status != Order::STATUS_PENDING
                        && o.status != Order::STATUS_CANCELLED
                })
                .count() as i64;
            Ok(cnt)
        })
    }
}

impl PaymentStore for TransactionalHarness {
    fn list_enabled_payments(&self) -> BoxFuture<'_, AppResult<Vec<Payment>>> {
        Box::pin(async move {
            let mut list: Vec<Payment> = self
                .db
                .lock()
                .await
                .payments
                .iter()
                .filter(|p| p.enable)
                .cloned()
                .collect();
            list.sort_by_key(|p| (p.sort.unwrap_or(i32::MAX), p.id));
            Ok(list)
        })
    }

    fn find_payment_by_id(&self, id: i64) -> BoxFuture<'_, AppResult<Option<Payment>>> {
        Box::pin(async move {
            Ok(self
                .db
                .lock()
                .await
                .payments
                .iter()
                .find(|p| p.id == id)
                .cloned())
        })
    }

    fn find_payment_by_uuid(&self, uuid: &str) -> BoxFuture<'_, AppResult<Option<Payment>>> {
        let u = uuid.to_string();
        Box::pin(async move {
            Ok(self
                .db
                .lock()
                .await
                .payments
                .iter()
                .find(|p| p.uuid == u)
                .cloned())
        })
    }
}

impl OrderStore for TransactionalHarness {
    fn create_order_tx(
        &self,
        user_id: i64,
        req: OrderSaveRequest,
        policy: OrderPolicyConfig,
        now: DateTime<Utc>,
    ) -> BoxFuture<'_, AppResult<Order>> {
        Box::pin(async move {
            // Exclusive mutex simulates PostgreSQL transaction + SELECT ... FOR UPDATE serialization
            let mut db = self.db.lock().await;

            let user = db
                .users
                .iter()
                .find(|u| u.id == user_id)
                .cloned()
                .ok_or_else(|| AppError::business(400, 400, "The user does not exist"))?;

            if db
                .orders
                .iter()
                .any(|o| o.user_id == user.id && (o.status == 0 || o.status == 1))
            {
                return Err(AppError::business(
                    400,
                    400,
                    "You have an unpaid or pending order, please try again later or cancel it",
                ));
            }

            let plan = db
                .plans
                .iter()
                .find(|p| p.id == req.plan_id)
                .cloned()
                .ok_or_else(|| {
                    AppError::business(400, 400, "Subscription plan does not exist")
                })?;

            let active_users = db
                .users
                .iter()
                .filter(|u| u.plan_id == Some(plan.id) && u.expired_at.is_none_or(|e| e >= now))
                .count() as i64;

            let (period, base_amount) =
                validate_plan_purchase(&plan, &user, &req.period, active_users, now)?;

            // Validate coupon BEFORE mutating anything (transactional atomicity!)
            let coupon_idx = if let Some(ref raw_code) = req.coupon_code
                && !raw_code.trim().is_empty()
            {
                let code = raw_code.trim();
                let idx = db
                    .coupons
                    .iter()
                    .position(|c| c.code == code)
                    .ok_or_else(|| AppError::business(400, 400, "Invalid coupon"))?;
                let c = &db.coupons[idx];
                let used = db
                    .orders
                    .iter()
                    .filter(|o| {
                        o.coupon_id == Some(c.id)
                            && o.user_id == user.id
                            && o.status != 0
                            && o.status != 2
                    })
                    .count() as i64;
                validate_coupon_rules(c, Some(plan.id), Some(period.as_key()), used, now)?;
                Some(idx)
            } else {
                None
            };

            let coupon_ref = coupon_idx.map(|i| db.coupons[i].clone());
            let (discount_amount, mut total_amount) =
                compute_discounts(base_amount, coupon_ref.as_ref(), user.discount);

            let mut surplus_amount: Option<i64> = None;
            let mut surplus_credit: Option<i64> = None;
            let mut surplus_order_ids: Option<Vec<i64>> = None;

            let is_active_sub = user.expired_at.is_none_or(|exp| exp > now);
            let order_type = if period == PlanPeriod::ResetTraffic {
                Order::TYPE_RESET_TRAFFIC
            } else if user.plan_id.is_some() && user.plan_id != Some(plan.id) && is_active_sub {
                if !policy.plan_change_enable {
                    return Err(AppError::business(
                        400,
                        400,
                        "目前不允许更改订阅，请联系客服或提交工单操作",
                    ));
                }
                if policy.surplus_enable {
                    let (calc_surplus, ids) = if user.expired_at.is_none() {
                        let last_onetime = db
                            .orders
                            .iter()
                            .filter(|o| {
                                o.user_id == user.id
                                    && o.period == "onetime"
                                    && o.status == Order::STATUS_COMPLETED
                            })
                            .max_by_key(|o| o.id)
                            .cloned();
                        if let Some(last) = last_onetime {
                            let paid = last
                                .total_amount
                                .saturating_add(last.balance_amount.unwrap_or(0));
                            let s = compute_onetime_surplus(
                                paid,
                                user.transfer_enable,
                                user.total_used_traffic(),
                            );
                            let ids = db
                                .orders
                                .iter()
                                .filter(|o| {
                                    o.user_id == user.id
                                        && o.period != "reset_traffic"
                                        && o.status == Order::STATUS_COMPLETED
                                })
                                .map(|o| o.id)
                                .collect();
                            (s, ids)
                        } else {
                            (0, Vec::new())
                        }
                    } else {
                        let completed: Vec<Order> = db
                            .orders
                            .iter()
                            .filter(|o| {
                                o.user_id == user.id
                                    && o.period != "reset_traffic"
                                    && o.period != "onetime"
                                    && o.status == Order::STATUS_COMPLETED
                            })
                            .cloned()
                            .collect();
                        let curr_plan_bytes = user.plan_id.and_then(|pid| {
                            db.plans
                                .iter()
                                .find(|p| p.id == pid)
                                .map(|p| plan_transfer_to_bytes(p.transfer_enable))
                        });
                        compute_periodic_surplus(
                            &completed,
                            now,
                            curr_plan_bytes,
                            user.total_used_traffic(),
                            policy.change_order_event_id == 1,
                        )
                    };
                    if calc_surplus > 0 {
                        surplus_amount = Some(calc_surplus);
                    }
                    if !ids.is_empty() {
                        surplus_order_ids = Some(ids);
                    }
                    if calc_surplus >= total_amount {
                        let credit = calc_surplus - total_amount;
                        if credit > 0 {
                            surplus_credit = Some(credit);
                        }
                        total_amount = 0;
                    } else {
                        total_amount -= calc_surplus;
                    }
                }
                Order::TYPE_UPGRADE
            } else if user.plan_id == Some(plan.id) && is_active_sub {
                Order::TYPE_RENEWAL
            } else {
                Order::TYPE_NEW_PURCHASE
            };

            // Commit mutations atomically: coupon limit decrement + balance deduction + insert order
            let mut coupon_id = None;
            if let Some(idx) = coupon_idx {
                if let Some(ref mut rem) = db.coupons[idx].limit_use {
                    if *rem <= 0 {
                        return Err(AppError::business(
                            400,
                            400,
                            "This coupon is no longer available",
                        ));
                    }
                    *rem -= 1;
                }
                coupon_id = Some(db.coupons[idx].id);
            }

            let mut balance_amount = None;
            if user.balance > 0 && total_amount > 0 {
                let deduct = user.balance.min(total_amount);
                let u_mut = db.users.iter_mut().find(|u| u.id == user.id).unwrap();
                if u_mut.balance < deduct {
                    return Err(AppError::business(400, 400, "Insufficient balance"));
                }
                u_mut.balance -= deduct;
                balance_amount = Some(deduct);
                total_amount -= deduct;
            }

            let mut invite_user_id = None;
            let mut commission_balance = 0;
            if let Some(inv_id) = user.invite_user_id
                && total_amount > 0
            {
                invite_user_id = Some(inv_id);
                if let Some(inviter) = db.users.iter().find(|u| u.id == inv_id) {
                    let eff_type = if inviter.commission_type == User::COMMISSION_TYPE_SYSTEM {
                        if policy.commission_first_time_enable {
                            User::COMMISSION_TYPE_ONETIME
                        } else {
                            User::COMMISSION_TYPE_PERIOD
                        }
                    } else {
                        inviter.commission_type
                    };
                    let eligible = match eff_type {
                        User::COMMISSION_TYPE_PERIOD => true,
                        User::COMMISSION_TYPE_ONETIME => !db
                            .orders
                            .iter()
                            .any(|o| o.user_id == user.id && o.status != 0 && o.status != 2),
                        _ => false,
                    };
                    if eligible {
                        let rate = inviter
                            .commission_rate
                            .map(i64::from)
                            .filter(|&r| r > 0)
                            .unwrap_or(policy.invite_commission_pct);
                        commission_balance = compute_commission_balance(total_amount, rate);
                    }
                }
            }

            let id = db.alloc_id();
            let order = Order {
                id,
                invite_user_id,
                user_id: user.id,
                plan_id: plan.id,
                coupon_id,
                payment_id: None,
                order_type,
                period: period.as_key().to_string(),
                trade_no: generate_order_no(now),
                callback_no: None,
                manual_paid: false,
                total_amount,
                handling_amount: None,
                discount_amount,
                surplus_amount,
                surplus_credit,
                balance_amount,
                surplus_order_ids: surplus_order_ids.map(Json),
                status: Order::STATUS_PENDING,
                commission_status: 0,
                commission_balance,
                actual_commission_balance: None,
                paid_at: None,
                created_at: now,
                updated_at: now,
            };
            db.orders.push(order.clone());
            Ok(order)
        })
    }

    fn prepare_checkout_tx(
        &self,
        user_id: i64,
        trade_no: String,
        payment: Option<Payment>,
    ) -> BoxFuture<'_, AppResult<CheckoutPrepareResult>> {
        Box::pin(async move {
            let mut db = self.db.lock().await;
            let order = db
                .orders
                .iter_mut()
                .find(|o| o.trade_no == trade_no && o.user_id == user_id && o.status == 0)
                .ok_or_else(|| {
                    AppError::business(400, 400, "Order does not exist or has been paid")
                })?;

            if order.total_amount == 0 {
                return Ok(CheckoutPrepareResult::FreeCompleted);
            }
            let payment = payment.ok_or_else(|| {
                AppError::business(400, 400, "Payment method is not available")
            })?;
            let handling = compute_handling_amount(
                order.total_amount,
                payment.handling_fee_fixed,
                payment.handling_fee_percent_bps,
            );
            order.handling_amount = handling;
            order.payment_id = Some(payment.id);
            let payable = order.total_amount.saturating_add(handling.unwrap_or(0));
            Ok(CheckoutPrepareResult::RequiresGateway {
                order: Box::new(order.clone()),
                payable_total_amount: payable,
            })
        })
    }

    fn mark_paid_and_open_tx(
        &self,
        trade_no: String,
        callback_no: String,
        paid_amount_cents: Option<i64>,
        verified_payment_id: Option<i64>,
        policy: OrderPolicyConfig,
        now: DateTime<Utc>,
    ) -> BoxFuture<'_, AppResult<PaidOutcome>> {
        Box::pin(async move {
            let trimmed_cb = callback_no.trim().to_string();
            let order_id = {
                let mut db = self.db.lock().await;
                if let Some(vpid) = verified_payment_id {
                    let bound_pid = db
                        .orders
                        .iter()
                        .find(|o| o.trade_no == trade_no)
                        .and_then(|o| o.payment_id);
                    match bound_pid {
                        Some(pid) if pid == vpid => {}
                        Some(_) => {
                            return Err(AppError::business(400, 400, "Payment channel mismatch"));
                        }
                        None => {
                            return Err(AppError::business(
                                400,
                                400,
                                "Order has no bound payment channel",
                            ));
                        }
                    }
                }
                if !trimmed_cb.is_empty() {
                    let existing_pid = db
                        .orders
                        .iter()
                        .find(|o| o.trade_no == trade_no)
                        .and_then(|o| o.payment_id);
                    let dup = db.orders.iter().any(|o| {
                        o.trade_no != trade_no
                            && o.payment_id == existing_pid
                            && o.callback_no.as_deref() == Some(trimmed_cb.as_str())
                    });
                    if dup {
                        return Err(AppError::business(
                            409,
                            409,
                            "Duplicate payment callback_no",
                        ));
                    }
                }
                let order = db
                    .orders
                    .iter_mut()
                    .find(|o| o.trade_no == trade_no)
                    .ok_or_else(|| AppError::business(400, 400202, "order is not found"))?;
                if order.status != Order::STATUS_PENDING {
                    let st = order.status;
                    let oid = order.id;
                    drop(db);
                    if st == Order::STATUS_PROCESSING
                        && let Some(opened) = self.open_processing_order_tx(oid, policy, now).await?
                    {
                        return Ok(PaidOutcome::Opened {
                            order_id: opened.id,
                            trade_no: opened.trade_no,
                        });
                    }
                    return Ok(PaidOutcome::AlreadyProcessed { status: st });
                }
                if let Some(paid_cents) = paid_amount_cents {
                    let expected = order
                        .total_amount
                        .saturating_add(order.handling_amount.unwrap_or(0));
                    if paid_cents < expected {
                        return Err(AppError::business(400, 400, "Payment amount mismatch"));
                    }
                }
                order.status = Order::STATUS_PROCESSING;
                order.paid_at = Some(now);
                order.callback_no = Some(trimmed_cb);
                order.updated_at = now;
                order.id
            };

            if let Some(opened) = self.open_processing_order_tx(order_id, policy, now).await? {
                Ok(PaidOutcome::Opened {
                    order_id: opened.id,
                    trade_no: opened.trade_no,
                })
            } else {
                Ok(PaidOutcome::AlreadyProcessed {
                    status: Order::STATUS_COMPLETED,
                })
            }
        })
    }

    fn open_processing_order_tx(
        &self,
        order_id: i64,
        policy: OrderPolicyConfig,
        now: DateTime<Utc>,
    ) -> BoxFuture<'_, AppResult<Option<Order>>> {
        Box::pin(async move {
            let mut db = self.db.lock().await;
            let Some(order_idx) = db.orders.iter().position(|o| o.id == order_id) else {
                return Ok(None);
            };
            if db.orders[order_idx].status != Order::STATUS_PROCESSING {
                return Ok(None);
            }
            let order = db.orders[order_idx].clone();
            let plan = db
                .plans
                .iter()
                .find(|p| p.id == order.plan_id)
                .cloned()
                .ok_or_else(|| AppError::business(400, 400, "订阅不存在"))?;

            if let Some(ref ids) = order.surplus_order_ids {
                for o in &mut db.orders {
                    if ids.0.contains(&o.id) {
                        o.status = Order::STATUS_DISCOUNTED;
                        o.updated_at = now;
                    }
                }
            }

            let user = db
                .users
                .iter_mut()
                .find(|u| u.id == order.user_id)
                .ok_or_else(|| AppError::business(400, 400, "The user does not exist"))?;

            if let Some(credit) = order.surplus_credit
                && credit > 0
            {
                user.balance = user.balance.saturating_add(credit);
            }

            let period = PlanPeriod::parse_flexible(&order.period).unwrap();
            let plan_bytes = plan_transfer_to_bytes(plan.transfer_enable);
            match period {
                PlanPeriod::Onetime => {
                    user.u = 0;
                    user.d = 0;
                    user.reset_count += 1;
                    user.last_reset_at = Some(now);
                    user.transfer_enable = plan_bytes;
                    user.plan_id = Some(plan.id);
                    user.group_id = plan.group_id;
                    user.expired_at = None;
                    user.next_reset_at = None;
                }
                PlanPeriod::ResetTraffic => {
                    user.u = 0;
                    user.d = 0;
                    user.reset_count += 1;
                    user.last_reset_at = Some(now);
                    user.next_reset_at =
                        calculate_next_reset_time(user, Some(&plan), policy.system_reset_method, now);
                }
                _ => {
                    let months = period.months().unwrap();
                    let was_lifetime = user.expired_at.is_none();
                    if order.order_type == Order::TYPE_UPGRADE {
                        user.expired_at = Some(now);
                    }
                    let base = user.expired_at.map(|e| e.max(now)).unwrap_or(now);
                    user.transfer_enable = plan_bytes;
                    user.plan_id = Some(plan.id);
                    user.group_id = plan.group_id;
                    user.expired_at = Some(add_months_clamped(base, months));
                    if was_lifetime || order.order_type == Order::TYPE_NEW_PURCHASE {
                        user.u = 0;
                        user.d = 0;
                        user.reset_count += 1;
                        user.last_reset_at = Some(now);
                    }
                    user.next_reset_at =
                        calculate_next_reset_time(user, Some(&plan), policy.system_reset_method, now);
                }
            }
            user.speed_limit = plan.speed_limit;
            user.device_limit = plan.device_limit;
            user.updated_at = now;

            db.orders[order_idx].status = Order::STATUS_COMPLETED;
            db.orders[order_idx].updated_at = now;
            Ok(Some(db.orders[order_idx].clone()))
        })
    }

    fn cancel_order_tx(
        &self,
        trade_no: String,
        user_id_filter: Option<i64>,
    ) -> BoxFuture<'_, AppResult<bool>> {
        Box::pin(async move {
            let mut db = self.db.lock().await;
            let idx = db
                .orders
                .iter()
                .position(|o| o.trade_no == trade_no)
                .ok_or_else(|| AppError::business(400, 400, "Order does not exist"))?;

            if let Some(uid) = user_id_filter
                && db.orders[idx].user_id != uid
            {
                return Err(AppError::business(400, 400, "Order does not exist"));
            }
            if db.orders[idx].status != Order::STATUS_PENDING {
                return Err(AppError::business(
                    400,
                    400,
                    "You can only cancel pending orders",
                ));
            }
            db.orders[idx].status = Order::STATUS_CANCELLED;
            let refund = db.orders[idx].balance_amount.unwrap_or(0);
            let uid = db.orders[idx].user_id;
            if refund > 0
                && let Some(u) = db.users.iter_mut().find(|u| u.id == uid)
            {
                u.balance = u.balance.saturating_add(refund);
            }
            Ok(true)
        })
    }

    fn cancel_expired_pending_orders_tx(
        &self,
        timeout_secs: i64,
        now: DateTime<Utc>,
    ) -> BoxFuture<'_, AppResult<Vec<String>>> {
        Box::pin(async move {
            let cutoff = now - Duration::seconds(timeout_secs.max(0));
            let trade_nos: Vec<String> = {
                let db = self.db.lock().await;
                db.orders
                    .iter()
                    .filter(|o| o.status == Order::STATUS_PENDING && o.created_at <= cutoff)
                    .map(|o| o.trade_no.clone())
                    .collect()
            };
            let mut cancelled = Vec::new();
            for tn in trade_nos {
                if let Ok(true) = self.cancel_order_tx(tn.clone(), None).await {
                    cancelled.push(tn);
                }
            }
            Ok(cancelled)
        })
    }

    fn list_user_orders(
        &self,
        user_id: i64,
        status: Option<i16>,
    ) -> BoxFuture<'_, AppResult<Vec<(Order, Option<Plan>)>>> {
        Box::pin(async move {
            let db = self.db.lock().await;
            let mut list: Vec<Order> = db
                .orders
                .iter()
                .filter(|o| o.user_id == user_id && status.is_none_or(|st| o.status == st))
                .cloned()
                .collect();
            list.sort_by_key(|a| std::cmp::Reverse(a.created_at));
            Ok(list
                .into_iter()
                .map(|o| {
                    let p = db.plans.iter().find(|p| p.id == o.plan_id).cloned();
                    (o, p)
                })
                .collect())
        })
    }

    fn find_user_order_detail(
        &self,
        user_id: i64,
        trade_no: &str,
    ) -> BoxFuture<'_, AppResult<Option<OrderWithRelations>>> {
        let tn = trade_no.to_string();
        Box::pin(async move {
            let db = self.db.lock().await;
            let Some(order) = db
                .orders
                .iter()
                .find(|o| o.user_id == user_id && o.trade_no == tn)
                .cloned()
            else {
                return Ok(None);
            };
            let plan = db.plans.iter().find(|p| p.id == order.plan_id).cloned();
            let payment = order
                .payment_id
                .and_then(|pid| db.payments.iter().find(|p| p.id == pid).cloned());
            let surplus_orders = order
                .surplus_order_ids
                .as_ref()
                .map(|ids| {
                    db.orders
                        .iter()
                        .filter(|o| ids.0.contains(&o.id))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            Ok(Some(OrderWithRelations {
                order,
                plan,
                payment,
                surplus_orders,
            }))
        })
    }

    fn find_user_order_status(
        &self,
        user_id: i64,
        trade_no: &str,
    ) -> BoxFuture<'_, AppResult<Option<i16>>> {
        let tn = trade_no.to_string();
        Box::pin(async move {
            Ok(self
                .db
                .lock()
                .await
                .orders
                .iter()
                .find(|o| o.user_id == user_id && o.trade_no == tn)
                .map(|o| o.status))
        })
    }

    fn assign_order_tx(
        &self,
        req: AdminOrderAssignRequest,
        _policy: OrderPolicyConfig,
        now: DateTime<Utc>,
    ) -> BoxFuture<'_, AppResult<String>> {
        Box::pin(async move {
            let mut db = self.db.lock().await;
            let user = db
                .users
                .iter()
                .find(|u| u.email == req.email)
                .cloned()
                .ok_or_else(|| AppError::business(404, 400202, "该用户不存在"))?;
            let id = db.alloc_id();
            let trade_no = generate_order_no(now);
            db.orders.push(Order {
                id,
                invite_user_id: user.invite_user_id,
                user_id: user.id,
                plan_id: req.plan_id,
                coupon_id: None,
                payment_id: None,
                order_type: Order::TYPE_NEW_PURCHASE,
                period: req.period,
                trade_no: trade_no.clone(),
                callback_no: None,
                manual_paid: false,
                total_amount: req.total_amount,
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
            });
            Ok(trade_no)
        })
    }
}

impl GiftCardStore for TransactionalHarness {
    fn load_check_snapshot(
        &self,
        user_id: i64,
        code_str: &str,
    ) -> BoxFuture<'_, AppResult<GiftCardCheckSnapshot>> {
        let code_str = code_str.to_string();
        Box::pin(async move {
            let db = self.db.lock().await;
            let code = db
                .gift_codes
                .iter()
                .find(|c| c.code == code_str)
                .cloned()
                .ok_or_else(|| AppError::business(400, 400, "兑换码不存在"))?;
            let template = db
                .gift_templates
                .iter()
                .find(|t| t.id == code.template_id)
                .cloned()
                .ok_or_else(|| AppError::business(400, 400, "该礼品卡类型不存在"))?;
            let user = db
                .users
                .iter()
                .find(|u| u.id == user_id)
                .cloned()
                .ok_or_else(|| AppError::business(400, 400, "用户信息未提供"))?;
            let has_completed_order = db
                .orders
                .iter()
                .any(|o| o.user_id == user_id && o.status == Order::STATUS_COMPLETED);
            let usages: Vec<&GiftCardUsage> = db
                .gift_usages
                .iter()
                .filter(|u| u.template_id == template.id && u.user_id == user_id)
                .collect();
            let user_usage_count = usages.len() as i64;
            let last_usage_at = usages.iter().map(|u| u.created_at).max();
            let reward_plan = template
                .rewards
                .0
                .get("plan_id")
                .and_then(Value::as_i64)
                .and_then(|pid| db.plans.iter().find(|p| p.id == pid).cloned());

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
        _system_reset_method: i16,
        now: DateTime<Utc>,
    ) -> BoxFuture<'_, AppResult<GiftCardRedeemResponse>> {
        Box::pin(async move {
            let mut db = self.db.lock().await;
            let code_idx = db
                .gift_codes
                .iter()
                .position(|c| c.code == code_str)
                .ok_or_else(|| AppError::business(400, 400, "兑换码不存在"))?;
            let code = db.gift_codes[code_idx].clone();
            let template = db
                .gift_templates
                .iter()
                .find(|t| t.id == code.template_id)
                .cloned()
                .ok_or_else(|| AppError::business(400, 400, "该礼品卡类型不存在"))?;
            let user_idx = db
                .users
                .iter()
                .position(|u| u.id == user_id)
                .ok_or_else(|| AppError::business(400, 400, "用户信息未提供"))?;
            let user = db.users[user_idx].clone();

            validate_code_and_template_active(&template, &code, now)?;
            let has_completed = db
                .orders
                .iter()
                .any(|o| o.user_id == user_id && o.status == Order::STATUS_COMPLETED);
            let user_usages: Vec<&GiftCardUsage> = db
                .gift_usages
                .iter()
                .filter(|u| u.template_id == template.id && u.user_id == user_id)
                .collect();
            let (can_redeem, reason) = check_gift_card_eligibility(
                &template,
                &user,
                has_completed,
                user_usages.len() as i64,
                user_usages.iter().map(|u| u.created_at).max(),
                now,
            );
            if !can_redeem {
                return Err(AppError::business(
                    400,
                    400,
                    reason.unwrap_or_else(|| "您不满足此礼品卡的使用条件".to_string()),
                ));
            }

            let (actual_rewards, mult_bps) = calculate_actual_rewards(&template, now);
            if let Some(bal) = actual_rewards.get("balance").and_then(Value::as_i64)
                && bal > 0
            {
                db.users[user_idx].balance = db.users[user_idx].balance.saturating_add(bal);
            }
            if let Some(tf) = actual_rewards.get("transfer_enable").and_then(Value::as_i64)
                && tf > 0
            {
                db.users[user_idx].transfer_enable =
                    db.users[user_idx].transfer_enable.saturating_add(tf);
            }

            let mut invite_rewards = None;
            if let Some(inv_id) = user.invite_user_id
                && inv_id != user.id
                && let Some(rate_bps) = parse_invite_reward_rate_bps(&actual_rewards)
                && rate_bps > 0
                && let Some(inv_idx) = db.users.iter().position(|u| u.id == inv_id)
            {
                let mut map = Map::new();
                if let Some(bal) = actual_rewards.get("balance").and_then(Value::as_i64)
                    && bal > 0
                {
                    let inv_bal = ((i128::from(bal) * i128::from(rate_bps)) / 10_000) as i64;
                    if inv_bal > 0 {
                        db.users[inv_idx].balance += inv_bal;
                        map.insert("balance".to_string(), json!(inv_bal));
                    }
                }
                if !map.is_empty() {
                    invite_rewards = Some(Value::Object(map));
                }
            }

            db.gift_codes[code_idx].status = CODE_STATUS_USED;
            db.gift_codes[code_idx].user_id = Some(user.id);
            db.gift_codes[code_idx].used_at = Some(now);
            db.gift_codes[code_idx].usage_count += 1;
            if template.card_type == CARD_TYPE_MYSTERY {
                db.gift_codes[code_idx].actual_rewards = Some(Json(actual_rewards.clone()));
            }

            let uid_usage = db.alloc_id();
            let plan_id_at_use = db.users[user_idx].plan_id;
            db.gift_usages.push(GiftCardUsage {
                id: uid_usage,
                code_id: code.id,
                template_id: template.id,
                user_id: user.id,
                invite_user_id: user.invite_user_id,
                rewards_given: Json(actual_rewards.clone()),
                invite_rewards: invite_rewards.clone().map(Json),
                user_level_at_use: None,
                plan_id_at_use,
                multiplier_bps: mult_bps,
                ip_address,
                user_agent,
                notes: None,
                created_at: now,
            });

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
            let db = self.db.lock().await;
            let mut list: Vec<GiftCardUsage> = db
                .gift_usages
                .iter()
                .filter(|u| u.user_id == user_id)
                .cloned()
                .collect();
            list.sort_by_key(|a| std::cmp::Reverse(a.created_at));
            let total = list.len() as i64;
            let skip = ((page - 1) * per_page) as usize;
            let page_rows = list
                .into_iter()
                .skip(skip)
                .take(per_page as usize)
                .map(|usage| GiftCardUsageRow {
                    code: db.gift_codes.iter().find(|c| c.id == usage.code_id).cloned(),
                    template: db
                        .gift_templates
                        .iter()
                        .find(|t| t.id == usage.template_id)
                        .cloned(),
                    invite_user: None,
                    usage,
                })
                .collect();
            Ok((page_rows, total))
        })
    }

    fn find_user_usage_detail(
        &self,
        user_id: i64,
        usage_id: i64,
    ) -> BoxFuture<'_, AppResult<Option<GiftCardUsageRow>>> {
        Box::pin(async move {
            let db = self.db.lock().await;
            let Some(usage) = db
                .gift_usages
                .iter()
                .find(|u| u.user_id == user_id && u.id == usage_id)
                .cloned()
            else {
                return Ok(None);
            };
            Ok(Some(GiftCardUsageRow {
                code: db.gift_codes.iter().find(|c| c.id == usage.code_id).cloned(),
                template: db
                    .gift_templates
                    .iter()
                    .find(|t| t.id == usage.template_id)
                    .cloned(),
                invite_user: usage
                    .invite_user_id
                    .and_then(|id| db.users.iter().find(|u| u.id == id).cloned()),
                usage,
            }))
        })
    }
}

impl TicketStore for TransactionalHarness {
    fn list_user_tickets(&self, user_id: i64) -> BoxFuture<'_, AppResult<Vec<Ticket>>> {
        Box::pin(async move {
            let mut list: Vec<Ticket> = self
                .db
                .lock()
                .await
                .tickets
                .iter()
                .filter(|t| t.user_id == user_id)
                .cloned()
                .collect();
            list.sort_by_key(|a| std::cmp::Reverse(a.created_at));
            Ok(list)
        })
    }

    fn find_user_ticket_with_messages(
        &self,
        user_id: i64,
        ticket_id: i64,
    ) -> BoxFuture<'_, AppResult<Option<(Ticket, Vec<TicketMessage>)>>> {
        Box::pin(async move {
            let db = self.db.lock().await;
            let Some(t) = db
                .tickets
                .iter()
                .find(|t| t.id == ticket_id && t.user_id == user_id)
                .cloned()
            else {
                return Ok(None);
            };
            let msgs = db
                .ticket_messages
                .iter()
                .filter(|m| m.ticket_id == t.id)
                .cloned()
                .collect();
            Ok(Some((t, msgs)))
        })
    }

    fn create_ticket_tx(
        &self,
        user_id: i64,
        subject: String,
        level: i16,
        message: String,
    ) -> BoxFuture<'_, AppResult<Ticket>> {
        Box::pin(async move {
            let mut db = self.db.lock().await;
            if db
                .tickets
                .iter()
                .any(|t| t.user_id == user_id && t.status == TICKET_STATUS_OPEN)
            {
                return Err(AppError::business(400, 400, "存在未关闭的工单"));
            }
            let now = Utc::now();
            let tid = db.alloc_id();
            let ticket = Ticket {
                id: tid,
                user_id,
                subject,
                level,
                status: TICKET_STATUS_OPEN,
                reply_status: TICKET_REPLY_WAITING,
                last_reply_user_id: Some(user_id),
                created_at: now,
                updated_at: now,
            };
            db.tickets.push(ticket.clone());
            let mid = db.alloc_id();
            db.ticket_messages.push(TicketMessage {
                id: mid,
                user_id,
                ticket_id: tid,
                message,
                created_at: now,
                updated_at: now,
            });
            Ok(ticket)
        })
    }

    fn reply_user_ticket_tx(
        &self,
        user_id: i64,
        ticket_id: i64,
        message: String,
        must_wait_reply: bool,
    ) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let mut db = self.db.lock().await;
            let t_idx = db
                .tickets
                .iter()
                .position(|t| t.id == ticket_id && t.user_id == user_id)
                .ok_or_else(|| AppError::business(400, 400, "Ticket does not exist"))?;
            if db.tickets[t_idx].status != TICKET_STATUS_OPEN {
                return Err(AppError::business(
                    400,
                    400,
                    "The ticket is closed and cannot be replied",
                ));
            }
            if must_wait_reply {
                let last_uid = db
                    .ticket_messages
                    .iter()
                    .filter(|m| m.ticket_id == ticket_id)
                    .max_by_key(|m| m.id)
                    .map(|m| m.user_id);
                if last_uid == Some(user_id) {
                    return Err(AppError::business(
                        400,
                        400,
                        "Please wait for the technical enginneer to reply",
                    ));
                }
            }
            let now = Utc::now();
            let mid = db.alloc_id();
            db.ticket_messages.push(TicketMessage {
                id: mid,
                user_id,
                ticket_id,
                message,
                created_at: now,
                updated_at: now,
            });
            db.tickets[t_idx].reply_status = TICKET_REPLY_WAITING;
            db.tickets[t_idx].last_reply_user_id = Some(user_id);
            db.tickets[t_idx].updated_at = now;
            Ok(())
        })
    }

    fn reply_admin_ticket_tx(
        &self,
        ticket_id: i64,
        message: String,
        admin_user_id: i64,
    ) -> BoxFuture<'_, AppResult<TicketMessage>> {
        Box::pin(async move {
            let mut db = self.db.lock().await;
            let t_idx = db
                .tickets
                .iter()
                .position(|t| t.id == ticket_id)
                .ok_or_else(|| AppError::business(400, 400, "工单不存在"))?;
            let now = Utc::now();
            let mid = db.alloc_id();
            let msg = TicketMessage {
                id: mid,
                user_id: admin_user_id,
                ticket_id,
                message,
                created_at: now,
                updated_at: now,
            };
            db.ticket_messages.push(msg.clone());
            db.tickets[t_idx].reply_status = TICKET_REPLY_REPLIED;
            db.tickets[t_idx].last_reply_user_id = Some(admin_user_id);
            Ok(msg)
        })
    }

    fn close_user_ticket(&self, user_id: i64, ticket_id: i64) -> BoxFuture<'_, AppResult<bool>> {
        Box::pin(async move {
            let mut db = self.db.lock().await;
            let t = db
                .tickets
                .iter_mut()
                .find(|t| t.id == ticket_id && t.user_id == user_id)
                .ok_or_else(|| AppError::business(400, 400, "Ticket does not exist"))?;
            t.status = TICKET_STATUS_CLOSED;
            Ok(true)
        })
    }

    fn close_ticket_any(&self, ticket_id: i64) -> BoxFuture<'_, AppResult<bool>> {
        Box::pin(async move {
            let mut db = self.db.lock().await;
            let t = db
                .tickets
                .iter_mut()
                .find(|t| t.id == ticket_id)
                .ok_or_else(|| AppError::business(400, 400, "工单不存在"))?;
            t.status = TICKET_STATUS_CLOSED;
            Ok(true)
        })
    }

    fn find_user_by_id(&self, user_id: i64) -> BoxFuture<'_, AppResult<Option<User>>> {
        Box::pin(async move {
            Ok(self
                .db
                .lock()
                .await
                .users
                .iter()
                .find(|u| u.id == user_id)
                .cloned())
        })
    }
}

impl UserCenterStore for TransactionalHarness {
    fn find_user_by_id(&self, user_id: i64) -> BoxFuture<'_, AppResult<Option<User>>> {
        Box::pin(async move {
            Ok(self
                .db
                .lock()
                .await
                .users
                .iter()
                .find(|u| u.id == user_id)
                .cloned())
        })
    }

    fn find_plan_by_id(&self, plan_id: i64) -> BoxFuture<'_, AppResult<Option<Plan>>> {
        Box::pin(async move {
            Ok(self
                .db
                .lock()
                .await
                .plans
                .iter()
                .find(|p| p.id == plan_id)
                .cloned())
        })
    }

    fn update_user_security(
        &self,
        user_id: i64,
        new_uuid: Uuid,
        new_token: String,
    ) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let mut db = self.db.lock().await;
            if let Some(u) = db.users.iter_mut().find(|u| u.id == user_id) {
                u.uuid = new_uuid;
                u.token = new_token;
            }
            Ok(())
        })
    }

    fn change_user_password_tx(
        &self,
        user_id: i64,
        new_hash: String,
        keep_session_id: Option<i64>,
    ) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let mut db = self.db.lock().await;
            if let Some(u) = db.users.iter_mut().find(|u| u.id == user_id) {
                u.password = new_hash;
                u.password_algo = None;
                u.password_salt = None;
            }
            db.sessions
                .retain(|s| s.tokenable_id != user_id || Some(s.id) == keep_session_id);
            Ok(())
        })
    }

    fn update_user_preferences(
        &self,
        user_id: i64,
        remind_expire: Option<bool>,
        remind_traffic: Option<bool>,
    ) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let mut db = self.db.lock().await;
            if let Some(u) = db.users.iter_mut().find(|u| u.id == user_id) {
                if let Some(v) = remind_expire {
                    u.remind_expire = v;
                }
                if let Some(v) = remind_traffic {
                    u.remind_traffic = v;
                }
            }
            Ok(())
        })
    }

    fn get_user_dashboard_stat(&self, user_id: i64) -> BoxFuture<'_, AppResult<[i64; 3]>> {
        Box::pin(async move {
            let db = self.db.lock().await;
            let o = db
                .orders
                .iter()
                .filter(|x| x.user_id == user_id && x.status == 0)
                .count() as i64;
            let t = db
                .tickets
                .iter()
                .filter(|x| x.user_id == user_id && x.status == 0)
                .count() as i64;
            let i = db
                .users
                .iter()
                .filter(|x| x.invite_user_id == Some(user_id))
                .count() as i64;
            Ok([o, t, i])
        })
    }

    fn transfer_commission_tx(&self, user_id: i64, amount: i64) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let mut db = self.db.lock().await;
            let u = db
                .users
                .iter_mut()
                .find(|u| u.id == user_id)
                .ok_or_else(|| AppError::business(400, 400, "The user does not exist"))?;
            if amount > u.commission_balance {
                return Err(AppError::business(
                    400,
                    400,
                    "Insufficient commission balance",
                ));
            }
            u.commission_balance -= amount;
            u.balance += amount;
            Ok(())
        })
    }

    fn list_active_sessions(
        &self,
        user_id: i64,
    ) -> BoxFuture<'_, AppResult<Vec<PersonalAccessToken>>> {
        Box::pin(async move {
            Ok(self
                .db
                .lock()
                .await
                .sessions
                .iter()
                .filter(|s| s.tokenable_id == user_id)
                .cloned()
                .collect())
        })
    }

    fn remove_active_session(&self, user_id: i64, session_id: i64) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            self.db
                .lock()
                .await
                .sessions
                .retain(|s| !(s.tokenable_id == user_id && s.id == session_id));
            Ok(())
        })
    }

    fn cache_set(&self, key: &str, value: &str, _ttl_secs: u64) -> BoxFuture<'_, AppResult<()>> {
        let (k, v) = (key.to_string(), value.to_string());
        Box::pin(async move {
            self.db.lock().await.kv_cache.insert(k, v);
            Ok(())
        })
    }

    fn cache_get(&self, key: &str) -> BoxFuture<'_, AppResult<Option<String>>> {
        let k = key.to_string();
        Box::pin(async move { Ok(self.db.lock().await.kv_cache.get(&k).cloned()) })
    }

    fn list_available_servers_for_group(
        &self,
        group_id: i64,
    ) -> BoxFuture<'_, AppResult<Vec<Server>>> {
        Box::pin(async move {
            let db = self.db.lock().await;
            Ok(db
                .servers
                .iter()
                .filter(|s| {
                    s.show
                        && s.group_ids.0.iter().any(|v| {
                            v.as_i64() == Some(group_id)
                                || v.as_str() == Some(&group_id.to_string())
                        })
                        && s.transfer_enable
                            .is_none_or(|cap| cap == 0 || s.u + s.d < cap)
                })
                .cloned()
                .collect())
        })
    }

    fn create_invite_code_tx(
        &self,
        user_id: i64,
        gen_limit: i64,
        code: String,
    ) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async move {
            let mut db = self.db.lock().await;
            let count = db
                .invite_codes
                .iter()
                .filter(|c| c.user_id == user_id && !c.status)
                .count() as i64;
            if count >= gen_limit {
                return Err(AppError::business(
                    400,
                    400,
                    "The maximum number of creations has been reached",
                ));
            }
            let now = Utc::now();
            let id = db.alloc_id();
            db.invite_codes.push(InviteCode {
                id,
                user_id,
                code,
                status: false,
                pv: 0,
                created_at: now,
                updated_at: now,
            });
            Ok(())
        })
    }

    fn get_invite_stats(&self, user_id: i64) -> BoxFuture<'_, AppResult<UserInviteStatsRaw>> {
        Box::pin(async move {
            let db = self.db.lock().await;
            let codes = db
                .invite_codes
                .iter()
                .filter(|c| c.user_id == user_id && !c.status)
                .cloned()
                .collect();
            let registered_count = db
                .users
                .iter()
                .filter(|u| u.invite_user_id == Some(user_id))
                .count() as i64;
            let valid_commission = db
                .commission_logs
                .iter()
                .filter(|l| l.invite_user_id == user_id)
                .map(|l| l.get_amount)
                .sum();
            let uncheck_commission = db
                .orders
                .iter()
                .filter(|o| {
                    o.invite_user_id == Some(user_id)
                        && o.status == Order::STATUS_COMPLETED
                        && o.commission_status == 0
                })
                .map(|o| o.commission_balance)
                .sum();
            Ok(UserInviteStatsRaw {
                codes,
                registered_count,
                valid_commission,
                uncheck_commission,
            })
        })
    }

    fn list_commission_logs(
        &self,
        user_id: i64,
        current: i64,
        page_size: i64,
    ) -> BoxFuture<'_, AppResult<(Vec<CommissionLog>, i64)>> {
        Box::pin(async move {
            let db = self.db.lock().await;
            let mut list: Vec<CommissionLog> = db
                .commission_logs
                .iter()
                .filter(|l| l.invite_user_id == user_id && l.get_amount > 0)
                .cloned()
                .collect();
            list.sort_by_key(|a| std::cmp::Reverse(a.created_at));
            let total = list.len() as i64;
            let skip = ((current - 1) * page_size) as usize;
            Ok((list.into_iter().skip(skip).take(page_size as usize).collect(), total))
        })
    }

    fn list_notices(
        &self,
        current: i64,
        page_size: i64,
    ) -> BoxFuture<'_, AppResult<(Vec<Notice>, i64)>> {
        Box::pin(async move {
            let db = self.db.lock().await;
            let mut list: Vec<Notice> = db.notices.iter().filter(|n| n.show).cloned().collect();
            list.sort_by_key(|n| (n.sort.unwrap_or(i32::MAX), -n.id));
            let total = list.len() as i64;
            let skip = ((current - 1) * page_size) as usize;
            Ok((list.into_iter().skip(skip).take(page_size as usize).collect(), total))
        })
    }

    fn find_visible_knowledge(&self, id: i64) -> BoxFuture<'_, AppResult<Option<Knowledge>>> {
        Box::pin(async move {
            Ok(self
                .db
                .lock()
                .await
                .knowledges
                .iter()
                .find(|k| k.show && k.id == id)
                .cloned())
        })
    }

    fn list_visible_knowledge(
        &self,
        language: Option<&str>,
        keyword: Option<&str>,
    ) -> BoxFuture<'_, AppResult<Vec<Knowledge>>> {
        let lang = language.map(str::to_string);
        let kw = keyword.map(|k| k.to_lowercase());
        Box::pin(async move {
            let db = self.db.lock().await;
            Ok(db
                .knowledges
                .iter()
                .filter(|k| {
                    k.show
                        && lang.as_deref().is_none_or(|l| k.language == l)
                        && kw.as_deref().is_none_or(|w| {
                            k.title.to_lowercase().contains(w) || k.body.to_lowercase().contains(w)
                        })
                })
                .cloned()
                .collect())
        })
    }

    fn list_knowledge_categories(&self) -> BoxFuture<'_, AppResult<Vec<String>>> {
        Box::pin(async move {
            let mut cats: Vec<String> = self
                .db
                .lock()
                .await
                .knowledges
                .iter()
                .map(|k| k.category.clone())
                .collect();
            cats.sort();
            cats.dedup();
            Ok(cats)
        })
    }

    fn list_user_traffic_logs(
        &self,
        user_id: i64,
        since: DateTime<Utc>,
    ) -> BoxFuture<'_, AppResult<Vec<StatUser>>> {
        Box::pin(async move {
            let mut list: Vec<StatUser> = self
                .db
                .lock()
                .await
                .stat_users
                .iter()
                .filter(|s| s.user_id == user_id && s.record_at >= since)
                .cloned()
                .collect();
            list.sort_by_key(|a| std::cmp::Reverse(a.record_at));
            Ok(list)
        })
    }
}

// =============================================================================
// Fixture Builders
// =============================================================================

fn make_user(id: i64, email: &str, password_plain: &str) -> User {
    let now = Utc::now();
    User {
        id,
        invite_user_id: None,
        parent_id: None,
        telegram_id: None,
        email: email.to_string(),
        password: hex::encode(Md5::digest(password_plain.as_bytes())),
        password_algo: Some("md5".to_string()),
        password_salt: None,
        balance: 0,
        discount: None,
        commission_type: User::COMMISSION_TYPE_SYSTEM,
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
        last_login_at: Some(now),
        last_login_ip: None,
        uuid: Uuid::new_v4(),
        group_id: None,
        plan_id: None,
        speed_limit: None,
        device_limit: None,
        online_count: 0,
        last_online_at: None,
        remind_expire: true,
        remind_traffic: true,
        token: format!("tok{id:029}"),
        expired_at: None,
        next_reset_at: None,
        last_reset_at: None,
        reset_count: 0,
        remarks: None,
        created_at: now,
        updated_at: now,
    }
}

fn make_plan(id: i64, name: &str, group_id: i64, gb: i64, monthly_cents: i64) -> Plan {
    let now = Utc::now();
    let mut prices = BTreeMap::new();
    prices.insert("monthly".to_string(), monthly_cents);
    prices.insert("yearly".to_string(), monthly_cents * 10);
    prices.insert("reset_traffic".to_string(), 500);
    Plan {
        id,
        group_id: Some(group_id),
        transfer_enable: gb * GB,
        name: name.to_string(),
        prices: Json(prices),
        sell: true,
        speed_limit: Some(500),
        device_limit: Some(5),
        show: true,
        sort: Some(id as i32),
        renew: true,
        content: Some("Quota: {{transfer}}GB / {{speed}}Mbps".to_string()),
        tags: Json(vec!["Popular".to_string()]),
        reset_traffic_method: Some(1),
        capacity_limit: None,
        created_at: now,
        updated_at: now,
    }
}

struct TestEnv {
    harness: Arc<TransactionalHarness>,
    app: Router,
    openapi: utoipa::openapi::OpenApi,
    jwt: JwtManager,
    order_service: OrderService,
}

async fn setup_env() -> TestEnv {
    let harness = Arc::new(TransactionalHarness::default());
    let now = Utc::now();

    {
        let mut db = harness.db.lock().await;
        db.next_id = 1000;
        db.settings_db
            .insert("app_name".to_string(), Some("XboardRust".to_string()));
        db.settings_db.insert(
            "app_url".to_string(),
            Some("https://panel.example.com".to_string()),
        );
        db.settings_db
            .insert("invite_commission".to_string(), Some("20".to_string()));
        db.settings_db
            .insert("invite_gen_limit".to_string(), Some("2".to_string()));
        db.settings_db
            .insert("currency".to_string(), Some("CNY".to_string()));
        db.settings_db
            .insert("currency_symbol".to_string(), Some("¥".to_string()));
        db.settings_db
            .insert("commission_withdraw_limit".to_string(), Some("10".to_string()));

        // Inviter (id=1) and Buyer (id=2)
        let mut inviter = make_user(1, "inviter@example.com", "Inviter123!");
        inviter.commission_balance = 1500;
        let mut buyer = make_user(2, "buyer@example.com", "OldPass123!");
        buyer.invite_user_id = Some(1);
        buyer.balance = 500; // ¥5.00
        buyer.commission_balance = 1000; // ¥10.00
        db.users.push(inviter);
        db.users.push(buyer);

        // Plans: Basic ¥20/mo (id=10), Pro ¥50/mo (id=20), Lite ¥10/mo (id=30)
        db.plans.push(make_plan(10, "Basic", 1, 100, 2000));
        db.plans.push(make_plan(20, "Pro", 2, 500, 5000));
        db.plans.push(make_plan(30, "Lite", 1, 50, 1000));

        // Limited coupon: ¥5.00 off, limit_use = 1
        db.coupons.push(Coupon {
            id: 1,
            code: "SAVE500".to_string(),
            name: "¥5 Off".to_string(),
            coupon_type: 1,
            value: 500,
            show: true,
            limit_use: Some(1),
            limit_use_with_user: Some(1),
            limit_plan_ids: Some(Json(vec![10, 20])),
            limit_period: Some(Json(vec!["monthly".to_string()])),
            started_at: now - Duration::hours(1),
            ended_at: now + Duration::days(7),
            created_at: now,
            updated_at: now,
        });

        // Enabled EPay + Stripe payments
        db.payments.push(Payment {
            id: 1,
            uuid: "epay-uuid-001".to_string(),
            payment: "EPay".to_string(),
            name: "易支付".to_string(),
            icon: Some("💳".to_string()),
            config: Json(json!({
                "url": "https://epay.example.com",
                "pid": "1001",
                "key": "epay_test_secret",
                "type": "alipay"
            })),
            notify_domain: None,
            handling_fee_fixed: Some(50),
            handling_fee_percent_bps: Some(200), // 2.00%
            enable: true,
            sort: Some(1),
            created_at: now,
            updated_at: now,
        });
        db.payments.push(Payment {
            id: 2,
            uuid: "stripe-uuid-002".to_string(),
            payment: "StripeCredit".to_string(),
            name: "Stripe".to_string(),
            icon: Some("💜".to_string()),
            config: Json(json!({
                "stripe_sk_live": "sk_live_test",
                "stripe_pk_live": "pk_live_12345",
                "stripe_webhook_key": "whsec_test"
            })),
            notify_domain: None,
            handling_fee_fixed: None,
            handling_fee_percent_bps: None,
            enable: true,
            sort: Some(2),
            created_at: now,
            updated_at: now,
        });

        // Server in group 1
        db.servers.push(Server {
            id: 101,
            server_type: "vless".to_string(),
            code: Some("hk-01".to_string()),
            parent_id: None,
            machine_id: None,
            group_ids: Json(vec![json!(1)]),
            route_ids: Json(vec![]),
            name: "HK 01".to_string(),
            rate_bps: 15_000, // 1.5x
            rate_time_enable: false,
            rate_time_ranges: None,
            transfer_enable: None,
            u: 0,
            d: 0,
            tags: Json(vec!["HK".to_string()]),
            excludes: None,
            ips: None,
            host: "hk1.example.com".to_string(),
            port: "443".to_string(),
            server_port: 443,
            protocol_settings: Json(json!({})),
            custom_outbounds: None,
            custom_routes: None,
            cert_config: None,
            show: true,
            enabled: Some(true),
            sort: Some(1),
            config_version: 1,
            created_at: now,
            updated_at: now,
        });
        db.kv_cache.insert(
            "SERVER_VLESS_LAST_CHECK_AT_101".to_string(),
            now.timestamp().to_string(),
        );

        // Notice, Knowledge, Traffic log
        db.notices.push(Notice {
            id: 1,
            sort: Some(1),
            title: "Welcome".to_string(),
            content: "System online".to_string(),
            show: true,
            img_url: None,
            tags: Json(vec!["Announcement".to_string()]),
            created_at: now,
            updated_at: now,
        });
        db.knowledges.push(Knowledge {
            id: 1,
            language: "zh-CN".to_string(),
            category: "QuickStart".to_string(),
            title: "Setup {{siteName}}".to_string(),
            body: "Welcome to {{siteName}}! <!--access start-->Sub: {{subscribeUrl}}<!--access end-->"
                .to_string(),
            sort: Some(1),
            show: true,
            created_at: now,
            updated_at: now,
        });
        db.stat_users.push(StatUser {
            id: 1,
            user_id: 2,
            server_rate_bps: 15_000,
            u: 1024,
            d: 2048,
            record_type: "d".to_string(),
            record_at: now,
            created_at: now,
            updated_at: now,
        });
        db.commission_logs.push(CommissionLog {
            id: 1,
            invite_user_id: 2,
            user_id: 99,
            trade_no: "ORD-HIST-1".to_string(),
            order_amount: 5000,
            get_amount: 1000,
            created_at: now,
            updated_at: now,
        });

        // Gift card template + single-use code (with 20% inviter bonus)
        db.gift_templates.push(GiftCardTemplate {
            id: 1,
            name: "¥20 Balance Card".to_string(),
            description: Some("Adds 2000 cents".to_string()),
            card_type: 1,
            status: true,
            conditions: None,
            rewards: Json(json!({
                "balance": 2000,
                "invite_reward_rate": 0.2
            })),
            limits: Some(Json(json!({"max_use_per_user": 1}))),
            special_config: None,
            icon: Some("🎁".to_string()),
            background_image: None,
            theme_color: "#1890ff".to_string(),
            sort: 1,
            admin_id: 1,
            created_at: now,
            updated_at: now,
        });
        db.gift_codes.push(GiftCardCode {
            id: 1,
            template_id: 1,
            code: "GIFT2026ABCD".to_string(),
            batch_id: Some("batch_1".to_string()),
            status: 0,
            user_id: None,
            used_at: None,
            expires_at: Some(now + Duration::days(30)),
            actual_rewards: None,
            usage_count: 0,
            max_usage: 1,
            metadata: None,
            created_at: now,
            updated_at: now,
        });

        // Active sessions for buyer
        db.sessions.push(PersonalAccessToken {
            id: 501,
            tokenable_type: "App\\Models\\User".to_string(),
            tokenable_id: 2,
            name: "current-device".to_string(),
            token: "hash-current".to_string(),
            abilities: Json(vec!["*".to_string()]),
            last_used_at: Some(now),
            expires_at: Some(now + Duration::days(30)),
            created_at: now,
            updated_at: now,
        });
        db.sessions.push(PersonalAccessToken {
            id: 502,
            tokenable_type: "App\\Models\\User".to_string(),
            tokenable_id: 2,
            name: "old-phone".to_string(),
            token: "hash-old".to_string(),
            abilities: Json(vec!["*".to_string()]),
            last_used_at: Some(now),
            expires_at: Some(now + Duration::days(30)),
            created_at: now,
            updated_at: now,
        });
    }

    let settings = SettingService::with_store(harness.clone(), StdDuration::from_secs(60));
    let jwt = JwtManager::new("test-commerce-secret-key-at-least-32-bytes!", 3600).unwrap();
    let auth = AuthService::new(harness.clone(), jwt.clone());
    let registry = PaymentGatewayRegistry::with_default_client().unwrap();

    let plan_svc = PlanService::new(settings.clone(), harness.clone());
    let coupon_svc = CouponService::new(harness.clone());
    let payment_svc = PaymentService::new(settings.clone(), registry, harness.clone());
    let order_svc = OrderService::new(settings.clone(), payment_svc.clone(), harness.clone());
    let gift_svc = GiftCardService::new(settings.clone(), harness.clone());
    let ticket_svc = TicketService::new(settings.clone(), harness.clone());
    let user_svc = UserCenterService::with_default_http(settings, harness.clone()).unwrap();

    let state = AppState::from_auth_only(auth).with_user_commerce(
        plan_svc,
        coupon_svc,
        payment_svc,
        order_svc.clone(),
        gift_svc,
        ticket_svc,
        user_svc,
    );
    let (app, openapi) = build_router_with_openapi(state);

    TestEnv {
        harness,
        app,
        openapi,
        jwt,
        order_service: order_svc,
    }
}

fn bearer_for(jwt: &JwtManager, user_id: i64, email: &str, session_id: Option<i64>) -> String {
    let mut principal = AuthenticatedUser {
        id: user_id,
        email: email.to_string(),
        uuid: Uuid::new_v4(),
        group_id: Some(1),
        plan_id: None,
        is_admin: false,
        is_staff: false,
        banned: false,
        session_id,
    };
    principal.session_id = session_id;
    format!("Bearer {}", jwt.sign_user(&principal).unwrap())
}

async fn send_json(
    app: &Router,
    method: &str,
    uri: &str,
    auth: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(a) = auth {
        builder = builder.header("Authorization", a);
    }
    let req = if let Some(b) = body {
        builder
            .header("Content-Type", "application/json")
            .body(Body::from(b.to_string()))
            .unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1024 * 1024).await.unwrap();
    let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
        Value::String(String::from_utf8_lossy(&bytes).to_string())
    });
    (status, val)
}

fn build_epay_notify_uri(trade_no: &str, callback_no: &str, money: &str) -> String {
    let mut params = BTreeMap::from([
        ("money".to_string(), money.to_string()),
        ("name".to_string(), trade_no.to_string()),
        ("out_trade_no".to_string(), trade_no.to_string()),
        ("pid".to_string(), "1001".to_string()),
        ("trade_no".to_string(), callback_no.to_string()),
        ("trade_status".to_string(), "TRADE_SUCCESS".to_string()),
        ("type".to_string(), "alipay".to_string()),
    ]);
    let sign = md5_hex(format!("{}epay_test_secret", join_raw_sorted(&params)).as_bytes());
    params.insert("sign".to_string(), sign);
    params.insert("sign_type".to_string(), "MD5".to_string());
    let qs: String = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(params)
        .finish();
    format!("/api/v1/guest/payment/notify/EPay/epay-uuid-001?{qs}")
}

// =============================================================================
// Test 1: Full Order Lifecycle (New -> Concurrent Notify -> Upgrade Surplus -> Free Checkout)
// =============================================================================

#[tokio::test]
async fn order_lifecycle_new_concurrent_notify_idempotency_and_upgrade_surplus() {
    let env = setup_env().await;
    let auth = bearer_for(&env.jwt, 2, "buyer@example.com", Some(501));

    // 1. Check coupon
    let (st, res) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/coupon/check",
        Some(&auth),
        Some(json!({"code": "SAVE500", "plan_id": 10, "period": "month_price"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(res["data"]["value"], 500);

    // 2. Create order: Basic ¥20 (2000) - Coupon ¥5 (500) - Balance ¥5 (500) = Payable ¥10 (1000)
    let (st, res) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/order/save",
        Some(&auth),
        Some(json!({"plan_id": 10, "period": "month_price", "coupon_code": "SAVE500"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let trade_no = res["data"].as_str().unwrap().to_string();

    // Duplicate unpaid order must be rejected
    let (st_dup, _) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/order/save",
        Some(&auth),
        Some(json!({"plan_id": 10, "period": "month_price"})),
    )
    .await;
    assert_eq!(st_dup, StatusCode::BAD_REQUEST);

    // Verify coupon decremented to 0, balance deducted to 0, commission_balance = 20% of 1000 = 200
    {
        let db = env.harness.db.lock().await;
        assert_eq!(db.coupons[0].limit_use, Some(0));
        assert_eq!(db.users[1].balance, 0);
        let ord = db.orders.iter().find(|o| o.trade_no == trade_no).unwrap();
        assert_eq!(ord.total_amount, 1000);
        assert_eq!(ord.discount_amount, Some(500));
        assert_eq!(ord.balance_amount, Some(500));
        assert_eq!(ord.commission_balance, 200);
        assert_eq!(ord.status, Order::STATUS_PENDING);
    }

    // 3. Checkout with EPay (handling fee = round(1000 * 2%) + 50 = 70 -> payable 1070 = 10.7)
    let (st, checkout_res) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/order/checkout",
        Some(&auth),
        Some(json!({"trade_no": trade_no, "method": 1})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(checkout_res["type"], 1);
    assert!(checkout_res["data"].as_str().unwrap().contains("money=10.7"));

    // 4. Fire 20 CONCURRENT EPay payment notify callbacks!
    let notify_uri = build_epay_notify_uri(&trade_no, "EPAY_TX_100", "10.7");
    let mut handles = Vec::new();
    for _ in 0..20 {
        let app = env.app.clone();
        let uri = notify_uri.clone();
        handles.push(tokio::spawn(async move {
            send_json(&app, "GET", &uri, None, None).await
        }));
    }
    for h in handles {
        let (code, body) = h.await.unwrap();
        assert_eq!(code, StatusCode::OK);
        assert_eq!(body.as_str().unwrap(), "success");
    }

    // Verify order is Completed (3) and subscription opened EXACTLY ONCE!
    let (st, check_res) = send_json(
        &env.app,
        "GET",
        &format!("/api/v1/user/order/check?trade_no={trade_no}"),
        Some(&auth),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(check_res["data"], 3);

    let first_exp = {
        let db = env.harness.db.lock().await;
        let u = db.users.iter().find(|u| u.id == 2).unwrap();
        assert_eq!(u.plan_id, Some(10));
        assert_eq!(u.group_id, Some(1));
        assert_eq!(u.transfer_enable, 100 * GB);
        assert_eq!(u.reset_count, 1);
        assert!(u.expired_at.is_some());
        u.expired_at.unwrap()
    };

    // 5. Downgrade/Change to Lite plan (¥10 = 1000 cents):
    // Previous Basic order paid total = 1000 + 500 = 1500 cents, ~100% time remaining -> surplus ~1499 > 1000!
    // Expect: TYPE_UPGRADE (3), total_amount = 0, surplus_credit > 0, surplus_order_ids contains Basic order!
    let (st, res) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/order/save",
        Some(&auth),
        Some(json!({"plan_id": 30, "period": "month_price"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let upgrade_trade_no = res["data"].as_str().unwrap().to_string();

    let (st, detail_res) = send_json(
        &env.app,
        "GET",
        &format!("/api/v1/user/order/detail?trade_no={upgrade_trade_no}"),
        Some(&auth),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(detail_res["data"]["type"], Order::TYPE_UPGRADE);
    assert_eq!(detail_res["data"]["total_amount"], 0);
    let expected_credit = detail_res["data"]["surplus_credit"].as_i64().unwrap();
    assert!((490..=500).contains(&expected_credit));
    assert_eq!(
        detail_res["data"]["surplus_orders"].as_array().unwrap().len(),
        1
    );

    // Checkout free upgrade order (`total_amount == 0`) -> completes immediately (`type: -1, data: true`)
    let (st, free_checkout) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/order/checkout",
        Some(&auth),
        Some(json!({"trade_no": upgrade_trade_no})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(free_checkout["type"], -1);
    assert_eq!(free_checkout["data"], true);

    // Verify: Lite plan active, surplus_credit credited to balance, old Basic order marked Discounted (4)!
    {
        let db = env.harness.db.lock().await;
        let u = db.users.iter().find(|u| u.id == 2).unwrap();
        assert_eq!(u.plan_id, Some(30));
        assert_eq!(u.transfer_enable, 50 * GB);
        assert_eq!(u.balance, expected_credit);
        assert!(u.expired_at.unwrap() >= first_exp - Duration::seconds(5));

        let old_ord = db.orders.iter().find(|o| o.trade_no == trade_no).unwrap();
        assert_eq!(old_ord.status, Order::STATUS_DISCOUNTED);
        let new_ord = db
            .orders
            .iter()
            .find(|o| o.trade_no == upgrade_trade_no)
            .unwrap();
        assert_eq!(new_ord.status, Order::STATUS_COMPLETED);
    }
}

// =============================================================================
// Test 2: Order Manual Cancel & Timeout Cancel Refund Balance Safely (No Double Refund)
// =============================================================================

#[tokio::test]
async fn order_manual_cancel_and_timeout_cancel_refund_balance_exactly_once() {
    let env = setup_env().await;
    let auth = bearer_for(&env.jwt, 2, "buyer@example.com", Some(501));

    // Buyer starts with 500 cents balance -> create ¥20 Basic order -> deducts 500 cents -> balance = 0
    let (st, res) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/order/save",
        Some(&auth),
        Some(json!({"plan_id": 10, "period": "month_price"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let trade_no = res["data"].as_str().unwrap().to_string();
    assert_eq!(env.harness.db.lock().await.users[1].balance, 0);

    // Manual cancel -> status = 2, balance refunded to 500
    let (st, cancel_res) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/order/cancel",
        Some(&auth),
        Some(json!({"trade_no": trade_no})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cancel_res["data"], true);
    assert_eq!(env.harness.db.lock().await.users[1].balance, 500);

    // Second cancel MUST fail and NEVER double-refund balance!
    let (st2, _) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/order/cancel",
        Some(&auth),
        Some(json!({"trade_no": trade_no})),
    )
    .await;
    assert_eq!(st2, StatusCode::BAD_REQUEST);
    assert_eq!(env.harness.db.lock().await.users[1].balance, 500);

    // Now test Timeout Cancellation (> 2 hours old)
    let (st, res) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/order/save",
        Some(&auth),
        Some(json!({"plan_id": 10, "period": "month_price"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let timeout_trade_no = res["data"].as_str().unwrap().to_string();
    assert_eq!(env.harness.db.lock().await.users[1].balance, 0);

    // Backdate order created_at by 3 hours
    {
        let mut db = env.harness.db.lock().await;
        let ord = db
            .orders
            .iter_mut()
            .find(|o| o.trade_no == timeout_trade_no)
            .unwrap();
        ord.created_at = Utc::now() - Duration::hours(3);
    }

    let cancelled = env
        .order_service
        .cancel_expired_orders(DEFAULT_ORDER_TIMEOUT_SECS, Utc::now())
        .await
        .unwrap();
    assert_eq!(cancelled, vec![timeout_trade_no.clone()]);

    // Balance restored to 500 and order status is Cancelled (2)
    let db = env.harness.db.lock().await;
    assert_eq!(db.users[1].balance, 500);
    let ord = db
        .orders
        .iter()
        .find(|o| o.trade_no == timeout_trade_no)
        .unwrap();
    assert_eq!(ord.status, Order::STATUS_CANCELLED);
}

// =============================================================================
// Test 3: Concurrency Safety (Coupon Limit, Commission Transfer, Gift Card Redeem)
// =============================================================================

#[tokio::test]
async fn concurrent_coupon_transfer_and_gift_card_never_oversell_or_go_negative() {
    let env = setup_env().await;

    // Seed 10 racing users + coupon with limit_use = 3
    let now = Utc::now();
    {
        let mut db = env.harness.db.lock().await;
        db.coupons.push(Coupon {
            id: 2,
            code: "RACE3".to_string(),
            name: "Limited 3".to_string(),
            coupon_type: 2,
            value: 50, // 50% off
            show: true,
            limit_use: Some(3),
            limit_use_with_user: Some(1),
            limit_plan_ids: None,
            limit_period: None,
            started_at: now - Duration::hours(1),
            ended_at: now + Duration::days(1),
            created_at: now,
            updated_at: now,
        });
        for uid in 10..20 {
            db.users
                .push(make_user(uid, &format!("racer{uid}@example.com"), "Pass1234!"));
        }
    }

    // 1. 10 users race concurrently for a 3-use coupon -> EXACTLY 3 succeed!
    let mut coupon_tasks = Vec::new();
    for uid in 10..20 {
        let app = env.app.clone();
        let auth = bearer_for(&env.jwt, uid, &format!("racer{uid}@example.com"), None);
        coupon_tasks.push(tokio::spawn(async move {
            send_json(
                &app,
                "POST",
                "/api/v1/user/order/save",
                Some(&auth),
                Some(json!({"plan_id": 10, "period": "month_price", "coupon_code": "RACE3"})),
            )
            .await
            .0
        }));
    }
    let mut coupon_ok = 0;
    for t in coupon_tasks {
        if t.await.unwrap() == StatusCode::OK {
            coupon_ok += 1;
        }
    }
    assert_eq!(coupon_ok, 3);
    {
        let db = env.harness.db.lock().await;
        let c = db.coupons.iter().find(|c| c.code == "RACE3").unwrap();
        assert_eq!(c.limit_use, Some(0));
    }

    // 2. 20 concurrent commission transfers of 600 cents from 1000-cent commission_balance -> ONLY 1 succeeds!
    let buyer_auth = bearer_for(&env.jwt, 2, "buyer@example.com", Some(501));
    let mut transfer_tasks = Vec::new();
    for _ in 0..20 {
        let app = env.app.clone();
        let auth = buyer_auth.clone();
        transfer_tasks.push(tokio::spawn(async move {
            send_json(
                &app,
                "POST",
                "/api/v1/user/transfer",
                Some(&auth),
                Some(json!({"transfer_amount": 600})),
            )
            .await
            .0
        }));
    }
    let mut transfer_ok = 0;
    for t in transfer_tasks {
        if t.await.unwrap() == StatusCode::OK {
            transfer_ok += 1;
        }
    }
    assert_eq!(transfer_ok, 1);
    {
        let db = env.harness.db.lock().await;
        let buyer = db.users.iter().find(|u| u.id == 2).unwrap();
        assert_eq!(buyer.commission_balance, 400);
        assert_eq!(buyer.balance, 1100); // initial 500 + 600
    }

    // 3. 10 concurrent gift card redemptions on single-use code -> ONLY 1 succeeds!
    let mut gc_tasks = Vec::new();
    for _ in 0..10 {
        let app = env.app.clone();
        let auth = buyer_auth.clone();
        gc_tasks.push(tokio::spawn(async move {
            send_json(
                &app,
                "POST",
                "/api/v1/user/gift-card/redeem",
                Some(&auth),
                Some(json!({"code": "GIFT2026ABCD"})),
            )
            .await
            .0
        }));
    }
    let mut gc_ok = 0;
    for t in gc_tasks {
        if t.await.unwrap() == StatusCode::OK {
            gc_ok += 1;
        }
    }
    assert_eq!(gc_ok, 1);
    {
        let db = env.harness.db.lock().await;
        let buyer = db.users.iter().find(|u| u.id == 2).unwrap();
        let inviter = db.users.iter().find(|u| u.id == 1).unwrap();
        assert_eq!(buyer.balance, 3100); // 1100 + 2000
        assert_eq!(inviter.balance, 400); // 20% of 2000
        assert_eq!(db.gift_usages.len(), 1);
    }
}

// =============================================================================
// Test 4: Full User Center Endpoints + ETag 304 + Knowledge Redaction + OpenAPI Check
// =============================================================================

#[tokio::test]
async fn all_user_center_endpoints_and_openapi_spec_work() {
    let env = setup_env().await;
    let auth = bearer_for(&env.jwt, 2, "buyer@example.com", Some(501));

    // Mock Telegram getMe endpoint
    let tg_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tg_addr = tg_listener.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut stream, _)) = tg_listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let body = r#"{"ok":true,"result":{"username":"xboard_rust_bot"}}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        }
    });
    {
        let mut db = env.harness.db.lock().await;
        db.settings_db
            .insert("telegram_bot_token".to_string(), Some("123456:TEST".to_string()));
        db.settings_db
            .insert("telegram_api_base".to_string(), Some(format!("http://{tg_addr}")));
        db.settings_cache = None;
    }

    // 1. User info (V1 & V2), checkLogin, update, getStat, sessions, quickLogin, changePassword, resetSecurity
    let (st, info) = send_json(&env.app, "GET", "/api/v1/user/info", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(info["data"]["email"], "buyer@example.com");
    assert!(info["data"]["avatar_url"].as_str().unwrap().contains("gravatar"));

    let (st, info_v2) = send_json(&env.app, "GET", "/api/v2/user/info", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(info_v2["data"]["email"], "buyer@example.com");

    let (st, check) = send_json(&env.app, "GET", "/api/v1/user/checkLogin", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(check["data"]["is_login"], true);

    let (st, _) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/update",
        Some(&auth),
        Some(json!({"remind_expire": 0, "remind_traffic": 1})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(!env.harness.db.lock().await.users[1].remind_expire);

    // Change password from legacy MD5 -> Argon2id, keeping session 501 and revoking 502!
    let (st, _) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/changePassword",
        Some(&auth),
        Some(json!({"old_password": "OldPass123!", "new_password": "NewStrongPass456!"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    {
        let db = env.harness.db.lock().await;
        let u = &db.users[1];
        assert!(u.password.starts_with("$argon2"));
        assert!(u.password_algo.is_none());
        assert_eq!(db.sessions.len(), 1);
        assert_eq!(db.sessions[0].id, 501);
    }

    let (st, sessions) =
        send_json(&env.app, "GET", "/api/v1/user/getActiveSession", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(sessions["data"].as_array().unwrap().len(), 1);

    let (st, _) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/removeActiveSession",
        Some(&auth),
        Some(json!({"session_id": "501"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, quick) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/getQuickLoginUrl",
        Some(&auth),
        Some(json!({"redirect": "order"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(quick["data"].as_str().unwrap().contains("redirect=order"));

    let old_token = env.harness.db.lock().await.users[1].token.clone();
    let (st, new_sub_url) =
        send_json(&env.app, "GET", "/api/v1/user/resetSecurity", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    let new_token = env.harness.db.lock().await.users[1].token.clone();
    assert_ne!(old_token, new_token);
    assert!(new_sub_url["data"].as_str().unwrap().contains(&new_token));

    // 2. Knowledge redaction BEFORE user has active subscription
    let (st, kn_locked) =
        send_json(&env.app, "GET", "/api/v1/user/knowledge/fetch?id=1", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        kn_locked["data"]["body"]
            .as_str()
            .unwrap()
            .contains("v2board-no-access")
    );

    // Activate subscription for buyer -> test getSubscribe, server/fetch + ETag 304, unlocked knowledge
    {
        let mut db = env.harness.db.lock().await;
        db.users[1].plan_id = Some(10);
        db.users[1].group_id = Some(1);
        db.users[1].transfer_enable = 100 * GB;
        db.users[1].expired_at = Some(Utc::now() + Duration::days(30));
    }

    let (st, sub) = send_json(&env.app, "GET", "/api/v1/user/getSubscribe", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(sub["data"]["plan"]["name"], "Basic");

    let srv_resp = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/user/server/fetch")
                .header("Authorization", &auth)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(srv_resp.status(), StatusCode::OK);
    let etag = srv_resp
        .headers()
        .get("etag")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let srv_json: Value =
        serde_json::from_slice(&to_bytes(srv_resp.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(srv_json["data"][0]["name"], "HK 01");
    assert_eq!(srv_json["data"][0]["is_online"], 1);
    assert_eq!(srv_json["data"][0]["rate"], 1.5);

    // Second request with If-None-Match returns 304 Not Modified!
    let srv_304 = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/user/server/fetch")
                .header("Authorization", &auth)
                .header("If-None-Match", &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(srv_304.status(), StatusCode::NOT_MODIFIED);

    // Knowledge unlocked after subscription activation
    let (st, kn_open) = send_json(
        &env.app,
        "GET",
        "/api/v1/user/knowledge/fetch?language=zh-CN",
        Some(&auth),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let body = kn_open["data"]["QuickStart"][0]["body"].as_str().unwrap();
    assert!(body.contains("XboardRust"));
    assert!(body.contains(&new_token));
    assert!(!body.contains("v2board-no-access"));

    let (st, cats) =
        send_json(&env.app, "GET", "/api/v1/user/knowledge/getCategory", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cats["data"][0], "QuickStart");

    // 3. Plans, Payment Methods, Gift Card Check/Types/History/Detail, Invites, Tickets, Notices, Traffic, Comm, Telegram
    let (st, plans) = send_json(&env.app, "GET", "/api/v1/user/plan/fetch", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(plans["data"].as_array().unwrap().len(), 3);

    let (st, pms) = send_json(
        &env.app,
        "GET",
        "/api/v1/user/order/getPaymentMethod",
        Some(&auth),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(pms["data"].as_array().unwrap().len(), 2);

    let (st, gc_check) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/gift-card/check",
        Some(&auth),
        Some(json!({"code": "GIFT2026ABCD"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(gc_check["data"]["can_redeem"], true);

    let (st, gc_types) =
        send_json(&env.app, "GET", "/api/v1/user/gift-card/types", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(gc_types["data"]["types"].is_object());

    // Invites: gen_limit = 2
    assert_eq!(
        send_json(&env.app, "GET", "/api/v1/user/invite/save", Some(&auth), None)
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        send_json(&env.app, "GET", "/api/v1/user/invite/save", Some(&auth), None)
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        send_json(&env.app, "GET", "/api/v1/user/invite/save", Some(&auth), None)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let (st, inv_fetch) =
        send_json(&env.app, "GET", "/api/v1/user/invite/fetch", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(inv_fetch["data"]["codes"].as_array().unwrap().len(), 2);

    let (st, inv_details) =
        send_json(&env.app, "GET", "/api/v1/user/invite/details", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(inv_details["total"], 1);

    // Tickets: create, prevent second open ticket, reply, detail, close, then withdraw ticket!
    assert_eq!(
        send_json(
            &env.app,
            "POST",
            "/api/v1/user/ticket/save",
            Some(&auth),
            Some(json!({"subject": "Node issue", "level": 1, "message": "Help please"})),
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        send_json(
            &env.app,
            "POST",
            "/api/v1/user/ticket/save",
            Some(&auth),
            Some(json!({"subject": "Dup", "level": 1, "message": "Blocked"})),
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let (st, t_list) =
        send_json(&env.app, "GET", "/api/v1/user/ticket/fetch", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    let tid = t_list["data"][0]["id"].as_i64().unwrap();

    assert_eq!(
        send_json(
            &env.app,
            "POST",
            "/api/v1/user/ticket/reply",
            Some(&auth),
            Some(json!({"id": tid, "message": "Additional info"})),
        )
        .await
        .0,
        StatusCode::OK
    );
    let (st, t_detail) = send_json(
        &env.app,
        "GET",
        &format!("/api/v1/user/ticket/fetch?id={tid}"),
        Some(&auth),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(t_detail["data"]["message"].as_array().unwrap().len(), 2);
    assert_eq!(
        send_json(
            &env.app,
            "POST",
            "/api/v1/user/ticket/close",
            Some(&auth),
            Some(json!({"id": tid})),
        )
        .await
        .0,
        StatusCode::OK
    );

    // Now commission withdraw ticket succeeds (commission_balance=1000 >= limit 10*100)
    assert_eq!(
        send_json(
            &env.app,
            "POST",
            "/api/v1/user/ticket/withdraw",
            Some(&auth),
            Some(json!({"withdraw_method": "USDT", "withdraw_account": "TRC20-ADDR"})),
        )
        .await
        .0,
        StatusCode::OK
    );

    // Notices, Traffic Log, User Comm Config, Stripe PK, Telegram Bot Info, Stat
    let (st, notices) =
        send_json(&env.app, "GET", "/api/v1/user/notice/fetch", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(notices["total"], 1);

    let (st, tlogs) =
        send_json(&env.app, "GET", "/api/v1/user/stat/getTrafficLog", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(tlogs["data"][0]["server_rate"], 1.5);

    let (st, comm) =
        send_json(&env.app, "GET", "/api/v1/user/comm/config", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(comm["data"]["currency"], "CNY");

    let (st, spk) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/comm/getStripePublicKey",
        Some(&auth),
        Some(json!({"id": 2})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(spk["data"], "pk_live_12345");

    let (st, tg) =
        send_json(&env.app, "GET", "/api/v1/user/telegram/getBotInfo", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(tg["data"]["username"], "xboard_rust_bot");

    let (st, stat) = send_json(&env.app, "GET", "/api/v1/user/getStat", Some(&auth), None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(stat["data"], json!([0, 1, 0]));

    // 4. Verify utoipa OpenAPI Spec contains EVERY User + Payment Notify endpoint!
    let spec_json = serde_json::to_value(&env.openapi).unwrap();
    let paths = spec_json["paths"].as_object().unwrap();
    for required_path in [
        "/api/v1/guest/payment/notify/{method}/{uuid}",
        "/api/v1/user/info",
        "/api/v1/user/resetSecurity",
        "/api/v1/user/changePassword",
        "/api/v1/user/update",
        "/api/v1/user/getSubscribe",
        "/api/v1/user/getStat",
        "/api/v1/user/checkLogin",
        "/api/v1/user/transfer",
        "/api/v1/user/getQuickLoginUrl",
        "/api/v1/user/getActiveSession",
        "/api/v1/user/removeActiveSession",
        "/api/v1/user/order/save",
        "/api/v1/user/order/checkout",
        "/api/v1/user/order/check",
        "/api/v1/user/order/detail",
        "/api/v1/user/order/fetch",
        "/api/v1/user/order/getPaymentMethod",
        "/api/v1/user/order/cancel",
        "/api/v1/user/plan/fetch",
        "/api/v1/user/server/fetch",
        "/api/v1/user/coupon/check",
        "/api/v1/user/gift-card/check",
        "/api/v1/user/gift-card/redeem",
        "/api/v1/user/gift-card/history",
        "/api/v1/user/gift-card/detail",
        "/api/v1/user/gift-card/types",
        "/api/v1/user/invite/save",
        "/api/v1/user/invite/fetch",
        "/api/v1/user/invite/details",
        "/api/v1/user/ticket/fetch",
        "/api/v1/user/ticket/save",
        "/api/v1/user/ticket/reply",
        "/api/v1/user/ticket/close",
        "/api/v1/user/ticket/withdraw",
        "/api/v1/user/notice/fetch",
        "/api/v1/user/knowledge/fetch",
        "/api/v1/user/knowledge/getCategory",
        "/api/v1/user/stat/getTrafficLog",
        "/api/v1/user/comm/config",
        "/api/v1/user/comm/getStripePublicKey",
        "/api/v1/user/telegram/getBotInfo",
    ] {
        assert!(
            paths.contains_key(required_path),
            "OpenAPI spec missing required path: {required_path}"
        );
    }
    let notify_item = paths["/api/v1/guest/payment/notify/{method}/{uuid}"]
        .as_object()
        .unwrap();
    assert!(notify_item.contains_key("get"));
    assert!(notify_item.contains_key("post"));
}

#[tokio::test]
async fn underpaid_webhook_and_cross_order_callback_replay_are_rejected() {
    let env = setup_env().await;
    let auth = bearer_for(&env.jwt, 2, "buyer@example.com", Some(501));

    // Order A: ¥20 Basic minus 500 cents user balance = 1500 cents (+ 50 + 2% = 1580 cents = ¥15.8)
    let (st, res_a) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/order/save",
        Some(&auth),
        Some(json!({"plan_id": 10, "period": "month_price"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let trade_a = res_a["data"].as_str().unwrap().to_string();

    let (st, checkout_a) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/order/checkout",
        Some(&auth),
        Some(json!({"trade_no": trade_a, "method": 1})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(checkout_a["data"].as_str().unwrap().contains("money=15.8"));

    // C2: Attacker sends validly signed EPay callback for ¥0.01 instead of ¥15.80!
    let underpaid_uri = build_epay_notify_uri(&trade_a, "EPAY_UNDERPAID_001", "0.01");
    let (st_under, _) = send_json(&env.app, "GET", &underpaid_uri, None, None).await;
    assert_eq!(
        st_under,
        StatusCode::BAD_REQUEST,
        "Underpaid callback must be rejected with 400"
    );
    assert_eq!(
        env.harness
            .db
            .lock()
            .await
            .orders
            .iter()
            .find(|o| o.trade_no == trade_a)
            .unwrap()
            .status,
        Order::STATUS_PENDING,
        "Order must remain Pending after underpaid callback"
    );

    // Valid full-amount callback opens Order A cleanly
    let valid_uri_a = build_epay_notify_uri(&trade_a, "EPAY_SHARED_CB_777", "15.80");
    let (st_ok, body_ok) = send_json(&env.app, "GET", &valid_uri_a, None, None).await;
    assert_eq!(st_ok, StatusCode::OK);
    assert_eq!(body_ok.as_str().unwrap(), "success");

    // Create Order B (renewal) and checkout with EPay (¥20 + ¥0.50 + 2% = ¥20.90)
    let (st, res_b) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/order/save",
        Some(&auth),
        Some(json!({"plan_id": 10, "period": "month_price"})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let trade_b = res_b["data"].as_str().unwrap().to_string();

    let (st, _) = send_json(
        &env.app,
        "POST",
        "/api/v1/user/order/checkout",
        Some(&auth),
        Some(json!({"trade_no": trade_b, "method": 1})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // M2: Replaying callback_no "EPAY_SHARED_CB_777" from Order A onto Order B must fail with 409 Conflict!
    let replay_uri_b = build_epay_notify_uri(&trade_b, "EPAY_SHARED_CB_777", "20.90");
    let (st_replay, _) = send_json(&env.app, "GET", &replay_uri_b, None, None).await;
    assert_eq!(
        st_replay,
        StatusCode::CONFLICT,
        "Cross-order callback_no replay must be rejected"
    );
    assert_eq!(
        env.harness
            .db
            .lock()
            .await
            .orders
            .iter()
            .find(|o| o.trade_no == trade_b)
            .unwrap()
            .status,
        Order::STATUS_PENDING
    );

    // C2 channel binding: Order B is bound to payment_id=1; callback verified on payment_id=2 MUST fail!
    let wrong_channel_res = env
        .order_service
        .mark_paid_and_open_verified(&trade_b, "CB_WRONG_CHANNEL_1", 2090, 2)
        .await;
    assert!(
        wrong_channel_res.is_err(),
        "callback verified by another payment channel must be rejected"
    );

    // M2 callback_no trim consistency: whitespace-padded callback_no is trimmed before persisting
    // so replaying the trimmed string later is caught as duplicate.
    let ok_trimmed = env
        .order_service
        .mark_paid_and_open_verified(&trade_b, "  EPAY_TRIMMED_999  ", 2090, 1)
        .await
        .expect("matching payment channel should succeed");
    assert!(matches!(ok_trimmed, PaidOutcome::Opened { .. }));
    assert_eq!(
        env.harness
            .db
            .lock()
            .await
            .orders
            .iter()
            .find(|o| o.trade_no == trade_b)
            .unwrap()
            .callback_no
            .as_deref(),
        Some("EPAY_TRIMMED_999"),
        "persisted callback_no must be trimmed identically to duplicate lookup"
    );
}
