//! Zero-loss container update and automatic rollback state machine.
//!
//! Guarantees:
//! 1. Never deletes the old image or old container before the replacement is pulled.
//! 2. Preserves full `Config`, `HostConfig`, and multi-network `NetworkingConfig`.
//! 3. Renames the stopped old container to `<name>.refit-rollback.<unix_ts>` and
//!    keeps it intact until the replacement container starts and passes health
//!    checks (or stability observation window).
//! 4. Automatically stops/removes any unhealthy/failed replacement and restores
//!    the old container under its original name (`JobStatus::RolledBack`).
//! 5. Never passes `v: true` when removing containers so user volumes are never lost.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use bollard::Docker;
use bollard::models::{
    ContainerInspectResponse, HealthStatusEnum, NetworkConnectRequest,
};
use bollard::query_parameters::{
    CreateContainerOptions, CreateImageOptions, InspectImageOptions, RemoveContainerOptions,
    RemoveImageOptions, RenameContainerOptions, StopContainerOptions,
};
use chrono::Utc;
use futures_util::StreamExt;
use refit_protocol::rpc::{ContainerUpdateResult, RegistryAuth};
use refit_protocol::{JobStatus, JobStepLog, LogLevel};
use tracing::{info, warn};

use crate::docker::{self, ROLLBACK_NAME_MARKER};
use crate::oci;
use crate::{ProgressSender, UpdateOptions};

/// Default graceful stop timeout when stopping the old container (seconds).
const STOP_TIMEOUT_SECS: i32 = 30;

/// Polling interval while waiting for Docker `HEALTHCHECK` to report `healthy`.
const HEALTH_POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Polling interval during stability observation when no `HEALTHCHECK` is defined.
const STABILITY_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Maximum default stability observation window when no `HEALTHCHECK` exists.
const MAX_STABILITY_OBSERVE_SECS: u64 = 5;

/// Emit a structured progress step to the optional progress channel and tracing log.
pub(crate) fn emit_step(
    progress: Option<&ProgressSender>,
    stage: impl Into<String>,
    level: LogLevel,
    message: impl Into<String>,
) {
    let stage_s = stage.into();
    let msg_s = message.into();
    match level {
        LogLevel::Debug => tracing::debug!(stage = %stage_s, "{msg_s}"),
        LogLevel::Info => tracing::info!(stage = %stage_s, "{msg_s}"),
        LogLevel::Warn => tracing::warn!(stage = %stage_s, "{msg_s}"),
        LogLevel::Error => tracing::error!(stage = %stage_s, "{msg_s}"),
    }
    if let Some(tx) = progress {
        let _ = tx.send(JobStepLog::new(stage_s, level, msg_s));
    }
}

/// Pull an image via Docker Engine API with optional ephemeral registry credentials.
pub(crate) async fn pull_image(
    docker: &Docker,
    image_ref: &str,
    auth: Option<&RegistryAuth>,
    progress: Option<&ProgressSender>,
) -> Result<()> {
    let parsed = oci::normalize_image_ref(image_ref).ok();
    let credentials = auth.map(|cred| {
        let server = parsed.as_ref().map(|p| p.registry.as_str());
        docker::to_docker_credentials(cred, server)
    });

    let options = build_create_image_options(image_ref);

    emit_step(
        progress,
        "pull",
        LogLevel::Info,
        format!("正在拉取镜像 {image_ref}"),
    );

    let mut stream = docker.create_image(Some(options), None, credentials);
    let mut last_status = String::new();

    while let Some(item) = stream.next().await {
        let info = item.with_context(|| format!("拉取镜像 {image_ref} 失败"))?;
        if let Some(status) = info.status
            && status != last_status
            && (status.starts_with("Status:")
                || status.starts_with("Digest:")
                || status.starts_with("Pulling from"))
        {
            emit_step(progress, "pull", LogLevel::Debug, status.clone());
            last_status = status;
        }
    }

    emit_step(
        progress,
        "pull",
        LogLevel::Info,
        format!("镜像 {image_ref} 拉取完成"),
    );
    Ok(())
}

/// Construct Docker Engine `CreateImageOptions` without accidentally pulling all
/// tags when an image ref omits an explicit tag.
pub(crate) fn build_create_image_options(image_ref: &str) -> CreateImageOptions {
    let trimmed = image_ref.trim();
    if trimmed.contains('@') {
        CreateImageOptions {
            from_image: Some(trimmed.to_string()),
            ..Default::default()
        }
    } else {
        let (image, tag) = docker::split_image_ref(trimmed);
        CreateImageOptions {
            from_image: Some(image),
            tag: (!tag.is_empty()).then_some(tag),
            ..Default::default()
        }
    }
}

/// Decision returned by pure health-check inspection evaluator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HealthEval {
    Healthy,
    Pending,
    Failed(String),
}

/// Pure evaluation of a single container inspect snapshot during health check
/// (when the container has a Docker `HEALTHCHECK` configured).
pub(crate) fn evaluate_docker_health(inspect: &ContainerInspectResponse) -> HealthEval {
    let Some(state) = inspect.state.as_ref() else {
        return HealthEval::Failed("容器状态信息缺失".into());
    };

    if state.restarting == Some(true) {
        return HealthEval::Failed("新容器在健康检查期间进入重启循环".into());
    }

    if state.running != Some(true) {
        let code = state.exit_code.unwrap_or(-1);
        return HealthEval::Failed(format!("新容器已异常退出（exit_code={code}）"));
    }

    match state.health.as_ref().and_then(|h| h.status) {
        Some(HealthStatusEnum::HEALTHY) => HealthEval::Healthy,
        Some(HealthStatusEnum::UNHEALTHY) => {
            let last_output = state
                .health
                .as_ref()
                .and_then(|h| h.log.as_ref())
                .and_then(|logs| logs.last())
                .and_then(|entry| entry.output.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            match last_output {
                Some(out) => HealthEval::Failed(format!("新容器健康检查失败 (unhealthy): {out}")),
                None => HealthEval::Failed("新容器健康检查状态变为 unhealthy".into()),
            }
        }
        Some(HealthStatusEnum::STARTING) => HealthEval::Pending,
        _ => HealthEval::Pending,
    }
}

/// Pure evaluation of a single container inspect snapshot during stability
/// observation (when the container has NO Docker `HEALTHCHECK`).
pub(crate) fn evaluate_stability_probe(
    inspect: &ContainerInspectResponse,
    initial_restart_count: i64,
) -> HealthEval {
    let Some(state) = inspect.state.as_ref() else {
        return HealthEval::Failed("容器状态信息缺失".into());
    };

    if state.restarting == Some(true) {
        return HealthEval::Failed("新容器在稳态观测期间发生崩溃重启".into());
    }

    if state.running != Some(true) {
        let code = state.exit_code.unwrap_or(-1);
        return HealthEval::Failed(format!("新容器在稳态观测期间退出（exit_code={code}）"));
    }

    let restarts = inspect.restart_count.unwrap_or(0);
    if restarts > initial_restart_count {
        return HealthEval::Failed(format!(
            "新容器在稳态观测期间重启次数增加（{initial_restart_count} -> {restarts}）"
        ));
    }

    HealthEval::Healthy
}

/// Determine whether a newly started container has an active Docker `HEALTHCHECK`.
fn container_has_active_healthcheck(
    inspect: &ContainerInspectResponse,
    plan_has_explicit_healthcheck: bool,
) -> bool {
    if let Some(status) = inspect
        .state
        .as_ref()
        .and_then(|s| s.health.as_ref())
        .and_then(|h| h.status)
        && !matches!(status, HealthStatusEnum::NONE | HealthStatusEnum::EMPTY)
    {
        return true;
    }
    if let Some(test) = inspect
        .config
        .as_ref()
        .and_then(|c| c.healthcheck.as_ref())
        .and_then(|h| h.test.as_ref())
    {
        return !test.is_empty() && !matches!(test.first().map(String::as_str), Some("NONE"));
    }
    plan_has_explicit_healthcheck
}

/// Policy controlling whether [`update_container_with_pull_policy`] always
/// pulls from the remote registry or reuses an already-pulled local image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PullPolicy {
    /// Always pull the target image tag from the registry before recreating.
    Always,
    /// Skip pulling when the target image already exists in the local Docker
    /// image store (used by `self-update-helper`, whose parent already pulled
    /// the image with ephemeral credentials); pull only if absent locally.
    IfMissing,
}

/// Execute the complete zero-loss update & rollback state machine for container `name`.
pub async fn update_container(
    docker: &Docker,
    name: &str,
    options: &UpdateOptions,
    target_image_override: Option<&str>,
    progress: Option<&ProgressSender>,
) -> Result<ContainerUpdateResult> {
    update_container_with_pull_policy(
        docker,
        name,
        options,
        target_image_override,
        PullPolicy::Always,
        progress,
    )
    .await
}

/// Internal entry point allowing callers such as `self-update-helper` to skip
/// redundant unauthenticated pulls when the image was already pulled locally.
pub(crate) async fn update_container_with_pull_policy(
    docker: &Docker,
    name: &str,
    options: &UpdateOptions,
    target_image_override: Option<&str>,
    pull_policy: PullPolicy,
    progress: Option<&ProgressSender>,
) -> Result<ContainerUpdateResult> {
    let clean_name = docker::strip_leading_slash(name).to_string();
    if clean_name.is_empty() {
        return Err(anyhow!("容器名称不能为空"));
    }

    // 1. Inspect target container and clone full runtime configuration.
    emit_step(
        progress,
        "inspect",
        LogLevel::Info,
        format!("正在读取容器 `{clean_name}` 的完整配置与网络信息"),
    );

    let inspect = docker
        .inspect_container(&clean_name, None)
        .await
        .with_context(|| format!("读取容器 `{clean_name}` 信息失败"))?;

    let plan = docker::build_recreate_plan(&inspect, target_image_override)?;
    let old_image_inspect = if !plan.original_image_id.is_empty() {
        docker
            .inspect_image(&plan.original_image_id, None::<InspectImageOptions>)
            .await
            .ok()
    } else {
        None
    };
    let from_digest = docker::pick_primary_digest(
        old_image_inspect.as_ref(),
        (!plan.original_image_id.is_empty()).then_some(plan.original_image_id.as_str()),
    );

    // 2. Ensure target image is available locally BEFORE stopping or touching
    //    the existing container.
    let new_image_inspect = match pull_policy {
        PullPolicy::Always => {
            pull_image(
                docker,
                &plan.target_image_ref,
                options.auth.as_ref(),
                progress,
            )
            .await?;
            docker
                .inspect_image(&plan.target_image_ref, None::<InspectImageOptions>)
                .await
                .with_context(|| format!("拉取后读取镜像 `{}` 信息失败", plan.target_image_ref))?
        }
        PullPolicy::IfMissing => {
            match docker
                .inspect_image(&plan.target_image_ref, None::<InspectImageOptions>)
                .await
            {
                Ok(local_img) => {
                    emit_step(
                        progress,
                        "pull",
                        LogLevel::Info,
                        format!("本地镜像 `{}` 已就绪，跳过重复拉取", plan.target_image_ref),
                    );
                    local_img
                }
                Err(_) => {
                    emit_step(
                        progress,
                        "pull",
                        LogLevel::Info,
                        format!("本地未找到镜像 `{}`，尝试拉取", plan.target_image_ref),
                    );
                    pull_image(
                        docker,
                        &plan.target_image_ref,
                        options.auth.as_ref(),
                        progress,
                    )
                    .await?;
                    docker
                        .inspect_image(&plan.target_image_ref, None::<InspectImageOptions>)
                        .await
                        .with_context(|| {
                            format!("拉取后读取镜像 `{}` 信息失败", plan.target_image_ref)
                        })?
                }
            }
        }
    };
    let new_image_id = new_image_inspect.id.clone().unwrap_or_default();
    let to_digest = docker::pick_primary_digest(
        Some(&new_image_inspect),
        (!new_image_id.is_empty()).then_some(new_image_id.as_str()),
    );

    // Short-circuit when the target image resolves to the exact same local image ID.
    if target_image_override.is_none()
        && !new_image_id.is_empty()
        && new_image_id == plan.original_image_id
    {
        emit_step(
            progress,
            "already_latest",
            LogLevel::Info,
            format!("容器 `{clean_name}` 已运行最新镜像，无需重建"),
        );
        return Ok(ContainerUpdateResult {
            name: plan.original_name,
            from_digest,
            to_digest: Some(to_digest),
            status: JobStatus::Succeeded,
            summary: "镜像已是最新版本，无需重建容器".into(),
            old_image_removed: false,
        });
    }

    // 3. Stop old container gracefully and rename it to a rollback backup name.
    if plan.was_running {
        emit_step(
            progress,
            "stop_old",
            LogLevel::Info,
            format!("正在优雅停止旧容器 `{clean_name}`（超时 {STOP_TIMEOUT_SECS}s）"),
        );
        docker
            .stop_container(
                &plan.original_id,
                Some(StopContainerOptions {
                    t: Some(STOP_TIMEOUT_SECS),
                    signal: None,
                }),
            )
            .await
            .with_context(|| format!("停止旧容器 `{clean_name}` 失败"))?;
    }

    let rollback_name = format!(
        "{}{}{}",
        plan.original_name,
        ROLLBACK_NAME_MARKER,
        Utc::now().timestamp()
    );
    emit_step(
        progress,
        "rename_old",
        LogLevel::Info,
        format!("正在保留旧容器为回滚副本 `{rollback_name}`"),
    );

    if let Err(rename_err) = docker
        .rename_container(
            &plan.original_id,
            RenameContainerOptions {
                name: rollback_name.clone(),
            },
        )
        .await
    {
        // Restore old container immediately if rename failed after stopping.
        if plan.was_running {
            let _ = docker.start_container(&plan.original_id, None).await;
        }
        return Err(anyhow!("重命名旧容器 `{clean_name}` 失败: {rename_err}"));
    }

    // 4 & 5. Create new container, attach extra networks, start, and verify health.
    let mut created_new_id: Option<String> = None;
    let deploy_result: Result<()> = async {
        emit_step(
            progress,
            "create_new",
            LogLevel::Info,
            format!("正在按克隆配置创建新容器 `{clean_name}`"),
        );

        let created = docker
            .create_container(
                Some(CreateContainerOptions {
                    name: Some(plan.original_name.clone()),
                    ..Default::default()
                }),
                plan.create_body.clone(),
            )
            .await
            .with_context(|| format!("创建新容器 `{clean_name}` 失败"))?;

        let new_id = created.id;
        created_new_id = Some(new_id.clone());

        for (net_name, endpoint) in &plan.extra_networks {
            emit_step(
                progress,
                "attach_network",
                LogLevel::Debug,
                format!("正在为新容器 `{clean_name}` 附加额外网络 `{net_name}`"),
            );
            docker
                .connect_network(
                    net_name,
                    NetworkConnectRequest {
                        container: new_id.clone(),
                        endpoint_config: Some(endpoint.clone()),
                    },
                )
                .await
                .with_context(|| format!("为新容器 `{clean_name}` 附加网络 `{net_name}` 失败"))?;
        }

        if plan.was_running {
            emit_step(
                progress,
                "start_new",
                LogLevel::Info,
                format!("正在启动新容器 `{clean_name}`"),
            );
            docker
                .start_container(&new_id, None)
                .await
                .with_context(|| format!("启动新容器 `{clean_name}` 失败"))?;

            if options.health_check {
                verify_new_container_health(
                    docker,
                    &new_id,
                    &plan.original_name,
                    plan.has_explicit_healthcheck,
                    options.health_timeout_secs,
                    progress,
                )
                .await?;
            }
        } else {
            emit_step(
                progress,
                "start_new",
                LogLevel::Info,
                format!("原容器 `{clean_name}` 处于停止状态，已按新镜像完成重建并保持停止"),
            );
        }

        Ok(())
    }
    .await;

    // 7. Automatic rollback path on any creation / network / start / health error.
    if let Err(failure) = deploy_result {
        let failure_reason = format!("{failure:#}");
        emit_step(
            progress,
            "rollback",
            LogLevel::Error,
            format!("新容器部署异常，触发自动回滚：{failure_reason}"),
        );

        let rollback_res = rollback_to_old_container(
            docker,
            created_new_id.as_deref(),
            &plan.original_id,
            &plan.original_name,
            plan.was_running,
            progress,
        )
        .await;

        return match rollback_res {
            Ok(()) => {
                emit_step(
                    progress,
                    "rollback",
                    LogLevel::Warn,
                    format!("已成功回滚至旧容器 `{clean_name}` 并恢复原状态"),
                );
                Ok(ContainerUpdateResult {
                    name: plan.original_name,
                    from_digest,
                    to_digest: Some(to_digest),
                    status: JobStatus::RolledBack,
                    summary: format!("更新失败，已自动回滚至旧容器：{failure_reason}"),
                    old_image_removed: false,
                })
            }
            Err(rb_err) => {
                let rb_reason = format!("{rb_err:#}");
                emit_step(
                    progress,
                    "rollback",
                    LogLevel::Error,
                    format!("自动回滚旧容器失败（需人工介入）：{rb_reason}"),
                );
                Ok(ContainerUpdateResult {
                    name: plan.original_name,
                    from_digest,
                    to_digest: Some(to_digest),
                    status: JobStatus::Failed,
                    summary: format!(
                        "更新失败且自动回滚失败（需人工介入）：原错误={failure_reason}；回滚错误={rb_reason}"
                    ),
                    old_image_removed: false,
                })
            }
        };
    }

    // 6. Success path: remove backup old container & optionally prune old image.
    emit_step(
        progress,
        "cleanup",
        LogLevel::Info,
        format!("新容器 `{clean_name}` 验证通过，正在清理备份旧容器 `{rollback_name}`"),
    );

    if let Err(err) = docker
        .remove_container(
            &plan.original_id,
            Some(RemoveContainerOptions {
                force: true,
                v: false,
                link: false,
            }),
        )
        .await
    {
        warn!(
            container = %rollback_name,
            error = %err,
            "删除已替换的旧容器失败（新容器已正常运行）"
        );
        emit_step(
            progress,
            "cleanup",
            LogLevel::Warn,
            format!("清理旧容器 `{rollback_name}` 时出现警告：{err}"),
        );
    }

    let mut old_image_removed = false;
    if options.cleanup_old_image
        && !plan.original_image_id.is_empty()
        && plan.original_image_id != new_image_id
    {
        match docker
            .remove_image(
                &plan.original_image_id,
                Some(RemoveImageOptions {
                    force: false,
                    noprune: false,
                    platforms: None,
                }),
                None,
            )
            .await
        {
            Ok(_) => {
                old_image_removed = true;
                info!(
                    old_image_id = %plan.original_image_id,
                    "旧镜像已安全清理"
                );
                emit_step(
                    progress,
                    "cleanup",
                    LogLevel::Info,
                    format!("已清理旧镜像 {}", short_id(&plan.original_image_id)),
                );
            }
            Err(err) => {
                // Safe to ignore when still referenced by another container or tag.
                info!(
                    old_image_id = %plan.original_image_id,
                    reason = %err,
                    "旧镜像仍被引用或无法清理，已安全跳过"
                );
                emit_step(
                    progress,
                    "cleanup",
                    LogLevel::Info,
                    format!(
                        "旧镜像 {} 仍被其他容器或标签引用，跳过清理",
                        short_id(&plan.original_image_id)
                    ),
                );
            }
        }
    }

    emit_step(
        progress,
        "done",
        LogLevel::Info,
        format!("容器 `{clean_name}` 零损更新完成"),
    );

    Ok(ContainerUpdateResult {
        name: plan.original_name,
        from_digest,
        to_digest: Some(to_digest),
        status: JobStatus::Succeeded,
        summary: format!("已更新至 {}", plan.target_image_ref),
        old_image_removed,
    })
}

async fn verify_new_container_health(
    docker: &Docker,
    new_id: &str,
    container_name: &str,
    plan_has_explicit_healthcheck: bool,
    health_timeout_secs: u64,
    progress: Option<&ProgressSender>,
) -> Result<()> {
    let initial = docker
        .inspect_container(new_id, None)
        .await
        .with_context(|| format!("读取新容器 `{container_name}` 运行状态失败"))?;

    let has_healthcheck = container_has_active_healthcheck(&initial, plan_has_explicit_healthcheck);
    let timeout = Duration::from_secs(health_timeout_secs.max(1));

    if has_healthcheck {
        emit_step(
            progress,
            "health_check",
            LogLevel::Info,
            format!(
                "正在等待容器 `{container_name}` 的 Docker HEALTHCHECK 变为 healthy（超时 {}s）",
                timeout.as_secs()
            ),
        );

        let deadline = Instant::now() + timeout;
        loop {
            let current = docker
                .inspect_container(new_id, None)
                .await
                .with_context(|| format!("轮询容器 `{container_name}` 健康状态失败"))?;

            match evaluate_docker_health(&current) {
                HealthEval::Healthy => {
                    emit_step(
                        progress,
                        "health_check",
                        LogLevel::Info,
                        format!("容器 `{container_name}` 健康检查通过 (healthy)"),
                    );
                    return Ok(());
                }
                HealthEval::Failed(reason) => {
                    return Err(anyhow!(reason));
                }
                HealthEval::Pending => {
                    if Instant::now() >= deadline {
                        return Err(anyhow!(
                            "新容器 `{container_name}` 健康检查超时（超过 {}s 仍未变为 healthy）",
                            timeout.as_secs()
                        ));
                    }
                    tokio::time::sleep(HEALTH_POLL_INTERVAL).await;
                }
            }
        }
    } else {
        let observe_secs = health_timeout_secs.clamp(1, MAX_STABILITY_OBSERVE_SECS);
        let observe = Duration::from_secs(observe_secs);
        let initial_restarts = initial.restart_count.unwrap_or(0);

        emit_step(
            progress,
            "health_check",
            LogLevel::Info,
            format!(
                "容器 `{container_name}` 未定义 HEALTHCHECK，进入 {observe_secs}s 稳态运行观测"
            ),
        );

        let deadline = Instant::now() + observe;
        loop {
            let current = docker
                .inspect_container(new_id, None)
                .await
                .with_context(|| format!("稳态观测读取容器 `{container_name}` 状态失败"))?;

            if let HealthEval::Failed(reason) = evaluate_stability_probe(&current, initial_restarts)
            {
                return Err(anyhow!(reason));
            }

            let now = Instant::now();
            if now >= deadline {
                emit_step(
                    progress,
                    "health_check",
                    LogLevel::Info,
                    format!("容器 `{container_name}` 稳态观测 {observe_secs}s 通过"),
                );
                return Ok(());
            }
            tokio::time::sleep(STABILITY_POLL_INTERVAL.min(deadline - now)).await;
        }
    }
}

async fn rollback_to_old_container(
    docker: &Docker,
    failed_new_id: Option<&str>,
    old_id: &str,
    original_name: &str,
    was_running: bool,
    progress: Option<&ProgressSender>,
) -> Result<()> {
    if let Some(new_id) = failed_new_id {
        emit_step(
            progress,
            "rollback",
            LogLevel::Warn,
            format!("正在强制停止并移除故障新容器 {}", short_id(new_id)),
        );
        let _ = docker
            .stop_container(
                new_id,
                Some(StopContainerOptions {
                    t: Some(10),
                    signal: None,
                }),
            )
            .await;

        docker
            .remove_container(
                new_id,
                Some(RemoveContainerOptions {
                    force: true,
                    v: false,
                    link: false,
                }),
            )
            .await
            .with_context(|| format!("移除故障新容器 {} 失败", short_id(new_id)))?;
    }

    emit_step(
        progress,
        "rollback",
        LogLevel::Warn,
        format!("正在将旧容器恢复为原名 `{original_name}`"),
    );
    docker
        .rename_container(
            old_id,
            RenameContainerOptions {
                name: original_name.to_string(),
            },
        )
        .await
        .with_context(|| format!("将旧容器重命名回 `{original_name}` 失败"))?;

    if was_running {
        docker
            .start_container(old_id, None)
            .await
            .with_context(|| format!("重新启动旧容器 `{original_name}` 失败"))?;
    }

    Ok(())
}

fn short_id(id: &str) -> &str {
    let trimmed = id.strip_prefix("sha256:").unwrap_or(id);
    &trimmed[..trimmed.len().min(12)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use bollard::models::{ContainerState, Health, HealthcheckResult};

    #[test]
    fn build_create_image_options_splits_tag_and_preserves_digest() {
        let opts_tag = build_create_image_options("localhost:5000/app:v2");
        assert_eq!(opts_tag.from_image.as_deref(), Some("localhost:5000/app"));
        assert_eq!(opts_tag.tag.as_deref(), Some("v2"));

        let opts_default = build_create_image_options("nginx");
        assert_eq!(opts_default.from_image.as_deref(), Some("nginx"));
        assert_eq!(opts_default.tag.as_deref(), Some("latest"));

        let opts_digest = build_create_image_options("ghcr.io/org/app@sha256:abcdef");
        assert_eq!(
            opts_digest.from_image.as_deref(),
            Some("ghcr.io/org/app@sha256:abcdef")
        );
        assert_eq!(opts_digest.tag, None);
    }

    #[test]
    fn evaluate_docker_health_handles_all_lifecycle_states() {
        let make = |running: bool, restarting: bool, status: Option<HealthStatusEnum>, log: Option<&str>| {
            ContainerInspectResponse {
                state: Some(ContainerState {
                    running: Some(running),
                    restarting: Some(restarting),
                    exit_code: Some(137),
                    health: status.map(|st| Health {
                        status: Some(st),
                        log: log.map(|o| {
                            vec![HealthcheckResult {
                                output: Some(o.into()),
                                ..Default::default()
                            }]
                        }),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            }
        };

        assert_eq!(
            evaluate_docker_health(&make(true, false, Some(HealthStatusEnum::HEALTHY), None)),
            HealthEval::Healthy
        );
        assert_eq!(
            evaluate_docker_health(&make(true, false, Some(HealthStatusEnum::STARTING), None)),
            HealthEval::Pending
        );
        assert!(matches!(
            evaluate_docker_health(&make(
                true,
                false,
                Some(HealthStatusEnum::UNHEALTHY),
                Some("curl: connection refused")
            )),
            HealthEval::Failed(msg) if msg.contains("curl: connection refused")
        ));
        assert!(matches!(
            evaluate_docker_health(&make(false, false, Some(HealthStatusEnum::STARTING), None)),
            HealthEval::Failed(msg) if msg.contains("137")
        ));
        assert!(matches!(
            evaluate_docker_health(&make(true, true, Some(HealthStatusEnum::STARTING), None)),
            HealthEval::Failed(_)
        ));
    }

    #[test]
    fn evaluate_stability_probe_detects_exit_and_restart() {
        let healthy = ContainerInspectResponse {
            restart_count: Some(0),
            state: Some(ContainerState {
                running: Some(true),
                restarting: Some(false),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(evaluate_stability_probe(&healthy, 0), HealthEval::Healthy);

        let restarted = ContainerInspectResponse {
            restart_count: Some(1),
            state: Some(ContainerState {
                running: Some(true),
                restarting: Some(false),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(matches!(
            evaluate_stability_probe(&restarted, 0),
            HealthEval::Failed(_)
        ));

        let exited = ContainerInspectResponse {
            restart_count: Some(0),
            state: Some(ContainerState {
                running: Some(false),
                restarting: Some(false),
                exit_code: Some(1),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(matches!(
            evaluate_stability_probe(&exited, 0),
            HealthEval::Failed(_)
        ));
    }

    /// Minimal HTTP mock of Docker Engine API so `updater::update_container`
    /// state machine paths (success, multi-network, healthcheck rollback,
    /// create failure rollback, 409 image-in-use skip, already-latest) can be
    /// verified end-to-end without touching a real Docker daemon.
    struct MockDockerState {
        calls: Vec<String>,
        new_image_id: String,
        create_fails: bool,
        health_sequence: Vec<&'static str>,
        health_polls: usize,
        remove_image_status: u16,
        /// When false, `GET /images/<target>/json` returns 404 until `POST /images/create` succeeds.
        target_image_present: bool,
        /// HTTP status returned by `POST /images/create` (default 200; set 401 to simulate private registry without auth).
        pull_status: u16,
    }

    async fn spawn_mock_docker_daemon(
        state: std::sync::Arc<std::sync::Mutex<MockDockerState>>,
    ) -> Docker {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let state = std::sync::Arc::clone(&state);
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

                    // Strip Docker API version prefix like `/v1.52`.
                    let path = if raw_path.starts_with("/v") {
                        raw_path
                            .find('/')
                            .and_then(|_| raw_path[1..].find('/'))
                            .map(|idx| raw_path[idx + 1..].to_string())
                            .unwrap_or(raw_path.clone())
                    } else {
                        raw_path.clone()
                    };

                    let (status, content_type, body) = {
                        let mut st = state.lock().unwrap();
                        st.calls.push(format!("{method} {path}"));

                        if method == "GET" && path.starts_with("/containers/web/json") {
                            let body = serde_json::json!({
                                "Id": "oldcontainerid11111111111111111111111111111111111111111111111111",
                                "Name": "/web",
                                "Image": "sha256:oldimage0000",
                                "State": { "Running": true, "Status": "running" },
                                "Config": {
                                    "Image": "nginx:alpine",
                                    "Env": ["A=1"],
                                    "Healthcheck": { "Test": ["CMD-SHELL", "true"] }
                                },
                                "HostConfig": { "NetworkMode": "net-a" },
                                "NetworkSettings": {
                                    "Networks": {
                                        "net-a": { "Aliases": ["web"] },
                                        "net-b": { "Aliases": ["web-b"] }
                                    }
                                }
                            });
                            (200u16, "application/json", body.to_string())
                        } else if method == "GET" && path.starts_with("/containers/newcontainerid/json") {
                            let idx = st.health_polls.min(st.health_sequence.len().saturating_sub(1));
                            let hstatus = st.health_sequence.get(idx).copied().unwrap_or("healthy");
                            st.health_polls += 1;
                            let body = serde_json::json!({
                                "Id": "newcontainerid",
                                "Name": "/web",
                                "Image": st.new_image_id,
                                "RestartCount": 0,
                                "State": {
                                    "Running": true,
                                    "Restarting": false,
                                    "Health": {
                                        "Status": hstatus,
                                        "Log": [{ "Output": "probe detail" }]
                                    }
                                },
                                "Config": {
                                    "Image": "nginx:alpine",
                                    "Healthcheck": { "Test": ["CMD-SHELL", "true"] }
                                }
                            });
                            (200, "application/json", body.to_string())
                        } else if method == "GET"
                            && (path.starts_with("/images/sha256%3Aoldimage0000/json")
                                || path.starts_with("/images/sha256:oldimage0000/json"))
                        {
                            let body = serde_json::json!({
                                "Id": "sha256:oldimage0000",
                                "RepoDigests": ["nginx@sha256:olddigest"]
                            });
                            (200, "application/json", body.to_string())
                        } else if method == "GET" && path.starts_with("/images/") && path.ends_with("/json") {
                            if st.target_image_present {
                                let body = serde_json::json!({
                                    "Id": st.new_image_id,
                                    "RepoDigests": ["nginx@sha256:newdigest"]
                                });
                                (200, "application/json", body.to_string())
                            } else {
                                (
                                    404,
                                    "application/json",
                                    r#"{"message":"No such image"}"#.to_string(),
                                )
                            }
                        } else if method == "POST" && path.starts_with("/images/create") {
                            if st.pull_status == 200 {
                                st.target_image_present = true;
                                (
                                    200,
                                    "application/json",
                                    "{\"status\":\"Status: Downloaded newer image for nginx:alpine\"}\r\n".to_string(),
                                )
                            } else {
                                (
                                    st.pull_status,
                                    "application/json",
                                    r#"{"message":"unauthorized: authentication required"}"#.to_string(),
                                )
                            }
                        } else if (method == "POST"
                            && (path.contains("/stop")
                                || path.contains("/rename")
                                || path.contains("/start")))
                            || (method == "DELETE" && path.starts_with("/containers/"))
                        {
                            (204, "application/json", String::new())
                        } else if method == "POST" && path.starts_with("/containers/create") {
                            if st.create_fails {
                                (
                                    500,
                                    "application/json",
                                    r#"{"message":"simulated create failure"}"#.to_string(),
                                )
                            } else {
                                (
                                    201,
                                    "application/json",
                                    r#"{"Id":"newcontainerid","Warnings":[]}"#.to_string(),
                                )
                            }
                        } else if method == "POST" && path.starts_with("/networks/") && path.contains("/connect") {
                            (200, "application/json", String::new())
                        } else if method == "DELETE" && path.starts_with("/images/") {
                            if st.remove_image_status == 200 {
                                (200, "application/json", "[]".to_string())
                            } else {
                                (
                                    st.remove_image_status,
                                    "application/json",
                                    r#"{"message":"image is being used by another container"}"#.to_string(),
                                )
                            }
                        } else {
                            (404, "application/json", r#"{"message":"not found"}"#.to_string())
                        }
                    };

                    let reason = match status {
                        200 => "OK",
                        201 => "Created",
                        204 => "No Content",
                        401 => "Unauthorized",
                        404 => "Not Found",
                        409 => "Conflict",
                        500 => "Internal Server Error",
                        _ => "Status",
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });

        Docker::connect_with_http(&format!("http://{addr}"), 5, bollard::API_DEFAULT_VERSION)
            .expect("mock http docker client")
    }

    #[tokio::test]
    async fn update_container_succeeds_with_multi_network_healthcheck_and_image_cleanup() {
        let state = std::sync::Arc::new(std::sync::Mutex::new(MockDockerState {
            calls: Vec::new(),
            new_image_id: "sha256:newimage9999".into(),
            create_fails: false,
            health_sequence: vec!["healthy"],
            health_polls: 0,
            remove_image_status: 200,
            target_image_present: true,
            pull_status: 200,
        }));
        let docker = spawn_mock_docker_daemon(std::sync::Arc::clone(&state)).await;

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let opts = UpdateOptions {
            auth: None,
            health_check: true,
            health_timeout_secs: 10,
            cleanup_old_image: true,
        };

        let res = update_container(&docker, "web", &opts, None, Some(&tx))
            .await
            .unwrap();
        assert_eq!(res.status, JobStatus::Succeeded);
        assert_eq!(res.from_digest, "sha256:olddigest");
        assert_eq!(res.to_digest.as_deref(), Some("sha256:newdigest"));
        assert!(res.old_image_removed);

        let calls = state.lock().unwrap().calls.clone();
        assert!(calls.iter().any(|c| c.contains("/networks/net-b/connect")));
        assert!(calls.iter().any(|c| c.contains("/rename?name=web.refit-rollback.")));
        assert!(calls.iter().any(|c| c.starts_with("DELETE /containers/oldcontainerid") && c.contains("v=false")));
        assert!(calls.iter().any(|c| c.starts_with("DELETE /images/")));

        let mut steps = Vec::new();
        while let Ok(step) = rx.try_recv() {
            steps.push(step.stage);
        }
        assert!(steps.contains(&"inspect".to_string()));
        assert!(steps.contains(&"pull".to_string()));
        assert!(steps.contains(&"health_check".to_string()));
        assert!(steps.contains(&"done".to_string()));
    }

    #[tokio::test]
    async fn update_container_rolls_back_on_unhealthy_new_container() {
        let state = std::sync::Arc::new(std::sync::Mutex::new(MockDockerState {
            calls: Vec::new(),
            new_image_id: "sha256:newimage9999".into(),
            create_fails: false,
            health_sequence: vec!["unhealthy"],
            health_polls: 0,
            remove_image_status: 200,
            target_image_present: true,
            pull_status: 200,
        }));
        let docker = spawn_mock_docker_daemon(std::sync::Arc::clone(&state)).await;

        let opts = UpdateOptions {
            auth: None,
            health_check: true,
            health_timeout_secs: 10,
            cleanup_old_image: true,
        };

        let res = update_container(&docker, "web", &opts, None, None)
            .await
            .unwrap();
        assert_eq!(res.status, JobStatus::RolledBack);
        assert!(!res.old_image_removed);
        assert!(res.summary.contains("unhealthy"));

        let calls = state.lock().unwrap().calls.clone();
        // New container removed, old container renamed back to `web` and started.
        assert!(calls.iter().any(|c| c.starts_with("DELETE /containers/newcontainerid")));
        assert!(calls.iter().any(|c| c.contains("/rename?name=web") && !c.contains("rollback")));
        assert!(calls.iter().any(|c| c.contains("oldcontainerid") && c.contains("/start")));
        // Old image must NOT be deleted on rollback.
        assert!(!calls.iter().any(|c| c.starts_with("DELETE /images/")));
    }

    #[tokio::test]
    async fn update_container_rolls_back_on_create_failure() {
        let state = std::sync::Arc::new(std::sync::Mutex::new(MockDockerState {
            calls: Vec::new(),
            new_image_id: "sha256:newimage9999".into(),
            create_fails: true,
            health_sequence: vec!["healthy"],
            health_polls: 0,
            remove_image_status: 200,
            target_image_present: true,
            pull_status: 200,
        }));
        let docker = spawn_mock_docker_daemon(std::sync::Arc::clone(&state)).await;

        let opts = UpdateOptions {
            auth: None,
            health_check: true,
            health_timeout_secs: 10,
            cleanup_old_image: true,
        };

        let res = update_container(&docker, "web", &opts, None, None)
            .await
            .unwrap();
        assert_eq!(res.status, JobStatus::RolledBack);
        let calls = state.lock().unwrap().calls.clone();
        assert!(calls.iter().any(|c| c.contains("/rename?name=web") && !c.contains("rollback")));
        assert!(calls.iter().any(|c| c.contains("oldcontainerid") && c.contains("/start")));
    }

    #[tokio::test]
    async fn update_container_ignores_old_image_conflict_and_short_circuits_when_unchanged() {
        // 1. Old image 409 Conflict is safely ignored.
        let state = std::sync::Arc::new(std::sync::Mutex::new(MockDockerState {
            calls: Vec::new(),
            new_image_id: "sha256:newimage9999".into(),
            create_fails: false,
            health_sequence: vec!["healthy"],
            health_polls: 0,
            remove_image_status: 409,
            target_image_present: true,
            pull_status: 200,
        }));
        let docker = spawn_mock_docker_daemon(std::sync::Arc::clone(&state)).await;
        let opts = UpdateOptions {
            auth: None,
            health_check: true,
            health_timeout_secs: 10,
            cleanup_old_image: true,
        };
        let res = update_container(&docker, "web", &opts, None, None)
            .await
            .unwrap();
        assert_eq!(res.status, JobStatus::Succeeded);
        assert!(!res.old_image_removed);

        // 2. Identical image ID short-circuits without stopping container.
        let same_state = std::sync::Arc::new(std::sync::Mutex::new(MockDockerState {
            calls: Vec::new(),
            new_image_id: "sha256:oldimage0000".into(),
            create_fails: false,
            health_sequence: vec!["healthy"],
            health_polls: 0,
            remove_image_status: 200,
            target_image_present: true,
            pull_status: 200,
        }));
        let docker_same = spawn_mock_docker_daemon(std::sync::Arc::clone(&same_state)).await;
        let res_same = update_container(&docker_same, "web", &opts, None, None)
            .await
            .unwrap();
        assert_eq!(res_same.status, JobStatus::Succeeded);
        assert!(res_same.summary.contains("最新"));
        let calls = same_state.lock().unwrap().calls.clone();
        assert!(!calls.iter().any(|c| c.contains("/stop")));
        assert!(!calls.iter().any(|c| c.contains("/rename")));
        assert!(!calls.iter().any(|c| c.contains("/containers/create")));
    }

    #[tokio::test]
    async fn self_update_helper_skips_pull_when_image_already_present_locally() {
        // Simulate private registry where an unauthenticated pull would fail with 401,
        // while the parent process already pulled the target image locally.
        let state = std::sync::Arc::new(std::sync::Mutex::new(MockDockerState {
            calls: Vec::new(),
            new_image_id: "sha256:newimage9999".into(),
            create_fails: false,
            health_sequence: vec!["healthy"],
            health_polls: 0,
            remove_image_status: 200,
            target_image_present: true,
            pull_status: 401,
        }));
        let docker = spawn_mock_docker_daemon(std::sync::Arc::clone(&state)).await;

        crate::self_update::run_self_update_helper_with_docker(
            &docker,
            "web",
            "ghcr.io/private-org/refit:v2",
        )
        .await
        .expect("helper must reuse already-pulled private image without calling pull");

        let calls = state.lock().unwrap().calls.clone();
        assert!(
            !calls.iter().any(|c| c.starts_with("POST /images/create")),
            "helper must not invoke POST /images/create when target image is already present locally"
        );
        assert!(calls.iter().any(|c| c.starts_with("POST /containers/create")));
    }

    #[tokio::test]
    async fn pull_policy_if_missing_pulls_when_target_image_absent_locally() {
        let state = std::sync::Arc::new(std::sync::Mutex::new(MockDockerState {
            calls: Vec::new(),
            new_image_id: "sha256:newimage9999".into(),
            create_fails: false,
            health_sequence: vec!["healthy"],
            health_polls: 0,
            remove_image_status: 200,
            target_image_present: false,
            pull_status: 200,
        }));
        let docker = spawn_mock_docker_daemon(std::sync::Arc::clone(&state)).await;

        let opts = UpdateOptions {
            auth: None,
            health_check: true,
            health_timeout_secs: 10,
            cleanup_old_image: true,
        };
        let res = update_container_with_pull_policy(
            &docker,
            "web",
            &opts,
            Some("ghcr.io/public-org/refit:v2"),
            PullPolicy::IfMissing,
            None,
        )
        .await
        .unwrap();
        assert_eq!(res.status, JobStatus::Succeeded);

        let calls = state.lock().unwrap().calls.clone();
        assert!(
            calls.iter().any(|c| c.starts_with("POST /images/create")),
            "helper must pull target image when it does not exist locally"
        );
    }
}
