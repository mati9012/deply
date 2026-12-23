use std::{
    io::{self, Read},
    net::Ipv4Addr,
    pin::pin,
};

use bollard::{
    body_full,
    errors::Error as DockerError,
    models::{ContainerCreateBody, HostConfig, Mount, MountType},
    query_parameters::{DownloadFromContainerOptionsBuilder, UploadToContainerOptionsBuilder},
};
use bytes::Bytes;
use deply_compose::FileContent;
use deply_core::{ApplicationId, DeploymentId, Failure};
use futures_util::{StreamExt, TryStreamExt};

use super::{
    DockerRuntime,
    build::{BUILDKIT_IMAGE, exported_files},
};
use crate::{BuildSource, FileKind, PlacedFile, RuntimeError};

const PLACE_FILES: &str = include_str!("place-files.sh");
const MAX_HOSTS_ARCHIVE: usize = 64 * 1024;
const INCOMING_DIRECTORY: &str = "/mnt";

impl DockerRuntime {
    pub(super) fn files_volume(&self, id: ApplicationId) -> String {
        self.resource_name(&format!("files-{id}"))
    }

    pub(super) fn files_container(&self, id: DeploymentId) -> String {
        self.resource_name(&format!("place-files-{id}"))
    }

    pub(super) async fn copy_repository_files(
        &self,
        source: &BuildSource,
        application_id: ApplicationId,
        paths: &[String],
    ) -> Result<Vec<PlacedFile>, Failure> {
        let exported = exported_files(self, source, paths).await?;
        let (files, archive) = split_export(exported).ok_or_else(files_unavailable)?;
        let container = self.files_container(source.deployment_id);
        self.remove(&container).await?;
        let placed = self
            .place_archive(&container, source, application_id, archive)
            .await;
        self.remove(&container).await?;
        placed?;
        Ok(files)
    }

    async fn place_archive(
        &self,
        container: &str,
        source: &BuildSource,
        application_id: ApplicationId,
        archive: Bytes,
    ) -> Result<(), Failure> {
        let body = ContainerCreateBody {
            image: Some(BUILDKIT_IMAGE.to_owned()),
            entrypoint: Some(["sh", "-euc", PLACE_FILES].map(str::to_owned).to_vec()),
            user: Some("0:0".to_owned()),
            labels: Some(self.deployment_labels("build", source.deployment_id)),
            host_config: Some(HostConfig {
                network_mode: Some("none".to_owned()),
                mounts: Some(vec![Mount {
                    typ: Some(MountType::VOLUME),
                    source: Some(self.files_volume(application_id)),
                    target: Some("/files".to_owned()),
                    ..Default::default()
                }]),
                cap_drop: Some(vec!["ALL".to_owned()]),
                cap_add: Some(
                    ["CHOWN", "DAC_OVERRIDE", "FOWNER"]
                        .map(str::to_owned)
                        .to_vec(),
                ),
                security_opt: Some(vec!["no-new-privileges".to_owned()]),
                ..Default::default()
            }),
            ..Default::default()
        };
        self.create(container, body).await?;
        self.upload(container, INCOMING_DIRECTORY, archive).await?;
        self.docker
            .start_container(container, None)
            .await
            .map_err(RuntimeError::from)?;
        let mut exits = pin!(self.docker.wait_container(container, None));
        match exits.next().await {
            Some(Ok(_)) => Ok(()),
            exit => {
                tracing::error!(?exit, "repository files were not placed");
                Err(files_unavailable())
            }
        }
    }

    pub(super) async fn write_contents(
        &self,
        container: &str,
        contents: &[FileContent],
    ) -> Result<(), RuntimeError> {
        if contents.is_empty() {
            return Ok(());
        }
        let archive = archive(contents).map_err(DockerError::from)?;
        self.upload(container, "/", archive).await
    }

    async fn upload(
        &self,
        container: &str,
        directory: &str,
        archive: Bytes,
    ) -> Result<(), RuntimeError> {
        let options = UploadToContainerOptionsBuilder::new()
            .path(directory)
            .build();
        Ok(self
            .docker
            .upload_to_container(container, Some(options), body_full(archive))
            .await?)
    }

    pub(super) async fn first_address(
        &self,
        container: &str,
    ) -> Result<Option<String>, RuntimeError> {
        let options = DownloadFromContainerOptionsBuilder::new()
            .path("/etc/hosts")
            .build();
        let mut chunks = pin!(
            self.docker
                .download_from_container(container, Some(options))
        );
        let mut archive = Vec::new();
        while archive.len() < MAX_HOSTS_ARCHIVE
            && let Some(chunk) = chunks.try_next().await?
        {
            archive.extend_from_slice(&chunk);
        }
        Ok(own_address(&archive))
    }
}

fn own_address(archive: &[u8]) -> Option<String> {
    let mut hosts = String::new();
    let mut archive = tar::Archive::new(archive);
    let mut file = archive.entries().ok()?.next()?.ok()?;
    file.read_to_string(&mut hosts).ok()?;
    hosts
        .lines()
        .filter_map(|line| line.split_whitespace().next()?.parse::<Ipv4Addr>().ok())
        .find(|address| !address.is_loopback())
        .map(|address| address.to_string())
}

fn archive(contents: &[FileContent]) -> io::Result<Bytes> {
    let mut archive = tar::Builder::new(Vec::new());
    for content in contents {
        let mut header = tar::Header::new_gnu();
        header.set_size(content.text.len() as u64);
        header.set_mode(content.mode);
        header.set_uid(content.user);
        header.set_gid(content.group);
        let path = content.path.trim_start_matches('/');
        archive.append_data(&mut header, path, content.text.as_bytes())?;
    }
    Ok(archive.into_inner()?.into())
}

fn split_export(exported: Vec<u8>) -> Option<(Vec<PlacedFile>, Bytes)> {
    let end = exported.windows(2).position(|pair| pair == b"\n\n")?;
    let list = str::from_utf8(&exported[..end]).ok()?;
    let files = list
        .lines()
        .map(|line| {
            let mut parts = line.splitn(3, ' ');
            let kind = match parts.next()? {
                "source" => FileKind::Source,
                "data" => FileKind::Data,
                _ => FileKind::Missing,
            };
            Some(PlacedFile {
                kind,
                checksum: parts.next()?.to_owned(),
                path: parts.next()?.strip_prefix("./")?.to_owned(),
            })
        })
        .collect::<Option<_>>()?;
    Some((files, Bytes::from(exported).slice(end + 2..)))
}

fn files_unavailable() -> Failure {
    Failure::permanent(
        "files_unavailable",
        "The files from the repository could not be prepared for the services.",
    )
}
