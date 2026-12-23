use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::Mutex,
    time::{Duration, Instant},
};

use axum::{
    Extension, Json,
    extract::{ConnectInfo, State},
    http::StatusCode,
};
use deply_auth::{generate_session_token, hash_token};
use deply_core::{RegistrationCode, RepositoryName, UserId};
use deply_database::{GitHubConnection, SessionRecord};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{ApiState, error::ApiError, extract::JsonBody};

const REGISTRATION_LIFETIME: Duration = Duration::from_hours(1);
const NAME_SUFFIX_LENGTH: usize = 6;

#[derive(Default)]
pub struct PendingRegistrations(Mutex<HashMap<UserId, (String, Instant)>>);

impl PendingRegistrations {
    fn begin(&self, user_id: UserId, state: &str) {
        if let Ok(mut pending) = self.0.lock() {
            pending.insert(user_id, (hash_token(state), Instant::now()));
        }
    }

    fn finish(&self, user_id: UserId, state: &str) -> bool {
        let Ok(mut pending) = self.0.lock() else {
            return false;
        };
        let is_expected = pending.get(&user_id).is_some_and(|(expected, started)| {
            *expected == hash_token(state) && started.elapsed() < REGISTRATION_LIFETIME
        });
        if is_expected {
            pending.remove(&user_id);
        }
        is_expected
    }
}

#[derive(Serialize)]
pub struct Connection {
    slug: String,
    owner: String,
    access_url: String,
    settings_url: String,
}

#[derive(Serialize)]
pub struct Registration {
    url: String,
    manifest: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionRequest {
    code: RegistrationCode,
    state: String,
}

#[derive(Serialize)]
pub struct AvailableRepository {
    name: RepositoryName,
    is_private: bool,
    default_branch: String,
}

pub async fn find(
    State(state): State<ApiState>,
    Extension(session): Extension<SessionRecord>,
) -> Result<Json<Value>, ApiError> {
    let connection = state
        .database
        .find_github_connection(session.user_id)
        .await?;
    let connection = connection.map(|connection| describe(&state, connection));
    Ok(Json(json!({ "connection": connection })))
}

pub async fn register(
    State(state): State<ApiState>,
    Extension(session): Extension<SessionRecord>,
) -> Result<Json<Registration>, ApiError> {
    let connection = state
        .database
        .find_github_connection(session.user_id)
        .await?;
    if connection.is_some() {
        return Err(ApiError::GitHubConnected);
    }
    let token = generate_session_token().map_err(|_| ApiError::Internal)?;
    let token = token.expose();
    state.github_registration.begin(session.user_id, token);
    let panel = state
        .panel_address()
        .await?
        .ok_or(ApiError::ForeignRequest)?;
    let page = format!("{}/github", panel.origin);
    let suffix = hash_token(token);
    let manifest = json!({
        "name": format!("Deply {}", &suffix[..NAME_SUFFIX_LENGTH]),
        "url": env!("CARGO_PKG_REPOSITORY"),
        "redirect_url": page,
        "setup_url": page,
        "public": false,
        "default_permissions": { "contents": "read", "metadata": "read" },
        "default_events": []
    });
    Ok(Json(Registration {
        url: format!(
            "{}/settings/apps/new?state={token}",
            state.engine.github_origin()
        ),
        manifest: manifest.to_string(),
    }))
}

pub async fn connect(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    JsonBody(request): JsonBody<ConnectionRequest>,
) -> Result<(StatusCode, Json<Connection>), ApiError> {
    if !state
        .github_registration
        .finish(session.user_id, &request.state)
    {
        return Err(ApiError::GitHubRegistrationExpired);
    }
    let connection = state
        .engine
        .connect_github(&request.code, session.user_id, address.ip())
        .await?;
    Ok((StatusCode::CREATED, Json(describe(&state, connection))))
}

pub async fn disconnect(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
) -> Result<StatusCode, ApiError> {
    state
        .database
        .remove_github_connection(session.user_id, address.ip())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn repositories(
    State(state): State<ApiState>,
    Extension(session): Extension<SessionRecord>,
) -> Result<Json<Vec<AvailableRepository>>, ApiError> {
    let repositories = state.engine.github_repositories(session.user_id).await?;
    Ok(Json(
        repositories
            .into_iter()
            .map(|repository| AvailableRepository {
                name: repository.full_name,
                is_private: repository.private,
                default_branch: repository.default_branch,
            })
            .collect(),
    ))
}

fn describe(state: &ApiState, connection: GitHubConnection) -> Connection {
    Connection {
        access_url: format!(
            "{}/apps/{}/installations/new",
            state.engine.github_origin(),
            connection.slug
        ),
        settings_url: format!(
            "{}/settings/apps/{}",
            state.engine.github_origin(),
            connection.slug
        ),
        slug: connection.slug,
        owner: connection.owner,
    }
}
