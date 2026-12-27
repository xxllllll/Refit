//! SQLite persistence layer for the 5 core tables (`hosts`, `containers`,
//! `registries`, `jobs`, `settings`) using bundled SQLite in WAL mode.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, Utc};
use refit_engine::ContainerDetectResult;
use refit_protocol::rpc::AgentContainerInfo;
use refit_protocol::{
    ContainerSnapshot, ContainerStatus, HostKind, HostStatus, HostSummary, JobRecord,
    JobStatus, JobStepLog, MaintenanceWindow, NotificationConfig, OverviewResponse,
    RegistryCredentialView, SettingsPayload, UpdatePolicy,
};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Row, SqlitePool};
use thiserror::Error;
use tracing::info;

use crate::crypto::{MasterKey, constant_time_eq_str, sha256_hex};

pub const LOCAL_HOST_ID: i64 = 1;
pub const SETTING_PASSWORD_HASH: &str = "auth.password_hash";
pub const SETTING_SESSION_SECRET: &str = "auth.session_secret";
pub const SETTING_SCHEDULER_CONFIG: &str = "scheduler.config";
pub const SETTING_NOTIFICATIONS_CONFIG: &str = "notifications.config";
pub const SETTING_LAST_DETECT_AT: &str = "runtime.last_detect_at";

#[derive(Debug, Error)]
pub enum DbError {
    #[error("resource not found: {0}")]
    NotFound(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("forbidden operation: {0}")]
    Forbidden(String),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl From<sqlx::Error> for DbError {
    fn from(err: sqlx::Error) -> Self {
        if let sqlx::Error::Database(ref db_err) = err
            && db_err.is_unique_violation()
        {
            return Self::Conflict(db_err.message().to_string());
        }
        Self::Other(anyhow!(err))
    }
}

/// Internal host row including authentication hash.
#[derive(Debug, Clone)]
pub struct HostRow {
    pub id: i64,
    pub name: String,
    pub kind: HostKind,
    pub status: HostStatus,
    pub token_hash: Option<String>,
    pub agent_version: Option<String>,
    pub last_seen_at: Option<DateTime<Utc>>,
}

/// Raw encrypted registry credential row.
#[derive(Debug, Clone)]
pub struct RegistryRow {
    pub id: i64,
    pub scope: String,
    pub username: String,
    pub password_ciphertext: Vec<u8>,
    pub password_nonce: Vec<u8>,
    pub key_version: i64,
    pub updated_at: DateTime<Utc>,
}

/// Stored representation of `scheduler.config` inside `settings`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredSchedulerConfig {
    schedule_cron: Option<String>,
    poll_interval_secs: u64,
    health_check_enabled: bool,
    health_timeout_secs: u64,
    cleanup_old_images: bool,
    maintenance_windows: Vec<MaintenanceWindow>,
}

/// Stored representation of `notifications.config` inside `settings`
/// (sensitive values stored as AEAD `enc:v1:...` envelopes).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredNotificationConfig {
    telegram_bot_token: Option<String>,
    telegram_chat_id: Option<String>,
    bark_url: Option<String>,
    webhook_url: Option<String>,
    webhook_secret: Option<String>,
    enabled: bool,
}

#[derive(Clone)]
pub struct Database {
    pool: SqlitePool,
}

impl Database {
    /// Open (or create) the SQLite database file at `path`, run migrations,
    /// ensure the local host exists, reset remote agents offline, and mark
    /// interrupted jobs from any previous crash/restart as failed.
    pub async fn connect(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!("failed to create database directory {}", parent.display())
            })?;
        }

        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5));

        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await
            .with_context(|| format!("failed to connect SQLite at {}", path.display()))?;

        let db = Self { pool };
        db.bootstrap().await?;
        Ok(db)
    }

    /// Create an isolated in-memory SQLite database for tests.
    pub async fn connect_in_memory() -> Result<Self> {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")?
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5));

        // Single connection ensures all queries share the same in-memory database.
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .context("failed to open in-memory SQLite")?;

        let db = Self { pool };
        db.bootstrap().await?;
        Ok(db)
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Acquire a `BEGIN IMMEDIATE` write transaction so SQLite honors `busy_timeout`
    /// instead of failing immediately with `SQLITE_BUSY` on read-to-write lock upgrades.
    async fn begin_write_tx(&self) -> Result<sqlx::Transaction<'_, sqlx::Sqlite>, sqlx::Error> {
        self.pool.begin_with("BEGIN IMMEDIATE").await
    }

    async fn bootstrap(&self) -> Result<()> {
        sqlx::migrate!("./migrations")
            .run(&self.pool)
            .await
            .context("failed to run SQLite migrations")?;

        self.ensure_local_host().await?;
        self.reset_all_agents_offline().await?;
        let cleaned = self.fail_interrupted_jobs().await?;
        if cleaned > 0 {
            info!(
                cleaned_jobs = cleaned,
                "marked interrupted pending/running jobs from previous run as failed"
            );
        }
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Hosts
    // -------------------------------------------------------------------------

    pub async fn ensure_local_host(&self) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let existing = sqlx::query("SELECT id FROM hosts WHERE id = ?1")
            .bind(LOCAL_HOST_ID)
            .fetch_optional(&self.pool)
            .await?;

        if existing.is_none() {
            sqlx::query(
                "INSERT INTO hosts (id, name, kind, status, token_hash, agent_version, last_seen_at, created_at, updated_at)
                 VALUES (?1, 'local', 'local', 'online', NULL, ?2, ?3, ?3, ?3)",
            )
            .bind(LOCAL_HOST_ID)
            .bind(env!("CARGO_PKG_VERSION"))
            .bind(&now)
            .execute(&self.pool)
            .await?;
        } else {
            sqlx::query(
                "UPDATE hosts SET status = 'online', agent_version = ?2, last_seen_at = ?3, updated_at = ?3 WHERE id = ?1",
            )
            .bind(LOCAL_HOST_ID)
            .bind(env!("CARGO_PKG_VERSION"))
            .bind(&now)
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    pub async fn reset_all_agents_offline(&self) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        sqlx::query("UPDATE hosts SET status = 'offline', updated_at = ?1 WHERE kind = 'agent'")
            .bind(&now)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_hosts(
        &self,
        latencies: &HashMap<i64, u64>,
    ) -> Result<Vec<HostSummary>, DbError> {
        let rows = sqlx::query(
            "SELECT
                h.id,
                h.name,
                h.kind,
                h.status,
                h.agent_version,
                h.last_seen_at,
                COUNT(c.name) AS container_count,
                COALESCE(SUM(CASE WHEN c.update_available = 1 THEN 1 ELSE 0 END), 0) AS update_available_count
             FROM hosts h
             LEFT JOIN containers c ON c.host_id = h.id
             GROUP BY h.id
             ORDER BY CASE WHEN h.id = 1 THEN 0 ELSE 1 END, h.name ASC",
        )
        .fetch_all(&self.pool)
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let id: i64 = row.get("id");
            out.push(HostSummary {
                id,
                name: row.get("name"),
                kind: parse_enum(row.get::<String, _>("kind"))?,
                status: parse_enum(row.get::<String, _>("status"))?,
                agent_version: row.get("agent_version"),
                latency_ms: latencies.get(&id).copied(),
                container_count: row.get::<i64, _>("container_count").max(0) as u64,
                update_available_count: row.get::<i64, _>("update_available_count").max(0) as u64,
                last_seen_at: parse_opt_dt(row.get("last_seen_at"))?,
            });
        }
        Ok(out)
    }

    pub async fn get_host(
        &self,
        id: i64,
        latency_ms: Option<u64>,
    ) -> Result<Option<HostSummary>, DbError> {
        let row = sqlx::query(
            "SELECT
                h.id,
                h.name,
                h.kind,
                h.status,
                h.agent_version,
                h.last_seen_at,
                COUNT(c.name) AS container_count,
                COALESCE(SUM(CASE WHEN c.update_available = 1 THEN 1 ELSE 0 END), 0) AS update_available_count
             FROM hosts h
             LEFT JOIN containers c ON c.host_id = h.id
             WHERE h.id = ?1
             GROUP BY h.id",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;

        match row {
            None => Ok(None),
            Some(row) => Ok(Some(HostSummary {
                id: row.get("id"),
                name: row.get("name"),
                kind: parse_enum(row.get::<String, _>("kind"))?,
                status: parse_enum(row.get::<String, _>("status"))?,
                agent_version: row.get("agent_version"),
                latency_ms,
                container_count: row.get::<i64, _>("container_count").max(0) as u64,
                update_available_count: row.get::<i64, _>("update_available_count").max(0) as u64,
                last_seen_at: parse_opt_dt(row.get("last_seen_at"))?,
            })),
        }
    }

    pub async fn get_host_row(&self, id: i64) -> Result<Option<HostRow>, DbError> {
        let row = sqlx::query(
            "SELECT id, name, kind, status, token_hash, agent_version, last_seen_at
             FROM hosts WHERE id = ?1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;

        row.map(row_to_host_row).transpose()
    }

    /// Authenticate an agent bearer token using SHA-256 lookup + constant-time digest verification.
    pub async fn find_agent_by_token(&self, token: &str) -> Result<Option<HostRow>, DbError> {
        let expected_hash = sha256_hex(token);
        let row = sqlx::query(
            "SELECT id, name, kind, status, token_hash, agent_version, last_seen_at
             FROM hosts
             WHERE kind = 'agent' AND token_hash = ?1",
        )
        .bind(&expected_hash)
        .fetch_optional(&self.pool)
        .await?;

        let Some(row) = row else {
            return Ok(None);
        };
        let host = row_to_host_row(row)?;
        let Some(stored_hash) = host.token_hash.as_deref() else {
            return Ok(None);
        };
        if constant_time_eq_str(stored_hash, &expected_hash) {
            Ok(Some(host))
        } else {
            Ok(None)
        }
    }

    pub async fn create_agent_host(
        &self,
        name: &str,
        token_hash: &str,
    ) -> Result<HostSummary, DbError> {
        let now = Utc::now().to_rfc3339();
        let res = sqlx::query(
            "INSERT INTO hosts (name, kind, status, token_hash, created_at, updated_at)
             VALUES (?1, 'agent', 'offline', ?2, ?3, ?3)",
        )
        .bind(name)
        .bind(token_hash)
        .bind(&now)
        .execute(&self.pool)
        .await?;

        let id = res.last_insert_rowid();
        self.get_host(id, None)
            .await?
            .ok_or_else(|| DbError::Other(anyhow!("created host disappeared")))
    }

    pub async fn rename_host(
        &self,
        id: i64,
        new_name: &str,
        latency_ms: Option<u64>,
    ) -> Result<HostSummary, DbError> {
        let now = Utc::now().to_rfc3339();
        let res = sqlx::query("UPDATE hosts SET name = ?1, updated_at = ?2 WHERE id = ?3")
            .bind(new_name)
            .bind(&now)
            .bind(id)
            .execute(&self.pool)
            .await?;

        if res.rows_affected() == 0 {
            return Err(DbError::NotFound(format!("host {id}")));
        }

        self.get_host(id, latency_ms)
            .await?
            .ok_or_else(|| DbError::NotFound(format!("host {id}")))
    }

    pub async fn delete_host(&self, id: i64) -> Result<(), DbError> {
        let Some(host) = self.get_host_row(id).await? else {
            return Err(DbError::NotFound(format!("host {id}")));
        };
        if host.id == LOCAL_HOST_ID || host.kind == HostKind::Local {
            return Err(DbError::Forbidden("本机节点不可删除".to_string()));
        }

        sqlx::query("DELETE FROM hosts WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn set_host_online(
        &self,
        id: i64,
        agent_version: Option<&str>,
    ) -> Result<(), DbError> {
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "UPDATE hosts
             SET status = 'online',
                 agent_version = COALESCE(?2, agent_version),
                 last_seen_at = ?3,
                 updated_at = ?3
             WHERE id = ?1",
        )
        .bind(id)
        .bind(agent_version)
        .bind(&now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn set_host_offline(&self, id: i64) -> Result<(), DbError> {
        let now = Utc::now().to_rfc3339();
        sqlx::query("UPDATE hosts SET status = 'offline', updated_at = ?2 WHERE id = ?1")
            .bind(id)
            .bind(&now)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn touch_host_seen(&self, id: i64) -> Result<(), DbError> {
        let now = Utc::now().to_rfc3339();
        sqlx::query("UPDATE hosts SET last_seen_at = ?2, updated_at = ?2 WHERE id = ?1")
            .bind(id)
            .bind(&now)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Containers
    // -------------------------------------------------------------------------

    pub async fn list_containers(
        &self,
        host_id: Option<i64>,
    ) -> Result<Vec<ContainerSnapshot>, DbError> {
        let rows = if let Some(hid) = host_id {
            sqlx::query(
                "SELECT
                    c.host_id, h.name AS host_name, c.name, c.image, c.tag,
                    c.current_digest, c.running, c.status, c.update_available,
                    c.policy, c.compose_project, c.compose_service, c.last_checked_at
                 FROM containers c
                 INNER JOIN hosts h ON h.id = c.host_id
                 WHERE c.host_id = ?1
                 ORDER BY c.compose_project ASC, c.name ASC",
            )
            .bind(hid)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query(
                "SELECT
                    c.host_id, h.name AS host_name, c.name, c.image, c.tag,
                    c.current_digest, c.running, c.status, c.update_available,
                    c.policy, c.compose_project, c.compose_service, c.last_checked_at
                 FROM containers c
                 INNER JOIN hosts h ON h.id = c.host_id
                 ORDER BY c.host_id ASC, c.compose_project ASC, c.name ASC",
            )
            .fetch_all(&self.pool)
            .await?
        };

        rows.into_iter().map(row_to_container_snapshot).collect()
    }

    pub async fn get_container(
        &self,
        host_id: i64,
        name: &str,
    ) -> Result<Option<ContainerSnapshot>, DbError> {
        let row = sqlx::query(
            "SELECT
                c.host_id, h.name AS host_name, c.name, c.image, c.tag,
                c.current_digest, c.running, c.status, c.update_available,
                c.policy, c.compose_project, c.compose_service, c.last_checked_at
             FROM containers c
             INNER JOIN hosts h ON h.id = c.host_id
             WHERE c.host_id = ?1 AND c.name = ?2",
        )
        .bind(host_id)
        .bind(name)
        .fetch_optional(&self.pool)
        .await?;

        row.map(row_to_container_snapshot).transpose()
    }

    pub async fn list_stack_containers(
        &self,
        host_id: i64,
        project: &str,
    ) -> Result<Vec<ContainerSnapshot>, DbError> {
        let rows = sqlx::query(
            "SELECT
                c.host_id, h.name AS host_name, c.name, c.image, c.tag,
                c.current_digest, c.running, c.status, c.update_available,
                c.policy, c.compose_project, c.compose_service, c.last_checked_at
             FROM containers c
             INNER JOIN hosts h ON h.id = c.host_id
             WHERE c.host_id = ?1 AND c.compose_project = ?2
             ORDER BY c.name ASC",
        )
        .bind(host_id)
        .bind(project)
        .fetch_all(&self.pool)
        .await?;

        rows.into_iter().map(row_to_container_snapshot).collect()
    }

    /// Synchronize a host's container inventory inside a single transaction while
    /// preserving each container's configured `policy` and unchanged check state.
    pub async fn sync_host_containers(
        &self,
        host_id: i64,
        items: &[AgentContainerInfo],
    ) -> Result<(), DbError> {
        let now = Utc::now().to_rfc3339();
        let mut tx = self.begin_write_tx().await?;

        let existing_rows = sqlx::query(
            "SELECT name, current_digest, remote_digest, status, update_available, policy, last_checked_at
             FROM containers WHERE host_id = ?1",
        )
        .bind(host_id)
        .fetch_all(&mut *tx)
        .await?;

        struct ExistingMeta {
            current_digest: String,
            remote_digest: Option<String>,
            status: String,
            update_available: i64,
            policy: String,
            last_checked_at: Option<String>,
        }

        let mut existing: HashMap<String, ExistingMeta> =
            HashMap::with_capacity(existing_rows.len());
        for row in existing_rows {
            let name: String = row.get("name");
            existing.insert(
                name,
                ExistingMeta {
                    current_digest: row.get("current_digest"),
                    remote_digest: row.get("remote_digest"),
                    status: row.get("status"),
                    update_available: row.get("update_available"),
                    policy: row.get("policy"),
                    last_checked_at: row.get("last_checked_at"),
                },
            );
        }

        let live_names: HashSet<&str> = items.iter().map(|c| c.name.as_str()).collect();
        for old_name in existing.keys() {
            if !live_names.contains(old_name.as_str()) {
                sqlx::query("DELETE FROM containers WHERE host_id = ?1 AND name = ?2")
                    .bind(host_id)
                    .bind(old_name)
                    .execute(&mut *tx)
                    .await?;
            }
        }

        for item in items {
            let prev = existing.get(&item.name);
            let policy = prev
                .map(|m| m.policy.as_str())
                .unwrap_or(UpdatePolicy::Monitor.as_str());

            let digest_unchanged = prev.is_some_and(|m| m.current_digest == item.current_digest);
            let (status, remote_digest, update_available, last_checked_at) =
                if let Some(m) = prev.filter(|_| digest_unchanged) {
                    (
                        m.status.clone(),
                        m.remote_digest.clone(),
                        m.update_available,
                        m.last_checked_at.clone(),
                    )
                } else {
                    (ContainerStatus::Unknown.as_str().to_string(), None, 0, None)
                };

            sqlx::query(
                "INSERT INTO containers (
                    host_id, name, image, tag, current_digest, remote_digest,
                    running, status, update_available, policy,
                    compose_project, compose_service, last_checked_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                 ON CONFLICT(host_id, name) DO UPDATE SET
                    image = excluded.image,
                    tag = excluded.tag,
                    current_digest = excluded.current_digest,
                    remote_digest = excluded.remote_digest,
                    running = excluded.running,
                    status = excluded.status,
                    update_available = excluded.update_available,
                    policy = excluded.policy,
                    compose_project = excluded.compose_project,
                    compose_service = excluded.compose_service,
                    last_checked_at = excluded.last_checked_at,
                    updated_at = excluded.updated_at",
            )
            .bind(host_id)
            .bind(&item.name)
            .bind(&item.image)
            .bind(&item.tag)
            .bind(&item.current_digest)
            .bind(remote_digest)
            .bind(if item.running { 1i64 } else { 0i64 })
            .bind(status)
            .bind(update_available)
            .bind(policy)
            .bind(&item.compose_project)
            .bind(&item.compose_service)
            .bind(last_checked_at)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(())
    }

    /// Persist OCI detection outcomes for a host inside a single transaction.
    pub async fn apply_detect_results(
        &self,
        host_id: i64,
        results: &[ContainerDetectResult],
        checked_at: DateTime<Utc>,
    ) -> Result<(), DbError> {
        let ts = checked_at.to_rfc3339();
        let mut tx = self.begin_write_tx().await?;

        for res in results {
            let status = if res.error.is_some() {
                ContainerStatus::Failed
            } else if res.update_available {
                ContainerStatus::UpdateAvailable
            } else {
                ContainerStatus::UpToDate
            };

            sqlx::query(
                "UPDATE containers
                 SET current_digest = CASE WHEN ?3 != '' THEN ?3 ELSE current_digest END,
                     remote_digest = ?4,
                     update_available = ?5,
                     status = ?6,
                     last_checked_at = ?7,
                     updated_at = ?7
                 WHERE host_id = ?1 AND name = ?2",
            )
            .bind(host_id)
            .bind(&res.name)
            .bind(&res.current_digest)
            .bind(&res.remote_digest)
            .bind(if res.update_available { 1i64 } else { 0i64 })
            .bind(status.as_str())
            .bind(&ts)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(())
    }

    pub async fn set_container_policy(
        &self,
        host_id: i64,
        name: &str,
        policy: UpdatePolicy,
    ) -> Result<bool, DbError> {
        let now = Utc::now().to_rfc3339();
        let res = sqlx::query(
            "UPDATE containers SET policy = ?3, updated_at = ?4 WHERE host_id = ?1 AND name = ?2",
        )
        .bind(host_id)
        .bind(name)
        .bind(policy.as_str())
        .bind(&now)
        .execute(&self.pool)
        .await?;

        Ok(res.rows_affected() > 0)
    }

    pub async fn set_container_status(
        &self,
        host_id: i64,
        name: &str,
        status: ContainerStatus,
        update_available: Option<bool>,
        current_digest: Option<&str>,
    ) -> Result<(), DbError> {
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "UPDATE containers
             SET status = ?3,
                 update_available = COALESCE(?4, update_available),
                 current_digest = COALESCE(?5, current_digest),
                 updated_at = ?6
             WHERE host_id = ?1 AND name = ?2",
        )
        .bind(host_id)
        .bind(name)
        .bind(status.as_str())
        .bind(update_available.map(|v| if v { 1i64 } else { 0i64 }))
        .bind(current_digest)
        .bind(&now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Registries
    // -------------------------------------------------------------------------

    pub async fn list_registries(&self) -> Result<Vec<RegistryCredentialView>, DbError> {
        let rows = sqlx::query(
            "SELECT id, scope, username, updated_at FROM registries ORDER BY scope ASC",
        )
        .fetch_all(&self.pool)
        .await?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(RegistryCredentialView {
                id: row.get("id"),
                scope: row.get("scope"),
                username: row.get("username"),
                updated_at: parse_dt(row.get::<String, _>("updated_at"))?,
            });
        }
        Ok(out)
    }

    pub async fn list_registries_raw(&self) -> Result<Vec<RegistryRow>, DbError> {
        let rows = sqlx::query(
            "SELECT id, scope, username, password_ciphertext, password_nonce, key_version, updated_at
             FROM registries ORDER BY scope ASC",
        )
        .fetch_all(&self.pool)
        .await?;

        rows.into_iter().map(row_to_registry_row).collect()
    }

    pub async fn get_registry_raw(&self, id: i64) -> Result<Option<RegistryRow>, DbError> {
        let row = sqlx::query(
            "SELECT id, scope, username, password_ciphertext, password_nonce, key_version, updated_at
             FROM registries WHERE id = ?1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;

        row.map(row_to_registry_row).transpose()
    }

    pub async fn upsert_registry(
        &self,
        scope: &str,
        username: &str,
        password_ciphertext: &[u8],
        password_nonce: &[u8],
    ) -> Result<RegistryCredentialView, DbError> {
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO registries (scope, username, password_ciphertext, password_nonce, key_version, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5)
             ON CONFLICT(scope) DO UPDATE SET
                username = excluded.username,
                password_ciphertext = excluded.password_ciphertext,
                password_nonce = excluded.password_nonce,
                key_version = 1,
                updated_at = excluded.updated_at",
        )
        .bind(scope)
        .bind(username)
        .bind(password_ciphertext)
        .bind(password_nonce)
        .bind(&now)
        .execute(&self.pool)
        .await?;

        let row = sqlx::query(
            "SELECT id, scope, username, updated_at FROM registries WHERE scope = ?1",
        )
        .bind(scope)
        .fetch_one(&self.pool)
        .await?;

        Ok(RegistryCredentialView {
            id: row.get("id"),
            scope: row.get("scope"),
            username: row.get("username"),
            updated_at: parse_dt(row.get::<String, _>("updated_at"))?,
        })
    }

    pub async fn delete_registry(&self, id: i64) -> Result<bool, DbError> {
        let res = sqlx::query("DELETE FROM registries WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    // -------------------------------------------------------------------------
    // Jobs
    // -------------------------------------------------------------------------

    pub async fn create_job(&self, job: &JobRecord) -> Result<(), DbError> {
        let steps_json = serde_json::to_string(&job.steps)
            .context("failed to serialize job steps")?;
        sqlx::query(
            "INSERT INTO jobs (
                id, host_id, host_name, container_name, kind, status,
                from_digest, to_digest, summary, steps_json, started_at, finished_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        )
        .bind(&job.id)
        .bind(job.host_id)
        .bind(&job.host_name)
        .bind(&job.container_name)
        .bind(job.kind.as_str())
        .bind(job.status.as_str())
        .bind(&job.from_digest)
        .bind(&job.to_digest)
        .bind(&job.summary)
        .bind(steps_json)
        .bind(job.started_at.to_rfc3339())
        .bind(job.finished_at.map(|d| d.to_rfc3339()))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn append_job_step(
        &self,
        job_id: &str,
        step: &JobStepLog,
    ) -> Result<Option<JobRecord>, DbError> {
        let mut tx = self.begin_write_tx().await?;
        let row = sqlx::query("SELECT steps_json FROM jobs WHERE id = ?1")
            .bind(job_id)
            .fetch_optional(&mut *tx)
            .await?;

        let Some(row) = row else {
            tx.rollback().await?;
            return Ok(None);
        };

        let raw: String = row.get("steps_json");
        let mut steps: Vec<JobStepLog> = serde_json::from_str(&raw).unwrap_or_default();
        steps.push(step.clone());
        let updated_json =
            serde_json::to_string(&steps).context("failed to serialize job steps")?;

        sqlx::query("UPDATE jobs SET steps_json = ?2 WHERE id = ?1")
            .bind(job_id)
            .bind(&updated_json)
            .execute(&mut *tx)
            .await?;

        let full_row = sqlx::query(
            "SELECT id, host_id, host_name, container_name, kind, status,
                    from_digest, to_digest, summary, steps_json, started_at, finished_at
             FROM jobs WHERE id = ?1",
        )
        .bind(job_id)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(Some(row_to_job_record(full_row)?))
    }

    pub async fn update_job_status(
        &self,
        job_id: &str,
        status: JobStatus,
        summary: Option<&str>,
        from_digest: Option<&str>,
        to_digest: Option<&str>,
        finished_at: Option<DateTime<Utc>>,
    ) -> Result<Option<JobRecord>, DbError> {
        let res = sqlx::query(
            "UPDATE jobs
             SET status = ?2,
                 summary = COALESCE(?3, summary),
                 from_digest = COALESCE(?4, from_digest),
                 to_digest = COALESCE(?5, to_digest),
                 finished_at = COALESCE(?6, finished_at)
             WHERE id = ?1",
        )
        .bind(job_id)
        .bind(status.as_str())
        .bind(summary)
        .bind(from_digest)
        .bind(to_digest)
        .bind(finished_at.map(|d| d.to_rfc3339()))
        .execute(&self.pool)
        .await?;

        if res.rows_affected() == 0 {
            return Ok(None);
        }
        self.get_job(job_id).await
    }

    pub async fn get_job(&self, job_id: &str) -> Result<Option<JobRecord>, DbError> {
        let row = sqlx::query(
            "SELECT id, host_id, host_name, container_name, kind, status,
                    from_digest, to_digest, summary, steps_json, started_at, finished_at
             FROM jobs WHERE id = ?1",
        )
        .bind(job_id)
        .fetch_optional(&self.pool)
        .await?;

        row.map(row_to_job_record).transpose()
    }

    pub async fn list_jobs(
        &self,
        host_id: Option<i64>,
        limit: u64,
        offset: u64,
    ) -> Result<(Vec<JobRecord>, u64), DbError> {
        let limit_i64 = limit.clamp(1, 200) as i64;
        let offset_i64 = offset as i64;

        let (total_row, rows) = if let Some(hid) = host_id {
            let total_row = sqlx::query("SELECT COUNT(*) AS cnt FROM jobs WHERE host_id = ?1")
                .bind(hid)
                .fetch_one(&self.pool)
                .await?;
            let rows = sqlx::query(
                "SELECT id, host_id, host_name, container_name, kind, status,
                        from_digest, to_digest, summary, steps_json, started_at, finished_at
                 FROM jobs
                 WHERE host_id = ?1
                 ORDER BY started_at DESC
                 LIMIT ?2 OFFSET ?3",
            )
            .bind(hid)
            .bind(limit_i64)
            .bind(offset_i64)
            .fetch_all(&self.pool)
            .await?;
            (total_row, rows)
        } else {
            let total_row = sqlx::query("SELECT COUNT(*) AS cnt FROM jobs")
                .fetch_one(&self.pool)
                .await?;
            let rows = sqlx::query(
                "SELECT id, host_id, host_name, container_name, kind, status,
                        from_digest, to_digest, summary, steps_json, started_at, finished_at
                 FROM jobs
                 ORDER BY started_at DESC
                 LIMIT ?1 OFFSET ?2",
            )
            .bind(limit_i64)
            .bind(offset_i64)
            .fetch_all(&self.pool)
            .await?;
            (total_row, rows)
        };

        let total = total_row.get::<i64, _>("cnt").max(0) as u64;
        let jobs = rows
            .into_iter()
            .map(row_to_job_record)
            .collect::<Result<Vec<_>, _>>()?;
        Ok((jobs, total))
    }

    pub async fn count_running_jobs(&self) -> Result<u64, DbError> {
        let row = sqlx::query(
            "SELECT COUNT(*) AS cnt FROM jobs WHERE status IN ('pending', 'running')",
        )
        .fetch_one(&self.pool)
        .await?;
        Ok(row.get::<i64, _>("cnt").max(0) as u64)
    }

    /// Clean up any lingering `pending` or `running` jobs after a server restart.
    pub async fn fail_interrupted_jobs(&self) -> Result<u64, DbError> {
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let mut tx = self.begin_write_tx().await?;

        let rows = sqlx::query(
            "SELECT id, steps_json FROM jobs WHERE status IN ('pending', 'running')",
        )
        .fetch_all(&mut *tx)
        .await?;

        let mut count = 0u64;
        for row in rows {
            let id: String = row.get("id");
            let raw_steps: String = row.get("steps_json");
            let mut steps: Vec<JobStepLog> = serde_json::from_str(&raw_steps).unwrap_or_default();
            steps.push(JobStepLog::error(
                "interrupted",
                "服务重启导致进行中的任务被中断",
            ));
            let steps_json =
                serde_json::to_string(&steps).context("failed to serialize interrupted steps")?;

            sqlx::query(
                "UPDATE jobs
                 SET status = 'failed',
                     summary = '服务重启导致任务中断',
                     steps_json = ?2,
                     finished_at = ?3
                 WHERE id = ?1",
            )
            .bind(&id)
            .bind(&steps_json)
            .bind(&now_str)
            .execute(&mut *tx)
            .await?;
            count += 1;
        }

        // Also clear any container stuck in `updating` state after an abrupt restart.
        sqlx::query(
            "UPDATE containers SET status = 'unknown', updated_at = ?1 WHERE status = 'updating'",
        )
        .bind(&now_str)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(count)
    }

    // -------------------------------------------------------------------------
    // Settings
    // -------------------------------------------------------------------------

    pub async fn get_setting(&self, key: &str) -> Result<Option<String>, DbError> {
        let row = sqlx::query("SELECT value FROM settings WHERE key = ?1")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| r.get("value")))
    }

    pub async fn set_setting(&self, key: &str, value: &str) -> Result<(), DbError> {
        let now = Utc::now().to_rfc3339();
        sqlx::query(
            "INSERT INTO settings (key, value, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET
                value = excluded.value,
                updated_at = excluded.updated_at",
        )
        .bind(key)
        .bind(value)
        .bind(&now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn set_settings_batch(&self, entries: &[(&str, &str)]) -> Result<(), DbError> {
        let now = Utc::now().to_rfc3339();
        let mut tx = self.begin_write_tx().await?;
        for &(key, value) in entries {
            sqlx::query(
                "INSERT INTO settings (key, value, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET
                    value = excluded.value,
                    updated_at = excluded.updated_at",
            )
            .bind(key)
            .bind(value)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn get_last_detect_at(&self) -> Result<Option<DateTime<Utc>>, DbError> {
        let val = self.get_setting(SETTING_LAST_DETECT_AT).await?;
        parse_opt_dt(val)
    }

    pub async fn set_last_detect_at(&self, at: DateTime<Utc>) -> Result<(), DbError> {
        self.set_setting(SETTING_LAST_DETECT_AT, &at.to_rfc3339())
            .await
    }

    /// Load public settings payload (`webhook_secret` is always redacted to `None`).
    pub async fn load_settings(&self, key: &MasterKey) -> Result<SettingsPayload, DbError> {
        let mut payload = SettingsPayload::default();

        if let Some(raw) = self.get_setting(SETTING_SCHEDULER_CONFIG).await? {
            let stored: StoredSchedulerConfig = serde_json::from_str(&raw)
                .context("failed to deserialize scheduler.config")?;
            payload.schedule_cron = stored.schedule_cron;
            payload.poll_interval_secs = stored.poll_interval_secs;
            payload.health_check_enabled = stored.health_check_enabled;
            payload.health_timeout_secs = stored.health_timeout_secs;
            payload.cleanup_old_images = stored.cleanup_old_images;
            payload.maintenance_windows = stored.maintenance_windows;
        }

        let mut notif = self.load_notifications_decrypted(key).await?;
        notif.webhook_secret = None;
        payload.notifications = notif;

        Ok(payload)
    }

    /// Load notification configuration with decrypted secrets (for actual delivery).
    pub async fn load_notifications_decrypted(
        &self,
        key: &MasterKey,
    ) -> Result<NotificationConfig, DbError> {
        let Some(raw) = self.get_setting(SETTING_NOTIFICATIONS_CONFIG).await? else {
            return Ok(NotificationConfig::default());
        };
        let stored: StoredNotificationConfig = serde_json::from_str(&raw)
            .context("failed to deserialize notifications.config")?;

        let decrypt_opt = |opt: Option<String>| -> Result<Option<String>> {
            match opt {
                None => Ok(None),
                Some(v) if v.is_empty() => Ok(None),
                Some(v) if MasterKey::is_encrypted_string(&v) => {
                    Ok(Some(key.decrypt_string(&v, SETTING_NOTIFICATIONS_CONFIG)?))
                }
                Some(v) => Ok(Some(v)),
            }
        };

        let webhook_secret = decrypt_opt(stored.webhook_secret)?;
        let webhook_secret_configured = webhook_secret.is_some();

        Ok(NotificationConfig {
            telegram_bot_token: decrypt_opt(stored.telegram_bot_token)?,
            telegram_chat_id: stored.telegram_chat_id.filter(|s| !s.is_empty()),
            bark_url: decrypt_opt(stored.bark_url)?,
            webhook_url: stored.webhook_url.filter(|s| !s.is_empty()),
            webhook_secret,
            webhook_secret_configured,
            enabled: stored.enabled,
        })
    }

    /// Persist scheduler & notification settings in a single transaction,
    /// encrypting secret fields at rest and preserving an existing `webhook_secret`
    /// when omitted in the incoming request.
    pub async fn save_settings(
        &self,
        payload: &SettingsPayload,
        key: &MasterKey,
    ) -> Result<SettingsPayload, DbError> {
        let existing_secret_enc = match self.get_setting(SETTING_NOTIFICATIONS_CONFIG).await? {
            Some(raw) => serde_json::from_str::<StoredNotificationConfig>(&raw)
                .ok()
                .and_then(|c| c.webhook_secret),
            None => None,
        };

        let encrypt_opt = |opt: &Option<String>| -> Result<Option<String>> {
            match opt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                None => Ok(None),
                Some(plain) => Ok(Some(
                    key.encrypt_string(plain, SETTING_NOTIFICATIONS_CONFIG)?,
                )),
            }
        };

        let new_webhook_secret_enc = match payload
            .notifications
            .webhook_secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(plain) => Some(key.encrypt_string(plain, SETTING_NOTIFICATIONS_CONFIG)?),
            None => existing_secret_enc,
        };

        let sched_stored = StoredSchedulerConfig {
            schedule_cron: payload
                .schedule_cron
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            poll_interval_secs: payload.poll_interval_secs,
            health_check_enabled: payload.health_check_enabled,
            health_timeout_secs: payload.health_timeout_secs,
            cleanup_old_images: payload.cleanup_old_images,
            maintenance_windows: payload.maintenance_windows.clone(),
        };

        let notif_stored = StoredNotificationConfig {
            telegram_bot_token: encrypt_opt(&payload.notifications.telegram_bot_token)?,
            telegram_chat_id: payload
                .notifications
                .telegram_chat_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            bark_url: encrypt_opt(&payload.notifications.bark_url)?,
            webhook_url: payload
                .notifications
                .webhook_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            webhook_secret: new_webhook_secret_enc,
            enabled: payload.notifications.enabled,
        };

        let sched_json =
            serde_json::to_string(&sched_stored).context("failed to encode scheduler.config")?;
        let notif_json = serde_json::to_string(&notif_stored)
            .context("failed to encode notifications.config")?;

        self.set_settings_batch(&[
            (SETTING_SCHEDULER_CONFIG, &sched_json),
            (SETTING_NOTIFICATIONS_CONFIG, &notif_json),
        ])
        .await?;

        self.load_settings(key).await
    }

    // -------------------------------------------------------------------------
    // Overview Aggregation
    // -------------------------------------------------------------------------

    pub async fn get_overview(
        &self,
        latencies: &HashMap<i64, u64>,
    ) -> Result<OverviewResponse, DbError> {
        let hosts = self.list_hosts(latencies).await?;
        let counts_row = sqlx::query(
            "SELECT
                COUNT(*) AS total_containers,
                COALESCE(SUM(CASE WHEN update_available = 1 THEN 1 ELSE 0 END), 0) AS update_available_count,
                COALESCE(SUM(CASE WHEN status = 'failed' THEN 1 ELSE 0 END), 0) AS failed_count
             FROM containers",
        )
        .fetch_one(&self.pool)
        .await?;

        let running_jobs_count = self.count_running_jobs().await?;
        let last_detect_at = self.get_last_detect_at().await?;

        Ok(OverviewResponse {
            hosts,
            total_containers: counts_row.get::<i64, _>("total_containers").max(0) as u64,
            update_available_count: counts_row
                .get::<i64, _>("update_available_count")
                .max(0) as u64,
            failed_count: counts_row.get::<i64, _>("failed_count").max(0) as u64,
            running_jobs_count,
            last_detect_at,
        })
    }
}

fn parse_enum<T>(raw: String) -> Result<T, DbError>
where
    T: FromStr<Err = String>,
{
    raw.parse::<T>()
        .map_err(|e| DbError::Other(anyhow!("invalid enum in database: {e}")))
}

fn parse_dt(raw: String) -> Result<DateTime<Utc>, DbError> {
    DateTime::parse_from_rfc3339(&raw)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|e| DbError::Other(anyhow!("invalid RFC3339 timestamp `{raw}`: {e}")))
}

fn parse_opt_dt(raw: Option<String>) -> Result<Option<DateTime<Utc>>, DbError> {
    raw.map(parse_dt).transpose()
}

fn row_to_host_row(row: sqlx::sqlite::SqliteRow) -> Result<HostRow, DbError> {
    Ok(HostRow {
        id: row.get("id"),
        name: row.get("name"),
        kind: parse_enum(row.get::<String, _>("kind"))?,
        status: parse_enum(row.get::<String, _>("status"))?,
        token_hash: row.get("token_hash"),
        agent_version: row.get("agent_version"),
        last_seen_at: parse_opt_dt(row.get("last_seen_at"))?,
    })
}

fn row_to_container_snapshot(row: sqlx::sqlite::SqliteRow) -> Result<ContainerSnapshot, DbError> {
    Ok(ContainerSnapshot {
        host_id: row.get("host_id"),
        host_name: row.get("host_name"),
        name: row.get("name"),
        image: row.get("image"),
        tag: row.get("tag"),
        current_digest: row.get("current_digest"),
        running: row.get::<i64, _>("running") != 0,
        status: parse_enum(row.get::<String, _>("status"))?,
        update_available: row.get::<i64, _>("update_available") != 0,
        policy: parse_enum(row.get::<String, _>("policy"))?,
        compose_project: row.get("compose_project"),
        compose_service: row.get("compose_service"),
        last_checked_at: parse_opt_dt(row.get("last_checked_at"))?,
    })
}

fn row_to_registry_row(row: sqlx::sqlite::SqliteRow) -> Result<RegistryRow, DbError> {
    Ok(RegistryRow {
        id: row.get("id"),
        scope: row.get("scope"),
        username: row.get("username"),
        password_ciphertext: row.get("password_ciphertext"),
        password_nonce: row.get("password_nonce"),
        key_version: row.get("key_version"),
        updated_at: parse_dt(row.get::<String, _>("updated_at"))?,
    })
}

fn row_to_job_record(row: sqlx::sqlite::SqliteRow) -> Result<JobRecord, DbError> {
    let steps_raw: String = row.get("steps_json");
    let steps: Vec<JobStepLog> =
        serde_json::from_str(&steps_raw).context("failed to deserialize job steps_json")?;
    Ok(JobRecord {
        id: row.get("id"),
        host_id: row.get("host_id"),
        host_name: row.get("host_name"),
        container_name: row.get("container_name"),
        kind: parse_enum(row.get::<String, _>("kind"))?,
        status: parse_enum(row.get::<String, _>("status"))?,
        from_digest: row.get("from_digest"),
        to_digest: row.get("to_digest"),
        summary: row.get("summary"),
        steps,
        started_at: parse_dt(row.get::<String, _>("started_at"))?,
        finished_at: parse_opt_dt(row.get("finished_at"))?,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use refit_protocol::JobKind;

    use super::*;

    fn sample_container(name: &str, digest: &str, project: Option<&str>) -> AgentContainerInfo {
        AgentContainerInfo {
            id: format!("cid-{name}"),
            name: name.to_string(),
            image: "nginx".to_string(),
            tag: "latest".to_string(),
            image_ref: "nginx:latest".to_string(),
            current_digest: digest.to_string(),
            local_digests: vec![digest.to_string()],
            running: true,
            compose_project: project.map(str::to_string),
            compose_service: project.map(|_| name.to_string()),
            labels: BTreeMap::new(),
        }
    }

    #[tokio::test]
    async fn bootstrap_creates_local_host_and_crud_across_all_5_tables() {
        let db = Database::connect_in_memory().await.unwrap();
        let key = MasterKey::from_bytes([42u8; 32]);

        // 1. Hosts: local exists, cannot delete local, can create/rename/auth/delete agent.
        let hosts = db.list_hosts(&HashMap::new()).await.unwrap();
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].id, LOCAL_HOST_ID);
        assert_eq!(hosts[0].name, "local");
        assert_eq!(hosts[0].status, HostStatus::Online);
        assert!(matches!(
            db.delete_host(LOCAL_HOST_ID).await,
            Err(DbError::Forbidden(_))
        ));

        let token = "secret-agent-token-1";
        let agent = db
            .create_agent_host("nas-01", &sha256_hex(token))
            .await
            .unwrap();
        assert_eq!(agent.kind, HostKind::Agent);
        assert_eq!(agent.status, HostStatus::Offline);

        // Duplicate name returns conflict.
        assert!(matches!(
            db.create_agent_host("nas-01", &sha256_hex("other")).await,
            Err(DbError::Conflict(_))
        ));

        // Token lookup works only for exact token.
        assert_eq!(
            db.find_agent_by_token(token).await.unwrap().unwrap().id,
            agent.id
        );
        assert!(db.find_agent_by_token("wrong").await.unwrap().is_none());

        let renamed = db.rename_host(agent.id, "nas-prod", Some(12)).await.unwrap();
        assert_eq!(renamed.name, "nas-prod");
        assert_eq!(renamed.latency_ms, Some(12));

        // 2. Containers: sync preserves policy, apply_detect updates status, deletion removes absent containers.
        db.sync_host_containers(
            agent.id,
            &[
                sample_container("web", "sha256:111", Some("blog")),
                sample_container("db", "sha256:222", Some("blog")),
            ],
        )
        .await
        .unwrap();
        assert!(db
            .set_container_policy(agent.id, "web", UpdatePolicy::Auto)
            .await
            .unwrap());

        db.apply_detect_results(
            agent.id,
            &[ContainerDetectResult {
                name: "web".into(),
                image_ref: "nginx:latest".into(),
                current_digest: "sha256:111".into(),
                remote_digest: Some("sha256:999".into()),
                update_available: true,
                error: None,
            }],
            Utc::now(),
        )
        .await
        .unwrap();

        // Resync with unchanged digest keeps policy and update_available; drops removed `db`.
        db.sync_host_containers(agent.id, &[sample_container("web", "sha256:111", Some("blog"))])
            .await
            .unwrap();
        let list = db.list_containers(Some(agent.id)).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].policy, UpdatePolicy::Auto);
        assert!(list[0].update_available);
        assert_eq!(list[0].status, ContainerStatus::UpdateAvailable);

        // 3. Registries: AEAD ciphertext round-trip & upsert/delete.
        let (ct, nonce) = key.encrypt(b"pat-secret", b"ghcr.io").unwrap();
        let reg = db
            .upsert_registry("ghcr.io", "alice", &ct, &nonce)
            .await
            .unwrap();
        assert_eq!(reg.scope, "ghcr.io");
        assert_eq!(db.list_registries().await.unwrap().len(), 1);
        let raw = db.get_registry_raw(reg.id).await.unwrap().unwrap();
        assert_eq!(
            key.decrypt(&raw.password_ciphertext, &raw.password_nonce, b"ghcr.io")
                .unwrap(),
            b"pat-secret"
        );
        assert!(db.delete_registry(reg.id).await.unwrap());
        assert!(db.list_registries().await.unwrap().is_empty());

        // 4. Jobs: create, append step, update status, fail interrupted jobs.
        let job = JobRecord {
            id: "job-1".into(),
            host_id: agent.id,
            host_name: "nas-prod".into(),
            container_name: Some("web".into()),
            kind: JobKind::Update,
            status: JobStatus::Running,
            from_digest: Some("sha256:111".into()),
            to_digest: None,
            summary: "正在更新".into(),
            steps: vec![],
            started_at: Utc::now(),
            finished_at: None,
        };
        db.create_job(&job).await.unwrap();
        let updated = db
            .append_job_step("job-1", &JobStepLog::info("pull", "拉取镜像中"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(updated.steps.len(), 1);
        assert_eq!(db.count_running_jobs().await.unwrap(), 1);

        let cleaned = db.fail_interrupted_jobs().await.unwrap();
        assert_eq!(cleaned, 1);
        let failed = db.get_job("job-1").await.unwrap().unwrap();
        assert_eq!(failed.status, JobStatus::Failed);
        assert_eq!(failed.steps.len(), 2);

        // 5. Settings: transactional save with encrypted secrets and webhook_secret preservation.
        let settings = SettingsPayload {
            schedule_cron: Some("0 */6 * * *".into()),
            notifications: NotificationConfig {
                enabled: true,
                telegram_bot_token: Some("123:abc".into()),
                webhook_url: Some("https://hook.example.com".into()),
                webhook_secret: Some("top-secret".into()),
                ..Default::default()
            },
            ..Default::default()
        };

        let saved = db.save_settings(&settings, &key).await.unwrap();
        assert_eq!(saved.notifications.telegram_bot_token.as_deref(), Some("123:abc"));
        assert!(saved.notifications.webhook_secret.is_none());
        assert!(saved.notifications.webhook_secret_configured);

        // Saving again without webhook_secret keeps existing secret intact.
        let mut next = saved.clone();
        next.poll_interval_secs = 600;
        let saved2 = db.save_settings(&next, &key).await.unwrap();
        assert!(saved2.notifications.webhook_secret_configured);
        let dec = db.load_notifications_decrypted(&key).await.unwrap();
        assert_eq!(dec.webhook_secret.as_deref(), Some("top-secret"));

        // Verify raw stored notifications JSON does not leak plaintext secrets.
        let raw_notif = db
            .get_setting(SETTING_NOTIFICATIONS_CONFIG)
            .await
            .unwrap()
            .unwrap();
        assert!(!raw_notif.contains("123:abc"));
        assert!(!raw_notif.contains("top-secret"));

        // Cascade delete host removes its containers & jobs.
        db.delete_host(agent.id).await.unwrap();
        assert!(db.list_containers(Some(agent.id)).await.unwrap().is_empty());
        assert!(db.get_job("job-1").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn wal_concurrent_write_transactions_avoid_sqlite_busy() {
        let dir = std::env::temp_dir().join(format!("refit-wal-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("refit.db");
        let db = Database::connect(&db_path).await.unwrap();

        let shared_job = JobRecord {
            id: "concurrent-detect".into(),
            host_id: LOCAL_HOST_ID,
            host_name: "全部节点".into(),
            container_name: None,
            kind: JobKind::Detect,
            status: JobStatus::Running,
            from_digest: None,
            to_digest: None,
            summary: "并发巡检测试".into(),
            steps: vec![],
            started_at: Utc::now(),
            finished_at: None,
        };
        db.create_job(&shared_job).await.unwrap();

        let host_b = db
            .create_agent_host("agent-b", &sha256_hex("tok-b"))
            .await
            .unwrap();

        let mut handles = Vec::new();
        for worker in 0..8usize {
            let db_clone = db.clone();
            let host_id = if worker % 2 == 0 {
                LOCAL_HOST_ID
            } else {
                host_b.id
            };
            handles.push(tokio::spawn(async move {
                for i in 0..5usize {
                    db_clone
                        .append_job_step(
                            "concurrent-detect",
                            &JobStepLog::info("detect", format!("worker-{worker}-step-{i}")),
                        )
                        .await
                        .expect("append_job_step must succeed under WAL BEGIN IMMEDIATE");
                }
                db_clone
                    .sync_host_containers(
                        host_id,
                        &[sample_container(&format!("svc-{host_id}"), "sha256:aaa", None)],
                    )
                    .await
                    .expect("sync_host_containers must succeed under WAL BEGIN IMMEDIATE");
            }));
        }

        for h in handles {
            h.await.unwrap();
        }

        let job = db.get_job("concurrent-detect").await.unwrap().unwrap();
        assert_eq!(job.steps.len(), 40, "no concurrent step log may be lost");

        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
