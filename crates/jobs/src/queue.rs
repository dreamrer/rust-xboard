use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::{error, info, warn};
use xboard_core::error::{AppError, AppResult};
use xboard_core::services::admin_ops::AdminOpsService;
use xboard_core::services::mail::{MailService, SendMailRequest};
use xboard_core::services::node_registry::NodeRegistry;
use xboard_core::services::order::OrderService;
use xboard_core::services::server::ServerNodeService;
use xboard_core::services::statistical::StatisticalService;
use xboard_core::services::telegram::{TelegramService, TelegramWebhookUpdate};

use crate::metrics::JobMetricsRegistry;

/// Asynchronous background jobs replacing Laravel Horizon queues (`app/Jobs/*`).
#[derive(Debug, Clone)]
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

/// Bounded Tokio channel dispatcher for non-blocking background job execution with retry & metrics.
#[derive(Clone)]
pub struct JobDispatcher {
    tx: mpsc::Sender<AsyncJob>,
    metrics: Arc<JobMetricsRegistry>,
}

/// Background worker pool handle created alongside `JobDispatcher`.
pub struct JobWorkerPool {
    handles: Vec<JoinHandle<()>>,
}

impl JobDispatcher {
    /// Creates a bounded async queue (`capacity`) and spawns `worker_count` concurrent worker tasks.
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

        let (tx, rx) = mpsc::channel::<AsyncJob>(cap);
        let shared_rx = Arc::new(tokio::sync::Mutex::new(rx));
        let mut handles = Vec::with_capacity(workers);

        for worker_idx in 0..workers {
            let rx_clone = Arc::clone(&shared_rx);
            let deps_clone = deps.clone();
            let metrics_clone = Arc::clone(&metrics);
            let handle = tokio::spawn(async move {
                loop {
                    let next_job = {
                        let mut guard = rx_clone.lock().await;
                        guard.recv().await
                    };
                    let Some(job) = next_job else {
                        info!(worker = worker_idx, "Job worker shutting down");
                        break;
                    };

                    let queue = job.queue_name();
                    let name = job.job_name();
                    let started = Instant::now();
                    let mut last_err: Option<AppError> = None;

                    for attempt in 1..=attempts {
                        match deps_clone.execute(&job).await {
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
                                    tokio::time::sleep(Duration::from_millis(backoff_ms.min(2000)))
                                        .await;
                                }
                            }
                        }
                    }

                    let elapsed_ms = started.elapsed().as_millis() as u64;
                    if let Some(err) = last_err {
                        metrics_clone.record_failed(queue, name, &err.to_string(), true);
                        error!(job = name, elapsed_ms, error = %err, "Async job exhausted retries");
                    } else {
                        metrics_clone.record_completed(queue, elapsed_ms);
                    }
                }
            });
            handles.push(handle);
        }

        metrics.mark_workers_started();
        (Self { tx, metrics }, JobWorkerPool { handles })
    }

    /// Enqueues `job` asynchronously, applying backpressure if queue is full.
    pub async fn dispatch(&self, job: AsyncJob) -> AppResult<()> {
        let queue = job.queue_name();
        self.metrics.record_enqueued(queue);
        self.tx.send(job).await.map_err(|_| {
            self.metrics
                .record_failed(queue, "JobDispatcher", "worker channel closed", true);
            AppError::Internal(anyhow::anyhow!("Job worker channel is closed"))
        })
    }

    /// Non-blocking enqueue attempt.
    pub fn try_dispatch(&self, job: AsyncJob) -> AppResult<()> {
        let queue = job.queue_name();
        self.metrics.record_enqueued(queue);
        self.tx.try_send(job).map_err(|err| {
            self.metrics
                .record_failed(queue, "JobDispatcher", &err.to_string(), true);
            AppError::Internal(anyhow::anyhow!("Failed to enqueue async job: {err}"))
        })
    }
}

impl JobWorkerPool {
    /// Waits for all spawned workers to finish draining once all `JobDispatcher` clones are dropped.
    pub async fn join_all(self) {
        for handle in self.handles {
            let _ = handle.await;
        }
    }

    /// Aborts worker tasks immediately during forced shutdown.
    pub fn abort_all(&self) {
        for handle in &self.handles {
            handle.abort();
        }
    }
}
