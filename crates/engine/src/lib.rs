//! Core Docker runtime, OCI Distribution v2 pull-less detection, zero-loss
//! update/rollback state machine, safe self-update helper, maintenance window
//! evaluator, and fine-grained locking primitives for Refit.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use async_trait::async_trait;
use bollard::Docker;
use bollard::query_parameters::InspectImageOptions;
use refit_protocol::rpc::{
    AgentContainerInfo, ContainerDetectResult, ContainerUpdateResult, RegistryAuth,
    SelfUpdateResult,
};
use refit_protocol::{JobStatus, JobStepLog};

pub use refit_protocol as protocol;

pub mod docker;
pub mod locks;
pub mod oci;
pub mod self_update;
pub mod updater;
pub mod window;

/// Crate version constant exported for diagnostics and HTTP user-agent.
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Streaming channel used by executors to push structured job step logs.
pub type ProgressSender = tokio::sync::mpsc::UnboundedSender<JobStepLog>;

/// Runtime parameters governing a single container update execution.
#[derive(Debug, Clone)]
pub struct UpdateOptions {
    pub auth: Option<RegistryAuth>,
    pub health_check: bool,
    pub health_timeout_secs: u64,
    pub cleanup_old_image: bool,
}

/// Unified host execution abstraction implemented by both [`LocalExecutor`]
/// (local Docker socket) and `RemoteExecutor` (Agent WebSocket RPC in `refit-server`).
#[async_trait]
pub trait HostExecutor: Send + Sync {
    async fn list_containers(&self) -> Result<Vec<AgentContainerInfo>>;

    async fn detect_updates(
        &self,
        names: Vec<String>,
        auth_by_image: HashMap<String, RegistryAuth>,
    ) -> Result<Vec<ContainerDetectResult>>;

    async fn update_container(
        &self,
        name: &str,
        options: UpdateOptions,
        progress: Option<ProgressSender>,
    ) -> Result<ContainerUpdateResult>;

    async fn self_update(
        &self,
        target_image: Option<String>,
        progress: Option<ProgressSender>,
    ) -> Result<SelfUpdateResult>;
}

/// Local Docker daemon executor used directly by `refit server` (for the local
/// host) and by `refit agent` (on remote hosts).
#[derive(Debug, Clone)]
pub struct LocalExecutor {
    docker: Docker,
    oci: oci::OciClient,
    locks: Arc<locks::LockManager>,
}

impl LocalExecutor {
    /// Connect to the local Docker/Podman daemon using standard defaults
    /// (`DOCKER_HOST`, `/var/run/docker.sock`, etc.).
    pub fn connect_local_defaults() -> Result<Self> {
        let docker =
            Docker::connect_with_local_defaults().context("连接本机 Docker Daemon 失败")?;
        Ok(Self::with_docker(docker))
    }

    /// Construct a [`LocalExecutor`] around an existing [`bollard::Docker`] client.
    pub fn with_docker(docker: Docker) -> Self {
        Self {
            docker,
            oci: oci::OciClient::new(),
            locks: Arc::new(locks::LockManager::new()),
        }
    }

    /// Query the connected Docker daemon version string, returning `None` if unavailable.
    pub async fn docker_version(&self) -> Option<String> {
        self.docker.version().await.ok().and_then(|v| v.version)
    }

    /// Borrow the underlying [`bollard::Docker`] client.
    pub fn docker(&self) -> &Docker {
        &self.docker
    }

    /// Borrow this host's fine-grained [`locks::LockManager`].
    pub fn locks(&self) -> &locks::LockManager {
        &self.locks
    }
}

/// Resolve the most specific registry credential from `auth_by_image` for a
/// container's `image_ref` and normalized [`oci::ImageRef`].
fn lookup_auth_for_image(
    auth_by_image: &HashMap<String, RegistryAuth>,
    raw_image_ref: &str,
    parsed: &oci::ImageRef,
) -> Option<RegistryAuth> {
    if auth_by_image.is_empty() {
        return None;
    }
    if let Some(auth) = auth_by_image.get(raw_image_ref) {
        return Some(auth.clone());
    }
    if let Some(auth) = auth_by_image.get(&parsed.canonical_scope) {
        return Some(auth.clone());
    }
    let scopes: Vec<String> = auth_by_image.keys().cloned().collect();
    oci::match_registry_scope(&scopes, raw_image_ref)
        .and_then(|matched| auth_by_image.get(matched))
        .cloned()
}

#[async_trait]
impl HostExecutor for LocalExecutor {
    async fn list_containers(&self) -> Result<Vec<AgentContainerInfo>> {
        docker::list_containers(&self.docker).await
    }

    async fn detect_updates(
        &self,
        names: Vec<String>,
        auth_by_image: HashMap<String, RegistryAuth>,
    ) -> Result<Vec<ContainerDetectResult>> {
        let _detect_guard = self.locks.try_lock_detect()?;

        let all_containers = docker::list_containers(&self.docker).await?;
        let requested_set: HashSet<String> = names
            .iter()
            .map(|n| docker::strip_leading_slash(n).to_string())
            .filter(|n| !n.is_empty())
            .collect();

        let target_containers: Vec<AgentContainerInfo> = if requested_set.is_empty() {
            all_containers
        } else {
            all_containers
                .into_iter()
                .filter(|c| requested_set.contains(&c.name))
                .collect()
        };

        let found_names: HashSet<&str> = target_containers.iter().map(|c| c.name.as_str()).collect();
        let mut results: Vec<ContainerDetectResult> = Vec::with_capacity(
            target_containers.len() + requested_set.len().saturating_sub(found_names.len()),
        );

        // Explicitly surface missing requested containers instead of silently dropping them.
        if !requested_set.is_empty() {
            let mut missing: Vec<String> = requested_set
                .iter()
                .filter(|name| !found_names.contains(name.as_str()))
                .cloned()
                .collect();
            missing.sort();
            for name in missing {
                results.push(ContainerDetectResult {
                    name,
                    image_ref: String::new(),
                    current_digest: String::new(),
                    remote_digest: None,
                    update_available: false,
                    error: Some("目标容器不存在于当前主机".into()),
                });
            }
        }

        let (os, arch, variant) = docker::daemon_platform(&self.docker).await;
        let platform = oci::Platform::new(os, arch, variant);

        // Prepare batch items for remote OCI queries, caching local image inspects.
        struct PendingCheck {
            container: AgentContainerInfo,
            local_digests: Vec<String>,
        }

        let mut pending_checks: Vec<PendingCheck> = Vec::new();
        let mut batch_items: Vec<oci::BatchDetectItem> = Vec::new();
        let mut local_digest_cache: HashMap<String, Vec<String>> = HashMap::new();

        for container in target_containers {
            if container.image_ref.trim().is_empty() {
                results.push(ContainerDetectResult {
                    name: container.name,
                    image_ref: container.image_ref,
                    current_digest: container.current_digest,
                    remote_digest: None,
                    update_available: false,
                    error: Some("容器缺少有效的镜像引用".into()),
                });
                continue;
            }

            let parsed = match oci::normalize_image_ref(&container.image_ref) {
                Ok(p) => p,
                Err(err) => {
                    results.push(ContainerDetectResult {
                        name: container.name,
                        image_ref: container.image_ref,
                        current_digest: container.current_digest,
                        remote_digest: None,
                        update_available: false,
                        error: Some(format!("解析镜像引用失败: {err}")),
                    });
                    continue;
                }
            };

            // Immutable digest-pinned containers never report an update available.
            if parsed.is_digest_pinned() {
                results.push(ContainerDetectResult {
                    name: container.name,
                    image_ref: container.image_ref,
                    current_digest: container.current_digest,
                    remote_digest: Some(parsed.tag),
                    update_available: false,
                    error: None,
                });
                continue;
            }

            let local_digests = if let Some(cached) = local_digest_cache.get(&container.image_ref) {
                cached.clone()
            } else {
                let mut digests = self
                    .docker
                    .inspect_image(&container.image_ref, None::<InspectImageOptions>)
                    .await
                    .map(|img| docker::collect_local_digests(&img))
                    .unwrap_or_default();
                if !container.current_digest.is_empty()
                    && !digests.contains(&container.current_digest)
                {
                    digests.push(container.current_digest.clone());
                }
                local_digest_cache.insert(container.image_ref.clone(), digests.clone());
                digests
            };

            let auth = lookup_auth_for_image(&auth_by_image, &container.image_ref, &parsed);
            batch_items.push(oci::BatchDetectItem {
                image_ref: parsed,
                local_digests: local_digests.clone(),
                auth,
            });
            pending_checks.push(PendingCheck {
                container,
                local_digests,
            });
        }

        let batch_outcomes = self.oci.detect_batch(batch_items, &platform).await;

        for (pending, outcome) in pending_checks.into_iter().zip(batch_outcomes.into_iter()) {
            let c = pending.container;
            match outcome {
                Ok(remote) => {
                    let up_to_date = remote.matches_any_local(&pending.local_digests);
                    results.push(ContainerDetectResult {
                        name: c.name,
                        image_ref: c.image_ref,
                        current_digest: c.current_digest,
                        remote_digest: Some(remote.top_digest),
                        update_available: !up_to_date,
                        error: None,
                    });
                }
                Err(err) => {
                    results.push(ContainerDetectResult {
                        name: c.name,
                        image_ref: c.image_ref,
                        current_digest: c.current_digest,
                        remote_digest: None,
                        update_available: false,
                        error: Some(err.to_string()),
                    });
                }
            }
        }

        results.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(results)
    }

    async fn update_container(
        &self,
        name: &str,
        options: UpdateOptions,
        progress: Option<ProgressSender>,
    ) -> Result<ContainerUpdateResult> {
        let clean_name = docker::strip_leading_slash(name);
        if clean_name.is_empty() {
            return Err(anyhow!("容器名称不能为空"));
        }

        // Check if target container is our own running Refit container before
        // taking a normal container lock: self-updates must route through the
        // safe transient helper container and hold the exclusive host write lock.
        let self_id = self_update::detect_self_container_id();
        if self_id.is_some()
            && let Ok(inspect) = self.docker.inspect_container(clean_name, None).await
            && let Some(target_id) = inspect.id.as_deref()
            && self_update::is_self_container(self_id.as_deref(), target_id)
        {
            let _self_guard = self.locks.try_lock_self_update()?;
            let current_digest = inspect.image.clone().unwrap_or_default();
            let res = self_update::trigger_self_update_for_container(
                &self.docker,
                target_id,
                None,
                options.auth.as_ref(),
                progress.as_ref(),
            )
            .await?;

            return Ok(ContainerUpdateResult {
                name: clean_name.to_string(),
                from_digest: current_digest,
                to_digest: None,
                status: JobStatus::Succeeded,
                summary: res.summary,
                old_image_removed: false,
            });
        }

        let _container_guard = self.locks.try_lock_container(clean_name)?;
        updater::update_container(&self.docker, clean_name, &options, None, progress.as_ref()).await
    }

    async fn self_update(
        &self,
        target_image: Option<String>,
        progress: Option<ProgressSender>,
    ) -> Result<SelfUpdateResult> {
        let _self_guard = self.locks.try_lock_self_update()?;
        self_update::trigger_self_update(&self.docker, target_image, None, progress.as_ref()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_auth_for_image_prefers_exact_then_canonical_then_longest_scope() {
        let mut map = HashMap::new();
        map.insert(
            "ghcr.io".to_string(),
            RegistryAuth {
                username: "root".into(),
                password: "p1".into(),
            },
        );
        map.insert(
            "ghcr.io/org/app".to_string(),
            RegistryAuth {
                username: "scoped".into(),
                password: "p2".into(),
            },
        );
        map.insert(
            "docker.io".to_string(),
            RegistryAuth {
                username: "hub".into(),
                password: "p3".into(),
            },
        );

        let parsed_app = oci::normalize_image_ref("ghcr.io/org/app:v2").unwrap();
        let auth_app = lookup_auth_for_image(&map, "ghcr.io/org/app:v2", &parsed_app).unwrap();
        assert_eq!(auth_app.username, "scoped");

        let parsed_other = oci::normalize_image_ref("ghcr.io/org/other:v1").unwrap();
        let auth_other =
            lookup_auth_for_image(&map, "ghcr.io/org/other:v1", &parsed_other).unwrap();
        assert_eq!(auth_other.username, "root");

        let parsed_nginx = oci::normalize_image_ref("nginx:alpine").unwrap();
        let auth_nginx = lookup_auth_for_image(&map, "nginx:alpine", &parsed_nginx).unwrap();
        assert_eq!(auth_nginx.username, "hub");
    }
}
