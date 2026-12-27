//! Overview and host management endpoints (`/api/overview`, `/api/hosts/*`).

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use refit_protocol::{
    CreateHostRequest, CreateHostResponse, HostResponse, HostsResponse, JobTriggerResponse,
    OverviewResponse, SelfUpdateRequest, UpdateHostRequest,
};

use crate::api::error::{ApiResult, AppError};
use crate::crypto::{generate_random_token, sha256_hex};
use crate::state::AppState;

/// `GET /api/overview`
pub async fn overview(State(state): State<AppState>) -> ApiResult<Json<OverviewResponse>> {
    let latencies = state.hub.latencies().await;
    let res = state.db.get_overview(&latencies).await?;
    Ok(Json(res))
}

/// `GET /api/hosts`
pub async fn list_hosts(State(state): State<AppState>) -> ApiResult<Json<HostsResponse>> {
    let latencies = state.hub.latencies().await;
    let hosts = state.db.list_hosts(&latencies).await?;
    Ok(Json(HostsResponse { hosts }))
}

/// `POST /api/hosts`
pub async fn create_host(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateHostRequest>,
) -> ApiResult<impl IntoResponse> {
    let name = validate_host_name(&req.name)?;
    let raw_token = generate_random_token(32);
    let token_hash = sha256_hex(&raw_token);

    let host = state.db.create_agent_host(&name, &token_hash).await?;

    let req_host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(axum::http::header::HOST))
        .and_then(|v| v.to_str().ok());
    let req_proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok());

    let compose_snippet = state
        .config
        .build_agent_compose_snippet(&name, &raw_token, req_host, req_proto);

    Ok((
        StatusCode::CREATED,
        Json(CreateHostResponse {
            host,
            token: raw_token,
            compose_snippet,
        }),
    ))
}

/// `PATCH /api/hosts/{id}`
pub async fn rename_host(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<UpdateHostRequest>,
) -> ApiResult<Json<HostResponse>> {
    let name = validate_host_name(&req.name)?;
    let latency = state.hub.latency_for(id).await;
    let host = state.db.rename_host(id, &name, latency).await?;
    Ok(Json(HostResponse { host }))
}

/// `DELETE /api/hosts/{id}`
pub async fn delete_host(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    state.db.delete_host(id).await?;
    state.hub.disconnect_host(id).await;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/hosts/{id}/self-update`
pub async fn self_update_host(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    body: Option<Json<SelfUpdateRequest>>,
) -> ApiResult<Json<JobTriggerResponse>> {
    let target_image = body.and_then(|Json(req)| req.target_image);
    let job_id = state
        .orchestrator
        .trigger_self_update(id, target_image)
        .await?;
    Ok(Json(JobTriggerResponse { job_id }))
}

fn validate_host_name(raw: &str) -> ApiResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::bad_request("节点名称不能为空"));
    }
    if trimmed.chars().count() > 64 {
        return Err(AppError::bad_request("节点名称不能超过 64 个字符"));
    }
    Ok(trimmed.to_string())
}
