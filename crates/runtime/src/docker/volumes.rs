use std::collections::HashMap;

use bollard::{
    models::{ContainerCreateBody, HostConfig, Mount, MountType},
    query_parameters::{ListVolumesOptionsBuilder, RemoveVolumeOptions},
};
use deply_core::ApplicationId;
use tokio::io::{AsyncRead, AsyncWrite, empty, sink};

use super::{DockerRuntime, build::BUILDKIT_IMAGE, optional};
use crate::{ContainerRuntime, NAMED_VOLUMES, RuntimeError};

const HELPER: &str = "volumes";
const DIRECTORY: &str = "/data";
const REQUIRE_SPACE: &str = r#"
needed=$(du -skc "$@" | tail -n 1 | cut -f 1)
available=$(df -Pk "$1" | awk 'NR == 2 { print $4 }')
if [ "$needed" -ge "$available" ]; then
    echo "The backup needs $needed KB and the disk has $available KB left." >&2
    exit 1
fi
"#;

impl DockerRuntime {
    fn data_volume(&self, id: ApplicationId, volume: &str) -> String {
        volume
            .strip_prefix(NAMED_VOLUMES)
            .map_or_else(|| self.files_volume(id), |name| self.volume_name(id, name))
    }

    pub(super) async fn application_volumes(
        &self,
        id: ApplicationId,
    ) -> Result<Vec<String>, RuntimeError> {
        let files = self.files_volume(id);
        let named = self.volume_name(id, "");
        let filters = HashMap::from([("name", vec![id.to_string()])]);
        let options = ListVolumesOptionsBuilder::new().filters(&filters).build();
        let volumes = self.docker.list_volumes(Some(options)).await?.volumes;
        Ok(volumes
            .unwrap_or_default()
            .into_iter()
            .map(|volume| volume.name)
            .filter(|name| *name == files || name.starts_with(&named))
            .collect())
    }

    pub(super) async fn remove_volume(&self, name: &str) -> Result<(), RuntimeError> {
        optional(
            self.docker
                .remove_volume(name, None::<RemoveVolumeOptions>)
                .await,
        )?;
        Ok(())
    }

    async fn volume_users(
        &self,
        id: ApplicationId,
        volumes: &[String],
        states: &[&str],
    ) -> Result<Vec<String>, RuntimeError> {
        if volumes.is_empty() {
            return Ok(Vec::new());
        }
        let volumes = volumes
            .iter()
            .map(|volume| self.data_volume(id, volume))
            .collect();
        let states = states.iter().map(|state| (*state).to_owned()).collect();
        self.list_names(&[("volume", volumes), ("status", states)])
            .await
    }

    async fn resume(&self, paused: &[String]) -> Result<(), RuntimeError> {
        let mut result = Ok(());
        for name in paused {
            if let Err(error) = self.docker.unpause_container(name).await {
                tracing::error!(container = name, ?error, "a container was not resumed");
                result = Err(error.into());
            }
        }
        result
    }

    pub(super) async fn resume_interrupted(&self) -> Result<(), RuntimeError> {
        let paused = self
            .list_names(&[("status", vec!["paused".to_owned()])])
            .await?;
        self.resume(&paused).await
    }

    async fn start_helper(
        &self,
        id: ApplicationId,
        volumes: &[String],
        is_read_only: bool,
    ) -> Result<(), RuntimeError> {
        let name = self.resource_name(HELPER);
        self.remove(&name).await?;
        self.ensure_image(BUILDKIT_IMAGE).await?;
        let body = ContainerCreateBody {
            image: Some(BUILDKIT_IMAGE.to_owned()),
            entrypoint: Some(["tail", "-f", "/dev/null"].map(str::to_owned).to_vec()),
            user: Some("0:0".to_owned()),
            labels: Some(self.labels(HELPER)),
            host_config: Some(HostConfig {
                network_mode: Some("none".to_owned()),
                mounts: Some(
                    volumes
                        .iter()
                        .map(|volume| Mount {
                            typ: Some(MountType::VOLUME),
                            source: Some(self.data_volume(id, volume)),
                            target: Some(format!("{DIRECTORY}/{volume}")),
                            read_only: Some(is_read_only),
                            ..Default::default()
                        })
                        .collect(),
                ),
                readonly_rootfs: Some(true),
                cap_drop: Some(vec!["ALL".to_owned()]),
                cap_add: Some(
                    ["CHOWN", "DAC_OVERRIDE", "FOWNER", "FSETID"]
                        .map(str::to_owned)
                        .to_vec(),
                ),
                security_opt: Some(vec!["no-new-privileges".to_owned()]),
                ..Default::default()
            }),
            ..Default::default()
        };
        self.create_and_start(&name, body).await
    }

    pub(super) async fn read_volumes(
        &self,
        id: ApplicationId,
        volumes: &[String],
        output: &mut (dyn AsyncWrite + Send + Unpin),
    ) -> Result<(), RuntimeError> {
        self.start_helper(id, volumes, true).await?;
        let paths: Vec<String> = volumes
            .iter()
            .map(|volume| format!("{DIRECTORY}/{volume}"))
            .collect();
        let mut check = vec!["sh", "-euc", REQUIRE_SPACE, "sh"];
        check.extend(paths.iter().map(String::as_str));
        self.execute(HELPER, &check, &mut empty(), &mut sink())
            .await?;

        let running = self.volume_users(id, volumes, &["running"]).await?;
        let helper = self.resource_name(HELPER);
        let mut paused = Vec::new();
        let copied = async {
            for name in running.into_iter().filter(|name| *name != helper) {
                self.docker.pause_container(&name).await?;
                paused.push(name);
            }
            let mut archive = vec!["tar", "-cf", "-", "-C", DIRECTORY];
            archive.extend(volumes.iter().map(String::as_str));
            self.execute(HELPER, &archive, &mut empty(), output).await
        }
        .await;
        self.resume(&paused).await?;
        copied?;
        self.remove(&helper).await
    }

    pub(super) async fn replace_volumes(
        &self,
        id: ApplicationId,
        volumes: &[String],
        input: &mut (dyn AsyncRead + Send + Unpin),
    ) -> Result<(), RuntimeError> {
        for name in self
            .volume_users(id, volumes, &["running", "restarting", "paused"])
            .await?
        {
            self.stop(&name, super::STOP_TIMEOUT_SECONDS).await?;
        }
        self.start_helper(id, volumes, false).await?;
        let paths: Vec<String> = volumes
            .iter()
            .map(|volume| format!("{DIRECTORY}/{volume}"))
            .collect();
        let mut clear = vec!["find"];
        clear.extend(paths.iter().map(String::as_str));
        clear.extend(["-mindepth", "1", "-delete"]);
        self.execute(HELPER, &clear, &mut empty(), &mut sink())
            .await?;
        let extract = ["tar", "-xpf", "-", "-C", DIRECTORY];
        self.execute(HELPER, &extract, input, &mut sink()).await?;
        self.remove(&self.resource_name(HELPER)).await
    }
}
