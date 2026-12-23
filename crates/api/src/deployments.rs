use std::net::SocketAddr;

use axum::{
    Extension, Json,
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode},
};
use deply_core::{ApplicationId, DeploymentId};
use deply_database::{
    DeploymentLogRecord, DeploymentRecord, DeploymentStageRecord, DeploymentSummary, NewDeployment,
    RequestedDeployment, SessionRecord,
};
use deply_deployment::Event;
use serde::Deserialize;

use crate::{
    ApiState,
    error::ApiError,
    extract::{PathId, QueryParameters},
};

const IDEMPOTENCY_HEADER: &str = "idempotency-key";
const MAX_IDEMPOTENCY_KEY_LENGTH: usize = 200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogPosition {
    #[serde(default)]
    after: i64,
}

pub async fn create(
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
            restores: None,
            user_id: Some(session.user_id),
            ip: address.ip(),
        })
        .await?;
    Ok(match requested {
        RequestedDeployment::Created(deployment) => {
            announce(&state, &deployment);
            (StatusCode::ACCEPTED, Json(deployment))
        }
        RequestedDeployment::Repeated(deployment) => (StatusCode::OK, Json(deployment)),
    })
}

pub async fn list(
    State(state): State<ApiState>,
    PathId(application_id): PathId<ApplicationId>,
) -> Result<Json<Vec<DeploymentRecord>>, ApiError> {
    Ok(Json(state.database.list_deployments(application_id).await?))
}

pub async fn recent(
    State(state): State<ApiState>,
) -> Result<Json<Vec<DeploymentSummary>>, ApiError> {
    Ok(Json(state.database.list_recent_deployments().await?))
}

pub async fn find(
    State(state): State<ApiState>,
    PathId(id): PathId<DeploymentId>,
) -> Result<Json<DeploymentRecord>, ApiError> {
    Ok(Json(state.database.find_deployment(id).await?))
}

pub async fn stages(
    State(state): State<ApiState>,
    PathId(id): PathId<DeploymentId>,
) -> Result<Json<Vec<DeploymentStageRecord>>, ApiError> {
    Ok(Json(state.database.list_stages(id).await?))
}

pub async fn logs(
    State(state): State<ApiState>,
    PathId(id): PathId<DeploymentId>,
    QueryParameters(position): QueryParameters<LogPosition>,
) -> Result<Json<Vec<DeploymentLogRecord>>, ApiError> {
    Ok(Json(state.database.list_logs(id, position.after).await?))
}

pub async fn cancel(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(id): PathId<DeploymentId>,
) -> Result<(StatusCode, Json<DeploymentRecord>), ApiError> {
    let deployment = state
        .database
        .request_cancellation(id, session.user_id, address.ip())
        .await?;
    announce(&state, &deployment);
    Ok((StatusCode::ACCEPTED, Json(deployment)))
}

pub async fn restore(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(id): PathId<DeploymentId>,
) -> Result<(StatusCode, Json<DeploymentRecord>), ApiError> {
    let deployment = state
        .database
        .request_restore(id, session.user_id, address.ip())
        .await?;
    announce(&state, &deployment);
    Ok((StatusCode::ACCEPTED, Json(deployment)))
}

fn announce(state: &ApiState, deployment: &DeploymentRecord) {
    state.events.publish(Event::DeploymentChanged {
        application_id: deployment.application_id,
        deployment_id: deployment.id,
    });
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
