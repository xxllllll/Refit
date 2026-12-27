//! Shared Axum application state.

use std::sync::Arc;

use crate::auth::AuthManager;
use crate::config::ServerConfig;
use crate::crypto::MasterKey;
use crate::db::Database;
use crate::hub::AgentHub;
use crate::notify::Notifier;
use crate::orchestrator::Orchestrator;
use crate::scheduler::SchedulerHandle;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<ServerConfig>,
    pub db: Database,
    pub crypto: MasterKey,
    pub auth: Arc<AuthManager>,
    pub hub: AgentHub,
    pub orchestrator: Orchestrator,
    pub scheduler: SchedulerHandle,
    pub notifier: Notifier,
}
