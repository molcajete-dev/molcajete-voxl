use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::EnvFilter;

use molcajete_voxl::config::{CliArgs, Config};
use molcajete_voxl::server::{AppState, build_router};
use molcajete_voxl::tls::install_default_crypto_provider;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    install_default_crypto_provider();

    let cfg = Config::from_args(CliArgs::parse())?;
    init_tracing(&cfg.log_level);

    let state = AppState::new(cfg.shared_secret.clone());

    let reaper_state = Arc::clone(&state);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        loop {
            interval.tick().await;
            reaper_state.sessions.reap_expired().await;
        }
    });

    let listener = TcpListener::bind(cfg.listen).await?;
    info!(
        listen = %cfg.listen,
        shared_secret_protected = cfg.shared_secret.is_some(),
        "molcajete-voxl plugin server listening"
    );

    axum::serve(listener, build_router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

fn init_tracing(default_level: &str) {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .init();
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                let _ = sig.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
    info!("Shutdown signal received, exiting");
}
