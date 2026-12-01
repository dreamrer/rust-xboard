use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::error::{AppError, AppResult};
use crate::services::admin::dto::{PaymentFormFieldDto, PluginInfoDto, PluginTypeDto};

/// Static metadata for built-in Xboard core plugins (compiled-in replacement for PHP dynamic reflection).
#[derive(Debug, Clone)]
pub struct BuiltinPluginSpec {
    pub code: &'static str,
    pub name: &'static str,
    pub version: &'static str,
    pub description: &'static str,
    pub author: &'static str,
    pub plugin_type: &'static str,
    pub payment_method: Option<&'static str>,
    pub default_config: fn() -> Value,
}

pub fn builtin_plugins() -> &'static [BuiltinPluginSpec] {
    static PLUGINS: &[BuiltinPluginSpec] = &[
        BuiltinPluginSpec {
            code: "telegram",
            name: "Telegram Bot 集成",
            version: "1.0.1",
            description: "Telegram Bot 消息处理和命令系统",
            author: "XBoard Team",
            plugin_type: "feature",
            payment_method: None,
            default_config: || {
                json!({
                    "enable_ticket_notify": true,
                    "enable_payment_notify": true,
                    "start_welcome_title": "🎉 欢迎使用 XBoard Telegram Bot！",
                    "start_bot_description": "🤖 我是您的专属助手，可以帮助您：\n• 绑定您的 XBoard 账号\n• 查看流量使用情况\n• 获取最新订阅链接\n• 管理账号绑定状态",
                    "start_bind_guide": "🔗 请先绑定您的 XBoard 账号：\n1. 登录您的 XBoard 账户\n2. 复制您的订阅链接\n3. 发送 /bind + 订阅链接",
                    "start_unbind_guide": "📋 可用命令：\n/traffic - 查看流量使用情况\n/getlatesturl - 获取订阅链接\n/unbind - 解绑账号",
                    "start_bind_commands": "📋 可用命令：\n/bind [订阅链接] - 绑定账号",
                    "start_footer": "💡 提示：所有命令都需要在私聊中使用",
                    "help_text": "请使用以下命令：\n/bind - 绑定账号\n/traffic - 查看流量\n/getlatesturl - 获取最新链接"
                })
            },
        },
        BuiltinPluginSpec {
            code: "alipay_f2f",
            name: "支付宝当面付",
            version: "1.0.0",
            description: "支付宝当面付扫码收款驱动",
            author: "XBoard Team",
            plugin_type: "payment",
            payment_method: Some("AlipayF2F"),
            default_config: || json!({ "enabled": true, "display_name": "支付宝当面付", "icon": "💙" }),
        },
        BuiltinPluginSpec {
            code: "epay",
            name: "易支付 (EPay)",
            version: "1.0.0",
            description: "彩虹易支付通用协议驱动",
            author: "XBoard Team",
            plugin_type: "payment",
            payment_method: Some("EPay"),
            default_config: || json!({ "enabled": true, "display_name": "易支付", "icon": "💳" }),
        },
        BuiltinPluginSpec {
            code: "stripe",
            name: "Stripe",
            version: "1.0.0",
            description: "Stripe Checkout / Webhook 支付驱动",
            author: "XBoard Team",
            plugin_type: "payment",
            payment_method: Some("Stripe"),
            default_config: || json!({ "enabled": true, "display_name": "Stripe", "icon": "💎" }),
        },
        BuiltinPluginSpec {
            code: "btcpay",
            name: "BTCPay Server",
            version: "1.0.0",
            description: "BTCPay Server 加密货币收款驱动",
            author: "XBoard Team",
            plugin_type: "payment",
            payment_method: Some("BTCPay"),
            default_config: || json!({ "enabled": true, "display_name": "BTCPay", "icon": "₿" }),
        },
        BuiltinPluginSpec {
            code: "coinbase",
            name: "Coinbase Commerce",
            version: "1.0.0",
            description: "Coinbase Commerce 加密货币支付驱动",
            author: "XBoard Team",
            plugin_type: "payment",
            payment_method: Some("Coinbase"),
            default_config: || json!({ "enabled": true, "display_name": "Coinbase", "icon": "🪙" }),
        },
        BuiltinPluginSpec {
            code: "coinpayments",
            name: "CoinPayments",
            version: "1.0.0",
            description: "CoinPayments IPN 加密货币支付驱动",
            author: "XBoard Team",
            plugin_type: "payment",
            payment_method: Some("CoinPayments"),
            default_config: || json!({ "enabled": true, "display_name": "CoinPayments", "icon": "💰" }),
        },
        BuiltinPluginSpec {
            code: "mgate",
            name: "MGate",
            version: "1.0.0",
            description: "MGate 聚合支付网关驱动",
            author: "XBoard Team",
            plugin_type: "payment",
            payment_method: Some("MGate"),
            default_config: || json!({ "enabled": true, "display_name": "MGate", "icon": "🏛️" }),
        },
    ];
    PLUGINS
}

pub fn find_builtin_plugin(code: &str) -> Option<&'static BuiltinPluginSpec> {
    builtin_plugins()
        .iter()
        .find(|p| p.code.eq_ignore_ascii_case(code))
}

pub fn plugin_types() -> Vec<PluginTypeDto> {
    vec![
        PluginTypeDto {
            value: "feature".to_string(),
            label: "功能".to_string(),
            description: "提供功能扩展的插件，如Telegram登录、邮件通知等".to_string(),
            icon: "🔧".to_string(),
        },
        PluginTypeDto {
            value: "payment".to_string(),
            label: "支付方式".to_string(),
            description: "提供支付接口的插件，如支付宝、微信支付等".to_string(),
            icon: "💳".to_string(),
        },
    ]
}

pub fn list_payment_method_names() -> Vec<String> {
    builtin_plugins()
        .iter()
        .filter_map(|p| p.payment_method.map(str::to_string))
        .collect()
}

fn field(
    field_type: &str,
    label: &str,
    description: &str,
    existing: &Value,
    key: &str,
) -> PaymentFormFieldDto {
    let value = existing
        .get(key)
        .cloned()
        .unwrap_or_else(|| Value::String(String::new()));
    PaymentFormFieldDto {
        field_type: field_type.to_string(),
        label: label.to_string(),
        placeholder: String::new(),
        description: description.to_string(),
        value,
        options: Vec::new(),
    }
}

/// Builds the admin configuration form schema for each built-in payment driver.
pub fn payment_driver_form(
    method: &str,
    existing_config: Option<&Value>,
) -> AppResult<BTreeMap<String, PaymentFormFieldDto>> {
    let empty = json!({});
    let cfg = existing_config.unwrap_or(&empty);
    let mut map = BTreeMap::new();

    match method {
        "AlipayF2F" | "AlipayF2f" => {
            map.insert(
                "app_id".to_string(),
                field("string", "支付宝APPID", "支付宝开放平台应用的APPID", cfg, "app_id"),
            );
            map.insert(
                "private_key".to_string(),
                field("text", "支付宝私钥", "应用私钥，用于签名", cfg, "private_key"),
            );
            map.insert(
                "public_key".to_string(),
                field("text", "支付宝公钥", "支付宝公钥，用于验签", cfg, "public_key"),
            );
            map.insert(
                "product_name".to_string(),
                field("string", "自定义商品名称", "将会体现在支付宝账单中", cfg, "product_name"),
            );
        }
        "EPay" | "Epay" => {
            map.insert(
                "url".to_string(),
                field("string", "支付网关地址", "请填写完整的支付网关地址，包括协议（http或https）", cfg, "url"),
            );
            map.insert("pid".to_string(), field("string", "商户ID", "请填写商户ID", cfg, "pid"));
            map.insert("key".to_string(), field("string", "通信密钥", "请填写通信密钥", cfg, "key"));
            map.insert(
                "type".to_string(),
                field("string", "支付类型", "支付类型，如: alipay, wxpay, qqpay 等，可自定义", cfg, "type"),
            );
        }
        "Stripe" => {
            map.insert(
                "stripe_sk_live".to_string(),
                field("string", "Stripe Secret Key", "Stripe 服务端密钥 (sk_live_...)", cfg, "stripe_sk_live"),
            );
            map.insert(
                "stripe_pk_live".to_string(),
                field("string", "Stripe Publishable Key", "Stripe 前端公钥 (pk_live_...)", cfg, "stripe_pk_live"),
            );
            map.insert(
                "stripe_webhook_key".to_string(),
                field("string", "Webhook Signing Secret", "Stripe Webhook 签名密钥 (whsec_...)", cfg, "stripe_webhook_key"),
            );
            map.insert(
                "currency".to_string(),
                field("string", "结算货币", "例如 cny / usd / hkd", cfg, "currency"),
            );
        }
        "BTCPay" | "Btcpay" => {
            map.insert(
                "btcpay_url".to_string(),
                field("string", "API接口所在网址", "包含最后的斜杠，例如：https://your-btcpay.com/", cfg, "btcpay_url"),
            );
            map.insert(
                "btcpay_storeId".to_string(),
                field("string", "Store ID", "BTCPay商店标识符", cfg, "btcpay_storeId"),
            );
            map.insert(
                "btcpay_api_key".to_string(),
                field("string", "API KEY", "个人设置中的API KEY(非商店设置中的)", cfg, "btcpay_api_key"),
            );
            map.insert(
                "btcpay_webhook_key".to_string(),
                field("string", "WEBHOOK KEY", "Webhook通知密钥", cfg, "btcpay_webhook_key"),
            );
        }
        "Coinbase" => {
            map.insert(
                "coinbase_url".to_string(),
                field("string", "接口地址", "Coinbase Commerce API地址", cfg, "coinbase_url"),
            );
            map.insert(
                "coinbase_api_key".to_string(),
                field("string", "API KEY", "Coinbase Commerce API密钥", cfg, "coinbase_api_key"),
            );
            map.insert(
                "coinbase_webhook_key".to_string(),
                field("string", "WEBHOOK KEY", "Webhook签名验证密钥", cfg, "coinbase_webhook_key"),
            );
        }
        "CoinPayments" => {
            map.insert(
                "coinpayments_merchant_id".to_string(),
                field("string", "Merchant ID", "商户 ID", cfg, "coinpayments_merchant_id"),
            );
            map.insert(
                "coinpayments_ipn_secret".to_string(),
                field("string", "IPN Secret", "通知密钥", cfg, "coinpayments_ipn_secret"),
            );
            map.insert(
                "coinpayments_currency".to_string(),
                field("string", "货币代码", "大写货币代码", cfg, "coinpayments_currency"),
            );
        }
        "MGate" | "Mgate" => {
            map.insert(
                "mgate_url".to_string(),
                field("string", "API地址", "MGate支付网关API地址", cfg, "mgate_url"),
            );
            map.insert(
                "mgate_app_id".to_string(),
                field("string", "APP ID", "MGate应用标识符", cfg, "mgate_app_id"),
            );
            map.insert(
                "mgate_app_secret".to_string(),
                field("string", "App Secret", "MGate应用密钥", cfg, "mgate_app_secret"),
            );
            map.insert(
                "mgate_source_currency".to_string(),
                field("string", "源货币", "默认CNY，源货币类型", cfg, "mgate_source_currency"),
            );
        }
        _ => {
            return Err(AppError::business(400, 400, "支付方式不存在或未启用"));
        }
    }

    Ok(map)
}

pub fn build_plugin_info(
    spec: &BuiltinPluginSpec,
    installed_row: Option<&crate::models::Plugin>,
) -> PluginInfoDto {
    let is_installed = installed_row.is_some();
    let is_enabled = installed_row.is_some_and(|r| r.is_enabled);
    let config = installed_row
        .and_then(|r| r.config.as_ref().map(|j| j.0.clone()))
        .unwrap_or_else(|| (spec.default_config)());

    PluginInfoDto {
        code: spec.code.to_string(),
        name: spec.name.to_string(),
        version: spec.version.to_string(),
        description: spec.description.to_string(),
        author: spec.author.to_string(),
        plugin_type: spec.plugin_type.to_string(),
        is_installed,
        is_enabled,
        is_protected: true,
        can_be_deleted: false,
        config,
        readme: String::new(),
        need_upgrade: false,
    }
}
