use std::{net::SocketAddr, sync::Arc};

use axum::{
    Extension, Json,
    extract::{ConnectInfo, State},
    http::StatusCode,
};
use deply_core::{ApplicationId, BackupId, DatabaseId, ProjectId, Slug};
use deply_database::{BackupRecord, DatabaseRecord, SessionRecord};
use deply_deployment::DatabaseState;
use deply_monitoring::Sample;
use serde::{Deserialize, Serialize};

use crate::{
    ApiState,
    applications::finish_in_background,
    error::ApiError,
    extract::{JsonBody, PathId},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatabaseRequest {
    name: Slug,
}

#[derive(Serialize)]
pub struct DatabaseSummary {
    #[serde(flatten)]
    database: DatabaseRecord,
    state: DatabaseState,
    usage: Option<Sample>,
}

#[derive(Serialize)]
pub struct DatabaseDetails {
    #[serde(flatten)]
    summary: DatabaseSummary,
    size_bytes: Option<u64>,
    free_bytes: u64,
    applications: Vec<Connection>,
    backups: Vec<BackupRecord>,
}

#[derive(Serialize)]
pub struct Connection {
    id: ApplicationId,
    name: Slug,
    is_connected: bool,
}

async fn summarize(
    state: &ApiState,
    database: DatabaseRecord,
) -> Result<DatabaseSummary, ApiError> {
    Ok(DatabaseSummary {
        state: state.engine.database_state(&database).await?,
        usage: state.monitor.samples(database.id.0).pop(),
        database,
    })
}

pub async fn list(State(state): State<ApiState>) -> Result<Json<Vec<DatabaseSummary>>, ApiError> {
    let mut summaries = Vec::new();
    for database in state.database.list_databases().await? {
        summaries.push(summarize(&state, database).await?);
    }
    Ok(Json(summaries))
}

pub async fn create(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(project_id): PathId<ProjectId>,
    JsonBody(request): JsonBody<DatabaseRequest>,
) -> Result<(StatusCode, Json<DatabaseSummary>), ApiError> {
    let database = state
        .engine
        .create_database(project_id, &request.name, session.user_id, address.ip())
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(summarize(&state, database).await?),
    ))
}

pub async fn find(
    State(state): State<ApiState>,
    PathId(id): PathId<DatabaseId>,
) -> Result<Json<DatabaseDetails>, ApiError> {
    let database = state.database.find_database(id).await?;
    let applications = state
        .database
        .list_applications(database.project_id)
        .await?
        .into_iter()
        .map(|application| Connection {
            id: application.id,
            is_connected: application.database_id == Some(id),
            name: application.name,
        })
        .collect();
    let summary = summarize(&state, database).await?;
    let size_bytes = if summary.state == DatabaseState::Running {
        state.engine.database_size(id).await
    } else {
        None
    };
    let server = state.monitor.server();
    Ok(Json(DatabaseDetails {
        summary,
        size_bytes,
        free_bytes: server
            .disk_total_bytes
            .saturating_sub(server.disk_used_bytes),
        applications,
        backups: state.database.list_backups(id).await?,
    }))
}

pub async fn remove(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(id): PathId<DatabaseId>,
) -> Result<StatusCode, ApiError> {
    let engine = Arc::clone(&state.engine);
    finish_in_background(async move {
        engine
            .delete_database(id, session.user_id, address.ip())
            .await
    })
    .await
}

pub async fn connect(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId((id, application_id)): PathId<(DatabaseId, ApplicationId)>,
) -> Result<StatusCode, ApiError> {
    state
        .engine
        .connect_database(id, application_id, session.user_id, address.ip())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn disconnect(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId((id, application_id)): PathId<(DatabaseId, ApplicationId)>,
) -> Result<StatusCode, ApiError> {
    state
        .engine
        .disconnect_database(id, application_id, session.user_id, address.ip())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn back_up(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(id): PathId<DatabaseId>,
) -> Result<StatusCode, ApiError> {
    state
        .engine
        .request_backup(id, session.user_id, address.ip())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn restore(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId((id, backup_id)): PathId<(DatabaseId, BackupId)>,
) -> Result<StatusCode, ApiError> {
    state
        .engine
        .request_backup_restore(id, backup_id, session.user_id, address.ip())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
