use std::time::Duration;

use axum::{
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::HeaderMap,
    response::Response,
};
use deply_auth::hash_token;
use deply_deployment::Event;
use tokio::{sync::broadcast::Receiver, time::interval};

use crate::{ApiState, cookie, error::ApiError, guard};

const SESSION_CHECK_INTERVAL: Duration = Duration::from_secs(15);
const MAX_INCOMING_BYTES: usize = 1024;

pub async fn connect(
    State(state): State<ApiState>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    if !guard::is_from_panel(&headers, &state) {
        return Err(ApiError::ForeignRequest);
    }
    let token_hash = cookie::session_token(&headers)
        .map(hash_token)
        .ok_or(ApiError::Unauthenticated)?;
    let events = state.events.subscribe();
    Ok(upgrade
        .max_message_size(MAX_INCOMING_BYTES)
        .max_frame_size(MAX_INCOMING_BYTES)
        .on_upgrade(move |socket| forward(socket, events, state, token_hash)))
}

async fn forward(
    mut socket: WebSocket,
    mut events: Receiver<Event>,
    state: ApiState,
    token_hash: String,
) {
    let mut session_checks = interval(SESSION_CHECK_INTERVAL);
    loop {
        let message = tokio::select! {
            event = events.recv() => {
                let Ok(Ok(text)) = event.map(|event| serde_json::to_string(&event)) else {
                    break;
                };
                Message::text(text)
            }
            _ = session_checks.tick() => {
                if !matches!(state.database.is_session_active(&token_hash).await, Ok(true)) {
                    break;
                }
                Message::Ping(Vec::new().into())
            }
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => continue,
            },
        };
        if socket.send(message).await.is_err() {
            break;
        }
    }
}
