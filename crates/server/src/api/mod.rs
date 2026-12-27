//! Axum router composition covering all REST endpoints, WebSocket endpoints,
//! single-owner auth middleware, compression/body limits, and SPA asset fallback.

pub mod auth;
pub mod containers;
pub mod error;
pub mod hosts;
pub mod jobs;
pub mod registries;
pub mod settings;
pub mod ws;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::middleware;
use axum::routing::{delete, get, patch, post, put};
use tower_http::compression::CompressionLayer;
use tower_http::trace::TraceLayer;

use crate::auth::require_auth;
use crate::state::AppState;
use crate::static_assets::serve_static_or_spa;

const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

/// Build the full Axum application router for `refit server`.
pub fn build_router(state: AppState) -> Router {
    let public_api = Router::new()
        .route("/api/health", get(auth::health))
        .route("/api/auth/me", get(auth::auth_me))
        .route("/api/auth/login", post(auth::login))
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/agent/ws", get(ws::agent_ws));

    let protected_api = Router::new()
        .route("/api/auth/password", put(auth::change_password))
        .route("/api/overview", get(hosts::overview))
        .route("/api/hosts", get(hosts::list_hosts).post(hosts::create_host))
        .route(
            "/api/hosts/{id}",
            patch(hosts::rename_host).delete(hosts::delete_host),
        )
        .route("/api/hosts/{id}/self-update", post(hosts::self_update_host))
        .route("/api/containers", get(containers::list_containers))
        .route("/api/containers/detect", post(containers::detect_containers))
        .route(
            "/api/hosts/{host_id}/containers/{name}/policy",
            put(containers::set_container_policy),
        )
        .route(
            "/api/hosts/{host_id}/containers/{name}/update",
            post(containers::update_container),
        )
        .route(
            "/api/hosts/{host_id}/stacks/{project}/update",
            post(containers::update_stack),
        )
        .route("/api/jobs", get(jobs::list_jobs))
        .route("/api/jobs/{id}", get(jobs::get_job))
        .route(
            "/api/registries",
            get(registries::list_registries).put(registries::upsert_registry),
        )
        .route("/api/registries/verify", post(registries::verify_registry))
        .route(
            "/api/registries/import-docker",
            post(registries::import_docker_registries),
        )
        .route("/api/registries/{id}", delete(registries::delete_registry))
        .route(
            "/api/settings",
            get(settings::get_settings).put(settings::save_settings),
        )
        .route(
            "/api/settings/notifications/test",
            post(settings::test_notifications),
        )
        .route("/api/ws", get(ws::ui_ws))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_auth));

    Router::new()
        .merge(public_api)
        .merge(protected_api)
        .fallback(serve_static_or_spa)
        .with_state(state)
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(CompressionLayer::new())
        .layer(TraceLayer::new_for_http())
}
