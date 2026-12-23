use std::{collections::HashMap, time::Duration};

use bollard::{
    models::{
        ContainerCreateBody, ContainerInspectResponse, EndpointSettings, HealthConfig,
        HealthStatusEnum, HostConfig, Mount, MountType, NetworkConnectRequest,
        NetworkDisconnectRequest, NetworkingConfig, RestartPolicyNameEnum,
    },
    query_parameters::{
        CreateImageOptionsBuilder, InspectImageOptions, ListContainersOptionsBuilder,
        ListNetworksOptionsBuilder,
    },
};
use deply_compose::HealthCheck;
use deply_core::{ApplicationId, DeploymentId, Failure};
use futures_util::{TryStreamExt, future::try_join_all};
use sha2::{Digest, Sha256};
use tokio::time::timeout;

use super::{
    APPLICATION_ROLE, BYTES_PER_MEGABYTE, DEPLOYMENT_LABEL, DockerRuntime, INSTANCE_LABEL,
    PIDS_LIMIT, REVISION_LABEL, ROLE_LABEL, STOP_TIMEOUT_SECONDS, is_connected_already, optional,
    rotated_logs,
};
use crate::{RuntimeError, ServiceState, ServiceStatus, StackService};

const DATA_ROLE: &str = "data";
const APPLICATION_LABEL: &str = "deply.application";
const CREATED_BY_LABEL: &str = "deply.created-by";
pub const SERVICE_LABEL: &str = "deply.service";
pub const HIDDEN_LABEL: &str = "deply.hidden";
const DATA_STOP_TIMEOUT_SECONDS: i32 = 60;
const PULL_TIMEOUT: Duration = Duration::from_mins(15);
const CAPABILITIES: [&str; 5] = ["CHOWN", "DAC_OVERRIDE", "FOWNER", "SETGID", "SETUID"];

impl DockerRuntime {
    pub(super) fn stack_network(&self, id: DeploymentId) -> String {
        self.resource_name(&format!("stack-{id}"))
    }

    fn volume_name(&self, id: ApplicationId, volume: &str) -> String {
        self.resource_name(&format!("volume-{id}-{volume}"))
    }

    fn service_container(&self, service: &StackService) -> String {
        let name = &service.service.name;
        if service.is_persistent() {
            self.resource_name(&format!("data-{}-{name}", service.application_id))
        } else if service.is_main {
            self.main_container(service.deployment_id)
        } else {
            format!("{}-{name}", self.main_container(service.deployment_id))
        }
    }

    pub(super) async fn list_names(
        &self,
        filters: &[(&str, Vec<String>)],
    ) -> Result<Vec<String>, RuntimeError> {
        let mut filters: HashMap<&str, Vec<String>> = filters.iter().cloned().collect();
        filters
            .entry("label")
            .or_default()
            .push(format!("{INSTANCE_LABEL}={}", self.instance));
        let options = ListContainersOptionsBuilder::new()
            .all(true)
            .filters(&filters)
            .build();
        let containers = self.docker.list_containers(Some(options)).await?;
        let mut names: Vec<String> = containers
            .into_iter()
            .filter_map(|container| container.names?.into_iter().next())
            .map(|name| name.trim_start_matches('/').to_owned())
            .collect();
        names.sort();
        Ok(names)
    }

    pub(super) async fn stack_containers(
        &self,
        id: DeploymentId,
    ) -> Result<Vec<String>, RuntimeError> {
        self.list_names(&[("network", vec![self.stack_network(id)])])
            .await
    }

    pub(super) async fn deployment_containers(
        &self,
        id: DeploymentId,
    ) -> Result<Vec<String>, RuntimeError> {
        self.list_names(&[(
            "label",
            vec![
                format!("{DEPLOYMENT_LABEL}={id}"),
                format!("{ROLE_LABEL}={APPLICATION_ROLE}"),
            ],
        )])
        .await
    }

    pub(super) async fn pull(&self, reference: &str) -> Result<String, Failure> {
        let is_pinned = reference.contains('@');
        if !is_pinned || self.find_image(reference).await?.is_none() {
            let options = CreateImageOptionsBuilder::new()
                .from_image(reference)
                .build();
            let pulled = timeout(
                PULL_TIMEOUT,
                self.docker
                    .create_image(Some(options), None, None)
                    .try_for_each(|_| async { Ok(()) }),
            )
            .await;
            if !matches!(pulled, Ok(Ok(()))) {
                tracing::warn!(?pulled, "an image could not be downloaded");
                return Err(image_unavailable());
            }
        }
        self.find_image(reference)
            .await?
            .ok_or_else(image_unavailable)
    }

    async fn find_image(&self, reference: &str) -> Result<Option<String>, RuntimeError> {
        let image = self
            .docker
            .inspect_image(reference, None::<InspectImageOptions>)
            .await;
        Ok(optional(image)?.and_then(|image| image.id))
    }

    pub(super) async fn image_volumes(&self, image_id: &str) -> Result<Vec<String>, RuntimeError> {
        let image = self
            .docker
            .inspect_image(image_id, None::<InspectImageOptions>)
            .await?;
        Ok(image
            .config
            .and_then(|config| config.volumes)
            .unwrap_or_default())
    }

    pub(super) async fn stop_other_users(
        &self,
        service: &StackService,
        kept: &[String],
    ) -> Result<(), RuntimeError> {
        if service.service.mounts.is_empty() {
            return Ok(());
        }
        let volumes = service
            .service
            .mounts
            .iter()
            .map(|mount| self.volume_name(service.application_id, &mount.volume))
            .collect();
        let users = self.list_names(&[("volume", volumes)]).await?;
        let mut current = self.deployment_containers(service.deployment_id).await?;
        current.extend(kept.iter().map(|name| self.data_container(service, name)));
        for user in users.iter().filter(|user| !current.contains(user)) {
            self.stop(user, DATA_STOP_TIMEOUT_SECONDS).await?;
        }
        Ok(())
    }

    fn data_container(&self, service: &StackService, name: &str) -> String {
        self.resource_name(&format!("data-{}-{name}", service.application_id))
    }

    pub(super) async fn ensure_stack_service(
        &self,
        service: &StackService,
    ) -> Result<(), RuntimeError> {
        let name = self.service_container(service);
        let network = self.stack_network(service.deployment_id);
        self.ensure_labelled_network(
            &network,
            self.deployment_labels("network", service.deployment_id),
        )
        .await?;
        let shared = self.application_network(service.application_id);
        self.ensure_network(&shared).await?;

        let revision = revision(service);
        let existing = optional(self.docker.inspect_container(&name, None).await)?;
        if existing.is_some_and(|container| label(&container, REVISION_LABEL) == Some(&revision)) {
            self.join_stack(&name, &network, service).await?;
        } else {
            self.stop(&name, DATA_STOP_TIMEOUT_SECONDS).await?;
            self.remove(&name).await?;
            self.create(&name, self.service_body(service, &network, revision))
                .await?;
            self.join(&name, &shared, Vec::new()).await?;
            if let Some(replaced) = service.replaces.filter(|_| service.is_persistent()) {
                let network = self.stack_network(replaced);
                if optional(self.docker.inspect_network(&network, None).await)?.is_some() {
                    self.join_stack(&name, &network, service).await?;
                }
            }
        }
        self.docker.start_container(&name, None).await?;
        Ok(())
    }

    fn service_body(
        &self,
        stack_service: &StackService,
        network: &str,
        revision: String,
    ) -> ContainerCreateBody {
        let service = &stack_service.service;
        let deployment_id = stack_service.deployment_id;
        let mut labels = if stack_service.is_persistent() {
            let mut labels = self.labels(DATA_ROLE);
            labels.insert(CREATED_BY_LABEL.to_owned(), deployment_id.to_string());
            labels
        } else {
            self.deployment_labels(APPLICATION_ROLE, deployment_id)
        };
        labels.extend([
            (
                APPLICATION_LABEL.to_owned(),
                stack_service.application_id.to_string(),
            ),
            (SERVICE_LABEL.to_owned(), service.name.clone()),
            (HIDDEN_LABEL.to_owned(), stack_service.secrets.join("\n")),
            (REVISION_LABEL.to_owned(), revision),
        ]);
        let mut environment: Vec<String> = service
            .environment
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        if stack_service.is_main && !service.environment.contains_key("PORT") {
            environment.push(format!("PORT={}", stack_service.port));
        }
        let memory = i64::from(stack_service.limits.memory_mb) * BYTES_PER_MEGABYTE;
        ContainerCreateBody {
            image: Some(stack_service.image_id.clone()),
            entrypoint: service.entrypoint.clone(),
            cmd: service.command.clone(),
            env: Some(environment),
            hostname: service.hostname.clone(),
            user: service.user.clone(),
            working_dir: service.working_directory.clone(),
            healthcheck: service.health_check.as_ref().map(health_config),
            labels: Some(labels),
            networking_config: Some(NetworkingConfig {
                endpoints_config: Some(HashMap::from([(
                    network.to_owned(),
                    EndpointSettings {
                        aliases: Some(service.aliases.clone()),
                        ..Default::default()
                    },
                )])),
            }),
            host_config: Some(HostConfig {
                network_mode: Some(network.to_owned()),
                mounts: Some(
                    service
                        .mounts
                        .iter()
                        .map(|mount| Mount {
                            typ: Some(MountType::VOLUME),
                            source: Some(
                                self.volume_name(stack_service.application_id, &mount.volume),
                            ),
                            target: Some(mount.path.clone()),
                            read_only: Some(mount.is_read_only),
                            ..Default::default()
                        })
                        .collect(),
                ),
                memory: Some(memory),
                memory_swap: Some(memory),
                nano_cpus: Some(self.nano_cpus(stack_service.limits)),
                pids_limit: Some(PIDS_LIMIT),
                cap_drop: Some(vec!["ALL".to_owned()]),
                cap_add: Some(CAPABILITIES.map(str::to_owned).to_vec()),
                security_opt: Some(vec!["no-new-privileges".to_owned()]),
                init: Some(true),
                log_config: Some(rotated_logs()),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    async fn join_stack(
        &self,
        container: &str,
        network: &str,
        service: &StackService,
    ) -> Result<(), RuntimeError> {
        self.join(container, network, service.service.aliases.clone())
            .await
    }

    async fn join(
        &self,
        container: &str,
        network: &str,
        aliases: Vec<String>,
    ) -> Result<(), RuntimeError> {
        let connected = self
            .docker
            .connect_network(
                network,
                NetworkConnectRequest {
                    container: container.to_owned(),
                    endpoint_config: Some(EndpointSettings {
                        aliases: Some(aliases),
                        ..Default::default()
                    }),
                },
            )
            .await;
        match connected {
            Err(error) if is_connected_already(&error) => Ok(()),
            other => Ok(other?),
        }
    }

    pub(super) async fn stack_statuses(
        &self,
        id: DeploymentId,
    ) -> Result<Vec<ServiceStatus>, RuntimeError> {
        let main = self.main_container(id);
        let mut statuses = Vec::new();
        for name in self.stack_containers(id).await? {
            let Some(container) = optional(self.docker.inspect_container(&name, None).await)?
            else {
                continue;
            };
            statuses.push(ServiceStatus {
                name: label(&container, SERVICE_LABEL)
                    .cloned()
                    .unwrap_or_default(),
                state: service_state(&container),
                is_main: name == main,
                keeps_data: container.mounts.as_ref().is_some_and(|mounts| {
                    mounts
                        .iter()
                        .any(|mount| is_named_volume(mount.name.as_deref(), &self.instance))
                }),
                restarts: container.restart_count.unwrap_or_default(),
            });
        }
        statuses.sort_by(|first, second| {
            (!first.is_main, &first.name).cmp(&(!second.is_main, &second.name))
        });
        Ok(statuses)
    }

    pub(super) async fn remove_deployment(&self, id: DeploymentId) -> Result<(), RuntimeError> {
        let main = self.main_container(id);
        self.stop(&main, STOP_TIMEOUT_SECONDS).await?;
        self.remove(&main).await?;
        self.remove_all(&self.deployment_containers(id).await?)
            .await?;
        self.remove_stack_network(&self.stack_network(id)).await
    }

    pub(super) async fn remove_created_by(&self, id: DeploymentId) -> Result<(), RuntimeError> {
        let created = self
            .list_names(&[("label", vec![format!("{CREATED_BY_LABEL}={id}")])])
            .await?;
        self.remove_all(&created).await
    }

    pub(super) async fn remove_data_except(
        &self,
        id: ApplicationId,
        kept: &[String],
    ) -> Result<(), RuntimeError> {
        let mut containers = self
            .list_names(&[(
                "label",
                vec![
                    format!("{APPLICATION_LABEL}={id}"),
                    format!("{ROLE_LABEL}={DATA_ROLE}"),
                ],
            )])
            .await?;
        let kept: Vec<String> = kept
            .iter()
            .map(|name| self.resource_name(&format!("data-{id}-{name}")))
            .collect();
        containers.retain(|container| !kept.contains(container));
        self.remove_all(&containers).await
    }

    async fn remove_all(&self, containers: &[String]) -> Result<(), RuntimeError> {
        try_join_all(containers.iter().map(|name| async move {
            self.stop(name, DATA_STOP_TIMEOUT_SECONDS).await?;
            self.remove(name).await
        }))
        .await?;
        Ok(())
    }

    pub(super) async fn remove_unused_networks(
        &self,
        live: &[DeploymentId],
    ) -> Result<(), RuntimeError> {
        let filters = HashMap::from([(
            "label",
            vec![
                format!("{INSTANCE_LABEL}={}", self.instance),
                DEPLOYMENT_LABEL.to_owned(),
            ],
        )]);
        let options = ListNetworksOptionsBuilder::new().filters(&filters).build();
        let live: Vec<String> = live.iter().map(|id| self.stack_network(*id)).collect();
        for network in self.docker.list_networks(Some(options)).await? {
            if let Some(name) = network.name.filter(|name| !live.contains(name)) {
                self.remove_stack_network(&name).await?;
            }
        }
        Ok(())
    }

    async fn remove_stack_network(&self, network: &str) -> Result<(), RuntimeError> {
        if optional(self.docker.inspect_network(network, None).await)?.is_none() {
            return Ok(());
        }
        let connected = self
            .list_names(&[("network", vec![network.to_owned()])])
            .await?;
        for container in connected {
            optional(
                self.docker
                    .disconnect_network(
                        network,
                        NetworkDisconnectRequest {
                            container,
                            force: Some(true),
                        },
                    )
                    .await,
            )?;
        }
        optional(self.docker.remove_network(network).await)?;
        Ok(())
    }
}

fn label<'a>(container: &'a ContainerInspectResponse, name: &str) -> Option<&'a String> {
    container.config.as_ref()?.labels.as_ref()?.get(name)
}

fn is_named_volume(name: Option<&str>, instance: &str) -> bool {
    name.is_some_and(|name| name.starts_with(&format!("{instance}-volume-")))
}

fn service_state(container: &ContainerInspectResponse) -> ServiceState {
    let Some(state) = &container.state else {
        return ServiceState::Crashed;
    };
    let is_running = state.running == Some(true) && state.restarting != Some(true);
    if is_running {
        return match state.health.as_ref().and_then(|health| health.status) {
            Some(HealthStatusEnum::STARTING) => ServiceState::Starting,
            Some(HealthStatusEnum::HEALTHY) => ServiceState::Healthy,
            Some(HealthStatusEnum::UNHEALTHY) => ServiceState::Unhealthy,
            _ => ServiceState::Running,
        };
    }
    let restarts_itself = container
        .host_config
        .as_ref()
        .and_then(|config| config.restart_policy.as_ref())
        .is_some_and(|policy| policy.name == Some(RestartPolicyNameEnum::UNLESS_STOPPED));
    if state.exit_code == Some(0) && !restarts_itself {
        ServiceState::Finished
    } else {
        ServiceState::Crashed
    }
}

fn revision(service: &StackService) -> String {
    let definition = format!(
        "{:?}|{}|{:?}|{}|{}",
        service.service, service.image_id, service.limits, service.port, service.is_main
    );
    hex::encode(Sha256::digest(definition))
}

fn health_config(check: &HealthCheck) -> HealthConfig {
    let nanoseconds = |duration: Option<Duration>| {
        duration.and_then(|duration| i64::try_from(duration.as_nanos()).ok())
    };
    HealthConfig {
        test: Some(check.test.clone()),
        interval: nanoseconds(check.interval),
        timeout: nanoseconds(check.timeout),
        start_period: nanoseconds(check.start_period),
        start_interval: nanoseconds(check.start_interval),
        retries: check.retries.map(i64::from),
    }
}

fn image_unavailable() -> Failure {
    Failure::permanent(
        "image_unavailable",
        "An image from the Compose file could not be downloaded. Check its name and tag. Private images are not supported.",
    )
}
