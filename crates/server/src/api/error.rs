//! Unified REST API error mapping producing `ApiError { code, message }`.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use refit_protocol::ApiError;
use tracing::error;

use crate::auth::AuthCheckError;
use crate::db::DbError;
use crate::orchestrator::OrchestratorError;

#[derive(Debug)]
pub struct AppError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl AppError {
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            code: "bad_request",
            message: message.into(),
        }
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            code: "unauthorized",
            message: message.into(),
        }
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            code: "forbidden",
            message: message.into(),
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            code: "not_found",
            message: message.into(),
        }
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            code: "conflict",
            message: message.into(),
        }
    }

    pub fn too_many_requests(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::TOO_MANY_REQUESTS,
            code: "rate_limited",
            message: message.into(),
        }
    }

    pub fn service_unavailable(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code: "service_unavailable",
            message: message.into(),
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        let msg = message.into();
        error!(error = %msg, "internal server error");
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "internal_error",
            message: msg,
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ApiError {
                code: self.code.to_string(),
                message: self.message,
            }),
        )
            .into_response()
    }
}

impl From<DbError> for AppError {
    fn from(err: DbError) -> Self {
        match err {
            DbError::NotFound(m) => Self::not_found(m),
            DbError::Conflict(m) => Self::conflict(m),
            DbError::Forbidden(m) => Self::forbidden(m),
            DbError::Other(e) => Self::internal(e.to_string()),
        }
    }
}

impl From<OrchestratorError> for AppError {
    fn from(err: OrchestratorError) -> Self {
        match err {
            OrchestratorError::NotFound(m) => Self::not_found(m),
            OrchestratorError::Conflict(m) => Self::conflict(m),
            OrchestratorError::BadRequest(m) => Self::bad_request(m),
            OrchestratorError::ServiceUnavailable(m) => Self::service_unavailable(m),
            OrchestratorError::Internal(e) => Self::internal(e.to_string()),
        }
    }
}

impl From<AuthCheckError> for AppError {
    fn from(err: AuthCheckError) -> Self {
        match err {
            AuthCheckError::InvalidPassword => Self::unauthorized("当前口令不正确"),
            AuthCheckError::WeakPassword(m) => Self::bad_request(m),
            AuthCheckError::UnsupportedInForwardAuth => {
                Self::bad_request("当前处于反代 ForwardAuth 鉴权模式，不支持修改本地口令")
            }
            AuthCheckError::Internal(m) => Self::internal(m),
        }
    }
}

impl From<anyhow::Error> for AppError {
    fn from(err: anyhow::Error) -> Self {
        Self::internal(err.to_string())
    }
}

pub type ApiResult<T> = std::result::Result<T, AppError>;
