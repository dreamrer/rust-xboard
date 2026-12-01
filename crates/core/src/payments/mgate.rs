use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::crypto::constant_time_eq_str;
use crate::error::{AppError, AppResult};
use crate::payments::{
    BoxFuture, NotifyOutcome, NotifyRequest, PaymentContext, PaymentFormField, PaymentGateway,
    PaymentPayResult, VerifiedNotify, config_str, encode_form_sorted, md5_hex, require_config_str,
};
use crate::security::ensure_safe_outbound_url;

/// MGate payment gateway driver (`plugins-core/Mgate/Plugin.php`).
#[derive(Clone)]
pub struct MgateGateway {
    http: reqwest::Client,
    enforce_ssrf: bool,
}

impl MgateGateway {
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

impl PaymentGateway for MgateGateway {
    fn code(&self) -> &'static str {
        "MGate"
    }

    fn aliases(&self) -> &'static [&'static str] {
        &["mgate"]
    }

    fn display_name(&self) -> &'static str {
        "MGate"
    }

    fn icon(&self) -> &'static str {
        "🏛️"
    }

    fn config_form(&self) -> BTreeMap<String, PaymentFormField> {
        BTreeMap::from([
            (
                "mgate_url".to_string(),
                PaymentFormField {
                    field_type: "string".to_string(),
                    label: "API地址".to_string(),
                    placeholder: "https://mgate.example.com".to_string(),
                    description: "MGate支付网关API地址".to_string(),
                    required: true,
                    value: None,
                    options: Vec::new(),
                },
            ),
            (
                "mgate_app_id".to_string(),
                PaymentFormField {
                    field_type: "string".to_string(),
                    label: "APP ID".to_string(),
                    placeholder: String::new(),
                    description: "MGate应用标识符".to_string(),
                    required: true,
                    value: None,
                    options: Vec::new(),
                },
            ),
            (
                "mgate_app_secret".to_string(),
                PaymentFormField {
                    field_type: "string".to_string(),
                    label: "App Secret".to_string(),
                    placeholder: String::new(),
                    description: "MGate应用密钥".to_string(),
                    required: true,
                    value: None,
                    options: Vec::new(),
                },
            ),
            (
                "mgate_source_currency".to_string(),
                PaymentFormField {
                    field_type: "string".to_string(),
                    label: "源货币".to_string(),
                    placeholder: "CNY".to_string(),
                    description: "默认CNY，源货币类型".to_string(),
                    required: false,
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
            let api_base = require_config_str(config, "mgate_url")?.trim_end_matches('/');
            let app_id = require_config_str(config, "mgate_app_id")?;
            let app_secret = require_config_str(config, "mgate_app_secret")?;
            ensure_safe_outbound_url(api_base, false, self.enforce_ssrf).await?;

            let mut params = BTreeMap::new();
            params.insert("app_id".to_string(), app_id.to_string());
            params.insert("notify_url".to_string(), ctx.notify_url.clone());
            params.insert("out_trade_no".to_string(), ctx.trade_no.clone());
            params.insert("return_url".to_string(), ctx.return_url.clone());
            params.insert("total_amount".to_string(), ctx.total_amount.to_string());
            if let Some(currency) = config_str(config, "mgate_source_currency") {
                params.insert("source_currency".to_string(), currency.to_string());
            }

            let sign_payload = format!("{}{app_secret}", encode_form_sorted(&params));
            let sign = md5_hex(sign_payload.as_bytes());
            params.insert("sign".to_string(), sign);

            let resp = self
                .http
                .post(format!("{api_base}/v1/gateway/fetch"))
                .header("User-Agent", "MGate")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(encode_form_sorted(&params))
                .send()
                .await
                .map_err(|_| AppError::business(400, 400, "网络异常"))?;

            let status = resp.status();
            let result: Value = resp
                .json()
                .await
                .map_err(|_| AppError::business(400, 400, "网络异常"))?;

            if !status.is_success() {
                if let Some(first_err) = result
                    .get("errors")
                    .and_then(Value::as_object)
                    .and_then(|obj| obj.values().next())
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(Value::as_str)
                {
                    return Err(AppError::business(400, 400, first_err));
                }
                if let Some(msg) = result.get("message").and_then(Value::as_str) {
                    return Err(AppError::business(400, 400, msg));
                }
                return Err(AppError::business(400, 400, "未知错误"));
            }

            let has_trade_no = result
                .pointer("/data/trade_no")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty());
            let pay_url = result
                .pointer("/data/pay_url")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());

            match (has_trade_no, pay_url) {
                (true, Some(url)) => Ok(PaymentPayResult {
                    pay_type: 1,
                    data: json!(url),
                }),
                _ => Err(AppError::business(400, 400, "接口请求失败")),
            }
        })
    }

    fn verify_notify<'a>(
        &'a self,
        req: &'a NotifyRequest,
        config: &'a Value,
    ) -> BoxFuture<'a, AppResult<NotifyOutcome>> {
        Box::pin(async move {
            let secret = config_str(config, "mgate_app_secret")
                .ok_or_else(|| AppError::business(422, 422, "verify error"))?;

            let mut params = req.merged_params();
            let Some(sign) = params.remove("sign").filter(|s| !s.trim().is_empty()) else {
                return Err(AppError::business(422, 422, "verify error"));
            };

            let out_trade_no = params
                .get("out_trade_no")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::business(422, 422, "verify error"))?
                .to_string();
            let callback_no = params
                .get("trade_no")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AppError::business(422, 422, "verify error"))?
                .to_string();

            let sign_payload = format!("{}{secret}", encode_form_sorted(&params));
            let expected_sign = md5_hex(sign_payload.as_bytes());
            if !constant_time_eq_str(&expected_sign, &sign.to_ascii_lowercase()) {
                return Err(AppError::business(422, 422, "verify error"));
            }

            let paid_amount_cents = params
                .get("total_amount")
                .and_then(|s| s.trim().parse::<i64>().ok())
                .filter(|&v| v > 0)
                .ok_or_else(|| AppError::business(422, 422, "verify error"))?;

            let currency = params
                .get("source_currency")
                .map(|c| c.trim().to_ascii_uppercase())
                .filter(|c| !c.is_empty());
            if let Some(expected_cur) = config_str(config, "mgate_source_currency")
                && let Some(ref cur) = currency
                && !cur.eq_ignore_ascii_case(expected_cur)
            {
                return Err(AppError::business(422, 422, "verify error"));
            }

            Ok(NotifyOutcome::Verified(VerifiedNotify {
                trade_no: out_trade_no,
                callback_no,
                paid_amount_cents,
                currency,
                custom_result: Some("success".to_string()),
            }))
        })
    }
}
