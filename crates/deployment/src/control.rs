use std::{io, net::IpAddr};

use deply_core::{ApplicationId, Failure, UserId};
use deply_database::DatabaseError;
use deply_runtime::RuntimeError;

use crate::{DeploymentEngine, EnvironmentError, Event};

#[derive(Clone, Copy)]
pub enum ApplicationAction {
    Start,
    Stop,
    Restart,
}

impl ApplicationAction {
    fn audit_name(self) -> &'static str {
        match self {
            Self::Start => "application.start",
            Self::Stop => "application.stop",
            Self::Restart => "application.restart",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ControlError {
    #[error(transparent)]
    Database(#[from] DatabaseError),
    #[error(transparent)]
    Environment(#[from] EnvironmentError),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error("{}", .0.message)]
    NotStarted(Failure),
}

#[derive(Debug, thiserror::Error)]
pub enum DeletionError {
    #[error(transparent)]
    Control(#[from] ControlError),
    #[error("the backup files could not be removed")]
    File(#[from] io::Error),
}

impl From<DatabaseError> for DeletionError {
    fn from(error: DatabaseError) -> Self {
        Self::Control(error.into())
    }
}

impl From<RuntimeError> for DeletionError {
    fn from(error: RuntimeError) -> Self {
        Self::Control(error.into())
    }
}

impl From<Failure> for ControlError {
    fn from(failure: Failure) -> Self {
        Self::NotStarted(failure)
    }
}

impl DeploymentEngine {
    pub async fn control(
        &self,
        application_id: ApplicationId,
        action: ApplicationAction,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), ControlError> {
        let result = self.run_action(application_id, action, user_id, ip).await;
        self.events
            .publish(Event::ApplicationChanged { application_id });
        result
    }

    pub async fn delete_application(
        &self,
        application_id: ApplicationId,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), DeletionError> {
        let _change = self.version_change.lock().await;
        let lock = self.database.lock_application(application_id).await?;
        let application = self.database.find_application(application_id).await?;
        self.runtime
            .delete_application(application_id, application.live_deployment_id)
            .await?;
        self.delete_backup_files(application_id.0).await?;
        lock.delete(user_id, ip).await?;
        self.images_released.notify_one();
        self.events
            .publish(Event::ApplicationChanged { application_id });
        Ok(self.refresh_routes().await?)
    }

    async fn run_action(
        &self,
        application_id: ApplicationId,
        action: ApplicationAction,
        user_id: UserId,
        ip: IpAddr,
    ) -> Result<(), ControlError> {
        let mut lock = self.database.lock_application(application_id).await?;
        let live = self.database.find_live_application(application_id).await?;
        match action {
            ApplicationAction::Stop => self.runtime.stop_application(live.deployment_id).await?,
            ApplicationAction::Start | ApplicationAction::Restart => {
                self.runtime.stop_application(live.deployment_id).await?;
                self.launch(&live, false).await?;
            }
        }
        lock.set_stopped(matches!(action, ApplicationAction::Stop))
            .await?;
        lock.commit(action.audit_name(), user_id, ip).await?;
        Ok(())
    }
}
