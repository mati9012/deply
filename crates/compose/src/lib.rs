mod interpolation;
mod reader;
mod service;
mod sources;
mod stack;

use std::{collections::BTreeMap, time::Duration};

pub type Variables = BTreeMap<String, String>;

pub struct ComposeSource<'a> {
    pub text: &'a str,
    pub directory: &'a str,
    pub main_service: Option<&'a str>,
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
    pub dependencies: Vec<Dependency>,
    pub health_check: Option<HealthCheck>,
    has_ports: bool,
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
    pub volume: String,
    pub path: String,
    pub is_read_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependency {
    pub service: String,
    pub condition: Condition,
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

impl Stack {
    pub fn read(source: &ComposeSource<'_>) -> Result<Self, Rejected> {
        stack::read(source)
    }
}
