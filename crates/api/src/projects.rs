use std::net::SocketAddr;

use axum::{
    Extension, Json,
    extract::{ConnectInfo, State},
    http::StatusCode,
};
use deply_core::Slug;
use deply_database::{ProjectRecord, SessionRecord};
use serde::Deserialize;

use crate::{ApiState, error::ApiError, extract::JsonBody};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectRequest {
    name: Slug,
}

pub async fn list(State(state): State<ApiState>) -> Result<Json<Vec<ProjectRecord>>, ApiError> {
    Ok(Json(state.database.list_projects().await?))
}

pub async fn create(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    JsonBody(request): JsonBody<ProjectRequest>,
) -> Result<(StatusCode, Json<ProjectRecord>), ApiError> {
    let project = state
        .database
        .create_project(&request.name, session.user_id, address.ip())
        .await?;
    Ok((StatusCode::CREATED, Json(project)))
}
