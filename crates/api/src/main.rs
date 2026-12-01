use std::net::SocketAddr;
use std::time::Duration;

use anyhow::Context;
use tokio::net::TcpListener;
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;
use xboard_api::build_router;
use xboard_api::state::AppState;
use xboard_core::CoreContext;
use xboard_core::config::EnvConfig;
use xboard_jobs::JobRunner;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let env_cfg = EnvConfig::from_env()?;
    let bind_addr: SocketAddr = format!("{}:{}", env_cfg.app_host, env_cfg.app_port)
        .parse()
        .context("Invalid APP_HOST or APP_PORT")?;

    let core_ctx = CoreContext::bootstrap(env_cfg).await?;
    let mut job_runner = JobRunner::new(core_ctx.clone());
    let core_ctx = core_ctx.with_system_metrics(job_runner.metrics());
    job_runner.start().await?;
    job_runner.log_ready();

    let state = AppState::from_core(core_ctx).with_job_dispatcher(job_runner.dispatcher());
    let limiter_for_gc = state.rate_limiter.clone();
    let gc_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(300));
        interval.tick().await;
        loop {
            interval.tick().await;
            limiter_for_gc.cleanup_stale();
        }
    });

    let app = build_router(state);
    let listener = TcpListener::bind(bind_addr).await?;
    info!(address = %bind_addr, "xboard-api server listening");

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;

    gc_task.abort();
    if let Err(err) = job_runner.shutdown().await {
        warn!(error = %err, "Error shutting down background job runner");
    }

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => info!("SIGINT received, draining connections and background workers"),
        _ = terminate => info!("SIGTERM received, draining connections and background workers"),
    }
}
