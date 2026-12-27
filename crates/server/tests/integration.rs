//! End-to-end integration tests for `refit-server`:
//! - REST API via `tower::ServiceExt::oneshot` (auth, rate limit, forward_auth,
//!   hosts CRUD, settings Cron/window validation, registries CRUD, containers/stacks/jobs, SPA assets)
//! - Agent Hub + `refit agent` runtime over real local TCP WebSocket listener
//!   (invalid token 401, Hello/Welcome handshake, Heartbeat/Ack RTT, RemoteExecutor RPCs,
//!   streaming JobProgress -> WsEvent::JobLogAppended, Orchestrator remote detect/update, disconnect cleanup)

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use refit_engine::{HostExecutor, ProgressSender, UpdateOptions};
use refit_protocol::rpc::{
    AgentContainerInfo, AgentToServer, ContainerDetectResult, ContainerUpdateResult,
    PROTOCOL_VERSION, RegistryAuth, SelfUpdateResult, ServerToAgent,
};
use refit_protocol::{
    ApiError, AuthMeResponse, AuthMode, ContainersResponse, CreateHostResponse, HostResponse,
    HostStatus, HostsResponse, JobDetailResponse, JobStatus, JobStepLog, JobTriggerResponse,
    JobsResponse, MaintenanceWindow, NotificationConfig, OverviewResponse, RegistriesResponse,
    RegistryResponse, SettingsPayload, StackUpdateResponse, UpdatePolicy, WsEvent,
};
use refit_server::agent_mode::run_agent_with_executor;
use refit_server::api::build_router;
use refit_server::build_app_state;
use refit_server::config::{AgentConfig, ServerConfig};
use refit_server::crypto::MasterKey;
use refit_server::db::{Database, LOCAL_HOST_ID};
use serde_json::json;
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{AUTHORIZATION, HeaderValue};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

/// Deterministic mock [`HostExecutor`] capturing calls and streaming realistic steps.
struct MockExecutor {
    containers: Mutex<Vec<AgentContainerInfo>>,
    captured_auth: Mutex<Vec<HashMap<String, RegistryAuth>>>,
    captured_update_auth: Mutex<Vec<Option<RegistryAuth>>>,
}

impl MockExecutor {
    fn new(containers: Vec<AgentContainerInfo>) -> Self {
        Self {
            containers: Mutex::new(containers),
            captured_auth: Mutex::new(Vec::new()),
            captured_update_auth: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl HostExecutor for MockExecutor {
    async fn list_containers(&self) -> Result<Vec<AgentContainerInfo>> {
        Ok(self.containers.lock().await.clone())
    }

    async fn detect_updates(
        &self,
        names: Vec<String>,
        auth_by_image: HashMap<String, RegistryAuth>,
    ) -> Result<Vec<ContainerDetectResult>> {
        self.captured_auth.lock().await.push(auth_by_image);
        let containers = self.containers.lock().await.clone();
        let results = containers
            .into_iter()
            .filter(|c| names.is_empty() || names.contains(&c.name))
            .map(|c| ContainerDetectResult {
                name: c.name,
                image_ref: c.image_ref,
                current_digest: c.current_digest,
                remote_digest: Some("sha256:newremote999".to_string()),
                update_available: true,
                error: None,
            })
            .collect();
        Ok(results)
    }

    async fn update_container(
        &self,
        name: &str,
        options: UpdateOptions,
        progress: Option<ProgressSender>,
    ) -> Result<ContainerUpdateResult> {
        self.captured_update_auth.lock().await.push(options.auth);
        if let Some(tx) = progress {
            let _ = tx.send(JobStepLog::info("pull", format!("拉取容器 {name} 新镜像")));
            let _ = tx.send(JobStepLog::info("health_check", format!("容器 {name} 健康检查通过")));
        }
        Ok(ContainerUpdateResult {
            name: name.to_string(),
            from_digest: "sha256:old111".to_string(),
            to_digest: Some("sha256:newremote999".to_string()),
            status: JobStatus::Succeeded,
            summary: format!("容器 {name} 已更新至最新版本"),
            old_image_removed: options.cleanup_old_image,
        })
    }

    async fn self_update(
        &self,
        target_image: Option<String>,
        progress: Option<ProgressSender>,
    ) -> Result<SelfUpdateResult> {
        let img = target_image.unwrap_or_else(|| "ghcr.io/xxllllll/refit:latest".to_string());
        if let Some(tx) = progress {
            let _ = tx.send(JobStepLog::info("helper", format!("拉起自更新助手镜像 {img}")));
        }
        Ok(SelfUpdateResult {
            helper_container_id: "helper-123456".to_string(),
            target_image: img,
            summary: "已拉起安全自更新助手".to_string(),
        })
    }
}

fn sample_containers() -> Vec<AgentContainerInfo> {
    vec![
        AgentContainerInfo {
            id: "cid-1".into(),
            name: "app-web".into(),
            image: "ghcr.io/myorg/webapp".into(),
            tag: "latest".into(),
            image_ref: "ghcr.io/myorg/webapp:latest".into(),
            current_digest: "sha256:old111".into(),
            running: true,
            compose_project: Some("prod-stack".into()),
            compose_service: Some("web".into()),
            labels: BTreeMap::new(),
        },
        AgentContainerInfo {
            id: "cid-2".into(),
            name: "app-worker".into(),
            image: "nginx".into(),
            tag: "alpine".into(),
            image_ref: "nginx:alpine".into(),
            current_digest: "sha256:old222".into(),
            running: true,
            compose_project: Some("prod-stack".into()),
            compose_service: Some("worker".into()),
            labels: BTreeMap::new(),
        },
    ]
}

fn test_password_config() -> ServerConfig {
    ServerConfig {
        addr: "127.0.0.1:0".into(),
        data_dir: PathBuf::from("/tmp/refit-test-unused"),
        password: Some("owner-secret-123".into()),
        master_key: None,
        secure_cookie: false,
        auth_mode: AuthMode::Password,
        forward_auth_header: None,
        trust_proxy_headers: true,
        public_url: Some("https://refit.test.local".into()),
    }
}

async fn read_json<T: serde::de::DeserializeOwned>(resp: axum::response::Response) -> T {
    let bytes = to_bytes(resp.into_body(), 2 * 1024 * 1024).await.unwrap();
    serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        panic!(
            "failed to decode JSON ({e}): {}",
            String::from_utf8_lossy(&bytes)
        )
    })
}

#[tokio::test]
async fn api_auth_hosts_settings_registries_and_containers_flow() {
    let db = Database::connect_in_memory().await.unwrap();
    let crypto = MasterKey::from_bytes([9u8; 32]);
    let mock_local = Arc::new(MockExecutor::new(sample_containers()));
    let state = build_app_state(
        test_password_config(),
        db.clone(),
        crypto,
        Some(mock_local.clone()),
    )
    .await
    .unwrap();
    let app = build_router(state.clone());

    // 1. Health endpoint is public.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // 2. Protected route rejects unauthenticated requests with 401 + ApiError.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/overview")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let err: ApiError = read_json(resp).await;
    assert_eq!(err.code, "unauthorized");

    // 3. Wrong password returns 401 and triggers 429 rate limit after 5 failures.
    for attempt in 0..5 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header("x-forwarded-for", "10.99.0.1")
                    .body(Body::from(json!({ "password": "wrong" }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "attempt {attempt}");
    }
    let limited = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-forwarded-for", "10.99.0.1")
                .body(Body::from(json!({ "password": "owner-secret-123" }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);

    // 4. Correct login from another IP sets HttpOnly SameSite=Lax cookie.
    let login_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-forwarded-for", "10.99.0.2")
                .body(Body::from(
                    json!({ "password": "owner-secret-123" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_resp.status(), StatusCode::OK);
    let set_cookie = login_resp
        .headers()
        .get(header::SET_COOKIE)
        .expect("missing Set-Cookie")
        .to_str()
        .unwrap()
        .to_string();
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Lax"));
    let cookie_pair = set_cookie.split(';').next().unwrap().to_string();

    let me: AuthMeResponse = read_json(login_resp).await;
    assert!(me.authenticated);
    assert_eq!(me.auth_mode, AuthMode::Password);

    // 5. Hosts CRUD: list -> create -> rename -> delete (+ protect local host).
    let hosts_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/hosts")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(hosts_resp.status(), StatusCode::OK);
    let hosts: HostsResponse = read_json(hosts_resp).await;
    assert_eq!(hosts.hosts.len(), 1);
    assert_eq!(hosts.hosts[0].id, LOCAL_HOST_ID);

    let create_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/hosts")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "name": "edge-hk" }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_resp.status(), StatusCode::CREATED);
    let created: CreateHostResponse = read_json(create_resp).await;
    assert_eq!(created.host.name, "edge-hk");
    assert!(!created.token.is_empty());
    assert!(created.compose_snippet.contains("wss://refit.test.local/api/agent/ws"));
    assert!(created.compose_snippet.contains(&created.token));

    let rename_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/hosts/{}", created.host.id))
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "name": "edge-hk-prod" }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rename_resp.status(), StatusCode::OK);
    let renamed: HostResponse = read_json(rename_resp).await;
    assert_eq!(renamed.host.name, "edge-hk-prod");

    // Local host cannot be deleted.
    let del_local = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri("/api/hosts/1")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_local.status(), StatusCode::FORBIDDEN);

    let del_agent = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/hosts/{}", created.host.id))
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_agent.status(), StatusCode::NO_CONTENT);

    // 6. Settings: invalid Cron returns 400; valid 5-field Cron + overnight window succeeds.
    let bad_settings = SettingsPayload {
        schedule_cron: Some("invalid cron expr".into()),
        ..Default::default()
    };
    let bad_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/settings")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_string(&bad_settings).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

    let good_settings = SettingsPayload {
        schedule_cron: Some("0 */6 * * *".into()),
        maintenance_windows: vec![MaintenanceWindow {
            days: vec![6],
            start: "23:00".into(),
            end: "03:00".into(),
        }],
        notifications: NotificationConfig {
            webhook_url: Some("https://hooks.example.com/refit".into()),
            webhook_secret: Some("whsec_secret".into()),
            ..Default::default()
        },
        ..Default::default()
    };

    let save_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/settings")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_string(&good_settings).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(save_resp.status(), StatusCode::OK);
    let saved: SettingsPayload = read_json(save_resp).await;
    assert_eq!(saved.schedule_cron.as_deref(), Some("0 */6 * * *"));
    assert!(saved.notifications.webhook_secret.is_none());
    assert!(saved.notifications.webhook_secret_configured);

    // 7. Registries CRUD + on-demand per-image matching during detect.
    let reg_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/registries")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "scope": "ghcr.io/myorg",
                        "username": "bot",
                        "password": "ghp_secret_token"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reg_resp.status(), StatusCode::OK);
    let reg: RegistryResponse = read_json(reg_resp).await;
    assert_eq!(reg.registry.scope, "ghcr.io/myorg");

    let regs_list: RegistriesResponse = read_json(
        app.clone()
            .oneshot(
                Request::builder()
                    .uri("/api/registries")
                    .header(header::COOKIE, &cookie_pair)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(regs_list.registries.len(), 1);

    // 8. Detect on local host, switch policy, update single container & stack, inspect jobs.
    let detect_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/containers/detect")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "hostId": 1 }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(detect_resp.status(), StatusCode::OK);
    let detect_job: JobTriggerResponse = read_json(detect_resp).await;

    // Wait for async detect job to complete.
    wait_for_job_terminal(&state.db, &detect_job.job_id).await;

    let containers: ContainersResponse = read_json(
        app.clone()
            .oneshot(
                Request::builder()
                    .uri("/api/containers?hostId=1")
                    .header(header::COOKIE, &cookie_pair)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(containers.containers.len(), 2);
    assert!(containers.containers.iter().all(|c| c.update_available));

    // Verify private credential was dispatched ONLY for matched ghcr.io image.
    let auth_maps = mock_local.captured_auth.lock().await;
    assert_eq!(auth_maps.len(), 1);
    assert!(auth_maps[0].contains_key("ghcr.io/myorg/webapp:latest"));
    assert!(!auth_maps[0].contains_key("nginx:alpine"));
    drop(auth_maps);

    // Switch container policy.
    let pol_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/hosts/1/containers/app-web/policy")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "policy": "auto" }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(pol_resp.status(), StatusCode::NO_CONTENT);

    // Trigger stack update.
    let stack_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/hosts/1/stacks/prod-stack/update")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stack_resp.status(), StatusCode::OK);
    let stack_jobs: StackUpdateResponse = read_json(stack_resp).await;
    assert_eq!(stack_jobs.job_ids.len(), 2);
    for jid in &stack_jobs.job_ids {
        let rec = wait_for_job_terminal(&state.db, jid).await;
        assert_eq!(rec.status, JobStatus::Succeeded);
        assert!(rec.steps.len() >= 2);
    }

    // Verify GET /api/jobs and GET /api/jobs/{id} + overview.
    let jobs_res: JobsResponse = read_json(
        app.clone()
            .oneshot(
                Request::builder()
                    .uri("/api/jobs?hostId=1&limit=10&offset=0")
                    .header(header::COOKIE, &cookie_pair)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(jobs_res.total, 3);

    let detail: JobDetailResponse = read_json(
        app.clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/jobs/{}", stack_jobs.job_ids[0]))
                    .header(header::COOKIE, &cookie_pair)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(detail.job.status, JobStatus::Succeeded);

    let overview: OverviewResponse = read_json(
        app.clone()
            .oneshot(
                Request::builder()
                    .uri("/api/overview")
                    .header(header::COOKIE, &cookie_pair)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(overview.total_containers, 2);
    assert_eq!(overview.update_available_count, 0);

    // Delete registry credential.
    let del_reg = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(format!("/api/registries/{}", reg.registry.id))
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_reg.status(), StatusCode::NO_CONTENT);

    // Embedded static SPA fallback returns HTML for frontend routes and 404 JSON for unknown /api/*.
    let spa_resp = app
        .clone()
        .oneshot(Request::builder().uri("/jobs").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(spa_resp.status(), StatusCode::OK);
    let html = to_bytes(spa_resp.into_body(), 1024 * 1024).await.unwrap();
    assert!(String::from_utf8_lossy(&html).contains("<html"));

    let api_404 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/does-not-exist")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(api_404.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn forward_auth_mode_protects_routes_by_header() {
    let db = Database::connect_in_memory().await.unwrap();
    let crypto = MasterKey::from_bytes([3u8; 32]);
    let cfg = ServerConfig {
        addr: "127.0.0.1:0".into(),
        data_dir: PathBuf::from("/tmp/refit-test-unused"),
        password: None,
        master_key: None,
        secure_cookie: false,
        auth_mode: AuthMode::ForwardAuth,
        forward_auth_header: Some("Remote-User".into()),
        trust_proxy_headers: true,
        public_url: None,
    };
    let state = build_app_state(cfg, db, crypto, None).await.unwrap();
    let app = build_router(state);

    let denied = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/overview")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);

    let allowed = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/overview")
                .header("Remote-User", "admin")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(allowed.status(), StatusCode::OK);
}

#[tokio::test]
async fn agent_hub_ws_handshake_heartbeat_rpc_and_disconnect() {
    let db = Database::connect_in_memory().await.unwrap();
    let crypto = MasterKey::from_bytes([5u8; 32]);
    let state = build_app_state(test_password_config(), db.clone(), crypto, None)
        .await
        .unwrap();

    // Create a remote agent host directly in DB.
    let agent_token = "agent-live-token-xyz";
    let agent_host = db
        .create_agent_host(
            "nas-remote",
            &refit_server::crypto::sha256_hex(agent_token),
        )
        .await
        .unwrap();

    // Start real HTTP/WS server on an ephemeral port.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = build_router(state.clone());
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let ws_url = format!("ws://{addr}/api/agent/ws");

    // 1. Invalid bearer token must fail HTTP upgrade before WebSocket opens.
    let mut bad_req = ws_url.as_str().into_client_request().unwrap();
    bad_req.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_static("Bearer invalid-token"),
    );
    assert!(connect_async(bad_req).await.is_err());

    // 2. Subscribe to UI event bus and launch real agent loop with MockExecutor.
    let mut ui_rx = state.hub.subscribe();
    let mock_remote = Arc::new(MockExecutor::new(sample_containers()));
    let agent_shutdown = CancellationToken::new();
    let agent_task = tokio::spawn(run_agent_with_executor(
        AgentConfig {
            server_url: ws_url,
            token: agent_token.to_string(),
        },
        mock_remote.clone(),
        Some("27.5.1".to_string()),
        agent_shutdown.clone(),
    ));

    // Wait until hub marks the agent online and emits HostStateChanged(Online).
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(WsEvent::HostStateChanged {
                host_id,
                status: HostStatus::Online,
                ..
            }) = ui_rx.recv().await
                && host_id == agent_host.id
            {
                break;
            }
        }
    })
    .await
    .expect("agent did not come online in time");

    assert!(state.hub.is_online(agent_host.id).await);

    // 3. Test RemoteExecutor RPC round-trips directly.
    let remote_exec = state
        .hub
        .remote_executor(agent_host.id)
        .await
        .expect("remote executor must exist");
    let listed = remote_exec.list_containers().await.unwrap();
    assert_eq!(listed.len(), 2);

    // 4. Test Orchestrator remote detect + container update with streaming JobProgress!
    let detect_job_id = state
        .orchestrator
        .trigger_detect(Some(agent_host.id), false)
        .await
        .unwrap();
    let detect_job = wait_for_job_terminal(&state.db, &detect_job_id).await;
    assert_eq!(detect_job.status, JobStatus::Succeeded);

    let update_job_id = state
        .orchestrator
        .trigger_container_update(agent_host.id, "app-web")
        .await
        .unwrap();
    let update_job = wait_for_job_terminal(&state.db, &update_job_id).await;
    assert_eq!(update_job.status, JobStatus::Succeeded);
    // Streamed progress steps from agent must be persisted into job steps!
    assert!(
        update_job
            .steps
            .iter()
            .any(|s| s.stage == "health_check" && s.message.contains("app-web")),
        "expected streamed health_check step in {:?}",
        update_job.steps
    );

    // 5. Test remote self-update RPC.
    let self_upd_id = state
        .orchestrator
        .trigger_self_update(agent_host.id, Some("ghcr.io/xxllllll/refit:v0.2.0".into()))
        .await
        .unwrap();
    let self_upd = wait_for_job_terminal(&state.db, &self_upd_id).await;
    assert_eq!(self_upd.status, JobStatus::Succeeded);

    // Verify container policy update works on remote container snapshot.
    assert!(state
        .db
        .set_container_policy(agent_host.id, "app-web", UpdatePolicy::Auto)
        .await
        .unwrap());

    // 6. Gracefully stop agent and verify server cleans up & marks host offline.
    agent_shutdown.cancel();
    let _ = tokio::time::timeout(Duration::from_secs(5), agent_task).await;

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if !state.hub.is_online(agent_host.id).await {
                let row = state.db.get_host_row(agent_host.id).await.unwrap().unwrap();
                if row.status == HostStatus::Offline {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("host did not transition back to offline after agent disconnect");

    // Ensure last_seen_at was recorded by Hello/Heartbeat.
    let final_host = state.db.get_host_row(agent_host.id).await.unwrap().unwrap();
    assert!(final_host.last_seen_at.is_some());
    assert!(final_host.last_seen_at.unwrap() <= Utc::now());

    server_handle.abort();
}

#[tokio::test]
async fn agent_heartbeat_ack_updates_latency_and_ui_ws_requires_auth() {
    let db = Database::connect_in_memory().await.unwrap();
    let crypto = MasterKey::from_bytes([11u8; 32]);
    let state = build_app_state(test_password_config(), db.clone(), crypto, None)
        .await
        .unwrap();

    let agent_token = "hb-test-token";
    let agent_host = db
        .create_agent_host(
            "hb-node",
            &refit_server::crypto::sha256_hex(agent_token),
        )
        .await
        .unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = build_router(state.clone());
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    // Unauthenticated browser WS to `/api/ws` must fail upgrade.
    let ui_ws_url = format!("ws://{addr}/api/ws");
    assert!(connect_async(&ui_ws_url).await.is_err());

    // Authenticated browser WS connects and receives real-time HostStateChanged events.
    let session = state.auth.create_session().await.unwrap();
    let mut ui_req = ui_ws_url.as_str().into_client_request().unwrap();
    ui_req.headers_mut().insert(
        tokio_tungstenite::tungstenite::http::header::COOKIE,
        HeaderValue::from_str(&format!("refit_session={session}")).unwrap(),
    );
    let (mut ui_ws, _) = connect_async(ui_req).await.expect("authenticated ui ws");

    // Raw agent WS performs Hello -> Welcome -> Heartbeat -> HeartbeatAck.
    let agent_ws_url = format!("ws://{addr}/api/agent/ws");
    let mut agent_req = agent_ws_url.as_str().into_client_request().unwrap();
    agent_req.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {agent_token}")).unwrap(),
    );
    let (mut agent_ws, _) = connect_async(agent_req).await.expect("agent ws");

    let hello = AgentToServer::Hello {
        protocol_version: PROTOCOL_VERSION,
        agent_version: "0.1.0".into(),
        hostname: "hb-host".into(),
        os: "linux".into(),
        arch: "amd64".into(),
        docker_version: Some("27.0".into()),
    };
    agent_ws
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::to_string(&hello).unwrap().into(),
        ))
        .await
        .unwrap();

    let welcome_raw = agent_ws.next().await.unwrap().unwrap();
    let welcome: ServerToAgent = serde_json::from_str(welcome_raw.to_text().unwrap()).unwrap();
    assert!(matches!(
        welcome,
        ServerToAgent::Welcome { host_id, .. } if host_id == agent_host.id
    ));

    let sent_at = Utc::now();
    let hb = AgentToServer::Heartbeat {
        seq: 7,
        sent_at,
        container_count: 3,
        last_rtt_ms: Some(18),
    };
    agent_ws
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::to_string(&hb).unwrap().into(),
        ))
        .await
        .unwrap();

    let ack_raw = agent_ws.next().await.unwrap().unwrap();
    let ack: ServerToAgent = serde_json::from_str(ack_raw.to_text().unwrap()).unwrap();
    assert!(matches!(ack, ServerToAgent::HeartbeatAck { seq: 7, .. }));
    assert_eq!(state.hub.latency_for(agent_host.id).await, Some(18));

    // Verify browser WS received the latency update event.
    let got_latency_event = tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(Ok(msg)) = ui_ws.next().await {
            if let Ok(text) = msg.to_text()
                && let Ok(WsEvent::HostStateChanged {
                    host_id,
                    latency_ms: Some(18),
                    ..
                }) = serde_json::from_str::<WsEvent>(text)
                && host_id == agent_host.id
            {
                return true;
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    assert!(got_latency_event, "UI WS should receive HostStateChanged with latency_ms=18");

    let _ = agent_ws.close(None).await;
    let _ = ui_ws.close(None).await;
    server_handle.abort();
}

async fn wait_for_job_terminal(db: &Database, job_id: &str) -> refit_protocol::JobRecord {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(job) = db.get_job(job_id).await.unwrap()
                && job.status.is_terminal()
            {
                return job;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("job {job_id} did not reach terminal state in time"))
}
