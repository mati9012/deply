use std::net::SocketAddr;

use axum::{
    Extension, Json,
    extract::{ConnectInfo, State},
    http::StatusCode,
};
use deply_auth::Password;
use deply_core::{EmailAddress, UserId};
use deply_database::{AccountRecord, SessionRecord};
use serde::Deserialize;

use crate::{
    ApiState,
    auth::normalize_email,
    error::ApiError,
    extract::{JsonBody, PathId},
    two_factor::{require_password, require_second_factor},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountRequest {
    email: String,
    new_password: String,
    password: String,
    code: Option<String>,
}

pub async fn list(State(state): State<ApiState>) -> Result<Json<Vec<AccountRecord>>, ApiError> {
    Ok(Json(state.database.list_accounts().await?))
}

pub async fn create(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    JsonBody(request): JsonBody<AccountRequest>,
) -> Result<StatusCode, ApiError> {
    let email = EmailAddress::try_from(normalize_email(&request.email))?;
    let new_password = Password::try_from(request.new_password)
        .map_err(|error| ApiError::InvalidRequest(error.to_string()))?;
    let login = require_password(&state, &session, request.password, address.ip()).await?;
    require_second_factor(&state, &login, request.code.as_deref(), address.ip()).await?;
    let password_hash = state.hasher.hash(new_password).await?;
    state
        .database
        .create_account(&email, &password_hash, session.user_id, address.ip())
        .await?;
    Ok(StatusCode::CREATED)
}

pub async fn remove(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(id): PathId<UserId>,
) -> Result<StatusCode, ApiError> {
    state
        .database
        .remove_account(id, session.user_id, address.ip())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
