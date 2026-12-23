use std::{io, pin::pin, time::Duration};

use bollard::{
    container::LogOutput,
    errors::Error as DockerError,
    models::{ContainerCreateBody, HostConfig, HostConfigLogConfig},
    query_parameters::{AttachContainerOptionsBuilder, ImportImageOptions, InspectImageOptions},
};
use bytes::Bytes;
use deply_core::{DeploymentId, Failure};
use futures_util::{Stream, StreamExt, TryStreamExt, stream};
use tokio::{sync::mpsc, time::timeout};

use super::{BYTES_PER_MEGABYTE, DockerRuntime, optional};
use crate::{BuildRequest, RuntimeError, lines::LineBuffer, secrets::HiddenValues};

pub const BUILDKIT_IMAGE: &str = "moby/buildkit:v0.35.2-rootless@sha256:0d706fe3ed5604c894881c3c2b15a15f786f90520c3e40d3954b93c03db52585";
const BUILD_TIMEOUT: Duration = Duration::from_mins(15);
const BUILD_MEMORY_BYTES: i64 = 2048 * BYTES_PER_MEGABYTE;
const BUILD_NANO_CPUS: i64 = 2_000_000_000;
const BUILD_PIDS_LIMIT: i64 = 1024;
const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024 * 1024;
const PENDING_IMAGE_CHUNKS: usize = 16;

const TOKEN_VARIABLE: &str = "DEPLY_REPOSITORY_TOKEN";

type ImageChunk = Result<Bytes, io::Error>;

pub async fn run(runtime: &DockerRuntime, request: BuildRequest) -> Result<String, Failure> {
    let container = runtime.build_container(request.deployment_id);
    let result = timeout(BUILD_TIMEOUT, build(runtime, &container, &request))
        .await
        .unwrap_or_else(|_| {
            Err(Failure::permanent(
                "build_timeout",
                "The build took longer than 15 minutes and was stopped.",
            ))
        });
    runtime.remove(&container).await?;
    result
}

async fn build(
    runtime: &DockerRuntime,
    container: &str,
    request: &BuildRequest,
) -> Result<String, Failure> {
    let tag = format!("{}/{}:latest", runtime.instance, request.deployment_id);
    runtime.remove(container).await?;
    runtime
        .create(container, sandbox(runtime, request, &tag))
        .await?;
    let options = AttachContainerOptionsBuilder::new()
        .stream(true)
        .stdout(true)
        .stderr(true)
        .build();
    let attached = runtime
        .docker
        .attach_container(container, Some(options))
        .await
        .map_err(RuntimeError::from)?;
    runtime
        .docker
        .start_container(container, None)
        .await
        .map_err(RuntimeError::from)?;

    let (sender, receiver) = mpsc::channel(PENDING_IMAGE_CHUNKS);
    let (forwarded, loaded) = tokio::join!(
        forward_output(
            attached.output,
            sender,
            LineBuffer::new(HiddenValues::new(request.access_token.as_deref())),
            &request.log
        ),
        load_image(runtime, receiver),
    );
    forwarded?;
    require_success(runtime, container).await?;
    loaded?;
    image_id(runtime, &tag, request.deployment_id).await
}

fn sandbox(runtime: &DockerRuntime, request: &BuildRequest, tag: &str) -> ContainerCreateBody {
    let mut command = vec![
        "build".to_owned(),
        "--progress=plain".to_owned(),
        "--frontend=dockerfile.v0".to_owned(),
        format!("--opt=context={}#{}", request.clone_url, request.commit),
        format!("--output=type=docker,name={tag}"),
    ];
    let mut environment = Vec::new();
    if let Some(token) = &request.access_token {
        let host = repository_host(&request.clone_url);
        command.push(format!(
            "--secret=id=GIT_AUTH_TOKEN.{host},env={TOKEN_VARIABLE}"
        ));
        environment.push(format!("{TOKEN_VARIABLE}={token}"));
    }
    ContainerCreateBody {
        image: Some(BUILDKIT_IMAGE.to_owned()),
        entrypoint: Some(vec!["buildctl-daemonless.sh".to_owned()]),
        cmd: Some(command),
        env: Some(environment),
        labels: Some(runtime.deployment_labels("build", request.deployment_id)),
        attach_stdout: Some(true),
        attach_stderr: Some(true),
        host_config: Some(HostConfig {
            network_mode: Some(runtime.build_network()),
            memory: Some(BUILD_MEMORY_BYTES),
            memory_swap: Some(BUILD_MEMORY_BYTES),
            nano_cpus: Some(BUILD_NANO_CPUS.min(runtime.server_nano_cpus)),
            pids_limit: Some(BUILD_PIDS_LIMIT),
            cap_drop: Some(vec!["ALL".to_owned()]),
            cap_add: Some(["SETGID", "SETUID"].map(str::to_owned).to_vec()),
            security_opt: Some(
                ["seccomp=unconfined", "apparmor=unconfined"]
                    .map(str::to_owned)
                    .to_vec(),
            ),
            masked_paths: Some(Vec::new()),
            readonly_paths: Some(Vec::new()),
            log_config: Some(HostConfigLogConfig {
                typ: Some("none".to_owned()),
                config: None,
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn repository_host(clone_url: &str) -> &str {
    let address = clone_url
        .split_once("://")
        .map_or(clone_url, |(_, address)| address);
    address.split('/').next().unwrap_or(address)
}

async fn forward_output(
    mut output: impl Stream<Item = Result<LogOutput, DockerError>> + Unpin,
    image: mpsc::Sender<ImageChunk>,
    mut buffer: LineBuffer,
    log: &mpsc::Sender<String>,
) -> Result<(), Failure> {
    let mut image_bytes = 0;
    while let Some(chunk) = output.next().await {
        match chunk.map_err(RuntimeError::from)? {
            LogOutput::StdOut { message } => {
                image_bytes += message.len();
                if image_bytes > MAX_IMAGE_BYTES {
                    image
                        .send(Err(io::Error::other("image too large")))
                        .await
                        .ok();
                    return Err(Failure::permanent(
                        "image_too_large",
                        "The built image is larger than 4 GB.",
                    ));
                }
                image.send(Ok(message)).await.ok();
            }
            message => {
                for line in buffer.push(&message.into_bytes()) {
                    log.send(line).await.ok();
                }
            }
        }
    }
    if let Some(line) = buffer.take() {
        log.send(line).await.ok();
    }
    Ok(())
}

async fn load_image(
    runtime: &DockerRuntime,
    chunks: mpsc::Receiver<ImageChunk>,
) -> Result<(), RuntimeError> {
    let chunks = stream::unfold(chunks, |mut chunks| async move {
        chunks.recv().await.map(|chunk| (chunk, chunks))
    });
    let mut chunks = Box::pin(chunks.peekable());
    if chunks.as_mut().peek().await.is_none() {
        return Ok(());
    }
    runtime
        .docker
        .import_image_stream(ImportImageOptions::default(), chunks, None)
        .try_for_each(|_| async { Ok(()) })
        .await?;
    Ok(())
}

async fn require_success(runtime: &DockerRuntime, container: &str) -> Result<(), Failure> {
    let mut exits = pin!(runtime.docker.wait_container(container, None));
    match exits.next().await {
        Some(Ok(_)) => Ok(()),
        Some(Err(DockerError::DockerContainerWaitError { .. })) => Err(Failure::permanent(
            "build_failed",
            "The image could not be built. The deployment log shows the failing step.",
        )),
        Some(Err(error)) => Err(RuntimeError::from(error).into()),
        None => Err(Failure::transient(
            "runtime_unavailable",
            "The build ended without a result.",
        )),
    }
}

async fn image_id(
    runtime: &DockerRuntime,
    tag: &str,
    deployment_id: DeploymentId,
) -> Result<String, Failure> {
    optional(
        runtime
            .docker
            .inspect_image(tag, None::<InspectImageOptions>)
            .await,
    )
    .map_err(RuntimeError::from)?
    .and_then(|image| image.id)
    .ok_or_else(|| {
        tracing::error!(%deployment_id, "build produced no image");
        Failure::permanent("build_failed", "The build finished without an image.")
    })
}
