use std::collections::BTreeMap;

use chrono::Utc;
use serde_json::{Value, json};

use crate::crypto::constant_time_eq_str;
use crate::error::{AppError, AppResult};
use crate::payments::{
    BoxFuture, NotifyOutcome, NotifyRequest, PaymentContext, PaymentFormField, PaymentGateway,
    PaymentPayResult, VerifiedNotify, config_str, hmac_sha256_hex, require_config_str,
};
use crate::security::ensure_safe_outbound_url;

const DEFAULT_STRIPE_API_BASE: &str = "https://api.stripe.com";
const DEFAULT_WEBHOOK_TOLERANCE_SECS: i64 = 300;

/// Stripe Checkout & Webhook payment gateway driver.
#[derive(Clone)]
pub struct StripeGateway {
    http: reqwest::Client,
    enforce_ssrf: bool,
}

impl StripeGateway {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            enforce_ssrf: false,
        }
    }

    pub fn with_ssrf(http: reqwest::Client, enforce_ssrf: bool) -> Self {
        Self { http, enforce_ssrf }
    }

    /// Parses and verifies Stripe's `Stripe-Signature: t=...,v1=...` header (`M12` overflow-safe).
    pub fn verify_stripe_signature(
        sig_header: &str,
        raw_payload: &[u8],
        webhook_secret: &str,
        now_ts: i64,
        tolerance_secs: i64,
    ) -> AppResult<()> {
        let mut timestamp: Option<i64> = None;
        let mut v1_sigs: Vec<&str> = Vec::new();

        for part in sig_header.split(',') {
            let Some((k, v)) = part.trim().split_once('=') else {
                continue;
            };
            match k.trim() {
                "t" => {
                    timestamp = v.trim().parse::<i64>().ok();
                }
                "v1" => {
                    let trimmed = v.trim();
                    if !trimmed.is_empty() {
                        v1_sigs.push(trimmed);
                    }
                }
                _ => {}
            }
        }

        let ts = timestamp
            .ok_or_else(|| AppError::business(400, 400, "Missing Stripe signature timestamp"))?;
        if v1_sigs.is_empty() {
            return Err(AppError::business(
                400,
                400,
                "Missing Stripe v1 signature",
            ));
        }
        if tolerance_secs > 0 && now_ts.abs_diff(ts) > (tolerance_secs as u64) {
            return Err(AppError::business(
                400,
                400,
                "Stripe webhook timestamp outside tolerance window",
            ));
        }

        let mut signed_payload = Vec::with_capacity(32 + raw_payload.len());
        signed_payload.extend_from_slice(ts.to_string().as_bytes());
        signed_payload.push(b'.');
        signed_payload.extend_from_slice(raw_payload);

        let expected = hmac_sha256_hex(webhook_secret.as_bytes(), &signed_payload)?;
        let matched = v1_sigs
            .iter()
            .any(|candidate| constant_time_eq_str(&expected, &candidate.to_ascii_lowercase()));

        if !matched {
            return Err(AppError::business(
                400,
                400,
                "Stripe HMAC signature does not match",
            ));
        }
        Ok(())
    }
}

impl PaymentGateway for StripeGateway {
    fn code(&self) -> &'static str {
        "StripeCheckout"
    }

    fn aliases(&self) -> &'static [&'static str] {
        &[
            "stripe",
            "stripecheckout",
            "stripecredit",
            "stripealipay",
            "stripewepay",
            "stripeall",
        ]
    }

    fn display_name(&self) -> &'static str {
        "Stripe"
    }

    fn icon(&self) -> &'static str {
        "💜"
    }

    fn config_form(&self) -> BTreeMap<String, PaymentFormField> {
        BTreeMap::from([
            (
                "stripe_sk_live".to_string(),
                PaymentFormField {
                    field_type: "string".to_string(),
                    label: "Secret Key (sk_live_...)".to_string(),
                    placeholder: "sk_live_...".to_string(),
                    description: "Stripe 服务端密钥".to_string(),
                    required: true,
                    value: None,
                    options: Vec::new(),
                },
            ),
            (
                "stripe_pk_live".to_string(),
                PaymentFormField {
                    field_type: "string".to_string(),
                    label: "Publishable Key (pk_live_...)".to_string(),
                    placeholder: "pk_live_...".to_string(),
                    description: "Stripe 前端公钥（供 Stripe Elements 使用）".to_string(),
                    required: false,
                    value: None,
                    options: Vec::new(),
                },
            ),
            (
                "stripe_webhook_key".to_string(),
                PaymentFormField {
                    field_type: "string".to_string(),
                    label: "Webhook Signing Secret (whsec_...)".to_string(),
                    placeholder: "whsec_...".to_string(),
                    description: "Stripe Webhook 签名密钥".to_string(),
                    required: true,
                    value: None,
                    options: Vec::new(),
                },
            ),
            (
                "currency".to_string(),
                PaymentFormField {
                    field_type: "string".to_string(),
                    label: "货币代码".to_string(),
                    placeholder: "cny / usd / hkd".to_string(),
                    description: "ISO 4217 小写货币代码，默认 cny".to_string(),
                    required: false,
                    value: Some(json!("cny")),
                    options: Vec::new(),
                },
            ),
            (
                "payment_method_types".to_string(),
                PaymentFormField {
                    field_type: "string".to_string(),
                    label: "支付方式列表".to_string(),
                    placeholder: "card,alipay,wechat_pay".to_string(),
                    description: "逗号分隔的 Stripe 支付方式，默认 card".to_string(),
                    required: false,
                    value: Some(json!("card")),
                    options: Vec::new(),
                },
            ),
        ])
    }

    fn pay<'a>(
        &'a self,
        ctx: &'a PaymentContext,
        config: &'a Value,
    ) -> BoxFuture<'a, AppResult<PaymentPayResult>> {
        Box::pin(async move {
            let sk = require_config_str(config, "stripe_sk_live")?;
            let currency = config_str(config, "currency")
                .unwrap_or("cny")
                .to_ascii_lowercase();
            let api_base = config_str(config, "stripe_api_base")
                .unwrap_or(DEFAULT_STRIPE_API_BASE)
                .trim_end_matches('/');
            let _ = ensure_safe_outbound_url(api_base, false, self.enforce_ssrf).await?;

            let methods: Vec<String> = config_str(config, "payment_method_types")
                .unwrap_or("card")
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();

            let mut form_fields: Vec<(String, String)> = vec![
                ("mode".to_string(), "payment".to_string()),
                ("success_url".to_string(), ctx.return_url.clone()),
                ("cancel_url".to_string(), ctx.return_url.clone()),
                ("client_reference_id".to_string(), ctx.trade_no.clone()),
                ("metadata[out_trade_no]".to_string(), ctx.trade_no.clone()),
                ("metadata[user_id]".to_string(), ctx.user_id.to_string()),
                (
                    "line_items[0][price_data][currency]".to_string(),
                    currency,
                ),
                (
                    "line_items[0][price_data][unit_amount]".to_string(),
                    ctx.total_amount.to_string(),
                ),
                (
                    "line_items[0][price_data][product_data][name]".to_string(),
                    format!("{} - {}", ctx.app_name, ctx.trade_no),
                ),
                ("line_items[0][quantity]".to_string(), "1".to_string()),
            ];

            for (idx, pm) in methods.iter().enumerate() {
                form_fields.push((format!("payment_method_types[{idx}]"), pm.clone()));
            }

            let resp = self
                .http
                .post(format!("{api_base}/v1/checkout/sessions"))
                .bearer_auth(sk)
                .form(&form_fields)
                .send()
                .await
                .map_err(|_| AppError::business(400, 400, "Stripe API 请求失败"))?;

            let status = resp.status();
            let body: Value = resp
                .json()
                .await
                .map_err(|_| AppError::business(400, 400, "Stripe 响应解析失败"))?;

            if !status.is_success() {
                let err_msg = body
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("Stripe checkout session creation failed");
                return Err(AppError::business(400, 400, err_msg));
            }

            let checkout_url = body
                .get("url")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::business(400, 400, "Stripe response missing checkout url"))?;

            Ok(PaymentPayResult {
                pay_type: 1,
                data: json!(checkout_url),
            })
        })
    }

    fn verify_notify<'a>(
        &'a self,
        req: &'a NotifyRequest,
        config: &'a Value,
    ) -> BoxFuture<'a, AppResult<NotifyOutcome>> {
        Box::pin(async move {
            let webhook_secret = config_str(config, "stripe_webhook_key")
                .ok_or_else(|| AppError::business(422, 422, "verify error"))?;
            let expected_currency = config_str(config, "currency")
                .unwrap_or("cny")
                .to_ascii_uppercase();
            let sig_header = req
                .header("stripe-signature")
                .ok_or_else(|| AppError::business(422, 422, "Missing Stripe-Signature header"))?;

            let tolerance = config
                .get("webhook_tolerance_secs")
                .and_then(Value::as_i64)
                .unwrap_or(DEFAULT_WEBHOOK_TOLERANCE_SECS);

            Self::verify_stripe_signature(
                sig_header,
                &req.raw_body,
                webhook_secret,
                Utc::now().timestamp(),
                tolerance,
            )?;

            let event: Value = serde_json::from_slice(&req.raw_body)
                .map_err(|_| AppError::business(400, 400, "Invalid Stripe webhook JSON"))?;
            let event_type = event
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let object = event
                .pointer("/data/object")
                .ok_or_else(|| AppError::business(400, 400, "Missing Stripe event object"))?;

            match event_type {
                "checkout.session.completed" | "checkout.session.async_payment_succeeded" => {
                    if event_type == "checkout.session.completed"
                        && object.get("payment_status").and_then(Value::as_str) != Some("paid")
                    {
                        return Ok(NotifyOutcome::Ignored {
                            custom_result: "success".to_string(),
                        });
                    }
                    let paid_amount_cents = object
                        .get("amount_total")
                        .and_then(Value::as_i64)
                        .filter(|&a| a > 0)
                        .ok_or_else(|| {
                            AppError::business(400, 400, "Missing or invalid Stripe amount_total")
                        })?;
                    let currency = object
                        .get("currency")
                        .and_then(Value::as_str)
                        .map(|c| c.trim().to_ascii_uppercase());
                    if let Some(ref cur) = currency
                        && cur != &expected_currency
                    {
                        return Err(AppError::business(400, 400, "Stripe currency mismatch"));
                    }

                    let trade_no = object
                        .pointer("/metadata/out_trade_no")
                        .or_else(|| object.get("client_reference_id"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            AppError::business(400, 400, "Missing out_trade_no in Stripe session")
                        })?
                        .to_string();
                    let callback_no = object
                        .get("payment_intent")
                        .or_else(|| object.get("id"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&trade_no)
                        .to_string();
                    Ok(NotifyOutcome::Verified(VerifiedNotify {
                        trade_no,
                        callback_no,
                        paid_amount_cents,
                        currency,
                        custom_result: Some("success".to_string()),
                    }))
                }
                "payment_intent.succeeded" | "charge.succeeded" => {
                    if event_type == "charge.succeeded"
                        && object.get("paid").and_then(Value::as_bool) == Some(false)
                    {
                        return Ok(NotifyOutcome::Ignored {
                            custom_result: "success".to_string(),
                        });
                    }
                    let paid_amount_cents = object
                        .get("amount_received")
                        .or_else(|| object.get("amount"))
                        .and_then(Value::as_i64)
                        .filter(|&a| a > 0)
                        .ok_or_else(|| {
                            AppError::business(400, 400, "Missing or invalid Stripe amount")
                        })?;
                    let currency = object
                        .get("currency")
                        .and_then(Value::as_str)
                        .map(|c| c.trim().to_ascii_uppercase());
                    if let Some(ref cur) = currency
                        && cur != &expected_currency
                    {
                        return Err(AppError::business(400, 400, "Stripe currency mismatch"));
                    }

                    let trade_no = object
                        .pointer("/metadata/out_trade_no")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            AppError::business(400, 400, "Missing out_trade_no in Stripe metadata")
                        })?
                        .to_string();
                    let callback_no = object
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&trade_no)
                        .to_string();
                    Ok(NotifyOutcome::Verified(VerifiedNotify {
                        trade_no,
                        callback_no,
                        paid_amount_cents,
                        currency,
                        custom_result: Some("success".to_string()),
                    }))
                }
                _ => Ok(NotifyOutcome::Ignored {
                    custom_result: "success".to_string(),
                }),
            }
        })
    }
}
