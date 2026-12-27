//! Refit single-binary entry point supporting `server`, `agent`, and
//! `self-update-helper` execution modes.

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use refit_server::agent_mode::run_agent;
use refit_server::config::{AgentConfig, ServerConfig};
use refit_server::run_server;
use tokio_util::sync::CancellationToken;
use tracing::info;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

#[derive(Debug, Parser)]
#[command(
    name = "refit",
    version,
    about = "Refit — 面向个人与自托管集群的轻量级 Docker 容器镜像更新控制平面"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the control plane HTTP/WebSocket server and local Docker engine.
    Server {
        /// Listen address (`host:port`).
        #[arg(long, env = "REFIT_ADDR", default_value = "0.0.0.0:8080")]
        addr: String,
        /// Directory for SQLite database (`refit.db`) and master key (`master.key`).
        #[arg(long, env = "REFIT_DATA_DIR", default_value = "/data")]
        data_dir: PathBuf,
    },
    /// Run as a remote host agent connecting outbound to the server WebSocket.
    Agent {
        /// Server Agent WebSocket URL (e.g. `wss://refit.example.com/api/agent/ws`).
        #[arg(long, env = "REFIT_SERVER_URL")]
        server_url: String,
        /// Host-specific bearer token issued by the Refit server.
        #[arg(long, env = "REFIT_AGENT_TOKEN")]
        token: String,
    },
    /// Transient helper mode invoked inside a sidecar container to safely
    /// replace a running `refit` server or agent container.
    SelfUpdateHelper {
        /// Name or ID of the target `refit` container to replace.
        #[arg(long)]
        target_container: String,
        /// Target image reference to pull and run.
        #[arg(long)]
        target_image: String,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_tracing();

    let cli = Cli::parse();
    let mode = cli.command.unwrap_or_else(|| Command::Server {
        addr: std::env::var("REFIT_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".to_string()),
        data_dir: PathBuf::from(
            std::env::var("REFIT_DATA_DIR").unwrap_or_else(|_| "/data".to_string()),
        ),
    });

    let shutdown = CancellationToken::new();
    spawn_shutdown_signal_handler(shutdown.clone());

    match mode {
        Command::Server { addr, data_dir } => {
            let config = ServerConfig::from_env(addr, data_dir);
            run_server(config, shutdown).await
        }
        Command::Agent { server_url, token } => {
            let config = AgentConfig { server_url, token };
            run_agent(config, shutdown).await
        }
        Command::SelfUpdateHelper {
            target_container,
            target_image,
        } => {
            info!(
                target_container = %target_container,
                target_image = %target_image,
                "starting refit self-update-helper"
            );
            refit_engine::self_update::run_self_update_helper(&target_container, &target_image)
                .await
        }
    }
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,refit=info,refit_server=info,refit_engine=info"));

    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_target(true))
        .init();
}

fn spawn_shutdown_signal_handler(shutdown: CancellationToken) {
    tokio::spawn(async move {
        let ctrl_c = async {
            let _ = tokio::signal::ctrl_c().await;
        };

        #[cfg(unix)]
        let terminate = async {
            if let Ok(mut sigterm) =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            {
                let _ = sigterm.recv().await;
            } else {
                std::future::pending::<()>().await;
            }
        };

        #[cfg(not(unix))]
        let terminate = std::future::pending::<()>();

        tokio::select! {
            _ = ctrl_c => info!("received SIGINT; shutting down gracefully"),
            _ = terminate => info!("received SIGTERM; shutting down gracefully"),
        }
        shutdown.cancel();
    });
}
