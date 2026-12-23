use std::time::Duration;

use deply_core::Failure;
use deply_database::{ApplicationRecord, DatabaseError};
use tokio::time::sleep;

use crate::{DeploymentEngine, Event, storage_failure};

impl DeploymentEngine {
    pub async fn watch_pushes(&self, interval: Duration) {
        loop {
            sleep(interval).await;
            match self.database.list_watched_applications().await {
                Ok(applications) => {
                    for application in applications {
                        if let Err(failure) = self.deploy_pushed(&application).await {
                            tracing::warn!(
                                application = %application.id,
                                code = failure.code,
                                "new commits were not checked"
                            );
                        }
                    }
                }
                Err(error) => tracing::error!(?error, "new commits were not checked"),
            }
        }
    }

    async fn deploy_pushed(&self, application: &ApplicationRecord) -> Result<(), Failure> {
        let token = self
            .open_repository(application, &application.repository)
            .await?;
        let resolved = self
            .github
            .resolve_commit(&application.repository, &application.branch, token.as_ref())
            .await;
        if let Some(token) = &token {
            self.github.revoke(token).await;
        }
        match self
            .database
            .deploy_pushed_commit(application.id, &resolved?)
            .await
        {
            Ok(Some(deployment)) => {
                self.events.publish(Event::DeploymentChanged {
                    application_id: application.id,
                    deployment_id: deployment.id,
                });
                Ok(())
            }
            Ok(None) | Err(DatabaseError::DeploymentInProgress) => Ok(()),
            Err(error) => Err(storage_failure(error)),
        }
    }
}
