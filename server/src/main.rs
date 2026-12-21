use std::net::SocketAddr;

use leadbuzz::config::{Config, LogFormat};
use leadbuzz::db;
use leadbuzz::jobs::{Handlers, Worker};
use leadbuzz::{AppState, router};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    let config = match Config::from_env() {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("configuration error: {err}");
            std::process::exit(1);
        }
    };

    init_tracing(config.log_format);

    let pool = match db::connect(&config.database_url).await {
        Ok(pool) => pool,
        Err(err) => {
            tracing::error!(error = %err, "failed to connect to database");
            std::process::exit(1);
        }
    };

    let applied = match db::migrate(&pool).await {
        Ok(count) => count,
        Err(err) => {
            tracing::error!(error = %err, "failed to run database migrations");
            std::process::exit(1);
        }
    };
    tracing::info!(applied, "database migrations applied");

    let bind_addr = config.bind_addr;
    let env_name = config.env.as_str();
    let listener = match TcpListener::bind(bind_addr).await {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("failed to bind {bind_addr}: {err}");
            std::process::exit(1);
        }
    };

    tracing::info!(addr = %bind_addr, env = env_name, "server listening");

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    tokio::spawn(async move {
        shutdown_signal().await;
        let _ = shutdown_tx.send(true);
    });

    let worker = Worker::new(pool.clone(), Handlers::new());
    let mut worker_shutdown = shutdown_rx.clone();
    let worker_task = tokio::spawn(async move {
        worker
            .run(async move {
                let _ = worker_shutdown.wait_for(|&stopping| stopping).await;
            })
            .await;
    });

    let app = router(AppState { config, db: pool });
    let mut server_shutdown = shutdown_rx;
    // The peer address arrives as `ConnectInfo`, which `ClientIp` reads.
    let app = app.into_make_service_with_connect_info::<SocketAddr>();
    let server_result = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = server_shutdown.wait_for(|&stopping| stopping).await;
        })
        .await;

    if let Err(err) = server_result {
        tracing::error!(error = %err, "server error");
        let _ = worker_task.await;
        std::process::exit(1);
    }

    if let Err(err) = worker_task.await {
        tracing::error!(error = %err, "worker task failed");
        std::process::exit(1);
    }
}

fn init_tracing(format: LogFormat) {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    match format {
        LogFormat::Pretty => {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .pretty()
                .try_init();
        }
        LogFormat::Json => {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .json()
                .try_init();
        }
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(err) => {
                tracing::error!(error = %err, "failed to install SIGTERM handler");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
}
