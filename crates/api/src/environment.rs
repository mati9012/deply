use std::net::SocketAddr;

use axum::{
    Extension, Json,
    extract::{ConnectInfo, State},
    http::StatusCode,
};
use deply_core::{ApplicationId, Slug, VariableName, VariableValue};
use deply_database::{EnvironmentEntry, SessionRecord, StoredValue};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::{
    ApiState,
    error::ApiError,
    extract::{JsonBody, PathId},
    guard::require_control,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VariableRequest {
    value: VariableValue,
    is_secret: bool,
}

#[derive(Serialize)]
pub struct VariableResponse {
    name: VariableName,
    is_secret: bool,
    value: Option<String>,
    database_name: Option<Slug>,
    #[serde(with = "time::serde::rfc3339")]
    updated_at: OffsetDateTime,
}

impl From<EnvironmentEntry> for VariableResponse {
    fn from(entry: EnvironmentEntry) -> Self {
        Self {
            name: entry.name,
            is_secret: entry.sealed_value.is_some(),
            value: entry.value,
            database_name: entry.database_name,
            updated_at: entry.updated_at,
        }
    }
}

#[derive(Serialize)]
struct AddressVariable {
    name: String,
    value: String,
}

#[derive(Serialize)]
pub struct EnvironmentResponse {
    is_restart_needed: bool,
    variables: Vec<VariableResponse>,
    addresses: Vec<AddressVariable>,
}

pub async fn list(
    State(state): State<ApiState>,
    PathId(id): PathId<ApplicationId>,
) -> Result<Json<EnvironmentResponse>, ApiError> {
    let application = state.database.find_application(id).await?;
    let (revision, entries) = state.database.list_environment(id).await?;
    let addresses = state.engine.address_variables(id).await?;
    let live_revision = state.database.live_environment_revision(id).await?;
    Ok(Json(EnvironmentResponse {
        is_restart_needed: !application.is_stopped
            && live_revision.is_some_and(|live| live != revision),
        variables: entries.into_iter().map(Into::into).collect(),
        addresses: addresses
            .into_iter()
            .map(|(name, value)| AddressVariable { name, value })
            .collect(),
    }))
}

pub async fn set(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId((id, name)): PathId<(ApplicationId, VariableName)>,
    JsonBody(request): JsonBody<VariableRequest>,
) -> Result<StatusCode, ApiError> {
    require_control(&state, &session, id).await?;
    let sealed;
    let value = if request.is_secret {
        sealed = state
            .engine
            .seal_variable(id, &name, request.value.as_str())?;
        StoredValue::Sealed(&sealed)
    } else {
        StoredValue::Plain(request.value.as_str())
    };
    state
        .database
        .set_environment_entry(id, &name, value, session.user_id, address.ip())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId((id, name)): PathId<(ApplicationId, VariableName)>,
) -> Result<StatusCode, ApiError> {
    require_control(&state, &session, id).await?;
    state
        .database
        .remove_environment_entry(id, &name, session.user_id, address.ip())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
