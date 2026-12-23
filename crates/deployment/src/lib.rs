mod application_backups;
mod backups;
mod control;
mod databases;
mod domains;
mod environment;
mod events;
mod github;
mod log;
mod log_stream;
mod pushes;
mod registries;
mod routing;
mod stack;

use std::{path::PathBuf, sync::Arc, time::Duration};

use deply_core::{ApplicationId, DeploymentId, DeploymentStatus, Failure};
use deply_database::{ApplicationRecord, ClaimedJob, Database, DatabaseError, LiveApplication};
use deply_git::{AccessToken, GitHub};
use deply_proxy::Proxy;
use deply_runtime::{ApplicationContainer, BuildSource, ContainerRuntime, ContainerState};
use deply_secrets::SecretKey;
use routing::{Candidate, Version};
use stack::{BuiltVersion, Release, StackStart, data_services};
use tokio::sync::{Mutex, Notify};
use tokio::time::{Instant, sleep};

use log::DeploymentLog;

pub use control::{ApplicationAction, ControlError, DeletionError};
pub use databases::DatabaseState;
pub use deply_git::GitHubAppError;
pub use domains::Resolver;
use environment::Environment;
pub use environment::EnvironmentError;
pub use events::{Event, Events};
pub use github::GitHubConnectionError;
pub use log_stream::ApplicationLog;
pub use stack::DataVolumes;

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
    data_access: Mutex<()>,
    database_access: Mutex<()>,
    version_change: Mutex<()>,
    images_released: Notify,
    domains_changed: Notify,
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
            data_access: Mutex::new(()),
            database_access: Mutex::new(()),
            version_change: Mutex::new(()),
            images_released: Notify::new(),
            domains_changed: Notify::new(),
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
        let restoring: Vec<ApplicationId> = self
            .database
            .list_application_restores()
            .await?
            .iter()
            .map(|restore| restore.application_id)
            .collect();
        for live in live.iter().filter(|live| {
            !live.application.is_stopped && !restoring.contains(&live.application.id)
        }) {
            if let Err(error) = self.restore(live).await {
                tracing::error!(application = %live.application.id, ?error, "application was not restored");
            }
        }
        self.refresh_routes().await
    }

    pub async fn run(&self) {
        self.remove_old_images().await;
        loop {
            match self.database.claim_job().await {
                Ok(Some(job)) => self.process(job).await,
                Ok(None) => tokio::select! {
                    () = sleep(POLL_INTERVAL) => {}
                    () = self.images_released.notified() => self.remove_old_images().await,
                },
                Err(error) => {
                    tracing::error!(?error, "could not read the job queue");
                    sleep(POLL_INTERVAL).await;
                }
            }
        }
    }

    async fn remove_old_images(&self) {
        let removed: Result<(), ControlError> = async {
            self.database.forget_old_images().await?;
            let used = self.database.list_used_images().await?;
            let replaced = self.database.list_replaced_images().await?;
            Ok(self.runtime.remove_unused_images(&used, &replaced).await?)
        }
        .await;
        if let Err(error) = removed {
            tracing::error!(?error, "old images were not removed");
        }
    }

    async fn restore(&self, live: &LiveApplication) -> Result<(), ControlError> {
        if live.compose.is_some() {
            return self.launch(live, true).await;
        }
        let status = self.runtime.application_status(live.deployment_id).await?;
        if status.state == ContainerState::Running {
            Ok(self.proxy.connect(live.application.id).await?)
        } else {
            self.launch(live, false).await
        }
    }

    async fn launch(&self, live: &LiveApplication, only_missing: bool) -> Result<(), ControlError> {
        let environment = self.environment(live.application.id).await?;
        if let Some(compose) = &live.compose {
            self.start_live_stack(live, compose, &environment, only_missing)
                .await?;
        } else {
            self.runtime
                .start_application(&container_for(
                    &live.application,
                    live.deployment_id,
                    live.image_id.clone(),
                    live.live_port,
                    &environment,
                ))
                .await?;
        }
        if !only_missing {
            self.database
                .save_environment_revision(live.deployment_id, environment.revision)
                .await?;
        }
        self.runtime
            .keep_application_running(live.deployment_id)
            .await?;
        self.proxy.connect(live.application.id).await?;
        Ok(())
    }

    async fn environment(&self, id: ApplicationId) -> Result<Environment, EnvironmentError> {
        let addresses = self.address_variables(id).await?;
        let mut environment = Environment::load(&self.database, &self.secret_key, id).await?;
        environment.add_addresses(addresses);
        Ok(environment)
    }

    async fn process(&self, job: ClaimedJob) {
        let id = job.deployment_id;
        let _access = self.wait_for_data(job.application_id).await;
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
                self.discard_candidate(job.application_id, id).await;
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
                    for line in failure.message.lines() {
                        log.write(line).await;
                    }
                    self.database.fail_deployment(id, &failure).await
                }
            }
        };
        if let Err(error) = recorded {
            tracing::error!(deployment = %id, ?error, "could not record the deployment result");
        }
        log.close().await;
        self.remove_old_images().await;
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
        let restored = deployment.image_id.map(|image_id| BuiltVersion {
            image_id,
            compose: deployment.compose,
        });
        let version = match restored.filter(|_| deployment.is_restore) {
            Some(version) => {
                log.write(&format!("Restoring {}.", deployment.version))
                    .await;
                if let Some(compose) = &version.compose {
                    self.place_released_files(&application, id, &Release::read(compose)?, log)
                        .await?;
                }
                self.advance(&application, id, Preparing, Starting).await?;
                version
            }
            None => {
                let version = self.build(&application, id, log).await?;
                self.advance(&application, id, Built, Starting).await?;
                version
            }
        };

        log.write("Starting the new version.").await;
        let environment = self
            .environment(application.id)
            .await
            .map_err(environment_failure)?;
        let mut kept_services = Vec::new();
        if let Some(compose) = &version.compose {
            kept_services = data_services(&Release::read(compose)?.stack(&environment)?);
            let start = StackStart {
                application: &application,
                deployment_id: id,
                compose,
                port: application.port,
                only_missing: false,
            };
            if let Err(failure) = self.start_stack(&start, &environment).await {
                self.write_application_logs(id, log).await?;
                return Err(failure);
            }
        } else {
            self.runtime
                .start_application(&container_for(
                    &application,
                    id,
                    version.image_id,
                    application.port,
                    &environment,
                ))
                .await?;
        }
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
        let candidate = Version {
            deployment_id: id,
            port: application.port,
            compose: version.compose.as_deref(),
        };
        self.wait_until_healthy(&application, &candidate, log)
            .await?;
        if version.compose.is_some()
            && let Err(failure) = self.require_running_services(id).await
        {
            self.write_application_logs(id, log).await?;
            return Err(failure);
        }

        self.advance(&application, id, HealthChecking, SwitchingTraffic)
            .await?;
        self.runtime.keep_application_running(id).await?;
        let _change = self.version_change.lock().await;
        self.switch_traffic(&application, &candidate).await?;
        self.changed(&application, id);
        log.write("Traffic switched to the new version.").await;
        self.retire(&application, &kept_services, log).await;
        Ok(())
    }

    async fn build(
        &self,
        application: &ApplicationRecord,
        id: DeploymentId,
        log: &DeploymentLog,
    ) -> Result<BuiltVersion, Failure> {
        let token = self
            .open_repository(application, &application.repository)
            .await?;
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
    ) -> Result<BuiltVersion, Failure> {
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
        let environment = self
            .environment(application.id)
            .await
            .map_err(environment_failure)?;
        let source = BuildSource {
            deployment_id: id,
            clone_url: self.github.clone_url(&application.repository),
            access_token: token.map(|token| token.expose().to_owned()),
            commit,
            secrets: environment.secrets(),
            log: log.sender(),
        };
        let version = self
            .build_version(application, &source, &environment, log)
            .await?;
        self.database
            .save_image(id, &version.image_id, version.compose.as_deref())
            .await
            .map_err(storage_failure)?;
        self.advance(application, id, Building, Built).await?;
        Ok(version)
    }

    async fn wait_until_healthy(
        &self,
        application: &ApplicationRecord,
        version: &Version<'_>,
        log: &DeploymentLog,
    ) -> Result<(), Failure> {
        let id = version.deployment_id;
        self.route_candidate(application, version, false)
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
            let status = self.proxy.candidate_status(&application.health_path).await;
            if status.is_some_and(|status| (200..300).contains(&status)) {
                return Ok(());
            }
            if Instant::now() >= deadline {
                break Failure::permanent(
                    "health_check_failed",
                    health_failure(application, status),
                );
            }
            sleep(HEALTH_INTERVAL).await;
        };
        self.write_application_logs(id, log).await?;
        Err(failure)
    }

    async fn write_application_logs(
        &self,
        id: DeploymentId,
        log: &DeploymentLog,
    ) -> Result<(), Failure> {
        for line in self.runtime.application_logs(id).await? {
            log.write(&format!("app | {}", line.message)).await;
        }
        Ok(())
    }

    async fn switch_traffic(
        &self,
        application: &ApplicationRecord,
        version: &Version<'_>,
    ) -> Result<(), Failure> {
        let id = version.deployment_id;
        self.route_candidate(application, version, true)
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

    async fn retire(
        &self,
        application: &ApplicationRecord,
        kept_services: &[String],
        log: &DeploymentLog,
    ) {
        let Some(previous) = application.live_deployment_id else {
            return;
        };
        log.write("Stopping the previous version.").await;
        sleep(DRAIN_PERIOD).await;
        let removed = async {
            self.runtime.remove_application(previous).await?;
            self.runtime
                .remove_unused_services(application.id, kept_services)
                .await
        };
        if let Err(error) = removed.await {
            tracing::error!(deployment = %previous, ?error, "previous version was not removed");
        }
    }

    async fn discard_candidate(&self, application_id: ApplicationId, id: DeploymentId) {
        let discarded: Result<(), ControlError> = async {
            self.runtime.remove_build(id).await?;
            self.forget_candidate().await?;
            self.runtime.remove_application(id).await?;
            self.runtime.discard_services(id).await?;
            self.revive(application_id, id).await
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

fn health_failure(application: &ApplicationRecord, status: Option<u16>) -> String {
    let path = &application.health_path;
    let seconds = HEALTH_DEADLINE.as_secs();
    status.map_or_else(
        || {
            format!(
                "The application did not answer {path} on port {} within {seconds} seconds.",
                application.port
            )
        },
        |status| {
            format!(
                "The application answered {path} with status {status} instead of 200 for {seconds} seconds."
            )
        },
    )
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
        ControlError::NotStarted(failure) => failure,
    }
}

fn storage_failure(error: DatabaseError) -> Failure {
    tracing::error!(?error, "deployment state could not be saved");
    Failure::transient(
        "storage_unavailable",
        "Deply could not save the deployment state.",
    )
}
