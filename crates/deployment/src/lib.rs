mod backups;
mod control;
mod databases;
mod domains;
mod environment;
mod events;
mod github;
mod log;
mod log_stream;
mod routing;

use std::{path::PathBuf, sync::Arc, time::Duration};

use deply_core::{ApplicationId, DeploymentId, DeploymentStatus, Failure};
use deply_database::{ApplicationRecord, ClaimedJob, Database, DatabaseError, LiveApplication};
use deply_git::{AccessToken, GitHub};
use deply_proxy::Proxy;
use deply_runtime::{ApplicationContainer, BuildRequest, ContainerRuntime, ContainerState};
use deply_secrets::SecretKey;
use routing::Candidate;
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep};

use log::DeploymentLog;

pub use control::{ApplicationAction, ControlError};
pub use databases::DatabaseState;
pub use deply_git::GitHubAppError;
pub use domains::Resolver;
use environment::Environment;
pub use environment::EnvironmentError;
pub use events::{Event, Events};
pub use github::GitHubConnectionError;
pub use log_stream::ApplicationLog;

const POLL_INTERVAL: Duration = Duration::from_secs(1);
const MAX_ATTEMPTS: i32 = 3;
const RETRY_DELAY: Duration = Duration::from_secs(10);
const HEALTH_DEADLINE: Duration = Duration::from_secs(60);
const HEALTH_INTERVAL: Duration = Duration::from_secs(1);
const DRAIN_PERIOD: Duration = Duration::from_secs(5);

pub struct Vault {
    pub secret_key: SecretKey,
    pub backup_directory: PathBuf,
}

pub struct DeploymentEngine {
    database: Database,
    github: GitHub,
    runtime: Arc<dyn ContainerRuntime>,
    proxy: Proxy,
    events: Events,
    secret_key: SecretKey,
    resolver: Resolver,
    backup_directory: PathBuf,
    candidate: Mutex<Option<Candidate>>,
}

impl DeploymentEngine {
    #[must_use]
    pub fn new(
        database: Database,
        github: GitHub,
        runtime: Arc<dyn ContainerRuntime>,
        proxy: Proxy,
        events: Events,
        vault: Vault,
        resolver: Resolver,
    ) -> Self {
        Self {
            database,
            github,
            runtime,
            proxy,
            events,
            secret_key: vault.secret_key,
            resolver,
            backup_directory: vault.backup_directory,
            candidate: Mutex::new(None),
        }
    }

    pub async fn recover(&self) -> Result<(), ControlError> {
        self.runtime.prepare().await?;
        self.proxy.start().await?;
        let requeued = self.database.requeue_interrupted_jobs().await?;
        if requeued > 0 {
            tracing::warn!(requeued, "resuming interrupted deployments");
        }
        self.recover_databases().await?;
        let live = self.database.list_live_applications().await?;
        let live_ids: Vec<DeploymentId> = live.iter().map(|live| live.deployment_id).collect();
        self.runtime.remove_leftovers(&live_ids).await?;
        for live in live.iter().filter(|live| !live.application.is_stopped) {
            if let Err(error) = self.restore(live).await {
                tracing::error!(application = %live.application.id, ?error, "application was not restored");
            }
        }
        self.refresh_routes().await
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

    async fn restore(&self, live: &LiveApplication) -> Result<(), ControlError> {
        let status = self.runtime.application_status(live.deployment_id).await?;
        if status.state == ContainerState::Running {
            Ok(self.proxy.connect(live.application.id).await?)
        } else {
            self.launch(live).await
        }
    }

    async fn launch(&self, live: &LiveApplication) -> Result<(), ControlError> {
        let environment = self.environment(live.application.id).await?;
        self.runtime
            .start_application(&container_for(
                &live.application,
                live.deployment_id,
                live.image_id.clone(),
                live.live_port,
                &environment,
            ))
            .await?;
        self.database
            .save_environment_revision(live.deployment_id, environment.revision)
            .await?;
        self.runtime
            .keep_application_running(live.deployment_id)
            .await?;
        self.proxy.connect(live.application.id).await?;
        Ok(())
    }

    async fn environment(&self, id: ApplicationId) -> Result<Environment, EnvironmentError> {
        Environment::load(&self.database, &self.secret_key, id).await
    }

    async fn process(&self, job: ClaimedJob) {
        let id = job.deployment_id;
        let log = DeploymentLog::open(self.database.clone(), self.events.clone(), id);
        let outcome = if job.attempts > MAX_ATTEMPTS {
            Err(Failure::permanent(
                "too_many_attempts",
                "The deployment was interrupted too many times.",
            ))
        } else {
            tokio::select! {
                result = self.deploy(&job, &log) => result,
                failure = self.cancellation(id) => Err(failure),
            }
        };
        let recorded = match outcome {
            Ok(()) => {
                log.write("Deployment is live.").await;
                Ok(())
            }
            Err(failure) => {
                let is_cancelled = self
                    .database
                    .is_cancel_requested(id)
                    .await
                    .unwrap_or_default();
                self.discard_candidate(id).await;
                if is_cancelled {
                    log.write("The deployment was cancelled.").await;
                    self.database.cancel_deployment(id).await
                } else if failure.is_transient && job.attempts < MAX_ATTEMPTS {
                    log.write(&failure.message).await;
                    log.write("Trying again shortly.").await;
                    let delay = RETRY_DELAY * job.attempts.unsigned_abs();
                    self.database
                        .requeue_deployment(id, delay, &failure.message)
                        .await
                } else {
                    log.write(&failure.message).await;
                    self.database.fail_deployment(id, &failure).await
                }
            }
        };
        if let Err(error) = recorded {
            tracing::error!(deployment = %id, ?error, "could not record the deployment result");
        }
        log.close().await;
        self.events.publish(Event::DeploymentChanged {
            application_id: job.application_id,
            deployment_id: id,
        });
    }

    async fn cancellation(&self, id: DeploymentId) -> Failure {
        while !self
            .database
            .is_cancel_requested(id)
            .await
            .unwrap_or_default()
        {
            sleep(POLL_INTERVAL).await;
        }
        Failure::permanent("cancelled", "The deployment was cancelled.")
    }

    async fn deploy(&self, job: &ClaimedJob, log: &DeploymentLog) -> Result<(), Failure> {
        use DeploymentStatus::{
            Built, HealthChecking, Preparing, Queued, Starting, SwitchingTraffic,
        };
        let id = job.deployment_id;
        let mut application = self
            .database
            .find_application(job.application_id)
            .await
            .map_err(storage_failure)?;

        self.advance(&application, id, Queued, Preparing).await?;
        let deployment = self
            .database
            .find_deployment(id)
            .await
            .map_err(storage_failure)?;
        application.port = deployment.port;
        application.health_path = deployment.health_path;
        let image_id = match deployment.image_id.filter(|_| deployment.is_restore) {
            Some(image_id) => {
                log.write(&format!("Restoring {}.", deployment.version))
                    .await;
                self.advance(&application, id, Preparing, Starting).await?;
                image_id
            }
            None => {
                let image_id = self.build(&application, id, log).await?;
                self.advance(&application, id, Built, Starting).await?;
                image_id
            }
        };

        log.write("Starting the new version.").await;
        let environment = self
            .environment(application.id)
            .await
            .map_err(environment_failure)?;
        self.runtime
            .start_application(&container_for(
                &application,
                id,
                image_id,
                application.port,
                &environment,
            ))
            .await?;
        self.database
            .save_environment_revision(id, environment.revision)
            .await
            .map_err(storage_failure)?;
        self.proxy.connect(application.id).await?;

        self.advance(&application, id, Starting, HealthChecking)
            .await?;
        log.write(&format!(
            "Waiting for {} to respond.",
            application.health_path
        ))
        .await;
        self.wait_until_healthy(&application, id, log).await?;

        self.advance(&application, id, HealthChecking, SwitchingTraffic)
            .await?;
        self.runtime.keep_application_running(id).await?;
        self.switch_traffic(&application, id).await?;
        self.changed(&application, id);
        log.write("Traffic switched to the new version.").await;
        self.retire(application.live_deployment_id, log).await;
        Ok(())
    }

    async fn build(
        &self,
        application: &ApplicationRecord,
        id: DeploymentId,
        log: &DeploymentLog,
    ) -> Result<String, Failure> {
        let token = self.open_repository(&application.repository).await?;
        let built = self.build_with(application, id, token.as_ref(), log).await;
        if let Some(token) = &token {
            self.github.revoke(token).await;
        }
        built
    }

    async fn build_with(
        &self,
        application: &ApplicationRecord,
        id: DeploymentId,
        token: Option<&AccessToken>,
        log: &DeploymentLog,
    ) -> Result<String, Failure> {
        use DeploymentStatus::{Building, Built, Preparing};
        let commit = self
            .github
            .resolve_commit(&application.repository, &application.branch, token)
            .await?;
        let subject = self
            .github
            .commit_subject(&application.repository, &commit, token)
            .await;
        self.database
            .save_commit(id, &commit, subject.as_deref())
            .await
            .map_err(storage_failure)?;
        log.write(&format!(
            "Deploying {} at {commit}.",
            application.repository
        ))
        .await;

        self.advance(application, id, Preparing, Building).await?;
        let image_id = self
            .runtime
            .build(BuildRequest {
                deployment_id: id,
                clone_url: self.github.clone_url(&application.repository),
                access_token: token.map(|token| token.expose().to_owned()),
                commit,
                log: log.sender(),
            })
            .await?;
        self.database
            .save_image(id, &image_id)
            .await
            .map_err(storage_failure)?;
        self.advance(application, id, Building, Built).await?;
        Ok(image_id)
    }

    async fn wait_until_healthy(
        &self,
        application: &ApplicationRecord,
        id: DeploymentId,
        log: &DeploymentLog,
    ) -> Result<(), Failure> {
        self.route_candidate(application, id, false)
            .await
            .map_err(routing_failure)?;

        let deadline = Instant::now() + HEALTH_DEADLINE;
        let failure = loop {
            if let ContainerState::Exited { code } =
                self.runtime.application_status(id).await?.state
            {
                break Failure::permanent(
                    "application_exited",
                    format!("The application stopped with exit code {code} before it was ready."),
                );
            }
            if self
                .proxy
                .is_candidate_healthy(&application.health_path)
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
            log.write(&format!("app | {}", line.message)).await;
        }
        Err(failure)
    }

    async fn switch_traffic(
        &self,
        application: &ApplicationRecord,
        id: DeploymentId,
    ) -> Result<(), Failure> {
        self.route_candidate(application, id, true)
            .await
            .map_err(routing_failure)?;
        self.database
            .promote_deployment(application.id, id)
            .await
            .map_err(storage_failure)?;
        if let Err(error) = self.forget_candidate().await {
            tracing::error!(deployment = %id, ?error, "the health check route was not removed");
        }
        Ok(())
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
        let discarded: Result<(), ControlError> = async {
            self.runtime.remove_build(id).await?;
            self.forget_candidate().await?;
            self.runtime.remove_application(id).await?;
            Ok(())
        }
        .await;
        if let Err(error) = discarded {
            tracing::error!(deployment = %id, ?error, "failed version was not removed");
        }
    }

    fn changed(&self, application: &ApplicationRecord, id: DeploymentId) {
        self.events.publish(Event::DeploymentChanged {
            application_id: application.id,
            deployment_id: id,
        });
    }

    async fn advance(
        &self,
        application: &ApplicationRecord,
        id: DeploymentId,
        from: DeploymentStatus,
        to: DeploymentStatus,
    ) -> Result<(), Failure> {
        self.database
            .advance_deployment(id, from, to)
            .await
            .map_err(storage_failure)?;
        self.changed(application, id);
        Ok(())
    }
}

fn container_for(
    application: &ApplicationRecord,
    deployment_id: DeploymentId,
    image_id: String,
    port: i32,
    environment: &Environment,
) -> ApplicationContainer {
    ApplicationContainer {
        deployment_id,
        application_id: application.id,
        image_id,
        port,
        environment: environment.variables.clone(),
        limits: application.limits(),
    }
}

fn environment_failure(error: EnvironmentError) -> Failure {
    match error {
        EnvironmentError::Database(error) => storage_failure(error),
        EnvironmentError::Sealing(_) => Failure::permanent(
            "secrets_unreadable",
            "The secrets could not be decrypted with the key of this server.",
        ),
    }
}

fn routing_failure(error: ControlError) -> Failure {
    match error {
        ControlError::Runtime(error) => error.into(),
        ControlError::Database(error) => storage_failure(error),
        ControlError::Environment(error) => environment_failure(error),
    }
}

fn storage_failure(error: DatabaseError) -> Failure {
    tracing::error!(?error, "deployment state could not be saved");
    Failure::transient(
        "storage_unavailable",
        "Deply could not save the deployment state.",
    )
}
