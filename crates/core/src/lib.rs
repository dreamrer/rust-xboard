pub mod auth;
pub mod config;
pub mod crypto;
pub mod db;
pub mod error;
pub mod models;
pub mod ops_cli;
pub mod payments;
pub mod redis_pool;
pub mod security;
pub mod services;
pub mod settings;

use std::sync::Arc;

use sqlx::PgPool;

use crate::auth::{AuthService, JwtManager, PgAuthRepository};
use crate::config::EnvConfig;
use crate::db::{create_migration_pg_pool, create_pg_pool, run_migrations};
use crate::error::AppResult;
use crate::ops_cli::OpsCliService;
use crate::payments::PaymentGatewayRegistry;
use crate::redis_pool::RuntimeRedisCache;
use crate::services::admin::AdminService;
use crate::services::admin::store::SystemMetricsProvider;
use crate::services::admin_ops::AdminOpsService;
use crate::services::ai::AiService;
use crate::services::captcha::{CaptchaService, ReqwestCaptchaProvider};
use crate::services::client::ClientService;
use crate::services::coupon::CouponService;
use crate::services::device::DeviceStateService;
use crate::services::gift_card::GiftCardService;
use crate::services::guest::GuestService;
use crate::services::mail::MailService;
use crate::services::node_registry::NodeRegistry;
use crate::services::order::OrderService;
use crate::services::passport::{PassportService, PgRedisPassportStore};
use crate::services::payment::PaymentService;
use crate::services::plan::PlanService;
use crate::services::server::ServerNodeService;
use crate::services::statistical::StatisticalService;
use crate::services::telegram::TelegramService;
use crate::services::ticket::TicketService;
use crate::services::traffic_reset::TrafficResetService;
use crate::services::traffic_reset_admin::TrafficResetService as AdminTrafficResetService;
use crate::services::user::UserCenterService;
use crate::settings::{SettingService, load_redis_flags_from_db};

/// Shared core application infrastructure & domain service container.
#[derive(Clone)]
pub struct CoreContext {
    pub config: EnvConfig,
    pub db: PgPool,
    pub redis: RuntimeRedisCache,
    pub settings: SettingService,
    pub ai: AiService,
    pub auth: AuthService,
    pub captcha: CaptchaService,
    pub mail: MailService,
    pub guest: GuestService,
    pub passport: PassportService,
    pub client: ClientService,
    pub devices: DeviceStateService,
    pub node_registry: NodeRegistry,
    pub server_node: ServerNodeService,
    pub plan: PlanService,
    pub coupon: CouponService,
    pub payment: PaymentService,
    pub gift_card: GiftCardService,
    pub user_center: UserCenterService,
    pub traffic_reset: TrafficResetService,
    pub traffic_reset_admin: AdminTrafficResetService,
    pub stats: StatisticalService,
    pub orders: OrderService,
    pub tickets: TicketService,
    pub admin_ops: AdminOpsService,
    pub telegram: TelegramService,
    pub admin: AdminService,
    pub ops_cli: OpsCliService,
}

impl CoreContext {
    pub async fn bootstrap(config: EnvConfig) -> AppResult<Self> {
        let db = create_pg_pool(&config).await?;
        if config.run_migrations_on_startup {
            if let Some(ref migration_url) = config.migration_database_url {
                let mig_pool = create_migration_pg_pool(migration_url).await?;
                let mig_res = run_migrations(&mig_pool).await;
                mig_pool.close().await;
                mig_res?;
            } else {
                run_migrations(&db).await?;
            }
        }

        // PostgreSQL-first startup: Redis is optional and defaults to disabled.
        // Both standalone (`REDIS_URL`) and Cluster (`REDIS_NODES`) configs are kept so admins can
        // flip the Cluster switch live. Deployments that only set REDIS_NODES stay in Cluster mode
        // until the admin panel explicitly saves `redis_cluster_enable`.
        let default_cluster = config.redis_url.is_none() && !config.redis_nodes.is_empty();
        let redis = RuntimeRedisCache::with_deployment_modes(
            config.redis_url.clone(),
            config.redis_nodes.clone(),
            config.redis_namespace.clone(),
            default_cluster,
        );
        redis.attach_db(db.clone());
        match load_redis_flags_from_db(&db, default_cluster).await {
            Ok(flags) => {
                redis.sync_from_flags(flags.enabled, flags.cluster).await;
            }
            Err(err) => {
                tracing::warn!(error = %err, "Failed to read redis_cache_enable at startup; defaulting to PostgreSQL-only mode");
            }
        }

        // Background multi-instance reconciler: syncs live `redis_cache_enable` toggles from PostgreSQL
        // every 10s without restarting and auto-recovers after transient Redis disconnects.
        {
            let db_sync = db.clone();
            let redis_sync = redis.clone();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(std::time::Duration::from_secs(10));
                interval.tick().await;
                loop {
                    interval.tick().await;
                    if let Ok(flags) = load_redis_flags_from_db(&db_sync, default_cluster).await {
                        redis_sync.sync_from_flags(flags.enabled, flags.cluster).await;
                    }
                }
            });
        }

        let settings = SettingService::new(db.clone(), redis.clone());
        let ai = AiService::new(
            db.clone(),
            settings.clone(),
            config.ai_crypto.clone(),
            config.ai_max_concurrent_streams,
        )?;

        let jwt = JwtManager::new(&config.jwt_secret, config.jwt_ttl_seconds)?;
        let auth_repo = Arc::new(PgAuthRepository::with_redis(
            db.clone(),
            settings.clone(),
            redis.clone(),
        ));
        let auth = AuthService::new(auth_repo, jwt);

        let captcha_provider = Arc::new(ReqwestCaptchaProvider::with_default_client()?);
        let captcha = CaptchaService::new(settings.clone(), captcha_provider);
        let mail = MailService::from_pg_redis(db.clone(), redis.clone(), settings.clone());

        let guest = GuestService::from_pg(db.clone(), settings.clone());
        let client = ClientService::from_pg(db.clone(), settings.clone());
        let passport_store = Arc::new(PgRedisPassportStore::new(db.clone()));
        let passport = PassportService::new(
            settings.clone(),
            captcha.clone(),
            mail.clone(),
            auth.clone(),
            passport_store,
        );

        let devices = DeviceStateService::from_pg_redis(db.clone(), redis.clone());
        let node_registry = NodeRegistry::new().with_pg_outbox(db.clone());
        node_registry.spawn_pg_outbox_listener();
        let server_node = ServerNodeService::from_pg_redis(
            db.clone(),
            redis.clone(),
            settings.clone(),
            devices.clone(),
            node_registry.clone(),
        );

        let payment_registry = PaymentGatewayRegistry::with_production_client()?;
        let plan = PlanService::from_pg(db.clone(), settings.clone());
        let coupon = CouponService::from_pg(db.clone());
        let payment = PaymentService::from_pg(db.clone(), settings.clone(), payment_registry);
        let gift_card = GiftCardService::from_pg(db.clone(), settings.clone());
        let user_center =
            UserCenterService::from_pg_redis(db.clone(), redis.clone(), settings.clone())?
                .with_auth(auth.clone());

        let traffic_reset =
            TrafficResetService::from_pg_redis(db.clone(), redis.clone(), settings.clone());
        let traffic_reset_admin =
            AdminTrafficResetService::from_pg_redis(db.clone(), redis.clone(), settings.clone());
        let stats = StatisticalService::from_pg(db.clone(), node_registry.clone());
        let orders = OrderService::from_pg(db.clone(), settings.clone(), payment.clone());
        let tickets = TicketService::from_pg_redis(
            db.clone(),
            redis.clone(),
            settings.clone(),
            mail.clone(),
        );
        let admin_ops = AdminOpsService::from_pg_redis(
            db.clone(),
            redis.clone(),
            settings.clone(),
            mail.clone(),
            traffic_reset_admin.clone(),
        );
        let telegram = TelegramService::from_pg_redis(
            db.clone(),
            redis.clone(),
            settings.clone(),
            Some(Arc::new(admin_ops.clone())),
        )?;

        let admin = AdminService::from_pg_redis(
            db.clone(),
            redis.clone(),
            settings.clone(),
            mail.clone(),
            admin_ops.clone(),
            telegram.clone(),
            stats.clone(),
            traffic_reset_admin.clone(),
            node_registry.clone(),
        )
        .with_auth(auth.clone());
        let ops_cli = OpsCliService::from_pg_redis_with_migrator(
            db.clone(),
            config.migration_database_url.clone(),
            redis.clone(),
            settings.clone(),
            telegram.clone(),
        );

        Ok(Self {
            config,
            db,
            redis,
            settings,
            ai,
            auth,
            captcha,
            mail,
            guest,
            passport,
            client,
            devices,
            node_registry,
            server_node,
            plan,
            coupon,
            payment,
            gift_card,
            user_center,
            traffic_reset,
            traffic_reset_admin,
            stats,
            orders,
            tickets,
            admin_ops,
            telegram,
            admin,
            ops_cli,
        })
    }

    /// Attaches a live `SystemMetricsProvider` (from `xboard-jobs`) to `AdminService`.
    pub fn with_system_metrics(mut self, provider: Arc<dyn SystemMetricsProvider>) -> Self {
        self.admin = self.admin.with_metrics_provider(provider);
        self
    }
}
