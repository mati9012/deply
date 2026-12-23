use std::net::IpAddr;

use deply_core::{Failure, RegistrationCode, RepositoryName, UserId};
use deply_database::{ApplicationRecord, DatabaseError, GitHubConnection};
use deply_git::{AccessToken, AppKey, GitHubAppError, Repository};
use deply_secrets::SealingFailed;

use crate::{DeploymentEngine, EnvironmentError, environment_failure};

const PRIVATE_KEY_CONTEXT: &str = "github/private-key";

#[derive(Debug, thiserror::Error)]
pub enum GitHubConnectionError {
    #[error(transparent)]
    Database(#[from] DatabaseError),
    #[error(transparent)]
    Sealing(#[from] SealingFailed),
    #[error(transparent)]
    GitHub(#[from] GitHubAppError),
}

impl DeploymentEngine {
    #[must_use]
    pub fn github_origin(&self) -> &str {
        self.github.origin()
    }

    pub async fn connect_github(
        &self,
        code: &RegistrationCode,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<GitHubConnection, GitHubConnectionError> {
        let app = self.github.register_app(code).await?;
        let connection = GitHubConnection {
            app_id: app.id,
            slug: app.slug,
            owner: app.owner.login,
            sealed_private_key: self
                .secret_key
                .seal(PRIVATE_KEY_CONTEXT, app.private_key.as_bytes())?,
        };
        self.database
            .save_github_connection(&connection, user_id, ip)
            .await?;
        Ok(connection)
    }

    pub async fn github_repositories(
        &self,
        user_id: UserId,
    ) -> Result<Vec<Repository>, GitHubConnectionError> {
        let key = self
            .app_key(user_id)
            .await?
            .ok_or(DatabaseError::NotFound)?;
        Ok(self.github.list_repositories(&key).await?)
    }

    pub(crate) async fn open_repository(
        &self,
        application: &ApplicationRecord,
        repository: &RepositoryName,
    ) -> Result<Option<AccessToken>, Failure> {
        let Some(user_id) = application.github_user_id else {
            return Ok(None);
        };
        let opened = async {
            match self.app_key(user_id).await? {
                Some(key) => Ok(self.github.open_repository(&key, repository).await?),
                None => Ok(None),
            }
        };
        match opened.await {
            Ok(token) => Ok(token),
            Err(GitHubConnectionError::GitHub(GitHubAppError::Unavailable)) => Err(
                Failure::transient("github_unavailable", "GitHub did not respond correctly."),
            ),
            Err(GitHubConnectionError::GitHub(error)) => {
                tracing::warn!(?error, "the GitHub connection does not work");
                Ok(None)
            }
            Err(GitHubConnectionError::Database(error)) => {
                Err(environment_failure(EnvironmentError::Database(error)))
            }
            Err(GitHubConnectionError::Sealing(error)) => {
                Err(environment_failure(EnvironmentError::Sealing(error)))
            }
        }
    }

    async fn app_key(&self, user_id: UserId) -> Result<Option<AppKey>, GitHubConnectionError> {
        let Some(connection) = self.database.find_github_connection(user_id).await? else {
            return Ok(None);
        };
        let private_key = self
            .secret_key
            .open(PRIVATE_KEY_CONTEXT, &connection.sealed_private_key)?;
        Ok(Some(AppKey {
            app_id: connection.app_id,
            private_key: String::from_utf8(private_key).map_err(|_| SealingFailed)?,
        }))
    }
}
