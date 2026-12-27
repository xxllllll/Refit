//! Core Docker runtime, OCI Distribution v2 pull-less detection, zero-loss
//! update/rollback state machine, safe self-update helper, maintenance window
//! evaluator, and fine-grained locking primitives for Refit.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use async_trait::async_trait;
use bollard::Docker;
use refit_protocol::rpc::{
    AgentContainerInfo, ContainerUpdateResult, RegistryAuth, SelfUpdateResult,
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

/// Per-container outcome produced by server-side pull-less OCI v2 detection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerDetectResult {
    pub name: String,
    pub image_ref: String,
    pub current_digest: String,
    pub remote_digest: Option<String>,
    pub update_available: bool,
    pub error: Option<String>,
}

/// Unified host execution abstraction implemented by both [`LocalExecutor`]
/// (local Docker socket) and `RemoteExecutor` (Agent WebSocket RPC in `refit-server`).
#[async_trait]
pub trait HostExecutor: Send + Sync {
    async fn host_platform(&self) -> oci::Platform;

    async fn list_containers(&self) -> Result<Vec<AgentContainerInfo>>;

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

/// Perform server-side pull-less OCI v2 update detection for a host's container
/// inventory using a shared [`oci::OciClient`] and the host's target platform.
///
/// `auth_by_image` is keyed by each container's exact `image_ref`; credentials
/// remain strictly on the control plane and are never dispatched to agents
/// during detection.
pub async fn detect_container_updates(
    oci_client: &oci::OciClient,
    containers: &[AgentContainerInfo],
    platform: &oci::Platform,
    auth_by_image: &HashMap<String, RegistryAuth>,
) -> Vec<ContainerDetectResult> {
    struct PendingCheck<'a> {
        container: &'a AgentContainerInfo,
        local_digests: Vec<String>,
    }

    let mut results: Vec<ContainerDetectResult> = Vec::with_capacity(containers.len());
    let mut pending_checks: Vec<PendingCheck<'_>> = Vec::new();
    let mut batch_items: Vec<oci::BatchDetectItem> = Vec::new();

    for container in containers {
        if container.image_ref.trim().is_empty() {
            results.push(ContainerDetectResult {
                name: container.name.clone(),
                image_ref: container.image_ref.clone(),
                current_digest: container.current_digest.clone(),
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
                    name: container.name.clone(),
                    image_ref: container.image_ref.clone(),
                    current_digest: container.current_digest.clone(),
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
                name: container.name.clone(),
                image_ref: container.image_ref.clone(),
                current_digest: container.current_digest.clone(),
                remote_digest: Some(parsed.tag),
                update_available: false,
                error: None,
            });
            continue;
        }

        let mut local_digests = Vec::with_capacity(container.local_digests.len() + 1);
        for d in &container.local_digests {
            if !d.is_empty() && !local_digests.contains(d) {
                local_digests.push(d.clone());
            }
        }
        if !container.current_digest.is_empty()
            && !local_digests.contains(&container.current_digest)
        {
            local_digests.push(container.current_digest.clone());
        }

        let auth = auth_by_image.get(&container.image_ref).cloned();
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

    let batch_outcomes = oci_client.detect_batch(batch_items, platform).await;

    for (pending, outcome) in pending_checks.into_iter().zip(batch_outcomes.into_iter()) {
        let c = pending.container;
        match outcome {
            Ok(remote) => {
                let up_to_date = remote.matches_any_local(&pending.local_digests);
                results.push(ContainerDetectResult {
                    name: c.name.clone(),
                    image_ref: c.image_ref.clone(),
                    current_digest: c.current_digest.clone(),
                    remote_digest: Some(remote.top_digest),
                    update_available: !up_to_date,
                    error: None,
                });
            }
            Err(err) => {
                results.push(ContainerDetectResult {
                    name: c.name.clone(),
                    image_ref: c.image_ref.clone(),
                    current_digest: c.current_digest.clone(),
                    remote_digest: None,
                    update_available: false,
                    error: Some(err.to_string()),
                });
            }
        }
    }

    results.sort_by(|a, b| a.name.cmp(&b.name));
    results
}

#[async_trait]
impl HostExecutor for LocalExecutor {
    async fn host_platform(&self) -> oci::Platform {
        let (os, arch, variant) = docker::daemon_platform(&self.docker).await;
        oci::Platform::new(os, arch, variant)
    }

    async fn list_containers(&self) -> Result<Vec<AgentContainerInfo>> {
        docker::list_containers(&self.docker).await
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
    fn normalize_platform_roundtrips_arbitrary_variants() {
        for (os, raw_arch, exp_arch, exp_var) in [
            ("linux", "x86_64", "amd64", None),
            ("linux", "aarch64", "arm64", Some("v8")),
            ("linux", "arm64/v8", "arm64", Some("v8")),
            ("linux", "arm/v7", "arm", Some("v7")),
            ("linux", "arm/v5", "arm", Some("v5")),
        ] {
            let (o, a, v) = docker::normalize_platform(os, raw_arch);
            assert_eq!(o, os);
            assert_eq!(a, exp_arch);
            assert_eq!(v.as_deref(), exp_var);
            let p = oci::Platform::new(o, a, v);
            let (o2, a2, v2) = docker::normalize_platform(&p.os, &p.arch_with_variant());
            assert_eq!(oci::Platform::new(o2, a2, v2), p);
        }
    }

    #[tokio::test]
    async fn detect_container_updates_handles_multi_arch_shared_cache_and_errors() {
        use std::collections::BTreeMap;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let head_hits = Arc::new(AtomicUsize::new(0));
        let get_hits = Arc::new(AtomicUsize::new(0));
        let head_srv = Arc::clone(&head_hits);
        let get_srv = Arc::clone(&get_hits);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let top_digest = "sha256:index00000000000000000000000000000000000000000000000000000000001";
        let amd64_child = "sha256:amd64child000000000000000000000000000000000000000000000000000001";
        let arm64_child = "sha256:arm64child000000000000000000000000000000000000000000000000000002";

        let index_body = serde_json::json!({
            "schemaVersion": 2,
            "mediaType": "application/vnd.oci.image.index.v1+json",
            "manifests": [
                {
                    "mediaType": "application/vnd.oci.image.manifest.v1+json",
                    "digest": amd64_child,
                    "size": 100,
                    "platform": { "os": "linux", "architecture": "amd64" }
                },
                {
                    "mediaType": "application/vnd.oci.image.manifest.v1+json",
                    "digest": arm64_child,
                    "size": 100,
                    "platform": { "os": "linux", "architecture": "arm64", "variant": "v8" }
                }
            ]
        })
        .to_string();

        let server = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let body = index_body.clone();
                let head_srv = Arc::clone(&head_srv);
                let get_srv = Arc::clone(&get_srv);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let path = parts.next().unwrap_or("");

                    if method == "HEAD" {
                        head_srv.fetch_add(1, Ordering::SeqCst);
                    } else {
                        get_srv.fetch_add(1, Ordering::SeqCst);
                    }

                    let resp = if path == "/v2/org/app/manifests/latest"
                        || path == "/v2/org/batch/manifests/latest"
                    {
                        if method == "HEAD" {
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.oci.image.index.v1+json\r\nDocker-Content-Digest: {top_digest}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            )
                        } else {
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.oci.image.index.v1+json\r\nDocker-Content-Digest: {top_digest}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            )
                        }
                    } else if path == "/v2/org/flakyget/manifests/latest" {
                        if method == "HEAD" {
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/vnd.oci.image.index.v1+json\r\nDocker-Content-Digest: {top_digest}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            )
                        } else {
                            "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                .to_string()
                        }
                    } else if path == "/v2/org/broken/manifests/latest" {
                        "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string()
                    } else {
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string()
                    };
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });

        let client = oci::OciClient::with_config(
            128,
            Duration::from_secs(300),
            Duration::from_secs(5),
            4,
            Some("http".into()),
        );
        let mk = |name: &str, image_ref: &str, cur: &str, locals: Vec<&str>| AgentContainerInfo {
            id: format!("id-{name}"),
            name: name.into(),
            image: image_ref.into(),
            tag: "latest".into(),
            image_ref: image_ref.into(),
            current_digest: cur.into(),
            local_digests: locals.into_iter().map(String::from).collect(),
            running: true,
            compose_project: None,
            compose_service: None,
            labels: BTreeMap::new(),
        };

        let app_ref = format!("{addr}/org/app:latest");
        let batch_ref = format!("{addr}/org/batch:latest");
        let flaky_ref = format!("{addr}/org/flakyget:latest");
        let broken_ref = format!("{addr}/org/broken:latest");
        let pinned_ref = format!(
            "{addr}/org/pinned@sha256:1111111111111111111111111111111111111111111111111111111111111111"
        );
        let amd64 = oci::Platform::new("linux", "amd64", None);
        let arm64 = oci::Platform::new("linux", "arm64", Some("v8".into()));

        // 1. Cross-host shared cache ordering regression:
        //    Host A (amd64) holds `top_digest` -> HEAD short-circuits without GET.
        let res_a = detect_container_updates(
            &client,
            &[mk("app", &app_ref, top_digest, vec![top_digest])],
            &amd64,
            &HashMap::new(),
        )
        .await;
        assert!(res_a[0].error.is_none());
        assert!(!res_a[0].update_available);
        assert_eq!(head_hits.load(Ordering::SeqCst), 1);
        assert_eq!(get_hits.load(Ordering::SeqCst), 0);

        //    Host B (same amd64 platform) holds ONLY `amd64_child` -> MUST bypass
        //    the partial cache entry, resolve the child via GET, upgrade cache, and
        //    report `up_to_date` (no false positive!).
        let res_b = detect_container_updates(
            &client,
            &[mk("app", &app_ref, "sha256:localimageid", vec![amd64_child])],
            &amd64,
            &HashMap::new(),
        )
        .await;
        assert!(res_b[0].error.is_none());
        assert!(
            !res_b[0].update_available,
            "child-only host must NOT false-positive after top-digest host warmed cache"
        );
        assert_eq!(get_hits.load(Ordering::SeqCst), 1);

        //    Host C (same amd64 platform) with child digest OR stale digest -> hits upgraded
        //    shared cache with ZERO additional HTTP requests!
        let head_before_c = head_hits.load(Ordering::SeqCst);
        let get_before_c = get_hits.load(Ordering::SeqCst);
        let res_c = detect_container_updates(
            &client,
            &[
                mk("app-child", &app_ref, amd64_child, vec![amd64_child]),
                mk("app-stale", &app_ref, "sha256:stale", vec!["sha256:stale"]),
            ],
            &amd64,
            &HashMap::new(),
        )
        .await;
        assert_eq!(head_hits.load(Ordering::SeqCst), head_before_c);
        assert_eq!(get_hits.load(Ordering::SeqCst), get_before_c);
        assert!(!res_c.iter().find(|r| r.name == "app-child").unwrap().update_available);
        assert!(res_c.iter().find(|r| r.name == "app-stale").unwrap().update_available);

        // 2. Same-batch mixed local_digests regression: one container holds top_digest,
        //    sibling holds only amd64_child -> intersection prevents unsafe short-circuit,
        //    both accurately report up_to_date.
        let batch_res = detect_container_updates(
            &client,
            &[
                mk("b-top", &batch_ref, top_digest, vec![top_digest]),
                mk("b-child", &batch_ref, amd64_child, vec![amd64_child]),
            ],
            &amd64,
            &HashMap::new(),
        )
        .await;
        assert!(!batch_res.iter().find(|r| r.name == "b-top").unwrap().update_available);
        assert!(!batch_res.iter().find(|r| r.name == "b-child").unwrap().update_available);

        // 3. Multi-arch arm64/v8 host: matches arm64_child -> up_to_date; amd64_child -> update;
        //    second arm64 call hits arm64 cache cleanly (0 extra HTTP requests).
        let head_before_arm = head_hits.load(Ordering::SeqCst);
        let res_arm1 = detect_container_updates(
            &client,
            &[mk("app", &app_ref, arm64_child, vec![arm64_child])],
            &arm64,
            &HashMap::new(),
        )
        .await;
        assert!(res_arm1[0].error.is_none());
        assert!(!res_arm1[0].update_available, "arm64 child must match arm64 host");
        assert!(head_hits.load(Ordering::SeqCst) > head_before_arm);

        let head_after_arm1 = head_hits.load(Ordering::SeqCst);
        let get_after_arm1 = get_hits.load(Ordering::SeqCst);
        let res_arm2 = detect_container_updates(
            &client,
            &[mk("app", &app_ref, amd64_child, vec![amd64_child])],
            &arm64,
            &HashMap::new(),
        )
        .await;
        assert_eq!(head_hits.load(Ordering::SeqCst), head_after_arm1);
        assert_eq!(get_hits.load(Ordering::SeqCst), get_after_arm1);
        assert!(res_arm2[0].error.is_none());
        assert!(res_arm2[0].update_available, "arm64 host must not match amd64 child");

        // 4. Error paths: HEAD 500, multi-arch GET 500 (must NOT swallow error or poison cache),
        //    empty image ref, invalid image ref, and digest-pinned image.
        let err_res = detect_container_updates(
            &client,
            &[
                mk("broken", &broken_ref, "sha256:old", vec![]),
                mk("flaky", &flaky_ref, amd64_child, vec![amd64_child]),
                mk("empty", "", "sha256:old", vec![]),
                mk("invalid", "://bad ref", "sha256:old", vec![]),
                mk("pinned", &pinned_ref, "sha256:1111111111111111111111111111111111111111111111111111111111111111", vec![]),
            ],
            &amd64,
            &HashMap::new(),
        )
        .await;
        let broken = err_res.iter().find(|r| r.name == "broken").unwrap();
        assert!(broken.error.is_some());
        assert!(!broken.update_available);

        let flaky = err_res.iter().find(|r| r.name == "flaky").unwrap();
        assert!(
            flaky.error.is_some(),
            "multi-arch GET 500 must surface explicit error instead of swallowing"
        );
        assert!(!flaky.update_available);

        // Verify flaky failure was NOT cached (second call retries registry instead of returning cached Ok).
        let head_before_retry = head_hits.load(Ordering::SeqCst);
        let flaky_retry = detect_container_updates(
            &client,
            &[mk("flaky", &flaky_ref, amd64_child, vec![amd64_child])],
            &amd64,
            &HashMap::new(),
        )
        .await;
        assert!(flaky_retry[0].error.is_some());
        assert!(head_hits.load(Ordering::SeqCst) > head_before_retry);

        assert!(err_res.iter().find(|r| r.name == "empty").unwrap().error.is_some());
        assert!(err_res.iter().find(|r| r.name == "invalid").unwrap().error.is_some());

        let pinned = err_res.iter().find(|r| r.name == "pinned").unwrap();
        assert!(pinned.error.is_none());
        assert!(!pinned.update_available);

        server.abort();
    }
}
