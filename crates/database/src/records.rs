use deply_core::{
    ApplicationId, ApplicationSource, BackupId, BranchName, CommitSha, ComposePath, DatabaseId,
    DeploymentId, DeploymentStatus, DomainId, DomainName, HealthPath, ProjectId, RegistryHost,
    RegistryId, RepositoryName, ResourceLimits, ServerDomain, ServiceAddresses, ServiceName, Slug,
    UserId, VariableName, Version,
};
use std::collections::HashMap;

use serde::Serialize;
use sqlx::{FromRow, types::Json};
use time::OffsetDateTime;

#[derive(Clone, Debug, FromRow)]
pub struct SessionRecord {
    pub user_id: UserId,
    pub email: String,
    pub has_two_factor: bool,
    pub is_owner: bool,
}

#[derive(Serialize, FromRow)]
pub struct AccountRecord {
    pub id: UserId,
    pub email: String,
    pub is_owner: bool,
    pub has_two_factor: bool,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

#[derive(FromRow)]
pub struct LoginRecord {
    pub user_id: UserId,
    pub email: String,
    pub password_hash: String,
    pub sealed_two_factor_secret: Option<Vec<u8>>,
    pub is_owner: bool,
}

#[derive(Clone, Debug, FromRow)]
pub struct ServerDomainRecord {
    pub hostname: ServerDomain,
    pub is_panel_public: bool,
    pub found_addresses: Vec<String>,
    pub verified_at: Option<OffsetDateTime>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct ProjectRecord {
    pub id: ProjectId,
    pub name: Slug,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

pub struct NewApplication {
    pub is_public: bool,
    pub project_id: ProjectId,
    pub name: Slug,
    pub settings: ApplicationSettings,
}

pub struct ApplicationSettings {
    pub repository: RepositoryName,
    pub branch: BranchName,
    pub port: u16,
    pub health_path: HealthPath,
    pub limits: ResourceLimits,
    pub source: ApplicationSource,
    pub compose_file: Option<ComposePath>,
    pub main_service: Option<ServiceName>,
    pub addresses: ServiceAddresses,
}

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct ApplicationRecord {
    pub id: ApplicationId,
    pub project_id: ProjectId,
    pub project_name: Slug,
    pub name: Slug,
    pub repository: RepositoryName,
    pub branch: BranchName,
    pub port: i32,
    pub health_path: HealthPath,
    pub memory_mb: i32,
    pub cpu_millis: i32,
    pub source: ApplicationSource,
    pub compose_file: Option<ComposePath>,
    pub main_service: Option<ServiceName>,
    pub addresses: Json<ServiceAddresses>,
    #[serde(skip)]
    pub service_domains: Json<HashMap<String, DomainName>>,
    pub live_deployment_id: Option<DeploymentId>,
    pub is_stopped: bool,
    pub is_public: bool,
    pub deploys_on_push: bool,
    #[serde(skip)]
    pub github_user_id: Option<UserId>,
    #[serde(skip)]
    pub is_owner_controlled: bool,
    pub domain: Option<DomainName>,
    pub database_id: Option<DatabaseId>,
    pub database_name: Option<Slug>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

impl ApplicationRecord {
    #[must_use]
    pub fn limits(&self) -> ResourceLimits {
        ResourceLimits {
            memory_mb: self.memory_mb,
            cpu_millis: self.cpu_millis,
        }
    }

    #[must_use]
    pub fn hostname(&self) -> String {
        format!("{}.{}.localhost", self.name, self.project_name)
    }

    #[must_use]
    pub fn service_hostname(&self, service: &ServiceName) -> String {
        format!("{}.{}", service.as_str().to_lowercase(), self.hostname())
    }
}

#[derive(Debug, FromRow)]
pub struct LiveApplication {
    #[sqlx(flatten)]
    pub application: ApplicationRecord,
    pub deployment_id: DeploymentId,
    pub image_id: String,
    pub live_port: i32,
    pub compose: Option<String>,
}

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct DeploymentRecord {
    pub id: DeploymentId,
    pub application_id: ApplicationId,
    pub number: i32,
    pub version: Version,
    pub replaces_version: Option<Version>,
    pub is_restore: bool,
    pub port: i32,
    pub health_path: HealthPath,
    pub status: DeploymentStatus,
    pub commit_sha: Option<CommitSha>,
    pub commit_message: Option<String>,
    pub image_id: Option<String>,
    #[serde(skip)]
    pub compose: Option<String>,
    pub failed_stage: Option<DeploymentStatus>,
    pub failure_code: Option<String>,
    pub failure_message: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    pub finished_at: Option<OffsetDateTime>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct DeploymentSummary {
    #[sqlx(flatten)]
    #[serde(flatten)]
    pub deployment: DeploymentRecord,
    pub application_name: String,
    pub project_name: String,
}

#[derive(Debug, Serialize, FromRow)]
pub struct DeploymentStageRecord {
    pub status: DeploymentStatus,
    #[serde(with = "time::serde::rfc3339")]
    pub started_at: OffsetDateTime,
}

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct DeploymentLogRecord {
    pub id: i64,
    pub message: String,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

#[derive(FromRow)]
pub struct EnvironmentEntry {
    pub name: VariableName,
    pub value: Option<String>,
    pub sealed_value: Option<Vec<u8>>,
    pub database_name: Option<Slug>,
    pub updated_at: OffsetDateTime,
}

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct DomainRecord {
    pub id: DomainId,
    pub application_id: ApplicationId,
    pub application_name: Slug,
    pub project_name: Slug,
    pub hostname: DomainName,
    pub service: Option<ServiceName>,
    pub is_managed: bool,
    pub found_addresses: Vec<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    pub checked_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    pub verified_at: Option<OffsetDateTime>,
    #[serde(with = "time::serde::rfc3339::option")]
    pub certificate_expires_at: Option<OffsetDateTime>,
}

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct DatabaseRecord {
    pub id: DatabaseId,
    pub project_id: ProjectId,
    pub project_name: Slug,
    pub name: Slug,
    pub restoring_backup_id: Option<BackupId>,
    pub is_restore_failed: bool,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    pub ready_at: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
pub enum BackupKind {
    Daily,
    Manual,
    BeforeRestore,
}

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct BackupRecord {
    pub id: BackupId,
    pub database_id: DatabaseId,
    pub kind: BackupKind,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    pub finished_at: Option<OffsetDateTime>,
    pub size_bytes: Option<i64>,
}

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct ApplicationBackupRecord {
    pub id: BackupId,
    pub application_id: ApplicationId,
    pub kind: BackupKind,
    #[serde(skip)]
    pub volumes: Vec<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    pub finished_at: Option<OffsetDateTime>,
    pub size_bytes: Option<i64>,
}

#[derive(FromRow)]
pub struct ApplicationRestoreRecord {
    pub application_id: ApplicationId,
    pub backup_id: BackupId,
    pub safety_backup_id: Option<BackupId>,
    pub is_failed: bool,
}

#[derive(FromRow)]
pub struct GitHubConnection {
    pub app_id: i64,
    pub slug: String,
    pub owner: String,
    pub sealed_private_key: Vec<u8>,
}

#[derive(FromRow, Serialize)]
pub struct RegistryRecord {
    pub id: RegistryId,
    pub host: RegistryHost,
    pub username: String,
    #[serde(skip)]
    pub sealed_password: Vec<u8>,
}
