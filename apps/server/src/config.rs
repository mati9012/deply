use std::{
    env,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    str::FromStr,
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
const DEFAULT_SECRET_KEY_FILE: &str = ".local/state/deply/secret.key";
const INSTANCE: &str = "deply";
const ROOTFUL_SOCKET: &str = "/var/run/docker.sock";

pub struct Config {
    pub listen: SocketAddr,
    pub public_url: Url,
    pub proxy_port: u16,
    pub public_access: Option<PublicAccess>,
    pub resolver: Resolver,
    pub secret_key_file: PathBuf,
    pub database: PgConnectOptions,
    pub github: GitHub,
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
            secret_key_file: secret_key_file()?,
            database: database
                .parse()
                .map_err(|_| anyhow!("DATABASE_URL is not a valid PostgreSQL address"))?,
            github: GitHub::connect()?,
            runtime: RuntimeConfig {
                instance: INSTANCE.to_owned(),
                socket: docker_socket(),
                allows_rootful_docker: parse("DEPLY_ALLOW_ROOTFUL_DOCKER", "false")?,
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

fn secret_key_file() -> Result<PathBuf> {
    if let Some(file) = env::var_os("DEPLY_SECRET_KEY_FILE").filter(|file| !file.is_empty()) {
        return Ok(file.into());
    }
    env::home_dir()
        .map(|home| home.join(DEFAULT_SECRET_KEY_FILE))
        .context("DEPLY_SECRET_KEY_FILE is not set and there is no home directory")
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
