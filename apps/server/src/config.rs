use std::{
    env,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    str::FromStr,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use deply_deployment::Resolver;
use deply_git::GitHub;
use deply_proxy::PublicAccess;
use deply_runtime::RuntimeConfig;
use sqlx::postgres::PgConnectOptions;
use url::Url;

const DEFAULT_LISTEN: &str = "127.0.0.1:8080";
const DEFAULT_PROXY_PORT: &str = "8081";
const STATE_DIRECTORY: &str = ".local/state/deply";
const INSTANCE: &str = "deply";
const ROOTFUL_SOCKET: &str = "/var/run/docker.sock";

const PUSH_CHECK_INTERVAL: Duration = Duration::from_secs(60);
const MINIMUM_FREE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

pub struct Config {
    pub listen: SocketAddr,
    pub public_url: Url,
    pub proxy_port: u16,
    pub public_access: Option<PublicAccess>,
    pub resolver: Resolver,
    pub secret_key_file: PathBuf,
    pub backup_directory: PathBuf,
    pub panel_directory: PathBuf,
    pub database: PgConnectOptions,
    pub github: GitHub,
    pub push_check_interval: Duration,
    pub runtime: RuntimeConfig,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let listen: SocketAddr = parse("DEPLY_LISTEN", DEFAULT_LISTEN)?;
        if !listen.ip().is_loopback() {
            bail!("DEPLY_LISTEN must be a loopback address; publish Deply through a reverse proxy");
        }
        let public_url: Url = parse(
            "DEPLY_PUBLIC_URL",
            &format!("http://localhost:{}", listen.port()),
        )?;
        if !public_url.has_host() || !matches!(public_url.scheme(), "http" | "https") {
            bail!("DEPLY_PUBLIC_URL must be an http or https address");
        }
        let database = env::var("DATABASE_URL").context("DATABASE_URL is not set")?;
        Ok(Self {
            listen,
            public_url,
            proxy_port: parse("DEPLY_PROXY_PORT", DEFAULT_PROXY_PORT)?,
            public_access: public_access()?,
            resolver: Resolver::default(),
            secret_key_file: state_path("DEPLY_SECRET_KEY_FILE", "secret.key")?,
            backup_directory: state_path("DEPLY_BACKUP_DIRECTORY", "backups")?,
            panel_directory: state_path("DEPLY_PANEL_DIRECTORY", "panel")?,
            database: database
                .parse()
                .map_err(|_| anyhow!("DATABASE_URL is not a valid PostgreSQL address"))?,
            github: GitHub::connect()?,
            push_check_interval: PUSH_CHECK_INTERVAL,
            runtime: RuntimeConfig {
                instance: INSTANCE.to_owned(),
                socket: docker_socket(),
                allows_rootful_docker: parse("DEPLY_ALLOW_ROOTFUL_DOCKER", "false")?,
                minimum_free_bytes: MINIMUM_FREE_BYTES,
            },
        })
    }
}

fn public_access() -> Result<Option<PublicAccess>> {
    let Some(address) = env::var("DEPLY_SERVER_ADDRESS")
        .ok()
        .filter(|address| !address.is_empty())
    else {
        return Ok(None);
    };
    let address: Ipv4Addr = address
        .parse()
        .map_err(|_| anyhow!("DEPLY_SERVER_ADDRESS must be an IPv4 address"))?;
    if address.is_private() || address.is_loopback() || address.is_unspecified() {
        bail!("DEPLY_SERVER_ADDRESS must be the public address of this server");
    }
    Ok(Some(PublicAccess::new(address)))
}

fn state_path(variable: &str, default: &str) -> Result<PathBuf> {
    if let Some(path) = env::var_os(variable).filter(|path| !path.is_empty()) {
        return Ok(path.into());
    }
    env::home_dir()
        .map(|home| home.join(STATE_DIRECTORY).join(default))
        .with_context(|| format!("{variable} is not set and there is no home directory"))
}

fn docker_socket() -> PathBuf {
    if let Some(socket) = env::var_os("DEPLY_DOCKER_SOCKET") {
        return socket.into();
    }
    env::var_os("XDG_RUNTIME_DIR").map_or_else(
        || PathBuf::from(ROOTFUL_SOCKET),
        |directory| Path::new(&directory).join("docker.sock"),
    )
}

fn parse<T: FromStr>(name: &str, default: &str) -> Result<T> {
    env::var(name)
        .unwrap_or_else(|_| default.to_owned())
        .parse()
        .map_err(|_| anyhow!("{name} has an invalid value"))
}
