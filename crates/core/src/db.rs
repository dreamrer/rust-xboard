use std::time::Duration;

use sqlx::postgres::{PgPool, PgPoolOptions};
use tracing::info;

use crate::config::EnvConfig;
use crate::error::AppResult;

/// Initializes the shared PostgreSQL connection pool with production timeouts,
/// connection health verification (`test_before_acquire`), and statement/idle-in-tx guards.
pub async fn create_pg_pool(config: &EnvConfig) -> AppResult<PgPool> {
    let pool = PgPoolOptions::new()
        .max_connections(config.database_max_connections)
        .min_connections(config.database_min_connections)
        .acquire_timeout(Duration::from_secs(10))
        .idle_timeout(Duration::from_secs(600))
        .max_lifetime(Duration::from_secs(1800))
        .test_before_acquire(true)
        .after_connect(|conn, _meta| {
            Box::pin(async move {
                sqlx::raw_sql(
                    "SET application_name = 'xboard-rust'; \
                     SET statement_timeout = '25s'; \
                     SET idle_in_transaction_session_timeout = '30s';",
                )
                .execute(&mut *conn)
                .await?;
                Ok(())
            })
        })
        .connect(&config.database_url)
        .await?;

    info!(
        max_connections = config.database_max_connections,
        min_connections = config.database_min_connections,
        "PostgreSQL connection pool initialized"
    );

    Ok(pool)
}

/// Applies embedded SQLx migrations from `rust-xboard/migrations`.
pub async fn run_migrations(pool: &PgPool) -> AppResult<()> {
    sqlx::migrate!("../../migrations")
        .run(pool)
        .await
        .map_err(|err| anyhow::anyhow!("Failed to run PostgreSQL migrations: {err}"))?;

    info!("PostgreSQL migrations verified and up to date");
    Ok(())
}
