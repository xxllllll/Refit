//! Global scheduler, maintenance window, and notification settings endpoints.

use axum::Json;
use axum::extract::State;
use refit_protocol::{SettingsPayload, TestNotificationRequest, TestNotificationResponse};

use crate::api::error::{ApiResult, AppError};
use crate::scheduler::parse_cron_schedule;
use crate::state::AppState;

/// `GET /api/settings`
pub async fn get_settings(State(state): State<AppState>) -> ApiResult<Json<SettingsPayload>> {
    let settings = state.db.load_settings(&state.crypto).await?;
    Ok(Json(settings))
}

/// `PUT /api/settings`
pub async fn save_settings(
    State(state): State<AppState>,
    Json(payload): Json<SettingsPayload>,
) -> ApiResult<Json<SettingsPayload>> {
    if payload.poll_interval_secs < 30 {
        return Err(AppError::bad_request("轮询间隔不能小于 30 秒"));
    }
    if payload.health_timeout_secs < 5 || payload.health_timeout_secs > 3600 {
        return Err(AppError::bad_request("健康检查超时时间需在 5 至 3600 秒之间"));
    }

    if let Some(cron_expr) = payload
        .schedule_cron
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Err(msg) = parse_cron_schedule(cron_expr)
    {
        return Err(AppError::bad_request(msg));
    }

    for (idx, win) in payload.maintenance_windows.iter().enumerate() {
        if let Err(err) = win.validate() {
            return Err(AppError::bad_request(format!(
                "第 {} 条维护窗口配置无效：{err}",
                idx + 1
            )));
        }
    }

    let saved = state.db.save_settings(&payload, &state.crypto).await?;
    state.scheduler.reload();
    Ok(Json(saved))
}

/// `POST /api/settings/notifications/test`
pub async fn test_notifications(
    State(state): State<AppState>,
    body: Option<Json<TestNotificationRequest>>,
) -> ApiResult<Json<TestNotificationResponse>> {
    let channel = body.and_then(|Json(req)| req.channel);
    let notif_cfg = state
        .db
        .load_notifications_decrypted(&state.crypto)
        .await?;
    let res = state
        .notifier
        .send_test(&notif_cfg, channel.as_deref())
        .await;
    Ok(Json(res))
}
