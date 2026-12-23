use deply_core::{ApplicationId, VariableName};
use deply_database::{Database, DatabaseError};
use deply_runtime::ContainerVariable;
use deply_secrets::{SealingFailed, SecretKey};

use crate::DeploymentEngine;

#[derive(Debug, thiserror::Error)]
pub enum EnvironmentError {
    #[error(transparent)]
    Database(#[from] DatabaseError),
    #[error(transparent)]
    Sealing(#[from] SealingFailed),
}

pub(crate) struct Environment {
    pub revision: i32,
    pub variables: Vec<ContainerVariable>,
}

impl Environment {
    pub async fn load(
        database: &Database,
        key: &SecretKey,
        application_id: ApplicationId,
    ) -> Result<Self, EnvironmentError> {
        let (revision, stored) = database.list_environment(application_id).await?;
        let variables = stored
            .into_iter()
            .map(|entry| {
                let is_secret = entry.sealed_value.is_some();
                let value = match entry.sealed_value {
                    Some(sealed) => {
                        let opened =
                            key.open(&secret_context(application_id, &entry.name), &sealed)?;
                        String::from_utf8(opened).map_err(|_| SealingFailed)?
                    }
                    None => entry.value.unwrap_or_default(),
                };
                Ok(ContainerVariable {
                    name: entry.name.to_string(),
                    value,
                    is_secret,
                })
            })
            .collect::<Result<_, SealingFailed>>()?;
        Ok(Self {
            revision,
            variables,
        })
    }
}

impl Environment {
    pub fn secrets(&self) -> Vec<String> {
        self.variables
            .iter()
            .filter(|variable| variable.is_secret)
            .map(|variable| variable.value.clone())
            .collect()
    }
}

impl DeploymentEngine {
    pub fn seal_variable(
        &self,
        application_id: ApplicationId,
        name: &VariableName,
        value: &str,
    ) -> Result<Vec<u8>, SealingFailed> {
        self.secret_key
            .seal(&secret_context(application_id, name), value.as_bytes())
    }
}

fn secret_context(application_id: ApplicationId, name: &VariableName) -> String {
    format!("environment/{application_id}/{name}")
}
