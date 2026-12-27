//! Shared protocol types for Refit control plane, Web UI, and remote agents.
//!
//! This crate is the single source of truth for:
//! - Domain enums and core snapshots ([`types`])
//! - REST API request/response DTOs ([`api`])
//! - Browser WebSocket real-time events ([`ws`])
//! - Agent <-> Server bidirectional JSON-RPC frames ([`rpc`])

pub mod api;
pub mod rpc;
pub mod types;
pub mod ws;

pub use api::*;
pub use rpc::*;
pub use types::*;
pub use ws::*;
