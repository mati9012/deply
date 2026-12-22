use std::{collections::HashMap, sync::Arc, time::Duration};

use deply_core::{ApplicationId, DeploymentId, HealthPath};
use deply_runtime::{ContainerRuntime, RuntimeError, ServiceContainer};
use reqwest::{Client, header::HOST, redirect::Policy};
use serde_json::{Value, json};

const SERVICE_NAME: &str = "proxy";
const IMAGE: &str =
    "caddy:2.11.9-alpine@sha256:003a97808e781aa9f7e75cc2f43d34d461099031faf5e20faefb9f61126836f0";
const CONTAINER_PORT: u16 = 80;
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub hostname: String,
    pub upstream: String,
}

pub struct Proxy {
    runtime: Arc<dyn ContainerRuntime>,
    client: Client,
    local_port: u16,
}

impl Proxy {
    pub fn new(
        runtime: Arc<dyn ContainerRuntime>,
        local_port: u16,
    ) -> Result<Self, reqwest::Error> {
        let client = Client::builder()
            .redirect(Policy::none())
            .timeout(PROBE_TIMEOUT)
            .no_proxy()
            .build()?;
        Ok(Self {
            runtime,
            client,
            local_port,
        })
    }

    pub async fn start(&self) -> Result<(), RuntimeError> {
        self.runtime
            .ensure_service(&ServiceContainer {
                name: SERVICE_NAME,
                image: IMAGE,
                command: ["caddy", "run", "--resume"].map(str::to_owned).to_vec(),
                volumes: HashMap::from([("proxy-config", "/config"), ("proxy-data", "/data")]),
                capabilities: vec!["NET_BIND_SERVICE".to_owned()],
                container_port: CONTAINER_PORT,
                local_port: self.local_port,
            })
            .await
    }

    pub async fn connect(&self, application_id: ApplicationId) -> Result<(), RuntimeError> {
        self.runtime
            .connect_service(SERVICE_NAME, application_id)
            .await
    }

    pub async fn apply(&self, routes: &[Route]) -> Result<(), RuntimeError> {
        let config = render(routes).to_string();
        self.runtime
            .execute(
                SERVICE_NAME,
                &["caddy", "reload", "--config", "-"],
                config.as_bytes(),
            )
            .await
    }

    pub async fn is_healthy(&self, hostname: &str, path: &HealthPath) -> bool {
        self.client
            .get(format!("http://127.0.0.1:{}{path}", self.local_port))
            .header(HOST, hostname)
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
    }
}

#[must_use]
pub fn candidate_hostname(id: DeploymentId) -> String {
    format!("{id}.candidate.deply.internal")
}

fn render(routes: &[Route]) -> Value {
    let mut rendered: Vec<Value> = routes
        .iter()
        .map(|route| {
            json!({
                "match": [{ "host": [route.hostname] }],
                "handle": [{
                    "handler": "reverse_proxy",
                    "upstreams": [{ "dial": route.upstream }]
                }],
                "terminal": true
            })
        })
        .collect();
    rendered.push(json!({ "handle": [{ "handler": "static_response", "status_code": 404 }] }));
    json!({
        "admin": { "listen": "localhost:2019" },
        "apps": { "http": { "servers": { "applications": {
            "listen": [format!(":{CONTAINER_PORT}")],
            "automatic_https": { "disable": true },
            "routes": rendered
        } } } }
    })
}

#[cfg(test)]
mod tests {
    use super::{Route, render};

    #[test]
    fn routes_known_hosts_and_rejects_everything_else() {
        let config = render(&[Route {
            hostname: "web.shop.localhost".to_owned(),
            upstream: "deply-app-1:3000".to_owned(),
        }]);
        let server = &config["apps"]["http"]["servers"]["applications"];
        assert_eq!(
            server["routes"][0]["match"][0]["host"][0],
            "web.shop.localhost"
        );
        assert_eq!(
            server["routes"][0]["handle"][0]["upstreams"][0]["dial"],
            "deply-app-1:3000"
        );
        assert_eq!(server["routes"][1]["handle"][0]["status_code"], 404);
        assert_eq!(config["admin"]["listen"], "localhost:2019");
    }
}
