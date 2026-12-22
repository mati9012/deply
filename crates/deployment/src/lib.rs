mod log;

use std::{sync::Arc, time::Duration};

use deply_core::{DeploymentId, DeploymentStatus, Failure};
use deply_database::{ApplicationRecord, ClaimedJob, Database, DatabaseError};
use deply_git::GitHub;
use deply_proxy::{Proxy, Route, candidate_hostname};
use deply_runtime::{
    ApplicationContainer, BuildRequest, ContainerRuntime, ContainerState, RuntimeError,
};
use tokio::time::{Instant, sleep};

use log::DeploymentLog;

const POLL_INTERVAL: Duration = Duration::from_secs(1);
const MAX_ATTEMPTS: i32 = 3;
const RETRY_DELAY: Duration = Duration::from_secs(10);
const HEALTH_DEADLINE: Duration = Duration::from_secs(60);
const HEALTH_INTERVAL: Duration = Duration::from_secs(1);
const DRAIN_PERIOD: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum RecoveryError {
    #[error(transparent)]
    Database(#[from] DatabaseError),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

pub struct DeploymentEngine {
    database: Database,
    github: GitHub,
    runtime: Arc<dyn ContainerRuntime>,
    proxy: Proxy,
}

impl DeploymentEngine {
    #[must_use]
    pub fn new(
        database: Database,
        github: GitHub,
        runtime: Arc<dyn ContainerRuntime>,
        proxy: Proxy,
    ) -> Self {
        Self {
            database,
            github,
            runtime,
            proxy,
        }
    }

    pub async fn recover(&self) -> Result<(), RecoveryError> {
        self.runtime.prepare().await?;
        self.proxy.start().await?;
        let requeued = self.database.requeue_interrupted_jobs().await?;
        if requeued > 0 {
            tracing::warn!(requeued, "resuming interrupted deployments");
        }
        let live = self.database.list_live_applications().await?;
        let live_ids: Vec<DeploymentId> = live.iter().map(|live| live.deployment_id).collect();
        self.runtime.remove_leftovers(&live_ids).await?;
        for live in &live {
            let container =
                container_for(&live.application, live.deployment_id, live.image_id.clone());
            if let Err(error) = self.restore(&container).await {
                tracing::error!(application = %live.application.id, ?error, "application was not restored");
            }
        }
        self.proxy.apply(&self.live_routes().await?).await?;
        Ok(())
    }

    pub async fn run(&self) {
        loop {
            match self.database.claim_job().await {
                Ok(Some(job)) => self.process(job).await,
                Ok(None) => sleep(POLL_INTERVAL).await,
                Err(error) => {
                    tracing::error!(?error, "could not read the job queue");
                    sleep(POLL_INTERVAL).await;
                }
            }
        }
    }

    async fn restore(&self, container: &ApplicationContainer) -> Result<(), RuntimeError> {
        let id = container.deployment_id;
        if self.runtime.application_state(id).await? != ContainerState::Running {
            self.runtime.start_application(container).await?;
            self.runtime.keep_application_running(id).await?;
        }
        self.proxy.connect(container.application_id).await
    }

    async fn process(&self, job: ClaimedJob) {
        let id = job.deployment_id;
        let log = DeploymentLog::open(self.database.clone(), id);
        let outcome = if job.attempts > MAX_ATTEMPTS {
            Err(Failure::permanent(
                "too_many_attempts",
                "The deployment was interrupted too many times.",
            ))
        } else {
            self.deploy(&job, &log).await
        };
        let recorded = match outcome {
            Ok(()) => {
                log.write("Deployment is live.").await;
                Ok(())
            }
            Err(failure) => {
                log.write(&failure.message).await;
                self.discard_candidate(id).await;
                if failure.is_transient && job.attempts < MAX_ATTEMPTS {
                    log.write("Trying again shortly.").await;
                    let delay = RETRY_DELAY * job.attempts.unsigned_abs();
                    self.database
                        .requeue_deployment(id, delay, &failure.message)
                        .await
                } else {
                    self.database.fail_deployment(id, &failure).await
                }
            }
        };
        if let Err(error) = recorded {
            tracing::error!(deployment = %id, ?error, "could not record the deployment result");
        }
        log.close().await;
    }

    async fn deploy(&self, job: &ClaimedJob, log: &DeploymentLog) -> Result<(), Failure> {
        use DeploymentStatus::{
            Building, Built, HealthChecking, Preparing, Queued, Starting, SwitchingTraffic,
        };
        let id = job.deployment_id;
        let application = self
            .database
            .find_application(job.application_id)
            .await
            .map_err(storage_failure)?;

        self.advance(id, Queued, Preparing).await?;
        let commit = self
            .github
            .resolve_commit(&application.repository, &application.branch)
            .await?;
        self.database
            .save_commit(id, &commit)
            .await
            .map_err(storage_failure)?;
        log.write(&format!(
            "Deploying {} at {commit}.",
            application.repository
        ))
        .await;

        self.advance(id, Preparing, Building).await?;
        let image_id = self
            .runtime
            .build(BuildRequest {
                deployment_id: id,
                clone_url: self.github.clone_url(&application.repository),
                commit,
                log: log.sender(),
            })
            .await?;
        self.database
            .save_image(id, &image_id)
            .await
            .map_err(storage_failure)?;
        self.advance(id, Building, Built).await?;

        self.advance(id, Built, Starting).await?;
        log.write("Starting the new version.").await;
        self.runtime
            .start_application(&container_for(&application, id, image_id))
            .await?;
        self.proxy.connect(application.id).await?;

        self.advance(id, Starting, HealthChecking).await?;
        log.write(&format!(
            "Waiting for {} to respond.",
            application.health_path
        ))
        .await;
        self.wait_until_healthy(&application, id, log).await?;

        self.advance(id, HealthChecking, SwitchingTraffic).await?;
        self.runtime.keep_application_running(id).await?;
        self.switch_traffic(&application, id).await?;
        self.retire(application.live_deployment_id, log).await;
        Ok(())
    }

    async fn wait_until_healthy(
        &self,
        application: &ApplicationRecord,
        id: DeploymentId,
        log: &DeploymentLog,
    ) -> Result<(), Failure> {
        let mut routes = self.live_routes().await.map_err(storage_failure)?;
        let hostname = candidate_hostname(id);
        routes.push(self.route(hostname.clone(), id, application.port));
        self.proxy.apply(&routes).await?;

        let deadline = Instant::now() + HEALTH_DEADLINE;
        let failure = loop {
            if let ContainerState::Exited { code } = self.runtime.application_state(id).await? {
                break Failure::permanent(
                    "application_exited",
                    format!("The application stopped with exit code {code} before it was ready."),
                );
            }
            if self
                .proxy
                .is_healthy(&hostname, &application.health_path)
                .await
            {
                return Ok(());
            }
            if Instant::now() >= deadline {
                break Failure::permanent(
                    "health_check_failed",
                    format!(
                        "The application did not answer {} on port {} within {} seconds.",
                        application.health_path,
                        application.port,
                        HEALTH_DEADLINE.as_secs()
                    ),
                );
            }
            sleep(HEALTH_INTERVAL).await;
        };
        for line in self.runtime.application_logs(id).await? {
            log.write(&format!("app | {line}")).await;
        }
        Err(failure)
    }

    async fn switch_traffic(
        &self,
        application: &ApplicationRecord,
        id: DeploymentId,
    ) -> Result<(), Failure> {
        let hostname = application.hostname();
        let mut routes = self.live_routes().await.map_err(storage_failure)?;
        routes.retain(|route| route.hostname != hostname);
        routes.push(self.route(hostname, id, application.port));
        self.proxy.apply(&routes).await?;
        self.database
            .promote_deployment(application.id, id)
            .await
            .map_err(storage_failure)
    }

    async fn retire(&self, previous: Option<DeploymentId>, log: &DeploymentLog) {
        let Some(previous) = previous else {
            return;
        };
        log.write("Stopping the previous version.").await;
        sleep(DRAIN_PERIOD).await;
        if let Err(error) = self.runtime.remove_application(previous).await {
            tracing::error!(deployment = %previous, ?error, "previous version was not removed");
        }
    }

    async fn discard_candidate(&self, id: DeploymentId) {
        let discarded: Result<(), RecoveryError> = async {
            self.proxy.apply(&self.live_routes().await?).await?;
            self.runtime.remove_application(id).await?;
            Ok(())
        }
        .await;
        if let Err(error) = discarded {
            tracing::error!(deployment = %id, ?error, "failed version was not removed");
        }
    }

    async fn live_routes(&self) -> Result<Vec<Route>, DatabaseError> {
        Ok(self
            .database
            .list_live_applications()
            .await?
            .iter()
            .map(|live| {
                self.route(
                    live.application.hostname(),
                    live.deployment_id,
                    live.application.port,
                )
            })
            .collect())
    }

    fn route(&self, hostname: String, id: DeploymentId, port: i32) -> Route {
        Route {
            hostname,
            upstream: format!("{}:{port}", self.runtime.application_host(id)),
        }
    }

    async fn advance(
        &self,
        id: DeploymentId,
        from: DeploymentStatus,
        to: DeploymentStatus,
    ) -> Result<(), Failure> {
        self.database
            .advance_deployment(id, from, to)
            .await
            .map_err(storage_failure)
    }
}

fn container_for(
    application: &ApplicationRecord,
    deployment_id: DeploymentId,
    image_id: String,
) -> ApplicationContainer {
    ApplicationContainer {
        deployment_id,
        application_id: application.id,
        image_id,
        port: application.port,
        limits: application.limits(),
    }
}

fn storage_failure(error: DatabaseError) -> Failure {
    tracing::error!(?error, "deployment state could not be saved");
    Failure::transient(
        "storage_unavailable",
        "Deply could not save the deployment state.",
    )
}
