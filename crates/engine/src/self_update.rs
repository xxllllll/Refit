//! Safe self-update orchestration via a transient, auto-removed helper container.
//!
//! When Refit (`server` or `agent`) updates its own running container, stopping
//! itself directly would terminate the process mid-flight. Instead, we:
//! 1. Detect our own container ID from `/proc/self/mountinfo`, `/proc/self/cgroup`,
//!    or container hostname.
//! 2. Pull the target image.
//! 3. Launch an ephemeral `AutoRemove: true` helper container mounting the host
//!    Docker socket and running `self-update-helper --target-container <name> --target-image <ref>`.
//! 4. The helper container reuses `updater::update_container` to perform a
//!    zero-loss replacement with automatic rollback on failure.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use bollard::Docker;
use bollard::models::{ContainerCreateBody, ContainerInspectResponse, HostConfig};
use bollard::query_parameters::{CreateContainerOptions, InspectImageOptions};
use refit_protocol::rpc::{RegistryAuth, SelfUpdateResult};
use refit_protocol::{JobStatus, LogLevel};
use uuid::Uuid;

use crate::docker::{self, REFIT_ROLE_LABEL};
use crate::updater::{self, emit_step};
use crate::{ProgressSender, UpdateOptions};

/// Default Docker Unix socket path inside containers and on Linux hosts.
const DEFAULT_DOCKER_SOCK: &str = "/var/run/docker.sock";

/// Validate that a candidate string looks like a 12..=64 hex container ID.
pub(crate) fn looks_like_container_id(candidate: &str) -> bool {
    let s = candidate.trim();
    (s.len() == 64 || s.len() == 12) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Extract a 64-char hex container ID from `/proc/self/mountinfo` lines.
///
/// Works reliably under both cgroup v1 and cgroup v2 (where `/proc/self/cgroup`
/// often only contains `0::/`).
pub(crate) fn parse_container_id_from_mountinfo(content: &str) -> Option<String> {
    for line in content.lines() {
        for marker in ["/docker/containers/", "/containers/"] {
            if let Some(pos) = line.find(marker) {
                let rest = &line[pos + marker.len()..];
                let candidate = rest.split('/').next().unwrap_or_default();
                if candidate.len() == 64 && candidate.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Some(candidate.to_ascii_lowercase());
                }
            }
        }
    }
    None
}

/// Extract a 64-char hex container ID from `/proc/self/cgroup` lines.
///
/// Supports Docker cgroupfs (`/docker/<id>`), systemd scopes
/// (`docker-<id>.scope`, `cri-containerd-<id>.scope`, `libpod-<id>.scope`),
/// and containerd paths.
pub(crate) fn parse_container_id_from_cgroup(content: &str) -> Option<String> {
    for line in content.lines() {
        let Some(path) = line.rsplit(':').next() else {
            continue;
        };
        for segment in path.split('/') {
            let trimmed = segment.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Some(trimmed.to_ascii_lowercase());
            }
            for prefix in ["docker-", "cri-containerd-", "libpod-"] {
                if let Some(rest) = trimmed.strip_prefix(prefix) {
                    let id = rest.strip_suffix(".scope").unwrap_or(rest);
                    if id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Some(id.to_ascii_lowercase());
                    }
                }
            }
        }
    }
    None
}

/// Detect the container ID of the currently running Refit process, if it is
/// executing inside a Docker/OCI container.
///
/// Checks `/proc/self/mountinfo`, `/proc/self/cgroup`, and (only when container
/// marker files `/.dockerenv` or `/run/.containerenv` exist) the container
/// hostname.
pub fn detect_self_container_id() -> Option<String> {
    if let Ok(mountinfo) = std::fs::read_to_string("/proc/self/mountinfo")
        && let Some(id) = parse_container_id_from_mountinfo(&mountinfo)
    {
        return Some(id);
    }

    if let Ok(cgroup) = std::fs::read_to_string("/proc/self/cgroup")
        && let Some(id) = parse_container_id_from_cgroup(&cgroup)
    {
        return Some(id);
    }

    // Only trust hostname as a fallback container ID if we are genuinely inside a container.
    let in_container =
        Path::new("/.dockerenv").exists() || Path::new("/run/.containerenv").exists();
    if in_container {
        if let Ok(hostname) = std::env::var("HOSTNAME")
            && looks_like_container_id(&hostname)
        {
            return Some(hostname.trim().to_ascii_lowercase());
        }
        if let Ok(hostname) = std::fs::read_to_string("/etc/hostname")
            && looks_like_container_id(&hostname)
        {
            return Some(hostname.trim().to_ascii_lowercase());
        }
    }

    None
}

/// Compare an optional detected self container ID against an inspected
/// container's full 64-char ID (supports both full 64-char and 12-char short IDs).
pub fn is_self_container(self_id: Option<&str>, candidate_id: &str) -> bool {
    let Some(self_id) = self_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let candidate = candidate_id.trim();
    if candidate.is_empty() {
        return false;
    }

    let a = self_id.to_ascii_lowercase();
    let b = candidate.to_ascii_lowercase();
    a == b
        || (a.len() >= 12 && b.starts_with(&a))
        || (b.len() >= 12 && a.starts_with(&b))
}

/// Determine the host-side Docker socket path mounted into the current container,
/// falling back to `/var/run/docker.sock`.
pub(crate) fn detect_host_docker_sock_path(inspect: &ContainerInspectResponse) -> String {
    if let Some(mounts) = inspect.mounts.as_ref() {
        for mount in mounts {
            let dest = mount.destination.as_deref().unwrap_or_default();
            if (dest == DEFAULT_DOCKER_SOCK || dest.ends_with("/docker.sock"))
                && let Some(src) = mount.source.as_deref().filter(|s| !s.is_empty())
            {
                return src.to_string();
            }
        }
    }
    DEFAULT_DOCKER_SOCK.to_string()
}

/// Spawn a transient `self-update-helper` container to safely replace the
/// currently running Refit container.
pub async fn trigger_self_update(
    docker: &Docker,
    target_image: Option<String>,
    auth: Option<&RegistryAuth>,
    progress: Option<&ProgressSender>,
) -> Result<SelfUpdateResult> {
    let self_id = detect_self_container_id()
        .ok_or_else(|| anyhow!("当前 Refit 进程未运行在 Docker 容器中，无法执行容器自更新"))?;

    trigger_self_update_for_container(docker, &self_id, target_image, auth, progress).await
}

/// Spawn a transient `self-update-helper` container for a specific container ID/name.
pub(crate) async fn trigger_self_update_for_container(
    docker: &Docker,
    self_ref: &str,
    target_image: Option<String>,
    auth: Option<&RegistryAuth>,
    progress: Option<&ProgressSender>,
) -> Result<SelfUpdateResult> {
    emit_step(
        progress,
        "self_update_inspect",
        LogLevel::Info,
        "正在检测当前 Refit 容器信息以准备安全自更新",
    );

    let inspect = docker
        .inspect_container(self_ref, None)
        .await
        .with_context(|| format!("无法 inspect 自身容器 `{self_ref}`"))?;

    let self_name = inspect
        .name
        .as_deref()
        .map(docker::strip_leading_slash)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("自身容器 inspect 缺少名称"))?
        .to_string();

    let current_image = inspect
        .config
        .as_ref()
        .and_then(|c| c.image.clone())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("自身容器 `{self_name}` 缺少镜像配置"))?;

    let effective_image = target_image
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or(current_image);

    // Pull target image before creating helper so any pull failure leaves self untouched.
    // If remote pull fails (e.g. locally built & pushed image via `docker load` / `host-ssh`),
    // fall back to the local image when it already exists on the host Docker daemon.
    if let Err(pull_err) = updater::pull_image(docker, &effective_image, auth, progress).await {
        if docker
            .inspect_image(&effective_image, None::<InspectImageOptions>)
            .await
            .is_ok()
        {
            emit_step(
                progress,
                "pull",
                LogLevel::Warn,
                format!(
                    "远端拉取镜像 `{effective_image}` 失败（{pull_err:#}），但本地已存在该镜像，将继续使用本地镜像执行旁路自更新"
                ),
            );
        } else {
            return Err(pull_err);
        }
    }

    let host_sock = detect_host_docker_sock_path(&inspect);
    let short_uid = &Uuid::new_v4().simple().to_string()[..8];
    let helper_name = format!("refit-self-update-helper-{short_uid}");

    let mut labels = HashMap::new();
    labels.insert(REFIT_ROLE_LABEL.to_string(), "self-update-helper".to_string());
    labels.insert("io.refit.target".to_string(), self_name.clone());

    let helper_body = ContainerCreateBody {
        image: Some(effective_image.clone()),
        cmd: Some(vec![
            "self-update-helper".to_string(),
            "--target-container".to_string(),
            self_name.clone(),
            "--target-image".to_string(),
            effective_image.clone(),
        ]),
        labels: Some(labels),
        host_config: Some(HostConfig {
            binds: Some(vec![format!("{host_sock}:{DEFAULT_DOCKER_SOCK}")]),
            auto_remove: Some(true),
            ..Default::default()
        }),
        ..Default::default()
    };

    emit_step(
        progress,
        "self_update_helper",
        LogLevel::Info,
        format!("正在拉起一次性旁路自更新助手容器 `{helper_name}`"),
    );

    let created = docker
        .create_container(
            Some(CreateContainerOptions {
                name: Some(helper_name.clone()),
                ..Default::default()
            }),
            helper_body,
        )
        .await
        .with_context(|| format!("创建自更新助手容器 `{helper_name}` 失败"))?;

    docker
        .start_container(&created.id, None)
        .await
        .with_context(|| format!("启动自更新助手容器 `{helper_name}` 失败"))?;

    let summary = format!(
        "已启动旁路自更新助手 `{helper_name}`，即将无损替换 `{self_name}` 为 `{effective_image}`"
    );
    emit_step(progress, "self_update_helper", LogLevel::Info, summary.clone());

    Ok(SelfUpdateResult {
        helper_container_id: created.id,
        target_image: effective_image,
        summary,
    })
}

/// Entrypoint executed inside the transient `refit self-update-helper` container.
///
/// Connects to the mounted Docker socket and invokes the standard zero-loss
/// update & rollback state machine against `target_container`. Because the
/// parent Refit process already pulled `target_image` (using ephemeral
/// credentials when needed) before spawning this helper, the helper reuses the
/// local image when already present instead of issuing an unauthenticated pull.
pub async fn run_self_update_helper(target_container: &str, target_image: &str) -> Result<()> {
    let target_container = docker::strip_leading_slash(target_container);
    let target_image = target_image.trim();

    if target_container.is_empty() {
        return Err(anyhow!("self-update-helper 缺少有效的 --target-container 参数"));
    }
    if target_image.is_empty() {
        return Err(anyhow!("self-update-helper 缺少有效的 --target-image 参数"));
    }

    // Allow the spawning parent Refit process a brief moment to flush its HTTP/WS response.
    tokio::time::sleep(Duration::from_millis(500)).await;

    let docker = Docker::connect_with_local_defaults()
        .context("self-update-helper 连接本机 Docker Socket 失败")?;

    run_self_update_helper_with_docker(&docker, target_container, target_image).await
}

pub(crate) async fn run_self_update_helper_with_docker(
    docker: &Docker,
    target_container: &str,
    target_image: &str,
) -> Result<()> {
    let target_container = docker::strip_leading_slash(target_container);
    let target_image = target_image.trim();

    if target_container.is_empty() {
        return Err(anyhow!("self-update-helper 缺少有效的 --target-container 参数"));
    }
    if target_image.is_empty() {
        return Err(anyhow!("self-update-helper 缺少有效的 --target-image 参数"));
    }

    let options = UpdateOptions {
        auth: None,
        health_check: true,
        health_timeout_secs: 60,
        cleanup_old_image: true,
    };

    let result = updater::update_container_with_pull_policy(
        docker,
        target_container,
        &options,
        Some(target_image),
        updater::PullPolicy::IfMissing,
        None,
    )
    .await?;

    match result.status {
        JobStatus::Succeeded => {
            tracing::info!(
                container = %result.name,
                target_image = %target_image,
                summary = %result.summary,
                "self-update-helper 完成自更新"
            );
            Ok(())
        }
        JobStatus::RolledBack => Err(anyhow!(
            "自更新失败，已自动回滚旧版 Refit 容器 `{}`：{}",
            result.name,
            result.summary
        )),
        other => Err(anyhow!(
            "自更新未成功（状态={other}）：{}",
            result.summary
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bollard::models::MountPoint;

    #[test]
    fn parse_mountinfo_extracts_64_char_container_id() {
        let id = "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2";
        let sample = format!(
            "812 799 254:1 /var/lib/docker/containers/{id}/hostname /etc/hostname rw,relatime - ext4 /dev/vda1 rw\n"
        );
        assert_eq!(
            parse_container_id_from_mountinfo(&sample).as_deref(),
            Some(id)
        );
        assert_eq!(
            parse_container_id_from_mountinfo("12 1 0:1 / / rw - ext4 /dev/sda1 rw"),
            None
        );
    }

    #[test]
    fn parse_cgroup_handles_v1_and_systemd_scopes() {
        let id = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

        let cgroup_v1 = format!("12:memory:/docker/{id}\n11:pids:/docker/{id}\n");
        assert_eq!(parse_container_id_from_cgroup(&cgroup_v1).as_deref(), Some(id));

        let systemd = format!("0::/system.slice/docker-{id}.scope\n");
        assert_eq!(parse_container_id_from_cgroup(&systemd).as_deref(), Some(id));

        let podman = format!("0::/machine.slice/libpod-{id}.scope\n");
        assert_eq!(parse_container_id_from_cgroup(&podman).as_deref(), Some(id));

        assert_eq!(parse_container_id_from_cgroup("0::/\n"), None);
    }

    #[test]
    fn is_self_container_matches_full_and_short_ids() {
        let full = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        assert!(is_self_container(Some(full), full));
        assert!(is_self_container(Some("0123456789ab"), full));
        assert!(is_self_container(Some(full), "0123456789ab"));
        assert!(!is_self_container(Some("ffffffffffff"), full));
        assert!(!is_self_container(None, full));
    }

    #[test]
    fn detect_host_docker_sock_path_uses_actual_mount_source() {
        let inspect = ContainerInspectResponse {
            mounts: Some(vec![MountPoint {
                source: Some("/run/podman/podman.sock".into()),
                destination: Some("/var/run/docker.sock".into()),
                ..Default::default()
            }]),
            ..Default::default()
        };
        assert_eq!(
            detect_host_docker_sock_path(&inspect),
            "/run/podman/podman.sock"
        );

        let empty = ContainerInspectResponse::default();
        assert_eq!(detect_host_docker_sock_path(&empty), "/var/run/docker.sock");
    }

    async fn spawn_mock_self_update_docker(
        pull_status: u16,
        local_image_exists: bool,
    ) -> (Docker, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let calls_srv = std::sync::Arc::clone(&calls);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let calls_srv = std::sync::Arc::clone(&calls_srv);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or_default();
                    let mut parts = first_line.split_whitespace();
                    let method = parts.next().unwrap_or("GET").to_string();
                    let raw_path = parts.next().unwrap_or("/").to_string();

                    let path = if raw_path.starts_with("/v") {
                        raw_path[1..]
                            .find('/')
                            .map(|idx| raw_path[idx + 1..].to_string())
                            .unwrap_or(raw_path.clone())
                    } else {
                        raw_path.clone()
                    };

                    calls_srv.lock().unwrap().push(format!("{method} {path}"));

                    let (status, body) = if method == "GET" && path.starts_with("/containers/selfid/json")
                    {
                        let body = serde_json::json!({
                            "Id": "selfid1111111111111111111111111111111111111111111111111111111111",
                            "Name": "/refit-agent",
                            "Image": "sha256:oldself",
                            "Config": {
                                "Image": "refit:local"
                            },
                            "Mounts": [{
                                "Source": "/var/run/docker.sock",
                                "Destination": "/var/run/docker.sock"
                            }]
                        });
                        (200u16, body.to_string())
                    } else if method == "POST" && path.starts_with("/images/create") {
                        if pull_status == 200 {
                            (200, "{\"status\":\"Status: Downloaded\"}\r\n".to_string())
                        } else {
                            (
                                pull_status,
                                r#"{"message":"pull access denied, repository does not exist"}"#.to_string(),
                            )
                        }
                    } else if method == "GET" && path.starts_with("/images/") && path.ends_with("/json")
                    {
                        if local_image_exists {
                            (
                                200,
                                serde_json::json!({
                                    "Id": "sha256:localbuiltimage",
                                    "RepoTags": ["refit:local"]
                                })
                                .to_string(),
                            )
                        } else {
                            (404, r#"{"message":"No such image"}"#.to_string())
                        }
                    } else if method == "POST" && path.starts_with("/containers/create") {
                        (201, r#"{"Id":"helper123456","Warnings":[]}"#.to_string())
                    } else if method == "POST" && path.contains("/start") {
                        (204, String::new())
                    } else {
                        (404, r#"{"message":"not found"}"#.to_string())
                    };

                    let reason = match status {
                        200 => "OK",
                        201 => "Created",
                        204 => "No Content",
                        401 => "Unauthorized",
                        404 => "Not Found",
                        _ => "Status",
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });

        let docker =
            Docker::connect_with_http(&format!("http://{addr}"), 5, bollard::API_DEFAULT_VERSION)
                .expect("mock http docker client");
        (docker, calls)
    }

    #[tokio::test]
    async fn trigger_self_update_falls_back_to_local_image_when_remote_pull_fails() {
        // Remote pull returns 404 (or 401), but local Docker already has the loaded image.
        let (docker, calls) = spawn_mock_self_update_docker(404, true).await;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

        let res = trigger_self_update_for_container(
            &docker,
            "selfid",
            Some("refit:local".into()),
            None,
            Some(&tx),
        )
        .await
        .expect("should fall back to existing local image and spawn helper");

        assert_eq!(res.helper_container_id, "helper123456");
        assert_eq!(res.target_image, "refit:local");

        let recorded = calls.lock().unwrap().clone();
        assert!(recorded.iter().any(|c| c.starts_with("POST /images/create")));
        assert!(recorded.iter().any(|c| c.starts_with("GET /images/") && c.ends_with("/json")));
        assert!(recorded.iter().any(|c| c.starts_with("POST /containers/create?name=refit-self-update-helper-")));
        assert!(recorded.iter().any(|c| c.starts_with("POST /containers/helper123456/start")));

        let mut saw_warn = false;
        while let Ok(step) = rx.try_recv() {
            if step.stage == "pull"
                && step.level == LogLevel::Warn
                && step.message.contains("本地已存在该镜像")
            {
                saw_warn = true;
            }
        }
        assert!(saw_warn, "expected a Warn step log noting local image fallback");
    }

    #[tokio::test]
    async fn trigger_self_update_fails_when_remote_pull_fails_and_local_image_missing() {
        let (docker, calls) = spawn_mock_self_update_docker(401, false).await;

        let err = trigger_self_update_for_container(
            &docker,
            "selfid",
            Some("ghcr.io/private/refit:missing".into()),
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("拉取镜像"));

        let recorded = calls.lock().unwrap().clone();
        assert!(
            !recorded.iter().any(|c| c.starts_with("POST /containers/create")),
            "helper container must NOT be created when both remote pull and local inspect fail"
        );
    }
}
