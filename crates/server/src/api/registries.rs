//! Private OCI registry credential CRUD, online verification, and Docker config import.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use refit_engine::oci;
use refit_protocol::{
    ImportDockerRegistriesResponse, RegistriesResponse, RegistryResponse, UpsertRegistryRequest,
    VerifyRegistryRequest, VerifyRegistryResponse,
};

use crate::api::error::{ApiResult, AppError};
use crate::state::AppState;

/// `GET /api/registries`
pub async fn list_registries(State(state): State<AppState>) -> ApiResult<Json<RegistriesResponse>> {
    let registries = state.db.list_registries().await?;
    Ok(Json(RegistriesResponse { registries }))
}

/// `PUT /api/registries`
pub async fn upsert_registry(
    State(state): State<AppState>,
    Json(req): Json<UpsertRegistryRequest>,
) -> ApiResult<Json<RegistryResponse>> {
    let scope = req.scope.trim();
    let username = req.username.trim();
    if scope.is_empty() {
        return Err(AppError::bad_request("仓库作用域（scope）不能为空"));
    }
    if username.is_empty() {
        return Err(AppError::bad_request("用户名不能为空"));
    }
    if req.password.is_empty() {
        return Err(AppError::bad_request("密码或访问令牌不能为空"));
    }

    let (ciphertext, nonce) = state
        .crypto
        .encrypt(req.password.as_bytes(), scope.as_bytes())
        .map_err(|e| AppError::internal(format!("加密凭据失败：{e}")))?;

    let registry = state
        .db
        .upsert_registry(scope, username, &ciphertext, &nonce)
        .await?;
    Ok(Json(RegistryResponse { registry }))
}

/// `POST /api/registries/verify`
pub async fn verify_registry(
    State(state): State<AppState>,
    Json(req): Json<VerifyRegistryRequest>,
) -> ApiResult<Json<VerifyRegistryResponse>> {
    let (scope, username, password) = if req.password.is_empty()
        && let Some(id) = req.id
    {
        let row = state
            .db
            .get_registry_raw(id)
            .await?
            .ok_or_else(|| AppError::not_found(format!("仓库凭据 #{id} 不存在")))?;
        let plain = state
            .crypto
            .decrypt(
                &row.password_ciphertext,
                &row.password_nonce,
                row.scope.as_bytes(),
            )
            .map_err(|e| AppError::internal(format!("解密已存凭据失败：{e}")))?;
        let password = String::from_utf8(plain)
            .map_err(|e| AppError::internal(format!("已存凭据编码异常：{e}")))?;
        (row.scope, row.username, password)
    } else {
        let scope = req.scope.trim().to_string();
        let username = req.username.trim().to_string();
        if scope.is_empty() || username.is_empty() || req.password.is_empty() {
            return Err(AppError::bad_request("校验凭据需要完整的 scope、用户名与密码"));
        }
        (scope, username, req.password)
    };

    let (status, message) = oci::verify_credential(&scope, &username, &password).await;
    Ok(Json(VerifyRegistryResponse { status, message }))
}

/// `POST /api/registries/import-docker`
pub async fn import_docker_registries(
    State(state): State<AppState>,
) -> ApiResult<Json<ImportDockerRegistriesResponse>> {
    let creds = oci::read_docker_config_credentials()
        .map_err(|e| AppError::bad_request(format!("读取 Docker Config 失败：{e}")))?;

    let mut imported = 0u64;
    for cred in creds {
        let scope = cred.scope.trim();
        let username = cred.username.trim();
        if scope.is_empty() || username.is_empty() || cred.password.is_empty() {
            continue;
        }
        let (ciphertext, nonce) = state
            .crypto
            .encrypt(cred.password.as_bytes(), scope.as_bytes())
            .map_err(|e| AppError::internal(format!("加密导入凭据失败：{e}")))?;
        state
            .db
            .upsert_registry(scope, username, &ciphertext, &nonce)
            .await?;
        imported += 1;
    }

    Ok(Json(ImportDockerRegistriesResponse { imported }))
}

/// `DELETE /api/registries/{id}`
pub async fn delete_registry(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    let deleted = state.db.delete_registry(id).await?;
    if !deleted {
        return Err(AppError::not_found(format!("仓库凭据 #{id} 不存在")));
    }
    Ok(StatusCode::NO_CONTENT)
}
