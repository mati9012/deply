mod config;
mod secret_key;

use std::{
    fs::{DirBuilder, remove_file},
    io::{ErrorKind, Write},
    net::SocketAddr,
    os::unix::fs::DirBuilderExt,
    path::Path,
    sync::Arc,
};

use anyhow::{Context, Result};
use deply_api::{ApiState, public_router, router};
use deply_auth::{Password, PasswordHasher, generate_setup_code, hash_setup_code};
use deply_database::Database;
use deply_deployment::{DeploymentEngine, Events, Vault};
use deply_monitoring::{Monitor, ServerStatus};
use deply_proxy::Proxy;
use deply_runtime::{ContainerRuntime, DockerRuntime};
use deply_secrets::generate_password;
use tokio::net::{TcpListener, UnixListener};

pub use config::Config;
pub use deply_deployment::Resolver;
pub use deply_git::GitHub;
pub use deply_proxy::{CertificateAuthority, PublicAccess};
pub use deply_runtime::RuntimeConfig;

const PANEL_SOCKET: &str = "panel.sock";
const OWNER_ONLY: u32 = 0o700;

pub async fn serve(
    config: Config,
    listener: TcpListener,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let database = Database::connect(config.database).await?;
    let _lock = database.lock_server().await?;
    let secret_key = secret_key::load(&database, &config.secret_key_file).await?;
    let runtime: Arc<dyn ContainerRuntime> =
        Arc::new(DockerRuntime::connect(config.runtime).await?);
    let events = Events::default();
    let monitor = Arc::new(Monitor::new(
        database.clone(),
        Arc::clone(&runtime),
        ServerStatus::new().context("could not read the server usage")?,
    ));
    let engine = Arc::new(DeploymentEngine::new(
        database.clone(),
        config.github,
        Arc::clone(&runtime),
        Proxy::new(
            runtime,
            config.proxy_port,
            config.public_access,
            config.panel_directory.clone(),
        )?,
        events.clone(),
        Vault {
            secret_key: secret_key.clone(),
            backup_directory: config.backup_directory,
        },
        config.resolver,
    ));
    let visitors = panel_socket(&config.panel_directory)?;
    engine.recover().await?;
    let state = ApiState::new(
        database,
        Arc::clone(&engine),
        events,
        Arc::clone(&monitor),
        secret_key,
        &config.public_url,
        config.proxy_port,
    )?;
    tracing::info!(address = %listener.local_addr()?, "Deply is ready");
    let public_server = axum::serve(visitors, public_router(&state).into_make_service());
    let server = axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown);
    tokio::select! {
        result = server => result.context("the HTTP server stopped"),
        result = public_server.into_future() => result.context("the public panel stopped"),
        () = engine.run() => Ok(()),
        () = engine.watch_domains() => Ok(()),
        () = engine.watch_pushes(config.push_check_interval) => Ok(()),
        () = engine.run_databases() => Ok(()),
        () = engine.run_application_backups() => Ok(()),
        () = monitor.run() => Ok(()),
    }
}

fn panel_socket(directory: &Path) -> Result<UnixListener> {
    DirBuilder::new()
        .recursive(true)
        .mode(OWNER_ONLY)
        .create(directory)
        .context("could not create the panel directory")?;
    let socket = directory.join(PANEL_SOCKET);
    match remove_file(&socket) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    UnixListener::bind(&socket).context("could not open the panel socket")
}

pub async fn issue_setup_code(config: Config, output: &mut impl Write) -> Result<()> {
    let database = Database::connect(config.database).await?;
    let code = generate_setup_code()?;
    if database
        .replace_setup_code(&hash_setup_code(code.expose()))
        .await?
    {
        writeln!(
            output,
            "Setup code: {}\nIt works once and expires in 10 minutes.\nOpen: {}",
            code.expose(),
            config.public_url.join("setup")?
        )?;
    } else {
        writeln!(output, "This server already has an owner account.")?;
    }
    Ok(())
}

pub async fn reset_two_factor(config: Config, output: &mut impl Write) -> Result<()> {
    let database = Database::connect(config.database).await?;
    database.reset_two_factor().await?;
    writeln!(
        output,
        "Two-factor login of the owner is off and the owner is signed out. Sign in with the password and turn it on again."
    )?;
    Ok(())
}

pub async fn reset_password(config: Config, output: &mut impl Write) -> Result<()> {
    let database = Database::connect(config.database).await?;
    let password = generate_password()?;
    let hash = PasswordHasher::new()?
        .hash(Password::try_from(password.clone())?)
        .await?;
    let email = database
        .reset_password(&hash)
        .await
        .context("this server has no owner account yet")?;
    writeln!(
        output,
        "The owner is signed out. Sign in as {email} with this password and change it in your account:\n{password}"
    )?;
    Ok(())
}
