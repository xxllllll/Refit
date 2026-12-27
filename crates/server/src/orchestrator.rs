//! Control plane orchestration: per-host concurrent detection, fine-grained
//! `(host_id, container/stack)` locking, on-demand per-image registry auth
//! assembly, zero-loss container/stack updates, and safe self-updates.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use chrono::{Local, Utc};
use futures_util::future::join_all;
use refit_engine::{HostExecutor, LocalExecutor, ProgressSender, UpdateOptions, oci, window};
use refit_protocol::rpc::{AgentContainerInfo, RegistryAuth};
use refit_protocol::{
    ContainerStatus, HostKind, JobKind, JobRecord, JobStatus, JobStepLog, SettingsPayload,
    UpdatePolicy, WsEvent,
};
use thiserror::Error;
use tokio::sync::{Mutex, OwnedMutexGuard, OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock, mpsc};
use tracing::{info, warn};
use uuid::Uuid;

use crate::crypto::MasterKey;
use crate::db::{Database, DbError, LOCAL_HOST_ID};
use crate::hub::AgentHub;
use crate::notify::{Notifier, NotifyEvent};

#[derive(Debug, Error)]
pub enum OrchestratorError {
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    ServiceUnavailable(String),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

impl From<DbError> for OrchestratorError {
    fn from(err: DbError) -> Self {
        match err {
            DbError::NotFound(m) => Self::NotFound(m),
            DbError::Conflict(m) => Self::Conflict(m),
            DbError::Forbidden(m) => Self::BadRequest(m),
            DbError::Other(e) => Self::Internal(e),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum LockKey {
    Detect(i64),
    Container(i64, String),
    Stack(i64, String),
}

/// Two-tier fine-grained lock manager matching `docs/architecture.md`:
/// - Per-host RwLock (containers acquire read lock; host self-update acquires write lock)
/// - Per-target Mutex (`Detect(host)`, `Container(host, name)`, `Stack(host, project)`)
#[derive(Default)]
struct LockRegistry {
    host_rw: std::sync::Mutex<HashMap<i64, Arc<RwLock<()>>>>,
    targets: std::sync::Mutex<HashMap<LockKey, Arc<Mutex<()>>>>,
}

impl LockRegistry {
    fn host_rw(&self, host_id: i64) -> Arc<RwLock<()>> {
        let mut map = self.host_rw.lock().expect("host_rw mutex poisoned");
        Arc::clone(map.entry(host_id).or_insert_with(|| Arc::new(RwLock::new(()))))
    }

    fn target_lock(&self, key: LockKey) -> Arc<Mutex<()>> {
        let mut map = self.targets.lock().expect("targets mutex poisoned");
        Arc::clone(map.entry(key).or_insert_with(|| Arc::new(Mutex::new(()))))
    }

    fn try_host_read(&self, host_id: i64) -> Option<OwnedRwLockReadGuard<()>> {
        self.host_rw(host_id).try_read_owned().ok()
    }

    fn try_host_write(&self, host_id: i64) -> Option<OwnedRwLockWriteGuard<()>> {
        self.host_rw(host_id).try_write_owned().ok()
    }

    fn try_target(&self, key: LockKey) -> Option<OwnedMutexGuard<()>> {
        self.target_lock(key).try_lock_owned().ok()
    }
}

#[derive(Clone)]
pub struct Orchestrator {
    db: Database,
    crypto: MasterKey,
    hub: AgentHub,
    notifier: Notifier,
    oci: oci::OciClient,
    local_executor: Arc<RwLock<Option<Arc<dyn HostExecutor>>>>,
    locks: Arc<LockRegistry>,
}

impl Orchestrator {
    pub fn new(
        db: Database,
        crypto: MasterKey,
        hub: AgentHub,
        notifier: Notifier,
        local_executor: Option<Arc<dyn HostExecutor>>,
    ) -> Self {
        Self {
            db,
            crypto,
            hub,
            notifier,
            oci: oci::OciClient::new(),
            local_executor: Arc::new(RwLock::new(local_executor)),
            locks: Arc::new(LockRegistry::default()),
        }
    }

    /// Replace the shared server-side OCI client (used by integration tests with mock registries).
    pub fn with_oci_client(mut self, oci: oci::OciClient) -> Self {
        self.oci = oci;
        self
    }

    /// Resolve a [`HostExecutor`] for `host_id` (local daemon for `id == 1`, active remote agent otherwise).
    pub async fn resolve_executor(
        &self,
        host_id: i64,
    ) -> std::result::Result<(String, Arc<dyn HostExecutor>), OrchestratorError> {
        let host = self
            .db
            .get_host_row(host_id)
            .await?
            .ok_or_else(|| OrchestratorError::NotFound(format!("节点 #{host_id} 不存在")))?;

        if host.id == LOCAL_HOST_ID || host.kind == HostKind::Local {
            if let Some(exec) = self.local_executor.read().await.clone() {
                return Ok((host.name, exec));
            }
            // Attempt lazy reconnection to local Docker socket in case daemon started after Refit.
            match LocalExecutor::connect_local_defaults() {
                Ok(local) => {
                    let exec: Arc<dyn HostExecutor> = Arc::new(local);
                    *self.local_executor.write().await = Some(Arc::clone(&exec));
                    Ok((host.name, exec))
                }
                Err(err) => Err(OrchestratorError::ServiceUnavailable(format!(
                    "无法连接本机 Docker 守护进程：{err}"
                ))),
            }
        } else {
            let remote = self.hub.remote_executor(host_id).await.ok_or_else(|| {
                OrchestratorError::ServiceUnavailable(format!(
                    "远程节点「{}」当前离线，无法执行操作",
                    host.name
                ))
            })?;
            Ok((host.name, Arc::new(remote)))
        }
    }

    /// Perform a lightweight startup sync of the local host container inventory.
    pub async fn initial_local_sync(&self) {
        let Ok((_, exec)) = self.resolve_executor(LOCAL_HOST_ID).await else {
            return;
        };
        match exec.list_containers().await {
            Ok(containers) => {
                if let Err(err) = self.db.sync_host_containers(LOCAL_HOST_ID, &containers).await {
                    warn!(error = %err, "failed to sync local containers on startup");
                } else {
                    self.hub.emit(WsEvent::ContainersUpdated {
                        host_id: LOCAL_HOST_ID,
                    });
                    info!(count = containers.len(), "synced local Docker containers");
                }
            }
            Err(err) => {
                warn!(error = %err, "initial local Docker container listing failed");
            }
        }
    }

    /// Trigger pull-less update detection for either one host or all online hosts concurrently.
    /// Returns the created `job_id` immediately while execution continues asynchronously.
    pub async fn trigger_detect(
        &self,
        host_id: Option<i64>,
        allow_auto_update: bool,
    ) -> std::result::Result<String, OrchestratorError> {
        let (job_host_id, job_host_name, target_host_ids) = if let Some(hid) = host_id {
            let (name, _) = self.resolve_executor(hid).await?;
            (hid, name, vec![hid])
        } else {
            let mut ids = Vec::new();
            if self.resolve_executor(LOCAL_HOST_ID).await.is_ok() {
                ids.push(LOCAL_HOST_ID);
            }
            for remote_id in self.hub.online_host_ids().await {
                if remote_id != LOCAL_HOST_ID {
                    ids.push(remote_id);
                }
            }
            if ids.is_empty() {
                return Err(OrchestratorError::ServiceUnavailable(
                    "当前无可用在线节点（本机 Docker 未连接且无在线 Agent）".to_string(),
                ));
            }
            let local_name = if ids.len() == 1 && ids[0] == LOCAL_HOST_ID {
                self.db
                    .get_host_row(LOCAL_HOST_ID)
                    .await?
                    .map(|h| h.name)
                    .unwrap_or_else(|| "local".to_string())
            } else {
                "全部节点".to_string()
            };
            (LOCAL_HOST_ID, local_name, ids)
        };

        let job_id = Uuid::new_v4().to_string();
        let initial_job = JobRecord {
            id: job_id.clone(),
            host_id: job_host_id,
            host_name: job_host_name,
            container_name: None,
            kind: JobKind::Detect,
            status: JobStatus::Running,
            from_digest: None,
            to_digest: None,
            summary: format!("正在巡检 {} 个节点的镜像更新", target_host_ids.len()),
            steps: vec![JobStepLog::info(
                "start",
                format!("开始巡检 {} 个节点", target_host_ids.len()),
            )],
            started_at: Utc::now(),
            finished_at: None,
        };
        self.db.create_job(&initial_job).await?;
        self.hub.emit(WsEvent::JobUpdated { job: initial_job });

        let orch = self.clone();
        let spawned_job_id = job_id.clone();
        tokio::spawn(async move {
            orch.run_detect_job(spawned_job_id, target_host_ids, allow_auto_update)
                .await;
        });

        Ok(job_id)
    }

    async fn run_detect_job(
        self,
        job_id: String,
        target_host_ids: Vec<i64>,
        allow_auto_update: bool,
    ) {
        let settings = self
            .db
            .load_settings(&self.crypto)
            .await
            .unwrap_or_default();

        // Fan out per-host detection concurrently (no global lock across hosts).
        let futures = target_host_ids.into_iter().map(|hid| {
            let orch = self.clone();
            let job_id = job_id.clone();
            let settings = settings.clone();
            async move {
                orch.detect_single_host(hid, &job_id, allow_auto_update, &settings)
                    .await
            }
        });

        let outcomes = join_all(futures).await;
        let now = Utc::now();
        let _ = self.db.set_last_detect_at(now).await;

        let mut total_checked = 0usize;
        let mut total_updates = 0usize;
        let mut total_errors = 0usize;
        let mut update_notices: Vec<String> = Vec::new();

        for outcome in outcomes {
            match outcome {
                Ok(stats) => {
                    total_checked += stats.checked;
                    total_updates += stats.updates_found.len();
                    total_errors += stats.errors;
                    for item in stats.updates_found {
                        update_notices.push(format!("{}/{}", stats.host_name, item));
                    }
                }
                Err(err) => {
                    total_errors += 1;
                    self.record_job_step(&job_id, JobStepLog::error("host_error", err.to_string()))
                        .await;
                }
            }
        }

        let (final_status, summary) = if total_errors > 0 && total_checked == 0 {
            (
                JobStatus::Failed,
                format!("巡检失败：{total_errors} 个节点出现错误"),
            )
        } else if total_errors > 0 {
            (
                JobStatus::Succeeded,
                format!("已巡检 {total_checked} 个容器，发现 {total_updates} 个可更新，{total_errors} 项异常"),
            )
        } else {
            (
                JobStatus::Succeeded,
                format!("已巡检 {total_checked} 个容器，发现 {total_updates} 个可更新"),
            )
        };

        if let Ok(Some(job)) = self
            .db
            .update_job_status(&job_id, final_status, Some(&summary), None, None, Some(now))
            .await
        {
            self.hub.emit(WsEvent::JobUpdated { job });
        }

        if !update_notices.is_empty()
            && let Ok(notif_cfg) = self.db.load_notifications_decrypted(&self.crypto).await
        {
            self.notifier
                .notify_event(
                    &notif_cfg,
                    &NotifyEvent {
                        event_type: "updates_detected".to_string(),
                        title: format!("Refit 发现 {} 个容器可更新", update_notices.len()),
                        body: format!("待更新容器：{}", update_notices.join("、")),
                        host_name: None,
                        container_name: None,
                        status: Some("update_available".to_string()),
                    },
                )
                .await;
        }
    }

    async fn detect_single_host(
        &self,
        host_id: i64,
        job_id: &str,
        allow_auto_update: bool,
        settings: &SettingsPayload,
    ) -> Result<HostDetectStats> {
        let Some(_detect_guard) = self.locks.try_target(LockKey::Detect(host_id)) else {
            self.record_job_step(
                job_id,
                JobStepLog::warn(
                    "skip",
                    format!("节点 #{host_id} 已有巡检任务在运行，跳过重复检测"),
                ),
            )
            .await;
            return Ok(HostDetectStats {
                host_name: format!("#{host_id}"),
                checked: 0,
                updates_found: Vec::new(),
                errors: 0,
            });
        };

        let (host_name, exec) = self
            .resolve_executor(host_id)
            .await
            .map_err(|e| anyhow!("{e}"))?;

        self.record_job_step(
            job_id,
            JobStepLog::info("list", format!("[{host_name}] 同步容器清单")),
        )
        .await;

        let live_containers = exec.list_containers().await?;
        self.db
            .sync_host_containers(host_id, &live_containers)
            .await
            .map_err(|e| anyhow!("{e}"))?;
        self.hub.emit(WsEvent::ContainersUpdated { host_id });

        let snapshots = self
            .db
            .list_containers(Some(host_id))
            .await
            .map_err(|e| anyhow!("{e}"))?;
        let policy_map: HashMap<String, UpdatePolicy> = snapshots
            .into_iter()
            .map(|c| (c.name, c.policy))
            .collect();

        // Exclude `ignore` containers from remote OCI digest checks.
        let targets: Vec<AgentContainerInfo> = live_containers
            .into_iter()
            .filter(|c| policy_map.get(&c.name).copied().unwrap_or_default() != UpdatePolicy::Ignore)
            .collect();

        if targets.is_empty() {
            self.record_job_step(
                job_id,
                JobStepLog::info("detect", format!("[{host_name}] 无待检测容器")),
            )
            .await;
            return Ok(HostDetectStats {
                host_name,
                checked: 0,
                updates_found: Vec::new(),
                errors: 0,
            });
        }

        let platform = exec.host_platform().await;
        let auth_by_image = self.build_auth_map_for_containers(&targets).await?;

        self.record_job_step(
            job_id,
            JobStepLog::info(
                "detect",
                format!(
                    "[{host_name}] 服务端执行无拉取 OCI 检测（{} 个容器，平台 {platform}）",
                    targets.len()
                ),
            ),
        )
        .await;

        let detect_results =
            refit_engine::detect_container_updates(&self.oci, &targets, &platform, &auth_by_image)
                .await;
        self.db
            .apply_detect_results(host_id, &detect_results, Utc::now())
            .await
            .map_err(|e| anyhow!("{e}"))?;
        self.hub.emit(WsEvent::ContainersUpdated { host_id });

        let mut updates_found = Vec::new();
        let mut auto_candidates = Vec::new();
        let mut errors = 0usize;

        for item in &detect_results {
            if let Some(ref err) = item.error {
                errors += 1;
                self.record_job_step(
                    job_id,
                    JobStepLog::warn(
                        "detect",
                        format!("[{host_name}] {} 检测失败：{err}", item.name),
                    ),
                )
                .await;
            } else if item.update_available {
                updates_found.push(item.name.clone());
                if policy_map.get(&item.name).copied() == Some(UpdatePolicy::Auto) {
                    auto_candidates.push(item.name.clone());
                }
            }
        }

        self.record_job_step(
            job_id,
            JobStepLog::info(
                "detect_done",
                format!(
                    "[{host_name}] 检测完成：{} 个容器，{} 个可更新，{} 个异常",
                    detect_results.len(),
                    updates_found.len(),
                    errors
                ),
            ),
        )
        .await;

        // Trigger automatic updates for `policy == Auto` containers when inside maintenance window.
        if allow_auto_update && !auto_candidates.is_empty() {
            if window::is_maintenance_window_open(&settings.maintenance_windows, Local::now()) {
                for container_name in auto_candidates {
                    match self
                        .trigger_container_update(host_id, &container_name)
                        .await
                    {
                        Ok(uid) => {
                            self.record_job_step(
                                job_id,
                                JobStepLog::info(
                                    "auto_update",
                                    format!(
                                        "[{host_name}] 自动触发容器 {container_name} 更新（任务 {uid}）"
                                    ),
                                ),
                            )
                            .await;
                        }
                        Err(OrchestratorError::Conflict(_)) => {
                            // Already being updated; silently skip.
                        }
                        Err(err) => {
                            self.record_job_step(
                                job_id,
                                JobStepLog::warn(
                                    "auto_update",
                                    format!(
                                        "[{host_name}] 触发容器 {container_name} 自动更新失败：{err}"
                                    ),
                                ),
                            )
                            .await;
                        }
                    }
                }
            } else {
                self.record_job_step(
                    job_id,
                    JobStepLog::info(
                        "window",
                        format!(
                            "[{host_name}] 当前不在维护窗口内，暂缓 {} 个自动更新容器",
                            auto_candidates.len()
                        ),
                    ),
                )
                .await;
            }
        }

        Ok(HostDetectStats {
            host_name,
            checked: detect_results.len(),
            updates_found,
            errors,
        })
    }

    /// Trigger a zero-loss update with automatic rollback for one container.
    pub async fn trigger_container_update(
        &self,
        host_id: i64,
        container_name: &str,
    ) -> std::result::Result<String, OrchestratorError> {
        let (host_name, exec) = self.resolve_executor(host_id).await?;
        let container = self
            .db
            .get_container(host_id, container_name)
            .await?
            .ok_or_else(|| {
                OrchestratorError::NotFound(format!(
                    "节点「{host_name}」上未找到容器「{container_name}」"
                ))
            })?;

        let host_guard = self.locks.try_host_read(host_id).ok_or_else(|| {
            OrchestratorError::Conflict(format!("节点「{host_name}」正在执行自更新，请稍后重试"))
        })?;
        let target_guard = self
            .locks
            .try_target(LockKey::Container(host_id, container_name.to_string()))
            .ok_or_else(|| {
                OrchestratorError::Conflict(format!("容器「{container_name}」已有更新任务在执行"))
            })?;

        let image_ref = compose_image_ref(&container.image, &container.tag);
        let job_id = Uuid::new_v4().to_string();
        let initial_job = JobRecord {
            id: job_id.clone(),
            host_id,
            host_name: host_name.clone(),
            container_name: Some(container_name.to_string()),
            kind: JobKind::Update,
            status: JobStatus::Running,
            from_digest: non_empty_opt(&container.current_digest),
            to_digest: None,
            summary: format!("正在更新容器 {container_name}"),
            steps: vec![JobStepLog::info(
                "start",
                format!("准备更新容器 {container_name} ({image_ref})"),
            )],
            started_at: Utc::now(),
            finished_at: None,
        };
        self.db.create_job(&initial_job).await?;
        let _ = self
            .db
            .set_container_status(host_id, container_name, ContainerStatus::Updating, None, None)
            .await;
        self.hub.emit(WsEvent::JobUpdated { job: initial_job });
        self.hub.emit(WsEvent::ContainersUpdated { host_id });

        let orch = self.clone();
        let job_id_clone = job_id.clone();
        let name_owned = container_name.to_string();

        tokio::spawn(async move {
            let _host_guard = host_guard;
            let _target_guard = target_guard;
            orch.execute_single_container_update(
                job_id_clone,
                host_id,
                host_name,
                name_owned,
                image_ref,
                exec,
            )
            .await;
        });

        Ok(job_id)
    }

    /// Trigger sequential update of a Compose Stack on a host (sorted lexicographically by container name).
    pub async fn trigger_stack_update(
        &self,
        host_id: i64,
        project: &str,
    ) -> std::result::Result<Vec<String>, OrchestratorError> {
        let (host_name, exec) = self.resolve_executor(host_id).await?;
        let stack_containers = self.db.list_stack_containers(host_id, project).await?;
        if stack_containers.is_empty() {
            return Err(OrchestratorError::NotFound(format!(
                "节点「{host_name}」上未找到 Compose Stack「{project}」"
            )));
        }

        // Prefer containers with pending updates (excluding `ignore`); if none flagged yet,
        // fall back to all non-ignored containers in the stack.
        let mut targets: Vec<_> = stack_containers
            .iter()
            .filter(|c| c.policy != UpdatePolicy::Ignore && c.update_available)
            .cloned()
            .collect();
        if targets.is_empty() {
            targets = stack_containers
                .into_iter()
                .filter(|c| c.policy != UpdatePolicy::Ignore)
                .collect();
        }
        if targets.is_empty() {
            return Err(OrchestratorError::BadRequest(format!(
                "Stack「{project}」内所有容器均设为忽略策略，无待更新目标"
            )));
        }
        // Lexicographical sort guarantees deadlock-free per-container lock acquisition order.
        targets.sort_by(|a, b| a.name.cmp(&b.name));

        let host_guard = self.locks.try_host_read(host_id).ok_or_else(|| {
            OrchestratorError::Conflict(format!("节点「{host_name}」正在执行自更新，请稍后重试"))
        })?;
        let stack_guard = self
            .locks
            .try_target(LockKey::Stack(host_id, project.to_string()))
            .ok_or_else(|| {
                OrchestratorError::Conflict(format!("Stack「{project}」已有更新任务在执行"))
            })?;

        let mut job_ids = Vec::with_capacity(targets.len());
        let mut queued = Vec::with_capacity(targets.len());
        for c in targets {
            let job_id = Uuid::new_v4().to_string();
            let job = JobRecord {
                id: job_id.clone(),
                host_id,
                host_name: host_name.clone(),
                container_name: Some(c.name.clone()),
                kind: JobKind::Update,
                status: JobStatus::Pending,
                from_digest: non_empty_opt(&c.current_digest),
                to_digest: None,
                summary: format!("排队等待更新（Stack: {project}）"),
                steps: vec![JobStepLog::info(
                    "queued",
                    format!("已加入 Stack「{project}」顺序更新队列"),
                )],
                started_at: Utc::now(),
                finished_at: None,
            };
            self.db.create_job(&job).await?;
            self.hub.emit(WsEvent::JobUpdated { job });
            job_ids.push(job_id.clone());
            let image_ref = compose_image_ref(&c.image, &c.tag);
            queued.push((job_id, c.name, image_ref));
        }

        let orch = self.clone();
        tokio::spawn(async move {
            let _host_guard = host_guard;
            let _stack_guard = stack_guard;

            for (job_id, name, image_ref) in queued {
                let lock = orch
                    .locks
                    .target_lock(LockKey::Container(host_id, name.clone()));
                let _container_guard = lock.lock_owned().await;

                if let Ok(Some(running_job)) = orch
                    .db
                    .update_job_status(
                        &job_id,
                        JobStatus::Running,
                        Some(&format!("正在更新容器 {name}")),
                        None,
                        None,
                        None,
                    )
                    .await
                {
                    orch.hub.emit(WsEvent::JobUpdated { job: running_job });
                }
                let _ = orch
                    .db
                    .set_container_status(host_id, &name, ContainerStatus::Updating, None, None)
                    .await;
                orch.hub.emit(WsEvent::ContainersUpdated { host_id });

                orch.execute_single_container_update(
                    job_id,
                    host_id,
                    host_name.clone(),
                    name,
                    image_ref,
                    Arc::clone(&exec),
                )
                .await;
            }
        });

        Ok(job_ids)
    }

    async fn execute_single_container_update(
        &self,
        job_id: String,
        host_id: i64,
        host_name: String,
        container_name: String,
        image_ref: String,
        exec: Arc<dyn HostExecutor>,
    ) {
        let settings = self
            .db
            .load_settings(&self.crypto)
            .await
            .unwrap_or_default();
        let auth = match self.build_auth_for_image(&image_ref).await {
            Ok(auth) => auth,
            Err(err) => {
                warn!(error = %err, image = %image_ref, "failed to resolve registry credential");
                None
            }
        };

        let options = UpdateOptions {
            auth,
            health_check: settings.health_check_enabled,
            health_timeout_secs: settings.health_timeout_secs,
            cleanup_old_image: settings.cleanup_old_images,
        };

        let (progress_tx, log_task) = self.spawn_progress_forwarder(job_id.clone());

        let result = exec
            .update_container(&container_name, options, Some(progress_tx))
            .await;

        let _ = log_task.await;
        let finished_at = Utc::now();

        match result {
            Ok(outcome) => {
                let container_status = match outcome.status {
                    JobStatus::Succeeded => ContainerStatus::UpToDate,
                    JobStatus::RolledBack => ContainerStatus::UpdateAvailable,
                    _ => ContainerStatus::Failed,
                };
                let update_avail = match outcome.status {
                    JobStatus::Succeeded => Some(false),
                    JobStatus::RolledBack => Some(true),
                    _ => None,
                };
                let new_digest = if outcome.status == JobStatus::Succeeded {
                    outcome.to_digest.as_deref()
                } else {
                    None
                };

                let _ = self
                    .db
                    .set_container_status(
                        host_id,
                        &container_name,
                        container_status,
                        update_avail,
                        new_digest,
                    )
                    .await;
                self.hub.emit(WsEvent::ContainersUpdated { host_id });

                if let Ok(Some(job)) = self
                    .db
                    .update_job_status(
                        &job_id,
                        outcome.status,
                        Some(&outcome.summary),
                        non_empty_opt(&outcome.from_digest).as_deref(),
                        outcome.to_digest.as_deref(),
                        Some(finished_at),
                    )
                    .await
                {
                    self.hub.emit(WsEvent::JobUpdated { job });
                }

                if let Ok(notif_cfg) = self.db.load_notifications_decrypted(&self.crypto).await {
                    let (event_type, title) = match outcome.status {
                        JobStatus::Succeeded => (
                            "container_updated",
                            format!("容器更新成功：{host_name}/{container_name}"),
                        ),
                        JobStatus::RolledBack => (
                            "container_rolled_back",
                            format!("容器更新异常已自动回滚：{host_name}/{container_name}"),
                        ),
                        _ => (
                            "container_update_failed",
                            format!("容器更新失败：{host_name}/{container_name}"),
                        ),
                    };
                    self.notifier
                        .notify_event(
                            &notif_cfg,
                            &NotifyEvent {
                                event_type: event_type.to_string(),
                                title,
                                body: outcome.summary,
                                host_name: Some(host_name),
                                container_name: Some(container_name),
                                status: Some(outcome.status.as_str().to_string()),
                            },
                        )
                        .await;
                }
            }
            Err(err) => {
                let err_msg = format!("更新执行失败：{err}");
                self.record_job_step(&job_id, JobStepLog::error("failed", &err_msg))
                    .await;
                let _ = self
                    .db
                    .set_container_status(
                        host_id,
                        &container_name,
                        ContainerStatus::Failed,
                        None,
                        None,
                    )
                    .await;
                self.hub.emit(WsEvent::ContainersUpdated { host_id });

                if let Ok(Some(job)) = self
                    .db
                    .update_job_status(
                        &job_id,
                        JobStatus::Failed,
                        Some(&err_msg),
                        None,
                        None,
                        Some(finished_at),
                    )
                    .await
                {
                    self.hub.emit(WsEvent::JobUpdated { job });
                }

                if let Ok(notif_cfg) = self.db.load_notifications_decrypted(&self.crypto).await {
                    self.notifier
                        .notify_event(
                            &notif_cfg,
                            &NotifyEvent {
                                event_type: "container_update_failed".to_string(),
                                title: format!("容器更新失败：{host_name}/{container_name}"),
                                body: err_msg,
                                host_name: Some(host_name),
                                container_name: Some(container_name),
                                status: Some(JobStatus::Failed.as_str().to_string()),
                            },
                        )
                        .await;
                }
            }
        }
    }

    /// Trigger safe self-update of `refit` on local or remote host via sidecar helper.
    pub async fn trigger_self_update(
        &self,
        host_id: i64,
        target_image: Option<String>,
    ) -> std::result::Result<String, OrchestratorError> {
        let (host_name, exec) = self.resolve_executor(host_id).await?;
        let host_write_guard = self.locks.try_host_write(host_id).ok_or_else(|| {
            OrchestratorError::Conflict(format!(
                "节点「{host_name}」当前有容器更新或自更新任务正在执行，请稍后再试"
            ))
        })?;

        let job_id = Uuid::new_v4().to_string();
        let clean_target = target_image
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let initial_job = JobRecord {
            id: job_id.clone(),
            host_id,
            host_name: host_name.clone(),
            container_name: None,
            kind: JobKind::SelfUpdate,
            status: JobStatus::Running,
            from_digest: None,
            to_digest: None,
            summary: format!("正在节点「{host_name}」拉起安全自更新助手"),
            steps: vec![JobStepLog::info(
                "start",
                format!(
                    "开始节点自更新（目标镜像：{}）",
                    clean_target.as_deref().unwrap_or("当前同标签最新版")
                ),
            )],
            started_at: Utc::now(),
            finished_at: None,
        };
        self.db.create_job(&initial_job).await?;
        self.hub.emit(WsEvent::JobUpdated { job: initial_job });

        let orch = self.clone();
        let job_id_clone = job_id.clone();

        tokio::spawn(async move {
            let _host_write_guard = host_write_guard;
            let (progress_tx, log_task) = orch.spawn_progress_forwarder(job_id_clone.clone());

            let res = exec.self_update(clean_target, Some(progress_tx)).await;
            let _ = log_task.await;
            let finished_at = Utc::now();

            match res {
                Ok(outcome) => {
                    orch.record_job_step(
                        &job_id_clone,
                        JobStepLog::info(
                            "helper_started",
                            format!(
                                "自更新助手已启动（容器 {}，目标镜像 {}）",
                                outcome.helper_container_id, outcome.target_image
                            ),
                        ),
                    )
                    .await;
                    if let Ok(Some(job)) = orch
                        .db
                        .update_job_status(
                            &job_id_clone,
                            JobStatus::Succeeded,
                            Some(&outcome.summary),
                            None,
                            None,
                            Some(finished_at),
                        )
                        .await
                    {
                        orch.hub.emit(WsEvent::JobUpdated { job });
                    }
                }
                Err(err) => {
                    let msg = format!("触发安全自更新失败：{err}");
                    orch.record_job_step(&job_id_clone, JobStepLog::error("failed", &msg))
                        .await;
                    if let Ok(Some(job)) = orch
                        .db
                        .update_job_status(
                            &job_id_clone,
                            JobStatus::Failed,
                            Some(&msg),
                            None,
                            None,
                            Some(finished_at),
                        )
                        .await
                    {
                        orch.hub.emit(WsEvent::JobUpdated { job });
                    }
                }
            }
        });

        Ok(job_id)
    }

    fn spawn_progress_forwarder(
        &self,
        job_id: String,
    ) -> (ProgressSender, tokio::task::JoinHandle<()>) {
        let (tx, mut rx) = mpsc::unbounded_channel::<JobStepLog>();
        let db = self.db.clone();
        let hub = self.hub.clone();
        let handle = tokio::spawn(async move {
            while let Some(step) = rx.recv().await {
                if let Err(err) = db.append_job_step(&job_id, &step).await {
                    warn!(job_id = %job_id, error = %err, "failed to persist job step");
                }
                hub.emit(WsEvent::JobLogAppended {
                    job_id: job_id.clone(),
                    step,
                });
            }
        });
        (tx, handle)
    }

    async fn record_job_step(&self, job_id: &str, step: JobStepLog) {
        if let Err(err) = self.db.append_job_step(job_id, &step).await {
            warn!(job_id = %job_id, error = %err, "failed to append job step");
        }
        self.hub.emit(WsEvent::JobLogAppended {
            job_id: job_id.to_string(),
            step,
        });
    }

    /// Decrypt and return ONLY the single best-matching registry credential for `image_ref`.
    pub async fn build_auth_for_image(&self, image_ref: &str) -> Result<Option<RegistryAuth>> {
        let rows = self
            .db
            .list_registries_raw()
            .await
            .map_err(|e| anyhow!("{e}"))?;
        if rows.is_empty() {
            return Ok(None);
        }
        let scopes: Vec<String> = rows.iter().map(|r| r.scope.clone()).collect();
        let Some(matched_scope) = oci::match_registry_scope(&scopes, image_ref) else {
            return Ok(None);
        };
        let Some(row) = rows.iter().find(|r| r.scope == matched_scope) else {
            return Ok(None);
        };
        let plain = self.crypto.decrypt(
            &row.password_ciphertext,
            &row.password_nonce,
            row.scope.as_bytes(),
        )?;
        let password = String::from_utf8(plain)?;
        Ok(Some(RegistryAuth {
            username: row.username.clone(),
            password,
        }))
    }

    /// Assemble minimal on-demand ephemeral credential map containing ONLY credentials
    /// matched by the specified containers' images.
    async fn build_auth_map_for_containers(
        &self,
        containers: &[AgentContainerInfo],
    ) -> Result<HashMap<String, RegistryAuth>> {
        let rows = self
            .db
            .list_registries_raw()
            .await
            .map_err(|e| anyhow!("{e}"))?;
        if rows.is_empty() {
            return Ok(HashMap::new());
        }
        let scopes: Vec<String> = rows.iter().map(|r| r.scope.clone()).collect();
        let mut decrypted_by_scope: HashMap<String, RegistryAuth> = HashMap::new();
        let mut auth_by_image: HashMap<String, RegistryAuth> = HashMap::new();

        for container in containers {
            let Some(matched_scope) = oci::match_registry_scope(&scopes, &container.image_ref)
            else {
                continue;
            };

            let auth = if let Some(cached) = decrypted_by_scope.get(matched_scope) {
                cached.clone()
            } else {
                let Some(row) = rows.iter().find(|r| r.scope == matched_scope) else {
                    continue;
                };
                let plain = self.crypto.decrypt(
                    &row.password_ciphertext,
                    &row.password_nonce,
                    row.scope.as_bytes(),
                )?;
                let cred = RegistryAuth {
                    username: row.username.clone(),
                    password: String::from_utf8(plain)?,
                };
                decrypted_by_scope.insert(matched_scope.to_string(), cred.clone());
                cred
            };

            auth_by_image.insert(container.image_ref.clone(), auth);
        }

        Ok(auth_by_image)
    }
}

struct HostDetectStats {
    host_name: String,
    checked: usize,
    updates_found: Vec<String>,
    errors: usize,
}

fn non_empty_opt(s: &str) -> Option<String> {
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}

/// Reassemble an OCI image reference from `image` and `tag`, using `@` for
/// digest-pinned tags (`sha256:...`, `sha512:...`) and `:` for normal tags.
pub fn compose_image_ref(image: &str, tag: &str) -> String {
    let img = image.trim();
    let t = tag.trim();
    if t.is_empty() {
        img.to_string()
    } else if t.starts_with("sha256:") || t.starts_with("sha512:") {
        format!("{img}@{t}")
    } else {
        format!("{img}:{t}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_image_ref_handles_tags_and_digest_pins() {
        assert_eq!(
            compose_image_ref("ghcr.io/org/app", "v1.2.3"),
            "ghcr.io/org/app:v1.2.3"
        );
        assert_eq!(
            compose_image_ref("ghcr.io/org/app", "sha256:abcdef0123456789"),
            "ghcr.io/org/app@sha256:abcdef0123456789"
        );
        assert_eq!(
            compose_image_ref("registry.local:5000/team/svc", "sha512:deadbeef"),
            "registry.local:5000/team/svc@sha512:deadbeef"
        );
        assert_eq!(compose_image_ref("nginx", ""), "nginx");
    }

    #[tokio::test]
    async fn build_auth_for_digest_pinned_image_matches_registry_scope() {
        let db = Database::connect_in_memory().await.unwrap();
        let crypto = MasterKey::from_bytes([13u8; 32]);
        let (ct, nonce) = crypto.encrypt(b"ghp_secret", b"ghcr.io/myorg").unwrap();
        db.upsert_registry("ghcr.io/myorg", "bot", &ct, &nonce)
            .await
            .unwrap();

        let orch = Orchestrator::new(db, crypto, AgentHub::new(), Notifier::new(), None);
        let pinned_ref = compose_image_ref("ghcr.io/myorg/app", "sha256:0123456789abcdef");
        let auth = orch
            .build_auth_for_image(&pinned_ref)
            .await
            .unwrap()
            .expect("digest-pinned image must match private registry scope");
        assert_eq!(auth.username, "bot");
        assert_eq!(auth.password, "ghp_secret");
    }
}
