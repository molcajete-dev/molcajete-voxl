use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use tokio::net::TcpListener;
use tracing::{error, info, warn};

use molcajete_voxl::config::{CliArgs, Config};
use molcajete_voxl::server::{AppState, build_router};
use molcajete_voxl::telemetry;
use molcajete_voxl::tls::install_default_crypto_provider;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    install_default_crypto_provider();

    let args = CliArgs::parse();
    let (cfg, loaded_from) = Config::load(&args)?;
    telemetry::init_logging(cfg.log_format, &cfg.log_level);
    match &loaded_from {
        Some(path) => info!(path = %path.display(), "loaded configuration"),
        None => info!("no voxl.toml found, using defaults"),
    }
    let telemetry_handle = telemetry::start(&cfg.telemetry(), "voxl").await?;
    metrics::gauge!("molcajete_voxl_sessions_active").set(0.0);

    let state = AppState::new(cfg.shared_secret.clone());

    let reaper_state = Arc::clone(&state);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        loop {
            interval.tick().await;
            reaper_state.sessions.reap_expired().await;
        }
    });

    let mut reload = telemetry::reload_signal();
    let reload_args = args.clone();
    let reload_startup = cfg.clone();
    let reload_telemetry = telemetry_handle.clone();
    let reload_task = tokio::spawn(async move {
        while reload.changed().await.is_ok() {
            match Config::load(&reload_args) {
                Ok((next, _)) => {
                    let changed = reload_startup.restart_required_changes(&next);
                    if !changed.is_empty() {
                        warn!(
                            settings = ?changed,
                            "some changed settings require a restart to take effect"
                        );
                    }
                    if let Err(err) = reload_telemetry.set_profiling(next.profiling) {
                        warn!(error = %err, "failed to toggle profiling on reload");
                    }
                    info!(
                        profiling = reload_telemetry.profiling_enabled(),
                        "reloaded configuration"
                    );
                }
                Err(err) => {
                    error!(error = %err, "configuration reload failed; keeping current settings");
                }
            }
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
    reload_task.abort();

    Ok(())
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
