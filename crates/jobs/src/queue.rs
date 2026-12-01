use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinHandle;
use tracing::{error, info, warn};
use xboard_core::error::{AppError, AppResult};
use xboard_core::redis_pool::RedisPool;
use xboard_core::services::admin_ops::AdminOpsService;
use xboard_core::services::mail::{MailService, SendMailRequest};
use xboard_core::services::node_registry::NodeRegistry;
use xboard_core::services::order::OrderService;
use xboard_core::services::server::ServerNodeService;
use xboard_core::services::statistical::StatisticalService;
use xboard_core::services::telegram::{TelegramService, TelegramWebhookUpdate};

use crate::metrics::JobMetricsRegistry;

pub const REDIS_QUEUE_PENDING_KEY: &str = "xboard:jobs:pending";
pub const REDIS_QUEUE_PROCESSING_KEY: &str = "xboard:jobs:processing";

/// Asynchronous background jobs replacing Laravel Horizon queues (`app/Jobs/*`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AsyncJob {
    OrderHandle {
        trade_no: String,
    },
    SendEmail(SendMailRequest),
    SendTelegram {
        chat_id: i64,
        text: String,
        parse_mode: Option<String>,
    },
    SendTelegramAdmin {
        text: String,
        include_staff: bool,
    },
    TelegramWebhook {
        access_token: Option<String>,
        update: TelegramWebhookUpdate,
    },
    NodeUserSync {
        node_ids: Vec<i64>,
        action: String,
        users: Vec<Value>,
    },
    TrafficFetch {
        server_id: i64,
        traffic: HashMap<String, Value>,
    },
    StatDaily {
        target_date: DateTime<Utc>,
    },
}

impl AsyncJob {
    pub fn queue_name(&self) -> &'static str {
        match self {
            Self::OrderHandle { .. } => "order_handle",
            Self::SendEmail(_) => "send_email",
            Self::SendTelegram { .. }
            | Self::SendTelegramAdmin { .. }
            | Self::TelegramWebhook { .. } => "send_telegram",
            Self::NodeUserSync { .. } => "node_sync",
            Self::TrafficFetch { .. } => "traffic_fetch",
            Self::StatDaily { .. } => "stat",
        }
    }

    pub fn job_name(&self) -> &'static str {
        match self {
            Self::OrderHandle { .. } => "OrderHandleJob",
            Self::SendEmail(_) => "SendEmailJob",
            Self::SendTelegram { .. } => "SendTelegramJob",
            Self::SendTelegramAdmin { .. } => "SendTelegramAdminJob",
            Self::TelegramWebhook { .. } => "TelegramWebhookJob",
            Self::NodeUserSync { .. } => "NodeUserSyncJob",
            Self::TrafficFetch { .. } => "TrafficFetchJob",
            Self::StatDaily { .. } => "StatDailyJob",
        }
    }
}

/// Dependencies needed to execute queued `AsyncJob` items.
#[derive(Clone)]
pub struct JobExecutorDeps {
    pub admin_ops: AdminOpsService,
    pub orders: Option<OrderService>,
    pub mail: MailService,
    pub telegram: TelegramService,
    pub node_registry: NodeRegistry,
    pub server_node: Option<ServerNodeService>,
    pub stats: StatisticalService,
}

impl JobExecutorDeps {
    pub async fn execute(&self, job: &AsyncJob) -> AppResult<()> {
        match job {
            AsyncJob::OrderHandle { trade_no } => {
                // M16: Route order state transitions through `OrderService` when available,
                // ensuring identical surplus/event/reset semantics across HTTP and async jobs!
                if let Some(ref orders) = self.orders
                    && let Some(ord) = self.admin_ops.find_order(trade_no).await?
                {
                    if ord.status == xboard_core::models::Order::STATUS_PROCESSING {
                        let _ = orders
                            .mark_paid_and_open(
                                trade_no,
                                ord.callback_no.as_deref().unwrap_or("job_open"),
                            )
                            .await?;
                    } else if ord.status == xboard_core::models::Order::STATUS_PENDING {
                        let cutoff =
                            Utc::now() - chrono::Duration::seconds(xboard_core::services::order::DEFAULT_ORDER_TIMEOUT_SECS);
                        if ord.created_at <= cutoff {
                            let _ = orders.cancel(trade_no).await?;
                        }
                    }
                    return Ok(());
                }
                let _ = self.admin_ops.open(trade_no).await?;
                Ok(())
            }
            AsyncJob::SendEmail(req) => {
                self.mail.send_email(req.clone()).await?;
                Ok(())
            }
            AsyncJob::SendTelegram {
                chat_id,
                text,
                parse_mode,
            } => {
                self.telegram
                    .send_message(*chat_id, text, parse_mode.as_deref())
                    .await?;
                Ok(())
            }
            AsyncJob::SendTelegramAdmin {
                text,
                include_staff,
            } => {
                let _ = self
                    .telegram
                    .send_message_with_admin(text, *include_staff)
                    .await?;
                Ok(())
            }
            AsyncJob::TelegramWebhook {
                access_token,
                update,
            } => {
                self.telegram
                    .handle_webhook(access_token.as_deref(), update)
                    .await?;
                Ok(())
            }
            AsyncJob::NodeUserSync {
                node_ids,
                action,
                users,
            } => {
                let payload = json!({
                    "action": action,
                    "users": users,
                });
                for &node_id in node_ids {
                    let _ = self
                        .node_registry
                        .send_to_node(node_id, "sync.user.delta", payload.clone());
                }
                Ok(())
            }
            AsyncJob::TrafficFetch { server_id, traffic } => {
                let Some(server_node) = &self.server_node else {
                    return Ok(());
                };
                if let Some(node) = server_node.store().find_server_by_id(*server_id).await? {
                    server_node.process_traffic(&node, traffic).await?;
                }
                Ok(())
            }
            AsyncJob::StatDaily { target_date } => {
                let _ = self.stats.generate_and_upsert_daily_stat(*target_date).await?;
                Ok(())
            }
        }
    }
}

#[derive(Clone)]
enum DispatcherBackend {
    InMemory(mpsc::Sender<AsyncJob>),
    Postgres {
        db: PgPool,
        notify: Arc<Notify>,
    },
    Redis {
        redis: RedisPool,
        notify: Arc<Notify>,
    },
}

/// Async job dispatcher supporting both Redis-backed durable queues (production)
/// and bounded in-memory Tokio channels (unit tests), with retry & metrics.
#[derive(Clone)]
pub struct JobDispatcher {
    backend: DispatcherBackend,
    metrics: Arc<JobMetricsRegistry>,
}

/// Background worker pool handle created alongside `JobDispatcher`.
pub struct JobWorkerPool {
    shutdown_tx: Option<watch::Sender<bool>>,
    handles: Vec<JoinHandle<()>>,
}

async fn execute_with_retries(
    deps: &JobExecutorDeps,
    metrics: &JobMetricsRegistry,
    worker_idx: usize,
    attempts: usize,
    job: &AsyncJob,
) -> Option<String> {
    let queue = job.queue_name();
    let name = job.job_name();
    let started = Instant::now();
    let mut last_err: Option<AppError> = None;

    for attempt in 1..=attempts {
        match deps.execute(job).await {
            Ok(()) => {
                last_err = None;
                break;
            }
            Err(err) => {
                warn!(
                    worker = worker_idx,
                    job = name,
                    attempt,
                    max_attempts = attempts,
                    error = %err,
                    "Async job attempt failed"
                );
                last_err = Some(err);
                if attempt < attempts {
                    let backoff_ms = 100_u64.saturating_mul(1_u64 << (attempt - 1));
                    tokio::time::sleep(Duration::from_millis(backoff_ms.min(2000))).await;
                }
            }
        }
    }

    let elapsed_ms = started.elapsed().as_millis() as u64;
    if let Some(err) = last_err {
        let msg = err.to_string();
        metrics.record_failed(queue, name, &msg, true);
        error!(job = name, elapsed_ms, error = %msg, "Async job exhausted retries");
        Some(msg)
    } else {
        metrics.record_completed(queue, elapsed_ms);
        None
    }
}

impl JobDispatcher {
    fn register_default_queues(metrics: &JobMetricsRegistry, workers: usize) {
        for q in [
            "order_handle",
            "send_email",
            "send_telegram",
            "node_sync",
            "traffic_fetch",
            "stat",
        ] {
            metrics.register_queue(q, workers);
        }
    }

    /// Creates a bounded in-memory async queue (`capacity`) and spawns `worker_count` concurrent
    /// worker tasks (used by deterministic tests and standalone runtimes).
    pub fn spawn(
        deps: JobExecutorDeps,
        metrics: Arc<JobMetricsRegistry>,
        capacity: usize,
        worker_count: usize,
        max_attempts: usize,
    ) -> (Self, JobWorkerPool) {
        let cap = capacity.max(16);
        let workers = worker_count.max(1);
        let attempts = max_attempts.max(1);

        Self::register_default_queues(&metrics, workers);

        let (tx, rx) = mpsc::channel::<AsyncJob>(cap);
        let shared_rx = Arc::new(tokio::sync::Mutex::new(rx));
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let mut handles = Vec::with_capacity(workers);

        for worker_idx in 0..workers {
            let rx_clone = Arc::clone(&shared_rx);
            let deps_clone = deps.clone();
            let metrics_clone = Arc::clone(&metrics);
            let mut stop_rx = shutdown_rx.clone();
            let handle = tokio::spawn(async move {
                loop {
                    let next_job = {
                        let mut guard = rx_clone.lock().await;
                        if *stop_rx.borrow() {
                            guard.try_recv().ok()
                        } else {
                            tokio::select! {
                                biased;
                                item = guard.recv() => item,
                                _ = stop_rx.changed() => guard.try_recv().ok(),
                            }
                        }
                    };
                    let Some(job) = next_job else {
                        info!(worker = worker_idx, "Job worker shutting down");
                        break;
                    };
                    execute_with_retries(&deps_clone, &metrics_clone, worker_idx, attempts, &job)
                        .await;
                }
            });
            handles.push(handle);
        }

        metrics.mark_workers_started();
        (
            Self {
                backend: DispatcherBackend::InMemory(tx),
                metrics,
            },
            JobWorkerPool {
                shutdown_tx: Some(shutdown_tx),
                handles,
            },
        )
    }

    /// Creates a PostgreSQL-backed durable async queue (`v2_async_job` with `FOR UPDATE SKIP LOCKED`)
    /// so queued jobs survive restarts and scale across multiple replicas without requiring Redis.
    pub async fn spawn_with_pg(
        deps: JobExecutorDeps,
        db: PgPool,
        metrics: Arc<JobMetricsRegistry>,
        worker_count: usize,
        max_attempts: usize,
    ) -> (Self, JobWorkerPool) {
        let workers = worker_count.max(1);
        let attempts = max_attempts.max(1);

        Self::register_default_queues(&metrics, workers);

        // Recover any jobs stranded in `processing` (status=1) from a prior crash
        match sqlx::query(
            "UPDATE v2_async_job \
             SET status = 0, locked_at = NULL, updated_at = NOW() \
             WHERE status = 1 AND locked_at < NOW() - INTERVAL '5 minutes'",
        )
        .execute(&db)
        .await
        {
            Ok(res) if res.rows_affected() > 0 => {
                warn!(
                    recovered = res.rows_affected(),
                    "Recovered stranded PostgreSQL async jobs back to pending queue"
                );
            }
            _ => {}
        }

        let notify = Arc::new(Notify::new());
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let mut handles = Vec::with_capacity(workers);

        for worker_idx in 0..workers {
            let db_clone = db.clone();
            let deps_clone = deps.clone();
            let metrics_clone = Arc::clone(&metrics);
            let notify_clone = Arc::clone(&notify);
            let mut stop_rx = shutdown_rx.clone();

            let handle = tokio::spawn(async move {
                loop {
                    if *stop_rx.borrow() {
                        info!(
                            worker = worker_idx,
                            "Durable PostgreSQL job worker draining complete"
                        );
                        break;
                    }

                    let claimed: Result<Option<(i64, sqlx::types::Json<Value>)>, _> =
                        sqlx::query_as(
                            r#"
                            UPDATE v2_async_job
                            SET status = 1,
                                locked_at = NOW(),
                                attempts = attempts + 1,
                                updated_at = NOW()
                            WHERE id = (
                                SELECT id
                                FROM v2_async_job
                                WHERE status = 0 AND available_at <= NOW()
                                ORDER BY id ASC
                                LIMIT 1
                                FOR UPDATE SKIP LOCKED
                            )
                            RETURNING id, payload
                            "#,
                        )
                        .fetch_optional(&db_clone)
                        .await;

                    match claimed {
                        Ok(Some((job_id, sqlx::types::Json(raw_val)))) => {
                            let err_opt = match serde_json::from_value::<AsyncJob>(raw_val) {
                                Ok(job) => {
                                    execute_with_retries(
                                        &deps_clone,
                                        &metrics_clone,
                                        worker_idx,
                                        attempts,
                                        &job,
                                    )
                                    .await
                                }
                                Err(err) => {
                                    let msg = format!("Corrupted AsyncJob payload: {err}");
                                    error!(worker = worker_idx, job_id, error = %msg);
                                    Some(msg)
                                }
                            };
                            let (final_status, last_err): (i16, Option<String>) = match err_opt {
                                None => (2, None),
                                Some(msg) => (3, Some(msg)),
                            };
                            let _ = sqlx::query(
                                "UPDATE v2_async_job \
                                 SET status = $1, last_error = $2, updated_at = NOW() \
                                 WHERE id = $3",
                            )
                            .bind(final_status)
                            .bind(last_err)
                            .bind(job_id)
                            .execute(&db_clone)
                            .await;
                        }
                        Ok(None) => {
                            tokio::select! {
                                _ = stop_rx.changed() => {}
                                _ = notify_clone.notified() => {}
                                _ = tokio::time::sleep(Duration::from_millis(500)) => {}
                            }
                        }
                        Err(err) => {
                            warn!(worker = worker_idx, error = %err, "PostgreSQL job queue poll error");
                            tokio::select! {
                                _ = stop_rx.changed() => {}
                                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                            }
                        }
                    }
                }
            });
            handles.push(handle);
        }

        metrics.mark_workers_started();
        (
            Self {
                backend: DispatcherBackend::Postgres { db, notify },
                metrics,
            },
            JobWorkerPool {
                shutdown_tx: Some(shutdown_tx),
                handles,
            },
        )
    }

    /// Creates a Redis-backed durable async queue (`xboard:jobs:pending` + `xboard:jobs:processing`)
    /// so queued jobs survive restarts and are shared across multiple API replicas.
    pub async fn spawn_with_redis(
        deps: JobExecutorDeps,
        redis: RedisPool,
        metrics: Arc<JobMetricsRegistry>,
        worker_count: usize,
        max_attempts: usize,
    ) -> (Self, JobWorkerPool) {
        let workers = worker_count.max(1);
        let attempts = max_attempts.max(1);

        Self::register_default_queues(&metrics, workers);

        // Recover any jobs stranded in `processing` from an abrupt crash/restart
        let mut recover_conn = redis.connection();
        let mut recovered = 0usize;
        for _ in 0..1000 {
            let moved: Result<Option<String>, _> = redis::cmd("LMOVE")
                .arg(REDIS_QUEUE_PROCESSING_KEY)
                .arg(REDIS_QUEUE_PENDING_KEY)
                .arg("RIGHT")
                .arg("LEFT")
                .query_async(&mut recover_conn)
                .await;
            match moved {
                Ok(Some(_)) => recovered += 1,
                _ => break,
            }
        }
        if recovered > 0 {
            warn!(recovered, "Recovered stranded Redis jobs back to pending queue");
        }

        let notify = Arc::new(Notify::new());
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let mut handles = Vec::with_capacity(workers);

        for worker_idx in 0..workers {
            let redis_clone = redis.clone();
            let deps_clone = deps.clone();
            let metrics_clone = Arc::clone(&metrics);
            let notify_clone = Arc::clone(&notify);
            let mut stop_rx = shutdown_rx.clone();

            let handle = tokio::spawn(async move {
                let mut conn = redis_clone.connection();
                loop {
                    if *stop_rx.borrow() {
                        info!(worker = worker_idx, "Durable Redis job worker draining complete");
                        break;
                    }

                    let claimed: Result<Option<String>, _> = redis::cmd("LMOVE")
                        .arg(REDIS_QUEUE_PENDING_KEY)
                        .arg(REDIS_QUEUE_PROCESSING_KEY)
                        .arg("RIGHT")
                        .arg("LEFT")
                        .query_async(&mut conn)
                        .await;

                    match claimed {
                        Ok(Some(raw_json)) => {
                            match serde_json::from_str::<AsyncJob>(&raw_json) {
                                Ok(job) => {
                                    execute_with_retries(
                                        &deps_clone,
                                        &metrics_clone,
                                        worker_idx,
                                        attempts,
                                        &job,
                                    )
                                    .await;
                                }
                                Err(err) => {
                                    error!(
                                        worker = worker_idx,
                                        error = %err,
                                        "Discarding corrupted serialized AsyncJob payload"
                                    );
                                }
                            }
                            let _: Result<usize, _> = redis::cmd("LREM")
                                .arg(REDIS_QUEUE_PROCESSING_KEY)
                                .arg(1_i64)
                                .arg(&raw_json)
                                .query_async(&mut conn)
                                .await;
                        }
                        Ok(None) => {
                            tokio::select! {
                                _ = stop_rx.changed() => {}
                                _ = notify_clone.notified() => {}
                                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
                            }
                        }
                        Err(err) => {
                            warn!(worker = worker_idx, error = %err, "Redis job queue poll error");
                            tokio::select! {
                                _ = stop_rx.changed() => {}
                                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                            }
                        }
                    }
                }
            });
            handles.push(handle);
        }

        metrics.mark_workers_started();
        (
            Self {
                backend: DispatcherBackend::Redis { redis, notify },
                metrics,
            },
            JobWorkerPool {
                shutdown_tx: Some(shutdown_tx),
                handles,
            },
        )
    }

    /// Enqueues `job` asynchronously (persisting to Redis list in production, or bounded channel in tests).
    pub async fn dispatch(&self, job: AsyncJob) -> AppResult<()> {
        let queue = job.queue_name();
        self.metrics.record_enqueued(queue);
        match &self.backend {
            DispatcherBackend::InMemory(tx) => tx.send(job).await.map_err(|_| {
                self.metrics
                    .record_failed(queue, "JobDispatcher", "worker channel closed", true);
                AppError::Internal(anyhow::anyhow!("Job worker channel is closed"))
            }),
            DispatcherBackend::Postgres { db, notify } => {
                let job_name = job.job_name();
                let payload = serde_json::to_value(&job).map_err(|err| {
                    AppError::Internal(anyhow::anyhow!("Failed to serialize AsyncJob: {err}"))
                })?;
                let res = sqlx::query(
                    r#"
                    INSERT INTO v2_async_job (queue_name, job_name, payload, status, created_at, updated_at)
                    VALUES ($1, $2, $3, 0, NOW(), NOW())
                    "#,
                )
                .bind(queue)
                .bind(job_name)
                .bind(sqlx::types::Json(payload))
                .execute(db)
                .await;
                match res {
                    Ok(_) => {
                        notify.notify_one();
                        Ok(())
                    }
                    Err(err) => {
                        self.metrics
                            .record_failed(queue, job_name, &err.to_string(), true);
                        Err(AppError::Internal(anyhow::anyhow!(
                            "Failed to insert AsyncJob into PostgreSQL queue: {err}"
                        )))
                    }
                }
            }
            DispatcherBackend::Redis { redis, notify } => {
                let raw = serde_json::to_string(&job).map_err(|err| {
                    AppError::Internal(anyhow::anyhow!("Failed to serialize AsyncJob: {err}"))
                })?;
                let mut conn = redis.connection();
                let res: Result<i64, _> = redis::cmd("LPUSH")
                    .arg(REDIS_QUEUE_PENDING_KEY)
                    .arg(&raw)
                    .query_async(&mut conn)
                    .await;
                match res {
                    Ok(_) => {
                        notify.notify_one();
                        Ok(())
                    }
                    Err(err) => {
                        self.metrics
                            .record_failed(queue, "JobDispatcher", &err.to_string(), true);
                        Err(AppError::Internal(anyhow::anyhow!(
                            "Failed to push AsyncJob to Redis queue: {err}"
                        )))
                    }
                }
            }
        }
    }

    /// Non-blocking fire-and-forget enqueue (spawns a short Redis `LPUSH` task in Redis mode).
    pub fn try_dispatch(&self, job: AsyncJob) -> AppResult<()> {
        let queue = job.queue_name();
        match &self.backend {
            DispatcherBackend::InMemory(tx) => {
                self.metrics.record_enqueued(queue);
                tx.try_send(job).map_err(|err| {
                    self.metrics
                        .record_failed(queue, "JobDispatcher", &err.to_string(), true);
                    AppError::Internal(anyhow::anyhow!("Failed to enqueue async job: {err}"))
                })
            }
            DispatcherBackend::Postgres { .. } | DispatcherBackend::Redis { .. } => {
                let this = self.clone();
                tokio::spawn(async move {
                    if let Err(err) = this.dispatch(job).await {
                        warn!(error = %err, "Background durable job enqueue failed");
                    }
                });
                Ok(())
            }
        }
    }
}

impl JobWorkerPool {
    /// Signals workers to stop accepting new jobs and drains all in-flight tasks up to `timeout`,
    /// aborting only tasks that remain stuck past the deadline.
    pub async fn drain(mut self, timeout: Duration) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(true);
        }
        let handles = std::mem::take(&mut self.handles);
        let abort_handles: Vec<_> = handles
            .iter()
            .map(tokio::task::JoinHandle::abort_handle)
            .collect();
        let join_fut = async {
            for handle in handles {
                let _ = handle.await;
            }
        };
        if tokio::time::timeout(timeout, join_fut).await.is_err() {
            warn!(
                timeout_secs = timeout.as_secs(),
                "Timed out waiting for background job workers to drain; aborting remaining workers"
            );
            for abort_handle in abort_handles {
                abort_handle.abort();
            }
        }
    }

    /// Waits for all spawned workers to finish draining once all `JobDispatcher` clones are dropped.
    pub async fn join_all(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(true);
        }
        for handle in self.handles {
            let _ = handle.await;
        }
    }

    /// Aborts worker tasks immediately during forced shutdown.
    pub fn abort_all(&self) {
        if let Some(ref tx) = self.shutdown_tx {
            let _ = tx.send(true);
        }
        for handle in &self.handles {
            handle.abort();
        }
    }
}
