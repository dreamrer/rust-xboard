use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::ToSchema;

use crate::error::{AppError, AppResult};
use crate::models::{Plan, PlanPeriod, User};
use crate::services::guest::{PlanWithActiveCount, PublicPlanDto, format_public_plan};
use crate::settings::SettingService;

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Query parameters for `GET /api/v1/user/plan/fetch`.
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct UserPlanFetchQuery {
    pub id: Option<i64>,
}

/// Response payload for `GET /api/v1/user/plan/fetch` (either single plan or list).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum UserPlanFetchResponse {
    Single(Box<PublicPlanDto>),
    List(Vec<PublicPlanDto>),
}

/// Checks whether a plan has remaining subscriber capacity (`PlanService::hasCapacity`).
pub fn plan_has_capacity(plan: &Plan, active_user_count: i64) -> bool {
    match plan.capacity_limit {
        None => true,
        Some(limit) => i64::from(limit) - active_user_count > 0,
    }
}

/// Aligns with `UserService::isAvailable`: not banned, positive quota, remaining traffic `> 0` (`(u + d) < transfer_enable`), and not expired (`M4`).
pub fn user_is_subscription_available(user: &User, now: DateTime<Utc>) -> bool {
    !user.banned
        && user.transfer_enable > 0
        && user.remaining_traffic() > 0
        && user.expired_at.is_none_or(|exp| exp > now)
}

/// Aligns with `PlanService::isPlanAvailableForUser`.
pub fn is_plan_available_for_user(plan: &Plan, user: &User, active_user_count: i64) -> bool {
    if user.plan_id == Some(plan.id) {
        return plan.renew;
    }
    plan.show && plan.sell && plan_has_capacity(plan, active_user_count)
}

/// Validates whether `user` is permitted to purchase `plan` for `raw_period` (`PlanService::validatePurchase`).
/// Returns the canonical `PlanPeriod` and price in integer cents (`i64`, 分).
pub fn validate_plan_purchase(
    plan: &Plan,
    user: &User,
    raw_period: &str,
    active_user_count: i64,
    now: DateTime<Utc>,
) -> AppResult<(PlanPeriod, i64)> {
    let period = PlanPeriod::parse_flexible(raw_period).ok_or_else(|| {
        AppError::business(
            400,
            400,
            "This payment period cannot be purchased, please choose another period",
        )
    })?;

    let price = plan.prices.0.get(period.as_key()).copied().ok_or_else(|| {
        AppError::business(
            400,
            400,
            "This payment period cannot be purchased, please choose another period",
        )
    })?;
    if price < 0 {
        return Err(AppError::business(
            400,
            400,
            "This payment period cannot be purchased, please choose another period",
        ));
    }

    if period == PlanPeriod::ResetTraffic {
        if !user_is_subscription_available(user, now) || user.plan_id != Some(plan.id) {
            return Err(AppError::business(
                400,
                400,
                "Subscription has expired or no active subscription, unable to purchase Data Reset Package",
            ));
        }
        return Ok((period, price));
    }

    if user.plan_id != Some(plan.id) && !plan_has_capacity(plan, active_user_count) {
        return Err(AppError::business(400, 400, "Current product is sold out"));
    }

    // `validatePlanAvailability`
    if (!plan.show && !plan.renew) || (!plan.show && user.plan_id != Some(plan.id)) {
        return Err(AppError::business(
            400,
            400,
            "This subscription has been sold out, please choose another subscription",
        ));
    }
    if !plan.renew && user.plan_id == Some(plan.id) {
        return Err(AppError::business(
            400,
            400,
            "This subscription cannot be renewed, please change to another subscription",
        ));
    }
    if !plan.show && plan.renew && !user_is_subscription_available(user, now) {
        return Err(AppError::business(
            400,
            400,
            "This subscription has expired, please change to another subscription",
        ));
    }

    Ok((period, price))
}

/// Data store for `PlanService`.
pub trait PlanStore: Send + Sync {
    fn find_user_by_id(&self, user_id: i64) -> BoxFuture<'_, AppResult<Option<User>>>;
    fn find_plan_with_active_count(
        &self,
        plan_id: i64,
    ) -> BoxFuture<'_, AppResult<Option<PlanWithActiveCount>>>;
    fn list_visible_sellable_plans(&self) -> BoxFuture<'_, AppResult<Vec<PlanWithActiveCount>>>;
}

/// Production PostgreSQL `PlanStore`.
pub struct PgPlanStore {
    db: PgPool,
}

impl PgPlanStore {
    pub fn new(db: PgPool) -> Self {
        Self { db }
    }
}

impl PlanStore for PgPlanStore {
    fn find_user_by_id(&self, user_id: i64) -> BoxFuture<'_, AppResult<Option<User>>> {
        Box::pin(async move {
            let row: Option<User> = sqlx::query_as("SELECT * FROM v2_user WHERE id = $1")
                .bind(user_id)
                .fetch_optional(&self.db)
                .await?;
            Ok(row)
        })
    }

    fn find_plan_with_active_count(
        &self,
        plan_id: i64,
    ) -> BoxFuture<'_, AppResult<Option<PlanWithActiveCount>>> {
        Box::pin(async move {
            let Some(plan): Option<Plan> = sqlx::query_as("SELECT * FROM v2_plan WHERE id = $1")
                .bind(plan_id)
                .fetch_optional(&self.db)
                .await?
            else {
                return Ok(None);
            };
            let active_users: i64 = sqlx::query_scalar(
                r#"
                SELECT COUNT(*)::bigint
                FROM v2_user
                WHERE plan_id = $1
                  AND (expired_at IS NULL OR expired_at >= NOW())
                "#,
            )
            .bind(plan.id)
            .fetch_one(&self.db)
            .await?;

            Ok(Some(PlanWithActiveCount { plan, active_users }))
        })
    }

    fn list_visible_sellable_plans(&self) -> BoxFuture<'_, AppResult<Vec<PlanWithActiveCount>>> {
        Box::pin(async move {
            let plans: Vec<Plan> = sqlx::query_as(
                r#"
                SELECT * FROM v2_plan
                WHERE show = TRUE AND sell = TRUE
                ORDER BY sort ASC NULLS LAST, id ASC
                "#,
            )
            .fetch_all(&self.db)
            .await?;

            if plans.is_empty() {
                return Ok(Vec::new());
            }

            let counts: Vec<(i64, i64)> = sqlx::query_as(
                r#"
                SELECT plan_id, COUNT(*)::bigint
                FROM v2_user
                WHERE plan_id IS NOT NULL
                  AND (expired_at IS NULL OR expired_at >= NOW())
                GROUP BY plan_id
                "#,
            )
            .fetch_all(&self.db)
            .await?;

            let count_map: std::collections::HashMap<i64, i64> = counts.into_iter().collect();
            Ok(plans
                .into_iter()
                .map(|plan| {
                    let active_users = count_map.get(&plan.id).copied().unwrap_or(0);
                    PlanWithActiveCount { plan, active_users }
                })
                .collect())
        })
    }
}

/// User-facing subscription plan catalog & eligibility service (`App\Services\PlanService`).
#[derive(Clone)]
pub struct PlanService {
    settings: SettingService,
    store: Arc<dyn PlanStore>,
}

impl PlanService {
    pub fn new(settings: SettingService, store: Arc<dyn PlanStore>) -> Self {
        Self { settings, store }
    }

    pub fn from_pg(db: PgPool, settings: SettingService) -> Self {
        Self::new(settings, Arc::new(PgPlanStore::new(db)))
    }

    /// Implements `V1\User\PlanController@fetch`.
    pub async fn fetch_for_user(
        &self,
        user_id: i64,
        plan_id: Option<i64>,
    ) -> AppResult<UserPlanFetchResponse> {
        let system_reset = self.settings.get_i64("reset_traffic_method", 1).await? as i16;
        if let Some(pid) = plan_id {
            let user = self
                .store
                .find_user_by_id(user_id)
                .await?
                .ok_or_else(|| AppError::business(400, 400, "The user does not exist"))?;
            let PlanWithActiveCount { plan, active_users } = self
                .store
                .find_plan_with_active_count(pid)
                .await?
                .ok_or_else(|| {
                    AppError::business(400, 400, "Subscription plan does not exist")
                })?;
            if !is_plan_available_for_user(&plan, &user, active_users) {
                return Err(AppError::business(
                    400,
                    400,
                    "Subscription plan does not exist",
                ));
            }
            return Ok(UserPlanFetchResponse::Single(Box::new(format_public_plan(
                &plan,
                system_reset,
            ))));
        }

        let candidates = self.store.list_visible_sellable_plans().await?;
        let mut out = Vec::with_capacity(candidates.len());
        for PlanWithActiveCount { plan, active_users } in candidates {
            if plan_has_capacity(&plan, active_users) {
                out.push(format_public_plan(&plan, system_reset));
            }
        }
        Ok(UserPlanFetchResponse::List(out))
    }
}
