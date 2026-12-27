use std::collections::{BTreeMap, HashMap};
use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::types::{JobStatus, JobStepLog};

/// Current Agent <-> Server WebSocket RPC protocol version.
pub const PROTOCOL_VERSION: u32 = 1;

/// Default heartbeat interval negotiated during `Hello` / `Welcome` handshake.
pub const DEFAULT_HEARTBEAT_INTERVAL_SECS: u64 = 30;

/// Ephemeral registry credentials dispatched on-demand per RPC call.
///
/// Agents MUST hold this only in memory for the duration of the RPC call and
/// NEVER persist it to disk.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RegistryAuth {
    pub username: String,
    pub password: String,
}

impl fmt::Debug for RegistryAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegistryAuth")
            .field("username", &self.username)
            .field("password", &"[REDACTED]")
            .finish()
    }
}

/// RPC method payload sent from Server to Agent inside [`ServerToAgent::RpcRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "method",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RpcMethod {
    /// Enumerate local Docker containers on the agent host.
    ListContainers,
    /// Perform pull-less OCI v2 digest detection for specified (or all) containers.
    DetectUpdates {
        /// Empty means inspect all managed containers on the host.
        #[serde(default)]
        names: Vec<String>,
        /// Ephemeral registry credentials keyed by normalized image/scope reference.
        #[serde(default)]
        auth_by_image: HashMap<String, RegistryAuth>,
    },
    /// Pull, recreate with zero-loss rollback protection, and optionally prune old image.
    UpdateContainer {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        auth: Option<RegistryAuth>,
        health_check: bool,
        #[ts(type = "number")]
        health_timeout_secs: u64,
        cleanup_old_image: bool,
    },
    /// Trigger safe agent self-update via a transient `self-update-helper` container.
    SelfUpdate {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        target_image: Option<String>,
    },
}

/// Raw container facts reported by an Agent's local Docker daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AgentContainerInfo {
    pub id: String,
    pub name: String,
    pub image: String,
    pub tag: String,
    pub image_ref: String,
    pub current_digest: String,
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub compose_project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub compose_service: Option<String>,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
}

/// Per-container outcome from [`RpcMethod::DetectUpdates`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContainerDetectResult {
    pub name: String,
    pub image_ref: String,
    pub current_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub remote_digest: Option<String>,
    pub update_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub error: Option<String>,
}

/// Outcome from [`RpcMethod::UpdateContainer`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ContainerUpdateResult {
    pub name: String,
    pub from_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub to_digest: Option<String>,
    pub status: JobStatus,
    pub summary: String,
    pub old_image_removed: bool,
}

/// Outcome from [`RpcMethod::SelfUpdate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SelfUpdateResult {
    pub helper_container_id: String,
    pub target_image: String,
    pub summary: String,
}

/// Typed payload carried inside [`AgentToServer::RpcResponse`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RpcResult {
    Containers {
        containers: Vec<AgentContainerInfo>,
    },
    DetectReport {
        results: Vec<ContainerDetectResult>,
    },
    UpdateReport {
        result: ContainerUpdateResult,
    },
    SelfUpdateAccepted {
        result: SelfUpdateResult,
    },
}

/// Structured RPC failure detail returned inside [`AgentToServer::RpcResponse`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct RpcError {
    pub code: String,
    pub message: String,
}

/// Frames sent from Agent -> Server over `/api/agent/ws`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AgentToServer {
    /// Initial handshake immediately after WebSocket connection succeeds.
    Hello {
        protocol_version: u32,
        agent_version: String,
        hostname: String,
        os: String,
        arch: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        docker_version: Option<String>,
    },
    /// Periodic keepalive & health report (default every 30 seconds).
    Heartbeat {
        #[ts(type = "number")]
        seq: u64,
        sent_at: DateTime<Utc>,
        #[ts(type = "number")]
        container_count: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional, type = "number")]
        last_rtt_ms: Option<u64>,
    },
    /// Terminal reply for a Server-initiated [`ServerToAgent::RpcRequest`].
    RpcResponse {
        request_id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        result: Option<RpcResult>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        error: Option<RpcError>,
    },
    /// Streaming structured progress step emitted while an RPC request executes.
    JobProgress {
        request_id: String,
        job_id: String,
        step: JobStepLog,
    },
}

/// Frames sent from Server -> Agent over `/api/agent/ws`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ServerToAgent {
    /// Handshake acknowledgement confirming registered host identity.
    Welcome {
        #[ts(type = "number")]
        host_id: i64,
        host_name: String,
        server_version: String,
        #[ts(type = "number")]
        heartbeat_interval_secs: u64,
    },
    /// Acknowledgement for [`AgentToServer::Heartbeat`].
    HeartbeatAck {
        #[ts(type = "number")]
        seq: u64,
        echoed_sent_at: DateTime<Utc>,
        server_time: DateTime<Utc>,
    },
    /// Server-initiated command targeting this agent's Docker daemon.
    RpcRequest {
        request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        job_id: Option<String>,
        payload: RpcMethod,
    },
}
