mod document;
mod interpolation;
mod options;
mod reader;
mod server_access;
mod service;
mod sources;
mod stack;

pub use sources::is_remote;

use std::{collections::BTreeMap, fmt, time::Duration};

pub type Variables = BTreeMap<String, String>;
pub type RepositoryFiles = BTreeMap<String, Option<String>>;

pub struct ComposeSource<'a> {
    pub path: &'a str,
    pub files: &'a RepositoryFiles,
    pub main_service: Option<&'a str>,
    pub port: Option<u16>,
    pub variables: &'a Variables,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Stack {
    pub main: String,
    pub services: Vec<Service>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Service {
    pub name: String,
    pub image: ImageSource,
    pub aliases: Vec<String>,
    pub command: Option<Vec<String>>,
    pub entrypoint: Option<Vec<String>>,
    pub environment: Variables,
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub working_directory: Option<String>,
    pub mounts: Vec<Mount>,
    pub contents: Vec<FileContent>,
    pub options: Options,
    pub dependencies: Vec<Dependency>,
    pub health_check: Option<HealthCheck>,
    built_image: Option<String>,
    ports: Vec<u16>,
    links: Vec<(String, String)>,
    shared_mounts: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageSource {
    Pull(String),
    Build(Build),
}

impl Default for ImageSource {
    fn default() -> Self {
        Self::Pull(String::new())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Build {
    pub context: String,
    pub dockerfile: String,
    pub target: Option<String>,
    pub arguments: Variables,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub source: MountSource,
    pub path: String,
    pub is_read_only: bool,
    pub holds_data: bool,
    pub is_required: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MountSource {
    Volume(Volume),
    SharedVolume(String),
    Repository(String),
    Server(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Volume {
    pub name: String,
    pub driver: Option<String>,
    pub driver_options: Variables,
}

#[derive(Clone, PartialEq, Eq)]
pub struct FileContent {
    pub path: String,
    pub text: String,
    pub mode: u32,
    pub user: u64,
    pub group: u64,
}

impl fmt::Debug for FileContent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "FileContent({})", self.path)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub is_privileged: bool,
    pub is_read_only: bool,
    pub init: Option<bool>,
    pub has_terminal: bool,
    pub keeps_input_open: bool,
    pub added_capabilities: Vec<String>,
    pub dropped_capabilities: Vec<String>,
    pub security: Option<Vec<String>>,
    pub devices: Vec<String>,
    pub groups: Vec<String>,
    pub dns: Vec<String>,
    pub dns_search: Vec<String>,
    pub dns_options: Vec<String>,
    pub extra_hosts: Vec<String>,
    pub kernel_settings: Variables,
    pub temporary_directories: Variables,
    pub limits: Vec<Ulimit>,
    pub shared_memory: Option<i64>,
    pub network: Option<String>,
    pub pid: Option<String>,
    pub ipc: Option<String>,
    pub uts: Option<String>,
    pub user_namespace: Option<String>,
    pub cgroup: Option<String>,
    pub runtime: Option<String>,
    pub stop_signal: Option<String>,
    pub domain: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ulimit {
    pub name: String,
    pub soft: i64,
    pub hard: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependency {
    pub service: String,
    pub condition: Condition,
    is_required: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Condition {
    Started,
    Healthy,
    Completed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HealthCheck {
    pub test: Vec<String>,
    pub interval: Option<Duration>,
    pub timeout: Option<Duration>,
    pub start_period: Option<Duration>,
    pub start_interval: Option<Duration>,
    pub retries: Option<u16>,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("{}", .0.join(" "))]
pub struct Rejected(pub Vec<String>);

impl Service {
    #[must_use]
    pub fn holds_data(&self) -> bool {
        self.mounts.iter().any(|mount| mount.holds_data)
    }
}

impl Stack {
    pub fn read(source: &ComposeSource<'_>) -> Result<Self, Rejected> {
        stack::read(source)
    }

    #[must_use]
    pub fn missing_files(source: &ComposeSource<'_>) -> Vec<String> {
        stack::missing_files(source)
    }
}
