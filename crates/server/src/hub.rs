//! Agent WebSocket Hub (`RemoteExecutor` implementing `refit_engine::HostExecutor`)
//! and browser UI real-time event bus (`/api/ws`).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use async_trait::async_trait;
use axum::extract::ws::{Message, WebSocket};
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use refit_engine::{HostExecutor, ProgressSender, UpdateOptions};
use refit_protocol::rpc::{
    AgentContainerInfo, AgentToServer, ContainerDetectResult, ContainerUpdateResult,
    DEFAULT_HEARTBEAT_INTERVAL_SECS, PROTOCOL_VERSION, RegistryAuth, RpcError, RpcMethod,
    RpcResult, SelfUpdateResult, ServerToAgent,
};
use refit_protocol::{HostStatus, WsEvent};
use tokio::sync::{Mutex, RwLock, broadcast, mpsc, oneshot};
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::db::{Database, HostRow};

const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const HEARTBEAT_MISS_TIMEOUT: Duration = Duration::from_secs(DEFAULT_HEARTBEAT_INTERVAL_SECS * 3);
const DEFAULT_RPC_TIMEOUT: Duration = Duration::from_secs(120);
const EVENT_BUS_CAPACITY: usize = 512;

struct PendingRpc {
    responder: oneshot::Sender<std::result::Result<RpcResult, RpcError>>,
    progress: Option<ProgressSender>,
}

/// Active server-side state for one connected remote agent.
pub struct AgentConn {
    conn_id: Uuid,
    pub host_id: i64,
    pub host_name: String,
    pub agent_version: String,
    tx: mpsc::UnboundedSender<ServerToAgent>,
    pending: Mutex<HashMap<String, PendingRpc>>,
    latency_ms: RwLock<Option<u64>>,
    close_tx: Mutex<Option<oneshot::Sender<()>>>,
}

impl AgentConn {
    async fn latency(&self) -> Option<u64> {
        *self.latency_ms.read().await
    }

    async fn set_latency(&self, latency: Option<u64>) {
        *self.latency_ms.write().await = latency;
    }

    async fn fail_all_pending(&self, reason: &str) {
        let mut pending = self.pending.lock().await;
        for (_, entry) in pending.drain() {
            let _ = entry.responder.send(Err(RpcError {
                code: "agent_disconnected".to_string(),
                message: reason.to_string(),
            }));
        }
    }

    async fn request_close(&self) {
        if let Some(tx) = self.close_tx.lock().await.take() {
            let _ = tx.send(());
        }
    }

    /// Send an RPC request over the agent's WebSocket and await its typed response.
    pub async fn call_rpc(
        &self,
        job_id: Option<String>,
        payload: RpcMethod,
        progress: Option<ProgressSender>,
        timeout: Duration,
    ) -> Result<RpcResult> {
        let request_id = Uuid::new_v4().to_string();
        let (resp_tx, resp_rx) = oneshot::channel();

        {
            let mut pending = self.pending.lock().await;
            pending.insert(
                request_id.clone(),
                PendingRpc {
                    responder: resp_tx,
                    progress,
                },
            );
        }

        let frame = ServerToAgent::RpcRequest {
            request_id: request_id.clone(),
            job_id: job_id.or_else(|| Some(request_id.clone())),
            payload,
        };

        if self.tx.send(frame).is_err() {
            self.pending.lock().await.remove(&request_id);
            bail!("节点「{}」连接已断开，无法发送 RPC 请求", self.host_name);
        }

        match tokio::time::timeout(timeout, resp_rx).await {
            Ok(Ok(Ok(result))) => Ok(result),
            Ok(Ok(Err(rpc_err))) => bail!("远程节点执行失败 ({}): {}", rpc_err.code, rpc_err.message),
            Ok(Err(_)) => {
                self.pending.lock().await.remove(&request_id);
                bail!("节点「{}」在 RPC 执行期间断开连接", self.host_name);
            }
            Err(_) => {
                self.pending.lock().await.remove(&request_id);
                bail!(
                    "节点「{}」RPC 调用超时（{} 秒）",
                    self.host_name,
                    timeout.as_secs()
                );
            }
        }
    }
}

/// Manages active remote agent connections and broadcasts real-time UI events.
#[derive(Clone)]
pub struct AgentHub {
    conns: Arc<RwLock<HashMap<i64, Arc<AgentConn>>>>,
    events: broadcast::Sender<WsEvent>,
}

impl Default for AgentHub {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentHub {
    pub fn new() -> Self {
        let (events, _) = broadcast::channel(EVENT_BUS_CAPACITY);
        Self {
            conns: Arc::new(RwLock::new(HashMap::new())),
            events,
        }
    }

    /// Subscribe to server-to-browser real-time events (`/api/ws`).
    pub fn subscribe(&self) -> broadcast::Receiver<WsEvent> {
        self.events.subscribe()
    }

    /// Broadcast a UI event to all connected browsers.
    pub fn emit(&self, event: WsEvent) {
        let _ = self.events.send(event);
    }

    /// Snapshot current RTT latencies (ms) for all connected agents.
    pub async fn latencies(&self) -> HashMap<i64, u64> {
        let snapshot: Vec<(i64, Arc<AgentConn>)> = {
            let map = self.conns.read().await;
            map.iter().map(|(&id, c)| (id, Arc::clone(c))).collect()
        };
        let mut out = HashMap::new();
        for (id, conn) in snapshot {
            if let Some(ms) = conn.latency().await {
                out.insert(id, ms);
            }
        }
        out
    }

    pub async fn latency_for(&self, host_id: i64) -> Option<u64> {
        let conn = self.conns.read().await.get(&host_id).cloned();
        match conn {
            Some(c) => c.latency().await,
            None => None,
        }
    }

    pub async fn is_online(&self, host_id: i64) -> bool {
        self.conns.read().await.contains_key(&host_id)
    }

    pub async fn online_host_ids(&self) -> Vec<i64> {
        self.conns.read().await.keys().copied().collect()
    }

    /// Obtain a [`RemoteExecutor`] backed by an active agent WebSocket connection.
    pub async fn remote_executor(&self, host_id: i64) -> Option<RemoteExecutor> {
        self.conns
            .read()
            .await
            .get(&host_id)
            .cloned()
            .map(RemoteExecutor::new)
    }

    /// Forcefully disconnect an agent (e.g. when the host is deleted).
    pub async fn disconnect_host(&self, host_id: i64) {
        let removed = self.conns.write().await.remove(&host_id);
        if let Some(conn) = removed {
            conn.fail_all_pending("主机节点已被移除").await;
            conn.request_close().await;
        }
    }

    /// Handle an authenticated Agent WebSocket lifecycle from `Hello` handshake
    /// through heartbeats, RPC traffic, and disconnect cleanup.
    pub async fn handle_agent_socket(self, socket: WebSocket, host: HostRow, db: Database) {
        let (mut ws_sink, mut ws_stream) = socket.split();

        // 1. Wait for `Hello` handshake frame within HELLO_TIMEOUT.
        let hello = match tokio::time::timeout(HELLO_TIMEOUT, recv_agent_frame(&mut ws_stream))
            .await
        {
            Ok(Ok(Some(AgentToServer::Hello {
                protocol_version,
                agent_version,
                hostname,
                os,
                arch,
                docker_version,
            }))) => (
                protocol_version,
                agent_version,
                hostname,
                os,
                arch,
                docker_version,
            ),
            Ok(Ok(Some(other))) => {
                warn!(host_id = host.id, ?other, "agent sent unexpected first frame before Hello");
                let _ = ws_sink.send(Message::Close(None)).await;
                return;
            }
            Ok(Ok(None)) => {
                debug!(host_id = host.id, "agent closed connection before Hello");
                return;
            }
            Ok(Err(err)) => {
                warn!(host_id = host.id, error = %err, "failed to parse agent Hello frame");
                let _ = ws_sink.send(Message::Close(None)).await;
                return;
            }
            Err(_) => {
                warn!(host_id = host.id, "agent Hello handshake timed out");
                let _ = ws_sink.send(Message::Close(None)).await;
                return;
            }
        };

        let (protocol_version, agent_version, hostname, os, arch, docker_version) = hello;
        if protocol_version != PROTOCOL_VERSION {
            warn!(
                host_id = host.id,
                got = protocol_version,
                expected = PROTOCOL_VERSION,
                "rejecting agent with incompatible protocol version"
            );
            let _ = ws_sink.send(Message::Close(None)).await;
            return;
        }

        // 2. Register connection atomically (evict any older connection for this host_id).
        let (tx, mut rx) = mpsc::unbounded_channel::<ServerToAgent>();
        let (close_tx, mut close_rx) = oneshot::channel::<()>();
        let conn_id = Uuid::new_v4();
        let conn = Arc::new(AgentConn {
            conn_id,
            host_id: host.id,
            host_name: host.name.clone(),
            agent_version: agent_version.clone(),
            tx,
            pending: Mutex::new(HashMap::new()),
            latency_ms: RwLock::new(None),
            close_tx: Mutex::new(Some(close_tx)),
        });

        let previous = {
            let mut map = self.conns.write().await;
            map.insert(host.id, Arc::clone(&conn))
        };
        if let Some(old) = previous {
            info!(
                host_id = host.id,
                host_name = %host.name,
                "evicting previous active agent connection for same host"
            );
            old.fail_all_pending("新 Agent 连接已接管该节点").await;
            old.request_close().await;
        }

        // Send Welcome reply.
        let welcome = ServerToAgent::Welcome {
            host_id: host.id,
            host_name: host.name.clone(),
            server_version: env!("CARGO_PKG_VERSION").to_string(),
            heartbeat_interval_secs: DEFAULT_HEARTBEAT_INTERVAL_SECS,
        };
        if let Ok(json) = serde_json::to_string(&welcome)
            && ws_sink.send(Message::Text(json.into())).await.is_err()
        {
            self.cleanup_conn(&conn, &db).await;
            return;
        }

        if let Err(err) = db.set_host_online(host.id, Some(&agent_version)).await {
            warn!(host_id = host.id, error = %err, "failed to mark host online in DB");
        }

        info!(
            host_id = host.id,
            host_name = %host.name,
            agent_version = %agent_version,
            hostname = %hostname,
            os = %os,
            arch = %arch,
            docker_version = docker_version.as_deref().unwrap_or("unknown"),
            "agent connected and registered"
        );

        self.emit(WsEvent::HostStateChanged {
            host_id: host.id,
            status: HostStatus::Online,
            agent_version: Some(agent_version.clone()),
            latency_ms: None,
        });

        // 3. Dedicated writer task forwarding queued ServerToAgent frames to WebSocket.
        let writer_handle = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut close_rx => {
                        let _ = ws_sink.send(Message::Close(None)).await;
                        break;
                    }
                    maybe_frame = rx.recv() => {
                        let Some(frame) = maybe_frame else {
                            break;
                        };
                        match serde_json::to_string(&frame) {
                            Ok(text) => {
                                if ws_sink.send(Message::Text(text.into())).await.is_err() {
                                    break;
                                }
                            }
                            Err(err) => {
                                warn!(error = %err, "failed to serialize ServerToAgent frame");
                            }
                        }
                    }
                }
            }
        });

        // 4. Reader loop with missed-heartbeat timeout.
        loop {
            match tokio::time::timeout(HEARTBEAT_MISS_TIMEOUT, recv_agent_frame(&mut ws_stream))
                .await
            {
                Ok(Ok(Some(frame))) => {
                    self.handle_agent_frame(&conn, frame, &db).await;
                }
                Ok(Ok(None)) => {
                    info!(host_id = host.id, host_name = %host.name, "agent WebSocket closed");
                    break;
                }
                Ok(Err(err)) => {
                    warn!(
                        host_id = host.id,
                        host_name = %host.name,
                        error = %err,
                        "agent WebSocket read error"
                    );
                    break;
                }
                Err(_) => {
                    warn!(
                        host_id = host.id,
                        host_name = %host.name,
                        timeout_secs = HEARTBEAT_MISS_TIMEOUT.as_secs(),
                        "agent heartbeat timeout; closing connection"
                    );
                    break;
                }
            }
        }

        // 5. Cleanup connection state and mark offline if still the active connection.
        conn.request_close().await;
        let _ = writer_handle.await;
        self.cleanup_conn(&conn, &db).await;
    }

    async fn handle_agent_frame(&self, conn: &Arc<AgentConn>, frame: AgentToServer, db: &Database) {
        match frame {
            AgentToServer::Hello { .. } => {
                debug!(host_id = conn.host_id, "ignoring duplicate Hello frame");
            }
            AgentToServer::Heartbeat {
                seq,
                sent_at,
                container_count: _,
                last_rtt_ms,
            } => {
                if let Some(rtt) = last_rtt_ms {
                    conn.set_latency(Some(rtt)).await;
                }
                if let Err(err) = db.touch_host_seen(conn.host_id).await {
                    warn!(host_id = conn.host_id, error = %err, "failed to update last_seen_at");
                }
                let _ = conn.tx.send(ServerToAgent::HeartbeatAck {
                    seq,
                    echoed_sent_at: sent_at,
                    server_time: Utc::now(),
                });
                self.emit(WsEvent::HostStateChanged {
                    host_id: conn.host_id,
                    status: HostStatus::Online,
                    agent_version: Some(conn.agent_version.clone()),
                    latency_ms: conn.latency().await,
                });
            }
            AgentToServer::JobProgress {
                request_id,
                job_id,
                step,
            } => {
                let forwarded = {
                    let pending = conn.pending.lock().await;
                    pending
                        .get(&request_id)
                        .and_then(|p| p.progress.as_ref())
                        .is_some_and(|tx| tx.send(step.clone()).is_ok())
                };

                // Fallback persistence & broadcast when RPC caller did not bind a ProgressSender.
                if !forwarded
                    && !job_id.is_empty()
                    && let Ok(Some(_)) = db.append_job_step(&job_id, &step).await
                {
                    self.emit(WsEvent::JobLogAppended { job_id, step });
                }
            }
            AgentToServer::RpcResponse {
                request_id,
                ok,
                result,
                error,
            } => {
                let entry = conn.pending.lock().await.remove(&request_id);
                let Some(entry) = entry else {
                    debug!(
                        host_id = conn.host_id,
                        request_id = %request_id,
                        "received RpcResponse for unknown or timed-out request"
                    );
                    return;
                };

                let reply = if ok {
                    match result {
                        Some(res) => Ok(res),
                        None => Err(RpcError {
                            code: "empty_result".to_string(),
                            message: "Agent 返回成功但缺少 result 载荷".to_string(),
                        }),
                    }
                } else {
                    Err(error.unwrap_or(RpcError {
                        code: "remote_error".to_string(),
                        message: "远程 Agent 返回未指定错误".to_string(),
                    }))
                };
                let _ = entry.responder.send(reply);
            }
        }
    }

    async fn cleanup_conn(&self, conn: &Arc<AgentConn>, db: &Database) {
        conn.fail_all_pending("Agent 连接已断开").await;

        let was_active = {
            let mut map = self.conns.write().await;
            if map
                .get(&conn.host_id)
                .is_some_and(|cur| cur.conn_id == conn.conn_id)
            {
                map.remove(&conn.host_id);
                true
            } else {
                false
            }
        };

        if was_active {
            if let Err(err) = db.set_host_offline(conn.host_id).await {
                warn!(host_id = conn.host_id, error = %err, "failed to mark host offline");
            }
            self.emit(WsEvent::HostStateChanged {
                host_id: conn.host_id,
                status: HostStatus::Offline,
                agent_version: Some(conn.agent_version.clone()),
                latency_ms: None,
            });
        }
    }
}

async fn recv_agent_frame(
    stream: &mut futures_util::stream::SplitStream<WebSocket>,
) -> Result<Option<AgentToServer>> {
    while let Some(msg) = stream.next().await {
        match msg.map_err(|e| anyhow!("ws receive error: {e}"))? {
            Message::Text(text) => {
                let frame: AgentToServer = serde_json::from_str(text.as_str())
                    .map_err(|e| anyhow!("invalid AgentToServer JSON frame: {e}"))?;
                return Ok(Some(frame));
            }
            Message::Binary(bin) => {
                let frame: AgentToServer = serde_json::from_slice(&bin)
                    .map_err(|e| anyhow!("invalid AgentToServer binary JSON frame: {e}"))?;
                return Ok(Some(frame));
            }
            Message::Ping(_) | Message::Pong(_) => continue,
            Message::Close(_) => return Ok(None),
        }
    }
    Ok(None)
}

/// [`HostExecutor`] implementation backed by an online reverse-connected Agent.
#[derive(Clone)]
pub struct RemoteExecutor {
    conn: Arc<AgentConn>,
}

impl RemoteExecutor {
    pub fn new(conn: Arc<AgentConn>) -> Self {
        Self { conn }
    }
}

#[async_trait]
impl HostExecutor for RemoteExecutor {
    async fn list_containers(&self) -> Result<Vec<AgentContainerInfo>> {
        match self
            .conn
            .call_rpc(None, RpcMethod::ListContainers, None, DEFAULT_RPC_TIMEOUT)
            .await?
        {
            RpcResult::Containers { containers } => Ok(containers),
            other => bail!("unexpected RpcResult for ListContainers: {other:?}"),
        }
    }

    async fn detect_updates(
        &self,
        names: Vec<String>,
        auth_by_image: HashMap<String, RegistryAuth>,
    ) -> Result<Vec<ContainerDetectResult>> {
        match self
            .conn
            .call_rpc(
                None,
                RpcMethod::DetectUpdates {
                    names,
                    auth_by_image,
                },
                None,
                Duration::from_secs(180),
            )
            .await?
        {
            RpcResult::DetectReport { results } => Ok(results),
            other => bail!("unexpected RpcResult for DetectUpdates: {other:?}"),
        }
    }

    async fn update_container(
        &self,
        name: &str,
        options: UpdateOptions,
        progress: Option<ProgressSender>,
    ) -> Result<ContainerUpdateResult> {
        // Allow ample time for image pull + health check + potential rollback.
        let timeout = Duration::from_secs(options.health_timeout_secs.saturating_add(300).max(300));
        match self
            .conn
            .call_rpc(
                None,
                RpcMethod::UpdateContainer {
                    name: name.to_string(),
                    auth: options.auth,
                    health_check: options.health_check,
                    health_timeout_secs: options.health_timeout_secs,
                    cleanup_old_image: options.cleanup_old_image,
                },
                progress,
                timeout,
            )
            .await?
        {
            RpcResult::UpdateReport { result } => Ok(result),
            other => bail!("unexpected RpcResult for UpdateContainer: {other:?}"),
        }
    }

    async fn self_update(
        &self,
        target_image: Option<String>,
        progress: Option<ProgressSender>,
    ) -> Result<SelfUpdateResult> {
        match self
            .conn
            .call_rpc(
                None,
                RpcMethod::SelfUpdate { target_image },
                progress,
                Duration::from_secs(180),
            )
            .await?
        {
            RpcResult::SelfUpdateAccepted { result } => Ok(result),
            other => bail!("unexpected RpcResult for SelfUpdate: {other:?}"),
        }
    }
}
