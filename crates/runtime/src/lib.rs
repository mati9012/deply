mod docker;
mod lines;
mod registries;
mod secrets;

use std::{
    collections::{BTreeMap, HashMap},
    net::IpAddr,
    path::PathBuf,
};

use async_trait::async_trait;
use deply_compose::{Build, Service};
use deply_core::{ApplicationId, CommitSha, DatabaseId, DeploymentId, Failure, ResourceLimits};
use futures_util::stream::BoxStream;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::mpsc,
};

pub use docker::DockerRuntime;
pub use registries::RegistryLogin;

const DATABASE_SERVICE: &str = "db-";
const NETWORK_NAME_DIGITS: usize = 32;

#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("the container runtime rejected a request")]
    Docker(#[from] bollard::errors::Error),
    #[error("Docker runs as root; use rootless Docker or set DEPLY_ALLOW_ROOTFUL_DOCKER=true")]
    RootfulDocker,
    #[error("command in container {container} failed: {output}")]
    CommandFailed { container: String, output: String },
}

impl From<RuntimeError> for Failure {
    fn from(error: RuntimeError) -> Self {
        tracing::error!(error = ?error, "container runtime error");
        Self::transient(
            "runtime_unavailable",
            "The container runtime did not complete the operation.",
        )
    }
}

pub const FILES_VOLUME: &str = "files";
pub const NAMED_VOLUMES: &str = "volumes/";

pub struct RuntimeConfig {
    pub instance: String,
    pub socket: PathBuf,
    pub allows_rootful_docker: bool,
    pub minimum_free_bytes: u64,
}

pub struct BuildSource {
    pub deployment_id: DeploymentId,
    pub clone_url: String,
    pub access_token: Option<String>,
    pub commit: CommitSha,
    pub secrets: Vec<String>,
    pub log: mpsc::Sender<String>,
}

pub struct RepositoryFile {
    pub path: String,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    Source,
    Data,
    Missing,
}

pub struct PlacedFile {
    pub path: String,
    pub kind: FileKind,
    pub checksum: String,
}

pub struct StackService {
    pub deployment_id: DeploymentId,
    pub application_id: ApplicationId,
    pub service: Service,
    pub is_main: bool,
    pub has_address: bool,
    pub has_data_services: bool,
    pub image_id: String,
    pub files_revision: String,
    pub containers: BTreeMap<String, String>,
    pub port: i32,
    pub secrets: Vec<String>,
    pub limits: ResourceLimits,
    pub replaces: Option<DeploymentId>,
}

impl StackService {
    #[must_use]
    pub fn is_persistent(&self) -> bool {
        !self.is_main && self.service.holds_data()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    Starting,
    Running,
    Healthy,
    Unhealthy,
    Finished,
    Crashed,
    Stopped,
}

#[derive(Clone, Debug, Serialize)]
pub struct ServiceStatus {
    pub name: String,
    pub state: ServiceState,
    pub is_main: bool,
    pub keeps_data: bool,
    pub restarts: i64,
}

pub struct ApplicationContainer {
    pub deployment_id: DeploymentId,
    pub application_id: ApplicationId,
    pub image_id: String,
    pub port: i32,
    pub environment: Vec<ContainerVariable>,
    pub limits: ResourceLimits,
}

#[derive(Clone)]
pub struct ContainerVariable {
    pub name: String,
    pub value: String,
    pub is_secret: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct ApplicationLogLine {
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    pub message: String,
}

pub type LogStream = BoxStream<'static, Result<ApplicationLogLine, RuntimeError>>;

#[derive(Default)]
pub struct ServiceContainer {
    pub name: String,
    pub image: &'static str,
    pub command: Vec<String>,
    pub environment: Vec<String>,
    pub user: Option<&'static str>,
    pub limits: Option<ResourceLimits>,
    pub volumes: HashMap<String, &'static str>,
    pub host_directory: Option<(PathBuf, &'static str)>,
    pub temporary_directories: Vec<&'static str>,
    pub capabilities: Vec<String>,
    pub ports: Vec<PublishedPort>,
}

#[must_use]
pub fn database_service(id: DatabaseId) -> String {
    format!("{DATABASE_SERVICE}{id}")
}

#[must_use]
pub fn network_name(container: &str) -> String {
    let digest = hex::encode(Sha256::digest(container));
    format!("deply-{}", &digest[..NETWORK_NAME_DIGITS])
}

pub struct PublishedPort {
    pub address: IpAddr,
    pub port: u16,
    pub container_port: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerState {
    Running,
    Exited { code: i64 },
    Missing,
}

#[derive(Clone, Debug)]
pub struct ContainerStatus {
    pub state: ContainerState,
    pub started_at: Option<String>,
    pub restarts: i64,
}

#[derive(Clone, Copy, Debug)]
pub struct ContainerUsage {
    pub cpu_nanoseconds: u64,
    pub memory_bytes: u64,
}

#[async_trait]
pub trait ContainerRuntime: Send + Sync {
    async fn prepare(&self) -> Result<(), RuntimeError>;
    async fn build(
        &self,
        source: &BuildSource,
        build: &Build,
        tag: &str,
        logins: &[RegistryLogin],
    ) -> Result<String, Failure>;
    async fn read_first_file(
        &self,
        source: &BuildSource,
        paths: &[&str],
    ) -> Result<Option<RepositoryFile>, Failure>;
    async fn place_files(
        &self,
        source: &BuildSource,
        application_id: ApplicationId,
        paths: &[String],
    ) -> Result<Vec<PlacedFile>, Failure>;
    async fn pull_image(
        &self,
        reference: &str,
        logins: &[RegistryLogin],
    ) -> Result<String, Failure>;
    async fn declared_volumes(&self, image_id: &str) -> Result<Vec<String>, RuntimeError>;
    async fn release_volumes(
        &self,
        service: &StackService,
        kept: &[String],
    ) -> Result<(), RuntimeError>;
    async fn start_service(&self, service: &StackService) -> Result<(), RuntimeError>;
    async fn repair_service(&self, service: &StackService) -> Result<(), RuntimeError>;
    async fn stack_status(&self, id: DeploymentId) -> Result<Vec<ServiceStatus>, RuntimeError>;
    async fn discard_services(&self, id: DeploymentId) -> Result<(), RuntimeError>;
    async fn remove_unused_services(
        &self,
        id: ApplicationId,
        kept: &[String],
    ) -> Result<(), RuntimeError>;
    async fn start_application(&self, container: &ApplicationContainer)
    -> Result<(), RuntimeError>;
    async fn application_status(&self, id: DeploymentId) -> Result<ContainerStatus, RuntimeError>;
    async fn application_usage(
        &self,
        id: DeploymentId,
    ) -> Result<Option<ContainerUsage>, RuntimeError>;
    async fn application_logs(
        &self,
        id: DeploymentId,
    ) -> Result<Vec<ApplicationLogLine>, RuntimeError>;
    async fn follow_application_logs(
        &self,
        id: DeploymentId,
        after: Option<OffsetDateTime>,
    ) -> Result<LogStream, RuntimeError>;
    async fn keep_application_running(&self, id: DeploymentId) -> Result<(), RuntimeError>;
    async fn stop_application(&self, id: DeploymentId) -> Result<(), RuntimeError>;
    async fn remove_build(&self, id: DeploymentId) -> Result<(), RuntimeError>;
    async fn remove_application(&self, id: DeploymentId) -> Result<(), RuntimeError>;
    async fn delete_application(
        &self,
        id: ApplicationId,
        live: Option<DeploymentId>,
    ) -> Result<(), RuntimeError>;
    async fn remove_leftovers(&self, live: &[DeploymentId]) -> Result<(), RuntimeError>;
    async fn remove_unused_images(
        &self,
        used: &[String],
        replaced: &[String],
    ) -> Result<(), RuntimeError>;
    async fn back_up_volumes(
        &self,
        id: ApplicationId,
        volumes: &[String],
        output: &mut (dyn AsyncWrite + Send + Unpin),
    ) -> Result<(), RuntimeError>;
    async fn restore_volumes(
        &self,
        id: ApplicationId,
        volumes: &[String],
        input: &mut (dyn AsyncRead + Send + Unpin),
    ) -> Result<(), RuntimeError>;
    async fn ensure_service(&self, service: &ServiceContainer) -> Result<(), RuntimeError>;
    async fn delete_service(&self, service: &str) -> Result<(), RuntimeError>;
    async fn service_status(&self, service: &str) -> Result<ContainerStatus, RuntimeError>;
    async fn service_usage(&self, service: &str) -> Result<Option<ContainerUsage>, RuntimeError>;
    async fn connect_service(
        &self,
        service: &str,
        application_id: ApplicationId,
    ) -> Result<(), RuntimeError>;
    async fn disconnect_service(
        &self,
        service: &str,
        application_id: ApplicationId,
    ) -> Result<(), RuntimeError>;
    async fn execute(
        &self,
        service: &str,
        command: &[&str],
        input: &mut (dyn AsyncRead + Send + Unpin),
        output: &mut (dyn AsyncWrite + Send + Unpin),
    ) -> Result<(), RuntimeError>;
    fn service_host(&self, service: &str) -> String;
    fn application_host(&self, id: DeploymentId) -> String;
    fn stack_host(&self, id: DeploymentId, service: &str) -> String;
    fn data_host(&self, id: ApplicationId, service: &str) -> String;
}
