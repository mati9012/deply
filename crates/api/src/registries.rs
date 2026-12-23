use std::net::SocketAddr;

use axum::{
    Extension, Json,
    extract::{ConnectInfo, State},
    http::StatusCode,
};
use deply_core::{RegistryHost, RegistryId};
use deply_database::{RegistryRecord, SessionRecord};
use serde::Deserialize;

use crate::{
    ApiState,
    error::ApiError,
    extract::{JsonBody, PathId},
};

const MAX_USERNAME: usize = 255;
const MAX_PASSWORD: usize = 16 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryRequest {
    host: RegistryHost,
    username: String,
    password: String,
}

pub async fn list(State(state): State<ApiState>) -> Result<Json<Vec<RegistryRecord>>, ApiError> {
    Ok(Json(state.database.list_registries().await?))
}

pub async fn save(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    JsonBody(request): JsonBody<RegistryRequest>,
) -> Result<(StatusCode, Json<RegistryRecord>), ApiError> {
    let is_username = !request.username.is_empty()
        && request.username.len() <= MAX_USERNAME
        && !request.username.contains(':')
        && !request.username.contains(char::is_control);
    let is_password = !request.password.is_empty()
        && request.password.len() <= MAX_PASSWORD
        && !request.password.contains(char::is_control);
    if !is_username || !is_password {
        return Err(ApiError::InvalidRequest(
            "Enter the user name and the password or token of the registry.".to_owned(),
        ));
    }
    let registry = state
        .engine
        .save_registry(
            &request.host,
            &request.username,
            &request.password,
            session.user_id,
            address.ip(),
        )
        .await?;
    Ok((StatusCode::CREATED, Json(registry)))
}

pub async fn remove(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(id): PathId<RegistryId>,
) -> Result<StatusCode, ApiError> {
    state
        .database
        .remove_registry(id, session.user_id, address.ip())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
