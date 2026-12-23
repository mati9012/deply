use std::{sync::Arc, time::Duration};

use axum::{
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::HeaderMap,
    response::Response,
};
use deply_auth::hash_token;
use deply_core::ApplicationId;
use futures_util::{Stream, StreamExt, stream};
use serde::Serialize;
use tokio::{sync::mpsc, time::interval};

use crate::{ApiState, cookie, error::ApiError, extract::PathId, guard};

const SESSION_CHECK_INTERVAL: Duration = Duration::from_secs(15);
const MAX_INCOMING_BYTES: usize = 1024;
const LOG_BATCH: usize = 500;

pub async fn connect(
    State(state): State<ApiState>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let events = stream::unfold(state.events.subscribe(), |mut events| async {
        let event = events.recv().await.ok()?;
        Some((event, events))
    });
    open(state, &headers, upgrade, events).await
}

pub async fn application_logs(
    State(state): State<ApiState>,
    PathId(id): PathId<ApplicationId>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    state.database.find_application(id).await?;
    let (sender, receiver) = mpsc::channel(LOG_BATCH);
    let batches = stream::unfold(receiver, |mut receiver| async {
        let mut batch = Vec::new();
        let received = receiver.recv_many(&mut batch, LOG_BATCH).await;
        (received > 0).then_some((batch, receiver))
    });
    let engine = Arc::clone(&state.engine);
    let response = open(state, &headers, upgrade, batches).await?;
    tokio::spawn(async move {
        if let Err(error) = engine.stream_logs(id, sender).await {
            tracing::error!(application = %id, ?error, "could not stream application logs");
        }
    });
    Ok(response)
}

async fn open<T: Serialize + Send + 'static>(
    state: ApiState,
    headers: &HeaderMap,
    upgrade: WebSocketUpgrade,
    messages: impl Stream<Item = T> + Send + 'static,
) -> Result<Response, ApiError> {
    if !guard::is_from_panel(headers, &state).await? {
        return Err(ApiError::ForeignRequest);
    }
    let token_hash = cookie::session_token(headers)
        .map(hash_token)
        .ok_or(ApiError::Unauthenticated)?;
    Ok(upgrade
        .max_message_size(MAX_INCOMING_BYTES)
        .max_frame_size(MAX_INCOMING_BYTES)
        .on_upgrade(move |socket| forward(socket, messages, state, token_hash)))
}

async fn forward<T: Serialize>(
    mut socket: WebSocket,
    messages: impl Stream<Item = T> + Send,
    state: ApiState,
    token_hash: String,
) {
    let mut messages = std::pin::pin!(messages);
    let mut session_checks = interval(SESSION_CHECK_INTERVAL);
    loop {
        let message = tokio::select! {
            message = messages.next() => {
                let Some(Ok(text)) = message.map(|message| serde_json::to_string(&message)) else {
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
