mod history;
mod server;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use deply_core::{ApplicationId, DeploymentId};
use deply_database::{ApplicationRecord, Database, DatabaseError, LiveApplication};
use deply_runtime::{ContainerRuntime, ContainerState, ContainerUsage, RuntimeError};
use futures_util::{StreamExt, stream};
use serde::Serialize;
use tokio::time::interval;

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
    histories: Mutex<HashMap<ApplicationId, History>>,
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

    pub fn samples(&self, id: ApplicationId) -> Vec<Sample> {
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

    async fn sample(&self) -> Result<(), DatabaseError> {
        let live = self.database.list_live_applications().await?;
        self.with_histories(|histories| {
            histories.retain(|id, _| live.iter().any(|live| live.application.id == *id));
        });
        stream::iter(live)
            .for_each_concurrent(CONCURRENT_SAMPLES, |live| self.measure(live))
            .await;
        Ok(())
    }

    async fn measure(&self, live: LiveApplication) {
        match self.runtime.application_usage(live.deployment_id).await {
            Ok(Some(usage)) => self.record(&live.application, live.deployment_id, usage),
            Ok(None) => {}
            Err(error) => {
                tracing::debug!(application = %live.application.id, ?error, "not measured");
            }
        }
    }

    fn record(&self, application: &ApplicationRecord, id: DeploymentId, usage: ContainerUsage) {
        self.with_histories(|histories| {
            histories.entry(application.id).or_default().record(
                id,
                usage,
                application.cpu_millis,
                Instant::now(),
            );
        });
    }

    fn with_histories<T>(
        &self,
        action: impl FnOnce(&mut HashMap<ApplicationId, History>) -> T,
    ) -> T {
        action(
            &mut self
                .histories
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
}
