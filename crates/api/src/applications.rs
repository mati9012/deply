use std::{
    collections::HashMap, error::Error, net::SocketAddr, num::NonZeroU16, sync::Arc, time::Duration,
};

use axum::{
    Extension, Json,
    extract::{ConnectInfo, State},
    http::StatusCode,
};
use deply_core::{
    ApplicationId, ApplicationSource, BranchName, ComposePath, DomainName, HealthPath,
    InvalidValue, ProjectId, RepositoryName, ResourceLimits, ServiceAddresses, ServiceName, Slug,
    Version,
};
use deply_database::{
    ApplicationRecord, ApplicationSettings, DeploymentRecord, NewApplication, SessionRecord,
};
use deply_deployment::ApplicationAction;
use deply_monitoring::{ApplicationStatus, Sample, ServiceStatus};
use futures_util::future::try_join_all;
use serde::{Deserialize, Serialize};
use tokio::time::timeout;

use crate::{
    ApiState,
    error::ApiError,
    extract::{JsonBody, PathId},
    guard::require_control,
};

const CONTROL_WAIT: Duration = Duration::from_secs(15);
const DEFAULT_MEMORY_MB: i32 = 1024;
const DEFAULT_CPU_MILLIS: i32 = 1000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApplicationRequest {
    name: Slug,
    #[serde(default = "public_by_default")]
    is_public: bool,
    repository: RepositoryName,
    branch: BranchName,
    port: NonZeroU16,
    health_path: HealthPath,
    memory_mb: Option<i32>,
    cpu_millis: Option<i32>,
    #[serde(default)]
    source: ApplicationSource,
    compose_file: Option<ComposePath>,
    main_service: Option<ServiceName>,
    #[serde(default)]
    addresses: ServiceAddresses,
}

const fn public_by_default() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisibilityRequest {
    is_public: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeployOnPushRequest {
    is_enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsRequest {
    repository: RepositoryName,
    branch: BranchName,
    port: NonZeroU16,
    health_path: HealthPath,
    memory_mb: i32,
    cpu_millis: i32,
    #[serde(default)]
    source: ApplicationSource,
    compose_file: Option<ComposePath>,
    main_service: Option<ServiceName>,
    #[serde(default)]
    addresses: ServiceAddresses,
}

impl TryFrom<SettingsRequest> for ApplicationSettings {
    type Error = InvalidValue;

    fn try_from(request: SettingsRequest) -> Result<Self, Self::Error> {
        Ok(Self {
            repository: request.repository,
            branch: request.branch,
            port: request.port.get(),
            health_path: request.health_path,
            limits: ResourceLimits::new(request.memory_mb, request.cpu_millis)?,
            source: request.source,
            compose_file: request.compose_file,
            main_service: request.main_service,
            addresses: request.addresses,
        })
    }
}

#[derive(Serialize)]
struct ServiceLink {
    service: ServiceName,
    hostname: String,
    url: String,
}

#[derive(Serialize)]
pub struct ApplicationResponse {
    hostname: String,
    url: String,
    links: Vec<ServiceLink>,
    #[serde(flatten)]
    application: ApplicationRecord,
}

impl ApplicationResponse {
    fn new(application: ApplicationRecord, state: &ApiState) -> Self {
        let link = |domain: Option<&DomainName>, local: String| {
            if let Some(domain) = domain {
                (domain.to_string(), format!("https://{domain}"))
            } else {
                let url = format!("http://{local}:{}", state.proxy_port);
                (local, url)
            }
        };
        let (hostname, url) = link(application.domain.as_ref(), application.hostname());
        let links = application
            .addresses
            .iter()
            .map(|address| {
                let domain = application.service_domains.get(address.service.as_str());
                let (hostname, url) = link(domain, application.service_hostname(&address.service));
                ServiceLink {
                    service: address.service.clone(),
                    hostname,
                    url,
                }
            })
            .collect();
        Self {
            hostname,
            url,
            links,
            application,
        }
    }
}

#[derive(Serialize)]
pub struct ApplicationSummary {
    #[serde(flatten)]
    application: ApplicationResponse,
    status: ApplicationStatus,
    usage: Option<Sample>,
    live_version: Option<Version>,
    latest_deployment: Option<DeploymentRecord>,
}

pub async fn list(
    State(state): State<ApiState>,
    PathId(project_id): PathId<ProjectId>,
) -> Result<Json<Vec<ApplicationResponse>>, ApiError> {
    let applications = state.database.list_applications(project_id).await?;
    Ok(Json(
        applications
            .into_iter()
            .map(|application| ApplicationResponse::new(application, &state))
            .collect(),
    ))
}

pub async fn summarize(
    State(state): State<ApiState>,
) -> Result<Json<Vec<ApplicationSummary>>, ApiError> {
    let mut latest: HashMap<ApplicationId, DeploymentRecord> = state
        .database
        .list_latest_deployments()
        .await?
        .into_iter()
        .map(|deployment| (deployment.application_id, deployment))
        .collect();
    let mut live_versions: HashMap<ApplicationId, Version> = state
        .database
        .list_live_versions()
        .await?
        .into_iter()
        .collect();
    let applications = state.database.list_all_applications().await?;
    let statuses = try_join_all(
        applications
            .iter()
            .map(|application| state.monitor.status(application)),
    )
    .await?;
    Ok(Json(
        applications
            .into_iter()
            .zip(statuses)
            .map(|(application, status)| ApplicationSummary {
                status,
                usage: state.monitor.samples(application.id.0).pop(),
                latest_deployment: latest.remove(&application.id),
                live_version: live_versions.remove(&application.id),
                application: ApplicationResponse::new(application, &state),
            })
            .collect(),
    ))
}

pub async fn create(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(project_id): PathId<ProjectId>,
    JsonBody(request): JsonBody<ApplicationRequest>,
) -> Result<(StatusCode, Json<ApplicationResponse>), ApiError> {
    let application = NewApplication {
        project_id,
        is_public: request.is_public,
        name: request.name,
        settings: SettingsRequest {
            repository: request.repository,
            branch: request.branch,
            port: request.port,
            health_path: request.health_path,
            memory_mb: request.memory_mb.unwrap_or(DEFAULT_MEMORY_MB),
            cpu_millis: request.cpu_millis.unwrap_or(DEFAULT_CPU_MILLIS),
            source: request.source,
            compose_file: request.compose_file,
            main_service: request.main_service,
            addresses: request.addresses,
        }
        .try_into()?,
    };
    let created = state
        .database
        .create_application(&application, session.user_id, address.ip())
        .await?;
    state.engine.apply_addresses().await?;
    Ok((
        StatusCode::CREATED,
        Json(ApplicationResponse::new(created, &state)),
    ))
}

pub async fn find(
    State(state): State<ApiState>,
    PathId(id): PathId<ApplicationId>,
) -> Result<Json<ApplicationResponse>, ApiError> {
    let application = state.database.find_application(id).await?;
    Ok(Json(ApplicationResponse::new(application, &state)))
}

pub async fn update(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(id): PathId<ApplicationId>,
    JsonBody(request): JsonBody<SettingsRequest>,
) -> Result<Json<ApplicationResponse>, ApiError> {
    require_control(&state, &session, id).await?;
    let updated = state
        .database
        .update_application(id, &request.try_into()?, session.user_id, address.ip())
        .await?;
    state.engine.apply_addresses().await?;
    Ok(Json(ApplicationResponse::new(updated, &state)))
}

pub async fn set_visibility(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(id): PathId<ApplicationId>,
    JsonBody(request): JsonBody<VisibilityRequest>,
) -> Result<StatusCode, ApiError> {
    if request.is_public && state.database.find_server_domain().await?.is_none() {
        return Err(ApiError::ServerDomainMissing);
    }
    state
        .engine
        .set_visibility(id, request.is_public, session.user_id, address.ip())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn set_deploy_on_push(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(id): PathId<ApplicationId>,
    JsonBody(request): JsonBody<DeployOnPushRequest>,
) -> Result<StatusCode, ApiError> {
    state
        .database
        .set_deploy_on_push(id, request.is_enabled, session.user_id, address.ip())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn status(
    State(state): State<ApiState>,
    PathId(id): PathId<ApplicationId>,
) -> Result<Json<ApplicationStatus>, ApiError> {
    let application = state.database.find_application(id).await?;
    Ok(Json(state.monitor.status(&application).await?))
}

pub async fn services(
    State(state): State<ApiState>,
    PathId(id): PathId<ApplicationId>,
) -> Result<Json<Vec<ServiceStatus>>, ApiError> {
    let application = state.database.find_application(id).await?;
    Ok(Json(state.monitor.services(&application).await?))
}

pub async fn metrics(
    State(state): State<ApiState>,
    PathId(id): PathId<ApplicationId>,
) -> Result<Json<Vec<Sample>>, ApiError> {
    state.database.find_application(id).await?;
    Ok(Json(state.monitor.samples(id.0)))
}

pub async fn start(
    state: State<ApiState>,
    address: ConnectInfo<SocketAddr>,
    session: Extension<SessionRecord>,
    id: PathId<ApplicationId>,
) -> Result<StatusCode, ApiError> {
    control(state, address, session, id, ApplicationAction::Start).await
}

pub async fn stop(
    state: State<ApiState>,
    address: ConnectInfo<SocketAddr>,
    session: Extension<SessionRecord>,
    id: PathId<ApplicationId>,
) -> Result<StatusCode, ApiError> {
    control(state, address, session, id, ApplicationAction::Stop).await
}

pub async fn restart(
    state: State<ApiState>,
    address: ConnectInfo<SocketAddr>,
    session: Extension<SessionRecord>,
    id: PathId<ApplicationId>,
) -> Result<StatusCode, ApiError> {
    control(state, address, session, id, ApplicationAction::Restart).await
}

async fn control(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(id): PathId<ApplicationId>,
    action: ApplicationAction,
) -> Result<StatusCode, ApiError> {
    let engine = Arc::clone(&state.engine);
    finish_in_background(async move {
        engine
            .control(id, action, session.user_id, address.ip())
            .await
    })
    .await
}

pub async fn remove(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(id): PathId<ApplicationId>,
) -> Result<StatusCode, ApiError> {
    let engine = Arc::clone(&state.engine);
    finish_in_background(async move {
        engine
            .delete_application(id, session.user_id, address.ip())
            .await
    })
    .await
}

pub async fn finish_in_background<E>(
    work: impl Future<Output = Result<(), E>> + Send + 'static,
) -> Result<StatusCode, ApiError>
where
    E: Error + Into<ApiError> + Send + 'static,
{
    let task = tokio::spawn(async move {
        let result = work.await;
        if let Err(error) = &result {
            tracing::warn!(%error, "the requested change was not finished");
        }
        result
    });
    match timeout(CONTROL_WAIT, task).await {
        Ok(finished) => {
            finished
                .map_err(|_| ApiError::Internal)?
                .map_err(Into::into)?;
            Ok(StatusCode::NO_CONTENT)
        }
        Err(_) => Ok(StatusCode::ACCEPTED),
    }
}
