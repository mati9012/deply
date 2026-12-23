use std::net::SocketAddr;

use axum::{
    Extension, Json,
    body::Body,
    extract::{ConnectInfo, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use deply_core::{ApplicationId, BackupId, DatabaseId};
use deply_database::{ApplicationBackupRecord, SessionRecord};
use futures_util::stream::try_unfold;
use serde::Serialize;
use time::OffsetDateTime;
use tokio::io::AsyncReadExt;
use uuid::Uuid;

use crate::{ApiState, error::ApiError, extract::PathId};

const DOWNLOAD_BUFFER_BYTES: usize = 64 * 1024;

#[derive(Serialize)]
pub struct ApplicationBackups {
    volumes: Vec<String>,
    skipped: Vec<String>,
    is_restoring: bool,
    is_restore_failed: bool,
    backups: Vec<ApplicationBackupRecord>,
}

struct Download<'a> {
    owner: Uuid,
    id: BackupId,
    name: &'a str,
    extension: &'static str,
    created_at: OffsetDateTime,
}

pub async fn list(
    State(state): State<ApiState>,
    PathId(id): PathId<ApplicationId>,
) -> Result<Json<ApplicationBackups>, ApiError> {
    let application = state.database.find_application(id).await?;
    let volumes = if application.live_deployment_id.is_some() {
        state.engine.data_volumes(id).await?
    } else {
        Default::default()
    };
    let restore = state.database.find_application_restore(id).await?;
    let is_restore_failed = restore.as_ref().is_some_and(|restore| restore.is_failed);
    Ok(Json(ApplicationBackups {
        volumes: volumes.saved,
        skipped: volumes.skipped,
        is_restoring: restore.is_some() && !is_restore_failed,
        is_restore_failed,
        backups: state.database.list_application_backups(id).await?,
    }))
}

pub async fn create(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId(id): PathId<ApplicationId>,
) -> Result<StatusCode, ApiError> {
    state
        .engine
        .request_application_backup(id, session.user_id, address.ip())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn restore(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId((id, backup_id)): PathId<(ApplicationId, BackupId)>,
) -> Result<StatusCode, ApiError> {
    state
        .engine
        .request_application_restore(id, backup_id, session.user_id, address.ip())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn download(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId((id, backup_id)): PathId<(ApplicationId, BackupId)>,
) -> Result<Response, ApiError> {
    let application = state.database.find_application(id).await?;
    let backup = state
        .database
        .find_application_backup(id, backup_id)
        .await?;
    let download = Download {
        owner: id.0,
        id: backup_id,
        name: application.name.as_str(),
        extension: "tar",
        created_at: backup.created_at,
    };
    send(&state, download, &session, address).await
}

pub async fn download_database(
    State(state): State<ApiState>,
    ConnectInfo(address): ConnectInfo<SocketAddr>,
    Extension(session): Extension<SessionRecord>,
    PathId((id, backup_id)): PathId<(DatabaseId, BackupId)>,
) -> Result<Response, ApiError> {
    let database = state.database.find_database(id).await?;
    let backup = state.database.find_backup(id, backup_id).await?;
    let download = Download {
        owner: id.0,
        id: backup_id,
        name: database.name.as_str(),
        extension: "dump",
        created_at: backup.created_at,
    };
    send(&state, download, &session, address).await
}

async fn send(
    state: &ApiState,
    download: Download<'_>,
    session: &SessionRecord,
    address: SocketAddr,
) -> Result<Response, ApiError> {
    let (reader, size) = state
        .engine
        .download_backup(download.owner, download.id)
        .await
        .map_err(|error| {
            tracing::error!(backup = %download.id, ?error, "a backup could not be opened");
            ApiError::Internal
        })?;
    let resource = format!("{}/{}", download.owner, download.id);
    state
        .database
        .record_download(&resource, session.user_id, address.ip())
        .await?;
    let contents = try_unfold(reader, |mut reader| async move {
        let mut buffer = vec![0; DOWNLOAD_BUFFER_BYTES];
        let length = reader.read(&mut buffer).await?;
        buffer.truncate(length);
        Ok::<_, std::io::Error>((length > 0).then_some((buffer, reader)))
    });
    let name = format!(
        "{}-{}-{:02}{:02}.{}",
        download.name,
        download.created_at.date(),
        download.created_at.hour(),
        download.created_at.minute(),
        download.extension
    );
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
            (header::CONTENT_LENGTH, size.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        Body::from_stream(contents),
    )
        .into_response())
}
