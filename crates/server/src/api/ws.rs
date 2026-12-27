//! WebSocket upgrade handlers for `/api/ws` (browser UI real-time events) and
//! `/api/agent/ws` (reverse-connected remote host agents).

use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{HeaderMap, header};
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use tokio::sync::broadcast::error::RecvError;
use tracing::{debug, warn};

use crate::api::error::{ApiResult, AppError};
use crate::state::AppState;

const UI_WS_PING_INTERVAL: Duration = Duration::from_secs(30);

/// `GET /api/ws` (protected by `require_auth` middleware).
pub async fn ui_ws(State(state): State<AppState>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| handle_ui_socket(socket, state))
}

async fn handle_ui_socket(socket: WebSocket, state: AppState) {
    let (mut sink, mut stream) = socket.split();
    let mut rx = state.hub.subscribe();
    let mut ping_ticker = tokio::time::interval(UI_WS_PING_INTERVAL);
    ping_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = ping_ticker.tick() => {
                if sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
            event = rx.recv() => {
                match event {
                    Ok(ev) => {
                        match serde_json::to_string(&ev) {
                            Ok(text) => {
                                if sink.send(Message::Text(text.into())).await.is_err() {
                                    break;
                                }
                            }
                            Err(err) => {
                                warn!(error = %err, "failed to serialize WsEvent");
                            }
                        }
                    }
                    Err(RecvError::Lagged(skipped)) => {
                        debug!(skipped, "UI WebSocket subscriber lagged; skipping old events");
                    }
                    Err(RecvError::Closed) => break,
                }
            }
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Ping(payload))) => {
                        if sink.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
        }
    }
}

/// `GET /api/agent/ws` — authenticates Bearer agent token BEFORE WebSocket upgrade.
pub async fn agent_ws(
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    let token = extract_bearer_token(&headers)
        .ok_or_else(|| AppError::unauthorized("缺少 Agent Bearer Token"))?;

    let host = state
        .db
        .find_agent_by_token(token)
        .await?
        .ok_or_else(|| AppError::unauthorized("无效的 Agent Token"))?;

    let hub = state.hub.clone();
    let db = state.db.clone();
    Ok(ws.on_upgrade(move |socket| hub.handle_agent_socket(socket, host, db)))
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let mut parts = raw.splitn(2, ' ');
    let scheme = parts.next()?;
    let token = parts.next()?.trim();
    if scheme.eq_ignore_ascii_case("bearer") && !token.is_empty() {
        Some(token)
    } else {
        None
    }
}
