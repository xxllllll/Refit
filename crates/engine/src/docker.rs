//! Local Docker daemon helpers, container metadata extraction, and pure
//! configuration cloning for zero-loss container recreation.

use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result, anyhow};
use bollard::Docker;
use bollard::auth::DockerCredentials;
use bollard::models::{
    ContainerCreateBody, ContainerInspectResponse, ContainerSummaryStateEnum, EndpointSettings,
    ImageInspect, NetworkingConfig,
};
use bollard::query_parameters::ListContainersOptions;
use refit_protocol::rpc::{AgentContainerInfo, RegistryAuth};
use tracing::debug;

/// Suffix embedded into temporary backup containers kept alive until the
/// replacement container passes health checks.
pub const ROLLBACK_NAME_MARKER: &str = ".refit-rollback.";

/// Label key used by Docker Compose to identify the project/stack name.
pub const COMPOSE_PROJECT_LABEL: &str = "com.docker.compose.project";

/// Label key used by Docker Compose to identify the service name.
pub const COMPOSE_SERVICE_LABEL: &str = "com.docker.compose.service";

/// Label key applied to transient self-update helper containers.
pub const REFIT_ROLE_LABEL: &str = "io.refit.role";

/// Pure container recreation plan constructed from `inspect_container`.
#[derive(Debug, Clone)]
pub struct ClonedContainerPlan {
    pub original_id: String,
    pub original_name: String,
    pub original_image_ref: String,
    pub original_image_id: String,
    pub target_image_ref: String,
    pub was_running: bool,
    pub has_explicit_healthcheck: bool,
    pub compose_project: Option<String>,
    pub create_body: ContainerCreateBody,
    /// Additional networks beyond the primary network attached during creation,
    /// to be connected via `Docker::connect_network` right after creation.
    pub extra_networks: Vec<(String, EndpointSettings)>,
}

/// Remove the leading `/` Docker prefixes onto container names.
pub fn strip_leading_slash(name: &str) -> &str {
    name.trim().strip_prefix('/').unwrap_or(name.trim())
}

/// Return `true` when `value` is a bare digest/image ID without any repository
/// path or `@` separator (e.g. `sha256:9f804a9d...`).
pub fn is_bare_digest_id(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.contains('/') || trimmed.contains('@') {
        return false;
    }
    let Some((alg, hex)) = trimmed.split_once(':') else {
        return false;
    };
    matches!(alg.to_ascii_lowercase().as_str(), "sha256" | "sha512")
        && hex.len() >= 12
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Detect whether Docker's `GET /containers/json` `Image` field has degraded
/// from the original `repo:tag` into a raw image ID (which Docker emits once
/// another pull re-tags or untags the container's underlying image).
pub fn is_degraded_image_ref(summary_image: &str, summary_image_id: &str) -> bool {
    let img = summary_image.trim();
    if img.is_empty() || is_bare_digest_id(img) {
        return true;
    }
    let id = summary_image_id.trim();
    if id.is_empty() {
        return false;
    }
    if img.eq_ignore_ascii_case(id) {
        return true;
    }
    let id_hex = id.split_once(':').map(|(_, hex)| hex).unwrap_or(id);
    img.len() >= 12
        && img.len() <= id_hex.len()
        && img.bytes().all(|b| b.is_ascii_hexdigit())
        && id_hex[..img.len()].eq_ignore_ascii_case(img)
}

/// Resolve the effective container image reference, falling back to
/// `inspect_container().config.image` whenever `summary.image` degraded into a
/// raw image ID.
pub fn resolve_container_image_ref(
    summary_image: &str,
    summary_image_id: &str,
    inspected_config_image: Option<&str>,
) -> String {
    let summary = summary_image.trim();
    if !is_degraded_image_ref(summary, summary_image_id) {
        return summary.to_string();
    }
    if let Some(cfg) = inspected_config_image
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && !is_degraded_image_ref(cfg, summary_image_id)
    {
        return cfg.to_string();
    }
    if !summary.is_empty() {
        summary.to_string()
    } else {
        inspected_config_image
            .map(str::trim)
            .unwrap_or_default()
            .to_string()
    }
}

/// Split an image reference into display `(image, tag)` parts without mutating
/// private registry ports (e.g., `localhost:5000/app:v1`).
pub fn split_image_ref(image_ref: &str) -> (String, String) {
    let trimmed = image_ref.trim();
    if trimmed.is_empty() {
        return (String::new(), "latest".to_string());
    }
    if is_bare_digest_id(trimmed) {
        return (trimmed.to_string(), String::new());
    }

    // Digest-pinned reference: `repo[:tag]@sha256:...`
    if let Some((before_at, digest)) = trimmed.split_once('@') {
        let image = split_tag_suffix(before_at).0;
        return (image.to_string(), digest.to_string());
    }

    let (image, tag) = split_tag_suffix(trimmed);
    (image.to_string(), tag.unwrap_or("latest").to_string())
}

fn split_tag_suffix(input: &str) -> (&str, Option<&str>) {
    // A `:` marks a tag only if it occurs AFTER the final `/`.
    let last_slash = input.rfind('/');
    let last_colon = input.rfind(':');
    match (last_colon, last_slash) {
        (Some(colon), Some(slash)) if colon > slash => {
            (&input[..colon], Some(&input[colon + 1..]))
        }
        (Some(colon), None) => (&input[..colon], Some(&input[colon + 1..])),
        _ => (input, None),
    }
}

/// Extract the `sha256:...` digest portion from a Docker `RepoDigest` entry
/// such as `ghcr.io/org/app@sha256:abcd...`.
pub fn extract_digest_from_repo_digest(entry: &str) -> Option<&str> {
    let (_, digest) = entry.split_once('@')?;
    let digest = digest.trim();
    if digest.is_empty() {
        None
    } else {
        Some(digest)
    }
}

/// Collect all distinct local digests associated with an inspected image.
pub fn collect_local_digests(inspect: &ImageInspect) -> Vec<String> {
    let mut digests = Vec::new();
    if let Some(repo_digests) = &inspect.repo_digests {
        for entry in repo_digests {
            if let Some(d) = extract_digest_from_repo_digest(entry)
                && !digests.iter().any(|existing| existing == d)
            {
                digests.push(d.to_string());
            }
        }
    }
    if let Some(desc) = &inspect.descriptor
        && let Some(d) = &desc.digest
        && !d.is_empty()
        && !digests.iter().any(|existing| existing == d)
    {
        digests.push(d.clone());
    }
    digests
}

/// Choose the primary digest string to report in container inventory & job logs.
pub fn pick_primary_digest(
    image_inspect: Option<&ImageInspect>,
    fallback_image_id: Option<&str>,
) -> String {
    if let Some(inspect) = image_inspect {
        if let Some(first) = collect_local_digests(inspect).into_iter().next() {
            return first;
        }
        if let Some(id) = &inspect.id
            && !id.is_empty()
        {
            return id.clone();
        }
    }
    fallback_image_id.unwrap_or_default().to_string()
}

/// Convert Refit ephemeral [`RegistryAuth`] into bollard [`DockerCredentials`].
pub fn to_docker_credentials(
    auth: &RegistryAuth,
    server_address: Option<&str>,
) -> DockerCredentials {
    DockerCredentials {
        username: Some(auth.username.clone()),
        password: Some(auth.password.clone()),
        serveraddress: server_address.map(ToString::to_string),
        ..Default::default()
    }
}

/// Determine whether a Docker `NetworkMode` is incompatible with explicit
/// per-network `EndpointSettings` attachments (`host`, `none`, `container:...`).
fn is_special_network_mode(mode: Option<&str>) -> bool {
    match mode.map(str::trim) {
        Some("host") | Some("none") => true,
        Some(m) if m.starts_with("container:") => true,
        _ => false,
    }
}

/// Strip runtime-allocated fields from an inspected `EndpointSettings` while
/// preserving user-configured static IPAM settings, links, aliases, driver opts
/// and gateway priority.
fn sanitize_endpoint_settings(
    src: &EndpointSettings,
    old_short_id: Option<&str>,
) -> EndpointSettings {
    let aliases = src.aliases.as_ref().map(|list| {
        list.iter()
            .filter(|alias| {
                // Docker automatically injects the 12-char container short ID into
                // network aliases; drop it so the recreated container gets its own.
                old_short_id.is_none_or(|short| alias.as_str() != short)
            })
            .cloned()
            .collect::<Vec<_>>()
    });

    EndpointSettings {
        ipam_config: src.ipam_config.clone(),
        links: src.links.clone(),
        mac_address: None,
        aliases: aliases.filter(|v| !v.is_empty()),
        driver_opts: src.driver_opts.clone(),
        gw_priority: src.gw_priority,
        // Clear daemon-assigned runtime fields so Docker allocates cleanly.
        network_id: None,
        endpoint_id: None,
        gateway: None,
        ip_address: None,
        ip_prefix_len: None,
        ipv6_gateway: None,
        global_ipv6_address: None,
        global_ipv6_prefix_len: None,
        dns_names: None,
    }
}

/// Build a lossless [`ClonedContainerPlan`] from a Docker container inspection
/// response. Pure function (no I/O) so it can be thoroughly unit-tested.
pub fn build_recreate_plan(
    inspect: &ContainerInspectResponse,
    target_image_override: Option<&str>,
) -> Result<ClonedContainerPlan> {
    let original_id = inspect
        .id
        .clone()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("容器 inspect 结果缺少 Id"))?;

    let original_name = inspect
        .name
        .as_deref()
        .map(strip_leading_slash)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("容器 inspect 结果缺少 Name"))?
        .to_string();

    let old_short_id = if original_id.len() >= 12 {
        Some(&original_id[..12])
    } else {
        None
    };

    let cfg = inspect
        .config
        .as_ref()
        .ok_or_else(|| anyhow!("容器 `{original_name}` 缺少 Config 配置"))?;

    let original_image_ref = cfg
        .image
        .clone()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("容器 `{original_name}` 缺少镜像引用 Config.Image"))?;

    let target_image_ref = target_image_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| original_image_ref.clone());

    let original_image_id = inspect.image.clone().unwrap_or_default();

    let was_running = inspect
        .state
        .as_ref()
        .and_then(|s| s.running)
        .unwrap_or(false);

    let has_explicit_healthcheck = cfg
        .healthcheck
        .as_ref()
        .and_then(|h| h.test.as_ref())
        .is_some_and(|test| {
            !test.is_empty() && !matches!(test.first().map(String::as_str), Some("NONE"))
        });

    let compose_project = cfg
        .labels
        .as_ref()
        .and_then(|labels| labels.get(COMPOSE_PROJECT_LABEL))
        .cloned();

    // Preserve explicit custom hostname, but clear Docker's auto-generated
    // 12-char container short ID hostname so the recreated container receives
    // its own ID as hostname.
    let hostname = cfg.hostname.clone().filter(|h| {
        old_short_id.is_none_or(|short| h.as_str() != short)
    });

    let host_config = inspect.host_config.clone();
    let network_mode = host_config
        .as_ref()
        .and_then(|hc| hc.network_mode.as_deref());

    let mut primary_networking: Option<NetworkingConfig> = None;
    let mut extra_networks: Vec<(String, EndpointSettings)> = Vec::new();

    if !is_special_network_mode(network_mode)
        && let Some(networks) = inspect
            .network_settings
            .as_ref()
            .and_then(|ns| ns.networks.as_ref())
        && !networks.is_empty()
    {
        // Deterministic ordering: prefer the network matching `HostConfig.NetworkMode`,
        // then sort remaining networks lexicographically.
        let mut ordered_names: Vec<&String> = networks.keys().collect();
        ordered_names.sort();

        let primary_name = network_mode
            .filter(|m| !m.is_empty() && *m != "default")
            .and_then(|m| networks.keys().find(|k| k.as_str() == m))
            .or_else(|| ordered_names.first().copied())
            .cloned();

        if let Some(primary) = primary_name {
            if let Some(ep) = networks.get(&primary) {
                let mut map = HashMap::with_capacity(1);
                map.insert(
                    primary.clone(),
                    sanitize_endpoint_settings(ep, old_short_id),
                );
                primary_networking = Some(NetworkingConfig {
                    endpoints_config: Some(map),
                });
            }

            for net_name in ordered_names {
                if net_name == &primary {
                    continue;
                }
                if let Some(ep) = networks.get(net_name) {
                    extra_networks.push((
                        net_name.clone(),
                        sanitize_endpoint_settings(ep, old_short_id),
                    ));
                }
            }
        }
    }

    let create_body = ContainerCreateBody {
        hostname,
        domainname: cfg.domainname.clone(),
        user: cfg.user.clone(),
        attach_stdin: cfg.attach_stdin,
        attach_stdout: cfg.attach_stdout,
        attach_stderr: cfg.attach_stderr,
        exposed_ports: cfg.exposed_ports.clone(),
        tty: cfg.tty,
        open_stdin: cfg.open_stdin,
        stdin_once: cfg.stdin_once,
        env: cfg.env.clone(),
        cmd: cfg.cmd.clone(),
        healthcheck: cfg.healthcheck.clone(),
        args_escaped: cfg.args_escaped,
        image: Some(target_image_ref.clone()),
        volumes: cfg.volumes.clone(),
        working_dir: cfg.working_dir.clone(),
        entrypoint: cfg.entrypoint.clone(),
        network_disabled: cfg.network_disabled,
        on_build: cfg.on_build.clone(),
        labels: cfg.labels.clone(),
        stop_signal: cfg.stop_signal.clone(),
        stop_timeout: cfg.stop_timeout,
        shell: cfg.shell.clone(),
        host_config,
        networking_config: primary_networking,
    };

    Ok(ClonedContainerPlan {
        original_id,
        original_name,
        original_image_ref,
        original_image_id,
        target_image_ref,
        was_running,
        has_explicit_healthcheck,
        compose_project,
        create_body,
        extra_networks,
    })
}

/// Enumerate all managed containers on the local Docker daemon.
///
/// Transient rollback backup containers (`.refit-rollback.`) and ephemeral
/// self-update helper containers are excluded so they do not pollute inventory.
pub async fn list_containers(docker: &Docker) -> Result<Vec<AgentContainerInfo>> {
    let summaries = docker
        .list_containers(Some(ListContainersOptions {
            all: true,
            ..Default::default()
        }))
        .await
        .context("查询本机 Docker 容器列表失败")?;

    let mut image_cache: HashMap<String, Option<ImageInspect>> = HashMap::new();
    let mut results = Vec::with_capacity(summaries.len());

    for summary in summaries {
        let Some(id) = summary.id.clone().filter(|s| !s.is_empty()) else {
            continue;
        };

        let name = summary
            .names
            .as_ref()
            .and_then(|names| names.first())
            .map(|n| strip_leading_slash(n).to_string())
            .unwrap_or_else(|| id.chars().take(12).collect());

        // Skip transient rollback backup containers and self-update helpers.
        if name.contains(ROLLBACK_NAME_MARKER) {
            continue;
        }
        let labels_map = summary.labels.clone().unwrap_or_default();
        if labels_map
            .get(REFIT_ROLE_LABEL)
            .is_some_and(|role| role == "self-update-helper")
        {
            continue;
        }

        let raw_summary_image = summary.image.clone().unwrap_or_default();
        let image_id = summary.image_id.clone().unwrap_or_default();
        let inspected_config_image = if is_degraded_image_ref(&raw_summary_image, &image_id) {
            match docker.inspect_container(&id, None).await {
                Ok(info) => info.config.and_then(|cfg| cfg.image),
                Err(err) => {
                    debug!(
                        container = %name,
                        id = %id,
                        raw_image = %raw_summary_image,
                        error = %err,
                        "容器列表镜像退化为镜像 ID，inspect_container 回退读取 Config.Image 失败"
                    );
                    None
                }
            }
        } else {
            None
        };
        let image_ref = resolve_container_image_ref(
            &raw_summary_image,
            &image_id,
            inspected_config_image.as_deref(),
        );
        let (image, tag) = split_image_ref(&image_ref);
        let image_inspect = if !image_id.is_empty() {
            if let Some(cached) = image_cache.get(&image_id) {
                cached.as_ref()
            } else {
                let inspected = match docker.inspect_image(&image_id, None::<bollard::query_parameters::InspectImageOptions>).await {
                    Ok(info) => Some(info),
                    Err(err) => {
                        debug!(image_id = %image_id, error = %err, "inspect_image 失败，回退使用 image_id");
                        None
                    }
                };
                image_cache.insert(image_id.clone(), inspected);
                image_cache.get(&image_id).and_then(Option::as_ref)
            }
        } else {
            None
        };

        let local_digests = image_inspect.map(collect_local_digests).unwrap_or_default();
        let current_digest = pick_primary_digest(
            image_inspect,
            (!image_id.is_empty()).then_some(image_id.as_str()),
        );

        let running = matches!(summary.state, Some(ContainerSummaryStateEnum::RUNNING));
        let compose_project = labels_map.get(COMPOSE_PROJECT_LABEL).cloned();
        let compose_service = labels_map.get(COMPOSE_SERVICE_LABEL).cloned();
        let labels: BTreeMap<String, String> = labels_map.into_iter().collect();

        results.push(AgentContainerInfo {
            id,
            name,
            image,
            tag,
            image_ref,
            current_digest,
            local_digests,
            running,
            compose_project,
            compose_service,
            labels,
        });
    }

    results.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(results)
}

/// Normalize Docker/OS architecture names into OCI manifest platform `(os, arch, variant)`.
pub fn normalize_platform(os: &str, arch: &str) -> (String, String, Option<String>) {
    let norm_os = match os.trim().to_ascii_lowercase().as_str() {
        "" => "linux".to_string(),
        other => other.to_string(),
    };

    let (norm_arch, variant) = match arch.trim().to_ascii_lowercase().as_str() {
        "x86_64" | "amd64" => ("amd64".to_string(), None),
        "aarch64" | "arm64" | "arm64/v8" => ("arm64".to_string(), Some("v8".to_string())),
        "armv7l" | "arm/v7" | "armv7" => ("arm".to_string(), Some("v7".to_string())),
        "armv6l" | "arm/v6" | "armv6" => ("arm".to_string(), Some("v6".to_string())),
        "i386" | "i686" | "386" => ("386".to_string(), None),
        "" => ("amd64".to_string(), None),
        other => match other.split_once('/') {
            Some((base, var)) if !base.is_empty() && !var.is_empty() => {
                (base.to_string(), Some(var.to_string()))
            }
            _ => (other.to_string(), None),
        },
    };

    (norm_os, norm_arch, variant)
}

/// Query the target Docker daemon's `(os, arch, variant)` for multi-arch
/// manifest resolution, falling back to the current process platform.
pub async fn daemon_platform(docker: &Docker) -> (String, String, Option<String>) {
    if let Ok(ver) = docker.version().await {
        let os = ver.os.as_deref().unwrap_or("linux");
        let arch = ver.arch.as_deref().unwrap_or(std::env::consts::ARCH);
        return normalize_platform(os, arch);
    }
    normalize_platform("linux", std::env::consts::ARCH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bollard::models::{
        ContainerConfig, ContainerState, EndpointIpamConfig, HealthConfig, HostConfig,
        NetworkSettings, PortBinding, RestartPolicy, RestartPolicyNameEnum,
    };

    #[test]
    fn split_image_ref_handles_ports_tags_and_digests() {
        assert_eq!(
            split_image_ref("nginx"),
            ("nginx".into(), "latest".into())
        );
        assert_eq!(
            split_image_ref("nginx:1.27-alpine"),
            ("nginx".into(), "1.27-alpine".into())
        );
        assert_eq!(
            split_image_ref("localhost:5000/my-app:v2.1"),
            ("localhost:5000/my-app".into(), "v2.1".into())
        );
        assert_eq!(
            split_image_ref("localhost:5000/my-app"),
            ("localhost:5000/my-app".into(), "latest".into())
        );
        assert_eq!(
            split_image_ref("ghcr.io/org/app@sha256:abcdef1234"),
            ("ghcr.io/org/app".into(), "sha256:abcdef1234".into())
        );
        assert_eq!(
            split_image_ref("ghcr.io/org/app:v1@sha256:abcdef1234"),
            ("ghcr.io/org/app".into(), "sha256:abcdef1234".into())
        );
        assert_eq!(
            split_image_ref(
                "sha256:9f804a9d15bce6146873482f137139ba4e5bd70430b1005fd95b53a5c72806d8"
            ),
            (
                "sha256:9f804a9d15bce6146873482f137139ba4e5bd70430b1005fd95b53a5c72806d8".into(),
                "".into()
            )
        );
    }

    #[test]
    fn degraded_image_ref_detection_and_config_fallback() {
        let img_id =
            "sha256:9f804a9d15bce6146873482f137139ba4e5bd70430b1005fd95b53a5c72806d8";

        // Full sha256 image ID emitted by `/containers/json` after tag re-pointing.
        assert!(is_bare_digest_id(img_id));
        assert!(is_degraded_image_ref(img_id, img_id));
        assert_eq!(
            resolve_container_image_ref(img_id, img_id, Some("linuxserver/qbittorrent:latest")),
            "linuxserver/qbittorrent:latest"
        );

        // Short 12-char hex image ID matching `summary.image_id` prefix.
        assert!(is_degraded_image_ref("9f804a9d15bc", img_id));
        assert_eq!(
            resolve_container_image_ref(
                "9f804a9d15bc",
                img_id,
                Some("linuxserver/qbittorrent:latest")
            ),
            "linuxserver/qbittorrent:latest"
        );

        // Empty summary image falls back to inspected Config.Image.
        assert!(is_degraded_image_ref("", img_id));
        assert_eq!(
            resolve_container_image_ref("", img_id, Some("nginx:alpine")),
            "nginx:alpine"
        );

        // Failure / container genuinely created from raw image ID preserves ID without panicking.
        assert_eq!(resolve_container_image_ref(img_id, img_id, None), img_id);
        assert_eq!(
            resolve_container_image_ref(img_id, img_id, Some(img_id)),
            img_id
        );

        // Normal tags, private registry ports, digest-pinned refs, and unrelated hex names are NOT degraded.
        assert!(!is_degraded_image_ref(
            "linuxserver/qbittorrent:latest",
            img_id
        ));
        assert!(!is_degraded_image_ref("localhost:5000/my-app:v2.1", img_id));
        assert!(!is_degraded_image_ref(
            "ghcr.io/org/app@sha256:9f804a9d15bce6146873482f137139ba4e5bd70430b1005fd95b53a5c72806d8",
            img_id
        ));
        assert!(!is_degraded_image_ref("abcdef012345", img_id));
    }

    #[test]
    fn build_recreate_plan_preserves_config_host_config_and_multi_networks() {
        let mut labels = HashMap::new();
        labels.insert(COMPOSE_PROJECT_LABEL.into(), "homelab".into());
        labels.insert("custom.key".into(), "custom.val".into());

        let mut port_bindings = HashMap::new();
        port_bindings.insert(
            "80/tcp".into(),
            Some(vec![PortBinding {
                host_ip: Some("0.0.0.0".into()),
                host_port: Some("8080".into()),
            }]),
        );

        let mut networks = HashMap::new();
        networks.insert(
            "frontend".into(),
            EndpointSettings {
                ipam_config: Some(EndpointIpamConfig {
                    ipv4_address: Some("172.20.0.10".into()),
                    ..Default::default()
                }),
                aliases: Some(vec!["web".into(), "0123456789ab".into()]),
                ip_address: Some("172.20.0.10".into()),
                gateway: Some("172.20.0.1".into()),
                endpoint_id: Some("ep-runtime-1".into()),
                network_id: Some("net-runtime-1".into()),
                mac_address: Some("02:42:ac:14:00:0a".into()),
                ..Default::default()
            },
        );
        networks.insert(
            "backend".into(),
            EndpointSettings {
                aliases: Some(vec!["web-backend".into(), "0123456789ab".into()]),
                endpoint_id: Some("ep-runtime-2".into()),
                ..Default::default()
            },
        );

        let inspect = ContainerInspectResponse {
            id: Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into()),
            name: Some("/my-web".into()),
            image: Some("sha256:oldimageid".into()),
            state: Some(ContainerState {
                running: Some(true),
                ..Default::default()
            }),
            config: Some(ContainerConfig {
                hostname: Some("0123456789ab".into()), // auto-generated short ID -> should clear
                env: Some(vec!["TZ=Asia/Shanghai".into()]),
                cmd: Some(vec!["nginx".into(), "-g".into(), "daemon off;".into()]),
                image: Some("nginx:alpine".into()),
                working_dir: Some("/app".into()),
                labels: Some(labels),
                healthcheck: Some(HealthConfig {
                    test: Some(vec!["CMD-SHELL".into(), "curl -f http://localhost/".into()]),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            host_config: Some(HostConfig {
                binds: Some(vec!["/host/conf:/etc/nginx:ro".into()]),
                port_bindings: Some(port_bindings),
                network_mode: Some("frontend".into()),
                restart_policy: Some(RestartPolicy {
                    name: Some(RestartPolicyNameEnum::UNLESS_STOPPED),
                    maximum_retry_count: None,
                }),
                ..Default::default()
            }),
            network_settings: Some(NetworkSettings {
                networks: Some(networks),
                ..Default::default()
            }),
            ..Default::default()
        };

        let plan = build_recreate_plan(&inspect, None).expect("clone plan must succeed");
        assert_eq!(plan.original_name, "my-web");
        assert_eq!(plan.original_image_ref, "nginx:alpine");
        assert_eq!(plan.target_image_ref, "nginx:alpine");
        assert!(plan.was_running);
        assert!(plan.has_explicit_healthcheck);
        assert_eq!(plan.compose_project.as_deref(), Some("homelab"));

        // Auto-generated short ID hostname is cleared.
        assert_eq!(plan.create_body.hostname, None);
        assert_eq!(plan.create_body.working_dir.as_deref(), Some("/app"));
        assert_eq!(
            plan.create_body.env.as_deref(),
            Some(&["TZ=Asia/Shanghai".to_string()][..])
        );
        assert_eq!(
            plan.create_body
                .host_config
                .as_ref()
                .and_then(|hc| hc.binds.as_ref()),
            Some(&vec!["/host/conf:/etc/nginx:ro".to_string()])
        );

        // Primary network matches HostConfig.NetworkMode ("frontend").
        let primary_eps = plan
            .create_body
            .networking_config
            .as_ref()
            .and_then(|nc| nc.endpoints_config.as_ref())
            .expect("primary networking config must exist");
        assert_eq!(primary_eps.len(), 1);
        let frontend = primary_eps.get("frontend").expect("frontend is primary");
        assert_eq!(
            frontend
                .ipam_config
                .as_ref()
                .and_then(|i| i.ipv4_address.as_deref()),
            Some("172.20.0.10")
        );
        // Short ID alias stripped, service alias preserved.
        assert_eq!(frontend.aliases.as_deref(), Some(&["web".to_string()][..]));
        // Runtime-only fields stripped.
        assert!(frontend.endpoint_id.is_none());
        assert!(frontend.network_id.is_none());
        assert!(frontend.gateway.is_none());
        assert!(frontend.ip_address.is_none());
        assert!(frontend.mac_address.is_none());

        // Secondary network ("backend") queued in extra_networks.
        assert_eq!(plan.extra_networks.len(), 1);
        assert_eq!(plan.extra_networks[0].0, "backend");
        assert_eq!(
            plan.extra_networks[0].1.aliases.as_deref(),
            Some(&["web-backend".to_string()][..])
        );
    }

    #[test]
    fn build_recreate_plan_preserves_custom_hostname_and_skips_endpoints_in_host_mode() {
        let mut networks = HashMap::new();
        networks.insert("host".into(), EndpointSettings::default());

        let inspect = ContainerInspectResponse {
            id: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
            name: Some("/net-host-app".into()),
            image: Some("sha256:1111".into()),
            state: Some(ContainerState {
                running: Some(false),
                ..Default::default()
            }),
            config: Some(ContainerConfig {
                hostname: Some("custom-host".into()),
                image: Some("ghcr.io/org/app:v1".into()),
                healthcheck: Some(HealthConfig {
                    test: Some(vec!["NONE".into()]),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            host_config: Some(HostConfig {
                network_mode: Some("host".into()),
                ..Default::default()
            }),
            network_settings: Some(NetworkSettings {
                networks: Some(networks),
                ..Default::default()
            }),
            ..Default::default()
        };

        let plan = build_recreate_plan(&inspect, Some("ghcr.io/org/app:v2")).unwrap();
        assert_eq!(plan.create_body.hostname.as_deref(), Some("custom-host"));
        assert_eq!(plan.create_body.image.as_deref(), Some("ghcr.io/org/app:v2"));
        assert!(!plan.was_running);
        assert!(!plan.has_explicit_healthcheck);
        assert!(plan.create_body.networking_config.is_none());
        assert!(plan.extra_networks.is_empty());
    }

    #[test]
    fn collect_local_digests_deduplicates_repo_digests() {
        let inspect = ImageInspect {
            id: Some("sha256:imgid".into()),
            repo_digests: Some(vec![
                "nginx@sha256:1111".into(),
                "docker.io/library/nginx@sha256:1111".into(),
                "nginx@sha256:2222".into(),
            ]),
            ..Default::default()
        };

        let digests = collect_local_digests(&inspect);
        assert_eq!(digests, vec!["sha256:1111", "sha256:2222"]);
        assert_eq!(pick_primary_digest(Some(&inspect), None), "sha256:1111");
    }
}
