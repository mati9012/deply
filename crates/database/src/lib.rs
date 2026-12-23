mod accounts;
mod application_backups;
mod applications;
mod audit;
mod control;
mod databases;
mod deployments;
mod domains;
mod environment;
mod error;
mod github;
mod images;
mod jobs;
mod pushes;
mod records;
mod registries;
mod server_domain;
mod sessions;
mod two_factor;

use std::time::Duration;

use sqlx::{
    PgPool, Postgres,
    pool::PoolConnection,
    postgres::{PgConnectOptions, PgPoolOptions},
};

pub use audit::{AuditEntry, AuditResult};
pub use control::ApplicationLock;
pub use databases::{DatabaseLock, NewDatabase};
pub use deployments::{NewDeployment, RequestedDeployment};
pub use environment::StoredValue;
pub use error::DatabaseError;
pub use jobs::ClaimedJob;
pub use records::{
    AccountRecord, ApplicationBackupRecord, ApplicationRecord, ApplicationRestoreRecord,
    ApplicationSettings, BackupKind, BackupRecord, DatabaseRecord, DeploymentLogRecord,
    DeploymentRecord, DeploymentStageRecord, DeploymentSummary, DomainRecord, EnvironmentEntry,
    GitHubConnection, LiveApplication, LoginRecord, NewApplication, ProjectRecord, RegistryRecord,
    ServerDomainRecord, SessionRecord,
};
pub use sessions::NewSession;

const MAX_CONNECTIONS: u32 = 10;
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);
const SERVER_LOCK_KEY: i64 = 0x0064_6570_6c79;

#[derive(Clone)]
pub struct Database {
    pool: PgPool,
}

pub struct ServerLock {
    _connection: PoolConnection<Postgres>,
}

impl Database {
    pub async fn connect(options: PgConnectOptions) -> Result<Self, DatabaseError> {
        let pool = PgPoolOptions::new()
            .max_connections(MAX_CONNECTIONS)
            .acquire_timeout(ACQUIRE_TIMEOUT)
            .connect_with(options)
            .await?;
        sqlx::migrate!("../../migrations")
            .run(&pool)
            .await
            .map_err(sqlx::Error::from)?;
        Ok(Self { pool })
    }

    pub async fn lock_server(&self) -> Result<ServerLock, DatabaseError> {
        let mut connection = self.pool.acquire().await?;
        connection.close_on_drop();
        let is_acquired: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
            .bind(SERVER_LOCK_KEY)
            .fetch_one(&mut *connection)
            .await?;
        if is_acquired {
            Ok(ServerLock {
                _connection: connection,
            })
        } else {
            Err(DatabaseError::AnotherServerIsRunning)
        }
    }

    pub async fn ping(&self) -> Result<(), DatabaseError> {
        sqlx::query("SELECT 1").execute(&self.pool).await?;
        Ok(())
    }
}
