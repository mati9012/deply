use deply_core::{ApplicationId, VariableName};
use deply_database::{Database, DatabaseError};
use deply_secrets::{SealingFailed, SecretKey};

use crate::DeploymentEngine;

const HIDDEN: &str = "••••••";
const SHORTEST_HIDDEN_VALUE: usize = 6;

#[derive(Debug, thiserror::Error)]
pub enum EnvironmentError {
    #[error(transparent)]
    Database(#[from] DatabaseError),
    #[error(transparent)]
    Sealing(#[from] SealingFailed),
}

pub(crate) struct Environment {
    pub revision: i32,
    pub entries: Vec<String>,
    secrets: Vec<String>,
}

impl Environment {
    pub async fn load(
        database: &Database,
        key: &SecretKey,
        application_id: ApplicationId,
    ) -> Result<Self, EnvironmentError> {
        let (revision, stored) = database.list_environment(application_id).await?;
        let mut entries = Vec::with_capacity(stored.len());
        let mut secrets = Vec::new();
        for entry in stored {
            let value = match (entry.value, entry.sealed_value) {
                (Some(value), _) => value,
                (None, sealed) => {
                    let opened = key.open(
                        &secret_context(application_id, &entry.name),
                        &sealed.unwrap_or_default(),
                    )?;
                    let value = String::from_utf8(opened).map_err(|_| SealingFailed)?;
                    secrets.push(value.clone());
                    value
                }
            };
            entries.push(format!("{}={value}", entry.name));
        }
        Ok(Self {
            revision,
            entries,
            secrets,
        })
    }

    pub fn hide_secrets(&self, line: &str) -> String {
        hide(&self.secrets, line)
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

fn hide(secrets: &[String], line: &str) -> String {
    let mut fragments: Vec<&str> = secrets
        .iter()
        .flat_map(|secret| secret.lines())
        .map(str::trim)
        .filter(|fragment| fragment.len() >= SHORTEST_HIDDEN_VALUE)
        .collect();
    fragments.sort_by_key(|fragment| std::cmp::Reverse(fragment.len()));
    fragments
        .into_iter()
        .fold(line.to_owned(), |line, fragment| {
            line.replace(fragment, HIDDEN)
        })
}

#[cfg(test)]
mod tests {
    use super::hide;

    #[test]
    fn hides_every_line_of_a_secret_and_the_longest_match_first() {
        let secrets = [
            "abcdef".to_owned(),
            "abcdef-long".to_owned(),
            "first line\nsecond line".to_owned(),
            "short".to_owned(),
        ];
        assert_eq!(
            hide(&secrets, "a=abcdef-long b=abcdef"),
            "a=•••••• b=••••••"
        );
        assert_eq!(hide(&secrets, "key: second line"), "key: ••••••");
        assert_eq!(hide(&secrets, "short circuit"), "short circuit");
    }
}
