use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU16,
    time::Duration,
};

use deply_compose::{
    Build, ComposeSource, Condition, Dependency, ImageSource, Mount, MountSource, RepositoryFiles,
    Service, Stack, Variables,
};
use deply_core::{
    ApplicationId, ApplicationSource, CommitSha, DeploymentId, Failure, RepositoryName, ServiceName,
};
use deply_database::{ApplicationRecord, DatabaseError, LiveApplication};
use deply_runtime::{
    BuildSource, FILES_VOLUME, FileKind, NAMED_VOLUMES, ServiceState, StackService,
};
use serde::{Deserialize, Serialize};
use tokio::time::{Instant, sleep};

use crate::{
    ControlError, DeploymentEngine, environment::Environment, log::DeploymentLog, storage_failure,
};

const COMPOSE_FILES: [&str; 4] = [
    "compose.yaml",
    "compose.yml",
    "docker-compose.yaml",
    "docker-compose.yml",
];
const MAX_FILES: usize = 30;
const DEPENDENCY_DEADLINE: Duration = Duration::from_mins(5);
const DEPENDENCY_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Serialize, Deserialize)]
pub struct Release {
    path: String,
    files: RepositoryFiles,
    main_service: String,
    images: BTreeMap<String, String>,
    repository: RepositoryName,
    commit: CommitSha,
    placed: Vec<ReleasedFile>,
    pub addresses: Vec<ReleasedAddress>,
    #[serde(default = "owner_controlled_before_accounts")]
    is_owner_controlled: bool,
}

const fn owner_controlled_before_accounts() -> bool {
    true
}

#[derive(Serialize, Deserialize)]
struct ReleasedFile {
    path: String,
    kind: FileKind,
    checksum: String,
}

#[derive(Serialize, Deserialize)]
pub struct ReleasedAddress {
    pub service: ServiceName,
    pub port: NonZeroU16,
    pub keeps_data: bool,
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
        let mut stack = read_stack(&ComposeSource {
            path: &self.path,
            files: &self.files,
            main_service: Some(&self.main_service),
            port: None,
            variables: &variables(environment),
        })?;
        self.mark_sources(&mut stack);
        Ok(stack)
    }

    fn mark_sources(&self, stack: &mut Stack) {
        for service in &mut stack.services {
            for mount in &mut service.mounts {
                if self
                    .placed_at(mount)
                    .is_some_and(|file| file.kind == FileKind::Source)
                {
                    mount.holds_data = false;
                }
            }
        }
    }

    fn placed_at(&self, mount: &Mount) -> Option<&ReleasedFile> {
        let MountSource::Repository(path) = &mount.source else {
            return None;
        };
        self.placed.iter().find(|file| file.path == *path)
    }

    fn revision_of(&self, service: &Service) -> String {
        service
            .mounts
            .iter()
            .filter_map(|mount| self.placed_at(mount))
            .map(|file| file.checksum.as_str())
            .collect()
    }
}

fn variables(environment: &Environment) -> Variables {
    environment
        .variables
        .iter()
        .map(|variable| (variable.name.clone(), variable.value.clone()))
        .collect()
}

fn read_stack(source: &ComposeSource<'_>) -> Result<Stack, Failure> {
    Stack::read(source)
        .map_err(|rejected| Failure::permanent("compose_rejected", rejected.0.join("\n")))
}

fn repository_paths(stack: &Stack) -> Vec<String> {
    let paths: BTreeSet<String> = stack
        .services
        .iter()
        .flat_map(|service| &service.mounts)
        .filter_map(|mount| match &mount.source {
            MountSource::Repository(path) => Some(path.clone()),
            _ => None,
        })
        .collect();
    paths.into_iter().collect()
}

#[derive(Default)]
pub struct DataVolumes {
    pub saved: Vec<String>,
    pub skipped: Vec<String>,
}

impl DataVolumes {
    pub(crate) fn of(stack: &Stack) -> Self {
        let mut saved = BTreeSet::new();
        let mut skipped = BTreeSet::new();
        let mounts = stack.services.iter().flat_map(|service| &service.mounts);
        for mount in mounts.filter(|mount| mount.holds_data) {
            match &mount.source {
                MountSource::Volume(volume) => {
                    saved.insert(format!("{NAMED_VOLUMES}{}", volume.name))
                }
                MountSource::Repository(_) => saved.insert(FILES_VOLUME.to_owned()),
                MountSource::SharedVolume(name) => skipped.insert(name.clone()),
                MountSource::Server(path) => skipped.insert(path.clone()),
            };
        }
        Self {
            saved: saved.into_iter().collect(),
            skipped: skipped.into_iter().collect(),
        }
    }
}

pub fn data_services(stack: &Stack) -> Vec<String> {
    stack
        .services
        .iter()
        .filter(|service| service.name != stack.main && service.holds_data())
        .map(|service| service.name.clone())
        .collect()
}

fn released_addresses(
    application: &ApplicationRecord,
    stack: &Stack,
) -> Result<Vec<ReleasedAddress>, Failure> {
    let mut addresses = Vec::new();
    for address in application.addresses.iter() {
        let name = address.service.as_str();
        let Some(service) = stack.services.iter().find(|service| service.name == name) else {
            return Err(Failure::permanent(
                "compose_rejected",
                format!("{name} has an address in the settings, but it is not a started service."),
            ));
        };
        if name != stack.main {
            addresses.push(ReleasedAddress {
                service: address.service.clone(),
                port: address.port,
                keeps_data: service.holds_data(),
            });
        }
    }
    Ok(addresses)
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
            let logins = self.registry_logins().await?;
            return Ok(BuiltVersion {
                image_id: self
                    .runtime
                    .build(source, &build, "latest", &logins)
                    .await?,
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
        let mut release = Release {
            path: file.path.clone(),
            files: RepositoryFiles::from([(file.path, Some(file.text))]),
            main_service: String::new(),
            images: BTreeMap::new(),
            repository: application.repository.clone(),
            commit: source.commit.clone(),
            placed: Vec::new(),
            addresses: Vec::new(),
            is_owner_controlled: application.is_owner_controlled,
        };
        let stack = self
            .read_release(application, source, &mut release, environment)
            .await?;
        self.require_permitted_access(application.id, &release, &stack)
            .await?;
        log.write(&format!(
            "Found {} in {}. {} gets the address.",
            stack
                .services
                .iter()
                .map(|service| service.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            release.path,
            stack.main
        ))
        .await;
        for note in &stack.notes {
            log.write(note).await;
        }
        release.images = self.prepare_images(&stack, source, log).await?;
        release.main_service.clone_from(&stack.main);
        release.placed = self.place_files(source, application.id, &stack).await?;
        let stack = release.stack(environment)?;
        release.addresses = released_addresses(application, &stack)?;
        let image_id = release.images.get(&stack.main).cloned().unwrap_or_default();
        let compose = serde_json::to_string(&release).map_err(|error| {
            tracing::error!(?error, "a Compose release could not be written");
            Failure::permanent("compose_rejected", "The Compose file could not be saved.")
        })?;
        Ok(BuiltVersion {
            image_id,
            compose: Some(compose),
        })
    }

    async fn read_release(
        &self,
        application: &ApplicationRecord,
        source: &BuildSource,
        release: &mut Release,
        environment: &Environment,
    ) -> Result<Stack, Failure> {
        let variables = variables(environment);
        loop {
            let compose = ComposeSource {
                path: &release.path,
                files: &release.files,
                main_service: application.main_service.as_ref().map(ServiceName::as_str),
                port: u16::try_from(application.port).ok(),
                variables: &variables,
            };
            let missing = Stack::missing_files(&compose);
            if missing.is_empty() {
                return read_stack(&compose);
            }
            if release.files.len() + missing.len() > MAX_FILES {
                return Err(Failure::permanent(
                    "compose_rejected",
                    format!("The Compose file uses more than {MAX_FILES} files."),
                ));
            }
            for path in missing {
                let file = self.runtime.read_first_file(source, &[&path]).await?;
                release.files.insert(path, file.map(|file| file.text));
            }
        }
    }

    async fn prepare_images(
        &self,
        stack: &Stack,
        source: &BuildSource,
        log: &DeploymentLog,
    ) -> Result<BTreeMap<String, String>, Failure> {
        let logins = self.registry_logins().await?;
        let mut images = BTreeMap::new();
        let mut prepared: Vec<(&ImageSource, String)> = Vec::new();
        for service in &stack.services {
            let name = &service.name;
            let known = prepared
                .iter()
                .find(|(image, _)| *image == &service.image)
                .map(|(_, image_id)| image_id.clone());
            let image_id = match (known, &service.image) {
                (Some(image_id), _) => image_id,
                (None, ImageSource::Build(build)) => {
                    log.write(&format!("Building {name}.")).await;
                    self.runtime
                        .build(source, build, &name.to_lowercase(), &logins)
                        .await?
                }
                (None, ImageSource::Pull(reference)) => {
                    log.write(&format!("Downloading the image of {name}."))
                        .await;
                    self.runtime.pull_image(reference, &logins).await?
                }
            };
            for path in self.runtime.declared_volumes(&image_id).await? {
                if service
                    .mounts
                    .iter()
                    .all(|mount| !path.starts_with(&mount.path))
                {
                    log.write(&format!(
                        "{name}: {path} has no named volume, so its data is lost with the next deployment."
                    ))
                    .await;
                }
            }
            prepared.push((&service.image, image_id.clone()));
            images.insert(name.clone(), image_id);
        }
        Ok(images)
    }

    async fn place_files(
        &self,
        source: &BuildSource,
        application_id: ApplicationId,
        stack: &Stack,
    ) -> Result<Vec<ReleasedFile>, Failure> {
        let paths = repository_paths(stack);
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let placed = self
            .runtime
            .place_files(source, application_id, &paths)
            .await?;
        let missing: Vec<&str> = placed
            .iter()
            .filter(|file| file.kind == FileKind::Missing)
            .map(|file| file.path.as_str())
            .collect();
        let required = stack
            .services
            .iter()
            .flat_map(|service| &service.mounts)
            .filter(|mount| mount.is_required)
            .find_map(|mount| match &mount.source {
                MountSource::Repository(path) if missing.contains(&path.as_str()) => Some(path),
                _ => None,
            });
        if let Some(path) = required {
            return Err(Failure::permanent(
                "compose_rejected",
                format!(
                    "{path} is not in the repository. Replace file with environment in the secrets or configs of the Compose file and set the value in Deply."
                ),
            ));
        }
        Ok(placed
            .into_iter()
            .map(|file| ReleasedFile {
                path: file.path,
                kind: file.kind,
                checksum: file.checksum,
            })
            .collect())
    }

    pub(crate) async fn place_released_files(
        &self,
        application: &ApplicationRecord,
        deployment_id: DeploymentId,
        release: &Release,
        log: &DeploymentLog,
    ) -> Result<(), Failure> {
        if release.placed.is_empty() {
            return Ok(());
        }
        let token = self
            .open_repository(application, &release.repository)
            .await?;
        let source = BuildSource {
            deployment_id,
            clone_url: self.github.clone_url(&release.repository),
            access_token: token.as_ref().map(|token| token.expose().to_owned()),
            commit: release.commit.clone(),
            secrets: Vec::new(),
            log: log.sender(),
        };
        let paths: Vec<String> = release
            .placed
            .iter()
            .map(|file| file.path.clone())
            .collect();
        let placed = self
            .runtime
            .place_files(&source, application.id, &paths)
            .await;
        if let Some(token) = &token {
            self.github.revoke(token).await;
        }
        placed?;
        Ok(())
    }

    pub async fn has_server_access(&self, id: ApplicationId) -> Result<bool, ControlError> {
        let live = match self.database.find_live_application(id).await {
            Err(DatabaseError::NotDeployed) => return Ok(false),
            live => live?,
        };
        let Some(compose) = &live.compose else {
            return Ok(false);
        };
        let environment = self.environment(id).await?;
        let stack = Release::read(compose)?.stack(&environment)?;
        Ok(!stack.server_access().is_empty())
    }

    async fn require_permitted_access(
        &self,
        id: ApplicationId,
        release: &Release,
        stack: &Stack,
    ) -> Result<(), Failure> {
        let access = stack.server_access();
        if access.is_empty() {
            return Ok(());
        }
        let application = self
            .database
            .find_application(id)
            .await
            .map_err(storage_failure)?;
        if release.is_owner_controlled && application.is_owner_controlled {
            return Ok(());
        }
        Err(Failure::permanent(
            "server_access_denied",
            format!(
                "Only an application set up by the owner of this server can use:\n{}",
                access.join("\n")
            ),
        ))
    }

    pub(crate) async fn start_stack(
        &self,
        start: &StackStart<'_>,
        environment: &Environment,
    ) -> Result<(), Failure> {
        let release = Release::read(start.compose)?;
        let stack = release.stack(environment)?;
        self.require_permitted_access(start.application.id, &release, &stack)
            .await?;
        let kept = data_services(&stack);
        let running = if start.only_missing {
            self.runtime.stack_status(start.deployment_id).await?
        } else {
            Vec::new()
        };
        let containers: BTreeMap<String, String> = stack
            .services
            .iter()
            .map(|service| {
                let name = service.name.as_str();
                let container = if name == stack.main {
                    self.runtime.application_host(start.deployment_id)
                } else if service.holds_data() {
                    self.runtime.data_host(start.application.id, name)
                } else {
                    self.runtime.stack_host(start.deployment_id, name)
                };
                (name.to_owned(), container)
            })
            .collect();
        for service in stack.services {
            let is_present = running
                .iter()
                .any(|other| other.name == service.name && other.state != ServiceState::Crashed);
            if !is_present {
                for dependency in &service.dependencies {
                    self.wait_for(start.deployment_id, &service.name, dependency)
                        .await?;
                }
            }
            let image_id = release.images.get(&service.name).cloned();
            let service = StackService {
                deployment_id: start.deployment_id,
                application_id: start.application.id,
                is_main: service.name == stack.main,
                has_address: release
                    .addresses
                    .iter()
                    .any(|address| address.service.as_str() == service.name),
                has_data_services: !kept.is_empty(),
                files_revision: release.revision_of(&service),
                containers: containers.clone(),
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
            if is_present {
                self.runtime.repair_service(&service).await?;
                continue;
            }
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

    pub(crate) async fn revive(
        &self,
        id: ApplicationId,
        failed: DeploymentId,
    ) -> Result<(), ControlError> {
        let live = match self.database.find_live_application(id).await {
            Err(DatabaseError::NotDeployed) => return Ok(()),
            live => live?,
        };
        self.place_live_files(&live, failed).await?;
        if live.compose.is_some() && !live.application.is_stopped {
            self.launch(&live, true).await?;
        }
        Ok(())
    }

    pub(crate) async fn place_live_files(
        &self,
        live: &LiveApplication,
        deployment_id: DeploymentId,
    ) -> Result<(), Failure> {
        let Some(compose) = &live.compose else {
            return Ok(());
        };
        let release = Release::read(compose)?;
        let log = DeploymentLog::open(self.database.clone(), self.events.clone(), deployment_id);
        let placed = self
            .place_released_files(&live.application, deployment_id, &release, &log)
            .await;
        log.close().await;
        if let Err(failure) = placed {
            tracing::error!(deployment = %deployment_id, ?failure, "files of the live version were not restored");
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
