use deply_core::{ApplicationId, DatabaseId, DeploymentId};
use deply_database::DeploymentLogRecord;
use serde::Serialize;
use tokio::sync::broadcast;

const PENDING_EVENTS: usize = 1024;

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type")]
pub enum Event {
    #[serde(rename = "application.changed")]
    ApplicationChanged { application_id: ApplicationId },
    #[serde(rename = "server_domain.changed")]
    ServerDomainChanged,
    #[serde(rename = "database.changed")]
    DatabaseChanged { database_id: DatabaseId },
    #[serde(rename = "deployment.changed")]
    DeploymentChanged {
        application_id: ApplicationId,
        deployment_id: DeploymentId,
    },
    #[serde(rename = "deployment.log")]
    DeploymentLog {
        deployment_id: DeploymentId,
        line: DeploymentLogRecord,
    },
}

#[derive(Clone)]
pub struct Events {
    sender: broadcast::Sender<Event>,
}

impl Default for Events {
    fn default() -> Self {
        Self {
            sender: broadcast::channel(PENDING_EVENTS).0,
        }
    }
}

impl Events {
    pub fn publish(&self, event: Event) {
        self.sender.send(event).ok();
    }

    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.sender.subscribe()
    }
}
