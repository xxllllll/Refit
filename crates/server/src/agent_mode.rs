//! Remote host agent (`refit agent`) runtime:
//! - Outbound WebSocket connection with `Authorization: Bearer <token>`
//! - Exponential backoff reconnection with ±20% jitter (1s -> 30s)
//! - `Hello` / `Welcome` handshake & 30s monotonic-clock RTT heartbeats
//! - Concurrent RPC dispatch to `LocalExecutor` with streaming `JobProgress`

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use rand::Rng;
use refit_engine::{HostExecutor, LocalExecutor, UpdateOptions};
use refit_protocol::rpc::{
    AgentToServer, DEFAULT_HEARTBEAT_INTERVAL_SECS, PROTOCOL_VERSION, RpcError, RpcMethod,
    RpcResult, ServerToAgent,
};
use tokio::sync::{Mutex, mpsc};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{AUTHORIZATION, HeaderValue};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::config::AgentConfig;

const MAX_BACKOFF_SECS: u64 = 30;
const WELCOME_TIMEOUT: Duration = Duration::from_secs(15);
const CONTAINER_COUNT_REFRESH_TIMEOUT: Duration = Duration::from_secs(5);
const IN_FLIGHT_PING_TTL: Duration = Duration::from_secs(120);

/// Tracks monotonic timestamps of sent heartbeats and evicts stale unacknowledged
/// sequence numbers older than `ttl` to bound memory on flaky networks.
struct PingTracker {
    ttl: Duration,
    in_flight: HashMap<u64, Instant>,
}

impl PingTracker {
    fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            in_flight: HashMap::new(),
        }
    }

    fn record_sent(&mut self, seq: u64, now: Instant) {
        self.evict_expired(now);
        self.in_flight.insert(seq, now);
    }

    fn record_ack(&mut self, seq: u64, now: Instant) -> Option<u64> {
        self.in_flight
            .remove(&seq)
            .map(|sent| now.saturating_duration_since(sent).as_millis() as u64)
    }

    fn evict_expired(&mut self, now: Instant) {
        self.in_flight
            .retain(|_, sent| now.saturating_duration_since(*sent) <= self.ttl);
    }
}

fn spawn_container_count_refresh(
    executor: Arc<dyn HostExecutor>,
    cached_count: Arc<AtomicU64>,
    refresh_in_flight: Arc<AtomicBool>,
) {
    if refresh_in_flight
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }

    tokio::spawn(async move {
        match tokio::time::timeout(CONTAINER_COUNT_REFRESH_TIMEOUT, executor.list_containers())
            .await
        {
            Ok(Ok(list)) => {
                cached_count.store(list.len() as u64, Ordering::Relaxed);
            }
            Ok(Err(err)) => {
                debug!(error = %err, "background container count refresh failed");
            }
            Err(_) => {
                debug!(
                    timeout_secs = CONTAINER_COUNT_REFRESH_TIMEOUT.as_secs(),
                    "background container count refresh timed out"
                );
            }
        }
        refresh_in_flight.store(false, Ordering::Release);
    });
}

/// Run the remote agent against the local Docker daemon until `shutdown` is triggered.
pub async fn run_agent(config: AgentConfig, shutdown: CancellationToken) -> Result<()> {
    let local = LocalExecutor::connect_local_defaults()
        .context("无法连接宿主机 Docker 守护进程（请检查 /var/run/docker.sock 挂载与权限）")?;
    let docker_version = local.docker_version().await;
    let executor: Arc<dyn HostExecutor> = Arc::new(local);

    info!(
        server_url = %config.server_url,
        docker_version = docker_version.as_deref().unwrap_or("unknown"),
        "starting refit agent"
    );

    run_agent_with_executor(config, executor, docker_version, shutdown).await
}

/// Core agent loop decoupled from concrete `LocalExecutor` so integration tests
/// can exercise real WebSocket handshakes, heartbeats, and RPC execution cleanly.
pub async fn run_agent_with_executor(
    config: AgentConfig,
    executor: Arc<dyn HostExecutor>,
    docker_version: Option<String>,
    shutdown: CancellationToken,
) -> Result<()> {
    let mut backoff_secs: u64 = 1;

    loop {
        if shutdown.is_cancelled() {
            info!("refit agent shutting down");
            return Ok(());
        }

        let connected_at = Instant::now();
        match run_single_session(&config, &executor, docker_version.clone(), &shutdown).await {
            Ok(()) => {
                if shutdown.is_cancelled() {
                    info!("refit agent disconnected gracefully");
                    return Ok(());
                }
                warn!("agent session ended cleanly; reconnecting");
            }
            Err(err) => {
                if shutdown.is_cancelled() {
                    return Ok(());
                }
                warn!(error = %err, "agent connection error; scheduling reconnect");
            }
        }

        // Reset backoff if the previous session stayed healthy for a meaningful period.
        if connected_at.elapsed() >= Duration::from_secs(30) {
            backoff_secs = 1;
        }

        let delay = jittered_backoff(backoff_secs);
        info!(delay_ms = delay.as_millis() as u64, "waiting before agent reconnect");
        backoff_secs = (backoff_secs * 2).min(MAX_BACKOFF_SECS);

        tokio::select! {
            _ = shutdown.cancelled() => return Ok(()),
            _ = tokio::time::sleep(delay) => {}
        }
    }
}

async fn run_single_session(
    config: &AgentConfig,
    executor: &Arc<dyn HostExecutor>,
    docker_version: Option<String>,
    shutdown: &CancellationToken,
) -> Result<()> {
    let mut req = config
        .server_url
        .as_str()
        .into_client_request()
        .with_context(|| format!("invalid agent server URL: {}", config.server_url))?;
    let auth_header = HeaderValue::from_str(&format!("Bearer {}", config.token))
        .context("invalid characters in REFIT_AGENT_TOKEN")?;
    req.headers_mut().insert(AUTHORIZATION, auth_header);

    // Probe Docker daemon platform before opening the WebSocket so local daemon
    // jitter never eats into the server's 10s Hello handshake timeout.
    let platform = executor.host_platform().await;
    let platform_arch = platform.arch_with_variant();

    let (ws_stream, _) = tokio::select! {
        _ = shutdown.cancelled() => return Ok(()),
        res = connect_async(req) => res.with_context(|| format!("failed to connect to {}", config.server_url))?,
    };

    let (mut ws_sink, mut ws_stream) = ws_stream.split();

    // Send Hello handshake immediately with the Docker daemon's normalized platform.
    let hello = AgentToServer::Hello {
        protocol_version: PROTOCOL_VERSION,
        agent_version: env!("CARGO_PKG_VERSION").to_string(),
        hostname: detect_hostname(),
        os: platform.os,
        arch: platform_arch,
        docker_version,
    };
    let hello_json = serde_json::to_string(&hello)?;
    ws_sink.send(Message::Text(hello_json.into())).await?;

    // Await Welcome frame from server.
    let (host_id, host_name, heartbeat_interval_secs) =
        match tokio::time::timeout(WELCOME_TIMEOUT, recv_server_frame(&mut ws_stream)).await {
            Ok(Ok(Some(ServerToAgent::Welcome {
                host_id,
                host_name,
                server_version,
                heartbeat_interval_secs,
            }))) => {
                info!(
                    host_id,
                    host_name = %host_name,
                    server_version = %server_version,
                    heartbeat_interval_secs,
                    "agent registered with Refit server"
                );
                (
                    host_id,
                    host_name,
                    heartbeat_interval_secs.max(1),
                )
            }
            Ok(Ok(Some(other))) => bail!("expected Welcome frame, received {other:?}"),
            Ok(Ok(None)) => bail!("server closed connection during handshake"),
            Ok(Err(err)) => return Err(err),
            Err(_) => bail!("timed out waiting for server Welcome"),
        };

    // Outbound serializer channel so concurrent RPC handlers and heartbeats never contend on ws_sink.
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<AgentToServer>();
    let writer_shutdown = shutdown.clone();
    let writer_handle = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = writer_shutdown.cancelled() => {
                    let _ = ws_sink.send(Message::Close(None)).await;
                    break;
                }
                maybe_msg = out_rx.recv() => {
                    let Some(msg) = maybe_msg else {
                        break;
                    };
                    match serde_json::to_string(&msg) {
                        Ok(text) => {
                            if ws_sink.send(Message::Text(text.into())).await.is_err() {
                                break;
                            }
                        }
                        Err(err) => {
                            warn!(error = %err, "failed to serialize AgentToServer frame");
                        }
                    }
                }
            }
        }
    });

    let mut heartbeat_ticker = tokio::time::interval(Duration::from_secs(
        if heartbeat_interval_secs == 0 {
            DEFAULT_HEARTBEAT_INTERVAL_SECS
        } else {
            heartbeat_interval_secs
        },
    ));
    heartbeat_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let ping_tracker: Arc<Mutex<PingTracker>> =
        Arc::new(Mutex::new(PingTracker::new(IN_FLIGHT_PING_TTL)));
    let last_rtt_ms: Arc<Mutex<Option<u64>>> = Arc::new(Mutex::new(None));
    let cached_container_count = Arc::new(AtomicU64::new(0));
    let refresh_in_flight = Arc::new(AtomicBool::new(false));
    let mut seq: u64 = 0;

    // Kick off non-blocking container count warm-up right after registration.
    spawn_container_count_refresh(
        Arc::clone(executor),
        Arc::clone(&cached_container_count),
        Arc::clone(&refresh_in_flight),
    );

    let session_result: Result<()> = loop {
        tokio::select! {
            _ = shutdown.cancelled() => {
                break Ok(());
            }
            _ = heartbeat_ticker.tick() => {
                seq = seq.wrapping_add(1);
                let container_count = cached_container_count.load(Ordering::Relaxed);
                // Refresh container count asynchronously so heartbeat ticks never block WS I/O.
                spawn_container_count_refresh(
                    Arc::clone(executor),
                    Arc::clone(&cached_container_count),
                    Arc::clone(&refresh_in_flight),
                );
                let rtt = *last_rtt_ms.lock().await;
                ping_tracker.lock().await.record_sent(seq, Instant::now());
                if out_tx.send(AgentToServer::Heartbeat {
                    seq,
                    sent_at: Utc::now(),
                    container_count,
                    last_rtt_ms: rtt,
                }).is_err() {
                    break Err(anyhow::anyhow!("agent outbound writer channel closed"));
                }
            }
            incoming = recv_server_frame(&mut ws_stream) => {
                match incoming {
                    Ok(Some(ServerToAgent::HeartbeatAck { seq: ack_seq, .. })) => {
                        if let Some(rtt) = ping_tracker.lock().await.record_ack(ack_seq, Instant::now()) {
                            *last_rtt_ms.lock().await = Some(rtt);
                            debug!(host_id, host_name = %host_name, seq = ack_seq, rtt_ms = rtt, "received HeartbeatAck");
                        }
                    }
                    Ok(Some(ServerToAgent::RpcRequest { request_id, job_id, payload })) => {
                        let exec = Arc::clone(executor);
                        let tx = out_tx.clone();
                        tokio::spawn(async move {
                            execute_rpc(exec, tx, request_id, job_id, payload).await;
                        });
                    }
                    Ok(Some(ServerToAgent::Welcome { .. })) => {
                        debug!("ignoring duplicate Welcome frame");
                    }
                    Ok(None) => {
                        break Ok(());
                    }
                    Err(err) => {
                        break Err(err);
                    }
                }
            }
        }
    };

    drop(out_tx);
    let _ = writer_handle.await;
    session_result
}

async fn execute_rpc(
    executor: Arc<dyn HostExecutor>,
    out_tx: mpsc::UnboundedSender<AgentToServer>,
    request_id: String,
    job_id: Option<String>,
    payload: RpcMethod,
) {
    let effective_job_id = job_id.unwrap_or_else(|| request_id.clone());

    let (progress_tx, progress_task) = {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let out_tx_clone = out_tx.clone();
        let req_id_clone = request_id.clone();
        let job_id_clone = effective_job_id.clone();
        let handle = tokio::spawn(async move {
            while let Some(step) = rx.recv().await {
                if out_tx_clone
                    .send(AgentToServer::JobProgress {
                        request_id: req_id_clone.clone(),
                        job_id: job_id_clone.clone(),
                        step,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        (tx, handle)
    };

    let outcome: Result<RpcResult> = match payload {
        RpcMethod::ListContainers => executor
            .list_containers()
            .await
            .map(|containers| RpcResult::Containers { containers }),
        RpcMethod::UpdateContainer {
            name,
            auth,
            health_check,
            health_timeout_secs,
            cleanup_old_image,
        } => {
            let opts = UpdateOptions {
                auth,
                health_check,
                health_timeout_secs,
                cleanup_old_image,
            };
            executor
                .update_container(&name, opts, Some(progress_tx.clone()))
                .await
                .map(|result| RpcResult::UpdateReport { result })
        }
        RpcMethod::SelfUpdate { target_image } => executor
            .self_update(target_image, Some(progress_tx.clone()))
            .await
            .map(|result| RpcResult::SelfUpdateAccepted { result }),
    };

    // Ensure all streamed progress logs are flushed before sending RpcResponse.
    drop(progress_tx);
    let _ = progress_task.await;

    let response = match outcome {
        Ok(result) => AgentToServer::RpcResponse {
            request_id,
            ok: true,
            result: Some(result),
            error: None,
        },
        Err(err) => AgentToServer::RpcResponse {
            request_id,
            ok: false,
            result: None,
            error: Some(RpcError {
                code: "execution_failed".to_string(),
                message: err.to_string(),
            }),
        },
    };

    let _ = out_tx.send(response);
}

async fn recv_server_frame(
    stream: &mut futures_util::stream::SplitStream<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    >,
) -> Result<Option<ServerToAgent>> {
    while let Some(msg) = stream.next().await {
        match msg.context("agent WebSocket read error")? {
            Message::Text(text) => {
                let frame: ServerToAgent = serde_json::from_str(text.as_str())
                    .context("failed to decode ServerToAgent JSON frame")?;
                return Ok(Some(frame));
            }
            Message::Binary(bin) => {
                let frame: ServerToAgent = serde_json::from_slice(&bin)
                    .context("failed to decode ServerToAgent binary frame")?;
                return Ok(Some(frame));
            }
            Message::Ping(_) | Message::Pong(_) => continue,
            Message::Close(_) => return Ok(None),
            Message::Frame(_) => continue,
        }
    }
    Ok(None)
}

fn jittered_backoff(base_secs: u64) -> Duration {
    let base_ms = (base_secs * 1000) as f64;
    let factor: f64 = rand::thread_rng().gen_range(0.8..=1.2);
    Duration::from_millis((base_ms * factor).round().max(200.0) as u64)
}

fn detect_hostname() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "refit-agent".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_tracker_evicts_expired_seqs_and_computes_rtt_for_fresh_ack() {
        let base = Instant::now();
        let mut tracker = PingTracker::new(Duration::from_secs(120));

        tracker.record_sent(1, base);
        tracker.record_sent(2, base + Duration::from_secs(60));
        assert_eq!(tracker.in_flight.len(), 2);

        // At t = 125s, seq 1 (age 125s > 120s) is evicted when seq 3 is recorded;
        // seq 2 (age 65s <= 120s) stays tracked.
        let t_send_3 = base + Duration::from_secs(125);
        tracker.record_sent(3, t_send_3);
        assert!(!tracker.in_flight.contains_key(&1));
        assert!(tracker.in_flight.contains_key(&2));
        assert!(tracker.in_flight.contains_key(&3));

        // Late ack for evicted seq 1 returns None; ack for seq 3 computes exact RTT.
        assert_eq!(tracker.record_ack(1, t_send_3 + Duration::from_millis(10)), None);
        assert_eq!(
            tracker.record_ack(3, t_send_3 + Duration::from_millis(24)),
            Some(24)
        );
        assert!(!tracker.in_flight.contains_key(&3));
    }
}
