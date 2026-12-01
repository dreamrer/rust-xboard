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
use crate::db::{create_pg_pool, run_migrations};
use crate::error::AppResult;
use crate::ops_cli::OpsCliService;
use crate::payments::PaymentGatewayRegistry;
use crate::redis_pool::RedisPool;
use crate::services::admin::AdminService;
use crate::services::admin::store::SystemMetricsProvider;
use crate::services::admin_ops::AdminOpsService;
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
use crate::settings::SettingService;

/// Shared core application infrastructure & domain service container.
#[derive(Clone)]
pub struct CoreContext {
    pub config: EnvConfig,
    pub db: PgPool,
    pub redis: RedisPool,
    pub settings: SettingService,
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
        run_migrations(&db).await?;

        let redis = RedisPool::connect(&config.redis_url).await?;
        let settings = SettingService::new(db.clone(), redis.clone());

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
        let passport_store = Arc::new(PgRedisPassportStore::new(db.clone(), redis.clone()));
        let passport = PassportService::new(
            settings.clone(),
            captcha.clone(),
            mail.clone(),
            auth.clone(),
            passport_store,
        );

        let devices = DeviceStateService::from_pg_redis(db.clone(), redis.clone());
        let node_registry = NodeRegistry::new();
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
        let ops_cli = OpsCliService::from_pg_redis(
            db.clone(),
            redis.clone(),
            settings.clone(),
            telegram.clone(),
        );

        Ok(Self {
            config,
            db,
            redis,
            settings,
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
