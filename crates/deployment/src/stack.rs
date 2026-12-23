use std::{collections::BTreeMap, time::Duration};

use deply_compose::{Build, ComposeSource, Condition, Dependency, ImageSource, Stack, Variables};
use deply_core::{ApplicationId, ApplicationSource, DeploymentId, Failure};
use deply_database::{ApplicationRecord, DatabaseError, LiveApplication};
use deply_runtime::{BuildSource, ServiceState, StackService};
use serde::{Deserialize, Serialize};
use tokio::time::{Instant, sleep};

use crate::{ControlError, DeploymentEngine, environment::Environment, log::DeploymentLog};

const COMPOSE_FILES: [&str; 4] = [
    "compose.yaml",
    "compose.yml",
    "docker-compose.yaml",
    "docker-compose.yml",
];
const DEPENDENCY_DEADLINE: Duration = Duration::from_mins(5);
const DEPENDENCY_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Serialize, Deserialize)]
pub struct Release {
    file: String,
    directory: String,
    main_service: String,
    images: BTreeMap<String, String>,
}

pub struct BuiltVersion {
    pub image_id: String,
    pub compose: Option<String>,
}

pub struct StackStart<'a> {
    pub application: &'a ApplicationRecord,
    pub deployment_id: DeploymentId,
    pub compose: &'a str,
    pub port: i32,
    pub only_missing: bool,
}

impl Release {
    pub fn read(text: &str) -> Result<Self, Failure> {
        serde_json::from_str(text).map_err(|_| {
            Failure::permanent("compose_rejected", "The saved Compose file is damaged.")
        })
    }

    pub fn stack(&self, environment: &Environment) -> Result<Stack, Failure> {
        read_stack(
            &self.file,
            &self.directory,
            Some(&self.main_service),
            environment,
        )
    }
}

fn read_stack(
    text: &str,
    directory: &str,
    main_service: Option<&str>,
    environment: &Environment,
) -> Result<Stack, Failure> {
    let variables: Variables = environment
        .variables
        .iter()
        .map(|variable| (variable.name.clone(), variable.value.clone()))
        .collect();
    Stack::read(&ComposeSource {
        text,
        directory,
        main_service,
        variables: &variables,
    })
    .map_err(|rejected| Failure::permanent("compose_rejected", rejected.0.join("\n")))
}

pub fn data_services(stack: &Stack) -> Vec<String> {
    stack
        .services
        .iter()
        .filter(|service| service.name != stack.main && !service.mounts.is_empty())
        .map(|service| service.name.clone())
        .collect()
}

impl DeploymentEngine {
    pub(crate) async fn build_version(
        &self,
        application: &ApplicationRecord,
        source: &BuildSource,
        environment: &Environment,
        log: &DeploymentLog,
    ) -> Result<BuiltVersion, Failure> {
        if application.source == ApplicationSource::Dockerfile {
            let build = Build {
                dockerfile: "Dockerfile".to_owned(),
                ..Default::default()
            };
            return Ok(BuiltVersion {
                image_id: self.runtime.build(source, &build, "latest").await?,
                compose: None,
            });
        }
        let paths = match &application.compose_file {
            Some(path) => vec![path.as_str()],
            None => COMPOSE_FILES.to_vec(),
        };
        let file = self
            .runtime
            .read_first_file(source, &paths)
            .await?
            .ok_or_else(|| {
                Failure::permanent(
                    "compose_not_found",
                    format!("The repository has no {}.", paths.join(", ")),
                )
            })?;
        let directory = file
            .path
            .rsplit_once('/')
            .map_or("", |(directory, _)| directory);
        let stack = read_stack(
            &file.text,
            directory,
            application
                .main_service
                .as_ref()
                .map(deply_core::ServiceName::as_str),
            environment,
        )?;
        log.write(&format!(
            "Found {} in {}. {} gets the address.",
            stack
                .services
                .iter()
                .map(|service| service.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            file.path,
            stack.main
        ))
        .await;
        for note in &stack.notes {
            log.write(note).await;
        }
        let mut images = BTreeMap::new();
        for service in &stack.services {
            let name = &service.name;
            let image_id = match &service.image {
                ImageSource::Build(build) => {
                    log.write(&format!("Building {name}.")).await;
                    self.runtime.build(source, build, name).await?
                }
                ImageSource::Pull(reference) => {
                    log.write(&format!("Downloading the image of {name}."))
                        .await;
                    self.runtime.pull_image(reference).await?
                }
            };
            if service.mounts.is_empty() {
                for path in self.runtime.declared_volumes(&image_id).await? {
                    log.write(&format!(
                        "{name}: {path} has no named volume, so its data is lost with the next deployment."
                    ))
                    .await;
                }
            }
            images.insert(name.clone(), image_id);
        }
        let image_id = images.get(&stack.main).cloned().unwrap_or_default();
        let release = Release {
            directory: directory.to_owned(),
            main_service: stack.main,
            file: file.text,
            images,
        };
        let compose = serde_json::to_string(&release).map_err(|error| {
            tracing::error!(?error, "a Compose release could not be written");
            Failure::permanent("compose_rejected", "The Compose file could not be saved.")
        })?;
        Ok(BuiltVersion {
            image_id,
            compose: Some(compose),
        })
    }

    pub(crate) async fn start_stack(
        &self,
        start: &StackStart<'_>,
        environment: &Environment,
    ) -> Result<(), Failure> {
        let release = Release::read(start.compose)?;
        let stack = release.stack(environment)?;
        let kept = data_services(&stack);
        let running = if start.only_missing {
            self.runtime.stack_status(start.deployment_id).await?
        } else {
            Vec::new()
        };
        for service in stack.services {
            let is_present = running
                .iter()
                .any(|other| other.name == service.name && other.state != ServiceState::Crashed);
            if is_present {
                continue;
            }
            for dependency in &service.dependencies {
                self.wait_for(start.deployment_id, &service.name, dependency)
                    .await?;
            }
            let image_id = release.images.get(&service.name).cloned();
            let service = StackService {
                deployment_id: start.deployment_id,
                application_id: start.application.id,
                is_main: service.name == stack.main,
                image_id: image_id.unwrap_or_default(),
                port: start.port,
                secrets: environment.secrets(),
                limits: start.application.limits(),
                replaces: start
                    .application
                    .live_deployment_id
                    .filter(|live| *live != start.deployment_id),
                service,
            };
            self.runtime.release_volumes(&service, &kept).await?;
            self.runtime.start_service(&service).await?;
        }
        Ok(())
    }

    async fn wait_for(
        &self,
        id: DeploymentId,
        waiting: &str,
        dependency: &Dependency,
    ) -> Result<(), Failure> {
        let name = &dependency.service;
        let deadline = Instant::now() + DEPENDENCY_DEADLINE;
        loop {
            let state = self
                .runtime
                .stack_status(id)
                .await?
                .into_iter()
                .find(|status| status.name == *name)
                .map_or(ServiceState::Crashed, |status| status.state);
            let problem = match (state, dependency.condition) {
                (ServiceState::Crashed | ServiceState::Stopped, _) => "stopped with an error",
                (ServiceState::Finished, Condition::Started | Condition::Completed)
                | (ServiceState::Healthy, Condition::Healthy)
                | (
                    ServiceState::Starting
                    | ServiceState::Running
                    | ServiceState::Healthy
                    | ServiceState::Unhealthy,
                    Condition::Started,
                ) => return Ok(()),
                (ServiceState::Running, Condition::Healthy) => "has no healthcheck",
                (ServiceState::Finished, Condition::Healthy) => "stopped",
                (ServiceState::Unhealthy, Condition::Healthy) => "is unhealthy",
                _ if Instant::now() >= deadline => "was not ready in 5 minutes",
                _ => {
                    sleep(DEPENDENCY_INTERVAL).await;
                    continue;
                }
            };
            return Err(Failure::permanent(
                "service_failed",
                format!("{waiting} waits for {name}, but {name} {problem}."),
            ));
        }
    }

    pub(crate) async fn require_running_services(&self, id: DeploymentId) -> Result<(), Failure> {
        let crashed: Vec<String> = self
            .runtime
            .stack_status(id)
            .await?
            .into_iter()
            .filter(|status| status.state == ServiceState::Crashed)
            .map(|status| status.name)
            .collect();
        if crashed.is_empty() {
            Ok(())
        } else {
            Err(Failure::permanent(
                "service_failed",
                format!("{} stopped with an error.", crashed.join(", ")),
            ))
        }
    }

    pub(crate) async fn revive(&self, id: ApplicationId) -> Result<(), ControlError> {
        let live = match self.database.find_live_application(id).await {
            Err(DatabaseError::NotDeployed) => return Ok(()),
            live => live?,
        };
        if live.compose.is_some() && !live.application.is_stopped {
            self.launch(&live, true).await?;
        }
        Ok(())
    }

    pub(crate) async fn start_live_stack(
        &self,
        live: &LiveApplication,
        compose: &str,
        environment: &Environment,
        only_missing: bool,
    ) -> Result<(), Failure> {
        self.start_stack(
            &StackStart {
                application: &live.application,
                deployment_id: live.deployment_id,
                compose,
                port: live.live_port,
                only_missing,
            },
            environment,
        )
        .await
    }
}
