use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr},
    time::Duration,
};

use deply_core::{ApplicationId, DomainId, DomainName, ServerDomain, ServiceName, UserId};
use deply_database::{DatabaseError, DomainRecord};
use tokio::{net::lookup_host, time::timeout};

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

    pub async fn set_server_domain(
        &self,
        domain: &ServerDomain,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), ControlError> {
        self.database.set_server_domain(domain, user_id, ip).await?;
        self.check_server_domain().await?;
        self.apply_addresses().await?;
        self.events.publish(Event::ServerDomainChanged);
        Ok(())
    }

    pub async fn remove_server_domain(
        &self,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), ControlError> {
        self.database.remove_server_domain(user_id, ip).await?;
        self.apply_addresses().await?;
        self.events.publish(Event::ServerDomainChanged);
        Ok(())
    }

    pub(crate) async fn panel_hostname(&self) -> Result<Option<DomainName>, DatabaseError> {
        let server = self.database.find_server_domain().await?;
        Ok(server
            .filter(|server| server.is_panel_public && server.verified_at.is_some())
            .and_then(|server| server.hostname.panel_hostname()))
    }

    pub async fn panel_authority(&self) -> Result<Option<String>, DatabaseError> {
        let hostname = self.panel_hostname().await?;
        Ok(hostname.and_then(|hostname| self.proxy.public_authority(&hostname)))
    }

    pub async fn set_panel_visibility(
        &self,
        is_public: bool,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), ControlError> {
        self.database
            .set_panel_visibility(is_public, user_id, ip)
            .await?;
        self.apply_addresses().await?;
        self.events.publish(Event::ServerDomainChanged);
        Ok(())
    }

    pub async fn set_visibility(
        &self,
        application_id: ApplicationId,
        is_public: bool,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), ControlError> {
        self.database
            .set_visibility(application_id, is_public, user_id, ip)
            .await?;
        self.apply_addresses().await?;
        self.events
            .publish(Event::ApplicationChanged { application_id });
        Ok(())
    }

    pub async fn apply_addresses(&self) -> Result<(), ControlError> {
        self.refresh_routes().await?;
        self.domains_changed.notify_one();
        Ok(())
    }

    async fn check_server_domain(&self) -> Result<(), ControlError> {
        let Some(server) = self.database.find_server_domain().await? else {
            return Ok(());
        };
        let Some(hostname) = server.hostname.checked_hostname() else {
            return Ok(());
        };
        let (found, is_verified) = self.resolve_here(&hostname).await;
        if is_verified != server.verified_at.is_some() || found != server.found_addresses {
            self.database
                .save_server_domain_addresses(&server.hostname, &found, is_verified)
                .await?;
            self.refresh_routes().await?;
            self.events.publish(Event::ServerDomainChanged);
        }
        Ok(())
    }

    async fn resolve_here(&self, hostname: &DomainName) -> (Vec<String>, bool) {
        let expected = self.public_address().map(IpAddr::from);
        let found = self.resolver.resolve(hostname).await;
        let is_here = !found.is_empty() && found.iter().all(|address| Some(*address) == expected);
        (found.iter().map(IpAddr::to_string).collect(), is_here)
    }

    async fn check_addresses(&self, domain: &DomainRecord) -> Result<(), ControlError> {
        let (found, is_verified) = self.resolve_here(&domain.hostname).await;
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
            let interval = if is_waiting {
                CERTIFICATE_CHECK_INTERVAL
            } else {
                CHECK_INTERVAL
            };
            timeout(interval, self.domains_changed.notified())
                .await
                .ok();
        }
    }

    async fn check_domains(&self) -> Result<bool, ControlError> {
        let mut is_waiting = false;
        if self.public_address().is_some() {
            self.check_server_domain().await?;
            for domain in self.database.list_domains().await? {
                let checked = self.check_domain(domain.id).await?;
                is_waiting |=
                    checked.verified_at.is_some() && checked.certificate_expires_at.is_none();
            }
        }
        Ok(is_waiting)
    }
}
