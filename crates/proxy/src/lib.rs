mod public;

use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use deply_core::{ApplicationId, DeploymentId, DomainName, HealthPath};
use deply_runtime::{ContainerRuntime, PublishedPort, RuntimeError, ServiceContainer};
use reqwest::{Client, StatusCode, header::HOST, redirect::Policy};
use serde_json::{Value, json};
use time::OffsetDateTime;
use tokio::io::sink;

pub use public::{CertificateAuthority, PublicAccess};

const SERVICE_NAME: &str = "proxy";
const IMAGE: &str =
    "caddy:2.11.9-alpine@sha256:003a97808e781aa9f7e75cc2f43d34d461099031faf5e20faefb9f61126836f0";
const LOCAL_PORT: u16 = 80;
const UNAVAILABLE_ADDRESS: &str = "127.0.0.1:8503";
const PUBLIC_HTTP_PORT: u16 = 8080;
const PUBLIC_HTTPS_PORT: u16 = 443;
const PANEL_DIRECTORY: &str = "/run/deply";
const PANEL_UPSTREAM: &str = "unix//run/deply/panel.sock";
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const UPSTREAM_DIRECTORY: &str = "/config/upstreams";
const SAVE_UPSTREAMS: &str = r#"
set -e
mkdir -p "$1"
while read -r hostname upstream; do
  printf %s "$upstream" > "$1/.next"
  mv "$1/.next" "$1/$hostname"
done
"#;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub hostname: String,
    pub upstream: Option<String>,
    pub visibility: Visibility,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility {
    Local,
    Public,
}

pub struct Proxy {
    runtime: Arc<dyn ContainerRuntime>,
    client: Client,
    local_port: u16,
    public: Option<PublicAccess>,
    panel_directory: PathBuf,
    candidate_hostname: String,
}

impl Route {
    #[must_use]
    pub fn panel(hostname: &DomainName) -> Self {
        Self {
            hostname: hostname.to_string(),
            upstream: Some(PANEL_UPSTREAM.to_owned()),
            visibility: Visibility::Public,
        }
    }
}

impl Proxy {
    pub fn new(
        runtime: Arc<dyn ContainerRuntime>,
        local_port: u16,
        public: Option<PublicAccess>,
        panel_directory: PathBuf,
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
            public,
            panel_directory,
            candidate_hostname: format!("{}.candidate.deply.internal", DeploymentId::generate()),
        })
    }

    pub async fn start(&self) -> Result<(), RuntimeError> {
        let mut ports = vec![PublishedPort {
            address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: self.local_port,
            container_port: LOCAL_PORT,
        }];
        if let Some(public) = &self.public {
            ports.extend(
                [
                    (public.http_port, PUBLIC_HTTP_PORT),
                    (public.https_port, PUBLIC_HTTPS_PORT),
                ]
                .map(|(port, container_port)| PublishedPort {
                    address: public.bind,
                    port,
                    container_port,
                }),
            );
        }
        self.runtime
            .ensure_service(&ServiceContainer {
                name: SERVICE_NAME.to_owned(),
                image: IMAGE,
                command: ["caddy", "run", "--resume"].map(str::to_owned).to_vec(),
                volumes: HashMap::from([
                    ("proxy-config".to_owned(), "/config"),
                    ("proxy-data".to_owned(), "/data"),
                ]),
                host_directory: self
                    .public
                    .is_some()
                    .then(|| (self.panel_directory.clone(), PANEL_DIRECTORY)),
                capabilities: vec!["NET_BIND_SERVICE".to_owned()],
                ports,
                ..Default::default()
            })
            .await
    }

    pub async fn connect(&self, application_id: ApplicationId) -> Result<(), RuntimeError> {
        self.runtime
            .connect_service(SERVICE_NAME, application_id)
            .await
    }

    pub async fn apply(
        &self,
        mut routes: Vec<Route>,
        candidate: Option<String>,
    ) -> Result<(), RuntimeError> {
        routes.push(Route {
            hostname: self.candidate_hostname.clone(),
            upstream: candidate,
            visibility: Visibility::Local,
        });
        routes.sort_by(|first, second| first.hostname.cmp(&second.hostname));
        self.runtime
            .execute(
                SERVICE_NAME,
                &["sh", "-c", SAVE_UPSTREAMS, "sh", UPSTREAM_DIRECTORY],
                &mut render_upstreams(&routes).as_bytes(),
                &mut sink(),
            )
            .await?;
        let config = render(&routes, self.public.as_ref()).to_string();
        self.runtime
            .execute(
                SERVICE_NAME,
                &["caddy", "reload", "--config", "-"],
                &mut config.as_bytes(),
                &mut sink(),
            )
            .await
    }

    #[must_use]
    pub fn public_address(&self) -> Option<Ipv4Addr> {
        self.public.as_ref().map(|public| public.address)
    }

    #[must_use]
    pub fn public_authority(&self, hostname: &DomainName) -> Option<String> {
        let public = self.public.as_ref()?;
        Some(if public.https_port == PUBLIC_HTTPS_PORT {
            hostname.to_string()
        } else {
            format!("{hostname}:{}", public.https_port)
        })
    }

    pub async fn certificate_expiry(&self, hostname: &DomainName) -> Option<OffsetDateTime> {
        self.public.as_ref()?.certificate_expiry(hostname).await
    }

    #[must_use]
    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    pub async fn candidate_status(&self, path: &HealthPath) -> Option<u16> {
        self.client
            .get(format!("http://127.0.0.1:{}{path}", self.local_port))
            .header(HOST, &self.candidate_hostname)
            .send()
            .await
            .ok()
            .map(|response| response.status())
            .filter(|status| *status != StatusCode::BAD_GATEWAY)
            .map(|status| status.as_u16())
    }
}

fn render_upstreams(routes: &[Route]) -> String {
    routes
        .iter()
        .map(|route| {
            let upstream = route.upstream.as_deref().unwrap_or(UNAVAILABLE_ADDRESS);
            format!("{} {upstream}\n", route.hostname)
        })
        .collect()
}

fn render(routes: &[Route], public: Option<&PublicAccess>) -> Value {
    let mut config = json!({
        "admin": { "listen": "localhost:2019" },
        "apps": { "http": { "servers": { "local": {
            "listen": [format!(":{LOCAL_PORT}")],
            "automatic_https": { "disable": true },
            "routes": render_routes(routes, Visibility::Local)
        }, "unavailable": {
            "listen": [UNAVAILABLE_ADDRESS],
            "automatic_https": { "disable": true },
            "routes": [{ "handle": [{ "handler": "static_response", "status_code": 503 }] }]
        } } } }
    });
    let has_public_routes = routes
        .iter()
        .any(|route| route.visibility == Visibility::Public);
    if let Some(public) = public.filter(|_| has_public_routes) {
        let mut issuer = json!({ "module": "acme", "ca": public.certificates.directory });
        if let Some(root) = &public.certificates.directory_root {
            issuer["trusted_roots_pem_files"] = json!([root]);
        }
        let http = &mut config["apps"]["http"];
        http["http_port"] = json!(PUBLIC_HTTP_PORT);
        http["https_port"] = json!(PUBLIC_HTTPS_PORT);
        http["servers"]["public"] = json!({
            "listen": [format!(":{PUBLIC_HTTPS_PORT}")],
            "protocols": ["h1", "h2"],
            "routes": render_routes(routes, Visibility::Public)
        });
        config["apps"]["tls"] = json!({
            "automation": { "policies": [{ "issuers": [issuer] }] }
        });
    }
    config
}

fn render_routes(routes: &[Route], visibility: Visibility) -> Vec<Value> {
    routes
        .iter()
        .filter(|route| route.visibility == visibility)
        .map(|route| {
            let upstream = format!("{{file.{UPSTREAM_DIRECTORY}/{}}}", route.hostname);
            json!({
                "match": [{ "host": [route.hostname] }],
                "handle": [{
                    "handler": "reverse_proxy",
                    "upstreams": [{ "dial": upstream }]
                }],
                "terminal": true
            })
        })
        .chain([json!({
            "handle": [{ "handler": "static_response", "status_code": 404 }]
        })])
        .collect()
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::{PublicAccess, Route, Visibility, render, render_upstreams};

    #[test]
    fn local_and_public_routes_stay_apart() {
        let routes = [
            Route {
                hostname: "web.shop.localhost".to_owned(),
                upstream: Some("deply-app-1:3000".to_owned()),
                visibility: Visibility::Local,
            },
            Route {
                hostname: "shop.example.com".to_owned(),
                upstream: None,
                visibility: Visibility::Public,
            },
        ];
        let public = PublicAccess::new(Ipv4Addr::new(203, 0, 113, 10));
        let config = render(&routes, Some(&public));
        let servers = &config["apps"]["http"]["servers"];
        let local = &servers["local"]["routes"];
        assert_eq!(local[0]["match"][0]["host"][0], "web.shop.localhost");
        assert_eq!(
            local[0]["handle"][0]["upstreams"][0]["dial"],
            "{file./config/upstreams/web.shop.localhost}"
        );
        assert_eq!(local[1]["handle"][0]["status_code"], 404);
        let public = &servers["public"]["routes"];
        assert_eq!(public[0]["match"][0]["host"][0], "shop.example.com");
        assert_eq!(
            public[0]["handle"][0]["upstreams"][0]["dial"],
            "{file./config/upstreams/shop.example.com}"
        );
        assert_eq!(public[1]["handle"][0]["status_code"], 404);
        assert_eq!(config["admin"]["listen"], "localhost:2019");

        assert_eq!(
            render_upstreams(&routes),
            "web.shop.localhost deply-app-1:3000\nshop.example.com 127.0.0.1:8503\n"
        );

        let private = render(&routes, None);
        assert!(private["apps"]["http"]["servers"]["public"].is_null());
    }
}
