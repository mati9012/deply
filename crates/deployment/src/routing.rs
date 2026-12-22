use std::collections::HashMap;

use deply_core::{ApplicationId, DeploymentId};
use deply_database::ApplicationRecord;
use deply_proxy::{Route, Visibility, candidate_hostname};

use crate::{ControlError, DeploymentEngine};

pub struct Candidate {
    application_id: ApplicationId,
    hostname: String,
    upstream: String,
    deployment_id: DeploymentId,
    receives_traffic: bool,
}

impl DeploymentEngine {
    pub(crate) async fn refresh_routes(&self) -> Result<(), ControlError> {
        let candidate = self.candidate.lock().await;
        self.apply_routes(candidate.as_ref()).await
    }

    pub(crate) async fn route_candidate(
        &self,
        application: &ApplicationRecord,
        id: DeploymentId,
        receives_traffic: bool,
    ) -> Result<(), ControlError> {
        let mut candidate = self.candidate.lock().await;
        *candidate = Some(Candidate {
            application_id: application.id,
            hostname: application.hostname(),
            upstream: self.upstream(id, application.port),
            deployment_id: id,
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
        let mut applications: HashMap<ApplicationId, (String, String)> = self
            .database
            .list_live_applications()
            .await?
            .into_iter()
            .map(|live| {
                let upstream = self.upstream(live.deployment_id, live.live_port);
                (live.application.id, (live.application.hostname(), upstream))
            })
            .collect();
        let mut routes = Vec::new();
        if let Some(candidate) = candidate {
            routes.push(Route {
                hostname: candidate_hostname(candidate.deployment_id),
                upstream: Some(candidate.upstream.clone()),
                visibility: Visibility::Local,
            });
            if candidate.receives_traffic {
                applications.insert(
                    candidate.application_id,
                    (candidate.hostname.clone(), candidate.upstream.clone()),
                );
            }
        }
        for domain in self.database.list_domains().await? {
            if domain.verified_at.is_some() {
                routes.push(Route {
                    hostname: domain.hostname.to_string(),
                    upstream: applications
                        .get(&domain.application_id)
                        .map(|(_, upstream)| upstream.clone()),
                    visibility: Visibility::Public,
                });
            }
        }
        routes.extend(
            applications
                .into_values()
                .map(|(hostname, upstream)| Route {
                    hostname,
                    upstream: Some(upstream),
                    visibility: Visibility::Local,
                }),
        );
        Ok(self.proxy.apply(&routes).await?)
    }

    fn upstream(&self, id: DeploymentId, port: i32) -> String {
        format!("{}:{port}", self.runtime.application_host(id))
    }
}
