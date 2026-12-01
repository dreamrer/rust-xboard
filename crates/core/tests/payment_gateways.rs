use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use chrono::Utc;
use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
use rsa::{Generate, PrivateKey};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use xboard_core::payments::alipay_f2f::AlipayF2fGateway;
use xboard_core::payments::{
    NotifyOutcome, NotifyRequest, PaymentContext, PaymentGatewayRegistry, encode_form_sorted,
    hmac_sha256_hex, hmac_sha512_hex, join_raw_sorted, md5_hex,
};

async fn spawn_mock_http_server<F>(handler: F) -> String
where
    F: Fn(String, String) -> (u16, String) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handler = Arc::new(handler);

    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let h = Arc::clone(&handler);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
                let first_line = head.lines().next().unwrap_or("").to_string();
                let (status, resp_body) = h(first_line, body.to_string());
                let resp = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                    resp_body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            });
        }
    });

    format!("http://{addr}")
}

fn sample_ctx(trade_no: &str, cents: i64) -> PaymentContext {
    PaymentContext {
        trade_no: trade_no.to_string(),
        total_amount: cents,
        user_id: 42,
        notify_url: "https://panel.example.com/api/v1/guest/payment/notify/EPay/uuid-1".to_string(),
        return_url: format!("https://panel.example.com/#/order/{trade_no}"),
        app_name: "XboardRust".to_string(),
        stripe_token: None,
    }
}

#[tokio::test]
async fn registry_resolves_all_7_built_in_gateways_and_aliases() {
    let reg = PaymentGatewayRegistry::with_default_client().unwrap();
    assert_eq!(reg.list_descriptors().len(), 7);

    for name in [
        "EPay",
        "epay",
        "AlipayF2F",
        "alipay_f2f",
        "StripeCheckout",
        "stripe",
        "StripeCredit",
        "BTCPay",
        "btcpay",
        "Coinbase",
        "CoinPayments",
        "MGate",
        "mgate",
    ] {
        assert!(reg.resolve(name).is_some(), "should resolve {name}");
    }
}

#[tokio::test]
async fn epay_pay_and_verify_notify_roundtrip() {
    let reg = PaymentGatewayRegistry::with_default_client().unwrap();
    let gw = reg.resolve("EPay").unwrap();
    let cfg = json!({
        "url": "https://epay.example.com",
        "pid": "10086",
        "key": "epay_secret_key_xyz",
        "type": "alipay"
    });

    let pay = gw.pay(&sample_ctx("ORD-EPAY-01", 1990), &cfg).await.unwrap();
    assert_eq!(pay.pay_type, 1);
    let url = pay.data.as_str().unwrap();
    assert!(url.starts_with("https://epay.example.com/submit.php?"));
    assert!(url.contains("money=19.9"));
    assert!(url.contains("sign_type=MD5"));

    // Valid callback
    let mut params = BTreeMap::from([
        ("pid".to_string(), "10086".to_string()),
        ("trade_no".to_string(), "EPAY_CB_999".to_string()),
        ("out_trade_no".to_string(), "ORD-EPAY-01".to_string()),
        ("type".to_string(), "alipay".to_string()),
        ("name".to_string(), "ORD-EPAY-01".to_string()),
        ("money".to_string(), "19.90".to_string()),
        ("trade_status".to_string(), "TRADE_SUCCESS".to_string()),
    ]);
    let sign = md5_hex(format!("{}epay_secret_key_xyz", join_raw_sorted(&params)).as_bytes());
    params.insert("sign".to_string(), sign);
    params.insert("sign_type".to_string(), "MD5".to_string());

    let outcome = gw
        .verify_notify(
            &NotifyRequest {
                query: params.clone(),
                ..Default::default()
            },
            &cfg,
        )
        .await
        .unwrap();
    match outcome {
        NotifyOutcome::Verified(v) => {
            assert_eq!(v.trade_no, "ORD-EPAY-01");
            assert_eq!(v.callback_no, "EPAY_CB_999");
        }
        other => panic!("unexpected outcome: {other:?}"),
    }

    // Tampered sign must fail
    params.insert("sign".to_string(), "deadbeef".to_string());
    assert!(
        gw.verify_notify(
            &NotifyRequest {
                query: params,
                ..Default::default()
            },
            &cfg,
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn alipay_f2f_rsa2_sign_precreate_and_verify_notify() {
    // Generate real RSA keypair in pure Rust (zero openssl-sys)
    let private_key = PrivateKey::generate();
    let public_key = private_key.to_public_key();
    let priv_pem = private_key.to_pkcs8_pem(LineEnding::LF).unwrap();
    let pub_pem = public_key.to_public_key_pem(LineEnding::LF).unwrap();

    let mock_url = spawn_mock_http_server(|first_line, _body| {
        assert!(first_line.contains("alipay.trade.precreate"));
        assert!(first_line.contains("sign_type=RSA2"));
        (
            200,
            json!({
                "alipay_trade_precreate_response": {
                    "code": "10000",
                    "msg": "Success",
                    "qr_code": "https://qr.alipay.com/bax0123456789"
                }
            })
            .to_string(),
        )
    })
    .await;

    let reg = PaymentGatewayRegistry::with_default_client().unwrap();
    let gw = reg.resolve("AlipayF2F").unwrap();
    let cfg = json!({
        "app_id": "2026000100010001",
        "private_key": priv_pem.as_str(),
        "public_key": pub_pem.as_str(),
        "product_name": "Pro Plan",
        "gateway_url": mock_url,
    });

    let pay = gw.pay(&sample_ctx("ORD-ALI-01", 2500), &cfg).await.unwrap();
    assert_eq!(pay.pay_type, 0);
    assert_eq!(pay.data.as_str().unwrap(), "https://qr.alipay.com/bax0123456789");

    // Sign valid Alipay RSA2 notify callback
    let mut cb_params = BTreeMap::from([
        ("app_id".to_string(), "2026000100010001".to_string()),
        ("out_trade_no".to_string(), "ORD-ALI-01".to_string()),
        ("trade_no".to_string(), "202612012200148888".to_string()),
        ("trade_status".to_string(), "TRADE_SUCCESS".to_string()),
        ("total_amount".to_string(), "25.00".to_string()),
    ]);
    let sign_data = join_raw_sorted(&cb_params);
    let sig = AlipayF2fGateway::sign_rsa(&private_key, "RSA2", &sign_data).unwrap();
    cb_params.insert("sign".to_string(), sig);
    cb_params.insert("sign_type".to_string(), "RSA2".to_string());

    let outcome = gw
        .verify_notify(
            &NotifyRequest {
                form: cb_params.clone(),
                ..Default::default()
            },
            &cfg,
        )
        .await
        .unwrap();
    match outcome {
        NotifyOutcome::Verified(v) => {
            assert_eq!(v.trade_no, "ORD-ALI-01");
            assert_eq!(v.callback_no, "202612012200148888");
        }
        other => panic!("unexpected outcome: {other:?}"),
    }

    // Tampered amount must fail RSA2 verification
    cb_params.insert("total_amount".to_string(), "0.01".to_string());
    assert!(
        gw.verify_notify(
            &NotifyRequest {
                form: cb_params,
                ..Default::default()
            },
            &cfg,
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn stripe_checkout_session_and_webhook_hmac_verification() {
    let mock_base = spawn_mock_http_server(|first_line, body| {
        assert!(first_line.starts_with("POST /v1/checkout/sessions"));
        assert!(body.contains("unit_amount%5D=3990"));
        assert!(body.contains("metadata%5Bout_trade_no%5D=ORD-STR-01"));
        (
            200,
            json!({
                "id": "cs_test_123",
                "url": "https://checkout.stripe.com/c/pay/cs_test_123"
            })
            .to_string(),
        )
    })
    .await;

    let reg = PaymentGatewayRegistry::with_default_client().unwrap();
    let gw = reg.resolve("Stripe").unwrap();
    let cfg = json!({
        "stripe_sk_live": "sk_test_secret",
        "stripe_pk_live": "pk_test_public",
        "stripe_webhook_key": "whsec_test_signing_key",
        "currency": "cny",
        "payment_method_types": "card,alipay",
        "stripe_api_base": mock_base,
    });

    let pay = gw.pay(&sample_ctx("ORD-STR-01", 3990), &cfg).await.unwrap();
    assert_eq!(pay.pay_type, 1);
    assert_eq!(
        pay.data.as_str().unwrap(),
        "https://checkout.stripe.com/c/pay/cs_test_123"
    );

    let event_body = json!({
        "id": "evt_1",
        "type": "checkout.session.completed",
        "data": {
            "object": {
                "id": "cs_test_123",
                "payment_intent": "pi_3ABC",
                "payment_status": "paid",
                "amount_total": 3990,
                "currency": "cny",
                "client_reference_id": "ORD-STR-01",
                "metadata": { "out_trade_no": "ORD-STR-01" }
            }
        }
    })
    .to_string();

    let ts = Utc::now().timestamp();
    let signed = format!("{ts}.{event_body}");
    let v1 = hmac_sha256_hex(b"whsec_test_signing_key", signed.as_bytes()).unwrap();

    let req = NotifyRequest {
        headers: HashMap::from([("stripe-signature".to_string(), format!("t={ts},v1={v1}"))]),
        raw_body: event_body.as_bytes().to_vec(),
        ..Default::default()
    };
    match gw.verify_notify(&req, &cfg).await.unwrap() {
        NotifyOutcome::Verified(v) => {
            assert_eq!(v.trade_no, "ORD-STR-01");
            assert_eq!(v.callback_no, "pi_3ABC");
        }
        other => panic!("unexpected: {other:?}"),
    }

    // Expired timestamp replay (>300s old) must be rejected
    let stale_ts = ts - 600;
    let stale_v1 = hmac_sha256_hex(
        b"whsec_test_signing_key",
        format!("{stale_ts}.{event_body}").as_bytes(),
    )
    .unwrap();
    let stale_req = NotifyRequest {
        headers: HashMap::from([(
            "stripe-signature".to_string(),
            format!("t={stale_ts},v1={stale_v1}"),
        )]),
        raw_body: event_body.into_bytes(),
        ..Default::default()
    };
    assert!(gw.verify_notify(&stale_req, &cfg).await.is_err());
}

#[tokio::test]
async fn btcpay_coinbase_coinpayments_and_mgate_roundtrip() {
    // 1. BTCPay mock server (handles both POST invoice creation and GET invoice lookup)
    let btcpay_base = spawn_mock_http_server(|first_line, _body| {
        if first_line.starts_with("POST /api/v1/stores/store-1/invoices") {
            (
                200,
                json!({"id": "inv_btc_1", "checkoutLink": "https://btc.example.com/i/inv_btc_1"})
                    .to_string(),
            )
        } else {
            (
                200,
                json!({
                    "id": "inv_btc_1",
                    "status": "Settled",
                    "amount": "50.00",
                    "currency": "CNY",
                    "metadata": {"orderId": "ORD-BTC-01"}
                })
                .to_string(),
            )
        }
    })
    .await;

    let reg = PaymentGatewayRegistry::with_default_client().unwrap();
    let btc_gw = reg.resolve("BTCPay").unwrap();
    let btc_cfg = json!({
        "btcpay_url": format!("{btcpay_base}/"),
        "btcpay_storeId": "store-1",
        "btcpay_api_key": "btc_api_key",
        "btcpay_webhook_key": "btc_wh_secret"
    });
    let btc_pay = btc_gw.pay(&sample_ctx("ORD-BTC-01", 5000), &btc_cfg).await.unwrap();
    assert_eq!(btc_pay.data.as_str().unwrap(), "https://btc.example.com/i/inv_btc_1");

    let btc_body = json!({"invoiceId": "inv_btc_1", "type": "InvoiceSettled"}).to_string();
    let btc_sig = format!(
        "sha256={}",
        hmac_sha256_hex(b"btc_wh_secret", btc_body.as_bytes()).unwrap()
    );
    let btc_verify = btc_gw
        .verify_notify(
            &NotifyRequest {
                headers: HashMap::from([("btcpay-sig".to_string(), btc_sig)]),
                raw_body: btc_body.into_bytes(),
                ..Default::default()
            },
            &btc_cfg,
        )
        .await
        .unwrap();
    assert!(matches!(
        btc_verify,
        NotifyOutcome::Verified(ref v) if v.trade_no == "ORD-BTC-01" && v.callback_no == "inv_btc_1"
    ));

    // 2. Coinbase mock server
    let cb_base = spawn_mock_http_server(|_line, _body| {
        (
            200,
            json!({"data": {"hosted_url": "https://commerce.coinbase.com/charges/CB123"}})
                .to_string(),
        )
    })
    .await;
    let cb_gw = reg.resolve("Coinbase").unwrap();
    let cb_cfg = json!({
        "coinbase_url": format!("{cb_base}/charges"),
        "coinbase_api_key": "cb_key",
        "coinbase_webhook_key": "cb_wh_secret"
    });
    let cb_pay = cb_gw.pay(&sample_ctx("ORD-CB-01", 4200), &cb_cfg).await.unwrap();
    assert_eq!(
        cb_pay.data.as_str().unwrap(),
        "https://commerce.coinbase.com/charges/CB123"
    );
    let cb_body = json!({
        "event": {
            "id": "evt_cb_99",
            "type": "charge:confirmed",
            "data": {
                "pricing": {"local": {"amount": "42.00", "currency": "CNY"}},
                "metadata": {"outTradeNo": "ORD-CB-01"}
            }
        }
    })
    .to_string();
    let cb_sig = hmac_sha256_hex(b"cb_wh_secret", cb_body.as_bytes()).unwrap();
    let cb_verify = cb_gw
        .verify_notify(
            &NotifyRequest {
                headers: HashMap::from([("x-cc-webhook-signature".to_string(), cb_sig)]),
                raw_body: cb_body.into_bytes(),
                ..Default::default()
            },
            &cb_cfg,
        )
        .await
        .unwrap();
    assert!(matches!(
        cb_verify,
        NotifyOutcome::Verified(ref v) if v.trade_no == "ORD-CB-01" && v.callback_no == "evt_cb_99"
    ));

    // 3. CoinPayments HMAC-SHA512 IPN
    let cp_gw = reg.resolve("CoinPayments").unwrap();
    let cp_cfg = json!({
        "coinpayments_merchant_id": "MERCHANT_007",
        "coinpayments_ipn_secret": "ipn_secret_512",
        "coinpayments_currency": "USD"
    });
    let cp_pay = cp_gw.pay(&sample_ctx("ORD-CP-01", 1500), &cp_cfg).await.unwrap();
    assert!(cp_pay.data.as_str().unwrap().contains("coinpayments.net"));

    let cp_params = BTreeMap::from([
        ("amount1".to_string(), "15.00".to_string()),
        ("currency1".to_string(), "USD".to_string()),
        ("item_number".to_string(), "ORD-CP-01".to_string()),
        ("merchant".to_string(), "MERCHANT_007".to_string()),
        ("status".to_string(), "100".to_string()),
        ("txn_id".to_string(), "TXN_CP_777".to_string()),
    ]);
    let cp_encoded = encode_form_sorted(&cp_params);
    let cp_hmac = hmac_sha512_hex(b"ipn_secret_512", cp_encoded.as_bytes()).unwrap();
    let cp_verify = cp_gw
        .verify_notify(
            &NotifyRequest {
                headers: HashMap::from([("hmac".to_string(), cp_hmac)]),
                form: cp_params,
                raw_body: cp_encoded.into_bytes(),
                ..Default::default()
            },
            &cp_cfg,
        )
        .await
        .unwrap();
    assert!(matches!(
        cp_verify,
        NotifyOutcome::Verified(ref v)
            if v.trade_no == "ORD-CP-01"
            && v.callback_no == "TXN_CP_777"
            && v.custom_result.as_deref() == Some("IPN OK")
    ));

    // 4. MGate mock server + MD5 verify
    let mg_base = spawn_mock_http_server(|first_line, body| {
        assert!(first_line.starts_with("POST /v1/gateway/fetch"));
        assert!(body.contains("sign="));
        (
            200,
            json!({"data": {"trade_no": "MG_888", "pay_url": "https://mgate.example.com/pay/MG_888"}})
                .to_string(),
        )
    })
    .await;
    let mg_gw = reg.resolve("MGate").unwrap();
    let mg_cfg = json!({
        "mgate_url": mg_base,
        "mgate_app_id": "app_mg_1",
        "mgate_app_secret": "mg_secret_abc",
        "mgate_source_currency": "CNY"
    });
    let mg_pay = mg_gw.pay(&sample_ctx("ORD-MG-01", 2990), &mg_cfg).await.unwrap();
    assert_eq!(
        mg_pay.data.as_str().unwrap(),
        "https://mgate.example.com/pay/MG_888"
    );

    let mut mg_cb = BTreeMap::from([
        ("out_trade_no".to_string(), "ORD-MG-01".to_string()),
        ("trade_no".to_string(), "MG_888".to_string()),
        ("total_amount".to_string(), "2990".to_string()),
    ]);
    let mg_sign = md5_hex(format!("{}mg_secret_abc", encode_form_sorted(&mg_cb)).as_bytes());
    mg_cb.insert("sign".to_string(), mg_sign);
    let mg_verify = mg_gw
        .verify_notify(
            &NotifyRequest {
                form: mg_cb,
                ..Default::default()
            },
            &mg_cfg,
        )
        .await
        .unwrap();
    assert!(matches!(
        mg_verify,
        NotifyOutcome::Verified(ref v) if v.trade_no == "ORD-MG-01" && v.callback_no == "MG_888"
    ));

    // Confirm form rendering populates saved config values cleanly
    let form = reg.render_form("MGate", &mg_cfg).unwrap();
    assert_eq!(
        form.get("mgate_app_id").and_then(|f| f.value.as_ref()),
        Some(&Value::String("app_mg_1".to_string()))
    );
}

#[tokio::test]
async fn security_audit_coinbase_btcpay_and_alipay_rsa_regressions() {
    let reg = PaymentGatewayRegistry::with_default_client().unwrap();

    // C3: Coinbase MUST ignore non-terminal charge:created / charge:pending events
    let cb_gw = reg.resolve("Coinbase").unwrap();
    let cb_cfg = json!({
        "coinbase_url": "https://api.commerce.coinbase.com/charges",
        "coinbase_api_key": "cb_api_key_abc",
        "coinbase_webhook_key": "cb_webhook_secret_xyz"
    });
    for non_terminal in ["charge:created", "charge:pending"] {
        let raw = json!({
            "event": {
                "id": "evt_non_term",
                "type": non_terminal,
                "data": {
                    "metadata": { "out_trade_no": "ORD-CB-SEC-1" },
                    "pricing": { "local": { "amount": "20.00", "currency": "USD" } }
                }
            }
        })
        .to_string()
        .into_bytes();
        let sig = hmac_sha256_hex(b"cb_webhook_secret_xyz", &raw).unwrap();
        let out = cb_gw
            .verify_notify(
                &NotifyRequest {
                    headers: HashMap::from([("x-cc-webhook-signature".to_string(), sig)]),
                    raw_body: raw,
                    ..Default::default()
                },
                &cb_cfg,
            )
            .await
            .unwrap();
        assert!(
            matches!(out, NotifyOutcome::Ignored { .. }),
            "Coinbase event {non_terminal} must never open an order"
        );
    }

    // C4: BTCPay MUST ignore non-settled webhook types and reject non-Settled invoice API status
    let btcpay_processing_base = spawn_mock_http_server(|_first_line, _body| {
        (
            200,
            json!({
                "id": "inv_proc_1",
                "status": "Processing",
                "amount": "20.00",
                "currency": "USD",
                "metadata": {"orderId": "ORD-BTC-SEC-1"}
            })
            .to_string(),
        )
    })
    .await;
    let btc_gw = reg.resolve("BTCPay").unwrap();
    let btc_cfg = json!({
        "btcpay_url": format!("{btcpay_processing_base}/"),
        "btcpay_storeId": "store_123",
        "btcpay_api_key": "btc_key_abc",
        "btcpay_webhook_key": "btc_wh_secret"
    });

    // Webhook type InvoiceCreated -> Ignored without opening order
    let created_body = json!({"type": "InvoiceCreated", "invoiceId": "inv_proc_1"})
        .to_string()
        .into_bytes();
    let created_sig = format!(
        "sha256={}",
        hmac_sha256_hex(b"btc_wh_secret", &created_body).unwrap()
    );
    let created_out = btc_gw
        .verify_notify(
            &NotifyRequest {
                headers: HashMap::from([("btcpay-sig".to_string(), created_sig)]),
                raw_body: created_body,
                ..Default::default()
            },
            &btc_cfg,
        )
        .await
        .unwrap();
    assert!(matches!(created_out, NotifyOutcome::Ignored { .. }));

    // Webhook type InvoiceSettled when API says status="Processing" -> Error (rejected)
    let settled_body = json!({"type": "InvoiceSettled", "invoiceId": "inv_proc_1"})
        .to_string()
        .into_bytes();
    let settled_sig = format!(
        "sha256={}",
        hmac_sha256_hex(b"btc_wh_secret", &settled_body).unwrap()
    );
    let settled_err = btc_gw
        .verify_notify(
            &NotifyRequest {
                headers: HashMap::from([("btcpay-sig".to_string(), settled_sig)]),
                raw_body: settled_body,
                ..Default::default()
            },
            &btc_cfg,
        )
        .await;
    assert!(
        settled_err.is_err(),
        "BTCPay invoice in Processing status must be rejected"
    );

    // H7: Alipay SHA-1 RSA must be rejected in sign_rsa, verify_rsa, and verify_notify
    let priv_key = PrivateKey::generate();
    let pub_key = priv_key.to_public_key();
    assert!(
        AlipayF2fGateway::sign_rsa(&priv_key, "RSA", "out_trade_no=1").is_err(),
        "SHA-1 RSA signing must be forbidden"
    );
    let valid_rsa2_sig = AlipayF2fGateway::sign_rsa(&priv_key, "RSA2", "out_trade_no=1").unwrap();
    assert!(
        !AlipayF2fGateway::verify_rsa(&pub_key, "RSA", "out_trade_no=1", &valid_rsa2_sig),
        "SHA-1 RSA verification must be forbidden"
    );

    let priv_pem = priv_key.to_pkcs8_pem(LineEnding::LF).unwrap();
    let pub_pem = pub_key.to_public_key_pem(LineEnding::LF).unwrap();
    let ali_gw = reg.resolve("AlipayF2F").unwrap();
    let ali_cfg = json!({
        "app_id": "202600001",
        "private_key": priv_pem.as_str(),
        "public_key": pub_pem.as_str()
    });
    let mut ali_form = BTreeMap::from([
        ("app_id".to_string(), "202600001".to_string()),
        ("out_trade_no".to_string(), "ORD-ALI-SEC-1".to_string()),
        ("trade_no".to_string(), "ALI_CB_SEC_1".to_string()),
        ("trade_status".to_string(), "TRADE_SUCCESS".to_string()),
        ("total_amount".to_string(), "19.90".to_string()),
    ]);
    let ali_sig =
        AlipayF2fGateway::sign_rsa(&priv_key, "RSA2", &join_raw_sorted(&ali_form)).unwrap();
    ali_form.insert("sign".to_string(), ali_sig);
    ali_form.insert("sign_type".to_string(), "RSA".to_string()); // Downgrade attack!

    assert!(
        ali_gw
            .verify_notify(
                &NotifyRequest {
                    form: ali_form,
                    ..Default::default()
                },
                &ali_cfg,
            )
            .await
            .is_err(),
        "Alipay downgrade sign_type=RSA must be rejected"
    );
}
