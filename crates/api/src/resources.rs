use std::net::SocketAddr;

use axum::{
    Extension, Json,
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode},
};
use deply_core::{
    ApplicationId, BranchName, DeploymentId, HealthPath, ProjectId, RepositoryName, ResourceLimits,
    Slug,
};
use deply_database::{
    ApplicationRecord, DeploymentLogRecord, DeploymentRecord, NewApplication, NewDeployment,
    ProjectRecord, RequestedDeployment, SessionRecord,
};
use serde::{Deserialize, Serialize};

use crate::{
    ApiState,
    error::ApiError,
    extract::{JsonBody, PathId, QueryParameters},
};

const IDEMPOTENCY_HEADER: &str = "idempotency-key";
const MAX_IDEMPOTENCY_KEY_LENGTH: usize = 200;
const DEFAULT_MEMORY_MB: i32 = 1024;
const DEFAULT_CPU_MILLIS: i32 = 1000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectRequest {
    name: Slug,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplicationRequest {
    name: Slug,
    repository: RepositoryName,
    branch: BranchName,
    port: std::num::NonZeroU16,
    health_path: HealthPath,
    memory_mb: Option<i32>,
    cpu_millis: Option<i32>,
}

#[derive(Serialize)]
pub struct ApplicationResponse {
    hostname: String,
    #[serde(flatten)]
    application: ApplicationRecord,
}

impl From<ApplicationRecord> for ApplicationResponse {
    fn from(application: ApplicationRecord) -> Self {
        Self {
            hostname: application.hostname(),
            application,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogPosition {
    #[serde(default)]
    after: i64,
}

pub async fn list_projects(
    State(state): State<ApiState>,
) -> Result<Json<Vec<ProjectRecord>>, ApiError> {
    Ok(Json(state.database.list_projects().await?))
}

pub async fn create_project(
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

pub async fn list_applications(
    State(state): State<ApiState>,
    PathId(project_id): PathId<ProjectId>,
) -> Result<Json<Vec<ApplicationResponse>>, ApiError> {
    let applications = state.database.list_applications(project_id).await?;
    Ok(Json(applications.into_iter().map(Into::into).collect()))
}

pub async fn create_application(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(project_id): PathId<ProjectId>,
    JsonBody(request): JsonBody<ApplicationRequest>,
) -> Result<(StatusCode, Json<ApplicationResponse>), ApiError> {
    let application = NewApplication {
        project_id,
        name: request.name,
        repository: request.repository,
        branch: request.branch,
        port: request.port.get(),
        health_path: request.health_path,
        limits: ResourceLimits::new(
            request.memory_mb.unwrap_or(DEFAULT_MEMORY_MB),
            request.cpu_millis.unwrap_or(DEFAULT_CPU_MILLIS),
        )?,
    };
    let created = state
        .database
        .create_application(&application, session.user_id, address.ip())
        .await?;
    Ok((StatusCode::CREATED, Json(created.into())))
}

pub async fn find_application(
    State(state): State<ApiState>,
    PathId(id): PathId<ApplicationId>,
) -> Result<Json<ApplicationResponse>, ApiError> {
    Ok(Json(state.database.find_application(id).await?.into()))
}

pub async fn deploy(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(application_id): PathId<ApplicationId>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<DeploymentRecord>), ApiError> {
    let requested = state
        .database
        .request_deployment(NewDeployment {
            application_id,
            idempotency_key: idempotency_key(&headers)?,
            user_id: session.user_id,
            ip: address.ip(),
        })
        .await?;
    Ok(match requested {
        RequestedDeployment::Created(deployment) => (StatusCode::ACCEPTED, Json(deployment)),
        RequestedDeployment::Repeated(deployment) => (StatusCode::OK, Json(deployment)),
    })
}

pub async fn list_deployments(
    State(state): State<ApiState>,
    PathId(application_id): PathId<ApplicationId>,
) -> Result<Json<Vec<DeploymentRecord>>, ApiError> {
    Ok(Json(state.database.list_deployments(application_id).await?))
}

pub async fn find_deployment(
    State(state): State<ApiState>,
    PathId(id): PathId<DeploymentId>,
) -> Result<Json<DeploymentRecord>, ApiError> {
    Ok(Json(state.database.find_deployment(id).await?))
}

pub async fn list_logs(
    State(state): State<ApiState>,
    PathId(id): PathId<DeploymentId>,
    QueryParameters(position): QueryParameters<LogPosition>,
) -> Result<Json<Vec<DeploymentLogRecord>>, ApiError> {
    Ok(Json(state.database.list_logs(id, position.after).await?))
}

fn idempotency_key(headers: &HeaderMap) -> Result<Option<&str>, ApiError> {
    let Some(value) = headers.get(IDEMPOTENCY_HEADER) else {
        return Ok(None);
    };
    value
        .to_str()
        .ok()
        .filter(|key| (1..=MAX_IDEMPOTENCY_KEY_LENGTH).contains(&key.len()))
        .map(Some)
        .ok_or_else(|| {
            ApiError::InvalidRequest(
                "Idempotency-Key must contain 1 to 200 visible ASCII characters.".to_owned(),
            )
        })
}
