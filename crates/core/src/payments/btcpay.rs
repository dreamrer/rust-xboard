use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::crypto::constant_time_eq_str;
use crate::error::{AppError, AppResult};
use crate::payments::{
    BoxFuture, NotifyOutcome, NotifyRequest, PaymentContext, PaymentFormField, PaymentGateway,
    PaymentPayResult, VerifiedNotify, config_str, format_cents_fixed_2, hmac_sha256_hex,
    parse_json_major_to_cents, require_config_str,
};
use crate::security::ensure_safe_outbound_url;

/// BTCPay Server payment gateway driver (`plugins-core/Btcpay/Plugin.php`).
#[derive(Clone)]
pub struct BtcpayGateway {
    http: reqwest::Client,
    enforce_ssrf: bool,
}

impl BtcpayGateway {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            enforce_ssrf: false,
        }
    }

    pub fn with_ssrf(http: reqwest::Client, enforce_ssrf: bool) -> Self {
        Self { http, enforce_ssrf }
    }
}

impl PaymentGateway for BtcpayGateway {
    fn code(&self) -> &'static str {
        "BTCPay"
    }

    fn aliases(&self) -> &'static [&'static str] {
        &["btcpay"]
    }

    fn display_name(&self) -> &'static str {
        "BTCPay"
    }

    fn icon(&self) -> &'static str {
        "₿"
    }

    fn config_form(&self) -> BTreeMap<String, PaymentFormField> {
        BTreeMap::from([
            (
                "btcpay_url".to_string(),
                PaymentFormField {
                    field_type: "string".to_string(),
                    label: "API接口所在网址".to_string(),
                    placeholder: "https://your-btcpay.com/".to_string(),
                    description: "包含最后的斜杠，例如：https://your-btcpay.com/".to_string(),
                    required: true,
                    value: None,
                    options: Vec::new(),
                },
            ),
            (
                "btcpay_storeId".to_string(),
                PaymentFormField {
                    field_type: "string".to_string(),
                    label: "Store ID".to_string(),
                    placeholder: String::new(),
                    description: "BTCPay商店标识符".to_string(),
                    required: true,
                    value: None,
                    options: Vec::new(),
                },
            ),
            (
                "btcpay_api_key".to_string(),
                PaymentFormField {
                    field_type: "string".to_string(),
                    label: "API KEY".to_string(),
                    placeholder: String::new(),
                    description: "个人设置中的API KEY(非商店设置中的)".to_string(),
                    required: true,
                    value: None,
                    options: Vec::new(),
                },
            ),
            (
                "btcpay_webhook_key".to_string(),
                PaymentFormField {
                    field_type: "string".to_string(),
                    label: "WEBHOOK KEY".to_string(),
                    placeholder: String::new(),
                    description: "Webhook通知密钥".to_string(),
                    required: true,
                    value: None,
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
            let base_url = require_config_str(config, "btcpay_url")?.trim_end_matches('/');
            let store_id = require_config_str(config, "btcpay_storeId")?;
            let api_key = require_config_str(config, "btcpay_api_key")?;
            let currency = config_str(config, "currency").unwrap_or("CNY");
            ensure_safe_outbound_url(base_url, false, self.enforce_ssrf).await?;

            let body = json!({
                "jsonResponse": true,
                "amount": format_cents_fixed_2(ctx.total_amount),
                "currency": currency,
                "metadata": {
                    "orderId": ctx.trade_no
                }
            });

            let url = format!("{base_url}/api/v1/stores/{store_id}/invoices");
            let resp = self
                .http
                .post(&url)
                .header("Authorization", format!("token {api_key}"))
                .json(&body)
                .send()
                .await
                .map_err(|_| AppError::business(400, 400, "BTCPay request failed"))?;

            let ret: Value = resp
                .json()
                .await
                .map_err(|_| AppError::business(400, 400, "BTCPay response error"))?;

            let checkout_link = ret
                .get("checkoutLink")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::business(400, 400, "BTCPay error!"))?;

            Ok(PaymentPayResult {
                pay_type: 1,
                data: json!(checkout_link),
            })
        })
    }

    fn verify_notify<'a>(
        &'a self,
        req: &'a NotifyRequest,
        config: &'a Value,
    ) -> BoxFuture<'a, AppResult<NotifyOutcome>> {
        Box::pin(async move {
            let webhook_key = require_config_str(config, "btcpay_webhook_key")?;
            let base_url = require_config_str(config, "btcpay_url")?.trim_end_matches('/');
            let store_id = require_config_str(config, "btcpay_storeId")?;
            let api_key = require_config_str(config, "btcpay_api_key")?;
            let expected_currency = config_str(config, "currency").unwrap_or("CNY");

            let payload = req.trimmed_body_str()?;
            let sig_header = req.header("btcpay-sig").unwrap_or_default().trim();
            let computed = format!(
                "sha256={}",
                hmac_sha256_hex(webhook_key.as_bytes(), payload.as_bytes())?
            );

            if !constant_time_eq_str(&sig_header.to_ascii_lowercase(), &computed) {
                return Err(AppError::business(400, 400, "HMAC signature does not match"));
            }

            let json_param: Value = serde_json::from_str(payload)
                .map_err(|_| AppError::business(400, 400, "Invalid BTCPay webhook JSON"))?;

            // C4: Only accept terminal `InvoiceSettled` webhook events!
            let event_type = json_param
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if event_type != "InvoiceSettled" {
                return Ok(NotifyOutcome::Ignored {
                    custom_result: "ignored".to_string(),
                });
            }

            let invoice_id = json_param
                .get("invoiceId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::business(400, 400, "Missing invoiceId"))?
                .to_string();
            if !invoice_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                return Err(AppError::business(400, 400, "Invalid invoiceId"));
            }

            ensure_safe_outbound_url(base_url, false, self.enforce_ssrf).await?;
            let detail_url = format!("{base_url}/api/v1/stores/{store_id}/invoices/{invoice_id}");
            let detail_resp = self
                .http
                .get(&detail_url)
                .header("Authorization", format!("token {api_key}"))
                .send()
                .await
                .map_err(|_| AppError::business(400, 400, "BTCPay invoice fetch failed"))?;

            let detail: Value = detail_resp
                .json()
                .await
                .map_err(|_| AppError::business(400, 400, "BTCPay invoice parse error"))?;

            // C4: Strictly require `status == "Settled"` (never accept New / Processing / Expired / Invalid)!
            let status = detail
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !status.eq_ignore_ascii_case("Settled") {
                return Err(AppError::business(400, 400, "BTCPay invoice is not settled"));
            }

            // C2: Verify settled invoice amount and currency
            let amount_val = detail
                .get("amount")
                .ok_or_else(|| AppError::business(400, 400, "BTCPay invoice missing amount"))?;
            let paid_amount_cents = parse_json_major_to_cents(amount_val)?;
            if paid_amount_cents <= 0 {
                return Err(AppError::business(400, 400, "BTCPay invoice amount invalid"));
            }

            let currency = detail
                .get("currency")
                .and_then(Value::as_str)
                .map(|c| c.trim().to_ascii_uppercase());
            if let Some(ref cur) = currency
                && !cur.eq_ignore_ascii_case(expected_currency)
            {
                return Err(AppError::business(400, 400, "BTCPay invoice currency mismatch"));
            }

            let out_trade_no = detail
                .pointer("/metadata/orderId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::business(400, 400, "BTCPay invoice missing orderId"))?
                .to_string();

            Ok(NotifyOutcome::Verified(VerifiedNotify {
                trade_no: out_trade_no,
                callback_no: invoice_id,
                paid_amount_cents,
                currency,
                custom_result: Some("success".to_string()),
            }))
        })
    }
}
