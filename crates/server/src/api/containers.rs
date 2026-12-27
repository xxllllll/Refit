//! Container inventory, update detection, policy switching, and update trigger endpoints.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use refit_protocol::{
    ContainersQuery, ContainersResponse, DetectRequest, JobTriggerResponse, SetPolicyRequest,
    StackUpdateResponse, WsEvent,
};

use crate::api::error::{ApiResult, AppError};
use crate::state::AppState;

/// `GET /api/containers`
pub async fn list_containers(
    State(state): State<AppState>,
    Query(query): Query<ContainersQuery>,
) -> ApiResult<Json<ContainersResponse>> {
    let containers = state.db.list_containers(query.host_id).await?;
    Ok(Json(ContainersResponse { containers }))
}

/// `POST /api/containers/detect`
pub async fn detect_containers(
    State(state): State<AppState>,
    body: Option<Json<DetectRequest>>,
) -> ApiResult<Json<JobTriggerResponse>> {
    let host_id = body.and_then(|Json(req)| req.host_id);
    let job_id = state.orchestrator.trigger_detect(host_id, true).await?;
    Ok(Json(JobTriggerResponse { job_id }))
}

/// `PUT /api/hosts/{host_id}/containers/{name}/policy`
pub async fn set_container_policy(
    State(state): State<AppState>,
    Path((host_id, name)): Path<(i64, String)>,
    Json(req): Json<SetPolicyRequest>,
) -> ApiResult<StatusCode> {
    let updated = state
        .db
        .set_container_policy(host_id, &name, req.policy)
        .await?;
    if !updated {
        return Err(AppError::not_found(format!(
            "未找到节点 #{host_id} 上的容器「{name}」"
        )));
    }
    state.hub.emit(WsEvent::ContainersUpdated { host_id });
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/hosts/{host_id}/containers/{name}/update`
pub async fn update_container(
    State(state): State<AppState>,
    Path((host_id, name)): Path<(i64, String)>,
) -> ApiResult<Json<JobTriggerResponse>> {
    let job_id = state
        .orchestrator
        .trigger_container_update(host_id, &name)
        .await?;
    Ok(Json(JobTriggerResponse { job_id }))
}

/// `POST /api/hosts/{host_id}/stacks/{project}/update`
pub async fn update_stack(
    State(state): State<AppState>,
    Path((host_id, project)): Path<(i64, String)>,
) -> ApiResult<Json<StackUpdateResponse>> {
    let job_ids = state
        .orchestrator
        .trigger_stack_update(host_id, &project)
        .await?;
    Ok(Json(StackUpdateResponse { job_ids }))
}
