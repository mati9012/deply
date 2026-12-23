mod history;
mod server;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use deply_core::ResourceLimits;
use deply_database::{ApplicationRecord, Database, DatabaseError};
use deply_runtime::{
    ContainerRuntime, ContainerState, ContainerUsage, RuntimeError, ServiceState, database_service,
};
use futures_util::{StreamExt, stream};
use serde::Serialize;
use tokio::time::interval;
use uuid::Uuid;

pub use deply_runtime::ServiceStatus;
use history::History;
pub use history::Sample;
pub use server::{ServerStatus, ServerUsage};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(10);
const CONCURRENT_SAMPLES: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum MonitoringError {
    #[error(transparent)]
    Database(#[from] DatabaseError),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplicationState {
    NotDeployed,
    Running,
    Stopped,
    Crashed,
}

#[derive(Debug, Serialize)]
pub struct ApplicationStatus {
    pub state: ApplicationState,
    pub started_at: Option<String>,
    pub restarts: i64,
}

pub struct Monitor {
    database: Database,
    runtime: Arc<dyn ContainerRuntime>,
    server: ServerStatus,
    histories: Mutex<HashMap<Uuid, History>>,
}

impl Monitor {
    #[must_use]
    pub fn new(
        database: Database,
        runtime: Arc<dyn ContainerRuntime>,
        server: ServerStatus,
    ) -> Self {
        Self {
            database,
            runtime,
            server,
            histories: Mutex::default(),
        }
    }

    pub async fn run(&self) {
        let mut ticks = interval(SAMPLE_INTERVAL);
        loop {
            ticks.tick().await;
            self.server.refresh();
            if let Err(error) = self.sample().await {
                tracing::error!(?error, "could not list applications to measure");
            }
        }
    }

    pub fn server(&self) -> ServerUsage {
        self.server.current()
    }

    pub fn samples(&self, id: Uuid) -> Vec<Sample> {
        self.with_histories(|histories| {
            histories.get(&id).map(History::samples).unwrap_or_default()
        })
    }

    pub async fn status(
        &self,
        application: &ApplicationRecord,
    ) -> Result<ApplicationStatus, MonitoringError> {
        let Some(deployment_id) = application.live_deployment_id else {
            return Ok(ApplicationStatus {
                state: ApplicationState::NotDeployed,
                started_at: None,
                restarts: 0,
            });
        };
        let container = self.runtime.application_status(deployment_id).await?;
        let state = match container.state {
            _ if application.is_stopped => ApplicationState::Stopped,
            ContainerState::Running => ApplicationState::Running,
            ContainerState::Exited { .. } | ContainerState::Missing => ApplicationState::Crashed,
        };
        Ok(ApplicationStatus {
            state,
            started_at: container.started_at,
            restarts: container.restarts,
        })
    }

    pub async fn services(
        &self,
        application: &ApplicationRecord,
    ) -> Result<Vec<ServiceStatus>, MonitoringError> {
        let Some(deployment_id) = application.live_deployment_id else {
            return Ok(Vec::new());
        };
        let mut services = self.runtime.stack_status(deployment_id).await?;
        if application.is_stopped {
            for service in &mut services {
                service.state = ServiceState::Stopped;
            }
        }
        Ok(services)
    }

    async fn sample(&self) -> Result<(), DatabaseError> {
        let applications = self.database.list_live_applications().await?;
        let databases = self.database.list_databases().await?;
        self.with_histories(|histories| {
            histories.retain(|id, _| {
                applications.iter().any(|live| live.application.id.0 == *id)
                    || databases.iter().any(|database| database.id.0 == *id)
            });
        });
        stream::iter(applications)
            .for_each_concurrent(CONCURRENT_SAMPLES, |live| async move {
                let usage = self.runtime.application_usage(live.deployment_id).await;
                let application = &live.application;
                self.record(
                    application.id.0,
                    live.deployment_id.0,
                    application.cpu_millis,
                    usage,
                );
            })
            .await;
        stream::iter(databases)
            .for_each_concurrent(CONCURRENT_SAMPLES, |database| async move {
                let id = database.id;
                let usage = self.runtime.service_usage(&database_service(id)).await;
                self.record(id.0, id.0, ResourceLimits::DATABASE.cpu_millis, usage);
            })
            .await;
        Ok(())
    }

    fn record(
        &self,
        id: Uuid,
        container_id: Uuid,
        cpu_millis: i32,
        usage: Result<Option<ContainerUsage>, RuntimeError>,
    ) {
        match usage {
            Ok(Some(usage)) => self.with_histories(|histories| {
                histories.entry(id).or_default().record(
                    container_id,
                    usage,
                    cpu_millis,
                    Instant::now(),
                );
            }),
            Ok(None) => {}
            Err(error) => tracing::debug!(%id, ?error, "not measured"),
        }
    }

    fn with_histories<T>(&self, action: impl FnOnce(&mut HashMap<Uuid, History>) -> T) -> T {
        action(
            &mut self
                .histories
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
}
