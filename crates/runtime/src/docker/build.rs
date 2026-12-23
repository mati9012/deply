use std::{io, pin::pin, time::Duration};

use bollard::{
    container::LogOutput,
    errors::Error as DockerError,
    models::{ContainerCreateBody, HostConfig, HostConfigLogConfig},
    query_parameters::{AttachContainerOptionsBuilder, ImportImageOptions, InspectImageOptions},
};
use bytes::Bytes;
use deply_compose::{Build, is_remote};
use deply_core::{DeploymentId, Failure};
use futures_util::{Stream, StreamExt, TryStreamExt, stream};
use tokio::{sync::mpsc, time::timeout};

use super::{BYTES_PER_MEGABYTE, DockerRuntime, optional};
use crate::{
    BuildSource, RegistryLogin, RepositoryFile, RuntimeError, lines::LineBuffer,
    registries::client_configuration, secrets::HiddenValues,
};

pub const BUILDKIT_IMAGE: &str = "moby/buildkit:v0.35.2-rootless@sha256:0d706fe3ed5604c894881c3c2b15a15f786f90520c3e40d3954b93c03db52585";
const BUILD_TIMEOUT: Duration = Duration::from_mins(15);
const BUILD_MEMORY_BYTES: i64 = 2048 * BYTES_PER_MEGABYTE;
const BUILD_NANO_CPUS: i64 = 2_000_000_000;
const BUILD_PIDS_LIMIT: i64 = 1024;
const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024 * 1024;
const PENDING_IMAGE_CHUNKS: usize = 16;

const MAX_FILE_BYTES: usize = 64 * 1024;
const MAX_EXPORT_BYTES: usize = 128 * 1024 * 1024;
const EXPORT_FILES: &str = include_str!("export-files.sh");
const READ_FIRST_FILE: &str = include_str!("read-first-file.sh");
const TOKEN_VARIABLE: &str = "DEPLY_REPOSITORY_TOKEN";
const REGISTRIES_VARIABLE: &str = "DOCKER_AUTH_CONFIG";

type ImageChunk = Result<Bytes, io::Error>;

pub async fn image(
    runtime: &DockerRuntime,
    source: &BuildSource,
    build: &Build,
    tag: &str,
    logins: &[RegistryLogin],
) -> Result<String, Failure> {
    let tag = format!("{}/{}:{tag}", runtime.instance, source.deployment_id);
    let mut command = vec!["buildctl-daemonless.sh".to_owned()];
    let mut arguments = build_command(source, &build.context);
    if is_remote(&build.context) {
        arguments.retain(|argument| !argument.starts_with("--opt=context="));
        arguments.push(format!("--opt=context={}", build.context));
    }
    command.extend(arguments);
    command.push(format!("--opt=filename={}", build.dockerfile));
    command.push(format!("--output=type=docker,name={tag}"));
    if let Some(target) = &build.target {
        command.push(format!("--opt=target={target}"));
    }
    for (name, value) in &build.arguments {
        command.push(format!("--opt=build-arg:{name}={value}"));
    }
    let load = |chunks| load_image(runtime, chunks);
    let (result, loaded) = run(runtime, source, command, logins, load).await?;
    result?;
    loaded?;
    image_id(runtime, &tag, source.deployment_id).await
}

pub async fn first_file(
    runtime: &DockerRuntime,
    source: &BuildSource,
    paths: &[&str],
) -> Result<Option<RepositoryFile>, Failure> {
    let mut command = vec![
        "sh".to_owned(),
        "-euc".to_owned(),
        READ_FIRST_FILE.to_owned(),
        paths.join(" "),
    ];
    command.extend(build_command(source, ""));
    let (result, contents) = run(runtime, source, command, &[], collect_file).await?;
    result?;
    let contents = contents?;
    let Some((name, text)) = contents.split_once('\n') else {
        return Ok(None);
    };
    if text.len() > MAX_FILE_BYTES {
        return Err(Failure::permanent(
            "compose_rejected",
            "The Compose file is larger than 64 kB.",
        ));
    }
    Ok(Some(RepositoryFile {
        path: name.to_owned(),
        text: text.to_owned(),
    }))
}

pub async fn exported_files(
    runtime: &DockerRuntime,
    source: &BuildSource,
    paths: &[String],
) -> Result<Vec<u8>, Failure> {
    let paths: Vec<String> = paths.iter().map(|path| format!("./{path}")).collect();
    let mut command = vec![
        "sh".to_owned(),
        "-euc".to_owned(),
        EXPORT_FILES.to_owned(),
        paths.join("\n"),
    ];
    command.extend(build_command(source, ""));
    let (result, exported) = run(runtime, source, command, &[], collect).await?;
    result?;
    let exported = exported?;
    if exported.len() > MAX_EXPORT_BYTES {
        return Err(Failure::permanent(
            "compose_rejected",
            "The files mounted from the repository are larger than 128 MB.",
        ));
    }
    Ok(exported)
}

async fn collect(mut chunks: mpsc::Receiver<ImageChunk>) -> Result<Vec<u8>, RuntimeError> {
    let mut contents = Vec::new();
    while let Some(chunk) = chunks.recv().await {
        let chunk = chunk.map_err(DockerError::from)?;
        if contents.len() <= MAX_EXPORT_BYTES {
            contents.extend_from_slice(&chunk);
        }
    }
    Ok(contents)
}

async fn collect_file(chunks: mpsc::Receiver<ImageChunk>) -> Result<String, RuntimeError> {
    Ok(String::from_utf8_lossy(&collect(chunks).await?).into_owned())
}

async fn run<T, F: Future<Output = Result<T, RuntimeError>>>(
    runtime: &DockerRuntime,
    source: &BuildSource,
    command: Vec<String>,
    logins: &[RegistryLogin],
    consume: impl FnOnce(mpsc::Receiver<ImageChunk>) -> F,
) -> Result<(Result<(), Failure>, Result<T, RuntimeError>), Failure> {
    let container = runtime.build_container(source.deployment_id);
    let body = sandbox(runtime, source, command, logins);
    let result = timeout(
        BUILD_TIMEOUT,
        runtime.within_disk_space(run_sandbox(
            runtime, &container, body, source, logins, consume,
        )),
    )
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

async fn run_sandbox<T, F: Future<Output = Result<T, RuntimeError>>>(
    runtime: &DockerRuntime,
    container: &str,
    body: ContainerCreateBody,
    source: &BuildSource,
    logins: &[RegistryLogin],
    consume: impl FnOnce(mpsc::Receiver<ImageChunk>) -> F,
) -> Result<(Result<(), Failure>, Result<T, RuntimeError>), Failure> {
    runtime.remove(container).await?;
    runtime.create(container, body).await?;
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
    let hidden = source
        .access_token
        .iter()
        .chain(&source.secrets)
        .chain(logins.iter().map(|login| &login.password))
        .map(String::as_str);
    let (forwarded, consumed) = tokio::join!(
        forward_output(
            attached.output,
            sender,
            LineBuffer::new(HiddenValues::new(hidden)),
            &source.log
        ),
        consume(receiver),
    );
    forwarded?;
    Ok((require_success(runtime, container).await, consumed))
}

fn build_command(source: &BuildSource, directory: &str) -> Vec<String> {
    let subdirectory = if directory.is_empty() {
        String::new()
    } else {
        format!(":{directory}")
    };
    let mut command = vec![
        "build".to_owned(),
        "--progress=plain".to_owned(),
        "--frontend=dockerfile.v0".to_owned(),
        format!(
            "--opt=context={}#{}{subdirectory}",
            source.clone_url, source.commit
        ),
    ];
    if source.access_token.is_some() {
        let host = repository_host(&source.clone_url);
        command.push(format!(
            "--secret=id=GIT_AUTH_TOKEN.{host},env={TOKEN_VARIABLE}"
        ));
    }
    command
}

fn sandbox(
    runtime: &DockerRuntime,
    source: &BuildSource,
    command: Vec<String>,
    logins: &[RegistryLogin],
) -> ContainerCreateBody {
    let token = source
        .access_token
        .as_ref()
        .map(|token| format!("{TOKEN_VARIABLE}={token}"));
    let registries = (!logins.is_empty())
        .then(|| format!("{REGISTRIES_VARIABLE}={}", client_configuration(logins)));
    ContainerCreateBody {
        image: Some(BUILDKIT_IMAGE.to_owned()),
        entrypoint: Some(command),
        env: Some(token.into_iter().chain(registries).collect()),
        labels: Some(runtime.deployment_labels("build", source.deployment_id)),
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
