mod docker;
mod lines;
mod secrets;

use std::{collections::HashMap, net::IpAddr, path::PathBuf};

use async_trait::async_trait;
use deply_core::{ApplicationId, CommitSha, DatabaseId, DeploymentId, Failure, ResourceLimits};
use futures_util::stream::BoxStream;
use serde::Serialize;
use time::OffsetDateTime;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::mpsc,
};

pub use docker::DockerRuntime;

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

pub struct RuntimeConfig {
    pub instance: String,
    pub socket: PathBuf,
    pub allows_rootful_docker: bool,
}

pub struct BuildRequest {
    pub deployment_id: DeploymentId,
    pub clone_url: String,
    pub access_token: Option<String>,
    pub commit: CommitSha,
    pub log: mpsc::Sender<String>,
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
    pub temporary_directories: Vec<&'static str>,
    pub capabilities: Vec<String>,
    pub ports: Vec<PublishedPort>,
}

#[must_use]
pub fn database_service(id: DatabaseId) -> String {
    format!("db-{id}")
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
    async fn build(&self, request: BuildRequest) -> Result<String, Failure>;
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
    async fn remove_leftovers(&self, live: &[DeploymentId]) -> Result<(), RuntimeError>;
    async fn ensure_service(&self, service: &ServiceContainer) -> Result<(), RuntimeError>;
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
}
