use std::collections::BTreeMap;

use serde_json::{Value, json};
use url::Url;

use crate::crypto::constant_time_eq_str;
use crate::error::{AppError, AppResult};
use crate::payments::{
    BoxFuture, NotifyOutcome, NotifyRequest, PaymentContext, PaymentFormField, PaymentGateway,
    PaymentPayResult, VerifiedNotify, encode_form_sorted, format_cents_fixed_2, hmac_sha512_hex,
    parse_major_to_cents, require_config_str,
};

/// CoinPayments IPN gateway driver (`plugins-core/CoinPayments/Plugin.php`).
#[derive(Debug, Default)]
pub struct CoinPaymentsGateway;

impl CoinPaymentsGateway {
    pub fn new() -> Self {
        Self
    }
}

impl PaymentGateway for CoinPaymentsGateway {
    fn code(&self) -> &'static str {
        "CoinPayments"
    }

    fn aliases(&self) -> &'static [&'static str] {
        &["coinpayments"]
    }

    fn display_name(&self) -> &'static str {
        "CoinPayments"
    }

    fn icon(&self) -> &'static str {
        "💰"
    }

    fn config_form(&self) -> BTreeMap<String, PaymentFormField> {
        BTreeMap::from([
            (
                "coinpayments_merchant_id".to_string(),
                PaymentFormField {
                    field_type: "string".to_string(),
                    label: "Merchant ID".to_string(),
                    placeholder: String::new(),
                    description: "商户 ID，填写您在 Account Settings 中得到的 ID".to_string(),
                    required: true,
                    value: None,
                    options: Vec::new(),
                },
            ),
            (
                "coinpayments_ipn_secret".to_string(),
                PaymentFormField {
                    field_type: "string".to_string(),
                    label: "IPN Secret".to_string(),
                    placeholder: String::new(),
                    description: "通知密钥，填写您在 Merchant Settings 中自行设置的值".to_string(),
                    required: true,
                    value: None,
                    options: Vec::new(),
                },
            ),
            (
                "coinpayments_currency".to_string(),
                PaymentFormField {
                    field_type: "string".to_string(),
                    label: "货币代码".to_string(),
                    placeholder: "USD / CNY".to_string(),
                    description: "填写您的货币代码（大写），建议与 Merchant Settings 中的值相同"
                        .to_string(),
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
            let merchant_id = require_config_str(config, "coinpayments_merchant_id")?;
            let currency = require_config_str(config, "coinpayments_currency")?;

            let success_url = match Url::parse(&ctx.return_url) {
                Ok(parsed) => match (parsed.host_str(), parsed.port()) {
                    (Some(host), Some(port)) => format!("{}://{host}:{port}", parsed.scheme()),
                    (Some(host), None) => format!("{}://{host}", parsed.scheme()),
                    _ => ctx.return_url.clone(),
                },
                Err(_) => ctx.return_url.clone(),
            };

            let mut params = BTreeMap::new();
            params.insert("amountf".to_string(), format_cents_fixed_2(ctx.total_amount));
            params.insert("cancel_url".to_string(), ctx.return_url.clone());
            params.insert("cmd".to_string(), "_pay_simple".to_string());
            params.insert("currency".to_string(), currency.to_string());
            params.insert("ipn_url".to_string(), ctx.notify_url.clone());
            params.insert("item_name".to_string(), ctx.trade_no.clone());
            params.insert("item_number".to_string(), ctx.trade_no.clone());
            params.insert("merchant".to_string(), merchant_id.to_string());
            params.insert("reset".to_string(), "1".to_string());
            params.insert("success_url".to_string(), success_url);
            params.insert("want_shipping".to_string(), "0".to_string());

            Ok(PaymentPayResult {
                pay_type: 1,
                data: json!(format!(
                    "https://www.coinpayments.net/index.php?{}",
                    encode_form_sorted(&params)
                )),
            })
        })
    }

    fn verify_notify<'a>(
        &'a self,
        req: &'a NotifyRequest,
        config: &'a Value,
    ) -> BoxFuture<'a, AppResult<NotifyOutcome>> {
        Box::pin(async move {
            let merchant_id = require_config_str(config, "coinpayments_merchant_id")?;
            let ipn_secret = require_config_str(config, "coinpayments_ipn_secret")?;
            let expected_currency = require_config_str(config, "coinpayments_currency")?;

            let params = req.merged_params();
            if params.get("merchant").map(String::as_str) != Some(merchant_id) {
                return Err(AppError::business(
                    400,
                    400,
                    "No or incorrect Merchant ID passed",
                ));
            }

            let sign_header = req.header("hmac").unwrap_or_default().trim().to_ascii_lowercase();
            let sorted_query = encode_form_sorted(&params);
            let hmac_sorted = hmac_sha512_hex(ipn_secret.as_bytes(), sorted_query.as_bytes())?;
            let hmac_raw = if !req.raw_body.is_empty() {
                Some(hmac_sha512_hex(ipn_secret.as_bytes(), &req.raw_body)?)
            } else {
                None
            };

            let valid = constant_time_eq_str(&hmac_sorted, &sign_header)
                || hmac_raw
                    .as_deref()
                    .is_some_and(|h| constant_time_eq_str(h, &sign_header));

            if !valid {
                return Err(AppError::business(400, 400, "HMAC signature does not match"));
            }

            let status = params
                .get("status")
                .and_then(|s| s.parse::<i32>().ok())
                .ok_or_else(|| AppError::business(400, 400, "Invalid CoinPayments status"))?;

            if status >= 100 || status == 2 {
                let trade_no = params
                    .get("item_number")
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::business(400, 400, "Missing item_number"))?
                    .to_string();
                let callback_no = params
                    .get("txn_id")
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::business(400, 400, "Missing txn_id"))?
                    .to_string();

                let amount1 = params
                    .get("amount1")
                    .ok_or_else(|| AppError::business(400, 400, "Missing amount1"))?;
                let paid_amount_cents = parse_major_to_cents(amount1)?;
                if paid_amount_cents <= 0 {
                    return Err(AppError::business(400, 400, "Invalid amount1"));
                }

                let currency1 = params
                    .get("currency1")
                    .map(|c| c.trim().to_ascii_uppercase())
                    .filter(|c| !c.is_empty())
                    .ok_or_else(|| AppError::business(400, 400, "Missing currency1"))?;
                if !currency1.eq_ignore_ascii_case(expected_currency) {
                    return Err(AppError::business(400, 400, "CoinPayments currency1 mismatch"));
                }

                Ok(NotifyOutcome::Verified(VerifiedNotify {
                    trade_no,
                    callback_no,
                    paid_amount_cents,
                    currency: Some(currency1),
                    custom_result: Some("IPN OK".to_string()),
                }))
            } else if status < 0 {
                Err(AppError::business(400, 400, "Payment Timed Out or Error"))
            } else {
                Ok(NotifyOutcome::Ignored {
                    custom_result: "IPN OK: pending".to_string(),
                })
            }
        })
    }
}
