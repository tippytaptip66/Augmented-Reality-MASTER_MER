use ar_core::PlatformConfig;
use ar_database::Database;
use ar_jobs::JobBroker;
use ar_storage::build_storage;
use ar_worker::run_worker_loop;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse()?))
        .init();

    let cfg = PlatformConfig::from_env();
    let db = Database::connect(&cfg.database_url, cfg.db_max_connections).await?;
    db.migrate().await?;
    let storage = build_storage(&cfg)?;
    let broker = JobBroker::new(db.clone(), &cfg);
    let shutdown = CancellationToken::new();

    let sig_tok = shutdown.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        sig_tok.cancel();
    });

    run_worker_loop(db, storage, broker, cfg, shutdown).await;
    Ok(())
}
