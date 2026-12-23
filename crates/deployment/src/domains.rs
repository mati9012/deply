use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr},
    time::Duration,
};

use deply_core::{ApplicationId, DomainId, DomainName, ServiceName, UserId};
use deply_database::DomainRecord;
use tokio::{
    net::lookup_host,
    time::{sleep, timeout},
};

use crate::{ControlError, DeploymentEngine, Event};

const CHECK_INTERVAL: Duration = Duration::from_mins(1);
const CERTIFICATE_CHECK_INTERVAL: Duration = Duration::from_secs(5);
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Default)]
pub struct Resolver {
    pub overrides: HashMap<String, IpAddr>,
}

impl Resolver {
    async fn resolve(&self, hostname: &DomainName) -> Vec<IpAddr> {
        if let Some(address) = self.overrides.get(hostname.as_str()) {
            return vec![*address];
        }
        let mut addresses: Vec<IpAddr> =
            match timeout(RESOLVE_TIMEOUT, lookup_host((format!("{hostname}."), 443))).await {
                Ok(Ok(found)) => found.map(|address| address.ip()).collect(),
                _ => Vec::new(),
            };
        addresses.sort_unstable();
        addresses.dedup();
        addresses
    }
}

impl DeploymentEngine {
    #[must_use]
    pub fn public_address(&self) -> Option<Ipv4Addr> {
        self.proxy.public_address()
    }

    pub async fn add_domain(
        &self,
        application_id: ApplicationId,
        hostname: &DomainName,
        service: Option<&ServiceName>,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<DomainRecord, ControlError> {
        let domain = self
            .database
            .add_domain(application_id, hostname, service, user_id, ip)
            .await?;
        self.check_domain(domain.id).await
    }

    pub async fn remove_domain(
        &self,
        id: DomainId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), ControlError> {
        let application_id = self.database.remove_domain(id, user_id, ip).await?;
        self.refresh_routes().await?;
        self.events
            .publish(Event::ApplicationChanged { application_id });
        Ok(())
    }

    pub async fn check_domain(&self, id: DomainId) -> Result<DomainRecord, ControlError> {
        let domain = self.database.find_domain(id).await?;
        if domain.verified_at.is_none() {
            self.check_addresses(&domain).await?;
        } else if let Some(expires_at) = self.proxy.certificate_expiry(&domain.hostname).await
            && domain.certificate_expires_at != Some(expires_at)
        {
            self.database
                .save_certificate_expiry(id, expires_at)
                .await?;
            self.events.publish(Event::ApplicationChanged {
                application_id: domain.application_id,
            });
        }
        Ok(self.database.find_domain(id).await?)
    }

    async fn check_addresses(&self, domain: &DomainRecord) -> Result<(), ControlError> {
        let expected = self.public_address().map(IpAddr::from);
        let found = self.resolver.resolve(&domain.hostname).await;
        let is_verified =
            !found.is_empty() && found.iter().all(|address| Some(*address) == expected);
        let found: Vec<String> = found.iter().map(IpAddr::to_string).collect();
        self.database
            .save_domain_addresses(domain.id, &found, is_verified)
            .await?;
        if is_verified {
            self.refresh_routes().await?;
        }
        if is_verified || found != domain.found_addresses {
            self.events.publish(Event::ApplicationChanged {
                application_id: domain.application_id,
            });
        }
        Ok(())
    }

    pub async fn watch_domains(&self) {
        loop {
            let is_waiting = match self.check_domains().await {
                Ok(is_waiting) => is_waiting,
                Err(error) => {
                    tracing::error!(?error, "domains were not checked");
                    false
                }
            };
            sleep(if is_waiting {
                CERTIFICATE_CHECK_INTERVAL
            } else {
                CHECK_INTERVAL
            })
            .await;
        }
    }

    async fn check_domains(&self) -> Result<bool, ControlError> {
        let mut is_waiting = false;
        if self.public_address().is_some() {
            for domain in self.database.list_domains().await? {
                let checked = self.check_domain(domain.id).await?;
                is_waiting |=
                    checked.verified_at.is_some() && checked.certificate_expires_at.is_none();
            }
        }
        Ok(is_waiting)
    }
}
