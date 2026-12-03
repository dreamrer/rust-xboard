use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Json;
use uuid::Uuid;
use xboard_core::error::AppResult;
use xboard_core::models::{Order, Payment};
use xboard_core::payments::{NotifyRequest, PaymentGatewayRegistry, join_raw_sorted, md5_hex};
use xboard_core::redis_pool::RuntimeRedisCache;
use xboard_core::services::admin::dto::{
    AdminTicketDetailDto, AdminTicketMessageDto, AdminUserDto,
};
use xboard_core::services::admin::pg_store::PgRedisAdminStore;
use xboard_core::services::admin::store::AdminStore;
use xboard_core::services::admin_ops::{
    AdminOpsStore, COMMISSION_STATUS_INVALID, COMMISSION_STATUS_ISSUING, COMMISSION_STATUS_PENDING,
    COMMISSION_STATUS_VALID, PgRedisAdminOpsStore, validate_admin_commission_transition,
};
use xboard_core::services::gift_card::{GiftCardStore, PgGiftCardStore};
use xboard_core::services::order::{
    CheckoutPrepareResult, OrderPolicyConfig, OrderStore, PaidOutcome, PgOrderStore,
};
use xboard_core::services::payment::{PaymentNotifyOutcome, PaymentService, PaymentStore};
use xboard_core::settings::{SettingService, SettingStore};

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

fn sample_order(status: i16, commission_status: i16, commission_balance: i64) -> Order {
    let now = Utc::now();
    Order {
        id: 101,
        invite_user_id: Some(7),
        user_id: 2,
        plan_id: 1,
        coupon_id: None,
        payment_id: Some(1),
        order_type: Order::TYPE_NEW_PURCHASE,
        period: "month_price".to_string(),
        trade_no: "ORD-COMM-001".to_string(),
        callback_no: Some("CB-001".to_string()),
        manual_paid: false,
        total_amount: 1000,
        handling_amount: None,
        discount_amount: None,
        surplus_amount: None,
        surplus_credit: None,
        balance_amount: None,
        surplus_order_ids: None,
        status,
        commission_status,
        commission_balance,
        actual_commission_balance: None,
        paid_at: Some(now),
        created_at: now,
        updated_at: now,
    }
}

#[test]
fn p1_commission_state_machine_blocks_duplicate_approval_and_uncompleted_orders() {
    // 1. Non-completed orders cannot be approved (0 -> 1)
    let pending_order = sample_order(Order::STATUS_PENDING, COMMISSION_STATUS_PENDING, 100);
    assert!(
        validate_admin_commission_transition(&pending_order, COMMISSION_STATUS_ISSUING, false)
            .is_err()
    );
    let cancelled_order = sample_order(Order::STATUS_CANCELLED, COMMISSION_STATUS_PENDING, 100);
    assert!(
        validate_admin_commission_transition(&cancelled_order, COMMISSION_STATUS_ISSUING, false)
            .is_err()
    );

    // 2. Completed order without inviter or positive commission cannot be approved
    let mut no_inviter = sample_order(Order::STATUS_COMPLETED, COMMISSION_STATUS_PENDING, 100);
    no_inviter.invite_user_id = None;
    assert!(
        validate_admin_commission_transition(&no_inviter, COMMISSION_STATUS_ISSUING, false)
            .is_err()
    );
    let zero_comm = sample_order(Order::STATUS_COMPLETED, COMMISSION_STATUS_PENDING, 0);
    assert!(
        validate_admin_commission_transition(&zero_comm, COMMISSION_STATUS_ISSUING, false).is_err()
    );

    // 3. Valid completed order transitions 0 -> 1
    let completed = sample_order(Order::STATUS_COMPLETED, COMMISSION_STATUS_PENDING, 100);
    assert!(
        validate_admin_commission_transition(&completed, COMMISSION_STATUS_ISSUING, false).is_ok()
    );
    // Rejecting pending/issuing is allowed (0 -> 3, 1 -> 3)
    assert!(
        validate_admin_commission_transition(&completed, COMMISSION_STATUS_INVALID, false).is_ok()
    );
    let issuing = sample_order(Order::STATUS_COMPLETED, COMMISSION_STATUS_ISSUING, 100);
    assert!(
        validate_admin_commission_transition(&issuing, COMMISSION_STATUS_INVALID, false).is_ok()
    );
    // Duplicate approval 1 -> 1 is blocked
    assert!(
        validate_admin_commission_transition(&issuing, COMMISSION_STATUS_ISSUING, false).is_err()
    );

    // 4. Direct admin set to VALID (2) or out-of-range status is forbidden
    assert!(
        validate_admin_commission_transition(&completed, COMMISSION_STATUS_VALID, false).is_err()
    );
    assert!(validate_admin_commission_transition(&completed, 99, false).is_err());

    // 5. Once settled (status=2, existing commission log, or actual_commission_balance > 0),
    //    reverting back to 1 (replaying approve) or any other state is strictly rejected.
    let settled = sample_order(Order::STATUS_COMPLETED, COMMISSION_STATUS_VALID, 100);
    assert!(
        validate_admin_commission_transition(&settled, COMMISSION_STATUS_ISSUING, false).is_err()
    );
    assert!(
        validate_admin_commission_transition(&settled, COMMISSION_STATUS_PENDING, false).is_err()
    );
    assert!(
        validate_admin_commission_transition(&settled, COMMISSION_STATUS_INVALID, false).is_err()
    );

    // Even if status column were still 0, an existing ledger row or actual_commission_balance blocks re-approval
    assert!(
        validate_admin_commission_transition(&completed, COMMISSION_STATUS_ISSUING, true).is_err()
    );
    let mut already_paid_amt = completed.clone();
    already_paid_amt.actual_commission_balance = Some(100);
    assert!(
        validate_admin_commission_transition(&already_paid_amt, COMMISSION_STATUS_ISSUING, false)
            .is_err()
    );
}

#[derive(Clone)]
struct SinglePaymentStore {
    payment: Payment,
}

impl SettingStore for SinglePaymentStore {
    fn load_from_cache(&self) -> BoxFuture<'_, AppResult<Option<HashMap<String, String>>>> {
        Box::pin(async { Ok(None) })
    }
    fn save_to_cache(&self, _raw: &HashMap<String, String>) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async { Ok(()) })
    }
    fn invalidate_cache(&self) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async { Ok(()) })
    }
    fn load_all_from_db(&self) -> BoxFuture<'_, AppResult<HashMap<String, Option<String>>>> {
        Box::pin(async { Ok(HashMap::new()) })
    }
    fn upsert_entries(&self, _entries: &[(String, Option<String>)]) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async { Ok(()) })
    }
    fn delete_entry(&self, _name: &str) -> BoxFuture<'_, AppResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

impl PaymentStore for SinglePaymentStore {
    fn list_enabled_payments(&self) -> BoxFuture<'_, AppResult<Vec<Payment>>> {
        let out = if self.payment.enable {
            vec![self.payment.clone()]
        } else {
            Vec::new()
        };
        Box::pin(async move { Ok(out) })
    }
    fn find_payment_by_id(&self, id: i64) -> BoxFuture<'_, AppResult<Option<Payment>>> {
        let out = (self.payment.id == id).then(|| self.payment.clone());
        Box::pin(async move { Ok(out) })
    }
    fn find_payment_by_uuid(&self, uuid: &str) -> BoxFuture<'_, AppResult<Option<Payment>>> {
        let out = (self.payment.uuid == uuid).then(|| self.payment.clone());
        Box::pin(async move { Ok(out) })
    }
}

#[tokio::test]
async fn p1_disabled_payment_channel_blocks_new_checkout_but_verifies_inflight_callbacks() {
    let now = Utc::now();
    let disabled_epay = Payment {
        id: 11,
        uuid: "epay-disabled-01".to_string(),
        payment: "EPay".to_string(),
        name: "Disabled EPay".to_string(),
        icon: None,
        config: Json(json!({
            "url": "https://epay.example.com",
            "pid": "1001",
            "key": "secret_epay_key"
        })),
        notify_domain: None,
        handling_fee_fixed: None,
        handling_fee_percent_bps: None,
        enable: false,
        sort: Some(1),
        created_at: now,
        updated_at: now,
    };

    let store = Arc::new(SinglePaymentStore {
        payment: disabled_epay,
    });
    let settings = SettingService::with_store(store.clone(), std::time::Duration::from_secs(60));
    let svc = PaymentService::new(
        settings,
        PaymentGatewayRegistry::with_default_client().unwrap(),
        store,
    );

    // 1. Disabled channel is hidden from checkout list and rejected for new checkouts
    assert!(svc.list_enabled_methods().await.unwrap().is_empty());
    assert!(svc.require_enabled_payment(11).await.is_err());

    // 2. Validly signed in-flight callback on disabled channel MUST still verify!
    let mut query = BTreeMap::new();
    query.insert("money".to_string(), "10.00".to_string());
    query.insert("out_trade_no".to_string(), "ORD-INFLIGHT-1".to_string());
    query.insert("pid".to_string(), "1001".to_string());
    query.insert("trade_no".to_string(), "EPAY-CB-888".to_string());
    query.insert("trade_status".to_string(), "TRADE_SUCCESS".to_string());
    let sign = md5_hex(format!("{}secret_epay_key", join_raw_sorted(&query)).as_bytes());
    query.insert("sign".to_string(), sign);
    query.insert("sign_type".to_string(), "MD5".to_string());

    let req = NotifyRequest {
        headers: HashMap::new(),
        query,
        form: BTreeMap::new(),
        raw_body: Vec::new(),
    };
    let outcome = svc
        .verify_notify("EPay", "epay-disabled-01", &req)
        .await
        .expect("disabled channel must still verify signed in-flight callback");
    match outcome {
        PaymentNotifyOutcome::Verified { payment_id, notify } => {
            assert_eq!(payment_id, 11);
            assert_eq!(notify.trade_no, "ORD-INFLIGHT-1");
            assert_eq!(notify.callback_no, "EPAY-CB-888");
            assert_eq!(notify.paid_amount_cents, 1000);
        }
        other => panic!("expected Verified outcome, got {other:?}"),
    }

    // 3. Driver spoofing is still rejected even when disabled
    assert!(
        svc.verify_notify("StripeCheckout", "epay-disabled-01", &req)
            .await
            .is_err()
    );
}

#[test]
fn p1_admin_ticket_detail_dto_serializes_flat_top_level_fields_consumed_by_frontend() {
    let now = Utc::now();
    let user_dto = AdminUserDto {
        id: 2,
        invite_user_id: None,
        invite_user: None,
        telegram_id: None,
        email: "member@example.com".to_string(),
        balance: 12.5,
        balance_cents: 1250,
        discount: None,
        commission_type: 0,
        commission_rate: None,
        commission_balance: 0.0,
        commission_balance_cents: 0,
        t: None,
        u: 0,
        d: 0,
        total_used: 0,
        transfer_enable: 1024,
        banned: false,
        is_admin: false,
        is_staff: false,
        last_login_at: None,
        last_login_ip: None,
        uuid: Uuid::new_v4(),
        group_id: Some(1),
        group: None,
        plan_id: Some(1),
        plan: None,
        speed_limit: None,
        device_limit: None,
        online_count: 0,
        last_online_at: None,
        remind_expire: true,
        remind_traffic: true,
        token: "0123456789abcdef0123456789abcdef".to_string(),
        subscribe_url: "https://panel.example.com/s/0123456789abcdef0123456789abcdef".to_string(),
        expired_at: None,
        next_reset_at: None,
        remarks: None,
        created_at: now,
        updated_at: now,
    };

    let dto = AdminTicketDetailDto {
        id: 42,
        user_id: 2,
        subject: "Node connectivity issue".to_string(),
        level: 2,
        status: 0,
        reply_status: 0,
        last_reply_user_id: Some(2),
        user: Some(user_dto),
        created_at: now,
        updated_at: now,
        messages: vec![
            AdminTicketMessageDto {
                id: 1001,
                user_id: 2,
                ticket_id: 42,
                message: "Cannot connect to Tokyo node".to_string(),
                is_me: true,
                is_admin: false,
                created_at: now,
                updated_at: now,
            },
            AdminTicketMessageDto {
                id: 1002,
                user_id: 1,
                ticket_id: 42,
                message: "Checking node health now".to_string(),
                is_me: false,
                is_admin: true,
                created_at: now,
                updated_at: now,
            },
        ],
    };

    let val: Value = serde_json::to_value(&dto).expect("serialize AdminTicketDetailDto");
    assert!(
        val.get("ticket").is_none(),
        "ticket detail must serialize flat top-level fields, not nested under `ticket`"
    );
    assert_eq!(val["id"], 42);
    assert_eq!(val["user_id"], 2);
    assert_eq!(val["subject"], "Node connectivity issue");
    assert_eq!(val["status"], 0);
    assert_eq!(val["user"]["email"], "member@example.com");
    assert_eq!(val["messages"].as_array().unwrap().len(), 2);
    assert_eq!(val["messages"][0]["is_me"], true);
    assert_eq!(val["messages"][0]["is_admin"], false);
    assert_eq!(val["messages"][1]["is_me"], false);
    assert_eq!(val["messages"][1]["is_admin"], true);
}

#[test]
fn p1_migration_000007_declares_all_required_tables_indexes_and_restrict_fks() {
    let m7 = include_str!("../../../migrations/20261201000007_p1_financial_and_integrity_fixes.sql");
    assert!(m7.contains("uq_v2_commission_log_trade_inviter"));
    assert!(m7.contains("CREATE TABLE IF NOT EXISTS v2_payment_reconciliation"));
    assert!(m7.contains("uq_v2_payment_reconciliation_dedup"));
    assert!(m7.contains("CREATE TABLE IF NOT EXISTS v2_order_payment_attempt"));
    assert!(m7.contains("fk_v2_order_payment_id_restrict"));
    assert!(m7.contains("fk_v2_gift_card_usage_code_id_restrict"));
    assert!(m7.contains("fk_v2_gift_card_usage_template_id_restrict"));
    assert!(m7.contains("fk_v2_gift_card_code_template_id_restrict"));
}

// =============================================================================
// Live PostgreSQL Regressions (executed when TEST_DATABASE_URL or DATABASE_URL is set)
// =============================================================================

async fn connect_pg_schema(schema_name: &str) -> Option<sqlx::PgPool> {
    let url = std::env::var("TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .ok()?;
    let admin = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .expect("connect postgres");
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP SCHEMA IF EXISTS {schema_name} CASCADE; CREATE SCHEMA {schema_name};"
    )))
    .execute(&admin)
    .await
    .expect("recreate schema");
    admin.close().await;

    let s = schema_name.to_string();
    let pool = PgPoolOptions::new()
        .max_connections(6)
        .after_connect(move |conn, _meta| {
            let schema = s.clone();
            Box::pin(async move {
                sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
                    "SET search_path TO {schema}, public;"
                )))
                .execute(conn)
                .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .expect("connect isolated pool");

    for sql in [
        include_str!("../../../migrations/20261201000001_init_schema.sql"),
        include_str!("../../../migrations/20261201000002_security_and_constraints.sql"),
        include_str!("../../../migrations/20261201000003_postgres_only_runtime.sql"),
        include_str!("../../../migrations/20261201000004_hardening_and_indexes.sql"),
        include_str!("../../../migrations/20261201000005_perf_and_multinode.sql"),
        include_str!("../../../migrations/20261201000007_p1_financial_and_integrity_fixes.sql"),
        include_str!("../../../migrations/20261201000008_manual_paid_flag.sql"),
    ] {
        sqlx::raw_sql(sql)
            .execute(&pool)
            .await
            .expect("apply migration");
    }

    Some(pool)
}

#[tokio::test]
async fn pg_p1_all_four_database_integrity_scenarios() {
    let Some(pool) = connect_pg_schema("test_p1_financial_integrity").await else {
        return;
    };

    let now: DateTime<Utc> = Utc::now();
    let group_id: i64 =
        sqlx::query_scalar("INSERT INTO v2_server_group (name) VALUES ('default') RETURNING id")
            .fetch_one(&pool)
            .await
            .unwrap();
    let plan_id: i64 = sqlx::query_scalar(
        "INSERT INTO v2_plan (group_id, transfer_enable, name, prices) VALUES ($1, 100, 'Pro', '{\"monthly\":1000}'::jsonb) RETURNING id",
    )
    .bind(group_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let inviter_id: i64 = sqlx::query_scalar(
        "INSERT INTO v2_user (email, password, token, uuid) VALUES ('inviter@example.com', 'h', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', '11111111-1111-4111-8111-111111111111') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let buyer_id: i64 = sqlx::query_scalar(
        "INSERT INTO v2_user (email, password, token, uuid, invite_user_id) VALUES ('buyer@example.com', 'h', 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', '22222222-2222-4222-8222-222222222222', $1) RETURNING id",
    )
    .bind(inviter_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let redis = RuntimeRedisCache::disabled();
    let admin_store = PgRedisAdminStore::new(pool.clone(), redis);
    let ops_store = Arc::new(PgRedisAdminOpsStore::new(pool.clone()));
    let order_store = PgOrderStore::new(pool.clone());
    let gift_store = PgGiftCardStore::new(pool.clone());

    // -------------------------------------------------------------------------
    // Scenario 1: Duplicate commission approval + independent payout idempotency
    // -------------------------------------------------------------------------
    let comm_order_id: i64 = sqlx::query_scalar(
        r#"
        INSERT INTO v2_order (
            invite_user_id, user_id, plan_id, "type", period, trade_no,
            total_amount, status, commission_status, commission_balance
        )
        VALUES ($1, $2, $3, 1, 'monthly', 'PG-COMM-1', 1000, 3, 0, 100)
        RETURNING id
        "#,
    )
    .bind(inviter_id)
    .bind(buyer_id)
    .bind(plan_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    // First approve (0 -> 1) succeeds
    assert!(
        admin_store
            .update_order_commission_status("PG-COMM-1", COMMISSION_STATUS_ISSUING)
            .await
            .unwrap()
    );
    // Settle once -> 100 cents paid
    let paid1 = ops_store
        .settle_single_order_commission_tx(
            comm_order_id,
            &[xboard_core::services::admin_ops::CommissionPayoutEntry {
                inviter_id,
                amount_cents: 100,
            }],
            false,
        )
        .await
        .unwrap();
    assert_eq!(paid1, 100);

    // Replaying exact same approve request (2 -> 1) MUST fail
    assert!(
        admin_store
            .update_order_commission_status("PG-COMM-1", COMMISSION_STATUS_ISSUING)
            .await
            .is_err()
    );

    // Even if DB status were manually tampered back to 1, independent idempotency pays 0!
    sqlx::query("UPDATE v2_order SET commission_status = 1 WHERE id = $1")
        .bind(comm_order_id)
        .execute(&pool)
        .await
        .unwrap();
    let paid2 = ops_store
        .settle_single_order_commission_tx(
            comm_order_id,
            &[xboard_core::services::admin_ops::CommissionPayoutEntry {
                inviter_id,
                amount_cents: 100,
            }],
            false,
        )
        .await
        .unwrap();
    assert_eq!(paid2, 0);

    let inviter_comm: i64 =
        sqlx::query_scalar("SELECT commission_balance FROM v2_user WHERE id = $1")
            .bind(inviter_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let log_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*)::bigint FROM v2_commission_log WHERE trade_no = 'PG-COMM-1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(inviter_comm, 100);
    assert_eq!(log_count, 1);

    // -------------------------------------------------------------------------
    // Scenario 2 & 3: Re-checkout channel snapshot, cancelled late payment, FK restrict on drop_payment
    // -------------------------------------------------------------------------
    let pay_a: Payment = sqlx::query_as(
        "INSERT INTO v2_payment (uuid, payment, name, config, enable) VALUES ('pay-a-01', 'EPay', 'EPay A', '{}'::jsonb, TRUE) RETURNING *",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let pay_b: Payment = sqlx::query_as(
        "INSERT INTO v2_payment (uuid, payment, name, config, handling_fee_fixed, enable) VALUES ('pay-b-02', 'EPay', 'EPay B', '{}'::jsonb, 50, TRUE) RETURNING *",
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    // Order 1: checkout on A (1000), switch to B (1050), then settle via A's original 1000 snapshot!
    sqlx::query(
        r#"
        INSERT INTO v2_order (user_id, plan_id, "type", period, trade_no, total_amount, status)
        VALUES ($1, $2, 1, 'monthly', 'PG-SWITCH-1', 1000, 0)
        "#,
    )
    .bind(buyer_id)
    .bind(plan_id)
    .execute(&pool)
    .await
    .unwrap();

    assert!(matches!(
        order_store
            .prepare_checkout_tx(buyer_id, "PG-SWITCH-1".into(), Some(pay_a.clone()))
            .await
            .unwrap(),
        CheckoutPrepareResult::RequiresGateway {
            payable_total_amount: 1000,
            ..
        }
    ));
    assert!(matches!(
        order_store
            .prepare_checkout_tx(buyer_id, "PG-SWITCH-1".into(), Some(pay_b.clone()))
            .await
            .unwrap(),
        CheckoutPrepareResult::RequiresGateway {
            payable_total_amount: 1050,
            ..
        }
    ));

    let settled = order_store
        .mark_paid_and_open_tx(
            "PG-SWITCH-1".into(),
            "CB-SWITCH-A".into(),
            Some(1000),
            Some(pay_a.id),
            OrderPolicyConfig::default(),
            now,
        )
        .await
        .unwrap();
    assert!(matches!(settled, PaidOutcome::Opened { .. }));

    // Deleting referenced payment channel A MUST be rejected (app guard + FK RESTRICT)
    assert!(admin_store.drop_payment(pay_a.id).await.is_err());

    // Order 2: checkout on A, cancel order, then late verified payment arrives -> LatePaymentRecorded
    sqlx::query(
        r#"
        INSERT INTO v2_order (user_id, plan_id, "type", period, trade_no, total_amount, status)
        VALUES ($1, $2, 1, 'monthly', 'PG-LATE-1', 1000, 0)
        "#,
    )
    .bind(buyer_id)
    .bind(plan_id)
    .execute(&pool)
    .await
    .unwrap();
    order_store
        .prepare_checkout_tx(buyer_id, "PG-LATE-1".into(), Some(pay_a.clone()))
        .await
        .unwrap();
    assert!(
        order_store
            .cancel_order_tx("PG-LATE-1".into(), Some(buyer_id))
            .await
            .unwrap()
    );

    let late = order_store
        .mark_paid_and_open_tx(
            "PG-LATE-1".into(),
            "CB-LATE-A".into(),
            Some(1000),
            Some(pay_a.id),
            OrderPolicyConfig::default(),
            now,
        )
        .await
        .unwrap();
    assert!(matches!(
        late,
        PaidOutcome::LatePaymentRecorded {
            paid_amount_cents: 1000,
            ..
        }
    ));
    let recon_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM v2_payment_reconciliation WHERE trade_no = 'PG-LATE-1' AND status = 'pending_refund'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(recon_count, 1);

    // -------------------------------------------------------------------------
    // Scenario 4: Gift card concurrent redemption vs delete_gift_code preserves usage ledger
    // -------------------------------------------------------------------------
    let tpl_id: i64 = sqlx::query_scalar(
        "INSERT INTO v2_gift_card_template (name, \"type\", rewards, admin_id) VALUES ('Bal 100', 1, '{\"balance\":100}'::jsonb, 1) RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let code_id: i64 = sqlx::query_scalar(
        "INSERT INTO v2_gift_card_code (template_id, code, status, max_usage) VALUES ($1, 'GC-CONC-0001', 0, 1) RETURNING id",
    )
    .bind(tpl_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let (redeem_res, delete_res) = tokio::join!(
        gift_store.redeem_tx(buyer_id, "GC-CONC-0001".into(), None, None, 1, now),
        admin_store.delete_gift_code(code_id),
    );
    let user_balance: i64 = sqlx::query_scalar("SELECT balance FROM v2_user WHERE id = $1")
        .bind(buyer_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let usage_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*)::bigint FROM v2_gift_card_usage WHERE code_id = $1")
            .bind(code_id)
            .fetch_one(&pool)
            .await
            .unwrap();

    // Either redeem won (balance +100, usage_count == 1, delete failed) OR delete won (balance 0, usage_count == 0, redeem failed).
    // In NO interleaving may balance increase while usage_count is 0!
    if redeem_res.is_ok() {
        assert!(delete_res.is_err(), "delete must fail once gift code is redeemed");
        assert_eq!(user_balance, 100);
        assert_eq!(usage_count, 1);
        // Even raw SQL DELETE is blocked by ON DELETE RESTRICT FK!
        assert!(
            sqlx::query("DELETE FROM v2_gift_card_code WHERE id = $1")
                .bind(code_id)
                .execute(&pool)
                .await
                .is_err()
        );
    } else {
        assert!(delete_res.is_ok());
        assert_eq!(user_balance, 0);
        assert_eq!(usage_count, 0);
    }
}
