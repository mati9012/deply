use std::net::IpAddr;

use deply_core::{Failure, RegistryHost, UserId};
use deply_database::RegistryRecord;
use deply_runtime::RegistryLogin;
use deply_secrets::SealingFailed;

use crate::{DeploymentEngine, EnvironmentError, environment_failure};

impl DeploymentEngine {
    pub async fn save_registry(
        &self,
        host: &RegistryHost,
        username: &str,
        password: &str,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<RegistryRecord, EnvironmentError> {
        let sealed = self
            .secret_key
            .seal(&password_context(host), password.as_bytes())?;
        Ok(self
            .database
            .save_registry(host, username, &sealed, user_id, ip)
            .await?)
    }

    pub(crate) async fn registry_logins(&self) -> Result<Vec<RegistryLogin>, Failure> {
        self.open_registries().await.map_err(environment_failure)
    }

    async fn open_registries(&self) -> Result<Vec<RegistryLogin>, EnvironmentError> {
        let registries = self.database.list_registries().await?;
        registries
            .into_iter()
            .map(|registry| {
                let password = self
                    .secret_key
                    .open(&password_context(&registry.host), &registry.sealed_password)?;
                Ok(RegistryLogin {
                    host: registry.host,
                    username: registry.username,
                    password: String::from_utf8(password).map_err(|_| SealingFailed)?,
                })
            })
            .collect()
    }
}

fn password_context(host: &RegistryHost) -> String {
    format!("registry/{}", host.as_str())
}
