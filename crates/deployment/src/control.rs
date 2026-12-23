use std::net::IpAddr;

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
