use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::types::{HostStatus, JobRecord, JobStepLog};

/// Server-to-browser real-time push events emitted over `/api/ws`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum WsEvent {
    /// Host online state, agent version, or heartbeat latency changed.
    HostStateChanged {
        #[ts(type = "number")]
        host_id: i64,
        status: HostStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        agent_version: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional, type = "number")]
        latency_ms: Option<u64>,
    },
    /// Container list or update detection results changed for a host.
    ContainersUpdated {
        #[ts(type = "number")]
        host_id: i64,
    },
    /// A job was created, changed status, or completed.
    JobUpdated { job: JobRecord },
    /// A new structured log step was appended to a running job.
    JobLogAppended { job_id: String, step: JobStepLog },
}
