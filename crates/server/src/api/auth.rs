//! Health probe and single-owner authentication endpoints.

use std::convert::Infallible;
use std::net::SocketAddr;

use axum::Json;
use axum::extract::{ConnectInfo, FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::IntoResponse;
use refit_protocol::{AuthMeResponse, AuthMode, ChangePasswordRequest, LoginRequest};
use serde_json::json;

use crate::api::error::{ApiResult, AppError};
use crate::auth::extract_client_ip;
use crate::state::AppState;

/// Optional peer socket address extractor that gracefully returns `None` when
/// invoked via in-memory tests (`tower::ServiceExt::oneshot`).
pub struct OptionalPeerIp(pub Option<String>);

impl<S> FromRequestParts<S> for OptionalPeerIp
where
    S: Send + Sync,
{
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let ip = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ci| ci.0.ip().to_string());
        Ok(Self(ip))
    }
}

/// `GET /api/health`
pub async fn health() -> impl IntoResponse {
    (StatusCode::OK, Json(json!({ "status": "ok" })))
}

/// `GET /api/auth/me`
pub async fn auth_me(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Json<AuthMeResponse> {
    let authenticated = state.auth.is_authenticated(&headers).await;
    Json(AuthMeResponse {
        authenticated,
        auth_mode: state.auth.auth_mode(),
    })
}

/// `POST /api/auth/login`
pub async fn login(
    State(state): State<AppState>,
    OptionalPeerIp(peer_ip): OptionalPeerIp,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> ApiResult<impl IntoResponse> {
    if state.auth.auth_mode() == AuthMode::ForwardAuth {
        let authenticated = state.auth.is_authenticated(&headers).await;
        if authenticated {
            return Ok((
                StatusCode::OK,
                HeaderMap::new(),
                Json(AuthMeResponse {
                    authenticated: true,
                    auth_mode: AuthMode::ForwardAuth,
                }),
            ));
        }
        return Err(AppError::unauthorized(
            "当前启用反代 ForwardAuth 鉴权，请通过受信任反向代理访问",
        ));
    }

    let client_ip = extract_client_ip(&headers, peer_ip, state.auth.trust_proxy_headers());
    if state.auth.rate_limiter().is_limited(&client_ip).await {
        return Err(AppError::too_many_requests(
            "登录失败次数过多，请 1 分钟后再试",
        ));
    }

    let valid = state
        .auth
        .verify_password(&req.password)
        .await
        .map_err(|e| AppError::internal(e.to_string()))?;

    if !valid {
        state.auth.rate_limiter().record_failure(&client_ip).await;
        return Err(AppError::unauthorized("口令不正确"));
    }

    state.auth.rate_limiter().clear(&client_ip).await;
    let token = state
        .auth
        .create_session()
        .await
        .map_err(|e| AppError::internal(e.to_string()))?;

    let mut resp_headers = HeaderMap::new();
    let cookie_val = HeaderValue::from_str(&state.auth.build_session_cookie_header(&token))
        .map_err(|e| AppError::internal(e.to_string()))?;
    resp_headers.insert(header::SET_COOKIE, cookie_val);

    Ok((
        StatusCode::OK,
        resp_headers,
        Json(AuthMeResponse {
            authenticated: true,
            auth_mode: state.auth.auth_mode(),
        }),
    ))
}

/// `POST /api/auth/logout`
pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<impl IntoResponse> {
    state.auth.revoke_from_headers(&headers).await;
    let mut resp_headers = HeaderMap::new();
    let cookie_val = HeaderValue::from_str(&state.auth.build_clear_cookie_header())
        .map_err(|e| AppError::internal(e.to_string()))?;
    resp_headers.insert(header::SET_COOKIE, cookie_val);
    Ok((StatusCode::NO_CONTENT, resp_headers))
}

/// `PUT /api/auth/password`
pub async fn change_password(
    State(state): State<AppState>,
    Json(req): Json<ChangePasswordRequest>,
) -> ApiResult<impl IntoResponse> {
    let new_token = state
        .auth
        .change_password(&req.current_password, &req.new_password)
        .await?;

    let mut resp_headers = HeaderMap::new();
    let cookie_val = HeaderValue::from_str(&state.auth.build_session_cookie_header(&new_token))
        .map_err(|e| AppError::internal(e.to_string()))?;
    resp_headers.insert(header::SET_COOKIE, cookie_val);
    Ok((StatusCode::NO_CONTENT, resp_headers))
}
