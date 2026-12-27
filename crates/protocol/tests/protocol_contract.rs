use std::collections::BTreeMap;
use std::str::FromStr;

use chrono::{TimeZone, Utc};
use refit_protocol::*;
use serde_json::{Value, json};
use ts_rs::{Config, TS};

#[test]
fn enum_wire_values_match_contract() {
    assert_eq!(serde_json::to_value(UpdatePolicy::Auto).unwrap(), json!("auto"));
    assert_eq!(serde_json::to_value(UpdatePolicy::Monitor).unwrap(), json!("monitor"));
    assert_eq!(serde_json::to_value(UpdatePolicy::Ignore).unwrap(), json!("ignore"));

    assert_eq!(serde_json::to_value(ContainerStatus::UpToDate).unwrap(), json!("up_to_date"));
    assert_eq!(
        serde_json::to_value(ContainerStatus::UpdateAvailable).unwrap(),
        json!("update_available")
    );
    assert_eq!(serde_json::to_value(ContainerStatus::Updating).unwrap(), json!("updating"));
    assert_eq!(serde_json::to_value(ContainerStatus::Failed).unwrap(), json!("failed"));
    assert_eq!(serde_json::to_value(ContainerStatus::Unknown).unwrap(), json!("unknown"));

    assert_eq!(serde_json::to_value(HostKind::Local).unwrap(), json!("local"));
    assert_eq!(serde_json::to_value(HostKind::Agent).unwrap(), json!("agent"));

    assert_eq!(serde_json::to_value(HostStatus::Online).unwrap(), json!("online"));
    assert_eq!(serde_json::to_value(HostStatus::Offline).unwrap(), json!("offline"));

    assert_eq!(serde_json::to_value(JobKind::Detect).unwrap(), json!("detect"));
    assert_eq!(serde_json::to_value(JobKind::Update).unwrap(), json!("update"));
    assert_eq!(serde_json::to_value(JobKind::Rollback).unwrap(), json!("rollback"));
    assert_eq!(serde_json::to_value(JobKind::SelfUpdate).unwrap(), json!("self_update"));

    assert_eq!(serde_json::to_value(JobStatus::Pending).unwrap(), json!("pending"));
    assert_eq!(serde_json::to_value(JobStatus::Running).unwrap(), json!("running"));
    assert_eq!(serde_json::to_value(JobStatus::Succeeded).unwrap(), json!("succeeded"));
    assert_eq!(serde_json::to_value(JobStatus::RolledBack).unwrap(), json!("rolled_back"));
    assert_eq!(serde_json::to_value(JobStatus::Failed).unwrap(), json!("failed"));
    assert!(JobStatus::Succeeded.is_terminal());
    assert!(JobStatus::RolledBack.is_terminal());
    assert!(JobStatus::Failed.is_terminal());
    assert!(!JobStatus::Running.is_terminal());

    assert_eq!(serde_json::to_value(AuthMode::Password).unwrap(), json!("password"));
    assert_eq!(serde_json::to_value(AuthMode::ForwardAuth).unwrap(), json!("forward_auth"));

    assert_eq!(
        serde_json::to_value(CredentialVerifyStatus::Valid).unwrap(),
        json!("valid")
    );
    assert_eq!(
        serde_json::to_value(CredentialVerifyStatus::Invalid).unwrap(),
        json!("invalid")
    );
    assert_eq!(
        serde_json::to_value(CredentialVerifyStatus::Unknown).unwrap(),
        json!("unknown")
    );

    // FromStr / Display round-trip and invalid rejection
    assert_eq!(UpdatePolicy::from_str("auto").unwrap(), UpdatePolicy::Auto);
    assert!(UpdatePolicy::from_str("AUTO").is_err());
    assert_eq!(
        ContainerStatus::from_str("update_available").unwrap(),
        ContainerStatus::UpdateAvailable
    );
    assert!(ContainerStatus::from_str("updateAvailable").is_err());
    assert_eq!(JobKind::from_str("self_update").unwrap(), JobKind::SelfUpdate);
    assert_eq!(JobStatus::from_str("rolled_back").unwrap(), JobStatus::RolledBack);
    assert_eq!(AuthMode::from_str("forward_auth").unwrap(), AuthMode::ForwardAuth);
}

#[test]
fn core_snapshots_serialize_camel_case_and_omit_none() {
    let ts = Utc.with_ymd_and_hms(2026, 12, 27, 5, 30, 0).unwrap();

    let host = HostSummary {
        id: 1,
        name: "local".into(),
        kind: HostKind::Local,
        status: HostStatus::Online,
        agent_version: None,
        latency_ms: None,
        container_count: 12,
        update_available_count: 2,
        last_seen_at: Some(ts),
    };
    let host_json = serde_json::to_value(&host).unwrap();
    assert_eq!(host_json["id"], json!(1));
    assert_eq!(host_json["containerCount"], json!(12));
    assert_eq!(host_json["updateAvailableCount"], json!(2));
    assert!(host_json.get("agentVersion").is_none());
    assert!(host_json.get("latencyMs").is_none());
    assert_eq!(host_json["lastSeenAt"], json!("2026-12-27T05:30:00Z"));
    let host_roundtrip: HostSummary = serde_json::from_value(host_json).unwrap();
    assert_eq!(host_roundtrip, host);

    let container = ContainerSnapshot {
        host_id: 2,
        host_name: "nas".into(),
        name: "caddy".into(),
        image: "caddy".into(),
        tag: "2-alpine".into(),
        current_digest: "sha256:abc123".into(),
        running: true,
        status: ContainerStatus::UpdateAvailable,
        update_available: true,
        policy: UpdatePolicy::Auto,
        compose_project: Some("edge".into()),
        compose_service: Some("caddy".into()),
        last_checked_at: Some(ts),
    };
    let c_json = serde_json::to_value(&container).unwrap();
    assert_eq!(c_json["hostId"], json!(2));
    assert_eq!(c_json["hostName"], json!("nas"));
    assert_eq!(c_json["currentDigest"], json!("sha256:abc123"));
    assert_eq!(c_json["status"], json!("update_available"));
    assert_eq!(c_json["updateAvailable"], json!(true));
    assert_eq!(c_json["composeProject"], json!("edge"));
    assert_eq!(c_json["composeService"], json!("caddy"));
    assert_eq!(
        serde_json::from_value::<ContainerSnapshot>(c_json).unwrap(),
        container
    );

    let overview = OverviewResponse {
        hosts: vec![host],
        total_containers: 12,
        update_available_count: 2,
        failed_count: 1,
        running_jobs_count: 1,
        last_detect_at: Some(ts),
    };
    let o_json = serde_json::to_value(&overview).unwrap();
    assert_eq!(o_json["totalContainers"], json!(12));
    assert_eq!(o_json["updateAvailableCount"], json!(2));
    assert_eq!(o_json["failedCount"], json!(1));
    assert_eq!(o_json["runningJobsCount"], json!(1));
    assert_eq!(o_json["lastDetectAt"], json!("2026-12-27T05:30:00Z"));
}

#[test]
fn maintenance_window_validation_handles_normal_and_midnight_crossing() {
    let normal = MaintenanceWindow {
        days: vec![1, 3, 5],
        start: "02:00".into(),
        end: "05:30".into(),
    };
    assert!(normal.validate().is_ok());

    let overnight = MaintenanceWindow {
        days: vec![0, 6],
        start: "23:00".into(),
        end: "03:00".into(),
    };
    assert!(overnight.validate().is_ok());

    let bad_empty_days = MaintenanceWindow {
        days: vec![],
        start: "01:00".into(),
        end: "02:00".into(),
    };
    assert!(bad_empty_days.validate().is_err());

    let bad_weekday = MaintenanceWindow {
        days: vec![7],
        start: "01:00".into(),
        end: "02:00".into(),
    };
    assert!(bad_weekday.validate().is_err());

    let bad_equal = MaintenanceWindow {
        days: vec![2],
        start: "04:00".into(),
        end: "04:00".into(),
    };
    assert!(bad_equal.validate().is_err());

    let bad_format = MaintenanceWindow {
        days: vec![2],
        start: "4:00".into(),
        end: "05:00".into(),
    };
    assert!(bad_format.validate().is_err());

    let bad_hour = MaintenanceWindow {
        days: vec![2],
        start: "24:00".into(),
        end: "05:00".into(),
    };
    assert!(bad_hour.validate().is_err());
}

#[test]
fn ws_events_use_tagged_camel_case_wire_format() {
    let ts = Utc.with_ymd_and_hms(2026, 12, 27, 6, 0, 0).unwrap();

    let host_evt = WsEvent::HostStateChanged {
        host_id: 3,
        status: HostStatus::Online,
        agent_version: Some("0.1.0".into()),
        latency_ms: Some(18),
    };
    assert_eq!(
        serde_json::to_value(&host_evt).unwrap(),
        json!({
            "type": "hostStateChanged",
            "hostId": 3,
            "status": "online",
            "agentVersion": "0.1.0",
            "latencyMs": 18
        })
    );

    let containers_evt = WsEvent::ContainersUpdated { host_id: 3 };
    assert_eq!(
        serde_json::to_value(&containers_evt).unwrap(),
        json!({
            "type": "containersUpdated",
            "hostId": 3
        })
    );

    let step = JobStepLog {
        at: ts,
        stage: "health_check".into(),
        level: LogLevel::Info,
        message: "container healthy".into(),
    };
    let log_evt = WsEvent::JobLogAppended {
        job_id: "job-1".into(),
        step: step.clone(),
    };
    let log_json = serde_json::to_value(&log_evt).unwrap();
    assert_eq!(log_json["type"], json!("jobLogAppended"));
    assert_eq!(log_json["jobId"], json!("job-1"));
    assert_eq!(log_json["step"]["level"], json!("info"));

    let job_evt = WsEvent::JobUpdated {
        job: JobRecord {
            id: "job-1".into(),
            host_id: 3,
            host_name: "nas".into(),
            container_name: Some("nginx".into()),
            kind: JobKind::Update,
            status: JobStatus::RolledBack,
            from_digest: Some("sha256:old".into()),
            to_digest: Some("sha256:new".into()),
            summary: "health check failed; rolled back".into(),
            steps: vec![step],
            started_at: ts,
            finished_at: Some(ts),
        },
    };
    let job_json = serde_json::to_value(&job_evt).unwrap();
    assert_eq!(job_json["type"], json!("jobUpdated"));
    assert_eq!(job_json["job"]["status"], json!("rolled_back"));
    assert_eq!(
        serde_json::from_value::<WsEvent>(job_json).unwrap(),
        job_evt
    );
}

#[test]
fn agent_rpc_frames_roundtrip_and_redact_secrets() {
    let ts = Utc.with_ymd_and_hms(2026, 12, 27, 6, 15, 0).unwrap();

    let list_req = ServerToAgent::RpcRequest {
        request_id: "req-42".into(),
        job_id: Some("job-99".into()),
        payload: RpcMethod::ListContainers,
    };
    let list_json = serde_json::to_value(&list_req).unwrap();
    assert_eq!(list_json["type"], json!("rpcRequest"));
    assert_eq!(list_json["requestId"], json!("req-42"));
    assert_eq!(list_json["jobId"], json!("job-99"));
    assert_eq!(list_json["payload"]["method"], json!("listContainers"));
    assert_eq!(
        serde_json::from_value::<ServerToAgent>(list_json).unwrap(),
        list_req
    );

    let list_resp = AgentToServer::RpcResponse {
        request_id: "req-42".into(),
        ok: true,
        result: Some(RpcResult::Containers {
            containers: vec![AgentContainerInfo {
                id: "cid-1".into(),
                name: "app".into(),
                image: "ghcr.io/private/app".into(),
                tag: "latest".into(),
                image_ref: "ghcr.io/private/app:latest".into(),
                current_digest: "sha256:top".into(),
                local_digests: vec!["sha256:top".into(), "sha256:child".into()],
                running: true,
                compose_project: None,
                compose_service: None,
                labels: BTreeMap::new(),
            }],
        }),
        error: None,
    };
    let list_resp_json = serde_json::to_value(&list_resp).unwrap();
    assert_eq!(list_resp_json["result"]["kind"], json!("containers"));
    assert_eq!(
        list_resp_json["result"]["containers"][0]["localDigests"],
        json!(["sha256:top", "sha256:child"])
    );
    assert_eq!(
        serde_json::from_value::<AgentToServer>(list_resp_json).unwrap(),
        list_resp
    );

    // Ensure missing `localDigests` defaults cleanly to an empty vec.
    let legacy_container: AgentContainerInfo = serde_json::from_value(json!({
        "id": "cid-old",
        "name": "legacy",
        "image": "nginx",
        "tag": "alpine",
        "imageRef": "nginx:alpine",
        "currentDigest": "sha256:legacy",
        "running": true
    }))
    .unwrap();
    assert!(legacy_container.local_digests.is_empty());

    let update_req = ServerToAgent::RpcRequest {
        request_id: "req-43".into(),
        job_id: Some("job-100".into()),
        payload: RpcMethod::UpdateContainer {
            name: "app".into(),
            auth: Some(RegistryAuth {
                username: "bot".into(),
                password: "super-secret-password".into(),
            }),
            health_check: true,
            health_timeout_secs: 90,
            cleanup_old_image: true,
        },
    };
    let debug_str = format!("{update_req:?}");
    assert!(!debug_str.contains("super-secret-password"));
    assert!(debug_str.contains("[REDACTED]"));

    let u_json = serde_json::to_value(&update_req).unwrap();
    assert_eq!(u_json["payload"]["method"], json!("updateContainer"));
    assert_eq!(u_json["payload"]["auth"]["username"], json!("bot"));
    assert_eq!(u_json["payload"]["healthCheck"], json!(true));
    assert_eq!(u_json["payload"]["healthTimeoutSecs"], json!(90));
    assert_eq!(u_json["payload"]["cleanupOldImage"], json!(true));
    assert_eq!(
        serde_json::from_value::<ServerToAgent>(u_json).unwrap(),
        update_req
    );

    let resp = AgentToServer::RpcResponse {
        request_id: "req-43".into(),
        ok: true,
        result: Some(RpcResult::UpdateReport {
            result: ContainerUpdateResult {
                name: "app".into(),
                from_digest: "sha256:111".into(),
                to_digest: Some("sha256:222".into()),
                status: JobStatus::Succeeded,
                summary: "updated".into(),
                old_image_removed: true,
            },
        }),
        error: None,
    };
    let resp_json: Value = serde_json::to_value(&resp).unwrap();
    assert_eq!(resp_json["type"], json!("rpcResponse"));
    assert_eq!(resp_json["result"]["kind"], json!("updateReport"));
    assert_eq!(
        serde_json::from_value::<AgentToServer>(resp_json).unwrap(),
        resp
    );

    let hello = AgentToServer::Hello {
        protocol_version: PROTOCOL_VERSION,
        agent_version: "0.1.0".into(),
        hostname: "nas".into(),
        os: "linux".into(),
        arch: "amd64".into(),
        docker_version: Some("27.5.1".into()),
    };
    let hello_json = serde_json::to_value(&hello).unwrap();
    assert_eq!(hello_json["type"], json!("hello"));
    assert_eq!(hello_json["protocolVersion"], json!(PROTOCOL_VERSION));

    let hb = AgentToServer::Heartbeat {
        seq: 7,
        sent_at: ts,
        container_count: 15,
        last_rtt_ms: Some(9),
    };
    let hb_json = serde_json::to_value(&hb).unwrap();
    assert_eq!(hb_json["type"], json!("heartbeat"));
    assert_eq!(hb_json["containerCount"], json!(15));
    assert_eq!(hb_json["lastRttMs"], json!(9));

    let notif = NotificationConfig {
        telegram_bot_token: Some("tg-secret".into()),
        webhook_secret: Some("wh-secret".into()),
        webhook_secret_configured: true,
        enabled: true,
        ..Default::default()
    };
    let notif_dbg = format!("{notif:?}");
    assert!(!notif_dbg.contains("tg-secret"));
    assert!(!notif_dbg.contains("wh-secret"));
}

#[test]
fn ts_rs_bindings_use_number_and_expected_casing() {
    let cfg = Config::default();

    let host_decl = HostSummary::decl(&cfg);
    assert!(host_decl.contains("id: number"), "got: {host_decl}");
    assert!(
        host_decl.contains("agentVersion?: string"),
        "got: {host_decl}"
    );
    assert!(host_decl.contains("latencyMs?: number"), "got: {host_decl}");
    assert!(
        host_decl.contains("containerCount: number"),
        "got: {host_decl}"
    );
    assert!(!host_decl.contains("bigint"), "got: {host_decl}");

    let status_decl = ContainerStatus::decl(&cfg);
    assert!(status_decl.contains("\"up_to_date\""), "got: {status_decl}");
    assert!(
        status_decl.contains("\"update_available\""),
        "got: {status_decl}"
    );

    let ws_decl = WsEvent::decl(&cfg);
    assert!(ws_decl.contains("\"hostStateChanged\""), "got: {ws_decl}");
    assert!(ws_decl.contains("hostId: number"), "got: {ws_decl}");
    assert!(ws_decl.contains("\"jobLogAppended\""), "got: {ws_decl}");
    assert!(ws_decl.contains("jobId: string"), "got: {ws_decl}");

    let settings_decl = SettingsPayload::decl(&cfg);
    assert!(
        settings_decl.contains("pollIntervalSecs: number"),
        "got: {settings_decl}"
    );
    assert!(
        settings_decl.contains("healthTimeoutSecs: number"),
        "got: {settings_decl}"
    );
    assert!(!settings_decl.contains("bigint"), "got: {settings_decl}");
}
