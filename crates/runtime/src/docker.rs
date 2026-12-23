mod build;
mod files;
mod images;
mod stack;
mod volumes;

use std::{collections::HashMap, future::ready, path::PathBuf, pin::pin};

use async_trait::async_trait;
use bollard::{
    API_DEFAULT_VERSION, Docker,
    container::LogOutput,
    errors::Error as DockerError,
    exec::{CreateExecOptions, StartExecResults},
    models::{
        ContainerCreateBody, ContainerUpdateBody, HostConfig, HostConfigLogConfig,
        NetworkConnectRequest, NetworkCreateRequest, NetworkDisconnectRequest, PortBinding,
        RestartPolicy, RestartPolicyNameEnum,
    },
    query_parameters::{
        CreateContainerOptionsBuilder, CreateImageOptionsBuilder, InspectImageOptions,
        ListContainersOptionsBuilder, LogsOptionsBuilder, RemoveContainerOptionsBuilder,
        StatsOptionsBuilder, StopContainerOptionsBuilder,
    },
};
use deply_compose::Build;
use deply_core::{ApplicationId, DeploymentId, Failure, ResourceLimits};
use futures_util::{
    StreamExt, TryStreamExt,
    future::try_join_all,
    stream::{once, select, select_all},
};
use stack::{HIDDEN_LABEL, SERVICE_LABEL};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, copy};

use crate::{
    ApplicationContainer, ApplicationLogLine, BuildSource, ContainerRuntime, ContainerState,
    ContainerStatus, ContainerUsage, LogStream, PlacedFile, RepositoryFile, RuntimeConfig,
    RuntimeError, ServiceContainer, ServiceStatus, StackService,
    lines::readable_line,
    registries::{RegistryLogin, credentials_for},
    secrets::HiddenValues,
};

const REQUEST_TIMEOUT_SECONDS: u64 = 300;
const STOP_TIMEOUT_SECONDS: i32 = 10;
const APPLICATION_ROLE: &str = "app";
const PIDS_LIMIT: i64 = 512;
const APPLICATION_LOG_TAIL: &str = "100";
const FOLLOWED_LOG_TAIL: &str = "500";
const BYTES_PER_MEGABYTE: i64 = 1024 * 1024;
const NANO_CPUS_PER_MILLI: i64 = 1_000_000;
const NANO_CPUS_PER_CORE: i64 = 1_000_000_000;
const TEMPORARY_DIRECTORY_OPTIONS: &str = "rw,noexec,nosuid,nodev,mode=1777";
const MAX_ERROR_BYTES: usize = 4096;
const NOT_FOUND: u16 = 404;
const FORBIDDEN: u16 = 403;
const CONFLICT: u16 = 409;
const INSTANCE_LABEL: &str = "deply.instance";
const ROLE_LABEL: &str = "deply.role";
const DEPLOYMENT_LABEL: &str = "deply.deployment";
const REVISION_LABEL: &str = "deply.revision";
const SECRETS_LABEL: &str = "deply.secrets";
const ROOTLESS_SECURITY_OPTION: &str = "name=rootless";

pub struct DockerRuntime {
    docker: Docker,
    instance: String,
    allows_rootful_docker: bool,
    is_rootless: bool,
    socket: PathBuf,
    server_nano_cpus: i64,
    data_directory: PathBuf,
    minimum_free_bytes: u64,
}

impl DockerRuntime {
    pub async fn connect(config: RuntimeConfig) -> Result<Self, RuntimeError> {
        let docker = Docker::connect_with_unix(
            &config.socket.to_string_lossy(),
            REQUEST_TIMEOUT_SECONDS,
            API_DEFAULT_VERSION,
        )?
        .negotiate_version()
        .await?;
        let info = docker.info().await?;
        let is_rootless = info
            .security_options
            .unwrap_or_default()
            .iter()
            .any(|option| option == ROOTLESS_SECURITY_OPTION);
        let server_nano_cpus = info
            .ncpu
            .map_or(i64::MAX, |cores| cores.saturating_mul(NANO_CPUS_PER_CORE));
        Ok(Self {
            docker,
            instance: config.instance,
            allows_rootful_docker: config.allows_rootful_docker,
            is_rootless,
            socket: config.socket,
            server_nano_cpus,
            data_directory: info
                .docker_root_dir
                .unwrap_or_else(|| "/".to_owned())
                .into(),
            minimum_free_bytes: config.minimum_free_bytes,
        })
    }

    fn nano_cpus(&self, limits: ResourceLimits) -> i64 {
        (i64::from(limits.cpu_millis) * NANO_CPUS_PER_MILLI).min(self.server_nano_cpus)
    }

    fn application_network(&self, id: ApplicationId) -> String {
        format!("{}-app-{id}", self.instance)
    }

    fn main_container(&self, id: DeploymentId) -> String {
        format!("{}-app-{id}", self.instance)
    }

    fn build_container(&self, id: DeploymentId) -> String {
        self.resource_name(&format!("build-{id}"))
    }

    fn build_network(&self) -> String {
        format!("{}-build", self.instance)
    }

    fn resource_name(&self, name: &str) -> String {
        format!("{}-{name}", self.instance)
    }

    fn labels(&self, role: &str) -> HashMap<String, String> {
        HashMap::from([
            (INSTANCE_LABEL.to_owned(), self.instance.clone()),
            (ROLE_LABEL.to_owned(), role.to_owned()),
        ])
    }

    fn deployment_labels(&self, role: &str, id: DeploymentId) -> HashMap<String, String> {
        let mut labels = self.labels(role);
        labels.insert(DEPLOYMENT_LABEL.to_owned(), id.to_string());
        labels
    }

    async fn ensure_image(&self, image: &str) -> Result<(), RuntimeError> {
        if optional(
            self.docker
                .inspect_image(image, None::<InspectImageOptions>)
                .await,
        )?
        .is_some()
        {
            return Ok(());
        }
        let options = CreateImageOptionsBuilder::new().from_image(image).build();
        self.docker
            .create_image(Some(options), None, None)
            .try_for_each(|_| async { Ok(()) })
            .await?;
        Ok(())
    }

    async fn ensure_network(&self, name: &str) -> Result<(), RuntimeError> {
        self.ensure_labelled_network(name, self.labels("network"))
            .await
    }

    async fn ensure_labelled_network(
        &self,
        name: &str,
        labels: HashMap<String, String>,
    ) -> Result<(), RuntimeError> {
        if optional(self.docker.inspect_network(name, None).await)?.is_some() {
            return Ok(());
        }
        self.docker
            .create_network(NetworkCreateRequest {
                name: name.to_owned(),
                driver: Some("bridge".to_owned()),
                labels: Some(labels),
                ..Default::default()
            })
            .await?;
        Ok(())
    }

    async fn create_and_start(
        &self,
        name: &str,
        body: ContainerCreateBody,
    ) -> Result<(), RuntimeError> {
        self.create(name, body).await?;
        self.docker.start_container(name, None).await?;
        Ok(())
    }

    async fn create(&self, name: &str, body: ContainerCreateBody) -> Result<(), RuntimeError> {
        let options = CreateContainerOptionsBuilder::new().name(name).build();
        self.docker.create_container(Some(options), body).await?;
        Ok(())
    }

    async fn read_logs(
        &self,
        name: &str,
        options: LogsOptionsBuilder,
    ) -> Result<LogStream, RuntimeError> {
        let config = self.docker.inspect_container(name, None).await?.config;
        let service = config
            .as_ref()
            .and_then(|config| config.labels.as_ref()?.get(SERVICE_LABEL).cloned());
        let hidden = config.map_or_else(HiddenValues::default, |config| {
            let environment = config.env.unwrap_or_default();
            let labels = config.labels.unwrap_or_default();
            let secrets = labels.get(SECRETS_LABEL).map_or("", String::as_str);
            HiddenValues::new(
                environment
                    .iter()
                    .filter_map(|variable| variable.split_once('='))
                    .filter(|(name, _)| secrets.split(',').any(|secret| secret == *name))
                    .map(|(_, value)| value)
                    .chain(labels.get(HIDDEN_LABEL).map(String::as_str)),
            )
        });
        let options = options.stdout(true).stderr(true).timestamps(true).build();
        Ok(self
            .docker
            .logs(name, Some(options))
            .map_err(RuntimeError::from)
            .try_filter_map(move |record| {
                let mut line = log_line(&record.into_bytes(), &hidden);
                if let (Some(line), Some(service)) = (&mut line, &service) {
                    line.message = format!("{service} | {}", line.message);
                }
                ready(Ok(line))
            })
            .boxed())
    }

    async fn with_stack(&self, id: DeploymentId) -> Result<Vec<String>, RuntimeError> {
        let main = self.main_container(id);
        let mut names = self.stack_containers(id).await?;
        if names.is_empty() {
            names.push(main);
        } else {
            names.sort_by_key(|name| *name != main);
        }
        Ok(names)
    }

    async fn stop(&self, name: &str, seconds: i32) -> Result<(), RuntimeError> {
        let options = StopContainerOptionsBuilder::new().t(seconds).build();
        optional(self.docker.stop_container(name, Some(options)).await)?;
        Ok(())
    }

    async fn status(&self, name: &str) -> Result<ContainerStatus, RuntimeError> {
        let inspected = optional(self.docker.inspect_container(name, None).await)?;
        let restarts = inspected
            .as_ref()
            .and_then(|container| container.restart_count)
            .unwrap_or_default();
        let Some(state) = inspected.and_then(|container| container.state) else {
            return Ok(ContainerStatus {
                state: ContainerState::Missing,
                started_at: None,
                restarts,
            });
        };
        let is_running = state.running.unwrap_or(false) && !state.restarting.unwrap_or(false);
        Ok(ContainerStatus {
            state: if is_running {
                ContainerState::Running
            } else {
                ContainerState::Exited {
                    code: state.exit_code.unwrap_or_default(),
                }
            },
            started_at: state.started_at.filter(|_| is_running),
            restarts,
        })
    }

    async fn usage(&self, name: &str) -> Result<Option<ContainerUsage>, RuntimeError> {
        let options = StatsOptionsBuilder::new()
            .stream(false)
            .one_shot(true)
            .build();
        let mut stats = pin!(self.docker.stats(name, Some(options)));
        let Some(stats) = stats.next().await.transpose()? else {
            return Ok(None);
        };
        let cpu_nanoseconds = stats
            .cpu_stats
            .and_then(|cpu| cpu.cpu_usage)
            .and_then(|usage| usage.total_usage);
        let memory_bytes = stats.memory_stats.and_then(|memory| {
            let reclaimable = memory
                .stats
                .and_then(|details| details.get("inactive_file").copied())
                .unwrap_or_default();
            memory.usage.map(|usage| usage.saturating_sub(reclaimable))
        });
        Ok(cpu_nanoseconds
            .zip(memory_bytes)
            .map(|(cpu_nanoseconds, memory_bytes)| ContainerUsage {
                cpu_nanoseconds,
                memory_bytes,
            }))
    }

    async fn remove(&self, name: &str) -> Result<(), RuntimeError> {
        let options = RemoveContainerOptionsBuilder::new()
            .force(true)
            .v(true)
            .build();
        optional(self.docker.remove_container(name, Some(options)).await)?;
        Ok(())
    }
}

#[async_trait]
impl ContainerRuntime for DockerRuntime {
    async fn prepare(&self) -> Result<(), RuntimeError> {
        if !self.is_rootless {
            if !self.allows_rootful_docker {
                return Err(RuntimeError::RootfulDocker);
            }
            tracing::warn!("Docker runs as root; use this only for development");
        }
        self.resume_interrupted().await?;
        self.ensure_network(&self.build_network()).await?;
        self.ensure_image(build::BUILDKIT_IMAGE).await
    }

    async fn build(
        &self,
        source: &BuildSource,
        build: &Build,
        tag: &str,
        logins: &[RegistryLogin],
    ) -> Result<String, Failure> {
        build::image(self, source, build, tag, logins).await
    }

    async fn read_first_file(
        &self,
        source: &BuildSource,
        paths: &[&str],
    ) -> Result<Option<RepositoryFile>, Failure> {
        build::first_file(self, source, paths).await
    }

    async fn place_files(
        &self,
        source: &BuildSource,
        application_id: ApplicationId,
        paths: &[String],
    ) -> Result<Vec<PlacedFile>, Failure> {
        self.copy_repository_files(source, application_id, paths)
            .await
    }

    async fn pull_image(
        &self,
        reference: &str,
        logins: &[RegistryLogin],
    ) -> Result<String, Failure> {
        self.pull(reference, credentials_for(logins, reference))
            .await
    }

    async fn declared_volumes(&self, image_id: &str) -> Result<Vec<String>, RuntimeError> {
        self.image_volumes(image_id).await
    }

    async fn release_volumes(
        &self,
        service: &StackService,
        kept: &[String],
    ) -> Result<(), RuntimeError> {
        self.stop_other_users(service, kept).await
    }

    async fn start_service(&self, service: &StackService) -> Result<(), RuntimeError> {
        self.ensure_stack_service(service).await
    }

    async fn repair_service(&self, service: &StackService) -> Result<(), RuntimeError> {
        self.repair_stack_service(service).await
    }

    async fn stack_status(&self, id: DeploymentId) -> Result<Vec<ServiceStatus>, RuntimeError> {
        self.stack_statuses(id).await
    }

    async fn discard_services(&self, id: DeploymentId) -> Result<(), RuntimeError> {
        self.remove_created_by(id).await
    }

    async fn remove_unused_services(
        &self,
        id: ApplicationId,
        kept: &[String],
    ) -> Result<(), RuntimeError> {
        self.remove_data_except(id, kept).await
    }

    async fn start_application(
        &self,
        container: &ApplicationContainer,
    ) -> Result<(), RuntimeError> {
        let network = self.application_network(container.application_id);
        self.ensure_network(&network).await?;
        let name = self.application_host(container.deployment_id);
        self.remove(&name).await?;
        let memory = i64::from(container.limits.memory_mb) * BYTES_PER_MEGABYTE;
        let environment = container
            .environment
            .iter()
            .map(|variable| format!("{}={}", variable.name, variable.value))
            .chain([format!("PORT={}", container.port)])
            .collect();
        let secrets: Vec<&str> = container
            .environment
            .iter()
            .filter(|variable| variable.is_secret)
            .map(|variable| variable.name.as_str())
            .collect();
        let mut labels = self.deployment_labels(APPLICATION_ROLE, container.deployment_id);
        labels.insert(SECRETS_LABEL.to_owned(), secrets.join(","));
        let body = ContainerCreateBody {
            image: Some(container.image_id.clone()),
            env: Some(environment),
            labels: Some(labels),
            host_config: Some(HostConfig {
                network_mode: Some(network),
                memory: Some(memory),
                memory_swap: Some(memory),
                nano_cpus: Some(self.nano_cpus(container.limits)),
                pids_limit: Some(PIDS_LIMIT),
                cap_drop: Some(vec!["ALL".to_owned()]),
                cap_add: Some(["CHOWN", "SETGID", "SETUID"].map(str::to_owned).to_vec()),
                security_opt: Some(vec!["no-new-privileges".to_owned()]),
                init: Some(true),
                log_config: Some(rotated_logs()),
                ..Default::default()
            }),
            ..Default::default()
        };
        self.create_and_start(&name, body).await
    }

    async fn application_status(&self, id: DeploymentId) -> Result<ContainerStatus, RuntimeError> {
        self.status(&self.application_host(id)).await
    }

    async fn application_usage(
        &self,
        id: DeploymentId,
    ) -> Result<Option<ContainerUsage>, RuntimeError> {
        self.usage(&self.application_host(id)).await
    }

    async fn service_status(&self, service: &str) -> Result<ContainerStatus, RuntimeError> {
        self.status(&self.resource_name(service)).await
    }

    async fn service_usage(&self, service: &str) -> Result<Option<ContainerUsage>, RuntimeError> {
        self.usage(&self.resource_name(service)).await
    }

    async fn application_logs(
        &self,
        id: DeploymentId,
    ) -> Result<Vec<ApplicationLogLine>, RuntimeError> {
        let mut lines = Vec::new();
        for name in self.with_stack(id).await? {
            let options = LogsOptionsBuilder::new().tail(APPLICATION_LOG_TAIL);
            let logged: Vec<_> = self.read_logs(&name, options).await?.try_collect().await?;
            lines.extend(logged);
        }
        lines.sort_by_key(|line| line.at);
        Ok(lines)
    }

    async fn follow_application_logs(
        &self,
        id: DeploymentId,
        after: Option<OffsetDateTime>,
    ) -> Result<LogStream, RuntimeError> {
        let since = after.map_or(0, OffsetDateTime::unix_timestamp);
        let options = || {
            LogsOptionsBuilder::new()
                .follow(true)
                .tail(FOLLOWED_LOG_TAIL)
                .since(i32::try_from(since).unwrap_or(i32::MAX))
        };
        let names = self.with_stack(id).await?;
        let main = self.read_logs(&names[0], options()).await?;
        let mut others = Vec::new();
        for name in &names[1..] {
            others.push(self.read_logs(name, options()).await?);
        }
        let until_main_ends = select(
            main.map(Some).chain(once(ready(None))),
            select_all(others).map(Some),
        )
        .take_while(|line| ready(line.is_some()))
        .filter_map(ready);
        Ok(until_main_ends
            .try_filter(move |line| ready(after.is_none_or(|after| line.at > after)))
            .boxed())
    }

    async fn keep_application_running(&self, id: DeploymentId) -> Result<(), RuntimeError> {
        for name in self.with_stack(id).await? {
            let is_finished = matches!(
                self.status(&name).await?.state,
                ContainerState::Exited { code: 0 }
            );
            if !is_finished {
                self.docker
                    .update_container(
                        &name,
                        ContainerUpdateBody {
                            restart_policy: Some(restart_unless_stopped()),
                            ..Default::default()
                        },
                    )
                    .await?;
            }
        }
        Ok(())
    }

    async fn stop_application(&self, id: DeploymentId) -> Result<(), RuntimeError> {
        let names = self.with_stack(id).await?;
        self.stop(&names[0], STOP_TIMEOUT_SECONDS).await?;
        try_join_all(
            names[1..]
                .iter()
                .map(|name| self.stop(name, STOP_TIMEOUT_SECONDS)),
        )
        .await?;
        Ok(())
    }

    async fn remove_build(&self, id: DeploymentId) -> Result<(), RuntimeError> {
        self.remove(&self.files_container(id)).await?;
        self.remove(&self.build_container(id)).await
    }

    async fn remove_application(&self, id: DeploymentId) -> Result<(), RuntimeError> {
        self.remove_deployment(id).await
    }

    async fn delete_application(
        &self,
        id: ApplicationId,
        live: Option<DeploymentId>,
    ) -> Result<(), RuntimeError> {
        self.remove_everything_of(id, live).await
    }

    async fn remove_leftovers(&self, live: &[DeploymentId]) -> Result<(), RuntimeError> {
        let filters = HashMap::from([(
            "label",
            vec![
                format!("{INSTANCE_LABEL}={}", self.instance),
                DEPLOYMENT_LABEL.to_owned(),
            ],
        )]);
        let options = ListContainersOptionsBuilder::new()
            .all(true)
            .filters(&filters)
            .build();
        let live_ids: Vec<String> = live.iter().map(ToString::to_string).collect();
        for container in self.docker.list_containers(Some(options)).await? {
            let is_live = container.labels.is_some_and(|labels| {
                labels
                    .get(ROLE_LABEL)
                    .is_some_and(|role| role == APPLICATION_ROLE)
                    && labels
                        .get(DEPLOYMENT_LABEL)
                        .is_some_and(|id| live_ids.contains(id))
            });
            if let (false, Some(id)) = (is_live, container.id) {
                self.remove(&id).await?;
            }
        }
        self.remove_unused_networks(live).await
    }

    async fn remove_unused_images(
        &self,
        used: &[String],
        replaced: &[String],
    ) -> Result<(), RuntimeError> {
        self.remove_images_except(used, replaced).await
    }

    async fn back_up_volumes(
        &self,
        id: ApplicationId,
        volumes: &[String],
        output: &mut (dyn AsyncWrite + Send + Unpin),
    ) -> Result<(), RuntimeError> {
        self.read_volumes(id, volumes, output).await
    }

    async fn restore_volumes(
        &self,
        id: ApplicationId,
        volumes: &[String],
        input: &mut (dyn AsyncRead + Send + Unpin),
    ) -> Result<(), RuntimeError> {
        self.replace_volumes(id, volumes, input).await
    }

    async fn ensure_service(&self, service: &ServiceContainer) -> Result<(), RuntimeError> {
        let name = self.resource_name(&service.name);
        let port_bindings: HashMap<String, Option<Vec<PortBinding>>> = service
            .ports
            .iter()
            .map(|published| {
                let binding = PortBinding {
                    host_ip: Some(published.address.to_string()),
                    host_port: Some(published.port.to_string()),
                };
                (
                    format!("{}/tcp", published.container_port),
                    Some(vec![binding]),
                )
            })
            .collect();
        let ports: Vec<String> = service
            .ports
            .iter()
            .map(|published| {
                format!(
                    "{}:{}:{}",
                    published.address, published.port, published.container_port
                )
            })
            .collect();
        let mut revision = format!(
            "{}|{}|{}",
            service.image,
            service.command.join(" "),
            ports.join(" ")
        );
        let host_directory = service
            .host_directory
            .as_ref()
            .map(|(directory, path)| format!("{}:{path}", directory.display()));
        if let Some(directory) = &host_directory {
            revision = format!("{revision}|{directory}");
        }
        let existing = optional(self.docker.inspect_container(&name, None).await)?;
        if let Some(container) = existing {
            let is_current = container
                .config
                .and_then(|config| config.labels)
                .and_then(|labels| labels.get(REVISION_LABEL).cloned())
                .is_some_and(|existing| existing == revision);
            if is_current {
                self.docker.start_container(&name, None).await?;
                return Ok(());
            }
            self.remove(&name).await?;
        }
        self.ensure_image(service.image).await?;
        self.ensure_network(&name).await?;
        let mut labels = self.labels(&service.name);
        labels.insert(REVISION_LABEL.to_owned(), revision);
        let memory = service
            .limits
            .map(|limits| i64::from(limits.memory_mb) * BYTES_PER_MEGABYTE);
        let body = ContainerCreateBody {
            image: Some(service.image.to_owned()),
            cmd: Some(service.command.clone()),
            env: Some(service.environment.clone()),
            user: service.user.map(str::to_owned),
            labels: Some(labels),
            exposed_ports: Some(port_bindings.keys().cloned().collect()),
            host_config: Some(HostConfig {
                network_mode: Some(name.clone()),
                binds: Some(
                    service
                        .volumes
                        .iter()
                        .map(|(volume, path)| format!("{}:{path}", self.resource_name(volume)))
                        .chain(host_directory)
                        .collect(),
                ),
                tmpfs: Some(
                    service
                        .temporary_directories
                        .iter()
                        .map(|path| ((*path).to_owned(), TEMPORARY_DIRECTORY_OPTIONS.to_owned()))
                        .collect(),
                ),
                memory,
                memory_swap: memory,
                nano_cpus: service.limits.map(|limits| self.nano_cpus(limits)),
                pids_limit: Some(PIDS_LIMIT),
                port_bindings: Some(port_bindings),
                cap_drop: Some(vec!["ALL".to_owned()]),
                cap_add: Some(service.capabilities.clone()),
                security_opt: Some(vec!["no-new-privileges".to_owned()]),
                readonly_rootfs: Some(true),
                restart_policy: Some(restart_unless_stopped()),
                log_config: Some(rotated_logs()),
                ..Default::default()
            }),
            ..Default::default()
        };
        self.create_and_start(&name, body).await
    }

    async fn delete_service(&self, service: &str) -> Result<(), RuntimeError> {
        let name = self.resource_name(service);
        self.remove(&name).await?;
        self.remove_volume(&name).await?;
        self.remove_network(&name).await
    }

    async fn connect_service(
        &self,
        service: &str,
        application_id: ApplicationId,
    ) -> Result<(), RuntimeError> {
        let network = self.application_network(application_id);
        self.ensure_network(&network).await?;
        let connected = self
            .docker
            .connect_network(
                &network,
                NetworkConnectRequest {
                    container: self.resource_name(service),
                    ..Default::default()
                },
            )
            .await;
        match connected {
            Err(error) if is_connected_already(&error) => Ok(()),
            other => Ok(other?),
        }
    }

    async fn disconnect_service(
        &self,
        service: &str,
        application_id: ApplicationId,
    ) -> Result<(), RuntimeError> {
        let network = self.application_network(application_id);
        let disconnected = self
            .docker
            .disconnect_network(
                &network,
                NetworkDisconnectRequest {
                    container: self.resource_name(service),
                    force: Some(true),
                },
            )
            .await;
        match disconnected {
            Err(DockerError::DockerResponseServerError { message, .. })
                if message.contains("is not connected") =>
            {
                Ok(())
            }
            other => {
                optional(other)?;
                Ok(())
            }
        }
    }

    async fn execute(
        &self,
        service: &str,
        command: &[&str],
        input: &mut (dyn AsyncRead + Send + Unpin),
        output: &mut (dyn AsyncWrite + Send + Unpin),
    ) -> Result<(), RuntimeError> {
        let container = self.resource_name(service);
        let exec = self
            .docker
            .create_exec(
                &container,
                CreateExecOptions {
                    attach_stdin: Some(true),
                    attach_stdout: Some(true),
                    attach_stderr: Some(true),
                    cmd: Some(command.to_vec()),
                    ..Default::default()
                },
            )
            .await?;
        let mut errors = String::new();
        let mut written = Ok(());
        if let StartExecResults::Attached {
            output: mut records,
            input: mut stdin,
        } = self.docker.start_exec(&exec.id, None).await?
        {
            let mut is_writing = true;
            let mut write = pin!(async {
                copy(input, &mut stdin).await?;
                stdin.shutdown().await
            });
            loop {
                tokio::select! {
                    result = &mut write, if is_writing => {
                        is_writing = false;
                        written = result;
                    }
                    record = records.next() => match record.transpose()? {
                        Some(LogOutput::StdOut { message }) => {
                            output.write_all(&message).await.map_err(DockerError::from)?;
                        }
                        Some(record) if errors.len() < MAX_ERROR_BYTES => {
                            errors.push_str(&record.to_string());
                        }
                        Some(_) => {}
                        None => break,
                    },
                }
            }
        }
        if self.docker.inspect_exec(&exec.id).await?.exit_code == Some(0) {
            Ok(written.map_err(DockerError::from)?)
        } else {
            Err(RuntimeError::CommandFailed {
                container,
                output: errors,
            })
        }
    }

    fn service_host(&self, service: &str) -> String {
        self.resource_name(service)
    }

    fn application_host(&self, id: DeploymentId) -> String {
        self.main_container(id)
    }

    fn stack_host(&self, id: DeploymentId, service: &str) -> String {
        format!("{}-{service}", self.main_container(id))
    }

    fn data_host(&self, id: ApplicationId, service: &str) -> String {
        self.resource_name(&format!("data-{id}-{service}"))
    }
}

fn is_connected_already(error: &DockerError) -> bool {
    matches!(
        error,
        DockerError::DockerResponseServerError {
            status_code: FORBIDDEN | CONFLICT,
            message,
        } if message.contains("already exists")
    )
}

fn restart_unless_stopped() -> RestartPolicy {
    RestartPolicy {
        name: Some(RestartPolicyNameEnum::UNLESS_STOPPED),
        maximum_retry_count: None,
    }
}

fn rotated_logs() -> HostConfigLogConfig {
    HostConfigLogConfig {
        typ: Some("json-file".to_owned()),
        config: Some(HashMap::from([
            ("max-size".to_owned(), "10m".to_owned()),
            ("max-file".to_owned(), "3".to_owned()),
        ])),
    }
}

fn log_line(record: &[u8], hidden: &HiddenValues) -> Option<ApplicationLogLine> {
    let separator = record.iter().position(|byte| *byte == b' ')?;
    let (at, message) = record.split_at(separator);
    Some(ApplicationLogLine {
        at: OffsetDateTime::parse(str::from_utf8(at).ok()?, &Rfc3339).ok()?,
        message: readable_line(&message[1..], hidden)?,
    })
}

fn optional<T>(result: Result<T, DockerError>) -> Result<Option<T>, DockerError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(DockerError::DockerResponseServerError {
            status_code: NOT_FOUND,
            ..
        }) => Ok(None),
        Err(error) => Err(error),
    }
}
