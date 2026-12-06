use ar_api::{build_app_router, build_state};
use ar_core::PlatformConfig;
use ar_database::Database;
use ar_worker::run_worker_loop;
use std::net::SocketAddr;
use tokio_util::sync::CancellationToken;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse()?))
        .init();

    let cfg = PlatformConfig::from_env();
    let db = Database::connect(&cfg.database_url, cfg.db_max_connections).await?;
    db.migrate().await?;

    let state = build_state(cfg.clone(), db.clone()).await?;
    let shutdown = CancellationToken::new();

    // Modular monolith default: run background async worker pool unless explicitly delegated to dedicated ar-worker binary.
    let embedded_worker = std::env::var("AR_EMBEDDED_WORKER")
        .map(|v| v != "false" && v != "0")
        .unwrap_or(true);
    let worker_handle = if embedded_worker {
        let s_db = state.db.clone();
        let s_st = state.storage.clone();
        let s_jobs = state.jobs.clone();
        let s_cfg = state.cfg.clone();
        let s_tok = shutdown.clone();
        Some(tokio::spawn(async move {
            run_worker_loop(s_db, s_st, s_jobs, s_cfg, s_tok).await;
        }))
    } else {
        None
    };

    let addr: SocketAddr = format!("{}:{}", cfg.host, cfg.port).parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    info!(%addr, embedded_worker, "AR Platform API listening");

    let app = build_app_router(state);
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            shutdown.cancel();
        })
        .await?;

    if let Some(h) = worker_handle {
        let _ = h.await;
    }
    Ok(())
}
