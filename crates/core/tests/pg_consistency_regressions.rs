use std::time::Duration;

use chrono::{Datelike, TimeZone, Utc};
use serde_json::json;
use sqlx::AssertSqlSafe;
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Json;
use tokio::sync::mpsc;
use xboard_core::models::Server;
use xboard_core::ops_cli::{
    LegacyMigrationBundle, LegacyServerRecord, OpsCliStore, PgRedisOpsCliStore,
};
use xboard_core::redis_pool::RuntimeRedisCache;
use xboard_core::services::admin_ops::{AdminOpsStore, PgRedisAdminOpsStore};
use xboard_core::services::node_registry::NodeRegistry;
use xboard_core::services::server::{PgRedisServerNodeStore, ServerNodeStore, UserTrafficDelta};

const M1_INIT: &str = include_str!("../../../migrations/20261201000001_init_schema.sql");
const M2_CONSTRAINTS: &str =
    include_str!("../../../migrations/20261201000002_security_and_constraints.sql");
const M3_PG_RUNTIME: &str =
    include_str!("../../../migrations/20261201000003_postgres_only_runtime.sql");
const M4_HARDENING: &str =
    include_str!("../../../migrations/20261201000004_hardening_and_indexes.sql");
const M5_PERF_MULTINODE: &str =
    include_str!("../../../migrations/20261201000005_perf_and_multinode.sql");
const M7_P1_INTEGRITY: &str =
    include_str!("../../../migrations/20261201000007_p1_financial_and_integrity_fixes.sql");
const M8_MANUAL_PAID: &str =
    include_str!("../../../migrations/20261201000008_manual_paid_flag.sql");
const M9_QUEUE_INDEX_DEDUP: &str =
    include_str!("../../../migrations/20261201000009_queue_claim_indexes_and_dedup.sql");

async fn connect_isolated_schema(schema_name: &str) -> Option<sqlx::PgPool> {
    let url = std::env::var("TEST_DATABASE_URL").ok()?;
    let admin_pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .expect("connect to TEST_DATABASE_URL");

    sqlx::raw_sql(AssertSqlSafe(format!(
        "DROP SCHEMA IF EXISTS {schema_name} CASCADE; CREATE SCHEMA {schema_name};"
    )))
    .execute(&admin_pool)
    .await
    .expect("create isolated schema");
    admin_pool.close().await;

    let schema_owned = schema_name.to_string();
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .after_connect(move |conn, _meta| {
            let s = schema_owned.clone();
            Box::pin(async move {
                sqlx::raw_sql(AssertSqlSafe(format!("SET search_path TO {s}, public;")))
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .expect("connect pool with search_path");

    Some(pool)
}

async fn teardown_isolated_schema(pool: sqlx::PgPool, schema_name: &str) {
    let _ = sqlx::raw_sql(AssertSqlSafe(format!(
        "DROP SCHEMA IF EXISTS {schema_name} CASCADE;"
    )))
    .execute(&pool)
    .await;
    pool.close().await;
}

async fn apply_all_migrations(pool: &sqlx::PgPool) {
    for sql in [
        M1_INIT,
        M2_CONSTRAINTS,
        M3_PG_RUNTIME,
        M4_HARDENING,
        M5_PERF_MULTINODE,
        M7_P1_INTEGRITY,
        M8_MANUAL_PAID,
        M9_QUEUE_INDEX_DEDUP,
    ] {
        sqlx::raw_sql(sql)
            .execute(pool)
            .await
            .expect("apply migration");
    }
}

#[tokio::test]
async fn pg_manual_paid_same_channel_does_not_collide_on_unique_callback_index() {
    let Some(pool) = connect_isolated_schema("test_reg_manual_paid").await else {
        return;
    };
    apply_all_migrations(&pool).await;

    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO v2_server_group (name) VALUES ('default') RETURNING id",
    )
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
    let user_id: i64 = sqlx::query_scalar(
        "INSERT INTO v2_user (email, password, token, uuid) VALUES ('buyer@example.com', 'hash', '0123456789abcdef0123456789abcdef', '11111111-1111-4111-8111-111111111111') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let payment_id: i64 = sqlx::query_scalar(
        "INSERT INTO v2_payment (uuid, payment, name, config) VALUES ('epay-ch-1', 'EPay', 'EPay', '{}'::jsonb) RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    for tno in ["ORD-MANUAL-1", "ORD-MANUAL-2", "ORD-GW-1", "ORD-GW-2"] {
        sqlx::query(
            r#"
            INSERT INTO v2_order (user_id, plan_id, payment_id, "type", period, trade_no, total_amount, status)
            VALUES ($1, $2, $3, 1, 'monthly', $4, 1000, 0)
            "#,
        )
        .bind(user_id)
        .bind(plan_id)
        .bind(payment_id)
        .bind(tno)
        .execute(&pool)
        .await
        .unwrap();
    }

    let store = PgRedisAdminOpsStore::new(pool.clone());
    let now = Utc::now();

    // Two manual settlements on the SAME payment channel must both succeed without 23505
    let m1 = store
        .mark_order_processing_tx("ORD-MANUAL-1", None, true, now)
        .await
        .unwrap()
        .expect("order 1 transitioned");
    let m2 = store
        .mark_order_processing_tx("ORD-MANUAL-2", None, true, now)
        .await
        .unwrap()
        .expect("order 2 transitioned");
    assert!(m1.manual_paid && m1.callback_no.is_none());
    assert!(m2.manual_paid && m2.callback_no.is_none());

    // Real gateway callback replay on the same payment channel must still be rejected
    let gw1 = store
        .mark_order_processing_tx("ORD-GW-1", Some("GW-TXN-888"), false, now)
        .await
        .unwrap()
        .expect("gw order 1 transitioned");
    assert!(!gw1.manual_paid && gw1.callback_no.as_deref() == Some("GW-TXN-888"));

    let gw2_err = store
        .mark_order_processing_tx("ORD-GW-2", Some("GW-TXN-888"), false, now)
        .await
        .expect_err("duplicate gateway callback_no on same channel must fail");
    assert!(format!("{gw2_err:?}").contains("Duplicate payment callback_no"));

    teardown_isolated_schema(pool, "test_reg_manual_paid").await;
}

#[tokio::test]
async fn pg_ws_outbox_retains_message_when_send_fails_and_second_session_claims_it() {
    let Some(pool) = connect_isolated_schema("test_reg_ws_outbox").await else {
        return;
    };
    apply_all_migrations(&pool).await;

    let producer = NodeRegistry::new().with_pg_outbox(pool.clone());
    assert!(
        producer
            .send_or_enqueue_node_event(77, "sync.config", json!({ "ver": 2 }))
            .await
    );

    // Session #1 has a dead/closed receiver so `send_to_node` fails
    let replica_a = NodeRegistry::new().with_pg_outbox(pool.clone());
    let (tx_dead, rx_dead) = mpsc::channel::<String>(4);
    drop(rx_dead);
    replica_a.register_node(77, 1, tx_dead);
    let delivered_a = replica_a.drain_outbox_for_connected_nodes().await;
    assert_eq!(delivered_a, 0, "failed send must not count as delivered");

    let still_pending: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM v2_ws_node_outbox WHERE node_id = 77 AND delivered_at IS NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        still_pending, 1,
        "undelivered outbox row must remain NULL so a peer/reconnected session can claim it"
    );

    // Session #2 connects with a live receiver and claims the exact message
    let replica_b = NodeRegistry::new().with_pg_outbox(pool.clone());
    let (tx_live, mut rx_live) = mpsc::channel::<String>(4);
    replica_b.register_node(77, 2, tx_live);
    let delivered_b = replica_b.drain_outbox_for_connected_nodes().await;
    assert_eq!(delivered_b, 1);

    let frame = tokio::time::timeout(Duration::from_secs(1), rx_live.recv())
        .await
        .unwrap()
        .expect("second session must receive outbox frame");
    assert!(frame.contains("\"sync.config\"") && frame.contains("\"ver\":2"));

    let remaining_pending: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM v2_ws_node_outbox WHERE node_id = 77 AND delivered_at IS NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(remaining_pending, 0);

    teardown_isolated_schema(pool, "test_reg_ws_outbox").await;
}

#[tokio::test]
async fn pg_migrate_from_v2b_imports_child_servers_before_parents() {
    let Some(pool) = connect_isolated_schema("test_reg_v2b_servers").await else {
        return;
    };
    apply_all_migrations(&pool).await;

    let store = PgRedisOpsCliStore::new(pool.clone(), RuntimeRedisCache::disabled());
    let bundle = LegacyMigrationBundle {
        servers: vec![
            // Child listed BEFORE its parent!
            LegacyServerRecord {
                id: 202,
                server_type: "vless".into(),
                parent_id: Some(201),
                group_ids: json!([1]),
                name: "Child Node".into(),
                rate: Some("1".into()),
                rate_bps: None,
                host: "child.example.com".into(),
                port: json!(443),
                server_port: 443,
                tags: json!([]),
                protocol_settings: json!({}),
                show: true,
                sort: Some(2),
                created_at: None,
            },
            // Orphan parent_id (parent 9999 does not exist) must not crash import
            LegacyServerRecord {
                id: 203,
                server_type: "vless".into(),
                parent_id: Some(9999),
                group_ids: json!([1]),
                name: "Orphan Node".into(),
                rate: Some("1".into()),
                rate_bps: None,
                host: "orphan.example.com".into(),
                port: json!(443),
                server_port: 443,
                tags: json!([]),
                protocol_settings: json!({}),
                show: true,
                sort: Some(3),
                created_at: None,
            },
            // Parent listed AFTER its child
            LegacyServerRecord {
                id: 201,
                server_type: "vless".into(),
                parent_id: None,
                group_ids: json!([1]),
                name: "Parent Node".into(),
                rate: Some("1".into()),
                rate_bps: None,
                host: "parent.example.com".into(),
                port: json!(443),
                server_port: 443,
                tags: json!([]),
                protocol_settings: json!({}),
                show: true,
                sort: Some(1),
                created_at: None,
            },
        ],
        ..Default::default()
    };

    let summary = store.import_legacy_bundle(bundle, vec![]).await.unwrap();
    assert_eq!(summary.servers_imported, 3);

    let child_parent: Option<i64> =
        sqlx::query_scalar("SELECT parent_id FROM v2_server WHERE id = 202")
            .fetch_one(&pool)
            .await
            .unwrap();
    let orphan_parent: Option<i64> =
        sqlx::query_scalar("SELECT parent_id FROM v2_server WHERE id = 203")
            .fetch_one(&pool)
            .await
            .unwrap();
    let root_parent: Option<i64> =
        sqlx::query_scalar("SELECT parent_id FROM v2_server WHERE id = 201")
            .fetch_one(&pool)
            .await
            .unwrap();

    assert_eq!(child_parent, Some(201));
    assert_eq!(orphan_parent, None);
    assert_eq!(root_parent, None);

    teardown_isolated_schema(pool, "test_reg_v2b_servers").await;
}

#[tokio::test]
async fn pg_coupon_and_order_dedup_migration_survives_preexisting_dup_codes() {
    let Some(pool) = connect_isolated_schema("test_reg_coupon_dedup").await else {
        return;
    };
    sqlx::raw_sql(M1_INIT).execute(&pool).await.unwrap();

    // Seed duplicate coupons where generated `PROMO-dup-1` ALREADY exists in the legacy table,
    // plus 64-character duplicate codes at the VARCHAR(64) boundary.
    let long_code = "X".repeat(64);
    sqlx::query(
        r#"
        INSERT INTO v2_coupon (id, code, name, "type", value, started_at, ended_at)
        VALUES
            (1, 'PROMO', 'Old Promo', 1, 100, NOW(), NOW() + INTERVAL '1 day'),
            (2, 'PROMO', 'New Promo', 1, 100, NOW(), NOW() + INTERVAL '1 day'),
            (3, 'PROMO-dup-1', 'Existing Collision', 1, 100, NOW(), NOW() + INTERVAL '1 day'),
            (10, $1, 'Long Old', 1, 100, NOW(), NOW() + INTERVAL '1 day'),
            (11, $1, 'Long New', 1, 100, NOW(), NOW() + INTERVAL '1 day')
        "#,
    )
    .bind(&long_code)
    .execute(&pool)
    .await
    .unwrap();

    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO v2_server_group (name) VALUES ('g1') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let plan_id: i64 = sqlx::query_scalar(
        "INSERT INTO v2_plan (group_id, transfer_enable, name, prices) VALUES ($1, 10, 'P', '{\"monthly\":100}'::jsonb) RETURNING id",
    )
    .bind(group_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let user_id: i64 = sqlx::query_scalar(
        "INSERT INTO v2_user (email, password, token, uuid) VALUES ('u@example.com', 'h', 'abcdef0123456789abcdef0123456789', '22222222-2222-4222-8222-222222222222') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let payment_id: i64 = sqlx::query_scalar(
        "INSERT INTO v2_payment (uuid, payment, name, config) VALUES ('p1', 'EPay', 'EPay', '{}'::jsonb) RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    // Seed duplicate callback_no where `CB1-dup-2` ALREADY exists + two legacy `manual_operation` rows
    sqlx::query(
        r#"
        INSERT INTO v2_order (id, user_id, plan_id, payment_id, "type", period, trade_no, callback_no, total_amount, status)
        VALUES
            (1, $1, $2, $3, 1, 'monthly', 'T1', 'CB1', 100, 3),
            (2, $1, $2, $3, 1, 'monthly', 'T2', 'CB1', 100, 3),
            (3, $1, $2, $3, 1, 'monthly', 'T3', 'CB1-dup-2', 100, 3),
            (4, $1, $2, $3, 1, 'monthly', 'T4', 'manual_operation', 100, 3),
            (5, $1, $2, $3, 1, 'monthly', 'T5', 'manual_operation', 100, 3)
        "#,
    )
    .bind(user_id)
    .bind(plan_id)
    .bind(payment_id)
    .execute(&pool)
    .await
    .unwrap();

    // Both M2 (dedup + unique indexes) and M8 (manual_paid backfill) must succeed cleanly!
    sqlx::raw_sql(M2_CONSTRAINTS).execute(&pool).await.unwrap();
    sqlx::raw_sql(M8_MANUAL_PAID).execute(&pool).await.unwrap();

    let distinct_coupons: i64 = sqlx::query_scalar("SELECT COUNT(DISTINCT code) FROM v2_coupon")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(distinct_coupons, 5);

    let manual_migrated: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM v2_order WHERE id IN (4, 5) AND manual_paid = TRUE AND callback_no IS NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(manual_migrated, 2);

    teardown_isolated_schema(pool, "test_reg_coupon_dedup").await;
}

#[tokio::test]
async fn pg_duplicate_uid_traffic_batch_aggregates_without_21000_rollback() {
    let Some(pool) = connect_isolated_schema("test_reg_traffic_21000").await else {
        return;
    };
    apply_all_migrations(&pool).await;

    let group_id: i64 = sqlx::query_scalar(
        "INSERT INTO v2_server_group (name) VALUES ('g1') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let user_id: i64 = sqlx::query_scalar(
        "INSERT INTO v2_user (email, password, token, uuid, group_id) VALUES ('t@example.com', 'h', 'fedcba9876543210fedcba9876543210', '33333333-3333-4333-8333-333333333333', $1) RETURNING id",
    )
    .bind(group_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let node: Server = sqlx::query_as(
        r#"
        INSERT INTO v2_server (type, group_ids, route_ids, name, rate_bps, tags, host, port, server_port, protocol_settings)
        VALUES ('vless', $1, '[]'::jsonb, 'N1', 15000, '[]'::jsonb, 'n1.example.com', '443', 443, '{}'::jsonb)
        RETURNING *
        "#,
    )
    .bind(Json(vec![group_id]))
    .fetch_one(&pool)
    .await
    .unwrap();

    let store = PgRedisServerNodeStore::new(pool.clone(), RuntimeRedisCache::disabled());
    let now = Utc::now();
    let day_start = Utc
        .with_ymd_and_hms(now.year(), now.month(), now.day(), 0, 0, 0)
        .single()
        .unwrap();

    // Deliberately pass duplicate `user_id` entries directly into `commit_traffic_batch`
    // (previously failed PostgreSQL with SQLSTATE 21000 and rolled back the whole batch).
    let deltas = vec![
        UserTrafficDelta {
            user_id,
            raw_u: 1000,
            raw_d: 2000,
            charged_u: 1500,
            charged_d: 3000,
        },
        UserTrafficDelta {
            user_id,
            raw_u: 400,
            raw_d: 600,
            charged_u: 600,
            charged_d: 900,
        },
    ];

    let applied = store
        .commit_traffic_batch(&node, 15_000, 1400, 2600, &deltas, day_start, Some("dup-batch-1"))
        .await
        .expect("duplicate UID batch must aggregate instead of triggering PG 21000");
    assert!(applied);

    let (user_u, user_d): (i64, i64) =
        sqlx::query_as("SELECT u, d FROM v2_user WHERE id = $1")
            .bind(user_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((user_u, user_d), (2100, 3900));

    let (stat_u, stat_d): (i64, i64) = sqlx::query_as(
        "SELECT u, d FROM v2_stat_user WHERE user_id = $1 AND server_rate_bps = 15000 AND record_type = 'd' AND record_at = $2",
    )
    .bind(user_id)
    .bind(day_start)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((stat_u, stat_d), (2100, 3900));

    let (srv_u, srv_d): (i64, i64) =
        sqlx::query_as("SELECT u, d FROM v2_server WHERE id = $1")
            .bind(node.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((srv_u, srv_d), (1400, 2600));

    teardown_isolated_schema(pool, "test_reg_traffic_21000").await;
}

#[tokio::test]
async fn pg_async_job_split_indexes_avoid_sort_under_100k_mixed_ready_and_delayed_jobs() {
    let Some(pool) = connect_isolated_schema("test_reg_queue_claim_plan").await else {
        return;
    };
    apply_all_migrations(&pool).await;

    // Seed 50,000 ready high-priority jobs + 50,000 delayed retry jobs + 10,000 ready notification jobs
    sqlx::query(
        r#"
        INSERT INTO v2_async_job (queue_name, job_name, payload, status, available_at)
        SELECT 'order_handle', 'OrderHandle', '{"OrderHandle":{"trade_no":"T"}}'::jsonb, 0,
               NOW() - make_interval(secs => (50000 - g) * 0.001)
        FROM generate_series(1, 50000) AS g
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        r#"
        INSERT INTO v2_async_job (queue_name, job_name, payload, status, available_at)
        SELECT 'order_handle', 'OrderHandle', '{"OrderHandle":{"trade_no":"D"}}'::jsonb, 0,
               NOW() + make_interval(secs => 60 + g * 0.01)
        FROM generate_series(1, 50000) AS g
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        r#"
        INSERT INTO v2_async_job (queue_name, job_name, payload, status, available_at)
        SELECT 'send_email', 'SendEmail', '{"SendEmail":{"email":"a@b.c","subject":"s","template_name":"t","template_vars":{}}}'::jsonb, 0,
               NOW() - make_interval(secs => (10000 - g) * 0.001)
        FROM generate_series(1, 10000) AS g
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query("ANALYZE v2_async_job")
        .execute(&pool)
        .await
        .unwrap();

    const CLAIM_SQL: &str = r#"
        UPDATE v2_async_job
        SET status = 1,
            locked_at = NOW(),
            lease_token = $1,
            attempts = attempts + 1,
            updated_at = NOW()
        WHERE id = COALESCE(
            (
                SELECT id
                FROM v2_async_job
                WHERE status = 0
                  AND queue_name NOT IN ('send_email', 'send_telegram')
                  AND available_at <= NOW()
                ORDER BY available_at ASC, id ASC
                LIMIT 1
                FOR UPDATE SKIP LOCKED
            ),
            CASE WHEN $2::boolean THEN (
                SELECT id
                FROM v2_async_job
                WHERE status = 0
                  AND queue_name IN ('send_email', 'send_telegram')
                  AND available_at <= NOW()
                ORDER BY available_at ASC, id ASC
                LIMIT 1
                FOR UPDATE SKIP LOCKED
            ) END
        )
        RETURNING id, queue_name
    "#;

    // 1. Inspect EXPLAIN (ANALYZE, BUFFERS) on the 110k-row mixed ready/delayed table
    let explain_rows: Vec<String> = sqlx::query_scalar(
        r#"
        EXPLAIN (ANALYZE, BUFFERS)
        SELECT id
        FROM v2_async_job
        WHERE status = 0
          AND queue_name NOT IN ('send_email', 'send_telegram')
          AND available_at <= NOW()
        ORDER BY available_at ASC, id ASC
        LIMIT 1
        FOR UPDATE SKIP LOCKED
        "#,
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let plan_high = explain_rows.join("\n");
    eprintln!("--- PG18 EXPLAIN ANALYZE (110k mixed ready + delayed high-priority) ---\n{plan_high}");
    assert!(
        plan_high.contains("idx_async_job_claim_high"),
        "high-priority claim must use idx_async_job_claim_high:\n{plan_high}"
    );
    assert!(
        !plan_high.contains("Sort  (") && !plan_high.contains("external merge"),
        "high-priority claim must not sort or spill temp files:\n{plan_high}"
    );

    // 2. Verify 8 concurrent workers claim 8 distinct high-priority jobs cleanly via SKIP LOCKED
    let mut futs = Vec::with_capacity(8);
    for _ in 0..8 {
        let p = pool.clone();
        futs.push(async move {
            let row: Option<(i64, String)> = sqlx::query_as(CLAIM_SQL)
                .bind(uuid::Uuid::new_v4())
                .bind(true)
                .fetch_optional(&p)
                .await
                .unwrap();
            row
        });
    }
    let claimed = futures_util::future::join_all(futs).await;
    let mut ids: Vec<i64> = claimed
        .into_iter()
        .map(|opt| {
            let (id, q) = opt.expect("worker must claim a ready job");
            assert_eq!(q, "order_handle", "high-priority queue must preempt notifications");
            id
        })
        .collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 8, "8 concurrent workers must claim 8 distinct jobs");

    // 3. Shift all remaining high-priority jobs into future delayed retries (`available_at > NOW()`),
    //    and verify notification claim uses `idx_async_job_claim_notif` without scanning 100k delayed rows.
    sqlx::query(
        "UPDATE v2_async_job SET available_at = NOW() + INTERVAL '10 minutes' WHERE status = 0 AND queue_name = 'order_handle'",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("ANALYZE v2_async_job")
        .execute(&pool)
        .await
        .unwrap();

    let explain_delayed: Vec<String> = sqlx::query_scalar(
        r#"
        EXPLAIN (ANALYZE, BUFFERS)
        SELECT id
        FROM v2_async_job
        WHERE status = 0
          AND queue_name IN ('send_email', 'send_telegram')
          AND available_at <= NOW()
        ORDER BY available_at ASC, id ASC
        LIMIT 1
        FOR UPDATE SKIP LOCKED
        "#,
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let plan_notif = explain_delayed.join("\n");
    eprintln!("--- PG18 EXPLAIN ANALYZE (100k delayed high + 10k ready notif) ---\n{plan_notif}");
    assert!(
        plan_notif.contains("idx_async_job_claim_notif"),
        "notification claim must use idx_async_job_claim_notif:\n{plan_notif}"
    );
    assert!(
        !plan_notif.contains("Sort  (") && !plan_notif.contains("external merge"),
        "notification claim must not sort or spill temp files:\n{plan_notif}"
    );

    let fallback_claimed: Option<(i64, String)> = sqlx::query_as(CLAIM_SQL)
        .bind(uuid::Uuid::new_v4())
        .bind(true)
        .fetch_optional(&pool)
        .await
        .unwrap();
    assert_eq!(
        fallback_claimed.map(|(_, q)| q),
        Some("send_email".to_string()),
        "when all high-priority jobs are delayed, worker with notif permit must claim send_email"
    );

    // 4. Verify business-key deduplication (`dedup_key`) enforces at-most-once enqueue
    let ins1 = sqlx::query(
        r#"
        INSERT INTO v2_async_job (queue_name, job_name, payload, status, dedup_key)
        VALUES ('send_email', 'SendEmail', '{}'::jsonb, 0, 'remind:expire:mail:42:2026-12-03')
        ON CONFLICT (dedup_key) WHERE dedup_key IS NOT NULL DO NOTHING
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(ins1.rows_affected(), 1);

    let ins2 = sqlx::query(
        r#"
        INSERT INTO v2_async_job (queue_name, job_name, payload, status, dedup_key)
        VALUES ('send_email', 'SendEmail', '{}'::jsonb, 0, 'remind:expire:mail:42:2026-12-03')
        ON CONFLICT (dedup_key) WHERE dedup_key IS NOT NULL DO NOTHING
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(ins2.rows_affected(), 0);

    teardown_isolated_schema(pool, "test_reg_queue_claim_plan").await;
}
