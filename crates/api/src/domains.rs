use std::net::{Ipv4Addr, SocketAddr};

use axum::{
    Extension, Json,
    extract::{ConnectInfo, State},
    http::StatusCode,
};
use deply_core::{ApplicationId, DomainId, DomainName, ServiceName};
use deply_database::{DomainRecord, SessionRecord};
use serde::{Deserialize, Serialize};

use crate::{
    ApiState,
    error::ApiError,
    extract::{JsonBody, PathId},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainRequest {
    hostname: DomainName,
    service: Option<ServiceName>,
}

#[derive(Serialize)]
pub struct DomainList {
    server_address: Option<Ipv4Addr>,
    domains: Vec<DomainRecord>,
}

pub async fn list(State(state): State<ApiState>) -> Result<Json<DomainList>, ApiError> {
    Ok(Json(DomainList {
        server_address: state.engine.public_address(),
        domains: state.database.list_domains().await?,
    }))
}

pub async fn add(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(id): PathId<ApplicationId>,
    JsonBody(request): JsonBody<DomainRequest>,
) -> Result<(StatusCode, Json<DomainRecord>), ApiError> {
    if state.engine.public_address().is_none() {
        return Err(ApiError::DomainsUnavailable);
    }
    if state.host.split(':').next() == Some(request.hostname.as_str()) {
        return Err(ApiError::AlreadyExists);
    }
    if let Some(service) = &request.service {
        let application = state.database.find_application(id).await?;
        application.addresses.require(service)?;
    }
    let domain = state
        .engine
        .add_domain(
            id,
            &request.hostname,
            request.service.as_ref(),
            session.user_id,
            address.ip(),
        )
        .await?;
    Ok((StatusCode::CREATED, Json(domain)))
}

pub async fn check(
    State(state): State<ApiState>,
    PathId(id): PathId<DomainId>,
) -> Result<Json<DomainRecord>, ApiError> {
    Ok(Json(state.engine.check_domain(id).await?))
}

pub async fn remove(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(id): PathId<DomainId>,
) -> Result<StatusCode, ApiError> {
    state
        .engine
        .remove_domain(id, session.user_id, address.ip())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
