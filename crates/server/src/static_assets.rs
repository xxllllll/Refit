//! Embedded React SPA static assets served via `rust-embed` from `../../web/dist`.

use axum::Json;
use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use refit_protocol::ApiError;
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../web/dist"]
struct WebAssets;

/// Serve static files from `web/dist`, falling back to `index.html` for SPA client routes.
/// Unknown `/api/*` paths always return a structured JSON 404 error.
pub async fn serve_static_or_spa(uri: Uri) -> Response {
    let raw_path = uri.path();
    if raw_path == "/api" || raw_path.starts_with("/api/") {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiError {
                code: "not_found".to_string(),
                message: format!("接口路径不存在：{raw_path}"),
            }),
        )
            .into_response();
    }

    let trimmed = raw_path.trim_start_matches('/');
    if !trimmed.is_empty()
        && let Some(asset) = WebAssets::get(trimmed)
    {
        return build_asset_response(trimmed, asset.data.into_owned());
    }

    match WebAssets::get("index.html") {
        Some(index) => build_asset_response("index.html", index.data.into_owned()),
        None => (
            StatusCode::NOT_FOUND,
            "Refit Web UI assets not embedded (build web/dist first)",
        )
            .into_response(),
    }
}

fn build_asset_response(path: &str, bytes: Vec<u8>) -> Response {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let cache_control = if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };

    let mut resp = Response::new(Body::from(bytes));
    *resp.status_mut() = StatusCode::OK;
    if let Ok(ct) = HeaderValue::from_str(mime.as_ref()) {
        resp.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    resp
}
