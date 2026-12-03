use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;
use url::Url;
use utoipa::ToSchema;

use crate::error::{AppError, AppResult};
use crate::models::Payment;
use crate::payments::{
    NotifyOutcome, NotifyRequest, PaymentContext, PaymentFormField, PaymentGatewayRegistry,
    PaymentMethodDescriptor, PaymentPayResult, VerifiedNotify,
};
use crate::security::validate_public_http_url;
use crate::settings::SettingService;

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Verified payment callback outcome enriched with the database `payment.id`
/// that passed signature verification (`C2` channel-binding enforcement).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaymentNotifyOutcome {
    Verified {
        payment_id: i64,
        notify: VerifiedNotify,
    },
    Ignored {
        custom_result: String,
    },
}

/// Public payment method item returned by `GET /api/v1/user/order/getPaymentMethod`.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PaymentMethodItemDto {
    pub id: i64,
    pub name: String,
    pub payment: String,
    pub icon: Option<String>,
    /// Fixed handling fee in cents (`i64`, 分).
    pub handling_fee_fixed: Option<i64>,
    /// Percentage handling fee (e.g., `2.5` for `250 bps`), formatted cleanly for frontend compatibility.
    pub handling_fee_percent: Option<Value>,
}

impl From<&Payment> for PaymentMethodItemDto {
    fn from(p: &Payment) -> Self {
        let handling_fee_percent = p.handling_fee_percent_bps.map(|bps| {
            // Convert integer basis points (`100` = `1.00%`) to exact decimal JSON number without drift
            let whole = bps / 100;
            let frac = (bps % 100).abs();
            if frac == 0 {
                Value::from(whole)
            } else {
                let s = format!("{whole}.{frac:02}")
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_string();
                serde_json::from_str::<Value>(&s).unwrap_or_else(|_| Value::from(whole))
            }
        });
        Self {
            id: p.id,
            name: p.name.clone(),
            payment: p.payment.clone(),
            icon: p.icon.clone(),
            handling_fee_fixed: p.handling_fee_fixed,
            handling_fee_percent,
        }
    }
}

/// Computes payment handling fee in integer cents (`i64`, 分) using zero floating-point arithmetic.
/// `handling_fee_percent_bps`: `100` = `1.00%`, `10000` = `100.00%`.
/// Formula: `round((total_amount * bps) / 10000) + fixed_fee`.
pub fn compute_handling_amount(
    total_amount: i64,
    handling_fee_fixed: Option<i64>,
    handling_fee_percent_bps: Option<i32>,
) -> Option<i64> {
    let fixed = handling_fee_fixed.unwrap_or(0).max(0);
    let bps = i64::from(handling_fee_percent_bps.unwrap_or(0).max(0));
    if fixed == 0 && bps == 0 {
        return None;
    }
    let percent_fee = if bps > 0 && total_amount > 0 {
        ((i128::from(total_amount) * i128::from(bps) + 5_000) / 10_000) as i64
    } else {
        0
    };
    Some(percent_fee.saturating_add(fixed))
}

/// Builds the full gateway callback URL, honoring per-payment `notify_domain` overrides (`PaymentService::pay`).
pub fn build_notify_url(
    base_url: &str,
    notify_domain: Option<&str>,
    method: &str,
    uuid: &str,
) -> String {
    let path = format!("/api/v1/guest/payment/notify/{method}/{uuid}");
    if let Some(domain) = notify_domain.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(parsed) = Url::parse(domain) {
            let origin = match (parsed.host_str(), parsed.port()) {
                (Some(h), Some(p)) => format!("{}://{h}:{p}", parsed.scheme()),
                (Some(h), None) => format!("{}://{h}", parsed.scheme()),
                _ => domain.trim_end_matches('/').to_string(),
            };
            return format!("{origin}{path}");
        }
        return format!("{}{path}", domain.trim_end_matches('/'));
    }
    format!("{}{path}", base_url.trim_end_matches('/'))
}

/// Storage abstraction for `v2_payment` queries.
pub trait PaymentStore: Send + Sync {
    fn list_enabled_payments(&self) -> BoxFuture<'_, AppResult<Vec<Payment>>>;
    fn find_payment_by_id(&self, id: i64) -> BoxFuture<'_, AppResult<Option<Payment>>>;
    fn find_payment_by_uuid(&self, uuid: &str) -> BoxFuture<'_, AppResult<Option<Payment>>>;
}

/// Production PostgreSQL `PaymentStore`.
pub struct PgPaymentStore {
    db: PgPool,
}

impl PgPaymentStore {
    pub fn new(db: PgPool) -> Self {
        Self { db }
    }
}

impl PaymentStore for PgPaymentStore {
    fn list_enabled_payments(&self) -> BoxFuture<'_, AppResult<Vec<Payment>>> {
        Box::pin(async move {
            let rows: Vec<Payment> = sqlx::query_as(
                r#"
                SELECT * FROM v2_payment
                WHERE enable = TRUE
                ORDER BY sort ASC NULLS LAST, id ASC
                "#,
            )
            .fetch_all(&self.db)
            .await?;
            Ok(rows)
        })
    }

    fn find_payment_by_id(&self, id: i64) -> BoxFuture<'_, AppResult<Option<Payment>>> {
        Box::pin(async move {
            let row: Option<Payment> =
                sqlx::query_as("SELECT * FROM v2_payment WHERE id = $1")
                    .bind(id)
                    .fetch_optional(&self.db)
                    .await?;
            Ok(row)
        })
    }

    fn find_payment_by_uuid(&self, uuid: &str) -> BoxFuture<'_, AppResult<Option<Payment>>> {
        let u = uuid.to_string();
        Box::pin(async move {
            let row: Option<Payment> =
                sqlx::query_as("SELECT * FROM v2_payment WHERE uuid = $1")
                    .bind(&u)
                    .fetch_optional(&self.db)
                    .await?;
            Ok(row)
        })
    }
}

/// Payment gateway orchestrator replacing legacy PHP dynamic plugin reflection (`App\Services\PaymentService`).
#[derive(Clone)]
pub struct PaymentService {
    settings: SettingService,
    registry: PaymentGatewayRegistry,
    store: Arc<dyn PaymentStore>,
}

impl PaymentService {
    pub fn new(
        settings: SettingService,
        registry: PaymentGatewayRegistry,
        store: Arc<dyn PaymentStore>,
    ) -> Self {
        Self {
            settings,
            registry,
            store,
        }
    }

    pub fn from_pg(
        db: PgPool,
        settings: SettingService,
        registry: PaymentGatewayRegistry,
    ) -> Self {
        Self::new(settings, registry, Arc::new(PgPaymentStore::new(db)))
    }

    pub fn registry(&self) -> &PaymentGatewayRegistry {
        &self.registry
    }

    /// Lists all enabled payment channels for the checkout screen (`OrderController@getPaymentMethod`).
    pub async fn list_enabled_methods(&self) -> AppResult<Vec<PaymentMethodItemDto>> {
        let rows = self.store.list_enabled_payments().await?;
        Ok(rows.iter().map(PaymentMethodItemDto::from).collect())
    }

    /// Returns descriptors for all compile-time registered payment drivers.
    pub fn available_drivers(&self) -> Vec<PaymentMethodDescriptor> {
        self.registry.list_descriptors()
    }

    /// Renders dynamic configuration schema for a payment driver (`PaymentService::form`).
    pub fn form_schema(
        &self,
        method: &str,
        config: &Value,
    ) -> AppResult<BTreeMap<String, PaymentFormField>> {
        self.registry.render_form(method, config)
    }

    /// Looks up Stripe publishable key for a payment ID (`CommController@getStripePublicKey`).
    pub async fn get_stripe_public_key(&self, payment_id: i64) -> AppResult<String> {
        let payment = self
            .store
            .find_payment_by_id(payment_id)
            .await?
            .ok_or_else(|| AppError::business(400, 400, "payment is not found"))?;
        let is_stripe = self
            .registry
            .resolve(&payment.payment)
            .is_some_and(|gw| gw.code() == "StripeCheckout");
        if !is_stripe {
            return Err(AppError::business(400, 400, "payment is not found"));
        }
        payment
            .config
            .0
            .get("stripe_pk_live")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| AppError::business(400, 400, "stripe_pk_live is not configured"))
    }

    /// Loads an enabled payment channel by ID.
    pub async fn require_enabled_payment(&self, payment_id: i64) -> AppResult<Payment> {
        let payment = self
            .store
            .find_payment_by_id(payment_id)
            .await?
            .ok_or_else(|| AppError::business(400, 400, "Payment method is not available"))?;
        if !payment.enable {
            return Err(AppError::business(
                400,
                400,
                "Payment method is not available",
            ));
        }
        Ok(payment)
    }

    /// Invokes the configured `PaymentGateway::pay` driver for a checkout order.
    pub async fn pay(
        &self,
        payment: &Payment,
        trade_no: &str,
        payable_total_amount: i64,
        user_id: i64,
        stripe_token: Option<String>,
        request_origin: Option<&str>,
    ) -> AppResult<PaymentPayResult> {
        let gw = self
            .registry
            .resolve(&payment.payment)
            .ok_or_else(|| AppError::business(400, 400, "payment method is unavailable"))?;

        let configured_app_url = self
            .settings
            .get_opt_string("app_url")
            .await?
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty());

        // H4: Strictly prefer configured `app_url`; NEVER allow untrusted `Origin` header to override `app_url`!
        let app_url = match configured_app_url {
            Some(url) => url,
            None => request_origin
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|orig| validate_public_http_url(orig, false).ok())
                .map(|u| u.as_str().trim_end_matches('/').to_string())
                .unwrap_or_else(|| "http://127.0.0.1:7001".to_string()),
        };
        let app_name = self.settings.get_string("app_name", "XBoard").await?;

        let validated_notify_domain = payment
            .notify_domain
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|dom| validate_public_http_url(dom, false).ok().map(|_| dom));

        let notify_url = build_notify_url(
            &app_url,
            validated_notify_domain,
            &payment.payment,
            &payment.uuid,
        );
        let return_url = format!("{}/#/order/{trade_no}", app_url.trim_end_matches('/'));

        let ctx = PaymentContext {
            trade_no: trade_no.to_string(),
            total_amount: payable_total_amount,
            user_id,
            notify_url,
            return_url,
            app_name,
            stripe_token,
        };

        gw.pay(&ctx, &payment.config.0).await
    }

    /// Verifies an incoming asynchronous gateway webhook/callback (`PaymentService::notify`).
    /// Strictly enforces:
    /// 1. Payment row exists by `uuid`
    /// 2. `method` matches configured `payment.payment` (prevents driver spoofing)
    /// 3. Cryptographic signature verification passes against `payment.config`
    ///
    /// Intentionally does NOT reject disabled (`enable == false`) channels here: disabling a
    /// channel stops new checkouts (`list_enabled_methods` / `require_enabled_payment`), while
    /// in-flight checkouts already initiated on that channel must still be able to settle.
    /// Downstream `OrderService::mark_paid_and_open_verified` strictly verifies that `payment.id`
    /// matches a recorded checkout attempt snapshot for the target order.
    pub async fn verify_notify(
        &self,
        method: &str,
        uuid: &str,
        req: &NotifyRequest,
    ) -> AppResult<PaymentNotifyOutcome> {
        let payment = self
            .store
            .find_payment_by_uuid(uuid)
            .await?
            .ok_or_else(|| AppError::business(400, 400, "payment not found"))?;

        if !payment.payment.eq_ignore_ascii_case(method.trim()) {
            return Err(AppError::business(400, 400, "payment method mismatch"));
        }

        let gw = self
            .registry
            .resolve(&payment.payment)
            .ok_or_else(|| AppError::business(400, 400, "payment method is unavailable"))?;

        match gw.verify_notify(req, &payment.config.0).await? {
            NotifyOutcome::Verified(notify) => Ok(PaymentNotifyOutcome::Verified {
                payment_id: payment.id,
                notify,
            }),
            NotifyOutcome::Ignored { custom_result } => {
                Ok(PaymentNotifyOutcome::Ignored { custom_result })
            }
        }
    }
}
