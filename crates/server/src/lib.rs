//! Refit control plane server and remote agent library.

pub mod agent_mode;
pub mod api;
pub mod auth;
pub mod config;
pub mod crypto;
pub mod db;
pub mod hub;
pub mod notify;
pub mod orchestrator;
pub mod scheduler;
pub mod state;
pub mod static_assets;

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, Result};
use refit_engine::{HostExecutor, LocalExecutor};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::auth::AuthManager;
use crate::config::ServerConfig;
use crate::crypto::MasterKey;
use crate::db::Database;
use crate::hub::AgentHub;
use crate::notify::Notifier;
use crate::orchestrator::Orchestrator;
use crate::scheduler::SchedulerHandle;
use crate::state::AppState;

/// Assemble [`AppState`] from explicit components (reused by production server and tests).
///
/// Pass `oci_client: None` in production to use the default shared OCI v2 client.
pub async fn build_app_state(
    config: ServerConfig,
    db: Database,
    crypto: MasterKey,
    local_executor: Option<Arc<dyn HostExecutor>>,
    oci_client: Option<refit_engine::oci::OciClient>,
) -> Result<AppState> {
    let auth = Arc::new(AuthManager::init(db.clone(), crypto.clone(), &config).await?);
    let hub = AgentHub::new();
    let notifier = Notifier::new();
    let mut orchestrator = Orchestrator::new(
        db.clone(),
        crypto.clone(),
        hub.clone(),
        notifier.clone(),
        local_executor,
    );
    if let Some(oci) = oci_client {
        orchestrator = orchestrator.with_oci_client(oci);
    }
    let scheduler = SchedulerHandle::new();

    Ok(AppState {
        config: Arc::new(config),
        db,
        crypto,
        auth,
        hub,
        orchestrator,
        scheduler,
        notifier,
    })
}

/// Boot and serve the Refit HTTP/WebSocket control plane until `shutdown` is cancelled.
pub async fn run_server(config: ServerConfig, shutdown: CancellationToken) -> Result<()> {
    let crypto = MasterKey::load_or_init(config.master_key.as_deref(), &config.data_dir)?;
    let db_path = config.data_dir.join("refit.db");
    let db = Database::connect(&db_path).await?;

    let local_executor: Option<Arc<dyn HostExecutor>> = match LocalExecutor::connect_local_defaults()
    {
        Ok(local) => {
            let ver = local.docker_version().await;
            info!(
                docker_version = ver.as_deref().unwrap_or("unknown"),
                "connected to local Docker daemon"
            );
            Some(Arc::new(local))
        }
        Err(err) => {
            warn!(
                error = %err,
                "local Docker daemon unavailable at startup; remote agents and lazy reconnect remain active"
            );
            None
        }
    };

    let addr = config.addr.clone();
    let state = build_app_state(config, db, crypto, local_executor, None).await?;

    state.auth.spawn_cleanup_task(shutdown.clone());
    state.scheduler.spawn(
        state.db.clone(),
        state.crypto.clone(),
        state.orchestrator.clone(),
        shutdown.clone(),
    );

    let router = api::build_router(state);
    let listener = TcpListener::bind(&addr)
        .await
        .with_context(|| format!("failed to bind server address {addr}"))?;

    info!(
        listen_addr = %listener.local_addr()?,
        version = env!("CARGO_PKG_VERSION"),
        engine_version = refit_engine::ENGINE_VERSION,
        protocol_version = refit_protocol::PROTOCOL_VERSION,
        "Refit server listening"
    );

    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown.cancelled().await;
        info!("HTTP server graceful shutdown initiated");
    })
    .await
    .context("HTTP server exited with error")?;

    Ok(())
}
