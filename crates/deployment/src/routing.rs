use std::collections::HashMap;

use deply_core::{ApplicationId, DeploymentId};
use deply_database::ApplicationRecord;
use deply_proxy::{Route, Visibility};
use deply_runtime::network_name;

use crate::{ControlError, DeploymentEngine, stack::Release};

pub struct Candidate {
    application_id: ApplicationId,
    upstreams: Upstreams,
    receives_traffic: bool,
}

#[derive(Clone)]
struct Upstreams {
    main: Upstream,
    services: HashMap<String, Upstream>,
}

#[derive(Clone)]
struct Upstream {
    hostname: String,
    address: String,
}

pub struct Version<'a> {
    pub deployment_id: DeploymentId,
    pub port: i32,
    pub compose: Option<&'a str>,
}

impl DeploymentEngine {
    pub(crate) async fn refresh_routes(&self) -> Result<(), ControlError> {
        let candidate = self.candidate.lock().await;
        self.apply_routes(candidate.as_ref()).await
    }

    pub(crate) async fn route_candidate(
        &self,
        application: &ApplicationRecord,
        version: &Version<'_>,
        receives_traffic: bool,
    ) -> Result<(), ControlError> {
        let mut candidate = self.candidate.lock().await;
        *candidate = Some(Candidate {
            application_id: application.id,
            upstreams: self.upstreams(application, version)?,
            receives_traffic,
        });
        self.apply_routes(candidate.as_ref()).await
    }

    pub(crate) async fn forget_candidate(&self) -> Result<(), ControlError> {
        let mut candidate = self.candidate.lock().await;
        *candidate = None;
        self.apply_routes(None).await
    }

    async fn apply_routes(&self, candidate: Option<&Candidate>) -> Result<(), ControlError> {
        let mut applications = HashMap::new();
        for live in self.database.list_live_applications().await? {
            let version = Version {
                deployment_id: live.deployment_id,
                port: live.live_port,
                compose: live.compose.as_deref(),
            };
            let upstreams = self.upstreams(&live.application, &version)?;
            applications.insert(live.application.id, upstreams);
        }
        if let Some(candidate) = candidate.filter(|candidate| candidate.receives_traffic) {
            applications.insert(candidate.application_id, candidate.upstreams.clone());
        }
        let mut routes = Vec::new();
        for domain in self.database.list_domains().await? {
            if domain.verified_at.is_some() {
                let upstream = applications
                    .get(&domain.application_id)
                    .and_then(|upstreams| match &domain.service {
                        Some(service) => upstreams.services.get(service.as_str()),
                        None => Some(&upstreams.main),
                    });
                routes.push(Route {
                    hostname: domain.hostname.to_string(),
                    upstream: upstream.map(|upstream| upstream.address.clone()),
                    visibility: Visibility::Public,
                });
            }
        }
        if let Some(hostname) = self.panel_hostname().await? {
            routes.push(Route::panel(&hostname));
        }
        routes.extend(
            applications
                .into_values()
                .flat_map(|upstreams| {
                    [upstreams.main]
                        .into_iter()
                        .chain(upstreams.services.into_values())
                })
                .map(|upstream| Route {
                    hostname: upstream.hostname,
                    upstream: Some(upstream.address),
                    visibility: Visibility::Local,
                }),
        );
        let upstream = candidate.map(|candidate| candidate.upstreams.main.address.clone());
        Ok(self.proxy.apply(routes, upstream).await?)
    }

    fn upstreams(
        &self,
        application: &ApplicationRecord,
        version: &Version<'_>,
    ) -> Result<Upstreams, ControlError> {
        let mut services = HashMap::new();
        if let Some(compose) = version.compose {
            for address in Release::read(compose)?.addresses {
                let service = address.service.as_str();
                let host = if address.keeps_data {
                    self.runtime.data_host(application.id, service)
                } else {
                    self.runtime.stack_host(version.deployment_id, service)
                };
                services.insert(
                    service.to_owned(),
                    Upstream {
                        hostname: application.service_hostname(&address.service),
                        address: format!("{}:{}", network_name(&host), address.port),
                    },
                );
            }
        }
        let host = self.runtime.application_host(version.deployment_id);
        Ok(Upstreams {
            main: Upstream {
                hostname: application.hostname(),
                address: format!("{host}:{}", version.port),
            },
            services,
        })
    }
}
