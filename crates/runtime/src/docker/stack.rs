use std::{collections::HashMap, time::Duration};

use bollard::{
    auth::DockerCredentials,
    models::{
        ContainerCreateBody, ContainerInspectResponse, DeviceMapping, EndpointSettings,
        HealthConfig, HealthStatusEnum, HostConfig, HostConfigCgroupnsModeEnum, Mount,
        MountBindOptions, MountType, MountVolumeOptions, MountVolumeOptionsDriverConfig,
        NetworkConnectRequest, NetworkDisconnectRequest, NetworkingConfig, ResourcesUlimits,
        RestartPolicyNameEnum,
    },
    query_parameters::{
        CreateImageOptionsBuilder, InspectImageOptions, ListContainersOptionsBuilder,
        ListNetworksOptionsBuilder,
    },
};
use deply_compose::{HealthCheck, Mount as ComposeMount, MountSource, Options, Service};
use deply_core::{ApplicationId, DeploymentId, Failure};
use futures_util::{TryStreamExt, future::try_join_all};
use sha2::{Digest, Sha256};
use tokio::time::timeout;

use super::{
    APPLICATION_ROLE, BYTES_PER_MEGABYTE, DEPLOYMENT_LABEL, DockerRuntime, INSTANCE_LABEL,
    PIDS_LIMIT, REVISION_LABEL, ROLE_LABEL, STOP_TIMEOUT_SECONDS, is_connected_already, optional,
    rotated_logs,
};
use crate::{
    ContainerRuntime, DATABASE_SERVICE, RuntimeError, ServiceState, ServiceStatus, StackService,
    network_name,
};

const DATA_ROLE: &str = "data";
const APPLICATION_LABEL: &str = "deply.application";
const CREATED_BY_LABEL: &str = "deply.created-by";
pub const SERVICE_LABEL: &str = "deply.service";
pub const HIDDEN_LABEL: &str = "deply.hidden";
const WRITES_LABEL: &str = "deply.writes.";
const DOCKER_SOCKETS: [&str; 2] = ["/var/run/docker.sock", "/run/docker.sock"];
const HOME_NETWORK_PRIORITY: i64 = 1;
const DATA_STOP_TIMEOUT_SECONDS: i32 = 60;
const PULL_TIMEOUT: Duration = Duration::from_mins(15);
const CAPABILITIES: [&str; 5] = ["CHOWN", "DAC_OVERRIDE", "FOWNER", "SETGID", "SETUID"];

impl DockerRuntime {
    pub(super) fn stack_network(&self, id: DeploymentId) -> String {
        self.resource_name(&format!("stack-{id}"))
    }

    pub(super) fn volume_name(&self, id: ApplicationId, volume: &str) -> String {
        self.resource_name(&format!("volume-{id}-{volume}"))
    }

    fn service_container(&self, service: &StackService) -> String {
        let name = &service.service.name;
        if service.is_persistent() {
            self.data_host(service.application_id, name)
        } else if service.is_main {
            self.main_container(service.deployment_id)
        } else {
            self.stack_host(service.deployment_id, name)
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
        let has_service = || SERVICE_LABEL.to_owned();
        let mut names = self
            .list_names(&[
                ("network", vec![self.stack_network(id)]),
                ("label", vec![has_service()]),
            ])
            .await?;
        for owner in [DEPLOYMENT_LABEL, CREATED_BY_LABEL] {
            let labels = vec![format!("{owner}={id}"), has_service()];
            names.extend(self.list_names(&[("label", labels)]).await?);
        }
        names.sort();
        names.dedup();
        Ok(names)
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

    pub(super) async fn pull(
        &self,
        reference: &str,
        credentials: Option<DockerCredentials>,
    ) -> Result<String, Failure> {
        let is_pinned = reference.contains('@');
        if !is_pinned || self.find_image(reference).await?.is_none() {
            let options = CreateImageOptionsBuilder::new()
                .from_image(reference)
                .build();
            self.within_disk_space(async {
                let pulled = timeout(
                    PULL_TIMEOUT,
                    self.docker
                        .create_image(Some(options), None, credentials)
                        .try_for_each(|_| async { Ok(()) }),
                )
                .await;
                if matches!(pulled, Ok(Ok(()))) {
                    return Ok(());
                }
                tracing::warn!(?pulled, "an image could not be downloaded");
                Err(image_unavailable())
            })
            .await?;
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
        let written = self.written_sources(service);
        let mut users = Vec::new();
        for source in &written {
            let label = format!(
                "{WRITES_LABEL}{}={source}",
                hex::encode(Sha256::digest(source))
            );
            users.extend(self.list_names(&[("label", vec![label])]).await?);
        }
        let volumes = volume_names(&service.service, |volume| {
            self.volume_name(service.application_id, volume)
        });
        if !volumes.is_empty() {
            users.extend(self.list_names(&[("volume", volumes)]).await?);
        }
        let mut current = self.deployment_containers(service.deployment_id).await?;
        current.extend(
            kept.iter()
                .map(|name| self.data_host(service.application_id, name)),
        );
        for user in users.iter().filter(|user| !current.contains(user)) {
            self.stop(user, DATA_STOP_TIMEOUT_SECONDS).await?;
        }
        Ok(())
    }

    fn written_sources(&self, service: &StackService) -> Vec<String> {
        service
            .service
            .mounts
            .iter()
            .filter(|mount| mount.holds_data)
            .map(|mount| match &mount.source {
                MountSource::Volume(volume) => {
                    self.volume_name(service.application_id, &volume.name)
                }
                MountSource::SharedVolume(name) => name.clone(),
                MountSource::Repository(path) => {
                    format!("{}/{path}", self.files_volume(service.application_id))
                }
                MountSource::Server(path) => path.clone(),
            })
            .collect()
    }

    fn mount(&self, service: &StackService, mount: &ComposeMount) -> Mount {
        let mut volume_options = MountVolumeOptions::default();
        let mut bind_options = None;
        let source = match &mount.source {
            MountSource::Volume(volume) => {
                if volume.driver.is_some() || !volume.driver_options.is_empty() {
                    volume_options.driver_config = Some(MountVolumeOptionsDriverConfig {
                        name: Some(volume.driver.clone().unwrap_or_else(|| "local".to_owned())),
                        options: Some(volume.driver_options.clone().into_iter().collect()),
                    });
                }
                self.volume_name(service.application_id, &volume.name)
            }
            MountSource::SharedVolume(name) => name.clone(),
            MountSource::Repository(path) => {
                volume_options.no_copy = Some(true);
                volume_options.subpath = Some(path.clone()).filter(|path| !path.is_empty());
                self.files_volume(service.application_id)
            }
            MountSource::Server(path) => {
                bind_options = Some(MountBindOptions {
                    create_mountpoint: Some(true),
                    ..Default::default()
                });
                self.server_path(path)
            }
        };
        Mount {
            typ: Some(if bind_options.is_some() {
                MountType::BIND
            } else {
                MountType::VOLUME
            }),
            source: Some(source),
            target: Some(mount.path.clone()),
            read_only: Some(mount.is_read_only),
            volume_options: bind_options.is_none().then_some(volume_options),
            bind_options,
            ..Default::default()
        }
    }

    fn server_path(&self, path: &str) -> String {
        if self.is_rootless && DOCKER_SOCKETS.contains(&path) {
            return self.socket.to_string_lossy().into_owned();
        }
        match (path.strip_prefix('~'), std::env::home_dir()) {
            (Some(rest), Some(home)) => format!("{}{rest}", home.display()),
            _ => path.to_owned(),
        }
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
        let home = self.home_network(service);
        for network in self.joined_networks(service) {
            self.ensure_network(&network).await?;
        }

        let revision = revision(service);
        let existing = optional(self.docker.inspect_container(&name, None).await)?;
        let joins_networks = own_namespace(service).is_none();
        let starts_alone = joins_networks && self.starts_alone(service);
        let current =
            existing.filter(|container| label(container, REVISION_LABEL) == Some(&revision));
        if let Some(container) = current {
            if starts_alone && !is_running(&container) {
                self.leave_networks(&name, &container, &home).await?;
            }
        } else {
            self.stop(&name, DATA_STOP_TIMEOUT_SECONDS).await?;
            self.remove(&name).await?;
            self.create(&name, self.service_body(service, &home, revision))
                .await?;
            self.write_contents(&name, &service.service.contents)
                .await?;
        }
        if joins_networks && !starts_alone {
            self.join_networks(&name, service).await?;
        }
        self.docker.start_container(&name, None).await?;
        if starts_alone {
            self.join_networks(&name, service).await?;
        }
        Ok(())
    }

    pub(super) async fn repair_stack_service(
        &self,
        service: &StackService,
    ) -> Result<(), RuntimeError> {
        if own_namespace(service).is_some() || !self.starts_alone(service) {
            return Ok(());
        }
        let name = self.service_container(service);
        let home = self.home_network(service);
        let Some(container) = optional(self.docker.inspect_container(&name, None).await)? else {
            return Ok(());
        };
        let address = container
            .network_settings
            .as_ref()
            .and_then(|settings| settings.networks.as_ref())
            .and_then(|networks| networks.get(&home))
            .and_then(|network| network.ip_address.as_deref());
        if !is_running(&container) || self.first_address(&name).await?.as_deref() == address {
            return Ok(());
        }
        self.stop(&name, DATA_STOP_TIMEOUT_SECONDS).await?;
        self.leave_networks(&name, &container, &home).await?;
        self.docker.start_container(&name, None).await?;
        self.join_networks(&name, service).await
    }

    fn data_network(&self, id: ApplicationId) -> String {
        self.resource_name(&format!("data-{id}"))
    }

    fn home_network(&self, service: &StackService) -> String {
        if service.is_persistent() {
            self.data_network(service.application_id)
        } else {
            self.stack_network(service.deployment_id)
        }
    }

    fn joined_networks(&self, service: &StackService) -> Vec<String> {
        let mut networks = Vec::new();
        if service.has_data_services {
            networks.push(self.data_network(service.application_id));
        }
        if self.uses_shared_network(service) {
            networks.push(self.application_network(service.application_id));
        }
        networks
    }

    fn uses_shared_network(&self, service: &StackService) -> bool {
        service.is_main || service.has_address || self.uses_managed_database(service)
    }

    fn uses_managed_database(&self, service: &StackService) -> bool {
        let managed_database = self.resource_name(DATABASE_SERVICE);
        service
            .service
            .environment
            .values()
            .any(|value| value.contains(&managed_database))
    }

    fn starts_alone(&self, service: &StackService) -> bool {
        service.is_persistent() && !self.uses_managed_database(service)
    }

    async fn leave_networks(
        &self,
        name: &str,
        container: &ContainerInspectResponse,
        home: &str,
    ) -> Result<(), RuntimeError> {
        let networks = container
            .network_settings
            .as_ref()
            .and_then(|settings| settings.networks.as_ref());
        for network in networks.into_iter().flat_map(HashMap::keys) {
            if network != home {
                let request = NetworkDisconnectRequest {
                    container: name.to_owned(),
                    force: Some(true),
                };
                optional(self.docker.disconnect_network(network, request).await)?;
            }
        }
        Ok(())
    }

    async fn join_networks(
        &self,
        container: &str,
        service: &StackService,
    ) -> Result<(), RuntimeError> {
        let shared = self.application_network(service.application_id);
        let mut networks = self.joined_networks(service);
        networks.push(self.stack_network(service.deployment_id));
        if let Some(replaced) = service.replaces.filter(|_| service.is_persistent()) {
            let network = self.stack_network(replaced);
            if optional(self.docker.inspect_network(&network, None).await)?.is_some() {
                networks.push(network);
            }
        }
        let home = self.home_network(service);
        for network in networks.iter().filter(|network| **network != home) {
            let aliases = if *network == shared {
                vec![network_name(container)]
            } else {
                Vec::new()
            };
            self.join(container, network, aliases).await?;
        }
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
        labels.extend(
            self.written_sources(stack_service)
                .into_iter()
                .map(|source| {
                    let key = hex::encode(Sha256::digest(&source));
                    (format!("{WRITES_LABEL}{key}"), source)
                }),
        );
        let mut environment: Vec<String> = service
            .environment
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        if stack_service.is_main && !service.environment.contains_key("PORT") {
            environment.push(format!("PORT={}", stack_service.port));
        }
        let namespace = own_namespace(stack_service);
        let is_shared = namespace.is_some();
        let options = &service.options;
        ContainerCreateBody {
            image: Some(stack_service.image_id.clone()),
            entrypoint: service.entrypoint.clone(),
            cmd: service.command.clone(),
            env: Some(environment),
            hostname: service.hostname.clone().filter(|_| !is_shared),
            domainname: options.domain.clone().filter(|_| !is_shared),
            user: service.user.clone(),
            working_dir: service.working_directory.clone(),
            tty: Some(options.has_terminal),
            open_stdin: Some(options.keeps_input_open),
            stop_signal: options.stop_signal.clone(),
            healthcheck: service.health_check.as_ref().map(health_config),
            labels: Some(labels),
            networking_config: (!is_shared).then(|| NetworkingConfig {
                endpoints_config: Some(HashMap::from([(
                    network.to_owned(),
                    EndpointSettings {
                        aliases: Some(service.aliases.clone()),
                        gw_priority: Some(HOME_NETWORK_PRIORITY),
                        ..Default::default()
                    },
                )])),
            }),
            host_config: Some(HostConfig {
                network_mode: Some(namespace.unwrap_or_else(|| network.to_owned())),
                ..self.host_config(stack_service)
            }),
            ..Default::default()
        }
    }

    fn host_config(&self, stack_service: &StackService) -> HostConfig {
        let service = &stack_service.service;
        let options = &service.options;
        let memory = i64::from(stack_service.limits.memory_mb) * BYTES_PER_MEGABYTE;
        let (dropped, added) = capabilities(options);
        let shares_network = own_namespace(stack_service).is_some();
        let list = |values: &Vec<String>| {
            Some(values.clone()).filter(|values| !values.is_empty() && !shares_network)
        };
        let namespace = |mode: &Option<String>| {
            mode.as_deref()
                .map(|mode| container_namespace(stack_service, mode))
        };
        HostConfig {
            mounts: Some(
                service
                    .mounts
                    .iter()
                    .map(|mount| self.mount(stack_service, mount))
                    .collect(),
            ),
            memory: Some(memory),
            memory_swap: Some(memory),
            nano_cpus: Some(self.nano_cpus(stack_service.limits)),
            pids_limit: Some(PIDS_LIMIT),
            privileged: Some(options.is_privileged),
            cap_drop: Some(dropped),
            cap_add: Some(added),
            security_opt: Some(options.security.clone().unwrap_or_else(|| {
                if options.is_privileged {
                    Vec::new()
                } else {
                    vec!["no-new-privileges".to_owned()]
                }
            })),
            readonly_rootfs: Some(options.is_read_only && service.contents.is_empty()),
            devices: Some(
                options
                    .devices
                    .iter()
                    .map(|device| mapping(device))
                    .collect(),
            ),
            group_add: Some(options.groups.clone()),
            dns: list(&options.dns),
            dns_search: list(&options.dns_search),
            dns_options: list(&options.dns_options),
            extra_hosts: list(&options.extra_hosts),
            sysctls: Some(options.kernel_settings.clone().into_iter().collect()),
            tmpfs: Some(options.temporary_directories.clone().into_iter().collect()),
            ulimits: Some(
                options
                    .limits
                    .iter()
                    .map(|limit| ResourcesUlimits {
                        name: Some(limit.name.clone()),
                        soft: Some(limit.soft),
                        hard: Some(limit.hard),
                    })
                    .collect(),
            ),
            shm_size: options.shared_memory,
            pid_mode: namespace(&options.pid),
            ipc_mode: namespace(&options.ipc),
            uts_mode: options.uts.clone(),
            userns_mode: options.user_namespace.clone(),
            cgroupns_mode: match options.cgroup.as_deref() {
                Some("host") => Some(HostConfigCgroupnsModeEnum::HOST),
                Some("private") => Some(HostConfigCgroupnsModeEnum::PRIVATE),
                _ => None,
            },
            runtime: options.runtime.clone(),
            init: Some(options.init.unwrap_or(true) && options.pid.is_none()),
            log_config: Some(rotated_logs()),
            ..Default::default()
        }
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
                keeps_data: container
                    .config
                    .as_ref()
                    .and_then(|config| config.labels.as_ref())
                    .is_some_and(|labels| labels.keys().any(|key| key.starts_with(WRITES_LABEL))),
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
        self.remove_network(&self.stack_network(id)).await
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

    pub(super) async fn remove_everything_of(
        &self,
        id: ApplicationId,
        live: Option<DeploymentId>,
    ) -> Result<(), RuntimeError> {
        if let Some(live) = live {
            self.remove_deployment(live).await?;
        }
        let network = self.application_network(id);
        let volumes = self.application_volumes(id).await?;
        let mut containers = self
            .list_names(&[
                ("network", vec![network.clone()]),
                ("label", vec![format!("{ROLE_LABEL}={APPLICATION_ROLE}")]),
            ])
            .await?;
        let owned = vec![format!("{APPLICATION_LABEL}={id}")];
        containers.extend(self.list_names(&[("label", owned)]).await?);
        if !volumes.is_empty() {
            containers.extend(self.list_names(&[("volume", volumes.clone())]).await?);
        }
        containers.sort();
        containers.dedup();
        self.remove_all(&containers).await?;
        for volume in &volumes {
            self.remove_volume(volume).await?;
        }
        self.remove_network(&self.data_network(id)).await?;
        self.remove_network(&network).await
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
                self.remove_network(&name).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn remove_network(&self, network: &str) -> Result<(), RuntimeError> {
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

fn is_running(container: &ContainerInspectResponse) -> bool {
    container
        .state
        .as_ref()
        .is_some_and(|state| state.running == Some(true) && state.restarting != Some(true))
}

fn service_state(container: &ContainerInspectResponse) -> ServiceState {
    let Some(state) = &container.state else {
        return ServiceState::Crashed;
    };
    if is_running(container) {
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

fn own_namespace(service: &StackService) -> Option<String> {
    if service.is_main || service.has_address {
        return None;
    }
    let mode = service.service.options.network.as_deref()?;
    let is_shared = matches!(mode, "host" | "none")
        || mode.starts_with("service:")
        || mode.starts_with("container:");
    is_shared.then(|| container_namespace(service, mode))
}

fn container_namespace(service: &StackService, mode: &str) -> String {
    let container = mode
        .strip_prefix("service:")
        .and_then(|name| service.containers.get(name));
    container.map_or_else(|| mode.to_owned(), |name| format!("container:{name}"))
}

fn capabilities(options: &Options) -> (Vec<String>, Vec<String>) {
    if options.is_privileged {
        return (Vec::new(), Vec::new());
    }
    let is_dropped = |name: &str| {
        ["ALL", name].iter().any(|name| {
            options
                .dropped_capabilities
                .iter()
                .any(|dropped| dropped == name)
        })
    };
    let mut added = options.added_capabilities.clone();
    added.extend(
        CAPABILITIES
            .iter()
            .filter(|name| !is_dropped(name))
            .map(|name| (*name).to_owned()),
    );
    added.sort();
    added.dedup();
    (vec!["ALL".to_owned()], added)
}

fn mapping(device: &str) -> DeviceMapping {
    let mut parts = device.split(':').map(str::to_owned);
    let source = parts.next().unwrap_or_default();
    let mut part = |default: &str| {
        parts
            .next()
            .filter(|part| !part.is_empty())
            .unwrap_or_else(|| default.to_owned())
    };
    DeviceMapping {
        path_in_container: Some(part(&source)),
        cgroup_permissions: Some(part("rwm")),
        path_on_host: Some(source),
    }
}

fn volume_names(service: &Service, name: impl Fn(&str) -> String) -> Vec<String> {
    service
        .mounts
        .iter()
        .filter_map(|mount| match &mount.source {
            MountSource::Volume(volume) => Some(name(&volume.name)),
            _ => None,
        })
        .collect()
}

fn revision(service: &StackService) -> String {
    let shares_a_namespace = [
        &service.service.options.network,
        &service.service.options.pid,
        &service.service.options.ipc,
    ]
    .iter()
    .any(|mode| mode.is_some());
    let deployment = shares_a_namespace.then_some(service.deployment_id);
    let contents: Vec<&str> = service
        .service
        .contents
        .iter()
        .map(|content| content.text.as_str())
        .collect();
    let definition = format!(
        "{:?}|{}|{:?}|{}|{}|{}|{}|{contents:?}|{deployment:?}",
        service.service,
        service.image_id,
        service.limits,
        service.port,
        service.is_main,
        service.has_address,
        service.files_revision,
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
        "An image from the Compose file could not be downloaded. Check its name and tag. A private image needs a login in Registries.",
    )
}
