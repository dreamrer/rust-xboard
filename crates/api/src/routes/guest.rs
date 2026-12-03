use std::collections::{BTreeMap, HashMap};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xboard_core::payments::NotifyRequest;
use xboard_core::services::guest::{GuestCommConfig, PublicPlanDto};
use xboard_core::services::payment::PaymentNotifyOutcome;
use xboard_core::services::telegram::{TelegramWebhookQuery, TelegramWebhookUpdate};

use crate::response::{ApiEnvelope, ApiResult};
use crate::state::AppState;

/// `GET /api/v1/guest/comm/config` — Public site & auth configuration.
#[utoipa::path(
    get,
    path = "/api/v1/guest/comm/config",
    tag = "Guest",
    responses(
        (status = 200, description = "Public site configuration", body = ApiEnvelope<GuestCommConfig>)
    )
)]
pub async fn guest_comm_config(
    State(state): State<AppState>,
) -> ApiResult<Json<ApiEnvelope<GuestCommConfig>>> {
    let cfg = state.guest_service()?.get_comm_config().await?;
    Ok(ApiEnvelope::success(cfg))
}

/// `GET /api/v1/guest/plan/fetch` — Publicly visible & purchasable subscription plans.
#[utoipa::path(
    get,
    path = "/api/v1/guest/plan/fetch",
    tag = "Guest",
    responses(
        (status = 200, description = "Available subscription plans", body = ApiEnvelope<Vec<PublicPlanDto>>)
    )
)]
pub async fn guest_plan_fetch(
    State(state): State<AppState>,
) -> ApiResult<Json<ApiEnvelope<Vec<PublicPlanDto>>>> {
    let plans = state.guest_service()?.fetch_available_plans().await?;
    Ok(ApiEnvelope::success(plans))
}

async fn handle_payment_notify(
    state: AppState,
    method: String,
    uuid: String,
    headers: HeaderMap,
    query: BTreeMap<String, String>,
    raw_body: Bytes,
) -> ApiResult<Response> {
    let mut header_map = HashMap::with_capacity(headers.len());
    for (k, v) in &headers {
        if let Ok(val_str) = v.to_str() {
            header_map.insert(k.as_str().to_ascii_lowercase(), val_str.to_string());
        }
    }

    let is_json = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("application/json"));

    let mut form = BTreeMap::new();
    if !raw_body.is_empty() && !is_json {
        for (k, v) in url::form_urlencoded::parse(&raw_body) {
            form.insert(k.into_owned(), v.into_owned());
        }
    }

    let notify_req = NotifyRequest {
        headers: header_map,
        query,
        form,
        raw_body: raw_body.to_vec(),
    };

    let outcome = state
        .payment_service()?
        .verify_notify(&method, &uuid, &notify_req)
        .await?;

    match outcome {
        PaymentNotifyOutcome::Ignored { custom_result } => Ok(custom_result.into_response()),
        PaymentNotifyOutcome::Verified {
            payment_id,
            notify: verified,
        } => {
            let paid_outcome = state
                .order_service()?
                .mark_paid_and_open_verified(
                    &verified.trade_no,
                    &verified.callback_no,
                    verified.paid_amount_cents,
                    payment_id,
                )
                .await?;
            match paid_outcome {
                xboard_core::services::order::PaidOutcome::Opened { .. } => {
                    if let Some(ref dispatcher) = state.job_dispatcher {
                        let _ = dispatcher.try_dispatch(xboard_jobs::queue::AsyncJob::OrderHandle {
                            trade_no: verified.trade_no.clone(),
                        });
                        let amount_yuan = xboard_core::services::telegram::cents_to_yuan_string(
                            verified.paid_amount_cents,
                        );
                        let _ = dispatcher.try_dispatch(
                            xboard_jobs::queue::AsyncJob::SendTelegramAdmin {
                                text: format!(
                                    "💰成功收款{amount_yuan}元\n———————————————\n支付接口：{method}\n本站订单：`{}`",
                                    verified.trade_no
                                ),
                                include_staff: true,
                            },
                        );
                    }
                    let reply = verified.custom_result.unwrap_or_else(|| "success".to_string());
                    Ok(reply.into_response())
                }
                xboard_core::services::order::PaidOutcome::AlreadyProcessed {
                    status:
                        xboard_core::models::Order::STATUS_COMPLETED
                        | xboard_core::models::Order::STATUS_DISCOUNTED,
                } => {
                    let reply = verified.custom_result.unwrap_or_else(|| "success".to_string());
                    Ok(reply.into_response())
                }
                xboard_core::services::order::PaidOutcome::LatePaymentRecorded {
                    order_id,
                    trade_no,
                    reconciliation_id,
                    paid_amount_cents,
                    reason,
                } => {
                    tracing::error!(
                        order_id,
                        trade_no = %trade_no,
                        reconciliation_id,
                        payment_id,
                        callback_no = %verified.callback_no,
                        paid_amount_cents,
                        reason = %reason,
                        "Verified payment callback arrived for non-payable order; recorded reconciliation/refund entry and withheld gateway success ack"
                    );
                    if let Some(ref dispatcher) = state.job_dispatcher {
                        let amount_yuan =
                            xboard_core::services::telegram::cents_to_yuan_string(paid_amount_cents);
                        let _ = dispatcher.try_dispatch(
                            xboard_jobs::queue::AsyncJob::SendTelegramAdmin {
                                text: format!(
                                    "⚠️异常收款待对账/退款（已登记 #{reconciliation_id}）\n———————————————\n原因：{reason}\n金额：{amount_yuan}元\n支付接口：{method}\n本站订单：`{trade_no}`\n回调单号：`{}`",
                                    verified.callback_no
                                ),
                                include_staff: true,
                            },
                        );
                    }
                    Err(xboard_core::error::AppError::business(
                        409,
                        409,
                        format!(
                            "Order {trade_no} cannot be opened ({reason}); late payment recorded for reconciliation (#{reconciliation_id})"
                        ),
                    )
                    .into())
                }
                xboard_core::services::order::PaidOutcome::AlreadyProcessed { status } => {
                    tracing::error!(
                        trade_no = %verified.trade_no,
                        payment_id,
                        callback_no = %verified.callback_no,
                        status,
                        "Verified payment callback arrived for order in non-paid terminal status; withholding gateway success ack"
                    );
                    Err(xboard_core::error::AppError::business(
                        409,
                        409,
                        format!(
                            "Order {} cannot be settled in status {status}",
                            verified.trade_no
                        ),
                    )
                    .into())
                }
            }
        }
    }
}

/// `GET /api/v1/guest/payment/notify/{method}/{uuid}` — Asynchronous payment gateway callback (GET).
#[utoipa::path(
    get,
    path = "/api/v1/guest/payment/notify/{method}/{uuid}",
    tag = "Guest",
    params(
        ("method" = String, Path, description = "Payment driver identifier (e.g. EPay, AlipayF2F, StripeCheckout)"),
        ("uuid" = String, Path, description = "Payment instance UUID")
    ),
    responses(
        (status = 200, description = "Gateway acknowledgment string (e.g. success / IPN OK)", body = String),
        (status = 400, description = "Order not found or gateway mismatch"),
        (status = 422, description = "Signature verification failed")
    )
)]
pub async fn guest_payment_notify_get(
    State(state): State<AppState>,
    Path((method, uuid)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<BTreeMap<String, String>>,
) -> ApiResult<Response> {
    handle_payment_notify(state, method, uuid, headers, query, Bytes::new()).await
}

/// `POST /api/v1/guest/payment/notify/{method}/{uuid}` — Asynchronous payment gateway callback / Webhook (POST).
#[utoipa::path(
    post,
    path = "/api/v1/guest/payment/notify/{method}/{uuid}",
    tag = "Guest",
    params(
        ("method" = String, Path, description = "Payment driver identifier (e.g. EPay, AlipayF2F, StripeCheckout, BTCPay, Coinbase, MGate)"),
        ("uuid" = String, Path, description = "Payment instance UUID")
    ),
    request_body(content = String, description = "Raw gateway callback payload (form-urlencoded or JSON)"),
    responses(
        (status = 200, description = "Gateway acknowledgment string (e.g. success / IPN OK)", body = String),
        (status = 400, description = "Order not found or gateway mismatch"),
        (status = 422, description = "Signature verification failed")
    )
)]
pub async fn guest_payment_notify_post(
    State(state): State<AppState>,
    Path((method, uuid)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<BTreeMap<String, String>>,
    raw_body: Bytes,
) -> ApiResult<Response> {
    handle_payment_notify(state, method, uuid, headers, query, raw_body).await
}

/// `POST /api/v1/guest/telegram/webhook` — Telegram Bot Webhook command & ticket reply handler.
#[utoipa::path(
    post,
    path = "/api/v1/guest/telegram/webhook",
    tag = "Guest",
    params(
        ("access_token" = Option<String>, Query, description = "MD5 hash of configured Telegram Bot token")
    ),
    request_body = TelegramWebhookUpdate,
    responses(
        (status = 200, description = "Webhook processed", body = ApiEnvelope<bool>),
        (status = 401, description = "Invalid webhook access_token")
    )
)]
pub async fn guest_telegram_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TelegramWebhookQuery>,
    Json(update): Json<TelegramWebhookUpdate>,
) -> ApiResult<Json<ApiEnvelope<bool>>> {
    let secret_header = headers
        .get("x-telegram-bot-api-secret-token")
        .and_then(|v| v.to_str().ok());
    state
        .telegram_service()?
        .handle_webhook_verified(query.access_token.as_deref(), secret_header, &update)
        .await?;
    Ok(ApiEnvelope::success(true))
}

pub fn guest_openapi_router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(guest_comm_config))
        .routes(routes!(guest_plan_fetch))
        .routes(routes!(guest_payment_notify_get))
        .routes(routes!(guest_payment_notify_post))
        .routes(routes!(guest_telegram_webhook))
}
