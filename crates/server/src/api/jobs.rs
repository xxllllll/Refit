//! Job listing and step-log detail endpoints (`/api/jobs`, `/api/jobs/{id}`).

use axum::Json;
use axum::extract::{Path, Query, State};
use refit_protocol::{JobDetailResponse, JobsQuery, JobsResponse};

use crate::api::error::{ApiResult, AppError};
use crate::state::AppState;

const DEFAULT_JOBS_LIMIT: u64 = 50;

/// `GET /api/jobs`
pub async fn list_jobs(
    State(state): State<AppState>,
    Query(query): Query<JobsQuery>,
) -> ApiResult<Json<JobsResponse>> {
    let limit = query.limit.unwrap_or(DEFAULT_JOBS_LIMIT);
    let offset = query.offset.unwrap_or(0);
    let (jobs, total) = state.db.list_jobs(query.host_id, limit, offset).await?;
    Ok(Json(JobsResponse { jobs, total }))
}

/// `GET /api/jobs/{id}`
pub async fn get_job(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<Json<JobDetailResponse>> {
    let job = state
        .db
        .get_job(&id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("任务 {id} 不存在")))?;
    Ok(Json(JobDetailResponse { job }))
}
