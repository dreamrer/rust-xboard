pub mod lock;
pub mod metrics;
pub mod queue;
pub mod tasks;

use std::sync::Arc;

use chrono::Utc;
use tokio_cron_scheduler::{Job, JobScheduler};
use tracing::{error, info};
use xboard_core::CoreContext;

use crate::lock::{DistributedLock, PgDistributedLock, run_once_per_slot};
use crate::metrics::JobMetricsRegistry;
use crate::queue::{JobDispatcher, JobExecutorDeps, JobWorkerPool};
use crate::tasks::{PgRedisJobMaintenanceStore, ScheduledTasks};

/// Production cron scheduler + async worker runtime backed by `tokio-cron-scheduler`
/// and PostgreSQL distributed locks (`onOneServer` + `withoutOverlapping`), ensuring
/// consistent locking across all replicas regardless of optional Redis cache toggles.
pub struct JobRunner {
    ctx: CoreContext,
    metrics: Arc<JobMetricsRegistry>,
    tasks: Arc<ScheduledTasks>,
    scheduler: Option<JobScheduler>,
    dispatcher: Option<JobDispatcher>,
    worker_pool: Option<JobWorkerPool>,
}

impl JobRunner {
    pub fn new(ctx: CoreContext) -> Self {
        let metrics = Arc::new(JobMetricsRegistry::new());
        let lock: Arc<dyn DistributedLock> = Arc::new(PgDistributedLock::new(ctx.db.clone()));
        let store = Arc::new(
            PgRedisJobMaintenanceStore::new(ctx.db.clone(), ctx.redis.clone())
                .with_traffic_dedup_retention_hours(ctx.config.traffic_dedup_retention_hours),
        );
        let tasks = Arc::new(ScheduledTasks::new(
            lock,
            store,
            ctx.settings.clone(),
            ctx.mail.clone(),
            ctx.telegram.clone(),
            ctx.admin_ops.clone(),
            ctx.stats.clone(),
            ctx.traffic_reset_admin.clone(),
            ctx.node_registry.clone(),
            Arc::clone(&metrics),
        ));

        Self {
            ctx,
            metrics,
            tasks,
            scheduler: None,
            dispatcher: None,
            worker_pool: None,
        }
    }

    pub fn context(&self) -> &CoreContext {
        &self.ctx
    }

    pub fn metrics(&self) -> Arc<JobMetricsRegistry> {
        Arc::clone(&self.metrics)
    }

    pub fn tasks(&self) -> Arc<ScheduledTasks> {
        Arc::clone(&self.tasks)
    }

    pub fn dispatcher(&self) -> Option<JobDispatcher> {
        self.dispatcher.clone()
    }

    pub fn log_ready(&self) {
        info!("xboard-jobs runtime initialized and ready for scheduled tasks");
    }

    /// Starts the async worker pool and registers + launches all 10 periodic cron jobs.
    pub async fn start(&mut self) -> anyhow::Result<()> {
        if self.scheduler.is_some() {
            return Ok(());
        }

        let deps = JobExecutorDeps {
            admin_ops: self.ctx.admin_ops.clone(),
            orders: Some(self.ctx.orders.clone()),
            mail: self.ctx.mail.clone(),
            telegram: self.ctx.telegram.clone(),
            node_registry: self.ctx.node_registry.clone(),
            server_node: Some(self.ctx.server_node.clone()),
            stats: self.ctx.stats.clone(),
        };
        let (dispatcher, pool) = JobDispatcher::spawn_with_pg(
            deps,
            self.ctx.db.clone(),
            Arc::clone(&self.metrics),
            4,
            3,
        )
        .await;
        self.tasks.set_dispatcher(dispatcher.clone());
        self.dispatcher = Some(dispatcher);
        self.worker_pool = Some(pool);

        let sched = build_cron_scheduler(Arc::clone(&self.tasks)).await?;
        sched.start().await?;
        self.metrics.mark_scheduler_started();
        self.tasks.touch_heartbeat(Utc::now()).await;
        self.scheduler = Some(sched);

        info!("xboard-jobs cron scheduler and PostgreSQL-backed durable async worker pool started");
        Ok(())
    }

    /// Gracefully stops the cron scheduler and drains in-flight async workers (up to 15s timeout).
    pub async fn shutdown(&mut self) -> anyhow::Result<()> {
        if let Some(mut sched) = self.scheduler.take() {
            sched.shutdown().await?;
        }
        self.dispatcher.take();
        if let Some(pool) = self.worker_pool.take() {
            pool.drain(std::time::Duration::from_secs(15)).await;
        }
        self.metrics.mark_shutdown();
        info!("xboard-jobs scheduler and worker pool stopped");
        Ok(())
    }
}

/// Slot lock TTL for every-minute (`timestamp / 60`) cron jobs: strictly exceeds the 60s slot
/// window so a delayed sibling replica firing in the final seconds of the same minute cannot re-acquire.
pub const MINUTE_SLOT_LOCK_TTL_SECS: u64 = 120;
/// Slot lock TTL for every-5-minute (`timestamp / 300`) cron jobs: strictly exceeds the 300s slot window.
pub const FIVE_MINUTE_SLOT_LOCK_TTL_SECS: u64 = 360;
/// Slot lock TTL for daily (`%Y-%m-%d`) cron jobs: covers the entire 24-hour UTC date slot.
pub const DAILY_SLOT_LOCK_TTL_SECS: u64 = 86_400;

/// Builds a `tokio_cron_scheduler::JobScheduler` containing all 10 Xboard periodic jobs
/// plus the 1-minute scheduler heartbeat.
pub async fn build_cron_scheduler(tasks: Arc<ScheduledTasks>) -> anyhow::Result<JobScheduler> {
    let sched = JobScheduler::new().await?;

    // Heartbeat every minute (`SCHEDULE_LAST_CHECK_AT`)
    {
        let t = Arc::clone(&tasks);
        sched
            .add(Job::new_async("0 * * * * *", move |_id, _l| {
                let t = Arc::clone(&t);
                Box::pin(async move {
                    t.touch_heartbeat(Utc::now()).await;
                })
            })?)
            .await?;
    }

    // 1. check:order — every minute (strict `onOneServer()` per minute slot)
    {
        let t = Arc::clone(&tasks);
        sched
            .add(Job::new_async("0 * * * * *", move |_id, _l| {
                let t = Arc::clone(&t);
                Box::pin(async move {
                    let now = Utc::now();
                    let slot = format!("slot:job:check_order:{}", now.timestamp() / 60);
                    if let Err(err) =
                        run_once_per_slot(t.lock(), &slot, MINUTE_SLOT_LOCK_TTL_SECS, || async {
                            t.run_check_order(now).await
                        })
                        .await
                    {
                        error!(error = %err, "check:order failed");
                    }
                })
            })?)
            .await?;
    }

    // 2. check:commission — every minute
    {
        let t = Arc::clone(&tasks);
        sched
            .add(Job::new_async("0 * * * * *", move |_id, _l| {
                let t = Arc::clone(&t);
                Box::pin(async move {
                    let now = Utc::now();
                    let slot = format!("slot:job:check_commission:{}", now.timestamp() / 60);
                    if let Err(err) =
                        run_once_per_slot(t.lock(), &slot, MINUTE_SLOT_LOCK_TTL_SECS, || async {
                            t.run_check_commission(now).await
                        })
                        .await
                    {
                        error!(error = %err, "check:commission failed");
                    }
                })
            })?)
            .await?;
    }

    // 3. check:ticket — every minute
    {
        let t = Arc::clone(&tasks);
        sched
            .add(Job::new_async("0 * * * * *", move |_id, _l| {
                let t = Arc::clone(&t);
                Box::pin(async move {
                    let now = Utc::now();
                    let slot = format!("slot:job:check_ticket:{}", now.timestamp() / 60);
                    if let Err(err) =
                        run_once_per_slot(t.lock(), &slot, MINUTE_SLOT_LOCK_TTL_SECS, || async {
                            t.run_check_ticket(now).await
                        })
                        .await
                    {
                        error!(error = %err, "check:ticket failed");
                    }
                })
            })?)
            .await?;
    }

    // 4. check:traffic-exceeded — every minute
    {
        let t = Arc::clone(&tasks);
        sched
            .add(Job::new_async("0 * * * * *", move |_id, _l| {
                let t = Arc::clone(&t);
                Box::pin(async move {
                    let now = Utc::now();
                    let slot = format!("slot:job:check_traffic_exceeded:{}", now.timestamp() / 60);
                    if let Err(err) =
                        run_once_per_slot(t.lock(), &slot, MINUTE_SLOT_LOCK_TTL_SECS, || async {
                            t.run_check_traffic_exceeded().await
                        })
                        .await
                    {
                        error!(error = %err, "check:traffic-exceeded failed");
                    }
                })
            })?)
            .await?;
    }

    // 5. reset:traffic — every minute
    {
        let t = Arc::clone(&tasks);
        sched
            .add(Job::new_async("0 * * * * *", move |_id, _l| {
                let t = Arc::clone(&t);
                Box::pin(async move {
                    let now = Utc::now();
                    let slot = format!("slot:job:reset_traffic:{}", now.timestamp() / 60);
                    if let Err(err) =
                        run_once_per_slot(t.lock(), &slot, MINUTE_SLOT_LOCK_TTL_SECS, || async {
                            t.run_reset_traffic(now).await
                        })
                        .await
                    {
                        error!(error = %err, "reset:traffic failed");
                    }
                })
            })?)
            .await?;
    }

    // 6. cleanup:online-status — every 5 minutes
    {
        let t = Arc::clone(&tasks);
        sched
            .add(Job::new_async("0 */5 * * * *", move |_id, _l| {
                let t = Arc::clone(&t);
                Box::pin(async move {
                    let now = Utc::now();
                    let slot = format!("slot:job:cleanup_online_status:{}", now.timestamp() / 300);
                    if let Err(err) = run_once_per_slot(
                        t.lock(),
                        &slot,
                        FIVE_MINUTE_SLOT_LOCK_TTL_SECS,
                        || async { t.run_cleanup_online_status(now).await },
                    )
                    .await
                    {
                        error!(error = %err, "cleanup:online-status failed");
                    }
                })
            })?)
            .await?;
    }

    // 7. xboard:statistics — daily 00:10 UTC
    {
        let t = Arc::clone(&tasks);
        sched
            .add(Job::new_async("0 10 0 * * *", move |_id, _l| {
                let t = Arc::clone(&t);
                Box::pin(async move {
                    let now = Utc::now();
                    let slot = format!("slot:job:daily_statistics:{}", now.format("%Y-%m-%d"));
                    if let Err(err) =
                        run_once_per_slot(t.lock(), &slot, DAILY_SLOT_LOCK_TTL_SECS, || async {
                            t.run_daily_statistics(now).await
                        })
                        .await
                    {
                        error!(error = %err, "xboard:statistics failed");
                    }
                })
            })?)
            .await?;
    }

    // 8. send:remindMail — daily 11:30 UTC
    {
        let t = Arc::clone(&tasks);
        sched
            .add(Job::new_async("0 30 11 * * *", move |_id, _l| {
                let t = Arc::clone(&t);
                Box::pin(async move {
                    let now = Utc::now();
                    let slot = format!("slot:job:send_remind:{}", now.format("%Y-%m-%d"));
                    if let Err(err) =
                        run_once_per_slot(t.lock(), &slot, DAILY_SLOT_LOCK_TTL_SECS, || async {
                            t.run_send_remind(now).await
                        })
                        .await
                    {
                        error!(error = %err, "send:remindMail failed");
                    }
                })
            })?)
            .await?;
    }

    // 9. reset:log — daily 00:00 UTC
    {
        let t = Arc::clone(&tasks);
        sched
            .add(Job::new_async("0 0 0 * * *", move |_id, _l| {
                let t = Arc::clone(&t);
                Box::pin(async move {
                    let now = Utc::now();
                    let slot = format!("slot:job:reset_log:{}", now.format("%Y-%m-%d"));
                    if let Err(err) =
                        run_once_per_slot(t.lock(), &slot, DAILY_SLOT_LOCK_TTL_SECS, || async {
                            t.run_reset_log(now).await
                        })
                        .await
                    {
                        error!(error = %err, "reset:log failed");
                    }
                })
            })?)
            .await?;
    }

    // 10. check:server — every 5 minutes
    {
        let t = Arc::clone(&tasks);
        sched
            .add(Job::new_async("0 */5 * * * *", move |_id, _l| {
                let t = Arc::clone(&t);
                Box::pin(async move {
                    let now = Utc::now();
                    let slot = format!("slot:job:check_server:{}", now.timestamp() / 300);
                    if let Err(err) = run_once_per_slot(
                        t.lock(),
                        &slot,
                        FIVE_MINUTE_SLOT_LOCK_TTL_SECS,
                        || async { t.run_check_server(now).await },
                    )
                    .await
                    {
                        error!(error = %err, "check:server failed");
                    }
                })
            })?)
            .await?;
    }

    Ok(sched)
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::{Arc, Mutex};

    use chrono::{DateTime, Duration, Utc};
    use serde_json::{Value, json};
    use tokio::sync::mpsc;
    use uuid::Uuid;
    use xboard_core::error::{AppError, AppResult};
    use xboard_core::models::{Order, Plan, Stat, StatUser, Ticket, TicketMessage, TrafficResetLog, User};
    use xboard_core::services::admin::dto::FailedJobsQuery;
    use xboard_core::services::admin::store::SystemMetricsProvider;
    use xboard_core::services::admin_ops::{
        AdminOpsService, AdminOpsStore, CommissionPayoutEntry, NewAssignedOrder,
    };
    use xboard_core::services::mail::{CustomMailTemplate, MailService, MailStore, MailTransport};
    use xboard_core::services::node_registry::NodeRegistry;
    use xboard_core::services::statistical::{
        DailyStatAggregate, DashboardAggregateSnapshot, ServerRankItemDto, StatisticalService,
        StatisticalStore,
    };
    use xboard_core::services::telegram::{
        TelegramBotCommand, TelegramBotInfo, TelegramService, TelegramStore, TelegramTransport,
    };
    use xboard_core::services::traffic_reset_admin::{
        NewTrafficResetLog, TrafficResetLogFilter, TrafficResetLogRowWithEmail,
        TrafficResetService as AdminTrafficResetService, TrafficResetStatsDto, TrafficResetStore,
    };
    use xboard_core::settings::{SettingService, SettingStore};

    use crate::build_cron_scheduler;
    use crate::lock::{DistributedLock, InMemoryDistributedLock};
    use crate::metrics::JobMetricsRegistry;
    use crate::queue::{AsyncJob, JobDispatcher, JobExecutorDeps};
    use crate::tasks::{
        BoxFuture, JobMaintenanceStore, LogCleanupSummary, OfflineServerInfo, RemindUser,
        ScheduledTasks, TrafficExceededUser,
    };

    #[derive(Default)]
    struct MockMailTransport {
        sent: Mutex<Vec<(String, String)>>,
    }

    impl MailTransport for MockMailTransport {
        fn send_html<'a>(
            &'a self,
            to_email: &'a str,
            subject: &'a str,
            _html_body: &'a str,
        ) -> BoxFuture<'a, Result<(), String>> {
            let to = to_email.to_string();
            let subj = subject.to_string();
            Box::pin(async move {
                self.sent.lock().unwrap().push((to, subj));
                Ok(())
            })
        }
    }

    #[derive(Default)]
    struct MockMailStore;

    impl MailStore for MockMailStore {
        fn get_custom_template(
            &self,
            _template_name: &str,
        ) -> BoxFuture<'_, AppResult<Option<CustomMailTemplate>>> {
            Box::pin(async { Ok(None) })
        }

        fn record_mail_log<'a>(
            &'a self,
            _email: &'a str,
            _subject: &'a str,
            _template_name: &'a str,
            _error: Option<&'a str>,
        ) -> BoxFuture<'a, AppResult<()>> {
            Box::pin(async { Ok(()) })
        }
    }

    struct MockSettingStore {
        entries: Mutex<HashMap<String, Option<String>>>,
    }

    impl MockSettingStore {
        fn new(entries: HashMap<String, String>) -> Self {
            let map = entries
                .into_iter()
                .map(|(k, v)| (k.to_ascii_lowercase(), Some(v)))
                .collect();
            Self {
                entries: Mutex::new(map),
            }
        }
    }

    impl SettingStore for MockSettingStore {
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
            let map = self.entries.lock().unwrap().clone();
            Box::pin(async move { Ok(map) })
        }

        fn upsert_entries(
            &self,
            entries: &[(String, Option<String>)],
        ) -> BoxFuture<'_, AppResult<()>> {
            let mut map = self.entries.lock().unwrap();
            for (k, v) in entries {
                map.insert(k.to_ascii_lowercase(), v.clone());
            }
            Box::pin(async { Ok(()) })
        }

        fn delete_entry(&self, name: &str) -> BoxFuture<'_, AppResult<()>> {
            self.entries
                .lock()
                .unwrap()
                .remove(&name.to_ascii_lowercase());
            Box::pin(async { Ok(()) })
        }
    }

    #[derive(Default)]
    struct MockTelegramTransport {
        messages: Mutex<Vec<(i64, String)>>,
    }

    impl TelegramTransport for MockTelegramTransport {
        fn get_me<'a>(&'a self, _bot_token: &'a str) -> BoxFuture<'a, AppResult<TelegramBotInfo>> {
            Box::pin(async {
                Ok(TelegramBotInfo {
                    id: 12345,
                    username: "xboard_test_bot".into(),
                    first_name: Some("XBoard".into()),
                })
            })
        }

        fn set_webhook<'a>(
            &'a self,
            _bot_token: &'a str,
            _webhook_url: &'a str,
        ) -> BoxFuture<'a, AppResult<()>> {
            Box::pin(async { Ok(()) })
        }

        fn set_my_commands<'a>(
            &'a self,
            _bot_token: &'a str,
            _commands: &'a [TelegramBotCommand],
        ) -> BoxFuture<'a, AppResult<()>> {
            Box::pin(async { Ok(()) })
        }

        fn send_message<'a>(
            &'a self,
            _bot_token: &'a str,
            chat_id: i64,
            text: &'a str,
            _parse_mode: Option<&'a str>,
        ) -> BoxFuture<'a, AppResult<()>> {
            let txt = text.to_string();
            Box::pin(async move {
                self.messages.lock().unwrap().push((chat_id, txt));
                Ok(())
            })
        }

        fn approve_chat_join_request<'a>(
            &'a self,
            _bot_token: &'a str,
            _chat_id: i64,
            _user_id: i64,
        ) -> BoxFuture<'a, AppResult<()>> {
            Box::pin(async { Ok(()) })
        }

        fn decline_chat_join_request<'a>(
            &'a self,
            _bot_token: &'a str,
            _chat_id: i64,
            _user_id: i64,
        ) -> BoxFuture<'a, AppResult<()>> {
            Box::pin(async { Ok(()) })
        }
    }

    #[derive(Default)]
    struct MockTelegramStore {
        admin_tg_ids: Mutex<Vec<i64>>,
    }

    impl TelegramStore for MockTelegramStore {
        fn find_user_by_telegram_id(&self, _tg_id: i64) -> BoxFuture<'_, AppResult<Option<User>>> {
            Box::pin(async { Ok(None) })
        }

        fn find_user_by_token(&self, _token: &str) -> BoxFuture<'_, AppResult<Option<User>>> {
            Box::pin(async { Ok(None) })
        }

        fn set_user_telegram_id(
            &self,
            _user_id: i64,
            _tg_id: Option<i64>,
        ) -> BoxFuture<'_, AppResult<()>> {
            Box::pin(async { Ok(()) })
        }

        fn list_admin_telegram_ids(
            &self,
            _include_staff: bool,
        ) -> BoxFuture<'_, AppResult<Vec<i64>>> {
            let ids = self.admin_tg_ids.lock().unwrap().clone();
            Box::pin(async move { Ok(ids) })
        }

        fn find_plan_by_id(&self, _plan_id: i64) -> BoxFuture<'_, AppResult<Option<Plan>>> {
            Box::pin(async { Ok(None) })
        }

        fn load_plugin_config(&self, _code: &str) -> BoxFuture<'_, AppResult<Option<Value>>> {
            Box::pin(async { Ok(None) })
        }
    }

    #[derive(Default)]
    struct MockAdminOpsStore {
        stale_tickets_closed: Mutex<u64>,
    }

    impl AdminOpsStore for MockAdminOpsStore {
        fn find_order_by_trade_no(
            &self,
            _trade_no: &str,
        ) -> BoxFuture<'_, AppResult<Option<Order>>> {
            Box::pin(async { Ok(None) })
        }

        fn find_user_by_email(
            &self,
            _normalized_email: &str,
        ) -> BoxFuture<'_, AppResult<Option<User>>> {
            Box::pin(async { Ok(None) })
        }

        fn find_user_by_id(&self, _user_id: i64) -> BoxFuture<'_, AppResult<Option<User>>> {
            Box::pin(async { Ok(None) })
        }

        fn find_plan_by_id(&self, _plan_id: i64) -> BoxFuture<'_, AppResult<Option<Plan>>> {
            Box::pin(async { Ok(None) })
        }

        fn has_incomplete_order(&self, _user_id: i64) -> BoxFuture<'_, AppResult<bool>> {
            Box::pin(async { Ok(false) })
        }

        fn has_valid_paid_order(&self, _user_id: i64) -> BoxFuture<'_, AppResult<bool>> {
            Box::pin(async { Ok(false) })
        }

        fn insert_assigned_order(&self, _spec: &NewAssignedOrder) -> BoxFuture<'_, AppResult<Order>> {
            Box::pin(async { Err(AppError::NotFound("mock".into())) })
        }

        fn mark_order_processing_tx(
            &self,
            _trade_no: &str,
            _callback_no: Option<&str>,
            _manual_paid: bool,
            _paid_at: DateTime<Utc>,
        ) -> BoxFuture<'_, AppResult<Option<Order>>> {
            Box::pin(async { Ok(None) })
        }

        fn open_order_tx(
            &self,
            _trade_no: &str,
            _now: DateTime<Utc>,
            _policy: xboard_core::services::admin_ops::AdminOrderOpenPolicy,
        ) -> BoxFuture<'_, AppResult<Option<(Order, User, Plan)>>> {
            Box::pin(async { Ok(None) })
        }

        fn cancel_order_tx(&self, _trade_no: &str) -> BoxFuture<'_, AppResult<bool>> {
            Box::pin(async { Ok(true) })
        }

        fn list_open_or_pending_orders(&self, _limit: i64) -> BoxFuture<'_, AppResult<Vec<Order>>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn promote_due_commissions(&self, _cutoff: DateTime<Utc>) -> BoxFuture<'_, AppResult<u64>> {
            Box::pin(async { Ok(1) })
        }

        fn list_issuing_commission_orders(
            &self,
            _limit: i64,
        ) -> BoxFuture<'_, AppResult<Vec<Order>>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn settle_single_order_commission_tx(
            &self,
            _order_id: i64,
            _payouts: &[CommissionPayoutEntry],
            _credit_to_balance: bool,
        ) -> BoxFuture<'_, AppResult<i64>> {
            Box::pin(async { Ok(0) })
        }

        fn find_ticket(&self, _ticket_id: i64) -> BoxFuture<'_, AppResult<Option<Ticket>>> {
            Box::pin(async { Ok(None) })
        }

        fn add_ticket_reply_tx(
            &self,
            _ticket_id: i64,
            _replier_user_id: i64,
            _message: &str,
            _is_admin_reply: bool,
        ) -> BoxFuture<'_, AppResult<(Ticket, TicketMessage)>> {
            Box::pin(async { Err(AppError::NotFound("mock".into())) })
        }

        fn close_ticket_admin(&self, _ticket_id: i64) -> BoxFuture<'_, AppResult<bool>> {
            Box::pin(async { Ok(true) })
        }

        fn close_stale_replied_tickets(
            &self,
            _cutoff: DateTime<Utc>,
        ) -> BoxFuture<'_, AppResult<u64>> {
            *self.stale_tickets_closed.lock().unwrap() += 2;
            Box::pin(async { Ok(2) })
        }

        fn acquire_ticket_email_throttle(&self, _user_id: i64) -> BoxFuture<'_, AppResult<bool>> {
            Box::pin(async { Ok(false) })
        }
    }

    #[derive(Default)]
    struct MockStatStore {
        daily_upserts: Mutex<Vec<DateTime<Utc>>>,
    }

    impl StatisticalStore for MockStatStore {
        fn load_dashboard_snapshot(
            &self,
            _now: DateTime<Utc>,
        ) -> BoxFuture<'_, AppResult<DashboardAggregateSnapshot>> {
            Box::pin(async { Ok(DashboardAggregateSnapshot::default()) })
        }

        fn list_daily_stats(
            &self,
            _start_at: Option<DateTime<Utc>>,
            _end_at: Option<DateTime<Utc>>,
        ) -> BoxFuture<'_, AppResult<Vec<Stat>>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn list_server_rank(
            &self,
            _start_at: DateTime<Utc>,
            _end_at: DateTime<Utc>,
            _limit: i64,
        ) -> BoxFuture<'_, AppResult<Vec<ServerRankItemDto>>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn paginate_stat_user(
            &self,
            _user_id: i64,
            _page: i64,
            _page_size: i64,
        ) -> BoxFuture<'_, AppResult<(Vec<StatUser>, i64)>> {
            Box::pin(async { Ok((Vec::new(), 0)) })
        }

        fn list_user_consumption_rank(
            &self,
            _start_at: DateTime<Utc>,
            _end_at: DateTime<Utc>,
            _limit: i64,
        ) -> BoxFuture<'_, AppResult<Vec<Value>>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn list_invite_rank(
            &self,
            _start_at: DateTime<Utc>,
            _end_at: DateTime<Utc>,
            _limit: i64,
        ) -> BoxFuture<'_, AppResult<Vec<Value>>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn load_traffic_rank(
            &self,
            _is_node: bool,
            _start_at: DateTime<Utc>,
            _end_at: DateTime<Utc>,
            _prev_start_at: DateTime<Utc>,
            _prev_end_at: DateTime<Utc>,
            _limit: i64,
        ) -> BoxFuture<'_, AppResult<Vec<(i64, String, i64, i64)>>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn aggregate_daily_stat(
            &self,
            start_at: DateTime<Utc>,
            _end_at: DateTime<Utc>,
        ) -> BoxFuture<'_, AppResult<DailyStatAggregate>> {
            Box::pin(async move {
                Ok(DailyStatAggregate {
                    record_at: start_at,
                    ..DailyStatAggregate::default()
                })
            })
        }

        fn upsert_daily_stat(&self, stat: &DailyStatAggregate) -> BoxFuture<'_, AppResult<()>> {
            self.daily_upserts.lock().unwrap().push(stat.record_at);
            Box::pin(async { Ok(()) })
        }
    }

    #[derive(Default)]
    struct MockTrafficResetStore;

    impl TrafficResetStore for MockTrafficResetStore {
        fn find_user_and_plan(
            &self,
            _user_id: i64,
        ) -> BoxFuture<'_, AppResult<Option<(User, Option<Plan>)>>> {
            Box::pin(async { Ok(None) })
        }

        fn list_due_users(
            &self,
            _now: DateTime<Utc>,
            _after_user_id: i64,
            _limit: i64,
        ) -> BoxFuture<'_, AppResult<Vec<(User, Option<Plan>)>>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn apply_reset_tx(
            &self,
            _user_id: i64,
            _now: DateTime<Utc>,
            _next_reset_at: Option<DateTime<Utc>>,
            _log: NewTrafficResetLog,
        ) -> BoxFuture<'_, AppResult<User>> {
            Box::pin(async { Err(AppError::NotFound("mock".into())) })
        }

        fn clear_user_cache(&self, _user_id: i64, _token: &str) -> BoxFuture<'_, AppResult<()>> {
            Box::pin(async { Ok(()) })
        }

        fn query_logs(
            &self,
            _filter: &TrafficResetLogFilter,
        ) -> BoxFuture<'_, AppResult<(Vec<TrafficResetLogRowWithEmail>, i64)>> {
            Box::pin(async { Ok((Vec::new(), 0)) })
        }

        fn count_stats_since(
            &self,
            _since: DateTime<Utc>,
        ) -> BoxFuture<'_, AppResult<TrafficResetStatsDto>> {
            Box::pin(async {
                Ok(TrafficResetStatsDto {
                    total_resets: 0,
                    auto_resets: 0,
                    manual_resets: 0,
                    cron_resets: 0,
                })
            })
        }

        fn list_user_history(
            &self,
            _user_id: i64,
            _limit: i64,
        ) -> BoxFuture<'_, AppResult<Vec<TrafficResetLog>>> {
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    #[derive(Default)]
    struct MockMaintenanceStore {
        pending_exceeded: Mutex<Vec<i64>>,
        exceeded_users: Mutex<Vec<TrafficExceededUser>>,
        group_servers: Mutex<HashMap<i64, Vec<i64>>>,
        expiring_users: Mutex<Vec<RemindUser>>,
        traffic_users: Mutex<Vec<RemindUser>>,
        reminded_set: Mutex<HashSet<i64>>,
        reminded_expire_set: Mutex<HashSet<i64>>,
        offline_servers: Mutex<Vec<OfflineServerInfo>>,
        heartbeat_ts: Mutex<Option<i64>>,
    }

    impl JobMaintenanceStore for MockMaintenanceStore {
        fn pop_pending_traffic_exceeded_users(
            &self,
            _limit: usize,
        ) -> BoxFuture<'_, AppResult<Vec<i64>>> {
            let mut guard = self.pending_exceeded.lock().unwrap();
            let ids = std::mem::take(&mut *guard);
            Box::pin(async move { Ok(ids) })
        }

        fn find_traffic_exceeded_users(
            &self,
            user_ids: &[i64],
        ) -> BoxFuture<'_, AppResult<Vec<TrafficExceededUser>>> {
            let set: HashSet<i64> = user_ids.iter().copied().collect();
            let found: Vec<_> = self
                .exceeded_users
                .lock()
                .unwrap()
                .iter()
                .filter(|u| set.contains(&u.id))
                .cloned()
                .collect();
            Box::pin(async move { Ok(found) })
        }

        fn find_servers_for_group(&self, group_id: i64) -> BoxFuture<'_, AppResult<Vec<i64>>> {
            let servers = self
                .group_servers
                .lock()
                .unwrap()
                .get(&group_id)
                .cloned()
                .unwrap_or_default();
            Box::pin(async move { Ok(servers) })
        }

        fn cleanup_stale_online_status(
            &self,
            _stale_before: DateTime<Utc>,
        ) -> BoxFuture<'_, AppResult<u64>> {
            Box::pin(async { Ok(3) })
        }

        fn list_expiring_remind_users(
            &self,
            _now: DateTime<Utc>,
            _within_hours: i64,
        ) -> BoxFuture<'_, AppResult<Vec<RemindUser>>> {
            let users = self.expiring_users.lock().unwrap().clone();
            Box::pin(async move { Ok(users) })
        }

        fn list_traffic_remind_users(&self) -> BoxFuture<'_, AppResult<Vec<RemindUser>>> {
            let users = self.traffic_users.lock().unwrap().clone();
            Box::pin(async move { Ok(users) })
        }

        fn check_and_mark_traffic_reminded(
            &self,
            user_id: i64,
            _ttl_secs: u64,
        ) -> BoxFuture<'_, AppResult<bool>> {
            let inserted = self.reminded_set.lock().unwrap().insert(user_id);
            Box::pin(async move { Ok(inserted) })
        }

        fn clear_traffic_reminded(&self, user_id: i64) -> BoxFuture<'_, AppResult<()>> {
            self.reminded_set.lock().unwrap().remove(&user_id);
            Box::pin(async { Ok(()) })
        }

        fn check_and_mark_expire_reminded(
            &self,
            user_id: i64,
            _ttl_secs: u64,
        ) -> BoxFuture<'_, AppResult<bool>> {
            let inserted = self.reminded_expire_set.lock().unwrap().insert(user_id);
            Box::pin(async move { Ok(inserted) })
        }

        fn clear_expire_reminded(&self, user_id: i64) -> BoxFuture<'_, AppResult<()>> {
            self.reminded_expire_set.lock().unwrap().remove(&user_id);
            Box::pin(async { Ok(()) })
        }

        fn cleanup_historical_logs(
            &self,
            _now: DateTime<Utc>,
        ) -> BoxFuture<'_, AppResult<LogCleanupSummary>> {
            Box::pin(async {
                Ok(LogCleanupSummary {
                    stat_user_deleted: 10,
                    stat_server_deleted: 5,
                    audit_log_deleted: 4,
                    mail_log_deleted: 8,
                    machine_load_deleted: 20,
                    expired_gift_cards_marked: 3,
                    ai_sessions_deleted: 0,
                })
            })
        }

        fn list_offline_servers(
            &self,
            _offline_before_ts: i64,
        ) -> BoxFuture<'_, AppResult<Vec<OfflineServerInfo>>> {
            let list = self.offline_servers.lock().unwrap().clone();
            Box::pin(async move { Ok(list) })
        }

        fn set_schedule_heartbeat(&self, unix_ts: i64) -> BoxFuture<'_, AppResult<()>> {
            *self.heartbeat_ts.lock().unwrap() = Some(unix_ts);
            Box::pin(async { Ok(()) })
        }
    }

    #[allow(clippy::type_complexity)]
    fn build_harness() -> (
        Arc<ScheduledTasks>,
        Arc<InMemoryDistributedLock>,
        Arc<MockMaintenanceStore>,
        Arc<MockMailTransport>,
        Arc<MockTelegramTransport>,
        Arc<MockStatStore>,
        NodeRegistry,
        Arc<JobMetricsRegistry>,
        JobExecutorDeps,
    ) {
        let mut settings_map = HashMap::new();
        settings_map.insert("app_name".into(), "XBoardTest".into());
        settings_map.insert("app_url".into(), "https://panel.example.com".into());
        settings_map.insert("remind_mail_enable".into(), "1".into());
        settings_map.insert("telegram_bot_enable".into(), "1".into());
        settings_map.insert("telegram_bot_token".into(), "12345:TEST_TOKEN".into());
        let settings = SettingService::with_store(
            Arc::new(MockSettingStore::new(settings_map)),
            std::time::Duration::from_secs(60),
        );

        let mail_transport = Arc::new(MockMailTransport::default());
        let mail = MailService::new(Arc::new(MockMailStore), mail_transport.clone());

        let tg_transport = Arc::new(MockTelegramTransport::default());
        let tg_store = Arc::new(MockTelegramStore::default());
        tg_store.admin_tg_ids.lock().unwrap().push(999001);
        let telegram = TelegramService::new(tg_store, tg_transport.clone(), settings.clone(), None);

        let traffic_store = Arc::new(MockTrafficResetStore);
        let traffic_reset = AdminTrafficResetService::new(traffic_store, settings.clone());

        let ops_store = Arc::new(MockAdminOpsStore::default());
        let admin_ops = AdminOpsService::new(
            ops_store,
            settings.clone(),
            mail.clone(),
            traffic_reset.clone(),
        );

        let node_registry = NodeRegistry::new();
        let stat_store = Arc::new(MockStatStore::default());
        let stats = StatisticalService::new(stat_store.clone(), node_registry.clone());

        let lock = Arc::new(InMemoryDistributedLock::new());
        let maint_store = Arc::new(MockMaintenanceStore::default());
        let metrics = Arc::new(JobMetricsRegistry::new());

        let tasks = Arc::new(ScheduledTasks::new(
            lock.clone(),
            maint_store.clone(),
            settings,
            mail.clone(),
            telegram.clone(),
            admin_ops.clone(),
            stats.clone(),
            traffic_reset,
            node_registry.clone(),
            Arc::clone(&metrics),
        ));

        let deps = JobExecutorDeps {
            admin_ops,
            orders: None,
            mail,
            telegram,
            node_registry: node_registry.clone(),
            server_node: None,
            stats,
        };

        (
            tasks,
            lock,
            maint_store,
            mail_transport,
            tg_transport,
            stat_store,
            node_registry,
            metrics,
            deps,
        )
    }

    #[tokio::test]
    async fn distributed_lock_prevents_overlap_and_checks_token_on_release() {
        let lock = InMemoryDistributedLock::new();
        let token1 = lock
            .acquire("lock:test", 60)
            .await
            .unwrap()
            .expect("first lock");
        assert!(lock.acquire("lock:test", 60).await.unwrap().is_none());

        lock.release("lock:test", "wrong-token").await.unwrap();
        assert!(lock.acquire("lock:test", 60).await.unwrap().is_none());

        lock.release("lock:test", &token1).await.unwrap();
        let token2 = lock
            .acquire("lock:test", 60)
            .await
            .unwrap()
            .expect("re-acquire");
        assert_ne!(token1, token2);
    }

    #[tokio::test]
    async fn scheduled_tasks_execute_all_10_jobs_with_ws_reminders_and_dedup() {
        let (
            tasks,
            lock,
            maint_store,
            mail_tx,
            tg_tx,
            stat_store,
            node_registry,
            metrics,
            _deps,
        ) = build_harness();
        let now = Utc::now();

        let (ws_tx, mut ws_rx) = mpsc::channel(32);
        node_registry.register_node(101, 1, ws_tx);

        let exceeded_uuid = Uuid::new_v4();
        maint_store.pending_exceeded.lock().unwrap().push(42);
        maint_store
            .exceeded_users
            .lock()
            .unwrap()
            .push(TrafficExceededUser {
                id: 42,
                uuid: exceeded_uuid,
                group_id: Some(7),
            });
        maint_store
            .group_servers
            .lock()
            .unwrap()
            .insert(7, vec![101]);

        maint_store.expiring_users.lock().unwrap().push(RemindUser {
            id: 10,
            email: "exp@example.com".into(),
            telegram_id: Some(55501),
            u: 100,
            d: 100,
            transfer_enable: 10_000,
            expired_at: Some(now + Duration::hours(12)),
        });
        maint_store.traffic_users.lock().unwrap().push(RemindUser {
            id: 11,
            email: "trf@example.com".into(),
            telegram_id: Some(55502),
            u: 4_500_000_000,
            d: 4_000_000_000,
            transfer_enable: 10_000_000_000,
            expired_at: Some(now + Duration::days(15)),
        });

        maint_store.offline_servers.lock().unwrap().extend([
            OfflineServerInfo {
                id: 101,
                server_type: "vless".into(),
                name: "HK-Online".into(),
                host: "hk1.example.com".into(),
            },
            OfflineServerInfo {
                id: 202,
                server_type: "trojan".into(),
                name: "JP-Offline".into(),
                host: "jp1.example.com".into(),
            },
        ]);

        assert!(tasks.run_check_order(now).await.unwrap().is_some());
        let comm_report = tasks.run_check_commission(now).await.unwrap().unwrap();
        assert_eq!(comm_report.auto_checked_orders, 1);
        assert_eq!(tasks.run_check_ticket(now).await.unwrap(), Some(2));
        assert_eq!(tasks.run_check_traffic_exceeded().await.unwrap(), Some(1));
        assert!(tasks.run_reset_traffic(now).await.unwrap().is_some());
        assert_eq!(tasks.run_cleanup_online_status(now).await.unwrap(), Some(3));
        assert_eq!(tasks.run_daily_statistics(now).await.unwrap(), Some(true));
        assert_eq!(stat_store.daily_upserts.lock().unwrap().len(), 1);

        let remind_first = tasks.run_send_remind(now).await.unwrap().unwrap();
        assert_eq!(remind_first.expire_emails_sent, 1);
        assert_eq!(remind_first.expire_telegram_sent, 1);
        assert_eq!(remind_first.traffic_emails_sent, 1);
        assert_eq!(remind_first.traffic_telegram_sent, 1);

        let remind_second = tasks.run_send_remind(now).await.unwrap().unwrap();
        assert_eq!(remind_second.expire_emails_sent, 0);
        assert_eq!(remind_second.expire_telegram_sent, 0);
        assert_eq!(remind_second.traffic_emails_sent, 0);
        assert_eq!(remind_second.traffic_telegram_sent, 0);

        let cleanup = tasks.run_reset_log(now).await.unwrap().unwrap();
        assert_eq!(cleanup.stat_user_deleted, 10);
        assert_eq!(cleanup.expired_gift_cards_marked, 3);

        assert_eq!(tasks.run_check_server(now).await.unwrap(), Some(1));

        let frame_raw = ws_rx.try_recv().expect("expected WS delta frame");
        let frame: Value = serde_json::from_str(&frame_raw).unwrap();
        assert_eq!(frame["event"], "sync.user.delta");
        assert_eq!(frame["data"]["action"], "remove");
        assert_eq!(frame["data"]["users"][0]["id"], 42);
        assert_eq!(frame["data"]["users"][0]["uuid"], exceeded_uuid.to_string());

        assert_eq!(mail_tx.sent.lock().unwrap().len(), 2);
        assert!(
            tg_tx
                .messages
                .lock()
                .unwrap()
                .iter()
                .any(|(chat, txt)| *chat == 999001 && txt.contains("JP-Offline"))
        );

        let held = lock
            .acquire("lock:job:check_ticket", 60)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(tasks.run_check_ticket(now).await.unwrap(), None);
        lock.release("lock:job:check_ticket", &held).await.unwrap();

        tasks.touch_heartbeat(now).await;
        metrics.mark_scheduler_started();
        let status = metrics.system_status().await;
        assert!(status.schedule);
        assert!(status.schedule_last_runtime.is_some());
        assert_eq!(
            metrics
                .failed_jobs(&FailedJobsQuery::default())
                .await
                .total,
            0
        );
    }

    #[tokio::test]
    async fn async_job_dispatcher_and_cron_scheduler_lifecycle() {
        let (tasks, _lock, _maint, _mail_tx, tg_tx, _stat, node_registry, metrics, deps) =
            build_harness();

        let (ws_tx, mut ws_rx) = mpsc::channel(32);
        node_registry.register_node(500, 1, ws_tx);

        let (dispatcher, pool) = JobDispatcher::spawn(deps, Arc::clone(&metrics), 32, 2, 2);
        dispatcher
            .dispatch(AsyncJob::SendTelegram {
                chat_id: 777,
                text: "async hello".into(),
                parse_mode: None,
            })
            .await
            .unwrap();
        dispatcher
            .dispatch(AsyncJob::NodeUserSync {
                node_ids: vec![500],
                action: "add".into(),
                users: vec![json!({ "id": 9 })],
            })
            .await
            .unwrap();

        drop(dispatcher);
        pool.join_all().await;

        assert!(
            tg_tx
                .messages
                .lock()
                .unwrap()
                .iter()
                .any(|(c, t)| *c == 777 && t == "async hello")
        );
        let ws_msg = ws_rx.try_recv().expect("expected sync.user.delta");
        assert!(ws_msg.contains("sync.user.delta"));

        let qstats = metrics.queue_stats().await;
        assert!(qstats.status);
        assert!(qstats.recent_jobs >= 2);

        let mut sched = build_cron_scheduler(tasks).await.unwrap();
        sched.start().await.unwrap();
        sched.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn async_job_redis_serialization_and_graceful_drain() {
        // 1. All AsyncJob variants must survive lossless JSON serialization for Redis queue durability
        let samples = vec![
            AsyncJob::OrderHandle {
                trade_no: "2026120100001".into(),
            },
            AsyncJob::SendEmail(xboard_core::services::mail::SendMailRequest {
                email: "user@example.com".into(),
                subject: "Welcome".into(),
                template_name: "notify".into(),
                template_vars: HashMap::from([("name".into(), "XBoard".into())]),
            }),
            AsyncJob::SendTelegram {
                chat_id: 123456,
                text: "hello".into(),
                parse_mode: Some("HTML".into()),
            },
            AsyncJob::SendTelegramAdmin {
                text: "paid".into(),
                include_staff: true,
            },
            AsyncJob::NodeUserSync {
                node_ids: vec![1, 2],
                action: "add".into(),
                users: vec![json!({"id": 7})],
            },
            AsyncJob::TrafficFetch {
                server_id: 5,
                traffic: HashMap::from([("101".into(), json!([1024, 2048]))]),
            },
            AsyncJob::StatDaily {
                target_date: Utc::now(),
            },
        ];
        for job in &samples {
            let serialized = serde_json::to_string(job).expect("AsyncJob must serialize");
            let decoded: AsyncJob =
                serde_json::from_str(&serialized).expect("AsyncJob must deserialize");
            assert_eq!(decoded.queue_name(), job.queue_name());
            assert_eq!(decoded.job_name(), job.job_name());
        }

        // 2. JobWorkerPool::drain completes cleanly even while a JobDispatcher clone is still alive
        let (_tasks, _lock, _maint, _mail_tx, tg_tx, _stat, _registry, metrics, deps) =
            build_harness();
        let (dispatcher, pool) = JobDispatcher::spawn(deps, Arc::clone(&metrics), 32, 2, 1);
        dispatcher
            .dispatch(AsyncJob::SendTelegram {
                chat_id: 888,
                text: "drain-me".into(),
                parse_mode: None,
            })
            .await
            .unwrap();

        // Keep `dispatcher` alive during `drain()` (mirrors AppState holding dispatcher at shutdown)
        let started = std::time::Instant::now();
        pool.drain(std::time::Duration::from_secs(3)).await;
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "drain() must exit immediately after draining instead of hitting timeout"
        );
        drop(dispatcher);

        assert!(
            tg_tx
                .messages
                .lock()
                .unwrap()
                .iter()
                .any(|(c, t)| *c == 888 && t == "drain-me")
        );
    }

    #[tokio::test]
    async fn reminder_cursor_pagination_and_traffic_exceeded_claim_ack_work() {
        let (tasks, _lock, maint, mail_tx, _tg_tx, _stat, registry, _metrics, _deps) =
            build_harness();
        let now = Utc::now();

        // 1. Seed 650 traffic-remind users (> PAGE_SIZE=500) and verify ALL 650 receive reminders
        //    without starving IDs above the page boundary.
        {
            let mut traffic_users = maint.traffic_users.lock().unwrap();
            traffic_users.clear();
            for id in 1..=650_i64 {
                traffic_users.push(RemindUser {
                    id,
                    email: format!("u{id}@example.com"),
                    telegram_id: None,
                    u: 850,
                    d: 0,
                    transfer_enable: 1000,
                    expired_at: None,
                });
            }
            maint.expiring_users.lock().unwrap().clear();
        }
        let summary = tasks.run_send_remind(now).await.unwrap().unwrap();
        assert_eq!(
            summary.traffic_emails_sent, 650,
            "cursor pagination must reach users past single-page boundary"
        );
        assert_eq!(mail_tx.sent.lock().unwrap().len(), 650);

        // 2. Traffic-exceeded claim-then-ack delivers WS remove delta cleanly.
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        registry.register_node(77, 1, tx);
        maint.group_servers.lock().unwrap().insert(5, vec![77]);
        let target_uuid = Uuid::new_v4();
        maint.exceeded_users.lock().unwrap().push(TrafficExceededUser {
            id: 909,
            uuid: target_uuid,
            group_id: Some(5),
        });
        maint.pending_exceeded.lock().unwrap().push(909);

        let removed = tasks.run_check_traffic_exceeded().await.unwrap().unwrap();
        assert_eq!(removed, 1);
        let frame: Value = serde_json::from_str(&rx.try_recv().expect("ws delta")).unwrap();
        assert_eq!(frame["event"], "sync.user.delta");
        assert_eq!(frame["data"]["action"], "remove");
        assert_eq!(frame["data"]["users"][0]["id"], 909);
    }

    #[test]
    fn pg_job_idle_backoff_and_retry_curves_are_bounded() {
        use crate::queue::{
            PG_POLL_INITIAL_MS, PG_POLL_MAX_MS, compute_pg_retry_backoff_secs,
            next_idle_poll_backoff_ms,
        };

        let mut poll = PG_POLL_INITIAL_MS;
        let mut seq = vec![poll];
        for _ in 0..5 {
            poll = next_idle_poll_backoff_ms(poll);
            seq.push(poll);
        }
        assert_eq!(seq, vec![500, 1000, 2000, 4000, PG_POLL_MAX_MS, PG_POLL_MAX_MS]);

        assert_eq!(compute_pg_retry_backoff_secs(1), 2.0);
        assert_eq!(compute_pg_retry_backoff_secs(2), 8.0);
        assert_eq!(compute_pg_retry_backoff_secs(3), 32.0);
        assert_eq!(compute_pg_retry_backoff_secs(4), 128.0);
        assert_eq!(compute_pg_retry_backoff_secs(5), 300.0);
    }

    #[tokio::test]
    async fn run_check_traffic_exceeded_drains_multiple_500_user_batches_in_one_tick() {
        let (tasks, _lock, maint, _mail_tx, _tg_tx, _stat, registry, _metrics, _deps) =
            build_harness();

        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        registry.register_node(88, 1, tx);
        maint.group_servers.lock().unwrap().insert(9, vec![88]);

        {
            let mut pending = maint.pending_exceeded.lock().unwrap();
            let mut exceeded = maint.exceeded_users.lock().unwrap();
            pending.clear();
            exceeded.clear();
            // Seed 1,250 pending users (3 batches: 500 + 500 + 250) with 3 exceeded across batches.
            for id in 1..=1_250_i64 {
                pending.push(id);
                if matches!(id, 10 | 600 | 1_249) {
                    exceeded.push(TrafficExceededUser {
                        id,
                        uuid: Uuid::new_v4(),
                        group_id: Some(9),
                    });
                }
            }
        }

        let removed = tasks.run_check_traffic_exceeded().await.unwrap().unwrap();
        assert_eq!(
            removed, 3,
            "all 3 exceeded users spanning 3 consecutive 500-user batches must be drained in one tick"
        );
        assert!(
            maint.pending_exceeded.lock().unwrap().is_empty(),
            "pending queue must be fully emptied"
        );

        let mut received_ids = Vec::new();
        while let Ok(raw) = rx.try_recv() {
            let frame: Value = serde_json::from_str(&raw).unwrap();
            for u in frame["data"]["users"].as_array().unwrap() {
                received_ids.push(u["id"].as_i64().unwrap());
            }
        }
        received_ids.sort_unstable();
        assert_eq!(received_ids, vec![10, 600, 1_249]);
    }

    #[tokio::test]
    async fn send_email_job_propagates_smtp_failure_for_retry_and_dead_letter() {
        struct FailingMailTransport;
        impl MailTransport for FailingMailTransport {
            fn send_html<'a>(
                &'a self,
                _to_email: &'a str,
                _subject: &'a str,
                _html_body: &'a str,
            ) -> BoxFuture<'a, Result<(), String>> {
                Box::pin(async { Err("451 temporary SMTP failure".to_string()) })
            }
        }

        let (_tasks, _lock, _maint, _mail_tx, _tg_tx, _stat, _registry, metrics, mut deps) =
            build_harness();
        deps.mail = MailService::new(
            Arc::new(MockMailStore),
            Arc::new(FailingMailTransport),
        );

        let mail_job = AsyncJob::SendEmail(xboard_core::services::mail::SendMailRequest {
            email: "fail@example.com".into(),
            subject: "Retry Check".into(),
            template_name: "notify".into(),
            template_vars: HashMap::from([("content".into(), "hello".into())]),
        });

        let err = deps
            .execute(&mail_job)
            .await
            .expect_err("SMTP delivery errors MUST bubble up as Err so async queue retries");
        assert!(format!("{err:?}").contains("451 temporary SMTP failure"));

        // Running through JobDispatcher must record a failed job after retries exhaust
        let (dispatcher, pool) = JobDispatcher::spawn(deps, Arc::clone(&metrics), 8, 1, 1);
        dispatcher.dispatch(mail_job).await.unwrap();
        drop(dispatcher);
        pool.join_all().await;

        assert_eq!(
            metrics
                .failed_jobs(&FailedJobsQuery::default())
                .await
                .total,
            1,
            "exhausted SendEmail job must be recorded as failed"
        );
    }

    #[tokio::test]
    async fn run_once_per_slot_skips_sibling_replicas_on_ok_and_releases_on_err() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use crate::lock::run_once_per_slot;

        let lock: Arc<dyn DistributedLock> = Arc::new(InMemoryDistributedLock::default());
        let runs = Arc::new(AtomicUsize::new(0));

        // 1. Replica A runs slot -> succeeds and retains lease for remainder of slot
        let r1 = {
            let runs = Arc::clone(&runs);
            run_once_per_slot(&lock, "slot:job:test:100", 55, move || async move {
                runs.fetch_add(1, Ordering::SeqCst);
                Ok::<u32, AppError>(42)
            })
            .await
            .unwrap()
        };
        assert_eq!(r1, Some(42));

        // 2. Replica B fires in the exact same slot -> skips cleanly without running work
        let r2 = {
            let runs = Arc::clone(&runs);
            run_once_per_slot(&lock, "slot:job:test:100", 55, move || async move {
                runs.fetch_add(1, Ordering::SeqCst);
                Ok::<u32, AppError>(43)
            })
            .await
            .unwrap()
        };
        assert_eq!(r2, None);
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        // 3. On Err, the slot lease is released immediately so a sibling replica can recover
        let err_res = run_once_per_slot(&lock, "slot:job:test:101", 55, || async {
            Err::<u32, AppError>(AppError::Internal(anyhow::anyhow!("transient failure")))
        })
        .await;
        assert!(err_res.is_err());

        let recovered = run_once_per_slot(&lock, "slot:job:test:101", 55, || async {
            Ok::<u32, AppError>(99)
        })
        .await
        .unwrap();
        assert_eq!(recovered, Some(99));

        // 4. Verify scheduler slot lock TTLs strictly cover their entire slot windows so a delayed
        //    sibling replica firing near the end of a slot cannot re-acquire the expired lock.
        const {
            assert!(
                crate::MINUTE_SLOT_LOCK_TTL_SECS > 60,
                "minute slot lock TTL must exceed the 60s minute window"
            );
            assert!(
                crate::FIVE_MINUTE_SLOT_LOCK_TTL_SECS > 300,
                "5-minute slot lock TTL must exceed the 300s 5-minute window"
            );
            assert!(
                crate::DAILY_SLOT_LOCK_TTL_SECS >= 86_400,
                "daily slot lock TTL must cover the full 24h day window"
            );
        }
    }

    #[tokio::test]
    async fn scheduled_reminders_enqueue_with_business_dedup_and_retry_transient_smtp_failures() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use xboard_core::services::mail::{MailService, MailTransport};

        struct FlakyMailTransport {
            attempts_per_recipient: Mutex<HashMap<String, usize>>,
            delivered: Mutex<Vec<String>>,
            total_attempts: AtomicUsize,
        }

        impl MailTransport for FlakyMailTransport {
            fn send_html<'a>(
                &'a self,
                to_email: &'a str,
                _subject: &'a str,
                _html_body: &'a str,
            ) -> BoxFuture<'a, Result<(), String>> {
                self.total_attempts.fetch_add(1, Ordering::SeqCst);
                let mut counts = self.attempts_per_recipient.lock().unwrap();
                let n = counts.entry(to_email.to_string()).or_insert(0);
                *n += 1;
                let attempt = *n;
                if attempt == 1 {
                    return Box::pin(async { Err("451 transient SMTP failure".to_string()) });
                }
                self.delivered.lock().unwrap().push(to_email.to_string());
                Box::pin(async { Ok(()) })
            }
        }

        let (tasks, _lock, maint, _mail_tx, _tg_tx, _stat, _registry, metrics, mut deps) =
            build_harness();
        let flaky = Arc::new(FlakyMailTransport {
            attempts_per_recipient: Mutex::new(HashMap::new()),
            delivered: Mutex::new(Vec::new()),
            total_attempts: AtomicUsize::new(0),
        });
        deps.mail = MailService::new(Arc::new(MockMailStore), flaky.clone());

        let now = Utc::now();
        maint.expiring_users.lock().unwrap().push(RemindUser {
            id: 701,
            email: "expiring@example.com".into(),
            telegram_id: None,
            u: 10,
            d: 10,
            transfer_enable: 1000,
            expired_at: Some(now + chrono::Duration::hours(6)),
        });
        maint.traffic_users.lock().unwrap().push(RemindUser {
            id: 702,
            email: "traffic@example.com".into(),
            telegram_id: None,
            u: 900,
            d: 0,
            transfer_enable: 1000,
            expired_at: Some(now + chrono::Duration::days(10)),
        });

        let (dispatcher, pool) = JobDispatcher::spawn(deps, Arc::clone(&metrics), 32, 2, 3);
        tasks.set_dispatcher(dispatcher.clone());

        // First run enqueues both reminders via business dedup keys
        let first = tasks.run_send_remind(now).await.unwrap().unwrap();
        assert_eq!(first.expire_emails_sent, 1);
        assert_eq!(first.traffic_emails_sent, 1);

        // Second run on the same day is deduplicated by business key without duplicate enqueues
        let second = tasks.run_send_remind(now).await.unwrap().unwrap();
        assert_eq!(second.expire_emails_sent, 0);
        assert_eq!(second.traffic_emails_sent, 0);

        drop(dispatcher);
        // Drop tasks' dispatcher reference by draining pool cleanly
        pool.drain(std::time::Duration::from_secs(5)).await;

        let delivered = flaky.delivered.lock().unwrap().clone();
        assert_eq!(
            delivered.len(),
            2,
            "both reminders must succeed after worker retries transient SMTP 451 failure"
        );
        assert!(delivered.contains(&"expiring@example.com".to_string()));
        assert!(delivered.contains(&"traffic@example.com".to_string()));
        assert_eq!(
            flaky.total_attempts.load(Ordering::SeqCst),
            4,
            "each recipient should fail attempt #1 and succeed on retry attempt #2"
        );
    }
}
