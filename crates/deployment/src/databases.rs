use std::{collections::HashMap, net::IpAddr, time::Duration};

use deply_core::{
    ApplicationId, BackupId, DatabaseId, ProjectId, ResourceLimits, Slug, UserId, VariableName,
};
use deply_database::{DatabaseError, DatabaseRecord, NewDatabase};
use deply_runtime::{ContainerState, ServiceContainer, database_service};
use deply_secrets::{SealingFailed, generate_password};
use serde::Serialize;
use tokio::{
    io::{empty, sink},
    time::{Instant, sleep},
};

use crate::{
    ControlError, DeletionError, DeploymentEngine, EnvironmentError, Event, POLL_INTERVAL,
    backups::{BackupError, FAILURE_DELAY},
};

const IMAGE: &str =
    "postgres:17-alpine@sha256:84962f84a57fd2e6333de040999ad81cb6497e10bbf428579955fec06c5db325";
const DATA_DIRECTORY: &str = "/var/lib/postgresql/data";
const START_DEADLINE: Duration = Duration::from_secs(60);
const START_INTERVAL: Duration = Duration::from_millis(500);
const PSQL: [&str; 8] = [
    "psql",
    "--username=postgres",
    "--no-psqlrc",
    "--quiet",
    "--tuples-only",
    "--no-align",
    "--set=ON_ERROR_STOP=1",
    "--dbname=postgres",
];
const TIDY: &str = "
DROP DATABASE IF EXISTS app_restored WITH (FORCE);
DROP DATABASE IF EXISTS app_previous WITH (FORCE);
ALTER ROLE app CONNECTION LIMIT -1;
";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseState {
    Preparing,
    Running,
    Restoring,
    Unavailable,
}

impl DeploymentEngine {
    pub async fn create_database(
        &self,
        project_id: ProjectId,
        name: &Slug,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<DatabaseRecord, ControlError> {
        let id = DatabaseId::generate();
        let password = generate_password().map_err(EnvironmentError::from)?;
        let sealed_password = self
            .secret_key
            .seal(&password_context(id), password.as_bytes())
            .map_err(EnvironmentError::from)?;
        let database = NewDatabase {
            id,
            project_id,
            name,
            sealed_password: &sealed_password,
        };
        Ok(self.database.create_database(database, user_id, ip).await?)
    }

    pub async fn delete_database(
        &self,
        id: DatabaseId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DeletionError> {
        let _access = self.database_access.lock().await;
        let lock = self.database.lock_unused_database(id).await?;
        self.runtime.delete_service(&database_service(id)).await?;
        self.delete_backup_files(id.0).await?;
        lock.delete(user_id, ip).await?;
        self.database_changed(id);
        Ok(())
    }

    pub async fn database_state(
        &self,
        database: &DatabaseRecord,
    ) -> Result<DatabaseState, ControlError> {
        if database.ready_at.is_none() {
            return Ok(DatabaseState::Preparing);
        }
        if database.restoring_backup_id.is_some() {
            return Ok(DatabaseState::Restoring);
        }
        let status = self
            .runtime
            .service_status(&database_service(database.id))
            .await?;
        Ok(if status.state == ContainerState::Running {
            DatabaseState::Running
        } else {
            DatabaseState::Unavailable
        })
    }

    pub async fn database_size(&self, id: DatabaseId) -> Option<u64> {
        let mut output = Vec::new();
        self.runtime
            .execute(
                &database_service(id),
                &PSQL,
                &mut "SELECT pg_database_size('app');".as_bytes(),
                &mut output,
            )
            .await
            .inspect_err(|error| tracing::debug!(database = %id, ?error, "size is not known"))
            .ok()?;
        String::from_utf8(output).ok()?.trim().parse().ok()
    }

    pub async fn connect_database(
        &self,
        id: DatabaseId,
        application_id: ApplicationId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), ControlError> {
        let database = self.database.find_database(id).await?;
        let application = self.database.find_application(application_id).await?;
        if application.project_id != database.project_id {
            return Err(DatabaseError::NotFound.into());
        }
        if database.ready_at.is_none() {
            return Err(DatabaseError::DatabaseBusy.into());
        }
        let service = database_service(id);
        let url = format!(
            "postgres://app:{}@{}:5432/app",
            self.database_password(id).await?,
            self.runtime.service_host(&service)
        );
        let sealed_url = self
            .seal_variable(application_id, &VariableName::database_url(), &url)
            .map_err(EnvironmentError::from)?;
        self.database
            .connect_database(id, application_id, &sealed_url, user_id, ip)
            .await?;
        self.runtime
            .connect_service(&service, application_id)
            .await?;
        self.connection_changed(id, application_id);
        Ok(())
    }

    pub async fn disconnect_database(
        &self,
        id: DatabaseId,
        application_id: ApplicationId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), ControlError> {
        self.runtime
            .disconnect_service(&database_service(id), application_id)
            .await?;
        self.database
            .disconnect_database(id, application_id, user_id, ip)
            .await?;
        self.connection_changed(id, application_id);
        Ok(())
    }

    pub async fn request_backup(
        &self,
        id: DatabaseId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), ControlError> {
        let database = self.database.find_database(id).await?;
        if database.ready_at.is_none() {
            return Err(DatabaseError::DatabaseBusy.into());
        }
        self.database.request_backup(id, user_id, ip).await?;
        self.database_changed(id);
        Ok(())
    }

    pub async fn request_backup_restore(
        &self,
        id: DatabaseId,
        backup_id: BackupId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), ControlError> {
        self.database
            .request_backup_restore(id, backup_id, user_id, ip)
            .await?;
        self.database_changed(id);
        Ok(())
    }

    pub(crate) async fn recover_databases(&self) -> Result<(), DatabaseError> {
        for database in self.database.list_databases().await? {
            if database.ready_at.is_some()
                && let Err(error) = self.start_database(database.id).await
            {
                tracing::error!(database = %database.id, ?error, "database was not started");
            }
        }
        Ok(())
    }

    pub async fn run_databases(&self) {
        loop {
            let delay = match self.process_databases().await {
                Ok(()) => POLL_INTERVAL,
                Err(error) => {
                    tracing::error!(?error, "a database task failed");
                    FAILURE_DELAY
                }
            };
            sleep(delay).await;
        }
    }

    async fn process_databases(&self) -> Result<(), BackupError> {
        let databases = self.database.list_databases().await?;
        for database in databases.iter().filter(|found| found.ready_at.is_none()) {
            if let Err(error) = self.start_database(database.id).await {
                tracing::error!(database = %database.id, ?error, "database was not prepared");
                continue;
            }
            self.database.mark_database_ready(database.id).await?;
            self.database_changed(database.id);
        }
        for database in databases {
            let Some(backup_id) = database.restoring_backup_id else {
                continue;
            };
            let restored = self.restore_backup(database.id, backup_id).await;
            if let Err(error) = &restored {
                tracing::error!(database = %database.id, ?error, "backup was not restored");
            }
            self.administer(database.id, TIDY).await?;
            self.database
                .finish_restore(database.id, restored.is_err())
                .await?;
            self.database_changed(database.id);
        }
        self.database.schedule_daily_backups().await?;
        while let Some(backup) = self.database.next_backup().await? {
            if let Err(error) = self.run_backup(&backup).await {
                tracing::error!(database = %backup.database_id, ?error, "backup failed");
            }
        }
        Ok(())
    }

    async fn start_database(&self, id: DatabaseId) -> Result<(), BackupError> {
        let _access = self.database_access.lock().await;
        let password = self.database_password(id).await?;
        let service = database_service(id);
        self.runtime
            .ensure_service(&ServiceContainer {
                name: service.clone(),
                image: IMAGE,
                environment: vec![format!("POSTGRES_PASSWORD={}", generate_password()?)],
                user: Some("postgres"),
                limits: Some(ResourceLimits::DATABASE),
                volumes: HashMap::from([(service.clone(), DATA_DIRECTORY)]),
                temporary_directories: vec!["/tmp", "/var/run/postgresql"],
                ..Default::default()
            })
            .await?;
        self.wait_until_ready(&service).await?;
        self.administer(id, &access_rules(&password)).await?;
        self.administer(id, TIDY).await?;
        for application_id in self.database.list_connected_applications(id).await? {
            self.runtime
                .connect_service(&service, application_id)
                .await?;
        }
        Ok(())
    }

    async fn wait_until_ready(&self, service: &str) -> Result<(), BackupError> {
        let command = ["pg_isready", "--host=127.0.0.1", "--username=postgres"];
        let deadline = Instant::now() + START_DEADLINE;
        loop {
            match self
                .runtime
                .execute(service, &command, &mut empty(), &mut sink())
                .await
            {
                Ok(()) => return Ok(()),
                Err(error) if Instant::now() >= deadline => return Err(error.into()),
                Err(_) => sleep(START_INTERVAL).await,
            }
        }
    }

    pub(crate) async fn administer(&self, id: DatabaseId, sql: &str) -> Result<(), BackupError> {
        self.runtime
            .execute(
                &database_service(id),
                &PSQL,
                &mut sql.as_bytes(),
                &mut sink(),
            )
            .await?;
        Ok(())
    }

    async fn database_password(&self, id: DatabaseId) -> Result<String, EnvironmentError> {
        let sealed = self.database.database_password(id).await?;
        let password = self.secret_key.open(&password_context(id), &sealed)?;
        Ok(String::from_utf8(password).map_err(|_| SealingFailed)?)
    }

    fn connection_changed(&self, id: DatabaseId, application_id: ApplicationId) {
        self.database_changed(id);
        self.events
            .publish(Event::ApplicationChanged { application_id });
    }
}

fn password_context(id: DatabaseId) -> String {
    format!("database/{id}")
}

fn access_rules(password: &str) -> String {
    format!(
        "
ALTER ROLE postgres PASSWORD NULL;
SELECT 'CREATE ROLE app LOGIN'
    WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'app') \\gexec
SELECT 'CREATE ROLE backup LOGIN BYPASSRLS'
    WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'backup') \\gexec
ALTER ROLE app PASSWORD '{password}';
GRANT app TO backup;
SELECT 'CREATE DATABASE app OWNER app'
    WHERE NOT EXISTS (SELECT FROM pg_database WHERE datname = 'app') \\gexec
REVOKE ALL ON DATABASE postgres, template1, app FROM PUBLIC;
"
    )
}
